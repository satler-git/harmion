package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

/**
 * Handles Enter inside a list item. The list rules live in core; this wrapper
 * only rejects non-collapsed/composing edits and rebuilds the field value.
 */
internal fun continueList(
    old: String,
    new: TextFieldValue,
    indentUnit: String = "  ",
): TextFieldValue? {
    if (new.composition != null || !new.selection.collapsed) return null
    val edit =
        FolioDocuments.continueList(
            old = old,
            newText = new.text,
            caret = new.selection.start,
            composing = false,
            unit = indentUnit,
        ) ?: return null
    return TextFieldValue(edit.text, TextRange(edit.start, edit.end))
}
