package org.harmion.sdk

import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONArray
import org.json.JSONObject

internal suspend fun HarmionSession.queryContent(
    condition: JSONObject,
    limit: Int,
): QueryPage =
    authed { handle ->
        val response =
            nativeReply(HarmionNative.query(handle, condition.toString(), limit)) { it }
        val items =
            response.optJSONArray("items")?.let { array ->
                (0 until array.length()).map { array.getJSONObject(it) }
            } ?: emptyList()
        QueryPage(items = items, next = pageCursor(response))
    }

/**
 * Standard node Search API. [fields] is the ordered list of visible fields
 * to search; an empty list means body only. The returned items carry their
 * requested field excerpts, and [SearchPage.next] continues the same fixed
 * result set while the node retains it.
 */
internal suspend fun HarmionSession.searchContent(
    text: String,
    fields: List<JSONObject>,
    condition: JSONObject,
    limit: Int,
): SearchPage =
    authed { handle ->
        val response =
            nativeReply(
                HarmionNative.search(
                    handle,
                    text,
                    JSONArray(fields).toString(),
                    condition.toString(),
                    limit,
                ),
            ) { it }
        searchPageFrom(response)
    }

internal suspend fun HarmionSession.searchNextContent(
    cursor: String,
    limit: Int,
): SearchPage =
    authed { handle ->
        val response =
            nativeReply(HarmionNative.searchNext(handle, cursor, limit)) { it }
        searchPageFrom(response)
    }

/** A complete paginated read, scoped to the same principal across pages. */
internal suspend fun HarmionSession.queryAllContent(
    condition: JSONObject,
    expected: AuthorizationIdentity,
): List<JSONObject> {
    val items = mutableListOf<JSONObject>()
    var cursor: String? = null
    do {
        val next = cursor
        val page = authed(expected) { handle ->
            val reply = if (next == null) HarmionNative.query(handle, condition.toString(), 32)
                else HarmionNative.queryNext(handle, next, 32)
            nativeReply(reply) { it }
        }
        val rows = page.getJSONArray("items")
        for (index in 0 until rows.length()) items.add(rows.getJSONObject(index))
        cursor = if (page.isNull("next")) null else page.getString("next")
    } while (cursor != null)
    return items
}

/** Owner-only historical replication confirmation. */
internal suspend fun HarmionSession.syncStatusContent(updateId: String?): JSONObject =
    authed { handle ->
        nativeReply(HarmionNative.syncStatus(handle, updateId.orEmpty())) {
            it.getJSONObject("response")
        }
    }
