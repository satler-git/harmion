package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.ParagraphStyle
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
import androidx.compose.ui.text.style.TextIndent
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.sp

/**
 * Renders Markdown while it is edited. The cursor line stays raw and shows its
 * markers; every other line hides the inline markers and is drawn: headings,
 * bold, italic, inline code and links keep their content, while the offsets are
 * mapped back to the source so the caret and IME stay on the same characters.
 *
 * A field that does not have focus renders every line, so a multi-field editor
 * never leaves a previous field's last line raw. While the IME composes, only
 * the composing range stays plain source; committed text on the same line keeps
 * its styles (including link color) so it cannot flicker as composition
 * starts and ends.
 */
fun livePreview(
    value: TextFieldValue,
    focused: Boolean = true,
    foldedStarts: Set<Int> = emptySet(),
    inlineSpans: List<InlineSpan> = emptyList(),
    textSize: BodyTextSize = BodyTextSize.Medium,
    missingLinks: Set<String> = emptySet(),
): VisualTransformation =
    LivePreview(
        activeLines = if (focused) activeLines(value) else emptySet(),
        missingLinks = missingLinks,
        composition = value.composition,
        foldedStarts = foldedStarts,
        textSize = textSize,
        inlineSpans =
            inlineSpans.ifEmpty {
                runCatching { FolioDocuments.inlineSpans(value.text) }.getOrElse { emptyList() }
            },
    )

internal fun activeLines(value: TextFieldValue): Set<Int> {
    val first = lineIndexOf(value.text, value.selection.min)
    val last = lineIndexOf(value.text, value.selection.max)
    return if (first == last) setOf(first) else (first..last).toSet()
}

private data class Piece(
    val start: Int,
    val end: Int,
    val style: SpanStyle?,
    val hidden: Boolean = false,
    /** An IME-composing range: kept as source text and not restyled. */
    val plain: Boolean = false,
)

private data class StyledRange(val start: Int, val end: Int, val style: SpanStyle)

/**
 * A block marker at the line's start. [visible] is what the marker shows on an
 * inactive line, or null to hide it: a quote hides its `>` and relies on the
 * bar drawn by the text run, the way a heading hides its `#`.
 */
private data class BlockMarker(
    val start: Int,
    val end: Int,
    val visible: String?,
    val quote: Boolean = false,
)

/**
 * A visible list marker and its separating space. The space is non-breaking so a
 * long first word (a bare URL, say) cannot wrap away from the marker and leave
 * it alone on the item's first line.
 */
private fun markerText(label: String): String = "$label\u00A0"

/** The list/quote marker at the line's start, if the line is a block marker line. */
private fun blockMarker(
    line: String,
    lineStart: Int,
): BlockMarker? {
    LIST_BULLET.find(line)?.let { match ->
        TASK_ITEM.find(line)?.let { task ->
            val checked = task.groupValues[3].equals("x", ignoreCase = true)
            return BlockMarker(
                lineStart + task.groups[2]!!.range.first,
                lineStart + task.range.last + 1,
                markerText(if (checked) "☑" else "☐"),
            )
        }
        val marker = match.groups[2] ?: return@let
        return BlockMarker(
            lineStart + marker.range.first,
            lineStart + match.range.last + 1,
            markerText("●"),
        )
    }
    LIST_ORDERED.find(line)?.let { match ->
        val number = match.groups[2] ?: return@let
        val delimiter = match.groups[3] ?: return@let
        return BlockMarker(
            lineStart + number.range.first,
            lineStart + match.range.last + 1,
            markerText("${number.value}${delimiter.value}"),
        )
    }
    QUOTE.find(line)?.let { match ->
        val indent = match.groups[1] ?: return@let
        return BlockMarker(
            lineStart + indent.range.last + 1,
            lineStart + match.range.last + 1,
            visible = null,
            quote = true,
        )
    }
    return null
}

