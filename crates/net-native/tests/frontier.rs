use harmion_client::{ApiErrorCode, Client, FrontierWait};
use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, peer, tls::TlsIdentity};
use harmion_node::{
    access::Credential,
    application::{self as node_app, Host},
    frontier::Frontier,
    membership::{self, Peer},
    storage::{Identity, Store},
};
use harmion_protocol::*;
use harmion_store_sqlite::SqliteStore;

mod support;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, body::Bytes};
use hyper_util::rt::TokioIo;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use support::OwnerApi;
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
};

async fn bounded_sync(
    future: impl std::future::Future<
        Output = Result<harmion_net_native::sync::SyncReport, harmion_net_native::Error>,
    >,
) -> Result<harmion_net_native::sync::SyncReport, harmion_net_native::Error> {
    tokio::time::timeout(std::time::Duration::from_secs(30), future)
        .await
        .expect("sync round must converge within the bounded wait")
}

struct Node {
    identity: Identity,
    store: SharedStore<SqliteStore>,
    tls: Arc<TlsIdentity>,
    #[allow(dead_code)]
    admin: Credential,
    endpoint: String,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), harmion_net_native::Error>>,
}

impl Node {
    async fn start(n: u8) -> Self {
        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([n; 32]),
            epoch: LogEpoch([n; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).unwrap();
        let (_, admin) = node_app::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
        let store = SharedStore::new(db);
        let tls = Arc::new(TlsIdentity::generate().unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(peer::serve(listener, store.clone(), tls.clone(), receiver));
        Self {
            identity,
            store,
            tls,
            admin,
            endpoint,
            stop,
            task,
        }
    }

    fn binding(&self) -> Peer {
        Peer {
            node: self.identity.node,
            key: membership::PeerKey::TlsCertificate(self.tls.certificate().to_vec()),
            endpoint: self.endpoint.clone(),
            retired: false,
        }
    }

    async fn approve(&self, other: &Node) {
        peer::approve(
            &self.store,
            harmion_node::access::Actor::Owner,
            SystemHost.now_micros(),
            self.identity.cluster,
            other.binding(),
        )
        .await
        .unwrap();
    }

    async fn start_app(&self) -> AppServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let info = ConnectionInfo {
            version: 2,
            cluster_id: hex(&self.identity.cluster.0),
            node_id: hex(&self.identity.node.0),
            certificate: Some(hex(self.tls.certificate())),
            endpoint: Some(endpoint),
            socket: None,
        };
        let registration = PeerRegistration {
            version: 2,
            signing_key: None,
            cluster_root: None,
            cluster_id: info.cluster_id.clone(),
            node_id: info.node_id.clone(),
            binding: PeerBinding::Https {
                certificate: info.certificate.clone().unwrap(),
                endpoint: self.endpoint.clone(),
            },
        };
        let owner = OwnerApi::start(
            self.store.clone(),
            self.tls.clone(),
            registration.clone(),
            None,
        )
        .await;
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(app::serve_tls(
            listener,
            self.store.clone(),
            self.tls.clone(),
            registration,
            receiver,
        ));
        AppServer {
            info,
            admin: self.admin.clone(),
            owner,
            stop,
            task,
        }
    }

    async fn finish(self) {
        self.stop.send(true).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

struct AppServer {
    info: ConnectionInfo,
    #[allow(dead_code)]
    admin: Credential,
    owner: OwnerApi,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), harmion_net_native::Error>>,
}

impl AppServer {
    fn client(&self) -> Client {
        Client::new(self.info.clone(), *self.admin.expose_bytes()).unwrap()
    }

    fn client_with(&self, credential: &[u8; 32]) -> Client {
        Client::new(self.info.clone(), *credential).unwrap()
    }

    async fn issue_app(&self, read: bool, write: bool) -> ([u8; 32], [u8; 32]) {
        let grants = GrantSpec {
            read: read.then_some(FilterSpec::All),
            write: write.then_some(FilterSpec::All),
            call: false,
            provide: false,
            provide_names: Vec::new(),
        };
        let issued = self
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
            unhex(issued["credential"].as_str().unwrap()).unwrap(),
            unhex(issued["app_id"].as_str().unwrap()).unwrap(),
        )
    }

    async fn finish(self) {
        self.stop.send(true).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

fn wait_body(frontier: &Frontier, timeout_ms: Option<u64>) -> Vec<u8> {
    let mut value = serde_json::json!({"frontier": frontier.encode_hex()});
    if let Some(timeout_ms) = timeout_ms {
        value["timeout_ms"] = serde_json::json!(timeout_ms);
    }
    serde_json::to_vec(&value).unwrap()
}

async fn current_frontier(client: &Client) -> Frontier {
    let value = client.call("frontier", &[]).await.unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 1);
    assert!(object.contains_key("frontier"));
    let text = object["frontier"].as_str().unwrap();
    assert_eq!(text.len(), 144);
    assert!(
        text.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    Frontier::parse_hex(text).unwrap()
}

async fn assert_wait(client: &Client, body: Vec<u8>, accepted: bool) {
    let value = client.call("frontier-wait", &body).await.unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 2);
    assert_eq!(value["accepted"], accepted);
    assert_eq!(value["timed_out"], !accepted);
}

async fn raw_call(
    info: &ConnectionInfo,
    credential: &[u8; 32],
    operation: &str,
    body: &[u8],
) -> (u16, serde_json::Value) {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(
            unhex_bytes(info.certificate.as_deref().unwrap(), 65536).unwrap(),
        ))
        .unwrap();
    let config =
        rustls::ClientConfig::builder_with_provider(harmion_net_native::crypto_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(info.endpoint.as_deref().unwrap())
        .await
        .unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(TLS_NAME.try_into().unwrap(), tcp)
        .await
        .unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    let task = tokio::spawn(connection);
    let request = Request::post(format!("/app/v1/{operation}"))
        .header("host", TLS_NAME)
        .header("authorization", format!("Bearer {}", hex(credential)))
        .header("content-type", "application/octet-stream")
        .body(Full::new(Bytes::from(body.to_vec())))
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = Limited::new(response.into_body(), MAX_APP_RESPONSE_BYTES)
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    drop(sender);
    task.abort();
    (status, value)
}

async fn raw_error(
    info: &ConnectionInfo,
    credential: &[u8; 32],
    operation: &str,
    body: &[u8],
    status: u16,
    code: &str,
) {
    let (actual, value) = raw_call(info, credential, operation, body).await;
    assert_eq!(actual, status);
    assert_eq!(value, serde_json::json!({"error": code}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frontier_tracks_local_log_validation_and_permissions() {
    let node = Node::start(1).await;
    let server = node.start_app().await;
    let client = server.client();
    let capabilities = client.call("capabilities", &[]).await.unwrap();
    let methods = capabilities["methods"].as_array().unwrap();
    assert!(methods.iter().any(|method| method == "frontier"));
    assert!(methods.iter().any(|method| method == "frontier-wait"));

    let initial = current_frontier(&client).await;
    assert_eq!(initial.node, node.identity.node);
    assert_eq!(initial.epoch, node.identity.epoch);
    assert_eq!(initial.high, 0);
    assert_eq!(client.frontier().await.unwrap(), initial);
    // The body is not accepted for `/frontier`.
    assert!(matches!(
        client.call("frontier", b"{}").await,
        Err(error) if error.is_status(400)
    ));
    // A zero-high frontier is immediately accepted even without a peer.
    let empty = Frontier::new(NodeId([9; 32]), LogEpoch([9; 32]), 0);
    assert_wait(&client, wait_body(&empty, None), true).await;
    assert_eq!(
        client.frontier_wait(&empty, None).await.unwrap(),
        FrontierWait::ACCEPTED
    );
    // Default timeout is 10000; timeout_ms 0 is an immediate check.
    let future = Frontier::new(initial.node, initial.epoch, 1);
    assert_wait(&client, wait_body(&future, Some(0)), false).await;
    assert_eq!(
        client.frontier_wait(&future, Some(0)).await.unwrap(),
        FrontierWait::TIMED_OUT
    );
    assert!(matches!(
        client.frontier_wait(&future, Some(30_001)).await,
        Err(harmion_client::Error::InvalidRequest)
    ));
    // Omitting timeout_ms defaults to 10000 and still works for an accepted target.
    assert_wait(&client, wait_body(&initial, None), true).await;

    // A local commit advances the frontier and wakes an existing wait.
    let info = &server;
    let saver = info.client();
    let create = SaveRequest {
        request_id: RequestId([1; 32]),
        content_id: ContentId([2; 32]),
        command: Command::Create {
            fields: [(Field::Body, Value::Body("one".into()))].into(),
        },
    };
    let waiter_client = info.client();
    let wait_task = tokio::spawn(async move {
        waiter_client
            .call("frontier-wait", &wait_body(&future, Some(3000)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    saver.save(&create).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        serde_json::json!({"accepted": true, "timed_out": false})
    );
    let after = current_frontier(&client).await;
    assert_eq!(after.high, 1);

    // Own old epoch cannot be reached; unknown peers are 404.
    let old_epoch = Frontier::new(after.node, LogEpoch([77; 32]), 1);
    let admin_bytes = *node.admin.expose_bytes();
    let error = client.frontier_wait(&old_epoch, Some(0)).await.unwrap_err();
    assert_eq!(error.status(), Some(409));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::FrontierEpochMismatch));
    assert_eq!(
        error.api().unwrap().json().unwrap()["error"],
        "frontier_epoch_mismatch"
    );
    raw_error(
        &server.info,
        &admin_bytes,
        "frontier-wait",
        &wait_body(&old_epoch, Some(0)),
        409,
        "frontier_epoch_mismatch",
    )
    .await;
    let unknown = Frontier::new(NodeId([78; 32]), LogEpoch([78; 32]), 1);
    let error = client.frontier_wait(&unknown, Some(0)).await.unwrap_err();
    assert_eq!(error.status(), Some(404));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::NotFound));
    raw_error(
        &server.info,
        &admin_bytes,
        "frontier-wait",
        &wait_body(&unknown, Some(0)),
        404,
        "not_found",
    )
    .await;
    raw_error(
        &server.info,
        &admin_bytes,
        "frontier-wait",
        b"{}",
        400,
        "invalid_request",
    )
    .await;

    // A known peer without a cursor waits; an advanced cursor accepts.
    let peer_node = NodeId([79; 32]);
    let peer_epoch = LogEpoch([79; 32]);
    let cluster = node.identity.cluster;
    node.store
        .run(move |s| {
            membership::approve(
                s,
                0,
                harmion_node::access::Actor::Owner,
                cluster,
                Peer {
                    node: peer_node,
                    key: membership::PeerKey::Iroh([79; 32]),
                    endpoint: String::new(),
                    retired: false,
                },
            )
        })
        .await
        .unwrap();
    let remote = Frontier::new(peer_node, peer_epoch, 2);
    assert_wait(&client, wait_body(&remote, Some(0)), false).await;
    node.store
        .run(move |s| s.transaction(|tx| tx.set_cursor(peer_node, peer_epoch, 2)))
        .await
        .unwrap();
    assert_wait(&client, wait_body(&remote, Some(0)), true).await;
    // Cursors are keyed by (sender, epoch): another epoch does not reuse the
    // old cursor, and the old epoch does not inherit the new one.
    let peer_new_epoch = LogEpoch([80; 32]);
    let new_epoch_frontier = Frontier::new(peer_node, peer_new_epoch, 1);
    assert_wait(&client, wait_body(&new_epoch_frontier, Some(0)), false).await;
    node.store
        .run(move |s| s.transaction(|tx| tx.set_cursor(peer_node, peer_new_epoch, 1)))
        .await
        .unwrap();
    assert_wait(&client, wait_body(&new_epoch_frontier, Some(0)), true).await;
    let old_epoch_higher = Frontier::new(peer_node, peer_epoch, 3);
    assert_wait(&client, wait_body(&old_epoch_higher, Some(0)), false).await;

    // Retiring a peer wakes an active wait and makes it 404.
    let waiting = server.client();
    let pending = old_epoch_higher;
    let wait_task = tokio::spawn(async move {
        waiting
            .call("frontier-wait", &wait_body(&pending, Some(3000)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    server.owner.call("retire", &peer_node.0).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Err(error) if error.is_status(404)));
    assert!(matches!(
        client
            .call("frontier-wait", &wait_body(&remote, Some(0)))
            .await,
        Err(error) if error.is_status(404)
    ));

    // A Read grant is required; write-only and revoked credentials fail.
    let (write_only_bytes, _) = server.issue_app(false, true).await;
    let write_only = server.client_with(&write_only_bytes);
    let error = write_only.frontier().await.unwrap_err();
    assert_eq!(error.status(), Some(403));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::Forbidden));
    raw_error(
        &server.info,
        &write_only_bytes,
        "frontier-wait",
        &wait_body(&after, Some(0)),
        403,
        "forbidden",
    )
    .await;
    let error = write_only.frontier_wait(&after, Some(0)).await.unwrap_err();
    assert_eq!(error.status(), Some(403));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::Forbidden));
    let (reader_bytes, reader_id) = server.issue_app(true, false).await;
    let reader = server.client_with(&reader_bytes);
    let _ = current_frontier(&reader).await;
    server
        .owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: hex(&reader_id),
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                revoked: true,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let error = reader.frontier().await.unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::Unauthenticated));
    let error = reader.frontier_wait(&after, Some(0)).await.unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(error.api_code(), Some(&ApiErrorCode::Unauthenticated));
    raw_error(
        &server.info,
        &reader_bytes,
        "frontier",
        &[],
        401,
        "unauthenticated",
    )
    .await;

