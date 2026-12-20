package org.harmion.folio

import org.harmion.folio.core.EditorBlock as CoreEditorBlock
import org.harmion.folio.core.EditorSegment as CoreEditorSegment
import org.harmion.folio.core.SegmentKind as CoreSegmentKind
import org.harmion.folio.core.editorSegments as coreEditorSegments
import org.harmion.folio.core.embedRemovalRange as coreEmbedRemovalRange
import org.harmion.folio.core.layoutEditor as coreLayoutEditor

/**
 * One piece of the editor: a text run that stays a single field, or a widget
 * (table/embed) that occupies its exact source range.
 */
sealed interface EditorSegment {
    val start: Int
    val end: Int
}

data class TextSegment(override val start: Int, override val end: Int) : EditorSegment

/**
 * A widget slice. [separatorStart] is the first character of the line break
 * owned by the widget (equal to [start] when there is none).
 */
data class WidgetSegment(
    override val start: Int,
    override val end: Int,
    val block: Block,
    val separatorStart: Int,
) : EditorSegment {
    val separatorLength: Int get() = start - separatorStart
}

/**
 * A code fence: its source stays editable in its own field, while the separator
 * before it belongs to the widget.
 */
data class CodeSegment(
    override val start: Int,
    override val end: Int,
    val block: Block.Code,
    val separatorStart: Int,
) : EditorSegment {
    val separatorLength: Int get() = start - separatorStart
}

/**
 * Split the body at tables, embeds and code fences. Headings, lists, quotes and
 * paragraphs stay in the surrounding text run, so a page without widgets is one
 * text field. Empty text runs are added above a leading widget and below a
 * trailing widget so both ends stay editable.
 */
fun editorSegments(document: Document, body: String): List<EditorSegment> {
    val blocks =
        document.blocks.mapIndexedNotNull { index, block ->
            when (block) {
                is Block.Table, is Block.Embed ->
                    CoreEditorBlock(
                        start = block.range.start,
                        end = block.range.end,
                        widget = true,
                        code = false,
                        index = index,
                    )
                is Block.Code ->
                    CoreEditorBlock(
                        start = block.range.start,
                        end = block.range.end,
                        widget = false,
                        code = true,
                        index = index,
                    )
                else -> null
            }
        }
    return coreEditorSegments(body, blocks).map { segment ->
        when (segment.kind) {
            CoreSegmentKind.TEXT -> TextSegment(segment.start, segment.end)
            CoreSegmentKind.WIDGET -> {
                // The FFI block index is not trusted: a stale or out-of-range
                // value must fall back to an editable text run, not crash.
                val block = segment.blockIndex?.let(document.blocks::getOrNull)
                if (block is Block.Table || block is Block.Embed) {
                    WidgetSegment(
                        start = segment.start,
                        end = segment.end,
                        block = block,
                        separatorStart = segment.separatorStart,
                    )
                } else {
                    // Keep the widget's line break inside the fallback text run so
                    // the assembled body stays contiguous.
                    TextSegment(segment.separatorStart, segment.end)
                }
            }
            CoreSegmentKind.CODE -> {
                val block = segment.blockIndex?.let(document.blocks::getOrNull)
                if (block is Block.Code) {
                    CodeSegment(
                        start = segment.start,
                        end = segment.end,
                        block = block,
                        separatorStart = segment.separatorStart,
                    )
                } else {
                    TextSegment(segment.separatorStart, segment.end)
                }
            }
        }
    }
}

/** The assembled body plus each segment's content start and widget content start. */
data class EditorLayout(
    val body: String,
    val widgetStarts: IntArray,
    val segmentStarts: IntArray,
)

private fun EditorSegment.toCore() =
    CoreEditorSegment(
        kind =
            when (this) {
                is TextSegment -> CoreSegmentKind.TEXT
                is WidgetSegment -> CoreSegmentKind.WIDGET
                is CodeSegment -> CoreSegmentKind.CODE
            },
        start = start,
        end = end,
        separatorStart = if (this is WidgetSegment) separatorStart else if (this is CodeSegment) separatorStart else start,
        blockIndex = null,
    )

/**
 * Assembles the body from the fixed widget slices and the current text runs.
 */
fun layoutEditor(
    baseBody: String,
    segments: List<EditorSegment>,
    texts: List<String>,
): EditorLayout {
    val layout = coreLayoutEditor(baseBody, segments.map(EditorSegment::toCore), texts)
    return EditorLayout(layout.body, layout.widgetStarts.toIntArray(), layout.segmentStarts.toIntArray())
}

fun assembleBody(baseBody: String, segments: List<EditorSegment>, texts: List<String>): String =
    layoutEditor(baseBody, segments, texts).body

/** The segment's content start in the assembled body, after text edits. */
fun editorSegmentStart(
    baseBody: String,
    segments: List<EditorSegment>,
    texts: List<String>,
    segmentIndex: Int,
): Int = layoutEditor(baseBody, segments, texts).segmentStarts.getOrNull(segmentIndex) ?: -1

/** The widget's content start in the assembled body, after text edits. */
fun editorOffset(
    baseBody: String,
    segments: List<EditorSegment>,
    texts: List<String>,
    segmentIndex: Int,
): Int = layoutEditor(baseBody, segments, texts).widgetStarts.getOrNull(segmentIndex) ?: -1

/** The editable segment (text or code) that owns [offset], nearest one otherwise. */
fun textSegmentIndexForOffset(segments: List<EditorSegment>, offset: Int): Int? {
    val editable =
        segments.indices.filter {
            segments[it] is TextSegment || segments[it] is CodeSegment
        }
    if (editable.isEmpty()) return null
    editable.firstOrNull { offset in segments[it].start..segments[it].end }?.let { return it }
    return editable.lastOrNull { segments[it].end <= offset } ?: editable.first()
}

/**
 * The line range to delete for an embed whose content starts at [start] and is
 * [length] characters long.
 */
fun embedRemovalRange(body: String, start: Int, length: Int): IntRange? =
    coreEmbedRemovalRange(body, start, length)?.let { it.start until it.end }
