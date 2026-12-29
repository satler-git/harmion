//! Client for the owner-only management plane.
//!
//! Local management connects to the node's Unix socket; remote management
//! speaks the same framing over an SSH stdio bridge. The connection is kept
//! open across calls so an interactive TUI over SSH does not spawn a new ssh
//! process for every request.
use crate::{Error, OwnerAssertion, OwnerSigner, ProtectedDir, protocol};
use protocol::connect::ConnectionApproval;
use protocol::interpreter::{
    DescribeRequest, InterpreterApproveRequest, InterpreterRevokeRequest, ProviderId,
};
use protocol::management::{MAX_FRAME_BYTES, RequestFrame, ResponseFrame};
use protocol::owner::{Challenge, ChallengeRequest};
use serde_json::Value as Json;
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::UnixStream,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

const CALL_DEADLINE: Duration = Duration::from_secs(60);
const STREAM_DEADLINE: Duration = Duration::from_secs(300);

#[derive(Clone, Debug)]
enum Transport {
    Local(PathBuf),
    Ssh { host: String, node: String },
}

pub struct ManagementClient {
    transport: Transport,
    connection: Mutex<Option<Connection>>,
    next_id: AtomicU64,
}

enum Stream {
    Unix(UnixStream),
    Child {
        _child: Box<Child>,
        stdin: Box<ChildStdin>,
        stdout: Box<ChildStdout>,
    },
}

struct Connection {
    stream: Stream,
}

impl Connection {
    async fn open(transport: &Transport) -> Result<Self, Error> {
        let stream = match transport {
            Transport::Local(path) => {
                Stream::Unix(UnixStream::connect(path).await.map_err(Error::Io)?)
            }
            Transport::Ssh { host, node } => {
                if host.is_empty()
                    || host.starts_with('-')
                    || host.chars().any(|c| c.is_control() || c.is_whitespace())
                    || node.is_empty()
                    || node.chars().any(|c| c.is_control())
                    || node.len() > 4096
                {
                    return Err(Error::InvalidRequest);
                }
                // OpenSSH concatenates the remote command arguments and runs
                // them through the remote shell: quote the node argument so a
                // directory/name can never inject shell syntax.
                let mut quoted = String::from("'");
                for ch in node.chars() {
                    if ch == '\'' {
                        quoted.push_str("'\\''");
                    } else {
                        quoted.push(ch);
                    }
                }
                quoted.push('\'');
                let mut command = Command::new("ssh");
                command
                    .args(["-T", host, &format!("harmiond management-bridge {quoted}")])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .kill_on_drop(true);
                let mut child = command.spawn().map_err(Error::Io)?;
                let stdin = Box::new(child.stdin.take().ok_or(Error::Transport)?);
                let stdout = Box::new(child.stdout.take().ok_or(Error::Transport)?);
                Stream::Child {
                    _child: Box::new(child),
                    stdin,
                    stdout,
                }
            }
        };
        Ok(Self { stream })
    }

    async fn write_frame(&mut self, frame: &RequestFrame) -> Result<(), Error> {
        let bytes = serde_json::to_vec(frame).map_err(|_| Error::InvalidRequest)?;
        if bytes.len() > MAX_FRAME_BYTES - 4 {
            return Err(Error::InvalidRequest);
        }
        let length = (bytes.len() as u32).to_be_bytes();
        let writer: &mut (dyn AsyncWrite + Unpin + Send) = match &mut self.stream {
            Stream::Unix(stream) => stream,
            Stream::Child { stdin, .. } => stdin,
        };
        writer.write_all(&length).await?;
        writer.write_all(&bytes).await?;
        writer.flush().await?;
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<Option<ResponseFrame>, Error> {
        let reader: &mut (dyn AsyncRead + Unpin + Send) = match &mut self.stream {
            Stream::Unix(stream) => stream,
            Stream::Child { stdout, .. } => stdout,
        };
        let mut length = [0u8; 4];
        match reader.read_exact(&mut length).await {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(Error::Io(error)),
        }
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > MAX_FRAME_BYTES - 4 {
            return Err(Error::InvalidResponse);
        }
        let mut bytes = vec![0u8; length];
        reader.read_exact(&mut bytes).await?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::InvalidResponse)
    }
}

