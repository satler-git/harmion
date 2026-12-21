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

    @Test
    fun `a guide anchors on the last indent character, not on the marker`() {
        // `  - A1` at offset 20: the anchor is the second space (21), where the
        // solid guide at this depth is drawn. The marker starts at 22.
        assertEquals(21, guideAnchor(20, "  "))
        // A single-space indent anchors on that space.
        assertEquals(10, guideAnchor(10, " "))
    }

    @Test
    fun `a top level guide anchors on the line start`() {
        assertEquals(7, guideAnchor(7, ""))
    }

    @Test
    fun `the reading surface guide offset is the solid guide's, not the leading indent`() {
        // A depth-2 item is indented 2/3 em; its guide sits one step further in,
        // where the item's own indent character is.
        assertEquals(2f / 3f + 0.28f, guideOffsetEm(2), 0.0001f)
        assertEquals(0f, guideOffsetEm(0), 0.0001f)
        // Deeper levels keep the same step, so a dashed guide at a depth lands on
        // the solid guide of an item at that depth.
        assertEquals(guideOffsetEm(2) - guideOffsetEm(1), guideOffsetEm(3) - guideOffsetEm(2), 0.0001f)
    }
}
