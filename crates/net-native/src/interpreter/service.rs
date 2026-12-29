//! Invocation broker, Provider connection lifecycle, and Interpreter v2 App
//! API handlers. Node semantics (registry, sessions, invocations) stay in
//! `harmion_node::interpreter`; this module owns tokio tasks, WS framing,
//! chunk assembly, and the node-wide response assembly budget.
use super::ws::{self, Message as WsMessage, WsConnection, WsError};
use crate::{Error, SharedStore, SystemHost, transport};
use harmion_node::access::{Actor, Credential, Grants};
use harmion_node::application::Host;
use harmion_node::interpreter::{
    DetachTarget, InterpreterAudit, Registration,
    invocation::{self, ActiveInvocation, InvocationTable, PreparedCall},
    provider_session::{AttachError, ConnectionId, DetachedSession, SessionTable},
    registry,
};
use harmion_node::storage::Store;
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{
    self as wire, AttachResult, CallId, CallRequest, CallResponse, ChunkedResult, DetachedParams,
    InvocationId, InvokeParams, ListResponse, ProviderId, ProviderOutcome, ProviderStatus,
    RegisterResponse, ResultChunkParams, ResultStartParams, RpcMessage, UnregisterRequest,
    UnregisterResponse, WatchResponse,
};
use hyper::upgrade::Upgraded;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

/// A Provider that stops reading must not grow the node's memory without bound.
/// The bounded queue plus a send deadline applies backpressure.
const PROVIDER_QUEUE_DEPTH: usize = 32;
const PROVIDER_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_PING_INTERVAL_MS: u64 = 20_000;
const DEFAULT_PONG_TIMEOUT_MS: u64 = 10_000;

enum ProviderCommand {
    Send(Json),
    Close,
}

enum Outcome {
    Success(ProviderOutcome),
    Unavailable,
    Cancelled,
    Unauthorized,
    InvalidResponse,
    BufferExhausted,
}

