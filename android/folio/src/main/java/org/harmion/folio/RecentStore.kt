package org.harmion.folio

import android.content.Context
import org.json.JSONArray

/** Puts [id] first, drops duplicates and keeps at most [limit] entries. */
fun updatedRecents(ids: List<String>, id: String, limit: Int = 10): List<String> =
    (listOf(id) + ids.filterNot { it == id }).take(limit)

/**
 * The pages this device opened, newest first, persisted across launches. The
 * first id is what the app reopens at launch; the whole list feeds ホームの最近.
 */
class RecentStore(context: Context) {
    private val prefs = context.getSharedPreferences("recent", Context.MODE_PRIVATE)

    fun load(): List<String> {
        val raw = prefs.getString("ids", null) ?: return emptyList()
        return runCatching {
            val array = JSONArray(raw)
            (0 until array.length()).mapNotNull { index ->
                array.optString(index).takeIf(String::isNotEmpty)
            }
        }.getOrDefault(emptyList())
    }

    fun save(ids: List<String>) {
        prefs.edit().putString("ids", JSONArray(ids).toString()).apply()
    }
}
