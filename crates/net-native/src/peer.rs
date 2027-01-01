//! Bounded HTTPS peer transport and fixed-high bidirectional sync rounds.
use crate::{
    ConnectionLimits, Error, SharedStore,
    tls::{SERVER_NAME, TlsIdentity},
    transport,
};
use bytes::Bytes;
use harmion_domain::NodeId;
use harmion_node::{
    membership::{self, Peer},
    storage::{Identity, Store},
};
use harmion_protocol::*;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, StatusCode, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{convert::Infallible, future::Future, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

/// Validate host-specific routing and certificate syntax before persisting approval.
pub async fn approve<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    actor: impl Into<harmion_node::access::Actor>,
    now: i64,
    cluster: harmion_domain::ClusterId,
    peer: Peer,
) -> Result<(), Error> {
    let actor = actor.into();
    validate_binding(&peer)?;
    store
        .run(move |s| membership::approve(s, now, actor.clone(), cluster, peer))
        .await
}

pub fn validate_binding(peer: &Peer) -> Result<(), Error> {
    match &peer.key {
        membership::PeerKey::TlsCertificate(certificate) => {
            crate::tls::validate_certificate(certificate)?;
            peer.endpoint.parse::<SocketAddr>().map_err(transport)?;
        }
        membership::PeerKey::Iroh(key) => {
            iroh::EndpointId::from_bytes(key).map_err(transport)?;
            if !peer.endpoint.is_empty() {
                peer.endpoint.parse::<iroh::RelayUrl>().map_err(transport)?;
            }
        }
        membership::PeerKey::SignedHttps(_) => {
            harmion_protocol::https_peer::validate_origin(&peer.endpoint)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_membership_page(
    page: &Page<harmion_protocol::membership::Certificate>,
) -> Result<(), Error> {
    for entry in &page.entries {
        if let harmion_protocol::membership::Action::Admit(member) =
            &entry.record.statement().action
        {
            validate_binding(&harmion_node::membership_state::as_peer(member))?;
        }
    }
    Ok(())
}

const DEADLINE: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECTION_LIFETIME: Duration = Duration::from_secs(600);
const CONNECTION_LIMIT: usize = 128;
const REQUEST_LIMIT: usize = 16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
type Body = Full<Bytes>;

/// Default bounds for peer TLS connections: a 15-second per-exchange deadline,
/// a 30-second idle gap between exchanges, and a 10-minute lifetime cap well
/// above the 60-second round budget.
pub const LIMITS: ConnectionLimits = ConnectionLimits {
    exchange: DEADLINE,
    idle: IDLE_TIMEOUT,
    lifetime: CONNECTION_LIFETIME,
};

pub async fn serve<S: Store + Send + 'static>(
    listener: TcpListener,
    store: SharedStore<S>,
    identity: Arc<TlsIdentity>,
    stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    serve_with_limits(listener, store, identity, stop, LIMITS).await
}

/// Peer TLS server with explicit connection bounds. Production uses [`LIMITS`];
/// tests use shorter bounds to exercise reuse, idle closure and lifetime caps.
pub async fn serve_with_limits<S: Store + Send + 'static>(
    listener: TcpListener,
    store: SharedStore<S>,
    identity: Arc<TlsIdentity>,
    mut stop: watch::Receiver<bool>,
    limits: ConnectionLimits,
) -> Result<(), Error> {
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
                service = "peer HTTPS",
                limit = CONNECTION_LIMIT,
                "connection limit reached; dropping connection"
            );
            continue;
        };
        let store = store.clone();
        let identity = identity.clone();
        let request_slots = request_slots.clone();
        connections.spawn(async move {
            let _permit = permit;
            // The lifetime bounds the whole connection; individual exchanges
            // and idle gaps have their own limits below.
            let result = timeout(limits.lifetime, async {
                let peers = store.run(|s| s.transaction(|tx| tx.peers())).await?;
                let config = identity.peer_server_config(&peers)?;
                let tls = timeout(
                    HANDSHAKE_TIMEOUT,
                    TlsAcceptor::from(Arc::new(config)).accept(tcp),
                )
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(transport)?;
                let certificate = tls
                    .get_ref()
                    .1
                    .peer_certificates()
                    .and_then(|chain| chain.first())
                    .ok_or(Error::InvalidResponse)?
                    .to_vec();
                let service = service_fn(move |request| {
                    let store = store.clone();
                    let certificate = certificate.clone();
                    let request_slots = request_slots.clone();
                    async move {
                        match timeout(
                            limits.exchange,
                            respond(store, certificate, request_slots, request),
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(_) => {
                                crate::log_peer_rejection(
                                    "peer HTTPS",
                                    None,
                                    StatusCode::GATEWAY_TIMEOUT,
                                    "peer exchange timed out",
                                );
                                Ok(response(
                                    StatusCode::GATEWAY_TIMEOUT,
                                    "peer exchange timed out",
                                ))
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
            crate::trace_connection("peer HTTPS", result);
        });
    }
}

/// Data-plane commands that prove the peer is reachable. The runtime resets its
/// retry backoff for a peer after one of these completes.
pub(crate) fn is_sync_command(command: &PeerCommand) -> bool {
    matches!(
        command,
        PeerCommand::Status
            | PeerCommand::Cursor { .. }
            | PeerCommand::Page { .. }
            | PeerCommand::Accept(_)
    )
}

fn response(status: StatusCode, bytes: impl Into<Bytes>) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("content-type", "application/vnd.harmion.peer-v1")
        .header("cache-control", "no-store")
        .body(Full::new(bytes.into()))
        .expect("static headers")
}

/// Exactly one Host header with the accepted value. A duplicate Host is a
/// routing ambiguity (a proxy may use a different one than `get` returns), so it
/// is rejected like the App API does (NN-2).
pub(crate) fn single_host(headers: &hyper::HeaderMap, expected: &str) -> bool {
    let mut values = headers.get_all("host").iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok() == Some(expected),
        _ => false,
    }
}
async fn respond<S: Store + Send + 'static>(
    store: SharedStore<S>,
    certificate: Vec<u8>,
    request_slots: Arc<Semaphore>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    if request.method() != hyper::Method::POST
        || request.uri().path() != "/peer/v1"
        || request.uri().query().is_some()
        || !single_host(request.headers(), SERVER_NAME)
        || request.headers().contains_key("origin")
    {
        crate::log_peer_rejection(
            "peer HTTPS",
            None,
            StatusCode::BAD_REQUEST,
            "invalid peer request",
        );
        return Ok(response(StatusCode::BAD_REQUEST, "invalid peer request"));
    }
    let Ok(_request_permit) = request_slots.try_acquire_owned() else {
        crate::log_peer_rejection(
            "peer HTTPS",
            None,
            StatusCode::SERVICE_UNAVAILABLE,
            "peer capacity",
        );
        return Ok(response(StatusCode::SERVICE_UNAVAILABLE, "peer capacity"));
    };
    let body = match Limited::new(request.into_body(), MAX_PEER_BYTES)
        .collect()
        .await
    {
        Ok(body) => body.to_bytes(),
        Err(_) => {
            crate::log_peer_rejection(
                "peer HTTPS",
                None,
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid body",
            );
            return Ok(response(StatusCode::PAYLOAD_TOO_LARGE, "invalid body"));
        }
    };
    let request = match decode_peer_request(&body) {
        Ok(request) => request,
        Err(_) => {
            crate::log_peer_rejection(
                "peer HTTPS",
                None,
                StatusCode::BAD_REQUEST,
                "invalid peer encoding",
            );
            return Ok(response(StatusCode::BAD_REQUEST, "invalid peer encoding"));
        }
    };
    if let PeerCommand::MembershipAccept(page) = &request.command
        && validate_membership_page(page).is_err()
    {
        crate::log_peer_rejection(
            "peer HTTPS",
            Some(&request.node),
            StatusCode::BAD_REQUEST,
            "invalid member binding",
        );
        return Ok(response(StatusCode::BAD_REQUEST, "invalid member binding"));
    }
    let node = request.node;
    let synced = is_sync_command(&request.command);
    let handled = store
        .run_notifying(
            matches!(
                &request.command,
                PeerCommand::Accept(_) | PeerCommand::MembershipAccept(_)
            ),
            move |s| {
                membership::handle(
                    s,
                    &membership::PeerKey::TlsCertificate(certificate),
                    &request,
                )
            },
        )
        .await;
    if handled.is_ok() && synced {
        store.note_peer_seen(node);
    }
    match handled {
        Ok(reply) => match encode_peer_response(&reply) {
            Ok(bytes) => Ok(response(StatusCode::OK, bytes)),
            Err(_) => {
                crate::log_peer_rejection(
                    "peer HTTPS",
                    Some(&node),
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response encoding failed",
                );
                Ok(response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response encoding failed",
                ))
            }
        },
        Err(Error::Node(
            harmion_node::Error::Unauthenticated
            | harmion_node::Error::PeerRetired
            | harmion_node::Error::MembershipConflict
            | harmion_node::Error::IdentityMismatch,
        )) => {
            crate::log_peer_rejection(
                "peer HTTPS",
                Some(&node),
                StatusCode::FORBIDDEN,
                "peer not authorized",
            );
            Ok(response(StatusCode::FORBIDDEN, "peer not authorized"))
        }
        Err(Error::Node(harmion_node::Error::Storage(_) | harmion_node::Error::CorruptLog)) => {
            crate::log_peer_rejection(
                "peer HTTPS",
                Some(&node),
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage failure",
            );
            Ok(response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage failure",
            ))
        }
        Err(_) => {
            crate::log_peer_rejection(
                "peer HTTPS",
                Some(&node),
                StatusCode::BAD_REQUEST,
                "peer operation rejected",
            );
            Ok(response(StatusCode::BAD_REQUEST, "peer operation rejected"))
        }
    }
}

