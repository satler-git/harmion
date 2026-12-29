//! Integrated connection requests (connect-start v3). The owner approves app
//! grants and an initial Provider manifest set together; the requesting app
//! receives tokens after proving its one-time request secret.
use crate::Error;
use crate::access::{Grants, authenticate, validate_grants};
use crate::application::Host;
use crate::interpreter::registry::ExpectedDigest;
use crate::interpreter::{DetachTarget, registry};
use crate::storage::{Store, Transaction};
use harmion_protocol::AppId;
use harmion_protocol::connect::{
    CONNECTION_TTL_SECONDS, ConnectionId, ConnectionOffer, ConnectionStatus, ConnectionStatusView,
    MAX_PENDING_CONNECTIONS,
};
use harmion_protocol::interpreter::{
    ProviderId, ProviderManifest, ProviderStatus, validate_manifest_digest, validate_provider_name,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionRequest {
    pub id: ConnectionId,
    pub secret_verifier: [u8; 32],
    pub name: String,
    pub redirect: String,
    pub web_origin: Option<String>,
    pub client: Option<AppId>,
    pub challenge: [u8; 32],
    pub state: String,
    pub grants: Grants,
    /// Provider manifests already validated by protocol, stored as a JSON array
    /// of v2 manifests. Legacy v1 manifest decoding is intentionally absent
    /// (contract §9).
    pub provider_manifest: Option<Vec<u8>>,
    pub provider_replace: bool,
    pub status: ConnectionStatus,
    pub created_at: i64,
    pub expires_at: i64,
    pub approved_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub app: Option<AppId>,
    /// First approved Provider, retained for legacy rows and clients.
    pub provider_id: Option<ProviderId>,
    /// Every Provider approved by this connection, in offer order.
    pub provider_ids: Vec<ProviderId>,
}
impl ConnectionRequest {
    /// Decode the stored manifests. Only the v2 JSON array representation is
    /// accepted; anything else is corrupt.
    pub fn provider_registrations(&self) -> Result<Vec<ProviderManifest>, Error> {
        let Some(bytes) = &self.provider_manifest else {
            return Ok(Vec::new());
        };
        serde_json::from_slice::<Vec<ProviderManifest>>(bytes).map_err(|_| Error::CorruptLog)
    }
    pub fn provider_names(&self) -> Result<Vec<String>, Error> {
        Ok(self
            .provider_registrations()?
            .into_iter()
            .map(|manifest| manifest.name)
            .collect())
    }
    pub fn provider_name(&self) -> Result<Option<String>, Error> {
        Ok(self.provider_names()?.into_iter().next())
    }
    /// All approved IDs, falling back to the legacy singular column for rows
    /// written before the `providers` column existed.
    pub fn all_provider_ids(&self) -> Vec<ProviderId> {
        if self.provider_ids.is_empty() {
            self.provider_id.into_iter().collect()
        } else {
            self.provider_ids.clone()
        }
    }
    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at <= now
            && matches!(
                self.status,
                ConnectionStatus::Pending | ConnectionStatus::Approved
            )
    }
}

pub struct Started {
    pub id: ConnectionId,
    pub secret: [u8; 32],
    pub expires_at: i64,
}
pub struct Approval {
    pub app: Option<AppId>,
    /// First registered Provider, retained for older clients.
    pub provider: Option<ProviderId>,
    /// Every Provider registered by this approval, in offer order.
    pub providers: Vec<ProviderId>,
    pub provider_names: Vec<String>,
    /// First superseded Provider, retained for older clients.
    pub replaced: Option<ProviderId>,
    /// Every Provider superseded by this approval.
    pub replaced_providers: Vec<ProviderId>,
    pub status: ConnectionStatus,
    pub grants: Option<Grants>,
    /// Session transitions produced by grant reconciliation and replacements.
    pub detached: Vec<DetachTarget>,
}
pub struct Completion {
    pub app: AppId,
    /// Single-use authorization code, exchanged at the local token endpoint.
    pub code: [u8; 32],
    /// First Provider connection, retained for older clients.
    pub provider: Option<ProviderId>,
    pub provider_name: Option<String>,
    /// Every Provider registered by the approval, in offer order.
    pub providers: Vec<ProviderId>,
    pub provider_names: Vec<String>,
}

