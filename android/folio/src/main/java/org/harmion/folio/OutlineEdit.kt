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

private val OUTLINE_ITEM = Regex("""^([ \t]*)([-*+]|\d{1,9}[.)])[ \t]+""")

private fun lineStartAt(text: String, offset: Int): Int {
    val at = offset.coerceIn(0, text.length)
    val newline = text.lastIndexOf('\n', at - 1)
    return if (newline < 0) 0 else newline + 1
}

private fun lineEndAt(text: String, lineStart: Int): Int {
    val newline = text.indexOf('\n', lineStart.coerceIn(0, text.length))
    return if (newline < 0) text.length else newline
}

private fun leadingWidth(line: String): Int {
    var width = 0
    for (c in line) {
        when (c) {
            ' ' -> width++
            '\t' -> width += 4
            else -> return width
        }
    }
    return width
}

/** The list item on the line containing [offset], if that line is one. */
fun outlineItemAt(text: String, offset: Int): OutlineItem? {
    val start = lineStartAt(text, offset)
    val end = lineEndAt(text, start)
    val line = text.substring(start, end)
    val match = OUTLINE_ITEM.find(line) ?: return null
    val indent = leadingWidth(line)
    val marker = match.groups[2]?.value ?: return null
    return OutlineItem(
        start = start,
        end = end,
        indent = indent,
        markerStart = start + (match.groups[1]?.value?.length ?: 0),
        contentStart = start + match.range.last + 1,
        ordered = marker.last() == '.' || marker.last() == ')',
    )
}

/** The line end (exclusive) of the last line in the item's subtree. */
fun outlineSubtreeEnd(text: String, item: OutlineItem): Int {
    var at = item.end
    var subtreeEnd = item.end
    while (at < text.length) {
        val nextStart = at + 1
        val nextEnd = lineEndAt(text, nextStart)
        val line = text.substring(nextStart, nextEnd)
        if (line.isBlank()) {
            // Blank lines belong to the subtree until a sibling follows.
            at = nextEnd
            continue
        }
        if (leadingWidth(line) <= item.indent) break
        subtreeEnd = nextEnd
        at = nextEnd
    }
    return subtreeEnd
}

/** True when the item owns at least one non-blank child line. */
fun outlineHasChildren(text: String, item: OutlineItem): Boolean {
    var at = item.end
    while (at < text.length) {
        val nextStart = at + 1
        val nextEnd = lineEndAt(text, nextStart)
        val line = text.substring(nextStart, nextEnd)
        if (line.isNotBlank()) {
            return leadingWidth(line) > item.indent
        }
        at = nextEnd
    }
    return false
}

/** The source range hidden while [item] is folded, or null when it has no children. */
fun foldRange(text: String, item: OutlineItem): IntRange? {
    if (!outlineHasChildren(text, item)) return null
    val end = outlineSubtreeEnd(text, item)
    if (end <= item.end) return null
    return (item.end + 1)..end
}

/** Line indices hidden by the folded line starts in [foldedStarts]. */
fun hiddenLineIndices(text: String, foldedStarts: Set<Int>): Set<Int> {
    if (foldedStarts.isEmpty()) return emptySet()
    val lineStarts = ArrayList<Int>(foldedStarts.size)
    var at = 0
    while (at <= text.length) {
        lineStarts += at
        val end = lineEndAt(text, at)
        if (end >= text.length) break
        at = end + 1
    }
    val hidden = HashSet<Int>()
    for (start in foldedStarts) {
        val line = lineStarts.indexOf(start)
        if (line < 0) continue
        val item = outlineItemAt(text, start) ?: continue
        if (!outlineHasChildren(text, item)) continue
        val end = outlineSubtreeEnd(text, item)
        var cursor = item.end + 1
        while (cursor <= end && cursor <= text.length) {
            val index = lineStarts.indexOf(cursor)
            if (index >= 0) hidden += index
            val lineEnd = lineEndAt(text, cursor)
            if (lineEnd >= end) break
            cursor = lineEnd + 1
        }
    }
    return hidden
}

/**
 * Toggles the fold on [lineStart]. Folding hides descendants, so folds inside
 * the new hidden range are removed; unfolding only drops this item's fold.
 */
fun toggleFold(text: String, foldedStarts: Set<Int>, lineStart: Int): Set<Int> {
    if (lineStart in foldedStarts) return foldedStarts - lineStart
    val item = outlineItemAt(text, lineStart) ?: return foldedStarts
    val range = foldRange(text, item) ?: return foldedStarts
    val next = foldedStarts.toMutableSet()
    next.removeAll { it in range }
    next += item.start
    return next
}

/** Drops folds whose line no longer exists or no longer has children. */
fun retainFolds(text: String, foldedStarts: Set<Int>): Set<Int> =
    foldedStarts.filterTo(HashSet()) { start ->
        val item = outlineItemAt(text, start)
        item != null && item.start == start && outlineHasChildren(text, item)
    }

/**
 * Moves the current list item and its descendants one sibling up or down.
 * Returns null when the cursor is not in a list item or there is no sibling in
 * that direction. The selection follows the moved block.
 */
