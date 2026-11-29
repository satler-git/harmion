package org.harmion.folio

import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Document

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
 * owned by the widget (equal to [start] when there is none). Owning the break
 * keeps the widget on its own line even when the preceding text is edited.
 */
data class WidgetSegment(
    override val start: Int,
    override val end: Int,
    val block: DocBlock,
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
    val block: DocBlock.Code,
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
    val widgets =
        document.blocks.filter {
            it is DocBlock.Table || it is DocBlock.Embed || it is DocBlock.Code
        }
    if (widgets.isEmpty()) return listOf(TextSegment(0, body.length))
    val segments = ArrayList<EditorSegment>()
    var cursor = 0
    for (widget in widgets) {
        val separator = separatorStart(body, widget.range.start)
        // A line break that is already inside a preceding widget's slice is not
        // owned again; otherwise the widget owns the break before it.
        val owned = if (separator >= cursor) separator else widget.range.start
        if (owned > cursor) {
            segments += TextSegment(cursor, owned)
        }
        segments +=
            if (widget is DocBlock.Code) {
                CodeSegment(widget.range.start, widget.range.end, widget, owned)
            } else {
                WidgetSegment(widget.range.start, widget.range.end, widget, owned)
            }
        cursor = widget.range.end
    }
    if (cursor < body.length) {
        segments += TextSegment(cursor, body.length)
    }
    if (segments.firstOrNull() !is TextSegment) {
        segments.add(0, TextSegment(0, 0))
    }
    if (segments.lastOrNull() !is TextSegment) {
        segments += TextSegment(body.length, body.length)
    }
    return segments
}

private fun separatorStart(body: String, start: Int): Int {
    if (start <= 0) return start
    return when {
        start >= 2 && body[start - 2] == '\r' && body[start - 1] == '\n' -> start - 2
        body[start - 1] == '\n' -> start - 1
        else -> start
    }
}

/** The assembled body and the content start of every widget segment. */
data class EditorLayout(val body: String, val widgetStarts: IntArray)

/**
 * Assembles the body from the fixed widget slices and the current text runs.
 * A line break is inserted when a text run would otherwise join a widget to the
 * previous line; the widgets' own separators are kept as written.
 */
fun layoutEditor(
    baseBody: String,
    segments: List<EditorSegment>,
    texts: List<String>,
): EditorLayout {
    val out = StringBuilder()
    val starts = IntArray(segments.size) { -1 }
    segments.forEachIndexed { index, segment ->
        when (segment) {
            is TextSegment -> {
                val text = texts.getOrElse(index) { "" }
                if (text.isNotEmpty() && out.isNotEmpty() && out[out.length - 1] != '\n') {
                    out.append('\n')
                }
                out.append(text)
            }
            is WidgetSegment -> {
                if (out.isNotEmpty() && out[out.length - 1] != '\n' && segment.separatorLength == 0) {
                    out.append('\n')
                }
                starts[index] = out.length + segment.separatorLength
                if (segment.separatorLength > 0) {
                    out.append(baseBody, segment.separatorStart, segment.start)
                }
                out.append(baseBody, segment.start, segment.end)
            }
            is CodeSegment -> {
                if (out.isNotEmpty() && out[out.length - 1] != '\n' && segment.separatorLength == 0) {
                    out.append('\n')
                }
                starts[index] = out.length + segment.separatorLength
                if (segment.separatorLength > 0) {
                    out.append(baseBody, segment.separatorStart, segment.start)
                }
                out.append(
                    texts.getOrElse(index) {
                        baseBody.substring(segment.start, segment.end)
                    },
                )
            }
        }
    }
    return EditorLayout(out.toString(), starts)
}

fun assembleBody(baseBody: String, segments: List<EditorSegment>, texts: List<String>): String =
    layoutEditor(baseBody, segments, texts).body

/** True when both segment lists have the same editable/fixed shape. */
fun sameShape(a: List<EditorSegment>, b: List<EditorSegment>): Boolean =
    a.size == b.size &&
        a.indices.all { index ->
            when (a[index]) {
                is TextSegment -> b[index] is TextSegment
                is CodeSegment -> b[index] is CodeSegment
                is WidgetSegment -> b[index] is WidgetSegment
            }
        }

/** The widget's content start in the assembled body, after text edits. */
fun editorOffset(
    baseBody: String,
    segments: List<EditorSegment>,
    texts: List<String>,
    segmentIndex: Int,
): Int = layoutEditor(baseBody, segments, texts).widgetStarts.getOrNull(segmentIndex) ?: -1
