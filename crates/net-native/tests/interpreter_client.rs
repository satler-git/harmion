use harmion_client::{
    ApiErrorCode, Client, CredentialSource, ProviderClient, ProviderEvent, RefreshGate,
    StoredCredential,
};
use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{application, storage::Identity};
use harmion_protocol::connect::TokenResponse;
use harmion_protocol::interpreter::*;
use harmion_protocol::{self as protocol, *};
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::watch;

mod support;
use support::OwnerApi;
use support::raw::manifest;

fn temp_socket(name: &str) -> PathBuf {
    // Unix socket paths are limited to SUN_LEN (108 bytes). `nix develop`
    // exports a long TMPDIR such as `/tmp/nix-shell.XXXXXX`, which leaves too
    // little room for a descriptive test socket name, so use a short path
    // directly under `/tmp` with compact pid/nanos fields.
    let base = if std::path::Path::new("/tmp").is_dir() {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    let path = base.join(format!(
        "hic-{name}-{}-{:x}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

struct Node {
    owner: OwnerApi,
    socket: PathBuf,
    stop: watch::Sender<bool>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

async fn start_node() -> Node {
    let identity = Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let _ = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let socket = temp_socket("app");
    let listener = UnixListener::bind(&socket).unwrap();
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        binding: PeerBinding::Https {
            certificate: hex(tls.certificate()),
            endpoint: "127.0.0.1:0".into(),
        },
    };
    let owner = OwnerApi::start(store.clone(), tls, registration.clone(), None).await;
    let (stop, receiver) = watch::channel(false);
    let server = tokio::spawn(async move {
        let _ = app::serve(listener, store, registration, receiver).await;
    });
    Node {
        owner,
        socket,
        stop,
        server,
    }
}

fn connection_info(node: &Node) -> ConnectionInfo {
    ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(node.socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    }
}

async fn issue_app(node: &Node, grants: GrantSpec) -> [u8; 32] {
    let issued = node
        .owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants,
                expires_at: i64::MAX.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    protocol::unhex(issued["credential"].as_str().unwrap()).unwrap()
}

fn call_request(
    invocation: Option<InvocationId>,
    name: &str,
    provider_id: ProviderId,
    digest: &str,
    input: Json,
    no_cache: bool,
) -> CallRequest {
    CallRequest {
        invocation_id: invocation.map(|id| hex(&id.0)),
        provider: name.to_owned(),
        provider_id: Some(hex(&provider_id.0)),
        manifest_digest: Some(digest.to_owned()),
        input,
        timeout_ms: 5_000,
        no_cache,
    }
}

#[tokio::test]
async fn provider_client_v2_multiplexes_attach_chunks_displays_and_detached() {
    let node = start_node().await;
    let provider_credential = issue_app(
        &node,
        GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            provide_patterns: vec!["wiki/*".into()],
            call_patterns: Vec::new(),
        },
    )
    .await;
    let caller_credential = issue_app(
        &node,
        GrantSpec {
            read: None,
            write: None,
            provide_patterns: Vec::new(),
            call_patterns: vec!["wiki/*".into()],
        },
    )
    .await;
    let info = connection_info(&node);
    let provider_api = Client::new(info.clone(), provider_credential).unwrap();
    let manifest_a = manifest("wiki/a", &["wiki"]);
    let manifest_b = manifest("wiki/b", &["wiki"]);
    let reg_a = provider_api
        .interpreter_register(&manifest_a)
        .await
        .unwrap();
    let reg_b = provider_api
        .interpreter_register(&manifest_b)
        .await
        .unwrap();
    assert_eq!(reg_a.status, ProviderStatus::Approved);
    assert_eq!(reg_b.status, ProviderStatus::Approved);
    assert_eq!(
        reg_a.manifest_digest,
        validate_manifest(&manifest_a).unwrap()
    );
    assert_eq!(
        reg_b.manifest_digest,
        validate_manifest(&manifest_b).unwrap()
    );

    let mut provider = ProviderClient::connect_attached(
        info.clone(),
        provider_credential,
        &[
            AttachParams {
                provider_id: reg_a.provider_id,
                manifest_digest: reg_a.manifest_digest.clone(),
            },
            AttachParams {
                provider_id: reg_b.provider_id,
                manifest_digest: reg_b.manifest_digest.clone(),
            },
        ],
    )
    .await
    .unwrap();
    let caller = Arc::new(Client::new(info.clone(), caller_credential).unwrap());
    let listed = caller.interpreter_list().await.unwrap();
    assert_eq!(listed.providers.len(), 2);
    assert!(listed.providers.iter().all(|provider| provider.connected));
    let watched = caller
        .interpreter_watch(&WatchRequest {
            watch_epoch: listed.watch_epoch.clone(),
            since_sequence: listed.sequence.clone(),
            wait_ms: 0,
        })
        .await
        .unwrap();
    assert!(!watched.changed);
    let described = caller.interpreter_describe_name("wiki/a").await.unwrap();
    assert_eq!(described.provider_id, reg_a.provider_id);
    assert_eq!(described.manifest_digest, reg_a.manifest_digest);

    // A response whose encoded JSON exceeds 256 KiB must be split on UTF-8
    // boundaries and reassembled by the node without changing any character.
    let big_data = "日本語😀abc".repeat(20_000);
    assert!(big_data.len() > RECOMMENDED_CHUNK_BYTES);
    let displays = vec![
        DisplayItem {
            media_type: "text/markdown".into(),
            text: Some("結果😀".into()),
            encoding: None,
            data: None,
            alt: None,
        },
        DisplayItem {
            media_type: "image/png".into(),
            text: None,
            encoding: Some("base64".into()),
            data: Some("iVBORw0KGgo=".into()),
            alt: Some("図".into()),
        },
    ];
    let invocation_a = InvocationId(harmion_client::random_id().unwrap());
    let invocation_b = InvocationId(harmion_client::random_id().unwrap());
    let call_a = {
        let caller = Arc::clone(&caller);
        let request = call_request(
            Some(invocation_a),
            "wiki/a",
            reg_a.provider_id,
            &reg_a.manifest_digest,
            json!({"page": "a"}),
            true,
        );
        tokio::spawn(async move { caller.interpreter_call(&request).await })
    };
    let call_b = {
        let caller = Arc::clone(&caller);
        let request = call_request(
            Some(invocation_b),
            "wiki/b",
            reg_b.provider_id,
            &reg_b.manifest_digest,
            json!({"page": "b"}),
            false,
        );
        tokio::spawn(async move { caller.interpreter_call(&request).await })
    };
    let mut received = Vec::new();
    for _ in 0..2 {
        match provider.next().await.unwrap() {
            ProviderEvent::Invocation { call_id, params } => {
                assert_eq!(params.call_id, call_id);
                assert_eq!(params.contract_version, CONTRACT_VERSION);
                assert_eq!(params.deadline_ms, 5_000);
                received.push((call_id, params));
            }
            other => panic!("unexpected provider event: {other:?}"),
        }
    }
    for (call_id, params) in received {
        if params.provider_id == reg_a.provider_id {
            assert_eq!(params.name, "wiki/a");
            assert_eq!(params.manifest_digest, reg_a.manifest_digest);
            assert!(params.no_cache);
            assert_eq!(params.input, json!({"page": "a"}));
            provider
                .succeed_with(
                    call_id,
                    json!({"big": big_data}),
                    displays.clone(),
                    true,
                    Some("watermark-a".into()),
                )
                .await
                .unwrap();
        } else {
            assert_eq!(params.provider_id, reg_b.provider_id);
            assert_eq!(params.name, "wiki/b");
            assert_eq!(params.manifest_digest, reg_b.manifest_digest);
            assert!(!params.no_cache);
            provider
                .succeed(call_id, json!({"ok": true}), Vec::new())
                .await
                .unwrap();
        }
    }
    let response_a = call_a.await.unwrap().unwrap();
    assert_eq!(response_a.invocation_id, hex(&invocation_a.0));
    assert_eq!(response_a.provider_id, hex(&reg_a.provider_id.0));
    assert_eq!(response_a.manifest_digest, reg_a.manifest_digest);
    match &response_a.outcome {
        ProviderOutcome::Success {
            data,
            displays: got,
            partial,
            watermark,
        } => {
            assert_eq!(data["big"], big_data);
            assert_eq!(got, &displays);
            assert!(*partial);
            assert_eq!(watermark.as_deref(), Some("watermark-a"));
        }
        ProviderOutcome::Error(error) => panic!("unexpected error: {error:?}"),
    }
    let response_b = call_b.await.unwrap().unwrap();
    assert_eq!(response_b.invocation_id, hex(&invocation_b.0));
    assert_eq!(
        response_b.outcome,
        ProviderOutcome::Success {
            data: json!({"ok": true}),
            displays: Vec::new(),
            partial: false,
            watermark: None,
        }
    );

    // Detach one provider; the other remains attached on the same connection.
    let detached = provider.detach(reg_a.provider_id).await.unwrap();
    assert!(detached.detached);
    let error = caller
        .interpreter_call(&call_request(
            None,
            "wiki/a",
            reg_a.provider_id,
            &reg_a.manifest_digest,
            json!({}),
            false,
        ))
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(503));
    assert_eq!(
        error.api_code(),
        Some(&ApiErrorCode::InterpreterUnavailable)
    );
    provider
        .attach(reg_a.provider_id, &reg_a.manifest_digest)
        .await
        .unwrap();

    // Cancel is correlated by the node-issued call_id.
    let invocation_cancel = InvocationId(harmion_client::random_id().unwrap());
    let cancel_task = {
        let caller = Arc::clone(&caller);
        let request = call_request(
            Some(invocation_cancel),
            "wiki/a",
            reg_a.provider_id,
            &reg_a.manifest_digest,
            json!({}),
            false,
        );
        tokio::spawn(async move { caller.interpreter_call(&request).await })
    };
    let cancel_call_id = match provider.next().await.unwrap() {
        ProviderEvent::Invocation { call_id, .. } => call_id,
        other => panic!("unexpected provider event: {other:?}"),
    };
    let cancelled = caller.interpreter_cancel(invocation_cancel).await.unwrap();
    assert!(cancelled.cancelled);
    match provider.next().await.unwrap() {
        ProviderEvent::Cancel { call_id } => assert_eq!(call_id, cancel_call_id),
        other => panic!("unexpected provider event: {other:?}"),
    }
    let cancel_error = cancel_task.await.unwrap().unwrap_err();
    assert_eq!(cancel_error.status(), Some(409));
    assert_eq!(
        cancel_error.api_code(),
        Some(&ApiErrorCode::InterpreterCancelled)
    );

    // Unregistering a provider makes the node send `interpreter.detached` on
    // the shared connection; the app can decide whether to reattach.
    let unregistered = provider_api
        .interpreter_unregister(reg_b.provider_id)
        .await
        .unwrap();
    assert!(unregistered.unregistered);
    match provider.next().await.unwrap() {
        ProviderEvent::Detached {
            provider_id,
            manifest_digest,
            reason,
            draining,
        } => {
            assert_eq!(provider_id, reg_b.provider_id);
            assert_eq!(manifest_digest, reg_b.manifest_digest);
            assert_eq!(reason, DetachReason::Unregistered);
            assert!(!draining);
        }
        other => panic!("unexpected provider event: {other:?}"),
    }
    let error = caller
        .interpreter_call(&call_request(
            None,
            "wiki/b",
            reg_b.provider_id,
            &reg_b.manifest_digest,
            json!({}),
            false,
        ))
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(404));
}

// ---- Shared refresh gate on ProviderClient reconnect (fake WS node) ----

struct MemorySource {
    credential: std::sync::Mutex<StoredCredential>,
    saves: AtomicUsize,
}

impl MemorySource {
    fn new(access: &str, refresh: &str) -> Self {
        Self {
            credential: std::sync::Mutex::new(StoredCredential {
                client_id: "33".repeat(32),
                access_token: access.to_owned(),
                refresh_token: refresh.to_owned(),
            }),
            saves: AtomicUsize::new(0),
        }
    }
}

impl CredentialSource for MemorySource {
    fn load(&self) -> Result<StoredCredential, harmion_client::Error> {
        Ok(self.credential.lock().unwrap().clone())
    }

    fn save(
        &self,
        expected: &harmion_client::StoredCredential,
        tokens: &harmion_client::OAuthTokens,
    ) -> Result<(), harmion_client::Error> {
        let mut credential = self.credential.lock().unwrap();
        if credential.client_id != expected.client_id
            || credential.refresh_token != expected.refresh_token
        {
            return Err(harmion_client::Error::CredentialReplaced);
        }
        credential.access_token = tokens.access_token.clone();
        credential.refresh_token = tokens.refresh_token.clone();
        self.saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FakeState {
    accepted: std::sync::Mutex<String>,
    token_requests: AtomicUsize,
    token_response: TokenResponse,
    ping_on_connect: AtomicBool,
    pong_received: AtomicBool,
}

async fn start_fake_provider_server(
    socket: &std::path::Path,
    accepted: String,
) -> (Arc<FakeState>, tokio::task::JoinHandle<()>) {
    start_fake_provider_server_with_token(socket, accepted, "bb".repeat(32), "cc".repeat(32)).await
}

async fn start_fake_provider_server_with_token(
    socket: &std::path::Path,
    accepted: String,
    access_token: String,
    refresh_token: String,
) -> (Arc<FakeState>, tokio::task::JoinHandle<()>) {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full};
    let state = Arc::new(FakeState {
        accepted: std::sync::Mutex::new(accepted),
        token_requests: AtomicUsize::new(0),
        token_response: TokenResponse {
            token_type: "Bearer".into(),
            access_token,
            refresh_token,
            expires_in: 600,
            scope: "read:all".into(),
            client_id: "33".repeat(32),
        },
        ping_on_connect: AtomicBool::new(false),
        pong_received: AtomicBool::new(false),
    });
    let listener = UnixListener::bind(socket).unwrap();
    let server_state = Arc::clone(&state);
    let server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let state = Arc::clone(&server_state);
            tokio::spawn(async move {
                let service = hyper::service::service_fn(
                    move |mut request: hyper::Request<hyper::body::Incoming>| {
                        let state = Arc::clone(&state);
                        async move {
                            let path = request.uri().path().to_owned();
                            if path == "/app/v1/oauth-token" {
                                state.token_requests.fetch_add(1, Ordering::SeqCst);
                                let _ = request.into_body().collect().await;
                                let body = serde_json::to_vec(&state.token_response).unwrap();
                                return Ok::<_, std::convert::Infallible>(
                                    hyper::Response::builder()
                                        .status(200)
                                        .header("content-type", "application/json")
                                        .body(Full::new(Bytes::from(body)))
                                        .unwrap(),
                                );
                            }
                            if path == "/app/v1/get" {
                                let auth = request
                                    .headers()
                                    .get("authorization")
                                    .and_then(|value| value.to_str().ok())
                                    .unwrap_or("");
                                let accepted = format!("Bearer {}", state.accepted.lock().unwrap());
                                if auth != accepted {
                                    // Let every concurrent caller send the stale token
                                    // before the first refresh completes.
                                    tokio::time::sleep(Duration::from_millis(20)).await;
                                    return Ok(hyper::Response::builder()
                                        .status(401)
                                        .header("content-type", "application/json")
                                        .body(Full::new(Bytes::from_static(
                                            br#"{"error":"unauthenticated"}"#,
                                        )))
                                        .unwrap());
                                }
                                return Ok(hyper::Response::builder()
                                    .status(200)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from_static(br#"{"ok":true}"#)))
                                    .unwrap());
                            }
                            if path == "/provider/v2/connect" {
                                let auth = request
                                    .headers()
                                    .get("authorization")
                                    .and_then(|value| value.to_str().ok())
                                    .unwrap_or("");
                                let accepted = format!("Bearer {}", state.accepted.lock().unwrap());
                                if auth != accepted {
                                    return Ok(hyper::Response::builder()
                                        .status(401)
                                        .header("content-type", "application/json")
                                        .body(Full::new(Bytes::from_static(
                                            br#"{"error":"unauthenticated"}"#,
                                        )))
                                        .unwrap());
                                }
                                let key = request
                                    .headers()
                                    .get("sec-websocket-key")
                                    .and_then(|value| value.to_str().ok())
                                    .unwrap()
                                    .to_owned();
                                let accept = protocol::websocket::accept_key(&key).unwrap();
                                let upgrade = hyper::upgrade::on(&mut request);
                                let ping_on_connect = state.ping_on_connect.load(Ordering::SeqCst);
                                let state = Arc::clone(&state);
                                tokio::spawn(async move {
                                    use protocol::websocket::{
                                        Frame, Opcode, encode_frame, parse_frame,
                                    };
                                    if let Ok(upgraded) = upgrade.await {
                                        let mut io = hyper_util::rt::TokioIo::new(upgraded);
                                        if ping_on_connect {
                                            let ping = encode_frame(
                                                &Frame::new(true, Opcode::Ping, b"ping".to_vec()),
                                                None,
                                            )
                                            .unwrap();
                                            if io.write_all(&ping).await.is_err() {
                                                return;
                                            }
                                            let _ = io.flush().await;
                                            let mut buffer = Vec::new();
                                            loop {
                                                if let Some((frame, used)) =
                                                    parse_frame(&buffer, true).ok().flatten()
                                                {
                                                    buffer.drain(..used);
                                                    if frame.opcode == Opcode::Pong {
                                                        state
                                                            .pong_received
                                                            .store(true, Ordering::SeqCst);
                                                        let close = encode_frame(
                                                            &Frame::close(1000, ""),
                                                            None,
                                                        )
                                                        .unwrap();
                                                        let _ = io.write_all(&close).await;
                                                        let _ = io.flush().await;
                                                        break;
                                                    }
                                                }
                                                let mut chunk = [0u8; 256];
                                                match io.read(&mut chunk).await {
                                                    Ok(0) | Err(_) => break,
                                                    Ok(read) => {
                                                        buffer.extend_from_slice(&chunk[..read]);
                                                    }
                                                }
                                            }
                                            return;
                                        }
                                        let mut buffer = [0u8; 256];
                                        loop {
                                            match io.read(&mut buffer).await {
                                                Ok(0) | Err(_) => break,
                                                Ok(_) => {}
                                            }
                                        }
                                    }
                                });
                                return Ok(hyper::Response::builder()
                                    .status(101)
                                    .header("upgrade", "websocket")
                                    .header("connection", "Upgrade")
                                    .header("sec-websocket-accept", accept)
                                    .body(Full::new(Bytes::new()))
                                    .unwrap());
                            }
                            Ok(hyper::Response::builder()
                                .status(404)
                                .body(Full::new(Bytes::new()))
                                .unwrap())
                        }
                    },
                );
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                    .with_upgrades()
                    .await;
            });
        }
    });
    (state, server)
}

