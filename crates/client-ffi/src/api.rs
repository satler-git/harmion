//! JSON operations behind the SDK's JNI surface.
//!
//! Handles belong to one connected App API endpoint and one credential. The
//! Kotlin SDK owns token storage and UI; this layer owns protocol correctness,
//! certificate pinning and the subscription cache.
use crate::spec;
use harmion_client::{
    CacheNotification, CachePrincipal, Client, Subscription, SubscriptionCache,
    SubscriptionCacheState, SubscriptionNotification,
};
use harmion_protocol::{
    ConnectionInfo, MAX_EDIT_TOKEN_BYTES,
    connect::{ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest},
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

/// Upper bound on live client handles. The host must call `close`, but a host
/// that leaks handles must not grow this table without limit.
const MAX_CLIENTS: usize = 256;

fn at_client_capacity(count: usize) -> bool {
    count >= MAX_CLIENTS
}

/// Live subscriptions plus the cancel tombstones for handles that are inside a
/// blocking `subscription_next` call. A tombstone makes that call drop the
/// state instead of reinserting it, so `unsubscribe` cannot be undone.
#[derive(Default)]
struct SubscriptionRegistry {
    subscriptions: BTreeMap<u64, Subscription>,
    cancelled: BTreeSet<u64>,
}

impl SubscriptionRegistry {
    /// Take the state for an in-flight `subscription_next`.
    fn take(&mut self, id: u64) -> Option<Subscription> {
        self.subscriptions.remove(&id)
    }
    /// Reinsert the state taken by `take`. A cancel that arrived while the call
    /// was blocked wins: the state is returned so the caller unsubscribes it
    /// instead of resurrecting the subscription.
    fn put_back(&mut self, id: u64, state: Subscription) -> Option<Subscription> {
        if self.cancelled.remove(&id) {
            Some(state)
        } else {
            self.subscriptions.insert(id, state);
            None
        }
    }
}

#[derive(Default)]
struct CacheRegistry {
    caches: BTreeMap<u64, SubscriptionCache>,
    closed: BTreeSet<u64>,
}

/// A close for a cache that is not in the map leaves a tombstone so the
/// in-flight `cache_next` can drop it instead of reinserting. Bound the set: a
/// caller that closes arbitrary ids must not grow it forever (CF-2).
const MAX_CLOSED_TOMBSTONES: usize = 1024;

static CACHES: LazyLock<Mutex<CacheRegistry>> =
    LazyLock::new(|| Mutex::new(CacheRegistry::default()));

struct ClientHandle {
    tokio: tokio::runtime::Runtime,
    client: Client,
    subscriptions: Mutex<SubscriptionRegistry>,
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
        E::Unreachable => "unreachable".to_owned(),
        E::ResponseLost => "response_lost".to_owned(),
        E::ReauthenticationRequired => "reauthentication_required".to_owned(),
        E::CredentialReplaced => "credential_replaced".to_owned(),
        E::Api(api) => format!("http_{}", api.status),
        E::OAuth(code) => format!("oauth_{code}"),
        E::ProviderAttachRejected { code } => format!("provider_rejected_{code}"),
        E::Signer(_) => "signer".to_owned(),
    };
    let mut reply = json!({
        "ok": false,
        "error": {"code": code, "message": error.to_string()},
    });
    if let Some(api) = error.api() {
        if let Some(api_code) = &api.code {
            reply["error"]["api_code"] = json!(api_code.as_str());
        }
        reply["error"]["http_status"] = json!(api.status);
    }
    reply.to_string()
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
    let client = client_handle(handle)?;
    operation(&client)
}

/// Resolve a client handle to its shared handle. Callers that block must keep the
/// returned `Arc` for the whole call so a concurrent `close` cannot drop the
/// client under them (CF-3).
fn client_handle(handle: u64) -> Result<Arc<ClientHandle>, String> {
    CLIENTS
        .lock()
        .expect("client registry")
        .get(&handle)
        .cloned()
        .ok_or_else(|| error_reply("unknown_handle", format!("no client for handle {handle}")))
}

mod approvals;
mod cache;
mod client;
mod encoding;
mod merge;
mod originals;
mod owner;
mod query;
mod subscriptions;
pub use approvals::*;
pub use cache::*;
pub use client::*;
pub use encoding::*;
pub use merge::*;
pub use originals::*;
pub use owner::*;
pub use query::*;
pub use subscriptions::*;
#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod tests;
