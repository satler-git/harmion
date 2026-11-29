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
 *
 * A field that does not have focus renders every line, so a multi-field editor
 * never leaves a previous field's last line raw. While the IME composes, the
 * cursor line stays plain source so the composition does not restyle per word.
 */
fun livePreview(
    value: TextFieldValue,
    focused: Boolean = true,
    foldedStarts: Set<Int> = emptySet(),
): VisualTransformation =
    LivePreview(
        activeLines = if (focused) activeLines(value) else emptySet(),
        composing = value.composition != null,
        foldedStarts = foldedStarts,
    )

private fun activeLines(value: TextFieldValue): Set<Int> {
    val first = lineIndexOf(value.text, value.selection.min)
    val last = lineIndexOf(value.text, value.selection.max)
    return if (first == last) setOf(first) else (first..last).toSet()
}

private data class Piece(
    val start: Int,
    val end: Int,
    val style: SpanStyle?,
    val hidden: Boolean = false,
)

private data class StyledRange(val start: Int, val end: Int, val style: SpanStyle)

private data class BlockMarker(val start: Int, val end: Int, val visible: String)

/** The list/quote marker at the line's start, if the line is a block marker line. */
private fun blockMarker(line: String, lineStart: Int): BlockMarker? {
    LIST_BULLET.find(line)?.let { match ->
        val marker = match.groups[2] ?: return@let
        return BlockMarker(
            lineStart + marker.range.first,
            lineStart + match.range.last + 1,
            "・ ",
        )
    }
    LIST_ORDERED.find(line)?.let { match ->
        val number = match.groups[2] ?: return@let
        val delimiter = match.groups[3] ?: return@let
        return BlockMarker(
            lineStart + number.range.first,
            lineStart + match.range.last + 1,
            "${number.value}${delimiter.value} ",
        )
    }
    QUOTE.find(line)?.let { match ->
        val indent = match.groups[1] ?: return@let
        return BlockMarker(
            lineStart + indent.range.last + 1,
            lineStart + match.range.last + 1,
            "▎ ",
        )
    }
    return null
}

private val HEADING = Regex("""^(#{1,6})[ \t]+""")
private val LIST_BULLET = Regex("""^([ \t]*)([-*+])[ \t]+""")
private val LIST_ORDERED = Regex("""^([ \t]*)(\d{1,9})([.)])[ \t]+""")
private val QUOTE = Regex("""^([ \t]*)>[ \t]?""")
private val MARKER = SpanStyle(color = FolioColors.Outline)
private val BLOCK_MARKER = SpanStyle(color = FolioColors.OnSurfaceVariant)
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

