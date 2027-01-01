//! Native signed-HTTPS peer v2 entry (server) and outbound URL transport.
//!
//! TLS here is ordinary WebPKI server authentication; the node signature over
//! the canonical frame proves the pinned Harmion identity. Redirects are never
//! followed: the client only accepts a 200 response bound to its live attempt.
use crate::{ConnectionLimits, Error, SharedStore, tls::TlsIdentity, transport};
use bytes::Bytes;

use harmion_node::{
    application::Host as _,
    https_peer::{self, ChallengeStore, Config, ExchangeOutcome, request_class},
    identity::KnownIdentity,
    membership::{self, Peer, PeerKey},
    membership_state::{self, MembershipSigner},
    storage::{Identity, Store},
};
use harmion_protocol::{
    PeerCommand, PeerReply, PeerRequest, decode_peer_response, encode_peer_request,
    encode_peer_response,
    https_peer::{
        Body, CHALLENGE_PATH, Commitment, Common, EXCHANGE_PATH, ErrorCode, ExchangeContext, Frame,
        MAX_FRAME_BYTES, Nonce, PayloadClass, ResponseResult, validate_origin,
    },
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, StatusCode, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const DEADLINE: Duration = Duration::from_secs(45);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECTION_LIFETIME: Duration = Duration::from_secs(600);
const CONNECTION_LIMIT: usize = 128;
const REQUEST_LIMIT: usize = 16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONTENT_TYPE: &str = "application/vnd.harmion.https-peer-v2";

/// Default bounds for signed-HTTPS peer connections: a 45-second per-exchange
/// deadline, a 60-second idle gap, and a 10-minute lifetime cap well above the
/// 60-second round budget.
pub const LIMITS: ConnectionLimits = ConnectionLimits {
    exchange: DEADLINE,
    idle: IDLE_TIMEOUT,
    lifetime: CONNECTION_LIFETIME,
};

fn random_nonce() -> Result<Nonce, harmion_node::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| harmion_node::Error::Entropy(error.to_string()))?;
    Ok(bytes)
}

fn authority(origin: &str) -> Result<String, Error> {
    let parsed = url::Url::parse(origin).map_err(transport)?;
    let host = parsed.host_str().ok_or(Error::InvalidResponse)?;
    Ok(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn response(status: StatusCode, bytes: impl Into<Bytes>) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("content-type", CONTENT_TYPE)
        .header("cache-control", "no-store")
        .body(Full::new(bytes.into()))
        .expect("static headers")
}

fn generic(status: StatusCode) -> Response<Full<Bytes>> {
    response(status, Bytes::new())
}

fn status_for(error: &Error) -> StatusCode {
    match error {
        Error::Node(harmion_node::Error::ClockReversal) => StatusCode::SERVICE_UNAVAILABLE,
        Error::Node(harmion_node::Error::Storage(_) | harmion_node::Error::CorruptLog) => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        Error::Node(harmion_node::Error::InvalidRequest) => StatusCode::BAD_REQUEST,
        _ => StatusCode::BAD_REQUEST,
    }
}

/// Authenticated peer entry. Serves only the two fixed routes; any other path,
/// query, Origin header or body over the route's bound is rejected without state.
///
/// The SQLite adapter commits challenge consumption in its own transaction
/// (`synchronous=FULL`) before the node handler runs, and commits the node
/// handler's transaction before the signed response is built.
pub async fn serve<S: Store + ChallengeStore + Send + 'static>(
    listener: TcpListener,
    identity: Arc<TlsIdentity>,
    store: SharedStore<S>,
    signer: Arc<MembershipSigner>,
    config: Config,
    stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    serve_with_limits(listener, identity, store, signer, config, stop, LIMITS).await
}