private val HEADING = Regex("""^(#{1,6})[ \t]+""")
private val STRIKE = Regex("""~~(.+?)~~""")
private val QUOTE = Regex("""^([ \t]*)>[ \t]?""")
private val MARKER = SpanStyle(color = FolioColors.Outline)
private val MISSING_LINK = SpanStyle(color = FolioColors.MissingLinkBody)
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
private val LINK_BOLD =
    SpanStyle(
        color = FolioColors.Primary,
        textDecoration = TextDecoration.Underline,
        fontWeight = FontWeight.Bold,
    )

private fun headingStyle(level: Int): SpanStyle =
    when (level) {
        1 -> SpanStyle(fontSize = 24.sp, fontWeight = FontWeight.Bold)
        2 -> SpanStyle(fontSize = 21.sp, fontWeight = FontWeight.Bold)
        3 -> SpanStyle(fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        else -> SpanStyle(fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }

private fun headingLineHeight(level: Int) =
    when (level) {
        1 -> 32
        2 -> 28
        3 -> 26
        else -> 24
    }

/** Keeps quote text clear of the 3dp bar [EditorTextRun] draws at the left edge. */
private val quoteIndent = TextIndent(firstLine = 8.sp, restLine = 8.sp)
internal val editorLineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None)

/**
 * Zero-width anchor at the end of every visual line. The live preview drops the
 * newlines and makes each line its own paragraph (a ParagraphStyle range), so
 * an anchor keeps the line-end caret on its line instead of the next one.
 */
internal const val LINE_ANCHOR = '\u2060'

private class LivePreview(
    private val activeLines: Set<Int>,
    private val composition: TextRange?,
    private val missingLinks: Set<String>,
    private val foldedStarts: Set<Int>,
    private val textSize: BodyTextSize,
    private val inlineSpans: List<InlineSpan>,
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
        val transformedToOriginal =
            IntArray(source.length + source.count { it == '\n' } + foldedLines.size * 2 + 4)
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
            val line = source.substring(lineStart, lineEnd)
            val lineVisibleStart = visible
            val heading = HEADING.find(line)
            var block =
                if (heading == null) {
                    blockMarker(
                        line,
                        lineStart,
                    )
                } else {
                    null
                }
            val currentBlock = block
            if (currentBlock?.visible != null && !active) {
                // Task checkboxes and list fold chevrons are painted by
                // EditorTextRun as icons over these reserved slots. Ordinary
                // bullets and ordered numbers keep their text after the fold
                // slot.
                val control = listControlForLine(source, line, lineStart, foldedStarts)
                if (control != null) {
                    val marker =
                        when {
                            control.isTask -> listControlPlaceholder(control.iconCount)
                            control.hasChildren ->
                                CONTROL_SLOT.toString() + currentBlock.visible
                            else -> currentBlock.visible
                        }
                    block = currentBlock.copy(visible = marker)
                }
            }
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
                        MARKER,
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
                            MARKER,
                            false,
                            originalToTransformed,
                            transformedToOriginal,
                            visible,
                            spans,
                        )
                } else if (block.visible != null) {
                    for (i in block.start until block.end) {
                        originalToTransformed[i] = visible
                    }
                    val markerStart = visible
                    builder.append(block.visible)
                    for (i in block.visible.indices) {
                        transformedToOriginal[visible++] = block.start
                    }
                    spans += StyledRange(markerStart, visible, BLOCK_MARKER)
                } else {
                    // A quote hides its `>` like a heading hides its `#`; the bar
                    // is drawn once per consecutive group by the text run.
                    visible =
                        append(
                            builder,
                            source,
                            block.start,
                            block.end,
                            null,
                            true,
                            originalToTransformed,
                            transformedToOriginal,
                            visible,
                            spans,
                        )
                }
                contentStart = block.end
            }
            val pieces =
                hideStrikeDelimiters(
                    spanPieces(source, inlineSpans, contentStart, lineEnd, active, missingLinks),
                    lineStart,
                    line,
                    active,
                ).let { raw -> if (active) withoutCompositionStyles(raw, composition) else raw }
            var contentVisibleStart = -1
            var contentVisibleEnd = -1
            var compositionVisibleStart = -1
            var compositionVisibleEnd = -1
            for (piece in pieces) {
                val pieceVisibleStart = visible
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
                        spans,
                    )
                if (!piece.hidden) {
                    if (contentVisibleStart < 0) contentVisibleStart = pieceVisibleStart
                    contentVisibleEnd = visible
                }
                if (piece.plain) {
                    if (compositionVisibleStart < 0) compositionVisibleStart = pieceVisibleStart
                    compositionVisibleEnd = visible
                }
            }
            if (heading != null && contentVisibleStart >= 0 &&
                contentVisibleEnd > contentVisibleStart
            ) {
                addStyleExcluding(
                    builder,
                    headingStyle(heading.groupValues[1].length),
                    contentVisibleStart,
                    contentVisibleEnd,
                    compositionVisibleStart,
                    compositionVisibleEnd,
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
            for (match in STRIKE.findAll(line)) {
                val from = originalToTransformed[(lineStart + match.range.first).coerceIn(0, source.length)]
                val endIndex = lineStart + match.range.last + 1
                // The newline offset is mapped after this loop; for a match that
                // ends at the line end, use the visible end of the content.
                val to =
                    when {
                        endIndex < lineStart + line.length -> originalToTransformed[endIndex]
                        lineIndex in foldedLines -> originalToTransformed[lineEnd]
                        else -> visible
                    }
                if (to > from) {
                    builder.addStyle(SpanStyle(textDecoration = TextDecoration.LineThrough), from, to)
                }
            }
            // A line break is represented by a paragraph boundary instead of a
            // newline: a ParagraphStyle range that ends with "\n" makes Android
            // append a phantom line, which showed up as a blank line between
            // list items. The anchor keeps the line-end caret on this line.
            val hasNewline = lineEnd < source.length
            val finalEmptyLine = !hasNewline && lineStart == lineEnd
            if (hasNewline && lineIndex !in foldedLines) {
                originalToTransformed[lineEnd] = visible
            }
            if (hasNewline) {
                transformedToOriginal[visible] = lineEnd
                builder.append(LINE_ANCHOR)
                visible++
            } else if (finalEmptyLine && source.isNotEmpty()) {
                // The body ends with a newline: a zero-length paragraph keeps the
                // empty last line without adding a character to the text.
                originalToTransformed[source.length] = visible
                endMapped = true
                builder.addStyle(ParagraphStyle(), visible, visible)
            }
            if (visible > lineVisibleStart) {
                when {
                    heading != null ->
                        builder.addStyle(
                            ParagraphStyle(
                                lineHeight = maxOf(textSize.lineSp, headingLineHeight(heading.groupValues[1].length)).sp,
                                lineHeightStyle = editorLineHeightStyle,
                            ),
                            lineVisibleStart,
                            visible,
                        )
                    block?.visible != null -> {
                        val level = line.takeWhile { it == ' ' || it == '\t' }.sumOf { if (it == '\t') 2L else 1L }
                        val leading = level * textSize.bodySp / 3f
                        val markerWidth =
                            block.visible.sumOf { ch ->
                                when (ch) {
                                    CONTROL_SLOT -> 1.0
                                    '\u00A0' -> 0.3
                                    else -> 0.6
                                }
                            }.toFloat() * textSize.bodySp
                        builder.addStyle(ParagraphStyle(lineHeight = textSize.lineSp.sp, lineHeightStyle = editorLineHeightStyle, textIndent = TextIndent(
                            firstLine = leading.sp, restLine = (leading * 2 + markerWidth).sp,
                        )), lineVisibleStart, visible)
                    }
                    // A quote line starts right of the group's bar, whether the raw
                    // `>` is shown (cursor line) or hidden. restLine keeps wrapped
                    // lines clear of the bar too.
                    block != null && block.quote ->
                        builder.addStyle(
                            ParagraphStyle(
                                lineHeight = (textSize.lineSp - 4).sp,
                                lineHeightStyle = editorLineHeightStyle,
                                textIndent = quoteIndent,
                            ),
                            lineVisibleStart,
                            visible,
                        )
                    // Plain lines need a paragraph style too: without a newline,
                    // consecutive plain lines would otherwise share one paragraph.
                    else ->
                        builder.addStyle(ParagraphStyle(), lineVisibleStart, visible)
                }
            }
            lineStart = lineEnd + 1
            lineIndex++
        }
        if (!endMapped) originalToTransformed[source.length] = visible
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

/** Hides the `~~` delimiters on inactive lines, as core does for bold/italic. */
private fun hideStrikeDelimiters(
    pieces: List<Piece>,
    lineStart: Int,
    line: String,
    active: Boolean,
): List<Piece> {
    if (active) return pieces
    val hidden =
        STRIKE.findAll(line).flatMap { match ->
            listOf(
                IntRange(lineStart + match.range.first, lineStart + match.range.first + 1),
                IntRange(lineStart + match.range.last - 1, lineStart + match.range.last),
            )
        }
    if (hidden.none()) return pieces
    val out = mutableListOf<Piece>()
    for (piece in pieces) {
        var cursor = piece.start
        for (range in hidden) {
            if (range.last < cursor || range.first >= piece.end) continue
            val from = maxOf(cursor, range.first)
            val to = minOf(piece.end, range.last + 1)
            if (from > cursor) out += piece.copy(start = cursor, end = from)
            if (to > from) out += piece.copy(start = from, end = to, hidden = true)
            cursor = to
        }
        if (cursor < piece.end) out += piece.copy(start = cursor)
    }
    return out
}

/**
 * An IME composition keeps committed text on the same line styled; only the
 * composing range itself stays plain source so it is not restyled per word.
 */
private fun withoutCompositionStyles(
    pieces: List<Piece>,
    composition: TextRange?,
): List<Piece> {
    if (composition == null || composition.max <= composition.min) return pieces
    val start = composition.min
    val end = composition.max
    val out = ArrayList<Piece>(pieces.size + 2)
    for (piece in pieces) {
        if (piece.end <= start || piece.start >= end) {
            out += piece
            continue
        }
        if (piece.start < start) out += piece.copy(end = start)
        val from = maxOf(piece.start, start)
        val to = minOf(piece.end, end)
        if (to > from) out += piece.copy(start = from, end = to, style = null, plain = true)
        if (piece.end > end) out += piece.copy(start = end)
    }
    return out
}

/** Add [style] over [start,end), leaving the composing range [plainStart,plainEnd) unstyled. */
private fun addStyleExcluding(
    builder: AnnotatedString.Builder,
    style: SpanStyle,
    start: Int,
    end: Int,
    plainStart: Int,
    plainEnd: Int,
) {
    if (plainStart < 0 || plainEnd <= plainStart || plainEnd <= start || plainStart >= end) {
        builder.addStyle(style, start, end)
        return
    }
    val from = maxOf(start, plainStart)
    val to = minOf(end, plainEnd)
    if (start < from) builder.addStyle(style, start, from)
    if (to < end) builder.addStyle(style, to, end)
}

private fun spanPieces(
    source: String,
    spans: List<InlineSpan>,
    start: Int,
    end: Int,
    active: Boolean,
    missingLinks: Set<String>,
): List<Piece> {
    val pieces = mutableListOf<Piece>()
    var cursor = start
    for (span in spans) {
        if (span.end <= start) continue
        if (span.start >= end) break
        val from = maxOf(span.start, start).coerceAtMost(source.length)
        val to = minOf(span.end, end).coerceAtMost(source.length)
        if (from > cursor) pieces += Piece(cursor, from, null)
        val hidden = span.kind == InlineKind.MARKER || span.kind == InlineKind.HIDDEN
        val style =
            when (span.kind) {
                InlineKind.TEXT ->
                    when {
                        span.bold && span.italic ->
                            SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic)
                        span.bold -> BOLD
                        span.italic -> ITALIC
                        else -> null
                    }
                InlineKind.CODE -> CODE
                InlineKind.WEB_LINK -> if (span.bold) LINK_BOLD else LINK
                InlineKind.LINK -> if (span.target in missingLinks) MISSING_LINK else if (span.bold) LINK_BOLD else LINK
                InlineKind.MARKER -> MARKER
                InlineKind.HIDDEN -> null
            }
        pieces += Piece(from, to, style, hidden && !active)
        cursor = to
    }
    if (cursor < end) pieces += Piece(cursor, end, null)
    return pieces
}