/// Owns a reservation in the node-wide 64 MiB response assembly budget.
/// Dropping it returns the reservation, including on every failure/cancel path.
struct BufferBudget {
    used: AtomicUsize,
    limit: usize,
}
impl BufferBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
        }
    }
    fn try_reserve(self: &Arc<Self>, bytes: usize) -> Option<BufferReservation> {
        let mut current = self.used.load(Ordering::Acquire);
        loop {
            let next = current.checked_add(bytes)?;
            if next > self.limit {
                return None;
            }
            match self.used.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(BufferReservation {
                        budget: Arc::clone(self),
                        bytes,
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }
    fn release(&self, bytes: usize) {
        let mut current = self.used.load(Ordering::Acquire);
        loop {
            let next = current.saturating_sub(bytes);
            match self.used.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
}

struct BufferReservation {
    budget: Arc<BufferBudget>,
    bytes: usize,
}
impl Drop for BufferReservation {
    fn drop(&mut self) {
        self.budget.release(self.bytes);
    }
}

struct Assembly {
    total_bytes: u64,
    chunks: u64,
    payloads: Vec<String>,
    received_bytes: u64,
    _reservation: BufferReservation,
}

#[derive(Clone, Debug)]
pub(crate) struct RegistrationSnapshot {
    provider: ProviderId,
    app: AppId,
    name: String,
    status: ProviderStatus,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
enum WatchEventKind {
    Provider {
        owner_app: AppId,
        name: String,
        was_approved: bool,
        is_approved: bool,
    },
    Connection {
        owner_app: AppId,
        name: String,
        was_approved: bool,
        is_approved: bool,
    },
    AppGrants {
        app: AppId,
    },
}

#[derive(Clone, Debug)]
struct WatchEvent {
    seq: u64,
    kind: WatchEventKind,
}
impl WatchEvent {
    fn visible(&self, caller: AppId, call_patterns: &[String]) -> bool {
        match &self.kind {
            WatchEventKind::Provider {
                owner_app,
                name,
                was_approved,
                is_approved,
            }
            | WatchEventKind::Connection {
                owner_app,
                name,
                was_approved,
                is_approved,
            } => {
                *owner_app == caller
                    || (wire::patterns_match(call_patterns, name)
                        && (*was_approved || *is_approved))
            }
            WatchEventKind::AppGrants { app } => *app == caller,
        }
    }
}

struct Inner {
    sessions: SessionTable,
    invocations: InvocationTable,
    connections: BTreeMap<ConnectionId, mpsc::Sender<ProviderCommand>>,
    waiters: BTreeMap<CallId, oneshot::Sender<Outcome>>,
    assemblies: BTreeMap<CallId, Assembly>,
    generation_calls: BTreeMap<u64, usize>,
    next_sequence: u64,
    events: VecDeque<WatchEvent>,
    watch_epoch: String,
}
impl Inner {
    fn new(watch_epoch: String) -> Self {
        Self {
            sessions: SessionTable::new(),
            invocations: InvocationTable::default_limits(),
            connections: BTreeMap::new(),
            waiters: BTreeMap::new(),
            assemblies: BTreeMap::new(),
            generation_calls: BTreeMap::new(),
            next_sequence: 0,
            events: VecDeque::new(),
            watch_epoch,
        }
    }

    fn decrement_generation(&mut self, generation: u64) {
        let Some(count) = self.generation_calls.get_mut(&generation) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count > 0 {
            return;
        }
        self.generation_calls.remove(&generation);
        if self
            .sessions
            .session(generation)
            .is_some_and(|session| session.draining)
        {
            self.sessions.finish_generation(generation);
        }
    }

    /// Remove an active invocation and its waiter/assembly/budget reservation.
    fn take_call(
        &mut self,
        call_id: CallId,
    ) -> Option<(ActiveInvocation, Option<oneshot::Sender<Outcome>>)> {
        let active = self.invocations.finish(call_id)?;
        self.assemblies.remove(&call_id);
        self.decrement_generation(active.generation);
        let waiter = self.waiters.remove(&call_id);
        Some((active, waiter))
    }

    /// Fail every active invocation bound to one session generation.
    fn fail_generation(&mut self, generation: u64) -> Vec<oneshot::Sender<Outcome>> {
        let active = self.invocations.fail_generation(generation);
        self.generation_calls.remove(&generation);
        let mut waiters = Vec::new();
        for invocation in active {
            self.assemblies.remove(&invocation.call_id);
            if let Some(waiter) = self.waiters.remove(&invocation.call_id) {
                waiters.push(waiter);
            }
        }
        waiters
    }

    fn record_event(&mut self, kind: WatchEventKind) -> u64 {
        self.next_sequence = self.next_sequence.saturating_add(1);
        let seq = self.next_sequence;
        self.events.push_back(WatchEvent { seq, kind });
        seq
    }

    fn current_visible_sequence(&self, caller: AppId, patterns: &[String]) -> u64 {
        self.events
            .iter()
            .filter(|event| event.visible(caller, patterns))
            .map(|event| event.seq)
            .max()
            .unwrap_or(0)
    }

    /// Returns `(current_visible_sequence, changed_since)`.
    fn visible_state(&self, caller: AppId, patterns: &[String], since: u64) -> (u64, bool) {
        let mut current = 0;
        let mut changed = false;
        for event in &self.events {
            if event.visible(caller, patterns) {
                current = current.max(event.seq);
                if event.seq > since {
                    changed = true;
                }
            }
        }
        (current.max(since), changed)
    }
}

pub struct Service {
    inner: Mutex<Inner>,
    budget: Arc<BufferBudget>,
    events: watch::Sender<u64>,
    ping_interval_ms: AtomicU64,
    pong_timeout_ms: AtomicU64,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

impl Service {
    pub fn new() -> Self {
        let mut epoch = [0u8; 32];
        let _ = getrandom::fill(&mut epoch);
        let ping = env_millis("HARMION_PROVIDER_PING_MS")
            .or_else(|| env_millis("HARMION_INTERPRETER_PING_INTERVAL_MS"))
            .unwrap_or(DEFAULT_PING_INTERVAL_MS);
        let pong = env_millis("HARMION_PROVIDER_PONG_MS")
            .or_else(|| env_millis("HARMION_INTERPRETER_PONG_TIMEOUT_MS"))
            .unwrap_or(DEFAULT_PONG_TIMEOUT_MS);
        Self {
            inner: Mutex::new(Inner::new(harmion_protocol::hex(&epoch))),
            budget: Arc::new(BufferBudget::new(wire::MAX_NODE_ASSEMBLY_BUFFER_BYTES)),
            events: watch::channel(0).0,
            ping_interval_ms: AtomicU64::new(ping),
            pong_timeout_ms: AtomicU64::new(pong),
        }
    }

    /// Test hook for shortening the Provider WS heartbeat timings.
    pub fn set_heartbeat(&self, ping: Duration, pong: Duration) {
        self.ping_interval_ms
            .store(ping.as_millis().max(1) as u64, Ordering::Relaxed);
        self.pong_timeout_ms
            .store(pong.as_millis().max(1) as u64, Ordering::Relaxed);
    }

    fn ping_interval(&self) -> Duration {
        Duration::from_millis(self.ping_interval_ms.load(Ordering::Relaxed))
    }

    fn pong_timeout(&self) -> Duration {
        Duration::from_millis(self.pong_timeout_ms.load(Ordering::Relaxed))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, Error> {
        self.inner
            .lock()
            .map_err(|_| Error::Transport("interpreter state poisoned".into()))
    }

    fn emit_event(&self, kind: WatchEventKind) {
        let seq = {
            let Ok(mut inner) = self.lock() else { return };
            inner.record_event(kind)
        };
        self.events.send_replace(seq);
    }

    pub(crate) fn record_app_grants_change(&self, app: AppId) {
        self.emit_event(WatchEventKind::AppGrants { app });
    }

    /// Cancel in-flight calls made by `app` whose Provider name is no longer
    /// permitted by its `call_patterns` (or all of them when revoked).
    pub(crate) async fn app_changed<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        app: AppId,
        grants: &Grants,
        revoked: bool,
    ) {
        let active: Vec<(CallId, ProviderId)> = {
            let Ok(inner) = self.lock() else { return };
            inner
                .waiters
                .keys()
                .filter_map(|call_id| {
                    let active = inner.invocations.get(*call_id)?;
                    (active.app == app).then_some((*call_id, active.provider))
                })
                .collect()
        };
        if active.is_empty() && !revoked {
            return;
        }
        let names = if active.is_empty() {
            BTreeMap::new()
        } else {
            store
                .run(|s| {
                    s.transaction(|tx| {
                        let mut names = BTreeMap::new();
                        for registration in tx.interpreter_registrations()? {
                            names.insert(registration.provider, registration.name);
                        }
                        Ok(names)
                    })
                })
                .await
                .unwrap_or_default()
        };
        let mut failures = Vec::new();
        let mut cancels = Vec::new();
        let mut closes = Vec::new();
        {
            let Ok(mut inner) = self.lock() else { return };
            for (call_id, provider) in active {
                let Some(name) = names.get(&provider) else {
                    continue;
                };
                if !revoked && wire::patterns_match(&grants.call_patterns, name) {
                    continue;
                }
                let Some(active) = inner.invocations.get(call_id).cloned() else {
                    continue;
                };
                let connection = inner
                    .sessions
                    .session(active.generation)
                    .map(|session| session.connection);
                let Some((_, waiter)) = inner.take_call(call_id) else {
                    continue;
                };
                if let Some(waiter) = waiter {
                    failures.push((
                        waiter,
                        if revoked {
                            Outcome::Unauthorized
                        } else {
                            Outcome::Cancelled
                        },
                    ));
                }
                if let Some(sender) =
                    connection.and_then(|connection| inner.connections.get(&connection))
                {
                    cancels.push((sender.clone(), cancel_message(call_id)));
                }
            }
            if revoked {
                for (connection, sender) in &inner.connections {
                    if inner
                        .sessions
                        .connection(*connection)
                        .is_some_and(|connection| connection.app == app)
                    {
                        closes.push(sender.clone());
                    }
                }
            }
        }
        for (waiter, outcome) in failures {
            let _ = waiter.send(outcome);
        }
        for (sender, message) in cancels {
            let _ = sender.try_send(ProviderCommand::Send(message));
        }
        for sender in closes {
            let _ = sender.try_send(ProviderCommand::Close);
        }
    }

    fn record_connection_event(
        &self,
        owner_app: AppId,
        name: String,
        was_approved: bool,
        is_approved: bool,
    ) {
        self.emit_event(WatchEventKind::Connection {
            owner_app,
            name,
            was_approved,
            is_approved,
        });
    }

    pub(crate) async fn record_registry_diff(
        &self,
        before: &[RegistrationSnapshot],
        after: &[RegistrationSnapshot],
    ) {
        let previous: BTreeMap<ProviderId, &RegistrationSnapshot> =
            before.iter().map(|entry| (entry.provider, entry)).collect();
        for entry in after {
            let old = previous.get(&entry.provider).copied();
            let changed = match old {
                None => true,
                Some(old) => {
                    old.status != entry.status
                        || old.digest != entry.digest
                        || old.name != entry.name
                        || old.app != entry.app
                }
            };
            if !changed {
                continue;
            }
            let was_approved = old.is_some_and(|old| old.status == ProviderStatus::Approved);
            let is_approved = entry.status == ProviderStatus::Approved;
            self.emit_event(WatchEventKind::Provider {
                owner_app: entry.app,
                name: entry.name.clone(),
                was_approved,
                is_approved,
            });
        }
    }

    pub(crate) async fn snapshot_registrations<S: Store + Send + 'static>(
        store: &SharedStore<S>,
    ) -> Result<Vec<RegistrationSnapshot>, Error> {
        let registrations = store
            .run(|s| s.transaction(|tx| tx.interpreter_registrations()))
            .await?;
        Ok(registrations
            .into_iter()
            .map(|registration| RegistrationSnapshot {
                provider: registration.provider,
                app: registration.app,
                name: registration.name.clone(),
                status: registration.status,
                digest: registration.manifest_digest().ok(),
            })
            .collect())
    }

    async fn note_connection_event<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        provider: ProviderId,
        was_connected: bool,
        is_connected: bool,
    ) {
        if was_connected == is_connected {
            return;
        }
        let registration = store
            .run(move |s| s.transaction(|tx| tx.interpreter_registration(provider)))
            .await
            .ok()
            .flatten();
        let Some(registration) = registration else {
            return;
        };
        let is_approved = registration.status == ProviderStatus::Approved;
        self.record_connection_event(
            registration.app,
            registration.name,
            was_connected,
            is_approved,
        );
    }

    pub async fn handle<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        operation: &str,
        body: Vec<u8>,
    ) -> Result<Json, Error> {
        match operation {
            "interpreter-list" => {
                if !body.is_empty() {
                    return Err(harmion_node::Error::InvalidRequest.into());
                }
                self.list(store, credential).await
            }
            "interpreter-describe" => {
                let request = wire::decode_describe_request(&body).map_err(invalid_codec)?;
                self.describe(store, credential, request).await
            }
            "interpreter-watch" => {
                let request = wire::decode_watch_request(&body).map_err(invalid_codec)?;
                self.watch(store, credential, request).await
            }
            "interpreter-register" => self.register(store, credential, &body).await,
            "interpreter-unregister" => self.unregister(store, credential, &body).await,
            "interpreter-call" => {
                let request = match wire::decode_call_request(&body) {
                    Ok(request) => request,
                    Err(harmion_protocol::CodecError::TooLarge) => {
                        return Err(harmion_node::Error::InterpreterInputTooLarge.into());
                    }
                    Err(_) => return Err(harmion_node::Error::InvalidRequest.into()),
                };
                self.call(store, credential, request).await
            }
            "interpreter-cancel" => {
                let request = wire::decode_cancel_request(&body).map_err(invalid_codec)?;
                let invocation_id = InvocationId(
                    harmion_protocol::unhex::<32>(&request.invocation_id)
                        .map_err(|_| harmion_node::Error::InvalidRequest)?,
                );
                self.cancel(store, credential, invocation_id).await
            }
            _ => Err(harmion_node::Error::InvalidRequest.into()),
        }
    }

    async fn list<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
    ) -> Result<Json, Error> {
        let auth = credential.clone();
        let caller = store
            .run(move |s| registry::caller(s, &auth, SystemHost.now_micros()))
            .await?;
        let (watch_epoch, sequence) = {
            let inner = self.lock()?;
            (
                inner.watch_epoch.clone(),
                inner.current_visible_sequence(caller.app, &caller.grants.call_patterns),
            )
        };
        let records = store
            .run(move |s| registry::list(s, &credential, SystemHost.now_micros()))
            .await?;
        let inner = self.lock()?;
        let providers = records
            .iter()
            .map(|record| {
                record
                    .summary(inner.sessions.is_connected(record.registration.provider))
                    .map_err(Error::Node)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(serde_json::to_value(ListResponse {
            watch_epoch,
            sequence: sequence.to_string(),
            providers,
        })
        .map_err(|_| harmion_node::Error::InvalidRequest)?)
    }

    async fn describe<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        request: wire::DescribeRequest,
    ) -> Result<Json, Error> {
        let registration = match (&request.provider_id, &request.name) {
            (Some(provider), None) => {
                let provider = *provider;
                let credential = credential.clone();
                store
                    .run(move |s| {
                        registry::describe(s, &credential, SystemHost.now_micros(), provider)
                    })
                    .await?
            }
            (None, Some(name)) => {
                let name = name.clone();
                store
                    .run(move |s| {
                        registry::describe_by_name(s, &credential, SystemHost.now_micros(), &name)
                    })
                    .await?
            }
            _ => return Err(harmion_node::Error::InvalidRequest.into()),
        };
        let connected = self
            .lock()?
            .sessions
            .is_connected(registration.registration.provider);
        Ok(serde_json::to_value(registration.describe(connected)?)
            .map_err(|_| harmion_node::Error::InvalidRequest)?)
    }

    async fn watch<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        request: wire::WatchRequest,
    ) -> Result<Json, Error> {
        let since = request
            .since_sequence
            .parse::<u64>()
            .map_err(|_| harmion_node::Error::InvalidRequest)?;
        let caller = store
            .run(move |s| registry::caller(s, &credential, SystemHost.now_micros()))
            .await?;
        let mut events = self.events.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(request.wait_ms);
        loop {
            let response = {
                let inner = self.lock()?;
                if inner.watch_epoch != request.watch_epoch {
                    Some(WatchResponse {
                        reset_required: true,
                        watch_epoch: inner.watch_epoch.clone(),
                        sequence: "0".to_owned(),
                        changed: true,
                    })
                } else {
                    let (sequence, changed) =
                        inner.visible_state(caller.app, &caller.grants.call_patterns, since);
                    if changed {
                        Some(WatchResponse {
                            reset_required: false,
                            watch_epoch: inner.watch_epoch.clone(),
                            sequence: sequence.to_string(),
                            changed: true,
                        })
                    } else if tokio::time::Instant::now() >= deadline {
                        Some(WatchResponse {
                            reset_required: false,
                            watch_epoch: inner.watch_epoch.clone(),
                            sequence: sequence.to_string(),
                            changed: false,
                        })
                    } else {
                        None
                    }
                }
            };
            if let Some(response) = response {
                return serde_json::to_value(response)
                    .map_err(|_| harmion_node::Error::InvalidRequest.into());
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, events.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return Err(harmion_node::Error::InvalidRequest.into()),
                Err(_) => {
                    let response = {
                        let inner = self.lock()?;
                        if inner.watch_epoch != request.watch_epoch {
                            WatchResponse {
                                reset_required: true,
                                watch_epoch: inner.watch_epoch.clone(),
                                sequence: "0".to_owned(),
                                changed: true,
                            }
                        } else {
                            let (sequence, changed) = inner.visible_state(
                                caller.app,
                                &caller.grants.call_patterns,
                                since,
                            );
                            WatchResponse {
                                reset_required: false,
                                watch_epoch: inner.watch_epoch.clone(),
                                sequence: sequence.to_string(),
                                changed,
                            }
                        }
                    };
                    return serde_json::to_value(response)
                        .map_err(|_| harmion_node::Error::InvalidRequest.into());
                }
            }
        }
    }

    async fn register<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        body: &[u8],
    ) -> Result<Json, Error> {
        let (manifest, _) = wire::decode_manifest(body).map_err(invalid_codec)?;
        let before = Self::snapshot_registrations(store).await?;
        let outcome = store
            .run(move |s| registry::register(s, &mut SystemHost, &credential, manifest))
            .await?;
        let after = Self::snapshot_registrations(store).await?;
        self.record_registry_diff(&before, &after).await;
        self.apply_detach_targets(store, &outcome.detached).await;
        let digest = outcome.registration.manifest_digest()?;
        Ok(serde_json::to_value(RegisterResponse {
            provider_id: outcome.registration.provider,
            name: outcome.registration.name,
            contract_version: outcome.registration.contract_version,
            manifest_digest: digest,
            status: outcome.registration.status,
        })
        .map_err(|_| harmion_node::Error::InvalidRequest)?)
    }

    async fn unregister<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        body: &[u8],
    ) -> Result<Json, Error> {
        let request: UnregisterRequest = decode_strict(body)?;
        let before = Self::snapshot_registrations(store).await?;
        let outcome = store
            .run(move |s| {
                registry::unregister(s, &credential, SystemHost.now_micros(), request.provider_id)
            })
            .await?;
        let after = Self::snapshot_registrations(store).await?;
        self.record_registry_diff(&before, &after).await;
        self.apply_detach_targets(store, &outcome.detached).await;
        Ok(serde_json::to_value(UnregisterResponse {
            unregistered: true,
            provider_id: outcome.registration.provider,
        })
        .map_err(|_| harmion_node::Error::InvalidRequest)?)
    }

    /// Management-plane interpreter operations. Runs as the owner principal.
    pub async fn manage<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        operation: &str,
        body: Vec<u8>,
    ) -> Result<Json, Error> {
        let actor = Actor::Owner;
        match operation {
            "interpreter-list" if body.is_empty() => {
                let records = store
                    .run(move |s| registry::list(s, actor, SystemHost.now_micros()))
                    .await?;
                let inner = self.lock()?;
                let mut providers = Vec::with_capacity(records.len());
                let mut tombstones = BTreeSet::new();
                for record in &records {
                    let connected = inner.sessions.is_connected(record.registration.provider);
                    let mut value = serde_json::to_value(record.summary(connected)?)
                        .map_err(|_| harmion_node::Error::InvalidRequest)?;
                    let revoked = record.registration.status == ProviderStatus::Revoked;
                    if revoked {
                        tombstones.insert(record.registration.name.clone());
                    }
                    if let Some(object) = value.as_object_mut() {
                        object.insert("tombstone".into(), json!(revoked));
                    }
                    providers.push(value);
                }
                Ok(json!({
                    "providers": providers,
                    "tombstones": tombstones.into_iter().collect::<Vec<_>>(),
                }))
            }
            "interpreter-describe" => {
                let registration = if let Ok(request) = wire::decode_describe_request(&body) {
                    match (&request.provider_id, &request.name) {
                        (Some(provider), None) => {
                            let provider = *provider;
                            store
                                .run(move |s| {
                                    registry::describe(
                                        s,
                                        Actor::Owner,
                                        SystemHost.now_micros(),
                                        provider,
                                    )
                                })
                                .await?
                        }
                        (None, Some(name)) => {
                            let name = name.clone();
                            let records = store
                                .run(move |s| {
                                    registry::list(s, Actor::Owner, SystemHost.now_micros())
                                })
                                .await?;
                            let mut matches: Vec<_> = records
                                .into_iter()
                                .filter(|record| record.registration.name == name)
                                .collect();
                            matches
                                .iter()
                                .find(|record| {
                                    record.registration.status == ProviderStatus::Approved
                                })
                                .cloned()
                                .or_else(|| {
                                    matches
                                        .drain(..)
                                        .max_by_key(|record| record.registration.created_at)
                                })
                                .ok_or(harmion_node::Error::NotFound)?
                        }
                        _ => return Err(harmion_node::Error::InvalidRequest.into()),
                    }
                } else if body.len() == 32 {
                    let bytes: [u8; 32] = body
                        .as_slice()
                        .try_into()
                        .map_err(|_| harmion_node::Error::InvalidRequest)?;
                    let provider = ProviderId(bytes);
                    store
                        .run(move |s| {
                            registry::describe(s, Actor::Owner, SystemHost.now_micros(), provider)
                        })
                        .await?
                } else {
                    return Err(harmion_node::Error::InvalidRequest.into());
                };
                let connected = self
                    .lock()?
                    .sessions
                    .is_connected(registration.registration.provider);
                let mut value = serde_json::to_value(registration.describe(connected)?)
                    .map_err(|_| harmion_node::Error::InvalidRequest)?;
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "tombstone".into(),
                        json!(registration.registration.status == ProviderStatus::Revoked),
                    );
                }
                Ok(value)
            }
            "interpreter-approve" => {
                let request: wire::InterpreterApproveRequest = decode_strict(&body)?;
                wire::validate_interpreter_approve_request(&request).map_err(invalid_codec)?;
                let before = Self::snapshot_registrations(store).await?;
                let provider = request.provider_id;
                let expected = request.expected_manifest_digest;
                let replace = request.replace;
                let outcome = store
                    .run(move |s| {
                        registry::approve(
                            s,
                            &mut SystemHost,
                            Actor::Owner,
                            provider,
                            &expected,
                            replace,
                        )
                    })
                    .await?;
                let after = Self::snapshot_registrations(store).await?;
                self.record_registry_diff(&before, &after).await;
                self.apply_detach_targets(store, &outcome.detached).await;
                Ok(json!({
                    "provider_id": outcome.registration.provider,
                    "name": outcome.registration.name,
                    "status": outcome.registration.status.as_str(),
                    "approved": true,
                }))
            }
            "interpreter-revoke" => {
                let request: wire::InterpreterRevokeRequest = decode_strict(&body)?;
                let before = Self::snapshot_registrations(store).await?;
                let provider = request.provider_id;
                let outcome = store
                    .run(move |s| registry::revoke(s, &mut SystemHost, Actor::Owner, provider))
                    .await?;
                let after = Self::snapshot_registrations(store).await?;
                self.record_registry_diff(&before, &after).await;
                self.apply_detach_targets(store, &outcome.detached).await;
                Ok(json!({
                    "provider_id": outcome.registration.provider,
                    "name": outcome.registration.name,
                    "status": outcome.registration.status.as_str(),
                    "revoked": true,
                }))
            }
            _ => Err(harmion_node::Error::InvalidRequest.into()),
        }
    }

    async fn call<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        request: CallRequest,
    ) -> Result<Json, Error> {
        let prepared = store
            .run(move |s| invocation::prepare_call(s, &mut SystemHost, &credential, &request))
            .await?;
        self.dispatch(store, prepared).await
    }

    async fn dispatch<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        prepared: PreparedCall,
    ) -> Result<Json, Error> {
        let PreparedCall {
            caller,
            owner_app_id,
            invocation_id,
            call_id,
            provider,
            provider_name,
            manifest_digest,
            contract_version,
            input,
            no_cache,
            timeout_ms,
            max_concurrency,
        } = prepared;
        let invoke = wire::rpc_request(
            &serde_json::to_value(call_id).map_err(invalid_json)?,
            wire::RPC_INVOKE,
            serde_json::to_value(InvokeParams {
                call_id,
                provider_id: provider,
                manifest_digest: manifest_digest.clone(),
                name: provider_name.clone(),
                contract_version,
                input,
                no_cache,
                deadline_ms: timeout_ms,
            })
            .map_err(invalid_json)?,
        );
        if serde_json::to_vec(&invoke).map_err(invalid_json)?.len() > wire::MAX_WS_FRAME_BYTES {
            return Err(harmion_node::Error::InterpreterInputTooLarge.into());
        }
        let now = SystemHost.now_micros();
        let deadline = now.saturating_add((timeout_ms as i64).saturating_mul(1_000));
        let (sender, waiter) = {
            let mut inner = self.lock()?;
            let session = inner
                .sessions
                .active_session(provider)
                .cloned()
                .ok_or(harmion_node::Error::InterpreterUnavailable)?;
            if session.manifest_digest != manifest_digest {
                return Err(harmion_node::Error::InterpreterUnavailable.into());
            }
            let sender = inner
                .connections
                .get(&session.connection)
                .cloned()
                .ok_or(harmion_node::Error::InterpreterUnavailable)?;
            inner
                .invocations
                .begin(
                    ActiveInvocation {
                        call_id,
                        invocation_id,
                        app: caller,
                        provider,
                        generation: session.generation,
                        manifest_digest: manifest_digest.clone(),
                        started_at: now,
                        deadline,
                    },
                    max_concurrency,
                )
                .map_err(|error| Error::Node(harmion_node::Error::from(error)))?;
            *inner
                .generation_calls
                .entry(session.generation)
                .or_insert(0) += 1;
            let (tx, rx) = oneshot::channel();
            inner.waiters.insert(call_id, tx);
            (sender, rx)
        };
        let audit = InterpreterAudit {
            at: now,
            caller_app_id: caller,
            provider_id: provider,
            name: provider_name,
            owner_app_id,
            manifest_digest,
            invocation_id,
            status: String::new(),
            duration_ms: 0,
        };
        let mut guard = CallGuard {
            service: self,
            store: store.clone(),
            call_id,
            audit,
            started_at: now,
            armed: true,
        };
        let send_deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        let sent =
            tokio::time::timeout_at(send_deadline, sender.send(ProviderCommand::Send(invoke)))
                .await;
        if !matches!(sent, Ok(Ok(()))) {
            self.abort_local(call_id);
            guard.armed = false;
            guard.record("unavailable").await;
            return Err(harmion_node::Error::InterpreterUnavailable.into());
        }
        let wait_deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        let mut waiter = waiter;
        let outcome = match tokio::time::timeout_at(wait_deadline, &mut waiter).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Outcome::Unavailable,
            Err(_) => {
                if self.expire_local(call_id)? {
                    guard.armed = false;
                    guard.record("timeout").await;
                    return Err(harmion_node::Error::InterpreterTimeout.into());
                }
                match waiter.await {
                    Ok(outcome) => outcome,
                    Err(_) => Outcome::Unavailable,
                }
            }
        };
        guard.armed = false;
        let (result, status) = match outcome {
            Outcome::Success(outcome) => {
                let response = CallResponse {
                    invocation_id: invocation_id.to_string(),
                    provider_id: provider.to_string(),
                    manifest_digest: guard.audit.manifest_digest.clone(),
                    outcome,
                };
                let oversized = serde_json::to_vec(&response)
                    .map(|bytes| bytes.len() > wire::MAX_RESPONSE_BYTES)
                    .unwrap_or(true);
                if oversized {
                    (
                        Err(Error::Node(harmion_node::Error::InterpreterInvalidResponse)),
                        "invalid_response",
                    )
                } else {
                    let status = response.status();
                    (
                        serde_json::to_value(response)
                            .map_err(|_| Error::Node(harmion_node::Error::InvalidRequest)),
                        status,
                    )
                }
            }
            Outcome::Unavailable => (
                Err(Error::Node(harmion_node::Error::InterpreterUnavailable)),
                "unavailable",
            ),
            Outcome::Cancelled => (
                Err(Error::Node(harmion_node::Error::InterpreterCancelled)),
                "cancelled",
            ),
            Outcome::Unauthorized => (
                Err(Error::Node(harmion_node::Error::Unauthenticated)),
                "unauthorized",
            ),
            Outcome::InvalidResponse => (
                Err(Error::Node(harmion_node::Error::InterpreterInvalidResponse)),
                "invalid_response",
            ),
            Outcome::BufferExhausted => (
                Err(Error::Node(harmion_node::Error::InterpreterBufferExhausted)),
                "buffer_exhausted",
            ),
        };
        guard.record(status).await;
        result
    }

    async fn cancel<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        credential: Credential,
        invocation_id: InvocationId,
    ) -> Result<Json, Error> {
        let caller = store
            .run(move |s| registry::caller(s, &credential, SystemHost.now_micros()))
            .await?;
        let (waiter, cancel_message) = {
            let mut inner = self.lock()?;
            let active = match inner.invocations.cancel(invocation_id, caller.app) {
                invocation::CancelOutcome::Canceled(active) => active,
                invocation::CancelOutcome::NotFound => {
                    return Err(harmion_node::Error::NotFound.into());
                }
                invocation::CancelOutcome::Forbidden => {
                    return Err(harmion_node::Error::Forbidden.into());
                }
            };
            let connection = inner
                .sessions
                .session(active.generation)
                .map(|session| session.connection);
            inner.assemblies.remove(&active.call_id);
            inner.decrement_generation(active.generation);
            let waiter = inner.waiters.remove(&active.call_id);
            let cancel_message = connection.and_then(|connection| {
                inner
                    .connections
                    .get(&connection)
                    .map(|sender| (sender.clone(), cancel_message(active.call_id)))
            });
            (waiter, cancel_message)
        };
        if let Some(waiter) = waiter {
            let _ = waiter.send(Outcome::Cancelled);
        }
        if let Some((sender, message)) = cancel_message {
            let _ = sender.try_send(ProviderCommand::Send(message));
        }
        Ok(
            serde_json::to_value(wire::CancelResponse { cancelled: true })
                .map_err(|_| harmion_node::Error::InvalidRequest)?,
        )
    }

    fn expire_local(&self, call_id: CallId) -> Result<bool, Error> {
        let cancel = {
            let mut inner = self.lock()?;
            let Some(active) = inner.invocations.get(call_id).cloned() else {
                return Ok(false);
            };
            let connection = inner
                .sessions
                .session(active.generation)
                .map(|session| session.connection);
            let Some(_) = inner.take_call(call_id) else {
                return Ok(false);
            };
            connection.and_then(|connection| {
                inner
                    .connections
                    .get(&connection)
                    .map(|sender| (sender.clone(), cancel_message(active.call_id)))
            })
        };
        if let Some((sender, message)) = cancel {
            let _ = sender.try_send(ProviderCommand::Send(message));
        }
        Ok(true)
    }

    fn abort_local(&self, call_id: CallId) {
        let Ok(mut inner) = self.lock() else { return };
        let Some(active) = inner.invocations.get(call_id).cloned() else {
            return;
        };
        let connection = inner
            .sessions
            .session(active.generation)
            .map(|session| session.connection);
        let _ = inner.take_call(call_id);
        if let Some(sender) = connection.and_then(|connection| inner.connections.get(&connection)) {
            let _ = sender.try_send(ProviderCommand::Send(cancel_message(active.call_id)));
        }
    }

    /// Apply node-produced `interpreter.detached` transitions, terminate or
    /// drain in-flight calls, and notify the affected Provider connections.
    pub(crate) async fn apply_detach_targets<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        targets: &[DetachTarget],
    ) {
        if targets.is_empty() {
            return;
        }
        let mut notifications: Vec<(ConnectionId, Json)> = Vec::new();
        let mut failed: Vec<oneshot::Sender<Outcome>> = Vec::new();
        let mut connection_changes: Vec<(ProviderId, bool, bool)> = Vec::new();
        {
            let Ok(mut inner) = self.lock() else { return };
            for target in targets {
                let before_connected = inner.sessions.is_connected(target.provider);
                let detached = inner.sessions.apply_detach(
                    target.provider,
                    Some(&target.manifest_digest),
                    target.reason,
                    target.draining,
                );
                for event in detached {
                    notifications.push((event.connection, detached_notification(&event)));
                    if !event.draining {
                        failed.extend(inner.fail_generation(event.session.generation));
                    } else {
                        let count = inner
                            .generation_calls
                            .get(&event.session.generation)
                            .copied()
                            .unwrap_or(0);
                        if count == 0 {
                            inner.sessions.finish_generation(event.session.generation);
                        }
                    }
                }
                let after_connected = inner.sessions.is_connected(target.provider);
                if before_connected != after_connected {
                    connection_changes.push((target.provider, before_connected, after_connected));
                }
            }
        }
        self.enqueue_notifications(&notifications);
        for waiter in failed {
            let _ = waiter.send(Outcome::Unavailable);
        }
        for (provider, was_connected, is_connected) in connection_changes {
            self.note_connection_event(store, provider, was_connected, is_connected)
                .await;
        }
    }

    fn enqueue_notifications(&self, notifications: &[(ConnectionId, Json)]) {
        if notifications.is_empty() {
            return;
        }
        let Ok(inner) = self.lock() else { return };
        for (connection, value) in notifications {
            if let Some(sender) = inner.connections.get(connection) {
                let _ = sender.try_send(ProviderCommand::Send(value.clone()));
            }
        }
    }

    /// Serve one authenticated Provider WebSocket connection until it closes,
    /// is replaced, or fails the Pong heartbeat.
    pub async fn serve_provider<S: Store + Send + 'static>(
        self: Arc<Self>,
        store: SharedStore<S>,
        app: AppId,
        upgrade: Upgraded,
    ) -> Result<(), Error> {
        let mut ws = WsConnection::accept(upgrade).await.map_err(ws_error)?;
        let now = SystemHost.now_micros();
        let (connection, mut rx) = {
            let mut inner = self.lock()?;
            let connection = inner.sessions.open_connection(app, now);
            let (tx, rx) = mpsc::channel(PROVIDER_QUEUE_DEPTH);
            inner.connections.insert(connection.id, tx);
            (connection, rx)
        };
        let ping_interval = self.ping_interval();
        let pong_timeout = self.pong_timeout();
        let mut heartbeat = tokio::time::interval(ping_interval);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        heartbeat.tick().await;
        let mut pong_deadline: Option<tokio::time::Instant> = None;
        let close: (u16, String);
        let mut result: Result<(), Error> = Ok(());
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    if pong_deadline.is_none() {
                        if ws.send_ping().await.is_err() {
                            close = (1001, "write failed".to_owned());
                            break;
                        }
                        pong_deadline = Some(tokio::time::Instant::now() + pong_timeout);
                    }
                }
                _ = async {
                    match pong_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    close = (1001, "pong timeout".to_owned());
                    break;
                }
                incoming = ws.read_message() => {
                    match incoming {
                        Ok(WsMessage::Text(text)) => {
                            match self.handle_provider_text(
                                &mut ws,
                                &store,
                                connection.id,
                                app,
                                &text,
                            ).await {
                                Ok(true) => {}
                                Ok(false) => {
                                    close = (1000, "closed".to_owned());
                                    break;
                                }
                                Err(error) => {
                                    result = Err(error);
                                    close = (1002, "protocol error".to_owned());
                                    break;
                                }
                            }
                        }
                        Ok(WsMessage::Pong) => {
                            pong_deadline = None;
                        }
                        Ok(WsMessage::Binary(_)) => {
                            close = (1003, "text messages required".to_owned());
                            break;
                        }
                        Ok(WsMessage::Close(..)) => {
                            close = (1000, String::new());
                            break;
                        }
                        Err(WsError::TooLarge) => {
                            close = (1009, "message too large".to_owned());
                            break;
                        }
                        Err(WsError::InvalidUtf8) => {
                            close = (1007, "invalid UTF-8".to_owned());
                            break;
                        }
                        Err(WsError::Protocol(_)) => {
                            close = (1002, "protocol error".to_owned());
                            break;
                        }
                        Err(_) => {
                            close = (1001, "closed".to_owned());
                            break;
                        }
                    }
                }
                outgoing = rx.recv() => {
                    match outgoing {
                        Some(ProviderCommand::Send(value)) => {
                            if send_json(&mut ws, &value).await.is_err() {
                                close = (1001, "write failed".to_owned());
                                break;
                            }
                        }
                        Some(ProviderCommand::Close) | None => {
                            close = (1000, "closed".to_owned());
                            break;
                        }
                    }
                }
            }
        }
        let connection_events = self.close_provider_connection(connection.id);
        for (provider, was_connected, is_connected) in connection_events {
            self.note_connection_event(&store, provider, was_connected, is_connected)
                .await;
        }
        let _ = ws.send_close(close.0, &close.1).await;
        result
    }

    fn close_provider_connection(&self, connection: ConnectionId) -> Vec<(ProviderId, bool, bool)> {
        let mut events = Vec::new();
        let mut waiters = Vec::new();
        {
            let Ok(mut inner) = self.lock() else {
                return events;
            };
            let affected: BTreeSet<ProviderId> = inner
                .sessions
                .sessions_for_connection(connection)
                .into_iter()
                .map(|session| session.provider)
                .collect();
            let before: BTreeMap<ProviderId, bool> = affected
                .iter()
                .map(|provider| (*provider, inner.sessions.is_connected(*provider)))
                .collect();
            let removed = inner.sessions.close_connection(connection);
            inner.connections.remove(&connection);
            for session in removed {
                waiters.extend(inner.fail_generation(session.generation));
            }
            for provider in affected {
                let was_connected = before.get(&provider).copied().unwrap_or(false);
                let is_connected = inner.sessions.is_connected(provider);
                if was_connected != is_connected {
                    events.push((provider, was_connected, is_connected));
                }
            }
        }
        for waiter in waiters {
            let _ = waiter.send(Outcome::Unavailable);
        }
        events
    }

    async fn authorize_attach<S: Store + Send + 'static>(
        &self,
        store: &SharedStore<S>,
        app: AppId,
        now: i64,
        provider: ProviderId,
        digest: &str,
    ) -> Result<Registration, Error> {
        let digest = digest.to_owned();
        store
            .run(move |s| {
                s.transaction(|tx| {
                    let registration = tx
                        .interpreter_registration(provider)?
                        .ok_or(harmion_node::Error::NotFound)?;
                    if registration.app != app {
                        return Err(harmion_node::Error::InterpreterProviderMismatch);
                    }
                    if registration.status != ProviderStatus::Approved {
                        return Err(harmion_node::Error::InterpreterNotApproved);
                    }
                    let app_record = tx.app_by_id(app)?.ok_or(harmion_node::Error::Forbidden)?;
                    let manifest = registration.decoded()?;
                    if app_record.revoked
                        || now >= app_record.expires_at
                        || !app_record.grants.can_provide_name(&registration.name)
                        || !app_record.grants.reads_within_read(&manifest.reads)
                    {
                        return Err(harmion_node::Error::Forbidden);
                    }
                    if registration.manifest_digest()? != digest {
                        return Err(harmion_node::Error::InterpreterMismatch);
                    }
                    Ok(registration)
                })
            })
            .await
    }

    /// Returns false when the connection must close.
    async fn handle_provider_text<S: Store + Send + 'static>(
        &self,
        ws: &mut WsConnection,
        store: &SharedStore<S>,
        connection: ConnectionId,
        app: AppId,
        text: &str,
    ) -> Result<bool, Error> {
        let message = match wire::decode_rpc(text.as_bytes()) {
            Ok(message) => message,
            Err(_) => {
                let _ = ws.send_close(1002, "invalid JSON-RPC").await;
                return Ok(false);
            }
        };
        match message {
            RpcMessage::Request { id, method, params } => match method.as_str() {
                wire::RPC_ATTACH => {
                    let params = match wire::decode_attach_params(params) {
                        Ok(params) => params,
                        Err(_) => {
                            let error = wire::rpc_error(
                                &id,
                                wire::RPC_INVALID_PARAMS,
                                "invalid attach parameters",
                            );
                            let _ = send_json(ws, &error).await;
                            return Ok(true);
                        }
                    };
                    let now = SystemHost.now_micros();
                    let registration = match self
                        .authorize_attach(
                            store,
                            app,
                            now,
                            params.provider_id,
                            &params.manifest_digest,
                        )
                        .await
                    {
                        Ok(registration) => registration,
                        Err(error) => {
                            let (code, message) = match error {
                                Error::Node(harmion_node::Error::InterpreterProviderMismatch) => {
                                    (wire::RPC_PROVIDER_MISMATCH, "provider mismatch")
                                }
                                Error::Node(harmion_node::Error::InterpreterMismatch) => {
                                    (wire::RPC_DIGEST_MISMATCH, "manifest digest mismatch")
                                }
                                Error::Node(
                                    harmion_node::Error::InterpreterNotApproved
                                    | harmion_node::Error::NotFound
                                    | harmion_node::Error::Forbidden,
                                ) => (wire::RPC_NOT_APPROVED, "not approved"),
                                _ => (wire::RPC_INTERNAL_ERROR, "attach failed"),
                            };
                            let error = wire::rpc_error(&id, code, message);
                            let _ = send_json(ws, &error).await;
                            return Ok(true);
                        }
                    };
                    let attach_result = {
                        let mut inner = self.lock()?;
                        let was_connected = inner.sessions.is_connected(params.provider_id);
                        let result = inner.sessions.attach(
                            connection,
                            params.provider_id,
                            &params.manifest_digest,
                            now,
                        );
                        if let Ok(attached) = &result {
                            for event in &attached.detached {
                                if event.draining {
                                    let count = inner
                                        .generation_calls
                                        .get(&event.session.generation)
                                        .copied()
                                        .unwrap_or(0);
                                    if count == 0 {
                                        inner.sessions.finish_generation(event.session.generation);
                                    }
                                }
                            }
                        }
                        (result, was_connected)
                    };
                    let (attached, was_connected) = match attach_result {
                        (Ok(attached), was_connected) => (attached, was_connected),
                        (Err(AttachError::AlreadyAttached), _) => {
                            let error = wire::rpc_error(
                                &id,
                                wire::RPC_ALREADY_ATTACHED,
                                "already attached",
                            );
                            let _ = send_json(ws, &error).await;
                            return Ok(true);
                        }
                        (Err(AttachError::UnknownConnection), _) => {
                            return Ok(false);
                        }
                    };
                    let detached = attached.detached;
                    let attached = attached.session;
                    let result = wire::rpc_result(
                        &id,
                        serde_json::to_value(AttachResult {
                            attached: true,
                            provider_id: params.provider_id,
                            manifest_digest: params.manifest_digest.clone(),
                            name: registration.name.clone(),
                        })
                        .map_err(invalid_json)?,
                    );
                    if send_json(ws, &result).await.is_err() {
                        return Ok(false);
                    }
                    let notifications: Vec<(ConnectionId, Json)> = detached
                        .iter()
                        .map(|event| (event.connection, detached_notification(event)))
                        .collect();
                    self.enqueue_notifications(&notifications);
                    if !was_connected && attached.connection == connection {
                        self.record_connection_event(
                            registration.app,
                            registration.name.clone(),
                            false,
                            true,
                        );
                    }
                    Ok(true)
                }
                wire::RPC_DETACH => {
                    let params = match wire::decode_detach_params(params) {
                        Ok(params) => params,
                        Err(_) => {
                            let error = wire::rpc_error(
                                &id,
                                wire::RPC_INVALID_PARAMS,
                                "invalid detach parameters",
                            );
                            let _ = send_json(ws, &error).await;
                            return Ok(true);
                        }
                    };
                    let (waiters, was_connected, is_connected) = {
                        let mut inner = self.lock()?;
                        let was_connected = inner.sessions.is_connected(params.provider_id);
                        let removed = inner.sessions.detach(connection, params.provider_id);
                        let mut waiters = Vec::new();
                        for session in &removed {
                            waiters.extend(inner.fail_generation(session.generation));
                        }
                        let is_connected = inner.sessions.is_connected(params.provider_id);
                        (waiters, was_connected, is_connected)
                    };
                    for waiter in waiters {
                        let _ = waiter.send(Outcome::Unavailable);
                    }
                    let result = wire::rpc_result(
                        &id,
                        serde_json::to_value(wire::DetachResult {
                            detached: true,
                            provider_id: params.provider_id,
                        })
                        .map_err(invalid_json)?,
                    );
                    if send_json(ws, &result).await.is_err() {
                        return Ok(false);
                    }
                    self.note_connection_event(
                        store,
                        params.provider_id,
                        was_connected,
                        is_connected,
                    )
                    .await;
                    Ok(true)
                }
                _ => {
                    let error =
                        wire::rpc_error(&id, wire::RPC_METHOD_NOT_FOUND, "method not found");
                    let _ = send_json(ws, &error).await;
                    Ok(true)
                }
            },
            RpcMessage::Response { id, result } => {
                let Some(call_id) = decode_call_id(&id) else {
                    let _ = ws.send_close(1002, "invalid call id").await;
                    return Ok(false);
                };
                match result {
                    Ok(value) => {
                        if value
                            .as_object()
                            .is_some_and(|object| object.contains_key("chunked"))
                        {
                            self.finish_chunked(connection, call_id, value);
                        } else {
                            let outcome = match wire::decode_provider_result(value) {
                                Ok(outcome) => Outcome::Success(outcome),
                                Err(_) => Outcome::InvalidResponse,
                            };
                            self.complete_call(connection, call_id, outcome);
                        }
                    }
                    Err(_) => {
                        self.complete_call(connection, call_id, Outcome::InvalidResponse);
                    }
                }
                Ok(true)
            }
            RpcMessage::Notification { method, params } => {
                match method.as_str() {
                    wire::RPC_RESULT_START => {
                        self.handle_result_start(connection, params);
                    }
                    wire::RPC_RESULT_CHUNK => {
                        self.handle_result_chunk(connection, params);
                    }
                    _ => {}
                }
                Ok(true)
            }
        }
    }

    fn active_for_connection(
        &self,
        inner: &Inner,
        connection: ConnectionId,
        call_id: CallId,
    ) -> Option<ActiveInvocation> {
        let active = inner.invocations.get(call_id)?.clone();
        let session = inner.sessions.session(active.generation)?;
        if session.connection != connection || session.provider != active.provider {
            return None;
        }
        if !inner.sessions.accepts_response(active.generation) {
            return None;
        }
        Some(active)
    }

    fn handle_result_start(&self, connection: ConnectionId, params: Json) {
        let params: ResultStartParams = match serde_json::from_value(params) {
            Ok(params) => params,
            Err(_) => return,
        };
        let call_id = params.call_id;
        let mut failed: Option<oneshot::Sender<Outcome>> = None;
        let mut buffer_exhausted = false;
        let mut cancel: Option<(mpsc::Sender<ProviderCommand>, Json)> = None;
        {
            let Ok(mut inner) = self.lock() else { return };
            let Some(active) = self.active_for_connection(&inner, connection, call_id) else {
                return;
            };
            if wire::validate_result_start(&params).is_err()
                || inner.assemblies.contains_key(&call_id)
            {
                if let Some((_, waiter)) = inner.take_call(call_id) {
                    failed = waiter;
                }
            } else {
                match self.budget.try_reserve(params.total_bytes as usize) {
                    Some(reservation) => {
                        inner.assemblies.insert(
                            call_id,
                            Assembly {
                                total_bytes: params.total_bytes,
                                chunks: params.chunks,
                                payloads: Vec::new(),
                                received_bytes: 0,
                                _reservation: reservation,
                            },
                        );
                    }
                    None => {
                        buffer_exhausted = true;
                        let connection = inner
                            .sessions
                            .session(active.generation)
                            .map(|session| session.connection);
                        if let Some((_, waiter)) = inner.take_call(call_id) {
                            failed = waiter;
                        }
                        if let Some(sender) =
                            connection.and_then(|connection| inner.connections.get(&connection))
                        {
                            cancel = Some((sender.clone(), cancel_message(call_id)));
                        }
                    }
                }
            }
        }
        if let Some((sender, message)) = cancel {
            let _ = sender.try_send(ProviderCommand::Send(message));
        }
        if let Some(waiter) = failed {
            let outcome = if buffer_exhausted {
                Outcome::BufferExhausted
            } else {
                Outcome::InvalidResponse
            };
            let _ = waiter.send(outcome);
        }
    }

    fn handle_result_chunk(&self, connection: ConnectionId, params: Json) {
        let params: ResultChunkParams = match serde_json::from_value(params) {
            Ok(params) => params,
            Err(_) => return,
        };
        let call_id = params.call_id;
        let mut failed: Option<oneshot::Sender<Outcome>> = None;
        {
            let Ok(mut inner) = self.lock() else { return };
            if self
                .active_for_connection(&inner, connection, call_id)
                .is_none()
            {
                return;
            }
            let invalid = wire::validate_result_chunk(&params).is_err()
                || inner.assemblies.get(&call_id).is_none_or(|assembly| {
                    params.seq != assembly.payloads.len() as u64
                        || assembly.payloads.len() as u64 >= assembly.chunks
                        || assembly
                            .received_bytes
                            .checked_add(params.payload.len() as u64)
                            .is_none_or(|total| total > assembly.total_bytes)
                });
            if invalid {
                if let Some((_, waiter)) = inner.take_call(call_id) {
                    failed = waiter;
                }
            } else if let Some(assembly) = inner.assemblies.get_mut(&call_id) {
                assembly.received_bytes += params.payload.len() as u64;
                assembly.payloads.push(params.payload);
            }
        }
        if let Some(waiter) = failed {
            let _ = waiter.send(Outcome::InvalidResponse);
        }
    }

    fn finish_chunked(&self, connection: ConnectionId, call_id: CallId, value: Json) {
        let result: ChunkedResult = match serde_json::from_value(value) {
            Ok(result) => result,
            Err(_) => {
                self.fail_call(connection, call_id, Outcome::InvalidResponse);
                return;
            }
        };
        let mut outcome = Outcome::InvalidResponse;
        let mut waiter: Option<oneshot::Sender<Outcome>> = None;
        {
            let Ok(mut inner) = self.lock() else { return };
            if self
                .active_for_connection(&inner, connection, call_id)
                .is_none()
            {
                return;
            }
            if wire::validate_chunked_result(&result).is_err() {
                if let Some((_, sender)) = inner.take_call(call_id) {
                    waiter = sender;
                }
            } else {
                let valid = inner.assemblies.get(&call_id).is_some_and(|assembly| {
                    assembly.payloads.len() as u64 == assembly.chunks
                        && assembly.received_bytes == assembly.total_bytes
                        && assembly.total_bytes == result.total_bytes
                });
                if !valid {
                    if let Some((_, sender)) = inner.take_call(call_id) {
                        waiter = sender;
                    }
                } else if let Some(assembly) = inner.assemblies.get(&call_id) {
                    let joined = assembly.payloads.concat();
                    let digest = harmion_protocol::hex(&harmion_protocol::owner::args_hash(
                        joined.as_bytes(),
                    ));
                    let decoded = if digest == result.sha256 {
                        serde_json::from_str::<Json>(&joined)
                            .ok()
                            .and_then(|value| wire::decode_provider_result(value).ok())
                    } else {
                        None
                    };
                    if let Some(decoded) = decoded {
                        outcome = Outcome::Success(decoded);
                        if let Some((_, sender)) = inner.take_call(call_id) {
                            waiter = sender;
                        }
                    } else if let Some((_, sender)) = inner.take_call(call_id) {
                        waiter = sender;
                    }
                }
            }
        }
        if let Some(waiter) = waiter {
            let _ = waiter.send(outcome);
        }
    }

    fn fail_call(&self, connection: ConnectionId, call_id: CallId, outcome: Outcome) {
        let waiter = {
            let Ok(mut inner) = self.lock() else { return };
            if self
                .active_for_connection(&inner, connection, call_id)
                .is_none()
            {
                return;
            }
            inner.take_call(call_id).and_then(|(_, waiter)| waiter)
        };
        if let Some(waiter) = waiter {
            let _ = waiter.send(outcome);
        }
    }

    fn complete_call(&self, connection: ConnectionId, call_id: CallId, outcome: Outcome) {
        let (waiter, outcome) = {
            let Ok(mut inner) = self.lock() else { return };
            if self
                .active_for_connection(&inner, connection, call_id)
                .is_none()
            {
                return;
            }
            // A single-frame result after `interpreter.result.start` violates
            // the chunked response protocol.
            let outcome = if inner.assemblies.contains_key(&call_id) {
                Outcome::InvalidResponse
            } else {
                outcome
            };
            (
                inner.take_call(call_id).and_then(|(_, waiter)| waiter),
                outcome,
            )
        };
        if let Some(waiter) = waiter {
            let _ = waiter.send(outcome);
        }
    }
}

