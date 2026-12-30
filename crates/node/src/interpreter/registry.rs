//! Durable Provider registration, dynamic registration (v2 C case), owner
//! approval, tombstone handling, and grant reconciliation.
use crate::Error;
use crate::access::{App, Credential, Grants, Principal, authenticate};
use crate::application::Host;
use crate::interpreter::{DetachTarget, ProviderRecord, Registration, manifest_bytes};
use crate::storage::{Store, Transaction};
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{
    DetachReason, MAX_PROVIDERS_PER_APP, MAX_PROVIDERS_PER_NODE, ProviderId, ProviderManifest,
    ProviderStatus,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct Caller {
    pub app: AppId,
    pub grants: Grants,
}

pub fn caller(store: &mut impl Store, credential: &Credential, now: i64) -> Result<Caller, Error> {
    store.transaction(|tx| {
        let principal = authenticate(tx, credential, now)?;
        Ok(Caller {
            app: principal.app.id,
            grants: principal.app.grants,
        })
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegisterOutcome {
    pub registration: Registration,
    /// Approved registrations replaced by this owner-approved operation.
    pub replaced: Vec<ProviderId>,
    /// Session transitions the host must deliver.
    pub detached: Vec<DetachTarget>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnregisterOutcome {
    pub registration: Registration,
    pub detached: Vec<DetachTarget>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApproveOutcome {
    pub registration: Registration,
    pub replaced: Vec<ProviderId>,
    pub detached: Vec<DetachTarget>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RevokeOutcome {
    pub registration: Registration,
    pub detached: Vec<DetachTarget>,
}

/// Expected digest check for a replacement target during connect approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExpectedDigest<'a> {
    /// No `expected_manifest_digests` map was supplied.
    NotSpecified,
    /// A map was supplied but has no entry for this name, so the replacement
    /// cannot be verified.
    Missing,
    /// The map supplied this digest.
    Match(&'a str),
}

fn app_active(app: &App, now: i64) -> bool {
    !app.revoked && now < app.expires_at
}

fn active_status(status: ProviderStatus) -> bool {
    matches!(status, ProviderStatus::Approved | ProviderStatus::Pending)
}

/// Names with an active `revoked` tombstone. A name occupied by an
/// `approved` registration is never tombstoned: revoking another app's
/// `pending` row while an `approved` owner exists must not create a tombstone
/// that contradicts the live approval.
pub fn tombstone_names_of(registrations: &[Registration]) -> BTreeSet<String> {
    let approved: BTreeSet<&str> = registrations
        .iter()
        .filter(|registration| registration.status == ProviderStatus::Approved)
        .map(|registration| registration.name.as_str())
        .collect();
    registrations
        .iter()
        .filter(|registration| {
            registration.status == ProviderStatus::Revoked
                && !approved.contains(registration.name.as_str())
        })
        .map(|registration| registration.name.clone())
        .collect()
}

/// Is `name` protected by an active `revoked` tombstone?
pub fn is_tombstoned(registrations: &[Registration], name: &str) -> bool {
    registrations.iter().any(|registration| {
        registration.name == name && registration.status == ProviderStatus::Revoked
    }) && !registrations.iter().any(|registration| {
        registration.name == name && registration.status == ProviderStatus::Approved
    })
}

/// Register or update this app's Provider manifest using the v2 dynamic
/// registration rules (contract §2.4).
pub fn register(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    manifest: ProviderManifest,
) -> Result<RegisterOutcome, Error> {
    store.transaction(|tx| {
        let principal = authenticate(tx, credential, host.now_micros())?;
        register_in_tx(tx, host, principal.app.id, manifest)
    })
}

/// Dynamic registration inside an existing transaction. `manifest` is validated
/// and the resulting status follows the C case rules.
pub(crate) fn register_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    app: AppId,
    manifest: ProviderManifest,
) -> Result<RegisterOutcome, Error> {
    place_registration(tx, host, app, manifest, Placement::Dynamic)
}

/// Registration performed by an owner-approved integrated connection. Unlike
/// dynamic registration this forces `approved`, clears a name tombstone, and
/// honors `replace` / the expected digest for occupied names.
pub(crate) fn approve_registration_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    app: AppId,
    manifest: ProviderManifest,
    replace: bool,
    expected: ExpectedDigest<'_>,
) -> Result<RegisterOutcome, Error> {
    place_registration(
        tx,
        host,
        app,
        manifest,
        Placement::OwnerApproved { replace, expected },
    )
}

enum Placement<'a> {
    Dynamic,
    OwnerApproved {
        replace: bool,
        expected: ExpectedDigest<'a>,
    },
}

fn ensure_capacity(
    registrations: &[Registration],
    app: AppId,
    exclude: &[ProviderId],
) -> Result<(), Error> {
    let active = || {
        registrations.iter().filter(|registration| {
            active_status(registration.status) && !exclude.contains(&registration.provider)
        })
    };
    let app_count = active()
        .filter(|registration| registration.app == app)
        .count();
    let node_count = active().count();
    if app_count >= MAX_PROVIDERS_PER_APP || node_count >= MAX_PROVIDERS_PER_NODE {
        return Err(Error::InterpreterCapacity);
    }
    Ok(())
}

fn place_registration(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    app: AppId,
    manifest: ProviderManifest,
    placement: Placement<'_>,
) -> Result<RegisterOutcome, Error> {
    let now = host.now_micros();
    let (manifest_bytes, manifest_digest) = manifest_bytes(&manifest)?;
    let app_record = tx.app_by_id(app)?.ok_or(Error::NotFound)?;
    if !app_active(&app_record, now) {
        return Err(Error::Forbidden);
    }
    if !app_record.grants.can_provide_name(&manifest.name)
        || !app_record.grants.reads_within_read(&manifest.reads)
    {
        return Err(Error::Forbidden);
    }
    let registrations = tx.interpreter_registrations()?;
    let existing = registrations
        .iter()
        .find(|registration| {
            registration.app == app
                && registration.name == manifest.name
                && active_status(registration.status)
        })
        .cloned();
    let approved_by_name = registrations
        .iter()
        .find(|registration| {
            registration.name == manifest.name && registration.status == ProviderStatus::Approved
        })
        .cloned();
    let has_tombstone = is_tombstoned(&registrations, &manifest.name);

    match placement {
        Placement::Dynamic => {
            let Some(existing) = existing else {
                ensure_capacity(&registrations, app, &[])?;
                let occupied = approved_by_name.is_some();
                let status = if !occupied && !has_tombstone {
                    ProviderStatus::Approved
                } else {
                    ProviderStatus::Pending
                };
                let registration = Registration {
                    provider: ProviderId(host.random_bytes()?),
                    app,
                    name: manifest.name,
                    contract_version: manifest.contract_version,
                    manifest: manifest_bytes,
                    status,
                    created_at: now,
                    approved_at: (status == ProviderStatus::Approved).then_some(now),
                };
                tx.insert_interpreter_registration(&registration)?;
                return Ok(RegisterOutcome {
                    registration,
                    replaced: Vec::new(),
                    detached: Vec::new(),
                });
            };
            let old_digest = existing.manifest_digest().ok();
            let digest_changed = old_digest.as_deref() != Some(manifest_digest.as_str());
            let status = match existing.status {
                ProviderStatus::Approved => {
                    // Defensive: an approved row and an active name tombstone
                    // must never coexist, but if a corrupted store presents
                    // one, fall back to pending instead of auto-approving.
                    if has_tombstone {
                        ProviderStatus::Pending
                    } else {
                        ProviderStatus::Approved
                    }
                }
                ProviderStatus::Pending => {
                    let other_approved = approved_by_name
                        .as_ref()
                        .is_some_and(|current| current.provider != existing.provider);
                    if other_approved || has_tombstone {
                        ProviderStatus::Pending
                    } else {
                        ProviderStatus::Approved
                    }
                }
                _ => unreachable!("active transaction only has approved or pending rows"),
            };
            let mut updated = existing.clone();
            updated.name = manifest.name;
            updated.contract_version = manifest.contract_version;
            updated.manifest = manifest_bytes;
            updated.status = status;
            updated.approved_at = match status {
                ProviderStatus::Approved
                    if existing.status != ProviderStatus::Approved || digest_changed =>
                {
                    Some(now)
                }
                ProviderStatus::Approved => existing.approved_at,
                _ => None,
            };
            tx.update_interpreter_registration(&updated)?;
            tx.set_interpreter_status(updated.provider, updated.status, updated.approved_at)?;
            let mut detached = Vec::new();
            if existing.status == ProviderStatus::Approved
                && status == ProviderStatus::Approved
                && digest_changed
                && let Some(old_digest) = &old_digest
            {
                detached.push(DetachTarget {
                    provider: existing.provider,
                    manifest_digest: old_digest.clone(),
                    reason: DetachReason::ManifestUpdated,
                    draining: true,
                });
            }
            if existing.status == ProviderStatus::Approved
                && status == ProviderStatus::Pending
                && let Some(old_digest) = old_digest
            {
                detached.push(DetachTarget {
                    provider: existing.provider,
                    manifest_digest: old_digest,
                    reason: DetachReason::Superseded,
                    draining: false,
                });
            }
            Ok(RegisterOutcome {
                registration: updated,
                replaced: Vec::new(),
                detached,
            })
        }
        Placement::OwnerApproved { replace, expected } => {
            let mut replaced = Vec::new();
            let mut detached = Vec::new();
            if let Some(current) = approved_by_name.as_ref()
                && existing
                    .as_ref()
                    .is_none_or(|existing| existing.provider != current.provider)
            {
                if !replace {
                    return Err(Error::InterpreterNameConflict);
                }
                let current_digest = current.manifest_digest()?;
                match expected {
                    ExpectedDigest::NotSpecified => {}
                    ExpectedDigest::Missing => return Err(Error::InterpreterMismatch),
                    ExpectedDigest::Match(expected) if expected != current_digest => {
                        return Err(Error::InterpreterMismatch);
                    }
                    ExpectedDigest::Match(_) => {}
                }
                tx.set_interpreter_status(
                    current.provider,
                    ProviderStatus::Superseded,
                    current.approved_at,
                )?;
                detached.push(DetachTarget {
                    provider: current.provider,
                    manifest_digest: current_digest,
                    reason: DetachReason::Superseded,
                    draining: true,
                });
                replaced.push(current.provider);
            }
            // The owner's explicit approval clears any tombstone for this name.
            for row in registrations.iter().filter(|registration| {
                registration.name == manifest.name && registration.status == ProviderStatus::Revoked
            }) {
                tx.set_interpreter_status(
                    row.provider,
                    ProviderStatus::Superseded,
                    row.approved_at,
                )?;
            }
            let registration = match existing {
                Some(existing) => {
                    let old_digest = existing.manifest_digest().ok();
                    let digest_changed = old_digest.as_deref() != Some(manifest_digest.as_str());
                    let mut updated = existing.clone();
                    updated.name = manifest.name;
                    updated.contract_version = manifest.contract_version;
                    updated.manifest = manifest_bytes;
                    updated.status = ProviderStatus::Approved;
                    if existing.status != ProviderStatus::Approved || digest_changed {
                        updated.approved_at = Some(now);
                    }
                    tx.update_interpreter_registration(&updated)?;
                    tx.set_interpreter_status(
                        updated.provider,
                        updated.status,
                        updated.approved_at,
                    )?;
                    if existing.status == ProviderStatus::Approved
                        && digest_changed
                        && let Some(old_digest) = old_digest
                    {
                        detached.push(DetachTarget {
                            provider: existing.provider,
                            manifest_digest: old_digest,
                            reason: DetachReason::ManifestUpdated,
                            draining: true,
                        });
                    }
                    updated
                }
                None => {
                    ensure_capacity(&registrations, app, &replaced)?;
                    let registration = Registration {
                        provider: ProviderId(host.random_bytes()?),
                        app,
                        name: manifest.name,
                        contract_version: manifest.contract_version,
                        manifest: manifest_bytes,
                        status: ProviderStatus::Approved,
                        created_at: now,
                        approved_at: Some(now),
                    };
                    tx.insert_interpreter_registration(&registration)?;
                    registration
                }
            };
            Ok(RegisterOutcome {
                registration,
                replaced,
                detached,
            })
        }
    }
}

/// An app unregisters its own `approved` / `pending` Provider. Unknown or
/// already-inactive registrations are 404; other apps are 403.
pub fn unregister(
    store: &mut impl Store,
    credential: &Credential,
    now: i64,
    provider: ProviderId,
) -> Result<UnregisterOutcome, Error> {
    store.transaction(|tx| {
        let principal = authenticate(tx, credential, now)?;
        let mut registration = tx
            .interpreter_registration(provider)?
            .ok_or(Error::NotFound)?;
        if registration.app != principal.app.id {
            return Err(Error::Forbidden);
        }
        if !active_status(registration.status) {
            return Err(Error::NotFound);
        }
        let manifest_digest = registration.manifest_digest()?;
        tx.set_interpreter_status(
            registration.provider,
            ProviderStatus::Unregistered,
            registration.approved_at,
        )?;
        registration.status = ProviderStatus::Unregistered;
        Ok(UnregisterOutcome {
            detached: vec![DetachTarget {
                provider: registration.provider,
                manifest_digest,
                reason: DetachReason::Unregistered,
                draining: false,
            }],
            registration,
        })
    })
}

/// Owner approval of one `pending` registration (contract §6).
pub fn approve(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    provider: ProviderId,
    expected_manifest_digest: &str,
    replace: bool,
) -> Result<ApproveOutcome, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        approve_in_tx(tx, host, provider, expected_manifest_digest, replace)
    })
}

pub(crate) fn approve_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    provider: ProviderId,
    expected_manifest_digest: &str,
    replace: bool,
) -> Result<ApproveOutcome, Error> {
    let now = host.now_micros();
    let mut registration = tx
        .interpreter_registration(provider)?
        .ok_or(Error::NotFound)?;
    if registration.status != ProviderStatus::Pending {
        return Err(Error::InterpreterNotApproved);
    }
    let current_digest = registration.manifest_digest()?;
    if current_digest != expected_manifest_digest {
        return Err(Error::InterpreterMismatch);
    }
    let app = tx.app_by_id(registration.app)?.ok_or(Error::Forbidden)?;
    let manifest = registration.decoded()?;
    if !app_active(&app, now)
        || !app.grants.can_provide_name(&registration.name)
        || !app.grants.reads_within_read(&manifest.reads)
    {
        return Err(Error::Forbidden);
    }
    let registrations = tx.interpreter_registrations()?;
    let mut replaced = Vec::new();
    let mut detached = Vec::new();
    if let Some(current) = registrations.iter().find(|current| {
        current.name == registration.name
            && current.status == ProviderStatus::Approved
            && current.provider != provider
    }) {
        if !replace {
            return Err(Error::InterpreterNameConflict);
        }
        tx.set_interpreter_status(
            current.provider,
            ProviderStatus::Superseded,
            current.approved_at,
        )?;
        detached.push(DetachTarget {
            provider: current.provider,
            manifest_digest: current.manifest_digest()?,
            reason: DetachReason::Superseded,
            draining: true,
        });
        replaced.push(current.provider);
    }
    for row in registrations
        .iter()
        .filter(|row| row.name == registration.name && row.status == ProviderStatus::Revoked)
    {
        tx.set_interpreter_status(row.provider, ProviderStatus::Superseded, row.approved_at)?;
    }
    registration.status = ProviderStatus::Approved;
    registration.approved_at = Some(now);
    tx.set_interpreter_status(
        registration.provider,
        registration.status,
        registration.approved_at,
    )?;
    Ok(ApproveOutcome {
        registration,
        replaced,
        detached,
    })
}

