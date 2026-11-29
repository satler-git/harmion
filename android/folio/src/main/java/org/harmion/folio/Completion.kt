package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

/** An open `[[` before the cursor: where the run starts and what was typed. */
data class LinkCompletion(val start: Int, val query: String)

/**
 * The link completion context at the cursor (android-design §10): the last `[[`
 * with no `]]` or newline between it and the cursor. Titles are candidates, so
 * the query is plain text until the bracket closes.
 */
fun linkCompletion(text: String, cursor: Int): LinkCompletion? {
    if (cursor <= 0 || cursor > text.length) return null
    val start = text.lastIndexOf("[[", cursor - 1)
    if (start < 0) return null
    val between = text.substring(start + 2, cursor)
    if (between.contains("]]") || between.contains('\n')) return null
    return LinkCompletion(start, between)
}

/** Pages whose titles match the query, prefix matches first; templates last. */
fun linkCandidates(pages: List<Page>, query: String, limit: Int = 6): List<Page> {
    val needle = normalizeSearch(query)
    return pages
        .asSequence()
        .filter { it.title.isNotEmpty() }
        .filter { needle.isEmpty() || normalizeSearch(it.title).contains(needle) }
        .sortedWith(
            compareBy<Page>(
                { !normalizeSearch(it.title).startsWith(needle) },
                { it.isTemplate },
                { normalizeSearch(it.title) },
                { it.id },
            ),
        )
        .take(limit)
        .toList()
}

/**
 * Replaces `[[query` with `[[title]]` and puts the cursor after the closing
 * brackets. A closing `]]` already after the cursor is not duplicated.
 */
fun applyLinkCompletion(
    value: TextFieldValue,
    completion: LinkCompletion,
    title: String,
): TextFieldValue {
    val before = value.text.substring(0, completion.start)
    var after = value.text.substring(completion.start + 2 + completion.query.length)
    if (after.startsWith("]]")) after = after.substring(2)
    val text = "$before[[$title]]$after"
    return TextFieldValue(text, TextRange(before.length + 2 + title.length + 2))
}

/** Wraps the selection (or inserts the pair at the cursor) and keeps it selected. */
fun wrapSelection(value: TextFieldValue, prefix: String, suffix: String = prefix): TextFieldValue {
    val start = value.selection.min
    val end = value.selection.max
    val selected = value.text.substring(start, end)
    val text = value.text.substring(0, start) + prefix + selected + suffix + value.text.substring(end)
    val innerStart = start + prefix.length
    val selection =
        if (selected.isEmpty()) {
            TextRange(innerStart)
        } else {
            TextRange(innerStart, innerStart + selected.length)
        }
    return TextFieldValue(text, selection)
}

/** Toggles a `# ` heading marker on the cursor's line. */
fun toggleHeadingLine(value: TextFieldValue): TextFieldValue {
    val cursor = value.selection.min
    val start = lineStartOf(value.text, cursor)
    val line = value.text.substring(start)
    if (line.startsWith("# ")) {
        return TextFieldValue(
            value.text.substring(0, start) + line.removePrefix("# "),
            TextRange((cursor - 2).coerceAtLeast(start)),
        )
    }
    return TextFieldValue(
        value.text.substring(0, start) + "# " + line,
        TextRange(cursor + 2),
    )
}
