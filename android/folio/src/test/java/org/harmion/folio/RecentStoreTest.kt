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
}
