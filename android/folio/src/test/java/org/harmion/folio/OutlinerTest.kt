package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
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

    @Test
    fun `bullet toggles the cursor line`() {
        val added = toggleBulletLines(TextFieldValue("hello", TextRange(5)))
        assertEquals("- hello", added.text)
        assertEquals(7, added.selection.start)

        val removed = toggleBulletLines(TextFieldValue("- hello", TextRange(7)))
        assertEquals("hello", removed.text)
        assertEquals(5, removed.selection.start)
    }

    @Test
    fun `bullet keeps the indent and removes ordered markers`() {
        assertEquals("  - a", toggleBulletLines(TextFieldValue("  a", TextRange(3))).text)
        assertEquals("  a", toggleBulletLines(TextFieldValue("  - a", TextRange(5))).text)
        assertEquals("a", toggleBulletLines(TextFieldValue("1. a", TextRange(4))).text)
    }

    @Test
    fun `bullet converts a mixed multi-line selection`() {
        val result = toggleBulletLines(TextFieldValue("- a\nb\n\nc", TextRange(0, 10)))
        assertEquals("- a\n- b\n\n- c", result.text)
    }

    @Test
    fun `bullet removes every marker when the whole selection is a list`() {
        val result = toggleBulletLines(TextFieldValue("- a\n  - b", TextRange(0, 10)))
        assertEquals("a\n  b", result.text)
    }

    @Test
    fun `quote toggles the selected lines`() {
        val quoted = toggleQuoteLines(TextFieldValue("a\nb", TextRange(0, 3)))
        assertEquals("> a\n> b", quoted.text)

        val plain = toggleQuoteLines(quoted)
        assertEquals("a\nb", plain.text)
    }

    @Test
    fun `quote keeps indentation and normalizes a mixed selection`() {
        val mixed = toggleQuoteLines(TextFieldValue("  > a\n  b", TextRange(0, 9)))
        assertEquals("  > a\n  > b", mixed.text)
        assertEquals("  a\n  b", toggleQuoteLines(mixed).text)
    }

    @Test
    fun `quote starts on a blank line`() {
        val quoted = toggleQuoteLines(TextFieldValue("", TextRange(0)))
        assertEquals("> ", quoted.text)
        assertEquals(TextRange(2), quoted.selection)
    }

    @Test
    fun `bullet starts on a blank line`() {
        val listed = toggleBulletLines(TextFieldValue("", TextRange(0)))
        assertEquals("- ", listed.text)
        assertEquals(TextRange(2), listed.selection)
    }
    @Test
    fun `task checkbox toggles on the marker`() {
        val open = toggleTaskAt("- [ ] buy milk", 2)
        assertEquals("- [x] buy milk", open?.text)
        assertEquals(TextRange(6), open?.selection)
        assertEquals("- [ ] buy milk", toggleTaskAt(open!!.text, 2)?.text)
    }

    @Test
    fun `a nested task toggles from its indented bullet`() {
        val toggled = toggleTaskAt("  - [ ] nested", 2)
        assertEquals("  - [x] nested", toggled?.text)
        assertEquals(TextRange(8), toggled?.selection)
    }

    @Test
    fun `task toggle follows core rules for Japanese, protected blocks and UTF-16 offsets`() {
        val text = "前書き🌱\n  - [ ] 買い物\n- plain\n```\n- [ ] fake\n```\n"
        val lineStart = text.indexOf("  - [ ] 買い物")
        val toggled = toggleTaskAt(text, lineStart + 2)!!
        assertEquals(
            "前書き🌱\n  - [x] 買い物\n- plain\n```\n- [ ] fake\n```\n",
            toggled.text,
        )
        assertEquals(TextRange(lineStart + 8), toggled.selection)
        assertEquals(toggled.text.length, toggleTaskText(text, lineStart + 2)!!.length)
        assertNull(toggleTaskAt(text, text.indexOf("- plain")))
        assertNull(toggleTaskText(text, text.indexOf("- [ ] fake")))
    }

}
