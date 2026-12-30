//! Node-verified owner approvals.
//!
//! The owner signs a canonical statement with an OpenSSH key. The node verifies
//! the SSHSIG with `ssh-keygen -Y verify` and consumes a single-use challenge.
//! No private key or agent connection is held by the node. This module is
//! independent of the admin UI: a stolen App API credential alone cannot satisfy
//! an owner-required operation.

use crate::{
    Error,
    access::{self},
    storage::Transaction,
};
use harmion_protocol::{
    AppId, hex,
    owner::{self as protocol, Challenge, ChallengeRequest},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

pub const MECHANISM_SSH: u8 = 1;
pub const MAX_PENDING_CHALLENGES: u32 = 16;
const MAX_PUBLIC_KEY_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerCredential {
    pub id: [u8; 32],
    pub mechanism: u8,
    pub public_key: String,
    pub fingerprint: String,
    pub label: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct OwnerPolicy {
    pub enforce: bool,
    pub recovery_hash: Option<[u8; 32]>,
    pub updated_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerChallenge {
    pub id: [u8; 32],
    pub app: AppId,
    pub statement_hash: [u8; 32],
    pub session: Option<[u8; 32]>,
    pub operation: String,
    pub target: Option<[u8; 32]>,
    pub args_hash: [u8; 32],
    pub issued_at: i64,
    pub expires_at: i64,
    pub used_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerAudit {
    pub seq: u64,
    pub at: i64,
    pub actor: String,
    pub operation: String,
    pub target: Option<[u8; 32]>,
    pub args_hash: [u8; 32],
    pub credential: Option<[u8; 32]>,
    pub challenge: Option<[u8; 32]>,
    pub session: Option<[u8; 32]>,
    pub result: String,
    pub prev_hash: [u8; 32],
    pub entry_hash: [u8; 32],
}

#[derive(Clone, Debug, Serialize)]
pub struct OwnerStatus {
    pub enforce: bool,
    pub recovery_configured: bool,
    pub credentials: Vec<OwnerCredentialView>,
    pub audit: Vec<OwnerAuditView>,
    /// The returned audit prefix is internally consistent. A broken chain means
    /// the local DB was modified outside the node's transaction path.
    pub audit_valid: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct OwnerCredentialView {
    pub id: String,
    pub mechanism: u8,
    pub fingerprint: String,
    pub label: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct OwnerAuditView {
    pub seq: String,
    pub at: String,
    pub actor: String,
    pub operation: String,
    pub target: Option<String>,
    pub args_sha256: String,
    pub credential: Option<String>,
    pub challenge: Option<String>,
    pub session: Option<String>,
    pub result: String,
    pub entry_hash: String,
}

pub fn status(tx: &mut dyn Transaction) -> Result<OwnerStatus, Error> {
    let policy = tx.owner_policy()?;
    let credentials = tx
        .owner_credentials()?
        .into_iter()
        .map(|credential| OwnerCredentialView {
            id: hex(&credential.id),
            mechanism: credential.mechanism,
            fingerprint: credential.fingerprint,
            label: credential.label,
            created_at: credential.created_at.to_string(),
            last_used_at: credential.last_used_at.map(|at| at.to_string()),
            revoked: credential.revoked,
        })
        .collect();
    let audit_entries = tx.owner_audit_entries(u32::MAX)?;
    let audit_valid = audit_chain_valid(&audit_entries);
    let audit = audit_entries
        .into_iter()
        .take(32)
        .map(|entry| OwnerAuditView {
            seq: entry.seq.to_string(),
            at: entry.at.to_string(),
            actor: entry.actor,
            operation: entry.operation,
            target: entry.target.map(|id| hex(&id)),
            args_sha256: hex(&entry.args_hash),
            credential: entry.credential.map(|id| hex(&id)),
            challenge: entry.challenge.map(|id| hex(&id)),
            session: entry.session.map(|id| hex(&id)),
            result: entry.result,
            entry_hash: hex(&entry.entry_hash),
        })
        .collect();
    Ok(OwnerStatus {
        enforce: policy.enforce,
        recovery_configured: policy.recovery_hash.is_some(),
        credentials,
        audit,
        audit_valid,
    })
}

/// The audit chain is valid only when every entry from genesis is present,
/// sequence numbers are contiguous, and each entry links to its predecessor.
fn audit_chain_valid(entries: &[OwnerAudit]) -> bool {
    let Some(oldest) = entries.last() else {
        return true;
    };
    if oldest.seq != 1 || oldest.prev_hash != [0; 32] {
        return false;
    }
    let mut previous: Option<&OwnerAudit> = None;
    for entry in entries {
        if entry.seq == 0 || audit_entry_hash(entry.prev_hash, entry) != entry.entry_hash {
            return false;
        }
        if let Some(newer) = previous
            && (entry.seq.checked_add(1) != Some(newer.seq) || newer.prev_hash != entry.entry_hash)
        {
            return false;
        }
        previous = Some(entry);
    }
    true
}

/// Whether the management plane may perform the unauthenticated initial
/// `owner-enroll` bootstrap. A restored node has `enforce=true` with zero
/// credentials and must only be re-enrolled offline from the host.
pub fn allows_management_bootstrap(tx: &mut dyn Transaction) -> Result<bool, Error> {
    Ok(!tx.owner_policy()?.enforce && tx.owner_credentials()?.is_empty())
}

/// Issue a single-use challenge for one owner-required operation.
pub fn challenge(
    tx: &mut dyn Transaction,
    actor: impl Into<access::Actor>,
    request: ChallengeRequest,
    id: [u8; 32],
    now: i64,
) -> Result<Challenge, Error> {
    let principal = access::authenticate(tx, actor, now)?;
    if !principal.owner {
        return Err(Error::Forbidden);
    }
    if !protocol::valid_operation(&request.operation) {
        return Err(Error::InvalidRequest);
    }
    let args_hash = harmion_protocol::unhex::<32>(&request.args_sha256)?;
    let target = request
        .target
        .as_deref()
        .map(harmion_protocol::unhex::<32>)
        .transpose()?;
    let session = request
        .session
        .as_deref()
        .map(harmion_protocol::unhex::<32>)
        .transpose()?;
    if !protocol::requires_assertion(&request.operation) {
        return Err(Error::InvalidRequest);
    }
    tx.purge_owner_challenges(now)?;
    if tx.owner_pending_challenges(principal.app.id, now)? >= MAX_PENDING_CHALLENGES {
        return Err(Error::OwnerCapacity);
    }
    let identity = tx.identity();
    let expires_at = now.saturating_add(protocol::CHALLENGE_TTL_MICROS);
    let statement = protocol::statement(
        identity.cluster.0,
        identity.node.0,
        &request.operation,
        target,
        args_hash,
        session,
        id,
        now,
        expires_at,
    );
    tx.insert_owner_challenge(&OwnerChallenge {
        id,
        app: principal.app.id,
        statement_hash: protocol::statement_hash(&statement),
        session,
        operation: request.operation,
        target,
        args_hash,
        issued_at: now,
        expires_at,
        used_at: None,
    })?;
    Ok(Challenge {
        challenge: hex(&id),
        statement: hex(&statement),
        expires_at: expires_at.to_string(),
    })
}

/// Verify and consume an owner assertion for an owner-required operation.
///
/// Returns `Ok(())` without consuming anything when the node has no enforcing
/// owner policy. Once `enforce` is set, an App API credential alone is insufficient.
// The explicit fields are the complete authorization context; a struct would
// make it easier to accidentally omit one at a call site.
#[allow(clippy::too_many_arguments)]
pub fn authorize(
    tx: &mut dyn Transaction,
    principal_actor: impl Into<access::Actor>,
    operation: &str,
    body: &[u8],
    challenge_id: Option<[u8; 32]>,
    signature: Option<&[u8]>,
    actor: &str,
    now: i64,
) -> Result<(), Error> {
    // Even when owner enforcement is off, an R2 operation must be made with an
    // administrator credential. Otherwise any 32-byte bearer could revoke an
    // owner or disable enforcement before the first owner is enrolled.
    let principal = access::authenticate(tx, principal_actor, now)?;
    if !principal.owner {
        return Err(Error::Forbidden);
    }
    let policy = tx.owner_policy()?;
    let args_hash = protocol::args_hash(body);
    if !policy.enforce {
        append_audit(
            tx,
            OwnerAudit {
                seq: 0,
                at: now,
                actor: actor.to_owned(),
                operation: operation.to_owned(),
                target: derive_target(operation, body),
                args_hash,
                credential: None,
                challenge: challenge_id,
                session: None,
                result: "not-enforced".to_owned(),
                prev_hash: [0; 32],
                entry_hash: [0; 32],
            },
        )?;
        return Ok(());
    }
    let Some(challenge_id) = challenge_id else {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            None,
            None,
            None,
            now,
            Error::OwnerAssertionRequired,
        );
    };
    let Some(signature) = signature else {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            None,
            None,
            now,
            Error::OwnerAssertionRequired,
        );
    };
    let Some(challenge) = tx.owner_challenge(challenge_id)? else {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            None,
            None,
            now,
            Error::OwnerChallengeExpired,
        );
    };
    if challenge.used_at.is_some() {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerChallengeUsed,
        );
    }
    if challenge.expires_at <= now || challenge.issued_at > now {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerChallengeExpired,
        );
    }
    if challenge.app != principal.app.id
        || challenge.operation != operation
        || challenge.args_hash != args_hash
    {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerAssertionInvalid,
        );
    }
    if !target_and_session_match(&challenge, operation, body) {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerAssertionInvalid,
        );
    }
    let identity = tx.identity();
    let statement = protocol::statement(
        identity.cluster.0,
        identity.node.0,
        &challenge.operation,
        challenge.target,
        challenge.args_hash,
        challenge.session,
        challenge.id,
        challenge.issued_at,
        challenge.expires_at,
    );
    if protocol::statement_hash(&statement) != challenge.statement_hash {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::CorruptLog,
        );
    }
    let active: Vec<OwnerCredential> = tx
        .owner_credentials()?
        .into_iter()
        .filter(|credential| !credential.revoked)
        .collect();
    if active.is_empty() {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerAssertionRequired,
        );
    }
    let keys: Vec<String> = active
        .iter()
        .map(|credential| credential.public_key.clone())
        .collect();
    let used_key = match verify_ssh(&keys, &statement, signature) {
        Ok(key) => key,
        Err(error) => {
            return deny_authorization(
                tx,
                actor,
                operation,
                args_hash,
                Some(challenge_id),
                challenge.target,
                challenge.session,
                now,
                error,
            );
        }
    };
    if !tx.consume_owner_challenge(challenge_id, now)? {
        return deny_authorization(
            tx,
            actor,
            operation,
            args_hash,
            Some(challenge_id),
            challenge.target,
            challenge.session,
            now,
            Error::OwnerChallengeUsed,
        );
    }
    let mut used_credential = None;
    if let Some(mut used) = active
        .into_iter()
        .find(|credential| credential.public_key == used_key)
    {
        used_credential = Some(used.id);
        used.last_used_at = Some(now);
        tx.update_owner_credential(&used)?;
    }
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: operation.to_owned(),
            target: challenge.target,
            args_hash: challenge.args_hash,
            credential: used_credential,
            challenge: Some(challenge_id),
            session: challenge.session,
            result: "authorized".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(())
}

