use super::schedule::SyncSchedule;
use std::collections::BTreeMap;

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