    // Credential expiry also ends a pending wait with 401.
    let expires_at = SystemHost.now_micros() + 700_000;
    let issued = server
        .owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                expires_at: expires_at.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let expiring_bytes: [u8; 32] = unhex(issued["credential"].as_str().unwrap()).unwrap();
    let expiring = server.client_with(&expiring_bytes);
    let pending = Frontier::new(after.node, after.epoch, after.high + 1);
    let wait_task = tokio::spawn(async move {
        expiring
            .call("frontier-wait", &wait_body(&pending, Some(3000)))
            .await
    });
    let outcome = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Err(error) if error.is_status(401)));

    // Strict request validation.
    let valid = after.encode_hex();
    let short = &valid[..143];
    let upper = format!("{}A", &valid[..143]);
    for body in [
        b"{}".to_vec(),
        br#"{"timeout_ms":0}"#.to_vec(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":30001}}"#).into_bytes(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":-1}}"#).into_bytes(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":1.5}}"#).into_bytes(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":18446744073709551616}}"#).into_bytes(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":"0"}}"#).into_bytes(),
        format!(r#"{{"frontier":"{valid}","timeout_ms":0,"x":1}}"#).into_bytes(),
        format!(r#"{{"frontier":"{short}"}}"#).into_bytes(),
        format!(r#"{{"frontier":"{upper}"}}"#).into_bytes(),
    ] {
        let outcome = client.call("frontier-wait", &body).await;
        let expected = matches!(&outcome, Err(error) if error.is_status(400));
        assert!(
            expected,
            "body {:?} -> {outcome:?}",
            String::from_utf8_lossy(&body)
        );
    }

    server.finish().await;
    node.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frontier_wait_wakes_on_peer_page_commit_and_revocation() {
    let a = Node::start(1).await;
    let b = Node::start(2).await;
    a.approve(&b).await;
    b.approve(&a).await;
    let a_server = a.start_app().await;
    let b_server = b.start_app().await;
    let a_client = a_server.client();
    let b_client = b_server.client();

    let create = SaveRequest {
        request_id: RequestId([3; 32]),
        content_id: ContentId([4; 32]),
        command: Command::Create {
            fields: [(Field::Body, Value::Body("synced".into()))].into(),
        },
    };
    a_client.save(&create).await.unwrap();
    let target = current_frontier(&a_client).await;
    assert_eq!(target.high, 1);
    // Before synchronization B has not accepted A's frontier.
    assert_wait(&b_client, wait_body(&target, Some(50)), false).await;

    let waiting = b_server.client();
    let body = wait_body(&target, Some(3000));
    let wait_task = tokio::spawn(async move { waiting.call("frontier-wait", &body).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = Instant::now();
    bounded_sync(peer::sync_once(&b.store, &b.tls, a.identity.node))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        serde_json::json!({"accepted": true, "timed_out": false})
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        b_client.get(ContentId([4; 32])).await.unwrap()["content"]["body"],
        "synced"
    );

    // Revoking the app while it is waiting ends the wait with 401.
    let (reader_bytes, reader_id) = b_server.issue_app(true, false).await;
    let current = current_frontier(&b_client).await;
    let future = Frontier::new(current.node, current.epoch, current.high + 1);
    let wait_client = b_server.client_with(&reader_bytes);
    let request_body = wait_body(&future, Some(3000));
    let wait_task =
        tokio::spawn(async move { wait_client.call("frontier-wait", &request_body).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    b_server
        .owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: hex(&reader_id),
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                revoked: true,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Err(error) if error.is_status(401)));

    // Removing Read without revoking the credential also ends the wait, with 403.
    let (reader_bytes, reader_id) = b_server.issue_app(true, false).await;
    let wait_client = b_server.client_with(&reader_bytes);
    let body = wait_body(&future, Some(3000));
    let wait_task = tokio::spawn(async move { wait_client.call("frontier-wait", &body).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    b_server
        .owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: hex(&reader_id),
                grants: GrantSpec {
                    read: None,
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                revoked: false,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Err(error) if error.is_status(403)));

    b_server.finish().await;
    a_server.finish().await;
    a.finish().await;
    b.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frontier_wait_covers_batch_attributes_kinds_delete_and_conflicts() {
    use batch::{BatchOperation, SaveBatch};

    let a = Node::start(1).await;
    let b = Node::start(2).await;
    a.approve(&b).await;
    b.approve(&a).await;
    let a_server = a.start_app().await;
    let b_server = b.start_app().await;
    let a_client = a_server.client();
    let b_client = b_server.client();

    let c1 = ContentId([11; 32]);
    let c2 = ContentId([12; 32]);
    let c3 = ContentId([13; 32]);
    let body = |text: &str| [(Field::Body, Value::Body(text.into()))].into();
    let batch = SaveBatch {
        request_id: RequestId([21; 32]),
        operations: vec![
            BatchOperation {
                content_id: c1,
                command: Command::Create { fields: body("c1") },
            },
            BatchOperation {
                content_id: c2,
                command: Command::Create { fields: body("c2") },
            },
        ],
    };
    a_client.save_batch(&batch).await.unwrap();

    // Attribute + kind edit, then a delete.
    let c1_view = a_client.get(c1).await.unwrap();
    let c1_token = EditToken::from(unhex(c1_view["edit_token"].as_str().unwrap()).unwrap());
    a_client
        .save(&SaveRequest {
            request_id: RequestId([22; 32]),
            content_id: c1,
            command: Command::Edit {
                token: c1_token,
                fields: [
                    (
                        Field::Attribute {
                            namespace: "user".into(),
                            key: "flag".into(),
                        },
                        Value::Attribute(AttributeValue::String("on".into())),
                    ),
                    (Field::Kind("note".into()), Value::Kind(true)),
                ]
                .into(),
            },
        })
        .await
        .unwrap();
    let c2_token = EditToken::from(
        unhex(
            a_client.get(c2).await.unwrap()["edit_token"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
    );
    a_client
        .save(&SaveRequest {
            request_id: RequestId([23; 32]),
            content_id: c2,
            command: Command::Delete { token: c2_token },
        })
        .await
        .unwrap();

    // Two edits from the same basis create a visible conflict.
    a_client
        .save(&SaveRequest {
            request_id: RequestId([24; 32]),
            content_id: c3,
            command: Command::Create {
                fields: body("base"),
            },
        })
        .await
        .unwrap();
    let c3_token = EditToken::from(
        unhex(
            a_client.get(c3).await.unwrap()["edit_token"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
    );
    for (request, text) in [([25_u8; 32], "left"), ([26_u8; 32], "right")] {
        a_client
            .save(&SaveRequest {
                request_id: RequestId(request),
                content_id: c3,
                command: Command::Edit {
                    token: c3_token.clone(),
                    fields: body(text),
                },
            })
            .await
            .unwrap();
    }
    let target = current_frontier(&a_client).await;
    assert_eq!(target.high, 7);

    let waiting = b_server.client();
    let wait_body = wait_body(&target, Some(3000));
    let wait_task = tokio::spawn(async move { waiting.call("frontier-wait", &wait_body).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    bounded_sync(peer::sync_once(&b.store, &b.tls, a.identity.node))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        serde_json::json!({"accepted": true, "timed_out": false})
    );

    let strip_token = |mut view: serde_json::Value| {
        view.as_object_mut().unwrap().remove("edit_token");
        view
    };
    let a_c1 = a_client.get(c1).await.unwrap();
    let b_c1 = b_client.get(c1).await.unwrap();
    assert_eq!(strip_token(a_c1), strip_token(b_c1.clone()));
    assert_eq!(b_c1["content"]["body"], "c1");
    assert!(
        b_c1["content"]["attributes"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({"namespace":"user","key":"flag","value":"on"}))
    );
    assert!(
        b_c1["content"]["kinds"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("note"))
    );
    assert!(matches!(
        b_client.get(c2).await,
        Err(error) if error.is_status(404)
    ));
    let a_c3 = a_client.get(c3).await.unwrap();
    let b_c3 = b_client.get(c3).await.unwrap();
    assert_eq!(strip_token(a_c3), strip_token(b_c3.clone()));
    assert!(!b_c3["conflicts"].as_array().unwrap().is_empty());
    // The synced edit token is usable on B.
    let b_token = EditToken::from(unhex(b_c3["edit_token"].as_str().unwrap()).unwrap());
    let saved = b_client
        .save(&SaveRequest {
            request_id: RequestId([27; 32]),
            content_id: c3,
            command: Command::Edit {
                token: b_token,
                fields: body("after sync"),
            },
        })
        .await
        .unwrap();
    assert_eq!(saved["saved"], true);

    b_server.finish().await;
    a_server.finish().await;
    a.finish().await;
    b.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frontier_waits_release_request_slots_and_enforce_per_app_capacity() {
    let node = Node::start(1).await;
    let server = node.start_app().await;
    let admin = server.client();
    let current = current_frontier(&admin).await;
    let future = Frontier::new(current.node, current.epoch, current.high + 1);
    let (reader_bytes, _) = server.issue_app(true, false).await;

    // Nine calls per app: eight must occupy the per-app budget and wait, and
    // the ninth must be rejected with 429. The 429s prove both apps are full.
    let (sender, mut receiver) = mpsc::unbounded_channel();
    for tag in 0..2_u8 {
        for _ in 0..9 {
            let client = if tag == 0 {
                server.client()
            } else {
                server.client_with(&reader_bytes)
            };
            let sender = sender.clone();
            tokio::spawn(async move {
                let result = client.frontier_wait(&future, Some(900)).await;
                let _ = sender.send((tag, result));
            });
        }
    }
    drop(sender);
    let mut rejected = [false; 2];
    while !(rejected[0] && rejected[1]) {
        let (tag, result) = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .expect("waiters did not fill capacity")
            .unwrap();
        match result {
            Err(error) if error.is_status(429) => {
                assert_eq!(error.api_code(), Some(&ApiErrorCode::FrontierCapacity));
                rejected[usize::from(tag)] = true;
            }
            other => panic!("waiter ended before capacity was full: {other:?}"),
        }
    }
    // All 16 waiters hold no request slot and no DB transaction; a normal
    // request still completes before their timeout.
    let probe = server.client();
    let started = Instant::now();
    let value = tokio::time::timeout(Duration::from_millis(300), probe.call("frontier", &[]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(value["frontier"].as_str().unwrap().len(), 144);
    assert!(started.elapsed() < Duration::from_millis(300));
    for _ in 0..16 {
        let (_, result) = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let value = result.unwrap();
        assert_eq!(value, FrontierWait::TIMED_OUT);
    }

    server.finish().await;
    node.finish().await;
}