/// Owner revoke of any `approved` / `pending` registration. The name gets a
/// `revoked` tombstone and attached sessions are terminated immediately.
pub fn revoke(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    provider: ProviderId,
) -> Result<RevokeOutcome, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        let mut registration = tx
            .interpreter_registration(provider)?
            .ok_or(Error::NotFound)?;
        if !active_status(registration.status) {
            return Err(Error::InterpreterNotApproved);
        }
        let manifest_digest = registration.manifest_digest()?;
        tx.set_interpreter_status(
            registration.provider,
            ProviderStatus::Revoked,
            registration.approved_at,
        )?;
        registration.status = ProviderStatus::Revoked;
        Ok(RevokeOutcome {
            registration,
            detached: vec![DetachTarget {
                provider,
                manifest_digest,
                reason: DetachReason::Revoked,
                draining: false,
            }],
        })
    })
}

/// Supersede registrations that the app's current grants or read filter no
/// longer authorize, or all active registrations when the app is revoked.
/// Runs in the same transaction as the grant/app change.
pub(crate) fn reconcile_grants(
    tx: &mut dyn Transaction,
    app: AppId,
    grants: &Grants,
    revoked: bool,
) -> Result<Vec<DetachTarget>, Error> {
    let mut detached = Vec::new();
    for mut registration in tx.interpreter_registrations()? {
        if registration.app != app || !active_status(registration.status) {
            continue;
        }
        let manifest = registration.decoded().ok();
        let fits = !revoked
            && manifest.as_ref().is_some_and(|manifest| {
                grants.can_provide_name(&registration.name)
                    && grants.reads_within_read(&manifest.reads)
            });
        if fits {
            continue;
        }
        let manifest_digest = registration.manifest_digest().unwrap_or_default();
        tx.set_interpreter_status(
            registration.provider,
            ProviderStatus::Superseded,
            registration.approved_at,
        )?;
        registration.status = ProviderStatus::Superseded;
        detached.push(DetachTarget {
            provider: registration.provider,
            manifest_digest,
            reason: if revoked {
                DetachReason::Superseded
            } else {
                DetachReason::GrantNarrowed
            },
            draining: false,
        });
    }
    Ok(detached)
}

