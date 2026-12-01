package org.harmion.folio

import android.content.Context
import org.harmion.sdk.Requests
import org.json.JSONObject
import java.io.File

/** One unpublished edit, kept on disk so a process death cannot lose it. */
data class Draft(
    val pageId: String,
    val body: String,
    val token: String,
    val base: String = "",
    /// Kept across retries so the node can return the first receipt instead of
    /// appending a second update from the same basis.
    val requestId: String = Requests.randomIdHex(),
)

/**
 * The last edit the node has not acknowledged. A single slot is enough: the editor
 * publishes one page at a time, and a newer draft always supersedes the older one.
 */
class DraftStore(context: Context) {
    private val file = File(context.filesDir, "draft.json")

    fun load(): Draft? = runCatching {
        if (!file.exists()) return null
        val json = JSONObject(file.readText())
        Draft(
            pageId = json.getString("pageId"),
            body = json.getString("body"),
            token = json.getString("token"),
            base = json.optString("base", json.optString("body", "")),
            requestId = json.optString("requestId").ifEmpty { Requests.randomIdHex() },
        )
    }.getOrNull()

    fun save(draft: Draft) {
        runCatching {
            val json = JSONObject()
                .put("pageId", draft.pageId)
                .put("body", draft.body)
                .put("token", draft.token)
                .put("base", draft.base)
                .put("requestId", draft.requestId)
            val temp = File(file.parentFile, file.name + ".tmp")
            temp.writeText(json.toString())
            temp.renameTo(file)
        }
    }

    fun clear() {
        runCatching { file.delete() }
    }
}
