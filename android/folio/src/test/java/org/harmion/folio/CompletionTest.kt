package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CompletionTest {
    private fun page(title: String, updated: Long = 0) =
        Page(id = title, title = title, body = "", kinds = emptySet(), updatedAt = updated)

    @Test
    fun `an open bracket starts a completion`() {
        val completion = linkCompletion("abc [[foo", 9)!!
        assertEquals(6, completion.start)
        assertEquals(9, completion.end)
        assertEquals("foo", completion.query)
    }

    @Test
    fun `closed brackets or a newline end the completion`() {
        assertNull(linkCompletion("[[foo]]", 7))
        assertNull(linkCompletion("[[foo\nbar", 9))
        assertNull(linkCompletion("no brackets", 5))
    }

    @Test
    fun `a cursor before the closing brackets keeps the whole inner query`() {
        val atStart = linkCompletion("[[foo]]", 2)!!
        assertEquals(2, atStart.start)
        assertEquals(5, atStart.end)
        assertEquals("", atStart.query)
        val inside = linkCompletion("[[foo]]", 5)!!
        assertEquals(2, inside.start)
        assertEquals(5, inside.end)
        assertEquals("foo", inside.query)
        assertNull(linkCompletion("[[foo]]", 6))
    }

    @Test
    fun `applying from inside a closed link does not leave an extra bracket`() {
        val value = TextFieldValue("[[foo]]", TextRange(5))
        val result = applyLinkCompletion(value, linkCompletion(value.text, 5)!!, "Alpha")
        assertEquals("[[Alpha]]", result.text)
        assertEquals(result.text.length, result.selection.start)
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
    fun `equal match strength uses the core update-time tie break`() {
        val pages = listOf(page("Alpha", updated = 1), page("Alpine", updated = 2))
        assertEquals(
            listOf("Alpine", "Alpha"),
            linkCandidates(pages, "Al").map { it.title },
        )
    }

    @Test
    fun `link candidates only include ordinary pages`() {
        val pages = listOf(
            page("Alpha"),
            Page("s", "Alpine", "", setOf("wiki"), 0, contentType = "snippet"),
            Page("set", "Alphabet", "", setOf("wiki", "folio-settings"), 0),
        )
        assertEquals(listOf("Alpha"), linkCandidates(pages, "Al").map { it.title })
    }

    @Test
    fun `an empty query starts with the most recently updated page`() {
        val pages = (1..10).map { page("P$it", updated = it.toLong()) }
        assertEquals("P10", linkCandidates(pages, "").first().title)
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
    fun `an empty link inserts both brackets with the caret inside`() {
        val value = TextFieldValue("see ", TextRange(4))
        val result = wrapSelection(value, "[[", "]]")
        assertEquals("see [[]]", result.text)
        assertEquals(TextRange(6), result.selection)
        assertEquals("", linkCompletion(result.text, result.selection.start)?.query)
    }

    @Test
    fun `heading toggles the line marker`() {
        val added = toggleHeadingLine(TextFieldValue("title", TextRange(2)))
        assertEquals("# title", added.text)
        val removed = toggleHeadingLine(TextFieldValue("# title", TextRange(4)))
        assertEquals("title", removed.text)
    }

    @Test
    fun `embed completion keeps the leading bang`() {
        val value = TextFieldValue("![[Al", TextRange(5))
        val result = applyLinkCompletion(value, linkCompletion(value.text, 5)!!, "Alpha")
        assertEquals("![[Alpha]]", result.text)
    }

    @Test
    fun `code fences and inline code do not open completion`() {
        assertNull(linkCompletion("`[[foo`", 6))
        assertNull(linkCompletion("```\n[[foo\n```", 9))
    }

    @Test
    fun `completing a target keeps the authored alias`() {
        val value = TextFieldValue("[[Target|alias]]", TextRange(8))
        val completion = linkCompletion(value.text, value.selection.start)!!
        assertEquals("Target", completion.query)
        val result = applyLinkCompletion(value, completion, "New")
        assertEquals("[[New|alias]]", result.text)
    }

    @Test
    fun `completing a label changes only the label`() {
        val value = TextFieldValue("[[Target|alias]]", TextRange(12))
        val completion = linkCompletion(value.text, value.selection.start)!!
        assertEquals("ali", completion.query)
        val result = applyLinkCompletion(value, completion, "Label")
        assertEquals("[[Target|Label]]", result.text)
    }

    @Test
    fun `code block wraps a blank line and keeps the caret inside`() {
        val result = wrapCodeBlock(TextFieldValue("", TextRange(0)))
        assertEquals("```\n\n```", result.text)
        assertEquals(TextRange(4), result.selection)
    }

    @Test
    fun `code block wraps the selected line`() {
        val result = wrapCodeBlock(TextFieldValue("line", TextRange(4)))
        assertEquals("```\nline\n```", result.text)
        assertEquals(8, result.selection.start)
    }
}
