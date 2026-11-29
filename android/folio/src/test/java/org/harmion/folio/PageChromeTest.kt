package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PageChromeTest {
    private fun page(
        id: String,
        title: String,
        body: String = "",
        attributes: List<PageAttribute> = emptyList(),
    ) = Page(
        id = id,
        title = title,
        body = body,
        kinds = setOf("wiki"),
        updatedAt = 0,
        attributes = attributes,
    )

    private fun attr(key: String, value: String) = PageAttribute("wiki", key, value)

    @Test
    fun `a wiki date marks a daily page`() {
        val daily = page("d", "2026-11-30", attributes = listOf(attr("date", "2026-11-30")))
        assertEquals("2026-11-30", dailyDate(daily).toString())
    }

    @Test
    fun `a daily template with a date title is enough`() {
        val daily =
            page(
                "d",
                "2026-11-29",
                attributes = listOf(attr("template", "daily")),
            )
        assertEquals("2026-11-29", dailyDate(daily).toString())
    }

    @Test
    fun `a date title alone is an ordinary page`() {
        assertNull(dailyDate(page("p", "2026-11-30")))
    }

    @Test
    fun `an invalid wiki date is not a daily page`() {
        assertNull(dailyDate(page("p", "today", attributes = listOf(attr("date", "yesterday")))))
    }

    @Test
    fun `outgoing links resolve titles and deduplicate ids`() {
        val index =
            LinkIndex(
                listOf(
                    page("a", "A", "[[B]] [[id:b|bee]] [[B#section]] [[Ghost]]"),
                    page("b", "B", ""),
                ),
            )
        val links = outgoingLinks(index, index.page("a")!!)
        assertEquals(2, links.size)
        assertEquals("B", links[0].label)
        assertEquals("b", links[0].page?.id)
        assertTrue(links[0].creatable.not())
        assertEquals("Ghost", links[1].label)
        assertNull(links[1].page)
        assertTrue(links[1].creatable)
    }

    @Test
    fun `an unresolved id cannot be created as a title`() {
        val index = LinkIndex(listOf(page("a", "A", "[[id:01234567]]")))
        val link = outgoingLinks(index, index.page("a")!!).single()
        assertNull(link.page)
        assertFalse(link.creatable)
    }
}
