use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{application, storage::Identity};
use harmion_protocol::connect::{
    ConnectionApproval, ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest,
    TokenRequest,
};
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
use support::raw::{RawProvider, app_call, attach, manifest, manifest_digest};

fn temp_socket(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "harmion-connect-flow-{name}-{}-{}.sock",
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

async fn public_call(node: &Node, operation: &str, body: &[u8]) -> Json {
    let response = app_call(&node.socket, None, operation, body).await;
    assert_eq!(
        response.status, 200,
        "{operation} failed: {:?}",
        response.body
    );
    response.body
}

async fn app_call_ok(node: &Node, credential: &[u8; 32], operation: &str, body: &[u8]) -> Json {
    let response = app_call(&node.socket, Some(credential), operation, body).await;
    assert_eq!(
        response.status, 200,
        "{operation} failed: {:?}",
        response.body
    );
    response.body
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

#[tokio::test]
async fn connect_start_v3_registers_providers_and_revoke_detaches_with_tombstone() {
    let node = start_node().await;
    let balance = manifest("ledger/balance", &["ledger"]);
    let audit = manifest("ledger/audit", &["ledger"]);
    let offer = ConnectionOffer {
        version: 3,
        name: "AntiWebUI".into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            provide_patterns: vec!["ledger/*".into()],
            call_patterns: vec!["ledger/*".into()],
        },
        providers: vec![balance.clone(), audit.clone()],
        provider_replace: false,
    };
    let started = public_call(&node, "connect-start", &serde_json::to_vec(&offer).unwrap()).await;
    let connection_id = started["connection_id"].as_str().unwrap().to_owned();
    let request_secret = started["request_secret"].as_str().unwrap().to_owned();

    let listed = node.owner.call("connect-list", &[]).await.unwrap();
    assert_eq!(listed["connections"][0]["name"], "AntiWebUI");
    assert_eq!(listed["connections"][0]["status"], "pending");
    assert_eq!(
        listed["connections"][0]["provider_names"],
        json!(["ledger/balance", "ledger/audit"])
    );

    let approved = node
        .owner
        .call(
            "connect-approve",
            &serde_json::to_vec(&ConnectionApproval {
                connection_id: connection_id.clone(),
                allow: true,
                replace: false,
                expires_at: None,
                expected_manifest_digests: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approved["status"], "approved");
    assert_eq!(
        approved["provider_names"],
        json!(["ledger/balance", "ledger/audit"])
    );
    assert_eq!(approved["provider_ids"].as_array().unwrap().len(), 2);
    let provider_id = approved["provider_id"].as_str().unwrap().to_owned();

    let status = public_call(
        &node,
        "connect-status",
        &serde_json::to_vec(&ConnectionStatusRequest {
            connection_id: connection_id.clone(),
            request_secret: request_secret.clone(),
        })
        .unwrap(),
    )
    .await;
    assert_eq!(status["status"], "approved");
    assert_eq!(
        status["provider_names"],
        json!(["ledger/balance", "ledger/audit"])
    );

    let completed = public_call(
        &node,
        "connect-complete",
        &serde_json::to_vec(&ConnectionCompleteRequest {
            connection_id,
            request_secret,
        })
        .unwrap(),
    )
    .await;
    assert_eq!(completed["providers"].as_array().unwrap().len(), 2);
    assert_eq!(completed["providers"][0]["name"], "ledger/balance");
    let client_id = completed["client_id"].as_str().unwrap().to_owned();
    let code = completed["code"].as_str().unwrap().to_owned();
    let tokens = public_call(
        &node,
        "oauth-token",
        &serde_json::to_vec(&TokenRequest::AuthorizationCode {
            client_id: client_id.clone(),
            code,
        })
        .unwrap(),
    )
    .await;
    let scope = tokens["scope"].as_str().unwrap();
    assert!(
        scope.contains("call:"),
        "scope should carry call patterns: {scope}"
    );
    assert!(
        scope.contains("provide:"),
        "scope should carry provide patterns: {scope}"
    );
    let access: [u8; 32] = protocol::unhex(tokens["access_token"].as_str().unwrap()).unwrap();
    let permissions = app_call_ok(&node, &access, "permissions", &[]).await;
    assert_eq!(permissions["provide_patterns"], json!(["ledger/*"]));
    assert_eq!(permissions["call_patterns"], json!(["ledger/*"]));

    let described = app_call_ok(
        &node,
        &access,
        "interpreter-describe",
        &serde_json::to_vec(&json!({"provider_id": provider_id})).unwrap(),
    )
    .await;
    assert_eq!(described["name"], "ledger/balance");
    let digest = described["manifest_digest"].as_str().unwrap().to_owned();
    assert_eq!(digest, manifest_digest(&balance));

    let mut provider = RawProvider::connect(&node.socket, &access, None)
        .await
        .unwrap();
    assert_eq!(
        attach(&mut provider, &provider_id, &digest).await["result"]["attached"],
        true
    );
    let task = {
        let socket = node.socket.clone();
        let body = serde_json::to_vec(&json!({
            "provider": "ledger/balance",
            "input": {},
            "timeout_ms": 5000,
        }))
        .unwrap();
        tokio::spawn(
            async move { app_call(&socket, Some(&access), "interpreter-call", &body).await },
        )
    };
    let invoke = provider.read_json().await;
    assert_eq!(invoke["method"], RPC_INVOKE);
    assert_eq!(invoke["params"]["name"], "ledger/balance");
    provider
        .send_json(&rpc_result(
            &invoke["id"],
            json!({"status": "ok", "data": {"balance": "1.00"}}),
        ))
        .await;
    let response = task.await.unwrap();
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert_eq!(response.body["data"]["balance"], "1.00");

    // Revoking the approved Provider detaches it immediately and creates a
    // tombstone for the name.
    let revoked = node
        .owner
        .call(
            "interpreter-revoke",
            &serde_json::to_vec(&json!({"provider_id": provider_id})).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["revoked"], true);
    let detached = provider.read_json().await;
    assert_eq!(detached["method"], RPC_DETACHED);
    assert_eq!(detached["params"]["provider_id"], provider_id);
    assert_eq!(detached["params"]["reason"], "revoked");
    assert_eq!(detached["params"]["draining"], false);

    let listed = node.owner.call("interpreter-list", &[]).await.unwrap();
    let providers = listed["providers"].as_array().unwrap();
    let revoked_row = providers
        .iter()
        .find(|provider| provider["provider_id"] == provider_id)
        .unwrap();
    assert_eq!(revoked_row["status"], "revoked");
    assert_eq!(revoked_row["tombstone"], true);
    assert!(
        listed["tombstones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "ledger/balance")
    );

    // Re-registering the tombstoned name must be pending, not auto-approved.
    let registered = app_call_ok(
        &node,
        &access,
        "interpreter-register",
        &serde_json::to_vec(&balance).unwrap(),
    )
    .await;
    assert_eq!(registered["status"], "pending");
    let new_provider_id = registered["provider_id"].as_str().unwrap().to_owned();
    assert_ne!(new_provider_id, provider_id);
    let new_digest = registered["manifest_digest"].as_str().unwrap().to_owned();
    assert_eq!(new_digest, digest);

    // Owner approval clears the tombstone.
    let approved = node
        .owner
        .call(
            "interpreter-approve",
            &serde_json::to_vec(&json!({
                "provider_id": new_provider_id,
                "expected_manifest_digest": new_digest,
                "replace": false,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approved["status"], "approved");
    let listed = node.owner.call("interpreter-list", &[]).await.unwrap();
    assert!(listed["tombstones"].as_array().unwrap().is_empty());
    let described = app_call_ok(
        &node,
        &access,
        "interpreter-describe",
        &serde_json::to_vec(&json!({"provider_id": new_provider_id})).unwrap(),
    )
    .await;
    assert_eq!(described["status"], "approved");
}

#[tokio::test]
async fn interpreter_list_excludes_an_approved_name_from_active_tombstones() {
    let node = start_node().await;
    let grants = GrantSpec {
        read: Some(FilterSpec::All),
        write: None,
        provide_patterns: vec!["ledger/*".into()],
        call_patterns: Vec::new(),
    };
    let owner_app = issue_app(&node, grants.clone()).await;
    let other_app = issue_app(&node, grants).await;
    let shared = manifest("ledger/shared", &["ledger"]);

    let approved = app_call_ok(
        &node,
        &owner_app,
        "interpreter-register",
        &serde_json::to_vec(&shared).unwrap(),
    )
    .await;
    assert_eq!(approved["status"], "approved");
    let approved_id = approved["provider_id"].as_str().unwrap().to_owned();

    // A second app registers the occupied name: it becomes pending.
    let pending = app_call_ok(
        &node,
        &other_app,
        "interpreter-register",
        &serde_json::to_vec(&shared).unwrap(),
    )
    .await;
    assert_eq!(pending["status"], "pending");
    let pending_id = pending["provider_id"].as_str().unwrap().to_owned();

    // Revoking the pending row must not create a tombstone while the name
    // still has an approved Provider.
    let revoked = node
        .owner
        .call(
            "interpreter-revoke",
            &serde_json::to_vec(&json!({"provider_id": pending_id})).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked["status"], "revoked");

    let listed = node.owner.call("interpreter-list", &[]).await.unwrap();
    assert!(
        listed["tombstones"].as_array().unwrap().is_empty(),
        "an approved name is not tombstoned: {listed}"
    );
    let providers = listed["providers"].as_array().unwrap();
    let approved_row = providers
        .iter()
        .find(|provider| provider["provider_id"] == approved_id.as_str())
        .unwrap();
    assert_eq!(approved_row["status"], "approved");
    assert_eq!(approved_row["tombstone"], false);
    let revoked_row = providers
        .iter()
        .find(|provider| provider["provider_id"] == pending_id.as_str())
        .unwrap();
    assert_eq!(revoked_row["status"], "revoked");
    assert_eq!(revoked_row["tombstone"], false);

    // Once the approved Provider is revoked, the name becomes an active
    // tombstone again.
    node.owner
        .call(
            "interpreter-revoke",
            &serde_json::to_vec(&json!({"provider_id": approved_id})).unwrap(),
        )
        .await
        .unwrap();
    let listed = node.owner.call("interpreter-list", &[]).await.unwrap();
    assert!(
        listed["tombstones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "ledger/shared"),
        "{listed}"
    );
    let providers = listed["providers"].as_array().unwrap();
    let revoked_row = providers
        .iter()
        .find(|provider| provider["provider_id"] == pending_id.as_str())
        .unwrap();
    assert_eq!(revoked_row["tombstone"], true);
}
