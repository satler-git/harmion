package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.sp

/**
 * Renders Markdown while it is edited. The cursor line stays raw and shows its
 * markers; every other line hides the inline markers and is drawn: headings,
 * bold, italic, inline code and links keep their content, while the offsets are
 * mapped back to the source so the caret and IME stay on the same characters.
 */
fun livePreview(value: TextFieldValue): VisualTransformation = LivePreview(activeLines(value))

private fun activeLines(value: TextFieldValue): Set<Int> {
    val first = lineOf(value.text, value.selection.min)
    val last = lineOf(value.text, value.selection.max)
    return if (first == last) setOf(first) else (first..last).toSet()
}

private fun lineOf(text: String, offset: Int): Int {
    val limit = offset.coerceIn(0, text.length)
    var line = 0
    for (i in 0 until limit) {
        if (text[i] == '\n') line++
    }
    return line
}

private data class Piece(
    val start: Int,
    val end: Int,
    val style: SpanStyle?,
    val hidden: Boolean = false,
)

private val HEADING = Regex("""^(#{1,6})[ \t]+""")
private val MARKER = SpanStyle(color = FolioColors.Outline)
private val BOLD = SpanStyle(fontWeight = FontWeight.Bold)
private val ITALIC = SpanStyle(fontStyle = FontStyle.Italic)
private val CODE =
    SpanStyle(
        fontFamily = FontFamily.Monospace,
        fontSize = 13.sp,
        background = FolioColors.Surface2,
    )
private val LINK = SpanStyle(color = FolioColors.Primary, textDecoration = TextDecoration.Underline)

private fun headingStyle(level: Int): SpanStyle =
    when (level) {
        1 -> SpanStyle(fontSize = 24.sp, fontWeight = FontWeight.Bold)
        2 -> SpanStyle(fontSize = 21.sp, fontWeight = FontWeight.Bold)
        3 -> SpanStyle(fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        else -> SpanStyle(fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }

private class LivePreview(private val activeLines: Set<Int>) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val source = text.text
        val builder = AnnotatedString.Builder()
        val originalToTransformed = IntArray(source.length + 1)
        val transformedToOriginal = IntArray(source.length + 1)
        var visible = 0
        var lineStart = 0
        var lineIndex = 0
        while (lineStart <= source.length) {
            val lineEnd =
                source.indexOf('\n', lineStart).let { if (it < 0) source.length else it }
            val active = lineIndex in activeLines
            val line = source.substring(lineStart, lineEnd)
            val heading = HEADING.find(line)
            var contentStart = lineStart
            if (heading != null) {
                val markerEnd = lineStart + heading.range.last + 1
                visible =
                    append(
                        builder,
                        source,
                        lineStart,
                        markerEnd,
                        MARKER,
                        !active,
                        originalToTransformed,
                        transformedToOriginal,
                        visible,
                    )
                contentStart = markerEnd
            }
            val pieces = parseInline(source, contentStart, lineEnd, active)
            var contentVisibleStart = -1
            var contentVisibleEnd = -1
            for (piece in pieces) {
                if (!piece.hidden) {
                    if (contentVisibleStart < 0) contentVisibleStart = visible
                    contentVisibleEnd = visible + (piece.end - piece.start)
                }
                visible =
                    append(
                        builder,
                        source,
                        piece.start,
                        piece.end,
                        piece.style,
                        piece.hidden,
                        originalToTransformed,
                        transformedToOriginal,
                        visible,
                    )
            }
            if (heading != null && contentVisibleStart >= 0 && contentVisibleEnd > contentVisibleStart) {
                builder.addStyle(
                    headingStyle(heading.groupValues[1].length),
                    contentVisibleStart,
                    contentVisibleEnd,
                )
            }
            if (lineEnd < source.length) {
                originalToTransformed[lineEnd] = visible
                transformedToOriginal[visible] = lineEnd
                builder.append('\n')
                visible++
            }
            lineStart = lineEnd + 1
            lineIndex++
        }
        originalToTransformed[source.length] = visible
        transformedToOriginal[visible] = source.length
        return TransformedText(
            builder.toAnnotatedString(),
            object : OffsetMapping {
                override fun originalToTransformed(offset: Int): Int =
                    originalToTransformed[offset.coerceIn(0, source.length)]

                override fun transformedToOriginal(offset: Int): Int =
                    transformedToOriginal[offset.coerceIn(0, visible)]
            },
        )
    }
}

private fun append(
    builder: AnnotatedString.Builder,
    source: String,
    start: Int,
    end: Int,
    style: SpanStyle?,
    hidden: Boolean,
    originalToTransformed: IntArray,
    transformedToOriginal: IntArray,
    visible: Int,
): Int {
    if (hidden) {
        for (i in start until end) originalToTransformed[i] = visible
        return visible
    }
    val visibleStart = visible
    var position = visible
    for (i in start until end) {
        originalToTransformed[i] = position
        transformedToOriginal[position] = i
        position++
    }
    builder.append(source.substring(start, end))
    if (style != null && position > visibleStart) {
        builder.addStyle(style, visibleStart, position)
    }
    return position
}

private fun parseInline(
    source: String,
    start: Int,
    end: Int,
    active: Boolean,
): List<Piece> {
    val pieces = mutableListOf<Piece>()
    var i = start
    var plain = start
    fun flush(upTo: Int) {
        if (upTo > plain) pieces += Piece(plain, upTo, null)
    }
    while (i < end) {
        when {
            source.startsWith("**", i) -> {
                val close = source.indexOf("**", i + 2)
                if (close in (i + 2) until end) {
                    flush(i)
                    pieces += Piece(i, i + 2, MARKER, !active)
                    pieces += Piece(i + 2, close, BOLD)
                    pieces += Piece(close, close + 2, MARKER, !active)
                    i = close + 2
                    plain = i
                } else {
                    i++
                }
            }
            source[i] == '`' -> {
                val close = source.indexOf('`', i + 1)
                if (close in (i + 1) until end) {
                    flush(i)
                    pieces += Piece(i, i + 1, MARKER, !active)
                    pieces += Piece(i + 1, close, CODE)
                    pieces += Piece(close, close + 1, MARKER, !active)
                    i = close + 1
                    plain = i
                } else {
                    i++
                }
            }
            source.startsWith("[[", i) -> {
                val close = source.indexOf("]]", i + 2)
                if (close in (i + 2) until end) {
                    flush(i)
                    pieces += Piece(i, i + 2, MARKER, !active)
                    val pipe = source.indexOf('|', i + 2).takeIf { it in (i + 2) until close }
                    if (pipe != null) {
                        pieces += Piece(i + 2, pipe + 1, null, !active)
                        pieces += Piece(pipe + 1, close, LINK)
                    } else {
                        pieces += Piece(i + 2, close, LINK)
                    }
                    pieces += Piece(close, close + 2, MARKER, !active)
                    i = close + 2
                    plain = i
                } else {
                    i++
                }
            }
            source[i] == '*' || source[i] == '_' -> {
                val close = source.indexOf(source[i], i + 1)
                if (close in (i + 1) until end &&
                    !source.startsWith("**", i) &&
                    !source.startsWith("**", close)
                ) {
                    flush(i)
                    pieces += Piece(i, i + 1, MARKER, !active)
                    pieces += Piece(i + 1, close, ITALIC)
                    pieces += Piece(close, close + 1, MARKER, !active)
                    i = close + 1
                    plain = i
                } else {
                    i++
                }
            }
            else -> i++
        }
    }
    flush(end)
    return pieces
}
