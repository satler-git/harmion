package org.harmion.sdk

import org.json.JSONArray
import org.json.JSONObject

/** One subscription notification, normalized for Kotlin callers. */
sealed interface SubscriptionEvent {
    data object SnapshotChunk : SubscriptionEvent

    data class SnapshotEnd(val contents: Map<String, JSONObject>) : SubscriptionEvent

    data class Changes(
        val upserted: List<String>,
        val removed: List<String>,
        val contents: Map<String, JSONObject>,
    ) : SubscriptionEvent

    data object Idle : SubscriptionEvent

    data object ResetRequired : SubscriptionEvent
}

/**
 * A save receipt. [editToken] is the basis this write produced and is returned
 * even when [view] is null, so an accepted save never leaves the caller on an
 * older basis. [view] is null when the node accepted the save but the read
 * response exceeded its size limit; [viewError] then says why. A null view is
 * not a deletion.
 */
data class SaveResult(
    val updateId: String,
    val editToken: String,
    val createdAt: Long?,
    val updatedAt: Long?,
    /** Conflicted field references; empty when the receipt withheld them. */
    val conflicts: JSONArray?,
    val deletionConflict: Boolean,
    val view: JSONObject?,
    val viewError: String? = null,
) {
    /** Whether this save left the Content in a field or deletion conflict. */
    val conflicted: Boolean
        get() = deletionConflict || (conflicts?.length() ?: 0) > 0
}

internal fun saveResultFrom(response: JSONObject): SaveResult {
    val updateId =
        (response.opt("update_id") as? String)?.takeIf { it.isNotBlank() }
            ?: throw HarmionException("invalid_response", "save response has no update_id")
    val editToken = response.optString("edit_token").takeIf { it.isNotEmpty() }.orEmpty()
    val view = response.optJSONObject("view")
    return SaveResult(
        updateId = updateId,
        editToken = editToken,
        createdAt = response.optString("created_at").toLongOrNull(),
        updatedAt = response.optString("updated_at").toLongOrNull(),
        conflicts = response.optJSONArray("conflicts"),
        deletionConflict = response.optBoolean("deletion_conflict"),
        view = view,
        viewError = response.optString("view_error").ifEmpty { null },
    )
}

/** Non-secret identity of a node authorization. A new approval can change [clientId]. */
data class AuthorizationIdentity(val clusterId: String, val nodeId: String, val clientId: String)

data class QueryPage(val items: List<JSONObject>, val next: String?)

data class SearchPage(val items: List<JSONObject>, val next: String?)

internal fun searchPageFrom(response: JSONObject): SearchPage {
    val items =
        response.optJSONArray("items")?.let { array ->
            (0 until array.length()).map { array.getJSONObject(it) }
        } ?: emptyList()
    return SearchPage(items = items, next = pageCursor(response))
}

/** `optString` renders JSON null as the string "null"; a missing or null cursor is terminal. */
internal fun pageCursor(response: JSONObject): String? =
    if (response.isNull("next")) null else response.optString("next").ifEmpty { null }

internal fun StoredCredentials.identity(): AuthorizationIdentity =
    AuthorizationIdentity(clusterId = clusterId, nodeId = nodeId, clientId = clientId)

internal fun StoredCredentials.authorizationIdentity(): AuthorizationIdentity = identity()

internal fun AuthorizationIdentity.matches(connection: NodeConnection): Boolean =
    nodeId == connection.nodeId && clusterId == connection.clusterId
