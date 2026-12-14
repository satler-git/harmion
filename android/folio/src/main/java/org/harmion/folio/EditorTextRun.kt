package org.harmion.folio

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.withTimeoutOrNull

/** Read the first displayed line inside the scroll viewport, including a partially clipped line. */
internal fun Modifier.reportVisibleLine(layout: TextLayoutResult?, report: (String?) -> Unit): Modifier =
    onGloballyPositioned { coordinates ->
        val bounds = coordinates.boundsInWindow()
        val excerpt = if (layout != null && bounds.height > 0f) {
            val top = layout.getLineForVerticalPosition(bounds.top - coordinates.positionInWindow().y)
            val bottom = layout.getLineForVerticalPosition(bounds.bottom - coordinates.positionInWindow().y)
            val text = layout.layoutInput.text.text
            (minOf(top, bottom)..maxOf(top, bottom)).firstNotNullOfOrNull { line ->
                text.substring(layout.getLineStart(line), layout.getLineEnd(line))
                    .replace(LINE_ANCHOR.toString(), "")
                    .takeIf { it.isNotBlank() }
                    ?.trim()
            }
        } else null
        report(excerpt)
    }

/** Targets whose link spans do not resolve in [index]. */
internal fun missingLinkTargets(
    inlineSpans: List<InlineSpan>,
    index: LinkIndex,
): Set<String> =
    inlineSpans
        .asSequence()
        .filter { it.kind == InlineKind.LINK }
        .mapNotNull { it.target }
        .distinct()
        .filter { target -> index.resolve(target) == null }
        .toSet()

/**
 * One editable text run of the document. Renders the live preview, turns taps
 * on a bullet into fold toggles and taps on `[[links]]` into navigation, and
 * leaves long presses to the platform so selection still works.
 */
