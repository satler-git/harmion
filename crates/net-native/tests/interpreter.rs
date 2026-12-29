use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{application, storage::Identity};
use harmion_protocol::interpreter::*;
use harmion_protocol::{self as protocol, *};
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::sync::watch;

mod support;
use support::OwnerApi;
use support::raw::{RawProvider, RawResponse, app_call, attach, manifest, registration_fields};

fn temp_socket(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "harmion-interpreter-{name}-{}-{}.sock",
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
    let context_store = store.clone();
    let server = tokio::spawn(async move {
        let _ = app::serve(listener, context_store, registration, receiver).await;
    });
    Node {
        owner,
        socket,
        stop,
        server,
    }
}

async fn issue_app(node: &Node, grants: GrantSpec) -> ([u8; 32], [u8; 32]) {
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
    (
        protocol::unhex(issued["app_id"].as_str().unwrap()).unwrap(),
        protocol::unhex(issued["credential"].as_str().unwrap()).unwrap(),
    )
}

async fn register_provider(
    node: &Node,
    credential: &[u8; 32],
    manifest: &ProviderManifest,
) -> Json {
    let response = app_call(
        &node.socket,
        Some(credential),
        "interpreter-register",
        &serde_json::to_vec(manifest).unwrap(),
    )
    .await;
    assert_eq!(response.status, 200, "register failed: {:?}", response.body);
    response.body
}

async fn call(node: &Node, credential: &[u8; 32], body: Json) -> RawResponse {
    app_call(
        &node.socket,
        Some(credential),
        "interpreter-call",
        &serde_json::to_vec(&body).unwrap(),
    )
    .await
}

async fn list(node: &Node, credential: &[u8; 32]) -> Json {
    let response = app_call(&node.socket, Some(credential), "interpreter-list", &[]).await;
    assert_eq!(response.status, 200, "list failed: {:?}", response.body);
    response.body
}

async fn watch(node: &Node, credential: &[u8; 32], body: Json) -> Json {
    let response = app_call(
        &node.socket,
        Some(credential),
        "interpreter-watch",
        &serde_json::to_vec(&body).unwrap(),
    )
    .await;
    assert_eq!(response.status, 200, "watch failed: {:?}", response.body);
    response.body
}

