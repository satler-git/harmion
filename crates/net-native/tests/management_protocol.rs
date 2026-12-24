//! Management protocol v1 extensions over a real UDS server: change
//! subscriptions, progress frames and cancellation.
use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, tls::TlsIdentity};
use harmion_node::{access::Actor, application, storage::Identity};
use harmion_protocol::{
    management::{MAX_FRAME_BYTES, RequestFrame, ResponseFrame},
    *,
};
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

mod support;
use support::OwnerApi;

fn identity() -> Identity {
    Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    }
}

fn registration() -> PeerRegistration {
    PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        binding: PeerBinding::Https {
            certificate: hex(&[4; 32]),
            endpoint: "127.0.0.1:0".into(),
        },
    }
}

async fn start(db: SqliteStore) -> OwnerApi {
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    OwnerApi::start(store, tls, registration(), None).await
}

fn save_body(body: &str) -> Vec<u8> {
    let request = SaveRequest {
        request_id: RequestId(harmion_client::random_id().unwrap()),
        content_id: ContentId(harmion_client::random_id().unwrap()),
        command: Command::Create {
            fields: BTreeMap::from([(Field::Body, Value::Body(body.to_owned()))]),
        },
    };
    encode_save_request(&request).unwrap()
}

async fn write_request(stream: &mut UnixStream, frame: &RequestFrame) {
    let bytes = serde_json::to_vec(frame).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .await
        .unwrap();
    stream.write_all(&bytes).await.unwrap();
    stream.flush().await.unwrap();
}

async fn read_response(stream: &mut UnixStream, wait: Duration) -> Option<ResponseFrame> {
    tokio::time::timeout(wait, async {
        let mut length = [0u8; 4];
        stream.read_exact(&mut length).await.ok()?;
        let length = u32::from_be_bytes(length) as usize;
        assert!(length > 0 && length <= MAX_FRAME_BYTES - 4);
        let mut bytes = vec![0u8; length];
        stream.read_exact(&mut bytes).await.ok()?;
        Some(serde_json::from_slice(&bytes).unwrap())
    })
    .await
    .unwrap_or(None)
}

#[tokio::test]
async fn subscribe_changes_emits_events_and_unsubscribe_stops_them() {
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let api = start(db).await;
    let mut stream = UnixStream::connect(api.path()).await.unwrap();

    let subscribe = RequestFrame::new(
        1,
        "subscribe",
        &serde_json::to_vec(&json!({"topics": ["changes"]})).unwrap(),
    );
    write_request(&mut stream, &subscribe).await;
    let done = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("subscribe response");
    assert_eq!(done.id, 1);
    assert_eq!(done.ok, Some(true));
    assert_eq!(done.body.unwrap()["subscription"], 1);

    let caps = api.call("capabilities", &[]).await.unwrap();
    assert_eq!(caps["management_progress"], true);
    assert_eq!(caps["management_cancel"], true);
    assert_eq!(caps["management_subscriptions"], true);

    // A committed save publishes a coalesced change notification on the
    // subscribed connection.
    api.call("save", &save_body("first")).await.unwrap();
    let event = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("change event");
    assert_eq!(event.id, 1);
    assert_eq!(event.event.as_deref(), Some("changes"));
    assert!(event.is_event());
    let event_body = event.body.unwrap();
    assert_eq!(event_body["topic"], "changes");
    assert_eq!(event_body["sequence"], 1);

    let unsubscribe = RequestFrame::new(2, "unsubscribe", &1u64.to_be_bytes());
    write_request(&mut stream, &unsubscribe).await;
    let done = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("unsubscribe response");
    assert_eq!(done.id, 2);
    assert_eq!(done.body.unwrap()["unsubscribed"], true);

    api.call("save", &save_body("second")).await.unwrap();
    assert!(
        read_response(&mut stream, Duration::from_millis(300))
            .await
            .is_none(),
        "unsubscribed connection must not receive further events"
    );
}