pub fn start(
    store: &mut impl Store,
    host: &mut impl Host,
    offer: ConnectionOffer,
) -> Result<Started, Error> {
    harmion_protocol::connect::validate_offer(&offer)?;
    let grants: Grants = offer.grants.clone().into();
    validate_grants(&grants)?;
    let client = offer
        .client_id
        .as_deref()
        .map(harmion_protocol::unhex::<32>)
        .transpose()
        .map_err(|_| Error::InvalidRequest)?
        .map(AppId);
    let registrations: Vec<ProviderManifest> = offer.all_providers().cloned().collect();
    let provider_manifest = if registrations.is_empty() {
        None
    } else {
        Some(serde_json::to_vec(&registrations).map_err(|_| Error::InvalidRequest)?)
    };
    let secret = host.random_bytes()?;
    let id = ConnectionId(host.random_bytes()?);
    let now = host.now_micros();
    store.transaction(|tx| {
        expire_requests(tx, now)?;
        if let Some(client) = client {
            let existing = tx.oauth_client(client)?.ok_or(Error::InvalidRequest)?;
            if existing.name != offer.name {
                return Err(Error::InvalidRequest);
            }
        }
        if tx.connection_request_count(now)? >= MAX_PENDING_CONNECTIONS {
            let oldest = tx
                .connection_requests()?
                .into_iter()
                .filter(|request| request.status == ConnectionStatus::Pending)
                .min_by_key(|request| request.created_at);
            match oldest {
                Some(oldest) => tx.delete_connection_request(oldest.id)?,
                None => return Err(Error::ConnectionCapacity),
            }
        }
        let request = ConnectionRequest {
            id,
            secret_verifier: secret_verifier(secret),
            name: offer.name,
            redirect: String::new(),
            web_origin: None,
            client,
            challenge: [0; 32],
            state: String::new(),
            grants,
            provider_manifest,
            provider_replace: offer.provider_replace,
            status: ConnectionStatus::Pending,
            created_at: now,
            expires_at: now.saturating_add(CONNECTION_TTL_SECONDS * 1_000_000),
            approved_at: None,
            completed_at: None,
            app: None,
            provider_id: None,
            provider_ids: Vec::new(),
        };
        tx.insert_connection_request(&request)?;
        Ok(Started {
            id,
            secret,
            expires_at: request.expires_at,
        })
    })
}

pub fn status(
    store: &mut impl Store,
    host: &mut impl Host,
    id: ConnectionId,
    secret: [u8; 32],
) -> Result<ConnectionStatusView, Error> {
    store.transaction(|tx| {
        let mut request = load(tx, id, secret)?;
        if request.is_expired(host.now_micros()) {
            request.status = ConnectionStatus::Expired;
            tx.update_connection_request(&request)?;
        }
        let provider_names = request.provider_names()?;
        Ok(ConnectionStatusView {
            connection_id: harmion_protocol::connect::hex_connection_id(request.id),
            status: request.status.as_str(),
            name: request.name.clone(),
            provider_name: provider_names.first().cloned(),
            provider_names,
            expires_at: request.expires_at.to_string(),
        })
    })
}

/// Withdraw a pending connection request using the same one-time request
/// secret that authorizes polling and completion. An approved request is left
/// untouched so a late cancellation cannot undo the owner's decision.
pub fn cancel(store: &mut impl Store, id: ConnectionId, secret: [u8; 32]) -> Result<bool, Error> {
    store.transaction(|tx| {
        let request = load(tx, id, secret)?;
        if request.status != ConnectionStatus::Pending {
            return Ok(false);
        }
        tx.delete_connection_request(id)?;
        Ok(true)
    })
}

pub fn list(
    store: &mut impl Store,
    owner: impl Into<crate::access::Actor>,
    now: i64,
) -> Result<Vec<ConnectionRequest>, Error> {
    let owner = owner.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, owner, now)?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        expire_requests(tx, now)?;
        let mut requests = tx.connection_requests()?;
        requests.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        requests.truncate(32);
        Ok(requests)
    })
}

/// Options for one owner approval of a pending connection.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApprovalOptions<'a> {
    pub allow: bool,
    pub replace: bool,
    pub expires_at: Option<i64>,
    pub expected_manifest_digests: Option<&'a BTreeMap<String, String>>,
}

