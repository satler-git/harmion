//! Worker-initiated sync against a scripted peer transport.
use harmion_domain::{ClusterId, NodeId};
use harmion_node::{
    membership::Peer,
    membership_state::{self, MembershipSigner},
    provisioning::{self, Manifest},
    replication,
    storage::{Identity, Store},
};
use harmion_protocol::{
    LogEntry, LogEpoch, Page, PeerCommand, PeerReply, Record,
    membership::{Action, Binding, Certificate, Member, Statement},
};
use harmion_store_sqlite::SqliteStore;
use harmion_worker::outbound::{OutboundError, Transport, sync};
use std::cell::RefCell;

const CLUSTER: ClusterId = ClusterId([1; 32]);
fn signer(n: u8) -> MembershipSigner {
    MembershipSigner::from_bytes(&[n; 32])
}
fn node(n: u8) -> NodeId {
    NodeId([n; 32])
}
fn member(n: u8) -> Member {
    let key = signer(n).public_key();
    Member {
        node: node(n),
        signing_key: key,
        binding: Binding::SignedHttps(key),
        endpoint: format!("https://node{n}.example"),
    }
}
fn admit(issuer: u8, target: Member) -> Certificate {
    signer(issuer)
        .sign(Statement {
            cluster: CLUSTER,
            issuer: node(issuer),
            signing_key: signer(issuer).public_key(),
            nonce: [target.node.0[0]; 32],
            action: Action::Admit(target),
        })
        .unwrap()
}
fn identity() -> Identity {
    Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    }
}
fn fixture() -> Record {
    let hex = include_str!("../../../contracts/fixtures/create-v1.hex").trim();
    let bytes: Vec<u8> = hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    Record::from_bytes(&bytes).unwrap()
}

struct Scripted {
    received: RefCell<Vec<u8>>,
    hash: [u8; 32],
    peer: Peer,
    commands: RefCell<Vec<String>>,
}
impl Transport for Scripted {
    async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, OutboundError> {
        assert_eq!(peer.node, self.peer.node);
        self.commands.borrow_mut().push(format!("{command:?}"));
        Ok(match command {
            PeerCommand::OriginalOffer(hashes) => PeerReply::OriginalNeeded(
                hashes
                    .into_iter()
                    .filter(|hash| *hash != self.hash)
                    .map(|hash| (hash, 0))
                    .collect(),
            ),
            PeerCommand::OriginalPut {
                size: 4,
                part: 0,
                bytes,
                ..
            } => {
                self.received.replace(bytes);
                PeerReply::OriginalAccepted
            }
            PeerCommand::OriginalList { after: None } => {
                PeerReply::OriginalList(vec![(self.hash, 3)])
            }
            PeerCommand::OriginalChunk { hash, part: 0 } if hash == self.hash => {
                PeerReply::OriginalChunk(b"abc".to_vec())
            }
            PeerCommand::MembershipStatus => PeerReply::Status {
                epoch: local.epoch,
                high: 0,
            },
            PeerCommand::MembershipCursor { epoch } => PeerReply::Cursor { epoch, through: 0 },
            PeerCommand::MembershipAccept(page) => PeerReply::Ack {
                epoch: page.epoch,
                through: page.through,
            },
            PeerCommand::Status => PeerReply::Status {
                epoch: local.epoch,
                high: 1,
            },
            PeerCommand::Cursor { epoch } => PeerReply::Cursor { epoch, through: 0 },
            PeerCommand::Page { epoch, after, high } => PeerReply::Page(Page {
                epoch,
                after,
                through: 1,
                high,
                entries: vec![LogEntry {
                    seq: 1,
                    record: fixture(),
                }],
            }),
            PeerCommand::Accept(page) => PeerReply::Ack {
                epoch: page.epoch,
                through: page.through,
            },
            _ => return Err(OutboundError::Invalid("unexpected command".into())),
        })
    }
}

