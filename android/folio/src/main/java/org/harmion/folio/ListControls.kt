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
): ListControl? =
    FolioDocuments
        .listControlForLine(source, lineStart, foldedStarts)
        ?.let { control ->
            ListControl(
                lineStart = control.lineStart,
                markerStart = control.markerStart,
                markerEnd = control.markerEnd,
                checked = control.checked,
                hasChildren = control.hasChildren,
                folded = control.folded,
            )
        }

/** List controls visible on inactive lines, in source order. */
internal fun visibleListControls(
    source: String,
    activeLines: Set<Int>,
    foldedStarts: Set<Int>,
): List<ListControl> =
    FolioDocuments.visibleListControls(source, activeLines, foldedStarts).map { control ->
        ListControl(
            lineStart = control.lineStart,
            markerStart = control.markerStart,
            markerEnd = control.markerEnd,
            checked = control.checked,
            hasChildren = control.hasChildren,
            folded = control.folded,
        )
    }