/// Record the outcome of an already-authorized management operation.
pub fn record_management_result(
    tx: &mut dyn Transaction,
    actor: &str,
    operation: &str,
    body: &[u8],
    result: &str,
    now: i64,
) -> Result<(), Error> {
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: operation.to_owned(),
            target: derive_target(operation, body),
            args_hash: protocol::args_hash(body),
            credential: None,
            challenge: None,
            session: None,
            result: result.to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn deny_authorization(
    tx: &mut dyn Transaction,
    actor: &str,
    operation: &str,
    args_hash: [u8; 32],
    challenge: Option<[u8; 32]>,
    target: Option<[u8; 32]>,
    session: Option<[u8; 32]>,
    now: i64,
    error: Error,
) -> Result<(), Error> {
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: operation.to_owned(),
            target,
            args_hash,
            credential: None,
            challenge,
            session,
            result: "denied".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Err(error)
}

/// Reject a signed challenge whose recorded target or session contradicts the
/// actual operation body. A recorded target must equal the target derived from
/// the body; an absent target remains bound by the body hash alone.
fn target_and_session_match(challenge: &OwnerChallenge, operation: &str, body: &[u8]) -> bool {
    if let Some(recorded) = challenge.target
        && derive_target(operation, body) != Some(recorded)
    {
        return false;
    }
    if challenge.session.is_some() {
        return challenge.session == json_hex_field(body, "session");
    }
    true
}

fn derive_target(operation: &str, body: &[u8]) -> Option<[u8; 32]> {
    match operation {
        "retire" | "confirm-retirement" | "dismiss-retirement" => body.try_into().ok(),
        "owner-revoke" => json_hex_field(body, "credential"),
        "interpreter-approve" => json_hex_field(body, "provider_id"),
        "interpreter-revoke" => json_hex_field(body, "provider_id"),
        "change-grants" => json_hex_field(body, "app_id"),
        "connect-approve" => json_hex_field(body, "connection_id"),
        _ => None,
    }
}

fn json_hex_field(body: &[u8], field: &str) -> Option<[u8; 32]> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let text = value.get(field)?.as_str()?;
    harmion_protocol::unhex::<32>(text).ok()
}