/// A fresh TLS connection verifies possession and the pinned leaf before sending
/// any record bytes. HTTP redirects/proxies are not used.
pub async fn exchange(
    identity: &TlsIdentity,
    local: Identity,
    peer: &Peer,
    command: PeerCommand,
) -> Result<PeerReply, Error> {
    let mut session = TlsSession::new(identity, local, peer)?;
    session.run(command).await
}

/// One reusable HTTP/1.1 connection to a pinned peer. The connection task owns
/// the socket; dropping this value aborts it and closes the connection.
struct HttpConnection {
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    task: tokio::task::JoinHandle<()>,
}

impl HttpConnection {
    fn usable(&self) -> bool {
        !self.sender.is_closed() && self.sender.is_ready()
    }
}

impl Drop for HttpConnection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Connection-reuse scope for one synchronization round against one pinned
/// peer. Reconnects only when the previous connection is closed; dropping the
/// session closes the connection so no idle socket survives the round.
pub struct TlsSession {
    local: Identity,
    peer: Peer,
    endpoint: SocketAddr,
    pinned: Vec<u8>,
    config: Arc<rustls::ClientConfig>,
    connection: Option<HttpConnection>,
    limits: ConnectionLimits,
}

impl TlsSession {
    pub fn new(identity: &TlsIdentity, local: Identity, peer: &Peer) -> Result<Self, Error> {
        Self::with_limits(identity, local, peer, LIMITS)
    }

