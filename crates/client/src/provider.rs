//! Rust Provider SDK: authenticated loopback WebSocket to one local node.
//!
//! One connection multiplexes any number of `(provider_id, manifest_digest)`
//! attachments via `interpreter.attach` / `interpreter.detach`. Invocations are
//! correlated by the node-issued `call_id`; results larger than the recommended
//! 256 KiB chunk are split on UTF-8 boundaries and streamed with
//! `interpreter.result.start` / `interpreter.result.chunk`.
use crate::{Client, Connection, CredentialSource, Error, RefreshGate, protocol, random_id};
use base64::Engine;
use bytes::Bytes;
use http_body_util::Full;
use hyper::{Request, header, upgrade::on};
use hyper_util::rt::TokioIo;
use protocol::ConnectionInfo;
use protocol::interpreter::{
    AttachParams, AttachResult, CallId, CancelNotification, ChunkedResult, DetachParams,
    DetachReason, DetachResult, DetachedParams, DisplayItem, InvokeParams, ProviderFailure,
    ProviderId, ProviderOutcome, RPC_ATTACH, RPC_CANCEL, RPC_DETACH, RPC_DETACHED, RPC_INVOKE,
    RPC_METHOD_NOT_FOUND, RPC_RESULT_CHUNK, RPC_RESULT_START, ResultChunkParams, ResultStartParams,
    RpcMessage, decode_detached_params, decode_invoke_params, decode_rpc, rpc_error,
    rpc_notification, rpc_request, rpc_result, split_result_chunks, validate_attach_params,
    validate_provider_outcome,
};
use protocol::websocket::{Frame, Opcode, encode_frame, parse_frame};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{sleep, timeout},
};

const CONNECT_DEADLINE: Duration = Duration::from_secs(60);
const ATTACH_DEADLINE: Duration = Duration::from_secs(10);
/// Bound queued events observed while waiting for an attach/detach response.
const PENDING_EVENT_LIMIT: usize = 256;

/// One message delivered to a Provider implementation.
#[derive(Clone, Debug, PartialEq)]
pub enum ProviderEvent {
    Invocation {
        call_id: CallId,
        params: InvokeParams,
    },
    Cancel {
        call_id: CallId,
    },
    /// The node detached one `provider_id` on this connection. `draining` tells
    /// the provider whether in-flight calls may still be answered; `reason`
    /// tells it whether to reattach (for example `manifest_updated`) or stop
    /// (`revoked`, `grant_narrowed`, `unregistered`).
    Detached {
        provider_id: ProviderId,
        manifest_digest: String,
        reason: DetachReason,
        draining: bool,
    },
    Closed,
}

/// An attached Provider connection. A Provider keeps this alive while it can
/// serve calls and shares it only behind whatever concurrency its work needs.
pub struct ProviderClient {
    io: TokioIo<hyper::upgrade::Upgraded>,
    buffer: Vec<u8>,
    mask: [u8; 4],
    info: ConnectionInfo,
    credential: [u8; 32],
    attached: BTreeMap<ProviderId, String>,
    pending: VecDeque<ProviderEvent>,
    next_id: u64,
    _connection: Connection,
}