/// Signed-HTTPS peer server with explicit connection bounds. Production uses
/// [`LIMITS`]; tests use shorter bounds to exercise reuse, idle closure and
/// lifetime caps.
pub async fn serve_with_limits<S: Store + ChallengeStore + Send + 'static>(
    listener: TcpListener,
    identity: Arc<TlsIdentity>,
    store: SharedStore<S>,
    signer: Arc<MembershipSigner>,
    config: Config,
    mut stop: watch::Receiver<bool>,
    limits: ConnectionLimits,
) -> Result<(), Error> {
    let accepted_host = authority(&config.origin)?;
    let acceptor = TlsAcceptor::from(Arc::new(identity.app_server_config()?));
    let slots = Arc::new(Semaphore::new(CONNECTION_LIMIT));
    let request_slots = Arc::new(Semaphore::new(REQUEST_LIMIT));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let (tcp, _) = tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    return Ok(());
                }
                continue;
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept() => accepted?,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::warn!(
                service = "signed peer HTTPS",
                limit = CONNECTION_LIMIT,
                "connection limit reached; dropping connection"
            );
            continue;
        };
        let (store, signer, config, accepted_host) = (
            store.clone(),
            signer.clone(),
            config.clone(),
            accepted_host.clone(),
        );
        let acceptor = acceptor.clone();
        let request_slots = request_slots.clone();
        connections.spawn(async move {
            let _permit = permit;
            // The lifetime bounds the whole connection; each exchange and the
            // idle gap between exchanges have their own limits.
            let result = timeout(limits.lifetime, async {
                let tls = timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp))
                    .await
                    .map_err(|_| Error::Timeout)?
                    .map_err(transport)?;
                let service = service_fn(move |request| {
                    let store = store.clone();
                    let signer = signer.clone();
                    let config = config.clone();
                    let accepted_host = accepted_host.clone();
                    let request_slots = request_slots.clone();
                    async move {
                        match timeout(
                            limits.exchange,
                            respond(store, signer, config, accepted_host, request_slots, request),
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(_) => {
                                crate::log_peer_rejection(
                                    "signed peer HTTPS",
                                    None,
                                    StatusCode::GATEWAY_TIMEOUT,
                                    "peer exchange timed out",
                                );
                                Ok(generic(StatusCode::GATEWAY_TIMEOUT))
                            }
                        }
                    }
                });
                hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    // Also enforces the idle gap between keep-alive requests.
                    .header_read_timeout(limits.idle)
                    .max_headers(32)
                    .max_buf_size(16 * 1024)
                    .serve_connection(TokioIo::new(tls), service)
                    .await
                    .map_err(transport)
            })
            .await;
            crate::trace_connection("signed peer HTTPS", result);
        });
    }
}

