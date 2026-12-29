use harmion_domain::{ClusterId, NodeId};
use harmion_node::{
    Error,
    access::Actor,
    membership::{self, Peer, PeerKey},
    storage::{Identity, Store},
    sync_status,
};
use harmion_protocol::{LogEntry, LogEpoch, PeerCommand, PeerReply, PeerRequest, Rejection};
use harmion_store_sqlite::SqliteStore;

const CLUSTER: ClusterId = ClusterId([1; 32]);

fn identity() -> Identity {
    Identity {
        cluster: CLUSTER,
        node: NodeId([1; 32]),
        epoch: LogEpoch([1; 32]),
    }
}

fn store() -> SqliteStore {
    SqliteStore::open(":memory:", identity()).unwrap()
}

fn peer(n: u8, key: PeerKey, endpoint: &str) -> Peer {
    Peer {
        node: NodeId([n; 32]),
        key,
        endpoint: endpoint.to_owned(),
        retired: false,
    }
}

fn approve_peer(store: &mut SqliteStore, n: u8) {
    membership::approve(
        store,
        0,
        Actor::Owner,
        CLUSTER,
        peer(n, PeerKey::Iroh([n; 32]), "https://peer.example"),
    )
    .unwrap();
}

#[test]
fn approve_rejects_a_wrong_cluster_and_the_local_node_identity() {
    let mut store = store();
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            ClusterId([2; 32]),
            peer(2, PeerKey::Iroh([9; 32]), "https://peer.example"),
        ),
        Err(Error::IdentityMismatch)
    ));
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            CLUSTER,
            peer(1, PeerKey::Iroh([10; 32]), "https://peer.example"),
        ),
        Err(Error::IdentityMismatch)
    ));
}

#[test]
fn approve_validates_retirement_certificates_and_endpoint_bounds() {
    let mut store = store();
    // A retired peer is rejected even when its key is otherwise valid.
    let mut retired = peer(2, PeerKey::Iroh([2; 32]), "https://peer.example");
    retired.retired = true;
    assert!(matches!(
        membership::approve(&mut store, 0, Actor::Owner, CLUSTER, retired),
        Err(Error::InvalidRequest)
    ));
    // TLS and signed-HTTPS bindings need a routing endpoint.
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            CLUSTER,
            peer(3, PeerKey::TlsCertificate(vec![1, 2, 3]), ""),
        ),
        Err(Error::InvalidRequest)
    ));
    // Endpoints longer than 2048 bytes are rejected.
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            CLUSTER,
            peer(4, PeerKey::Iroh([4; 32]), &"e".repeat(2049)),
        ),
        Err(Error::InvalidRequest)
    ));
    // The exact endpoint limit is accepted.
    membership::approve(
        &mut store,
        0,
        Actor::Owner,
        CLUSTER,
        peer(5, PeerKey::Iroh([5; 32]), &"e".repeat(2048)),
    )
    .unwrap();
    // The exact TLS certificate size limit is accepted and one byte more is not.
    membership::approve(
        &mut store,
        0,
        Actor::Owner,
        CLUSTER,
        peer(
            6,
            PeerKey::TlsCertificate(vec![6; 64 * 1024]),
            "https://peer.example",
        ),
    )
    .unwrap();
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            CLUSTER,
            peer(
                7,
                PeerKey::TlsCertificate(vec![7; 64 * 1024 + 1]),
                "https://peer.example",
            ),
        ),
        Err(Error::InvalidRequest)
    ));
}

#[test]
fn approve_rejects_reusing_a_binding_key_for_another_node() {
    let mut store = store();
    membership::approve(
        &mut store,
        0,
        Actor::Owner,
        CLUSTER,
        peer(2, PeerKey::Iroh([7; 32]), "https://peer.example"),
    )
    .unwrap();
    assert!(matches!(
        membership::approve(
            &mut store,
            0,
            Actor::Owner,
            CLUSTER,
            peer(3, PeerKey::Iroh([7; 32]), "https://peer.example"),
        ),
        Err(Error::IdentityMismatch)
    ));
}

#[test]
fn handle_rejects_wrong_cluster_and_local_node_claims() {
    let mut store = store();
    approve_peer(&mut store, 2);
    let key = PeerKey::Iroh([2; 32]);
    assert!(matches!(
        membership::handle(
            &mut store,
            &key,
            &PeerRequest {
                cluster: ClusterId([2; 32]),
                node: NodeId([2; 32]),
                command: PeerCommand::Status,
            },
        ),
        Err(Error::IdentityMismatch)
    ));
    assert!(matches!(
        membership::handle(
            &mut store,
            &key,
            &PeerRequest {
                cluster: CLUSTER,
                node: identity().node,
                command: PeerCommand::Status,
            },
        ),
        Err(Error::IdentityMismatch)
    ));
    // The valid claimed identity still works.
    membership::handle(
        &mut store,
        &key,
        &PeerRequest {
            cluster: CLUSTER,
            node: NodeId([2; 32]),
            command: PeerCommand::Status,
        },
    )
    .unwrap();
}

