package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

internal data class ListItem(
    val indent: String,
    val marker: String,
    val ordered: Boolean,
    val number: Int?,
    val delimiter: Char,
    val content: String,
)

private val LIST_LINE = Regex("""^([ \t]*)([-*+]|(\d{1,9})([.)]))[ \t](.*)$""")

internal fun parseListItem(line: String): ListItem? {
    val match = LIST_LINE.matchEntire(line) ?: return null
    val number = match.groupValues[3].takeIf { it.isNotEmpty() }?.toIntOrNull()
    return ListItem(
        indent = match.groupValues[1],
        marker = match.groupValues[2],
        ordered = number != null,
        number = number,
        delimiter = match.groupValues[4].firstOrNull() ?: ' ',
        content = match.groupValues[5],
    )
}

/**
 * Handles Enter inside a list item (android-design §14): the next line inherits
 * the indent and marker, ordered items increment, an empty item outdents one
 * level and an empty top-level item loses its marker. Returns null when the
 * edit is not a plain Enter in a list item.
 */
internal fun continueList(
    old: String,
    new: TextFieldValue,
    indentUnit: String = "  ",
): TextFieldValue? {
    if (new.composition != null || !new.selection.collapsed) return null
    val caret = new.selection.start
    if (caret <= 0 || new.text.getOrNull(caret - 1) != '\n') return null
    val breakAt = caret - 1
    if (old != new.text.removeRange(breakAt, caret)) return null
    val lineStart = old.lastIndexOf('\n', breakAt - 1).let { if (it < 0) 0 else it + 1 }
    val line = old.substring(lineStart, breakAt)
    val item = parseListItem(line) ?: return null
    if (item.content.isBlank()) {
        if (item.indent.isEmpty()) {
            val text = old.removeRange(lineStart, breakAt)
            return TextFieldValue(text, selection = TextRange(lineStart), composition = null)
        }
        val reduced = item.indent.removeSuffix(indentUnit)
        val replacement = reduced + item.marker + " "
        val text = old.substring(0, lineStart) + replacement + old.substring(breakAt)
        return TextFieldValue(
            text,
            selection = TextRange(lineStart + reduced.length + item.marker.length + 1),
            composition = null,
        )
    }
    val next =
        if (item.ordered) {
            "${(item.number ?: 1) + 1}${item.delimiter} "
        } else {
            "${item.marker} "
        }
    val insertion = item.indent + next
    val text = new.text.substring(0, caret) + insertion + new.text.substring(caret)
    return TextFieldValue(
        text,
        selection = TextRange(caret + insertion.length),
        composition = null,
    )
}