fn owner_app_name(tx: &mut dyn Transaction, app: AppId) -> Result<Option<String>, Error> {
    Ok(tx.oauth_client(app)?.map(|client| client.name))
}

fn to_records(
    tx: &mut dyn Transaction,
    registrations: Vec<Registration>,
) -> Result<Vec<ProviderRecord>, Error> {
    let mut names: BTreeMap<AppId, Option<String>> = BTreeMap::new();
    let mut records = Vec::with_capacity(registrations.len());
    for registration in registrations {
        let owner_app_name = match names.get(&registration.app) {
            Some(name) => name.clone(),
            None => {
                let name = owner_app_name(tx, registration.app)?;
                names.insert(registration.app, name.clone());
                name
            }
        };
        records.push(ProviderRecord {
            registration,
            owner_app_name,
        });
    }
    Ok(records)
}

fn visible(principal: &Principal, registration: &Registration) -> bool {
    if principal.owner {
        return true;
    }
    if registration.app == principal.app.id {
        return true;
    }
    registration.status == ProviderStatus::Approved
        && principal.app.grants.can_call_name(&registration.name)
}

/// Visible registrations. Management (owner) sees every app and status; app
/// callers see matching `approved` registrations plus all their own states.
pub fn list(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
) -> Result<Vec<ProviderRecord>, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        let registrations = tx
            .interpreter_registrations()?
            .into_iter()
            .filter(|registration| visible(&principal, registration))
            .collect();
        to_records(tx, registrations)
    })
}

