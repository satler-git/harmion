package org.harmion.folio

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.sp

/** A rendered block. Code keeps its text; nothing is evaluated. */
sealed interface Block {
    data class Heading(val level: Int, val text: AnnotatedString) : Block
    data class Paragraph(val text: AnnotatedString) : Block
    data class Bullet(val depth: Int, val text: AnnotatedString) : Block
    data class Code(val text: String, val language: String) : Block
    data class Embed(val text: AnnotatedString, val page: Page?) : Block
}

private val BULLET = Regex("""^(\s*)([-*+]|\d+\.)\s+(.*)$""")
private val EMBED_ALONE = Regex("""^!\[\[([^\]]*)]]$""")

/**
 * Renders a body. [resolve] maps an authored link target to a page so labels show
 * the current title; unresolved targets render muted and do not click.
 */
fun renderBody(
    body: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
): List<Block> {
    val blocks = ArrayList<Block>()
    val lines = body.lines()
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        when {
            line.trimStart().startsWith("```") -> {
                val language = line.trimStart().removePrefix("```").trim()
                val code = StringBuilder()
                i++
                while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                    if (code.isNotEmpty()) code.append('\n')
                    code.append(lines[i])
                    i++
                }
                blocks += Block.Code(code.toString(), language)
            }

            line.startsWith("# ") ->
                blocks += Block.Heading(1, inline(line.removePrefix("# "), resolve, onOpen))

            line.startsWith("## ") ->
                blocks += Block.Heading(2, inline(line.removePrefix("## "), resolve, onOpen))

            line.startsWith("### ") ->
                blocks += Block.Heading(3, inline(line.removePrefix("### "), resolve, onOpen))

            BULLET.matches(line) -> {
                val match = BULLET.matchEntire(line)!!
                blocks += Block.Bullet(
                    depth = match.groupValues[1].length / 2,
                    text = inline(match.groupValues[3], resolve, onOpen),
                )
            }

            line.isBlank() -> Unit

            else -> {
                val embed = EMBED_ALONE.matchEntire(line.trim())
                if (embed != null) {
                    val target = embed.groupValues[1].trim()
                    blocks += Block.Embed(
                        text = inline(line.trim(), resolve, onOpen),
                        page = resolve(target),
                    )
                } else {
                    blocks += Block.Paragraph(inline(line, resolve, onOpen))
                }
            }
        }
        i++
    }
    return blocks
}

private fun inline(text: String, resolve: (String) -> Page?, onOpen: (String) -> Unit): AnnotatedString =
    buildAnnotatedString { appendInline(text, false, resolve, onOpen) }

/** Render inline Markdown (links, bold, inline code) for one block's text. */
fun inlineText(
    text: String,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
): AnnotatedString = inline(text, resolve, onOpen)

private fun AnnotatedString.Builder.appendInline(
    text: String,
    bold: Boolean,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
) {
    var i = 0
    var plainFrom = 0

    fun flushPlain(until: Int) {
        if (until > plainFrom) {
            withStyle(SpanStyle(fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal)) {
                append(text.substring(plainFrom, until))
            }
        }
    }

    while (i < text.length) {
        when {
            text[i] == '`' -> {
                val end = text.indexOf('`', i + 1)
                if (end > i) {
                    flushPlain(i)
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp,
                            background = FolioColors.Surface2,
                        ),
                    ) { append(text.substring(i + 1, end)) }
                    i = end + 1
                    plainFrom = i
                } else {
                    i++
                }
            }

            text.startsWith("![[", i) || text.startsWith("[[", i) -> {
                val embed = text.startsWith("![[", i)
                val open = if (embed) i + 3 else i + 2
                val end = text.indexOf("]]", open)
                if (end < 0) {
                    i++
                } else {
                    flushPlain(i)
                    val inner = text.substring(open, end).trim()
                    appendLink(inner, bold, resolve, onOpen)
                    i = end + 2
                    plainFrom = i
                }
            }

            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i + 2) {
                    flushPlain(i)
                    appendInline(text.substring(i + 2, end), true, resolve, onOpen)
                    i = end + 2
                    plainFrom = i
                } else {
                    i++
                }
            }

            else -> i++
        }
    }
    flushPlain(text.length)
}

private fun AnnotatedString.Builder.appendLink(
    inner: String,
    bold: Boolean,
    resolve: (String) -> Page?,
    onOpen: (String) -> Unit,
) {
    val target = inner.substringBefore('|').trim()
    val page = resolve(inner) ?: resolve(target)
    val label = page?.title?.takeIf { it.isNotEmpty() }
        ?: inner.substringAfter('|', target).trim()
    if (page == null) {
        withStyle(SpanStyle(color = FolioColors.OnSurfaceVariant, fontWeight = FontWeight.Normal)) {
            append(label)
        }
        return
    }
    withLink(
        LinkAnnotation.Clickable(
            tag = page.id,
            linkInteractionListener = { onOpen(page.id) },
        ),
    ) {
        withStyle(
            SpanStyle(
                color = FolioColors.Primary,
                textDecoration = TextDecoration.Underline,
                fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal,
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
