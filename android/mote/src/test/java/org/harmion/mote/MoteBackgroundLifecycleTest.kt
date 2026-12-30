package org.harmion.mote

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteBackgroundLifecycleTest {
    @Test
    fun `background stops connection and sync polling and foreground reconnects`() = runBlocking {
        val scope = CoroutineScope(Dispatchers.Default)
        try {
            val connection = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
            val syncPoll = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
            val autoReconnect = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }

            val next =
                MoteAppLifecycle.background(
                    connection = MoteConnection.Ready,
                    cancelAutoReconnect = { autoReconnect.cancel() },
                    cancelConnection = { connection.cancel() },
                    cancelSyncPoll = { syncPoll.cancel() },
                )

            assertFalse(connection.isActive)
            assertFalse(syncPoll.isActive)
            assertFalse(autoReconnect.isActive)
            connection.join()
            syncPoll.join()
            autoReconnect.join()
            // Foreground reopens a suspended live connection through the
            // existing bounded reconnect policy.
            assertEquals(MoteConnection.Unavailable, next)
            assertTrue(MoteAppLifecycle.resumesOnForeground(next))
            assertTrue(AutoReconnectPolicy.shouldAttempt(next))
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `background keeps owner approval and already failed states unchanged`() {
        assertEquals(
            MoteConnection.NeedsApproval,
            MoteAppLifecycle.background(
                MoteConnection.NeedsApproval,
                cancelAutoReconnect = {},
                cancelConnection = {},
                cancelSyncPoll = {},
            ),
        )
        assertEquals(
            MoteConnection.Failed,
            MoteAppLifecycle.background(
                MoteConnection.Failed,
                cancelAutoReconnect = {},
                cancelConnection = {},
                cancelSyncPoll = {},
            ),
        )
        assertFalse(MoteAppLifecycle.resumesOnForeground(MoteConnection.NeedsApproval))
    }
}
