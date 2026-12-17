package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkColorTest {
    private fun colors(index: LinkIndex): List<androidx.compose.ui.graphics.Color> {
        val text = "[[ToDo]]\nplain"
        val spans = FolioDocuments.inlineSpans(text)
        val missing = missingLinkTargets(spans, index)
        return livePreview(
            TextFieldValue(text, TextRange(text.length)),
            inlineSpans = spans,
            missingLinks = missing,
        ).filter(AnnotatedString(text)).text.spanStyles.map { it.item.color }
    }

    @Test
    fun `a pre-create index paints the link missing and a rebuilt index colors it`() {
        val todo = Page("todo", "ToDo", "", setOf("wiki"), 2)
        assertTrue(FolioColors.MissingLinkBody in colors(LinkIndex(emptyList())))
        assertTrue(FolioColors.Primary in colors(LinkIndex(listOf(todo))))
    }
}