fn detached_notification(event: &DetachedSession) -> Json {
    let params = DetachedParams {
        provider_id: event.session.provider,
        manifest_digest: event.session.manifest_digest.clone(),
        reason: event.reason,
        draining: event.draining,
    };
    wire::rpc_notification(
        wire::RPC_DETACHED,
        serde_json::to_value(params).unwrap_or(Json::Null),
    )
}

fn env_millis(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
}

fn cancel_message(call_id: CallId) -> Json {
    wire::rpc_notification(
        wire::RPC_CANCEL,
        serde_json::to_value(wire::CancelNotification { call_id }).unwrap_or(Json::Null),
    )
}

fn decode_call_id(id: &Json) -> Option<CallId> {
    let text = id.as_str()?;
    let bytes = harmion_protocol::unhex::<32>(text).ok()?;
    Some(CallId(bytes))
}

fn decode_strict<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    let value = harmion_protocol::decode_app_json_strict(body).map_err(invalid_codec)?;
    serde_json::from_value(value).map_err(|_| harmion_node::Error::InvalidRequest.into())
}

fn invalid_codec(_error: harmion_protocol::CodecError) -> Error {
    harmion_node::Error::InvalidRequest.into()
}

fn invalid_json(_: serde_json::Error) -> Error {
    harmion_node::Error::InvalidRequest.into()
}

