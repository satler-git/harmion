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
        .put("bodyOrder", jsonOfEntries(snapshot.bodyOrder))
        .put("versionOrder", jsonOfEntries(snapshot.versionOrder))
        .toString()

internal fun readWriteLog(text: String): WriteLogSnapshot? =
    runCatching {
        val root = JSONObject(text)
        WriteLogSnapshot(
            bodies = readMap(root.optJSONObject("bodies")),
            versions = readMap(root.optJSONObject("versions")),
            bodyOrder = readEntries(root.optJSONArray("bodyOrder")),
            versionOrder = readEntries(root.optJSONArray("versionOrder")),
        )
    }.getOrNull()

private fun jsonOf(map: Map<String, List<String>>): JSONObject =
    JSONObject().apply {
        for ((pageId, values) in map) put(pageId, JSONArray(values))
    }

private fun jsonOfEntries(entries: List<WriteLogEntry>): JSONArray =
    JSONArray().apply {
        for (entry in entries) put(JSONArray().put(entry.pageId).put(entry.value))
    }

private fun readEntries(value: JSONArray?): List<WriteLogEntry> {
    if (value == null) return emptyList()
    return buildList {
        for (index in 0 until value.length()) {
            val pair = value.optJSONArray(index) ?: continue
            val pageId = pair.optString(0)
            if (pageId.isNotEmpty()) add(WriteLogEntry(pageId, pair.optString(1)))
        }
    }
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
