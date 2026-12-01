package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.harmion.folio.core.EditorEdit
import org.harmion.folio.core.LinkCompletion as CoreLinkCompletion
import org.harmion.folio.core.applyLinkCompletion as coreApplyLinkCompletion
import org.harmion.folio.core.linkCompletion as coreLinkCompletion
import org.harmion.folio.core.toggleHeadingLine as coreToggleHeadingLine
import org.harmion.folio.core.wrapCodeBlock as coreWrapCodeBlock
import org.harmion.folio.core.wrapSelection as coreWrapSelection

/** An open `[[` before the cursor: where the run starts and what was typed. */
data class LinkCompletion(val start: Int, val query: String)

/**
 * The link completion context at the cursor (android-design §10): the last `[[`
 * with no `]]` or newline between it and the cursor.
 */
fun linkCompletion(text: String, cursor: Int): LinkCompletion? =
    coreLinkCompletion(text, cursor)?.let { LinkCompletion(it.start, it.query) }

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

/** Replaces `[[query` with `[[title]]` and puts the cursor after the brackets. */
fun applyLinkCompletion(
    value: TextFieldValue,
    completion: LinkCompletion,
    title: String,
): TextFieldValue =
    coreApplyLinkCompletion(value.text, completion.start, completion.query, title).toValue()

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
