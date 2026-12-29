use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{application, storage::Identity};
use harmion_protocol::interpreter::*;
use harmion_protocol::{self as protocol, *};
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::watch;

mod support;
use support::OwnerApi;
use support::raw::{RawProvider, RawResponse, app_call, attach, manifest, registration_fields};

fn temp_socket(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "harmion-interpreter-sdk-{name}-{}-{}.sock",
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

async fn start_node(heartbeat: Option<(Duration, Duration)>) -> Node {
    let identity = Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let _ = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    if let Some((ping, pong)) = heartbeat {
        store.set_provider_heartbeat(ping, pong);
    }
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

async fn setup(node: &Node) -> ([u8; 32], [u8; 32], String, String) {
    let provider_credential = issue_app(
        node,
        GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            provide_patterns: vec!["wiki/*".into()],
            call_patterns: Vec::new(),
        },
    )
    .await;
    let caller_credential = issue_app(
        node,
        GrantSpec {
            read: None,
            write: None,
            provide_patterns: Vec::new(),
            call_patterns: vec!["wiki/*".into()],
        },
    )
    .await;
    let response = app_call(
        &node.socket,
        Some(&provider_credential),
        "interpreter-register",
        &serde_json::to_vec(&manifest("wiki/a", &["wiki"])).unwrap(),
    )
    .await;
    assert_eq!(response.status, 200, "{:?}", response.body);
    let (provider_id, digest) = registration_fields(&response.body);
    (provider_credential, caller_credential, provider_id, digest)
}

async fn start_call(
    node: &Node,
    credential: &[u8; 32],
    body: Json,
) -> tokio::task::JoinHandle<RawResponse> {
    let socket = node.socket.clone();
    let credential = *credential;
    let body = serde_json::to_vec(&body).unwrap();
    tokio::spawn(
        async move { app_call(&socket, Some(&credential), "interpreter-call", &body).await },
    )
}

async fn read_invoke(provider: &mut RawProvider) -> Json {
    loop {
        let message = provider.read_json().await;
        if message["method"] == RPC_INVOKE {
            return message;
        }
    }
}

#[tokio::test]
async fn provider_ws_v2_pong_timeout_fails_inflight_calls() {
    let node = start_node(Some((
        Duration::from_millis(100),
        Duration::from_millis(150),
    )))
    .await;
    let (provider_credential, caller_credential, provider_id, digest) = setup(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let task = start_call(
        &node,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 10000}),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    assert_eq!(invoke["method"], RPC_INVOKE);
    // The Provider never answers Pings or the invocation: the node must detect
    // the half-open connection and fail the in-flight call with 503.
    let response = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_unavailable");
    let close = provider.read_close().await;
    assert_eq!(close.map(|(code, _)| code), Some(1001));
}

#[tokio::test]
async fn provider_ws_v2_detach_request_fails_inflight_and_oversized_frame_closes_1009() {
    let node = start_node(None).await;
    let (provider_credential, caller_credential, provider_id, digest) = setup(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let task = start_call(
        &node,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 10000}),
    )
    .await;
    let _invoke = read_invoke(&mut provider).await;
    provider
        .send_json(&rpc_request(
            &json!("detach-1"),
            RPC_DETACH,
            json!({"provider_id": provider_id}),
        ))
        .await;
    let detached = provider.read_json().await;
    assert_eq!(detached["id"], "detach-1");
    assert_eq!(detached["result"]["detached"], true);
    let response = task.await.unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);
    let response = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-call",
        &serde_json::to_vec(&json!({
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 1000,
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(response.status, 503, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_unavailable");

    // Re-attach and send a frame above the 1 MiB WS limit.
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let oversized = "x".repeat(MAX_WS_FRAME_BYTES + 1);
    provider.send_text(&oversized).await;
    let close = provider.read_close().await;
    assert_eq!(close.map(|(code, _)| code), Some(1009));

    // A frame whose declared length exceeds the generic protocol frame cap
    // must also close with 1009 (not a protocol error 1002).
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    provider
        .send_oversized_declared_frame(2 * 1024 * 1024 + 1)
        .await;
    let close = provider.read_close().await;
    assert_eq!(close.map(|(code, _)| code), Some(1009));

    // Origin-bearing Provider upgrades are rejected with 403.
    assert_eq!(
        RawProvider::connect(&node.socket, &provider_credential, Some("http://localhost"))
            .await
            .err(),
        Some(403)
    );
}

#[tokio::test]
async fn revoke_self_closes_provider_ws_and_fails_inflight_call() {
    let node = start_node(None).await;
    let (provider_credential, caller_credential, provider_id, digest) = setup(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let task = start_call(
        &node,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 10000}),
    )
    .await;
    let _invoke = read_invoke(&mut provider).await;
    let revoked = app_call(&node.socket, Some(&provider_credential), "revoke-self", &[]).await;
    assert_eq!(revoked.status, 200, "{:?}", revoked.body);
    assert_eq!(revoked.body["revoked"], true);
    let response = task.await.unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);
    let close = provider.read_close().await;
    assert_eq!(close.map(|(code, _)| code), Some(1000));
}
