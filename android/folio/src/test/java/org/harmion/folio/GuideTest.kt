package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Test

class GuideTest {
    @Test
    fun `a lone child of a parent gets no guide`() {
        assertEquals(emptySet<Int>(), guideLines(listOf(0 to 0, 2 to 1, 0 to 2, 2 to 3)))
    }

    @Test
    fun `two siblings get a guide`() {
        assertEquals(setOf(1, 2), guideLines(listOf(0 to 0, 2 to 1, 2 to 2)))
    }

    @Test
    fun `deeper single children get no guide`() {
        assertEquals(setOf(1, 2, 3, 4), guideLines(listOf(0 to 0, 2 to 1, 2 to 2, 4 to 3, 4 to 4)))
    }
}
