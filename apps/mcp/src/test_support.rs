//! Shared test doubles and fixture builders for `harmion-mcp` unit tests.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use harmion_client::protocol::domain::ContentId;
use harmion_client::protocol::interpreter::{
    CallRequest, CallResponse, CancelResponse, InvocationId, ListResponse, ManifestExample,
    ProviderDescription, ProviderId, ProviderOutcome, ProviderStatus, ProviderSummary,
    WatchRequest, WatchResponse,
};
use harmion_client::protocol::query::{Condition, QueryCursor};
use harmion_client::protocol::search::{
    SearchCoverage, SearchCursor, SearchField, SearchPage, SearchSemanticState, SearchSource,
};
use harmion_client::protocol::{SaveRequest, hex};
use harmion_client::{Error as ClientError, QueryPage};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::catalog::{ApiFuture, InterpreterApi};
use crate::tools::{DataFuture, HarmionDataApi};

/// 64-character lowercase hex for a byte repeated 32 times.
pub fn hex32(byte: u8) -> String {
    hex(&[byte; 32])
}

/// One recorded `HarmionDataApi` call.
#[derive(Clone, Debug, PartialEq)]
pub enum DataCall {
    Search {
        text: String,
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    },
    SearchNext {
        cursor: [u8; 32],
        limit: u32,
    },
    Get {
        content_id: [u8; 32],
        read_only: bool,
    },
    Query {
        condition: Condition,
        limit: u32,
        read_only: bool,
    },
    QueryNext {
        cursor: [u8; 32],
        limit: u32,
        read_only: bool,
    },
    Save {
        request: SaveRequest,
    },
}

/// Recording App API mock for standard-tool tests.
pub struct MockDataApi {
    calls: Mutex<Vec<DataCall>>,
    get_result: Mutex<Value>,
    get_read_only_result: Mutex<Value>,
    save_result: Mutex<Value>,
    search_result: Mutex<SearchPage>,
    query_result: Mutex<(Vec<Value>, Option<QueryCursor>)>,
}

impl Default for MockDataApi {
    fn default() -> Self {
        Self::new()
    }
}

impl MockDataApi {
    pub fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            get_result: Mutex::new(json!({"view": "writable"})),
            get_read_only_result: Mutex::new(json!({"view": "read_only"})),
            save_result: Mutex::new(json!({"saved": true})),
            search_result: Mutex::new(SearchPage {
                items: Vec::new(),
                next: None,
                source: SearchSource::Node,
                coverage: SearchCoverage::All,
                semantic: SearchSemanticState::Unavailable,
            }),
            query_result: Mutex::new((Vec::new(), None)),
        }
    }

    pub fn set_query_result(&self, items: Vec<Value>, next: Option<QueryCursor>) {
        *self.query_result.lock().unwrap() = (items, next);
    }

    pub fn calls(&self) -> Vec<DataCall> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: DataCall) {
        self.calls.lock().unwrap().push(call);
    }
}

impl HarmionDataApi for MockDataApi {
    fn search(
        &self,
        text: String,
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    ) -> DataFuture<'_, SearchPage> {
        self.record(DataCall::Search {
            text,
            fields,
            condition,
            limit,
        });
        let page = self.search_result.lock().unwrap().clone();
        Box::pin(async move { Ok(page) })
    }

    fn search_next(&self, cursor: SearchCursor, limit: u32) -> DataFuture<'_, SearchPage> {
        self.record(DataCall::SearchNext {
            cursor: cursor.0,
            limit,
        });
        let page = self.search_result.lock().unwrap().clone();
        Box::pin(async move { Ok(page) })
    }

    fn get(&self, content_id: ContentId, read_only: bool) -> DataFuture<'_, Value> {
        self.record(DataCall::Get {
            content_id: content_id.0,
            read_only,
        });
        let value = if read_only {
            self.get_read_only_result.lock().unwrap().clone()
        } else {
            self.get_result.lock().unwrap().clone()
        };
        Box::pin(async move { Ok(value) })
    }

    fn query(
        &self,
        condition: Condition,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        self.record(DataCall::Query {
            condition,
            limit,
            read_only,
        });
        let (items, next) = self.query_result.lock().unwrap().clone();
        Box::pin(async move { Ok(QueryPage { items, next }) })
    }

    fn query_next(
        &self,
        cursor: QueryCursor,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        self.record(DataCall::QueryNext {
            cursor: cursor.0,
            limit,
            read_only,
        });
        let (items, next) = self.query_result.lock().unwrap().clone();
        Box::pin(async move { Ok(QueryPage { items, next }) })
    }

    fn save(&self, request: SaveRequest) -> DataFuture<'_, Value> {
        self.record(DataCall::Save { request });
        let result = self.save_result.lock().unwrap().clone();
        Box::pin(async move { Ok(result) })
    }
}

