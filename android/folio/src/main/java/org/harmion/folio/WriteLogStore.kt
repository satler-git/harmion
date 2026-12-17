package org.harmion.folio

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/**
 * Persistent home for the in-process [WriteLog]. A device that wrote a page must
 * still recognize its own body version after the app restarts or a cached
 * snapshot is restored, otherwise its own earlier save looks like a different
 * device's update.
 */
internal class WriteLogStore(context: Context) {
    private val prefs = context.getSharedPreferences("folio-writes", Context.MODE_PRIVATE)

    fun loadInto(log: WriteLog) {
        val stored = prefs.getString("log", null) ?: return
        readWriteLog(stored)?.let(log::restore)
    }

    fun save(log: WriteLog) {
        prefs.edit().putString("log", writeLogJson(log.snapshot())).apply()
    }
}

internal fun writeLogJson(snapshot: WriteLogSnapshot): String =
    JSONObject()
        .put("bodies", jsonOf(snapshot.bodies))
        .put("versions", jsonOf(snapshot.versions))
        .toString()

internal fun readWriteLog(text: String): WriteLogSnapshot? =
    runCatching {
        val root = JSONObject(text)
        WriteLogSnapshot(
            bodies = readMap(root.optJSONObject("bodies")),
            versions = readMap(root.optJSONObject("versions")),
        )
    }.getOrNull()

private fun jsonOf(map: Map<String, List<String>>): JSONObject =
    JSONObject().apply {
        for ((pageId, values) in map) put(pageId, JSONArray(values))
    }

private fun readMap(value: JSONObject?): Map<String, List<String>> {
    if (value == null) return emptyMap()
    return buildMap {
        for (pageId in value.keys()) {
            val array = value.optJSONArray(pageId) ?: continue
            put(pageId, List(array.length()) { array.optString(it) }.filter(String::isNotEmpty))
        }
    }
}
