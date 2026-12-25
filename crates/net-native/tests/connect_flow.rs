use harmion_client::{Client, ManagementClient, ProviderClient, ProviderEvent};
use harmion_domain::*;
use harmion_net_native::{
    NativeTransport, SharedStore, SystemHost, app, management, management_server, tls::TlsIdentity,
};
use harmion_node::{application, storage::Identity};
use harmion_protocol::connect::{ConnectionApproval, ConnectionCompleteRequest, ConnectionOffer};
use harmion_protocol::interpreter::{
    CONTRACT_VERSION, DefaultQuery, ProviderId, ProviderRegistration,
};
use harmion_protocol::{self as protocol, *};
use harmion_store_sqlite::SqliteStore;
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{net::UnixListener, sync::watch};

fn temp_socket(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "harmion-connect-flow-{name}-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

struct Sockets(PathBuf, PathBuf);
impl Drop for Sockets {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(&self.1);
    }
}

#[tokio::test]
async fn integrated_connection_approval_registers_provider_and_call_works() {
    let identity = Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let (_, admin) = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let sockets = Sockets(temp_socket("app"), temp_socket("management"));
    let app_listener = UnixListener::bind(&sockets.0).unwrap();
    let management_listener = UnixListener::bind(&sockets.1).unwrap();
    let info = ConnectionInfo {
        version: 2,
        cluster_id: hex(&identity.cluster.0),
        node_id: hex(&identity.node.0),
        certificate: None,
        endpoint: None,
        socket: Some(sockets.0.to_string_lossy().into_owned()),
    };
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: info.cluster_id.clone(),
        node_id: info.node_id.clone(),
        binding: PeerBinding::Https {
            certificate: hex(tls.certificate()),
            endpoint: "127.0.0.1:0".into(),
        },
    };
    let (stop, receiver) = watch::channel(false);
    let transport = Arc::new(NativeTransport {
        membership_signer: None,
        tls: tls.clone(),
        iroh: None,
        signed_https_roots: Vec::new(),
    });
    let context = Arc::new(management::Context::new(
        store.clone(),
        transport,
        registration.clone(),
    ));
    let management_task = tokio::spawn(management_server::serve(
        management_listener,
        context,
        receiver.clone(),
    ));
    let server = tokio::spawn(app::serve(
        app_listener,
        store.clone(),
        registration,
        receiver,
    ));
    let admin_client = ManagementClient::unix(&sockets.1);
    let anonymous = Client::anonymous(info.clone()).unwrap();
    let offer = ConnectionOffer {
        version: 2,
        name: "AntiWebUI".into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            call: true,
            provide: true,
            provide_names: vec!["ledger/balance".into(), "ledger/audit".into()],
        },
        provider: None,
        providers: vec![
            ProviderRegistration {
                name: "ledger/balance".into(),
                contract_version: CONTRACT_VERSION,
                input_schema: json!({"type": "object"}),
                output_schema: json!({"type": "object"}),
                default_query: Some(DefaultQuery {
                    kinds: vec!["ledger".into()],
                }),
            },
            ProviderRegistration {
                name: "ledger/audit".into(),
                contract_version: CONTRACT_VERSION,
                input_schema: json!({"type": "object"}),
                output_schema: json!({"type": "object"}),
                default_query: None,
            },
        ],
        provider_replace: false,
    };
    let started = anonymous.connect_start(&offer).await.unwrap();
    assert!(started.get("verification_url").is_none());
    let connection_id = started["connection_id"].as_str().unwrap().to_owned();
    let request_secret = started["request_secret"].as_str().unwrap().to_owned();
    let listed = admin_client.call("connect-list", &[]).await.unwrap();
    assert_eq!(listed["connections"][0]["name"], "AntiWebUI");
    assert_eq!(listed["connections"][0]["status"], "pending");
    assert_eq!(
        listed["connections"][0]["provider_names"],
        json!(["ledger/balance", "ledger/audit"])
    );
    let approved = admin_client
        .call(
            "connect-approve",
            &serde_json::to_vec(&ConnectionApproval {
                connection_id: connection_id.clone(),
                allow: true,
                replace: false,
                expires_at: None,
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
    assert_eq!(approved["provider_ids"][0], provider_id);
    let status = anonymous
        .call(
            "connect-status",
            &serde_json::to_vec(&protocol::connect::ConnectionStatusRequest {
                connection_id: connection_id.clone(),
                request_secret: request_secret.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status["status"], "approved");
    assert_eq!(status["provider_name"], "ledger/balance");
    assert_eq!(
        status["provider_names"],
        json!(["ledger/balance", "ledger/audit"])
    );
    let complete_request = ConnectionCompleteRequest {
        connection_id,
        request_secret,
    };
    let completed = anonymous.connect_complete(&complete_request).await.unwrap();
    let retried = anonymous.connect_complete(&complete_request).await.unwrap();
    assert_eq!(retried["code"], completed["code"]);
    assert_eq!(retried["client_id"], completed["client_id"]);
    assert_eq!(completed["provider"]["name"], "ledger/balance");
    assert!(completed["provider"].get("ticket").is_none());
    assert_eq!(
        completed["providers"],
        json!([
            {"provider_id": approved["provider_ids"][0], "name": "ledger/balance"},
            {"provider_id": approved["provider_ids"][1], "name": "ledger/audit"},
        ])
    );
    let client_id = completed["client_id"].as_str().unwrap();
    let code = completed["code"].as_str().unwrap();
    let tokens = anonymous.token_exchange(client_id, code).await.unwrap();
    let access: [u8; 32] = protocol::unhex(&tokens.access_token).unwrap();
    let app_client = Client::new(info.clone(), access).unwrap();
    let permissions = app_client.call("permissions", &[]).await.unwrap();
    assert_eq!(permissions["call"], true);
    assert_eq!(permissions["provide"], true);
    assert_eq!(
        permissions["provide_names"],
        json!(["ledger/audit", "ledger/balance"])
    );

    let content = ContentId([4; 32]);
    admin_client
        .save(&SaveRequest {
            request_id: RequestId([5; 32]),
            content_id: content,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("one".into()))].into(),
            },
        })
        .await
        .unwrap();
    let view = app_client.get(content).await.unwrap();
    let mut provider = ProviderClient::connect(
        info.clone(),
        access,
        ProviderId(protocol::unhex(&provider_id).unwrap()),
    )
    .await
    .unwrap();
    let call = json!({
        "provider": "ledger/balance",
        "contents": [{"id": hex(&content.0), "token": view["edit_token"]}],
        "timeout_ms": 5000,
    });
    let body = serde_json::to_vec(&call).unwrap();
    let task = {
        let client = Client::new(info.clone(), access).unwrap();
        tokio::spawn(async move { client.call("interpreter-call", &body).await })
    };
    let event = provider.next().await.unwrap();
    let ProviderEvent::Invocation { invocation, params } = event else {
        panic!("expected invocation");
    };
    assert_eq!(params.contents[0].content["body"], "one");
    provider
        .succeed(invocation, json!({"balance": "1.00"}), None)
        .await
        .unwrap();
    let result = task.await.unwrap().unwrap();
    assert_eq!(result["status"], "ok");
    assert_eq!(result["data"]["balance"], "1.00");

    // Re-approving the same OAuth client without Provide must close the live
    // Provider session, not merely reject the next call.
    let reduced = ConnectionOffer {
        version: 2,
        name: "AntiWebUI".into(),
        client_id: Some(client_id.to_owned()),
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            call: false,
            provide: false,
            provide_names: Vec::new(),
        },
        provider: None,
        providers: Vec::new(),
        provider_replace: false,
    };
    let started = anonymous.connect_start(&reduced).await.unwrap();
    admin_client
        .call(
            "connect-approve",
            &serde_json::to_vec(&ConnectionApproval {
                connection_id: started["connection_id"].as_str().unwrap().into(),
                allow: true,
                replace: false,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), provider.next())
            .await
            .unwrap()
            .unwrap(),
        ProviderEvent::Closed
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let withdrawing = ConnectionOffer {
        version: 2,
        name: "Withdraw".into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            call: false,
            provide: false,
            provide_names: Vec::new(),
        },
        provider: None,
        providers: Vec::new(),
        provider_replace: false,
    };
    let started = anonymous.connect_start(&withdrawing).await.unwrap();
    let withdraw_id = started["connection_id"].as_str().unwrap().to_owned();
    let withdraw_secret = started["request_secret"].as_str().unwrap().to_owned();
    let wrong_secret = anonymous
        .connect_cancel(&protocol::connect::ConnectionStatusRequest {
            connection_id: withdraw_id.clone(),
            request_secret: "00".repeat(32),
        })
        .await
        .unwrap_err();
    assert!(wrong_secret.is_status(404));
    let listed = admin_client.call("connect-list", &[]).await.unwrap();
    assert!(
        listed["connections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|connection| connection["connection_id"] == withdraw_id)
    );
    let cancelled = anonymous
        .connect_cancel(&protocol::connect::ConnectionStatusRequest {
            connection_id: withdraw_id.clone(),
            request_secret: withdraw_secret,
        })
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"], true);
    let listed = admin_client.call("connect-list", &[]).await.unwrap();
    assert!(
        listed["connections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|connection| connection["connection_id"] != withdraw_id)
    );
    let _ = admin;
    stop.send(true).unwrap();
    server.await.unwrap().unwrap();
    management_task.abort();
}
