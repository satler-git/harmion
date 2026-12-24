use harmion_domain::{ClusterId, NodeId};
use harmion_node::{
    Error,
    access::{Actor, Credential},
    application::{self, Host},
    membership, membership_log,
    membership_state::{self, MembershipSigner, Status},
    storage::{Identity, Store},
};
use harmion_protocol::{
    LogEntry, LogEpoch, Page, PeerCommand, PeerRequest,
    membership::{Action, Binding, Certificate, Member, Statement},
};
use harmion_store_sqlite::SqliteStore;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Entropy(u8);
impl Host for Entropy {
    fn random_bytes(&mut self) -> Result<[u8; 32], Error> {
        self.0 += 1;
        Ok([self.0; 32])
    }
    fn now_micros(&self) -> i64 {
        0
    }
}
const CLUSTER: ClusterId = ClusterId([1; 32]);
fn signer(n: u8) -> MembershipSigner {
    MembershipSigner::from_bytes(&[n; 32])
}
fn member(n: u8) -> Member {
    let key = signer(n).public_key();
    Member {
        node: NodeId([n; 32]),
        signing_key: key,
        binding: Binding::Iroh(key),
        endpoint: String::new(),
    }
}
fn certificate(from: u8, action: Action) -> Certificate {
    signer(from)
        .sign(Statement {
            cluster: CLUSTER,
            issuer: NodeId([from; 32]),
            signing_key: signer(from).public_key(),
            nonce: [0; 32],
            action,
        })
        .unwrap()
}
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Test {
    path: PathBuf,
    identity: Identity,
    db: SqliteStore,
    #[allow(dead_code)]
    admin: Credential,
}
impl Test {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "harmion-membership-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        let identity = Identity {
            cluster: CLUSTER,
            node: member(2).node,
            epoch: LogEpoch([2; 32]),
        };
        let mut db = SqliteStore::open(path.join("db"), identity).unwrap();
        let (_, admin) = application::bootstrap_admin(&mut db, &mut Entropy(10), i64::MAX).unwrap();
        membership_state::initialize(&mut db, &signer(2), member(2), true).unwrap();
        membership_state::approve(
            &mut db,
            0,
            Actor::Owner,
            &signer(2),
            CLUSTER,
            member(3),
            [1; 32],
        )
        .unwrap();
        Self {
            path,
            identity,
            db,
            admin,
        }
    }
}
impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn invalid_signature_rolls_back_normal_prefix_projection_and_cursor() {
    let mut t = Test::new();
    let good = certificate(3, Action::Admit(member(4)));
    let bad = certificate(3, Action::Admit(member(5)));
    let mut signature = *bad.signature();
    signature[0] ^= 1;
    let bad = Certificate::new(bad.statement().clone(), signature).unwrap();
    let page = Page {
        epoch: LogEpoch([3; 32]),
        after: 0,
        through: 2,
        high: 2,
        entries: vec![
            LogEntry {
                seq: 1,
                record: good.clone(),
            },
            LogEntry {
                seq: 2,
                record: bad,
            },
        ],
    };
    assert!(matches!(
        t.db.transaction(|tx| membership_log::receive(tx, member(3).node, &page)),
        Err(Error::InvalidSignature)
    ));
    t.db.transaction(|tx| {
        assert_eq!(tx.membership_entries()?.len(), 2);
        assert_eq!(tx.membership_cursor(member(3).node, page.epoch)?, 0);
        assert!(tx.peer(member(4).node)?.is_none());
        Ok(())
    })
    .unwrap();
    let page = Page {
        through: 1,
        high: 1,
        entries: vec![LogEntry {
            seq: 1,
            record: good.clone(),
        }],
        ..page
    };
    t.db.transaction(|tx| membership_log::receive(tx, member(3).node, &page))
        .unwrap();
    assert!(matches!(
        t.db.transaction(|tx| membership_log::receive(tx, member(3).node, &page)),
        Err(Error::CursorMismatch { current: 1 })
    ));
    let duplicate = Page {
        after: 1,
        through: 2,
        high: 2,
        entries: vec![LogEntry {
            seq: 2,
            record: good,
        }],
        ..page
    };
    t.db.transaction(|tx| membership_log::receive(tx, member(3).node, &duplicate))
        .unwrap();
    let mut reopened = SqliteStore::open(t.path.join("db"), t.identity).unwrap();
    reopened
        .transaction(|tx| {
            assert_eq!(tx.membership_entries()?.len(), 3);
            assert_eq!(tx.membership_cursor(member(3).node, page.epoch)?, 2);
            assert_eq!(tx.cursor(member(3).node, page.epoch)?, 0);
            membership::active_peer(tx, member(4).node)?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn cutoff_revokes_a_previously_seen_but_unretained_admission() {
    let mut t = Test::new();
    let bc = certificate(3, Action::Admit(member(4)));
    t.db.transaction(|tx| membership_state::apply(tx, &[bc]))
        .unwrap();
    let rb = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    t.db.transaction(|tx| membership_state::apply(tx, &[rb]))
        .unwrap();
    t.db.transaction(|tx| {
        assert!(matches!(
            membership::active_peer(tx, member(3).node),
            Err(Error::PeerRetired)
        ));
        assert!(matches!(
            membership::active_peer(tx, member(4).node),
            Err(Error::Unauthenticated)
        ));
        assert_eq!(
            membership_state::state(tx)?.unwrap().nodes[&member(4).node],
            Status::Unconfirmed
        );
        Ok(())
    })
    .unwrap();
    membership_state::approve(
        &mut t.db,
        0,
        Actor::Owner,
        &signer(2),
        CLUSTER,
        member(4),
        [2; 32],
    )
    .unwrap();
    t.db.transaction(|tx| membership::active_peer(tx, member(4).node))
        .unwrap();
    assert!(matches!(
        membership_state::approve(
            &mut t.db,
            0,
            Actor::Owner,
            &signer(2),
            CLUSTER,
            member(3),
            [3; 32]
        ),
        Err(Error::PeerRetired)
    ));
}

#[test]
fn self_retirement_blocks_data_and_management_but_not_evidence_exchange() {
    let mut t = Test::new();
    let known = t.db.transaction(|tx| tx.membership_entries()).unwrap();
    let retirement = certificate(
        3,
        Action::Retire {
            target: member(2).node,
            retained: known.iter().map(|e| e.record.id()).collect(),
        },
    );
    t.db.transaction(|tx| membership_state::apply(tx, &[retirement]))
        .unwrap();
    assert!(matches!(
        membership_state::approve(
            &mut t.db,
            0,
            Actor::Owner,
            &signer(2),
            CLUSTER,
            member(4),
            [4; 32]
        ),
        Err(Error::PeerRetired)
    ));
    let peer = membership_state::as_peer(&member(3));
    let mut request = PeerRequest {
        cluster: CLUSTER,
        node: peer.node,
        command: PeerCommand::Status,
    };
    assert!(matches!(
        membership::handle(&mut t.db, &peer.key, &request),
        Err(Error::PeerRetired)
    ));
    request.command = PeerCommand::MembershipStatus;
    membership::handle(&mut t.db, &peer.key, &request).unwrap();
}

#[test]
fn corrupted_membership_signature_is_rejected_on_reopen() {
    let t = Test::new();
    let db = rusqlite::Connection::open(t.path.join("db")).unwrap();
    let bytes: Vec<u8> = db
        .query_row("SELECT bytes FROM membership_log WHERE seq=2", [], |r| {
            r.get(0)
        })
        .unwrap();
    let original = Certificate::from_bytes(&bytes).unwrap();
    let mut signature = *original.signature();
    signature[0] ^= 1;
    let corrupted = Certificate::new(original.statement().clone(), signature).unwrap();
    db.execute(
        "UPDATE membership_log SET id=?1,bytes=?2 WHERE seq=2",
        rusqlite::params![corrupted.id(), corrupted.bytes()],
    )
    .unwrap();
    assert!(matches!(
        SqliteStore::open(t.path.join("db"), t.identity),
        Err(Error::InvalidSignature)
    ));
}

#[test]
fn a_retired_pinned_peer_cannot_block_later_admit_and_retire() {
    let mut t = Test::new();
    let max_effective = 8;
    let max_unrooted = 4;
    // Retire peer 3 first, as the audit's scenario does: a pinned peer keeps its
    // identity but loses authority, and may still exchange membership evidence.
    let retire_3 = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    t.db.transaction(|tx| {
        membership_state::apply_bounded(tx, &[retire_3], max_effective, max_unrooted)
    })
    .unwrap();
    t.db.transaction(|tx| {
        assert_eq!(
            membership_state::state(tx)?.unwrap().nodes[&member(3).node],
            Status::Retired
        );
        Ok(())
    })
    .unwrap();
    let before =
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap();
    // The retired peer signs self-issued records with fresh nonces. None of them
    // is effective evidence; they are bounded by the non-effective budget.
    let attacker = signer(3);
    let records: Vec<Certificate> = (0..2 * max_unrooted as u64)
        .map(|i| {
            let mut nonce = [0; 32];
            nonce[..8].copy_from_slice(&i.to_be_bytes());
            attacker
                .sign(Statement {
                    cluster: CLUSTER,
                    issuer: member(3).node,
                    signing_key: attacker.public_key(),
                    nonce,
                    action: Action::Admit(member(3)),
                })
                .unwrap()
        })
        .collect();
    // A page over the non-effective budget is rejected whole: nothing is
    // silently dropped, no partial append is committed, and the state is
    // unchanged.
    assert!(matches!(
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &records, max_effective, max_unrooted)
        }),
        Err(Error::InvalidRequest)
    ));
    let entries =
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap();
    assert_eq!(entries, before);
    // Within the non-effective budget they are retained (they could become
    // effective after a dismissal or late admission proof).
    t.db.transaction(|tx| {
        membership_state::apply_bounded(tx, &records[..max_unrooted], max_effective, max_unrooted)
    })
    .unwrap();
    let entries =
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap();
    assert_eq!(entries, before + max_unrooted);
    // The effective budget is untouched, so admission and retirement still commit.
    let admit_4 = certificate(2, Action::Admit(member(4)));
    let retire_4 = certificate(
        2,
        Action::Retire {
            target: member(4).node,
            retained: Default::default(),
        },
    );
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &[admit_4, retire_4], max_effective, max_unrooted)
        })
        .unwrap();
    assert_eq!(state.nodes[&member(4).node], Status::Retired);
}

