package org.harmion.sdk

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
}

/** A persisted snapshot restored before any network result. */
data class SavedSubscription(
    val identity: AuthorizationIdentity,
    val items: Map<String, JSONObject>,
    val savedAtMicros: Long,
) {
    override fun toString(): String = "SavedSubscription(count=${items.size})"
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