/// Register the first owner credential. Host-only: called while the daemon is
/// stopped, with the node directory opened directly.
pub fn enroll_initial(
    tx: &mut dyn Transaction,
    public_key: &str,
    label: &str,
    recovery_code: &[u8; 32],
    id: [u8; 32],
    now: i64,
) -> Result<OwnerCredential, Error> {
    if !tx.owner_credentials()?.is_empty() {
        return Err(Error::AlreadyBootstrapped);
    }
    let (public_key, fingerprint) = validate_public_key(public_key)?;
    let credential = OwnerCredential {
        id,
        mechanism: MECHANISM_SSH,
        public_key,
        fingerprint,
        label: normalize_label(label)?,
        created_at: now,
        last_used_at: None,
        revoked: false,
    };
    tx.insert_owner_credential(&credential)?;
    tx.put_owner_policy(&OwnerPolicy {
        enforce: true,
        recovery_hash: Some(recovery_hash(recovery_code)),
        updated_at: now,
    })?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: "host".to_owned(),
            operation: "owner-enroll".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: Some(id),
            challenge: None,
            session: None,
            result: "enrolled".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(credential)
}

/// Mark a restored node as requiring offline owner re-enrollment.
///
/// Restore intentionally copies Content history only: owner credentials,
/// policy, audit and membership are a new security domain. Setting
/// `enforce=true` with no active credential makes every owner-required
/// operation fail closed until the owner runs `harmiond owner-enroll` on the
/// stopped node, instead of silently falling back to an App API credential alone.
pub fn require_rebootstrap(tx: &mut dyn Transaction, now: i64) -> Result<(), Error> {
    if !tx.owner_credentials()?.is_empty() {
        return Err(Error::AlreadyBootstrapped);
    }
    tx.put_owner_policy(&OwnerPolicy {
        enforce: true,
        recovery_hash: None,
        updated_at: now,
    })?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: "restore".to_owned(),
            operation: "owner-enroll-required".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: None,
            challenge: None,
            session: None,
            result: "restored".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(())
}