#[tokio::test]
async fn ws_v2_multiplexes_providers_and_keeps_connection_on_attach_rejection() {
    let node = start_node().await;
    let provider_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, provider_credential) = issue_app(&node, provider_grants.clone()).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into()],
    };
    let (_, caller_credential) = issue_app(&node, caller_grants).await;

    let first_manifest = manifest("wiki/a", &["wiki"]);
    let first = register_provider(&node, &provider_credential, &first_manifest).await;
    assert_eq!(first["status"], "approved");
    let (first_id, first_digest) = registration_fields(&first);
    let second_manifest = manifest("wiki/b", &["wiki"]);
    let second = register_provider(&node, &provider_credential, &second_manifest).await;
    let (second_id, second_digest) = registration_fields(&second);

    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    let attached = attach(&mut provider, &first_id, &first_digest).await;
    assert_eq!(attached["result"]["attached"], true);
    assert_eq!(attached["result"]["name"], "wiki/a");
    // Multiplexing: a second provider on the same connection.
    let attached = attach(&mut provider, &second_id, &second_digest).await;
    assert_eq!(attached["result"]["attached"], true);
    assert_eq!(attached["result"]["name"], "wiki/b");

    // Duplicate (provider_id, manifest_digest) on the same connection is -32012.
    let duplicate = attach(&mut provider, &first_id, &first_digest).await;
    assert_eq!(duplicate["error"]["code"], RPC_ALREADY_ATTACHED);
    // Wrong manifest_digest is -32013.
    let mismatch = attach(&mut provider, &first_id, &"00".repeat(32)).await;
    assert_eq!(mismatch["error"]["code"], RPC_DIGEST_MISMATCH);
    // Another app's approved provider is -32011.
    let other_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, other_credential) = issue_app(&node, other_grants).await;
    let other_manifest = manifest("wiki/other", &["wiki"]);
    let other = register_provider(&node, &other_credential, &other_manifest).await;
    let (other_id, other_digest) = registration_fields(&other);
    let mismatch = attach(&mut provider, &other_id, &other_digest).await;
    assert_eq!(mismatch["error"]["code"], RPC_PROVIDER_MISMATCH);
    // A pending registration is -32010 and still keeps the connection open.
    let occupied_manifest = manifest("wiki/occupied", &["wiki"]);
    let occupied = register_provider(&node, &other_credential, &occupied_manifest).await;
    assert_eq!(occupied["status"], "approved");
    let pending = register_provider(&node, &provider_credential, &occupied_manifest).await;
    assert_eq!(pending["status"], "pending");
    let (pending_id, pending_digest) = registration_fields(&pending);
    let rejected = attach(&mut provider, &pending_id, &pending_digest).await;
    assert_eq!(rejected["error"]["code"], RPC_NOT_APPROVED);

    // The connection remains usable after every rejected attach.
    let call_task = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "provider": "wiki/a",
            "provider_id": first_id,
            "manifest_digest": first_digest,
            "input": {"page": "a"},
            "timeout_ms": 5000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&caller_credential), "interpreter-call", &body).await
        })
    };
    let invoke = provider.read_json().await;
    assert_eq!(invoke["method"], RPC_INVOKE);
    assert_eq!(invoke["params"]["name"], "wiki/a");
    assert_eq!(invoke["params"]["provider_id"], first_id);
    assert_eq!(invoke["params"]["manifest_digest"], first_digest);
    let call_id = invoke["id"].clone();
    provider
        .send_json(&rpc_result(
            &call_id,
            json!({"status": "ok", "data": {"x": 1}, "displays": []}),
        ))
        .await;
    let response = call_task.await.unwrap();
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert_eq!(response.body["status"], "ok");
    assert_eq!(response.body["data"]["x"], 1);
    assert_eq!(response.body["provider_id"], first_id);
    assert_eq!(response.body["manifest_digest"], first_digest);
    assert_eq!(response.body["displays"], json!([]));
}

