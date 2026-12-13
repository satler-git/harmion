package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Test

class RecentStoreTest {
    @Test
    fun `the opened page moves to the front without duplicates`() {
        assertEquals(listOf("b", "a", "c"), updatedRecents(listOf("a", "b", "c"), "b"))
    }

    @Test
    fun `the list is capped`() {
        val ids = (1..10).map(Int::toString)
        assertEquals(
            listOf("x") + (1..9).map(Int::toString),
            updatedRecents(ids, "x", 10),
        )
        assertEquals(listOf("x", "1", "2"), updatedRecents(listOf("1", "2"), "x", 3))
    }
    @Test
    fun `frecency puts frequent recent pages first and keeps more than eight`() {
        val now = 1_000_000_000_000L
        val hour = 3_600_000_000L
        val pages = (1..10).map { Page("p$it", "Page $it", "", setOf("wiki"), 0) }
        val visits =
            pages.associate { page ->
                page.id to Visit(if (page.id == "p9") 20 else 1, now - hour)
            }
        val order = frecencyOrder(pages, visits, now, limit = 20)
        assertEquals("p9", order.first().id)
        assertEquals(10, order.size)
    }

}
