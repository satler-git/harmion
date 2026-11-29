package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.OffsetMapping
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SourceStyleTest {

    @Test
    fun `styling keeps every character so the caret cannot move`() {
        for (source in listOf("plain", "a **b** c", "`code`", "[[id:x|y]]", "**a** `b` [[c]]")) {
            val filtered = SourceStyle.filter(AnnotatedString(source))
            assertEquals(source, filtered.text.text)
            assertEquals(OffsetMapping.Identity, filtered.offsetMapping)
        }
    }

    @Test
    fun `markup receives a span`() {
        val filtered = SourceStyle.filter(AnnotatedString("a **b** c")).text
        assertTrue(filtered.spanStyles.isNotEmpty())
    }

    @Test
    fun `plain text receives no span`() {
        val filtered = SourceStyle.filter(AnnotatedString("plain text")).text
        assertTrue(filtered.spanStyles.isEmpty())
    }
}
