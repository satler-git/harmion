package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

internal fun lineStartOf(text: String, offset: Int): Int {
    val at = offset.coerceIn(0, text.length)
    val newline = text.lastIndexOf('\n', at - 1)
    return if (newline < 0) 0 else newline + 1
}

internal fun lineEndOf(text: String, offset: Int): Int {
    val at = offset.coerceIn(0, text.length)
    val newline = text.indexOf('\n', at)
    return if (newline < 0) text.length else newline
}

private fun leadingWhitespace(text: String, lineStart: Int): String {
    var i = lineStart
    while (i < text.length && (text[i] == ' ' || text[i] == '\t')) i++
    return text.substring(lineStart, i)
}

private val LIST_PREFIX = Regex("""^([ \t]*)((?:[-*+])|(?:\d{1,9}[.)]))[ \t]+""")

private data class LineEdit(val at: Int, val remove: Int, val insert: String)

/**
 * Turns the selected lines into a bullet list, or removes the list marker when
 * every selected non-blank line already has one. Markers on selected lines are
 * replaced by `- ` so a mixed selection becomes one list. The selection and
 * cursor follow the text they were on.
 */
internal fun toggleBulletLines(value: TextFieldValue): TextFieldValue {
    val text = value.text
    val start = value.selection.min.coerceIn(0, text.length)
    val end = value.selection.max.coerceIn(0, text.length)
    val firstLine = lineStartOf(text, start)
    val lastOffset =
        if (end > start && text.getOrNull(end - 1) == '\n') end - 1 else end
    val lastLine = lineStartOf(text, lastOffset)
    val lines = mutableListOf<Pair<Int, Int>>()
    var lineStart = firstLine
    while (lineStart <= lastLine) {
        val lineEnd = lineEndOf(text, lineStart)
        lines += lineStart to lineEnd
        if (lineEnd >= lastLine) break
        lineStart = lineEnd + 1
    }
    val nonBlank = lines.filter { text.substring(it.first, it.second).isNotBlank() }
    if (nonBlank.isEmpty()) return value
    val allBulleted = nonBlank.all { LIST_PREFIX.containsMatchIn(text.substring(it.first, it.second)) }
    val edits = ArrayList<LineEdit>()
    for ((lineStartPos, lineEndPos) in lines) {
        val line = text.substring(lineStartPos, lineEndPos)
        val match = LIST_PREFIX.find(line) ?: continue
        val indentLength = match.groups[1]?.value?.length ?: 0
        val markerLength = match.range.last - match.range.first + 1 - indentLength
        if (allBulleted) {
            edits += LineEdit(lineStartPos + indentLength, markerLength, "")
        } else if (match.groups[2]?.value != "-") {
            edits += LineEdit(lineStartPos + indentLength, markerLength, "- ")
        }
    }
    if (!allBulleted) {
        for ((lineStartPos, lineEndPos) in lines) {
            val line = text.substring(lineStartPos, lineEndPos)
            if (line.isBlank() || LIST_PREFIX.containsMatchIn(line)) continue
            val indent = line.indexOfFirst { it != ' ' && it != '\t' }.let { if (it < 0) line.length else it }
            edits += LineEdit(lineStartPos + indent, 0, "- ")
        }
    }
    if (edits.isEmpty()) return value
    edits.sortBy { it.at }

    fun map(offset: Int): Int {
        var shift = 0
        for (edit in edits) {
            if (offset < edit.at) break
            if (offset < edit.at + edit.remove) return edit.at + shift + edit.insert.length
            shift += edit.insert.length - edit.remove
        }
        return offset + shift
    }

    val out = StringBuilder()
    var cursor = 0
    for (edit in edits) {
        out.append(text, cursor, edit.at)
        out.append(edit.insert)
        cursor = edit.at + edit.remove
    }
    out.append(text, cursor, text.length)
    return TextFieldValue(out.toString(), TextRange(map(start), map(end)))
}

private val QUOTE_PREFIX = Regex("""^([ \t]*)>[ \t]?""")

/**
 * Adds `> ` to the selected lines, or removes it when every selected non-blank
 * line is already quoted. Indentation is kept and a mixed selection is
 * normalized to one quote marker per line.
 */
