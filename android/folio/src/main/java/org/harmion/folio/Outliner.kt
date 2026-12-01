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

private fun EditResult.toValue() = TextFieldValue(text, TextRange(start, end))

internal fun toggleBulletLines(value: TextFieldValue): TextFieldValue =
    FolioDocuments
        .toggleBullet(value.text, value.selection.min, value.selection.max)
        .toValue()

internal fun toggleQuoteLines(value: TextFieldValue): TextFieldValue =
    FolioDocuments
        .toggleQuote(value.text, value.selection.min, value.selection.max)
        .toValue()

internal fun indentSelection(
    text: String,
    selection: TextRange,
    indent: Boolean,
    unit: String = "  ",
): TextFieldValue =
    FolioDocuments
        .indentSelection(text, selection.min, selection.max, indent, unit)
        .toValue()

internal fun backspaceOutdent(
    text: String,
    selection: TextRange,
    unit: String = "  ",
): TextFieldValue? {
    if (!selection.collapsed) return null
    return FolioDocuments.backspaceOutdent(text, selection.start, unit)?.toValue()
}