#[tokio::test]
async fn outbound_pulls_records_and_pushes_membership() {
    let path = std::env::temp_dir().join(format!("harmion-outbound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let mut store = SqliteStore::open(path.join("db"), identity()).unwrap();
    let root = admit(2, member(2));
    let evidence = [admit(2, member(3))];
    provisioning::provision(
        &mut store,
        &signer(3),
        &Manifest {
            own: member(3),
            root,
            evidence: &evidence,
            contacts: &[member(2)],
        },
    )
    .unwrap();
    let peer = store
        .transaction(|tx| tx.peer(node(2)))
        .unwrap()
        .expect("peer");
    harmion_node::attachments::register(&mut store, b"sent", None).unwrap();
    let transport = Scripted {
        received: RefCell::default(),
        hash: harmion_protocol::unhex(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap(),
        peer: peer.clone(),
        commands: RefCell::new(Vec::new()),
    };
    let report = sync(&mut store, &transport, identity(), peer)
        .await
        .unwrap();
    assert_eq!(report.downloaded, 1);
    assert_eq!(transport.received.borrow().as_slice(), b"sent");
    assert_eq!(
        harmion_node::attachments::read(&mut store, &transport.hash)
            .unwrap()
            .unwrap(),
        b"abc"
    );
    assert_eq!(report.local_high, 0);
    assert_eq!(report.remote_high, 1);
    assert!(report.membership_uploaded > 0);
    store
        .transaction(|tx| {
            assert_eq!(replication::high(tx)?, 1);
            assert_eq!(tx.cursor(node(2), identity().epoch)?, 1);
            let page = replication::page(tx, identity().epoch, 0, 1)?;
            assert_eq!(page.entries.len(), 1);
            assert_eq!(page.entries[0].record.bytes(), fixture().bytes());
            Ok(())
        })
        .unwrap();
    store
        .transaction(|tx| {
            let state = membership_state::state(tx)?.unwrap();
            assert!(matches!(
                state.nodes[&node(3)],
                membership_state::Status::Active(_)
            ));
            Ok(())
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&path);
}

/// Each invocation has 25 signed exchanges, fewer than the 40 chunks of a
/// maximum-size image even before exchanging record and membership cursors.
#[tokio::test]
async fn maximum_originals_finish_in_both_directions_across_invocations() {
    use harmion_protocol::{MAX_ORIGINAL_BYTES, ORIGINAL_CHUNK_BYTES};
    use harmion_worker::outbound::Invocation;
    struct Images {
        pull: Vec<u8>,
        hash: [u8; 32],
        pushed: RefCell<Vec<u8>>,
        fetched: std::cell::Cell<u32>,
        control: Scripted,
    }
    impl Transport for Images {
        async fn exchange(
            &self,
            local: Identity,
            peer: &Peer,
            command: PeerCommand,
        ) -> Result<PeerReply, OutboundError> {
            Ok(match command {
                PeerCommand::OriginalList { .. } => {
                    PeerReply::OriginalList(vec![(self.hash, self.pull.len() as u32)])
                }
                PeerCommand::OriginalChunk { hash, part } => {
                    assert_eq!(hash, self.hash);
                    assert_eq!(part, self.fetched.get());
                    self.fetched.set(part + 1);
                    PeerReply::OriginalChunk(
                        self.pull
                            .chunks(ORIGINAL_CHUNK_BYTES)
                            .nth(part as usize)
                            .unwrap()
                            .to_vec(),
                    )
                }
                PeerCommand::OriginalOffer(hashes) => {
                    let size = self.pushed.borrow().len();
                    PeerReply::OriginalNeeded(
                        hashes
                            .into_iter()
                            .filter(|hash| *hash != self.hash && size < MAX_ORIGINAL_BYTES)
                            .map(|hash| (hash, (size / ORIGINAL_CHUNK_BYTES) as u32))
                            .collect(),
                    )
                }
                PeerCommand::OriginalPut { part, bytes, .. } => {
                    let mut data = self.pushed.borrow_mut();
                    assert_eq!(part as usize * ORIGINAL_CHUNK_BYTES, data.len());
                    data.extend(bytes);
                    PeerReply::OriginalAccepted
                }
                other => self.control.exchange(local, peer, other).await?,
            })
        }
    }
    let path = std::env::temp_dir().join(format!(
        "harmion-maximum-original-{}.db",
        std::process::id()
    ));
    let mut store = SqliteStore::open(&path, identity()).unwrap();
    provisioning::provision(
        &mut store,
        &signer(3),
        &Manifest {
            own: member(3),
            root: admit(2, member(2)),
            evidence: &[admit(2, member(3))],
            contacts: &[member(2)],
        },
    )
    .unwrap();
    let peer = store.transaction(|tx| tx.peer(node(2))).unwrap().unwrap();
    let push = vec![17; MAX_ORIGINAL_BYTES];
    let pull = vec![33; MAX_ORIGINAL_BYTES];
    harmion_node::attachments::register(&mut store, &push, None).unwrap();
    let hash = harmion_node::attachments::register(
        &mut SqliteStore::open(":memory:", identity()).unwrap(),
        &pull,
        None,
    )
    .unwrap();
    let remote = Images {
        pull,
        hash,
        pushed: RefCell::default(),
        fetched: Default::default(),
        control: Scripted {
            received: RefCell::default(),
            hash,
            peer: peer.clone(),
            commands: RefCell::default(),
        },
    };
    let mut pauses = 0;
    loop {
        match sync(
            &mut store,
            &Invocation::new(&remote),
            identity(),
            peer.clone(),
        )
        .await
        {
            Ok(_) => break,
            Err(OutboundError::Continue) => {
                pauses += 1;
                assert!(pauses < 10);
                drop(store);
                store = SqliteStore::open(&path, identity()).unwrap();
            }
            Err(error) => panic!("{error}"),
        }
    }
    assert!(pauses >= 3);
    assert_eq!(remote.pushed.into_inner(), push);
    assert_eq!(
        harmion_node::attachments::read(&mut store, &hash).unwrap(),
        Some(remote.pull)
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}
