use super::failures::{is_reachability, is_unreachable, retry_delay};
use harmion_domain::NodeId;
use harmion_node::{Error, membership::PeerKey, storage::Transaction};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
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
pub(super) const MAX_BACKOFF_MICROS: i64 = 60 * 60 * 1_000_000;

/// WorkManager's periodic work may run up to its flex window before the exact
/// due time. Treating that small early window as due keeps a 30-minute setting
/// from silently becoming 60 minutes.
const AUTO_DUE_GRACE_MICROS: i64 = 5 * 60 * 1_000_000;

/// Maximum concurrent outgoing rounds, matching the scheduler's slot count.
pub(crate) const MAX_ROUNDS: usize = 4;

/// Interval used for automatic periodic rounds to one peer. Signed-HTTPS
/// (Worker) peers have their own cadence; every other transport follows
/// `sync_seconds`. A zero `sync_seconds` disables automatic sync entirely, and
/// a zero Signed-HTTPS interval disables only that transport's periodic rounds.
pub(crate) fn auto_interval(
    key: &PeerKey,
    sync_seconds: u64,
    signed_https_sync_seconds: u64,
) -> Option<Duration> {
    if sync_seconds == 0 {
        return None;
    }
    let seconds = if matches!(key, PeerKey::SignedHttps(_)) {
        signed_https_sync_seconds
    } else {
        sync_seconds
    };
    (seconds != 0).then(|| Duration::from_secs(seconds))
}

/// Interval used when a host-triggered gated sweep (`sync_gated`) evaluates
/// whether a peer is due. Legacy transports keep the historical `sync_seconds
/// == 0` behavior (always due); Signed-HTTPS peers follow [`auto_interval`] so
/// they stay disabled when automatic sync is off.
pub(crate) fn due_interval(
    key: &PeerKey,
    sync_seconds: u64,
    signed_https_sync_seconds: u64,
) -> Option<Duration> {
    if matches!(key, PeerKey::SignedHttps(_)) {
        auto_interval(key, sync_seconds, signed_https_sync_seconds)
    } else {
        Some(Duration::from_secs(sync_seconds))
    }
}

/// A capacity (429) failure is a temporary rate-limit answer, not an offline
/// peer. After bounded in-round retries are exhausted, retry sooner than the
/// full reachability backoff.
const CAPACITY_COOLDOWN_MICROS: i64 = 60 * 1_000_000;

fn failure_cooldown(code: &str, interval_micros: i64) -> i64 {
    let reachability = interval_micros.saturating_mul(2).min(MAX_BACKOFF_MICROS);
    if code == "capacity" {
        reachability.min(CAPACITY_COOLDOWN_MICROS)
    } else {
        reachability
    }
}

/// The latest attempt's failure code, retained so status can tell ordinary
/// reachability failures from failures that need attention.
pub(super) struct Retry {
    pub(super) failures: u32,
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
    let due = if let Some(failure) = failure.filter(|failure| is_reachability(&failure.code)) {
        failure
            .attempted_at
            .saturating_add(failure_cooldown(&failure.code, interval_micros))
    } else {
        observation?.succeeded_at.saturating_add(interval_micros)
    };
    // A clock that moved backwards can leave a timestamp in the future. Never
    // skip a peer for longer than the backoff cap, and never build an `Instant`
    // far enough ahead to overflow.
    Some(due.min(now_micros.saturating_add(MAX_BACKOFF_MICROS)))
}

/// Earliest time a peer restored from persistence is worth attempting, in Unix
/// microseconds, or `None` when it is due at once.
///
/// A cold start has no in-memory schedule, so a restart may have left unsynced
/// local changes with nothing to pace them. Only a persisted reachability
/// failure earns a restored backoff: a peer that just failed must not be retried
/// on every restart. A peer whose last round completed, or failed for a reason
/// that is not reachability, is due immediately so the startup round can carry
/// those local changes. Unlike [`retry_due_micros`], a successful observation
/// never delays the first attempt.
pub(crate) fn restore_due_micros(
    failure: Option<&harmion_node::sync_status::Failure>,
    interval_micros: i64,
    now_micros: i64,
) -> Option<i64> {
    let failure = failure.filter(|failure| is_reachability(&failure.code))?;
    let cooldown = failure_cooldown(&failure.code, interval_micros);
    // A clock that moved backwards can leave a timestamp in the future. Never
    // skip a peer for longer than the backoff cap, and never build an `Instant`
    // far enough ahead to overflow.
    Some(
        failure
            .attempted_at
            .saturating_add(cooldown)
            .min(now_micros.saturating_add(MAX_BACKOFF_MICROS)),
    )
}

/// Whether an automatic round may attempt this peer now.
pub(crate) fn peer_is_due(
    tx: &mut dyn Transaction,
    node: NodeId,
    now: i64,
    interval_micros: i64,
) -> Result<bool, Error> {
    let failure = tx.sync_failure(node)?;
    let observation = tx.sync_observation(node)?;
    Ok(
        retry_due_micros(failure.as_ref(), observation.as_ref(), interval_micros, now)
            .is_none_or(|due| due <= now.saturating_add(AUTO_DUE_GRACE_MICROS)),
    )
}

