package org.harmion.folio

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import dev.snipme.highlights.Highlights
import dev.snipme.highlights.model.ColorHighlight
import dev.snipme.highlights.model.SyntaxLanguage
import dev.snipme.highlights.model.SyntaxTheme

/**
 * Highlights fenced code with the Apache-2.0 `dev.snipme:highlights` engine.
 * It is a small Kotlin lexer with grammars for the languages below, so Folio
 * does not carry its own keyword tables. The source text is never changed.
 *
 * A fence line (` ``` ` / `~~~`) is blanked before analysis, with the same
 * length, so the editable field's offsets stay identical while the fence
 * itself is not coloured as code.
 */
fun highlightCode(text: String, language: String): AnnotatedString {
    if (isLedgerLanguage(language)) return highlightLedger(text)
    val syntax = syntaxLanguage(language) ?: return AnnotatedString(text)
    val highlights =
        Highlights
            .fromBuilder(
                Highlights
                    .Builder()
                    .code(maskFenceLines(text))
                    .language(syntax)
                    .theme(FOLIO_THEME),
            ).getHighlights()
    val builder = AnnotatedString.Builder(text)
    for (highlight in highlights) {
        if (highlight !is ColorHighlight) continue
        val start = highlight.location.start.coerceIn(0, text.length)
        val end = highlight.location.end.coerceIn(start, text.length)
        if (start < end) {
            builder.addStyle(SpanStyle(color = Color(highlight.rgb)), start, end)
        }
    }
    return builder.toAnnotatedString()
}

private fun style(
    builder: AnnotatedString.Builder,
    start: Int,
    end: Int,
    color: Color,
) {
    if (end > start) builder.addStyle(SpanStyle(color = color), start, end)
}

private fun maskFenceLines(text: String): String {
    if (text.indexOf("```") < 0 && text.indexOf("~~~") < 0) return text
    val chars = text.toCharArray()
    var lineStart = 0
    while (lineStart <= text.length) {
        val newline = text.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) text.length else newline
        val line = text.substring(lineStart, lineEnd)
        val trimmed = line.trimStart()
        if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
            val from = lineStart + (line.length - trimmed.length)
            for (i in from until lineEnd) chars[i] = ' '
        }
        if (lineEnd >= text.length) break
        lineStart = lineEnd + 1
    }
    return String(chars)
}

private fun syntaxLanguage(language: String): SyntaxLanguage? =
    when (language.trim().lowercase().removePrefix("language-").removePrefix(".")) {
        "rust", "rs" -> SyntaxLanguage.RUST
        "kotlin", "kt", "kts" -> SyntaxLanguage.KOTLIN
        "java" -> SyntaxLanguage.JAVA
        "python", "py" -> SyntaxLanguage.PYTHON
        "javascript", "js", "jsx", "mjs", "cjs" -> SyntaxLanguage.JAVASCRIPT
        "typescript", "ts", "tsx" -> SyntaxLanguage.TYPESCRIPT
        "c", "h" -> SyntaxLanguage.C
        "cpp", "c++", "cc", "cxx", "hpp", "hxx" -> SyntaxLanguage.CPP
        "csharp", "cs", "c#" -> SyntaxLanguage.CSHARP
        "go", "golang" -> SyntaxLanguage.GO
        "swift" -> SyntaxLanguage.SWIFT
        "ruby", "rb" -> SyntaxLanguage.RUBY
        "php" -> SyntaxLanguage.PHP
        "bash", "sh", "shell", "zsh", "fish" -> SyntaxLanguage.SHELL
        "dart" -> SyntaxLanguage.DART
        "perl", "pl" -> SyntaxLanguage.PERL
        "coffeescript", "coffee" -> SyntaxLanguage.COFFEESCRIPT
        // JSON has the same string/literal/number token classes as JavaScript.
        "json" -> SyntaxLanguage.JAVASCRIPT
        else -> null
    }

private val FOLIO_THEME =
    SyntaxTheme(
        key = "folio",
        code = FolioColors.CodeText.toArgb(),
        keyword = FolioColors.CodeKeyword.toArgb(),
        string = FolioColors.CodeString.toArgb(),
        literal = FolioColors.CodeNumber.toArgb(),
        comment = FolioColors.CodeComment.toArgb(),
        metadata = FolioColors.CodeType.toArgb(),
        multilineComment = FolioColors.CodeComment.toArgb(),
        punctuation = FolioColors.CodeText.toArgb(),
        mark = FolioColors.CodeText.toArgb(),
    )

