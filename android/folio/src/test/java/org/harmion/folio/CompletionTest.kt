package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CompletionTest {
    private fun page(title: String) =
        Page(id = title, title = title, body = "", kinds = emptySet(), updatedAt = 0)

    @Test
    fun `an open bracket starts a completion`() {
        val completion = linkCompletion("abc [[foo", 9)!!
        assertEquals(4, completion.start)
        assertEquals("foo", completion.query)
    }

    @Test
    fun `closed brackets or a newline end the completion`() {
        assertNull(linkCompletion("[[foo]]", 7))
        assertNull(linkCompletion("[[foo\nbar", 9))
        assertNull(linkCompletion("no brackets", 5))
    }

    @Test
    fun `candidates match case-insensitively with prefixes first`() {
        val pages = listOf(page("Beta"), page("alphabet"), page("Alpha"))
        assertEquals(listOf("Alpha", "alphabet"), linkCandidates(pages, "ALP").map { it.title })
    }

    @Test
    fun `an empty query lists pages up to the limit`() {
        val pages = (1..10).map { page("P$it") }
        assertEquals(6, linkCandidates(pages, "", limit = 6).size)
    }

    @Test
    fun `applying replaces the query and keeps a closing bracket`() {
        val value = TextFieldValue("see [[Al", TextRange(8))
        val completion = linkCompletion(value.text, value.selection.start)!!
        val result = applyLinkCompletion(value, completion, "Alpha")
        assertEquals("see [[Alpha]]", result.text)
        assertEquals(result.text.length, result.selection.start)
    }

    @Test
    fun `applying does not duplicate a closing bracket`() {
        val value = TextFieldValue("see [[Al]] tail", TextRange(8))
        val result = applyLinkCompletion(value, linkCompletion(value.text, 8)!!, "Alpha")
        assertEquals("see [[Alpha]] tail", result.text)
    }

    @Test
    fun `wrapping keeps the selection`() {
        val value = TextFieldValue("make bold", TextRange(5, 9))
        val result = wrapSelection(value, "**")
        assertEquals("make **bold**", result.text)
        assertEquals(TextRange(7, 11), result.selection)
    }

    @Test
    fun `heading toggles the line marker`() {
        val added = toggleHeadingLine(TextFieldValue("title", TextRange(2)))
        assertEquals("# title", added.text)
        val removed = toggleHeadingLine(TextFieldValue("# title", TextRange(4)))
        assertEquals("title", removed.text)
    }
}
