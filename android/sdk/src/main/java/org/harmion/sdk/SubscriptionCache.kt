package org.harmion.sdk

import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONObject

/**
 * One observation of a persisted subscription.
 *
 * [Unavailable] means no complete snapshot was ever stored for the current
 * authorization principal and condition. A [Snapshot] with an empty [items]
 * map is a fetched empty result and must not be treated as unfetched.
 */
sealed interface CachedSubscriptionEvent {
    data object Unavailable : CachedSubscriptionEvent

    /** The node reset the subscription; the previous snapshot remains visible until replaced. */
    data object Refetching : CachedSubscriptionEvent

    data class Snapshot(
        val items: Map<String, JSONObject>,
        val savedAtMicros: Long,
        /** False while the snapshot comes from disk; true after a live snapshot or change. */
        val live: Boolean,
    ) : CachedSubscriptionEvent {
        // JSONObject.toString() carries content bodies; keep diagnostics to a count.
        override fun toString(): String = "Snapshot(count=${items.size}, live=$live)"
    }

    /**
     * Only the Content IDs that changed or were removed since the previous
     * event, with the views for [changedIds]. Unchanged items are represented
     * by the previous snapshot or change event and must be reused.
     */
    data class Changes(
        val changedIds: List<String>,
        val removedIds: List<String>,
        val items: Map<String, JSONObject>,
        val savedAtMicros: Long,
        val live: Boolean,
    ) : CachedSubscriptionEvent {
        override fun toString(): String =
            "Changes(changed=${changedIds.size}, removed=${removedIds.size}, live=$live)"
    }
}

/** A persisted snapshot restored before any network result. */
data class SavedSubscription(
    val identity: AuthorizationIdentity,
    val items: Map<String, JSONObject>,
    val savedAtMicros: Long,
) {
    override fun toString(): String = "SavedSubscription(count=${items.size})"
}

/**
 * A stored snapshot whose native cache handle is still open.
 *
 * Pass it to [HarmionSession.observeCached] to let the live subscription reuse
 * the same handle and avoid reading the cache file twice. Ownership transfers
 * to the flow; call [close] if it will not be passed to a session. [close] is
 * idempotent, and a closed instance is ignored as "not preloaded".
 */
class PreloadedSubscription internal constructor(
    val identity: AuthorizationIdentity,
    val items: Map<String, JSONObject>,
    val savedAtMicros: Long,
    handle: Long,
) : AutoCloseable {
    private val lock = Any()
    private var handle = handle
    private var closed = false

    internal val isOpen: Boolean
        get() = synchronized(lock) { !closed && handle != 0L }

    internal fun takeHandle(): Long =
        synchronized(lock) {
            if (closed) return 0L
            closed = true
            val taken = handle
            handle = 0L
            taken
        }

    override fun close() {
        val taken =
            synchronized(lock) {
                if (closed) return
                closed = true
                handle.also { handle = 0L }
            }
        if (taken != 0L) {
            runCatching { nativeReply(HarmionNative.cacheClose(0L, taken)) { it } }
        }
    }

    override fun toString(): String = "PreloadedSubscription(count=${items.size})"
}

internal data class NativeCache(
    val handle: Long,
    val state: String,
    val items: Map<String, JSONObject>,
    val savedAtMicros: Long?,
) {
    override fun toString(): String = "NativeCache(state=$state, count=${items.size})"
}

internal fun jsonContents(json: JSONObject?): Map<String, JSONObject> {
    if (json == null) return emptyMap()
    val map = mutableMapOf<String, JSONObject>()
    for (key in json.keys()) {
        json.optJSONObject(key)?.let { map[key] = it }
    }
    return map
}

internal fun AuthorizationIdentity.scopeJson(): String =
    JSONObject()
        .put("cluster_id", clusterId)
        .put("node_id", nodeId)
        .put("client_id", clientId)
        .toString()
