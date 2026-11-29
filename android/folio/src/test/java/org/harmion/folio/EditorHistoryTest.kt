package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorHistoryTest {
    @Test
    fun `undo returns the state before an edit`() {
        val history = EditorHistory()
        val before = EditorSnapshot("a", 1)
        assertTrue(history.record(before, coalesce = false))
        val now = EditorSnapshot("ab", 2)
        assertEquals(before, history.undo(now))
        assertFalse(history.canUndo)
        assertTrue(history.canRedo)
    }

    @Test
    fun `redo restores the undone state`() {
        val history = EditorHistory()
        val before = EditorSnapshot("a", 1)
        history.record(before, coalesce = false)
        val after = EditorSnapshot("ab", 2)
        history.undo(after)
        assertEquals(after, history.redo(before))
        assertTrue(history.canUndo)
    }

    @Test
    fun `rapid typing coalesces into one step`() {
        val history = EditorHistory(coalesceMs = 1000)
        val start = EditorSnapshot("a", 1)
        history.record(start, now = 1000)
        history.record(EditorSnapshot("ab", 2), now = 1200)
        history.record(EditorSnapshot("abc", 3), now = 1400)
        assertEquals(start, history.undo(EditorSnapshot("abcd", 4)))
        assertFalse(history.canUndo)
    }

    @Test
    fun `a pause starts a new undo step`() {
        val history = EditorHistory(coalesceMs = 1000)
        history.record(EditorSnapshot("a", 1), now = 1000)
        history.record(EditorSnapshot("ab", 2), now = 2500)
        assertEquals(EditorSnapshot("ab", 2), history.undo(EditorSnapshot("abc", 3)))
        assertEquals(EditorSnapshot("a", 1), history.undo(EditorSnapshot("ab", 2)))
    }

    @Test
    fun `a new edit clears the redo stack`() {
        val history = EditorHistory()
        history.record(EditorSnapshot("a", 1), coalesce = false)
        val after = EditorSnapshot("ab", 2)
        history.undo(after)
        history.record(EditorSnapshot("ax", 2), coalesce = false)
        assertFalse(history.canRedo)
    }

    @Test
    fun `undo on an empty history returns null`() {
        assertNull(EditorHistory().undo(EditorSnapshot("a")))
    }
}
