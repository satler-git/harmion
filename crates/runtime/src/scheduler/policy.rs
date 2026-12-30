use harmion_domain::NodeId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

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

/// Outcome of a caller-driven (manual) round for one peer, handed to the
/// scheduler so its in-memory backoff and status stay consistent with the
/// persisted round diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ManualOutcome {
    /// The round synchronized with the peer.
    Success,
    /// The peer is retired or membership-conflicted; clear its backoff without
    /// reporting a successful round.
    Cleared,
    /// The round failed with this stable diagnostic code.
    Failure(&'static str),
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
    manual: Mutex<BTreeMap<NodeId, ManualOutcome>>,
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

    /// Records the outcome of a caller-driven manual round for one peer and
    /// wakes the scheduler so it can refresh that peer's in-memory state.
    pub(crate) fn record_manual(&self, node: NodeId, outcome: ManualOutcome) {
        self.manual
            .lock()
            .expect("manual sync outcomes")
            .insert(node, outcome);
        self.wake.notify_waiters();
    }

    pub(super) fn take(&self) -> BTreeSet<SyncTrigger> {
        std::mem::take(&mut *self.pending.lock().expect("sync triggers"))
    }

    pub(super) fn take_manual(&self) -> BTreeMap<NodeId, ManualOutcome> {
        std::mem::take(&mut *self.manual.lock().expect("manual sync outcomes"))
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> bool {
        !self.pending.lock().expect("sync triggers").is_empty()
    }
}