@Composable
internal fun EditorTextRun(
    value: TextFieldValue,
    segmentIndex: Int,
    index: LinkIndex,
    textSize: BodyTextSize,
    readOnly: Boolean,
    foldedStarts: Set<Int>,
    onValueChange: (TextFieldValue) -> Unit,
    onVisibleLine: (String?) -> Unit = {},
    onToggleFold: (Int) -> Unit,
    onOpenLink: (String) -> Unit,
    onKeyEvent: (KeyEvent) -> Boolean,
    modifier: Modifier = Modifier,
    onMissingLink: (String, LinkIndex) -> Unit = { _, _ -> },
) {
    val interaction = remember(segmentIndex) { MutableInteractionSource() }
    val focused by interaction.collectIsFocusedAsState()
    val inlineSpans =
        remember(value.text) {
            runCatching { FolioDocuments.inlineSpans(value.text) }.getOrElse { emptyList() }
        }
    val missingLinks = remember(inlineSpans, index) { missingLinkTargets(inlineSpans, index) }
    val reportedMissing = remember(index) { mutableSetOf<String>() }
    LaunchedEffect(missingLinks, index) {
        for (target in missingLinks) {
            if (reportedMissing.add(target)) onMissingLink(target, index)
        }
    }
    val uriHandler = androidx.compose.ui.platform.LocalUriHandler.current
    val preview = livePreview(value, focused, foldedStarts, inlineSpans = inlineSpans, textSize = textSize, missingLinks = missingLinks)
    val transformed = remember(value, focused, foldedStarts, inlineSpans, textSize, missingLinks) {
        preview.filter(AnnotatedString(value.text))
    }
    var layout by remember(segmentIndex) { mutableStateOf<TextLayoutResult?>(null) }
    val quoteBars = remember(value.text) { quoteBarRanges(value.text) }
    val indentedItems = remember(value.text, foldedStarts) {
        val hidden = if (foldedStarts.isEmpty()) emptySet() else hiddenLineIndices(value.text, foldedStarts)
        var start = 0
        buildList {
            value.text.splitToSequence('\n').forEachIndexed { index, line ->
                val indent = INDENTED_LIST_ITEM.find(line)?.groupValues?.get(1).orEmpty()
                if (indent.isNotEmpty() && index !in hidden) {
                    add(IndentGuideItem(start, start + line.length, indent, index))
                }
                start += line.length + 1
            }
        }
    }
    val guideLines = remember(indentedItems) {
        guideLines(indentedItems.map { it.depth to it.line })
    }
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        readOnly = readOnly,
        modifier =
            modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 24.dp)
                .reportVisibleLine(layout, onVisibleLine)
                .drawBehind {
                    val textLayout = layout ?: return@drawBehind
                    if (textLayout.layoutInput.text.text != transformed.text.text) return@drawBehind
                    val mapping = transformed.offsetMapping
                    val lastOffset = transformed.text.length
                    for ((index, item) in indentedItems.withIndex()) {
                        if (item.line !in guideLines) continue
                        val firstLine = textLayout.getLineForOffset(mapping.originalToTransformed(item.start))
                        val lastLine = textLayout.getLineForOffset(mapping.originalToTransformed(item.end))
                        // The innermost indent marks this item's own level.
                        val offset = mapping.originalToTransformed(item.start + item.indent.lastIndex)
                        val x = textLayout.getHorizontalPosition(offset, usePrimaryDirection = true)
                        // Keep the guide unbroken through the gap before the next
                        // item at the same depth; a shallower or deeper line ends it.
                        val next = indentedItems.getOrNull(index + 1)
                        val nextLine =
                            if (next != null && next.line == item.line + 1 && next.depth == item.depth) {
                                textLayout.getLineForOffset(mapping.originalToTransformed(next.start))
                            } else {
                                -1
                            }
                        val bottom =
                            if (nextLine > lastLine) {
                                textLayout.getLineTop(nextLine)
                            } else {
                                textLayout.getLineBottom(lastLine)
                            }
                        drawLine(
                            color = FolioColors.Outline,
                            start = Offset(x, textLayout.getLineTop(firstLine)),
                            end = Offset(x, bottom),
                            strokeWidth = 2.dp.toPx(),
                        )
                    }
                    val barWidth = QUOTE_BAR_WIDTH.toPx()
                    val corner = QUOTE_BAR_RADIUS.toPx()
                    for (bar in quoteBars) {
                        val firstOffset =
                            mapping.originalToTransformed(bar.start).coerceIn(0, lastOffset)
                        val lastOffsetInBar =
                            mapping
                                .originalToTransformed((bar.end - 1).coerceAtLeast(bar.start))
                                .coerceIn(0, lastOffset)
                        val firstLine = textLayout.getLineForOffset(firstOffset)
                        val lastLine = textLayout.getLineForOffset(lastOffsetInBar)
                        val top = textLayout.getLineTop(firstLine)
                        val bottom = textLayout.getLineBottom(lastLine)
                        if (bottom <= top) continue
                        drawRoundRect(
                            color = FolioColors.OutlineVariant,
                            topLeft = Offset(0f, top),
                            size = Size(barWidth, bottom - top),
                            cornerRadius = CornerRadius(corner, corner),
                        )
                    }
                }
                .onPreviewKeyEvent(onKeyEvent)
                .pointerInput(value.text, foldedStarts, readOnly) {
                    if (readOnly) return@pointerInput
                    val tapTimeoutMs = 300L
                    awaitEachGesture {
                        val down =
                            awaitFirstDown(
                                requireUnconsumed = false,
                                pass = PointerEventPass.Final,
                            )
                        var upChange: PointerInputChange? = null
                        withTimeoutOrNull(tapTimeoutMs) {
                            while (true) {
                                val event = awaitPointerEvent(PointerEventPass.Final)
                                val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                if (!change.pressed) {
                                    upChange = change
                                    break
                                }
                            }
                        }
                        val up = upChange ?: return@awaitEachGesture
                        val slop = viewConfiguration.touchSlop
                        val dx = up.position.x - down.position.x
                        val dy = up.position.y - down.position.y
                        if (dx * dx + dy * dy > slop * slop) return@awaitEachGesture
                        val layoutResult = layout ?: return@awaitEachGesture
                        val transformedOffset = layoutResult.getOffsetForPosition(up.position)
                        val sourceOffset =
                            transformed.offsetMapping
                                .transformedToOriginal(transformedOffset)
                                .coerceIn(0, value.text.length)
                        // A tap past the line's right edge must be resolved
                        // before marker/link checks: getOffsetForPosition then
                        // points at the next line's first character.
                        val tappedLayoutLine = layoutResult.getLineForVerticalPosition(up.position.y)
                        if (up.position.x > layoutResult.getLineRight(tappedLayoutLine)) {
                            val visualStart = layoutResult.getLineStart(tappedLayoutLine)
                            val sourceEnd =
                                sourceLineEndForVisualStart(
                                    value.text,
                                    visualStart,
                                    transformed.offsetMapping,
                                )
                            onValueChange(
                                value.copy(
                                    selection = TextRange(sourceEnd),
                                    composition = null,
                                ),
                            )
                            return@awaitEachGesture
                        }
                        val marker = tapOnOutlineMarker(value.text, sourceOffset)
                        if (marker != null) {
                            // Task items show a fold arrow followed by the checkbox;
                            // tapping the arrow folds, tapping the box toggles.
                            if (outlineHasChildren(value.text, marker)) {
                                val visual = transformed.offsetMapping.originalToTransformed(marker.start)
                                val arrowEnd = layoutResult.getHorizontalPosition(visual + 1, true)
                                if (up.position.x < arrowEnd) {
                                    onToggleFold(marker.start)
                                    return@awaitEachGesture
                                }
                            }
                            val toggled = toggleTaskAt(value.text, marker.start)
                            if (toggled != null) {
                                onValueChange(toggled)
                                return@awaitEachGesture
                            }
                            onToggleFold(marker.start)
                            return@awaitEachGesture
                        }
                        // The trailing ellipsis is the only visible control on a
                        // folded line; tapping it should unfold the item.
                        val sourceLine = lineStartOf(value.text, sourceOffset)
                        if (sourceLine in foldedStarts && sourceOffset >= lineEndOf(value.text, sourceLine)) {
                            onToggleFold(sourceLine)
                            return@awaitEachGesture
                        }
                        val url = inlineSpans.firstOrNull {
                            it.kind == InlineKind.WEB_LINK && sourceOffset in it.start until it.end
                        }?.target
                        if (url != null) {
                            try { uriHandler.openUri(url) } catch (_: IllegalArgumentException) { /* No browser installed. */ }
                            return@awaitEachGesture
                        }
                        val link = linkAt(value.text, sourceOffset)
                        if (link != null) {
                            onOpenLink(link.target)
                            return@awaitEachGesture
                        }
                    }
                },
        textStyle =
            TextStyle(
                color = FolioColors.BodyText,
                fontSize = textSize.bodySp.sp,
                lineHeight = textSize.lineSp.sp,
                lineHeightStyle = editorLineHeightStyle,
            ),
        cursorBrush = SolidColor(FolioColors.Primary),
        interactionSource = interaction,
        visualTransformation = preview,
        onTextLayout = { layout = it },
    )
}