/// Add a backup owner credential. The caller has already verified an existing
/// owner assertion for this request.
pub fn enroll(
    tx: &mut dyn Transaction,
    public_key: &str,
    label: &str,
    id: [u8; 32],
    actor: &str,
    now: i64,
) -> Result<OwnerCredential, Error> {
    let policy = tx.owner_policy()?;
    if !policy.enforce {
        return Err(Error::OwnerAssertionRequired);
    }
    let (public_key, fingerprint) = validate_public_key(public_key)?;
    if tx
        .owner_credentials()?
        .iter()
        .any(|credential| !credential.revoked && credential.fingerprint == fingerprint)
    {
        return Err(Error::InvalidRequest);
    }
    let credential = OwnerCredential {
        id,
        mechanism: MECHANISM_SSH,
        public_key,
        fingerprint,
        label: normalize_label(label)?,
        created_at: now,
        last_used_at: None,
        revoked: false,
    };
    tx.insert_owner_credential(&credential)?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: "owner-enroll".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: Some(id),
            challenge: None,
            session: None,
            result: "enrolled".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(credential)
}

pub fn revoke(tx: &mut dyn Transaction, id: [u8; 32], actor: &str, now: i64) -> Result<(), Error> {
    let credentials = tx.owner_credentials()?;
    let mut credential = credentials
        .iter()
        .find(|credential| credential.id == id)
        .cloned()
        .ok_or(Error::NotFound)?;
    if credential.revoked {
        return Ok(());
    }
    if credentials
        .iter()
        .filter(|credential| !credential.revoked)
        .count()
        == 1
        && tx.owner_policy()?.recovery_hash.is_none()
    {
        return Err(Error::Forbidden);
    }
    credential.revoked = true;
    tx.update_owner_credential(&credential)?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: "owner-revoke".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: Some(id),
            challenge: None,
            session: None,
            result: "revoked".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(())
}

