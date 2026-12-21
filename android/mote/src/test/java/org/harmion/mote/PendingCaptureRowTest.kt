package org.harmion.mote

import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.Requests
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The row a locally committed create shows before the node confirms it. */
class PendingCaptureRowTest {
    private val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")

    private fun request(
        id: String = "a".repeat(64),
        body: String = "書いた本文",
        replyTo: String? = null,
        photoId: String? = null,
    ): String = captureCreateRequest(
        id,
        body,
        open = false,
        replyTo = replyTo,
        photoId = photoId,
    )

    @Test
    fun `the row carries the values of the frozen request`() {
        val pending = PendingCapture(identity, request(replyTo = "b".repeat(64), photoId = "c".repeat(64)))
        val row = pendingCaptureRow(pending, CaptureDraft(), nowMicros = 7L)

        assertEquals("a".repeat(64), row.id)
        assertEquals("書いた本文", row.body)
        assertEquals("b".repeat(64), row.replyTo)
        assertEquals("c".repeat(64), row.photoId)
        assertFalse(row.archived)
        assertFalse(row.pinned)
        assertTrue(row.token.isEmpty())
    }

    @Test
    fun `the row survives an empty composer after a restart`() {
        // The body is gone from the composer; only the journal record still holds it.
        val pending = PendingCapture(identity, request())
        val row = pendingCaptureRow(pending, CaptureDraft(), nowMicros = 9L)

        assertEquals("書いた本文", row.body)
        // The create time is fixed in the request, so the row keeps its place in the timeline.
        assertTrue(row.createdAtMicros!! > 0L)
    }

    @Test
    fun `an unreadable request still gets a stable row`() {
        val pending = PendingCapture(identity, """{"request_id":"request"}""")
        val row = pendingCaptureRow(pending, CaptureDraft(body = "draft"), nowMicros = 5L)

        assertTrue(row.id.startsWith("pending:"))
        assertEquals("draft", row.body)
        assertEquals(row.id, pendingCaptureRow(pending, CaptureDraft(), nowMicros = 6L).id)
    }

    @Test
    fun `the create request is built without a session`() {
        // Offline submit builds the same request the repository would send.
        val json = captureCreateRequest("d".repeat(64), "本文", open = false)
        val contentId = org.json.JSONObject(json).getString("content_id")
        val fields = org.json.JSONObject(json).getJSONObject("command").getJSONArray("fields")

        assertEquals("d".repeat(64), contentId)
        assertTrue((0 until fields.length()).any { fields.getJSONObject(it).optString("field") == "body" })
        assertTrue(Requests.kind(CAPTURE_KIND)["name"] == "capture")
    }

    @Test
    fun `a queued row takes the newest position in the inbox`() {
        val older = Capture(
            id = "e".repeat(64),
            body = "古い capture",
            createdAtMicros = 1L,
            archived = false,
            pinned = false,
            token = "token",
        )
        val row = pendingCaptureRow(PendingCapture(identity, request()), CaptureDraft(), nowMicros = 100L)

        // The timeline reverses this order, so the queued row sits at the bottom, newest first.
        val inbox = CaptureFilter(ArchiveView.Inbox, pinnedOnly = false, nowMicros = 200L)
            .applyTo(listOf(row, older))
        assertEquals(listOf(older.id, row.id), inbox.map(Capture::id))
        // A queued create is never archived, so it stays out of the archive view.
        assertEquals(
            emptyList<String>(),
            CaptureFilter(ArchiveView.Archived, pinnedOnly = false, nowMicros = 200L)
                .applyTo(listOf(row, older)).map(Capture::id),
        )
    }
}

/** The rows this device projects ahead of the node's echo. */
class CapturePreviewsTest {
    private fun capture(
        id: String = "a".repeat(64),
        archived: Boolean = false,
        pinned: Boolean = false,
        snoozedUntilMicros: Long? = null,
        body: String = "本文",
    ) = Capture(
        id = id,
        body = body,
        createdAtMicros = 1L,
        archived = archived,
        pinned = pinned,
        token = "token",
        snoozedUntilMicros = snoozedUntilMicros,
    )

    @Test
    fun `each write is shown before the node echoes it`() {
        val item = capture()

        assertEquals(true, CapturePreviews(archive = mapOf(item.id to ArchivePreview(true, 1L))).apply(item)?.archived)
        assertEquals(true, CapturePreviews(pin = mapOf(item.id to true)).apply(item)?.pinned)
        assertEquals(5L, CapturePreviews(snooze = mapOf(item.id to 5L)).apply(item)?.snoozedUntilMicros)
        assertEquals("edited", CapturePreviews(body = mapOf(item.id to "edited")).apply(item)?.body)
        assertNull(CapturePreviews(deleted = setOf(item.id)).apply(item))
    }

    @Test
    fun `a cleared snooze is not the same as no projection`() {
        val item = capture(snoozedUntilMicros = 5L)
        assertNull(CapturePreviews(snooze = mapOf(item.id to null)).apply(item)?.snoozedUntilMicros)
        assertEquals(5L, CapturePreviews().apply(item)?.snoozedUntilMicros)
    }

    @Test
    fun `an echo that already shows the value drops the projection`() {
        val item = capture(archived = true, pinned = true)
        val previews = CapturePreviews(
            archive = mapOf(item.id to ArchivePreview(true, 1L)),
            pin = mapOf(item.id to true),
            body = mapOf(item.id to item.body),
        )

        assertTrue(previews.reconcile(listOf(item)).isEmpty)
    }

    @Test
    fun `a slow echo keeps the projection`() {
        val item = capture()
        val previews = CapturePreviews(pin = mapOf(item.id to true))

        assertEquals(previews, previews.reconcile(listOf(item)))
    }

    @Test
    fun `a deleted row keeps its projection until it leaves the snapshot`() {
        val item = capture()
        val previews = CapturePreviews(deleted = setOf(item.id))

        assertEquals(previews, previews.reconcile(listOf(item)))
        assertTrue(previews.reconcile(emptyList()).isEmpty)
    }

    @Test
    fun `a row that is gone from the snapshot keeps a pending write`() {
        // The id may still be missing from a snapshot taken before the create landed.
        val previews = CapturePreviews(archive = mapOf("a".repeat(64) to ArchivePreview(true, 1L)))
        assertEquals(previews, previews.reconcile(emptyList()))
    }
}
