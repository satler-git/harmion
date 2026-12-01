package org.harmion.android.core

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RuntimeSnapshotTest {
    @Test
    fun parsesTheFullStatusView() {
        val snapshot =
            RuntimeSnapshot.fromJson(
                JSONObject(
                    """
                    {
                      "running": true,
                      "cluster_id": "cluster",
                      "node_id": "node",
                      "app_endpoint": "127.0.0.1:4321",
                      "membership": "active",
                      "peers": 2,
                      "sync": {
                        "enabled": true,
                        "permitted": false,
                        "blocked": {"code": "wifi_only", "message": "waiting"},
                        "inflight": ["peer-a", "peer-b"],
                        "retrying": {"peer-c": 2},
                        "unreachable": 1,
                        "last_success_at": 123456789,
                        "last_error": "peer-c failed"
                      },
                      "storage": {"database_bytes": 4096}
                    }
                    """.trimIndent(),
                ),
            )

        assertTrue(snapshot.running)
        assertEquals("cluster", snapshot.clusterId)
        assertEquals("node", snapshot.nodeId)
        assertEquals("127.0.0.1:4321", snapshot.appEndpoint)
        assertEquals("active", snapshot.membership)
        assertEquals(2, snapshot.peers)
        assertTrue(snapshot.syncEnabled)
        assertFalse(snapshot.syncPermitted)
        assertEquals("wifi_only", snapshot.syncBlockedCode)
        assertEquals("waiting", snapshot.syncBlockedMessage)
        assertEquals(listOf("peer-a", "peer-b"), snapshot.inflight)
        assertEquals(1, snapshot.retrying)
        assertEquals(1, snapshot.unreachable)
        assertEquals(123456789L, snapshot.lastSuccessAtMicros)
        assertEquals("peer-c failed", snapshot.lastError)
        assertEquals(4096L, snapshot.databaseBytes)
    }

    @Test
    fun missingSectionsFallBackToQuietDefaults() {
        val snapshot =
            RuntimeSnapshot.fromJson(
                JSONObject(
                    """
                    {
                      "running": false,
                      "membership": "stopped"
                    }
                    """.trimIndent(),
                ),
            )

        assertFalse(snapshot.running)
        assertEquals("stopped", snapshot.membership)
        assertEquals("", snapshot.clusterId)
        assertEquals("", snapshot.nodeId)
        assertEquals("", snapshot.appEndpoint)
        assertEquals(0, snapshot.peers)
        assertFalse(snapshot.syncEnabled)
        // Absent `permitted` means the runtime did not report a block.
        assertTrue(snapshot.syncPermitted)
        assertNull(snapshot.syncBlockedCode)
        assertNull(snapshot.syncBlockedMessage)
        assertTrue(snapshot.inflight.isEmpty())
        assertEquals(0, snapshot.retrying)
        assertEquals(0, snapshot.unreachable)
        assertNull(snapshot.lastSuccessAtMicros)
        assertNull(snapshot.lastError)
        assertEquals(0L, snapshot.databaseBytes)
    }

    @Test
    fun nullAndEmptyFieldsDoNotBecomeStrings() {
        val snapshot =
            RuntimeSnapshot.fromJson(
                JSONObject(
                    """
                    {
                      "running": true,
                      "sync": {
                        "blocked": {"code": "", "message": ""},
                        "last_success_at": null,
                        "last_error": null
                      }
                    }
                    """.trimIndent(),
                ),
            )

        assertNull(snapshot.syncBlockedCode)
        assertNull(snapshot.syncBlockedMessage)
        assertNull(snapshot.lastSuccessAtMicros)
        assertNull(snapshot.lastError)
    }
}
