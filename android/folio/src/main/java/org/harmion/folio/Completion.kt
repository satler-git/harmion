package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.harmion.folio.core.EditorEdit
import org.harmion.folio.core.toggleHeadingLine as coreToggleHeadingLine
import org.harmion.folio.core.wrapCodeBlock as coreWrapCodeBlock
import org.harmion.folio.core.wrapSelection as coreWrapSelection

/**
 * The link being edited: where `[[` starts, the text between it and the closing
 * brackets (or the cursor), and the exclusive end of the complete link.
 */
data class LinkCompletion(val start: Int, val query: String, val end: Int)

/**
 * The link completion context at the cursor. A complete `[[...]]` keeps the
 * whole inner text as the query, even while the cursor is between the closing
 * brackets; the cursor after `]]` has no completion.
 */
fun linkCompletion(text: String, cursor: Int): LinkCompletion? {
    if (cursor < 0 || cursor > text.length) return null
    val open = text.lastIndexOf("[[", cursor.coerceAtMost(text.length) - 1)
    if (open < 0) return null
    if (text.lastIndexOf('\n', cursor.coerceAtMost(text.length) - 1) > open) return null
    if (text.indexOf('\n', open + 2).let { it in 0 until cursor }) return null

    val close = text.indexOf("]]", open + 2)
    if (close >= 0) {
        if (cursor >= close + 2) return null
        return LinkCompletion(open, text.substring(open + 2, close), close + 2)
    }
    val query = text.substring(open + 2, cursor)
    if ('\n' in query) return null
    return LinkCompletion(open, query, cursor)
}

/** Replaces the whole link (or the typed query) with `[[title]]`. */
fun applyLinkCompletion(
    value: TextFieldValue,
    completion: LinkCompletion,
    title: String,
): TextFieldValue {
    val end = completion.end.coerceIn(completion.start, value.text.length)
    val replacement = "[[${title.trim()}]]"
    val text = value.text.replaceRange(completion.start, end, replacement)
    return TextFieldValue(text, TextRange(completion.start + replacement.length))
}

/**
 * Pages whose titles match the query. Exact matches come first, then prefixes,
 * then other matches; templates last. Pages with the same match rank are
 * ordered by frecency, so an empty query lists the pages opened most often and
 * recently instead of alphabetically.
 */
fun linkCandidates(
    pages: List<Page>,
    query: String,
    limit: Int = 6,
    visits: Map<String, Visit> = emptyMap(),
    now: Long = 0L,
): List<Page> {
    val needle = normalizeSearch(query)
    fun rank(page: Page): Int {
        if (needle.isEmpty()) return 0
        val title = normalizeSearch(page.title)
        return when {
            title == needle -> 0
            title.startsWith(needle) -> 1
            else -> 2
        }
    }
    return pages
        .asSequence()
        .filter { it.title.isNotEmpty() }
        .filter { needle.isEmpty() || normalizeSearch(it.title).contains(needle) }
        .sortedWith(
            compareBy<Page> { rank(it) }
                .thenBy { it.isTemplate }
                .thenByDescending { frecencyScore(visits[it.id], now) }
                .thenByDescending { visits[it.id]?.lastOpened ?: 0L }
                .thenBy { normalizeSearch(it.title) }
                .thenBy { it.id },
        )
        .take(limit)
        .toList()
}

/** Wraps the selection (or inserts the pair at the cursor) and keeps it selected. */
fun wrapSelection(value: TextFieldValue, prefix: String, suffix: String = prefix): TextFieldValue =
    coreWrapSelection(
        value.text,
        value.selection.min,
        value.selection.max,
        prefix,
        suffix,
    ).toValue()

/** Toggles a `# ` heading marker on the cursor's line. */
fun toggleHeadingLine(value: TextFieldValue): TextFieldValue =
    coreToggleHeadingLine(value.text, value.selection.min).toValue()

/**
 * Wraps the cursor line (or the selected lines) in an empty fenced code block.
 */
fun wrapCodeBlock(value: TextFieldValue): TextFieldValue =
    coreWrapCodeBlock(value.text, value.selection.min, value.selection.max).toValue()

private fun EditorEdit.toValue() = TextFieldValue(text, TextRange(start, end))
