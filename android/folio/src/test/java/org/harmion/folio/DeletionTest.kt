package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DeletionTest {

    private fun page(id: String) =
        Page(id = id, title = id, body = "body $id", kinds = setOf("wiki"), updatedAt = 1L)

    private fun state(open: String?) =
        FolioViewModel.State(
            pages = listOf(page("a"), page("b")),
            index = LinkIndex(listOf(page("a"), page("b"))),
            open = open,
            history = listOf("a", "b"),
            editing = true,
            draft = "draft",
            savedBody = "body",
            editToken = "token",
            recentIds = listOf("a", "b"),
            deletedRemotely = true,
            deleteFailed = true,
            finishing = true,
        )

    @Test
    fun `deleting the open page closes its editor and forgets the draft`() {
        val next = afterDeletion(state(open = "a"), "a")

        assertEquals(listOf("b"), next.pages.map { it.id })
        assertNull(next.index.page("a"))
        assertNull(next.open)
        assertFalse(next.editing)
        assertNull(next.draft)
        assertNull(next.savedBody)
        assertNull(next.editToken)
        assertEquals(listOf("b"), next.recentIds)
        assertFalse(next.deletedRemotely)
        assertFalse(next.deleteFailed)
        assertFalse(next.finishing)
        assertEquals(listOf("b"), next.history)
    }

    @Test
    fun `deleting another page keeps the open editor`() {
        val next = afterDeletion(state(open = "a"), "b")

        assertEquals(listOf("a"), next.pages.map { it.id })
        assertEquals("a", next.open)
        assertTrue(next.editing)
        assertEquals("draft", next.draft)
        assertEquals("token", next.editToken)
        assertEquals(listOf("a"), next.recentIds)
    }
}
