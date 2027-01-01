package org.harmion.folio

import org.harmion.folio.core.normalizeSearch as coreNormalizeSearch
import org.harmion.folio.core.plainExcerpt
import org.harmion.folio.core.searchHighlight as coreSearchHighlight
import org.json.JSONObject

/** One result over the pages the app already holds, in display order. */
data class SearchHit(
    val page: Page,
    val titleMatch: Boolean,
    val excerpt: String,
    val empty: Boolean,
)

/** Ranges of [query] in [text] for highlighting, matched case-insensitively. */
fun searchHighlight(text: String, query: String): List<IntRange> =
    coreSearchHighlight(text, query).map { it.start until it.end }

/** True when no page with this title exists, so the search offers 作る. */
fun searchNeedsCreate(pages: List<Page>, query: String): Boolean {
    val trimmed = query.trim()
    if (trimmed.isEmpty()) return false
    return pages.none { it.isNormalPage && titlesMatch(it.title, trimmed) }
}

fun normalizeSearch(text: String): String = coreNormalizeSearch(text)


/** Maps Search API items to the rows the app displays. */
internal fun searchHits(items: List<JSONObject>, index: LinkIndex): List<SearchHit> =
    items.mapNotNull { item ->
        val id = item.optString("id").takeIf { it.isNotEmpty() } ?: return@mapNotNull null
        val local = index.page(id)
        var titleMatch = false
        var bodySeen = false
        var bodyExcerpt = ""
        var titleFallback: String? = null
        val fields = item.optJSONArray("fields")
        if (fields != null) {
            for (fieldIndex in 0 until fields.length()) {
                val field = fields.optJSONObject(fieldIndex) ?: continue
                val descriptor = field.optJSONObject("field") ?: continue
                val excerpt =
                    if (field.isNull("excerpt")) "" else field.optString("excerpt")
                when (descriptor.optString("type")) {
                    "body" -> {
                        bodySeen = true
                        // Highlight ranges are computed on this same cleaned text, so
                        // removed wiki/Markdown syntax never shifts them.
                        bodyExcerpt = plainExcerpt(excerpt)
                    }
                    "attribute" -> {
                        if (field.optBoolean("matched")) titleMatch = true
                        val key = descriptor.optString("key")
                        if ((key == "title" || key == "name") &&
                            excerpt.isNotEmpty() &&
                            titleFallback == null
                        ) {
                            titleFallback = excerpt
                        }
                    }
                }
            }
        }
        val title = local?.title ?: titleFallback?.takeIf { it.isNotBlank() } ?: id
        val page =
            local
                ?: Page(
                    id = id,
                    title = title,
                    body = "",
                    kinds = emptySet(),
                    updatedAt = 0,
                )
        SearchHit(
            page = page,
            titleMatch = titleMatch,
            excerpt = bodyExcerpt,
            empty = local?.body?.isBlank() ?: (bodySeen && bodyExcerpt.isBlank()),
        )
    }
