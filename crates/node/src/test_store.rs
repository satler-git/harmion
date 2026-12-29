//! In-memory `Store` used by `harmion-node` unit tests. Only the local App,
//! OAuth, connection, Interpreter registry, and audit capabilities are backed;
//! content/membership operations fail closed so tests cannot accidentally rely
//! on a half-implemented fake.
use crate::Error;
use crate::access::{App, Filter};
use crate::application::{RequestResult, TokenState};
use crate::connect::ConnectionRequest;
use crate::identity::KnownIdentity;
use crate::interpreter::{InterpreterAudit, Registration};
use crate::membership::Peer;
use crate::oauth::{self, Client};
use crate::query::{QueryPosition, QueryRevision};
use crate::search::SearchQuery;
use crate::storage::{Identity, Store, Transaction};
use crate::sync_status::{Failure, Observation};
use harmion_domain::{ClusterId, ContentId, ContentSnapshot, NodeId, UpdateId};
use harmion_protocol::interpreter::{ProviderId, ProviderStatus};
use harmion_protocol::query::{Condition, QueryCursor};
use harmion_protocol::{AppId, EditToken, LogEpoch, Record, RequestId};
use std::collections::BTreeMap;

#[derive(Clone)]
struct StoredCode {
    client: AppId,
    redirect: String,
    challenge: [u8; 32],
    generation: u64,
    expires_at: i64,
    family: Option<[u8; 32]>,
}

#[derive(Clone)]
struct StoredAccess {
    app: AppId,
    family: [u8; 32],
    expires_at: i64,
}

#[derive(Clone)]
struct StoredRefresh {
    family: [u8; 32],
    app: AppId,
    expires_at: i64,
    used: bool,
    used_at: i64,
}

#[derive(Clone)]
struct StoredFamily {
    app: AppId,
    expires_at: i64,
}

#[derive(Clone, Default)]
struct MemoryState {
    apps: BTreeMap<AppId, App>,
    oauth_clients: BTreeMap<AppId, Client>,
    oauth_codes: BTreeMap<[u8; 32], StoredCode>,
    oauth_access: BTreeMap<[u8; 32], StoredAccess>,
    oauth_refresh: BTreeMap<[u8; 32], StoredRefresh>,
    oauth_families: BTreeMap<[u8; 32], StoredFamily>,
    interpreters: BTreeMap<ProviderId, Registration>,
    connections: BTreeMap<harmion_protocol::connect::ConnectionId, ConnectionRequest>,
    grant_generations: BTreeMap<AppId, u64>,
    audits: Vec<InterpreterAudit>,
}

#[derive(Clone)]
pub(crate) struct MemoryStore {
    state: MemoryState,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            state: MemoryState::default(),
        }
    }

    /// Number of recorded Interpreter audit entries (test helper).
    pub fn audit_len(&self) -> usize {
        self.state.audits.len()
    }
}

impl Store for MemoryStore {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn Transaction) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut working = self.state.clone();
        let result = {
            let mut tx = MemoryTx {
                state: &mut working,
            };
            f(&mut tx)
        };
        match result {
            Ok(value) => {
                self.state = working;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }
}

struct MemoryTx<'a> {
    state: &'a mut MemoryState,
}

