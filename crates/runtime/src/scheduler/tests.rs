use super::failures::retry_delay;
use super::policy::{BlockReason, PolicyGate, SyncControl, SyncGate, SyncTrigger};
use super::schedule::{
    MAX_BACKOFF_MICROS, SyncSchedule, auto_interval, due_interval, restore_due_micros,
    retry_due_micros,
};
use super::{is_reachability, is_unreachable};
use harmion_domain::NodeId;
use harmion_node::membership::PeerKey;
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::time::Instant;

#[test]
fn peer_transports_have_independent_periodic_intervals() {
    let iroh = PeerKey::Iroh([1; 32]);
    let https = PeerKey::SignedHttps([2; 32]);
    let tls = PeerKey::TlsCertificate(vec![3; 4]);
    assert_eq!(auto_interval(&iroh, 30, 300), Some(Duration::from_secs(30)));
    assert_eq!(auto_interval(&tls, 30, 300), Some(Duration::from_secs(30)));
    assert_eq!(
        auto_interval(&https, 30, 300),
        Some(Duration::from_secs(300))
    );
    // A zero Signed-HTTPS interval disables only that transport.
    assert_eq!(auto_interval(&iroh, 30, 0), Some(Duration::from_secs(30)));
    assert_eq!(auto_interval(&https, 30, 0), None);
    // Host-triggered gated sweeps keep the legacy `0 = always due` behavior
    // for non-Signed-HTTPS peers while Signed-HTTPS stays disabled.
    assert_eq!(due_interval(&iroh, 0, 300), Some(Duration::from_secs(0)));
    assert_eq!(due_interval(&https, 0, 300), None);
}

#[test]
fn zero_sync_seconds_disables_every_periodic_interval() {
    let connections = [
        (NodeId([1; 32]), PeerKey::Iroh([1; 32])),
        (NodeId([2; 32]), PeerKey::SignedHttps([2; 32])),
        (NodeId([3; 32]), PeerKey::TlsCertificate(vec![3; 4])),
    ];
    for (_, key) in &connections {
        assert_eq!(auto_interval(key, 0, 300), None);
        assert_eq!(auto_interval(key, 0, 0), None);
    }
    assert_eq!(due_interval(&PeerKey::SignedHttps([2; 32]), 0, 300), None);
    let scheduled: BTreeSet<NodeId> = connections
        .iter()
        .filter(|(_, key)| auto_interval(key, 0, 300).is_some())
        .map(|(node, _)| *node)
        .collect();
    assert!(scheduled.is_empty());
}

#[test]
fn iroh_and_signed_https_peers_become_due_on_their_own_intervals() {
    let iroh = NodeId([1; 32]);
    let https = NodeId([2; 32]);
    let peers = BTreeSet::from([iroh, https]);
    let now = Instant::now();
    let iroh_interval = auto_interval(&PeerKey::Iroh([9; 32]), 30, 300).unwrap();
    let https_interval = auto_interval(&PeerKey::SignedHttps([8; 32]), 30, 300).unwrap();
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now).len(), 2);
    schedule.complete(iroh, 0, now + iroh_interval, None);
    schedule.complete(https, 0, now + https_interval, None);
    // Neither peer is due before the shorter interval.
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(29))
            .is_empty()
    );
    // The iroh peer is due after sync_seconds, not after the Signed-HTTPS
    // interval.
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now + iroh_interval),
        [iroh]
    );
    schedule.complete(iroh, 0, now + Duration::from_secs(10_000), None);
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(299))
            .is_empty()
    );
    // The Signed-HTTPS peer waits for its own 300-second interval.
    assert_eq!(
        schedule.start_ready(peers, false, now + https_interval),
        [https]
    );
}

#[test]
fn policy_gate_blocks_with_stable_reason() {
    let gate = PolicyGate::new();
    assert!(gate.permit().is_ok());
    gate.set(false, Some(BlockReason::new("wifi_only")));
    assert_eq!(gate.permit().unwrap_err().code, "wifi_only");
    gate.set(true, None);
    assert!(gate.permit().is_ok());
    assert!(gate.blocked_reason().is_none());
}

#[test]
fn triggers_coalesce() {
    let control = SyncControl::default();
    assert!(!control.pending());
    control.request(SyncTrigger::AppConnect);
    control.request(SyncTrigger::NetworkReturn);
    control.request(SyncTrigger::AppConnect);
    let taken = control.take();
    assert_eq!(taken.len(), 2);
    assert!(taken.contains(&SyncTrigger::AppConnect));
    assert!(!control.pending());
}

