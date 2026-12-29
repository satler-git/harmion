package org.harmion.android.core

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test

class StatusPollingTest {
    private fun snapshot(peers: Int = 0, inflight: String? = null): RuntimeSnapshot {
        val sync =
            JSONObject().put("enabled", true).put("permitted", true).apply {
                if (inflight != null) put("inflight", org.json.JSONArray(listOf(inflight)))
            }
        return RuntimeSnapshot.fromJson(
            JSONObject().put("running", true).put("peers", peers).put("sync", sync),
        )
    }

    @Test
    fun activeSyncPollsAtTheInteractiveInterval() {
        assertEquals(
            StatusPolling.ACTIVE_MILLIS,
            StatusPolling.delayMillis(snapshot(inflight = "peer-a"), NodePhase.RUNNING, 10),
        )
    }

    @Test
    fun anIdleRuntimeBacksOffFromTenToThirtySeconds() {
        val idle = snapshot()
        assertEquals(
            StatusPolling.ACTIVE_MILLIS,
            StatusPolling.delayMillis(idle, NodePhase.STARTING, 0),
        )
        assertEquals(
            StatusPolling.IDLE_MILLIS,
            StatusPolling.delayMillis(idle, NodePhase.RUNNING, 0),
        )
        assertEquals(
            StatusPolling.IDLE_MILLIS,
            StatusPolling.delayMillis(idle, NodePhase.RUNNING, 2),
        )
        assertEquals(
            StatusPolling.IDLE_MAX_MILLIS,
            StatusPolling.delayMillis(idle, NodePhase.RUNNING, 3),
        )
    }

    @Test
    fun widgetDisplayIgnoresUnrelatedSnapshotChanges() {
        val first = snapshot(peers = 2)
        val second = snapshot(peers = 2)
        assertEquals(first.widgetDisplayState(), second.widgetDisplayState())
        assertNotEquals(
            first.widgetDisplayState(),
            snapshot(peers = 3).widgetDisplayState(),
        )
        assertEquals("停止中", (null as RuntimeSnapshot?).widgetDisplayState().status)
    }
}