#[test]
fn an_active_peer_cannot_fill_the_member_budget_or_block_retirement() {
    let mut t = Test::new();
    let max_effective = 8;
    let max_unrooted = 8;
    let attacker = signer(3);
    let self_admits = |from: u64, to: u64| -> Vec<Certificate> {
        (from..to)
            .map(|i| {
                let mut nonce = [0; 32];
                nonce[..8].copy_from_slice(&i.to_be_bytes());
                attacker
                    .sign(Statement {
                        cluster: CLUSTER,
                        issuer: member(3).node,
                        signing_key: attacker.public_key(),
                        nonce,
                        action: Action::Admit(member(3)),
                    })
                    .unwrap()
            })
            .collect()
    };
    // An active peer contributes at most the per-issuer certificate quota (here
    // `max_effective`), so one peer cannot fill the shared member budget.
    let first = self_admits(0, max_effective as u64);
    t.db.transaction(|tx| membership_state::apply_bounded(tx, &first, max_effective, max_unrooted))
        .unwrap();
    let entries =
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap();
    assert_eq!(entries, 2 + max_effective);
    // Additional records from the same issuer exceed its quota and reject whole.
    let extra = self_admits(max_effective as u64, 3 * max_effective as u64);
    assert!(matches!(
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &extra, max_effective, max_unrooted)
        }),
        Err(Error::InvalidRequest)
    ));
    assert_eq!(
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap(),
        2 + max_effective
    );
    // The owner can still retire the active abuser and then admit a new node.
    let retire_3 = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &[retire_3], max_effective, max_unrooted)
        })
        .unwrap();
    assert_eq!(state.nodes[&member(3).node], Status::Retired);
    let admit_4 = certificate(2, Action::Admit(member(4)));
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &[admit_4], max_effective, max_unrooted)
        })
        .unwrap();
    assert!(matches!(state.nodes[&member(4).node], Status::Active(_)));
}

