package org.harmion.android.core

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SyncReportTest {
    private fun report(vararg errors: String): JSONObject {
        val peers = JSONArray()
        errors.forEach { error -> peers.put(JSONObject().put("error", error)) }
        return JSONObject().put("report", JSONObject().put("peers", peers))
    }

    @Test
    fun countsSuccessAndFailurePerPeer() {
        val outcome = readSyncOutcome(report("", "io"))

        assertEquals(1, outcome.synced)
        assertEquals(0, outcome.unreachable)
        assertEquals(1, outcome.failed)
    }

    @Test
    fun reachabilityFailuresAreNotErrors() {
        val outcome = readSyncOutcome(report("timeout", "transport_error", "capacity", ""))

        assertEquals(1, outcome.synced)
        assertEquals(3, outcome.unreachable)
        assertEquals(0, outcome.failed)
    }

    @Test
    fun membershipSkipsAreNotFailures() {
        val outcome = readSyncOutcome(report("", "membership", ""))

        assertEquals(2, outcome.synced)
        assertEquals(0, outcome.unreachable)
        assertEquals(0, outcome.failed)
    }

    @Test
    fun aMissingReportIsNotSuccessOrFailure() {
        val outcome = readSyncOutcome(JSONObject("""{"ok":true}"""))

        assertEquals(0, outcome.synced)
        assertEquals(0, outcome.unreachable)
        assertEquals(0, outcome.failed)
    }

    @Test
    fun emptyPeerObjectsCountAsSuccessAndMalformedEntriesAreIgnored() {
        val peers = JSONArray().put(JSONObject()).put("not-an-object")
        val outcome = readSyncOutcome(JSONObject().put("report", JSONObject().put("peers", peers)))

        assertEquals(1, outcome.synced)
        assertEquals(0, outcome.unreachable)
        assertEquals(0, outcome.failed)
    }

    @Test
    fun transientCodesAreTheOnesTheWorkerRetries() {
        for (code in listOf("bridge", "io", "start_failed", "unknown_handle", "transport")) {
            assertTrue(code, SyncWorkerPolicy.isTransient(code))
        }
        assertFalse(SyncWorkerPolicy.isTransient("invalid_options"))
        assertFalse(SyncWorkerPolicy.isTransient("membership"))
        assertFalse(SyncWorkerPolicy.isTransient(""))
    }
}
