package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

/** One indented list item. [end] is the line end without its newline. */
data class OutlineItem(
    val start: Int,
    val end: Int,
    val indent: Int,
    val markerStart: Int,
    val contentStart: Int,
    val ordered: Boolean,
)

fun outlineItemAt(text: String, offset: Int): OutlineItem? = FolioDocuments.outlineItemAt(text, offset)

fun outlineSubtreeEnd(text: String, item: OutlineItem): Int =
    FolioDocuments.outlineSubtreeEnd(text, item)

fun outlineHasChildren(text: String, item: OutlineItem): Boolean =
    FolioDocuments.outlineHasChildren(text, item)

fun foldRange(text: String, item: OutlineItem): IntRange? = FolioDocuments.foldRange(text, item)

fun hiddenLineIndices(text: String, foldedStarts: Set<Int>): Set<Int> =
    FolioDocuments.hiddenLineIndices(text, foldedStarts)

fun toggleFold(text: String, foldedStarts: Set<Int>, lineStart: Int): Set<Int> =
    FolioDocuments.toggleFold(text, foldedStarts, lineStart)

fun retainFolds(text: String, foldedStarts: Set<Int>): Set<Int> =
    FolioDocuments.retainFolds(text, foldedStarts)

fun moveOutlineItem(text: String, selection: TextRange, up: Boolean): TextFieldValue? {
    val edit = FolioDocuments.moveOutlineItem(text, selection.min, selection.max, up) ?: return null
    return TextFieldValue(edit.text, TextRange(edit.start, edit.end))
}

fun canMoveOutlineItem(text: String, selection: TextRange, up: Boolean): Boolean =
    FolioDocuments.canMoveOutlineItem(text, selection.min, up)

/** One `[[target|label]]` / `![[target]]` occurrence in a body. */
data class SourceLink(
    val start: Int,
    val end: Int,
    val target: String,
)

fun linkRanges(text: String): List<SourceLink> = FolioDocuments.sourceLinks(text)

fun linkAt(text: String, offset: Int): SourceLink? =
    linkRanges(text).firstOrNull { offset in it.start until it.end }

/** True when a tap at [offset] is on the item's bullet/marker rather than its text. */
fun tapOnOutlineMarker(text: String, offset: Int): OutlineItem? =
    FolioDocuments.tapOnOutlineMarker(text, offset)

/** Zero-based line index containing [offset]. */
fun lineIndexOf(text: String, offset: Int): Int = FolioDocuments.lineIndexOf(text, offset)
