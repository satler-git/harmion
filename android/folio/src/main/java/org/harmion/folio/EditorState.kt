package org.harmion.folio

import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

/** Initial field values for [segments]; fixed widgets get an empty placeholder. */
fun initialTexts(segments: List<EditorSegment>, body: String): SnapshotStateList<TextFieldValue> =
    mutableStateListOf<TextFieldValue>().apply {
        segments.forEach { segment ->
            val text =
                when (segment) {
                    is TextSegment -> body.substring(segment.start, segment.end)
                    is CodeSegment -> body.substring(segment.start, segment.end)
                    is WidgetSegment -> ""
                }
            add(TextFieldValue(text, TextRange(text.length)))
        }
    }

/**
 * Keep the cursor/selection of fields whose text did not change. A field whose
 * source changed (for example because a table edit moved rows into it) takes
 * the new text, so the next edit cannot save a stale body.
 */
fun reconcileTexts(
    old: List<TextFieldValue>,
    segments: List<EditorSegment>,
    body: String,
): SnapshotStateList<TextFieldValue> {
    val fresh = initialTexts(segments, body)
    return mutableStateListOf<TextFieldValue>().apply {
        fresh.forEachIndexed { index, next ->
            val previous = old.getOrNull(index)
            add(if (previous != null && previous.text == next.text) previous else next)
        }
    }
}