/// Replace every owner credential with a new one. The recovery code is a
/// one-time offline secret; a new code is returned for the caller to print.
pub fn recover(
    tx: &mut dyn Transaction,
    recovery_code: &[u8; 32],
    public_key: &str,
    label: &str,
    new_recovery_code: &[u8; 32],
    id: [u8; 32],
    now: i64,
) -> Result<OwnerCredential, Error> {
    let policy = tx.owner_policy()?;
    let expected = policy.recovery_hash.ok_or(Error::OwnerRecoveryInvalid)?;
    if !bool::from(expected.ct_eq(&recovery_hash(recovery_code))) {
        return Err(Error::OwnerRecoveryInvalid);
    }
    let mut credentials = tx.owner_credentials()?;
    for credential in credentials
        .iter_mut()
        .filter(|credential| !credential.revoked)
    {
        credential.revoked = true;
        tx.update_owner_credential(credential)?;
    }
    let (public_key, fingerprint) = validate_public_key(public_key)?;
    let credential = OwnerCredential {
        id,
        mechanism: MECHANISM_SSH,
        public_key,
        fingerprint,
        label: normalize_label(label)?,
        created_at: now,
        last_used_at: None,
        revoked: false,
    };
    tx.insert_owner_credential(&credential)?;
    tx.put_owner_policy(&OwnerPolicy {
        enforce: true,
        recovery_hash: Some(recovery_hash(new_recovery_code)),
        updated_at: now,
    })?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: "recovery".to_owned(),
            operation: "owner-recover".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: Some(id),
            challenge: None,
            session: None,
            result: "recovered".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(credential)
}

/// Replace the recovery code while an active owner credential remains.
///
/// The caller has already verified an owner assertion for this operation. The
/// old code becomes invalid immediately; the host returns the new code once.
pub fn rotate_recovery(
    tx: &mut dyn Transaction,
    new_recovery_code: &[u8; 32],
    actor: &str,
    now: i64,
) -> Result<(), Error> {
    let mut policy = tx.owner_policy()?;
    if !policy.enforce
        || !tx
            .owner_credentials()?
            .iter()
            .any(|credential| !credential.revoked)
    {
        return Err(Error::OwnerAssertionRequired);
    }
    policy.recovery_hash = Some(recovery_hash(new_recovery_code));
    policy.updated_at = now;
    tx.put_owner_policy(&policy)?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: "owner-rotate-recovery".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: None,
            challenge: None,
            session: None,
            result: "rotated".to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(())
}

pub fn set_enforce(
    tx: &mut dyn Transaction,
    enforce: bool,
    actor: &str,
    now: i64,
) -> Result<(), Error> {
    if enforce
        && !tx
            .owner_credentials()?
            .iter()
            .any(|credential| !credential.revoked)
    {
        return Err(Error::OwnerAssertionRequired);
    }
    let mut policy = tx.owner_policy()?;
    policy.enforce = enforce;
    policy.updated_at = now;
    tx.put_owner_policy(&policy)?;
    append_audit(
        tx,
        OwnerAudit {
            seq: 0,
            at: now,
            actor: actor.to_owned(),
            operation: "owner-enforce".to_owned(),
            target: None,
            args_hash: protocol::args_hash(&[]),
            credential: None,
            challenge: None,
            session: None,
            result: if enforce { "enforced" } else { "disabled" }.to_owned(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        },
    )?;
    Ok(())
}

pub fn recovery_hash(code: &[u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"harmion:owner-recovery:v1\0")
        .chain_update(code)
        .finalize()
        .into()
}

pub fn audit_entry_hash(previous: [u8; 32], audit: &OwnerAudit) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"harmion:owner-audit:v1\0");
    hash.update(previous);
    field(&mut hash, &audit.at.to_be_bytes());
    field(&mut hash, audit.actor.as_bytes());
    field(&mut hash, audit.operation.as_bytes());
    field(
        &mut hash,
        audit.target.as_ref().map_or(&[][..], |target| target),
    );
    field(&mut hash, &audit.args_hash);
    field(
        &mut hash,
        audit
            .credential
            .as_ref()
            .map_or(&[][..], |credential| credential),
    );
    field(
        &mut hash,
        audit
            .challenge
            .as_ref()
            .map_or(&[][..], |challenge| challenge),
    );
    field(
        &mut hash,
        audit.session.as_ref().map_or(&[][..], |session| session),
    );
    field(&mut hash, audit.result.as_bytes());
    hash.finalize().into()
}

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn append_audit(tx: &mut dyn Transaction, audit: OwnerAudit) -> Result<(), Error> {
    tx.append_owner_audit(&audit)?;
    Ok(())
}

