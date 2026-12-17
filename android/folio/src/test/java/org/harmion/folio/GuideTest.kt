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

    @Test
    fun `a parent with children connects to the next sibling with a dashed guide`() {
        val guides = dashedGuides(listOf(0 to 0, 2 to 1, 2 to 2, 0 to 3))
        assertEquals(
            listOf(DashedGuide(depth = 0, parentLine = 0, fromLine = 1, toLine = 2)),
            guides,
        )
    }

    @Test
    fun `a parent at the end of the list has no dashed guide`() {
        assertEquals(
            emptyList<DashedGuide>(),
            dashedGuides(listOf(0 to 0, 2 to 1, 2 to 2)),
        )
    }

    @Test
    fun `dashed guides nest with deeper children`() {
        val items =
            listOf(
                0 to 0,
                2 to 1,
                4 to 2,
                4 to 3,
                2 to 4,
                0 to 5,
            )
        assertEquals(
            listOf(
                DashedGuide(depth = 0, parentLine = 0, fromLine = 1, toLine = 4),
                DashedGuide(depth = 2, parentLine = 1, fromLine = 2, toLine = 3),
            ),
            dashedGuides(items),
        )
    }
}