#[test]
fn retirement_is_accepted_when_the_member_budget_is_full() {
    let mut t = Test::new();
    let max_effective = 8;
    let max_unrooted = 8;
    // Fill the live member budget to its cap: node 3 admits 4..=7 and node 4
    // admits 8 and 9. Each issuer stays within its own quota.
    let mut records = Vec::new();
    for n in 4..=7u8 {
        records.push(certificate(3, Action::Admit(member(n))));
    }
    for n in 8..=9u8 {
        records.push(certificate(4, Action::Admit(member(n))));
    }
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &records, max_effective, max_unrooted)
        })
        .unwrap();
    let live = state
        .nodes
        .values()
        .filter(|status| matches!(status, Status::Active(_)))
        .count();
    assert_eq!(live, max_effective);
    // Retiring node 3 while the budget is full must succeed. Retain the
    // admissions it issued so nodes 4..=7 stay active.
    let retained: std::collections::BTreeSet<_> = records[..4].iter().map(|c| c.id()).collect();
    let retire_3 = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained,
        },
    );
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &[retire_3], max_effective, max_unrooted)
        })
        .unwrap();
    assert_eq!(state.nodes[&member(3).node], Status::Retired);
    // The retirement freed one slot, so a legitimate admission succeeds after it.
    let admit_10 = certificate(2, Action::Admit(member(10)));
    let state =
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, &[admit_10], max_effective, max_unrooted)
        })
        .unwrap();
    assert!(matches!(state.nodes[&member(10).node], Status::Active(_)));
}

