use super::*;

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
            .subscriptions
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
            .take(subscription)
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
        // `unsubscribe` may have run while this call was blocked. Its tombstone
        // means the caller no longer wants the subscription: drop the state and
        // unsubscribe on the wire instead of resurrecting it.
        let dropped = {
            let mut registry = client.subscriptions.lock().expect("subscriptions");
            registry.put_back(subscription, state)
        };
        if let Some(mut state) = dropped {
            let _ = client.tokio.block_on(client.client.unsubscribe(&mut state));
        }
        Ok(reply)
    });
    match result {
        Ok(reply) => reply,
        Err(reply) => reply,
    }
}

pub fn unsubscribe(handle: u64, subscription: u64) -> String {
    let taken = match with_client(handle, |client| {
        let mut registry = client.subscriptions.lock().expect("subscriptions");
        match registry.take(subscription) {
            Some(subscription) => Ok(Some(subscription)),
            None => {
                // The handle may be inside a blocking `subscription_next` call.
                // Remember the unsubscribe so that call drops the state instead
                // of reinserting it. Only real ids are remembered, so a bogus id
                // cannot grow the tombstone set.
                if subscription != 0
                    && subscription < client.next_subscription.load(Ordering::Relaxed)
                {
                    registry.cancelled.insert(subscription);
                }
                Ok(None)
            }
        }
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