/** Highlights a code field without changing its text or cursor offsets. */
class CodeStyle(
    private val language: String,
    private val hideFences: Boolean = false,
) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val highlighted = highlightCode(text.text, language)
        if (!hideFences) return TransformedText(highlighted, OffsetMapping.Identity)
        val builder = AnnotatedString.Builder(highlighted)
        val openingEnd = text.indexOf('\n').let { if (it < 0) text.length else it }
        val closingStart = text.lastIndexOf('\n', text.trimEnd('\n', '\r').lastIndex) + 1
        val fence = SpanStyle(color = Color.Transparent)
        if (isFenceLine(text.substring(0, openingEnd))) builder.addStyle(fence, 0, openingEnd)
        if (closingStart > openingEnd && isFenceLine(text.substring(closingStart).trimEnd('\n', '\r'))) {
            builder.addStyle(fence, closingStart, text.length)
        }
        return TransformedText(builder.toAnnotatedString(), OffsetMapping.Identity)
    }
}

private fun isLedgerLanguage(language: String): Boolean =
    language.trim().lowercase() in setOf("ledger", "hledger", "journal", "beancount")

private val LEDGER_DATE = Regex("""^(\s*)(\d{4}[-/.]\d{1,2}[-/.]\d{1,2})\b""")
private val LEDGER_STATUS = Regex("""^(\s*)([!*])""")
private val LEDGER_DIRECTIVE =
    Regex(
        """^(\s*)(account|alias|commodity|include|payee|tag|P|D|Y|N|C|A|apply|end|comment|test|assert|check|def|value|bucket)\b""",
    )
private val LEDGER_POSTING = Regex("""^(\s+)(\S.*?)(\s{2,})(.*)$""")
private val LEDGER_NUMBER = Regex("""[-+]?(?:\d[\d,]*)(?:\.\d+)?""")
private val LEDGER_COMMENT = Regex(""";.*$""")

/**
 * Ledger/hledger has no grammar in the Highlight library, but it is a required
 * language for Folio. This is a deliberately small line grammar: dates, status
 * flags, directives, posting accounts, amounts and `;` comments.
 */
private fun highlightLedger(text: String): AnnotatedString {
    val source = maskFenceLines(text)
    val builder = AnnotatedString.Builder(text)
    var lineStart = 0
    while (lineStart <= source.length) {
        val newline = source.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) source.length else newline
        val line = source.substring(lineStart, lineEnd)
        if (line.isNotBlank()) {
            val comment = LEDGER_COMMENT.find(line)
            val contentEnd = comment?.range?.first ?: line.length
            val content = line.substring(0, contentEnd)
            val date = LEDGER_DATE.find(content)
            val directive = LEDGER_DIRECTIVE.find(content)
            val posting = LEDGER_POSTING.find(content)
            when {
                date != null -> {
                    val range = date.groups[2]!!.range
                    style(builder, lineStart + range.first, lineStart + range.last + 1, FolioColors.CodeNumber)
                    val afterDate = content.substring(range.last + 1)
                    LEDGER_STATUS.find(afterDate)?.groups?.get(2)?.range?.let { status ->
                        val at = lineStart + range.last + 1 + status.first
                        style(builder, at, at + 1, FolioColors.CodeKeyword)
                    }
                }
                directive != null -> {
                    val range = directive.groups[2]!!.range
                    style(builder, lineStart + range.first, lineStart + range.last + 1, FolioColors.CodeKeyword)
                }
                posting != null -> {
                    val account = posting.groups[2]!!.range
                    style(builder, lineStart + account.first, lineStart + account.last + 1, FolioColors.CodeType)
                    val amountStart = posting.groups[4]!!.range.first
                    val amount = content.substring(amountStart)
                    val color =
                        if (amount.trimStart().startsWith("-")) {
                            FolioColors.CodeNumber
                        } else {
                            FolioColors.CodeString
                        }
                    for (number in LEDGER_NUMBER.findAll(amount)) {
                        val start = lineStart + amountStart + number.range.first
                        style(builder, start, start + number.value.length, color)
                    }
                }
            }
            if (comment != null) {
                val start = lineStart + comment.range.first
                style(builder, start, lineEnd, FolioColors.CodeComment)
            }
        }
        if (lineEnd >= source.length) break
        lineStart = lineEnd + 1
    }
    return builder.toAnnotatedString()
}