#[test]
fn applying_the_same_records_in_any_order_reaches_the_same_state() {
    let max_effective = 8;
    let max_unrooted = 8;
    let admit_4 = certificate(3, Action::Admit(member(4)));
    let admit_5 = certificate(3, Action::Admit(member(5)));
    let retire_4 = certificate(
        3,
        Action::Retire {
            target: member(4).node,
            retained: Default::default(),
        },
    );
    let forward = vec![admit_4.clone(), admit_5.clone(), retire_4.clone()];
    let reverse = vec![retire_4.clone(), admit_5.clone(), admit_4.clone()];
    let duplicated = vec![admit_4.clone(), admit_5.clone(), admit_4, retire_4, admit_5];
    let mut results = Vec::new();
    for records in [forward, reverse, duplicated] {
        let mut t = Test::new();
        let state =
            t.db.transaction(|tx| {
                membership_state::apply_bounded(tx, &records, max_effective, max_unrooted)
            })
            .unwrap();
        let entries =
            t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
                .unwrap();
        results.push((state, entries));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
    assert_eq!(results[0].0.nodes[&member(4).node], Status::Retired);
    assert!(matches!(
        results[0].0.nodes[&member(5).node],
        Status::Active(_)
    ));
    assert_eq!(results[0].1, 5);
}

#[test]
fn dismissal_is_accepted_when_the_member_budget_is_full() {
    let mut t = Test::new();
    let max_effective = 8;
    let max_unrooted = 8;
    let apply = |t: &mut Test, records: &[Certificate]| {
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, records, max_effective, max_unrooted)
        })
        .unwrap()
    };
    // Create a pending retirement that an independent active node can dismiss.
    // admit 4, have 3 retire 4, then have the owner retire 3 without retaining
    // 3's retirement: 4 becomes conflicted and 3's retirement stays pending.
    let admit_4 = certificate(2, Action::Admit(member(4)));
    apply(&mut t, &[admit_4]);
    let retire_4 = certificate(
        3,
        Action::Retire {
            target: member(4).node,
            retained: Default::default(),
        },
    );
    apply(&mut t, std::slice::from_ref(&retire_4));
    let retire_3 = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    let state = apply(&mut t, std::slice::from_ref(&retire_3));
    assert_eq!(state.nodes[&member(4).node], Status::Conflict);
    assert!(state.pending_retirements.contains_key(&retire_4.id()));
    // Admit an independent active node (5), then fill the live member budget to
    // 8 using two issuers within their quotas.
    let admit_5 = certificate(2, Action::Admit(member(5)));
    apply(&mut t, std::slice::from_ref(&admit_5));
    let mut fill = Vec::new();
    for n in 6..=9u8 {
        fill.push(certificate(5, Action::Admit(member(n))));
    }
    apply(&mut t, &fill);
    let admit_11 = certificate(6, Action::Admit(member(11)));
    let state = apply(&mut t, std::slice::from_ref(&admit_11));
    let live = state
        .nodes
        .values()
        .filter(|status| matches!(status, Status::Active(_) | Status::Conflict))
        .count();
    assert_eq!(live, max_effective);
    // Node 5 dismisses node 3's pending retirement while the budget is full.
    let dismiss = certificate(
        5,
        Action::Dismiss {
            retirements: [retire_4.id()].into(),
        },
    );
    let state = apply(&mut t, std::slice::from_ref(&dismiss));
    assert!(matches!(state.nodes[&member(4).node], Status::Active(_)));
    assert!(state.dismissed.contains(&retire_4.id()));
}