    /// Session with explicit bounds. The connection itself is not subject to a
    /// fixed lifetime; `exchange` bounds each exchange and `idle`/`lifetime`
    /// describe the server's policy for deciding when a stale connection is
    /// detected and replaced.
    pub fn with_limits(
        identity: &TlsIdentity,
        local: Identity,
        peer: &Peer,
        limits: ConnectionLimits,
    ) -> Result<Self, Error> {
        let endpoint: SocketAddr = peer.endpoint.parse().map_err(transport)?;
        let pinned = peer.key.tls_certificate()?.to_vec();
        let config = Arc::new(identity.peer_client_config(peer)?);
        Ok(Self {
            local,
            peer: peer.clone(),
            endpoint,
            pinned,
            config,
            connection: None,
            limits,
        })
    }

    async fn connect(&self) -> Result<HttpConnection, Error> {
        let tcp = TcpStream::connect(self.endpoint).await?;
        let tls = TlsConnector::from(self.config.clone())
            .connect(SERVER_NAME.try_into().map_err(transport)?, tcp)
            .await
            .map_err(transport)?;
        if tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.as_ref())
            != Some(self.pinned.as_slice())
        {
            return Err(Error::InvalidResponse);
        }
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(transport)?;
        let task = tokio::spawn(async move {
            // The connection task lives as long as the session wants it. The
            // per-exchange deadline is enforced by `TlsSession::run`, so a long
            // round is not cut off at a fixed connection lifetime here.
            let result = connection.await;
            crate::trace_connection("outgoing peer HTTPS", Ok(result.map_err(transport)));
        });
        Ok(HttpConnection { sender, task })
    }

    async fn exchange_command(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        let bytes = encode_peer_request(&PeerRequest {
            cluster: self.local.cluster,
            node: self.local.node,
            command,
        })?;
        let mut retried_stale = false;
        loop {
            let reused = match self.connection.as_ref() {
                Some(connection) if connection.usable() => true,
                Some(_) => {
                    self.connection = None;
                    false
                }
                None => false,
            };
            if self.connection.is_none() {
                self.connection = Some(self.connect().await?);
            }
            let request = Request::post("/peer/v1")
                .header("host", SERVER_NAME)
                .header("content-type", "application/vnd.harmion.peer-v1")
                .body(Full::new(Bytes::from(bytes.clone())))
                .map_err(transport)?;
            let attempt = {
                let sender = &mut self
                    .connection
                    .as_mut()
                    .expect("connection established")
                    .sender;
                sender.try_send_request(request).await
            };
            let response = match attempt {
                Ok(response) => response,
                Err(error) => {
                    // A returned message proves the request was never written
                    // to the stale connection, so retrying it once on a fresh
                    // connection is safe. After serialization the outcome may
                    // be unknown and the request is never resent.
                    let unsent = error.message().is_some();
                    let error = error.into_error();
                    self.connection = None;
                    if reused && unsent && !retried_stale {
                        retried_stale = true;
                        continue;
                    }
                    return Err(transport(error));
                }
            };
            if response.status() != StatusCode::OK {
                self.connection = None;
                return Err(Error::Transport(format!("peer HTTP {}", response.status())));
            }
            let body = match Limited::new(response.into_body(), MAX_PEER_BYTES)
                .collect()
                .await
            {
                Ok(body) => body.to_bytes(),
                Err(error) => {
                    self.connection = None;
                    return Err(transport(error));
                }
            };
            let response = decode_peer_response(&body)?;
            if response.cluster != self.local.cluster || response.node != self.peer.node {
                return Err(Error::InvalidResponse);
            }
            if let PeerReply::Rejected { update_id, reason } = response.reply {
                return Err(Error::RemoteRejected { update_id, reason });
            }
            return Ok(response.reply);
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

impl crate::sync::PeerSession for TlsSession {
    fn exchange(
        &mut self,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send {
        self.run(command)
    }
}

pub use crate::sync::SyncReport;

/// HTTPS adapter retained for the explicit HTTPS peer path.
pub struct HttpsTransport<'a>(pub &'a TlsIdentity);
impl crate::sync::PeerTransport for HttpsTransport<'_> {
    async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        exchange(self.0, local, peer, command).await
    }
    fn session(&self, local: Identity, peer: Peer) -> Result<impl crate::sync::PeerSession, Error> {
        TlsSession::new(self.0, local, &peer)
    }
}
pub async fn sync_once<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    tls: &TlsIdentity,
    node: NodeId,
) -> Result<SyncReport, Error> {
    crate::sync::sync_once(store, &HttpsTransport(tls), node).await
}
