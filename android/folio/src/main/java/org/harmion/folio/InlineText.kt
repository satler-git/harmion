package org.harmion.folio

import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import org.harmion.folio.core.canonicalContentId

/** Rendered inline Markdown plus the ranges that need a dashed underline. */
internal data class InlineRendering(
    val text: AnnotatedString,
    val dashedUnderlines: List<IntRange>,
)

private val MISSING_LINK = SpanStyle(color = FolioColors.MissingLinkBody)

/** Render inline Markdown (links, bold, italic, inline code) for one block's text. */
fun inlineText(
    text: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
): AnnotatedString = inlineRendering(text, resolve, onOpen).text

/**
 * Renders one block's inline Markdown. Unresolved title links get the muted
 * missing-link colour and a dashed underline; when [onCreate] is provided they
 * tap to create the title, and when [titleCount] reports more than one page
 * with the title they tap to [onAmbiguous] instead of creating a duplicate.
 */
internal fun inlineRendering(
    text: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: ((String) -> Unit)? = null,
    onAmbiguous: ((String) -> Unit)? = null,
    titleCount: (String) -> Int = { 0 },
): InlineRendering {
    val missing = mutableListOf<IntRange>()
    val base = buildAnnotatedString {
        for (span in FolioDocuments.inlineSpans(text)) {
            val from = span.start.coerceIn(0, text.length)
            val to = span.end.coerceIn(from, text.length)
            val chunk = text.substring(from, to)
            when (span.kind) {
                InlineKind.MARKER, InlineKind.HIDDEN -> Unit
                InlineKind.CODE ->
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp,
                            background = FolioColors.Surface2,
                        ),
                    ) { append(chunk) }
                InlineKind.WEB_LINK -> withLink(LinkAnnotation.Url(requireNotNull(span.target))) {
                    withStyle(SpanStyle(color = FolioColors.Primary, textDecoration = TextDecoration.Underline)) { append(chunk) }
                }
                InlineKind.LINK -> {
                    val start = length
                    if (appendLink(span, chunk, resolve, onOpen, onCreate, onAmbiguous, titleCount)) {
                        if (length > start) missing += start until length
                    }
                }
                InlineKind.TEXT -> {
                    val style =
                        when {
                            span.bold && span.italic ->
                                SpanStyle(
                                    fontWeight = FontWeight.Bold,
                                    fontStyle = FontStyle.Italic,
                                )
                            span.bold -> SpanStyle(fontWeight = FontWeight.Bold)
                            span.italic -> SpanStyle(fontStyle = FontStyle.Italic)
                            else -> null
                        }
                    if (style == null) append(chunk) else withStyle(style) { append(chunk) }
                }
            }
        }
    }
    val (rendered, ranges) = applyStrikethrough(base, missing)
    return InlineRendering(rendered, ranges)
}

/** Draws inline Markdown, adding the dashed underline for unresolved links. */
@Composable
internal fun InlineMarkdownText(
    rendered: InlineRendering,
    color: Color,
    fontSize: TextUnit,
    lineHeight: TextUnit,
    modifier: Modifier = Modifier,
    fontWeight: FontWeight = FontWeight.Normal,
    textAlign: TextAlign? = null,
) {
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    Text(
        text = rendered.text,
        color = color,
        fontSize = fontSize,
        lineHeight = lineHeight,
        fontWeight = fontWeight,
        textAlign = textAlign,
        modifier =
            modifier.drawWithContent {
                drawContent()
                drawDashedUnderlines(layout, rendered.dashedUnderlines, FolioColors.MissingLinkBody)
            },
        onTextLayout = { layout = it },
    )
}

private val STRIKE = Regex("""~~(.+?)~~""")

