package org.harmion.folio

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReconnectReconcileTest {
    private fun page(id: String, body: String, updatedAt: Long) =
        Page(
            id = id,
            title = id,
            body = body,
            kinds = setOf("wiki"),
            updatedAt = updatedAt,
            token = "t-$updatedAt",
        )

    @Test
    fun `a disk snapshot after reconnect reconciles missed changes before the next delta`() =
        runBlocking {
            val old = page("a", "old", 1)
            val flow =
                MutableStateFlow(
                    FolioViewModel.State(
                        status = FolioViewModel.Status.Ready,
                        pages = listOf(old),
                        index = LinkIndex(listOf(old)),
                        live = true,
                    ),
                )
            assertTrue(shouldPublishCachedSnapshot(live = false, stateLive = true, preloaded = false))
            assertTrue(shouldPublishCachedSnapshot(live = false, stateLive = true, preloaded = true))

            // The disk baseline contains X, a change the native cache committed
            // after the UI became live but before it received the update.
            val updated = page("a", "X", 2)
            val x = page("x", "missed", 2)
            var indexBuilds = 0
            flow.mergePageSnapshot(listOf(x, updated), live = false) { pages, previous ->
                indexBuilds += 1
                previous.reconcile(pages)
            }
            val reconciled = flow.value
            assertTrue(reconciled.live)
            assertEquals(FolioViewModel.Status.Ready, reconciled.status)
            assertFalse(reconciled.cached)
            assertEquals("X", reconciled.index.page("a")?.body)
            assertNotNull(reconciled.index.page("x"))
            assertEquals(1, indexBuilds)

            // An identical baseline does not rebuild the link index.
            flow.mergePageSnapshot(listOf(x, updated), live = false) { pages, previous ->
                indexBuilds += 1
                previous.reconcile(pages)
            }
            assertEquals(1, indexBuilds)

            // Changes(Y) arrives relative to the disk baseline; X must stay.
            val y = page("y", "delta", 3)
            val delta = applyPageDelta(flow.value, listOf(y), emptyList(), emptySet())
            assertTrue(delta.changed)
            flow.mergePageSnapshot(delta.pages, live = true) { LinkIndex(it) }
            val final = flow.value
            assertEquals(setOf("a", "x", "y"), final.pages.map { it.id }.toSet())
            assertEquals("X", final.index.page("a")?.body)
            assertNotNull(final.index.page("x"))
            assertNotNull(final.index.page("y"))
        }
}
