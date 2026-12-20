//! Caller-selected snapshot materialization and bounded invocation state.
use crate::Error;
use crate::access::{Credential, authenticate};
use crate::application::Host;
use crate::storage::{Store, read_content_graph};
use harmion_domain::{AttributeValue, Content, Life};
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{
    CONTRACT_VERSION, CallRequest, InvocationId, MAX_CALL_CONTENTS, MAX_PROVIDER_MESSAGE_BYTES,
    MAX_STREAM_INPUT_BYTES, ProviderContent, ProviderId, provider_content_json,
};
use serde_json::Value as Json;
use std::collections::BTreeMap;

pub struct PreparedCall {
    pub caller: AppId,
    pub provider: ProviderId,
    pub provider_name: String,
    pub contract_version: u32,
    pub input: Json,
    pub contents: Vec<ProviderContent>,
    /// Sum of the serialized Provider Content item lengths. This is the value
    /// streamed in `InvokeStream::total_bytes` and checked against the logical
    /// 128 MiB limit.
    pub content_bytes: u64,
    pub timeout_ms: u64,
}

/// A prepared call either succeeds or reports the concrete byte accounting that
/// exceeded the applicable limit. The streaming service uses this to emit an
/// explicit partial/limit frame instead of silently truncating input.
#[derive(Debug)]
pub enum PrepareCallError {
    Call(Error),
    InputTooLarge { actual_bytes: u64, limit_bytes: u64 },
    TooManyContents { count: usize, limit: usize },
}

/// Resolve a caller's fixed Content snapshots and the approved Provider in one
/// storage transaction. No network or Provider work happens inside the callback.
///
/// This keeps the legacy single-frame cap: at most 64 items are no longer
/// required, but the Provider-visible contents must still fit one bounded
/// Provider message.
pub fn prepare_call(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
) -> Result<PreparedCall, Error> {
    match prepare_call_bounded(store, host, credential, request, None) {
        Ok(prepared) => Ok(prepared),
        Err(PrepareCallError::Call(error)) => Err(error),
        Err(PrepareCallError::InputTooLarge { .. } | PrepareCallError::TooManyContents { .. }) => {
            Err(Error::InterpreterInputTooLarge)
        }
    }
}

/// Resolve a streamed call. The only difference from `prepare_call` is that the
/// Provider-visible contents are checked against the 128 MiB streaming logical
/// limit instead of the legacy single-frame cap; the node then chunks them.
pub fn prepare_stream_call(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
) -> Result<PreparedCall, PrepareCallError> {
    prepare_call_bounded(
        store,
        host,
        credential,
        request,
        Some(MAX_STREAM_INPUT_BYTES),
    )
}

/// Variant with an explicit logical content limit. Production streaming uses
/// `prepare_stream_call`; this keeps the accounting path directly testable
/// without materializing 128 MiB fixtures.
pub fn prepare_call_with_content_limit(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
    limit_bytes: usize,
) -> Result<PreparedCall, PrepareCallError> {
    prepare_call_bounded(store, host, credential, request, Some(limit_bytes))
}

fn prepare_call_bounded(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
    stream_limit: Option<usize>,
) -> Result<PreparedCall, PrepareCallError> {
    store
        .transaction(|tx| {
            Ok(prepare_call_in_tx(
                tx,
                host,
                credential,
                request,
                stream_limit,
            ))
        })
        .map_err(PrepareCallError::Call)?
}

