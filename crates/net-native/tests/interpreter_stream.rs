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
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;

mod support;
use support::OwnerApi;
use support::raw::{RawProvider, RawResponse, app_call, attach, manifest, registration_fields};

fn temp_socket(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "harmion-interpreter-stream-{name}-{}-{}.sock",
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

async fn setup_provider(node: &Node) -> ([u8; 32], [u8; 32], String, String) {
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
    socket: &std::path::Path,
    credential: &[u8; 32],
    body: Json,
) -> tokio::task::JoinHandle<RawResponse> {
    let socket = socket.to_path_buf();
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

async fn send_start(provider: &mut RawProvider, call_id: &Json, total_bytes: u64, chunks: u64) {
    let call_id = call_id.as_str().unwrap();
    provider
        .send_json(&rpc_notification(
            RPC_RESULT_START,
            json!({"call_id": call_id, "total_bytes": total_bytes, "chunks": chunks}),
        ))
        .await;
}

#[tokio::test]
async fn chunked_responses_join_and_reject_bad_digest_and_displays() {
    let node = start_node().await;
    let (provider_credential, caller_credential, provider_id, digest) = setup_provider(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );

    // A 300 KiB response must be split into chunks and joined.
    let body_text = "x".repeat(300 * 1024);
    let envelope = json!({
        "status": "ok",
        "data": {"blob": body_text},
        "displays": [{"media_type": "text/markdown", "text": "# big"}],
    });
    let text = serde_json::to_string(&envelope).unwrap();
    assert!(text.len() > RECOMMENDED_CHUNK_BYTES);
    let chunks = split_result_chunks(&text).unwrap();
    let task = start_call(
        &node.socket,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 5000}),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    let call_id = invoke["id"].clone();
    send_start(
        &mut provider,
        &call_id,
        text.len() as u64,
        chunks.len() as u64,
    )
    .await;
    for (seq, chunk) in chunks.iter().enumerate() {
        provider
            .send_json(&rpc_notification(
                RPC_RESULT_CHUNK,
                json!({
                    "call_id": call_id.as_str().unwrap(),
                    "seq": seq,
                    "payload": chunk,
                }),
            ))
            .await;
    }
    let sha = protocol::hex(&protocol::owner::args_hash(text.as_bytes()));
    provider
        .send_json(&rpc_result(
            &call_id,
            json!({"chunked": true, "total_bytes": text.len(), "sha256": sha}),
        ))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert_eq!(response.body["status"], "ok");
    assert_eq!(
        response.body["data"]["blob"].as_str().unwrap().len(),
        300 * 1024
    );
    assert_eq!(response.body["displays"][0]["media_type"], "text/markdown");

    // A wrong sha256 rejects the assembled response with 502.
    let task = start_call(
        &node.socket,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 5000}),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    let call_id = invoke["id"].clone();
    send_start(
        &mut provider,
        &call_id,
        text.len() as u64,
        chunks.len() as u64,
    )
    .await;
    for (seq, chunk) in chunks.iter().enumerate() {
        provider
            .send_json(&rpc_notification(
                RPC_RESULT_CHUNK,
                json!({
                    "call_id": call_id.as_str().unwrap(),
                    "seq": seq,
                    "payload": chunk,
                }),
            ))
            .await;
    }
    provider
        .send_json(&rpc_result(
            &call_id,
            json!({
                "chunked": true,
                "total_bytes": text.len(),
                "sha256": "00".repeat(32),
            }),
        ))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 502, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_invalid_response");

    // Disallowed display media types are rejected.
    for media_type in ["text/html", "image/svg+xml"] {
        let task = start_call(
            &node.socket,
            &caller_credential,
            json!({"provider": "wiki/a", "input": {}, "timeout_ms": 5000}),
        )
        .await;
        let invoke = read_invoke(&mut provider).await;
        let call_id = invoke["id"].clone();
        let display = if media_type == "text/html" {
            json!({"media_type": media_type, "text": "<b>x</b>"})
        } else {
            json!({"media_type": media_type, "encoding": "base64", "data": "PHN2Zz4="})
        };
        provider
            .send_json(&rpc_result(
                &call_id,
                json!({"status": "ok", "data": {}, "displays": [display]}),
            ))
            .await;
        let response = task.await.unwrap();
        assert_eq!(response.status, 502, "{:?}", response.body);
        assert_eq!(response.body["error"], "interpreter_invalid_response");
    }
}

