package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ListControlsTest {

    @Test
    fun `task controls carry checked state and icon count`() {
        val source = "- [ ] open\n- [x] done\n  - [X] nested"
        val controls = visibleListControls(source, activeLines = emptySet(), foldedStarts = emptySet())
        assertEquals(3, controls.size)
        val open = controls[0]
        assertEquals(0, open.markerStart)
        assertEquals(false, open.checked)
        assertFalse(open.hasChildren)
        assertEquals(1, open.iconCount)

        val done = controls[1]
        assertEquals(true, done.checked)
        // The indented line below makes this item a parent, so it also folds.
        assertTrue(done.hasChildren)
        assertEquals(2, done.iconCount)

        val nested = controls[2]
        assertEquals(true, nested.checked)
        assertEquals(source.indexOf("  - [X] nested"), nested.lineStart)
    }

    @Test
    fun `a task with children has a fold icon and keeps its fold state`() {
        val source = "- [ ] parent\n  - [ ] child\n- [ ] next"
        val controls = visibleListControls(source, activeLines = emptySet(), foldedStarts = setOf(0))
        assertEquals(2, controls.size)
        val parent = controls[0]
        assertTrue(parent.hasChildren)
        assertTrue(parent.folded)
        assertEquals(2, parent.iconCount)
        val next = controls[1]
        assertEquals(source.indexOf("- [ ] next"), next.lineStart)
        assertFalse(next.folded)
        assertFalse(next.hasChildren)
        assertEquals(1, next.iconCount)
    }

    @Test
    fun `toggling text keeps the same length and caret`() {
        val text = "- [ ] buy milk"
        val toggled = toggleTaskText(text, 2)!!
        assertEquals("- [x] buy milk", toggled)
        assertEquals(text.length, toggled.length)
        assertEquals("- [ ] buy milk", toggleTaskText(toggled, 2))
    }

    @Test
    fun `ordinary bullets and ordered items get a fold control only when they have children`() {
        val source = "- parent\n  - child\n- leaf\n1. alpha\n   beta\n2. gamma"
        val orderedStart = source.indexOf("1. alpha")
        val controls =
            visibleListControls(
                source,
                activeLines = emptySet(),
                foldedStarts = setOf(0, orderedStart),
            )
        assertEquals(2, controls.size)
        val bullet = controls[0]
        assertEquals(0, bullet.lineStart)
        assertEquals(0, bullet.markerStart)
        assertEquals(null, bullet.checked)
        assertFalse(bullet.isTask)
        assertTrue(bullet.hasChildren)
        assertTrue(bullet.folded)
        assertEquals(1, bullet.iconCount)

        val ordered = controls[1]
        assertEquals(orderedStart, ordered.lineStart)
        assertEquals(orderedStart, ordered.markerStart)
        assertEquals(null, ordered.checked)
        assertTrue(ordered.hasChildren)
        assertTrue(ordered.folded)
        assertEquals(1, ordered.iconCount)
    }

    @Test
    fun `the cursor line keeps its source markers instead of controls`() {
        val source = "- [ ] a\n- [ ] b"
        val controls = visibleListControls(source, activeLines = setOf(0), foldedStarts = emptySet())
        assertEquals(1, controls.size)
        assertEquals(source.indexOf("- [ ] b"), controls.single().lineStart)
    }
}
