//! Interpreter v2 catalog synchronization for the MCP server.
//!
//! `interpreter-list` is the source of truth for which approved Interpreter
//! tools exist. A description (`interpreter-describe`) is fetched only when a
//! `(provider_id, manifest_digest)` pair is new or changed. The background
//! `interpreter-watch` loop re-syncs on `changed` / `reset_required`, and the
//! catalog notifies subscribers (`notifications/tools/list_changed` in Step 2)
//! only when the published tool list actually changes.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
    time::Duration,
};

use harmion_client::protocol::interpreter::{
    CallRequest, CallResponse, CancelResponse, DescribeRequest, InvocationId, ListResponse,
    ManifestExample, ProviderDescription, ProviderId, ProviderStatus, ProviderSummary,
    WatchRequest, WatchResponse,
};
use harmion_client::{Client, Error as ClientError};
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::naming::{NamingExclusionKind, assign_tool_names};

/// Long-poll duration passed to `interpreter-watch` (the contract maximum).
pub const WATCH_WAIT_MS: u64 = 20_000;
const WATCH_IDLE_PAUSE: Duration = Duration::from_millis(25);
const WATCH_RETRY_BASE: Duration = Duration::from_millis(250);
const WATCH_RETRY_MAX: Duration = Duration::from_secs(30);

/// Boxed future used by [`InterpreterApi`] so the trait stays object-safe.
pub type ApiFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>>;

/// The node calls the catalog needs, abstracted for tests and for Step 2's
/// separate watch/call HTTP clients.
pub trait InterpreterApi: Send + Sync {
    fn list(&self) -> ApiFuture<'_, ListResponse>;
    fn describe(&self, provider_id: ProviderId) -> ApiFuture<'_, ProviderDescription>;
    fn watch(&self, request: WatchRequest) -> ApiFuture<'_, WatchResponse>;
    fn call(&self, request: CallRequest) -> ApiFuture<'_, CallResponse>;
    fn cancel(&self, invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse>;
}

impl InterpreterApi for Client {
    fn list(&self) -> ApiFuture<'_, ListResponse> {
        Box::pin(async move { self.interpreter_list().await })
    }

    fn describe(&self, provider_id: ProviderId) -> ApiFuture<'_, ProviderDescription> {
        Box::pin(async move {
            self.interpreter_describe(&DescribeRequest {
                provider_id: Some(provider_id),
                name: None,
            })
            .await
        })
    }

    fn watch(&self, request: WatchRequest) -> ApiFuture<'_, WatchResponse> {
        Box::pin(async move { self.interpreter_watch(&request).await })
    }

    fn call(&self, request: CallRequest) -> ApiFuture<'_, CallResponse> {
        Box::pin(async move { self.interpreter_call(&request).await })
    }

    fn cancel(&self, invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse> {
        Box::pin(async move { self.interpreter_cancel(invocation_id).await })
    }
}

/// One approved Interpreter exposed as an MCP tool.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogEntry {
    pub provider_id: ProviderId,
    pub name: String,
    pub title: String,
    pub description: String,
    pub reads: Vec<String>,
    pub input_schema: Value,
    pub examples: Vec<ManifestExample>,
    pub manifest_digest: String,
    pub connected: bool,
    pub max_concurrency: u32,
}

/// An Interpreter name excluded from the published tool list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogExclusion {
    pub interpreter_name: String,
    pub provider_id: Option<ProviderId>,
    pub tool_name: Option<String>,
    pub kind: NamingExclusionKind,
}

/// The immutable catalog state at one point in time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogSnapshot {
    pub watch_epoch: String,
    pub sequence: String,
    /// Published tools keyed by their MCP tool name.
    pub tools: BTreeMap<String, CatalogEntry>,
    /// Fail-closed exclusions (naming collisions, over-long/reserved names).
    pub excluded: Vec<CatalogExclusion>,
}

/// Thread-safe catalog holder with change notifications.
pub struct Catalog {
    latest: RwLock<Arc<CatalogSnapshot>>,
    changes: watch::Sender<Arc<CatalogSnapshot>>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

impl Catalog {
    pub fn new() -> Self {
        let initial = Arc::new(CatalogSnapshot::default());
        let (changes, _) = watch::channel(Arc::clone(&initial));
        Self {
            latest: RwLock::new(initial),
            changes,
        }
    }

