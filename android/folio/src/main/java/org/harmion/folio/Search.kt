package org.harmion.folio

import org.harmion.folio.core.excerpt as coreExcerpt
import org.harmion.folio.core.normalizeSearch as coreNormalizeSearch
import org.harmion.folio.core.searchHighlight as coreSearchHighlight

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

/**
 * Immediate search over the subscribed pages (android-design §20): title matches
 * first, then body matches, then empty pages (tags) whose title matches. A match
 * is NFKC-normalized and case-folded; the excerpt is a window around the match
 * in the body. The node-wide search and Query filters arrive with C-10.
 */
fun searchPages(pages: List<Page>, query: String, limit: Int = 50): List<SearchHit> {
    val needle = normalizeSearch(query)
    if (needle.isEmpty()) return emptyList()
    val byTitle = mutableListOf<SearchHit>()
    val byBody = mutableListOf<SearchHit>()
    val empty = mutableListOf<SearchHit>()
    for (page in pages) {
        val blank = page.body.isBlank()
        val titleHit = normalizeSearch(page.title).contains(needle)
        when {
            blank && titleHit -> empty += SearchHit(page, true, "", true)
            titleHit -> byTitle += SearchHit(page, true, excerpt(page.body, needle), false)
            !blank && normalizeSearch(page.body).contains(needle) ->
                byBody += SearchHit(page, false, excerpt(page.body, needle), false)
        }
    }
    fun List<SearchHit>.byRecency() =
        sortedWith(compareByDescending<SearchHit> { it.page.updatedAt }.thenBy { it.page.id })
    return (byTitle.byRecency() + byBody.byRecency() + empty.byRecency()).take(limit)
}

/** True when no page with this title exists, so the search offers 作る. */
fun searchNeedsCreate(pages: List<Page>, query: String): Boolean {
    val trimmed = query.trim()
    if (trimmed.isEmpty()) return false
    return pages.none { titlesMatch(it.title, trimmed) }
}

fun normalizeSearch(text: String): String = coreNormalizeSearch(text)

private fun excerpt(body: String, needle: String, radius: Int = 60): String =
    coreExcerpt(body, needle, radius)
