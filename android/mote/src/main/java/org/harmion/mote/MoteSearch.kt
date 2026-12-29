package org.harmion.mote

import org.harmion.sdk.Requests
import org.json.JSONObject

/** One ranked Search API result: the Content ID and the body excerpt around the match. */
internal data class CaptureSearchHit(
    val id: String,
    val excerpt: String,
    val matched: Boolean,
)

internal enum class SearchFailure { TooBroad, Failed }

internal fun searchFailureFor(code: String?): SearchFailure =
    if (code == "search_too_many") SearchFailure.TooBroad else SearchFailure.Failed

internal data class MoteSearchUi(
    val query: String = "",
    val hits: List<CaptureSearchHit> = emptyList(),
    val loading: Boolean = false,
    val failure: SearchFailure? = null,
) {
    // Never include capture text or search terms in diagnostic logs.
    override fun toString(): String = "MoteSearchUi(redacted)"
}

/**
 * Query condition for the Mote filter the search runs in. Snooze state is a
 * timestamp comparison at the moment the search starts, matching [CaptureFilter].
 */
internal fun captureSearchCondition(view: ArchiveView, pinnedOnly: Boolean, nowMicros: Long): JSONObject {
    val archived = Requests.attributeEquals(CAPTURE_NAMESPACE, "archived", true)
    val snoozed = Requests.attributeCompare(CAPTURE_NAMESPACE, "snoozed_until_micros", "greater", nowMicros)
    val terms = mutableListOf(Requests.kindIs(CAPTURE_KIND))
    when (view) {
        ArchiveView.Inbox -> {
            terms += Requests.not(archived)
            terms += Requests.not(snoozed)
        }
        ArchiveView.Snoozed -> {
            terms += Requests.not(archived)
            terms += snoozed
        }
        ArchiveView.Archived -> terms += archived
    }
    if (pinnedOnly) terms += Requests.attributeEquals(CAPTURE_NAMESPACE, "pinned", true)
    return Requests.and(*terms.toTypedArray())
}

/** Parse Search API items requested with the body field only, preserving node rank order. */
internal fun parseSearchHits(items: List<JSONObject>): List<CaptureSearchHit> =
    items.mapNotNull { item ->
        val id = item.optString("id").takeIf { it.isNotBlank() } ?: return@mapNotNull null
        var excerpt = ""
        var matched = false
        val fields = item.optJSONArray("fields")
        if (fields != null) {
            for (index in 0 until fields.length()) {
                val field = fields.optJSONObject(index) ?: continue
                val descriptor = field.optJSONObject("field") ?: continue
                if (descriptor.optString("type") != "body") continue
                matched = field.optBoolean("matched")
                excerpt = if (field.isNull("excerpt")) "" else field.optString("excerpt")
                break
            }
        }
        CaptureSearchHit(id = id, excerpt = excerpt, matched = matched)
    }

/** Appends only IDs not seen before, keeping the node's rank order. */
internal fun mergeSearchHits(
    hits: MutableList<CaptureSearchHit>,
    seen: MutableSet<String>,
    page: List<CaptureSearchHit>,
) {
    for (hit in page) {
        if (seen.add(hit.id)) hits += hit
    }
}

/** First occurrence in rank order wins when pages repeat an ID. */
internal fun distinctSearchHits(hits: List<CaptureSearchHit>): List<CaptureSearchHit> {
    val seen = HashSet<String>()
    return hits.filter { seen.add(it.id) }
}

/** Ranges of the query terms in [text], matched case-insensitively, for display emphasis. */
internal fun searchHighlightRanges(text: String, query: String): List<IntRange> {
    if (text.isEmpty()) return emptyList()
    val terms = buildList {
        val term = StringBuilder()
        for (ch in query) {
            if (ch.isWhitespace()) {
                if (term.isNotEmpty()) {
                    add(term.toString())
                    term.clear()
                }
            } else {
                term.append(ch)
            }
        }
        if (term.isNotEmpty()) add(term.toString())
    }
    if (terms.isEmpty()) return emptyList()
    val ranges = mutableListOf<IntRange>()
    for (term in terms) {
        var from = 0
        while (from + term.length <= text.length) {
            val index = text.indexOf(term, from, ignoreCase = true)
            if (index < 0) break
            ranges += index until index + term.length
            from = index + term.length
        }
    }
    if (ranges.isEmpty()) return emptyList()
    ranges.sortBy { it.first }
    val merged = mutableListOf<IntRange>()
    for (range in ranges) {
        val last = merged.lastOrNull()
        if (last != null && range.first <= last.last + 1) {
            merged[merged.lastIndex] = last.first..maxOf(last.last, range.last)
        } else {
            merged += range
        }
    }
    return merged
}

/** Nearest future snooze deadline, so an active Inbox/Snoozed search refreshes when it passes. */
internal fun nextSnoozeDeadline(captures: Iterable<Capture>, nowMicros: Long): Long? =
    captures.asSequence()
        .mapNotNull { capture -> capture.snoozedUntilMicros?.takeIf { it > nowMicros } }
        .minOrNull()