#[tokio::test]
async fn manifest_update_drains_old_generation_and_same_connection_reattach_promotes() {
    let node = start_node().await;
    let provider_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, provider_credential) = issue_app(&node, provider_grants).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into()],
    };
    let (_, caller_credential) = issue_app(&node, caller_grants).await;
    let first_manifest = manifest("wiki/a", &["wiki"]);
    let registered = register_provider(&node, &provider_credential, &first_manifest).await;
    let (provider_id, first_digest) = registration_fields(&registered);
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &first_digest).await["result"]["attached"],
        true
    );

    // Start a call on generation 1 and hold its response.
    let invocation = "aa".repeat(32);
    let old_call = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "invocation_id": invocation,
            "provider": "wiki/a",
            "input": {"page": "old"},
            "timeout_ms": 5000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&caller_credential), "interpreter-call", &body).await
        })
    };
    let old_invoke = provider.read_json().await;
    assert_eq!(old_invoke["method"], RPC_INVOKE);
    assert_eq!(old_invoke["params"]["manifest_digest"], first_digest);
    let old_call_id = old_invoke["id"].clone();

    // Updating the manifest changes the digest and drains the old generation.
    let mut updated_manifest = manifest("wiki/a", &["wiki"]);
    updated_manifest.title = "Updated title".into();
    let updated = register_provider(&node, &provider_credential, &updated_manifest).await;
    assert_eq!(updated["status"], "approved");
    let (same_id, second_digest) = registration_fields(&updated);
    assert_eq!(same_id, provider_id);
    assert_ne!(second_digest, first_digest);
    let detached = provider.read_json().await;
    assert_eq!(detached["method"], RPC_DETACHED);
    assert_eq!(detached["params"]["provider_id"], provider_id);
    assert_eq!(detached["params"]["manifest_digest"], first_digest);
    assert_eq!(detached["params"]["reason"], "manifest_updated");
    assert_eq!(detached["params"]["draining"], true);

    // New calls wait for a re-attach of the new digest.
    let unavailable = call(
        &node,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 1000}),
    )
    .await;
    assert_eq!(unavailable.status, 503);
    assert_eq!(unavailable.body["error"], "interpreter_unavailable");

    // The same connection may promote a new generation while the old drains.
    let promoted = attach(&mut provider, &provider_id, &second_digest).await;
    assert_eq!(promoted["result"]["attached"], true);
    assert_eq!(promoted["result"]["manifest_digest"], second_digest);

    let new_call = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "provider": "wiki/a",
            "input": {"page": "new"},
            "timeout_ms": 5000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&caller_credential), "interpreter-call", &body).await
        })
    };
    let new_invoke = provider.read_json().await;
    assert_eq!(new_invoke["method"], RPC_INVOKE);
    assert_eq!(new_invoke["params"]["manifest_digest"], second_digest);
    let new_call_id = new_invoke["id"].clone();

    // The old in-flight call still returns the digest captured at its start.
    provider
        .send_json(&rpc_result(
            &old_call_id,
            json!({"status": "ok", "data": {"generation": 1}}),
        ))
        .await;
    let old_response = old_call.await.unwrap();
    assert_eq!(old_response.status, 200, "{:?}", old_response.body);
    assert_eq!(old_response.body["manifest_digest"], first_digest);
    assert_eq!(old_response.body["data"]["generation"], 1);

    provider
        .send_json(&rpc_result(
            &new_call_id,
            json!({"status": "ok", "data": {"generation": 2}}),
        ))
        .await;
    let new_response = new_call.await.unwrap();
    assert_eq!(new_response.status, 200, "{:?}", new_response.body);
    assert_eq!(new_response.body["manifest_digest"], second_digest);
    assert_eq!(new_response.body["data"]["generation"], 2);
}

