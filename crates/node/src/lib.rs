//! Shared synchronous transaction and replication semantics. No networking runtime.

pub mod access;
pub mod application;
pub mod attachments;
pub mod connect;
pub(crate) mod edit_token;
pub mod export;
pub mod frontier;
pub mod https_peer;
pub mod identity;
pub mod interpreter;
pub mod membership;
pub mod membership_log;
pub mod membership_state;
pub mod oauth;
pub mod owner;
pub mod provisioning;
pub mod query;
pub mod replication;
pub mod search;
pub mod sshsig;
pub mod storage;
pub mod subscription;
pub mod sync_status;

#[cfg(test)]
mod test_store;

use harmion_domain as domain;
use harmion_protocol as protocol;

#[derive(Debug, thiserror::Error)]
#[error("{self:?}")]
pub enum Error {
    Storage(String),
    Codec(#[from] protocol::CodecError),
    Domain(#[from] domain::Error),
    IdentityMismatch,
    CorruptLog,
    InvalidPage,
    CursorMismatch {
        current: u64,
    },
    Unauthenticated,
    Forbidden,
    NotFound,
    InvalidToken,
    /// The edit basis is absent or was reclaimed by retention. Get the Content
    /// again; retrying the same basis cannot succeed.
    TokenExpired,
    RequestIdReuse,
    BatchConflict,
    BatchOperation {
        index: usize,
        source: Box<Error>,
    },
    AlreadyBootstrapped,
    InvalidRequest,
    OAuthInvalidGrant,
    OAuthCapacity,
    QueryExpired,
    QueryCapacity,
    QueryItemTooLarge,
    SearchExpired,
    SearchCapacity,
    SearchTooBroad,
    SearchUnavailable,
    ResponseTooLarge,
    ExportBusy,
    SubscriptionCapacity,
    Entropy(String),
    PeerRetired,
    MembershipConflict,
    InvalidSignature,
    /// Observed wall time is behind durable authentication state.
    ClockReversal,
    RecordRejected {
        update_id: domain::UpdateId,
        #[source]
        reason: domain::Error,
    },
    /// The operation requires a fresh owner approval, but none was supplied.
    OwnerAssertionRequired,
    /// The owner signature, challenge binding, or credential is invalid.
    OwnerAssertionInvalid,
    /// The owner challenge exists but has expired.
    OwnerChallengeExpired,
    /// The owner challenge was already consumed.
    OwnerChallengeUsed,
    /// The recovery code does not match the node's recovery policy.
    OwnerRecoveryInvalid,
    /// Too many pending owner challenges.
    OwnerCapacity,
    /// The host cannot run the configured owner-signature verifier.
    OwnerVerifierUnavailable,
    /// The host does not provide this optional storage capability.
    Unsupported,
    /// Another approved Provider already owns the requested name.
    InterpreterNameConflict,
    /// The registration is not in the required state (for example, an
    /// `interpreter-approve` target that is not `pending`).
    InterpreterNotApproved,
    /// The authenticated app does not own this Provider registration.
    InterpreterProviderMismatch,
    /// The approved Provider's app is no longer allowed or connected.
    InterpreterUnavailable,
    /// The node's bounded active-invocation capacity is full.
    InterpreterCapacity,
    /// The caller canceled its invocation.
    InterpreterCancelled,
    /// The supplied `provider_id` / `manifest_digest` does not match the
    /// current approved registration.
    InterpreterMismatch,
    /// The same app already has an active invocation with this `invocation_id`.
    InvocationIdConflict,
    /// The materialized Provider input exceeds the contract limit.
    InterpreterInputTooLarge,
    /// The Provider's response did not satisfy the contract.
    InterpreterInvalidResponse,
    /// The node-wide response assembly buffer budget is exhausted.
    InterpreterBufferExhausted,
    /// The Provider did not answer before the invocation deadline.
    InterpreterTimeout,
    /// No connection request matches this id or secret.
    ConnectionNotFound,
    /// The connection request expired before completion.
    ConnectionExpired,
    /// The connection request was already completed.
    ConnectionCompleted,
    /// The connection request is awaiting owner approval.
    ConnectionPending,
    /// The owner denied the connection request.
    ConnectionDenied,
    /// Too many pending connection requests on this node.
    ConnectionCapacity,
    /// The local node no longer has the requested own log epoch.
    FrontierEpochMismatch,
    /// The node-wide or per-app frontier wait limit is full.
    FrontierCapacity,
}
