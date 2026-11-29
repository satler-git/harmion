package org.harmion.folio

import androidx.compose.ui.text.TextRange
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OutlinerTest {
    @Test
    fun `tab indents the current line`() {
        val result = indentSelection("a", TextRange(1), indent = true)
        assertEquals("  a", result.text)
        assertEquals(3, result.selection.start)
    }

    @Test
    fun `tab moves the item and its descendants`() {
        val result = indentSelection("  - a\n    - b\n- c", TextRange(4), indent = true)
        assertEquals("    - a\n      - b\n- c", result.text)
        assertEquals(6, result.selection.start)
    }

    @Test
    fun `a multi-line selection indents every selected line`() {
        val result = indentSelection("a\nb\nc", TextRange(0, 4), indent = true)
        assertEquals("  a\n  b\nc", result.text)
        assertEquals(2, result.selection.start)
        assertEquals(8, result.selection.end)
    }

    @Test
    fun `shift-tab outdents`() {
        assertEquals("  a", indentSelection("    a", TextRange(4), indent = false).text)
        assertEquals("a", indentSelection("  a", TextRange(2), indent = false).text)
    }

    @Test
    fun `shift-tab at the top leaves the text`() {
        assertEquals("a", indentSelection("a", TextRange(1), indent = false).text)
    }

    @Test
    fun `backspace at the line start outdents`() {
        assertEquals("  - a", backspaceOutdent("    - a", TextRange(0))!!.text)
        assertEquals(0, backspaceOutdent("    - a", TextRange(0))!!.selection.start)
    }

    @Test
    fun `backspace on a top-level item removes the marker`() {
        assertEquals("a", backspaceOutdent("- a", TextRange(0))!!.text)
    }

    @Test
    fun `backspace elsewhere is left to the field`() {
        assertNull(backspaceOutdent("  - a", TextRange(3)))
        assertNull(backspaceOutdent("plain", TextRange(0)))
    }
}