    /// The latest snapshot, including cursor updates that did not change tools.
    pub fn snapshot(&self) -> Arc<CatalogSnapshot> {
        match self.latest.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// Subscribe to notifications fired when the published tool list changes.
    pub fn subscribe(&self) -> watch::Receiver<Arc<CatalogSnapshot>> {
        self.changes.subscribe()
    }

    /// Fetch `interpreter-list`, describe new/changed providers and publish.
    ///
    /// Returns whether the published tool list (`tools`) changed.
    pub async fn sync(&self, api: &dyn InterpreterApi) -> Result<bool, ClientError> {
        let previous = self.snapshot();
        let snapshot = fetch_snapshot(api, &previous).await?;
        Ok(self.publish(snapshot))
    }

    /// Re-fetch one provider with `interpreter-describe` and update the
    /// catalog in place. Used by Step 2 after a 409 `interpreter_mismatch`.
    pub async fn refresh_provider(
        &self,
        api: &dyn InterpreterApi,
        provider_id: ProviderId,
    ) -> Result<bool, ClientError> {
        let previous = self.snapshot();
        let snapshot = refresh_snapshot(api, &previous, provider_id).await?;
        Ok(self.publish(snapshot))
    }

    /// Update the watch cursor without changing the tool list.
    pub fn advance_cursor(&self, watch_epoch: &str, sequence: &str) {
        if watch_epoch.is_empty() && sequence.is_empty() {
            return;
        }
        let mut guard = self
            .latest
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut next = (**guard).clone();
        if !watch_epoch.is_empty() {
            next.watch_epoch = watch_epoch.to_owned();
        }
        if !sequence.is_empty() {
            next.sequence = sequence.to_owned();
        }
        *guard = Arc::new(next);
    }

    /// Start the background `interpreter-watch` loop on the Tokio runtime.
    pub fn spawn_watch(self: &Arc<Self>, api: Arc<dyn InterpreterApi>) -> WatchHandle {
        let catalog = Arc::clone(self);
        let handle = tokio::spawn(async move { watch_loop(catalog, api).await });
        WatchHandle { handle }
    }

    fn publish(&self, snapshot: CatalogSnapshot) -> bool {
        let new = Arc::new(snapshot);
        let old = self.snapshot();
        let tools_changed = old.tools != new.tools;
        {
            let mut guard = self
                .latest
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = Arc::clone(&new);
        }
        if tools_changed {
            self.changes.send_replace(new);
        }
        tools_changed
    }
}

/// Handle to the background watch task. Dropping it aborts the long-poll.
pub struct WatchHandle {
    handle: JoinHandle<()>,
}

impl WatchHandle {
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn abort(&self) {
        self.handle.abort();
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn watch_loop(catalog: Arc<Catalog>, api: Arc<dyn InterpreterApi>) {
    let mut retry_attempt = 0u32;
    loop {
        let snapshot = catalog.snapshot();
        let watch_epoch = snapshot.watch_epoch.clone();
        let since_sequence = snapshot.sequence.clone();
        if watch_epoch.is_empty() {
            match catalog.sync(api.as_ref()).await {
                Ok(_) => {
                    retry_attempt = 0;
                }
                Err(error) => {
                    tracing::warn!(%error, "interpreter catalog initial sync failed");
                    let delay = retry_delay(retry_attempt);
                    retry_attempt = retry_attempt.saturating_add(1);
                    tokio::time::sleep(delay).await;
                }
            }
            continue;
        }
        let request = WatchRequest {
            watch_epoch,
            since_sequence,
            wait_ms: WATCH_WAIT_MS,
        };
        match api.watch(request).await {
            Ok(response) => {
                if response.reset_required || response.changed {
                    match catalog.sync(api.as_ref()).await {
                        Ok(_) => {
                            retry_attempt = 0;
                        }
                        Err(error) => {
                            tracing::warn!(%error, "interpreter catalog resync failed");
                            let delay = retry_delay(retry_attempt);
                            retry_attempt = retry_attempt.saturating_add(1);
                            tokio::time::sleep(delay).await;
                        }
                    }
                } else {
                    catalog.advance_cursor(&response.watch_epoch, &response.sequence);
                    retry_attempt = 0;
                    tokio::time::sleep(WATCH_IDLE_PAUSE).await;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "interpreter watch failed");
                let delay = retry_delay(retry_attempt);
                retry_attempt = retry_attempt.saturating_add(1);
                tokio::time::sleep(delay).await;
            }
        }
    }
}

fn retry_delay(attempt: u32) -> Duration {
    WATCH_RETRY_BASE
        .saturating_mul(1u32 << attempt.min(7))
        .min(WATCH_RETRY_MAX)
}

#[derive(Clone)]
struct Candidate {
    provider_id: ProviderId,
    name: String,
    title: String,
    description: String,
    reads: Vec<String>,
    input_schema: Value,
    examples: Vec<ManifestExample>,
    manifest_digest: String,
    connected: bool,
    max_concurrency: u32,
}

impl Candidate {
    fn from_summary(
        summary: &ProviderSummary,
        input_schema: Value,
        examples: Vec<ManifestExample>,
    ) -> Self {
        Self {
            provider_id: summary.provider_id,
            name: summary.name.clone(),
            title: summary.title.clone(),
            description: summary.description.clone(),
            reads: summary.reads.clone(),
            input_schema,
            examples,
            manifest_digest: summary.manifest_digest.clone(),
            connected: summary.connected,
            max_concurrency: summary.max_concurrency,
        }
    }

    fn from_entry(entry: &CatalogEntry) -> Self {
        Self {
            provider_id: entry.provider_id,
            name: entry.name.clone(),
            title: entry.title.clone(),
            description: entry.description.clone(),
            reads: entry.reads.clone(),
            input_schema: entry.input_schema.clone(),
            examples: entry.examples.clone(),
            manifest_digest: entry.manifest_digest.clone(),
            connected: entry.connected,
            max_concurrency: entry.max_concurrency,
        }
    }

    fn from_description(description: &ProviderDescription) -> Self {
        Self {
            provider_id: description.provider_id,
            name: description.name.clone(),
            title: description.title.clone(),
            description: description.description.clone(),
            reads: description.reads.clone(),
            input_schema: description.input_schema.clone(),
            examples: description.examples.clone().unwrap_or_default(),
            manifest_digest: description.manifest_digest.clone(),
            connected: description.connected,
            max_concurrency: description.max_concurrency,
        }
    }

    fn into_entry(self) -> CatalogEntry {
        CatalogEntry {
            provider_id: self.provider_id,
            name: self.name,
            title: self.title,
            description: self.description,
            reads: self.reads,
            input_schema: self.input_schema,
            examples: self.examples,
            manifest_digest: self.manifest_digest,
            connected: self.connected,
            max_concurrency: self.max_concurrency,
        }
    }
}

async fn fetch_snapshot(
    api: &dyn InterpreterApi,
    previous: &CatalogSnapshot,
) -> Result<CatalogSnapshot, ClientError> {
    let list = api.list().await?;
    let mut candidates = Vec::new();
    for summary in list
        .providers
        .iter()
        .filter(|provider| provider.status == ProviderStatus::Approved)
    {
        let cached = previous.tools.values().find(|entry| {
            entry.provider_id == summary.provider_id
                && entry.manifest_digest == summary.manifest_digest
        });
        let (input_schema, examples) = match cached {
            Some(entry) => (entry.input_schema.clone(), entry.examples.clone()),
            None => {
                let described = api.describe(summary.provider_id).await?;
                if described.provider_id != summary.provider_id
                    || described.manifest_digest != summary.manifest_digest
                {
                    return Err(ClientError::InvalidResponse);
                }
                if described.status != ProviderStatus::Approved {
                    continue;
                }
                (
                    described.input_schema,
                    described.examples.unwrap_or_default(),
                )
            }
        };
        candidates.push(Candidate::from_summary(summary, input_schema, examples));
    }
    Ok(build_snapshot(candidates, list.watch_epoch, list.sequence))
}

async fn refresh_snapshot(
    api: &dyn InterpreterApi,
    previous: &CatalogSnapshot,
    provider_id: ProviderId,
) -> Result<CatalogSnapshot, ClientError> {
    let described = api.describe(provider_id).await?;
    if described.provider_id != provider_id {
        return Err(ClientError::InvalidResponse);
    }
    let mut candidates: Vec<Candidate> = previous
        .tools
        .values()
        .filter(|entry| entry.provider_id != provider_id)
        .map(Candidate::from_entry)
        .collect();
    if described.status == ProviderStatus::Approved {
        candidates.push(Candidate::from_description(&described));
    }
    let candidate_names: std::collections::BTreeSet<String> = candidates
        .iter()
        .map(|candidate| candidate.name.clone())
        .collect();
    let mut snapshot = build_snapshot(
        candidates,
        previous.watch_epoch.clone(),
        previous.sequence.clone(),
    );
    let mut excluded = Vec::new();
    for old in &previous.excluded {
        if old.provider_id == Some(provider_id) || candidate_names.contains(&old.interpreter_name) {
            continue;
        }
        excluded.push(old.clone());
    }
    excluded.extend(snapshot.excluded);
    excluded.sort_by(|left, right| {
        left.interpreter_name
            .cmp(&right.interpreter_name)
            .then_with(|| left.tool_name.cmp(&right.tool_name))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.provider_id.cmp(&right.provider_id))
    });
    excluded.dedup();
    snapshot.excluded = excluded;
    Ok(snapshot)
}

fn build_snapshot(
    candidates: Vec<Candidate>,
    watch_epoch: String,
    sequence: String,
) -> CatalogSnapshot {
    let mut provider_ids: BTreeMap<String, ProviderId> = BTreeMap::new();
    for candidate in &candidates {
        provider_ids
            .entry(candidate.name.clone())
            .or_insert(candidate.provider_id);
    }
    let outcome = assign_tool_names(candidates.iter().map(|candidate| candidate.name.as_str()));
    for collision in &outcome.collisions {
        tracing::warn!(
            tool = %collision.tool_name,
            interpreters = ?collision.interpreter_names,
            "interpreter tool name collision; excluding every colliding tool"
        );
    }
    for exclusion in &outcome.exclusions {
        if exclusion.kind != NamingExclusionKind::Collision {
            tracing::warn!(
                interpreter = %exclusion.interpreter_name,
                tool = ?exclusion.tool_name,
                kind = ?exclusion.kind,
                "interpreter name cannot be exposed as an MCP tool"
            );
        }
    }
    let mut tools = BTreeMap::new();
    for assignment in outcome.assignments {
        if let Some(candidate) = candidates
            .iter()
            .find(|candidate| candidate.name == assignment.interpreter_name)
        {
            tools.insert(assignment.tool_name, candidate.clone().into_entry());
        }
    }
    let excluded = outcome
        .exclusions
        .into_iter()
        .map(|exclusion| CatalogExclusion {
            provider_id: provider_ids.get(&exclusion.interpreter_name).copied(),
            interpreter_name: exclusion.interpreter_name,
            tool_name: exclusion.tool_name,
            kind: exclusion.kind,
        })
        .collect();
    CatalogSnapshot {
        watch_epoch,
        sequence,
        tools,
        excluded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::protocol::interpreter::{ProviderId, ProviderStatus};
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    fn epoch(seed: u8) -> String {
        format!("{seed:02x}").repeat(32)
    }

    fn digest(seed: u8) -> String {
        format!("{seed:02x}").repeat(32)
    }

    fn provider_id(seed: u8) -> ProviderId {
        ProviderId([seed; 32])
    }

    fn summary(
        seed: u8,
        name: &str,
        status: ProviderStatus,
        manifest_digest: &str,
        connected: bool,
    ) -> ProviderSummary {
        ProviderSummary {
            provider_id: provider_id(seed),
            owner_app_id: "cc".repeat(32),
            owner_app_name: Some("wiki-server".to_owned()),
            name: name.to_owned(),
            contract_version: 2,
            title: format!("Title {name}"),
            description: format!("Description {name}"),
            reads: vec!["wiki".to_owned()],
            manifest_digest: manifest_digest.to_owned(),
            status,
            connected,
            max_concurrency: 8,
        }
    }

    fn description_from(summary: &ProviderSummary, schema_marker: &str) -> ProviderDescription {
        ProviderDescription {
            provider_id: summary.provider_id,
            owner_app_id: summary.owner_app_id.clone(),
            owner_app_name: summary.owner_app_name.clone(),
            name: summary.name.clone(),
            contract_version: summary.contract_version,
            title: summary.title.clone(),
            description: summary.description.clone(),
            reads: summary.reads.clone(),
            manifest_digest: summary.manifest_digest.clone(),
            status: summary.status,
            connected: summary.connected,
            max_concurrency: summary.max_concurrency,
            input_schema: json!({"type": "object", "x-test-schema": schema_marker}),
            output_schema: json!({"type": "object"}),
            examples: Some(vec![ManifestExample {
                summary: format!("Example {schema_marker}"),
                input: json!({"id": "sample"}),
            }]),
            runtime: None,
            approved_at: None,
        }
    }

    fn list(epoch_seed: u8, sequence: &str, providers: Vec<ProviderSummary>) -> ListResponse {
        ListResponse {
            watch_epoch: epoch(epoch_seed),
            sequence: sequence.to_owned(),
            providers,
        }
    }

    fn changed_watch(epoch_seed: u8, sequence: &str) -> WatchResponse {
        WatchResponse {
            reset_required: false,
            watch_epoch: epoch(epoch_seed),
            sequence: sequence.to_owned(),
            changed: true,
        }
    }

    #[derive(Default)]
    struct MockState {
        lists: VecDeque<ListResponse>,
        describes: BTreeMap<ProviderId, VecDeque<ProviderDescription>>,
        watches: VecDeque<WatchResponse>,
        list_calls: usize,
        describe_calls: Vec<ProviderId>,
        watch_calls: usize,
    }

    struct MockApi {
        state: Mutex<MockState>,
    }

    impl MockApi {
        fn new() -> Self {
            Self {
                state: Mutex::new(MockState::default()),
            }
        }

        fn push_list(&self, response: ListResponse) {
            self.state.lock().unwrap().lists.push_back(response);
        }

        fn push_describe(&self, response: ProviderDescription) {
            self.state
                .lock()
                .unwrap()
                .describes
                .entry(response.provider_id)
                .or_default()
                .push_back(response);
        }

        fn push_watch(&self, response: WatchResponse) {
            self.state.lock().unwrap().watches.push_back(response);
        }

        fn list_calls(&self) -> usize {
            self.state.lock().unwrap().list_calls
        }

        fn describe_calls(&self) -> Vec<ProviderId> {
            self.state.lock().unwrap().describe_calls.clone()
        }

        fn watch_calls(&self) -> usize {
            self.state.lock().unwrap().watch_calls
        }
    }

    impl InterpreterApi for MockApi {
        fn list(&self) -> ApiFuture<'_, ListResponse> {
            let result = {
                let mut state = self.state.lock().unwrap();
                state.list_calls += 1;
                state.lists.pop_front().ok_or(ClientError::InvalidResponse)
            };
            Box::pin(async move { result })
        }

        fn describe(&self, provider_id: ProviderId) -> ApiFuture<'_, ProviderDescription> {
            let result = {
                let mut state = self.state.lock().unwrap();
                state.describe_calls.push(provider_id);
                match state.describes.get_mut(&provider_id) {
                    Some(queue) => queue.pop_front().ok_or(ClientError::InvalidResponse),
                    None => Err(ClientError::InvalidResponse),
                }
            };
            Box::pin(async move { result })
        }

        fn watch(&self, _request: WatchRequest) -> ApiFuture<'_, WatchResponse> {
            let response = {
                let mut state = self.state.lock().unwrap();
                state.watch_calls += 1;
                state.watches.pop_front()
            };
            Box::pin(async move {
                match response {
                    Some(response) => Ok(response),
                    None => std::future::pending::<Result<WatchResponse, ClientError>>().await,
                }
            })
        }