#[test]
fn only_reachability_codes_are_unreachable() {
    for code in ["timeout", "transport_error", "capacity"] {
        assert!(is_reachability(code), "{code}");
    }
    for code in ["timeout", "transport_error"] {
        assert!(is_unreachable(code), "{code}");
    }
    assert!(
        !is_unreachable("capacity"),
        "a temporary rate limit is not an offline peer"
    );
    for code in [
        "invalid_response",
        "record_rejected",
        "peer_retired",
        "membership_conflict",
        "unauthenticated",
        "identity_mismatch",
        "storage_error",
        "sync_error",
    ] {
        assert!(!is_reachability(code), "{code}");
    }
}

#[test]
fn capacity_uses_a_short_bounded_backoff() {
    let base = Duration::from_secs(1800);
    assert_eq!(
        retry_delay(base, 1, Some("capacity")),
        Duration::from_secs(15)
    );
    assert_eq!(
        retry_delay(base, 2, Some("capacity")),
        Duration::from_secs(30)
    );
    assert_eq!(
        retry_delay(base, 3, Some("capacity")),
        Duration::from_secs(60)
    );
    assert_eq!(
        retry_delay(base, 4, Some("capacity")),
        Duration::from_secs(120)
    );
    assert_eq!(
        retry_delay(base, 9, Some("capacity")),
        Duration::from_secs(120)
    );
    // Ordinary reachability keeps the exponential interval backoff.
    assert_eq!(
        retry_delay(base, 1, Some("timeout")),
        Duration::from_secs(3600)
    );
}

#[test]
fn restored_capacity_failure_waits_only_a_minute() {
    let now_micros = 10_000_000i64;
    let interval = 30 * 60 * 1_000_000i64;
    let failure = harmion_node::sync_status::Failure {
        attempted_at: now_micros,
        code: "capacity".into(),
    };
    assert_eq!(
        retry_due_micros(Some(&failure), None, interval, now_micros),
        Some(now_micros + 60_000_000)
    );
    assert_eq!(
        restore_due_micros(Some(&failure), interval, now_micros),
        Some(now_micros + 60_000_000)
    );
    let timeout = harmion_node::sync_status::Failure {
        attempted_at: now_micros,
        code: "timeout".into(),
    };
    assert_eq!(
        restore_due_micros(Some(&timeout), interval, now_micros),
        Some(now_micros + 3600 * 1_000_000)
    );
}

#[test]
fn a_peer_becomes_unreachable_after_three_reachability_failures() {
    let node = NodeId([1; 32]);
    let now = Instant::now();
    let mut schedule = SyncSchedule::default();
    schedule.start_ready(BTreeSet::from([node]), false, now);

    schedule.complete(node, 1, now, Some("timeout"));
    assert_eq!(schedule.unreachable(), 0);
    schedule.complete(node, 2, now, Some("transport_error"));
    assert_eq!(schedule.unreachable(), 0);
    schedule.complete(node, 3, now, Some("timeout"));
    assert_eq!(schedule.unreachable(), 1);
    // Capacity neither advances nor clears the unreachable streak.
    schedule.complete(node, 4, now, Some("capacity"));
    assert_eq!(schedule.unreachable(), 1);
    // A real failure ends the streak: the next timeout starts over.
    schedule.complete(node, 5, now, Some("record_rejected"));
    assert_eq!(schedule.unreachable(), 0);
    schedule.complete(node, 6, now, Some("timeout"));
    assert_eq!(schedule.unreachable(), 0);
    // A success clears it too.
    schedule.complete(node, 0, now, None);
    assert_eq!(schedule.unreachable(), 0);
}

#[test]
fn consecutive_capacity_failures_keep_a_peer_reachable() {
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let now = Instant::now();
    let retry = now + Duration::from_secs(15);
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now), [node]);
    for failures in 1..=3 {
        schedule.complete(node, failures, retry, Some("capacity"));
        assert_eq!(
            schedule.unreachable(),
            0,
            "capacity round {failures} is not an offline peer"
        );
    }
    // Capacity keeps its short backoff instead of retrying immediately.
    assert!(schedule.start_ready(peers.clone(), false, now).is_empty());
    assert_eq!(schedule.start_ready(peers, false, retry), [node]);

    // The manual path uses the same separation.
    let mut manual = SyncSchedule::default();
    for _ in 0..3 {
        manual.manual_complete(node, Some("capacity"), now, Duration::from_secs(1800));
        assert_eq!(manual.unreachable(), 0);
    }
}

