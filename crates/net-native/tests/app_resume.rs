use harmion_client::{Client, SubscriptionCheckpoint, SubscriptionNotification as Notice};
use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{
    access::{Actor, Grants},
    application::{self, Host},
    storage::Identity,
};
use harmion_protocol::*;
use harmion_store_sqlite::SqliteStore;
use http_body_util::{BodyExt, Full};
use hyper::{
    Request,
    body::Bytes,
    header::{HeaderName, HeaderValue},
};
use hyper_util::rt::TokioIo;
use serde_json::Value as Json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
    sync::watch,
    time::timeout,
};

fn temp_socket() -> PathBuf {
    std::env::temp_dir().join(format!(
        "harmion-app-resume-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

struct TestNode {
    store: SharedStore<SqliteStore>,
    socket: PathBuf,
    admin_id: AppId,
    admin: Client,
    admin_bytes: [u8; 32],
    stop: watch::Sender<bool>,
    server: tokio::task::JoinHandle<Result<(), harmion_net_native::Error>>,
}

impl TestNode {
    async fn start() -> Self {
        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([2; 32]),
            epoch: LogEpoch([3; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).unwrap();
        let (admin_id, admin_credential) =
            application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
        let admin_bytes = *admin_credential.expose_bytes();
        let store = SharedStore::new(db);
        let tls = Arc::new(TlsIdentity::generate().unwrap());
        let socket = temp_socket();
        let listener = UnixListener::bind(&socket).unwrap();
        let info = ConnectionInfo {
            version: 2,
            cluster_id: hex(&identity.cluster.0),
            node_id: hex(&identity.node.0),
            certificate: None,
            endpoint: None,
            socket: Some(socket.to_string_lossy().into_owned()),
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
        let server = tokio::spawn(app::serve(listener, store.clone(), registration, receiver));
        let admin = Client::new(info, admin_bytes).unwrap();
        Self {
            store,
            socket,
            admin_id,
            admin,
            admin_bytes,
            stop,
            server,
        }
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

async fn raw_post(
    socket: &std::path::Path,
    credential: &[u8; 32],
    operation: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> (u16, Json) {
    let stream = UnixStream::connect(socket).await.unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let task = tokio::spawn(connection);
    let mut request = Request::post(format!("/app/v1/{operation}"));
    {
        let values = request.headers_mut().unwrap();
        values.append(
            HeaderName::from_static("host"),
            HeaderValue::from_static(TLS_NAME),
        );
        values.append(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {}", hex(credential))).unwrap(),
        );
        for (name, value) in headers {
            values.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
    }
    let request = request
        .body(Full::new(Bytes::copy_from_slice(body)))
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Json::Null);
    drop(sender);
    task.abort();
    (status, value)
}

async fn live_checkpoint(client: &Client) -> SubscriptionCheckpoint {
    let mut subscription = client
        .subscribe(query::Condition::And(vec![]))
        .await
        .unwrap();
    loop {
        match client.subscription_next(&mut subscription).await.unwrap() {
            Notice::SnapshotChunk => {}
            Notice::SnapshotEnd => return subscription.checkpoint().unwrap(),
            other => panic!("unexpected snapshot notice {other:?}"),
        }
    }
}

async fn resume_with_none(
    node: &TestNode,
    credential: &[u8; 32],
    subscription: &SubscriptionCheckpoint,
) -> (u16, Json) {
    let body = harmion_protocol::subscription::encode_resume(subscription.id, subscription.cursor);
    raw_post(
        &node.socket,
        credential,
        "resume",
        &body,
        &[("x-harmion-resume-wait", "none")],
    )
    .await
}

#[tokio::test]
async fn resume_wait_none_returns_idle_and_changes_without_waiting() {
    let node = TestNode::start().await;
    let checkpoint = live_checkpoint(&node.admin).await;

    let started = std::time::Instant::now();
    let (status, idle) = timeout(
        Duration::from_secs(3),
        resume_with_none(&node, &node.admin_bytes, &checkpoint),
    )
    .await
    .expect("resume with wait:none must not long poll");
    let elapsed = started.elapsed();
    assert_eq!(status, 200);
    assert_eq!(idle["type"], "idle");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");

    let content = ContentId([5; 32]);
    node.admin
        .save(&SaveRequest {
            request_id: RequestId([6; 32]),
            content_id: content,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("created".into()))].into(),
            },
        })
        .await
        .unwrap();

    let started = std::time::Instant::now();
    let (status, changes) = timeout(
        Duration::from_secs(3),
        resume_with_none(&node, &node.admin_bytes, &checkpoint),
    )
    .await
    .expect("resume with wait:none must deliver pending changes immediately");
    let elapsed = started.elapsed();
    assert_eq!(status, 200);
    assert_eq!(changes["type"], "changes");
    let upserts = changes["upserts"].as_array().unwrap();
    assert!(
        upserts
            .iter()
            .any(|item| item["content"]["id"] == hex(&content.0))
    );
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[tokio::test]
async fn resume_wait_none_preserves_reset_and_authentication_results() {
    let node = TestNode::start().await;

    let checkpoint = live_checkpoint(&node.admin).await;
    let mut wrong_cursor = checkpoint.clone();
    wrong_cursor.cursor = harmion_protocol::subscription::ResumeCursor([9; 32]);
    let (status, reset) = resume_with_none(&node, &node.admin_bytes, &wrong_cursor).await;
    assert_eq!(status, 200);
    assert_eq!(reset["type"], "reset_required");

    let checkpoint = live_checkpoint(&node.admin).await;
    let mut changed = Grants::administrator();
    changed.read = Some(harmion_node::access::Filter::Kinds(
        ["wiki".to_owned()].into_iter().collect(),
    ));
    let store = node.store.clone();
    let app_id = node.admin_id;
    store
        .run(move |s| {
            application::change_grants(
                s,
                SystemHost.now_micros(),
                Actor::Owner,
                app_id,
                changed,
                false,
                None,
            )
        })
        .await
        .unwrap();
    let (status, reset) = resume_with_none(&node, &node.admin_bytes, &checkpoint).await;
    assert_eq!(status, 200);
    assert_eq!(reset["type"], "reset_required");

    let checkpoint = live_checkpoint(&node.admin).await;
    let store = node.store.clone();
    let app_id = node.admin_id;
    store
        .run(move |s| {
            application::change_grants(
                s,
                SystemHost.now_micros(),
                Actor::Owner,
                app_id,
                Grants::default(),
                true,
                None,
            )
        })
        .await
        .unwrap();
    let body = harmion_protocol::subscription::encode_resume(checkpoint.id, checkpoint.cursor);
    let (status, error) = raw_post(
        &node.socket,
        &node.admin_bytes,
        "resume",
        &body,
        &[("x-harmion-resume-wait", "none")],
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(error["error"], "unauthenticated");
}

#[tokio::test]
async fn resume_wait_rejects_invalid_and_duplicate_headers() {
    let node = TestNode::start().await;
    let body = [0_u8; 64];
    for headers in [
        vec![("x-harmion-resume-wait", "maybe")],
        vec![("x-harmion-resume-wait", "")],
        vec![
            ("x-harmion-resume-wait", "none"),
            ("x-harmion-resume-wait", "wait"),
        ],
        vec![
            ("x-harmion-resume-wait", "none"),
            ("x-harmion-resume-wait", "none"),
        ],
    ] {
        let (status, error) =
            raw_post(&node.socket, &node.admin_bytes, "resume", &body, &headers).await;
        assert_eq!(status, 400, "{headers:?}");
        assert_eq!(error["error"], "invalid_request", "{headers:?}");
    }
    let (status, error) = raw_post(
        &node.socket,
        &node.admin_bytes,
        "capabilities",
        &[],
        &[("x-harmion-resume-wait", "maybe")],
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(error["error"], "invalid_request");
    let (status, response) = raw_post(
        &node.socket,
        &node.admin_bytes,
        "capabilities",
        &[],
        &[("x-harmion-resume-wait", "wait")],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(response["subscriptions"], true);
}

#[tokio::test]
async fn app_api_rejects_origin_and_duplicate_host_headers() {
    let node = TestNode::start().await;
    let (status, error) = raw_post(
        &node.socket,
        &node.admin_bytes,
        "capabilities",
        &[],
        &[("origin", "https://evil.example")],
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(error["error"], "invalid_request");

    let (status, error) = raw_post(
        &node.socket,
        &node.admin_bytes,
        "capabilities",
        &[],
        &[("host", "other.example")],
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(error["error"], "invalid_request");
}

#[tokio::test]
async fn slow_public_bodies_do_not_consume_authenticated_request_slots() {
    let node = TestNode::start().await;
    let mut slow = Vec::new();
    for _ in 0..16 {
        let mut stream = UnixStream::connect(&node.socket).await.unwrap();
        stream
            .write_all(
                b"POST /app/v1/connect-start HTTP/1.1\r\n\
                  Host: harmion.local\r\n\
                  Content-Length: 1024\r\n\r\n{",
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        slow.push(stream);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let capabilities = timeout(Duration::from_secs(2), node.admin.call("capabilities", &[]))
        .await
        .expect("authenticated call must not wait on slow public requests")
        .unwrap();
    assert_eq!(capabilities["version"], 1);
    drop(slow);
}
