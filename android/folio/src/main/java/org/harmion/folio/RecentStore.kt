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
    internal val prefs = context.getSharedPreferences("recent", Context.MODE_PRIVATE)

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

/** How often and how recently this device opened a page. */
data class Visit(val count: Int, val lastOpened: Long)

fun RecentStore.loadVisits(): Map<String, Visit> {
    val raw = prefs.getString("visits", null) ?: return emptyMap()
    return runCatching {
        val objectValue = org.json.JSONObject(raw)
        buildMap {
            for (id in objectValue.keys()) {
                val entry = objectValue.optJSONObject(id) ?: continue
                put(id, Visit(entry.optInt("count", 1), entry.optLong("last", 0L)))
            }
        }
    }.getOrDefault(emptyMap())
}

fun RecentStore.saveVisits(visits: Map<String, Visit>) {
    val objectValue = org.json.JSONObject()
    for ((id, visit) in visits) {
        objectValue.put(id, org.json.JSONObject().put("count", visit.count).put("last", visit.lastOpened))
    }
    prefs.edit().putString("visits", objectValue.toString()).apply()
}

/**
 * Bounds the persisted visit map. A page that is never opened again must not
 * keep its entry (and its JSON) forever, so only the most valuable [limit]
 * entries by frecency are kept.
 */
fun prunedVisits(visits: Map<String, Visit>, now: Long, limit: Int = 200): Map<String, Visit> =
    if (visits.size <= limit) {
        visits
    } else {
        visits.entries
            .sortedByDescending { frecencyScore(it.value, now) }
            .take(limit)
            .associateTo(LinkedHashMap()) { it.key to it.value }
    }

/**
 * Firefox-style frecency: frequency weighted by how recently the page was
 * opened. Ties fall back to the title so the list is stable.
 */
internal fun frecencyScore(visit: Visit?, now: Long): Double {
    if (visit == null) return 0.0
    val age = (now - visit.lastOpened).coerceAtLeast(0L)
    val recency =
        when {
            age <= 1.hours -> 4.0
            age <= 24.hours -> 3.0
            age <= 7.days -> 2.0
            age <= 30.days -> 1.0
            else -> 0.5
        }
    return visit.count * recency
}

fun frecencyOrder(
    pages: List<Page>,
    visits: Map<String, Visit>,
    now: Long,
    limit: Int = 20,
): List<Page> =
    pages
        .asSequence()
        .filter { it.id in visits }
        .sortedWith(
            compareByDescending<Page> { frecencyScore(visits[it.id], now) }
                .thenByDescending { visits[it.id]?.lastOpened ?: 0L }
                .thenBy { it.title }
                .thenBy { it.id },
        )
        .take(limit)
        .toList()

private val Int.hours: Long get() = this * 60L * 60L * 1_000_000L
private val Int.days: Long get() = this * 24L * 60L * 60L * 1_000_000L
