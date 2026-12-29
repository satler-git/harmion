use super::schedule::SyncSchedule;
use std::{collections::BTreeMap, time::Duration};

/// Backoff for the next round after a failure. Capacity (429) means the remote
/// is rate-limiting temporary load, so after bounded in-round retries run out
/// retry shortly instead of applying the full reachability backoff.
pub(crate) fn retry_delay(base: Duration, failed: u32, code: Option<&str>) -> Duration {
    if code == Some("capacity") {
        let step = failed.saturating_sub(1).min(3);
        Duration::from_secs(15)
            .saturating_mul(1u32 << step)
            .min(Duration::from_secs(120))
    } else {
        base.saturating_mul(1u32 << failed.min(5))
            .min(Duration::from_secs(3600))
    }
}

/// Peers with at least one consecutive failure, and how many.
pub(super) fn retrying_of(schedule: &SyncSchedule) -> BTreeMap<String, u32> {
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

/// Failure classes that count as the peer itself being unreachable. Capacity
/// (429) is a temporary rate limit: it keeps its short retry backoff but must
/// not accumulate toward the offline/unreachable status.
pub(crate) fn is_unreachable(code: &str) -> bool {
    matches!(code, "timeout" | "transport_error")
}

/// Stable failure codes; never persist transport messages or payloads.
pub(crate) fn failure_code(error: &harmion_net_native::Error) -> &'static str {
    use harmion_net_native::Error as E;
    use harmion_node::Error as N;
    match error {
        E::Timeout => "timeout",
        E::Capacity { .. } => "capacity",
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
