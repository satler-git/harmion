//! Round-scoped connection reuse for the real transports.
//!
//! A counting TCP relay sits in front of the real TLS servers; it observes how
//! many connections a round opens and closes without terminating TLS itself.
use harmion_domain::{ClusterId, NodeId};
use harmion_net_native::{
    ConnectionLimits, Error, NativeTransport, SharedStore, SystemHost,
    peer::{self, HttpsTransport},
    peer_v2,
    sync::{self, PeerSession, PeerTransport},
    tls::TlsIdentity,
};
use harmion_node::{
    access::Actor,
    application,
    application::Host,
    https_peer::{ChallengeIssue, Config},
    membership::{Peer, PeerKey},
    membership_state::MembershipSigner,
    provisioning::{self, Manifest},
    storage::Identity,
};
use harmion_protocol::{
    LogEpoch, PeerCommand, PeerReply,
    https_peer::{Body, ErrorCode, Frame, MAX_FRAME_BYTES, TransportError},
    membership::{Action, Binding, Certificate, Member, Statement},
};
use harmion_store_sqlite::SqliteStore;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming, service::service_fn};
use hyper_util::rt::TokioIo;
use std::{
    io::ErrorKind,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

const CLUSTER: ClusterId = ClusterId([1; 32]);
const CONTENT_TYPE: &str = "application/vnd.harmion.https-peer-v2";

fn node(n: u8) -> NodeId {
    NodeId([n; 32])
}
fn signer(n: u8) -> MembershipSigner {
    MembershipSigner::from_bytes(&[n; 32])
}
fn member(n: u8, endpoint: String) -> Member {
    Member {
        node: node(n),
        signing_key: signer(n).public_key(),
        binding: Binding::SignedHttps(signer(n).public_key()),
        endpoint,
    }
}
fn admit(issuer: u8, target: Member) -> Certificate {
    signer(issuer)
        .sign(Statement {
            cluster: CLUSTER,
            issuer: node(issuer),
            signing_key: signer(issuer).public_key(),
            nonce: [target.node.0[0]; 32],
            action: Action::Admit(target),
        })
        .unwrap()
}
fn certificate_authority() -> (rcgen::CertifiedIssuer<'static, rcgen::KeyPair>, Vec<u8>) {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = rcgen::CertifiedIssuer::self_signed(params, key).unwrap();
    let der = ca.der().to_vec();
    (ca, der)
}
fn leaf(ca: &rcgen::CertifiedIssuer<'static, rcgen::KeyPair>) -> TlsIdentity {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = params.signed_by(&key, ca).unwrap();
    TlsIdentity::from_der(leaf.der().to_vec(), key.serialize_der()).unwrap()
}

struct ActiveGuard(Arc<AtomicUsize>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Counting TCP relay. Each accepted client connection is one client-side
/// connection to the TLS server behind it.
struct CountingProxy {
    addr: SocketAddr,
    accepted: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    clients: Arc<std::sync::Mutex<Vec<JoinHandle<()>>>>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl CountingProxy {
    async fn start(target: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let clients = Arc::new(std::sync::Mutex::new(Vec::<JoinHandle<()>>::new()));
        let (stop, mut stop_rx) = watch::channel(false);
        let accepted_loop = accepted.clone();
        let active_loop = active.clone();
        let clients_loop = clients.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    result = listener.accept() => {
                        let Ok((mut client, _)) = result else { break };
                        accepted_loop.fetch_add(1, Ordering::SeqCst);
                        active_loop.fetch_add(1, Ordering::SeqCst);
                        let active = active_loop.clone();
                        let handle = tokio::spawn(async move {
                            let _guard = ActiveGuard(active);
                            let Ok(mut server) = TcpStream::connect(target).await else {
                                return;
                            };
                            let _ = copy_bidirectional(&mut client, &mut server).await;
                        });
                        clients_loop.lock().unwrap().push(handle);
                    }
                }
            }
        });
        Self {
            addr,
            accepted,
            active,
            clients,
            stop,
            task,
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }

    async fn wait_idle(&self) {
        timeout(Duration::from_secs(5), async {
            while self.active.load(Ordering::SeqCst) != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("idle connections close after the round");
    }

    fn close_clients(&self) {
        for handle in self.clients.lock().unwrap().drain(..) {
            handle.abort();
        }
    }
}

impl Drop for CountingProxy {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.close_clients();
        self.task.abort();
    }
}

struct SignedPeer {
    proxy: CountingProxy,
    peer: Peer,
    ca_der: Vec<u8>,
    root: Certificate,
    evidence: Vec<Certificate>,
    stop: watch::Sender<bool>,
    task: JoinHandle<Result<(), Error>>,
}

impl SignedPeer {
    async fn start(server_node: u8, client_node: u8) -> Self {
        Self::start_with_limits(server_node, client_node, peer_v2::LIMITS).await
    }

    async fn start_with_limits(server_node: u8, client_node: u8, limits: ConnectionLimits) -> Self {
        let (ca, ca_der) = certificate_authority();
        let tls = leaf(&ca);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap();
        let proxy = CountingProxy::start(target).await;
        let origin = format!("https://localhost:{}", proxy.addr.port());
        let server_identity = Identity {
            cluster: CLUSTER,
            node: node(server_node),
            epoch: LogEpoch([server_node; 32]),
        };
        let mut db = SqliteStore::open(":memory:", server_identity).unwrap();
        let server_signer = signer(server_node);
        let root = admit(server_node, member(server_node, origin.clone()));
        let evidence = vec![admit(
            server_node,
            member(client_node, format!("https://client{client_node}.example")),
        )];
        provisioning::provision(
            &mut db,
            &server_signer,
            &Manifest {
                own: member(server_node, origin.clone()),
                root: root.clone(),
                evidence: &evidence,
                contacts: &[],
            },
        )
        .unwrap();
        let store = SharedStore::new(db);
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(peer_v2::serve_with_limits(
            listener,
            Arc::new(tls),
            store.clone(),
            Arc::new(server_signer),
            Config {
                origin: origin.clone(),
            },
            receiver,
            limits,
        ));
        let peer = Peer {
            node: node(server_node),
            key: PeerKey::SignedHttps(signer(server_node).public_key()),
            endpoint: origin.clone(),
            retired: false,
        };
        Self {
            proxy,
            peer,
            ca_der,
            root,
            evidence,
            stop,
            task,
        }
    }

    async fn finish(self) {
        let _ = self.stop.send(true);
        let _ = timeout(Duration::from_secs(5), self.task).await;
    }
}

fn transport(client_node: u8, roots: Vec<Vec<u8>>) -> NativeTransport {
    NativeTransport {
        membership_signer: Some(Arc::new(signer(client_node))),
        tls: Arc::new(TlsIdentity::generate().unwrap()),
        iroh: None,
        signed_https_roots: roots,
    }
}

#[tokio::test]
async fn signed_https_round_reuses_one_connection_and_closes_it_at_round_end() {
    let server = SignedPeer::start(2, 3).await;
    let client_identity = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", client_identity).unwrap();
    provisioning::provision(
        &mut db,
        &signer(3),
        &Manifest {
            own: member(3, "https://node3.example".to_owned()),
            root: server.root.clone(),
            evidence: &server.evidence,
            contacts: &[],
        },
    )
    .unwrap();
    let store = SharedStore::new(db);
    let transport = transport(3, vec![server.ca_der.clone()]);
    timeout(
        Duration::from_secs(20),
        sync::sync_once(&store, &transport, node(2)),
    )
    .await
    .expect("round completes")
    .expect("round succeeds");
    // Membership status/cursor and data status/cursor all shared one socket.
    assert_eq!(server.proxy.accepted(), 1);
    server.proxy.wait_idle().await;

    timeout(
        Duration::from_secs(20),
        sync::sync_once(&store, &transport, node(2)),
    )
    .await
    .expect("second round completes")
    .expect("second round succeeds");
    // A new round opens a new connection; nothing persists between rounds.
    assert_eq!(server.proxy.accepted(), 2);
    server.proxy.wait_idle().await;
    server.finish().await;
}

#[tokio::test]
async fn signed_https_sessions_do_not_mix_peers_or_origins() {
    let first = SignedPeer::start(2, 3).await;
    let second = SignedPeer::start(4, 3).await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let transport = transport(3, vec![first.ca_der.clone(), second.ca_der.clone()]);

    let mut session = transport.session(local, first.peer.clone()).unwrap();
    assert!(matches!(
        session
            .exchange(PeerCommand::MembershipStatus)
            .await
            .unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(first.proxy.accepted(), 1);
    assert_eq!(second.proxy.accepted(), 0);

    let mut other = transport.session(local, second.peer.clone()).unwrap();
    assert!(matches!(
        other.exchange(PeerCommand::MembershipStatus).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(first.proxy.accepted(), 1);
    assert_eq!(second.proxy.accepted(), 1);

    // A second peer object sharing the first origin must not reuse the first
    // session's connection.
    let wrong = Peer {
        node: node(5),
        ..first.peer.clone()
    };
    let mut session = transport.session(local, wrong).unwrap();
    assert!(
        session
            .exchange(PeerCommand::MembershipStatus)
            .await
            .is_err()
    );
    assert_eq!(first.proxy.accepted(), 2);
    drop(session);
    first.finish().await;
    second.finish().await;
}

#[tokio::test]
async fn signed_https_reconnects_when_idle_keep_alive_was_closed() {
    let server = SignedPeer::start(2, 3).await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let transport = transport(3, vec![server.ca_der.clone()]);
    let mut session = transport.session(local, server.peer.clone()).unwrap();
    assert!(matches!(
        session
            .exchange(PeerCommand::MembershipStatus)
            .await
            .unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 1);

    // The server side drops every idle connection between the two exchanges.
    server.proxy.close_clients();
    server.proxy.wait_idle().await;

    // The next challenge reconnects once and the exchange completes on the new
    // keep-alive connection.
    assert!(matches!(
        session.exchange(PeerCommand::Status).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 2);
    drop(session);
    server.proxy.wait_idle().await;
    server.finish().await;
}

#[derive(Clone, Copy)]
enum FaultMode {
    Capacity { retry_after_ms: u32 },
    DropExchange,
    ReplayCapacity,
}

struct FaultServer {
    proxy: CountingProxy,
    origin: String,
    challenge_requests: Arc<AtomicUsize>,
    exchange_requests: Arc<AtomicUsize>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    ca_der: Vec<u8>,
}

impl FaultServer {
    async fn start(mode: FaultMode) -> Self {
        let (ca, ca_der) = certificate_authority();
        let tls = leaf(&ca);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap();
        let proxy = CountingProxy::start(target).await;
        let origin = format!("https://localhost:{}", proxy.addr.port());
        let signer = Arc::new(signer(2));
        let challenge_requests = Arc::new(AtomicUsize::new(0));
        let exchange_requests = Arc::new(AtomicUsize::new(0));
        let replay = Arc::new(Mutex::new(None));
        let acceptor = TlsAcceptor::from(Arc::new(tls.app_server_config().unwrap()));
        let (stop, mut stop_rx) = watch::channel(false);
        let origin_task = origin.clone();
        let challenges_task = challenge_requests.clone();
        let exchanges_task = exchange_requests.clone();
        let replay_task = replay.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else { break };
                        let acceptor = acceptor.clone();
                        let origin = origin_task.clone();
                        let signer = signer.clone();
                        let challenges = challenges_task.clone();
                        let exchanges = exchanges_task.clone();
                        let replay = replay_task.clone();
                        tokio::spawn(async move {
                            let Ok(tls) = acceptor.accept(tcp).await else { return };
                            let service = service_fn(move |request: Request<Incoming>| {
                                let origin = origin.clone();
                                let signer = signer.clone();
                                let challenges = challenges.clone();
                                let exchanges = exchanges.clone();
                                let replay = replay.clone();
                                async move {
                                    fault_respond(
                                        request,
                                        &origin,
                                        &signer,
                                        mode,
                                        &challenges,
                                        &exchanges,
                                        &replay,
                                    )
                                    .await
                                }
                            });
                            let _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(tls), service)
                                .await;
                        });
                    }
                }
            }
        });
        Self {
            proxy,
            origin,
            challenge_requests,
            exchange_requests,
            stop,
            task,
            ca_der,
        }
    }

    async fn finish(self) {
        let _ = self.stop.send(true);
        let _ = timeout(Duration::from_secs(5), self.task).await;
    }
}

fn frame_response(status: u16, body: Vec<u8>) -> Response<Full<bytes::Bytes>> {
    Response::builder()
        .status(status)
        .header("content-type", CONTENT_TYPE)
        .header("cache-control", "no-store")
        .body(Full::new(bytes::Bytes::from(body)))
        .unwrap()
}

async fn fault_respond(
    request: Request<Incoming>,
    origin: &str,
    signer: &MembershipSigner,
    mode: FaultMode,
    challenges: &AtomicUsize,
    exchanges: &AtomicUsize,
    replay: &Mutex<Option<Vec<u8>>>,
) -> Result<Response<Full<bytes::Bytes>>, std::io::Error> {
    let path = request.uri().path().to_owned();
    let body = Limited::new(request.into_body(), MAX_FRAME_BYTES)
        .collect()
        .await
        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "body"))?
        .to_bytes();
    let Ok(frame) = Frame::decode(&body) else {
        return Ok(frame_response(400, Vec::new()));
    };
    let common = harmion_protocol::https_peer::Common {
        cluster: CLUSTER,
        sender: node(2),
        audience: frame.common.sender,
        origin: origin.to_owned(),
    };
    match path.as_str() {
        harmion_protocol::https_peer::CHALLENGE_PATH => {
            challenges.fetch_add(1, Ordering::SeqCst);
            let Body::ChallengeRequest {
                client_nonce,
                commitment,
            } = &frame.body
            else {
                return Ok(frame_response(400, Vec::new()));
            };
            let request_hash = frame
                .hash()
                .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "hash"))?;
            match mode {
                FaultMode::Capacity { retry_after_ms } => {
                    let response = signer
                        .sign_challenge_error(
                            common,
                            request_hash,
                            *client_nonce,
                            TransportError {
                                code: ErrorCode::Capacity,
                                retry_after_ms,
                            },
                        )
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "sign"))?;
                    let bytes = response
                        .encode()
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "encode"))?;
                    Ok(frame_response(429, bytes))
                }
                FaultMode::ReplayCapacity => {
                    let mut cached = replay.lock().unwrap();
                    if let Some(bytes) = cached.as_ref() {
                        return Ok(frame_response(429, bytes.clone()));
                    }
                    let response = signer
                        .sign_challenge_error(
                            common,
                            request_hash,
                            *client_nonce,
                            TransportError {
                                code: ErrorCode::Capacity,
                                retry_after_ms: 77,
                            },
                        )
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "sign"))?;
                    let bytes = response
                        .encode()
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "encode"))?;
                    *cached = Some(bytes.clone());
                    Ok(frame_response(429, bytes))
                }
                FaultMode::DropExchange => {
                    let response = signer
                        .sign_challenge(
                            common,
                            ChallengeIssue {
                                request_hash,
                                client_nonce: *client_nonce,
                                generation: [7; 32],
                                challenge_nonce: [8; 32],
                                ttl_ms: 60_000,
                                commitment: commitment.clone(),
                            },
                        )
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "sign"))?;
                    let bytes = response
                        .encode()
                        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "encode"))?;
                    Ok(frame_response(200, bytes))
                }
            }
        }
        harmion_protocol::https_peer::EXCHANGE_PATH => {
            exchanges.fetch_add(1, Ordering::SeqCst);
            match mode {
                FaultMode::DropExchange => {
                    // Simulate a connection lost after the exchange POST was
                    // received but before any signed result was returned.
                    Err(std::io::Error::new(
                        ErrorKind::ConnectionReset,
                        "injected exchange drop",
                    ))
                }
                FaultMode::Capacity { .. } => Ok(frame_response(400, Vec::new())),
                FaultMode::ReplayCapacity => Ok(frame_response(400, Vec::new())),
            }
        }
        _ => Ok(frame_response(400, Vec::new())),
    }
}