#[derive(Default)]
pub(super) struct SyncSchedule {
    pub(super) retries: BTreeMap<NodeId, Retry>,
    pub(super) inflight: BTreeSet<NodeId>,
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
    pub(super) fn request_recovery(&mut self, now: Instant) {
        let due = self
            .last_recovery
            .map_or(now + Duration::from_secs(2), |last| {
                (last + Duration::from_secs(30)).max(now + Duration::from_secs(2))
            });
        self.recovery_due.get_or_insert(due);
    }

    /// Restores persisted retry state after a cold start. Without this a new
    /// runtime immediately retries a peer that just failed.
    ///
    /// A `due_at` in the future is a restored backoff and is honoured. `None`,
    /// or a time already past, means the peer is due at once: a cold start must
    /// be able to carry unsynced local changes even when the last round
    /// completed recently. See [`restore_due_micros`] for which peers get a
    /// backoff.
    pub(super) fn seed(
        &mut self,
        entries: impl IntoIterator<Item = (NodeId, Option<i64>, bool, bool)>,
        now_micros: i64,
        now: Instant,
    ) {
        for (node, due_at, failed, unreachable) in entries {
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
                    reachability_streak: u32::from(unreachable),
                    next,
                },
            );
        }
    }

    /// The peer synchronized with this node inbound. Clear its failure streak so
    /// a pending local save can sync it at the next opportunity instead of
    /// inheriting a backoff that was earned while it was away.
    pub(super) fn peer_seen(&mut self, node: NodeId, now: Instant, interval: Duration) {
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

    pub(super) fn start_ready(
        &mut self,
        peers: BTreeSet<NodeId>,
        saved: bool,
        now: Instant,
    ) -> Vec<NodeId> {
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
        let count = MAX_ROUNDS
            .saturating_sub(self.inflight.len())
            .min(self.ready.len());
        let starting: Vec<_> = self.ready.drain(..count).collect();
        for node in &starting {
            self.inflight.insert(*node);
            // A later save can schedule a follow-up to this fixed-high round.
            self.pending_saves.remove(node);
            self.pending_recovery.remove(node);
        }
        starting
    }

    pub(super) fn complete(
        &mut self,
        node: NodeId,
        failures: u32,
        next: Instant,
        code: Option<&'static str>,
    ) {
        self.inflight.remove(&node);
        let previous_streak = self
            .retries
            .get(&node)
            .map_or(0, |retry| retry.reachability_streak);
        let reachability_streak = next_reachability_streak(previous_streak, code);
        self.retries.insert(
            node,
            Retry {
                failures,
                reachability_streak,
                next,
            },
        );
    }

    /// Applies the outcome of a caller-driven manual round to the in-memory
    /// schedule. Manual rounds do not touch `inflight`: a scheduler round for
    /// the same peer, if any, still reports through [`Self::complete`].
    ///
    /// A success clears the failure streak and places the next automatic
    /// attempt one interval out, so a peer repaired by manual sync is no
    /// longer excluded by an old backoff. A failure advances the same backoff
    /// the scheduler would have applied. Pending recovery and pending saves
    /// for a peer just synchronized are dropped so it is not repeated right
    /// away for no new data.
    pub(super) fn manual_complete(
        &mut self,
        node: NodeId,
        code: Option<&'static str>,
        now: Instant,
        base: Duration,
    ) {
        let previous = self
            .retries
            .get(&node)
            .map(|retry| (retry.failures, retry.reachability_streak));
        let failures = match code {
            None => 0,
            Some(_) => previous.map_or(1, |(failures, _)| failures.saturating_add(1)),
        };
        let previous_streak = previous.map_or(0, |(_, streak)| streak);
        let reachability_streak = next_reachability_streak(previous_streak, code);
        let next = now + retry_delay(base, failures, code);
        self.retries.insert(
            node,
            Retry {
                failures,
                reachability_streak,
                next,
            },
        );
        self.ready.retain(|ready| *ready != node);
        if failures == 0 {
            self.pending_recovery.remove(&node);
            self.pending_saves.remove(&node);
        }
    }

    /// Release every round the scheduler believes is running. The caller has
    /// aborted the tasks, so no [`Self::complete`] will arrive for them; a node
    /// left in `inflight` would be excluded from every later round for the life
    /// of the runtime (SR-1).
    pub(super) fn abort_all(&mut self) {
        self.inflight.clear();
        self.ready.clear();
    }

    /// Peers that stayed unreachable for several consecutive rounds. Only the
    /// latest attempt counts: a success or a real failure resets the streak, so
    /// this never accumulates over unrelated problems.
    pub(super) fn unreachable(&self) -> usize {
        self.retries
            .values()
            .filter(|retry| retry.reachability_streak >= UNREACHABLE_AFTER_FAILURES)
            .count()
    }
}

/// Advances the unreachable streak only for genuine unreachability. A capacity
/// rate limit leaves the streak untouched; a success or a real failure resets it.
fn next_reachability_streak(previous: u32, code: Option<&str>) -> u32 {
    match code {
        Some(code) if is_unreachable(code) => previous.saturating_add(1),
        Some("capacity") => previous,
        _ => 0,
    }
}
