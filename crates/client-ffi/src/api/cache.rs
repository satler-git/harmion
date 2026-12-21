use super::*;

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

fn put_cache_back(client: Option<Arc<ClientHandle>>, cache: u64, state: SubscriptionCache) {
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
    // Hold the same client the call used: if the handle was closed meanwhile, the
    // state would otherwise be dropped without unsubscribing on the wire (CF-1).
    if closed
        && let Some(mut state) = state
        && let Some(client) = client
    {
        client.tokio.block_on(state.close(Some(&client.client)));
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
    let client = match client_handle(handle) {
        Ok(client) => client,
        Err(reply) => {
            put_cache_back(None, cache, state);
            return reply;
        }
    };
    let result = if let Err(reply) = ensure_cache_client(&client, &state) {
        Err(reply)
    } else {
        client
            .tokio
            .block_on(state.subscribe(&client.client))
            .map_err(|error| failure(&error))
    };
    put_cache_back(Some(client), cache, state);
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
    let client = match client_handle(handle) {
        Ok(client) => client,
        Err(reply) => {
            put_cache_back(None, cache, state);
            return reply;
        }
    };
    let result = if let Err(reply) = ensure_cache_client(&client, &state) {
        Err(reply)
    } else {
        client
            .tokio
            .block_on(state.next(&client.client))
            .map_err(|error| failure(&error))
    };
    put_cache_back(Some(client), cache, state);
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
                if registry.closed.len() < MAX_CLOSED_TOMBSTONES {
                    registry.closed.insert(cache);
                }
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