fn status_for_code(code: &str) -> u16 {
    match code {
        "unauthenticated" => 401,
        "forbidden"
        | "peer_retired"
        | "owner_assertion_required"
        | "owner_assertion_invalid"
        | "owner_recovery_invalid"
        | "connection_denied"
        | "owner_verifier_unavailable" => 403,
        "not_found" | "connection_not_found" => 404,
        "membership_conflict"
        | "batch_conflict"
        | "request_id_reuse"
        | "interpreter_name_conflict"
        | "interpreter_not_approved"
        | "interpreter_mismatch"
        | "invocation_id_conflict"
        | "interpreter_cancelled"
        | "owner_challenge_used"
        | "connection_completed"
        | "connection_pending"
        | "frontier_epoch_mismatch"
        | "identity_conflict" => 409,
        "token_expired"
        | "query_expired"
        | "search_expired"
        | "owner_challenge_expired"
        | "connection_expired" => 410,
        "record_too_large"
        | "response_too_large"
        | "query_item_too_large"
        | "interpreter_input_too_large" => 413,
        "query_capacity"
        | "search_capacity"
        | "search_too_broad"
        | "export_busy"
        | "oauth_capacity"
        | "subscription_capacity"
        | "interpreter_capacity"
        | "owner_capacity"
        | "connection_capacity"
        | "frontier_capacity"
        | "capacity"
        | "peer_capacity" => 429,
        "interpreter_unavailable" | "interpreter_buffer_exhausted" | "search_unavailable" => 503,
        "interpreter_invalid_response" | "peer_unavailable" => 502,
        "interpreter_timeout" => 504,
        "unsupported" => 501,
        "internal_error" => 500,
        _ => 400,
    }
}

fn api_error(code: String, index: Option<u32>) -> Error {
    let status = status_for_code(&code);
    let body = serde_json::to_vec(&serde_json::json!({"error": code})).unwrap_or_default();
    Error::Api(crate::ApiError {
        status,
        code: Some(crate::ApiErrorCode::from_code(&code)),
        index: index.map(|index| index as usize),
        body,
    })
}

/// Live subscription to management-plane change notifications (`changes`
/// topic). Each event body is `{"topic":"changes","sequence":N}`; the sequence
/// increases within one subscription and coalesces bursts through the node's
/// commit watch.
pub struct ManagementSubscription {
    events: tokio::sync::mpsc::Receiver<Json>,
    task: tokio::task::AbortHandle,
}

impl ManagementSubscription {
    /// Wait for the next committed-change notification.
    pub async fn next(&mut self) -> Option<Json> {
        self.events.recv().await
    }
}