#[tokio::test]
async fn client_subscription_receives_events_without_blocking_calls() {
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let api = start(db).await;
    let mut subscription = api.management().subscribe_changes().await.unwrap();
    api.call("save", &save_body("one")).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), subscription.next())
        .await
        .unwrap()
        .expect("event");
    assert_eq!(event["topic"], "changes");
    assert_eq!(event["sequence"], 1);
    api.call("save", &save_body("two")).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), subscription.next())
        .await
        .unwrap()
        .expect("second event");
    assert_eq!(event["sequence"], 2);
}

#[tokio::test]
async fn export_streams_progress_frames_before_done() {
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let api = start(db).await;
    let mut progress = Vec::new();
    let result = api
        .management()
        .call_with_progress("export", &[], |body| {
            progress.push(body);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(result["exported"], true);
    assert_eq!(progress[0]["phase"], "started");
    assert_eq!(progress.last().unwrap()["phase"], "completed");
    assert_eq!(progress[0]["operation"], "export");

    // The normal export API consumes the same stream while ignoring progress
    // frames.
    let mut types = Vec::new();
    api.management()
        .export(|record| {
            types.push(record["type"].as_str().unwrap_or("").to_owned());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(types.first().map(String::as_str), Some("header"));
}

#[tokio::test]
async fn cancel_aborts_a_running_export_and_reports_unknown_targets() {
    // Seed enough Content that export blocks on the response channel while the
    // client sends cancel without reading the stream yet.
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    let body = "x".repeat(32 * 1024);
    for _ in 0..300 {
        let request = SaveRequest {
            request_id: RequestId(harmion_client::random_id().unwrap()),
            content_id: ContentId(harmion_client::random_id().unwrap()),
            command: Command::Create {
                fields: BTreeMap::from([(Field::Body, Value::Body(body.clone()))]),
            },
        };
        application::save(&mut db, &mut SystemHost, Actor::Owner, &request).unwrap();
    }
    let api = start(db).await;
    let mut stream = UnixStream::connect(api.path()).await.unwrap();
    write_request(&mut stream, &RequestFrame::new(1, "export", &[])).await;
    write_request(
        &mut stream,
        &RequestFrame::new(2, "cancel", &1u64.to_be_bytes()),
    )
    .await;

    let mut export_cancelled = false;
    let mut cancel_done: Option<Json> = None;
    for _ in 0..10_000 {
        let Some(frame) = read_response(&mut stream, Duration::from_secs(10)).await else {
            break;
        };
        if frame.id == 1 && frame.error.as_deref() == Some("cancelled") {
            export_cancelled = true;
        }
        if frame.id == 2 && frame.ok == Some(true) {
            cancel_done = frame.body;
        }
        if export_cancelled && cancel_done.is_some() {
            break;
        }
    }
    assert!(export_cancelled, "export request should end with cancelled");
    assert_eq!(cancel_done.unwrap()["cancelled"], true);

    // Cancelling an already finished/unknown request reports false and leaves
    // the connection usable.
    write_request(
        &mut stream,
        &RequestFrame::new(3, "cancel", &999u64.to_be_bytes()),
    )
    .await;
    let response = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("cancel response");
    assert_eq!(response.id, 3);
    assert_eq!(response.body.unwrap()["cancelled"], false);

    let caps = api.call("capabilities", &[]).await.unwrap();
    assert_eq!(caps["management_cancel"], true);
}

#[tokio::test]
async fn cancel_removes_queued_work_and_finalizes_each_request_once() {
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    let body = "y".repeat(32 * 1024);
    for _ in 0..300 {
        let request = SaveRequest {
            request_id: RequestId(harmion_client::random_id().unwrap()),
            content_id: ContentId(harmion_client::random_id().unwrap()),
            command: Command::Create {
                fields: BTreeMap::from([(Field::Body, Value::Body(body.clone()))]),
            },
        };
        application::save(&mut db, &mut SystemHost, Actor::Owner, &request).unwrap();
    }
    let api = start(db).await;
    let mut stream = UnixStream::connect(api.path()).await.unwrap();
    write_request(&mut stream, &RequestFrame::new(1, "export", &[])).await;
    // Queued normal request, cancelled before it can run.
    let mut get_body = vec![0u8; 32];
    get_body[0] = 7;
    write_request(&mut stream, &RequestFrame::new(2, "get", &get_body)).await;
    write_request(
        &mut stream,
        &RequestFrame::new(3, "cancel", &2u64.to_be_bytes()),
    )
    .await;
    // Cancel the running export.
    write_request(
        &mut stream,
        &RequestFrame::new(4, "cancel", &1u64.to_be_bytes()),
    )
    .await;

    let mut finals: HashMap<u64, usize> = HashMap::new();
    let mut cancelled = HashSet::new();
    for _ in 0..10_000 {
        let frame = read_response(&mut stream, Duration::from_secs(10))
            .await
            .expect("response before cancel completion");
        if frame.event.is_none() && frame.ok.is_some() {
            *finals.entry(frame.id).or_default() += 1;
            if frame.id == 2 && frame.error.as_deref() == Some("cancelled") {
                cancelled.insert(2);
            }
            if frame.id == 4 && frame.ok == Some(true) {
                if frame.body.unwrap()["cancelled"] == true {
                    cancelled.insert(4);
                }
                break;
            }
        }
    }
    assert!(
        cancelled.contains(&2) && cancelled.contains(&4),
        "{cancelled:?}"
    );
    for id in 1..=4 {
        assert_eq!(
            finals.get(&id).copied().unwrap_or(0),
            1,
            "id {id}: {finals:?}"
        );
    }

    // The connection is still usable and no trailing frame from the cancelled
    // export is left to desynchronize the next request.
    write_request(&mut stream, &RequestFrame::new(5, "capabilities", &[])).await;
    let next = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("post-cancel response");
    assert_eq!(next.id, 5);
    assert_eq!(next.ok, Some(true));
}

#[tokio::test]
async fn sync_emits_progress_started_before_failing_without_peer() {
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let api = start(db).await;
    let mut progress = Vec::new();
    let result = api
        .management()
        .call_with_progress("sync", &[0x42; 32], |body| {
            progress.push(body);
            Ok(())
        })
        .await;
    assert!(result.is_err(), "unknown peer must fail: {result:?}");
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0]["operation"], "sync");
    assert_eq!(progress[0]["phase"], "started");
}

#[tokio::test]
async fn subscription_capacity_is_bounded_and_connection_close_releases_it() {
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let api = start(db).await;
    let body = serde_json::to_vec(&json!({"topics": ["changes"]})).unwrap();
    let mut stream = UnixStream::connect(api.path()).await.unwrap();
    for id in 1..=8u64 {
        write_request(&mut stream, &RequestFrame::new(id, "subscribe", &body)).await;
        let done = read_response(&mut stream, Duration::from_secs(5))
            .await
            .expect("subscribe done");
        assert_eq!(done.id, id);
        assert_eq!(done.ok, Some(true));
    }
    write_request(&mut stream, &RequestFrame::new(9, "subscribe", &body)).await;
    let rejected = read_response(&mut stream, Duration::from_secs(5))
        .await
        .expect("capacity response");
    assert_eq!(rejected.id, 9);
    assert_eq!(rejected.error.as_deref(), Some("capacity"));

    // Closing the connection aborts its subscriptions; a fresh connection can
    // subscribe again.
    drop(stream);
    let mut fresh = UnixStream::connect(api.path()).await.unwrap();
    write_request(&mut fresh, &RequestFrame::new(1, "subscribe", &body)).await;
    let done = read_response(&mut fresh, Duration::from_secs(5))
        .await
        .expect("fresh subscribe");
    assert_eq!(done.ok, Some(true));
}
