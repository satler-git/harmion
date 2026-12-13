package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** A locally created page must survive a snapshot captured before the create. */
class PendingCreatesTest {

    private fun page(id: String, title: String = id, updated: Long = 0) =
        Page(id, title, "", setOf("wiki"), updated)

    private val created = page("c", "Harmion")
    private val pending = mapOf("c" to PendingCreate(created, at = 1_000))

    @Test
    fun `a stale snapshot keeps the created page`() {
        val current = listOf(page("a"), created)
        val (pages, kept) =
            retainPendingCreates(listOf(page("a")), current, pending, now = 2_000)

        assertEquals(listOf("a", "c"), pages.map { it.id })
        assertTrue("c" in kept)
    }

    @Test
    fun `a snapshot that contains the page clears it`() {
        val incoming = listOf(page("a"), created.copy(updatedAt = 5))
        val (pages, kept) =
            retainPendingCreates(
                incoming,
                listOf(page("a"), created),
                pending,
                now = 2_000,
                confirm = true,
            )

        assertEquals(2, pages.size)
        assertTrue(kept.isEmpty())
    }

    @Test
    fun `an expired create is dropped`() {
        val (pages, kept) =
            retainPendingCreates(
                incoming = listOf(page("a")),
                current = listOf(page("a"), created),
                pending = pending,
                now = 1_000 + PENDING_CREATE_TTL_MICROS + 1,
                confirm = true,
            )

        assertEquals(listOf("a"), pages.map { it.id })
        assertTrue(kept.isEmpty())
    }

    @Test
    fun `a local publish does not confirm the create`() {
        val (_, kept) =
            retainPendingCreates(
                incoming = listOf(page("a"), created),
                current = listOf(page("a"), created),
                pending = pending,
                now = 2_000,
                confirm = false,
            )

        assertTrue("c" in kept)
    }

    @Test
    fun `the current copy wins over the create-time copy`() {
        val edited = created.copy(body = "edited", token = "t")
        val (pages, _) =
            retainPendingCreates(
                incoming = listOf(page("a")),
                current = listOf(page("a"), edited),
                pending = pending,
                now = 2_000,
            )

        assertEquals("edited", pages.first { it.id == "c" }.body)
        assertEquals("t", pages.first { it.id == "c" }.token)
    }
}