impl Drop for ManagementSubscription {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ManagementClient {
    /// Connect to the socket at an explicit path (tests, forwarded sockets).
    pub fn unix(path: impl Into<PathBuf>) -> Self {
        Self {
            transport: Transport::Local(path.into()),
            connection: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    /// Connect to the node's local management socket. The socket path is
    /// derived from the node id in `node.json` and the runtime directory.
    pub fn from_directory(path: impl AsRef<Path>) -> Result<Self, Error> {
        let directory = ProtectedDir::open(path).map_err(|_| Error::InvalidDiscovery)?;
        let config = directory
            .read("node.json", 64 * 1024)
            .map_err(|_| Error::InvalidDiscovery)?;
        let value: Json = serde_json::from_slice(&config).map_err(|_| Error::InvalidDiscovery)?;
        let node_id = value["node_id"].as_str().ok_or(Error::InvalidDiscovery)?;
        let socket =
            harmion_local::management_socket(node_id).map_err(|_| Error::InvalidDiscovery)?;
        Ok(Self::unix(socket))
    }

    /// Connect through `ssh -T HOST harmiond management-bridge NODE`.
    pub fn ssh(host: impl Into<String>, node: impl Into<String>) -> Self {
        Self {
            transport: Transport::Ssh {
                host: host.into(),
                node: node.into(),
            },
            connection: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    async fn exchange(
        &self,
        frame: RequestFrame,
        mut on_chunk: impl FnMut(Vec<u8>) -> Result<(), Error>,
        mut on_progress: impl FnMut(Json) -> Result<(), Error>,
        deadline: Duration,
    ) -> Result<Json, Error> {
        let mut guard = self.connection.lock().await;
        if guard.is_none() {
            *guard = Some(Connection::open(&self.transport).await?);
        }
        let id = frame.id;
        let result = timeout(deadline, async {
            let connection = guard.as_mut().ok_or(Error::Transport)?;
            connection.write_frame(&frame).await?;
            loop {
                let Some(response) = connection.read_frame().await? else {
                    return Err(Error::Transport);
                };
                if response.id != id {
                    return Err(Error::InvalidResponse);
                }
                if response.is_progress() {
                    let body = response.body.ok_or(Error::InvalidResponse)?;
                    on_progress(body)?;
                    continue;
                }
                if response.is_chunk() {
                    let chunk = response
                        .decode_chunk()
                        .map_err(|_| Error::InvalidResponse)?;
                    on_chunk(chunk)?;
                    continue;
                }
                if response.is_event() {
                    return Err(Error::InvalidResponse);
                }
                match response.ok {
                    Some(true) => return Ok(response.body.unwrap_or(Json::Null)),
                    Some(false) => {
                        return Err(api_error(
                            response.error.unwrap_or_else(|| "invalid_request".into()),
                            response.index,
                        ));
                    }
                    None => return Err(Error::InvalidResponse),
                }
            }
        })
        .await;
        match result {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => {
                if matches!(
                    error,
                    Error::Transport | Error::Io(_) | Error::InvalidResponse
                ) {
                    *guard = None;
                }
                Err(error)
            }
            Err(_) => {
                *guard = None;
                Err(Error::Timeout)
            }
        }
    }

    async fn call_with(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<OwnerAssertion>,
    ) -> Result<Json, Error> {
        if !protocol::management::validate_operation(operation) {
            return Err(Error::InvalidRequest);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut frame = RequestFrame::new(id, operation, body);
        if let Some(owner) = owner {
            frame = frame.with_owner(owner.challenge, &owner.signature);
        }
        self.exchange(frame, |_| Ok(()), |_| Ok(()), CALL_DEADLINE)
            .await
    }

    pub async fn call(&self, operation: &str, body: &[u8]) -> Result<Json, Error> {
        self.call_with(operation, body, None).await
    }

    pub async fn call_with_owner(
        &self,
        operation: &str,
        body: &[u8],
        challenge: [u8; 32],
        signature: &[u8],
    ) -> Result<Json, Error> {
        self.call_with(
            operation,
            body,
            Some(OwnerAssertion {
                challenge,
                signature: signature.to_vec(),
            }),
        )
        .await
    }

    pub async fn owner_status(&self) -> Result<Json, Error> {
        self.call("owner-status", &[]).await
    }

    pub async fn owner_challenge(
        &self,
        operation: &str,
        target: Option<[u8; 32]>,
        body: &[u8],
        session: Option<[u8; 32]>,
    ) -> Result<Challenge, Error> {
        let request = ChallengeRequest {
            operation: operation.to_owned(),
            target: target.map(|target| protocol::hex(&target)),
            args_sha256: protocol::hex(&protocol::owner::args_hash(body)),
            session: session.map(|session| protocol::hex(&session)),
        };
        let value = self
            .call("owner-challenge", &serde_json::to_vec(&request)?)
            .await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    /// Request a challenge, sign its canonical statement and submit the R2
    /// operation with the owner assertion.
    pub async fn call_owner(
        &self,
        operation: &str,
        body: &[u8],
        target: Option<[u8; 32]>,
        session: Option<[u8; 32]>,
        signer: &dyn OwnerSigner,
    ) -> Result<Json, Error> {
        let challenge = self
            .owner_challenge(operation, target, body, session)
            .await?;
        let statement = protocol::unhex_bytes(&challenge.statement, protocol::MAX_RECORD_BYTES)?;
        let signature = signer.sign(&statement)?;
        self.call_with_owner(
            operation,
            body,
            protocol::unhex(&challenge.challenge)?,
            &signature,
        )
        .await
    }

    /// List every Interpreter registration (all apps and states) including
    /// revoked-name tombstones.
    pub async fn interpreter_list(&self) -> Result<Json, Error> {
        self.call("interpreter-list", &[]).await
    }

    /// Describe one Interpreter registration by `provider_id` or `name`.
    pub async fn interpreter_describe(&self, request: &DescribeRequest) -> Result<Json, Error> {
        protocol::interpreter::validate_describe_request(request)
            .map_err(|_| Error::InvalidRequest)?;
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-describe", &bytes).await
    }

    /// Approve a pending Interpreter registration (R2; sign with `call_owner`
    /// when owner enforcement is on).
    pub async fn interpreter_approve(
        &self,
        request: &InterpreterApproveRequest,
    ) -> Result<Json, Error> {
        protocol::interpreter::validate_interpreter_approve_request(request)
            .map_err(|_| Error::InvalidRequest)?;
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-approve", &bytes).await
    }

    /// Revoke an Interpreter registration and create a name tombstone (R2).
    pub async fn interpreter_revoke(&self, provider_id: ProviderId) -> Result<Json, Error> {
        let bytes = serde_json::to_vec(&InterpreterRevokeRequest { provider_id })
            .map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-revoke", &bytes).await
    }

    /// List pending integrated connections.
    pub async fn connect_list(&self) -> Result<Json, Error> {
        self.call("connect-list", &[]).await
    }

    /// Approve or deny an integrated connection, including
    /// `expected_manifest_digests` for replaced names.
    pub async fn connect_approve(&self, approval: &ConnectionApproval) -> Result<Json, Error> {
        protocol::connect::validate_connection_approval(approval)
            .map_err(|_| Error::InvalidRequest)?;
        let bytes = serde_json::to_vec(approval).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-approve", &bytes).await
    }

    /// Consume an export stream. Each chunk is a sequence of JSON lines, the
    /// same record format the App API export used.
    pub async fn export_with(
        &self,
        owner: Option<OwnerAssertion>,
        mut consume: impl FnMut(Json) -> io::Result<()>,
    ) -> Result<(), Error> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut frame = RequestFrame::new(id, "export", &[]);
        if let Some(owner) = owner {
            frame = frame.with_owner(owner.challenge, &owner.signature);
        }
        let mut decoder = ExportRecords::default();
        let mut line = Vec::new();
        self.exchange(
            frame,
            |chunk| {
                let mut rest = chunk.as_slice();
                while !rest.is_empty() {
                    let newline = rest.iter().position(|byte| *byte == b'\n');
                    let length = newline.unwrap_or(rest.len());
                    if length > protocol::export::MAX_FRAME_BYTES - line.len() {
                        return Err(Error::InvalidResponse);
                    }
                    line.extend_from_slice(&rest[..length]);
                    if newline.is_some() {
                        decoder
                            .line(&line, &mut consume)
                            .map_err(|_| Error::InvalidResponse)?;
                        line.clear();
                        rest = &rest[length + 1..];
                    } else {
                        break;
                    }
                }
                Ok(())
            },
            |_| Ok(()),
            STREAM_DEADLINE,
        )
        .await?;
        decoder.finish(&line).map_err(|_| Error::InvalidResponse)?;
        Ok(())
    }

    pub async fn export(&self, consume: impl FnMut(Json) -> io::Result<()>) -> Result<(), Error> {
        self.export_with(None, consume).await
    }

    pub async fn export_signed(
        &self,
        challenge: [u8; 32],
        signature: Vec<u8>,
        consume: impl FnMut(Json) -> io::Result<()>,
    ) -> Result<(), Error> {
        self.export_with(
            Some(OwnerAssertion {
                challenge,
                signature,
            }),
            consume,
        )
        .await
    }

    /// Call an operation while receiving its `progress` frames. The final
    /// result is returned after the final `done` or `error` frame.
    pub async fn call_with_progress(
        &self,
        operation: &str,
        body: &[u8],
        on_progress: impl FnMut(Json) -> Result<(), Error>,
    ) -> Result<Json, Error> {
        if !protocol::management::validate_operation(operation) {
            return Err(Error::InvalidRequest);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = RequestFrame::new(id, operation, body);
        self.exchange(frame, |_| Ok(()), on_progress, CALL_DEADLINE)
            .await
    }

    /// Open a dedicated connection and subscribe to node change
    /// notifications. Closing/dropping the returned subscription closes the
    /// connection and the server removes the subscription.
    pub async fn subscribe_changes(&self) -> Result<ManagementSubscription, Error> {
        let id = 1u64;
        let body = serde_json::to_vec(&serde_json::json!({"topics":["changes"]}))
            .map_err(|_| Error::InvalidRequest)?;
        let mut connection = Connection::open(&self.transport).await?;
        connection
            .write_frame(&RequestFrame::new(id, "subscribe", &body))
            .await?;
        let response = timeout(CALL_DEADLINE, connection.read_frame())
            .await
            .map_err(|_| Error::Timeout)??;
        let Some(response) = response else {
            return Err(Error::Transport);
        };
        if response.id != id {
            return Err(Error::InvalidResponse);
        }
        match response.ok {
            Some(true) => {}
            Some(false) => {
                return Err(api_error(
                    response.error.unwrap_or_else(|| "invalid_request".into()),
                    response.index,
                ));
            }
            None => return Err(Error::InvalidResponse),
        }
        let (events, receiver) = tokio::sync::mpsc::channel(64);
        let task = tokio::spawn(async move {
            let mut connection = connection;
            loop {
                match connection.read_frame().await {
                    Ok(Some(frame)) if frame.id == id && frame.is_event() => {
                        let Some(body) = frame.body else { break };
                        if events.send(body).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(_)) => continue,
                    _ => break,
                }
            }
        });
        Ok(ManagementSubscription {
            events: receiver,
            task: task.abort_handle(),
        })
    }

    // ---- Typed helpers used by the CLI and TUI ----

    pub async fn get(&self, content: protocol::domain::ContentId) -> Result<Json, Error> {
        self.call("get", &content.0).await
    }

    pub async fn query(
        &self,
        condition: protocol::query::Condition,
        limit: u32,
    ) -> Result<Json, Error> {
        let request = protocol::query::encode_request(&protocol::query::QueryRequest::Start {
            condition,
            limit,
        })
        .map_err(|_| Error::InvalidRequest)?;
        self.call("query", &request).await
    }

    pub async fn query_next(
        &self,
        cursor: protocol::query::QueryCursor,
        limit: u32,
    ) -> Result<Json, Error> {
        let request =
            protocol::query::encode_request(&protocol::query::QueryRequest::Next { cursor, limit })
                .map_err(|_| Error::InvalidRequest)?;
        self.call("query", &request).await
    }

    pub async fn search(
        &self,
        text: &str,
        fields: Option<&[protocol::search::SearchField]>,
        condition: protocol::query::Condition,
        limit: u32,
    ) -> Result<Json, Error> {
        let request = protocol::search::encode_request(&protocol::search::SearchRequest::Start {
            text: text.to_owned(),
            fields: fields.map(<[protocol::search::SearchField]>::to_vec),
            condition,
            limit,
        })
        .map_err(|_| Error::InvalidRequest)?;
        self.call("search", &request).await
    }

    pub async fn search_next(
        &self,
        cursor: protocol::search::SearchCursor,
        limit: u32,
    ) -> Result<Json, Error> {
        let request = protocol::search::encode_request(&protocol::search::SearchRequest::Next {
            cursor,
            limit,
        })
        .map_err(|_| Error::InvalidRequest)?;
        self.call("search", &request).await
    }

    /// Decode the management conflict view returned by `inspect`.
    pub async fn inspect(
        &self,
        content: protocol::domain::ContentId,
    ) -> Result<protocol::ConflictView, Error> {
        let value = self.call("inspect", &content.0).await?;
        protocol::decode_conflict_view(&value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn sync_status(
        &self,
        update: Option<protocol::domain::UpdateId>,
    ) -> Result<protocol::sync_status::SyncStatus, Error> {
        let body = update.as_ref().map_or(&[][..], |id| id.0.as_slice());
        serde_json::from_value(self.call("sync-status", body).await?)
            .map_err(|_| Error::InvalidResponse)
    }

    pub async fn save(&self, request: &protocol::SaveRequest) -> Result<Json, Error> {
        let bytes = protocol::encode_save_request(request).map_err(|_| Error::InvalidRequest)?;
        self.call("save", &bytes).await
    }

    pub async fn merge_input(
        &self,
        request: protocol::resolution::MergeInputRequest,
    ) -> Result<protocol::resolution::MergeInput, Error> {
        let bytes = request.encode().map_err(|_| Error::InvalidRequest)?;
        let response = self.call("merge-input", &bytes).await?;
        serde_json::from_value(response).map_err(|_| Error::InvalidResponse)
    }

    /// Prepare an editable proposal. A subsequent explicit Resolve saves it.
    pub async fn merge_plan(
        &self,
        request: protocol::resolution::MergeInputRequest,
    ) -> Result<protocol::resolution::MergePlan, Error> {
        use protocol::resolution::{MergeInput, MergePart, MergePlan};
        if !matches!(request.part, MergePart::Base(_)) {
            return Err(Error::InvalidRequest);
        }
        let (base_version, base) = match self.merge_input(request.clone()).await? {
            MergeInput::Body { version, text } => (version, text),
            MergeInput::ChooseBase { versions } => return Ok(MergePlan::ChooseBase { versions }),
            MergeInput::NoBase => return Ok(MergePlan::NoBase),
        };
        let (left, right) = tokio::try_join!(
            self.merge_input(protocol::resolution::MergeInputRequest {
                part: MergePart::Left,
                ..request.clone()
            }),
            self.merge_input(protocol::resolution::MergeInputRequest {
                part: MergePart::Right,
                ..request.clone()
            }),
        )?;
        let (MergeInput::Body { text: left, .. }, MergeInput::Body { text: right, .. }) =
            (left, right)
        else {
            return Err(Error::InvalidResponse);
        };
        tokio::task::spawn_blocking(move || {
            let (text, has_conflicts) = match diffy::merge(&base, &left, &right) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            MergePlan::Proposed {
                base_version,
                text,
                has_conflicts,
            }
        })
        .await
        .map_err(|_| Error::InvalidResponse)
    }
}

#[derive(Default)]
struct ExportRecords {
    header: bool,
    ended: bool,
    count: u64,
}

impl ExportRecords {
    fn finish(&self, partial_line: &[u8]) -> Result<(), ()> {
        if self.ended && partial_line.is_empty() {
            Ok(())
        } else {
            Err(())
        }
    }

    fn line(
        &mut self,
        bytes: &[u8],
        consume: &mut impl FnMut(Json) -> io::Result<()>,
    ) -> Result<(), ()> {
        if self.ended {
            return Err(());
        }
        let record = protocol::decode_app_json(bytes).map_err(|_| ())?;
        match record["type"].as_str() {
            Some("header")
                if !self.header
                    && record["format"] == protocol::export::FORMAT
                    && record["version"].as_u64() == Some(protocol::export::VERSION.into())
                    && record["scope"] == protocol::export::SCOPE =>
            {
                self.header = true;
            }
            Some("end") if self.header && record["records"].as_u64() == Some(self.count) => {
                self.ended = true;
                return Ok(());
            }
            Some(
                "content" | "body" | "field" | "candidate" | "existence_head" | "deletion"
                | "original_chunk" | "original_missing",
            ) if self.header => {
                self.count = self.count.checked_add(1).ok_or(())?;
            }
            _ => return Err(()),
        }
        consume(record).map_err(|_| ())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_decoder_requires_header_end_and_clean_eof() {
        let header = serde_json::json!({
            "type":"header","format":protocol::export::FORMAT,
            "version":protocol::export::VERSION,"scope":protocol::export::SCOPE
        });
        let mut decoder = ExportRecords::default();
        let mut consume = |_| Ok(());
        decoder
            .line(&serde_json::to_vec(&header).unwrap(), &mut consume)
            .unwrap();
        decoder
            .line(br#"{"type":"content"}"#, &mut consume)
            .unwrap();
        assert!(decoder.finish(&[]).is_err());
        decoder
            .line(br#"{"type":"end","records":1}"#, &mut consume)
            .unwrap();
        assert!(decoder.finish(&[]).is_ok());
    }

    #[test]
    fn error_codes_map_to_http_like_statuses() {
        let error = api_error("forbidden".into(), None);
        assert_eq!(error.status(), Some(403));
        let error = api_error("owner_challenge_used".into(), Some(2));
        let api = error.api().unwrap();
        assert_eq!(api.status, 409);
        assert_eq!(api.index, Some(2));
    }

    #[test]
    fn interpreter_v2_contract_codes_map_to_contract_statuses() {
        for (code, status) in [
            ("invalid_request", 400),
            ("unauthenticated", 401),
            ("forbidden", 403),
            ("not_found", 404),
            ("interpreter_name_conflict", 409),
            ("interpreter_mismatch", 409),
            ("interpreter_not_approved", 409),
            ("invocation_id_conflict", 409),
            ("interpreter_cancelled", 409),
            ("interpreter_input_too_large", 413),
            ("interpreter_capacity", 429),
            ("interpreter_invalid_response", 502),
            ("interpreter_unavailable", 503),
            ("interpreter_buffer_exhausted", 503),
            ("interpreter_timeout", 504),
        ] {
            assert_eq!(status_for_code(code), status, "{code}");
        }
    }
}