        fn call(&self, _request: CallRequest) -> ApiFuture<'_, CallResponse> {
            Box::pin(async { Err(ClientError::InvalidRequest) })
        }

        fn cancel(&self, _invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse> {
            Box::pin(async { Err(ClientError::InvalidRequest) })
        }
    }

    #[tokio::test]
    async fn only_approved_providers_are_exposed_and_described() {
        let api = MockApi::new();
        let approved = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        api.push_describe(description_from(&approved, "v1"));
        api.push_list(list(
            0xaa,
            "1",
            vec![
                approved,
                summary(2, "pending/one", ProviderStatus::Pending, &digest(2), false),
                summary(3, "revoked/one", ProviderStatus::Revoked, &digest(3), false),
                summary(
                    4,
                    "superseded/one",
                    ProviderStatus::Superseded,
                    &digest(4),
                    false,
                ),
                summary(
                    5,
                    "unregistered/one",
                    ProviderStatus::Unregistered,
                    &digest(5),
                    false,
                ),
            ],
        ));
        let catalog = Catalog::new();
        assert!(catalog.sync(&api).await.unwrap());
        let snapshot = catalog.snapshot();
        assert_eq!(snapshot.tools.len(), 1);
        let entry = snapshot.tools.get("interp_wiki__links").unwrap();
        assert_eq!(entry.provider_id, provider_id(1));
        assert_eq!(entry.name, "wiki/links");
        assert_eq!(entry.manifest_digest, digest(1));
        assert!(entry.connected);
        assert_eq!(entry.input_schema["x-test-schema"], json!("v1"));
        assert_eq!(entry.examples.len(), 1);
        assert_eq!(api.describe_calls(), vec![provider_id(1)]);
        assert!(snapshot.excluded.is_empty());
    }