#[tokio::test]
async fn provider_reconnect_reloads_rotated_credential_without_refreshing_again() {
    let socket = temp_socket("fake-adopt");
    let (state, server) = start_fake_provider_server(&socket, "aa".repeat(32)).await;
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    // Initial connection succeeds with the old token `aa`.
    let mut provider = ProviderClient::connect(info.clone(), [0xaa; 32])
        .await
        .unwrap();
    // Another component rotated the stored credential to `bb`.
    *state.accepted.lock().unwrap() = "bb".repeat(32);
    let source = MemorySource::new(&"bb".repeat(32), &"44".repeat(32));
    provider
        .reconnect_with_refresh(&source, &RefreshGate::new())
        .await
        .unwrap();
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 0);
    assert_eq!(source.saves.load(Ordering::SeqCst), 0);
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn provider_reconnect_refreshes_once_when_stored_token_is_still_the_rejected_one() {
    let socket = temp_socket("fake-refresh");
    let (state, server) = start_fake_provider_server(&socket, "aa".repeat(32)).await;
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    let mut provider = ProviderClient::connect(info.clone(), [0xaa; 32])
        .await
        .unwrap();
    // The node now rejects `aa`; the stored credential still has `aa`, so the
    // gate must call oauth-token exactly once, persist `bb`, and reconnect.
    *state.accepted.lock().unwrap() = "bb".repeat(32);
    let source = MemorySource::new(&"aa".repeat(32), &"44".repeat(32));
    provider
        .reconnect_with_refresh(&source, &RefreshGate::new())
        .await
        .unwrap();
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 1);
    assert_eq!(source.saves.load(Ordering::SeqCst), 1);
    let saved = source.load().unwrap();
    assert_eq!(saved.access_token, "bb".repeat(32));
    assert_eq!(saved.refresh_token, "cc".repeat(32));
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn client_auto_refresh_shares_one_gate_across_concurrent_calls() {
    let socket = temp_socket("fake-client-refresh");
    let (state, server) = start_fake_provider_server(&socket, "aa".repeat(32)).await;
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    let source = Arc::new(MemorySource::new(&"aa".repeat(32), &"44".repeat(32)));
    let client = Arc::new(Client::new(info, [0xaa; 32]).unwrap().with_refresh(
        Arc::clone(&source) as Arc<dyn CredentialSource>,
        RefreshGate::new(),
    ));
    *state.accepted.lock().unwrap() = "bb".repeat(32);
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let client = Arc::clone(&client);
        tasks.push(tokio::spawn(async move { client.call("get", &[]).await }));
    }
    for task in tasks {
        let value = task.await.unwrap().unwrap();
        assert_eq!(value["ok"], true);
    }
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 1);
    assert_eq!(source.saves.load(Ordering::SeqCst), 1);
    // Later calls reuse the rotated credential without refreshing again.
    let value = client.call("get", &[]).await.unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 1);
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn client_401_after_adopting_another_components_token_falls_back_to_one_refresh() {
    let socket = temp_socket("fake-client-refresh-fallback");
    let (state, server) = start_fake_provider_server_with_token(
        &socket,
        "dd".repeat(32),
        "dd".repeat(32),
        "ee".repeat(32),
    )
    .await;
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    // The client starts with `aa`; another component already saved `bb`, which
    // the server also rejects. The first gate entry adopts `bb`, the retry gets
    // 401 again, and the fallback performs exactly one real refresh to `dd`.
    let source = Arc::new(MemorySource::new(&"bb".repeat(32), &"44".repeat(32)));
    let client = Client::new(info, [0xaa; 32]).unwrap().with_refresh(
        Arc::clone(&source) as Arc<dyn CredentialSource>,
        RefreshGate::new(),
    );
    let value = client.call("get", &[]).await.unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 1);
    assert_eq!(source.saves.load(Ordering::SeqCst), 1);
    assert_eq!(source.load().unwrap().access_token, "dd".repeat(32));
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn client_does_not_refresh_twice_when_the_refreshed_token_is_also_rejected() {
    let socket = temp_socket("fake-client-refresh-single");
    let (state, server) = start_fake_provider_server_with_token(
        &socket,
        "ff".repeat(32),
        "dd".repeat(32),
        "ee".repeat(32),
    )
    .await;
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    let source = Arc::new(MemorySource::new(&"aa".repeat(32), &"44".repeat(32)));
    let client = Client::new(info, [0xaa; 32]).unwrap().with_refresh(
        Arc::clone(&source) as Arc<dyn CredentialSource>,
        RefreshGate::new(),
    );
    let error = client.call("get", &[]).await.unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(state.token_requests.load(Ordering::SeqCst), 1);
    assert_eq!(source.saves.load(Ordering::SeqCst), 1);
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn provider_client_answers_ping_with_pong() {
    let socket = temp_socket("fake-ping");
    let (state, server) = start_fake_provider_server(&socket, "aa".repeat(32)).await;
    state.ping_on_connect.store(true, Ordering::SeqCst);
    let info = ConnectionInfo {
        version: CONNECTION_INFO_VERSION,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        socket: Some(socket.to_string_lossy().into_owned()),
        endpoint: None,
        certificate: None,
    };
    let mut provider = ProviderClient::connect(info, [0xaa; 32]).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), provider.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event, ProviderEvent::Closed);
    assert!(state.pong_received.load(Ordering::SeqCst));
    server.abort();
    let _ = std::fs::remove_file(&socket);
}