/// Reply queued for one `interpreter-call`.
pub enum CallReply {
    Ok(CallResponse),
    Err(ClientError),
}

#[derive(Default)]
struct InterpreterState {
    lists: VecDeque<ListResponse>,
    describes: BTreeMap<ProviderId, VecDeque<ProviderDescription>>,
    call_replies: VecDeque<CallReply>,
    call_requests: Vec<CallRequest>,
    cancel_requests: Vec<InvocationId>,
    describe_calls: Vec<ProviderId>,
    list_calls: usize,
}

/// Recording Interpreter API mock. With a semaphore, `call` waits for a permit
/// so cancellation can be tested while the call is in flight.
pub struct MockInterpreterApi {
    state: Mutex<InterpreterState>,
    release: Option<Arc<Semaphore>>,
}

impl Default for MockInterpreterApi {
    fn default() -> Self {
        Self::new()
    }
}

impl MockInterpreterApi {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(InterpreterState::default()),
            release: None,
        }
    }

    pub fn with_release(release: Arc<Semaphore>) -> Self {
        Self {
            state: Mutex::new(InterpreterState::default()),
            release: Some(release),
        }
    }

    pub fn push_list(&self, response: ListResponse) {
        self.state.lock().unwrap().lists.push_back(response);
    }

    pub fn push_describe(&self, description: ProviderDescription) {
        self.state
            .lock()
            .unwrap()
            .describes
            .entry(description.provider_id)
            .or_default()
            .push_back(description);
    }

    pub fn push_call_ok(&self, response: CallResponse) {
        self.state
            .lock()
            .unwrap()
            .call_replies
            .push_back(CallReply::Ok(response));
    }

    pub fn push_call_err(&self, error: ClientError) {
        self.state
            .lock()
            .unwrap()
            .call_replies
            .push_back(CallReply::Err(error));
    }

    pub fn call_requests(&self) -> Vec<CallRequest> {
        self.state.lock().unwrap().call_requests.clone()
    }

    pub fn cancel_requests(&self) -> Vec<InvocationId> {
        self.state.lock().unwrap().cancel_requests.clone()
    }

    pub fn describe_calls(&self) -> Vec<ProviderId> {
        self.state.lock().unwrap().describe_calls.clone()
    }

    pub fn list_calls(&self) -> usize {
        self.state.lock().unwrap().list_calls
    }
}

impl InterpreterApi for MockInterpreterApi {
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
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn call(&self, request: CallRequest) -> ApiFuture<'_, CallResponse> {
        let reply = {
            let mut state = self.state.lock().unwrap();
            state.call_requests.push(request);
            state.call_replies.pop_front()
        };
        let release = self.release.clone();
        Box::pin(async move {
            if let Some(release) = release {
                match release.acquire().await {
                    Ok(permit) => permit.forget(),
                    Err(_) => return Err(ClientError::InvalidRequest),
                }
            }
            match reply {
                Some(CallReply::Ok(response)) => Ok(response),
                Some(CallReply::Err(error)) => Err(error),
                None => Err(ClientError::InvalidResponse),
            }
        })
    }

    fn cancel(&self, invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse> {
        self.state
            .lock()
            .unwrap()
            .cancel_requests
            .push(invocation_id);
        Box::pin(async { Ok(CancelResponse { cancelled: true }) })
    }
}

pub fn summary(
    seed: u8,
    name: &str,
    status: ProviderStatus,
    digest_byte: u8,
    connected: bool,
) -> ProviderSummary {
    ProviderSummary {
        provider_id: ProviderId([seed; 32]),
        owner_app_id: "cc".repeat(32),
        owner_app_name: Some("wiki-server".to_owned()),
        name: name.to_owned(),
        contract_version: 2,
        title: format!("Title {name}"),
        description: format!("Description {name}"),
        reads: vec!["wiki".to_owned()],
        manifest_digest: hex32(digest_byte),
        status,
        connected,
        max_concurrency: 8,
    }
}

pub fn description(summary: &ProviderSummary, schema_marker: &str) -> ProviderDescription {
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
        output_schema: json!({"type": "object", "x-test-output": schema_marker}),
        examples: Some(vec![ManifestExample {
            summary: format!("Example {schema_marker}"),
            input: json!({"id": "sample"}),
        }]),
        runtime: None,
        approved_at: None,
    }
}

pub fn list(epoch_byte: u8, sequence: &str, providers: Vec<ProviderSummary>) -> ListResponse {
    ListResponse {
        watch_epoch: hex32(epoch_byte),
        sequence: sequence.to_owned(),
        providers,
    }
}

pub fn call_response(
    provider: &ProviderSummary,
    invocation_byte: u8,
    outcome: ProviderOutcome,
) -> CallResponse {
    CallResponse {
        invocation_id: hex32(invocation_byte),
        provider_id: hex(&provider.provider_id.0),
        manifest_digest: provider.manifest_digest.clone(),
        outcome,
    }
}