#[test]
fn an_over_budget_membership_page_does_not_advance_the_ack_cursor() {
    let mut t = Test::new();
    let epoch = LogEpoch([3; 32]);
    let sender = member(5).node;
    let retire_3 = certificate(
        2,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    t.db.transaction(|tx| membership_state::apply_bounded(tx, &[retire_3], 8, 8))
        .unwrap();
    let before =
        t.db.transaction(|tx| Ok(tx.membership_entries()?.len()))
            .unwrap();
    // Retired peer 3 signs non-effective records with fresh nonces.
    let attacker = signer(3);
    let records: Vec<Certificate> = (0..5u64)
        .map(|i| {
            let mut nonce = [0; 32];
            nonce[..8].copy_from_slice(&i.to_be_bytes());
            attacker
                .sign(Statement {
                    cluster: CLUSTER,
                    issuer: member(3).node,
                    signing_key: attacker.public_key(),
                    nonce,
                    action: Action::Admit(member(3)),
                })
                .unwrap()
        })
        .collect();
    let page = Page {
        epoch,
        after: 0,
        through: 5,
        high: 5,
        entries: records
            .iter()
            .enumerate()
            .map(|(i, record)| LogEntry {
                seq: i as u64 + 1,
                record: record.clone(),
            })
            .collect(),
    };
    // The non-effective budget is 2, so the page of 5 must fail as a whole.
    assert!(matches!(
        t.db.transaction(|tx| membership_log::receive_bounded(tx, sender, &page, 8, 2)),
        Err(Error::InvalidRequest)
    ));
    t.db.transaction(|tx| {
        assert_eq!(tx.membership_cursor(sender, epoch)?, 0);
        assert_eq!(tx.membership_entries()?.len(), before);
        Ok(())
    })
    .unwrap();
    // Within budget the same page applies and only then advances the cursor.
    let through =
        t.db.transaction(|tx| membership_log::receive_bounded(tx, sender, &page, 8, 5))
            .unwrap();
    assert_eq!(through, 5);
    t.db.transaction(|tx| {
        assert_eq!(tx.membership_cursor(sender, epoch)?, 5);
        assert_eq!(tx.membership_entries()?.len(), before + 5);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_joined_node_cannot_use_its_local_identity_as_cluster_authority() {
    let mut a = Test::new();
    let identity = Identity {
        cluster: CLUSTER,
        node: member(4).node,
        epoch: LogEpoch([4; 32]),
    };
    let mut c = SqliteStore::open(":memory:", identity).unwrap();
    let (_, _admin) = application::bootstrap_admin(&mut c, &mut Entropy(20), i64::MAX).unwrap();
    membership_state::initialize(&mut c, &signer(4), member(4), false).unwrap();
    assert!(matches!(
        membership_state::approve(
            &mut c,
            0,
            Actor::Owner,
            &signer(4),
            CLUSTER,
            member(5),
            [8; 32]
        ),
        Err(Error::Unauthenticated)
    ));
    let root =
        a.db.transaction(|tx| tx.membership_root())
            .unwrap()
            .unwrap();
    membership_state::join(
        &mut c,
        0,
        Actor::Owner,
        CLUSTER,
        member(2),
        root.clone(),
        false,
    )
    .unwrap();
    membership_state::approve(
        &mut a.db,
        0,
        Actor::Owner,
        &signer(2),
        CLUSTER,
        member(4),
        [2; 32],
    )
    .unwrap();
    let records = a.db.transaction(|tx| tx.membership_entries()).unwrap();
    let ab = records
        .iter()
        .find(|e| matches!(&e.record.statement().action,Action::Admit(m) if m.node==member(3).node))
        .unwrap()
        .record
        .clone();
    c.transaction(|tx| {
        membership_state::apply(
            tx,
            &records.iter().map(|e| e.record.clone()).collect::<Vec<_>>(),
        )
    })
    .unwrap();
    assert!(matches!(
        membership_state::inspect(&mut c, Actor::Owner, 0)
            .unwrap()
            .nodes[&member(4).node],
        Status::Active(_)
    ));
    // B's cut knows A's approval of B but not A's approval of C.
    let retire_a = certificate(
        3,
        Action::Retire {
            target: member(2).node,
            retained: [ab.id()].into(),
        },
    );
    c.transaction(|tx| membership_state::apply(tx, &[retire_a]))
        .unwrap();
    assert_eq!(
        membership_state::inspect(&mut c, Actor::Owner, 0)
            .unwrap()
            .nodes[&member(4).node],
        Status::Unconfirmed
    );
    assert!(matches!(
        membership_state::approve(
            &mut c,
            0,
            Actor::Owner,
            &signer(4),
            CLUSTER,
            member(5),
            [9; 32]
        ),
        Err(Error::Unauthenticated)
    ));
    // Restart initialization cannot turn a joined node into a new founder.
    membership_state::initialize(&mut c, &signer(4), member(4), true).unwrap();
    assert_eq!(
        c.transaction(|tx| tx.membership_root()).unwrap().unwrap(),
        root
    );
    assert_eq!(
        membership_state::inspect(&mut c, Actor::Owner, 0)
            .unwrap()
            .nodes[&member(4).node],
        Status::Unconfirmed
    );
}

#[test]
fn a_dismissal_cannot_release_hidden_admissions_past_the_member_budget() {
    let mut t = Test::new();
    let max_effective = 8;
    let max_unrooted = 16;
    let apply = |t: &mut Test, records: &[Certificate]| {
        t.db.transaction(|tx| {
            membership_state::apply_bounded(tx, records, max_effective, max_unrooted)
        })
    };
    // Nodes 3 and 4 retire each other, so their later records stay ineffective.
    let retire_4 = certificate(
        3,
        Action::Retire {
            target: member(4).node,
            retained: Default::default(),
        },
    );
    let retire_3 = certificate(
        4,
        Action::Retire {
            target: member(3).node,
            retained: Default::default(),
        },
    );
    apply(
        &mut t,
        &[
            certificate(2, Action::Admit(member(4))),
            retire_4,
            retire_3.clone(),
        ],
    )
    .unwrap();
    // While conflicted, node 3 admits 5..=8. They stay hidden in the
    // non-effective budget, ready to be released by a dismissal.
    let hidden: Vec<Certificate> = (5..=8u8)
        .map(|n| certificate(3, Action::Admit(member(n))))
        .collect();
    apply(&mut t, &hidden).unwrap();
    // Fill the live budget to 8: 2, 3, 4 (conflict), 9, then 10..=13 by 9.
    apply(&mut t, &[certificate(2, Action::Admit(member(9)))]).unwrap();
    let fill: Vec<Certificate> = (10..=13u8)
        .map(|n| certificate(9, Action::Admit(member(n))))
        .collect();
    let state = apply(&mut t, &fill).unwrap();
    let live = state
        .nodes
        .values()
        .filter(|status| matches!(status, Status::Active(_) | Status::Conflict))
        .count();
    assert_eq!(live, max_effective);
    // Dismissing 4's retirement would revive node 3 and its hidden admissions.
    // The whole page must be rejected instead of exceeding the budget.
    let dismiss = certificate(
        9,
        Action::Dismiss {
            retirements: [retire_3.id()].into(),
        },
    );
    assert!(matches!(
        apply(&mut t, &[dismiss]),
        Err(Error::InvalidRequest)
    ));
    let live = membership_state::inspect(&mut t.db, Actor::Owner, 0)
        .unwrap()
        .nodes
        .values()
        .filter(|status| matches!(status, Status::Active(_) | Status::Conflict))
        .count();
    assert!(live <= max_effective);
}

#[test]
fn a_join_with_a_distinct_anchor_projects_the_anchor_into_the_peer_table() {
    let mut a = Test::new();
    let identity = Identity {
        cluster: CLUSTER,
        node: member(5).node,
        epoch: LogEpoch([5; 32]),
    };
    let mut b = SqliteStore::open(":memory:", identity).unwrap();
    let (_, _admin) = application::bootstrap_admin(&mut b, &mut Entropy(30), i64::MAX).unwrap();
    membership_state::initialize(&mut b, &signer(5), member(5), false).unwrap();
    let root =
        a.db.transaction(|tx| tx.membership_root())
            .unwrap()
            .unwrap();
    // contact is member 3; the root certificate admits anchor member 2.
    membership_state::join(&mut b, 0, Actor::Owner, CLUSTER, member(3), root, false).unwrap();
    b.transaction(|tx| {
        assert!(tx.peer(member(3).node)?.is_some(), "contact is projected");
        assert!(
            tx.peer(member(2).node)?.is_some(),
            "the active trust anchor must be projected too"
        );
        Ok(())
    })
    .unwrap();
}
