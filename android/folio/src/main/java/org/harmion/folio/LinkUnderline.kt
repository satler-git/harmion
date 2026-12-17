package org.harmion.folio

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp

/** Source ranges of inline links whose target does not resolve. */
internal fun missingLinkRanges(spans: List<InlineSpan>, missingLinks: Set<String>): List<IntRange> =
    spans
        .filter { it.kind == InlineKind.LINK && it.target in missingLinks }
        .mapNotNull { span -> if (span.end > span.start) span.start until span.end else null }

/**
 * Draws a dashed underline under each of [ranges] in [layout]'s transformed
 * text. Ranges are [start]..[end] inclusive and must already be in the layout
 * text's coordinates.
 */
internal fun DrawScope.drawDashedUnderlines(
    layout: TextLayoutResult?,
    ranges: List<IntRange>,
    color: Color,
) {
    if (layout == null || ranges.isEmpty()) return
    val textLength = layout.layoutInput.text.length
    if (textLength == 0) return
    val stroke = 1.dp.toPx()
    val effect = PathEffect.dashPathEffect(floatArrayOf(3.dp.toPx(), 2.dp.toPx()), 0f)
    val offset = 2.dp.toPx()
    for (range in ranges) {
        val start = range.first.coerceIn(0, textLength)
        val end = (range.last + 1).coerceIn(start, textLength)
        if (start >= end) continue
        val firstLine = layout.getLineForOffset(start)
        val lastLine = layout.getLineForOffset(end - 1)
        for (line in firstLine..lastLine) {
            val lineStart = layout.getLineStart(line)
            val lineEnd = layout.getLineEnd(line, visibleEnd = true)
            val from = maxOf(start, lineStart)
            val to = minOf(end, lineEnd)
            if (to <= from) continue
            val x1 = layout.getHorizontalPosition(from, usePrimaryDirection = true)
            val x2 = layout.getHorizontalPosition(to, usePrimaryDirection = true)
            if (x2 <= x1) continue
            val y = layout.getLineBaseline(line) + offset
            drawLine(
                color = color,
                start = Offset(x1, y),
                end = Offset(x2, y),
                strokeWidth = stroke,
                pathEffect = effect,
            )
        }
    }
}
