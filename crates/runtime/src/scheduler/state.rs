use super::policy::BlockReason;
use crate::status::SyncStatusView;
use serde::Serialize;
use std::collections::BTreeMap;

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
