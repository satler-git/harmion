//! Sync scheduling shared by the daemon and Android.
//!
//! The policy itself is host-specific: Android asks ConnectivityManager and the
//! battery APIs, the daemon always allows. This module only asks a [`SyncGate`]
//! before starting a round, coalesces triggers and keeps the existing per-peer
//! backoff. Blocking never breaks local reads or writes; the durable cursors are
//! the resume point once the gate permits again.
use crate::status::SyncStatusView;
use harmion_domain::NodeId;
use harmion_net_native::{SharedStore, SystemHost, sync};
use harmion_node::{
    application::Host,
    storage::{Store, Transaction},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

/// Consecutive reachability failures before a peer is reported as unreachable.
/// A single timeout is ordinary; only a peer that stays away for several rounds
/// is worth telling the user about.
const UNREACHABLE_AFTER_FAILURES: u32 = 3;

/// Automatic rounds must not spend the manual budget on a peer that is known to
/// be offline. A manual round keeps the historical 30-second exchange budget.
pub(crate) const AUTO_SYNC_DEADLINE: Duration = Duration::from_secs(15);
pub(crate) const MANUAL_SYNC_DEADLINE: Duration = Duration::from_secs(30);

/// The scheduler never waits longer than this between attempts to one peer.
const MAX_BACKOFF_MICROS: i64 = 60 * 60 * 1_000_000;

/// WorkManager's periodic work may run up to its flex window before the exact
/// due time. Treating that small early window as due keeps a 30-minute setting
/// from silently becoming 60 minutes.
const AUTO_DUE_GRACE_MICROS: i64 = 5 * 60 * 1_000_000;

/// Why sync was requested. The trigger is diagnostic only; it never bypasses
/// the gate and never expands what is synchronized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncTrigger {
    Periodic,
    LocalSave,
    AppConnect,
    NetworkReturn,
    Manual,
}

impl SyncTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Periodic => "periodic",
            Self::LocalSave => "local_save",
            Self::AppConnect => "app_connect",
            Self::NetworkReturn => "network_return",
            Self::Manual => "manual",
        }
    }
}

/// Why the runtime is not synchronizing. Values are stable so the UI can map
/// them to strings without parsing free-form messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockReason {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl BlockReason {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: None,
        }
    }
    pub fn with_message(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: Some(message.into()),
        }
    }
}

/// Host policy check. Implementations must be cheap and must not block.
pub trait SyncGate: Send + Sync + 'static {
    fn permit(&self) -> Result<(), BlockReason>;
}

/// Gate used by the daemon and by embedded hosts that have no policy of their own.
#[derive(Debug, Default)]
pub struct OpenGate;

impl SyncGate for OpenGate {
    fn permit(&self) -> Result<(), BlockReason> {
        Ok(())
    }
}

/// Gate driven by the host (Android) through [`crate::NodeRuntime::set_sync_policy`].
#[derive(Debug)]
pub struct PolicyGate {
    permitted: std::sync::atomic::AtomicBool,
    reason: Mutex<Option<BlockReason>>,
    changed: tokio::sync::Notify,
}

impl Default for PolicyGate {
    fn default() -> Self {
        Self {
            permitted: std::sync::atomic::AtomicBool::new(true),
            reason: Mutex::new(None),
            changed: tokio::sync::Notify::new(),
        }
    }
}

