use super::{
    failures::{failure_code, is_reachability, is_unreachable, retry_delay, retrying_of},
    policy::{ManualOutcome, SyncControl, SyncGate, SyncTrigger},
    schedule::{AUTO_SYNC_DEADLINE, SyncSchedule, auto_interval, restore_due_micros},
    state::SchedulerState,
};
use futures_util::FutureExt;
use harmion_domain::NodeId;
use harmion_net_native::{SharedStore, SystemHost, sync};
use harmion_node::{application::Host, storage::Store};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

fn peer_base(
    peer_intervals: &BTreeMap<NodeId, Option<Duration>>,
    node: NodeId,
    fallback: Duration,
) -> Duration {
    peer_intervals
        .get(&node)
        .copied()
        .flatten()
        .unwrap_or(fallback)
}

/// Sync scheduler inputs. Grouped so the loop signature stays readable and so a
/// host can construct the scheduler without a positional argument list.
pub struct Scheduler {
    pub store: SharedStore<harmion_store_sqlite::SqliteStore>,
    pub transport: Arc<harmion_net_native::NativeTransport>,
    pub seconds: u64,
    pub signed_https_seconds: u64,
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
            signed_https_seconds,
            gate,
            control,
            state,
            recovery,
            stop,
        } = &mut self;
        let store = store.clone();
        let transport = transport.clone();
        let seconds = *seconds;
        let signed_https_seconds = *signed_https_seconds;
        let gate = gate.clone();
        let control = control.clone();
        let state = state.clone();
        let base = Duration::from_secs(seconds);
        let fallback_interval_micros = (seconds as i64).saturating_mul(1_000_000);
        let seed_now = SystemHost.now_micros();
        // A cold start must not retry a peer that just failed. The runtime is
        // stopped between background wakes, so the in-memory schedule alone is
        // reset every thirty minutes. Only a persisted reachability failure
        // restores a backoff; a peer whose last round completed (or failed for a
        // reason other than reachability) is due at once, because the restart
        // may have left unsynced local changes with no schedule to pace them.
        let seed = store
            .run(move |s| {
                s.transaction(|tx| {
                    let mut entries = Vec::new();
                    let mut intervals: BTreeMap<_, Option<Duration>> = BTreeMap::new();
                    for peer in tx.peers()? {
                        let interval = auto_interval(&peer.key, seconds, signed_https_seconds);
                        intervals.insert(peer.node, interval);
                        let interval_micros = interval
                            .map(|interval| (interval.as_secs() as i64).saturating_mul(1_000_000))
                            .unwrap_or(fallback_interval_micros);
                        let failure = tx.sync_failure(peer.node)?;
                        let failed = failure
                            .as_ref()
                            .is_some_and(|failure| is_reachability(&failure.code));
                        let unreachable = failure
                            .as_ref()
                            .is_some_and(|failure| is_unreachable(&failure.code));
                        let due = restore_due_micros(failure.as_ref(), interval_micros, seed_now);
                        entries.push((peer.node, due, failed, unreachable));
                    }
                    Ok((entries, intervals))
                })
            })
            .await;
        let mut peer_intervals: BTreeMap<NodeId, Option<Duration>> = BTreeMap::new();
        let mut schedule = SyncSchedule::default();
        match seed {
            Ok((entries, intervals)) => {
                peer_intervals = intervals;
                schedule.seed(entries, seed_now, Instant::now());
            }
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
            // A manual round runs outside the scheduler. Apply its per-peer
            // outcome here so an old backoff does not keep a repaired peer
            // excluded, and status reflects the latest manual attempt.
            let manual = control.take_manual();
            if !manual.is_empty() {
                let now = Instant::now();
                let now_micros = SystemHost.now_micros();
                let mut state = state.lock().expect("scheduler state");
                for (node, outcome) in manual {
                    let node_hex = harmion_protocol::hex(&node.0);
                    let cadence = peer_base(&peer_intervals, node, base);
                    match outcome {
                        ManualOutcome::Success => {
                            schedule.manual_complete(node, None, now, cadence);
                            state.last_success_at = Some(now_micros);
                            // Only the peer that failed clears its own error; a
                            // healthy peer succeeding does not hide a real problem.
                            if state.last_error_peer.as_deref().is_none()
                                || state.last_error_peer.as_deref() == Some(node_hex.as_str())
                            {
                                state.last_error = None;
                                state.last_error_peer = None;
                            }
                        }
                        ManualOutcome::Cleared => {
                            schedule.manual_complete(node, None, now, cadence);
                        }
                        ManualOutcome::Failure(code) => {
                            schedule.manual_complete(node, Some(code), now, cadence);
                            if !is_reachability(code) {
                                state.last_error = Some(format!("{node_hex}: {code}"));
                                state.last_error_peer = Some(node_hex);
                            }
                        }
                    }
                }
                state.retrying = retrying_of(&schedule);
                state.unreachable = schedule.unreachable();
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
                        // The aborted tasks never report through `complete`, so
                        // release the schedule's own in-flight set too. Otherwise
                        // the peer stays excluded from every later round until the
                        // process restarts (SR-1).
                        schedule.abort_all();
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
                schedule.peer_seen(node, seen_now, peer_base(&peer_intervals, node, base));
            }
            let peers = match store.run(|s| s.transaction(|tx| tx.peers())).await {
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
            let mut intervals: BTreeMap<NodeId, Option<Duration>> = BTreeMap::new();
            let scheduled: BTreeSet<NodeId> = peers
                .iter()
                .filter_map(|peer| {
                    let interval = auto_interval(&peer.key, seconds, signed_https_seconds);
                    intervals.insert(peer.node, interval);
                    interval.map(|_| peer.node)
                })
                .collect();
            peer_intervals = intervals;
            let triggers = control.take();
            let trigger = triggers.last().copied();
            // A manual round is already run in full by the caller; queuing a
            // recovery wave after it would repeat the same peer round two
            // seconds later for no new data.
            if trigger.is_some_and(|trigger| {
                !matches!(trigger, SyncTrigger::Periodic | SyncTrigger::Manual)
            }) {
                schedule.request_recovery(Instant::now());
            }
            if triggers.contains(&SyncTrigger::LocalSave) {
                local_save = true;
            }
            let started =
                schedule.start_ready(scheduled, std::mem::take(&mut local_save), Instant::now());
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
                    // A panic inside one round becomes an ordinary error that still
                    // carries the node, so it releases only its own in-flight slot
                    // instead of forcing every peer's slot to be cleared (SR-3).
                    let result = std::panic::AssertUnwindSafe(sync::sync_once_within(
                        &store,
                        transport.as_ref(),
                        node,
                        AUTO_SYNC_DEADLINE,
                    ))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| {
                        Err(harmion_net_native::Error::Transport(
                            "sync task panicked".into(),
                        ))
                    });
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
                            let cadence = peer_base(&peer_intervals, node, base);
                            let delay = retry_delay(cadence, failed, code);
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
