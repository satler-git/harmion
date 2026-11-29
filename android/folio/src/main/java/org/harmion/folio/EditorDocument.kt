package org.harmion.folio

import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Document

/**
 * One piece of the editor: a text run that stays a single field, or a widget
 * (table/embed) that occupies its exact source range. Segments tile the body.
 */
sealed interface EditorSegment {
    val start: Int
    val end: Int
}

data class TextSegment(override val start: Int, override val end: Int) : EditorSegment

data class WidgetSegment(
    override val start: Int,
    override val end: Int,
    val block: DocBlock,
) : EditorSegment

/**
 * Split the body at tables and embeds. Headings, lists, quotes and code stay in
 * the surrounding text run, so a page without widgets is one text field.
 */
fun editorSegments(document: Document, body: String): List<EditorSegment> {
    val widgets =
        document.blocks.filter {
            it is DocBlock.Table || it is DocBlock.Embed
        }
    if (widgets.isEmpty()) return listOf(TextSegment(0, body.length))
    val segments = ArrayList<EditorSegment>()
    var cursor = 0
    for (widget in widgets) {
        if (widget.range.start > cursor) {
            segments += TextSegment(cursor, widget.range.start)
        }
        segments += WidgetSegment(widget.range.start, widget.range.end, widget)
        cursor = widget.range.end
    }
    if (cursor < body.length) {
        segments += TextSegment(cursor, body.length)
    }
    return segments
}

/**
 * The widget's start offset in the assembled body, after text edits shifted the
 * segments before it. Used to find the widget's block in a fresh parse.
 */
fun editorOffset(segments: List<EditorSegment>, texts: List<String>, segmentIndex: Int): Int {
    var offset = 0
    for (index in 0 until segmentIndex) {
        offset +=
            when (val segment = segments[index]) {
                is TextSegment -> texts.getOrElse(index) { "" }.length
                is WidgetSegment -> segment.end - segment.start
            }
    }
    return offset
}

/**
 * Rebuild the body from the fixed widget slices and the current text runs.
 * [texts] has one entry per segment; widget entries are ignored.
 */
fun assembleBody(body: String, segments: List<EditorSegment>, texts: List<String>): String =
    buildString {
        segments.forEachIndexed { index, segment ->
            when (segment) {
                is TextSegment ->
                    append(
                        texts.getOrNull(index)
                            ?: body.substring(segment.start, segment.end),
                    )
                is WidgetSegment -> append(body.substring(segment.start, segment.end))
            }
        }
    }
