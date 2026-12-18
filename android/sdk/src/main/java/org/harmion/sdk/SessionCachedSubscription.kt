package org.harmion.sdk

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONObject

/**
 * Persistent subscription observation.
 *
 * Emits the stored snapshot (or [CachedSubscriptionEvent.Unavailable]) from
 * the stored credentials before any node or token work, then checks the
 * authorization against the current node and opens the live stream. Mote
 * also calls [Harmion.loadSaved] on cold start to avoid waiting for the flow
 * to start.
 *
 * A reset emits [CachedSubscriptionEvent.Refetching] and keeps the previous
 * snapshot visible; the replacement becomes visible only after the new
 * `snapshot_end`.
 */
internal fun HarmionSession.observeCachedEvents(
    condition: JSONObject,
    expected: AuthorizationIdentity?,
): Flow<CachedSubscriptionEvent> = flow {
    val conditionJson = condition.toString()
    var identity = expected

    // Offline-first: emit the stored snapshot using the stored credentials before
    // any node or token work. The live loop below reopens it under the checked
    // authorization and resumes from its cursor.
    val stored = try {
        withContext(Dispatchers.IO) { store.load() }
    } catch (error: CancellationException) {
        throw error
    } catch (_: Exception) {
        null
    }
    val local = stored?.identity()
    if (local != null && (expected == null || local == expected)) {
        try {
            val opened = withContext(Dispatchers.IO) { openCache(local, conditionJson) }
            try {
                if (opened.state == "unavailable") {
                    emit(CachedSubscriptionEvent.Unavailable)
                } else {
                    emit(
                        CachedSubscriptionEvent.Snapshot(
                            opened.items,
                            opened.savedAtMicros ?: 0L,
                            live = false,
                        ),
                    )
                }
            } finally {
                withContext(NonCancellable + Dispatchers.IO) {
                    runCatching { nativeReply(HarmionNative.cacheClose(0L, opened.handle)) { it } }
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            emit(CachedSubscriptionEvent.Unavailable)
        }
    } else {
        emit(CachedSubscriptionEvent.Unavailable)
    }
    while (true) {
        var subscription: LiveCachedSubscription? = null
        var unattachedCache = 0L
        try {
            val auth = serialized {
                ensureRunning()
                readyAuthorization(identity)
            }
            identity = auth.stored.identity()
            val opened = withContext(Dispatchers.IO) {
                openCache(auth.stored.identity(), conditionJson)
            }
            unattachedCache = opened.handle
            var index = if (opened.state == "unavailable") null else opened.items.toMutableMap()
            val live = serialized {
                ensureRunning()
                val current = readyAuthorization(identity)
                identity = current.stored.identity()
                val handle = connect(current)
                try {
                    nativeReply(HarmionNative.cacheSubscribe(handle, opened.handle)) { }
                } catch (error: Throwable) {
                    HarmionNative.close(handle)
                    throw error
                }
                // Ownership of the cache handle transfers to the live subscription.
                unattachedCache = 0L
                LiveCachedSubscription(
                    handle = handle,
                    cache = opened.handle,
                    identity = current.stored.identity(),
                    accessToken = current.stored.accessToken,
                )
            }
            subscription = live
            var resets = 0
            while (true) {
                val event = try {
                    withContext(Dispatchers.IO) {
                        nativeReply(HarmionNative.cacheNext(live.handle, live.cache)) { it }
                    }
                } catch (error: HarmionException) {
                    if (error.code != "http_401") throw error
                    serialized<Nothing> { subscriptionExpired(live.identity, live.accessToken, error) }
                }
                // Don't publish a result from a poll spanning a change of authorization.
                serialized { checkedAuthorization(live.identity) }
                when (val kind = event.getString("kind")) {
                    "snapshot_chunk" -> Unit
                    "snapshot_end" -> {
                        resets = 0
                        val contents = jsonContents(event.optJSONObject("contents"))
                        index = contents.toMutableMap()
                        emit(
                            CachedSubscriptionEvent.Snapshot(
                                contents,
                                event.optLong("saved_at_micros", 0L),
                                live = true,
                            ),
                        )
                    }
                    "changes" -> {
                        val updated =
                            index ?: throw HarmionException("invalid_response", "change before snapshot")
                        jsonStrings(event, "removed").forEach(updated::remove)
                        updated.putAll(jsonContents(event.optJSONObject("contents")))
                        index = updated
                        emit(
                            CachedSubscriptionEvent.Snapshot(
                                updated.toMap(),
                                event.optLong("saved_at_micros", 0L),
                                live = true,
                            ),
                        )
                    }
                    "idle" -> Unit
                    // The native cache keeps the previous file visible while it
                    // starts a fresh staged subscription.
                    "reset_required" -> {
                        if (++resets > 3) {
                            throw HarmionException(
                                "subscription_reset_limit",
                                "too many subscription resets",
                            )
                        }
                        emit(CachedSubscriptionEvent.Refetching)
                    }
                    else -> throw HarmionException("invalid_response", "unknown event $kind")
                }
            }
        } finally {
            subscription?.let { live ->
                withContext(NonCancellable + Dispatchers.IO) {
                    try {
                        runCatching { nativeReply(HarmionNative.cacheClose(live.handle, live.cache)) { it } }
                    } finally {
                        HarmionNative.close(live.handle)
                    }
                }
            }
            if (unattachedCache != 0L) {
                withContext(NonCancellable + Dispatchers.IO) {
                    runCatching {
                        nativeReply(HarmionNative.cacheClose(0L, unattachedCache)) { it }
                    }
                }
            }
        }
        delay(RESET_DELAY_MILLIS)
    }
}

/** The cache handle owns the native subscription and its resume cursor. */
private data class LiveCachedSubscription(
    val handle: Long,
    val cache: Long,
    val identity: AuthorizationIdentity,
    val accessToken: String,
)

private fun HarmionSession.openCache(identity: AuthorizationIdentity, condition: String): NativeCache {
    val reply =
        nativeReply(
            HarmionNative.cacheOpen(
                context.noBackupFilesDir.absolutePath,
                identity.scopeJson(),
                condition,
            ),
        ) { it }
    val handle = reply.optLong("cache", 0L)
    return try {
        NativeCache(
            handle = handle,
            state = reply.optString("state"),
            items = jsonContents(reply.optJSONObject("items")),
            savedAtMicros =
                if (reply.has("saved_at_micros") && !reply.isNull("saved_at_micros")) {
                    reply.getLong("saved_at_micros")
                } else {
                    null
                },
        )
    } catch (error: Exception) {
        if (handle != 0L) {
            runCatching { nativeReply(HarmionNative.cacheClose(0L, handle)) { it } }
        }
        throw error
    }
}