internal fun toggleQuoteLines(value: TextFieldValue): TextFieldValue {
    val text = value.text
    val start = value.selection.min.coerceIn(0, text.length)
    val end = value.selection.max.coerceIn(0, text.length)
    val firstLine = lineStartOf(text, start)
    val lastOffset =
        if (end > start && text.getOrNull(end - 1) == '\n') end - 1 else end
    val lastLine = lineStartOf(text, lastOffset)
    val lines = mutableListOf<Pair<Int, Int>>()
    var lineStart = firstLine
    while (lineStart <= lastLine) {
        val lineEnd = lineEndOf(text, lineStart)
        lines += lineStart to lineEnd
        if (lineEnd >= lastLine) break
        lineStart = lineEnd + 1
    }
    val nonBlank = lines.filter { text.substring(it.first, it.second).isNotBlank() }
    if (nonBlank.isEmpty()) return value
    val allQuoted =
        nonBlank.all {
            QUOTE_PREFIX.containsMatchIn(text.substring(it.first, it.second))
        }
    val edits = ArrayList<LineEdit>()
    for ((lineStartPos, lineEndPos) in lines) {
        val line = text.substring(lineStartPos, lineEndPos)
        if (line.isBlank()) continue
        val match = QUOTE_PREFIX.find(line)
        val indentLength =
            match?.groups?.get(1)?.value?.length
                ?: line.indexOfFirst { it != ' ' && it != '\t' }.let {
                    if (it < 0) line.length else it
                }
        if (allQuoted) {
            if (match != null) {
                edits += LineEdit(
                    at = lineStartPos + indentLength,
                    remove = match.range.last + 1 - indentLength,
                    insert = "",
                )
            }
        } else if (match != null) {
            edits += LineEdit(
                at = lineStartPos + indentLength,
                remove = match.range.last + 1 - indentLength,
                insert = "> ",
            )
        } else {
            edits += LineEdit(lineStartPos + indentLength, 0, "> ")
        }
    }
    if (edits.isEmpty()) return value
    edits.sortBy { it.at }

    fun map(offset: Int): Int {
        var shift = 0
        for (edit in edits) {
            if (offset < edit.at) break
            if (offset < edit.at + edit.remove) return edit.at + shift + edit.insert.length
            shift += edit.insert.length - edit.remove
        }
        return offset + shift
    }

    val out = StringBuilder()
    var cursor = 0
    for (edit in edits) {
        out.append(text, cursor, edit.at)
        out.append(edit.insert)
        cursor = edit.at + edit.remove
    }
    out.append(text, cursor, text.length)
    return TextFieldValue(out.toString(), TextRange(map(start), map(end)))
}

/**
 * Indents or outdents the selected lines and, after them, the following lines
 * indented deeper than the first selected line (android-design §14: the item and
 * its descendants move together). Offsets are mapped to keep the selection on
 * the same text.
 */
internal fun indentSelection(
    text: String,
    selection: TextRange,
    indent: Boolean,
    unit: String = "  ",
): TextFieldValue {
    val start = selection.min.coerceIn(0, text.length)
    val end = selection.max.coerceIn(0, text.length)
    val firstLine = lineStartOf(text, start)
    val baseIndent = leadingWhitespace(text, firstLine).length
    val lastOffset =
        if (end > start && text.getOrNull(end - 1) == '\n') end - 1 else end
    val lastSelectedStart = lineStartOf(text, lastOffset)
    var blockEnd = lineEndOf(text, lastSelectedStart)
    var scan = blockEnd
    while (scan < text.length) {
        val nextStart = scan + 1
        val nextEnd = lineEndOf(text, nextStart)
        if (nextStart > text.length || text.substring(nextStart, nextEnd).isBlank()) break
        if (leadingWhitespace(text, nextStart).length <= baseIndent) break
        blockEnd = nextEnd
        scan = nextEnd
    }
    val affected = mutableListOf<Int>()
    var lineStart = firstLine
    while (lineStart <= blockEnd) {
        affected += lineStart
        val lineEnd = lineEndOf(text, lineStart)
        if (lineEnd >= blockEnd) break
        lineStart = lineEnd + 1
    }
    var newStart = start
    var newEnd = end
    val out = StringBuilder()
    var pos = 0
    for (lineStart in affected) {
        val lineEnd = lineEndOf(text, lineStart)
        out.append(text, pos, lineStart)
        val line = text.substring(lineStart, lineEnd)
        if (indent) {
            if (start >= lineStart) newStart += unit.length
            if (end >= lineStart) newEnd += unit.length
            out.append(unit)
            out.append(text, lineStart, lineEnd)
        } else if (line.startsWith(unit)) {
            out.append(text, lineStart + unit.length, lineEnd)
            if (start >= lineStart) newStart = mapOutdent(newStart, lineStart, unit.length)
            if (end >= lineStart) newEnd = mapOutdent(newEnd, lineStart, unit.length)
        } else {
            out.append(line)
        }
        pos = lineEnd
    }
    out.append(text, pos, text.length)
    return TextFieldValue(out.toString(), TextRange(newStart, newEnd))
}

private fun mapOutdent(offset: Int, lineStart: Int, length: Int): Int =
    when {
        offset >= lineStart + length -> offset - length
        offset > lineStart -> lineStart
        else -> offset
    }

/**
 * Backspace with the cursor at the start of a list line (android-design §14):
 * outdent one level, or remove the marker at the top level. Returns null when the
 * field should handle the deletion itself.
 */
internal fun backspaceOutdent(
    text: String,
    selection: TextRange,
    unit: String = "  ",
): TextFieldValue? {
    if (!selection.collapsed) return null
    val cursor = selection.start
    val lineStart = lineStartOf(text, cursor)
    if (cursor != lineStart) return null
    val lineEnd = lineEndOf(text, lineStart)
    val line = text.substring(lineStart, lineEnd)
    val item = parseListItem(line) ?: return null
    val replacement =
        if (item.indent.length >= unit.length) {
            line.removePrefix(unit)
        } else {
            line.removePrefix(item.marker).removePrefix(" ")
        }
    val text2 = text.substring(0, lineStart) + replacement + text.substring(lineEnd)
    return TextFieldValue(text2, TextRange(lineStart))
}