    #[tokio::test]
    async fn describe_is_cached_by_provider_id_and_manifest_digest() {
        let api = MockApi::new();
        let v1 = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        api.push_describe(description_from(&v1, "v1"));
        api.push_list(list(0xaa, "1", vec![v1.clone()]));

        let catalog = Catalog::new();
        assert!(catalog.sync(&api).await.unwrap());
        assert_eq!(api.describe_calls().len(), 1);
        assert_eq!(
            catalog.snapshot().tools["interp_wiki__links"].input_schema["x-test-schema"],
            json!("v1")
        );

        api.push_list(list(0xaa, "2", vec![v1.clone()]));
        assert!(!catalog.sync(&api).await.unwrap());
        assert_eq!(
            api.describe_calls().len(),
            1,
            "same (provider_id, manifest_digest) must reuse the cached description"
        );
        assert_eq!(
            catalog.snapshot().tools["interp_wiki__links"].input_schema["x-test-schema"],
            json!("v1")
        );

        let v2 = summary(1, "wiki/links", ProviderStatus::Approved, &digest(2), true);
        api.push_describe(description_from(&v2, "v2"));
        api.push_list(list(0xaa, "3", vec![v2]));
        assert!(catalog.sync(&api).await.unwrap());
        assert_eq!(api.describe_calls().len(), 2);
        let entry = &catalog.snapshot().tools["interp_wiki__links"];
        assert_eq!(entry.manifest_digest, digest(2));
        assert_eq!(entry.input_schema["x-test-schema"], json!("v2"));
    }

