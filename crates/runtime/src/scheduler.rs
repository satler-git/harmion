//! Sync scheduling shared by the daemon and Android.
//!
//! The policy itself is host-specific: Android asks ConnectivityManager and the
//! battery APIs, the daemon always allows. This module only asks a [`SyncGate`]
//! before starting a round, coalesces triggers and keeps the existing per-peer
//! backoff. Blocking never breaks local reads or writes; the durable cursors are
//! the resume point once the gate permits again.
mod failures;
mod policy;
mod runner;
mod schedule;
mod state;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use failures::{failure_code, is_reachability, is_unreachable};
pub(crate) use policy::ManualOutcome;
pub use policy::{BlockReason, OpenGate, PolicyGate, SyncControl, SyncGate, SyncTrigger};
pub use runner::Scheduler;
#[allow(unused_imports)]
pub(crate) use schedule::{
    AUTO_SYNC_DEADLINE, MANUAL_SYNC_DEADLINE, MAX_ROUNDS, auto_interval, due_interval, peer_is_due,
    retry_due_micros,
};
pub use state::SchedulerState;
