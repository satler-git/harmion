package org.harmion.folio

import java.text.Normalizer
import java.util.Locale

/** One result over the pages the app already holds, in display order. */
data class SearchHit(
    val page: Page,
    val titleMatch: Boolean,
    val excerpt: String,
    val empty: Boolean,
)

/** Ranges of [query] in [text] for highlighting, matched case-insensitively. */
fun searchHighlight(text: String, query: String): List<IntRange> {
    val needle = query.trim().lowercase(Locale.ROOT)
    if (needle.isEmpty()) return emptyList()
    val haystack = text.lowercase(Locale.ROOT)
    val ranges = mutableListOf<IntRange>()
    var from = 0
    while (from <= haystack.length - needle.length) {
        val at = haystack.indexOf(needle, from)
        if (at < 0) break
        ranges += at until at + needle.length
        from = at + needle.length
    }
    return ranges
}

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

fun normalizeSearch(text: String): String =
    Normalizer.normalize(text, Normalizer.Form.NFKC).lowercase(Locale.ROOT)

private val BLOCK_MARKER =
    Regex("""(?m)^[ \t]*(?:#{1,6}[ \t]+|[-*+][ \t]+|\d{1,9}[.)][ \t]+|>[ \t]?)""")
private val WIKI_LINK = Regex("""!?\[\[([^\]|#]+)(?:#[^\]]*)?(?:\|([^\]]+))?\]\]""")
private val MARKDOWN_LINK = Regex("""!?\[([^\]]*)\]\([^)]*\)""")
private val INLINE_CODE = Regex("""`([^`]*)`""")
private val BOLD = Regex("""\*\*([^*]+)\*\*""")
private val ITALIC_STAR = Regex("""(?<!\*)\*([^*]+)\*(?!\*)""")
private val ITALIC_UNDERSCORE = Regex("""(?<!_)_([^_]+)_(?!_)""")
private val STRIKE = Regex("""~~([^~]+)~~""")

/** Plain text for the excerpt: markers and link brackets should not leak into results. */
private fun plainExcerpt(body: String): String =
    body
        .lineSequence()
        .filterNot { it.trimStart().startsWith("```") }
        .joinToString("\n")
        .let { WIKI_LINK.replace(it) { match -> match.groupValues[2].ifEmpty { match.groupValues[1] } } }
        .let { MARKDOWN_LINK.replace(it, "$1") }
        .let { INLINE_CODE.replace(it, "$1") }
        .let { BOLD.replace(it, "$1") }
        .let { ITALIC_STAR.replace(it, "$1") }
        .let { ITALIC_UNDERSCORE.replace(it, "$1") }
        .let { STRIKE.replace(it, "$1") }
        .let { BLOCK_MARKER.replace(it, "") }
        .replace(Regex("\\s+"), " ")
        .trim()

private fun excerpt(body: String, needle: String, radius: Int = 60): String {
    val plain = plainExcerpt(body)
    if (plain.isEmpty()) return ""
    val at = normalizeSearch(plain).indexOf(needle)
    if (at < 0) return plain.take(radius * 2).trim()
    val start = (at - radius).coerceAtLeast(0)
    val end = (at + needle.length + radius).coerceAtMost(plain.length)
    val prefix = if (start > 0) "…" else ""
    val suffix = if (end < plain.length) "…" else ""
    return prefix + plain.substring(start, end).trim() + suffix
}
