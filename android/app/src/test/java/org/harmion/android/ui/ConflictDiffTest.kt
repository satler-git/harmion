package org.harmion.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConflictDiffTest {
    @Test
    fun marksChangedLinesAndKeepsLineNumbers() {
        val result = unifiedDiff("a\nb\nc", "a\nx\nc")

        assertFalse(result.truncated)
        assertEquals(
            listOf(DiffKind.Context, DiffKind.Removed, DiffKind.Added, DiffKind.Context),
            result.lines.map { it.kind },
        )
        assertEquals("a", result.lines[0].text)
        assertEquals(1, result.lines[0].oldLine)
        assertEquals(1, result.lines[0].newLine)
        assertEquals(2, result.lines[1].oldLine)
        assertEquals(null, result.lines[1].newLine)
        assertEquals(null, result.lines[2].oldLine)
        assertEquals(2, result.lines[2].newLine)
        assertEquals(3, result.lines[3].oldLine)
    }

    @Test
    fun identicalTextHasNoChanges() {
        val result = unifiedDiff("one\ntwo", "one\ntwo")

        assertFalse(result.truncated)
        assertTrue(result.lines.all { it.kind == DiffKind.Context })
        assertEquals(2, result.lines.size)
    }

    @Test
    fun refusesPathologicalTables() {
        val result = unifiedDiff("a\nb\nc", "d\ne\nf", maxCells = 1)

        assertTrue(result.truncated)
        assertTrue(result.lines.isEmpty())
    }
}