impl oauth::Storage for MemoryTx<'_> {
    fn oauth_client(&mut self, id: AppId) -> Result<Option<Client>, Error> {
        Ok(self.state.oauth_clients.get(&id).cloned())
    }
    fn put_oauth_client(&mut self, client: &Client) -> Result<(), Error> {
        self.state.oauth_clients.insert(client.id, client.clone());
        Ok(())
    }
    fn oauth_code(&mut self, digest: [u8; 32]) -> Result<Option<oauth::Code>, Error> {
        Ok(self.state.oauth_codes.get(&digest).map(|code| oauth::Code {
            client: code.client,
            redirect: code.redirect.clone(),
            challenge: code.challenge,
            generation: code.generation,
            expires_at: code.expires_at,
            family: code.family,
        }))
    }
    fn put_oauth_code(&mut self, digest: [u8; 32], code: &oauth::Code) -> Result<(), Error> {
        self.state.oauth_codes.insert(
            digest,
            StoredCode {
                client: code.client,
                redirect: code.redirect.clone(),
                challenge: code.challenge,
                generation: code.generation,
                expires_at: code.expires_at,
                family: code.family,
            },
        );
        Ok(())
    }
    fn consume_oauth_code(&mut self, digest: [u8; 32], family: [u8; 32]) -> Result<(), Error> {
        if let Some(code) = self.state.oauth_codes.get_mut(&digest) {
            code.family = Some(family);
        }
        Ok(())
    }
    fn oauth_access(&mut self, verifier: [u8; 32]) -> Result<Option<oauth::Access>, Error> {
        Ok(self
            .state
            .oauth_access
            .get(&verifier)
            .map(|access| oauth::Access {
                app: access.app,
                expires_at: access.expires_at,
            }))
    }
    fn put_oauth_access(
        &mut self,
        verifier: [u8; 32],
        family: [u8; 32],
        expires_at: i64,
    ) -> Result<(), Error> {
        let app = self
            .state
            .oauth_families
            .get(&family)
            .map(|stored| stored.app)
            .unwrap_or(crate::access::OWNER_APP_ID);
        self.state.oauth_access.insert(
            verifier,
            StoredAccess {
                app,
                family,
                expires_at,
            },
        );
        Ok(())
    }
    fn oauth_refresh(&mut self, digest: [u8; 32]) -> Result<Option<oauth::Refresh>, Error> {
        Ok(self
            .state
            .oauth_refresh
            .get(&digest)
            .map(|refresh| oauth::Refresh {
                family: refresh.family,
                app: refresh.app,
                expires_at: refresh.expires_at,
                used: refresh.used,
                used_at: refresh.used_at,
            }))
    }
    fn put_oauth_refresh(&mut self, digest: [u8; 32], family: [u8; 32]) -> Result<(), Error> {
        let app = self
            .state
            .oauth_families
            .get(&family)
            .map(|stored| stored.app)
            .unwrap_or(crate::access::OWNER_APP_ID);
        let expires_at = self
            .state
            .oauth_families
            .get(&family)
            .map(|stored| stored.expires_at)
            .unwrap_or(i64::MAX);
        self.state.oauth_refresh.insert(
            digest,
            StoredRefresh {
                family,
                app,
                expires_at,
                used: false,
                used_at: 0,
            },
        );
        Ok(())
    }
    fn consume_oauth_refresh(&mut self, digest: [u8; 32], now: i64) -> Result<(), Error> {
        if let Some(refresh) = self.state.oauth_refresh.get_mut(&digest) {
            refresh.used = true;
            refresh.used_at = now;
        }
        Ok(())
    }
    fn put_oauth_family(
        &mut self,
        family: [u8; 32],
        app: AppId,
        expires_at: i64,
    ) -> Result<(), Error> {
        self.state
            .oauth_families
            .insert(family, StoredFamily { app, expires_at });
        Ok(())
    }
    fn oauth_app_has_family(&mut self, app: AppId, now: i64) -> Result<bool, Error> {
        Ok(self
            .state
            .oauth_families
            .values()
            .any(|family| family.app == app && family.expires_at > now))
    }
    fn revoke_oauth_family(&mut self, family: [u8; 32]) -> Result<(), Error> {
        self.state.oauth_families.remove(&family);
        self.state
            .oauth_access
            .retain(|_, access| access.family != family);
        self.state
            .oauth_refresh
            .retain(|_, refresh| refresh.family != family);
        Ok(())
    }
    fn revoke_oauth_app(&mut self, app: AppId) -> Result<(), Error> {
        let families: Vec<[u8; 32]> = self
            .state
            .oauth_families
            .iter()
            .filter(|(_, family)| family.app == app)
            .map(|(family, _)| *family)
            .collect();
        for family in families {
            self.state.oauth_families.remove(&family);
        }
        self.state
            .oauth_access
            .retain(|_, access| access.app != app);
        self.state
            .oauth_refresh
            .retain(|_, refresh| refresh.app != app);
        Ok(())
    }
    fn prune_oauth(&mut self, now: i64) -> Result<(), Error> {
        self.state
            .oauth_codes
            .retain(|_, code| code.expires_at > now);
        self.state
            .oauth_access
            .retain(|_, access| access.expires_at > now);
        self.state
            .oauth_refresh
            .retain(|_, refresh| refresh.expires_at > now);
        self.state
            .oauth_families
            .retain(|_, family| family.expires_at > now);
        Ok(())
    }
}

