//! Interpreter call preparation and bounded invocation state.
//!
//! v2 callers send only computation `input`; the Provider reads Harmion data
//! through its own app credentials. The node issues a unique `call_id` for
//! Provider WS correlation, separate from the caller-supplied `invocation_id`.
use crate::Error;
use crate::access::{Credential, authenticate};
use crate::application::Host;
use crate::storage::{Store, Transaction};
use harmion_protocol::interpreter::{
    CONTRACT_VERSION, CallId, CallRequest, InvocationId, MAX_ACTIVE_INVOCATIONS,
    MAX_ACTIVE_INVOCATIONS_PER_APP, MAX_ACTIVE_INVOCATIONS_PER_PROVIDER, MAX_PROVIDER_CONCURRENCY,
    ProviderId, validate_call_request, validate_manifest_digest,
};
use harmion_protocol::{AppId, CodecError};
use serde_json::Value as Json;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedCall {
    pub caller: AppId,
    pub owner_app_id: AppId,
    /// Caller-chosen id, or a node-generated one when omitted.
    pub invocation_id: InvocationId,
    /// Node-issued id used for Provider WS JSON-RPC correlation.
    pub call_id: CallId,
    pub provider: ProviderId,
    pub provider_name: String,
    pub manifest_digest: String,
    pub contract_version: u32,
    pub input: Json,
    pub no_cache: bool,
    pub timeout_ms: u64,
    /// `min(manifest.effective_max_concurrency(), 32)`.
    pub max_concurrency: usize,
}

/// Resolve and authorize a call in one storage transaction. Authorization
/// checks the caller's `call_patterns` against the provider name before any
/// `provider_id` / `manifest_digest` pin comparison.
pub fn prepare_call(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
) -> Result<PreparedCall, Error> {
    validate_call_request(request).map_err(|error| match error {
        CodecError::TooLarge => Error::InterpreterInputTooLarge,
        _ => Error::InvalidRequest,
    })?;
    store.transaction(|tx| prepare_call_in_tx(tx, host, credential, request))
}

fn prepare_call_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
) -> Result<PreparedCall, Error> {
    let now = host.now_micros();
    let principal = authenticate(tx, credential, now)?;
    let caller = principal.app.id;
    // Contract §4.3: name authorization comes first. An unauthorized name is
    // reported as a permission error even when a provider_id pin was supplied.
    if !principal.app.grants.can_call_name(&request.provider) {
        return Err(Error::Forbidden);
    }
    let invocation_id = match &request.invocation_id {
        Some(text) => {
            InvocationId(harmion_protocol::unhex::<32>(text).map_err(|_| Error::InvalidRequest)?)
        }
        None => InvocationId(host.random_bytes()?),
    };
    let pinned_provider = request
        .provider_id
        .as_deref()
        .map(harmion_protocol::unhex::<32>)
        .transpose()
        .map_err(|_| Error::InvalidRequest)?
        .map(ProviderId);
    let pinned_digest = match &request.manifest_digest {
        Some(digest) => {
            validate_manifest_digest(digest).map_err(|_| Error::InvalidRequest)?;
            Some(digest.clone())
        }
        None => None,
    };
    let registration = tx
        .approved_interpreter_by_name(&request.provider)?
        .ok_or(Error::NotFound)?;
    let provider_app = tx
        .app_by_id(registration.app)?
        .ok_or(Error::InterpreterUnavailable)?;
    let manifest = registration.decoded()?;
    if provider_app.revoked
        || now >= provider_app.expires_at
        || !provider_app.grants.can_provide_name(&registration.name)
        || !provider_app.grants.reads_within_read(&manifest.reads)
    {
        return Err(Error::InterpreterUnavailable);
    }
    if manifest.contract_version != CONTRACT_VERSION {
        return Err(Error::InterpreterUnavailable);
    }
    let manifest_digest = registration.manifest_digest()?;
    if let Some(provider) = pinned_provider
        && provider != registration.provider
    {
        return Err(Error::InterpreterMismatch);
    }
    if let Some(digest) = pinned_digest
        && digest != manifest_digest
    {
        return Err(Error::InterpreterMismatch);
    }
    let max_concurrency = manifest
        .effective_max_concurrency()
        .min(MAX_PROVIDER_CONCURRENCY) as usize;
    Ok(PreparedCall {
        caller,
        owner_app_id: registration.app,
        invocation_id,
        call_id: CallId(host.random_bytes()?),
        provider: registration.provider,
        provider_name: registration.name,
        manifest_digest,
        contract_version: registration.contract_version,
        input: request.input.clone(),
        no_cache: request.no_cache,
        timeout_ms: request.timeout_ms,
        max_concurrency,
    })
}