#[tokio::test]
async fn watch_resets_on_epoch_mismatch_and_hides_invisible_provider_activity() {
    let node = start_node().await;
    let wiki_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, wiki_credential) = issue_app(&node, wiki_grants).await;
    let ledger_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["ledger/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, ledger_credential) = issue_app(&node, ledger_grants).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into()],
    };
    let (caller_app, caller_credential) = issue_app(&node, caller_grants.clone()).await;

    let wiki_manifest = manifest("wiki/a", &["wiki"]);
    let wiki = register_provider(&node, &wiki_credential, &wiki_manifest).await;
    let (_, wiki_digest) = registration_fields(&wiki);
    let ledger_manifest = manifest("ledger/b", &["ledger"]);
    let ledger = register_provider(&node, &ledger_credential, &ledger_manifest).await;
    let (ledger_id, ledger_digest) = registration_fields(&ledger);

    let listed = list(&node, &caller_credential).await;
    let epoch = listed["watch_epoch"].as_str().unwrap().to_owned();
    let sequence = listed["sequence"].as_str().unwrap().to_owned();
    let names: Vec<_> = listed["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|provider| provider["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, vec!["wiki/a".to_owned()]);

    // Invisible provider activity (registration + connection) must not report
    // a visible change.
    let invisible_manifest = manifest("ledger/c", &["ledger"]);
    let _ = register_provider(&node, &ledger_credential, &invisible_manifest).await;
    let mut ledger_provider = RawProvider::connect(&node.socket, &ledger_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut ledger_provider, &ledger_id, &ledger_digest).await["result"]["attached"],
        true
    );
    let unchanged = watch(
        &node,
        &caller_credential,
        json!({
            "watch_epoch": epoch,
            "since_sequence": sequence,
            "wait_ms": 100,
        }),
    )
    .await;
    assert_eq!(unchanged["changed"], false);
    assert_eq!(unchanged["sequence"], sequence);

    // A visible change reports changed with a newer sequence.
    let mut updated_wiki = manifest("wiki/a", &["wiki"]);
    updated_wiki.description = "visible update".into();
    let _ = register_provider(&node, &wiki_credential, &updated_wiki).await;
    let changed = watch(
        &node,
        &caller_credential,
        json!({
            "watch_epoch": epoch,
            "since_sequence": sequence,
            "wait_ms": 1000,
        }),
    )
    .await;
    assert_eq!(changed["changed"], true);
    assert_ne!(changed["sequence"], sequence);

    // Epoch mismatch resets immediately.
    let reset = watch(
        &node,
        &caller_credential,
        json!({
            "watch_epoch": "00".repeat(32),
            "since_sequence": "0",
            "wait_ms": 20000,
        }),
    )
    .await;
    assert_eq!(reset["reset_required"], true);
    assert_eq!(reset["changed"], true);
    assert_eq!(reset["sequence"], "0");
    assert_eq!(reset["watch_epoch"], epoch);

    // The caller's own call_patterns change is visible.
    let new_sequence = changed["sequence"].as_str().unwrap().to_owned();
    let changed_grants = GrantSpec {
        call_patterns: vec!["wiki/*".into(), "ledger/*".into()],
        ..caller_grants
    };
    node.owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: hex(&caller_app),
                grants: changed_grants,
                revoked: false,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let grants_changed = watch(
        &node,
        &caller_credential,
        json!({
            "watch_epoch": epoch,
            "since_sequence": new_sequence,
            "wait_ms": 1000,
        }),
    )
    .await;
    assert_eq!(grants_changed["changed"], true);

    let _ = (wiki_digest, ledger_digest);
}

#[tokio::test]
async fn call_patterns_narrowing_cancels_unauthorized_inflight_call() {
    let node = start_node().await;
    let provider_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, provider_credential) = issue_app(&node, provider_grants).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into(), "ledger/*".into()],
    };
    let (caller_app, caller_credential) = issue_app(&node, caller_grants).await;
    let registered =
        register_provider(&node, &provider_credential, &manifest("wiki/a", &["wiki"])).await;
    let (provider_id, digest) = registration_fields(&registered);
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let task = {
        let socket = node.socket.clone();
        let credential = caller_credential;
        let body = serde_json::to_vec(&json!({
            "invocation_id": "21".repeat(32),
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&credential), "interpreter-call", &body).await
        })
    };
    let invoke = provider.read_json().await;
    assert_eq!(invoke["method"], RPC_INVOKE);

    node.owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: hex(&caller_app),
                grants: GrantSpec {
                    read: None,
                    write: None,
                    provide_patterns: Vec::new(),
                    call_patterns: vec!["ledger/*".into()],
                },
                revoked: false,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let cancel = provider.read_json().await;
    assert_eq!(cancel["method"], RPC_CANCEL);
    assert_eq!(cancel["params"]["call_id"], invoke["id"]);
    let response = task.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_cancelled");

    let denied = call(
        &node,
        &caller_credential,
        json!({"provider": "wiki/a", "input": {}, "timeout_ms": 1000}),
    )
    .await;
    assert_eq!(denied.status, 403, "{:?}", denied.body);
    assert_eq!(denied.body["error"], "forbidden");
}