#[tokio::test]
async fn assembly_budget_rejects_excess_and_releases_on_cancel_timeout_and_disconnect() {
    let node = start_node().await;
    let (provider_credential, caller_credential, provider_id, digest) = setup_provider(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );

    let first_invocation = "01".repeat(32);
    let second_invocation = "02".repeat(32);
    let third_invocation = "03".repeat(32);
    let fourth_invocation = "04".repeat(32);
    let first = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": first_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let second = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": second_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let third = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": third_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let response = third.await.unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_buffer_exhausted");

    // Canceling one invocation releases its reservation.
    let cancel = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": first_invocation})).unwrap(),
    )
    .await;
    assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    assert_eq!(cancel.body["cancelled"], true);
    let response = first.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_cancelled");

    let fourth = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": fourth_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let cancel = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": fourth_invocation})).unwrap(),
    )
    .await;
    assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    let response = fourth.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);

    // A timeout also returns the reservation. `second` still holds 32 MiB.
    let fifth = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": "05".repeat(32),
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 200,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let response = fifth.await.unwrap();
    assert_eq!(response.status, 504, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_timeout");

    // The timed-out reservation is free: a fresh 32 MiB start is accepted.
    let sixth_invocation = "06".repeat(32);
    let sixth = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": sixth_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let cancel = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": sixth_invocation})).unwrap(),
    )
    .await;
    assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    let response = sixth.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    let cancel = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": second_invocation})).unwrap(),
    )
    .await;
    assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    let response = second.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);

    // WS disconnect fails in-flight calls and releases their reservations.
    let disconnect_one = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": "07".repeat(32),
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let disconnect_two = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": "08".repeat(32),
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    drop(provider);
    let response = disconnect_one.await.unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_unavailable");
    let response = disconnect_two.await.unwrap();
    assert_eq!(response.status, 503, "{:?}", response.body);

    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let after_one_invocation = "09".repeat(32);
    let after_two_invocation = "10".repeat(32);
    let after_one = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": after_one_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let after_two = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": after_two_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    for invocation in [after_one_invocation, after_two_invocation] {
        let cancel = app_call(
            &node.socket,
            Some(&caller_credential),
            "interpreter-cancel",
            &serde_json::to_vec(&json!({"invocation_id": invocation})).unwrap(),
        )
        .await;
        assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    }
    let response = after_one.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    let response = after_two.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
}

#[tokio::test]
async fn http_disconnect_cancels_and_releases_assembly_budget() {
    let node = start_node().await;
    let (provider_credential, caller_credential, provider_id, digest) = setup_provider(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );

    let disconnected_invocation = "11".repeat(32);
    let body = serde_json::to_vec(&json!({
        "invocation_id": disconnected_invocation,
        "provider": "wiki/a",
        "input": {},
        "timeout_ms": 10000,
    }))
    .unwrap();
    let mut stream = UnixStream::connect(&node.socket).await.unwrap();
    let header = format!(
        "POST /app/v1/interpreter-call HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
        protocol::TLS_NAME,
        hex(&caller_credential),
        body.len(),
    );
    stream.write_all(header.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    stream.flush().await.unwrap();
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    // Drop the caller HTTP connection while the response is pending.
    drop(stream);
    let cancel = loop {
        let message = provider.read_json().await;
        if message["method"] == RPC_CANCEL {
            break message;
        }
    };
    assert_eq!(cancel["params"]["call_id"], invoke["id"]);

    // The dropped call's reservation is returned: two fresh 32 MiB starts fit.
    let first_invocation = "12".repeat(32);
    let second_invocation = "13".repeat(32);
    let first = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": first_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    let second = start_call(
        &node.socket,
        &caller_credential,
        json!({
            "invocation_id": second_invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    send_start(&mut provider, &invoke["id"], 32 * 1024 * 1024, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    for invocation in [first_invocation, second_invocation] {
        let cancel = app_call(
            &node.socket,
            Some(&caller_credential),
            "interpreter-cancel",
            &serde_json::to_vec(&json!({"invocation_id": invocation})).unwrap(),
        )
        .await;
        assert_eq!(cancel.status, 200, "{:?}", cancel.body);
    }
    let response = first.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    let response = second.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
}

#[tokio::test]
async fn chunked_response_between_8_and_32_mib_is_returned() {
    let node = start_node().await;
    let (provider_credential, caller_credential, provider_id, digest) = setup_provider(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let blob = "y".repeat(9 * 1024 * 1024);
    let envelope = json!({"status": "ok", "data": {"blob": blob}, "displays": []});
    let text = serde_json::to_string(&envelope).unwrap();
    let chunks = split_result_chunks(&text).unwrap();
    let task = start_call(
        &node.socket,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 10000}),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    let call_id = invoke["id"].clone();
    send_start(
        &mut provider,
        &call_id,
        text.len() as u64,
        chunks.len() as u64,
    )
    .await;
    for (seq, chunk) in chunks.iter().enumerate() {
        provider
            .send_json(&rpc_notification(
                RPC_RESULT_CHUNK,
                json!({
                    "call_id": call_id.as_str().unwrap(),
                    "seq": seq,
                    "payload": chunk,
                }),
            ))
            .await;
    }
    let sha = protocol::hex(&protocol::owner::args_hash(text.as_bytes()));
    provider
        .send_json(&rpc_result(
            &call_id,
            json!({"chunked": true, "total_bytes": text.len(), "sha256": sha}),
        ))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert_eq!(
        response.body["data"]["blob"].as_str().unwrap().len(),
        9 * 1024 * 1024
    );
}

#[tokio::test]
async fn non_chunked_response_over_256_kib_is_rejected_as_invalid() {
    let node = start_node().await;
    let (provider_credential, caller_credential, provider_id, digest) = setup_provider(&node).await;
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let envelope = json!({
        "status": "ok",
        "data": {"blob": "x".repeat(300 * 1024)},
        "displays": [],
    });
    assert!(serde_json::to_vec(&envelope).unwrap().len() > RECOMMENDED_CHUNK_BYTES);
    let task = start_call(
        &node.socket,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 5000}),
    )
    .await;
    let invoke = read_invoke(&mut provider).await;
    provider
        .send_json(&rpc_result(&invoke["id"], envelope))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 502, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_invalid_response");
}