/// Record one minimal call audit entry. The entry never contains input, data,
/// displays, or credentials.
pub fn record_audit(
    store: &mut impl Store,
    entry: &crate::interpreter::InterpreterAudit,
) -> Result<(), Error> {
    store.transaction(|tx| tx.append_interpreter_audit(entry))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveInvocation {
    pub call_id: CallId,
    pub invocation_id: InvocationId,
    pub app: AppId,
    pub provider: ProviderId,
    /// Provider name captured at call start. Lets change detection fail closed
    /// without re-reading the registry.
    pub name: String,
    /// Routing generation captured at call start. A later manifest update may
    /// activate a new generation while this one drains.
    pub generation: u64,
    /// Manifest digest captured at call start; responses must use it.
    pub manifest_digest: String,
    pub started_at: i64,
    pub deadline: i64,
}
impl ActiveInvocation {
    pub fn expired(&self, now: i64) -> bool {
        self.deadline <= now
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeginError {
    NodeCapacity,
    AppCapacity,
    ProviderCapacity,
    Duplicate,
    CallIdCollision,
}
impl From<BeginError> for Error {
    fn from(error: BeginError) -> Self {
        match error {
            BeginError::NodeCapacity | BeginError::AppCapacity | BeginError::ProviderCapacity => {
                Error::InterpreterCapacity
            }
            BeginError::Duplicate => Error::InvocationIdConflict,
            BeginError::CallIdCollision => Error::InvalidRequest,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelOutcome {
    Canceled(ActiveInvocation),
    NotFound,
    Forbidden,
}

#[derive(Debug)]
pub struct InvocationTable {
    max_node: usize,
    max_app: usize,
    /// Node-wide cap for one Provider; the effective limit is
    /// `min(provider_max_concurrency, max_provider)`.
    max_provider: usize,
    active: BTreeMap<CallId, ActiveInvocation>,
    per_app: BTreeMap<AppId, usize>,
    per_provider: BTreeMap<ProviderId, usize>,
}
impl InvocationTable {
    pub fn new(max_node: usize, max_app: usize, max_provider: usize) -> Self {
        Self {
            max_node,
            max_app,
            max_provider,
            active: BTreeMap::new(),
            per_app: BTreeMap::new(),
            per_provider: BTreeMap::new(),
        }
    }
    pub fn default_limits() -> Self {
        Self::new(
            MAX_ACTIVE_INVOCATIONS,
            MAX_ACTIVE_INVOCATIONS_PER_APP,
            MAX_ACTIVE_INVOCATIONS_PER_PROVIDER,
        )
    }
    pub fn begin(
        &mut self,
        invocation: ActiveInvocation,
        provider_max_concurrency: usize,
    ) -> Result<(), BeginError> {
        if self.active.values().any(|active| {
            active.app == invocation.app && active.invocation_id == invocation.invocation_id
        }) {
            return Err(BeginError::Duplicate);
        }
        if self.active.contains_key(&invocation.call_id) {
            return Err(BeginError::CallIdCollision);
        }
        if self.active.len() >= self.max_node {
            return Err(BeginError::NodeCapacity);
        }
        let count = self.per_app.get(&invocation.app).copied().unwrap_or(0);
        if count >= self.max_app {
            return Err(BeginError::AppCapacity);
        }
        let provider_count = self
            .per_provider
            .get(&invocation.provider)
            .copied()
            .unwrap_or(0);
        let provider_limit = provider_max_concurrency.min(self.max_provider);
        if provider_count >= provider_limit {
            return Err(BeginError::ProviderCapacity);
        }
        self.per_app.insert(invocation.app, count + 1);
        self.per_provider
            .insert(invocation.provider, provider_count + 1);
        self.active.insert(invocation.call_id, invocation);
        Ok(())
    }
    pub fn provider_of(&self, call_id: CallId) -> Option<ProviderId> {
        self.active
            .get(&call_id)
            .map(|invocation| invocation.provider)
    }
    /// Remove a completed invocation. Returns None when it was canceled or
    /// already finished; the caller must not deliver a second outcome.
    pub fn finish(&mut self, call_id: CallId) -> Option<ActiveInvocation> {
        let invocation = self.active.remove(&call_id)?;
        self.decrement(invocation.app, invocation.provider);
        Some(invocation)
    }
    pub fn cancel(&mut self, invocation_id: InvocationId, app: AppId) -> CancelOutcome {
        if let Some(call_id) = self
            .active
            .values()
            .find(|active| active.app == app && active.invocation_id == invocation_id)
            .map(|active| active.call_id)
        {
            return CancelOutcome::Canceled(self.finish(call_id).expect("checked present"));
        }
        if self
            .active
            .values()
            .any(|active| active.invocation_id == invocation_id)
        {
            return CancelOutcome::Forbidden;
        }
        CancelOutcome::NotFound
    }
    pub fn expire(&mut self, now: i64) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.expired(now))
            .map(|invocation| invocation.call_id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn fail_provider(&mut self, provider: ProviderId) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.provider == provider)
            .map(|invocation| invocation.call_id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    /// Fail only calls routed through one session generation. Used for
    /// `draining: false` detaches so a replacement generation stays unaffected.
    pub fn fail_generation(&mut self, generation: u64) -> Vec<ActiveInvocation> {
        self.fail_generations(&[generation])
    }
    pub fn fail_generations(&mut self, generations: &[u64]) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| generations.contains(&invocation.generation))
            .map(|invocation| invocation.call_id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn remove_app(&mut self, app: AppId) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.app == app)
            .map(|invocation| invocation.call_id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn get(&self, call_id: CallId) -> Option<&ActiveInvocation> {
        self.active.get(&call_id)
    }
    pub fn get_by_invocation(
        &self,
        app: AppId,
        invocation_id: InvocationId,
    ) -> Option<&ActiveInvocation> {
        self.active
            .values()
            .find(|active| active.app == app && active.invocation_id == invocation_id)
    }
    pub fn len(&self) -> usize {
        self.active.len()
    }
    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }
    fn decrement(&mut self, app: AppId, provider: ProviderId) {
        if let Some(count) = self.per_app.get_mut(&app) {
            *count -= 1;
            if *count == 0 {
                self.per_app.remove(&app);
            }
        }
        if let Some(count) = self.per_provider.get_mut(&provider) {
            *count -= 1;
            if *count == 0 {
                self.per_provider.remove(&provider);
            }
        }
    }
}