fn normalize_label(label: &str) -> Result<String, Error> {
    let label = label.trim();
    if label.len() > protocol::MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(Error::InvalidRequest);
    }
    if label.is_empty() {
        return Ok("owner".to_owned());
    }
    Ok(label.to_owned())
}

/// Parse and validate an OpenSSH public key, returning its normalized
/// `algorithm base64` form and `SHA256:` fingerprint.
///
/// Ed25519 and ECDSA P-256 keys are parsed and fingerprinted in-process so an
/// Android node can enroll a key without `ssh-keygen`. Other algorithms keep the
/// existing `ssh-keygen -l` path.
pub fn validate_public_key(input: &str) -> Result<(String, String), Error> {
    if input.len() > MAX_PUBLIC_KEY_BYTES {
        return Err(Error::InvalidRequest);
    }
    let line = input
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or(Error::InvalidRequest)?;
    match crate::sshsig::parse_key_line(line) {
        Ok(key) => Ok((key.normalized, key.fingerprint)),
        Err(crate::sshsig::KeyError::Invalid) => Err(Error::InvalidRequest),
        Err(crate::sshsig::KeyError::Unsupported) => validate_public_key_with_ssh_keygen(line),
    }
}

fn validate_public_key_with_ssh_keygen(line: &str) -> Result<(String, String), Error> {
    let mut parts = line.split_whitespace();
    let algorithm = parts.next().ok_or(Error::InvalidRequest)?;
    let encoded = parts.next().ok_or(Error::InvalidRequest)?;
    if !(algorithm.starts_with("ssh-")
        || algorithm.starts_with("ecdsa-")
        || algorithm.starts_with("sk-"))
    {
        return Err(Error::InvalidRequest);
    }
    let normalized = format!("{algorithm} {encoded}");
    let directory = temp_dir()?;
    let result = (|| {
        let path = directory.join("key.pub");
        fs::write(&path, format!("{normalized}\n")).map_err(storage)?;
        let output = Command::new("ssh-keygen")
            .args(["-l", "-f"])
            .arg(&path)
            .output()
            .map_err(|_| Error::OwnerVerifierUnavailable)?;
        if !output.status.success() {
            return Err(Error::InvalidRequest);
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let fingerprint = text
            .split_whitespace()
            .nth(1)
            .filter(|value| value.starts_with("SHA256:"))
            .ok_or(Error::InvalidRequest)?;
        Ok((normalized.clone(), fingerprint.to_owned()))
    })();
    let _ = fs::remove_dir_all(directory);
    result
}
/// Verify an OpenSSH SSHSIG over `statement` with one of `public_keys`.
///
/// Ed25519 and ECDSA P-256 signatures are verified in-process, so owner-required
/// operations work on Android, which has no `ssh-keygen`. Algorithms this module
/// does not implement (RSA, FIDO2 `sk-*`) fall back to `ssh-keygen -Y verify`
/// when the host has it, so desktop behavior is unchanged. The matched normalized
/// public key is returned for the audit.
pub fn verify_ssh(
    public_keys: &[String],
    statement: &[u8],
    signature_pem: &[u8],
) -> Result<String, Error> {
    if signature_pem.is_empty() || signature_pem.len() > protocol::MAX_SSH_SIGNATURE_BYTES {
        return Err(Error::OwnerAssertionInvalid);
    }
    match crate::sshsig::verify(public_keys, statement, signature_pem) {
        Ok(Some(matched)) => return Ok(matched),
        Ok(None) => {}
        // A supported algorithm that does not verify must not be retried by a
        // different implementation: the signature is invalid.
        Err(_) => return Err(Error::OwnerAssertionInvalid),
    }
    verify_ssh_with_ssh_keygen(public_keys, statement, signature_pem)
}

fn verify_ssh_with_ssh_keygen(
    public_keys: &[String],
    statement: &[u8],
    signature_pem: &[u8],
) -> Result<String, Error> {
    let directory = temp_dir()?;
    let result = (|| {
        let mut allowed = String::new();
        for key in public_keys {
            allowed.push_str("owner ");
            allowed.push_str(key);
            allowed.push('\n');
        }
        fs::write(directory.join("allowed_signers"), allowed).map_err(storage)?;
        let statement_path = directory.join("statement");
        fs::write(&statement_path, statement).map_err(storage)?;
        let signature_path = directory.join("signature");
        fs::write(&signature_path, signature_pem).map_err(storage)?;
        let stdin = fs::File::open(&statement_path).map_err(storage)?;
        let output = Command::new("ssh-keygen")
            .args(["-Y", "verify", "-f"])
            .arg(directory.join("allowed_signers"))
            .args(["-I", "owner", "-n", protocol::NAMESPACE, "-s"])
            .arg(&signature_path)
            .args(["-O", "print-pubkey"])
            .stdin(Stdio::from(stdin))
            .env("LC_ALL", "C")
            .output()
            .map_err(|_| Error::OwnerVerifierUnavailable)?;
        if !output.status.success() {
            return Err(Error::OwnerAssertionInvalid);
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| {
                line.starts_with("ssh-") || line.starts_with("ecdsa-") || line.starts_with("sk-")
            })
            .ok_or(Error::OwnerAssertionInvalid)?;
        let mut parts = line.split_whitespace();
        let algorithm = parts.next().ok_or(Error::OwnerAssertionInvalid)?;
        let encoded = parts.next().ok_or(Error::OwnerAssertionInvalid)?;
        let matched = format!("{algorithm} {encoded}");
        if !public_keys.iter().any(|key| key == &matched) {
            return Err(Error::OwnerAssertionInvalid);
        }
        Ok(matched)
    })();
    let _ = fs::remove_dir_all(directory);
    result
}
fn temp_dir() -> Result<PathBuf, Error> {
    let base = std::env::temp_dir();
    for attempt in 0..16u32 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!(
            "harmion-owner-{}-{nanos}-{attempt}",
            std::process::id()
        ));
        match create_private_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(storage(error)),
        }
    }
    Err(Error::Storage("owner scratch directory unavailable".into()))
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