fn ws_error(error: ws::WsError) -> Error {
    transport(error)
}

async fn send_json(ws: &mut WsConnection, value: &Json) -> Result<(), Error> {
    let text = serde_json::to_string(value).map_err(|_| harmion_node::Error::InvalidRequest)?;
    if text.len() > wire::MAX_WS_FRAME_BYTES {
        return Err(harmion_node::Error::InterpreterInvalidResponse.into());
    }
    match tokio::time::timeout(PROVIDER_SEND_TIMEOUT, ws.send_text(&text)).await {
        Ok(result) => result.map_err(ws_error),
        Err(_) => Err(harmion_node::Error::InterpreterUnavailable.into()),
    }
}

struct CallGuard<'a, S: Store + Send + 'static> {
    service: &'a Service,
    store: SharedStore<S>,
    call_id: CallId,
    audit: InterpreterAudit,
    started_at: i64,
    armed: bool,
}
impl<S: Store + Send + 'static> CallGuard<'_, S> {
    async fn record(&mut self, status: &str) {
        let mut audit = self.audit.clone();
        audit.at = SystemHost.now_micros();
        audit.status = status.to_owned();
        audit.duration_ms =
            u64::try_from(audit.at.saturating_sub(self.started_at)).unwrap_or(0) / 1_000;
        let store = self.store.clone();
        if let Err(error) = store
            .run(move |s| invocation::record_audit(s, &audit))
            .await
        {
            tracing::warn!(%error, "failed to append interpreter audit");
        }
    }
}
impl<S: Store + Send + 'static> Drop for CallGuard<'_, S> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.service.abort_local(self.call_id);
        let mut audit = self.audit.clone();
        let at = SystemHost.now_micros();
        audit.at = at;
        audit.status = "disconnected".to_owned();
        audit.duration_ms = u64::try_from(at.saturating_sub(self.started_at)).unwrap_or(0) / 1_000;
        let store = self.store.clone();
        tokio::spawn(async move {
            let _ = store
                .run(move |s| invocation::record_audit(s, &audit))
                .await;
        });
    }
}

#[cfg(test)]
mod tests;