#[tokio::test]
async fn signed_https_surfaces_capacity_retry_after_without_transport_retry() {
    let fault = FaultServer::start(FaultMode::Capacity {
        retry_after_ms: 1234,
    })
    .await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let transport = transport(3, vec![fault.ca_der.clone()]);
    let peer = Peer {
        node: node(2),
        key: PeerKey::SignedHttps(signer(2).public_key()),
        endpoint: fault.origin.clone(),
        retired: false,
    };
    let error = timeout(
        Duration::from_secs(5),
        transport.exchange(local, &peer, PeerCommand::Status),
    )
    .await
    .expect("capacity answer is prompt")
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Capacity {
            retry_after_ms: 1234
        }
    ));
    assert_eq!(fault.challenge_requests.load(Ordering::SeqCst), 1);
    fault.finish().await;
}

#[tokio::test]
async fn signed_https_does_not_resend_an_exchange_after_unknown_result() {
    let fault = FaultServer::start(FaultMode::DropExchange).await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let transport = transport(3, vec![fault.ca_der.clone()]);
    let peer = Peer {
        node: node(2),
        key: PeerKey::SignedHttps(signer(2).public_key()),
        endpoint: fault.origin.clone(),
        retired: false,
    };
    let mut session = transport.session(local, peer).unwrap();
    let result = timeout(
        Duration::from_secs(5),
        session.exchange(PeerCommand::MembershipStatus),
    )
    .await
    .expect("dropped exchange returns promptly");
    assert!(result.is_err());
    assert_eq!(fault.challenge_requests.load(Ordering::SeqCst), 1);
    // The exchange POST reached the server once and was never blindly resent.
    assert_eq!(fault.exchange_requests.load(Ordering::SeqCst), 1);
    assert_eq!(fault.proxy.accepted(), 1);
    fault.finish().await;
}