impl PolicyGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Update the policy and wake the scheduler. `permitted = false` aborts
    /// in-flight rounds; every sync round is transactional and resumable.
    pub fn set(&self, permitted: bool, reason: Option<BlockReason>) {
        *self.reason.lock().expect("policy reason") = if permitted { None } else { reason };
        self.permitted
            .store(permitted, std::sync::atomic::Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    pub fn is_permitted(&self) -> bool {
        self.permitted.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn blocked_reason(&self) -> Option<BlockReason> {
        self.reason.lock().expect("policy reason").clone()
    }

    pub async fn changed(&self) {
        self.changed.notified().await;
    }
}

impl SyncGate for PolicyGate {
    fn permit(&self) -> Result<(), BlockReason> {
        if self.is_permitted() {
            Ok(())
        } else {
            Err(self
                .blocked_reason()
                .unwrap_or_else(|| BlockReason::new("policy")))
        }
    }
}

/// Trigger mailbox with a coalescing wake-up. Multiple triggers arriving while
/// a round is running are merged into one follow-up pass.
#[derive(Debug, Default)]
pub struct SyncControl {
    pending: Mutex<BTreeSet<SyncTrigger>>,
    wake: tokio::sync::Notify,
}

impl SyncControl {
    pub fn request(&self, trigger: SyncTrigger) {
        self.pending.lock().expect("sync triggers").insert(trigger);
        self.wake.notify_waiters();
    }

    pub async fn wait(&self) {
        self.wake.notified().await;
    }

    fn take(&self) -> BTreeSet<SyncTrigger> {
        std::mem::take(&mut *self.pending.lock().expect("sync triggers"))
    }

    #[cfg(test)]
    fn pending(&self) -> bool {
        !self.pending.lock().expect("sync triggers").is_empty()
    }
}

/// Snapshot of the scheduler for status APIs. Times are microseconds since the
/// Unix epoch and match the node's persisted `sync-status` clock.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SchedulerState {
    pub enabled: bool,
    pub permitted: bool,
    pub blocked: Option<BlockReason>,
    pub inflight: Vec<String>,
    pub retrying: BTreeMap<String, u32>,
    /// Peers whose latest consecutive attempts all failed for reachability
    /// reasons. They keep retrying with backoff; this is a warning, not an error.
    pub unreachable: usize,
    pub last_trigger: Option<String>,
    pub last_round_at: Option<i64>,
    pub last_success_at: Option<i64>,
    /// The latest non-reachability failure. Reachability failures are normal
    /// and never appear here.
    pub last_error: Option<String>,
    /// The peer `last_error` belongs to, so another peer's success does not
    /// clear it. Not part of the status JSON.
    #[serde(skip)]
    pub last_error_peer: Option<String>,
    pub rounds_completed: u64,
    pub rounds_failed: u64,
}

impl SchedulerState {
    pub fn view(&self) -> SyncStatusView {
        SyncStatusView {
            enabled: self.enabled,
            permitted: self.permitted,
            blocked: self.blocked.clone(),
            inflight: self.inflight.clone(),
            retrying: self.retrying.clone(),
            unreachable: self.unreachable,
            last_trigger: self.last_trigger.clone(),
            last_round_at: self.last_round_at,
            last_success_at: self.last_success_at,
            last_error: self.last_error.clone(),
            rounds_completed: self.rounds_completed,
            rounds_failed: self.rounds_failed,
        }
    }
}

/// The latest attempt's failure code, retained so status can tell ordinary
/// reachability failures from failures that need attention.
#[derive(Clone, Copy)]
struct Retry {
    failures: u32,
    /// Consecutive reachability failures. A success or a real failure resets it.
    reachability_streak: u32,
    next: Instant,
}

/// Earliest time this peer is worth attempting again, in Unix microseconds.
///
/// A reachability failure is retried after twice the configured interval (capped
/// at one hour, matching the in-process backoff after one failure). A completed
/// round is retried after one interval. A peer with neither record is due.
pub(crate) fn retry_due_micros(
    failure: Option<&harmion_node::sync_status::Failure>,
    observation: Option<&harmion_node::sync_status::Observation>,
    interval_micros: i64,
    now_micros: i64,
) -> Option<i64> {
    let cooldown = interval_micros.saturating_mul(2).min(MAX_BACKOFF_MICROS);
    let due = if let Some(failure) = failure.filter(|failure| is_reachability(&failure.code)) {
        failure.attempted_at.saturating_add(cooldown)
    } else {
        observation?.succeeded_at.saturating_add(interval_micros)
    };
    // A clock that moved backwards can leave a timestamp in the future. Never
    // skip a peer for longer than the backoff cap, and never build an `Instant`
    // far enough ahead to overflow.
    Some(due.min(now_micros.saturating_add(MAX_BACKOFF_MICROS)))
}

/// Whether an automatic round may attempt this peer now.
pub(crate) fn peer_is_due(
    tx: &mut dyn Transaction,
    node: NodeId,
    now: i64,
    interval_micros: i64,
) -> Result<bool, harmion_node::Error> {
    let failure = tx.sync_failure(node)?;
    let observation = tx.sync_observation(node)?;
    Ok(
        retry_due_micros(failure.as_ref(), observation.as_ref(), interval_micros, now)
            .is_none_or(|due| due <= now.saturating_add(AUTO_DUE_GRACE_MICROS)),
    )
}

#[derive(Default)]
struct SyncSchedule {
    retries: BTreeMap<NodeId, Retry>,
    inflight: BTreeSet<NodeId>,
    pending_saves: BTreeSet<NodeId>,
    pending_recovery: BTreeSet<NodeId>,
    recovery_due: Option<Instant>,
    last_recovery: Option<Instant>,
    ready: VecDeque<NodeId>,
}

impl SyncSchedule {
    /// A hint is not proof of connectivity. Coalesce it, allow interfaces two
    /// seconds to settle, and admit at most one backoff-bypassing wave per 30s.
    /// Preserve failure counts so a failed recovery attempt resumes backoff.
    fn request_recovery(&mut self, now: Instant) {
        let due = self
            .last_recovery
            .map_or(now + Duration::from_secs(2), |last| {
                (last + Duration::from_secs(30)).max(now + Duration::from_secs(2))
            });
        self.recovery_due.get_or_insert(due);
    }

    /// Restores persisted retry state after a cold start. Without this a new
    /// runtime immediately retries every peer, including one that just failed.
    fn seed(
        &mut self,
        entries: impl IntoIterator<Item = (NodeId, Option<i64>, bool)>,
        now_micros: i64,
        now: Instant,
    ) {
        for (node, due_at, failed) in entries {
            let next = match due_at {
                Some(due_at) if due_at > now_micros => {
                    now + Duration::from_micros((due_at - now_micros) as u64)
                }
                _ => now,
            };
            self.retries.insert(
                node,
                Retry {
                    failures: u32::from(failed),
                    reachability_streak: u32::from(failed),
                    next,
                },
            );
        }
    }

    /// The peer synchronized with this node inbound. Clear its failure streak so
    /// a pending local save can sync it at the next opportunity instead of
    /// inheriting a backoff that was earned while it was away.
    fn peer_seen(&mut self, node: NodeId, now: Instant, interval: Duration) {
        if self.inflight.contains(&node) {
            return;
        }
        self.retries.insert(
            node,
            Retry {
                failures: 0,
                reachability_streak: 0,
                next: now + interval,
            },
        );
        self.pending_recovery.remove(&node);
    }

    fn start_ready(&mut self, peers: BTreeSet<NodeId>, saved: bool, now: Instant) -> Vec<NodeId> {
        const MAX_ROUNDS: usize = 4;
        self.retries.retain(|node, _| peers.contains(node));
        self.pending_saves.retain(|node| peers.contains(node));
        self.pending_recovery.retain(|node| peers.contains(node));
        self.ready.retain(|node| peers.contains(node));
        if self.recovery_due.is_some_and(|due| due <= now) {
            self.pending_recovery.extend(&peers);
            self.last_recovery = Some(now);
            self.recovery_due = None;
        }
        if saved {
            self.pending_saves.extend(&peers);
        }

        // A new save can make a peer ready again, behind peers already waiting.
        for node in peers {
            if self.inflight.contains(&node)
                || self.ready.contains(&node)
                || self.retries.get(&node).is_some_and(|retry| {
                    retry.next > now
                        && !self.pending_recovery.contains(&node)
                        && (retry.failures != 0 || !self.pending_saves.contains(&node))
                })
            {
                continue;
            }
            self.ready.push_back(node);
        }
        let count = (MAX_ROUNDS - self.inflight.len()).min(self.ready.len());
        let starting: Vec<_> = self.ready.drain(..count).collect();
        for node in &starting {
            self.inflight.insert(*node);
            // A later save can schedule a follow-up to this fixed-high round.
            self.pending_saves.remove(node);
            self.pending_recovery.remove(node);
        }
        starting
    }

    fn complete(&mut self, node: NodeId, failures: u32, next: Instant, code: Option<&'static str>) {
        self.inflight.remove(&node);
        let reachability_streak = if code.is_some_and(is_reachability) {
            self.retries
                .get(&node)
                .map_or(1, |retry| retry.reachability_streak.saturating_add(1))
        } else {
            0
        };
        self.retries.insert(
            node,
            Retry {
                failures,
                reachability_streak,
                next,
            },
        );
    }

    /// Peers that stayed unreachable for several consecutive rounds. Only the
    /// latest attempt counts: a success or a real failure resets the streak, so
    /// this never accumulates over unrelated problems.
    fn unreachable(&self) -> usize {
        self.retries
            .values()
            .filter(|retry| retry.reachability_streak >= UNREACHABLE_AFTER_FAILURES)
            .count()
    }
}

/// Sync scheduler inputs. Grouped so the loop signature stays readable and so a
/// host can construct the scheduler without a positional argument list.
pub struct Scheduler {
    pub store: SharedStore<harmion_store_sqlite::SqliteStore>,
    pub transport: Arc<harmion_net_native::NativeTransport>,
    pub seconds: u64,
    pub gate: Arc<dyn SyncGate>,
    pub control: Arc<SyncControl>,
    pub state: Arc<Mutex<SchedulerState>>,
    pub recovery: tokio::sync::watch::Receiver<Option<harmion_net_native::recovery::Reason>>,
    pub stop: tokio::sync::watch::Receiver<bool>,
}

/// Runs until `stop` flips or the recovery channel closes.
impl Scheduler {
    pub async fn run(mut self) {
        let Scheduler {
            store,
            transport,
            seconds,
            gate,
            control,
            state,
            recovery,
            stop,
        } = &mut self;
        let store = store.clone();
        let transport = transport.clone();
        let seconds = *seconds;
        let gate = gate.clone();
        let control = control.clone();
        let state = state.clone();
        let base = Duration::from_secs(seconds);
        let interval_micros = (seconds as i64).saturating_mul(1_000_000);
        let seed_now = SystemHost.now_micros();
        // A cold start must not retry a peer that just failed. The runtime is
        // stopped between background wakes, so the in-memory schedule alone is
        // reset every thirty minutes.
        let seed = store
            .run(move |s| {
                s.transaction(|tx| {
                    let mut entries = Vec::new();
                    for peer in tx.peers()? {
                        let failure = tx.sync_failure(peer.node)?;
                        let observation = tx.sync_observation(peer.node)?;
                        let failed = failure
                            .as_ref()
                            .is_some_and(|failure| is_reachability(&failure.code));
                        let due = retry_due_micros(
                            failure.as_ref(),
                            observation.as_ref(),
                            interval_micros,
                            seed_now,
                        );
                        entries.push((peer.node, due, failed));
                    }
                    Ok(entries)
                })
            })
            .await;
        let mut schedule = SyncSchedule::default();
        match seed {
            Ok(entries) => schedule.seed(entries, seed_now, Instant::now()),
            Err(error) => {
                tracing::warn!(%error, "could not restore sync retry state; peers are due")
            }
        }
        let mut local_save = false;
        let mut failures = 0u32;
        let mut rounds = tokio::task::JoinSet::new();
        {
            let mut state = state.lock().expect("scheduler state");
            state.enabled = true;
            // Make restored retries visible before the first round completes.
            state.retrying = retrying_of(&schedule);
            state.unreachable = schedule.unreachable();
        }
        loop {
            if *stop.borrow() {
                rounds.abort_all();
                return;
            }
            // Host policy is checked before every round and on every wake.
            match gate.permit() {
                Ok(()) => {
                    let mut state = state.lock().expect("scheduler state");
                    if !state.permitted || state.blocked.is_some() {
                        state.permitted = true;
                        state.blocked = None;
                    }
                }
                Err(reason) => {
                    let blocked_now = {
                        let mut state = state.lock().expect("scheduler state");
                        let blocked_now =
                            state.permitted || state.blocked.as_ref() != Some(&reason);
                        state.permitted = false;
                        state.blocked = Some(reason);
                        blocked_now
                    };
                    if blocked_now {
                        // A policy change aborts in-flight rounds. Page transfers are
                        // transactional and the durable cursor resumes afterwards.
                        if !rounds.is_empty() {
                            tracing::info!("sync policy stopped; aborting in-flight rounds");
                            rounds.abort_all();
                        }
                        while rounds.join_next().await.is_some() {}
                        let mut state = state.lock().expect("scheduler state");
                        state.inflight.clear();
                        if let Some(trigger) = control.take().last() {
                            state.last_trigger = Some(trigger.as_str().to_owned());
                        }
                    }
                    tokio::select! {
                        _ = stop.changed() => {},
                        _ = tokio::time::sleep(base.min(Duration::from_secs(1))) => {},
                    }
                    continue;
                }
            }

            // A peer that contacted us inbound is not offline. Reset its retry
            // state before this iteration decides what is due.
            let seen = store.take_peers_seen();
            let seen_now = Instant::now();
            for node in seen {
                schedule.peer_seen(node, seen_now, base);
            }
            let peers = match store
                .run(|s| {
                    s.transaction(|tx| Ok(tx.peers()?.into_iter().map(|peer| peer.node).collect()))
                })
                .await
            {
                Ok(peers) => {
                    failures = 0;
                    peers
                }
                Err(error) => {
                    // A transient SQLite error must not take down the HTTP services.
                    failures = failures.saturating_add(1);
                    let delay =
                        Duration::from_secs(1u64 << failures.min(6)).min(Duration::from_secs(60));
                    tracing::warn!(%error, retry_seconds = delay.as_secs(), "peer list unavailable; retrying automatic sync");
                    tokio::time::sleep(delay).await;
                    continue;
                }
            };
            let triggers = control.take();
            let trigger = triggers.last().copied();
            if trigger.is_some_and(|trigger| trigger != SyncTrigger::Periodic) {
                schedule.request_recovery(Instant::now());
            }
            if triggers.contains(&SyncTrigger::LocalSave) {
                local_save = true;
            }
            let started =
                schedule.start_ready(peers, std::mem::take(&mut local_save), Instant::now());
            if !started.is_empty() {
                let now = SystemHost.now_micros();
                let mut state = state.lock().expect("scheduler state");
                state.last_trigger = trigger.map(|trigger| trigger.as_str().to_owned());
                state.last_round_at = Some(now);
                state.inflight = started
                    .iter()
                    .map(|node| harmion_protocol::hex(&node.0))
                    .collect();
                state.retrying = retrying_of(&schedule);
                state.unreachable = schedule.unreachable();
            }
            for node in started {
                let store = store.clone();
                let transport = transport.clone();
                rounds.spawn(async move {
                    let result = sync::sync_once_within(
                        &store,
                        transport.as_ref(),
                        node,
                        AUTO_SYNC_DEADLINE,
                    )
                    .await;
                    (node, result)
                });
            }
            tokio::select! {
                completed = rounds.join_next(), if !rounds.is_empty() => {
                    match completed {
                        Some(Ok((node, result))) => {
                            let previous = schedule
                                .retries
                                .get(&node)
                                .map_or(0, |retry| retry.failures);
                            let (failed, code) = match result {
                                Ok(report) => {
                                    if previous != 0 {
                                        tracing::info!(peer = %harmion_protocol::hex(&node.0), "peer reconnected");
                                    }
                                    let mut state = state.lock().expect("scheduler state");
                                    state.rounds_completed = state.rounds_completed.saturating_add(1);
                                    state.last_success_at = Some(SystemHost.now_micros());
                                    // Only the peer that failed clears its own error; a
                                    // healthy peer succeeding does not hide a real problem.
                                    let node_hex = harmion_protocol::hex(&node.0);
                                    if state.last_error_peer.as_deref().is_none()
                                        || state.last_error_peer.as_deref() == Some(node_hex.as_str())
                                    {
                                        state.last_error = None;
                                        state.last_error_peer = None;
                                    }
                                    let _ = report;
                                    (0, None)
                                }
                                Err(harmion_net_native::Error::Node(
                                    harmion_node::Error::PeerRetired | harmion_node::Error::MembershipConflict,
                                )) => (0, None),
                                Err(error) => {
                                    if previous == 0 {
                                        tracing::warn!(peer = %harmion_protocol::hex(&node.0), %error, "peer unavailable; retrying");
                                    }
                                    let code = failure_code(&error);
                                    let mut state = state.lock().expect("scheduler state");
                                    state.rounds_failed = state.rounds_failed.saturating_add(1);
                                    if !is_reachability(code) {
                                        let node_hex = harmion_protocol::hex(&node.0);
                                        state.last_error = Some(format!("{node_hex}: {code}"));
                                        state.last_error_peer = Some(node_hex);
                                    }
                                    (previous.saturating_add(1), Some(code))
                                }
                            };
                            let delay = base.saturating_mul(1u32 << failed.min(5)).min(Duration::from_secs(3600));
                            let jitter = u16::from_be_bytes(
                                SystemHost.random_bytes().map(|bytes| [bytes[0], bytes[1]]).unwrap_or([0, 0]),
                            ) as u64 % 1000;
                            tracing::debug!(peer = %harmion_protocol::hex(&node.0), failures = failed, delay_ms = delay.as_millis() + u128::from(jitter), "next sync scheduled");
                            schedule.complete(node, failed, Instant::now() + delay + Duration::from_millis(jitter), code);
                            {
                                let mut state = state.lock().expect("scheduler state");
                                state.inflight = schedule
                                    .inflight
                                    .iter()
                                    .map(|node| harmion_protocol::hex(&node.0))
                                    .collect();
                                state.retrying = retrying_of(&schedule);
                                state.unreachable = schedule.unreachable();
                            }
                        }
                        Some(Err(error)) => {
                            tracing::warn!(%error, "sync task ended unexpectedly");
                            let mut state = state.lock().expect("scheduler state");
                            state.rounds_failed = state.rounds_failed.saturating_add(1);
                            state.last_error = Some("sync task failed".into());
                            state.last_error_peer = None;
                            schedule.inflight.clear();
                        }
                        None => {}
                    }
                }
                _ = store.local_save_notified() => {
                    local_save = true;
                    control.request(SyncTrigger::LocalSave);
                },
                changed = recovery.changed() => {
                    if changed.is_err() {
                        tracing::warn!("recovery monitor stopped; periodic sync remains active");
                    } else {
                        let reason = *recovery.borrow_and_update();
                        tracing::debug!(?reason, "recovery hint; scheduling bounded sync retry");
                        schedule.request_recovery(Instant::now());
                    }
                },
                _ = control.wait() => {},
                _ = stop.changed() => {},
                _ = tokio::time::sleep(base.min(Duration::from_secs(1))) => {},
            }
        }
    }
}

/// Peers with at least one consecutive failure, and how many.
fn retrying_of(schedule: &SyncSchedule) -> BTreeMap<String, u32> {
    schedule
        .retries
        .iter()
        .filter(|(_, retry)| retry.failures > 0)
        .map(|(node, retry)| (harmion_protocol::hex(&node.0), retry.failures))
        .collect()
}

/// Failure classes that only mean the peer could not be reached in this round.
/// They are retried with backoff but never reported as errors: Harmion does not
/// assume every node stays online.
pub(crate) fn is_reachability(code: &str) -> bool {
    matches!(code, "timeout" | "transport_error" | "capacity")
}

/// Stable failure codes; never persist transport messages or payloads.
pub(crate) fn failure_code(error: &harmion_net_native::Error) -> &'static str {
    use harmion_net_native::Error as E;
    use harmion_node::Error as N;
    match error {
        E::Timeout => "timeout",
        E::Capacity => "capacity",
        E::Io(_) | E::Transport(_) => "transport_error",
        E::InvalidResponse => "invalid_response",
        E::RemoteRejected { .. } | E::Node(N::RecordRejected { .. }) => "record_rejected",
        E::Node(N::PeerRetired) => "peer_retired",
        E::Node(N::MembershipConflict) => "membership_conflict",
        E::Node(N::Unauthenticated) => "unauthenticated",
        E::Node(N::IdentityMismatch) => "identity_mismatch",
        E::Node(N::Storage(_) | N::CorruptLog) => "storage_error",
        _ => "sync_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_peer_becomes_unreachable_after_three_reachability_failures() {
        let node = NodeId([1; 32]);
        let now = Instant::now();
        let mut schedule = SyncSchedule::default();
        schedule.start_ready(BTreeSet::from([node]), false, now);

        schedule.complete(node, 1, now, Some("timeout"));
        assert_eq!(schedule.unreachable(), 0);
        schedule.complete(node, 2, now, Some("transport_error"));
        assert_eq!(schedule.unreachable(), 0);
        schedule.complete(node, 3, now, Some("capacity"));
        assert_eq!(schedule.unreachable(), 1);
        schedule.complete(node, 4, now, Some("timeout"));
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
    fn cold_start_restores_success_and_failure_windows() {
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
        let mut schedule = SyncSchedule::default();
        schedule.seed(
            [
                (
                    failed,
                    retry_due_micros(Some(&failure), None, interval, now_micros),
                    true,
                ),
                (
                    succeeded,
                    retry_due_micros(None, Some(&observation), interval, now_micros),
                    false,
                ),
            ],
            now_micros,
            now,
        );
        let peers = BTreeSet::from([failed, succeeded]);
        // The offline peer waits out its one-hour cooldown; the online peer waits
        // out the configured interval. Neither is attempted on a cold start.
        assert!(schedule.start_ready(peers.clone(), false, now).is_empty());
        assert!(
            schedule
                .start_ready(peers.clone(), false, now + Duration::from_secs(24 * 60))
                .is_empty()
        );
        assert_eq!(
            schedule.start_ready(peers, false, now + Duration::from_secs(25 * 60)),
            [succeeded]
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
}