/** Removes `~~` delimiters and draws a line through the enclosed span. */
private fun applyStrikethrough(
    text: AnnotatedString,
    ranges: List<IntRange>,
): Pair<AnnotatedString, List<IntRange>> {
    val matches = STRIKE.findAll(text.text).toList()
    if (matches.isEmpty()) return text to ranges
    val removed = BooleanArray(text.length)
    for (match in matches) {
        val start = match.range.first
        val end = match.range.last
        if (start + 1 <= end) {
            removed[start] = true
            removed[start + 1] = true
        }
        if (end - 1 >= start) {
            removed[end - 1] = true
            removed[end] = true
        }
    }
    val removedBefore = IntArray(text.length + 1)
    for (index in text.indices) {
        removedBefore[index + 1] = removedBefore[index] + if (removed[index]) 1 else 0
    }
    fun mapOffset(offset: Int): Int =
        offset.coerceIn(0, text.length) - removedBefore[offset.coerceIn(0, text.length)]
    val mapped =
        ranges.mapNotNull { range ->
            val start = mapOffset(range.first)
            val end = mapOffset(range.last + 1)
            if (end > start) start until end else null
        }
    val out = buildAnnotatedString {
        var cursor = 0
        for (match in matches) {
            if (match.range.first > cursor) append(text.subSequence(cursor, match.range.first))
            val content = match.groups[1] ?: continue
            withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                append(text.subSequence(content.range.first, content.range.last + 1))
            }
            cursor = match.range.last + 1
        }
        if (cursor < text.length) append(text.subSequence(cursor, text.length))
    }
    return out to mapped
}

/** Reads a GFM task marker at the start of a list item text. */
internal data class TaskText(val checked: Boolean, val body: String)

internal fun taskText(text: String): TaskText? {
    val match = Regex("""^\[([ xX])\](?:[ \t]+(.*))?$""").find(text) ?: return null
    return TaskText(match.groupValues[1].equals("x", ignoreCase = true), match.groupValues[2])
}

/** Returns true when the link is unresolved and therefore needs a dashed underline. */
private fun AnnotatedString.Builder.appendLink(
    span: InlineSpan,
    chunk: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: ((String) -> Unit)?,
    onAmbiguous: ((String) -> Unit)?,
    titleCount: (String) -> Int,
): Boolean {
    val target = span.target ?: chunk
    val page = resolve(target)
    val label = page?.title?.takeIf { it.isNotEmpty() } ?: span.label ?: chunk
    val id = page?.id ?: canonicalContentId(target)
    if (id != null) {
        withLink(
            LinkAnnotation.Clickable(
                tag = id,
                linkInteractionListener = { onOpen(id) },
            ),
        ) {
            withStyle(
                SpanStyle(
                    color = FolioColors.Primary,
                    textDecoration = TextDecoration.Underline,
                    fontWeight = if (span.bold) FontWeight.Bold else FontWeight.Normal,
                ),
            ) { append(label) }
        }
        return false
    }
    val title = target.substringBefore('|').substringBefore('#').trim()
    val unresolvedId = target.trim().startsWith("id:")
    val click: (() -> Unit)? =
        if (!unresolvedId && title.isNotEmpty()) {
            when {
                titleCount(title) > 1 -> onAmbiguous?.let { callback -> { callback(title) } }
                titleCount(title) == 0 -> onCreate?.let { callback -> { callback(title) } }
                else -> null
            }
        } else {
            null
        }
    if (click != null) {
        withLink(
            LinkAnnotation.Clickable(
                tag = title,
                linkInteractionListener = { click() },
            ),
        ) {
            withStyle(MISSING_LINK) { append(label) }
        }
    } else {
        withStyle(MISSING_LINK) { append(label) }
    }
    return true
}

/** The title shown for a link target: the current page title, never a raw id. */
fun linkLabel(inner: String, resolve: (String) -> Page?): String {
    val target = inner.substringBefore('|').trim()
    return resolve(inner)?.title?.takeIf { it.isNotEmpty() }
        ?: resolve(target)?.title?.takeIf { it.isNotEmpty() }
        ?: inner.substringAfter('|', target).trim()
}
