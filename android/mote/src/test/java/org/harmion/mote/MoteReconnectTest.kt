package org.harmion.mote

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.CachedSubscriptionEvent
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteReconnectTest {
    @Test
    fun `a disk snapshot after reconnect reconciles missed changes before the next delta`() =
        runBlocking {
            val state =
                MoteUiState(
                    connection = MoteConnection.Ready,
                    captures = captureItems(mapOf("a" to view("a", "old"))),
                    snapshotLoaded = true,
                )
            val events = mutableListOf<CaptureSnapshot>()
            captureSnapshots(
                flowOf(
                    CachedSubscriptionEvent.Snapshot(
                        mapOf("a" to view("a", "X"), "x" to view("x", "missed")),
                        10L,
                        live = false,
                    ),
                    CachedSubscriptionEvent.Changes(
                        changedIds = listOf("y"),
                        removedIds = emptyList(),
                        items = mapOf("y" to view("y", "delta")),
                        savedAtMicros = 20L,
                        live = true,
                    ),
                ),
            ).collect(events::add)

            val saved = events.filterIsInstance<CaptureSnapshot.Saved>().single()
            val afterSaved = reconcileSavedCaptures(state, saved)
            assertEquals(MoteConnection.Ready, afterSaved.connection)
            assertTrue(afterSaved.snapshotLoaded)
            assertFalse(afterSaved.cacheLoaded)
            assertEquals(setOf("a", "x"), afterSaved.captures.map { it.id }.toSet())
            assertEquals("X", afterSaved.captures.first { it.id == "a" }.body)

            val changed = events.filterIsInstance<CaptureSnapshot.Changed>().single()
            val final = handleCaptureChanged(afterSaved, changed, null) ?: error("missing change")
            assertEquals(MoteConnection.Ready, final.connection)
            assertEquals(setOf("a", "x", "y"), final.captures.map { it.id }.toSet())
            assertEquals("X", final.captures.first { it.id == "a" }.body)
        }

    @Test
    fun `an unchanged changed snapshot disarms the watchdog and keeps ready`() = runBlocking {
        val capture = CaptureReadView(view("a", "same"), "a").capture()
        val state =
            MoteUiState(
                connection = MoteConnection.Ready,
                captures = listOf(capture),
                snapshotLoaded = true,
            )
        val armed = CompletableDeferred<Long>()
        val gate = CompletableDeferred<Unit>()
        var timedOut = false
        val watchdog =
            MoteWatchdog(
                wait = { millis ->
                    armed.complete(millis)
                    gate.await()
                },
                onTimeout = { timedOut = true },
            )
        val scope = CoroutineScope(Dispatchers.Default)
        try {
            watchdog.arm(scope)
            assertEquals(WATCHDOG_TIMEOUT_MILLIS, armed.await())
            val snapshot =
                CaptureSnapshot.Changed(
                    upserted = listOf(capture),
                    removedIds = emptyList(),
                    savedAtMicros = 20L,
                )

            val next = handleCaptureChanged(state, snapshot, watchdog)

            assertNull(next)
            gate.complete(Unit)
            delay(50)
            assertFalse(timedOut)
            assertEquals(MoteConnection.Ready, state.connection)
        } finally {
            scope.cancel()
        }
    }

    private fun view(id: String, body: String): JSONObject =
        JSONObject()
            .put("edit_token", "token")
            .put("conflicts", JSONArray())
            .put("deletion_conflict", false)
            .put(
                "content",
                JSONObject()
                    .put("id", id)
                    .put("body", body)
                    .put("kinds", JSONArray(listOf("capture")))
                    .put("attributes", JSONArray()),
            )
}