/**
 * A guide is drawn only for items that have at least one sibling under the same
 * parent. A lone child gets no vertical line. Input is (depth, line) in order.
 */
internal fun guideLines(items: List<Pair<Int, Int>>): Set<Int> {
    val out = HashSet<Int>()
    for (index in items.indices) {
        val (depth, line) = items[index]
        if (depth == 0) continue
        var parent = index - 1
        while (parent >= 0 && items[parent].first >= depth) parent--
        if (parent < 0) continue
        val parentDepth = items[parent].first
        var siblings = 0
        var cursor = parent + 1
        while (cursor < items.size && items[cursor].first > parentDepth) {
            if (items[cursor].first == depth) siblings++
            cursor++
        }
        if (siblings >= 2) out += line
    }
    return out
}

/** Matches the reading view's quote bar: 3dp wide with 2dp rounded ends. */
private val QUOTE_BAR_WIDTH = 3.dp
private val QUOTE_BAR_RADIUS = 2.dp
private val INDENTED_LIST_ITEM = Regex("""^([ \t]+)(?:[-*+]|\d{1,9}[.)])[ \t]+""")

/** A list line's source range, leading indent and source line. */
private data class IndentGuideItem(
    val start: Int,
    val end: Int,
    val indent: String,
    val line: Int,
) {
    val depth: Int get() = indent.sumOf { if (it == '\t') 2 else 1 }
}

/** A run of consecutive quote lines, in source (original text) offsets. */
private data class QuoteBar(val start: Int, val end: Int)

/**
 * One bar per consecutive group of lines whose first non-space character is
 * `>`, read from the source text: a blank or non-quote line ends the group, and
 * an indented quote still starts one. [start] is the first line's start and
 * [end] is the last line's end, so hidden markers never shift the range.
 */
private fun quoteBarRanges(text: String): List<QuoteBar> {
    if (text.indexOf('>') < 0) return emptyList()
    val bars = ArrayList<QuoteBar>()
    var lineStart = 0
    var groupStart = -1
    var groupEnd = -1
    while (lineStart <= text.length) {
        val newline = text.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) text.length else newline
        if (isQuoteLine(text, lineStart, lineEnd)) {
            if (groupStart < 0) groupStart = lineStart
            groupEnd = lineEnd
        } else if (groupStart >= 0) {
            bars += QuoteBar(groupStart, groupEnd)
            groupStart = -1
        }
        if (newline < 0) break
        lineStart = newline + 1
    }
    if (groupStart >= 0) bars += QuoteBar(groupStart, groupEnd)
    return bars
}

private fun isQuoteLine(
    text: String,
    start: Int,
    end: Int,
): Boolean {
    var i = start
    while (i < end && (text[i] == ' ' || text[i] == '\t')) i++
    return i < end && text[i] == '>'
}


/** Maps a visual line start back to the end of the source line it belongs to. */
internal fun sourceLineEndForVisualStart(
    text: String,
    visualStart: Int,
    mapping: OffsetMapping,
): Int {
    val sourceStart = mapping.transformedToOriginal(visualStart).coerceIn(0, text.length)
    return lineEndOf(text, lineStartOf(text, sourceStart))
}