fun moveOutlineItem(
    text: String,
    selection: TextRange,
    up: Boolean,
): TextFieldValue? {
    val item = outlineItemAt(text, selection.min) ?: return null
    val blockEnd = outlineSubtreeEnd(text, item)
    val block = item.start..blockEnd
    val moved = text.substring(item.start, blockEnd)

    if (!up) {
        var nextStart = blockEnd
        var nextItem: OutlineItem? = null
        while (nextStart < text.length) {
            if (text[nextStart] == '\n') {
                nextStart++
                continue
            }
            val lineEnd = lineEndAt(text, nextStart)
            val line = text.substring(nextStart, lineEnd)
            if (line.isBlank()) {
                nextStart = lineEnd + 1
                continue
            }
            if (leadingWidth(line) != item.indent) return null
            nextItem = outlineItemAt(text, nextStart) ?: return null
            break
        }
        val sibling = nextItem ?: return null
        val siblingEnd = outlineSubtreeEnd(text, sibling)
        val gap = text.substring(blockEnd, sibling.start)
        val siblingText = text.substring(sibling.start, siblingEnd)
        val newText =
            text.substring(0, item.start) + siblingText + gap + moved +
                text.substring(siblingEnd)
        val shift = siblingText.length + gap.length
        return TextFieldValue(
            newText,
            TextRange(
                mapOffset(selection.min, block, shift),
                mapOffset(selection.max, block, shift),
            ),
        )
    }

    var previousStart: Int? = null
    var at = 0
    while (at < item.start) {
        val end = lineEndAt(text, at)
        val line = text.substring(at, end)
        if (line.isNotBlank()) {
            val width = leadingWidth(line)
            if (width < item.indent) return null
            if (width == item.indent) previousStart = at
        }
        if (end >= item.start) break
        at = end + 1
    }
    val previous = previousStart ?: return null
    val previousItem = outlineItemAt(text, previous) ?: return null
    val previousEnd = outlineSubtreeEnd(text, previousItem)
    val gap = text.substring(previousEnd, item.start)
    val previousText = text.substring(previous, previousEnd)
    val newText =
        text.substring(0, previous) + moved + gap + previousText + text.substring(blockEnd)
    val shift = previous - item.start
    return TextFieldValue(
        newText,
        TextRange(
            mapOffset(selection.min, block, shift),
            mapOffset(selection.max, block, shift),
        ),
    )
}

private fun mapOffset(offset: Int, block: IntRange, shift: Int): Int =
    if (offset in block) (offset + shift).coerceAtLeast(0) else offset

/** One `[[target|label]]` / `![[target]]` occurrence in a body. */
data class SourceLink(
    val start: Int,
    val end: Int,
    val target: String,
)

private val CODE_FENCE = Regex("""^[ \t]*```""")

/**
 * Link occurrences with source ranges, skipping fenced code and inline code.
 * [SourceLink.target] is the part before `|`; the label and section stay out of
 * the target so the title index can resolve it.
 */
fun linkRanges(text: String): List<SourceLink> {
    val links = ArrayList<SourceLink>()
    var inFence = false
    var lineStart = 0
    while (lineStart <= text.length) {
        val lineEnd = lineEndAt(text, lineStart)
        val line = text.substring(lineStart, lineEnd)
        if (CODE_FENCE.containsMatchIn(line)) {
            inFence = !inFence
        } else if (!inFence) {
            scanLinks(line, lineStart, links)
        }
        if (lineEnd >= text.length) break
        lineStart = lineEnd + 1
    }
    return links
}

private fun scanLinks(line: String, lineStart: Int, out: MutableList<SourceLink>) {
    var i = 0
    while (i < line.length) {
        if (line[i] == '`') {
            val close = line.indexOf('`', i + 1)
            if (close > i) {
                i = close + 1
                continue
            }
        }
        val open = line.indexOf("[[", i)
        if (open < 0) return
        if (insideCodeSpan(line, open)) {
            i = open + 2
            continue
        }
        val close = line.indexOf("]]", open + 2)
        if (close < 0) return
        val decorated = open > 0 && line[open - 1] == '!'
        val start = if (decorated) open - 1 else open
        val inner = line.substring(open + 2, close).trim()
        if (inner.isNotEmpty()) {
            out += SourceLink(
                start = lineStart + start,
                end = lineStart + close + 2,
                target = inner.substringBefore('|').trim(),
            )
        }
        i = close + 2
    }
}

/** The link whose brackets contain [offset], if any. */
private fun insideCodeSpan(line: String, position: Int): Boolean =
    line.take(position).count { it == '`' } % 2 == 1

fun linkAt(text: String, offset: Int): SourceLink? =
    linkRanges(text).firstOrNull { offset in it.start until it.end }

/** True when a tap at [offset] is on the item's bullet/marker rather than its text. */
fun tapOnOutlineMarker(text: String, offset: Int): OutlineItem? {
    val item = outlineItemAt(text, offset) ?: return null
    return item.takeIf { offset in item.markerStart until item.contentStart }
}

/** Zero-based line index containing [offset]. */
fun lineIndexOf(text: String, offset: Int): Int {
    val limit = offset.coerceIn(0, text.length)
    var line = 0
    for (i in 0 until limit) {
        if (text[i] == '\n') line++
    }
    return line
}

/** True when the item at [selection] has a sibling in the requested direction. */
fun canMoveOutlineItem(text: String, selection: TextRange, up: Boolean): Boolean {
    val item = outlineItemAt(text, selection.min) ?: return false
    if (!up) {
        var at = outlineSubtreeEnd(text, item)
        while (at < text.length) {
            if (text[at] == '\n') {
                at++
                continue
            }
            val end = lineEndAt(text, at)
            val line = text.substring(at, end)
            if (line.isBlank()) {
                at = end + 1
                continue
            }
            if (leadingWidth(line) != item.indent) return false
            return outlineItemAt(text, at) != null
        }
        return false
    }
    var previous: Int? = null
    var at = 0
    while (at < item.start) {
        val end = lineEndAt(text, at)
        val line = text.substring(at, end)
        if (line.isNotBlank()) {
            val width = leadingWidth(line)
            if (width < item.indent) return false
            if (width == item.indent) previous = at
        }
        if (end >= item.start) break
        at = end + 1
    }
    return previous != null && outlineItemAt(text, previous) != null
}
