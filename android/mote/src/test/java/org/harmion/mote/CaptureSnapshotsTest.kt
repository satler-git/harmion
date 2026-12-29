package org.harmion.mote

import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.CachedSubscriptionEvent
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class CaptureSnapshotsTest {
    @Test
    fun distinguishesASavedEmptySnapshotFromNoSnapshot() {
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(
                    CachedSubscriptionEvent.Unavailable,
                    CachedSubscriptionEvent.Snapshot(emptyMap(), 10L, live = false),
                    CachedSubscriptionEvent.Snapshot(emptyMap(), 20L, live = true),
                ),
            ).collect(result::add)
        }
        assertEquals(
            listOf(
                CaptureSnapshot.Unavailable,
                CaptureSnapshot.Saved(emptyList(), 10L),
                CaptureSnapshot.Ready(emptyList(), 20L),
            ),
            result,
        )
    }

    @Test
    fun liveSnapshotReplacesTheSavedProjection() {
        val result = mutableListOf<CaptureSnapshot>()
        val saved = mapOf("a" to view(id = "a", body = "saved"))
        val live = mapOf("b" to view(id = "b", body = "live"))
        runBlocking {
            captureSnapshots(
                flowOf(
                    CachedSubscriptionEvent.Snapshot(saved, 10L, live = false),
                    CachedSubscriptionEvent.Snapshot(live, 20L, live = true),
                ),
            ).collect(result::add)
        }
        assertEquals(listOf("a"), (result[0] as CaptureSnapshot.Saved).items.map { it.id })
        val ready = result[1] as CaptureSnapshot.Ready
        assertEquals(20L, ready.savedAtMicros)
        assertEquals(listOf("b"), ready.items.map { it.id })
    }

    @Test
    fun differentialSnapshotEmitsOnlyChangedAndRemovedCaptures() {
        val a = view(id = "a", body = "one")
        val b = view(id = "b", body = "two")
        val a2 = view(id = "a", body = "one!")
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(
                    CachedSubscriptionEvent.Snapshot(mapOf("a" to a, "b" to b), 10L, live = true),
                    CachedSubscriptionEvent.Changes(
                        changedIds = listOf("a"),
                        removedIds = listOf("b"),
                        items = mapOf("a" to a2),
                        savedAtMicros = 20L,
                        live = true,
                    ),
                ),
            ).collect(result::add)
        }
        val ready = result[0] as CaptureSnapshot.Ready
        assertEquals(listOf("a", "b"), ready.items.map { it.id })
        val changed = result[1] as CaptureSnapshot.Changed
        assertEquals(20L, changed.savedAtMicros)
        assertEquals(listOf("a"), changed.upserted.map { it.id })
        assertEquals("one!", changed.upserted.single().body)
        assertEquals(listOf("b"), changed.removedIds)
    }

    @Test
    fun applyingADifferentialChangeReusesUnchangedCaptureInstances() {
        val oldA = CaptureReadView(view(id = "a", body = "old"), "a").capture()
        val oldB = CaptureReadView(view(id = "b", body = "same"), "b").capture()
        val newA = CaptureReadView(view(id = "a", body = "new"), "a").capture()
        val newC = CaptureReadView(view(id = "c", body = "added"), "c").capture()
        val current = listOf(oldA, oldB)
        val updated = applyCaptureChanges(current, listOf(newA, newC), emptyList())
        assertEquals(listOf("a", "b", "c"), updated.map { it.id })
        assertEquals("new", updated[0].body)
        assertSame(oldB, updated[1])
        assertSame(current, applyCaptureChanges(current, listOf(oldA), emptyList()))
        val removed = applyCaptureChanges(current, emptyList(), listOf("a"))
        assertEquals(listOf("b"), removed.map { it.id })
        assertSame(oldB, removed.single())
    }

    @Test
    fun differentialChangesMatchTheFinalFullSnapshot() {
        val a = view(id = "a", body = "one")
        val b = view(id = "b", body = "two")
        val a2 = view(id = "a", body = "one!")
        val c = view(id = "c", body = "three")
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(
                    CachedSubscriptionEvent.Snapshot(mapOf("a" to a, "b" to b), 10L, live = true),
                    CachedSubscriptionEvent.Changes(
                        changedIds = listOf("a"),
                        removedIds = listOf("b"),
                        items = mapOf("a" to a2),
                        savedAtMicros = 20L,
                        live = true,
                    ),
                    CachedSubscriptionEvent.Changes(
                        changedIds = listOf("c"),
                        removedIds = emptyList(),
                        items = mapOf("c" to c),
                        savedAtMicros = 30L,
                        live = true,
                    ),
                ),
            ).collect(result::add)
        }
        val initial = result[0] as CaptureSnapshot.Ready
        val first = result[1] as CaptureSnapshot.Changed
        val second = result[2] as CaptureSnapshot.Changed
        val incrementally =
            applyCaptureChanges(
                applyCaptureChanges(initial.items, first.upserted, first.removedIds),
                second.upserted,
                second.removedIds,
            )
        val full =
            mutableListOf<CaptureSnapshot>()
                .also { out ->
                    runBlocking {
                        captureSnapshots(
                            flowOf(CachedSubscriptionEvent.Snapshot(mapOf("a" to a2, "c" to c), 30L, live = true)),
                        ).collect(out::add)
                    }
                }
                .single() as CaptureSnapshot.Ready
        assertEquals(full.items, incrementally)
        assertEquals(listOf("a", "c"), incrementally.map { it.id })
        assertEquals(30L, second.savedAtMicros)
    }

    @Test
    fun aResetIsPublishedAsRefetchingWhileTheOldListRemainsVisible() {
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(flowOf(CachedSubscriptionEvent.Refetching)).collect(result::add)
        }
        assertEquals(listOf(CaptureSnapshot.Refetching), result)
    }

    @Test
    fun readsCanonicalScientificTimestampsWithoutCoercingStringsOrFractions() {
        assertEquals(1_795_644_249_000_000L, captureTimestamp(1.795644249e15))
        assertEquals(1_795_644_249_000_000L, captureTimestamp(1_795_644_249_000_000L))
        assertEquals(null, captureTimestamp("1795644249000000"))
        assertEquals(null, captureTimestamp(123.5))
    }

    @Test
    fun readsReplyTargetOpenSessionAndArchiveTimeFromAttributes() {
        val replyTo = "b".repeat(64)
        val view = JSONObject()
            .put("edit_token", "token")
            .put("conflicts", JSONArray())
            .put("deletion_conflict", false)
            .put(
                "content",
                JSONObject()
                    .put("id", "id")
                    .put("body", "返信")
                    .put("kinds", JSONArray(listOf("capture")))
                    .put(
                        "attributes",
                        JSONArray(
                            listOf(
                                JSONObject().put("namespace", "capture").put("key", "reply_to").put("value", replyTo),
                                JSONObject().put("namespace", "capture").put("key", "session_open").put("value", true),
                                JSONObject().put("namespace", "capture").put("key", "archived").put("value", true),
                                JSONObject().put("namespace", "capture").put("key", "archived_at_micros")
                                    .put("value", 1_795_644_250_000_000L),
                            ),
                        ),
                    ),
            )
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(CachedSubscriptionEvent.Snapshot(mapOf("id" to view), 1L, live = true)),
            ).collect(result::add)
        }
        val capture = (result.single() as CaptureSnapshot.Ready).items.single()
        assertEquals(replyTo, capture.replyTo)
        assertTrue(capture.sessionOpen)
        assertTrue(capture.isLong)
        assertTrue(capture.archived)
        assertEquals(1_795_644_250_000_000L, capture.archivedAtMicros)
    }

    @Test
    fun readsSnoozedUntilFromAttributes() {
        val until = 1_795_700_000_000_000L
        val view = view(id = "id", body = "あとで")
        view.getJSONObject("content").put(
            "attributes",
            JSONArray(
                listOf(
                    JSONObject().put("namespace", "capture")
                        .put("key", "snoozed_until_micros").put("value", until),
                ),
            ),
        )
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(CachedSubscriptionEvent.Snapshot(mapOf("id" to view), 1L, live = true)),
            ).collect(result::add)
        }
        val capture = (result.single() as CaptureSnapshot.Ready).items.single()
        assertEquals(until, capture.snoozedUntilMicros)
    }

    @Test
    fun readsConflictFieldsAndDeletionConflict() {
        val view =
            view(id = "id", body = "x").put(
                "conflicts",
                JSONArray(
                    listOf(
                        JSONObject().put("type", "body"),
                        JSONObject().put("type", "kind"),
                        JSONObject().put("type", "attribute")
                            .put("namespace", "capture")
                            .put("key", "pinned"),
                    ),
                ),
            ).put("deletion_conflict", true)
        val result = mutableListOf<CaptureSnapshot>()
        runBlocking {
            captureSnapshots(
                flowOf(CachedSubscriptionEvent.Snapshot(mapOf("id" to view), 1L, live = true)),
            ).collect(result::add)
        }
        val capture = (result.single() as CaptureSnapshot.Ready).items.single()
        assertEquals(setOf("body", "kinds", "capture/pinned"), capture.conflictFields)
        assertTrue(capture.deletionConflict)
        assertTrue(capture.conflicted)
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