#[tokio::test]
async fn graceful_switch_replaces_active_session_and_allows_old_reattach() {
    let node = start_node().await;
    let provider_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, provider_credential) = issue_app(&node, provider_grants).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into()],
    };
    let (_, caller_credential) = issue_app(&node, caller_grants).await;
    let registered =
        register_provider(&node, &provider_credential, &manifest("wiki/a", &["wiki"])).await;
    let (provider_id, digest) = registration_fields(&registered);
    let mut first = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut first, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let mut second = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut second, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let detached = first.read_json().await;
    assert_eq!(detached["method"], RPC_DETACHED);
    assert_eq!(detached["params"]["reason"], "replaced_by_new_session");
    assert_eq!(detached["params"]["draining"], true);

    // The demoted session had no in-flight calls, so the same connection can
    // take routing back without a stale -32012 duplicate.
    assert_eq!(
        attach(&mut first, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let detached = second.read_json().await;
    assert_eq!(detached["method"], RPC_DETACHED);
    assert_eq!(detached["params"]["reason"], "replaced_by_new_session");

    let task = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 5000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&caller_credential), "interpreter-call", &body).await
        })
    };
    let invoke = first.read_json().await;
    assert_eq!(invoke["method"], RPC_INVOKE);
    first
        .send_json(&rpc_result(
            &invoke["id"],
            json!({"status": "ok", "data": {"winner": "first"}}),
        ))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert_eq!(response.body["data"]["winner"], "first");
}

#[tokio::test]
async fn call_pins_conflict_and_cancel_authorization() {
    let node = start_node().await;
    let provider_grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: Vec::new(),
    };
    let (_, provider_credential) = issue_app(&node, provider_grants).await;
    let caller_grants = GrantSpec {
        read: None,
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: vec!["wiki/*".into()],
    };
    let (_, caller_credential) = issue_app(&node, caller_grants.clone()).await;
    let registered =
        register_provider(&node, &provider_credential, &manifest("wiki/a", &["wiki"])).await;
    let (provider_id, digest) = registration_fields(&registered);
    let mut provider = RawProvider::connect(&node.socket, &provider_credential, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let pinned_wrong = call(
        &node,
        &caller_credential,
        json!({
            "provider": "wiki/a",
            "provider_id": "00".repeat(32),
            "input": {},
            "timeout_ms": 1000,
        }),
    )
    .await;
    assert_eq!(pinned_wrong.status, 409, "{:?}", pinned_wrong.body);
    assert_eq!(pinned_wrong.body["error"], "interpreter_mismatch");

    let invocation = "31".repeat(32);
    let task = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "invocation_id": invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 10000,
        }))
        .unwrap();
        tokio::spawn(async move {
            app_call(&socket, Some(&caller_credential), "interpreter-call", &body).await
        })
    };
    let invoke = provider.read_json().await;
    assert_eq!(invoke["method"], RPC_INVOKE);
    let duplicate = call(
        &node,
        &caller_credential,
        json!({
            "invocation_id": invocation,
            "provider": "wiki/a",
            "input": {},
            "timeout_ms": 1000,
        }),
    )
    .await;
    assert_eq!(duplicate.status, 409, "{:?}", duplicate.body);
    assert_eq!(duplicate.body["error"], "invocation_id_conflict");

    let (_, other_credential) = issue_app(
        &node,
        GrantSpec {
            read: None,
            write: None,
            provide_patterns: Vec::new(),
            call_patterns: vec!["wiki/*".into()],
        },
    )
    .await;
    let forbidden = app_call(
        &node.socket,
        Some(&other_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": invocation})).unwrap(),
    )
    .await;
    assert_eq!(forbidden.status, 403, "{:?}", forbidden.body);
    let missing = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": "32".repeat(32)})).unwrap(),
    )
    .await;
    assert_eq!(missing.status, 404, "{:?}", missing.body);
    let cancelled = app_call(
        &node.socket,
        Some(&caller_credential),
        "interpreter-cancel",
        &serde_json::to_vec(&json!({"invocation_id": invocation})).unwrap(),
    )
    .await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    assert_eq!(cancelled.body["cancelled"], true);
    let response = task.await.unwrap();
    assert_eq!(response.status, 409, "{:?}", response.body);
    assert_eq!(response.body["error"], "interpreter_cancelled");
    let _ = caller_grants;
}
