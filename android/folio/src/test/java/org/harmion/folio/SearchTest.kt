package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SearchTest {
    private fun page(id: String, title: String, body: String, updated: Long = 0) =
        Page(id = id, title = title, body = body, kinds = setOf("wiki"), updatedAt = updated)

    @Test
    fun `title matches come before body matches and empty pages`() {
        val pages =
            listOf(
                page("empty", "Alpha tag", "", updated = 3),
                page("body", "Beta", "mentions alpha here", updated = 2),
                page("title", "Alpha note", "other", updated = 1),
            )
        val hits = searchPages(pages, "alpha")
        assertEquals(listOf("title", "body", "empty"), hits.map { it.page.id })
        assertTrue(hits[0].titleMatch)
        assertFalse(hits[1].titleMatch)
        assertTrue(hits[2].empty)
    }

    @Test
    fun `matching is case and width insensitive`() {
        val hits = searchPages(listOf(page("a", "ＡＬＰＨＡ", "x")), "alpha")
        assertEquals(listOf("a"), hits.map { it.page.id })
    }

    @Test
    fun `the excerpt surrounds the match`() {
        val body = "start " + "x".repeat(100) + " needle " + "y".repeat(100) + " end"
        val hit = searchPages(listOf(page("a", "note", body)), "needle").single()
        assertTrue(hit.excerpt.contains("needle"))
        assertTrue(hit.excerpt.startsWith("…"))
        assertTrue(hit.excerpt.endsWith("…"))
    }

    @Test
    fun `an exact title suppresses the create action`() {
        val pages = listOf(page("a", "Memo", "x"), page("b", "Memo 2", "x"))
        assertFalse(searchNeedsCreate(pages, " memo "))
        assertTrue(searchNeedsCreate(pages, "missing"))
    }

    @Test
    fun `an empty query has no results`() {
        assertTrue(searchPages(listOf(page("a", "A", "x")), "  ").isEmpty())
        assertFalse(searchNeedsCreate(listOf(page("a", "A", "x")), "  "))
    }

    @Test
    fun `highlight ranges are case-insensitive`() {
        assertEquals(listOf(5 until 10), searchHighlight("Page Alpha", "alpha"))
        assertEquals(listOf(0 until 2, 5 until 7), searchHighlight("ab x ab", "AB"))
        assertEquals(emptyList<IntRange>(), searchHighlight("abc", ""))
    }

    @Test
    fun `the excerpt drops block markers`() {
        val body = "# Heading\n\n- alpha needle beta\n\n> quote"
        val hit = searchPages(listOf(page("a", "note", body)), "needle").single()
        assertEquals("Heading alpha needle beta quote", hit.excerpt)
    }

    @Test
    fun `the excerpt strips inline markers`() {
        val body = "Read [[Alpha|the note]] and **needle** with `code` and ~~old~~."
        val hit = searchPages(listOf(page("a", "note", body)), "needle").single()
        assertEquals("Read the note and needle with code and old.", hit.excerpt)
    }

    @Test
    fun `the result count is capped`() {
        val pages = (1..10).map { page("id$it", "Q$it", "body q") }
        assertEquals(3, searchPages(pages, "q", limit = 3).size)
    }
}
