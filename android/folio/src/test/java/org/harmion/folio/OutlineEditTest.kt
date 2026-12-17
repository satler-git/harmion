package org.harmion.folio

import androidx.compose.ui.text.TextRange
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class OutlineEditTest {
    @Test
    fun `parses an indented list item and its marker`() {
        val text = "  - alpha\nnext"
        val item = outlineItemAt(text, 4)!!
        assertEquals(0, item.start)
        assertEquals(2, item.indent)
        assertEquals(2, item.markerStart)
        assertEquals(4, item.contentStart)
        assertEquals(false, item.ordered)
        assertNull(outlineItemAt(text, 12))
    }

    @Test
    fun `a subtree ends before the next sibling`() {
        val text = "- a\n  - b\n  - c\n- d"
        val item = outlineItemAt(text, 0)!!
        assertTrue(outlineHasChildren(text, item))
        assertEquals(text.indexOf("- d") - 1, outlineSubtreeEnd(text, item))
    }

    @Test
    fun `move availability follows siblings`() {
        val text = "- a\n- b\n  - c\n- d"
        assertFalse(canMoveOutlineItem(text, TextRange(text.indexOf("- a") + 2), up = true))
        assertTrue(canMoveOutlineItem(text, TextRange(text.indexOf("- a") + 2), up = false))
        assertTrue(canMoveOutlineItem(text, TextRange(text.indexOf("- b") + 2), up = true))
        assertTrue(canMoveOutlineItem(text, TextRange(text.indexOf("- b") + 2), up = false))
        assertFalse(canMoveOutlineItem(text, TextRange(text.indexOf("- c") + 2), up = false))
    }

    @Test
    fun `line index counts newlines before the offset`() {
        val text = "a\nbb\nccc"
        assertEquals(0, lineIndexOf(text, 0))
        assertEquals(1, lineIndexOf(text, 2))
        assertEquals(1, lineIndexOf(text, 3))
        assertEquals(2, lineIndexOf(text, 5))
        assertEquals(2, lineIndexOf(text, text.length))
    }

    @Test
    fun `fold range and hidden lines cover descendants`() {
        val text = "- a\n  - b\n  - c\n- d"
        val item = outlineItemAt(text, 0)!!
        val range = foldRange(text, item)!!
        assertEquals(4, range.first)
        assertEquals(text.indexOf("- d"), range.last + 1)
        val hidden = hiddenLineIndices(text, setOf(0))
        assertEquals(setOf(1, 2), hidden)
    }

    @Test
    fun `folding and unfolding are symmetric`() {
        val text = "- a\n  - b\n- c"
        val folded = toggleFold(text, emptySet(), 0)
        assertEquals(setOf(0), folded)
        assertEquals(emptySet<Int>(), toggleFold(text, folded, 0))
    }

    @Test
    fun `folding a parent drops folds inside it`() {
        val text = "- a\n  - b\n    - c\n- d"
        val child = toggleFold(text, emptySet(), 4)
        assertEquals(setOf(4), child)
        val parent = toggleFold(text, child, 0)
        assertEquals(setOf(0), parent)
    }

    @Test
    fun `retain drops folds whose item lost its children`() {
        assertEquals(emptySet<Int>(), retainFolds("- a\n- b", setOf(0)))
        assertEquals(setOf(0), retainFolds("- a\n  - b", setOf(0)))
    }

    @Test
    fun `moving an item down swaps it with its next sibling`() {
        val text = "- a\n  - a1\n- b\n- c"
        val result = moveOutlineItem(text, TextRange(2), up = false)!!
        assertEquals("- b\n- a\n  - a1\n- c", result.text)
        assertEquals(6, result.selection.start)
    }

    @Test
    fun `moving an item up swaps it with its previous sibling`() {
        val text = "- a\n  - a1\n- b\n- c"
        val result = moveOutlineItem(text, TextRange(text.indexOf("- c") + 2), up = true)!!
        assertEquals("- a\n  - a1\n- c\n- b", result.text)
    }

    @Test
    fun `blank lines end the list so items cannot be swapped across them`() {
        val text = "- a\n\n- b"
        assertNull(moveOutlineItem(text, TextRange(2), up = false))
        assertNull(moveOutlineItem(text, TextRange(6), up = true))
        assertFalse(canMoveOutlineItem(text, TextRange(2), up = false))
        assertFalse(canMoveOutlineItem(text, TextRange(6), up = true))
    }

    @Test
    fun `moving at the edge does nothing`() {
        assertNull(moveOutlineItem("- a\n- b", TextRange(2), up = true))
        assertNull(moveOutlineItem("- a\n- b", TextRange(8), up = false))
        assertNull(moveOutlineItem("plain", TextRange(3), up = true))
    }

    @Test
    fun `link ranges skip code and keep labels out of targets`() {
        val text = "a [[Title|label]] `[[code]]`\n```\n[[fenced]]\n```\n![[Embed#s]]"
        val links = linkRanges(text)
        assertEquals(2, links.size)
        assertEquals("Title", links[0].target)
        assertEquals("Embed#s", links[1].target)
        assertTrue(links[1].start > 0)
    }

    @Test
    fun `linkAt finds the enclosing brackets`() {
        val text = "see [[Title|label]] here"
        val link = linkAt(text, 8)!!
        assertEquals("Title", link.target)
        assertNull(linkAt(text, 0))
    }

    @Test
    fun `a tap on the marker is distinguished from the text`() {
        val text = "- alpha"
        assertEquals(0, tapOnOutlineMarker(text, 0)?.start)
        assertNull(tapOnOutlineMarker(text, 2))
        assertNull(tapOnOutlineMarker(text, 4))
    }
}