impl ProviderClient {
    /// Open the pinned loopback WebSocket without attaching any Provider.
    pub async fn connect(info: ConnectionInfo, credential: [u8; 32]) -> Result<Self, Error> {
        let stream = crate::open_connection_stream(&info).await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| Error::Transport)?;
        let connection = Connection(tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        }));
        let random = random_id()?;
        let websocket_key = base64::engine::general_purpose::STANDARD.encode(&random[..16]);
        let expected_accept =
            protocol::websocket::accept_key(&websocket_key).map_err(|_| Error::InvalidRequest)?;
        let mut authorization =
            header::HeaderValue::from_str(&format!("Bearer {}", protocol::hex(&credential)))
                .map_err(|_| Error::InvalidRequest)?;
        authorization.set_sensitive(true);
        let request = Request::builder()
            .method(hyper::Method::GET)
            .uri("/provider/v2/connect")
            .header(header::HOST, protocol::TLS_NAME)
            .header(header::AUTHORIZATION, authorization)
            .header(header::UPGRADE, "websocket")
            .header(header::CONNECTION, "Upgrade")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &websocket_key)
            .body(Full::new(Bytes::new()))
            .map_err(|_| Error::InvalidRequest)?;
        let response = timeout(CONNECT_DEADLINE, sender.send_request(request))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Transport)?;
        if response.status() != hyper::StatusCode::SWITCHING_PROTOCOLS {
            return Err(crate::api_error(response).await);
        }
        if response
            .headers()
            .get(header::SEC_WEBSOCKET_ACCEPT)
            .and_then(|value| value.to_str().ok())
            != Some(expected_accept.as_str())
        {
            return Err(Error::InvalidResponse);
        }
        let upgraded = on(response).await.map_err(|_| Error::Transport)?;
        Ok(Self {
            io: TokioIo::new(upgraded),
            buffer: Vec::new(),
            mask: random[16..20].try_into().expect("four bytes"),
            info,
            credential,
            attached: BTreeMap::new(),
            pending: VecDeque::new(),
            next_id: 1,
            _connection: connection,
        })
    }

    /// Open the connection and attach every requested `(provider_id, manifest_digest)`.
    pub async fn connect_attached(
        info: ConnectionInfo,
        credential: [u8; 32],
        attachments: &[AttachParams],
    ) -> Result<Self, Error> {
        let mut client = Self::connect(info, credential).await?;
        for attachment in attachments {
            client
                .attach(attachment.provider_id, &attachment.manifest_digest)
                .await?;
        }
        Ok(client)
    }

    /// Open and attach a single Provider.
    pub async fn connect_provider(
        info: ConnectionInfo,
        credential: [u8; 32],
        provider_id: ProviderId,
        manifest_digest: &str,
    ) -> Result<Self, Error> {
        Self::connect_attached(
            info,
            credential,
            &[AttachParams {
                provider_id,
                manifest_digest: manifest_digest.to_owned(),
            }],
        )
        .await
    }

    /// Initial connection with bounded exponential backoff for transient
    /// transport failures.
    pub async fn connect_with_retry(
        info: ConnectionInfo,
        credential: [u8; 32],
        attachments: &[AttachParams],
        attempts: u32,
    ) -> Result<Self, Error> {
        let attempts = attempts.max(1);
        let mut attempt = 0;
        loop {
            match Self::connect_attached(info.clone(), credential, attachments).await {
                Ok(client) => return Ok(client),
                Err(error) if attempt + 1 < attempts && retryable(&error) => {
                    let delay = Duration::from_millis(100_u64 << attempt.min(5))
                        .min(Duration::from_secs(2));
                    sleep(delay).await;
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Attach one `(provider_id, manifest_digest)` on the existing connection.
    pub async fn attach(
        &mut self,
        provider_id: ProviderId,
        manifest_digest: &str,
    ) -> Result<AttachResult, Error> {
        let params = AttachParams {
            provider_id,
            manifest_digest: manifest_digest.to_owned(),
        };
        validate_attach_params(&params).map_err(|_| Error::InvalidRequest)?;
        let params = serde_json::to_value(&params).map_err(|_| Error::InvalidRequest)?;
        let result = self.request(RPC_ATTACH, params).await?;
        let attached: AttachResult =
            serde_json::from_value(result).map_err(|_| Error::InvalidResponse)?;
        if !attached.attached
            || attached.provider_id != provider_id
            || attached.manifest_digest != manifest_digest
        {
            return Err(Error::InvalidResponse);
        }
        self.attached
            .insert(provider_id, manifest_digest.to_owned());
        Ok(attached)
    }

    /// Detach one `provider_id` from the existing connection.
    pub async fn detach(&mut self, provider_id: ProviderId) -> Result<DetachResult, Error> {
        let params = serde_json::to_value(DetachParams { provider_id })
            .map_err(|_| Error::InvalidRequest)?;
        let result = self.request(RPC_DETACH, params).await?;
        let detached: DetachResult =
            serde_json::from_value(result).map_err(|_| Error::InvalidResponse)?;
        if !detached.detached || detached.provider_id != provider_id {
            return Err(Error::InvalidResponse);
        }
        self.attached.remove(&provider_id);
        Ok(detached)
    }

    async fn request(&mut self, method: &str, params: Json) -> Result<Json, Error> {
        let id = format!("req-{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        let id_value = json!(id);
        self.send_json(&rpc_request(&id_value, method, params))
            .await?;
        timeout(ATTACH_DEADLINE, async {
            loop {
                let Some(message) = self.read_rpc().await? else {
                    return Err(Error::Transport);
                };
                match message {
                    RpcMessage::Response {
                        id: response_id,
                        result,
                    } => {
                        if response_id != id_value {
                            continue;
                        }
                        return match result {
                            Ok(result) => Ok(result),
                            Err(failure) => {
                                Err(Error::ProviderAttachRejected { code: failure.code })
                            }
                        };
                    }
                    other => {
                        if let Some(event) = self.handle_incoming(other).await? {
                            if self.pending.len() >= PENDING_EVENT_LIMIT {
                                return Err(Error::Transport);
                            }
                            self.pending.push_back(event);
                        }
                    }
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    /// Wait for the next invocation, cancel, or detach notification. Returns
    /// `Closed` after a close frame. Unknown request methods are answered and
    /// skipped.
    pub async fn next(&mut self) -> Result<ProviderEvent, Error> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(event);
        }
        loop {
            let Some(message) = self.read_rpc().await? else {
                return Ok(ProviderEvent::Closed);
            };
            if let Some(event) = self.handle_incoming(message).await? {
                return Ok(event);
            }
        }
    }

    async fn handle_incoming(
        &mut self,
        message: RpcMessage,
    ) -> Result<Option<ProviderEvent>, Error> {
        match message {
            RpcMessage::Request { id, method, params } if method == RPC_INVOKE => {
                let call_id = decode_call_id(&id)?;
                let params = decode_invoke_params(params).map_err(|_| Error::InvalidResponse)?;
                if params.call_id != call_id {
                    return Err(Error::InvalidResponse);
                }
                Ok(Some(ProviderEvent::Invocation { call_id, params }))
            }
            RpcMessage::Request { id, .. } => {
                self.send_json(&rpc_error(&id, RPC_METHOD_NOT_FOUND, "method not found"))
                    .await?;
                Ok(None)
            }
            RpcMessage::Notification { method, params } if method == RPC_CANCEL => {
                let cancel: CancelNotification =
                    serde_json::from_value(params).map_err(|_| Error::InvalidResponse)?;
                Ok(Some(ProviderEvent::Cancel {
                    call_id: cancel.call_id,
                }))
            }
            RpcMessage::Notification { method, params } if method == RPC_DETACHED => {
                let detached: DetachedParams =
                    decode_detached_params(params).map_err(|_| Error::InvalidResponse)?;
                if self
                    .attached
                    .get(&detached.provider_id)
                    .is_some_and(|digest| *digest == detached.manifest_digest)
                {
                    self.attached.remove(&detached.provider_id);
                }
                Ok(Some(ProviderEvent::Detached {
                    provider_id: detached.provider_id,
                    manifest_digest: detached.manifest_digest,
                    reason: detached.reason,
                    draining: detached.draining,
                }))
            }
            RpcMessage::Notification { .. } | RpcMessage::Response { .. } => Ok(None),
        }
    }

    /// Send a successful result with an optional `displays` array. Results that
    /// encode larger than [`protocol::interpreter::RECOMMENDED_CHUNK_BYTES`] are
    /// split automatically into UTF-8-safe chunks.
    pub async fn succeed(
        &mut self,
        call_id: CallId,
        data: Json,
        displays: Vec<DisplayItem>,
    ) -> Result<(), Error> {
        self.succeed_with(call_id, data, displays, false, None)
            .await
    }

    /// Send a successful result with explicit `partial` and `watermark`.
    pub async fn succeed_with(
        &mut self,
        call_id: CallId,
        data: Json,
        displays: Vec<DisplayItem>,
        partial: bool,
        watermark: Option<String>,
    ) -> Result<(), Error> {
        self.send_outcome(
            call_id,
            ProviderOutcome::Success {
                data,
                displays,
                partial,
                watermark,
            },
        )
        .await
    }

    /// Send an application error result.
    pub async fn fail(&mut self, call_id: CallId, failure: ProviderFailure) -> Result<(), Error> {
        self.send_outcome(call_id, ProviderOutcome::Error(failure))
            .await
    }

    async fn send_outcome(
        &mut self,
        call_id: CallId,
        outcome: ProviderOutcome,
    ) -> Result<(), Error> {
        validate_provider_outcome(&outcome).map_err(|_| Error::InvalidRequest)?;
        let value = serde_json::to_value(&outcome).map_err(|_| Error::InvalidRequest)?;
        let text = serde_json::to_string(&value).map_err(|_| Error::InvalidRequest)?;
        let id = json!(protocol::hex(&call_id.0));
        if text.len() <= protocol::interpreter::RECOMMENDED_CHUNK_BYTES {
            return self.send_json(&rpc_result(&id, value)).await;
        }
        let chunks = split_result_chunks(&text).map_err(|_| Error::InvalidRequest)?;
        if chunks.len() > protocol::interpreter::MAX_RESULT_CHUNKS {
            return Err(Error::InvalidRequest);
        }
        let total_bytes = text.len() as u64;
        let sha256: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        let start = ResultStartParams {
            call_id,
            total_bytes,
            chunks: chunks.len() as u64,
        };
        self.send_json(&rpc_notification(
            RPC_RESULT_START,
            serde_json::to_value(start).map_err(|_| Error::InvalidRequest)?,
        ))
        .await?;
        for (seq, chunk) in chunks.iter().enumerate() {
            let params = ResultChunkParams {
                call_id,
                seq: seq as u64,
                payload: (*chunk).to_owned(),
            };
            self.send_json(&rpc_notification(
                RPC_RESULT_CHUNK,
                serde_json::to_value(params).map_err(|_| Error::InvalidRequest)?,
            ))
            .await?;
        }
        let final_result = ChunkedResult {
            chunked: true,
            total_bytes,
            sha256: protocol::hex(&sha256),
        };
        self.send_json(&rpc_result(
            &id,
            serde_json::to_value(final_result).map_err(|_| Error::InvalidRequest)?,
        ))
        .await
    }

    /// Reattach after the previous connection closed. The caller remains
    /// responsible for deciding which in-flight work must be retried.
    pub async fn reconnect(&mut self) -> Result<(), Error> {
        self.reconnect_attempt().await
    }

    async fn reconnect_attempt(&mut self) -> Result<(), Error> {
        let mut next = Self::connect(self.info.clone(), self.credential).await?;
        let attachments: Vec<(ProviderId, String)> = self
            .attached
            .iter()
            .map(|(provider_id, digest)| (*provider_id, digest.clone()))
            .collect();
        let attempted = attachments.len();
        let mut stale = Vec::new();
        let mut last_rejection = None;
        for (provider_id, digest) in attachments {
            match next.attach(provider_id, &digest).await {
                Ok(_) => {}
                Err(error @ Error::ProviderAttachRejected { code })
                    if (-32013..=-32010).contains(&code) =>
                {
                    stale.push(provider_id);
                    last_rejection = Some(error);
                }
                Err(error) => {
                    for provider_id in stale {
                        self.attached.remove(&provider_id);
                    }
                    return Err(error);
                }
            }
        }
        for provider_id in &stale {
            self.attached.remove(provider_id);
        }
        if attempted > 0 && next.attached.is_empty() {
            return Err(last_rejection.unwrap_or(Error::Transport));
        }
        *self = next;
        Ok(())
    }

    /// Reconnect with bounded exponential backoff for transport-level failures.
    /// Attach rejections and invalid responses are returned immediately.
    pub async fn reconnect_with_retry(&mut self, attempts: u32) -> Result<(), Error> {
        let attempts = attempts.max(1);
        let mut attempt = 0;
        loop {
            match self.reconnect_attempt().await {
                Ok(()) => return Ok(()),
                Err(error) if attempt + 1 < attempts && retryable(&error) => {
                    let delay = Duration::from_millis(100_u64 << attempt.min(5))
                        .min(Duration::from_secs(2));
                    sleep(delay).await;
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Reconnect through the shared refresh gate when the node rejects the
    /// current access token with 401. The gate reloads the latest stored
    /// credential first and only runs `oauth-token` refresh if the stored access
    /// token is still the rejected one.
    pub async fn reconnect_with_refresh(
        &mut self,
        source: &dyn CredentialSource,
        gate: &RefreshGate,
    ) -> Result<(), Error> {
        match self.reconnect_attempt().await {
            Ok(()) => Ok(()),
            Err(Error::Api(api)) if api.status == 401 => {
                let token_client = Client::anonymous(self.info.clone())?;
                let mut credential = self.credential;
                let mut actual_refresh = false;
                let mut gate_entries = 0u8;
                loop {
                    gate_entries += 1;
                    let failed = protocol::hex(&credential);
                    let outcome = gate
                        .resolve_after_unauthorized(&failed, source, &token_client)
                        .await?;
                    if outcome.refreshed {
                        actual_refresh = true;
                    }
                    credential = protocol::unhex::<32>(&outcome.credential.access_token)
                        .map_err(|_| Error::InvalidResponse)?;
                    self.credential = credential;
                    match self.reconnect_attempt().await {
                        Ok(()) => return Ok(()),
                        Err(Error::Api(api))
                            if api.status == 401 && !actual_refresh && gate_entries < 2 =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Reconnect through the process-wide shared refresh gate.
    pub async fn reconnect_with_shared_refresh(
        &mut self,
        source: &dyn CredentialSource,
    ) -> Result<(), Error> {
        let gate = RefreshGate::shared();
        self.reconnect_with_refresh(source, &gate).await
    }

    pub async fn close(&mut self) -> Result<(), Error> {
        self.send_frame(Frame::close(1000, "")).await
    }

    async fn send_json(&mut self, value: &Json) -> Result<(), Error> {
        let text = serde_json::to_string(value).map_err(|_| Error::InvalidRequest)?;
        if text.len() > protocol::interpreter::MAX_WS_FRAME_BYTES {
            return Err(Error::InvalidRequest);
        }
        self.send_frame(Frame::text(&text)).await
    }

    async fn send_frame(&mut self, frame: Frame) -> Result<(), Error> {
        let bytes = encode_frame(&frame, Some(self.mask)).map_err(|_| Error::InvalidRequest)?;
        self.io
            .write_all(&bytes)
            .await
            .map_err(|_| Error::Transport)?;
        self.io.flush().await.map_err(|_| Error::Transport)
    }

    /// None means the peer sent a close frame.
    async fn read_text(&mut self) -> Result<Option<String>, Error> {
        loop {
            if let Some((frame, used)) =
                parse_frame(&self.buffer, false).map_err(|_| Error::InvalidResponse)?
            {
                self.buffer.drain(..used);
                match frame.opcode {
                    Opcode::Text => {
                        if frame.payload.len() > protocol::interpreter::MAX_WS_FRAME_BYTES {
                            return Err(Error::InvalidResponse);
                        }
                        return String::from_utf8(frame.payload)
                            .map(Some)
                            .map_err(|_| Error::InvalidResponse);
                    }
                    Opcode::Ping => {
                        self.send_frame(Frame::new(true, Opcode::Pong, frame.payload))
                            .await?;
                    }
                    Opcode::Pong => {}
                    Opcode::Close => {
                        let _ = self.send_frame(Frame::close(1000, "")).await;
                        return Ok(None);
                    }
                    _ => return Err(Error::InvalidResponse),
                }
            } else {
                let mut chunk = [0u8; 8192];
                let read = self
                    .io
                    .read(&mut chunk)
                    .await
                    .map_err(|_| Error::Transport)?;
                if read == 0 {
                    return Err(Error::Transport);
                }
                self.buffer.extend_from_slice(&chunk[..read]);
                if self.buffer.len() > protocol::interpreter::MAX_WS_FRAME_BYTES + 14 {
                    return Err(Error::InvalidResponse);
                }
            }
        }
    }

    async fn read_rpc(&mut self) -> Result<Option<RpcMessage>, Error> {
        let Some(text) = self.read_text().await? else {
            return Ok(None);
        };
        decode_rpc(text.as_bytes())
            .map(Some)
            .map_err(|_| Error::InvalidResponse)
    }
}

fn retryable(error: &Error) -> bool {
    matches!(error, Error::Transport | Error::Timeout)
        || error
            .status()
            .is_some_and(|status| matches!(status, 429 | 503))
}

fn decode_call_id(id: &Json) -> Result<CallId, Error> {
    let text = id.as_str().ok_or(Error::InvalidResponse)?;
    protocol::unhex::<32>(text)
        .map(CallId)
        .map_err(|_| Error::InvalidResponse)
}
