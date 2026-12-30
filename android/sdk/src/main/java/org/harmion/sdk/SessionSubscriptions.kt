package org.harmion.sdk

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.nativeReply
import org.json.JSONObject

internal const val RESET_DELAY_MILLIS = 1000L

/**
 * Live subscription. A reset (process restart, expired cursor or changed
 * grants) is reported and then re-subscribed after fetching a new snapshot.
 */
internal fun HarmionSession.observeEvents(
    condition: JSONObject,
    expected: AuthorizationIdentity?,
): Flow<SubscriptionEvent> = flow {
    val conditionJson = condition.toString()
    var identity = expected
    var attempted = false
    while (true) {
        if (attempted) clearConnectionCache()
        attempted = true
        var subscription: LiveSubscription? = null
        var reconnect = false
        try {
            serialized {
                ensureRunning()
                val auth = readyAuthorization(identity)
                identity = auth.stored.identity()
                // Publish before leaving the IO context: cancellation may discard its result.
                subscription = openSubscription(auth, conditionJson)
            }
            val live = checkNotNull(subscription)
            while (true) {
                val event = try {
                    // The long poll must not hold sessionMutex or delay saves.
                    withContext(Dispatchers.IO) {
                        nativeReply(bridge.subscriptionNext(live.handle, live.id)) { it }
                    }
                } catch (error: HarmionException) {
                    if (error.code != "http_401") {
                        if (error.invalidatesConnectionCache()) clearConnectionCache()
                        throw error
                    }
                    clearConnectionCache()
                    serialized { subscriptionExpired(live.identity, live.accessToken, error) }
                    reconnect = true
                    null
                }
                if (event == null) break
                // Don't publish a result from a poll spanning a change of authorization.
                if (event.getString("kind") != "snapshot_chunk") {
                    serialized { checkedAuthorization(live.identity) }
                }
                when (val kind = event.getString("kind")) {
                    "snapshot_chunk" -> emit(SubscriptionEvent.SnapshotChunk)
                    "snapshot_end" ->
                        emit(SubscriptionEvent.SnapshotEnd(jsonContents(event.optJSONObject("contents"))))
                    "changes" ->
                        emit(
                            SubscriptionEvent.Changes(
                                upserted = jsonStrings(event, "upserted"),
                                removed = jsonStrings(event, "removed"),
                                contents = jsonContents(event.optJSONObject("contents")),
                            ),
                        )
                    "idle" -> emit(SubscriptionEvent.Idle)
                    "reset_required" -> {
                        emit(SubscriptionEvent.ResetRequired)
                        break
                    }
                    else -> throw HarmionException("invalid_response", "unknown event $kind")
                }
            }
        } finally {
            subscription?.let { live ->
                withContext(NonCancellable + Dispatchers.IO) {
                    live.resource.release()
                }
            }
        }
        if (!reconnect) delay(RESET_DELAY_MILLIS)
    }
}

/** Each subscription owns an independent native handle until its final unsubscribe. */
private data class LiveSubscription(
    val resource: SessionResource,
    val handle: Long,
    val id: Long,
    val identity: AuthorizationIdentity,
    val accessToken: String,
)

private suspend fun HarmionSession.openSubscription(auth: CheckedAuthorization, condition: String): LiveSubscription {
    var current = auth
    var refreshed = false
    while (true) {
        currentCoroutineContext().ensureActive()
        val resource =
            trackResource()
                ?: throw HarmionException("node_unavailable", "the Harmion session is closed")
        try {
            val ownedHandle = connect(current)
            if (!resource.attachClient(ownedHandle)) {
                throw HarmionException("node_unavailable", "the Harmion session is closed")
            }
            val id = nativeReply(bridge.subscribe(ownedHandle, condition)) {
                it.getLong("subscription")
            }
            if (!resource.attachSubscription(id)) {
                throw HarmionException("node_unavailable", "the Harmion session is closed")
            }
            return LiveSubscription(
                resource = resource,
                handle = ownedHandle,
                id = id,
                identity = current.stored.identity(),
                accessToken = current.stored.accessToken,
            )
        } catch (error: Throwable) {
            resource.release()
            if (error is HarmionException && error.code == "http_401") {
                clearConnectionCache()
                if (refreshed) {
                    throw HarmionException(
                        "reauthorize",
                        "subscription authorization expired; reconnect",
                        error,
                    )
                }
                current = subscriptionExpired(current.stored.identity(), current.stored.accessToken, error)
                refreshed = true
                continue
            }
            if (error is HarmionException && error.invalidatesConnectionCache()) clearConnectionCache()
            throw error
        }
    }
}

internal suspend fun HarmionSession.subscriptionExpired(
    identity: AuthorizationIdentity,
    failedAccess: String,
    error: HarmionException,
): CheckedAuthorization =
    try {
        // A successful refresh lets the caller reconnect with the new access token.
        refreshAfterFailure(identity, failedAccess)
    } catch (failure: HarmionException) {
        if (failure.code == "not_authorized" || failure.code == "http_401" ||
            failure.code.startsWith("oauth_")
        ) {
            throw HarmionException("reauthorize", "subscription authorization expired; reconnect", failure)
        }
        throw failure
    }

internal fun jsonStrings(json: JSONObject, name: String): List<String> {
    val array = json.optJSONArray(name) ?: return emptyList()
    return (0 until array.length()).map { array.getString(it) }
}