impl Transaction for MemoryTx<'_> {
    fn membership_identity(
        &mut self,
    ) -> Result<Option<harmion_protocol::membership::Certificate>, Error> {
        Err(Error::Unsupported)
    }
    fn set_membership_identity(
        &mut self,
        _identity: &harmion_protocol::membership::Certificate,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn recovery_roots(&mut self) -> Result<Vec<harmion_protocol::membership::Certificate>, Error> {
        Err(Error::Unsupported)
    }
    fn insert_recovery_root(
        &mut self,
        _root: &harmion_protocol::membership::Certificate,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn membership_root(
        &mut self,
    ) -> Result<Option<harmion_protocol::membership::Certificate>, Error> {
        Err(Error::Unsupported)
    }
    fn set_membership_root(
        &mut self,
        _root: &harmion_protocol::membership::Certificate,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn membership_entries(
        &mut self,
    ) -> Result<Vec<harmion_protocol::LogEntry<harmion_protocol::membership::Certificate>>, Error>
    {
        Err(Error::Unsupported)
    }
    fn append_membership(
        &mut self,
        _certificate: &harmion_protocol::membership::Certificate,
    ) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn membership_cursor(&mut self, _sender: NodeId, _epoch: LogEpoch) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn set_membership_cursor(
        &mut self,
        _sender: NodeId,
        _epoch: LogEpoch,
        _through: u64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn identity(&self) -> Identity {
        Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([1; 32]),
            epoch: LogEpoch([1; 32]),
        }
    }
    fn entries(&mut self) -> Result<Vec<harmion_protocol::LogEntry>, Error> {
        Err(Error::Unsupported)
    }
    fn content_entries(
        &mut self,
        _content: ContentId,
        _through: Option<u64>,
    ) -> Result<Vec<harmion_protocol::LogEntry>, Error> {
        Err(Error::Unsupported)
    }
    fn accepted_high(&mut self) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn node_metrics(&mut self, _now: i64) -> Result<harmion_protocol::metrics::NodeMetrics, Error> {
        Err(Error::Unsupported)
    }
    fn accepted_page(
        &mut self,
        _after: u64,
        _high: u64,
    ) -> Result<Vec<harmion_protocol::LogEntry>, Error> {
        Err(Error::Unsupported)
    }
    fn accepted_record(&mut self, _id: UpdateId) -> Result<Option<Record>, Error> {
        Err(Error::Unsupported)
    }
    fn accepted_sequence(&mut self, _id: UpdateId) -> Result<Option<u64>, Error> {
        Err(Error::Unsupported)
    }
    fn accepted_count_after(&mut self, _after: u64) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn sync_observation(&mut self, _node: NodeId) -> Result<Option<Observation>, Error> {
        Err(Error::Unsupported)
    }
    fn put_sync_observation(
        &mut self,
        _node: NodeId,
        _observation: &Observation,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn sync_failure(&mut self, _node: NodeId) -> Result<Option<Failure>, Error> {
        Err(Error::Unsupported)
    }
    fn put_sync_failure(&mut self, _node: NodeId, _failure: Option<&Failure>) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn export_content_ids(
        &mut self,
        _through: u64,
        _after: Option<ContentId>,
        _limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        Err(Error::Unsupported)
    }
    fn append(&mut self, _record: &Record) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn put_search_projection(&mut self, _snapshot: &ContentSnapshot) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn change_window(&mut self) -> Result<crate::storage::ChangeWindow, Error> {
        Err(Error::Unsupported)
    }
    fn changes_after(
        &mut self,
        _after: u64,
        _limit: u32,
    ) -> Result<Vec<crate::storage::ContentChange>, Error> {
        Err(Error::Unsupported)
    }
    fn search_content_ids(
        &mut self,
        _condition: &Condition,
        _read: &Filter,
        _after: Option<ContentId>,
        _limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        Err(Error::Unsupported)
    }
    fn freeze_query(
        &mut self,
        _start: QueryCursor,
        _app: AppId,
        _condition: &Condition,
        _read: &Filter,
        _now: i64,
        _expires_at: i64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn query_position(&mut self, _cursor: QueryCursor) -> Result<Option<QueryPosition>, Error> {
        Err(Error::Unsupported)
    }
    fn discard_query(&mut self, _session: QueryCursor) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn query_revisions(
        &mut self,
        _position: &QueryPosition,
        _limit: u32,
    ) -> Result<Vec<QueryRevision>, Error> {
        Err(Error::Unsupported)
    }
    fn put_query_cursor(
        &mut self,
        _session: QueryCursor,
        _after: ContentId,
        _cursor: QueryCursor,
    ) -> Result<QueryCursor, Error> {
        Err(Error::Unsupported)
    }
    fn cursor(&mut self, _sender: NodeId, _epoch: LogEpoch) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn set_cursor(
        &mut self,
        _sender: NodeId,
        _epoch: LogEpoch,
        _through: u64,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn has_apps(&mut self) -> Result<bool, Error> {
        Ok(!self.state.apps.is_empty())
    }
    fn app_by_verifier(&mut self, verifier: [u8; 32]) -> Result<Option<App>, Error> {
        Ok(self
            .state
            .apps
            .values()
            .find(|app| app.verifier == verifier)
            .cloned())
    }
    fn app_by_id(&mut self, id: AppId) -> Result<Option<App>, Error> {
        Ok(self.state.apps.get(&id).cloned())
    }
    fn insert_app(&mut self, app: &App) -> Result<(), Error> {
        self.state.apps.insert(app.id, app.clone());
        Ok(())
    }
    fn update_app(&mut self, app: &App) -> Result<(), Error> {
        if !self.state.apps.contains_key(&app.id) {
            return Err(Error::NotFound);
        }
        self.state.apps.insert(app.id, app.clone());
        let generation = self
            .state
            .grant_generations
            .get(&app.id)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        self.state.grant_generations.insert(app.id, generation);
        Ok(())
    }
    fn apps(&mut self) -> Result<Vec<App>, Error> {
        Ok(self.state.apps.values().cloned().collect())
    }
    fn interpreter_registration(
        &mut self,
        provider: ProviderId,
    ) -> Result<Option<Registration>, Error> {
        Ok(self.state.interpreters.get(&provider).cloned())
    }
    fn interpreter_registration_by_app_name(
        &mut self,
        app: AppId,
        name: &str,
    ) -> Result<Option<Registration>, Error> {
        Ok(self
            .state
            .interpreters
            .values()
            .find(|registration| {
                registration.app == app
                    && registration.name == name
                    && matches!(
                        registration.status,
                        ProviderStatus::Approved | ProviderStatus::Pending
                    )
            })
            .cloned())
    }
    fn interpreter_registrations(&mut self) -> Result<Vec<Registration>, Error> {
        let mut registrations: Vec<Registration> =
            self.state.interpreters.values().cloned().collect();
        registrations.sort_by_key(|registration| (registration.created_at, registration.provider));
        Ok(registrations)
    }
    fn insert_interpreter_registration(
        &mut self,
        registration: &Registration,
    ) -> Result<(), Error> {
        self.state
            .interpreters
            .insert(registration.provider, registration.clone());
        Ok(())
    }
    fn update_interpreter_registration(
        &mut self,
        registration: &Registration,
    ) -> Result<(), Error> {
        let stored = self
            .state
            .interpreters
            .get_mut(&registration.provider)
            .ok_or(Error::NotFound)?;
        stored.name = registration.name.clone();
        stored.contract_version = registration.contract_version;
        stored.manifest = registration.manifest.clone();
        Ok(())
    }
    fn approved_interpreter_by_name(&mut self, name: &str) -> Result<Option<Registration>, Error> {
        Ok(self
            .state
            .interpreters
            .values()
            .find(|registration| {
                registration.name == name && registration.status == ProviderStatus::Approved
            })
            .cloned())
    }
    fn set_interpreter_status(
        &mut self,
        provider: ProviderId,
        status: ProviderStatus,
        approved_at: Option<i64>,
    ) -> Result<(), Error> {
        let registration = self
            .state
            .interpreters
            .get_mut(&provider)
            .ok_or(Error::NotFound)?;
        registration.status = status;
        registration.approved_at = approved_at;
        Ok(())
    }
    fn append_interpreter_audit(&mut self, entry: &InterpreterAudit) -> Result<(), Error> {
        self.state.audits.push(entry.clone());
        Ok(())
    }
    fn interpreter_audit_entries(&mut self, limit: u32) -> Result<Vec<InterpreterAudit>, Error> {
        Ok(self
            .state
            .audits
            .iter()
            .rev()
            .take(limit as usize)
            .cloned()
            .collect())
    }
    fn grant_generation(&mut self, app: AppId) -> Result<u64, Error> {
        Ok(self.state.grant_generations.get(&app).copied().unwrap_or(0))
    }
    fn connection_request(
        &mut self,
        id: harmion_protocol::connect::ConnectionId,
    ) -> Result<Option<ConnectionRequest>, Error> {
        Ok(self.state.connections.get(&id).cloned())
    }
    fn connection_requests(&mut self) -> Result<Vec<ConnectionRequest>, Error> {
        Ok(self.state.connections.values().cloned().collect())
    }
    fn delete_connection_request(
        &mut self,
        id: harmion_protocol::connect::ConnectionId,
    ) -> Result<(), Error> {
        self.state.connections.remove(&id);
        Ok(())
    }
    fn insert_connection_request(&mut self, request: &ConnectionRequest) -> Result<(), Error> {
        self.state.connections.insert(request.id, request.clone());
        Ok(())
    }
    fn update_connection_request(&mut self, request: &ConnectionRequest) -> Result<(), Error> {
        self.state.connections.insert(request.id, request.clone());
        Ok(())
    }
    fn connection_request_count(&mut self, now: i64) -> Result<usize, Error> {
        Ok(self
            .state
            .connections
            .values()
            .filter(|request| request.expires_at > now)
            .count())
    }
    fn prune_connection_requests(&mut self, before: i64) -> Result<usize, Error> {
        let before_len = self.state.connections.len();
        self.state
            .connections
            .retain(|_, request| request.created_at >= before);
        Ok(before_len - self.state.connections.len())
    }
    fn token(&mut self, _token: &EditToken) -> Result<Option<TokenState>, Error> {
        Err(Error::Unsupported)
    }
    fn edit_token_key(&mut self) -> Result<[u8; 32], Error> {
        Err(Error::Unsupported)
    }
    fn insert_token(&mut self, _token: EditToken, _state: &TokenState) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn request(
        &mut self,
        _app: AppId,
        _request: RequestId,
    ) -> Result<Option<RequestResult>, Error> {
        Err(Error::Unsupported)
    }
    fn insert_request(
        &mut self,
        _app: AppId,
        _request: RequestId,
        _result: &RequestResult,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn gc_tokens(&mut self, _cutoff: i64) -> Result<u64, Error> {
        Ok(0)
    }
    fn peer(&mut self, _node: NodeId) -> Result<Option<Peer>, Error> {
        Err(Error::Unsupported)
    }
    fn peers(&mut self) -> Result<Vec<Peer>, Error> {
        Err(Error::Unsupported)
    }
    fn put_peer(&mut self, _peer: &Peer) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn known_peer_identity(&mut self, _node: NodeId) -> Result<Option<KnownIdentity>, Error> {
        Err(Error::Unsupported)
    }
    fn known_peer_identities(&mut self) -> Result<Vec<KnownIdentity>, Error> {
        Err(Error::Unsupported)
    }
    fn put_known_identity(&mut self, _identity: &KnownIdentity) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn search_ranked(
        &mut self,
        _query: &SearchQuery,
        _app: AppId,
        _read: &Filter,
    ) -> Result<Vec<ContentId>, Error> {
        Err(Error::Unsupported)
    }
}

/// Deterministic test host: sequential random bytes and a settable UTC clock.
pub(crate) struct TestHost {
    next: u64,
    pub now: i64,
}

impl TestHost {
    pub fn new() -> Self {
        Self { next: 0, now: 100 }
    }
    pub fn advance(&mut self, micros: i64) {
        self.now = self.now.saturating_add(micros);
    }
}

impl Default for TestHost {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::application::Host for TestHost {
    fn random_bytes(&mut self) -> Result<[u8; 32], Error> {
        self.next += 1;
        let mut bytes = [0u8; 32];
        bytes[24..].copy_from_slice(&self.next.to_be_bytes());
        Ok(bytes)
    }
    fn now_micros(&self) -> i64 {
        self.now
    }
}
