package org.harmion.folio

/**
 * A list marker drawn with icon controls instead of text glyphs on an inactive
 * line: the fold chevron for any item with children, and the checkbox for a
 * task item.
 */
internal data class ListControl(
    val lineStart: Int,
    val markerStart: Int,
    val markerEnd: Int,
    /** Null for an ordinary bullet or ordered item; a task has true/false. */
    val checked: Boolean?,
    val hasChildren: Boolean,
    val folded: Boolean,
) {
    val isTask: Boolean get() = checked != null

    /** Only a task's checkbox replaces its marker; the fold chevron sits in the left gutter. */
    val iconCount: Int get() = if (isTask) 1 else 0
}

internal val TASK_ITEM = Regex("""^([ \t]*)([-*+])[ \t]+\[([ xX])\][ \t]*""")
internal val LIST_BULLET = Regex("""^([ \t]*)([-*+])[ \t]+""")
internal val LIST_ORDERED = Regex("""^([ \t]*)(\d{1,9})([.)])[ \t]+""")

/** One EM SPACE per icon keeps a stable slot for the Compose icon drawn over it. */
internal const val CONTROL_SLOT = '\u2003'

internal fun listControlPlaceholder(iconCount: Int): String =
    CONTROL_SLOT.toString().repeat(iconCount) + '\u00A0'

internal fun listControlForLine(
    source: String,
    line: String,
    lineStart: Int,
    foldedStarts: Set<Int>,
): ListControl? {
    val item = outlineItemAt(source, lineStart)
    val hasChildren = item != null && outlineHasChildren(source, item)
    TASK_ITEM.find(line)?.let { task ->
        return ListControl(
            lineStart = lineStart,
            markerStart = lineStart + task.groups[2]!!.range.first,
            markerEnd = lineStart + task.range.last + 1,
            checked = task.groupValues[3].equals("x", ignoreCase = true),
            hasChildren = hasChildren,
            folded = lineStart in foldedStarts,
        )
    }
    if (!hasChildren) return null
    val markerStart =
        LIST_BULLET.find(line)?.groups?.get(2)?.range?.first
            ?: LIST_ORDERED.find(line)?.groups?.get(2)?.range?.first
            ?: return null
    val markerEnd = lineStart + line.length
    return ListControl(
        lineStart = lineStart,
        markerStart = lineStart + markerStart,
        markerEnd = markerEnd,
        checked = null,
        hasChildren = true,
        folded = lineStart in foldedStarts,
    )
}

/** List controls visible on inactive lines, in source order. */
internal fun visibleListControls(
    source: String,
    activeLines: Set<Int>,
    foldedStarts: Set<Int>,
): List<ListControl> {
    if (source.isEmpty()) return emptyList()
    val hidden = if (foldedStarts.isEmpty()) emptySet() else hiddenLineIndices(source, foldedStarts)
    val out = ArrayList<ListControl>()
    var lineStart = 0
    var lineIndex = 0
    while (lineStart <= source.length) {
        val newline = source.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) source.length else newline
        if (lineIndex !in hidden && lineIndex !in activeLines) {
            val line = source.substring(lineStart, lineEnd)
            listControlForLine(source, line, lineStart, foldedStarts)?.let(out::add)
        }
        if (newline < 0) break
        lineStart = newline + 1
        lineIndex++
    }
    return out
}
