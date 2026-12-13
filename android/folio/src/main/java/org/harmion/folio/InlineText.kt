package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.sp
import org.harmion.folio.core.canonicalContentId

/** Render inline Markdown (links, bold, italic, inline code) for one block's text. */
fun inlineText(
    text: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
): AnnotatedString {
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
                InlineKind.LINK -> appendLink(span, chunk, resolve, onOpen)
                InlineKind.TEXT -> {
                    val style =
                        when {
                            span.bold && span.italic ->
                                SpanStyle(
                                    fontWeight = FontWeight.SemiBold,
                                    fontStyle = FontStyle.Italic,
                                )
                            span.bold -> SpanStyle(fontWeight = FontWeight.SemiBold)
                            span.italic -> SpanStyle(fontStyle = FontStyle.Italic)
                            else -> null
                        }
                    if (style == null) append(chunk) else withStyle(style) { append(chunk) }
                }
            }
        }
    }
    return applyStrikethrough(base)
}

private val STRIKE = Regex("""~~(.+?)~~""")

/** Removes `~~` delimiters and draws a line through the enclosed span. */
private fun applyStrikethrough(text: AnnotatedString): AnnotatedString {
    val matches = STRIKE.findAll(text.text).toList()
    if (matches.isEmpty()) return text
    return buildAnnotatedString {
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
}

/** Reads a GFM task marker at the start of a list item text. */
internal data class TaskText(val checked: Boolean, val body: String)

internal fun taskText(text: String): TaskText? {
    val match = Regex("""^\[([ xX])\](?:[ \t]+(.*))?$""").find(text) ?: return null
    return TaskText(match.groupValues[1].equals("x", ignoreCase = true), match.groupValues[2])
}

private fun AnnotatedString.Builder.appendLink(
    span: InlineSpan,
    chunk: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
) {
    val target = span.target ?: chunk
    val page = resolve(target)
    val label = page?.title?.takeIf { it.isNotEmpty() } ?: span.label ?: chunk
    val id = page?.id ?: canonicalContentId(target)
    if (id == null) {
        withStyle(SpanStyle(color = FolioColors.OnSurfaceVariant)) { append(label) }
        return
    }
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
                fontWeight = if (span.bold) FontWeight.SemiBold else FontWeight.Normal,
            ),
        ) { append(label) }
    }
}

/** The title shown for a link target: the current page title, never a raw id. */
fun linkLabel(inner: String, resolve: (String) -> Page?): String {
    val target = inner.substringBefore('|').trim()
    return resolve(inner)?.title?.takeIf { it.isNotEmpty() }
        ?: resolve(target)?.title?.takeIf { it.isNotEmpty() }
        ?: inner.substringAfter('|', target).trim()
}
