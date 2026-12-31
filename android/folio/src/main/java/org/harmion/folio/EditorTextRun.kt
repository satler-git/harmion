package org.harmion.folio

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.outlined.CheckBoxOutlineBlank
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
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

/**
 * The layout text only when it matches [transformed]. A text field delivers its
 * layout asynchronously, so a recomposition can still hold the previous result.
 */
internal fun currentLayoutTextFor(
    layoutText: String?,
    transformed: TransformedText,
): String? = layoutText?.takeIf { it == transformed.text.text }

/** Returns [layout] only when its measured text still matches [transformed]. */
internal fun currentLayoutFor(
    layout: TextLayoutResult?,
    transformed: TransformedText,
): TextLayoutResult? =
    layout?.takeIf { currentLayoutTextFor(it.layoutInput.text.text, transformed) != null }

/**
 * Maps a source offset into the layout's transformed coordinates. The result
 * is clamped to the layout's own text length, not the current transformed text
 * length, so a stale layout can never receive an out-of-range offset.
 */
internal fun layoutOffsetFor(
    mapping: OffsetMapping,
    sourceOffset: Int,
    layoutTextLength: Int,
): Int {
    val length = layoutTextLength.coerceAtLeast(0)
    return mapping.originalToTransformed(sourceOffset.coerceAtLeast(0)).coerceIn(0, length)
}

