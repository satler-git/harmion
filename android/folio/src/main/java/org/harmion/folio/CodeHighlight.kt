package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation

/**
 * A small language-aware highlighter: keywords, string literals, comments and
 * numbers. It never changes the text or its offsets, so it is safe as a
 * [VisualTransformation] over an editable field.
 */
fun highlightCode(text: String, language: String): AnnotatedString {
    val keywords = keywordsFor(language)
    val hashComments =
        language.lowercase() in
            setOf("python", "py", "bash", "sh", "shell", "zsh", "yaml", "toml", "ruby", "perl")
    val builder = AnnotatedString.Builder(text)
    var lineStart = 0
    while (lineStart <= text.length) {
        val newline = text.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) text.length else newline
        val line = text.substring(lineStart, lineEnd)
        val trimmed = line.trimStart()
        if (!trimmed.startsWith("```") && !trimmed.startsWith("~~~")) {
            styleLine(builder, line, lineStart, keywords, hashComments)
        }
        if (newline < 0) break
        lineStart = newline + 1
    }
    return builder.toAnnotatedString()
}

private fun styleLine(
    builder: AnnotatedString.Builder,
    line: String,
    base: Int,
    keywords: Set<String>,
    hashComments: Boolean,
) {
    var i = 0
    while (i < line.length) {
        val ch = line[i]
        when {
            ch == '"' || ch == '\'' -> {
                val end = stringEnd(line, i)
                builder.addStyle(SpanStyle(color = FolioColors.CodeString), base + i, base + end)
                i = end
            }
            ch == '/' && i + 1 < line.length && line[i + 1] == '/' -> {
                builder.addStyle(SpanStyle(color = FolioColors.CodeComment), base + i, base + line.length)
                i = line.length
            }
            ch == '#' && hashComments -> {
                builder.addStyle(SpanStyle(color = FolioColors.CodeComment), base + i, base + line.length)
                i = line.length
            }
            ch.isDigit() -> {
                var end = i + 1
                while (end < line.length && (line[end].isDigit() || line[end] == '.')) {
                    end++
                }
                builder.addStyle(SpanStyle(color = FolioColors.CodeNumber), base + i, base + end)
                i = end
            }
            ch.isLetter() || ch == '_' -> {
                var end = i + 1
                while (end < line.length && (line[end].isLetterOrDigit() || line[end] == '_')) {
                    end++
                }
                if (line.substring(i, end) in keywords) {
                    builder.addStyle(SpanStyle(color = FolioColors.CodeKeyword), base + i, base + end)
                }
                i = end
            }
            else -> i++
        }
    }
}

private fun stringEnd(line: String, start: Int): Int {
    val quote = line[start]
    var i = start + 1
    while (i < line.length) {
        if (line[i] == '\\' && i + 1 < line.length) {
            i += 2
            continue
        }
        if (line[i] == quote) return i + 1
        i++
    }
    return line.length
}

private fun keywordsFor(language: String): Set<String> =
    when (language.lowercase()) {
        "rust" ->
            setOf(
                "fn", "let", "mut", "pub", "use", "mod", "struct", "enum", "impl", "trait",
                "match", "if", "else", "loop", "while", "for", "in", "as", "const", "static",
                "return", "true", "false", "self", "Self", "where", "type", "unsafe", "async",
                "await", "move", "ref", "crate", "super",
            )
        "kotlin", "kt" ->
            setOf(
                "fun", "val", "var", "class", "object", "interface", "data", "sealed", "enum",
                "when", "if", "else", "for", "while", "in", "is", "as", "return", "null", "true",
                "false", "private", "public", "internal", "protected", "override", "open",
                "companion", "init", "constructor", "this", "super", "by", "lateinit", "suspend",
            )
        "python", "py" ->
            setOf(
                "def", "class", "import", "from", "as", "if", "elif", "else", "for", "while",
                "in", "return", "lambda", "yield", "try", "except", "finally", "with", "None",
                "True", "False", "not", "and", "or", "pass", "break", "continue", "global",
                "nonlocal", "assert", "del", "raise", "async", "await",
            )
        "javascript", "js", "typescript", "ts", "tsx", "jsx" ->
            setOf(
                "function", "const", "let", "var", "if", "else", "for", "while", "do", "return",
                "class", "new", "this", "import", "export", "from", "default", "null", "true",
                "false", "async", "await", "try", "catch", "finally", "throw", "typeof",
                "instanceof", "extends", "implements", "interface", "type", "enum",
            )
        "bash", "sh", "shell", "zsh" ->
            setOf(
                "if", "then", "else", "elif", "fi", "for", "do", "done", "while", "until",
                "case", "esac", "function", "in", "echo", "export", "local", "readonly",
                "return", "exit", "set", "unset", "shift", "source",
            )
        "json" -> setOf("true", "false", "null")
        else -> emptySet()
    }

/** Highlights a code field without changing its text or cursor offsets. */
class CodeStyle(private val language: String) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText =
        TransformedText(highlightCode(text.text, language), OffsetMapping.Identity)
}
