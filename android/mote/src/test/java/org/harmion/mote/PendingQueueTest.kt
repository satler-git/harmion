package org.harmion.mote

import java.io.IOException
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.AuthorizationIdentity
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PendingQueueTest {
    private val identity = AuthorizationIdentity("cluster", "node", "client")
    private val otherIdentity = AuthorizationIdentity("cluster", "node", "other-client")
    private val id = "a".repeat(64)
    private val secondId = "b".repeat(64)

    private fun pending(
        contentId: String = id,
        body: String = "本文",
        state: PendingSendState = PendingSendState.Queued,
        owner: AuthorizationIdentity = identity,
    ) = PendingCapture(
        owner,
        captureCreateRequest(contentId, body, open = false),
        state,
    )

    private fun row(
        contentId: String = id,
        body: String = "本文",
        key: String = contentId,
        state: PendingSendState = PendingSendState.Queued,
        check: PendingCheck = PendingCheck.Idle,
    ) = PendingRowUi(
        key = key,
        row = Capture(
            id = contentId,
            body = body,
            createdAtMicros = 10L,
            archived = false,
            pinned = false,
            token = "",
        ),
        state = state,
        check = check,
    )

    private fun nodeCapture(contentId: String = id) =
        Capture(
            id = contentId,
            body = "ノードの本文",
            createdAtMicros = 10L,
            archived = false,
            pinned = false,
            token = "node-token",
        )

    @Test
    fun nodeRowWinsAndDuplicatePendingIsIsolatedWithADedicatedKey() {
        val pending = row(contentId = id, key = id)
        val entries =
            buildTimelineEntries(
                captures = listOf(nodeCapture()),
                sending = listOf(pending),
                previews = CapturePreviews(),
                archiveView = ArchiveView.Inbox,
                pinnedOnly = false,
                nowMicros = 100L,
            )
        assertEquals(2, entries.size)
        assertEquals(2, entries.map { it.key }.toSet().size)
        val node = entries.single { it.key == id }
        assertFalse(node.pending)
        assertEquals("node-token", node.capture.token)
        val conflict = entries.single { it.pending }
        assertTrue(conflict.needsReview)
        assertTrue(conflict.key.startsWith(PENDING_CONFLICT_PREFIX))
        assertEquals(id, conflict.pendingKey)
    }

    @Test
    fun duplicatePendingRowsGetDistinctConflictKeysWithoutDroppingData() {
        val entries =
            buildTimelineEntries(
                captures = emptyList(),
                sending = listOf(row(key = "pending-conflict:$id"), row(key = "pending-conflict:$id#2")),
                previews = CapturePreviews(),
                archiveView = ArchiveView.Inbox,
                pinnedOnly = false,
                nowMicros = 100L,
            )
        assertEquals(2, entries.size)
        assertEquals(2, entries.map { it.key }.toSet().size)
        assertTrue(entries.all { it.needsReview })
    }

    @Test
    fun restoredVersionFourPendingCoexistingWithNodeRowBuildsUniqueKeys() {
        val queue = restorePendingQueue(listOf(pending(state = PendingSendState.InFlight)), CaptureDraft(), 50L)
        assertEquals(1, queue.size)
        val entries =
            buildTimelineEntries(
                captures = listOf(nodeCapture()),
                sending = queue.values.map {
                    PendingRowUi(it.key, it.row, it.pending.state, PendingCheck.Idle)
                },
                previews = CapturePreviews(),
                archiveView = ArchiveView.Inbox,
                pinnedOnly = false,
                nowMicros = 100L,
            )
        assertEquals(entries.size, entries.map { it.key }.toSet().size)
        assertTrue(queue.containsKey(id))
    }

    @Test
    fun onlyQueuedNonDuplicateNonNodePendingAreAutoSent() {
        val entries =
            linkedMapOf(
                "queued" to QueuedCapture("queued", pending(id, state = PendingSendState.Queued), row(id).row),
                "in-flight" to
                    QueuedCapture(
                        "in-flight",
                        pending(secondId, state = PendingSendState.InFlight),
                        row(secondId).row,
                    ),
            )
        val eligible = autoSendCandidates(entries.values, setOf("c".repeat(64)), identity)
        assertEquals(listOf("queued"), eligible.map { it.key })

        // A node row with the same ID blocks auto-send even for a queued entry.
        assertTrue(autoSendCandidates(entries.values, setOf(id), identity).isEmpty())
        // A foreign authorization never sends automatically.
        assertTrue(autoSendCandidates(entries.values, emptySet(), otherIdentity).isEmpty())
    }

    @Test
    fun duplicatePendingContentIdsAreNotAutoSent() {
        val entries =
            linkedMapOf(
                "first" to QueuedCapture("first", pending(state = PendingSendState.Queued), row().row),
                "second" to QueuedCapture("second", pending(state = PendingSendState.Queued), row().row),
            )
        assertTrue(autoSendCandidates(entries.values, emptySet(), identity).isEmpty())
    }

    @Test
    fun durableRemovalClearsTheEntryOnlyAfterTheJournalWriteSucceeds() = runBlocking {
        val entries =
            linkedMapOf(id to QueuedCapture(id, pending(state = PendingSendState.InFlight), row().row))
        var persisted: List<PendingCapture>? = null
        val removed =
            removePendingDurable(entries, id) { pendings ->
                persisted = pendings
            }
        assertTrue(removed)
        assertTrue(entries.isEmpty())
        assertEquals(emptyList<PendingCapture>(), persisted)

        val failing =
            linkedMapOf(id to QueuedCapture(id, pending(state = PendingSendState.InFlight), row().row))
        val failed =
            removePendingDurable(failing, id) {
                throw IOException("disk full")
            }
        assertFalse(failed)
        assertTrue(failing.containsKey(id))
        assertEquals(PendingSendState.InFlight, failing.getValue(id).pending.state)
    }

    @Test
    fun markInFlightPersistsBeforeSendingAndRollsBackOnWriteFailure() = runBlocking {
        val entries =
            linkedMapOf(id to QueuedCapture(id, pending(state = PendingSendState.Queued), row().row))
        var statesOnWrite: List<PendingSendState>? = null
        val marked =
            markPendingInFlight(entries, id) { pendings ->
                statesOnWrite = pendings.map { it.state }
            }
        assertTrue(marked)
        assertEquals(listOf(PendingSendState.InFlight), statesOnWrite)
        assertEquals(PendingSendState.InFlight, entries.getValue(id).pending.state)

        val failing =
            linkedMapOf(id to QueuedCapture(id, pending(state = PendingSendState.Queued), row().row))
        assertFalse(
            markPendingInFlight(failing, id) {
                throw IOException("disk full")
            },
        )
        assertEquals(PendingSendState.Queued, failing.getValue(id).pending.state)
    }

    @Test
    fun cachedNodeRowDoesNotDeletePendingAndOnlyMatchedAdoptionRemovesIt() = runBlocking {
        val entries =
            linkedMapOf(id to QueuedCapture(id, pending(state = PendingSendState.Queued), row().row))
        val nodeIds = setOf(id)
        // Seeing the ID in the snapshot keeps the pending entry and blocks auto-send.
        assertTrue(autoSendCandidates(entries.values, nodeIds, identity).isEmpty())
        assertTrue(entries.containsKey(id))

        // A mismatch or the wrong authorization cannot adopt.
        assertFalse(
            adoptPendingDurable(entries, id, PendingCheck.Mismatch, identity) { error("should not write") },
        )
        assertFalse(
            adoptPendingDurable(entries, id, PendingCheck.Matched, otherIdentity) { error("should not write") },
        )
        assertTrue(entries.containsKey(id))

        // Explicit adoption with a matched fresh get removes it durably.
        var persisted: List<PendingCapture>? = null
        val adopted =
            adoptPendingDurable(entries, id, PendingCheck.Matched, identity) { pendings ->
                persisted = pendings
            }
        assertTrue(adopted)
        assertFalse(entries.containsKey(id))
        assertEquals(emptyList<PendingCapture>(), persisted)
    }

    @Test
    fun freshGetMustMatchEveryFixedCreateValueAndHaveNoConflicts() {
        val pending = pending(contentId = id, body = "本文")
        val matching = viewFor(pending)
        assertTrue(pendingCreateMatches(pending, matching, id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, body = "別の本文"), id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, createdAt = 1L), id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, conflicts = true), id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, deletionConflict = true), id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, kinds = listOf("wiki")), id))
        assertFalse(pendingCreateMatches(pending, viewFor(pending, id = secondId), id))
    }

    private fun viewFor(
        pending: PendingCapture,
        id: String = pending.contentId,
        body: String? = null,
        createdAt: Long? = null,
        conflicts: Boolean = false,
        deletionConflict: Boolean = false,
        kinds: List<String> = listOf("capture"),
    ): JSONObject {
        val expected = checkNotNull(pendingCreateContent(pending))
        val attributes = JSONArray()
        attributes.put(
            JSONObject()
                .put("namespace", "capture")
                .put("key", "created_at_micros")
                .put("value", createdAt ?: expected.createdAtMicros),
        )
        expected.replyTo?.let {
            attributes.put(
                JSONObject().put("namespace", "capture").put("key", "reply_to").put("value", it),
            )
        }
        expected.photoId?.let {
            attributes.put(
                JSONObject().put("namespace", "capture").put("key", "photo_id").put("value", it),
            )
        }
        return JSONObject()
            .put("edit_token", "token")
            .put("conflicts", if (conflicts) JSONArray().put(JSONObject().put("type", "body")) else JSONArray())
            .put("deletion_conflict", deletionConflict)
            .put(
                "content",
                JSONObject()
                    .put("id", id)
                    .put("body", body ?: expected.body)
                    .put("kinds", JSONArray(kinds))
                    .put("attributes", attributes),
            )
    }
}