/** Maps a layout offset back to a source offset clamped to the source text. */
internal fun sourceOffsetFor(
    mapping: OffsetMapping,
    transformedOffset: Int,
    sourceTextLength: Int,
): Int {
    val length = sourceTextLength.coerceAtLeast(0)
    return mapping.transformedToOriginal(transformedOffset.coerceAtLeast(0)).coerceIn(0, length)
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
    onOpenLink: (SourceLink) -> Unit,
    onKeyEvent: (KeyEvent) -> Boolean,
    cursorRequester: BringIntoViewRequester? = null,
    cursorInset: Dp = 0.dp,
    scrollKey: Int = 0,
    gutter: Dp = 18.dp,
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
    val missingRanges = remember(inlineSpans, missingLinks) { missingLinkRanges(inlineSpans, missingLinks) }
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
    val listItems = remember(value.text, foldedStarts) {
        val hidden = if (foldedStarts.isEmpty()) emptySet() else hiddenLineIndices(value.text, foldedStarts)
        var start = 0
        buildList {
            value.text.splitToSequence('\n').forEachIndexed { index, line ->
                val match = LIST_LINE.find(line)
                if (match != null && index !in hidden) {
                    add(IndentGuideItem(start, start + line.length, match.groupValues[1], index))
                }
                start += line.length + 1
            }
        }
    }
    val guideLines = remember(listItems) {
        guideLines(listItems.map { it.depth to it.line })
    }
    val dashedGuides = remember(listItems) {
        dashedGuides(listItems.map { it.depth to it.line })
    }
    val itemsByLine = remember(listItems) { listItems.associateBy { it.line } }
    val controls =
        remember(value.text, value.selection, focused, foldedStarts) {
            visibleListControls(
                value.text,
                if (focused) activeLines(value) else emptySet(),
                foldedStarts,
            )
        }
    val density = LocalDensity.current
    val gutterPx = with(density) { gutter.roundToPx() }
    val insetPx = with(density) { cursorInset.toPx() }
    var cursorBoxSize by remember { mutableStateOf(IntSize.Zero) }
    val latestValue by rememberUpdatedState(value)
    val latestLayout by rememberUpdatedState(layout)
    val latestTransformed by rememberUpdatedState(transformed)
    val latestScrollKey by rememberUpdatedState(scrollKey)
    LaunchedEffect(focused, cursorRequester != null) {
        val requester = cursorRequester ?: return@LaunchedEffect
        if (!focused) return@LaunchedEffect
        snapshotFlow {
            CursorScroll(
                latestValue.selection.min,
                currentLayoutFor(latestLayout, latestTransformed),
                latestScrollKey,
                cursorBoxSize,
            )
        }.collect { request ->
            if (request.layout == null || request.size == IntSize.Zero) return@collect
            withFrameNanos { }
            runCatching {
                requester.bringIntoView(
                    Rect(0f, 0f, request.size.width.toFloat(), request.size.height.toFloat() + insetPx),
                )
            }
        }
    }
    Box(Modifier.fillMaxWidth()) {
      Box(Modifier.fillMaxWidth().padding(horizontal = gutter)) {
        BasicTextField(
        value = value,
        onValueChange = onValueChange,
        readOnly = readOnly,
        modifier =
            modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 24.dp)
                .reportVisibleLine(currentLayoutFor(layout, transformed), onVisibleLine)
                .drawBehind {
                    val textLayout = currentLayoutFor(layout, transformed) ?: return@drawBehind
                    val layoutLength = textLayout.layoutInput.text.length
                    val mapping = transformed.offsetMapping
                    for ((index, item) in listItems.withIndex()) {
                        if (item.line !in guideLines) continue
                        val firstLine =
                            textLayout.getLineForOffset(layoutOffsetFor(mapping, item.start, layoutLength))
                        val lastLine =
                            textLayout.getLineForOffset(layoutOffsetFor(mapping, item.end, layoutLength))
                        // The innermost indent marks this item's own level.
                        val offset =
                            layoutOffsetFor(mapping, guideAnchor(item.start, item.indent), layoutLength)
                        val x = textLayout.getHorizontalPosition(offset, usePrimaryDirection = true)
                        // Keep the guide unbroken through the gap before the next
                        // item at the same depth; a shallower or deeper line ends it.
                        val next = listItems.getOrNull(index + 1)
                        val nextLine =
                            if (next != null && next.line == item.line + 1 && next.depth == item.depth) {
                                textLayout.getLineForOffset(
                                    layoutOffsetFor(mapping, next.start, layoutLength),
                                )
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
                    if (dashedGuides.isNotEmpty()) {
                        val dash =
                            PathEffect.dashPathEffect(
                                floatArrayOf(GUIDE_DASH_ON.toPx(), GUIDE_DASH_OFF.toPx()),
                                0f,
                            )
                        for (guide in dashedGuides) {
                            val parent = itemsByLine[guide.parentLine] ?: continue
                            val first = itemsByLine[guide.fromLine] ?: continue
                            val last = itemsByLine[guide.toLine] ?: continue
                            val parentVisual =
                                layoutOffsetFor(
                                    mapping,
                                    guideAnchor(parent.start, parent.indent),
                                    layoutLength,
                                )
                            val x = textLayout.getHorizontalPosition(parentVisual, usePrimaryDirection = true)
                            val firstVisual =
                                layoutOffsetFor(mapping, first.start, layoutLength)
                            val lastVisual =
                                layoutOffsetFor(mapping, last.end, layoutLength)
                            val top =
                                textLayout.getLineTop(textLayout.getLineForOffset(firstVisual))
                            val bottom =
                                textLayout.getLineBottom(textLayout.getLineForOffset(lastVisual))
                            if (bottom > top) {
                                drawLine(
                                    color = FolioColors.Outline,
                                    start = Offset(x, top),
                                    end = Offset(x, bottom),
                                    strokeWidth = 2.dp.toPx(),
                                    pathEffect = dash,
                                )
                            }
                        }
                    }
                    val barWidth = QUOTE_BAR_WIDTH.toPx()
                    val corner = QUOTE_BAR_RADIUS.toPx()
                    for (bar in quoteBars) {
                        val firstOffset =
                            layoutOffsetFor(mapping, bar.start, layoutLength)
                        val lastOffsetInBar =
                            layoutOffsetFor(
                                mapping,
                                (bar.end - 1).coerceAtLeast(bar.start),
                                layoutLength,
                            )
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
                    val renderedMissing =
                        missingRanges.mapNotNull { range ->
                            val start =
                                layoutOffsetFor(
                                    mapping,
                                    range.first.coerceIn(0, value.text.length),
                                    layoutLength,
                                )
                            val end =
                                layoutOffsetFor(
                                    mapping,
                                    (range.last + 1).coerceIn(0, value.text.length),
                                    layoutLength,
                                ).coerceAtLeast(start)
                            if (end > start) start until end else null
                        }
                    drawDashedUnderlines(textLayout, renderedMissing, FolioColors.MissingLinkBody)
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
                        val currentValue = latestValue
                        val currentTransformed = latestTransformed
                        val layoutResult =
                            currentLayoutFor(latestLayout, currentTransformed) ?: return@awaitEachGesture
                        val mapping = currentTransformed.offsetMapping
                        val transformedOffset = layoutResult.getOffsetForPosition(up.position)
                        val sourceOffset =
                            sourceOffsetFor(mapping, transformedOffset, currentValue.text.length)
                        // A tap past the line's right edge must be resolved
                        // before marker/link checks: getOffsetForPosition then
                        // points at the next line's first character.
                        val tappedLayoutLine = layoutResult.getLineForVerticalPosition(up.position.y)
                        if (up.position.x > layoutResult.getLineRight(tappedLayoutLine)) {
                            val visualStart = layoutResult.getLineStart(tappedLayoutLine)
                            val sourceEnd =
                                sourceLineEndForVisualStart(
                                    currentValue.text,
                                    visualStart,
                                    mapping,
                                )
                            onValueChange(
                                currentValue.copy(
                                    selection = TextRange(sourceEnd),
                                    composition = null,
                                ),
                            )
                            return@awaitEachGesture
                        }
                        val url = inlineSpans.firstOrNull {
                            it.kind == InlineKind.WEB_LINK && sourceOffset in it.start until it.end
                        }?.target
                        if (url != null) {
                            try { uriHandler.openUri(url) } catch (_: IllegalArgumentException) { /* No browser installed. */ }
                            return@awaitEachGesture
                        }
                        val link = linkAt(currentValue.text, sourceOffset)
                        if (link != null) {
                            onOpenLink(link)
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
        val textLayout = currentLayoutFor(layout, transformed)
        if (textLayout != null && focused && cursorRequester != null) {
            val mapping = transformed.offsetMapping
            val layoutLength = textLayout.layoutInput.text.length
            val cursor =
                layoutOffsetFor(
                    mapping,
                    value.selection.min.coerceIn(0, value.text.length),
                    layoutLength,
                )
            val line = textLayout.getLineForOffset(cursor)
            val top = textLayout.getLineTop(line)
            val bottom = textLayout.getLineBottom(line)
            if (bottom > top) {
                Box(
                    Modifier
                        .offset { IntOffset(0, top.roundToInt()) }
                        .fillMaxWidth()
                        .height(with(density) { (bottom - top).toDp() })
                        .onSizeChanged { cursorBoxSize = it }
                        .bringIntoViewRequester(cursorRequester),
                )
            }
        }
      }
      val textLayout = currentLayoutFor(layout, transformed)
      if (textLayout != null) {
        val mapping = transformed.offsetMapping
        val layoutLength = textLayout.layoutInput.text.length
        val foldLabel = stringResource(R.string.action_fold)
        val unfoldLabel = stringResource(R.string.action_unfold)
        val checkLabel = stringResource(R.string.action_toggle_check)
        val foldWidth = 18.dp
        val foldWidthPx = with(density) { foldWidth.toPx() }
        for (control in controls) {
            if (control.hasChildren) {
                val visual = layoutOffsetFor(mapping, control.markerStart, layoutLength)
                val markerLeft = textLayout.getHorizontalPosition(visual, usePrimaryDirection = true)
                val line = textLayout.getLineForOffset(visual)
                val top = textLayout.getLineTop(line)
                val bottom = textLayout.getLineBottom(line)
                if (bottom > top) {
                    val label = if (control.folded) unfoldLabel else foldLabel
                    Box(
                        Modifier
                            .offset {
                                IntOffset(
                                    (gutterPx + markerLeft - foldWidthPx).roundToInt(),
                                    top.roundToInt(),
                                )
                            }
                            .size(
                                foldWidth,
                                with(density) { (bottom - top).toDp() },
                            )
                            .clickable(enabled = !readOnly, role = Role.Button) {
                                onToggleFold(control.lineStart)
                            }
                            .semantics { contentDescription = label },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector =
                                if (control.folded) {
                                    Icons.Outlined.ChevronRight
                                } else {
                                    Icons.Outlined.ExpandMore
                                },
                            contentDescription = null,
                            tint = FolioColors.OnSurfaceVariant,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
            val checked = control.checked
            if (checked != null) {
                val visual = layoutOffsetFor(mapping, control.markerStart, layoutLength)
                controlSlotRect(textLayout, visual, includeTrailingSpace = true)?.let { rect ->
                    Box(
                        Modifier
                            .offset {
                                IntOffset(
                                    (gutterPx + rect.left).roundToInt(),
                                    rect.top.roundToInt(),
                                )
                            }
                            .size(
                                with(density) { rect.width.toDp() },
                                with(density) { rect.height.toDp() },
                            )
                            .toggleable(
                                value = checked,
                                enabled = !readOnly,
                                role = Role.Checkbox,
                            ) {
                                toggleTaskText(value.text, control.markerStart)?.let { toggled ->
                                    onValueChange(value.copy(text = toggled, composition = null))
                                }
                            }
                            .semantics { contentDescription = checkLabel },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector =
                                if (checked) {
                                    Icons.Filled.CheckBox
                                } else {
                                    Icons.Outlined.CheckBoxOutlineBlank
                                },
                            contentDescription = null,
                            tint = if (checked) FolioColors.Primary else FolioColors.Outline,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
      }
    }
}

private data class CursorScroll(
    val selection: Int,
    val layout: TextLayoutResult?,
    val scrollKey: Int,
    val size: IntSize,
)

private data class ControlRect(
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
)

/** The drawn icon's slot, in text-layout pixels. Each control reserves one EM SPACE. */
private fun controlSlotRect(
    layout: TextLayoutResult,
    visual: Int,
    includeTrailingSpace: Boolean,
): ControlRect? {
    val text = layout.layoutInput.text.text
    if (visual !in 0 until text.length || text[visual] != '\u2003') return null
    val end = (visual + if (includeTrailingSpace) 2 else 1).coerceAtMost(text.length)
    val line = layout.getLineForOffset(visual)
    val left = layout.getHorizontalPosition(visual, usePrimaryDirection = true)
    val right = layout.getHorizontalPosition(end, usePrimaryDirection = true)
    val top = layout.getLineTop(line)
    val bottom = layout.getLineBottom(line)
    if (right <= left || bottom <= top) return null
    return ControlRect(left, top, right - left, bottom - top)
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

/**
 * A dashed guide connects a parent item to its next sibling at the same depth
 * across the child block. The lines between them carry the parent's guide.
 */
internal data class DashedGuide(
    val depth: Int,
    val parentLine: Int,
    val fromLine: Int,
    val toLine: Int,
)

internal fun dashedGuides(items: List<Pair<Int, Int>>): List<DashedGuide> {
    val out = ArrayList<DashedGuide>()
    for (index in items.indices) {
        val (depth, line) = items[index]
        var next = index + 1
        while (next < items.size && items[next].first > depth) next++
        if (next == index + 1) continue
        if (next < items.size && items[next].first == depth) {
            out += DashedGuide(depth, line, items[index + 1].second, items[next - 1].second)
        }
    }
    return out
}

/**
 * The source offset a guide anchors to: the item's own innermost indent
 * character, or the line start for a top-level item. A solid guide and a dashed
 * guide at the same depth both use it, so they meet without a step.
 */
internal fun guideAnchor(start: Int, indent: String): Int =
    if (indent.isEmpty()) start else start + indent.lastIndex

/**
 * The x of an item's guide at [depth], in body font sizes. Both surfaces read
 * their guide x from here, so a solid guide and a dashed guide at the same depth
 * land on one line. Depth 0 has no indent unit, so its guide sits at the text
 * origin.
 */
internal fun guideOffsetEm(depth: Int): Float =
    if (depth <= 0) 0f else depth / 3f + (depth - 1) * 0.28f

/**
 * The dashed guide's pattern. A short dash with a gap twice its length keeps the
 * parent connection readable without competing with the solid guides.
 */
internal val GUIDE_DASH_ON = 3.dp
internal val GUIDE_DASH_OFF = 6.dp

/** Matches the reading view's quote bar: 3dp wide with 2dp rounded ends. */
private val QUOTE_BAR_WIDTH = 3.dp
private val QUOTE_BAR_RADIUS = 2.dp
private val LIST_LINE = Regex("""^([ \t]*)(?:[-*+]|\d{1,9}[.)])[ \t]+""")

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