fn storage(error: io::Error) -> Error {
    Error::Storage(error.to_string())
}

/// Derives the OpenSSH public key and `SHA256:` fingerprint for an Ed25519 owner
/// seed. The seed is private key material; callers keep it wrapped.
pub fn owner_public_key(seed: &[u8; 32]) -> (String, String) {
    crate::sshsig::ed25519_public_key(seed)
}

/// Signs a node-issued owner statement with an Ed25519 seed and returns an
/// armored SSHSIG in the `harmion-owner` namespace.
pub fn owner_sign(seed: &[u8; 32], statement: &[u8]) -> String {
    crate::sshsig::sign_ed25519(seed, protocol::NAMESPACE, statement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_hash_is_domain_separated() {
        let code = [7; 32];
        assert_ne!(recovery_hash(&code), code);
        assert_ne!(recovery_hash(&code), recovery_hash(&[8; 32]));
    }

    #[test]
    fn audit_chain_changes_with_the_previous_hash() {
        let audit = OwnerAudit {
            seq: 0,
            at: 10,
            actor: "host".into(),
            operation: "owner-enroll".into(),
            target: None,
            args_hash: [1; 32],
            credential: Some([2; 32]),
            challenge: None,
            session: None,
            result: "enrolled".into(),
            prev_hash: [0; 32],
            entry_hash: [0; 32],
        };
        assert_ne!(
            audit_entry_hash([0; 32], &audit),
            audit_entry_hash([1; 32], &audit)
        );
    }
}