async fn respond<S: Store + ChallengeStore + Send + 'static>(
    store: SharedStore<S>,
    signer: Arc<MembershipSigner>,
    config: Config,
    accepted_host: String,
    request_slots: Arc<Semaphore>,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let path = request.uri().path().to_owned();
    if request.method() != hyper::Method::POST
        || (path != CHALLENGE_PATH && path != EXCHANGE_PATH)
        || request.uri().query().is_some()
        || request.headers().contains_key("origin")
        || !crate::peer::single_host(request.headers(), &accepted_host)
    {
        crate::log_peer_rejection(
            "signed peer HTTPS",
            None,
            StatusCode::BAD_REQUEST,
            "invalid request",
        );
        return Ok(generic(StatusCode::BAD_REQUEST));
    }
    let Ok(_request_permit) = request_slots.try_acquire_owned() else {
        crate::log_peer_rejection(
            "signed peer HTTPS",
            None,
            StatusCode::SERVICE_UNAVAILABLE,
            "peer capacity",
        );
        return Ok(generic(StatusCode::SERVICE_UNAVAILABLE));
    };
    let limit = if path == CHALLENGE_PATH {
        harmion_protocol::https_peer::MAX_METADATA_BYTES
    } else {
        MAX_FRAME_BYTES
    };
    let body = match Limited::new(request.into_body(), limit).collect().await {
        Ok(body) => body.to_bytes(),
        Err(_) => {
            crate::log_peer_rejection(
                "signed peer HTTPS",
                None,
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid body",
            );
            return Ok(generic(StatusCode::PAYLOAD_TOO_LARGE));
        }
    };
    let frame = match Frame::decode(&body) {
        Ok(frame) => frame,
        Err(_) => {
            crate::log_peer_rejection(
                "signed peer HTTPS",
                None,
                StatusCode::BAD_REQUEST,
                "invalid frame",
            );
            return Ok(generic(StatusCode::BAD_REQUEST));
        }
    };
    let local: Identity = match store.run(|s| s.transaction(|tx| Ok(tx.identity()))).await {
        Ok(local) => local,
        Err(_) => {
            crate::log_peer_rejection(
                "signed peer HTTPS",
                None,
                StatusCode::SERVICE_UNAVAILABLE,
                "local identity unavailable",
            );
            return Ok(generic(StatusCode::SERVICE_UNAVAILABLE));
        }
    };
    if https_peer::check_common(&frame, local, &config.origin).is_err() {
        crate::log_peer_rejection(
            "signed peer HTTPS",
            None,
            StatusCode::BAD_REQUEST,
            "invalid peer common header",
        );
        return Ok(generic(StatusCode::BAD_REQUEST));
    }
    let requester = frame.common.sender;
    // Resolve the durable pin before trusting anything in the frame.
    let pin: Option<KnownIdentity> = match store
        .run(move |s| s.transaction(|tx| tx.known_peer_identity(requester)))
        .await
    {
        Ok(pin) => pin,
        Err(_) => {
            crate::log_peer_rejection(
                "signed peer HTTPS",
                Some(&requester),
                StatusCode::SERVICE_UNAVAILABLE,
                "peer pin lookup failed",
            );
            return Ok(generic(StatusCode::SERVICE_UNAVAILABLE));
        }
    };
    let Some(pin) = pin else {
        crate::log_peer_rejection(
            "signed peer HTTPS",
            Some(&requester),
            StatusCode::FORBIDDEN,
            "unknown peer",
        );
        return Ok(generic(StatusCode::FORBIDDEN));
    };
    if https_peer::verify_frame(&frame, &pin.signing_key).is_err() {
        crate::log_peer_rejection(
            "signed peer HTTPS",
            Some(&requester),
            StatusCode::FORBIDDEN,
            "peer signature invalid",
        );
        return Ok(generic(StatusCode::FORBIDDEN));
    }
    // Preliminary class authorization: data needs both peers currently Active.
    // The node handler rechecks this in its own accept transaction.
    if matches!(request_class(&frame), Ok(PayloadClass::Data)) {
        let checked = store
            .run(move |s| {
                s.transaction(|tx| membership_state::active_member(tx, requester).map(|_| ()))
            })
            .await;
        if let Err(error) = checked {
            let status = match error {
                Error::Node(harmion_node::Error::PeerRetired) => StatusCode::FORBIDDEN,
                Error::Node(
                    harmion_node::Error::Unauthenticated
                    | harmion_node::Error::MembershipConflict
                    | harmion_node::Error::IdentityMismatch,
                ) => StatusCode::FORBIDDEN,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            crate::log_peer_rejection(
                "signed peer HTTPS",
                Some(&requester),
                status,
                "peer membership check failed",
            );
            return Ok(generic(status));
        }
    }
    let now = crate::SystemHost.now_micros();
    let session = https_peer::Session {
        signer: &signer,
        config: &config,
        local,
        requester,
        now,
    };
    let outcome = if path == CHALLENGE_PATH {
        let signer = signer.clone();
        let config = config.clone();
        let frame = frame.clone();
        match store
            .run_challenge(move |s| {
                let session = https_peer::Session {
                    signer: &signer,
                    config: &config,
                    local,
                    requester,
                    now,
                };
                https_peer::issue_challenge(s, &session, &frame, &mut random_nonce)
            })
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                let status = status_for(&error);
                crate::log_peer_rejection(
                    "signed peer HTTPS",
                    Some(&requester),
                    status,
                    "challenge issue failed",
                );
                return Ok(generic(status));
            }
        }
    } else {
        let begin = {
            let signer = signer.clone();
            let config = config.clone();
            let frame = frame.clone();
            store
                .run_challenge(move |s| {
                    let session = https_peer::Session {
                        signer: &signer,
                        config: &config,
                        local,
                        requester,
                        now,
                    };
                    https_peer::begin_exchange(s, &session, &frame, &mut random_nonce)
                })
                .await
        };
        let consumed = match begin {
            Ok(ExchangeOutcome::Rejected(rejected)) => {
                let status = StatusCode::from_u16(rejected.http_status())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                crate::log_peer_rejection(
                    "signed peer HTTPS",
                    Some(&requester),
                    status,
                    "signed exchange rejected",
                );
                let bytes = rejected.encode().unwrap_or_default();
                return Ok(response(status, Bytes::from(bytes)));
            }
            Ok(ExchangeOutcome::Consumed(consumed)) => consumed,
            Err(error) => {
                let status = status_for(&error);
                crate::log_peer_rejection(
                    "signed peer HTTPS",
                    Some(&requester),
                    status,
                    "exchange begin failed",
                );
                return Ok(generic(status));
            }
        };
        let key = PeerKey::SignedHttps(pin.signing_key);
        let request = consumed.request.clone();
        let node = request.node;
        let synced = crate::peer::is_sync_command(&request.command);
        let handled = store
            .run_notifying(true, move |s| {
                membership::handle(s, &key, &request)
                    .and_then(|reply| Ok(encode_peer_response(&reply)?))
            })
            .await
            .map_err(|error| match error {
                Error::Node(error) => error,
                other => harmion_node::Error::Storage(other.to_string()),
            });
        if handled.is_ok() && synced {
            store.note_peer_seen(node);
        }
        match https_peer::complete_exchange(&session, &consumed, handled) {
            Ok(outcome) => outcome,
            Err(_) => {
                crate::log_peer_rejection(
                    "signed peer HTTPS",
                    Some(&requester),
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "exchange response failed",
                );
                return Ok(generic(StatusCode::INTERNAL_SERVER_ERROR));
            }
        }
    };
    let status =
        StatusCode::from_u16(outcome.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let bytes = match outcome.encode() {
        Ok(bytes) => bytes,
        Err(_) => {
            crate::log_peer_rejection(
                "signed peer HTTPS",
                Some(&requester),
                StatusCode::INTERNAL_SERVER_ERROR,
                "response encode failed",
            );
            return Ok(generic(StatusCode::INTERNAL_SERVER_ERROR));
        }
    };
    crate::log_peer_rejection(
        "signed peer HTTPS",
        Some(&requester),
        status,
        "signed exchange rejected",
    );
    Ok(finish(status, bytes))
}