    #[tokio::test]
    async fn refresh_provider_refetches_only_one_provider() {
        let api = MockApi::new();
        let v1 = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        let other = summary(
            2,
            "wiki/outline",
            ProviderStatus::Approved,
            &digest(2),
            true,
        );
        api.push_describe(description_from(&v1, "v1"));
        api.push_describe(description_from(&other, "other"));
        api.push_list(list(0xaa, "1", vec![v1, other]));

        let catalog = Catalog::new();
        assert!(catalog.sync(&api).await.unwrap());
        let mut changes = catalog.subscribe();
        assert_eq!(api.describe_calls().len(), 2);
        assert_eq!(api.list_calls(), 1);

        let mut v2 = summary(1, "wiki/links", ProviderStatus::Approved, &digest(3), false);
        v2.title = "Updated title".to_owned();
        api.push_describe(description_from(&v2, "v2"));
        assert!(
            catalog
                .refresh_provider(&api, provider_id(1))
                .await
                .unwrap()
        );
        assert_eq!(
            api.list_calls(),
            1,
            "refresh_provider must not call interpreter-list"
        );
        assert_eq!(api.describe_calls().len(), 3);
        changes.changed().await.unwrap();
        let snapshot = catalog.snapshot();
        let entry = &snapshot.tools["interp_wiki__links"];
        assert_eq!(entry.manifest_digest, digest(3));
        assert_eq!(entry.input_schema["x-test-schema"], json!("v2"));
        assert_eq!(entry.title, "Updated title");
        assert!(!entry.connected);
        assert_eq!(snapshot.tools.len(), 2);

        // A revoked description removes the tool from the catalog.
        let revoked = summary(1, "wiki/links", ProviderStatus::Revoked, &digest(3), false);
        api.push_describe(description_from(&revoked, "v3"));
        assert!(
            catalog
                .refresh_provider(&api, provider_id(1))
                .await
                .unwrap()
        );
        changes.changed().await.unwrap();
        let snapshot = catalog.snapshot();
        assert!(!snapshot.tools.contains_key("interp_wiki__links"));
        assert!(snapshot.tools.contains_key("interp_wiki__outline"));
    }