struct TlsPeer {
    identity: Identity,
    store: SharedStore<SqliteStore>,
    tls: Arc<TlsIdentity>,
    binding: Peer,
    proxy: CountingProxy,
    stop: watch::Sender<bool>,
    task: JoinHandle<Result<(), Error>>,
}

impl TlsPeer {
    async fn start(n: u8) -> Self {
        Self::start_with_limits(n, peer::LIMITS).await
    }

    async fn start_with_limits(n: u8, limits: ConnectionLimits) -> Self {
        let identity = Identity {
            cluster: CLUSTER,
            node: node(n),
            epoch: LogEpoch([n; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).unwrap();
        let _ = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
        let store = SharedStore::new(db);
        let tls = Arc::new(TlsIdentity::generate().unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap();
        let proxy = CountingProxy::start(target).await;
        let endpoint = proxy.addr.to_string();
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(peer::serve_with_limits(
            listener,
            store.clone(),
            tls.clone(),
            receiver,
            limits,
        ));
        let binding = Peer {
            node: identity.node,
            key: PeerKey::TlsCertificate(tls.certificate().to_vec()),
            endpoint,
            retired: false,
        };
        Self {
            identity,
            store,
            tls,
            binding,
            proxy,
            stop,
            task,
        }
    }

    async fn approve(&self, other: &TlsPeer) {
        peer::approve(
            &self.store,
            Actor::Owner,
            SystemHost.now_micros(),
            CLUSTER,
            other.binding.clone(),
        )
        .await
        .unwrap();
    }

    async fn finish(self) {
        let _ = self.stop.send(true);
        let _ = timeout(Duration::from_secs(5), self.task).await;
    }
}

#[tokio::test]
async fn direct_tls_round_reuses_one_connection_and_closes_it_at_round_end() {
    let server = TlsPeer::start(1).await;
    let client = TlsPeer::start(2).await;
    server.approve(&client).await;
    client.approve(&server).await;
    let transport = HttpsTransport(&client.tls);
    let deadline = Duration::from_secs(20);
    timeout(
        deadline,
        sync::sync_once(&client.store, &transport, server.identity.node),
    )
    .await
    .expect("round completes")
    .expect("round succeeds");
    assert_eq!(server.proxy.accepted(), 1);
    server.proxy.wait_idle().await;

    timeout(
        deadline,
        sync::sync_once(&client.store, &transport, server.identity.node),
    )
    .await
    .expect("second round completes")
    .expect("second round succeeds");
    assert_eq!(server.proxy.accepted(), 2);
    server.proxy.wait_idle().await;

    // Session reuse and reconnect after the server drops the idle connection.
    let mut session = peer::TlsSession::new(&client.tls, client.identity, &server.binding).unwrap();
    assert!(matches!(
        session.exchange(PeerCommand::Status).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 3);
    server.proxy.close_clients();
    server.proxy.wait_idle().await;
    assert!(matches!(
        session.exchange(PeerCommand::Status).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 4);
    drop(session);
    server.proxy.wait_idle().await;
    server.finish().await;
    client.finish().await;
}

#[tokio::test]
async fn tls_reused_connection_outlives_one_exchange_deadline_and_closes_when_idle() {
    // The server's exchange limit stands in for the old fixed connection
    // lifetime. A reused connection must survive many exchanges that together
    // last longer than that limit, and must still close after an idle gap.
    let server = TlsPeer::start_with_limits(
        1,
        ConnectionLimits {
            exchange: Duration::from_millis(1500),
            idle: Duration::from_millis(3000),
            lifetime: Duration::from_secs(20),
        },
    )
    .await;
    let client = TlsPeer::start(2).await;
    server.approve(&client).await;
    client.approve(&server).await;
    let mut session = peer::TlsSession::with_limits(
        &client.tls,
        client.identity,
        &server.binding,
        ConnectionLimits {
            exchange: Duration::from_secs(2),
            idle: Duration::from_secs(5),
            lifetime: Duration::from_secs(60),
        },
    )
    .unwrap();
    let started = std::time::Instant::now();
    for _ in 0..3 {
        assert!(matches!(
            session.exchange(PeerCommand::Status).await.unwrap(),
            PeerReply::Status { .. }
        ));
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    assert!(
        started.elapsed() > Duration::from_millis(1500),
        "the test must span more than one exchange deadline"
    );
    assert_eq!(
        server.proxy.accepted(),
        1,
        "active exchanges keep the same connection despite the per-exchange deadline"
    );

    // An idle gap beyond the server's idle limit closes the connection, and
    // the next exchange transparently reconnects.
    server.proxy.wait_idle().await;
    assert!(matches!(
        session.exchange(PeerCommand::Status).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 2);
    drop(session);
    server.proxy.wait_idle().await;
    server.finish().await;
    client.finish().await;
}

#[tokio::test]
async fn signed_https_reused_connection_outlives_one_exchange_deadline_and_closes_when_idle() {
    let server = SignedPeer::start_with_limits(
        2,
        3,
        ConnectionLimits {
            exchange: Duration::from_millis(1500),
            idle: Duration::from_millis(3000),
            lifetime: Duration::from_secs(20),
        },
    )
    .await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", local).unwrap();
    provisioning::provision(
        &mut db,
        &signer(3),
        &Manifest {
            own: member(3, "https://node3.example".to_owned()),
            root: server.root.clone(),
            evidence: &server.evidence,
            contacts: &[],
        },
    )
    .unwrap();
    let transport = transport(3, vec![server.ca_der.clone()]);
    let mut session = transport.session(local, server.peer.clone()).unwrap();
    let started = std::time::Instant::now();
    for _ in 0..3 {
        assert!(matches!(
            session
                .exchange(PeerCommand::MembershipStatus)
                .await
                .unwrap(),
            PeerReply::Status { .. }
        ));
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    assert!(
        started.elapsed() > Duration::from_millis(1500),
        "the test must span more than one exchange deadline"
    );
    assert_eq!(
        server.proxy.accepted(),
        1,
        "active signed-HTTPS exchanges keep the same connection"
    );
    server.proxy.wait_idle().await;
    assert!(matches!(
        session.exchange(PeerCommand::Status).await.unwrap(),
        PeerReply::Status { .. }
    ));
    assert_eq!(server.proxy.accepted(), 2);
    drop(session);
    server.proxy.wait_idle().await;
    server.finish().await;
}

struct TlsStallServer {
    proxy: CountingProxy,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl TlsStallServer {
    async fn start(identity: &TlsIdentity, trusted: &[Peer]) -> Self {
        let config = identity.peer_server_config(trusted).unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = listener.local_addr().unwrap();
        let proxy = CountingProxy::start(target).await;
        let (stop, mut stop_rx) = watch::channel(false);
        let client_stop = stop.subscribe();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else { break };
                        let acceptor = acceptor.clone();
                        let mut stop = client_stop.clone();
                        tokio::spawn(async move {
                            let Ok(tls) = acceptor.accept(tcp).await else { return };
                            // Complete the TLS handshake, then never answer the
                            // request so the client's exchange deadline fires.
                            tokio::select! {
                                _ = stop.changed() => {}
                                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                            }
                            drop(tls);
                        });
                    }
                }
            }
        });
        Self { proxy, stop, task }
    }

    async fn finish(self) {
        let _ = self.stop.send(true);
        let _ = timeout(Duration::from_secs(5), self.task).await;
    }
}

#[tokio::test]
async fn tls_stalled_exchange_times_out_and_discards_the_connection() {
    let client = TlsPeer::start(2).await;
    let server_tls = TlsIdentity::generate().unwrap();
    let stall = TlsStallServer::start(&server_tls, std::slice::from_ref(&client.binding)).await;
    let stall_peer = Peer {
        node: node(1),
        key: PeerKey::TlsCertificate(server_tls.certificate().to_vec()),
        endpoint: stall.proxy.addr.to_string(),
        retired: false,
    };
    let mut session = peer::TlsSession::with_limits(
        &client.tls,
        client.identity,
        &stall_peer,
        ConnectionLimits {
            exchange: Duration::from_millis(200),
            idle: Duration::from_secs(5),
            lifetime: Duration::from_secs(10),
        },
    )
    .unwrap();
    let error = timeout(
        Duration::from_secs(2),
        session.exchange(PeerCommand::Status),
    )
    .await
    .expect("stalled exchange is bounded")
    .unwrap_err();
    assert!(matches!(error, Error::Timeout), "{error:?}");
    assert_eq!(stall.proxy.accepted(), 1);
    // The timed-out connection is discarded (L-10) rather than reused.
    let error = timeout(
        Duration::from_secs(2),
        session.exchange(PeerCommand::Status),
    )
    .await
    .expect("second stalled exchange is bounded")
    .unwrap_err();
    assert!(matches!(error, Error::Timeout), "{error:?}");
    assert_eq!(stall.proxy.accepted(), 2);
    drop(session);
    stall.finish().await;
    client.finish().await;
}

#[tokio::test]
async fn signed_https_rejects_a_replayed_capacity_frame_from_another_attempt() {
    let fault = FaultServer::start(FaultMode::ReplayCapacity).await;
    let local = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let transport = transport(3, vec![fault.ca_der.clone()]);
    let peer = Peer {
        node: node(2),
        key: PeerKey::SignedHttps(signer(2).public_key()),
        endpoint: fault.origin.clone(),
        retired: false,
    };
    let first = timeout(
        Duration::from_secs(5),
        transport.exchange(local, &peer, PeerCommand::Status),
    )
    .await
    .expect("first capacity answer is prompt")
    .unwrap_err();
    assert!(
        matches!(first, Error::Capacity { retry_after_ms: 77 }),
        "{first:?}"
    );
    // The second attempt sends a fresh nonce; the server replays the signed
    // Capacity frame from the first attempt, which must not be accepted.
    let second = timeout(
        Duration::from_secs(5),
        transport.exchange(local, &peer, PeerCommand::Status),
    )
    .await
    .expect("replayed capacity frame is rejected promptly")
    .unwrap_err();
    assert!(matches!(second, Error::InvalidResponse), "{second:?}");
    assert_eq!(fault.challenge_requests.load(Ordering::SeqCst), 2);
    fault.finish().await;
}
