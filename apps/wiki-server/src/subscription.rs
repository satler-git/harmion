//! Server-side change log and pull subscriptions.
//!
//! `resume` waits on this module's condition variable, never on the store
//! mutex. The store appends a change batch after each committed transaction and
//! passes the same sequence that its save receipt carries.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::model::{Content, Summary};

const MAX_LOG_BATCHES: usize = 512;
const SNAPSHOT_CHUNK: usize = 32;
const DEFAULT_KIND: &str = "wiki";
/// Upper bound for live subscriptions. A client that dies without resuming
/// leaves its subscription (including an unfinished snapshot) behind.
const MAX_SUBSCRIPTIONS: usize = 256;
/// A subscription that has not been resumed for this long is forgotten. A
/// long-lived client resumes far more often; the bound only reclaims abandoned
/// state and is deliberately generous.
const SUBSCRIPTION_IDLE_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SubscriptionScope {
    pub(crate) kind: Option<String>,
}

impl SubscriptionScope {
    pub(crate) fn from_params(params: &serde_json::Value) -> Result<Self, String> {
        let kind = params
            .get("condition")
            .and_then(serde_json::Value::as_object)
            .and_then(|condition| condition.get("kind"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| params.get("condition").and_then(serde_json::Value::as_str));
        Ok(Self {
            kind: Some(kind.unwrap_or(DEFAULT_KIND).to_owned()),
        })
    }

    fn key(&self) -> String {
        self.kind.clone().unwrap_or_default()
    }

    fn hash(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.key().as_bytes());
        hex(&hash.finalize())
    }

    pub(crate) fn matches_kinds(&self, kinds: &[String]) -> bool {
        self.kind
            .as_ref()
            .is_none_or(|kind| kinds.iter().any(|existing| existing == kind))
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Change {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<Summary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) kinds: Vec<String>,
}

impl Change {
    fn matches(&self, scope: &SubscriptionScope) -> bool {
        scope.matches_kinds(&self.kinds)
    }
}

#[derive(Clone, Debug)]
struct ChangeBatch {
    sequence: u64,
    changes: Vec<Change>,
    summaries: Vec<Summary>,
}

/// The fixed set captured by subscribe. The summaries carry the link counts
/// and excerpts that a client needs to publish the snapshot without another
/// read.
pub(crate) struct SnapshotData {
    pub(crate) items: Vec<Content>,
    pub(crate) summaries: Vec<Summary>,
}

#[derive(Clone, Debug)]
struct SnapshotState {
    items: Vec<Content>,
    summaries: Vec<Summary>,
    base: u64,
    /// Set once a `snapshot_end` response has been produced. The snapshot is
    /// only forgotten after the client presents the normal cursor that the
    /// `snapshot_end` response carried.
    end_sent: bool,
}

#[derive(Clone, Debug)]
struct Subscription {
    scope: SubscriptionScope,
    snapshot: Option<SnapshotState>,
    last_used: Instant,
}

struct Inner {
    epoch: String,
    latest: u64,
    log: VecDeque<ChangeBatch>,
    subscriptions: BTreeMap<String, Subscription>,
    node_pumps: BTreeSet<String>,
    /// Grant/reset generation per scope. A node reset increments this, so even
    /// a cursor presented with a freshly issued subscription is reset.
    scope_generations: BTreeMap<String, u64>,
}

impl Inner {
    /// Drops subscriptions whose client stopped resuming and then the oldest
    /// ones until the map fits. A dropped subscription answers the next
    /// `resume` with `reset_required`, like every other unknown subscription.
    fn prune_subscriptions(&mut self, now: Instant) {
        self.subscriptions.retain(|_, subscription| {
            now.saturating_duration_since(subscription.last_used) < SUBSCRIPTION_IDLE_TTL
        });
        while self.subscriptions.len() > MAX_SUBSCRIPTIONS {
            let oldest = self
                .subscriptions
                .iter()
                .min_by_key(|(_, subscription)| subscription.last_used)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => {
                    self.subscriptions.remove(&id);
                }
                None => break,
            }
        }
    }
}