#[test]
fn schedule_backs_off_and_recovers() {
    let now = Instant::now();
    let peers: BTreeSet<NodeId> = [NodeId([1; 32]), NodeId([2; 32])].into_iter().collect();
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now).len(), 2);
    let retry = now + Duration::from_secs(30);
    schedule.complete(NodeId([1; 32]), 1, retry, Some("timeout"));
    schedule.complete(NodeId([2; 32]), 0, retry, None);
    // Neither the failed peer nor the successful one is due before `retry`.
    assert_eq!(schedule.start_ready(peers.clone(), false, now).len(), 0);
    // A recovery hint waits for interfaces to settle and then bypasses backoff.
    schedule.request_recovery(now);
    assert_eq!(schedule.start_ready(peers.clone(), false, now).len(), 0);
    assert_eq!(
        schedule
            .start_ready(peers, false, now + Duration::from_secs(2))
            .len(),
        2
    );
}

#[test]
fn aborting_inflight_rounds_releases_their_peers() {
    let node = NodeId([1; 32]);
    let now = Instant::now();
    let peers = BTreeSet::from([node]);
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now), [node]);
    // Without a completion the peer stays excluded, which is exactly what a
    // policy abort used to leave behind for the life of the runtime.
    assert!(schedule.start_ready(peers.clone(), false, now).is_empty());
    schedule.abort_all();
    assert_eq!(schedule.start_ready(peers, false, now), [node]);
}

// Ported from the daemon's previous in-process scheduler tests: ordering and
// backoff semantics must not change when the daemon moves onto this loop.
#[test]
fn waiting_peer_gets_next_slot_during_continuous_saves() {
    let [a, b, c, d, e] = [1, 2, 3, 4, 5].map(|id| NodeId([id; 32]));
    let peers = BTreeSet::from([a, b, c, d, e]);
    let now = Instant::now();
    let periodic_due = now + Duration::from_secs(120);
    let mut schedule = SyncSchedule::default();

    assert_eq!(
        schedule.start_ready(peers.clone(), false, now),
        [a, b, c, d]
    );
    assert!(schedule.start_ready(peers.clone(), true, now).is_empty());
    schedule.complete(a, 0, periodic_due, None);
    assert_eq!(schedule.start_ready(peers.clone(), true, now), [e]);

    schedule.complete(b, 0, periodic_due, None);
    assert_eq!(schedule.start_ready(peers, true, now), [a]);
}

#[test]
fn recovery_bypasses_backoff_once_after_settling_and_preserves_failures() {
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let now = Instant::now();
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now), [node]);
    schedule.complete(node, 4, now + Duration::from_secs(3600), Some("timeout"));
    schedule.request_recovery(now);
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(1))
            .is_empty()
    );
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now + Duration::from_secs(2)),
        [node]
    );
    assert_eq!(schedule.retries[&node].failures, 4);
    schedule.complete(node, 5, now + Duration::from_secs(3600), Some("timeout"));
    assert!(
        schedule
            .start_ready(peers, true, now + Duration::from_secs(3))
            .is_empty()
    );
}

#[test]
fn recovery_during_an_inflight_round_is_retained_for_one_followup() {
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let now = Instant::now();
    let mut schedule = SyncSchedule::default();
    assert_eq!(schedule.start_ready(peers.clone(), false, now), [node]);
    schedule.request_recovery(now);
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(2))
            .is_empty()
    );
    schedule.complete(node, 3, now + Duration::from_secs(3600), Some("timeout"));
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now + Duration::from_secs(3)),
        [node]
    );
    schedule.complete(node, 4, now + Duration::from_secs(3600), Some("timeout"));
    assert!(
        schedule
            .start_ready(peers, false, now + Duration::from_secs(4))
            .is_empty()
    );
}

#[test]
fn recovery_bursts_are_coalesced_but_a_later_reconnect_is_not_lost() {
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let now = Instant::now();
    let mut schedule = SyncSchedule::default();
    schedule.start_ready(peers.clone(), false, now);
    schedule.complete(node, 1, now + Duration::from_secs(3600), Some("timeout"));
    schedule.request_recovery(now);
    schedule.request_recovery(now + Duration::from_secs(1));
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now + Duration::from_secs(2)),
        [node]
    );
    schedule.complete(node, 2, now + Duration::from_secs(3600), Some("timeout"));
    schedule.request_recovery(now + Duration::from_secs(3));
    schedule.request_recovery(now + Duration::from_secs(20));
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(31))
            .is_empty()
    );
    assert_eq!(
        schedule.start_ready(peers, false, now + Duration::from_secs(32)),
        [node]
    );
}

#[test]
fn recovery_preserves_four_slot_limit_and_existing_wait_order() {
    let [a, b, c, d, e] = [1, 2, 3, 4, 5].map(|id| NodeId([id; 32]));
    let peers = BTreeSet::from([a, b, c, d, e]);
    let now = Instant::now();
    let mut schedule = SyncSchedule::default();
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now),
        [a, b, c, d]
    );
    schedule.request_recovery(now);
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(2))
            .is_empty()
    );
    schedule.complete(a, 3, now + Duration::from_secs(3600), Some("timeout"));
    assert_eq!(
        schedule.start_ready(peers.clone(), false, now + Duration::from_secs(3)),
        [e]
    );
    schedule.complete(b, 2, now + Duration::from_secs(3600), Some("timeout"));
    assert_eq!(
        schedule.start_ready(peers, false, now + Duration::from_secs(4)),
        [a]
    );
}