    #[tokio::test]
    async fn watch_changed_resyncs_and_notifies() {
        let api = Arc::new(MockApi::new());
        let a = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        api.push_describe(description_from(&a, "a"));
        api.push_list(list(0xaa, "1", vec![a.clone()]));
        let catalog = Arc::new(Catalog::new());
        assert!(catalog.sync(api.as_ref()).await.unwrap());
        let mut changes = catalog.subscribe();

        let b = summary(
            2,
            "wiki/outline",
            ProviderStatus::Approved,
            &digest(2),
            true,
        );
        api.push_describe(description_from(&b, "b"));
        api.push_list(list(0xaa, "2", vec![a, b]));
        api.push_watch(changed_watch(0xaa, "2"));
        let trait_api: Arc<dyn InterpreterApi> = api.clone();
        let handle = catalog.spawn_watch(trait_api);

        tokio::time::timeout(Duration::from_secs(2), changes.changed())
            .await
            .expect("watch changed must publish a new snapshot")
            .unwrap();
        let snapshot = catalog.snapshot();
        assert!(snapshot.tools.contains_key("interp_wiki__links"));
        assert!(snapshot.tools.contains_key("interp_wiki__outline"));
        assert_eq!(snapshot.sequence, "2");
        assert!(api.watch_calls() >= 1);
        drop(handle);
    }

