package org.harmion.sdk

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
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
    preloaded: PreloadedSubscription? = null,
): Flow<CachedSubscriptionEvent> = flow {
    val conditionJson = condition.toString()
    var identity = expected

    // The offline-first handle is kept open and reused by the live subscription
    // when it belongs to the same principal, so startup reads the cache file once.
    var pendingCache: NativeCache? = null
    var pendingIdentity: AuthorizationIdentity? = null
    var index: MutableMap<String, JSONObject>? = null

    try {
        // Offline-first: emit the stored snapshot using the stored credentials before
        // any node or token work. The live loop below reuses this handle or opens it
        // under the checked authorization and resumes from its cursor.
        var local: AuthorizationIdentity? = null
        var localLoaded = false
        suspend fun loadLocal(): AuthorizationIdentity? {
            if (!localLoaded) {
                localLoaded = true
                local =
                    try {
                        withContext(Dispatchers.IO) { store.load()?.identity() }
                    } catch (error: CancellationException) {
                        throw error
                    } catch (_: Exception) {
                        null
                    }
            }
            return local
        }
        var usedPreloaded = false
        if (preloaded != null) {
            val preloadedIdentity = preloaded.identity
            val matchesExpected = expected == null || preloadedIdentity == expected
            // A caller that already authorized a concrete principal proved the stored
            // identity; only an unscoped observation has to decrypt the token store here.
            val matchesStored = expected != null || loadLocal() == preloadedIdentity
            if (preloaded.isOpen &&
                matchesExpected &&
                matchesStored
            ) {
                val handle = preloaded.takeHandle()
                if (handle != 0L) {
                    val opened =
                        NativeCache(
                            handle = handle,
                            state = if (preloaded.items.isEmpty()) "empty" else "ready",
                            items = preloaded.items,
                            savedAtMicros = preloaded.savedAtMicros,
                        )
                    pendingCache = opened
                    pendingIdentity = preloadedIdentity
                    emit(
                        CachedSubscriptionEvent.Snapshot(
                            opened.items,
                            opened.savedAtMicros ?: 0L,
                            live = false,
                        ),
                    )
                    usedPreloaded = true
                }
            }
            if (!usedPreloaded) preloaded.close()
        }
        if (!usedPreloaded) {
            val localIdentity = loadLocal()
            if (localIdentity != null && (expected == null || localIdentity == expected)) {
                try {
                    val opened = withContext(Dispatchers.IO) { openCache(localIdentity, conditionJson) }
                    pendingCache = opened
                    pendingIdentity = localIdentity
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
                } catch (error: CancellationException) {
                    throw error
                } catch (_: Exception) {
                    emit(CachedSubscriptionEvent.Unavailable)
                }
            } else {
                emit(CachedSubscriptionEvent.Unavailable)
            }
        }

        var attempted = false
        while (true) {
            if (attempted) clearConnectionCache()
            attempted = true
            var subscription: LiveCachedSubscription? = null
            var unattachedCache = 0L
            var reconnect = false
            try {
                val live = serialized {
                    ensureRunning()
                    val current = readyAuthorization(identity)
                    identity = current.stored.identity()
                    val opened = if (pendingCache != null && pendingIdentity == identity) {
                        val taken = pendingCache!!
                        pendingCache = null
                        pendingIdentity = null
                        taken
                    } else {
                        val stale = pendingCache
                        pendingCache = null
                        pendingIdentity = null
                        if (stale != null && stale.handle != 0L) {
                            runCatching { nativeReply(bridge.cacheClose(0L, stale.handle)) { it } }
                        }
                        openCache(identity, conditionJson)
                    }
                    index = if (opened.state == "unavailable") null else opened.items.toMutableMap()
                    unattachedCache = opened.handle
                    val handle = connect(current)
                    try {
                        nativeReply(bridge.cacheSubscribe(handle, opened.handle)) { }
                    } catch (error: Throwable) {
                        bridge.close(handle)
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
                            nativeReply(bridge.cacheNext(live.handle, live.cache)) { it }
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
                    val kind = event.getString("kind")
                    // Chunks and idle polls do not publish data. Check the authorization
                    // only for events that can change what the app sees, using the
                    // session's cached discovery and token store.
                    if (kind != "snapshot_chunk" && kind != "idle") {
                        serialized { checkedAuthorization(live.identity) }
                    }
                    when (kind) {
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
                            val removedIds = jsonStrings(event, "removed")
                            val changedIds = jsonStrings(event, "upserted")
                            val contents = jsonContents(event.optJSONObject("contents"))
                            removedIds.forEach(updated::remove)
                            updated.putAll(contents)
                            index = updated
                            if (changedIds.isNotEmpty() || removedIds.isNotEmpty()) {
                                emit(
                                    CachedSubscriptionEvent.Changes(
                                        changedIds = changedIds,
                                        removedIds = removedIds,
                                        items = contents,
                                        savedAtMicros = event.optLong("saved_at_micros", 0L),
                                        live = true,
                                    ),
                                )
                            }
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
                            runCatching { nativeReply(bridge.cacheClose(live.handle, live.cache)) { it } }
                        } finally {
                            bridge.close(live.handle)
                        }
                    }
                }
                if (unattachedCache != 0L) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        runCatching {
                            nativeReply(bridge.cacheClose(0L, unattachedCache)) { it }
                        }
                    }
                }
            }
            if (!reconnect) delay(RESET_DELAY_MILLIS)
        }
    } finally {
        val leftover = pendingCache
        pendingCache = null
        pendingIdentity = null
        if (leftover != null && leftover.handle != 0L) {
            withContext(NonCancellable + Dispatchers.IO) {
                runCatching {
                    nativeReply(bridge.cacheClose(0L, leftover.handle)) { it }
                }
            }
        }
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
            bridge.cacheOpen(
                cacheDirectory,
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
            runCatching { nativeReply(bridge.cacheClose(0L, handle)) { it } }
        }
        throw error
    }
}
