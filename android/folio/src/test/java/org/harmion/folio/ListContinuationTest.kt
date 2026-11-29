package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ListContinuationTest {
    private fun value(text: String, cursor: Int = text.length) =
        TextFieldValue(text = text, selection = TextRange(cursor))

    @Test
    fun `enter continues a bullet with the same indent`() {
        val result = continueList("- a", value("- a\n"))!!
        assertEquals("- a\n- ", result.text)
        assertEquals(result.text.length, result.selection.start)
    }

    @Test
    fun `ordered items increment`() {
        assertEquals("1. a\n2. ", continueList("1. a", value("1. a\n"))!!.text)
        assertEquals("3) a\n4) ", continueList("3) a", value("3) a\n"))!!.text)
    }

    @Test
    fun `the indent is inherited`() {
        assertEquals("  - a\n  - ", continueList("  - a", value("  - a\n"))!!.text)
    }

    @Test
    fun `an indented empty item outdents`() {
        val result = continueList("  - ", value("  - \n"))!!
        assertEquals("- ", result.text)
        assertEquals(2, result.selection.start)
    }

    @Test
    fun `an empty top-level item becomes a paragraph`() {
        val result = continueList("- ", value("- \n"))!!
        assertEquals("", result.text)
        assertEquals(0, result.selection.start)
    }

    @Test
    fun `enter in the middle keeps the rest as the new item`() {
        assertEquals("- a\n- b", continueList("- ab", value("- a\nb", cursor = 4))!!.text)
    }

    @Test
    fun `a normal line is left alone`() {
        assertNull(continueList("text", value("text\n")))
    }

    @Test
    fun `a composing value is skipped`() {
        val value = TextFieldValue("- a\n", selection = TextRange(4), composition = TextRange(0, 3))
        assertNull(continueList("- a", value))
    }
}