    #[tokio::test]
    async fn watch_reset_required_resyncs_and_notifies() {
        let api = Arc::new(MockApi::new());
        let a = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        api.push_describe(description_from(&a, "a"));
        api.push_list(list(0xaa, "1", vec![a.clone()]));
        let catalog = Arc::new(Catalog::new());
        assert!(catalog.sync(api.as_ref()).await.unwrap());
        let mut changes = catalog.subscribe();

        let mut disconnected = a.clone();
        disconnected.connected = false;
        api.push_list(list(0xbb, "0", vec![disconnected]));
        api.push_watch(WatchResponse {
            reset_required: true,
            watch_epoch: epoch(0xbb),
            sequence: "0".to_owned(),
            changed: true,
        });
        let trait_api: Arc<dyn InterpreterApi> = api.clone();
        let handle = catalog.spawn_watch(trait_api);

        tokio::time::timeout(Duration::from_secs(2), changes.changed())
            .await
            .expect("reset_required must publish the resynced snapshot")
            .unwrap();
        let snapshot = catalog.snapshot();
        assert_eq!(snapshot.watch_epoch, epoch(0xbb));
        assert_eq!(snapshot.sequence, "0");
        assert!(!snapshot.tools["interp_wiki__links"].connected);
        assert_eq!(
            api.describe_calls().len(),
            1,
            "unchanged digest reuses the cached description after reset"
        );
        drop(handle);
    }

    #[tokio::test]
    async fn unchanged_tool_list_does_not_notify() {
        let api = Arc::new(MockApi::new());
        let a = summary(1, "wiki/links", ProviderStatus::Approved, &digest(1), true);
        api.push_describe(description_from(&a, "a"));
        api.push_list(list(0xaa, "1", vec![a.clone()]));
        let catalog = Arc::new(Catalog::new());
        assert!(catalog.sync(api.as_ref()).await.unwrap());
        let mut changes = catalog.subscribe();

        api.push_list(list(0xaa, "2", vec![a]));
        api.push_watch(changed_watch(0xaa, "2"));
        let trait_api: Arc<dyn InterpreterApi> = api.clone();
        let handle = catalog.spawn_watch(trait_api);

        let deadline = Instant::now() + Duration::from_secs(2);
        while api.list_calls() < 2 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(api.list_calls(), 2, "watch changed must trigger a resync");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!changes.has_changed().unwrap());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), changes.changed())
                .await
                .is_err(),
            "an identical published tool list must not notify subscribers"
        );
        drop(handle);
    }

    #[tokio::test]
    async fn colliding_provider_names_are_excluded_fail_closed() {
        let api = MockApi::new();
        let one = summary(1, "a/b__c", ProviderStatus::Approved, &digest(1), true);
        let two = summary(2, "a__b/c", ProviderStatus::Approved, &digest(2), true);
        api.push_describe(description_from(&one, "one"));
        api.push_describe(description_from(&two, "two"));
        api.push_list(list(0xaa, "1", vec![one, two]));
        let catalog = Catalog::new();
        catalog.sync(&api).await.unwrap();
        let snapshot = catalog.snapshot();
        assert!(snapshot.tools.is_empty());
        assert_eq!(snapshot.excluded.len(), 2);
        assert!(
            snapshot
                .excluded
                .iter()
                .all(|exclusion| exclusion.kind == NamingExclusionKind::Collision)
        );
    }
}