pub fn describe(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
    provider: ProviderId,
) -> Result<ProviderRecord, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        let registration = tx
            .interpreter_registration(provider)?
            .ok_or(Error::NotFound)?;
        if !visible(&principal, &registration) {
            return Err(Error::NotFound);
        }
        to_records(tx, vec![registration]).map(|mut records| records.remove(0))
    })
}

/// Describe the currently approved registration with this name.
pub fn describe_by_name(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
    name: &str,
) -> Result<ProviderRecord, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        let registration = tx
            .approved_interpreter_by_name(name)?
            .ok_or(Error::NotFound)?;
        if !visible(&principal, &registration) {
            return Err(Error::NotFound);
        }
        to_records(tx, vec![registration]).map(|mut records| records.remove(0))
    })
}

/// A Provider WS may attach only with its owning app, an `approved`
/// registration, current provide/read grants, and the current digest.
pub fn authorize_attach(
    store: &mut impl Store,
    credential: &Credential,
    now: i64,
    provider: ProviderId,
    manifest_digest: &str,
) -> Result<Registration, Error> {
    store.transaction(|tx| {
        let principal = authenticate(tx, credential, now)?;
        authorize_attach_in_tx(tx, &principal, now, provider, manifest_digest)
    })
}

fn authorize_attach_in_tx(
    tx: &mut dyn Transaction,
    principal: &Principal,
    now: i64,
    provider: ProviderId,
    manifest_digest: &str,
) -> Result<Registration, Error> {
    let app = &principal.app;
    let registration = tx
        .interpreter_registration(provider)?
        .ok_or(Error::NotFound)?;
    if registration.app != app.id {
        return Err(Error::InterpreterProviderMismatch);
    }
    if registration.status != ProviderStatus::Approved {
        return Err(Error::InterpreterNotApproved);
    }
    let manifest = registration.decoded()?;
    if !app_active(app, now)
        || !app.grants.can_provide_name(&registration.name)
        || !app.grants.reads_within_read(&manifest.reads)
    {
        return Err(Error::Forbidden);
    }
    if registration.manifest_digest()? != manifest_digest {
        return Err(Error::InterpreterMismatch);
    }
    Ok(registration)
}