pub fn approve(
    store: &mut impl Store,
    host: &mut impl Host,
    owner: impl Into<crate::access::Actor>,
    id: ConnectionId,
    options: ApprovalOptions<'_>,
) -> Result<Approval, Error> {
    let ApprovalOptions {
        allow,
        replace,
        expires_at,
        expected_manifest_digests,
    } = options;
    if let Some(expires) = expires_at {
        const MAX_TTL_MICROS: i64 = 10 * 365 * 24 * 60 * 60 * 1_000_000;
        let now = host.now_micros();
        if expires <= now || expires > now.saturating_add(MAX_TTL_MICROS) {
            return Err(Error::InvalidRequest);
        }
    }
    if let Some(expected) = expected_manifest_digests {
        if expected.len() > harmion_protocol::connect::MAX_OFFER_PROVIDERS {
            return Err(Error::InvalidRequest);
        }
        for (name, digest) in expected {
            validate_provider_name(name).map_err(|_| Error::InvalidRequest)?;
            validate_manifest_digest(digest).map_err(|_| Error::InvalidRequest)?;
        }
    }
    let owner = owner.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, owner, host.now_micros())?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        let mut request = tx
            .connection_request(id)?
            .ok_or(Error::ConnectionNotFound)?;
        if request.status != ConnectionStatus::Pending {
            return Err(match request.status {
                ConnectionStatus::Expired => Error::ConnectionExpired,
                ConnectionStatus::Denied => Error::ConnectionDenied,
                ConnectionStatus::Completed => Error::ConnectionCompleted,
                _ => Error::ConnectionPending,
            });
        }
        if request.is_expired(host.now_micros()) {
            request.status = ConnectionStatus::Expired;
            tx.update_connection_request(&request)?;
            return Err(Error::ConnectionExpired);
        }
        if !allow {
            request.status = ConnectionStatus::Denied;
            tx.update_connection_request(&request)?;
            return Ok(Approval {
                app: None,
                provider: None,
                providers: Vec::new(),
                provider_names: Vec::new(),
                replaced: None,
                replaced_providers: Vec::new(),
                status: ConnectionStatus::Denied,
                grants: None,
                detached: Vec::new(),
            });
        }
        let now = host.now_micros();
        let client = match request.client {
            Some(client) => {
                let existing = tx.oauth_client(client)?.ok_or(Error::InvalidRequest)?;
                if existing.name != request.name {
                    return Err(Error::InvalidRequest);
                }
                existing
            }
            None => crate::oauth::register_client_in_tx(tx, host, request.name.clone())?,
        };
        let mut app = tx.app_by_id(client.id)?.ok_or(Error::InvalidRequest)?;
        if app.revoked || now >= app.expires_at {
            return Err(Error::Unauthenticated);
        }
        let grants_changed = app.grants != request.grants;
        if grants_changed {
            tx.revoke_oauth_app(app.id)?;
            app.grants = request.grants.clone();
        }
        let mut app_changed = grants_changed;
        if let Some(expires) = expires_at
            && app.expires_at != expires
        {
            app.expires_at = expires;
            app_changed = true;
        }
        if app_changed {
            tx.update_app(&app)?;
        }
        let mut detached = Vec::new();
        if grants_changed {
            detached.extend(registry::reconcile_grants(
                tx,
                app.id,
                &app.grants,
                app.revoked,
            )?);
        }
        let mut providers = Vec::new();
        let mut provider_names = Vec::new();
        let mut replaced_providers = Vec::new();
        for manifest in request.provider_registrations()? {
            let expected = match expected_manifest_digests {
                None => ExpectedDigest::NotSpecified,
                Some(map) => match map.get(&manifest.name) {
                    Some(digest) => ExpectedDigest::Match(digest.as_str()),
                    None => ExpectedDigest::Missing,
                },
            };
            let name = manifest.name.clone();
            let outcome = registry::approve_registration_in_tx(
                tx, host, app.id, manifest, replace, expected,
            )?;
            if outcome.registration.status != ProviderStatus::Approved {
                return Err(Error::InterpreterNotApproved);
            }
            detached.extend(outcome.detached);
            replaced_providers.extend(outcome.replaced);
            providers.push(outcome.registration.provider);
            provider_names.push(name);
        }
        request.status = ConnectionStatus::Approved;
        request.approved_at = Some(now);
        request.app = Some(app.id);
        request.provider_id = providers.first().copied();
        request.provider_ids = providers.clone();
        tx.update_connection_request(&request)?;
        Ok(Approval {
            app: Some(app.id),
            provider: providers.first().copied(),
            providers,
            provider_names,
            replaced: replaced_providers.first().copied(),
            replaced_providers,
            status: ConnectionStatus::Approved,
            grants: Some(app.grants),
            detached,
        })
    })
}

