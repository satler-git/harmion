package org.harmion.sdk

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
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
    while (true) {
        var subscription: LiveSubscription? = null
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
                        nativeReply(HarmionNative.subscriptionNext(live.handle, live.id)) { it }
                    }
                } catch (error: HarmionException) {
                    if (error.code != "http_401") throw error
                    serialized<Nothing> { subscriptionExpired(live.identity, live.accessToken, error) }
                }
                // Don't publish a result from a poll spanning a change of authorization.
                serialized { checkedAuthorization(live.identity) }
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
                    try {
                        HarmionNative.unsubscribe(live.handle, live.id)
                    } finally {
                        HarmionNative.close(live.handle)
                    }
                }
            }
        }
        delay(RESET_DELAY_MILLIS)
    }
}

/** Each subscription owns an independent native handle until its final unsubscribe. */
private data class LiveSubscription(
    val handle: Long,
    val id: Long,
    val identity: AuthorizationIdentity,
    val accessToken: String,
)

private suspend fun HarmionSession.openSubscription(auth: CheckedAuthorization, condition: String): LiveSubscription {
    currentCoroutineContext().ensureActive()
    val ownedHandle = connect(auth)
    try {
        val id = nativeReply(HarmionNative.subscribe(ownedHandle, condition)) {
            it.getLong("subscription")
        }
        return LiveSubscription(ownedHandle, id, auth.stored.identity(), auth.stored.accessToken)
    } catch (error: Throwable) {
        HarmionNative.close(ownedHandle)
        if (error is HarmionException && error.code == "http_401") {
            subscriptionExpired(auth.stored.identity(), auth.stored.accessToken, error)
        }
        throw error
    }
}

internal suspend fun HarmionSession.subscriptionExpired(
    identity: AuthorizationIdentity,
    failedAccess: String,
    error: HarmionException,
): Nothing {
    refreshAfterFailure(identity, failedAccess)
    throw HarmionException("reauthorize", "subscription authorization expired; reconnect", error)
}

internal fun jsonStrings(json: JSONObject, name: String): List<String> {
    val array = json.optJSONArray(name) ?: return emptyList()
    return (0 until array.length()).map { array.getString(it) }
}