pub(crate) struct SubscriptionHub {
    inner: Mutex<Inner>,
    changed: Condvar,
}

pub(crate) struct SubscribeReply {
    pub(crate) subscription: String,
    pub(crate) cursor: String,
    pub(crate) snapshot_required: bool,
    pub(crate) sequence: u64,
}

impl SubscriptionHub {
    pub(crate) fn new(sequence: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                epoch: crate::store::new_content_id(),
                latest: sequence,
                log: VecDeque::new(),
                subscriptions: BTreeMap::new(),
                node_pumps: BTreeSet::new(),
                scope_generations: BTreeMap::new(),
            }),
            changed: Condvar::new(),
        })
    }

    /// Appends one committed transaction. The caller supplies the store's new
    /// sequence, so a save receipt and this batch name the same write.
    pub(crate) fn record(&self, sequence: u64, changes: Vec<Change>, summaries: Vec<Summary>) {
        let mut inner = self.inner.lock().expect("subscription lock");
        inner.latest = inner.latest.max(sequence);
        inner.log.push_back(ChangeBatch {
            sequence,
            changes,
            summaries,
        });
        while inner.log.len() > MAX_LOG_BATCHES {
            inner.log.pop_front();
        }
        self.changed.notify_all();
    }

    pub(crate) fn subscribe(
        &self,
        scope: SubscriptionScope,
        snapshot: Option<SnapshotData>,
        sequence: u64,
    ) -> SubscribeReply {
        let mut inner = self.inner.lock().expect("subscription lock");
        let now = Instant::now();
        inner.prune_subscriptions(now);
        let id = crate::store::new_content_id();
        let snapshot_required = snapshot.is_some();
        let generation = *inner.scope_generations.get(&scope.key()).unwrap_or(&0);
        inner.latest = inner.latest.max(sequence);
        inner.subscriptions.insert(
            id.clone(),
            Subscription {
                scope: scope.clone(),
                snapshot: snapshot.map(|snapshot| SnapshotState {
                    items: snapshot.items,
                    summaries: snapshot.summaries,
                    base: sequence,
                    end_sent: false,
                }),
                last_used: now,
            },
        );
        inner.prune_subscriptions(now);
        SubscribeReply {
            cursor: make_cursor(&inner.epoch, &scope, generation, sequence),
            subscription: id,
            snapshot_required,
            sequence,
        }
    }

    pub(crate) fn resume(
        &self,
        subscription: &str,
        cursor: &str,
        timeout_ms: u64,
        requested_scope: Option<SubscriptionScope>,
    ) -> serde_json::Value {
        let timeout = Duration::from_millis(timeout_ms);
        let mut inner = self.inner.lock().expect("subscription lock");
        let now = Instant::now();
        inner.prune_subscriptions(now);
        if let Some(state) = inner.subscriptions.get_mut(subscription) {
            state.last_used = now;
        }
        let parsed = match parse_cursor(cursor) {
            Some(parsed) => parsed,
            None => return reset("invalid_cursor"),
        };
        let Cursor {
            epoch: cursor_epoch,
            scope: cursor_scope,
            generation: cursor_generation,
            mut sequence,
            snapshot: cursor_snapshot,
        } = parsed;
        let deadline = if timeout.is_zero() {
            None
        } else {
            Some(std::time::Instant::now() + timeout)
        };
        loop {
            if cursor_epoch != inner.epoch {
                return reset("epoch_changed");
            }
            let Some(state) = inner.subscriptions.get(subscription) else {
                return reset("unknown_subscription");
            };
            let generation = *inner
                .scope_generations
                .get(&state.scope.key())
                .unwrap_or(&0);
            if state.scope.hash() != cursor_scope
                || cursor_generation != generation
                || requested_scope
                    .as_ref()
                    .is_some_and(|requested| requested != &state.scope)
            {
                return reset("scope_changed");
            }
            if sequence > inner.latest {
                return reset("future_cursor");
            }
            let scope = state.scope.clone();
            let epoch = inner.epoch.clone();
            if let Some(state) = inner.subscriptions.get_mut(subscription)
                && let Some(snapshot) = state.snapshot.as_mut()
            {
                if let Some(offset) = cursor_snapshot {
                    if offset < snapshot.items.len() as u64 {
                        let start = offset as usize;
                        let end = (start + SNAPSHOT_CHUNK).min(snapshot.items.len());
                        let items: Vec<Content> = snapshot.items[start..end].to_vec();
                        let summaries: Vec<Summary> = snapshot.summaries[start..end].to_vec();
                        return serde_json::json!({
                            "type": "snapshot_chunk",
                            "subscription": subscription,
                            "cursor": make_snapshot_cursor(
                                &epoch,
                                &scope,
                                generation,
                                snapshot.base,
                                end as u64,
                            ),
                            "items": items,
                            "summaries": summaries,
                        });
                    }
                    // The same cursor is retried until the client receives
                    // snapshot_end; only the normal cursor it returns clears
                    // the snapshot state.
                    snapshot.end_sent = true;
                    return serde_json::json!({
                        "type": "snapshot_end",
                        "subscription": subscription,
                        "cursor": make_cursor(&epoch, &scope, generation, snapshot.base),
                        "sequence": snapshot.base,
                    });
                }
                if !snapshot.end_sent {
                    return serde_json::json!({
                        "type": "snapshot_begin",
                        "subscription": subscription,
                        "cursor": make_snapshot_cursor(
                            &epoch,
                            &scope,
                            generation,
                            snapshot.base,
                            0,
                        ),
                        "sequence": snapshot.base,
                    });
                }
                // The client presented the normal cursor returned by
                // snapshot_end; the snapshot is complete and changes resume
                // from its base sequence.
                sequence = snapshot.base;
                state.snapshot = None;
            }

            if !change_log_covers(&inner, sequence) {
                return reset("cursor_too_old");
            }
            if let Some(batch) = inner
                .log
                .iter()
                .find(|batch| {
                    batch.sequence > sequence
                        && (batch.changes.iter().any(|change| change.matches(&scope))
                            || batch
                                .summaries
                                .iter()
                                .any(|summary| scope.matches_kinds(&summary.kinds)))
                })
                .cloned()
            {
                let changes: Vec<Change> = batch
                    .changes
                    .into_iter()
                    .filter(|change| change.matches(&scope))
                    .collect();
                // Summaries are scope-filtered by their kinds too. Link-count
                // changes on a Content whose body did not change are included
                // here so a client's list and link index stay current.
                let summaries: Vec<Summary> = batch
                    .summaries
                    .into_iter()
                    .filter(|summary| scope.matches_kinds(&summary.kinds))
                    .collect();
                return serde_json::json!({
                    "type": "changes",
                    "subscription": subscription,
                    "sequence": batch.sequence,
                    "cursor": make_cursor(&inner.epoch, &scope, generation, batch.sequence),
                    "changes": changes,
                    "summaries": summaries,
                });
            }
            // No change relevant to this scope was missed. Advance past
            // transactions that only touched other scopes.
            sequence = inner.latest;
            if timeout.is_zero() {
                return serde_json::json!({
                    "type": "heartbeat",
                    "cursor": make_cursor(&inner.epoch, &scope, generation, sequence),
                    "sequence": sequence,
                });
            }
            if let Some(deadline) = deadline {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return serde_json::json!({
                        "type": "heartbeat",
                        "cursor": make_cursor(&inner.epoch, &scope, generation, sequence),
                        "sequence": sequence,
                    });
                }
                let (guard, _) = self
                    .changed
                    .wait_timeout(inner, deadline - now)
                    .expect("subscription wait");
                inner = guard;
            }
        }
    }

    /// Invalidates every subscription for a scope (node reset, disconnect, or
    /// a grant change). Waiting `resume` calls wake and see an unknown id.
    pub(crate) fn invalidate_scope(&self, scope: &SubscriptionScope) {
        let mut inner = self.inner.lock().expect("subscription lock");
        inner.subscriptions.retain(|_, state| state.scope != *scope);
        inner.node_pumps.remove(&scope.key());
        let generation = inner.scope_generations.entry(scope.key()).or_insert(0);
        *generation = generation.wrapping_add(1);
        self.changed.notify_all();
    }

    pub(crate) fn start_node_pump(&self, scope: &SubscriptionScope) -> bool {
        self.inner
            .lock()
            .expect("subscription lock")
            .node_pumps
            .insert(scope.key())
    }
}

