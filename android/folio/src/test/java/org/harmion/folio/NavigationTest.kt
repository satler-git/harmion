package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Test

class NavigationTest {

    @Test
    fun `opening from the list starts an empty history`() {
        assertEquals(emptyList<String>(), pushHistory(null, "a", listOf("old")))
    }

    @Test
    fun `opening another page pushes the current page`() {
        assertEquals(listOf("a"), pushHistory("a", "b", emptyList()))
        assertEquals(listOf("a", "b"), pushHistory("b", "c", listOf("a")))
    }

    @Test
    fun `opening the current page does not grow the history`() {
        assertEquals(listOf("a"), pushHistory("b", "b", listOf("a")))
    }
}