private class LivePreview(
    private val activeLines: Set<Int>,
    private val composing: Boolean,
    private val foldedStarts: Set<Int>,
) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val source = text.text
        val builder = AnnotatedString.Builder()
        val originalToTransformed = IntArray(source.length + 1)
        val lineStarts = ArrayList<Int>()
        var lineStartScan = 0
        while (lineStartScan <= source.length) {
            lineStarts += lineStartScan
            val next = source.indexOf('\n', lineStartScan)
            if (next < 0) break
            lineStartScan = next + 1
        }
        val hiddenLines = hiddenLineIndices(source, foldedStarts)
        val foldedLines =
            foldedStarts
                .mapNotNull { start ->
                    val item = outlineItemAt(source, start) ?: return@mapNotNull null
                    if (item.start != start || !outlineHasChildren(source, item)) {
                        return@mapNotNull null
                    }
                    lineStarts.indexOf(start)
                }
                .toSet()
        val transformedToOriginal = IntArray(source.length + foldedLines.size * 2 + 2)
        var visible = 0
        var lineStart = 0
        var lineIndex = 0
        var endMapped = false
        while (lineStart <= source.length) {
            val lineEnd =
                source.indexOf('\n', lineStart).let { if (it < 0) source.length else it }
            if (lineIndex in hiddenLines) {
                for (i in lineStart..lineEnd) originalToTransformed[i] = visible
                if (lineEnd >= source.length) break
                lineStart = lineEnd + 1
                lineIndex++
                continue
            }
            val active = lineIndex in activeLines
            val plainActive = active && composing
            val line = source.substring(lineStart, lineEnd)
            val heading = HEADING.find(line)
            val block = if (heading == null) blockMarker(line, lineStart) else null
            var contentStart = lineStart
            val spans = mutableListOf<StyledRange>()
            if (heading != null) {
                val markerEnd = lineStart + heading.range.last + 1
                visible =
                    append(
                        builder,
                        source,
                        lineStart,
                        markerEnd,
                        if (plainActive) null else MARKER,
                        !active,
                        originalToTransformed,
                        transformedToOriginal,
                        visible,
                        spans,
                    )
                contentStart = markerEnd
            }
            if (block != null) {
                if (block.start > lineStart) {
                    visible =
                        append(
                            builder,
                            source,
                            lineStart,
                            block.start,
                            null,
                            false,
                            originalToTransformed,
                            transformedToOriginal,
                            visible,
                            spans,
                        )
                }
                if (active) {
                    visible =
                        append(
                            builder,
                            source,
                            block.start,
                            block.end,
                            if (plainActive) null else MARKER,
                            false,
                            originalToTransformed,
                            transformedToOriginal,
                            visible,
                            spans,
                        )
                } else {
                    for (i in block.start until block.end) {
                        originalToTransformed[i] = visible
                    }
                    val markerStart = visible
                    builder.append(block.visible)
                    for (i in block.visible.indices) {
                        transformedToOriginal[visible++] = block.start
                    }
                    spans += StyledRange(markerStart, visible, BLOCK_MARKER)
                }
                contentStart = block.end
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
                        if (plainActive) null else piece.style,
                        piece.hidden,
                        originalToTransformed,
                        transformedToOriginal,
                        visible,
                        spans,
                    )
            }
            if (heading != null && !plainActive && contentVisibleStart >= 0 &&
                contentVisibleEnd > contentVisibleStart
            ) {
                builder.addStyle(
                    headingStyle(heading.groupValues[1].length),
                    contentVisibleStart,
                    contentVisibleEnd,
                )
            }
            if (lineIndex in foldedLines) {
                originalToTransformed[lineEnd] = visible
                val ellipsisStart = visible
                builder.append(" …")
                repeat(2) { transformedToOriginal[visible++] = lineEnd }
                spans += StyledRange(ellipsisStart, visible, MARKER)
                endMapped = lineEnd == source.length
            }
            for (span in spans) {
                builder.addStyle(span.style, span.start, span.end)
            }
            if (lineEnd < source.length) {
                if (lineIndex !in foldedLines) originalToTransformed[lineEnd] = visible
                transformedToOriginal[visible] = lineEnd
                builder.append('\n')
                visible++
            }
            lineStart = lineEnd + 1
            lineIndex++
        }
        if (!endMapped) {
            originalToTransformed[source.length] = visible
            transformedToOriginal[visible] = source.length
        }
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
    spans: MutableList<StyledRange>,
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
        spans += StyledRange(visibleStart, position, style)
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
            source[i] == '\\' && i + 1 < end -> i += 2
            source.startsWith("**", i) -> {
                var close = source.indexOf("**", i + 2)
                while (close in (i + 2) until end && !canCloseBold(source, close)) {
                    close = source.indexOf("**", close + 2)
                }
                if (close in (i + 2) until end && canOpenBold(source, i)) {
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
                    when {
                        pipe == null -> pieces += Piece(i + 2, close, LINK)
                        pipe + 1 < close -> {
                            pieces += Piece(i + 2, pipe + 1, null, !active)
                            pieces += Piece(pipe + 1, close, LINK)
                        }
                        else -> {
                            pieces += Piece(i + 2, pipe, LINK)
                            pieces += Piece(pipe, pipe + 1, MARKER, !active)
                        }
                    }
                    pieces += Piece(close, close + 2, MARKER, !active)
                    i = close + 2
                    plain = i
                } else {
                    i++
                }
            }
            source[i] == '*' || source[i] == '_' -> {
                val marker = source[i]
                var close = findItalicClose(source, i + 1, end, marker)
                while (close != null && !canCloseItalic(source, close, marker)) {
                    close = findItalicClose(source, close + 1, end, marker)
                }
                if (close != null && canOpenItalic(source, i, marker)) {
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

private fun findItalicClose(source: String, from: Int, end: Int, marker: Char): Int? {
    var i = from
    while (i < end) {
        if (source[i] == '\\') {
            i += 2
            continue
        }
        if (source[i] == marker && !source.startsWith("**", i)) return i
        i++
    }
    return null
}

private fun canOpenItalic(source: String, i: Int, marker: Char): Boolean {
    if (i + 1 >= source.length) return false
    if (source[i + 1].isWhitespace()) return false
    if (marker == '_' && i > 0 && source[i - 1].isLetterOrDigit()) return false
    return true
}

private fun canCloseItalic(source: String, i: Int, marker: Char): Boolean {
    if (i <= 0) return false
    if (source[i - 1].isWhitespace()) return false
    if (marker == '_' && i + 1 < source.length && source[i + 1].isLetterOrDigit()) return false
    return true
}

private fun canOpenBold(source: String, i: Int): Boolean {
    if (i + 2 >= source.length) return false
    return !source[i + 2].isWhitespace()
}

private fun canCloseBold(source: String, i: Int): Boolean {
    if (i <= 0) return false
    return !source[i - 1].isWhitespace()
}