fn finish(status: StatusCode, bytes: Vec<u8>) -> Response<Full<Bytes>> {
    response(status, Bytes::from(bytes))
}

type ConfigKey = (String, Vec<Vec<u8>>);

/// Trust anchors are owner configuration, so one built `ClientConfig` can serve
/// every round against the same origin and root set. Bounded to keep a
/// long-lived host from accumulating stale root sets.
static CLIENT_CONFIGS: Mutex<Vec<(ConfigKey, Arc<ClientConfig>)>> = Mutex::new(Vec::new());

fn client_config(origin: &str, extra_roots: &[Vec<u8>]) -> Result<Arc<ClientConfig>, Error> {
    let key = (origin.to_owned(), extra_roots.to_vec());
    {
        let cache = CLIENT_CONFIGS
            .lock()
            .map_err(|_| Error::Transport("client config cache poisoned".into()))?;
        if let Some((_, config)) = cache.iter().find(|(cached, _)| cached == &key) {
            return Ok(config.clone());
        }
    }
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for der in extra_roots {
        roots
            .add(CertificateDer::from(der.clone()))
            .map_err(transport)?;
    }
    let config = Arc::new(
        ClientConfig::builder_with_provider(crate::crypto_provider().into())
            .with_safe_default_protocol_versions()
            .map_err(transport)?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let mut cache = CLIENT_CONFIGS
        .lock()
        .map_err(|_| Error::Transport("client config cache poisoned".into()))?;
    if let Some((_, existing)) = cache.iter().find(|(cached, _)| cached == &key) {
        return Ok(existing.clone());
    }
    if cache.len() >= 8 {
        cache.remove(0);
    }
    cache.push((key, config.clone()));
    Ok(config)
}

/// Outbound signed-HTTPS transport to one owner-approved origin.
#[derive(Clone)]
pub struct SignedHttpsClient {
    origin: String,
    authority: String,
    server_name: rustls::pki_types::ServerName<'static>,
    port: u16,
    signer: Arc<MembershipSigner>,
    config: Arc<ClientConfig>,
}

impl SignedHttpsClient {
    /// `extra_roots` are additional owner-supplied trust anchors for ordinary
    /// full WebPKI validation (for example a private CA). They never disable
    /// chain, hostname, expiry or server-auth checks.
    pub fn new(
        origin: String,
        signer: Arc<MembershipSigner>,
        extra_roots: &[Vec<u8>],
    ) -> Result<Self, Error> {
        validate_origin(&origin)?;
        let parsed = url::Url::parse(&origin).map_err(transport)?;
        let host = parsed.host_str().ok_or(Error::InvalidResponse)?.to_owned();
        let port = parsed
            .port_or_known_default()
            .ok_or(Error::InvalidResponse)?;
        let config = client_config(&origin, extra_roots)?;
        let server_name = host.clone().try_into().map_err(transport)?;
        Ok(Self {
            authority: authority(&origin)?,
            origin,
            server_name,
            port,
            signer,
            config,
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    async fn connect(&self) -> Result<ClientConnection, Error> {
        let host = self.server_name.to_str().into_owned();
        let tcp = TcpStream::connect((host.as_ref(), self.port)).await?;
        let tls = TlsConnector::from(self.config.clone())
            .connect(self.server_name.clone(), tcp)
            .await
            .map_err(transport)?;
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(transport)?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(ClientConnection { sender, task })
    }

    /// POST on the session's keep-alive connection. A reused connection that
    /// was closed while idle is reconnected once only when the request is safe
    /// to repeat (a challenge request); an exchange is never resent blindly
    /// because its outcome may be unknown.
    async fn post(
        &self,
        connection: &mut Option<ClientConnection>,
        path: &str,
        body: &[u8],
        repeat_if_stale: bool,
    ) -> Result<(StatusCode, Bytes), Error> {
        let mut retried_stale = false;
        loop {
            let reused = match connection.as_ref() {
                Some(connection) if connection.usable() => true,
                Some(_) => {
                    *connection = None;
                    false
                }
                None => false,
            };
            if connection.is_none() {
                *connection = Some(self.connect().await?);
            }
            let request = Request::post(path)
                .header("host", &self.authority)
                .header("content-type", CONTENT_TYPE)
                .body(Full::new(Bytes::from(body.to_vec())))
                .map_err(transport)?;
            let attempt = async {
                let sender = &mut connection.as_mut().expect("connection established").sender;
                let response = sender
                    .try_send_request(request)
                    .await
                    .map_err(|error| (error.message().is_some(), transport(error.into_error())))?;
                let status = response.status();
                let body = Limited::new(response.into_body(), MAX_FRAME_BYTES)
                    .collect()
                    .await
                    .map_err(|error| (false, transport(error)))?
                    .to_bytes();
                Ok::<_, (bool, Error)>((status, body))
            }
            .await;
            match attempt {
                Ok(result) => return Ok(result),
                Err((unsent, error)) => {
                    *connection = None;
                    // Only a message that was never serialized onto the stale
                    // connection may be resent. A request whose result is
                    // unknown after transmission is never repeated.
                    if reused && unsent && repeat_if_stale && !retried_stale {
                        retried_stale = true;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }

    /// Challenge first, verify the server proof, then upload the exchange. Only
    /// the exact live attempt's signed response advances a caller.
    pub async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        let mut session = SignedHttpsSession::new(self.clone(), local, peer)?;
        session.run(command).await
    }
}

/// One reusable HTTP/1.1 connection. Dropping it aborts the connection task,
/// closing the TLS socket at the end of the round.
struct ClientConnection {
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    task: tokio::task::JoinHandle<()>,
}

impl ClientConnection {
    fn usable(&self) -> bool {
        !self.sender.is_closed() && self.sender.is_ready()
    }
}

impl Drop for ClientConnection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Connection-reuse scope for one synchronization round against one signed
/// HTTPS peer. The client configuration is shared, but the connection and
/// credentials are bound to that peer's origin and node identity.
pub struct SignedHttpsSession {
    client: SignedHttpsClient,
    local: Identity,
    peer: Peer,
    server_key: [u8; 32],
    connection: Option<ClientConnection>,
    limits: ConnectionLimits,
}

impl SignedHttpsSession {
    pub fn new(client: SignedHttpsClient, local: Identity, peer: &Peer) -> Result<Self, Error> {
        Self::with_limits(client, local, peer, LIMITS)
    }

    /// Session with explicit bounds. The connection itself is not subject to a
    /// fixed lifetime; `exchange` bounds each exchange.
    pub fn with_limits(
        client: SignedHttpsClient,
        local: Identity,
        peer: &Peer,
        limits: ConnectionLimits,
    ) -> Result<Self, Error> {
        let PeerKey::SignedHttps(server_key) = &peer.key else {
            return Err(Error::Node(harmion_node::Error::IdentityMismatch));
        };
        if peer.endpoint != client.origin || peer.node == local.node {
            return Err(Error::Node(harmion_node::Error::IdentityMismatch));
        }
        Ok(Self {
            client,
            local,
            peer: peer.clone(),
            server_key: *server_key,
            connection: None,
            limits,
        })
    }

    async fn exchange_command(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        let local = self.local;
        let peer = &self.peer;
        let server_key = self.server_key;
        let origin = self.client.origin.clone();
        let request = encode_peer_request(&PeerRequest {
            cluster: local.cluster,
            node: local.node,
            command: command.clone(),
        })?;
        let commitment = Commitment::from_request(&request)?;
        let nonce = random_nonce()?;
        let common = Common {
            cluster: local.cluster,
            sender: local.node,
            audience: peer.node,
            origin: origin.clone(),
        };
        let expected = Common {
            cluster: local.cluster,
            sender: peer.node,
            audience: local.node,
            origin: origin.clone(),
        };
        let challenge_request =
            self.client
                .signer
                .sign_challenge_request(common.clone(), nonce, commitment.clone())?;
        let (status, body) = self
            .client
            .post(
                &mut self.connection,
                CHALLENGE_PATH,
                &challenge_request.encode()?,
                true,
            )
            .await?;
        // A challenge-route error is signed but never a success.
        if status != StatusCode::OK {
            let frame = Frame::decode(&body).map_err(|_| Error::InvalidResponse)?;
            https_peer::verify_frame(&frame, &server_key).map_err(|_| Error::InvalidResponse)?;
            if frame.common != expected {
                return Err(Error::InvalidResponse);
            }
            let Body::ChallengeError {
                challenge_request_hash,
                client_nonce,
                error,
            } = &frame.body
            else {
                return Err(Error::InvalidResponse);
            };
            // Bound to this live challenge attempt: a signed Capacity frame
            // from another attempt or request is a replay and is rejected.
            if *challenge_request_hash != challenge_request.hash()? || *client_nonce != nonce {
                return Err(Error::InvalidResponse);
            }
            if error.code == ErrorCode::Capacity {
                return Err(Error::Capacity {
                    retry_after_ms: error.retry_after_ms,
                });
            }
            return Err(Error::InvalidResponse);
        }
        let challenge = Frame::decode(&body)?;
        https_peer::verify_frame(&challenge, &server_key)
            .map_err(|_| Error::Node(harmion_node::Error::InvalidSignature))?;
        if challenge.common != expected {
            return Err(Error::InvalidResponse);
        }
        let Body::Challenge {
            challenge_request_hash,
            client_nonce,
            generation,
            challenge_nonce,
            ttl_ms,
            commitment: echoed,
        } = &challenge.body
        else {
            return Err(Error::InvalidResponse);
        };
        if *ttl_ms == 0
            || *challenge_request_hash != challenge_request.hash()?
            || *client_nonce != nonce
            || *echoed != commitment
        {
            return Err(Error::InvalidResponse);
        }
        let context = ExchangeContext {
            challenge_request_hash: *challenge_request_hash,
            challenge_hash: challenge.hash()?,
            client_nonce: nonce,
            generation: *generation,
            challenge_nonce: *challenge_nonce,
        };
        let class = match &command {
            PeerCommand::MembershipStatus
            | PeerCommand::MembershipCursor { .. }
            | PeerCommand::MembershipPage { .. }
            | PeerCommand::MembershipAccept(_) => PayloadClass::Evidence,
            _ => PayloadClass::Data,
        };
        let exchange = self
            .client
            .signer
            .sign_exchange(common, context.clone(), class, request)?;
        let exchange_hash = exchange.hash()?;
        let (status, body) = self
            .client
            .post(
                &mut self.connection,
                EXCHANGE_PATH,
                &exchange.encode()?,
                false,
            )
            .await?;
        let frame = Frame::decode(&body).map_err(|_| Error::InvalidResponse)?;
        https_peer::verify_frame(&frame, &server_key)
            .map_err(|_| Error::Node(harmion_node::Error::InvalidSignature))?;
        if frame.common != expected {
            return Err(Error::InvalidResponse);
        }
        let Body::Response {
            context: bound,
            result,
        } = &frame.body
        else {
            return Err(Error::InvalidResponse);
        };
        let expected_status = match result {
            ResponseResult::Peer(_) => 200,
            ResponseResult::Error(error) => error.code.http_status(),
        };
        if bound.exchange_hash != exchange_hash
            || bound.challenge_hash != context.challenge_hash
            || bound.client_nonce != nonce
            || bound.generation != context.generation
            || bound.challenge_nonce != context.challenge_nonce
            || status.as_u16() != expected_status
        {
            return Err(Error::InvalidResponse);
        }
        match result {
            ResponseResult::Peer(bytes) => {
                let reply = decode_peer_response(bytes)?;
                if reply.cluster != local.cluster || reply.node != peer.node {
                    return Err(Error::InvalidResponse);
                }
                if let PeerReply::Rejected { update_id, reason } = reply.reply {
                    return Err(Error::RemoteRejected { update_id, reason });
                }
                Ok(reply.reply)
            }
            ResponseResult::Error(error) => Err(match error.code {
                ErrorCode::NotAuthorized => Error::Node(harmion_node::Error::Unauthenticated),
                ErrorCode::ChallengeUnavailable | ErrorCode::BindingMismatch => {
                    Error::InvalidResponse
                }
                ErrorCode::Capacity => Error::Capacity {
                    retry_after_ms: error.retry_after_ms,
                },
                _ => Error::Transport(format!("signed peer error {:?}", error.code)),
            }),
        }
    }

    async fn run(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        match timeout(self.limits.exchange, self.exchange_command(command)).await {
            Ok(result) => result,
            Err(_) => {
                // A timed-out exchange leaves the connection in an unknown
                // state; discard it instead of reusing it for the next one.
                self.connection = None;
                Err(Error::Timeout)
            }
        }
    }
}

impl crate::sync::PeerSession for SignedHttpsSession {
    fn exchange(
        &mut self,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send {
        self.run(command)
    }
}