pub fn complete(
    store: &mut impl Store,
    host: &mut impl Host,
    id: ConnectionId,
    secret: [u8; 32],
) -> Result<Completion, Error> {
    store.transaction(|tx| {
        let mut request = load(tx, id, secret)?;
        if request.is_expired(host.now_micros()) {
            request.status = ConnectionStatus::Expired;
            tx.update_connection_request(&request)?;
            return Err(Error::ConnectionExpired);
        }
        match request.status {
            ConnectionStatus::Approved => {}
            ConnectionStatus::Pending => return Err(Error::ConnectionPending),
            ConnectionStatus::Denied => return Err(Error::ConnectionDenied),
            ConnectionStatus::Completed => return Err(Error::ConnectionCompleted),
            ConnectionStatus::Expired => return Err(Error::ConnectionExpired),
        }
        let app = request.app.ok_or(Error::CorruptLog)?;
        let code = crate::oauth::issue_connection_code_in_tx(tx, host, app)?;
        request.status = ConnectionStatus::Completed;
        request.completed_at = Some(host.now_micros());
        tx.update_connection_request(&request)?;
        let provider_ids = request.all_provider_ids();
        let provider_names = request.provider_names()?;
        Ok(Completion {
            app,
            code,
            provider: provider_ids.first().copied(),
            provider_name: provider_names.first().cloned(),
            providers: provider_ids,
            provider_names,
        })
    })
}

fn load(
    tx: &mut dyn Transaction,
    id: ConnectionId,
    secret: [u8; 32],
) -> Result<ConnectionRequest, Error> {
    let request = tx
        .connection_request(id)?
        .ok_or(Error::ConnectionNotFound)?;
    if !bool::from(request.secret_verifier.ct_eq(&secret_verifier(secret))) {
        return Err(Error::ConnectionNotFound);
    }
    Ok(request)
}

fn expire_requests(tx: &mut dyn Transaction, now: i64) -> Result<(), Error> {
    tx.prune_connection_requests(now.saturating_sub(7 * 24 * 60 * 60 * 1_000_000))?;
    for mut request in tx.connection_requests()? {
        if request.is_expired(now) {
            request.status = ConnectionStatus::Expired;
            tx.update_connection_request(&request)?;
        }
    }
    Ok(())
}