fn prepare_call_in_tx(
    tx: &mut dyn crate::storage::Transaction,
    host: &mut impl Host,
    credential: &Credential,
    request: &CallRequest,
    stream_limit: Option<usize>,
) -> Result<PreparedCall, PrepareCallError> {
    let principal =
        authenticate(tx, credential, host.now_micros()).map_err(PrepareCallError::Call)?;
    let caller = principal.app.id;
    if !principal.app.grants.can_call() {
        return Err(PrepareCallError::Call(Error::Forbidden));
    }
    let registration = match tx
        .approved_interpreter_by_name(&request.provider)
        .map_err(PrepareCallError::Call)?
    {
        Some(registration) => registration,
        None => {
            return if tx
                .interpreter_registrations()
                .map_err(PrepareCallError::Call)?
                .iter()
                .any(|registration| registration.name == request.provider)
            {
                Err(PrepareCallError::Call(Error::InterpreterUnavailable))
            } else {
                Err(PrepareCallError::Call(Error::NotFound))
            };
        }
    };
    let provider_app = tx
        .app_by_id(registration.app)
        .map_err(PrepareCallError::Call)?
        .ok_or(PrepareCallError::Call(Error::InterpreterUnavailable))?;
    if provider_app.revoked
        || host.now_micros() >= provider_app.expires_at
        || !provider_app.grants.allows_provider_name(&registration.name)
    {
        return Err(PrepareCallError::Call(Error::InterpreterUnavailable));
    }
    let manifest = registration.decoded().map_err(PrepareCallError::Call)?;
    if manifest.contract_version != CONTRACT_VERSION {
        return Err(PrepareCallError::Call(Error::InterpreterUnavailable));
    }
    if request.contents.len() > MAX_CALL_CONTENTS {
        return Err(PrepareCallError::TooManyContents {
            count: request.contents.len(),
            limit: MAX_CALL_CONTENTS,
        });
    }
    let budget = match stream_limit {
        Some(limit) => limit as u64,
        // Leave room for the invocation envelope; the WS frame cap remains
        // authoritative for a non-streaming invoke.
        None => (MAX_PROVIDER_MESSAGE_BYTES - 64 * 1024) as u64,
    };
    let mut contents = Vec::with_capacity(request.contents.len());
    let mut content_bytes = 0u64;
    for selection in &request.contents {
        let (_, content, basis) =
            crate::application::token_identity(tx, &selection.token, host.now_micros())
                .map_err(PrepareCallError::Call)?;
        if content != selection.content {
            return Err(PrepareCallError::Call(Error::InvalidToken));
        }
        let graph = read_content_graph(tx, selection.content).map_err(PrepareCallError::Call)?;
        // The contract requires the Content to be visible under the caller's
        // *current* Read grant, not only under the token's fixed basis (ND-2). A
        // kind change or deletion after the token was minted must stop the call.
        let current = graph
            .snapshot(selection.content)
            .ok_or(PrepareCallError::Call(Error::NotFound))?;
        if !principal.app.grants.can_read_snapshot(&current) {
            return Err(PrepareCallError::Call(Error::NotFound));
        }
        let snapshot = graph
            .snapshot_at(selection.content, &basis)
            .map_err(|_| PrepareCallError::Call(Error::InvalidToken))?;
        let visible = snapshot
            .visible_content()
            .ok_or(PrepareCallError::Call(Error::NotFound))?;
        if !principal.app.grants.can_read(visible) {
            return Err(PrepareCallError::Call(Error::NotFound));
        }
        // Reject from a cheap raw-size estimate before cloning the Content.
        // The exact serialized size is checked after the clone, so an
        // underestimating estimate can overshoot the budget by at most one item.
        let estimate = provider_content_estimate(visible);
        if content_bytes.saturating_add(estimate) > budget {
            return Err(PrepareCallError::InputTooLarge {
                actual_bytes: content_bytes.saturating_add(estimate),
                limit_bytes: budget,
            });
        }
        let item = ProviderContent {
            content: provider_content_json(visible),
            conflict: snapshot.life == Life::Conflict,
        };
        let item_bytes = serde_json::to_vec(&item)
            .map_err(|_| PrepareCallError::Call(Error::InvalidRequest))?
            .len() as u64;
        content_bytes = content_bytes.saturating_add(item_bytes);
        if content_bytes > budget {
            return Err(PrepareCallError::InputTooLarge {
                actual_bytes: content_bytes,
                limit_bytes: budget,
            });
        }
        contents.push(item);
    }
    Ok(PreparedCall {
        caller,
        provider: registration.provider,
        provider_name: registration.name,
        contract_version: registration.contract_version,
        input: request.input.clone(),
        contents,
        content_bytes,
        timeout_ms: request.timeout_ms,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveInvocation {
    pub id: InvocationId,
    pub app: AppId,
    pub provider: ProviderId,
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
    max_provider: usize,
    active: BTreeMap<InvocationId, ActiveInvocation>,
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
            harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS,
            harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS_PER_APP,
            harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS_PER_PROVIDER,
        )
    }
    pub fn begin(&mut self, invocation: ActiveInvocation) -> Result<(), BeginError> {
        if self.active.contains_key(&invocation.id) {
            return Err(BeginError::Duplicate);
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
        if provider_count >= self.max_provider {
            return Err(BeginError::ProviderCapacity);
        }
        self.per_app.insert(invocation.app, count + 1);
        self.per_provider
            .insert(invocation.provider, provider_count + 1);
        self.active.insert(invocation.id, invocation);
        Ok(())
    }
    /// The provider that owns an active invocation, if any. A response may only
    /// complete an invocation its own provider started.
    pub fn provider_of(&self, id: InvocationId) -> Option<ProviderId> {
        self.active.get(&id).map(|invocation| invocation.provider)
    }

    /// Remove a completed invocation. Returns None when it was canceled or
    /// already finished; the caller must not deliver a second outcome.
    pub fn finish(&mut self, id: InvocationId) -> Option<ActiveInvocation> {
        let invocation = self.active.remove(&id)?;
        self.decrement(invocation.app, invocation.provider);
        Some(invocation)
    }
    pub fn cancel(&mut self, id: InvocationId, app: AppId) -> CancelOutcome {
        let Some(invocation) = self.active.get(&id) else {
            return CancelOutcome::NotFound;
        };
        if invocation.app != app {
            return CancelOutcome::Forbidden;
        }
        CancelOutcome::Canceled(self.finish(id).expect("checked present"))
    }
    pub fn expire(&mut self, now: i64) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.expired(now))
            .map(|invocation| invocation.id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn fail_provider(&mut self, provider: ProviderId) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.provider == provider)
            .map(|invocation| invocation.id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn remove_app(&mut self, app: AppId) -> Vec<ActiveInvocation> {
        let ids: Vec<_> = self
            .active
            .values()
            .filter(|invocation| invocation.app == app)
            .map(|invocation| invocation.id)
            .collect();
        ids.into_iter().filter_map(|id| self.finish(id)).collect()
    }
    pub fn get(&self, id: InvocationId) -> Option<&ActiveInvocation> {
        self.active.get(&id)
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

/// Cheap lower-bound estimate of `provider_content_json` for one Content.
///
/// This runs before the Content value is cloned. The exact serialized length is
/// checked after the clone, so the estimate does not need to model JSON escaping;
/// it only has to stop a request from cloning thousands of records.
fn provider_content_estimate(content: &Content) -> u64 {
    let mut total = content.body.len() as u64;
    total = total.saturating_add(48); // id, fixed keys and punctuation
    for kind in &content.kinds {
        total = total.saturating_add(kind.len() as u64).saturating_add(4);
    }
    for (key, value) in &content.attributes {
        total = total
            .saturating_add(key.namespace.len() as u64)
            .saturating_add(key.key.len() as u64)
            .saturating_add(40)
            .saturating_add(attribute_estimate(value));
    }
    total
}

fn attribute_estimate(value: &AttributeValue) -> u64 {
    match value {
        AttributeValue::Null => 4,
        AttributeValue::Bool(_) => 5,
        AttributeValue::Number(number) => number.to_string().len() as u64,
        AttributeValue::String(text) => (text.len() as u64).saturating_add(2),
        AttributeValue::Array(values) => values
            .iter()
            .map(|value| attribute_estimate(value).saturating_add(1))
            .fold(2u64, u64::saturating_add),
        AttributeValue::Object(values) => values
            .iter()
            .map(|(key, value)| {
                (key.len() as u64)
                    .saturating_add(4)
                    .saturating_add(attribute_estimate(value))
            })
            .fold(2u64, u64::saturating_add),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_domain::{AttributeKey, ContentId};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn content_estimate_counts_body_attributes_and_kinds() {
        let content = Content {
            id: ContentId([1; 32]),
            body: "hello".into(),
            attributes: BTreeMap::from([(
                AttributeKey {
                    namespace: "wiki".into(),
                    key: "title".into(),
                },
                AttributeValue::Object(BTreeMap::from([(
                    "tags".into(),
                    AttributeValue::Array(vec![
                        AttributeValue::Null,
                        AttributeValue::Bool(true),
                        AttributeValue::String("a long tag value".into()),
                    ]),
                )])),
            )]),
            kinds: BTreeSet::from(["wiki".to_string()]),
        };
        let estimate = provider_content_estimate(&content);
        assert!(estimate >= "hello".len() as u64);
        assert!(
            estimate >= 48 + "wiki".len() as u64 + 2 + "wiki".len() as u64 + "title".len() as u64
        );
        assert!(estimate > 100, "nested attribute values are counted");
        assert_eq!(attribute_estimate(&AttributeValue::Null), 4);
        assert_eq!(attribute_estimate(&AttributeValue::Bool(false)), 5);
    }

    fn invocation(id: u8, app: u8, provider: u8, deadline: i64) -> ActiveInvocation {
        ActiveInvocation {
            id: InvocationId([id; 32]),
            app: AppId([app; 32]),
            provider: ProviderId([provider; 32]),
            started_at: 0,
            deadline,
        }
    }

    #[test]
    fn node_and_app_capacity_are_independent_and_released() {
        let mut table = InvocationTable::new(2, 1, 2);
        table.begin(invocation(1, 1, 9, 100)).unwrap();
        assert_eq!(
            table.begin(invocation(2, 1, 9, 100)),
            Err(BeginError::AppCapacity)
        );
        table.begin(invocation(3, 2, 9, 100)).unwrap();
        assert_eq!(
            table.begin(invocation(4, 3, 9, 100)),
            Err(BeginError::NodeCapacity)
        );
        assert!(table.finish(InvocationId([1; 32])).is_some());
        table.begin(invocation(5, 1, 9, 100)).unwrap();
    }

    #[test]
    fn provider_capacity_is_independent_of_app_capacity() {
        let mut table = InvocationTable::new(8, 8, 1);
        table.begin(invocation(1, 1, 9, 100)).unwrap();
        assert_eq!(
            table.begin(invocation(2, 2, 9, 100)),
            Err(BeginError::ProviderCapacity)
        );
        table.begin(invocation(3, 2, 8, 100)).unwrap();
        table.finish(InvocationId([1; 32])).unwrap();
        table.begin(invocation(4, 1, 9, 100)).unwrap();
    }

    #[test]
    fn cancel_requires_the_owner_and_expiry_only_returns_due_entries() {
        let mut table = InvocationTable::new(8, 8, 8);
        table.begin(invocation(1, 1, 9, 50)).unwrap();
        table.begin(invocation(2, 2, 9, 150)).unwrap();
        assert_eq!(
            table.cancel(InvocationId([1; 32]), AppId([2; 32])),
            CancelOutcome::Forbidden
        );
        assert_eq!(
            table.cancel(InvocationId([3; 32]), AppId([1; 32])),
            CancelOutcome::NotFound
        );
        let expired = table.expire(100);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, InvocationId([1; 32]));
        assert_eq!(table.len(), 1);
        assert_eq!(
            table.cancel(InvocationId([2; 32]), AppId([2; 32])),
            CancelOutcome::Canceled(invocation(2, 2, 9, 150))
        );
        assert!(table.is_empty());
        assert!(table.per_app.is_empty());
    }

    #[test]
    fn provider_disconnect_and_app_revocation_remove_only_their_entries() {
        let mut table = InvocationTable::new(8, 8, 8);
        table.begin(invocation(1, 1, 9, 100)).unwrap();
        table.begin(invocation(2, 1, 8, 100)).unwrap();
        table.begin(invocation(3, 2, 9, 100)).unwrap();
        let failed = table.fail_provider(ProviderId([9; 32]));
        assert_eq!(failed.len(), 2);
        assert_eq!(table.len(), 1);
        let removed = table.remove_app(AppId([1; 32]));
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, InvocationId([2; 32]));
        assert!(table.is_empty());
        assert!(table.per_app.is_empty());
    }
}
