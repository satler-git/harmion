package org.harmion.folio

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkIndexLifecycleTest {
    private fun page(id: String, title: String = id.uppercase(), body: String = "", updatedAt: Long = 0) =
        Page(id = id, title = title, body = body, kinds = setOf("wiki"), updatedAt = updatedAt)

    private val source = page("source", "Source", "[[id:target]]")
    private val target = page("target", "Target", "")

    @Test
    fun `closing an index releases the native handle only after in-flight readers finish`() {
        val index = LinkIndex(listOf(source, target))
        assertFalse(index.isClosed)
        assertFalse(index.isGraphReleased)

        // A render thread or a background derivation has leased the graph.
        assertTrue(index.retainGraphForTest())
        index.close()
        assertTrue(index.isClosed)
        assertFalse(index.isGraphReleased)
        // The retained reader can still use the handle.
        assertEquals(listOf("source"), index.backlinks("target").map { it.id })
        assertFalse(index.isGraphReleased)

        index.releaseGraphForTest()
        assertTrue(index.isGraphReleased)

        // Use-after-close falls back to in-memory data instead of crashing.
        assertTrue(index.linksOf("source").isEmpty())
        assertTrue(index.backlinks("target").isEmpty())
        assertNull(index.resolve("Target"))
        assertTrue(index.related("source").isEmpty())
        assertEquals(0, index.titleCount("Target"))
        assertTrue(index.candidates("Target").isEmpty())
        // The immutable page map stays readable.
        assertEquals(2, index.pageCount)
        assertEquals("Source", index.page("source")?.title)
        // Closing twice is harmless.
        index.close()
    }

    @Test
    fun `replacing the state releases the superseded graph`() {
        val initial = LinkIndex(listOf(source, target))
        val next = initial.reconcile(listOf(source.copy(body = ""), target))
        val flow =
            MutableStateFlow(
                FolioViewModel.State(
                    pages = listOf(source, target),
                    index = initial,
                ),
            )
        flow.publishState(flow.value.copy(pages = listOf(source.copy(body = ""), target), index = next))

        assertTrue(initial.isClosed)
        assertTrue(initial.isGraphReleased)
        assertFalse(next.isGraphReleased)
        assertTrue(next.linksOf("source").isEmpty())
        next.close()
        assertTrue(next.isGraphReleased)
    }

    @Test
    fun `reconcile sharing the graph keeps it alive until both owners close`() {
        val island = page("island", "Island", "")
        val old = LinkIndex(listOf(source, target, island))
        // Updating an unlinked page changes only the in-memory metadata, so
        // the reconciled index shares the native graph lease.
        val shared = old.reconcile(listOf(source, target, island.copy(updatedAt = 5)))
        old.close()
        assertFalse(old.isGraphReleased)
        assertEquals(listOf("source"), shared.backlinks("target").map { it.id })
        shared.close()
        assertTrue(old.isGraphReleased)
    }

    @Test
    fun `clearCachedPages and ViewModel disposal release the old index`() {
        val cached = LinkIndex(listOf(source, target))
        val flow =
            MutableStateFlow(
                FolioViewModel.State(
                    pages = listOf(source, target),
                    index = cached,
                    cached = true,
                ),
            )
        flow.publishState(clearedPagesState(flow.value))
        assertTrue(cached.isClosed)
        assertTrue(cached.isGraphReleased)
        assertTrue(flow.value.pages.isEmpty())

        val current = flow.value.index
        flow.closeStateIndex()
        assertTrue(current.isClosed)
        assertTrue(current.isGraphReleased)
    }

    @Test
    fun `concurrent readers never touch a released native handle`() {
        val pool = Executors.newFixedThreadPool(5)
        val failure = AtomicReference<Throwable?>(null)
        try {
            repeat(20) {
                val index = LinkIndex(listOf(source, target, page("leaf", "Leaf", "[[id:target]]")))
                val started = CountDownLatch(4)
                val workers =
                    List(4) {
                        pool.submit {
                            started.countDown()
                            try {
                                repeat(200) {
                                    index.linksOf("source")
                                    index.backlinks("target")
                                    index.resolve("Target")
                                    index.related("source")
                                    index.linkTotal("source")
                                    index.titleCount("Target")
                                }
                            } catch (error: Throwable) {
                                failure.compareAndSet(null, error)
                            }
                        }
                    }
                started.await(2, TimeUnit.SECONDS)
                index.close()
                assertTrue(index.isClosed)
                workers.forEach { it.get(2, TimeUnit.SECONDS) }
                assertTrue(index.isGraphReleased)
            }
        } finally {
            pool.shutdownNow()
        }
        assertNull("use-after-close failure: ${failure.get()}", failure.get())
    }
}
