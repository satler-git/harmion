//! JSON operations behind the SDK's JNI surface.
//!
//! Handles belong to one connected App API endpoint and one credential. The
//! Kotlin SDK owns token storage and UI; this layer owns protocol correctness,
//! certificate pinning and the subscription cache.
use crate::spec;
use harmion_client::{
    CacheNotification, CachePrincipal, Client, OAuthTokenClient, Subscription, SubscriptionCache,
    SubscriptionCacheState, SubscriptionNotification,
};
use harmion_protocol::{
    ConnectionInfo, MAX_EDIT_TOKEN_BYTES,
    connect::{
        ConnectionApproval, ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest,
    },
    domain::ContentId,
    hex,
    query::QueryCursor,
    search::{SearchField, SearchItem, SearchPage},
    unhex, unhex_bytes,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
static CLIENTS: LazyLock<Mutex<BTreeMap<u64, Arc<ClientHandle>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
static NEXT_CACHE: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct CacheRegistry {
    caches: BTreeMap<u64, SubscriptionCache>,
    closed: BTreeSet<u64>,
}

static CACHES: LazyLock<Mutex<CacheRegistry>> =
    LazyLock::new(|| Mutex::new(CacheRegistry::default()));

struct ClientHandle {
    tokio: tokio::runtime::Runtime,
    client: Client,
    subscriptions: Mutex<BTreeMap<u64, Subscription>>,
    next_subscription: AtomicU64,
    /// Present for authorized app sessions; cache handles may only be used
    /// with the client that authorized the same principal.
    principal: Option<CachePrincipal>,
}

pub(crate) fn ok(value: Value) -> String {
    let mut object = match value {
        Value::Object(object) => object,
        other => {
            let mut object = serde_json::Map::new();
            object.insert("value".into(), other);
            object
        }
    };
    object.insert("ok".into(), Value::Bool(true));
    Value::Object(object).to_string()
}

pub(crate) fn error_reply(code: &str, message: impl Into<String>) -> String {
    json!({"ok": false, "error": {"code": code, "message": message.into()}}).to_string()
}

fn failure(error: &harmion_client::Error) -> String {
    use harmion_client::Error as E;
    let code = match error {
        E::Io(_) => "io".to_owned(),
        E::InvalidDiscovery => "invalid_discovery".to_owned(),
        E::InvalidRequest => "invalid_request".to_owned(),
        E::InvalidResponse => "invalid_response".to_owned(),
        E::Transport => "transport".to_owned(),
        E::Timeout => "timeout".to_owned(),
        E::Http(status) => format!("http_{status}"),
        E::OAuth(code) => format!("oauth_{code}"),
        E::ProviderAttachRejected { code } => format!("provider_rejected_{code}"),
        E::Signer(_) => "signer".to_owned(),
    };
    error_reply(&code, error.to_string())
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("harmion-sdk")
        .build()
        .map_err(|error| error.to_string())
}

fn with_client<T>(
    handle: u64,
    operation: impl FnOnce(&ClientHandle) -> Result<T, String>,
) -> Result<T, String> {
    let client = CLIENTS
        .lock()
        .expect("client registry")
        .get(&handle)
        .cloned()
        .ok_or_else(|| error_reply("unknown_handle", format!("no client for handle {handle}")))?;
    operation(&client)
}

/// Connects with a credential (hex 32 bytes) to one loopback App API endpoint.
pub fn connect(info: &str, credential_hex: &str) -> String {
    connect_inner(info, credential_hex, None)
}

/// Connects under an explicit app principal so cache writes can be checked
/// against the same client handle.
pub fn connect_with_client(info: &str, credential_hex: &str, client_id: &str) -> String {
    connect_inner(info, credential_hex, Some(client_id))
}

fn connect_inner(info: &str, credential_hex: &str, client_id: Option<&str>) -> String {
    let info: ConnectionInfo = match serde_json::from_str(info) {
        Ok(info) => info,
        Err(error) => return error_reply("invalid_connection", error.to_string()),
    };
    let credential: [u8; 32] = match unhex(credential_hex) {
        Ok(credential) => credential,
        Err(_) => return error_reply("invalid_credential", "credential must be 32 hex bytes"),
    };
    let principal = match client_id {
        Some(client_id) => {
            match CachePrincipal::new(info.cluster_id.clone(), info.node_id.clone(), client_id) {
                Ok(principal) => Some(principal),
                Err(error) => return failure(&error),
            }
        }
        None => None,
    };
    let client = match Client::new(info, credential) {
        Ok(client) => client.with_token_format(harmion_protocol::TokenFormat::V2),
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    let handle = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    CLIENTS.lock().expect("client registry").insert(
        handle,
        Arc::new(ClientHandle {
            tokio,
            client,
            subscriptions: Mutex::new(BTreeMap::new()),
            next_subscription: AtomicU64::new(1),
            principal,
        }),
    );
    ok(json!({"handle": handle}))
}

/// Unauthenticated client for connect-start/status/complete.
pub fn anonymous(info: &str) -> String {
    let info: ConnectionInfo = match serde_json::from_str(info) {
        Ok(info) => info,
        Err(error) => return error_reply("invalid_connection", error.to_string()),
    };
    let client = match Client::anonymous(info) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    let handle = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    CLIENTS.lock().expect("client registry").insert(
        handle,
        Arc::new(ClientHandle {
            tokio,
            client,
            subscriptions: Mutex::new(BTreeMap::new()),
            next_subscription: AtomicU64::new(1),
            principal: None,
        }),
    );
    ok(json!({"handle": handle}))
}

pub fn close(handle: u64) -> String {
    match CLIENTS.lock().expect("client registry").remove(&handle) {
        Some(_) => ok(json!({"closed": true})),
        None => ok(json!({"closed": false})),
    }
}

/// Escape hatch for admin operations that are not wrapped individually. The
/// body is raw canonical bytes; the response is JSON.
pub fn call_raw(handle: u64, operation: &str, body_hex: &str) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call(operation, &body))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Freeze the canonical HBS bytes before the app journals or sends the operation.
pub fn encode_batch(requests_json: &str) -> String {
    use harmion_protocol::batch::{
        BatchOperation, MAX_BATCH_OPERATIONS, SaveBatch, encode_save_batch,
    };
    let encode = || -> Result<_, String> {
        let requests: Vec<String> =
            serde_json::from_str(requests_json).map_err(|e| e.to_string())?;
        if !(1..=MAX_BATCH_OPERATIONS).contains(&requests.len()) {
            return Err("invalid batch count".into());
        }
        let mut operations = Vec::with_capacity(requests.len());
        let mut id = None;
        for json in requests {
            let request = spec::save_request(&json)?;
            id.get_or_insert(request.request_id);
            operations.push(BatchOperation {
                content_id: request.content_id,
                command: request.command,
            });
        }
        encode_save_batch(&SaveBatch {
            request_id: id.ok_or("empty batch")?,
            operations,
        })
        .map_err(|e| e.to_string())
    };
    match encode() {
        Ok(bytes) => ok(json!({"hex":harmion_protocol::hex(&bytes)})),
        Err(e) => error_reply("invalid_request", e),
    }
}

pub fn save(handle: u64, request_json: &str) -> String {
    let request = match spec::save_request(request_json) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.save(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn get(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.get(ContentId(content)))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn query(handle: u64, condition_json: &str, limit: u32) -> String {
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    let limit = limit.clamp(1, 32);
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.query(condition, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => ok(json!({
            "items": page.items,
            "next": page.next.map(|cursor| harmion_protocol::hex(&cursor.0)),
        })),
        Err(reply) => reply,
    }
}

pub fn query_next(handle: u64, cursor_hex: &str, limit: u32) -> String {
    let cursor = match unhex::<32>(cursor_hex) {
        Ok(cursor) => QueryCursor(cursor),
        Err(_) => return error_reply("invalid_cursor", "cursor must be 32 hex bytes"),
    };
    let limit = limit.clamp(1, 32);
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.query_next(cursor, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => ok(json!({
            "items": page.items,
            "next": page.next.map(|cursor| harmion_protocol::hex(&cursor.0)),
        })),
        Err(reply) => reply,
    }
}

fn search_fields(fields_json: &str) -> Result<Option<Vec<SearchField>>, String> {
    if fields_json.trim().is_empty() || fields_json.trim() == "null" {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(fields_json).map_err(|error| error.to_string())?;
    let array = value
        .as_array()
        .ok_or_else(|| "fields must be an array".to_owned())?;
    if array.is_empty() {
        return Ok(None);
    }
    let mut fields = Vec::with_capacity(array.len());
    for value in array {
        match value.get("type").and_then(Value::as_str) {
            Some("body") => fields.push(SearchField::Body),
            Some("attribute") => {
                let namespace = value
                    .get("namespace")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "attribute field is missing namespace".to_owned())?;
                let key = value
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "attribute field is missing key".to_owned())?;
                fields.push(SearchField::Attribute {
                    namespace: namespace.to_owned(),
                    key: key.to_owned(),
                });
            }
            _ => return Err("unknown search field type".to_owned()),
        }
    }
    Ok(Some(fields))
}

fn search_field_json(field: &SearchField) -> Value {
    match field {
        SearchField::Body => json!({"type": "body"}),
        SearchField::Attribute { namespace, key } => {
            json!({"type": "attribute", "namespace": namespace, "key": key})
        }
    }
}

fn search_item_json(item: &SearchItem) -> Value {
    json!({
        "id": hex(&item.id.0),
        "fields": item.fields.iter().map(|field| json!({
            "field": search_field_json(&field.field),
            "matched": field.matched,
            "excerpt": field.excerpt,
        })).collect::<Vec<_>>(),
    })
}

fn search_reply(page: SearchPage) -> String {
    let source = match page.source {
        harmion_protocol::search::SearchSource::Node => "node",
    };
    let coverage = match page.coverage {
        harmion_protocol::search::SearchCoverage::All => "all",
    };
    let semantic = match page.semantic {
        harmion_protocol::search::SearchSemanticState::Unavailable => "unavailable",
        harmion_protocol::search::SearchSemanticState::Building => "building",
        harmion_protocol::search::SearchSemanticState::Ready => "ready",
    };
    ok(json!({
        "items": page.items.iter().map(search_item_json).collect::<Vec<_>>(),
        "next": page.next.map(|cursor| hex(&cursor.0)),
        "source": source,
        "coverage": coverage,
        "semantic": semantic,
    }))
}

pub fn search(
    handle: u64,
    text: &str,
    fields_json: &str,
    condition_json: &str,
    limit: u32,
) -> String {
    if !(1..=32).contains(&limit) {
        return error_reply("invalid_request", "search limit must be between 1 and 32");
    }
    let fields = match search_fields(fields_json) {
        Ok(fields) => fields,
        Err(message) => return error_reply("invalid_request", message),
    };
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(
                client
                    .client
                    .search(text, fields.as_deref(), condition, limit),
            )
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => search_reply(page),
        Err(reply) => reply,
    }
}

pub fn search_next(handle: u64, cursor_hex: &str, limit: u32) -> String {
    if !(1..=32).contains(&limit) {
        return error_reply("invalid_request", "search limit must be between 1 and 32");
    }
    let cursor = match unhex::<32>(cursor_hex) {
        Ok(cursor) => harmion_protocol::search::SearchCursor(cursor),
        Err(_) => return error_reply("invalid_cursor", "cursor must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.search_next(cursor, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => search_reply(page),
        Err(reply) => reply,
    }
}

pub fn subscribe(handle: u64, condition_json: &str) -> String {
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    match with_client(handle, |client| {
        let subscription = client
            .tokio
            .block_on(client.client.subscribe(condition))
            .map_err(|error| failure(&error))?;
        let id = client.next_subscription.fetch_add(1, Ordering::Relaxed);
        client
            .subscriptions
            .lock()
            .expect("subscriptions")
            .insert(id, subscription);
        Ok(id)
    }) {
        Ok(subscription) => ok(json!({"subscription": subscription})),
        Err(reply) => reply,
    }
}

fn contents(
    subscription: &Subscription,
    only: Option<&[ContentId]>,
) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    let Some(entries) = subscription.contents() else {
        return map;
    };
    for (content, value) in entries {
        if only.is_some_and(|only| !only.contains(content)) {
            continue;
        }
        map.insert(harmion_protocol::hex(&content.0), value.clone());
    }
    map
}

pub fn subscription_next(handle: u64, subscription: u64) -> String {
    let taken = match with_client(handle, |client| {
        client
            .subscriptions
            .lock()
            .expect("subscriptions")
            .remove(&subscription)
            .ok_or_else(|| error_reply("unknown_subscription", "no such subscription"))
    }) {
        Ok(subscription) => subscription,
        Err(reply) => return reply,
    };
    let result = with_client(handle, |client| {
        let mut state = taken;
        let notification = client
            .tokio
            .block_on(client.client.subscription_next(&mut state))
            .map_err(|error| failure(&error));
        let reply = match &notification {
            Ok(SubscriptionNotification::SnapshotChunk) => ok(json!({"kind": "snapshot_chunk"})),
            Ok(SubscriptionNotification::SnapshotEnd) => ok(json!({
                "kind": "snapshot_end",
                "contents": contents(&state, None),
            })),
            Ok(SubscriptionNotification::Changes { upserted, removed }) => ok(json!({
                "kind": "changes",
                "upserted": upserted.iter().map(|id| harmion_protocol::hex(&id.0)).collect::<Vec<_>>(),
                "removed": removed.iter().map(|id| harmion_protocol::hex(&id.0)).collect::<Vec<_>>(),
                "contents": contents(&state, Some(upserted)),
            })),
            Ok(SubscriptionNotification::Idle) => ok(json!({"kind": "idle"})),
            Ok(SubscriptionNotification::ResetRequired) => ok(json!({"kind": "reset_required"})),
            Err(reply) => reply.clone(),
        };
        client
            .subscriptions
            .lock()
            .expect("subscriptions")
            .insert(subscription, state);
        Ok(reply)
    });
    match result {
        Ok(reply) => reply,
        Err(reply) => reply,
    }
}

pub fn unsubscribe(handle: u64, subscription: u64) -> String {
    let taken = match with_client(handle, |client| {
        Ok(client
            .subscriptions
            .lock()
            .expect("subscriptions")
            .remove(&subscription))
    }) {
        Ok(subscription) => subscription,
        Err(reply) => return reply,
    };
    let Some(mut subscription) = taken else {
        return ok(json!({"unsubscribed": false}));
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.unsubscribe(&mut subscription))
            .map_err(|error| failure(&error))
    }) {
        Ok(()) => ok(json!({"unsubscribed": true})),
        Err(reply) => reply,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CachePrincipalSpec {
    cluster_id: String,
    node_id: String,
    client_id: String,
}

fn cache_contents(contents: &BTreeMap<ContentId, Value>) -> serde_json::Map<String, Value> {
    contents
        .iter()
        .map(|(id, value)| (harmion_protocol::hex(&id.0), value.clone()))
        .collect()
}

fn put_cache_back(handle: u64, cache: u64, state: SubscriptionCache) {
    let mut state = Some(state);
    let closed = {
        let mut registry = CACHES.lock().expect("cache registry");
        if registry.closed.remove(&cache) {
            true
        } else {
            registry
                .caches
                .insert(cache, state.take().expect("cache state"));
            false
        }
    };
    if closed
        && let Some(mut state) = state
        && handle != 0
    {
        let _ = with_client(handle, |client| {
            client.tokio.block_on(state.close(Some(&client.client)));
            Ok(())
        });
    }
}

fn ensure_cache_client(client: &ClientHandle, cache: &SubscriptionCache) -> Result<(), String> {
    if client.principal.as_ref() == Some(cache.principal()) {
        Ok(())
    } else {
        Err(error_reply(
            "cache_principal_mismatch",
            "cache belongs to another authorization principal",
        ))
    }
}

fn take_cache(cache: u64) -> Result<SubscriptionCache, String> {
    CACHES
        .lock()
        .expect("cache registry")
        .caches
        .remove(&cache)
        .ok_or_else(|| error_reply("unknown_cache", format!("no cache for handle {cache}")))
}

/// Opens one persistent subscription cache. The host passes its private,
/// backup-excluded directory and the current non-secret authorization
/// principal. The cache itself refuses entries stored for another principal or
/// subscription condition.
pub fn cache_open(directory: &str, principal_json: &str, condition_json: &str) -> String {
    if directory.trim().is_empty() {
        return error_reply("invalid_cache", "cache directory is empty");
    }
    let principal: CachePrincipalSpec = match serde_json::from_str(principal_json) {
        Ok(principal) => principal,
        Err(error) => return error_reply("invalid_principal", error.to_string()),
    };
    let principal =
        match CachePrincipal::new(principal.cluster_id, principal.node_id, principal.client_id) {
            Ok(principal) => principal,
            Err(error) => return failure(&error),
        };
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    let cache = match SubscriptionCache::open(directory, principal, condition) {
        Ok(cache) => cache,
        Err(error) => return failure(&error),
    };
    let snapshot = cache.snapshot();
    let id = NEXT_CACHE.fetch_add(1, Ordering::Relaxed);
    CACHES
        .lock()
        .expect("cache registry")
        .caches
        .insert(id, cache);
    let state = match snapshot.state {
        SubscriptionCacheState::Unavailable => "unavailable",
        SubscriptionCacheState::Empty => "empty",
        SubscriptionCacheState::Ready => "ready",
    };
    ok(json!({
        "cache": id,
        "state": state,
        "saved_at_micros": snapshot.saved_at_micros,
        "items": cache_contents(&snapshot.contents),
    }))
}

pub fn cache_subscribe(handle: u64, cache: u64) -> String {
    let mut state = match take_cache(cache) {
        Ok(state) => state,
        Err(reply) => return reply,
    };
    let result = with_client(handle, |client| {
        ensure_cache_client(client, &state)?;
        client
            .tokio
            .block_on(state.subscribe(&client.client))
            .map_err(|error| failure(&error))
    });
    put_cache_back(handle, cache, state);
    match result {
        Ok(resumed) => ok(json!({"resumed": resumed})),
        Err(reply) => reply,
    }
}

pub fn cache_next(handle: u64, cache: u64) -> String {
    let mut state = match take_cache(cache) {
        Ok(state) => state,
        Err(reply) => return reply,
    };
    let result = with_client(handle, |client| {
        ensure_cache_client(client, &state)?;
        client
            .tokio
            .block_on(state.next(&client.client))
            .map_err(|error| failure(&error))
    });
    put_cache_back(handle, cache, state);
    let notification = match result {
        Ok(notification) => notification,
        Err(reply) => return reply,
    };
    match notification {
        CacheNotification::SnapshotChunk => ok(json!({"kind": "snapshot_chunk"})),
        CacheNotification::SnapshotEnd {
            contents,
            saved_at_micros,
            stored,
        } => ok(json!({
            "kind": "snapshot_end",
            "contents": cache_contents(&contents),
            "saved_at_micros": saved_at_micros,
            "stored": stored,
        })),
        CacheNotification::Changes {
            upserted,
            removed,
            contents,
            saved_at_micros,
            stored,
        } => ok(json!({
            "kind": "changes",
            "upserted": upserted.iter().map(|id| harmion_protocol::hex(&id.0)).collect::<Vec<_>>(),
            "removed": removed.iter().map(|id| harmion_protocol::hex(&id.0)).collect::<Vec<_>>(),
            "contents": cache_contents(&contents),
            "saved_at_micros": saved_at_micros,
            "stored": stored,
        })),
        CacheNotification::Idle => ok(json!({"kind": "idle"})),
        CacheNotification::ResetRequired => ok(json!({"kind": "reset_required"})),
    }
}

pub fn cache_close(handle: u64, cache: u64) -> String {
    let mut state = {
        let mut registry = CACHES.lock().expect("cache registry");
        match registry.caches.remove(&cache) {
            Some(state) => state,
            None => {
                // The handle may be inside a blocking cache_next call. Remember the
                // close so that call can unsubscribe and drop it instead of reinserting.
                registry.closed.insert(cache);
                return ok(json!({"closed": false}));
            }
        }
    };
    if handle != 0 {
        let _ = with_client(handle, |client| {
            client.tokio.block_on(state.close(Some(&client.client)));
            Ok(())
        });
    }
    ok(json!({"closed": true}))
}

pub fn connect_start(handle: u64, offer_json: &str) -> String {
    let offer: ConnectionOffer = match serde_json::from_str(offer_json) {
        Ok(offer) => offer,
        Err(error) => return error_reply("invalid_offer", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_start(&offer))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_status(handle: u64, request_json: &str) -> String {
    let request: ConnectionStatusRequest = match serde_json::from_str(request_json) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_status(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_complete(handle: u64, request_json: &str) -> String {
    let request: ConnectionCompleteRequest = match serde_json::from_str(request_json) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_complete(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_list(handle: u64) -> String {
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_list())
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_approve(handle: u64, approval_json: &str) -> String {
    let approval: ConnectionApproval = match serde_json::from_str(approval_json) {
        Ok(approval) => approval,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_approve(&approval))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn sync_status(handle: u64, update_hex: &str) -> String {
    let update = if update_hex.trim().is_empty() {
        None
    } else {
        match unhex::<32>(update_hex) {
            Ok(update) => Some(harmion_protocol::domain::UpdateId(update)),
            Err(_) => return error_reply("invalid_update_id", "update id must be 32 hex bytes"),
        }
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.sync_status(update))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => match serde_json::to_value(value) {
            Ok(value) => ok(json!({"response": value})),
            Err(error) => error_reply("serialize", error.to_string()),
        },
        Err(reply) => reply,
    }
}

/// Exchange a refresh token against the node's OAuth origin.
pub fn oauth_refresh(origin: &str, root_hex: &str, client_id: &str, refresh_token: &str) -> String {
    let root = match unhex_bytes(root_hex, 65536) {
        Ok(root) => root,
        Err(_) => return error_reply("invalid_root", "root must be hex"),
    };
    let client = match OAuthTokenClient::new(origin, &root) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    match tokio.block_on(client.refresh(client_id, refresh_token)) {
        Ok(tokens) => ok(json!({
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
            "expires_in": tokens.expires_in,
            "scope": tokens.scope,
        })),
        Err(error) => failure(&error),
    }
}

/// Random bytes for request ids, PKCE verifiers and connection ids.
pub fn random_hex(bytes: u32) -> String {
    let bytes = bytes.clamp(1, 64) as usize;
    let mut output = Vec::with_capacity(bytes);
    while output.len() < bytes {
        match harmion_client::random_id() {
            Ok(random) => output.extend_from_slice(&random),
            Err(_) => return error_reply("entropy", "random source unavailable"),
        }
    }
    output.truncate(bytes);
    ok(json!({"hex": harmion_protocol::hex(&output)}))
}

/// Requests an owner challenge for an operation. `target` and `session` are
/// optional 32-byte hex ids; the body is hex. The returned statement is what the
/// owner signs.
pub fn owner_challenge(
    handle: u64,
    operation: &str,
    target_hex: &str,
    body_hex: &str,
    session_hex: &str,
) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    let target = match parse_optional_id(target_hex) {
        Ok(target) => target,
        Err(_) => return error_reply("invalid_id", "target must be 32 hex bytes or empty"),
    };
    let session = match parse_optional_id(session_hex) {
        Ok(session) => session,
        Err(_) => return error_reply("invalid_id", "session must be 32 hex bytes or empty"),
    };
    let mut request = serde_json::Map::new();
    request.insert("operation".into(), json!(operation));
    if let Some(target) = target {
        request.insert("target".into(), json!(harmion_protocol::hex(&target)));
    }
    request.insert(
        "args_sha256".into(),
        json!(harmion_protocol::hex(&harmion_protocol::owner::args_hash(
            &body
        ))),
    );
    if let Some(session) = session {
        request.insert("session".into(), json!(harmion_protocol::hex(&session)));
    }
    let request = match serde_json::to_vec(&Value::Object(request)) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("owner-challenge", &request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Calls an operation with an owner assertion (armored SSHSIG).
pub fn call_with_owner(
    handle: u64,
    operation: &str,
    body_hex: &str,
    challenge_hex: &str,
    signature_pem: &str,
) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    let challenge: [u8; 32] = match unhex(challenge_hex) {
        Ok(challenge) => challenge,
        Err(_) => return error_reply("invalid_challenge", "challenge must be 32 hex bytes"),
    };
    if signature_pem.is_empty()
        || signature_pem.len() > harmion_protocol::owner::MAX_SSH_SIGNATURE_BYTES
    {
        return error_reply("invalid_signature", "signature must be an armored SSHSIG");
    }
    let assertion = harmion_client::OwnerAssertion {
        challenge,
        signature: signature_pem.as_bytes().to_vec(),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call_with(operation, &body, Some(&assertion)))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

fn parse_optional_id(text: &str) -> Result<Option<[u8; 32]>, ()> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    unhex::<32>(text).map(Some).map_err(|_| ())
}

/// Management view (Manage edit token) used for three-way merge.
pub fn inspect(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("inspect", &content))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Returns the conflict view (edit token and candidate groups) for a content.
pub fn conflicts(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("conflicts", &content))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

fn merge_request(
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> Result<harmion_protocol::resolution::MergeInputRequest, String> {
    let content = unhex::<32>(content_hex).map_err(|_| "content id must be 32 hex bytes")?;
    let token =
        unhex_bytes(token_hex, MAX_EDIT_TOKEN_BYTES).map_err(|_| "token must be hexadecimal")?;
    if token.len() != 32 {
        return Err("merge token must be 32 hex bytes".to_owned());
    }
    let left = unhex::<32>(left_hex).map_err(|_| "left version must be 32 hex bytes")?;
    let right = unhex::<32>(right_hex).map_err(|_| "right version must be 32 hex bytes")?;
    let part = if base_hex.trim().is_empty() {
        harmion_protocol::resolution::MergePart::Base(None)
    } else {
        let base = unhex::<32>(base_hex).map_err(|_| "base version must be 32 hex bytes")?;
        harmion_protocol::resolution::MergePart::Base(Some(harmion_domain::UpdateId(base)))
    };
    Ok(harmion_protocol::resolution::MergeInputRequest {
        content: harmion_domain::ContentId(content),
        token: harmion_protocol::EditToken(token),
        left: harmion_domain::UpdateId(left),
        right: harmion_domain::UpdateId(right),
        part,
    })
}

pub fn merge_input(
    handle: u64,
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> String {
    let request = match merge_request(content_hex, token_hex, left_hex, right_hex, base_hex) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.merge_input(request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn merge_plan(
    handle: u64,
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> String {
    let request = match merge_request(content_hex, token_hex, left_hex, right_hex, base_hex) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.merge_plan(request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_handles_and_bad_inputs_are_json_errors() {
        assert_eq!(
            serde_json::from_str::<Value>(&call_raw(9999, "get", "")).unwrap()["error"]["code"],
            "unknown_handle"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&get(9999, "zz")).unwrap()["error"]["code"],
            "invalid_content_id"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&connect("{}", "00")).unwrap()["error"]["code"],
            "invalid_connection"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&oauth_refresh("https://example.com", "00", "aa", "bb"))
                .unwrap()["error"]["code"],
            "invalid_discovery"
        );
        assert!(random_hex(32).contains("\"hex\""));
    }

    #[test]
    fn search_bridge_parses_fields_and_validates_before_network() {
        assert_eq!(search_fields("").unwrap(), None);
        assert_eq!(search_fields("[]").unwrap(), None);
        assert_eq!(
            search_fields(r#"[{"type":"body"}]"#).unwrap(),
            Some(vec![SearchField::Body])
        );
        assert!(search_fields(r#"[{"type":"unknown"}]"#).is_err());
        let condition = r#"{"type":"and","conditions":[]}"#;
        assert_eq!(
            serde_json::from_str::<Value>(&search(9999, "x", "", condition, 0)).unwrap()["error"]["code"],
            "invalid_request"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&search(9999, "x", "", condition, 33)).unwrap()["error"]
                ["code"],
            "invalid_request"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&search(9999, "x", "[]", condition, 32)).unwrap()["error"]
                ["code"],
            "unknown_handle"
        );
        let cursor = "00".repeat(32);
        assert_eq!(
            serde_json::from_str::<Value>(&search_next(9999, &cursor, 0)).unwrap()["error"]["code"],
            "invalid_request"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&search_next(9999, "zz", 32)).unwrap()["error"]["code"],
            "invalid_cursor"
        );
    }

    #[test]
    fn query_limits_are_clamped_before_authentication() {
        // The condition parses, then the handle lookup fails: clamp happens first
        // so a bad limit never reaches the network.
        let reply = query(9999, r#"{"type":"and","conditions":[]}"#, 999);
        assert_eq!(
            serde_json::from_str::<Value>(&reply).unwrap()["error"]["code"],
            "unknown_handle"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&query(9999, "nope", 1)).unwrap()["error"]["code"],
            "invalid_condition"
        );
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn cache_open_reports_unavailable_without_creating_a_scope_entry() {
        let directory = std::env::temp_dir().join(format!(
            "harmion-sdk-cache-{}-{}",
            std::process::id(),
            NEXT_CACHE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let reply = cache_open(
            directory.to_str().unwrap(),
            r#"{"cluster_id":"c","node_id":"n","client_id":"app"}"#,
            r#"{"type":"kind","kind":"capture"}"#,
        );
        let json: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["state"], "unavailable");
        assert_eq!(json["items"].as_object().unwrap().len(), 0);
        let handle = json["cache"].as_u64().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&cache_close(0, handle)).unwrap()["closed"],
            true
        );

        let unknown = cache_open(
            "",
            r#"{"cluster_id":"c","node_id":"n","client_id":"app"}"#,
            r#"{"type":"kind","kind":"capture"}"#,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&unknown).unwrap()["error"]["code"],
            "invalid_cache"
        );
        let _ = std::fs::remove_dir_all(directory);
    }
}

pub fn prepare_original(handle: u64, id: &str, name: &str, media: &str, data: &[u8]) -> String {
    let Ok(id) = unhex::<32>(id) else {
        return error_reply("invalid_content_id", "invalid content id");
    };
    if data.len() > harmion_protocol::MAX_ORIGINAL_BYTES || name.len() > 1024 || media.len() > 128 {
        return error_reply("too_large", "attachment exceeds limit");
    }
    let mut body = Vec::with_capacity(36 + name.len() + media.len() + data.len());
    body.extend(id);
    body.extend((name.len() as u16).to_be_bytes());
    body.extend((media.len() as u16).to_be_bytes());
    body.extend(name.as_bytes());
    body.extend(media.as_bytes());
    body.extend(data);
    match with_client(handle, |c| {
        c.tokio
            .block_on(c.client.call("original-prepare", &body))
            .map_err(|e| failure(&e))
    }) {
        Ok(response) => ok(json!({"response":response})),
        Err(error) => error,
    }
}
pub fn read_original(handle: u64, id: &str) -> Result<Vec<u8>, String> {
    let id =
        ContentId(unhex(id).map_err(|_| error_reply("invalid_content_id", "invalid content id"))?);
    with_client(handle, |c| {
        c.tokio
            .block_on(c.client.open_original(id))
            .map_err(|e| failure(&e))
    })
}

pub fn save_originals(handle: u64, json_request: &str, descriptors: &str) -> String {
    let build = || -> Result<Vec<u8>, ()> {
        let save = spec::save_request(json_request).map_err(|_| ())?;
        let desc: Vec<&str> = descriptors.split(',').collect();
        if !(1..=128).contains(&desc.len()) {
            return Err(());
        }
        let mut body = (desc.len() as u16).to_be_bytes().to_vec();
        for item in desc {
            let bytes = unhex_bytes(item, 8192).map_err(|_| ())?;
            body.extend((bytes.len() as u32).to_be_bytes());
            body.extend(bytes);
        }
        body.extend(harmion_protocol::encode_save_request(&save).map_err(|_| ())?);
        Ok(body)
    };
    let Ok(body) = build() else {
        return error_reply("invalid_request", "invalid original batch");
    };
    match with_client(handle, |c| {
        c.tokio
            .block_on(c.client.call("original-commit", &body))
            .map_err(|e| failure(&e))
    }) {
        Ok(response) => ok(json!({"response":response})),
        Err(err) => err,
    }
}
