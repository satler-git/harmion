package org.harmion.folio

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.AuthorizationIdentity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class PreloadedHandoffTest {
    private class FakePreloaded(val identity: AuthorizationIdentity) : AutoCloseable {
        var closeCount = 0

        override fun close() {
            closeCount++
        }
    }

    private fun identity(client: String) =
        AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = client)

    @Test
    fun `the first connection consumes the preloaded handle and a second connection never sees it`() {
        val identity = identity("client-a")
        val handoff = PreloadedHandoff<FakePreloaded> { it.identity }
        val preloaded = FakePreloaded(identity)
        handoff.hold(preloaded)

        val first = handoff.take(identity)

        assertSame(preloaded, first)
        assertEquals(0, preloaded.closeCount)
        // The first flow closes its copy after it finishes; a later connection
        // must not receive the same handle again.
        first?.close()
        assertNull(handoff.take(identity))
        assertEquals(1, preloaded.closeCount)
    }

    @Test
    fun `a discard before observe closes the unused preloaded handle exactly once`() {
        val identity = identity("client-a")
        val handoff = PreloadedHandoff<FakePreloaded> { it.identity }
        val preloaded = FakePreloaded(identity)
        handoff.hold(preloaded)

        handoff.discard()

        assertEquals(1, preloaded.closeCount)
        assertNull(handoff.take(identity))
        handoff.discard()
        assertEquals(1, preloaded.closeCount)
    }

    @Test
    fun `a changed principal closes the old handle instead of transferring it`() {
        val oldIdentity = identity("old-client")
        val newIdentity = identity("new-client")
        val handoff = PreloadedHandoff<FakePreloaded> { it.identity }
        val preloaded = FakePreloaded(oldIdentity)
        handoff.hold(preloaded)

        assertNull(handoff.take(newIdentity))

        assertEquals(1, preloaded.closeCount)
        assertNull(handoff.take(oldIdentity))
        assertEquals(1, preloaded.closeCount)
    }

    @Test
    fun `replacing an unused preload closes the previous handle`() {
        val identity = identity("client-a")
        val handoff = PreloadedHandoff<FakePreloaded> { it.identity }
        val first = FakePreloaded(identity)
        val second = FakePreloaded(identity)
        handoff.hold(first)

        handoff.hold(second)

        assertEquals(1, first.closeCount)
        assertEquals(0, second.closeCount)
        assertSame(second, handoff.take(identity))
        assertEquals(0, second.closeCount)
    }

    @Test
    fun `a cached-only restore stays connecting and never becomes live or ready`() = runBlocking {
        val saved =
            Page(
                id = "a",
                title = "a",
                body = "cached\n",
                kinds = setOf("wiki"),
                updatedAt = 1L,
                token = "t1",
            )
        val flow =
            MutableStateFlow(
                FolioViewModel.State(
                    status = FolioViewModel.Status.Connecting,
                    cached = true,
                ),
            )

        flow.mergePageSnapshot(listOf(saved), live = false) { LinkIndex(it) }

        assertFalse(flow.value.live)
        assertEquals(FolioViewModel.Status.Connecting, flow.value.status)
        assertTrue(flow.value.cached)
        assertTrue(shouldPublishCachedSnapshot(live = false, stateLive = false, preloaded = false))
        assertFalse(shouldPublishCachedSnapshot(live = false, stateLive = false, preloaded = true))

        flow.mergePageSnapshot(listOf(saved), live = true) { LinkIndex(it) }

        assertTrue(flow.value.live)
        assertEquals(FolioViewModel.Status.Ready, flow.value.status)
        assertFalse(flow.value.cached)
    }
}