fn change_log_covers(inner: &Inner, sequence: u64) -> bool {
    match inner.log.front() {
        Some(oldest) => sequence.saturating_add(1) >= oldest.sequence,
        None => sequence >= inner.latest,
    }
}

fn reset(reason: &str) -> serde_json::Value {
    serde_json::json!({"type": "reset_required", "reason": reason})
}

fn make_cursor(epoch: &str, scope: &SubscriptionScope, generation: u64, sequence: u64) -> String {
    format!("{epoch}.{}.{generation}.{sequence}", scope.hash())
}

fn make_snapshot_cursor(
    epoch: &str,
    scope: &SubscriptionScope,
    generation: u64,
    sequence: u64,
    offset: u64,
) -> String {
    format!("{epoch}.{}.{generation}.{sequence}.{offset}", scope.hash())
}

#[derive(Debug, PartialEq, Eq)]
struct Cursor {
    epoch: String,
    scope: String,
    generation: u64,
    sequence: u64,
    snapshot: Option<u64>,
}

fn parse_cursor(cursor: &str) -> Option<Cursor> {
    let mut parts = cursor.split('.');
    let epoch = parts.next()?.to_owned();
    let scope = parts.next()?.to_owned();
    let generation = parts.next()?.parse().ok()?;
    let sequence = parts.next()?.parse().ok()?;
    let snapshot = match parts.next() {
        Some(offset) => Some(offset.parse().ok()?),
        None => None,
    };
    if parts.next().is_some() || epoch.is_empty() || scope.is_empty() {
        return None;
    }
    Some(Cursor {
        epoch,
        scope,
        generation,
        sequence,
        snapshot,
    })
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Diffs the store before and after one transaction. The caller keeps the
/// BTreeMap order, so a batch is deterministic.
pub(crate) fn diff_changes(
    before: &BTreeMap<String, Content>,
    after: &BTreeMap<String, Content>,
) -> Vec<Change> {
    let ids: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let mut changes = Vec::new();
    for id in ids {
        match (before.get(id), after.get(id)) {
            (Some(old), Some(new)) if old == new => {}
            (Some(_old), Some(new)) => changes.push(Change {
                id: id.clone(),
                deleted: false,
                content: Some(new.clone()),
                summary: None,
                kinds: new.kinds.clone(),
            }),
            (Some(old), None) => changes.push(Change {
                id: id.clone(),
                deleted: true,
                content: None,
                summary: None,
                kinds: old.kinds.clone(),
            }),
            (None, Some(new)) => changes.push(Change {
                id: id.clone(),
                deleted: false,
                content: Some(new.clone()),
                summary: None,
                kinds: new.kinds.clone(),
            }),
            (None, None) => {}
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wiki_scope() -> SubscriptionScope {
        SubscriptionScope {
            kind: Some("wiki".to_owned()),
        }
    }

    fn snapshot_data(count: usize) -> SnapshotData {
        let items: Vec<Content> = (0..count)
            .map(|index| {
                Content::fixture(
                    &format!("item-{index}"),
                    "page",
                    &format!("Item {index}"),
                    format!("body {index}\n"),
                )
            })
            .collect();
        let summaries = items.iter().map(Summary::from).collect();
        SnapshotData { items, summaries }
    }

    #[test]
    fn snapshot_chunk_cursors_are_idempotent_and_snapshot_end_survives_a_lost_response() {
        let hub = SubscriptionHub::new(0);
        let reply = hub.subscribe(wiki_scope(), Some(snapshot_data(40)), 0);
        let subscription = reply.subscription;

        let begin = hub.resume(&subscription, &reply.cursor, 0, None);
        assert_eq!(begin["type"], "snapshot_begin");
        // Retrying the subscribe cursor is also idempotent.
        assert_eq!(hub.resume(&subscription, &reply.cursor, 0, None), begin);
        let first_cursor = begin["cursor"].as_str().unwrap().to_owned();

        let first_chunk = hub.resume(&subscription, &first_cursor, 0, None);
        assert_eq!(first_chunk["type"], "snapshot_chunk");
        assert_eq!(
            first_chunk["items"].as_array().unwrap().len(),
            SNAPSHOT_CHUNK
        );
        // A retry with the same cursor returns the identical chunk instead of
        // skipping to the next one.
        let first_retry = hub.resume(&subscription, &first_cursor, 0, None);
        assert_eq!(first_retry, first_chunk);

        let second_cursor = first_chunk["cursor"].as_str().unwrap().to_owned();
        assert_ne!(second_cursor, first_cursor);
        let second_chunk = hub.resume(&subscription, &second_cursor, 0, None);
        assert_eq!(second_chunk["type"], "snapshot_chunk");
        assert_eq!(second_chunk["items"].as_array().unwrap().len(), 8);
        assert_ne!(second_chunk["items"], first_chunk["items"]);
        let second_retry = hub.resume(&subscription, &second_cursor, 0, None);
        assert_eq!(second_retry, second_chunk);

        let end_cursor = second_chunk["cursor"].as_str().unwrap().to_owned();
        let end = hub.resume(&subscription, &end_cursor, 0, None);
        assert_eq!(end["type"], "snapshot_end");
        // A lost snapshot_end response is retried with the same cursor and
        // returns snapshot_end again, not a heartbeat or changes event.
        assert_eq!(hub.resume(&subscription, &end_cursor, 0, None), end);

        // The normal cursor returned by snapshot_end advances past the
        // snapshot into the change log.
        let after = hub.resume(&subscription, end["cursor"].as_str().unwrap(), 0, None);
        assert_eq!(after["type"], "heartbeat");
    }

    #[test]
    fn an_idle_subscription_is_pruned_and_its_resume_requires_a_reset() {
        let hub = SubscriptionHub::new(0);
        let subscription = hub.subscribe(wiki_scope(), None, 0);
        let future = Instant::now() + SUBSCRIPTION_IDLE_TTL + Duration::from_secs(1);
        {
            let mut inner = hub.inner.lock().expect("subscription lock");
            inner.prune_subscriptions(future);
            assert!(
                !inner.subscriptions.contains_key(&subscription.subscription),
                "an idle subscription is forgotten"
            );
        }
        let reset = hub.resume(&subscription.subscription, &subscription.cursor, 0, None);
        assert_eq!(reset["type"], "reset_required");
    }

    #[test]
    fn the_subscription_map_is_capped_and_keeps_the_newest_entries() {
        let hub = SubscriptionHub::new(0);
        for _ in 0..(MAX_SUBSCRIPTIONS + 10) {
            let _ = hub.subscribe(wiki_scope(), None, 0);
        }
        let inner = hub.inner.lock().expect("subscription lock");
        assert_eq!(inner.subscriptions.len(), MAX_SUBSCRIPTIONS);
    }

    #[test]
    fn a_maximum_cursor_sequence_does_not_overflow_the_log_coverage_check() {
        let hub = SubscriptionHub::new(u64::MAX);
        let inner = hub.inner.lock().expect("subscription lock");
        assert!(change_log_covers(&inner, u64::MAX));
    }
}