#[test]
fn cold_start_restores_only_a_failure_window() {
    let now = Instant::now();
    let now_micros = 10_000_000i64;
    let interval = 30 * 60 * 1_000_000i64;
    let failed = NodeId([1; 32]);
    let succeeded = NodeId([2; 32]);
    let failure = harmion_node::sync_status::Failure {
        attempted_at: now_micros - 5 * 60 * 1_000_000,
        code: "timeout".into(),
    };
    let observation = harmion_node::sync_status::Observation {
        local_epoch: harmion_protocol::LogEpoch([1; 32]),
        acknowledged_through: 0,
        remote_epoch: harmion_protocol::LogEpoch([2; 32]),
        remote_high: 0,
        received_through: 0,
        succeeded_at: now_micros - 5 * 60 * 1_000_000,
    };
    // A recent success would defer the peer under `retry_due_micros`, but the
    // startup decision ignores it: the peer is still due at once.
    assert!(retry_due_micros(None, Some(&observation), interval, now_micros) > Some(now_micros));
    assert_eq!(restore_due_micros(None, interval, now_micros), None);
    let mut schedule = SyncSchedule::default();
    schedule.seed(
        [
            (
                failed,
                restore_due_micros(Some(&failure), interval, now_micros),
                true,
                true,
            ),
            (
                succeeded,
                restore_due_micros(None, interval, now_micros),
                false,
                false,
            ),
        ],
        now_micros,
        now,
    );
    let peers = BTreeSet::from([failed, succeeded]);
    // A peer whose last round completed is due at once: the restart may have
    // left unsynced local changes and the in-memory schedule that paced them is
    // gone. A recent observation must not delay the startup round.
    assert_eq!(schedule.start_ready(peers.clone(), false, now), [succeeded]);
    // The peer that just failed waits out its one-hour cooldown.
    assert!(
        schedule
            .start_ready(peers.clone(), false, now + Duration::from_secs(54 * 60))
            .is_empty()
    );
    assert_eq!(
        schedule.start_ready(peers, false, now + Duration::from_secs(55 * 60)),
        [failed]
    );
}

#[test]
fn a_future_timestamp_cannot_skip_a_peer_for_years() {
    let now_micros = 10_000_000i64;
    let observation = harmion_node::sync_status::Observation {
        local_epoch: harmion_protocol::LogEpoch([1; 32]),
        acknowledged_through: 0,
        remote_epoch: harmion_protocol::LogEpoch([2; 32]),
        remote_high: 0,
        received_through: 0,
        succeeded_at: now_micros + 10 * 365 * 24 * 60 * 60 * 1_000_000,
    };
    assert_eq!(
        retry_due_micros(None, Some(&observation), 30 * 60 * 1_000_000, now_micros),
        Some(now_micros + MAX_BACKOFF_MICROS)
    );
}

#[test]
fn inbound_contact_clears_backoff_for_a_pending_save() {
    let now = Instant::now();
    let now_micros = 10_000_000i64;
    let interval = 30 * 60 * 1_000_000i64;
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let failure = harmion_node::sync_status::Failure {
        attempted_at: now_micros,
        code: "timeout".into(),
    };
    let mut schedule = SyncSchedule::default();
    schedule.seed(
        [(
            node,
            retry_due_micros(Some(&failure), None, interval, now_micros),
            true,
            true,
        )],
        now_micros,
        now,
    );
    assert!(schedule.start_ready(peers.clone(), true, now).is_empty());

    schedule.peer_seen(node, now, Duration::from_secs(1800));
    // A save after the peer contacted us must not wait for the old backoff.
    assert_eq!(schedule.start_ready(peers, true, now), [node]);
}

#[test]
fn pending_save_does_not_bypass_failure_backoff() {
    let node = NodeId([1; 32]);
    let peers = BTreeSet::from([node]);
    let now = Instant::now();
    let retry_due = now + Duration::from_secs(60);
    let mut schedule = SyncSchedule::default();

    assert_eq!(schedule.start_ready(peers.clone(), false, now), [node]);
    schedule.complete(node, 1, retry_due, Some("timeout"));
    assert!(schedule.start_ready(peers.clone(), true, now).is_empty());
    assert_eq!(schedule.start_ready(peers, false, retry_due), [node]);
}