#[test]
fn inbound_sync_commands_clear_failures_but_other_commands_leave_them() {
    let mut store = store();
    approve_peer(&mut store, 2);
    let node = NodeId([2; 32]);
    let key = PeerKey::Iroh([2; 32]);
    let fail = |store: &mut SqliteStore| {
        store
            .transaction(|tx| sync_status::record_failure(tx, node, 10, "timeout"))
            .unwrap();
    };
    // A non-sync command is reachability evidence only for itself; it must not
    // clear the outgoing failure that the backoff consults.
    fail(&mut store);
    membership::handle(
        &mut store,
        &key,
        &PeerRequest {
            cluster: CLUSTER,
            node,
            command: PeerCommand::OriginalList { after: None },
        },
    )
    .unwrap();
    assert!(
        store
            .transaction(|tx| tx.sync_failure(node))
            .unwrap()
            .is_some()
    );
    // A data-plane sync command proves the peer is reachable and clears it.
    failure_set(&mut store, node);
    membership::handle(
        &mut store,
        &key,
        &PeerRequest {
            cluster: CLUSTER,
            node,
            command: PeerCommand::Status,
        },
    )
    .unwrap();
    assert!(
        store
            .transaction(|tx| tx.sync_failure(node))
            .unwrap()
            .is_none()
    );
}

fn failure_set(store: &mut SqliteStore, node: NodeId) {
    store
        .transaction(|tx| {
            tx.put_sync_failure(
                node,
                Some(&sync_status::Failure {
                    attempted_at: 10,
                    code: "timeout".into(),
                }),
            )
        })
        .unwrap();
}

fn record(update: u8, body: &str) -> harmion_protocol::Record {
    use harmion_domain::{Action, Change, ContentId, Field, Update, UpdateId, Value};
    use std::collections::{BTreeMap, BTreeSet};
    harmion_protocol::Record::from_update(Update {
        format_version: 1,
        cluster_id: CLUSTER,
        content_id: ContentId([1; 32]),
        root_id: UpdateId([1; 32]),
        update_id: UpdateId([update; 32]),
        author_node_id: NodeId([1; 32]),
        edited_at: 1,
        action: Action::Create,
        basis: BTreeSet::new(),
        changes: BTreeMap::from([(
            Field::Body,
            Change {
                value: Value::Body(body.into()),
                replaces: BTreeSet::new(),
            },
        )]),
    })
    .unwrap()
}

#[test]
fn handle_converts_record_id_mismatch_into_a_protocol_rejection() {
    use harmion_domain::UpdateId;
    use harmion_node::storage::accept_records;
    use harmion_protocol::Page;

    let mut store = store();
    approve_peer(&mut store, 2);
    store
        .transaction(|tx| accept_records(tx, &[record(1, "base")]).map(|_| ()))
        .unwrap();
    let page = Page {
        epoch: identity().epoch,
        after: 0,
        through: 1,
        high: 1,
        entries: vec![LogEntry {
            seq: 1,
            record: record(1, "different body for the same update id"),
        }],
    };
    let response = membership::handle(
        &mut store,
        &PeerKey::Iroh([2; 32]),
        &PeerRequest {
            cluster: CLUSTER,
            node: NodeId([2; 32]),
            command: PeerCommand::Accept(page),
        },
    )
    .unwrap();
    assert_eq!(
        response.reply,
        PeerReply::Rejected {
            update_id: UpdateId([1; 32]),
            reason: Rejection::IdMismatch,
        }
    );
}

#[test]
fn receive_response_applies_the_page_and_returns_its_through_cursor() {
    use harmion_protocol::Page;

    let mut store = store();
    approve_peer(&mut store, 2);
    let expected = store
        .transaction(|tx| tx.peer(NodeId([2; 32])))
        .unwrap()
        .unwrap();
    let page = Page {
        epoch: identity().epoch,
        after: 0,
        through: 1,
        high: 1,
        entries: vec![LogEntry {
            seq: 1,
            record: record(1, "base"),
        }],
    };
    let through = membership::receive_response(&mut store, &expected, &page).unwrap();
    assert_eq!(through, 1);
    store
        .transaction(|tx| {
            assert_eq!(tx.cursor(expected.node, identity().epoch)?, 1);
            assert_eq!(tx.accepted_high()?, 1);
            assert_eq!(tx.entries()?.len(), 1);
            Ok(())
        })
        .unwrap();
}
