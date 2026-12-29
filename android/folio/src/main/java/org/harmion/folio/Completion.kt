package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.harmion.folio.core.EditorEdit
import org.harmion.folio.core.LinkCompletion as CoreLinkCompletion
import org.harmion.folio.core.LinkCompletionCandidate as CoreLinkCompletionCandidate
import org.harmion.folio.core.applyLinkCompletion as coreApplyLinkCompletion
import org.harmion.folio.core.linkCompletion as coreLinkCompletion
import org.harmion.folio.core.rankLinkCandidates as coreRankLinkCandidates
import org.harmion.folio.core.toggleHeadingLine as coreToggleHeadingLine
import org.harmion.folio.core.wrapCodeBlock as coreWrapCodeBlock
import org.harmion.folio.core.wrapSelection as coreWrapSelection

/** The link completion context at the cursor, owned by `wiki-core`. */
fun linkCompletion(text: String, cursor: Int): CoreLinkCompletion? =
    coreLinkCompletion(text, cursor)

/** Replaces the whole link (or the typed query) with `[[title]]`. */
fun applyLinkCompletion(
    value: TextFieldValue,
    completion: CoreLinkCompletion,
    title: String,
): TextFieldValue {
    val edit =
        coreApplyLinkCompletion(
            value.text,
            completion.start,
            completion.end,
            completion.part,
            completion.embed,
            completion.closed,
            title,
        )
    return TextFieldValue(edit.text, TextRange(edit.start, edit.end))
}

/**
 * Pages ranked by the shared core rule: exact, prefix, substring, then the
 * NFKC/case-normalized tiers; ties use update time, link count, title and id.
 */
fun linkCandidates(
    pages: List<Page>,
    query: String,
    index: LinkIndex? = null,
    limit: Int = 6,
): List<Page> {
    val byId = pages.associateBy(Page::id)
    val candidates =
        pages
            .filter { it.title.isNotEmpty() && it.isNormalPage }
            .map { page ->
                CoreLinkCompletionCandidate(
                    page.id,
                    page.title,
                    page.updatedAt,
                    index?.let { it.linksOf(page.id).size + it.backlinks(page.id).size } ?: 0,
                )
            }
    return coreRankLinkCandidates(candidates, query, limit).mapNotNull { byId[it.id] }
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
