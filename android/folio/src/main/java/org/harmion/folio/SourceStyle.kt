package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.sp

/**
 * Styles Markdown while it is being edited. Every character is kept, so the
 * cursor and IME offsets map one to one: nothing here can move the caret.
 */
object SourceStyle : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText =
        TransformedText(style(text.text), OffsetMapping.Identity)

    private fun style(source: String): AnnotatedString = buildAnnotatedString {
        append(source)
        for (match in MARKUP.findAll(source)) {
            when {
                match.groups[1] != null -> addStyle(
                    SpanStyle(fontWeight = FontWeight.SemiBold),
                    match.range.first,
                    match.range.last + 1,
                )
                match.groups[2] != null -> addStyle(
                    SpanStyle(fontFamily = FontFamily.Monospace, fontSize = 13.sp, background = FolioColors.Surface2),
                    match.range.first,
                    match.range.last + 1,
                )
                else -> addStyle(
                    SpanStyle(color = FolioColors.Primary),
                    match.range.first,
                    match.range.last + 1,
                )
            }
        }
    }
}

private val MARKUP = Regex("""(\*\*[^*\n]+\*\*)|(`[^`\n]+`)|(!?\[\[[^\]\n]+]])""")