fn secret_verifier(secret: [u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"harmion:connection:v1\0")
        .chain_update(secret)
        .finalize()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Actor, Filter};
    use crate::application as app;
    use crate::interpreter::registry as interpreter_registry;
    use crate::test_store::{MemoryStore, TestHost};
    use harmion_protocol::connect::ConnectionId;
    use harmion_protocol::{FilterSpec, GrantSpec};
    use serde_json::json;

    fn manifest(name: &str) -> ProviderManifest {
        ProviderManifest {
            contract_version: harmion_protocol::interpreter::CONTRACT_VERSION,
            name: name.into(),
            title: "Title".into(),
            description: "Description".into(),
            reads: vec!["wiki".into()],
            input_schema: json!({"type": "object"}),
            output_schema: json!({"type": "object"}),
            examples: None,
            max_concurrency: None,
            runtime: None,
        }
    }

    fn manifest_titled(name: &str, title: &str, description: &str) -> ProviderManifest {
        let mut manifest = manifest(name);
        manifest.title = title.into();
        manifest.description = description.into();
        manifest
    }

    fn request(manifest: Option<Vec<u8>>) -> ConnectionRequest {
        ConnectionRequest {
            id: ConnectionId([1; 32]),
            secret_verifier: [2; 32],
            name: "Wiki".into(),
            redirect: "http://127.0.0.1:43123/callback".into(),
            web_origin: None,
            client: None,
            challenge: [3; 32],
            state: "state".into(),
            grants: Grants {
                read: Some(Filter::All),
                provide_patterns: vec!["wiki/*".into()],
                call_patterns: vec!["wiki/*".into()],
                ..Grants::default()
            },
            provider_manifest: manifest,
            provider_replace: false,
            status: ConnectionStatus::Pending,
            created_at: 0,
            expires_at: 1,
            approved_at: None,
            completed_at: None,
            app: None,
            provider_id: None,
            provider_ids: Vec::new(),
        }
    }

    fn offer(providers: Vec<ProviderManifest>) -> ConnectionOffer {
        ConnectionOffer {
            version: harmion_protocol::connect::CONNECTION_VERSION,
            name: "Wiki".into(),
            client_id: None,
            grants: GrantSpec {
                read: Some(FilterSpec::All),
                write: None,
                provide_patterns: vec!["wiki/*".into()],
                call_patterns: vec!["wiki/*".into()],
            },
            providers,
            provider_replace: false,
        }
    }

    fn issue(
        store: &mut MemoryStore,
        host: &mut TestHost,
        grants: Grants,
    ) -> (AppId, crate::access::Credential) {
        app::issue_app(store, host, Actor::Owner, grants, 1_000_000_000).unwrap()
    }

    fn provider_grants() -> Grants {
        Grants {
            read: Some(Filter::All),
            provide_patterns: vec!["wiki/*".into()],
            ..Grants::default()
        }
    }

    #[test]
    fn legacy_single_object_manifest_is_not_decoded() {
        let request = request(Some(serde_json::to_vec(&manifest("wiki/a")).unwrap()));
        assert!(matches!(
            request.provider_registrations(),
            Err(Error::CorruptLog)
        ));
    }

    #[test]
    fn manifest_array_round_trips_and_prefers_explicit_provider_ids() {
        let manifests = vec![manifest("wiki/a"), manifest("wiki/b")];
        let mut request = request(Some(serde_json::to_vec(&manifests).unwrap()));
        let manifest_ids = [ProviderId([8; 32]), ProviderId([9; 32])];
        request.provider_id = Some(manifest_ids[0]);
        request.provider_ids = manifest_ids.to_vec();
        assert_eq!(
            request.provider_names().unwrap(),
            ["wiki/a".to_string(), "wiki/b".to_string()]
        );
        assert_eq!(
            request.provider_registrations().unwrap().as_slice(),
            manifests.as_slice()
        );
        assert_eq!(request.all_provider_ids(), manifest_ids);
    }

    #[test]
    fn connect_start_rejects_invalid_v3_offer() {
        let mut store = MemoryStore::new();
        let mut host = TestHost::new();
        let mut bad = offer(vec![manifest("wiki/a")]);
        bad.grants.provide_patterns = vec!["other/*".into()];
        assert!(matches!(
            start(&mut store, &mut host, bad),
            Err(Error::Codec(_))
        ));
        let mut reads = offer(vec![manifest("wiki/a")]);
        reads.grants.read = Some(FilterSpec::Kinds {
            kinds: vec!["mote".into()],
        });
        assert!(matches!(
            start(&mut store, &mut host, reads),
            Err(Error::Codec(_))
        ));
    }

    #[test]
    fn approved_connection_registers_providers_immediately() {
        let mut store = MemoryStore::new();
        let mut host = TestHost::new();
        let started = start(&mut store, &mut host, offer(vec![manifest("wiki/a")])).unwrap();
        let approval = approve(
            &mut store,
            &mut host,
            Actor::Owner,
            started.id,
            ApprovalOptions {
                allow: true,
                ..ApprovalOptions::default()
            },
        )
        .unwrap();
        assert_eq!(approval.status, ConnectionStatus::Approved);
        assert_eq!(approval.provider_names, ["wiki/a"]);
        assert_eq!(approval.providers.len(), 1);
        assert!(approval.replaced_providers.is_empty());
        assert!(approval.detached.is_empty());
        let listed = interpreter_registry::list(&mut store, Actor::Owner, host.now).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].registration.status, ProviderStatus::Approved);
        let completed = complete(&mut store, &mut host, started.id, started.secret).unwrap();
        assert_eq!(completed.providers, approval.providers);
    }

    #[test]
    fn connect_approve_verifies_expected_manifest_digest_when_replacing() {
        let mut store = MemoryStore::new();
        let mut host = TestHost::new();
        let (_, provider_credential) = issue(&mut store, &mut host, provider_grants());
        let existing = interpreter_registry::register(
            &mut store,
            &mut host,
            &provider_credential,
            manifest("wiki/a"),
        )
        .unwrap();
        let existing_digest = existing.registration.manifest_digest().unwrap();

        let started = start(
            &mut store,
            &mut host,
            offer(vec![manifest_titled("wiki/a", "New", "New description")]),
        )
        .unwrap();
        let mut expected = BTreeMap::new();
        expected.insert("wiki/a".to_string(), "00".repeat(32));
        assert!(matches!(
            approve(
                &mut store,
                &mut host,
                Actor::Owner,
                started.id,
                ApprovalOptions {
                    allow: true,
                    replace: true,
                    expected_manifest_digests: Some(&expected),
                    ..ApprovalOptions::default()
                },
            ),
            Err(Error::InterpreterMismatch)
        ));
        // The failed transaction rolled back the replacement.
        assert_eq!(
            interpreter_registry::describe(
                &mut store,
                Actor::Owner,
                host.now,
                existing.registration.provider
            )
            .unwrap()
            .registration
            .status,
            ProviderStatus::Approved
        );
        // replace=false without a conflict check is a name conflict.
        assert!(matches!(
            approve(
                &mut store,
                &mut host,
                Actor::Owner,
                started.id,
                ApprovalOptions {
                    allow: true,
                    ..ApprovalOptions::default()
                },
            ),
            Err(Error::InterpreterNameConflict)
        ));
        // A map without an entry for the replaced name is also unverifiable.
        let empty = BTreeMap::new();
        assert!(matches!(
            approve(
                &mut store,
                &mut host,
                Actor::Owner,
                started.id,
                ApprovalOptions {
                    allow: true,
                    replace: true,
                    expected_manifest_digests: Some(&empty),
                    ..ApprovalOptions::default()
                },
            ),
            Err(Error::InterpreterMismatch)
        ));
        expected.insert("wiki/a".to_string(), existing_digest);
        let approval = approve(
            &mut store,
            &mut host,
            Actor::Owner,
            started.id,
            ApprovalOptions {
                allow: true,
                replace: true,
                expected_manifest_digests: Some(&expected),
                ..ApprovalOptions::default()
            },
        )
        .unwrap();
        assert_eq!(approval.replaced, Some(existing.registration.provider));
        assert_eq!(
            approval.replaced_providers,
            [existing.registration.provider]
        );
        assert!(approval.detached.iter().any(|target| {
            target.provider == existing.registration.provider
                && target.reason == harmion_protocol::interpreter::DetachReason::Superseded
                && target.draining
        }));
        assert_eq!(
            interpreter_registry::describe(
                &mut store,
                Actor::Owner,
                host.now,
                existing.registration.provider
            )
            .unwrap()
            .registration
            .status,
            ProviderStatus::Superseded
        );
    }

    #[test]
    fn connect_approve_clears_a_revoked_tombstone() {
        let mut store = MemoryStore::new();
        let mut host = TestHost::new();
        let (_, provider_credential) = issue(&mut store, &mut host, provider_grants());
        let existing = interpreter_registry::register(
            &mut store,
            &mut host,
            &provider_credential,
            manifest("wiki/tomb"),
        )
        .unwrap();
        assert_eq!(existing.registration.status, ProviderStatus::Approved);
        interpreter_registry::revoke(
            &mut store,
            &mut host,
            Actor::Owner,
            existing.registration.provider,
        )
        .unwrap();
        let listed = interpreter_registry::list(&mut store, Actor::Owner, host.now).unwrap();
        assert!(interpreter_registry::is_tombstoned(
            &listed
                .iter()
                .map(|record| record.registration.clone())
                .collect::<Vec<_>>(),
            "wiki/tomb"
        ));
        let started = start(&mut store, &mut host, offer(vec![manifest("wiki/tomb")])).unwrap();
        let approval = approve(
            &mut store,
            &mut host,
            Actor::Owner,
            started.id,
            ApprovalOptions {
                allow: true,
                ..ApprovalOptions::default()
            },
        )
        .unwrap();
        assert_eq!(approval.status, ConnectionStatus::Approved);
        let listed = interpreter_registry::list(&mut store, Actor::Owner, host.now).unwrap();
        assert!(!interpreter_registry::is_tombstoned(
            &listed
                .iter()
                .map(|record| record.registration.clone())
                .collect::<Vec<_>>(),
            "wiki/tomb"
        ));
        assert_eq!(
            interpreter_registry::describe_by_name(&mut store, Actor::Owner, host.now, "wiki/tomb")
                .unwrap()
                .registration
                .status,
            ProviderStatus::Approved
        );
    }
}
