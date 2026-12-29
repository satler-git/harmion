package org.harmion.mote

import org.harmion.sdk.AuthorizationIdentity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.security.DigestOutputStream
import java.security.MessageDigest

class CaptureJournalTest {
    @Test
    fun roundTripsEmptyOrLocalOnlyDraft() {
        val body = "  Draft 😺\r\n改行\u0000 "
        assertEquals(CaptureDraft(), decode(encode(CaptureDraft())))
        assertEquals(CaptureDraft(body), decode(encode(CaptureDraft(body))))
    }

    @Test
    fun roundTripsReplyTargetWithPendingRequest() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val request = """{ "request_id":"request", "content_id":"content" }"""
        val state = CaptureDraft("reply draft", listOf(PendingCapture(identity, request)), replyTo = "b".repeat(64), photoId = "a".repeat(64))
        assertEquals(state, decode(encode(state)))
    }

    @Test
    fun roundTripsReplyTarget() {
        val body = "返信の本文"
        val replyTo = "a".repeat(64)
        assertEquals(CaptureDraft(body, replyTo = replyTo), decode(encode(CaptureDraft(body, replyTo = replyTo))))
    }

    @Test
    fun roundTripsFrozenRequestAlongsideSeparateDraft() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val request = """{ "request_id":"request", "content_id":"content", "text":"first\n一件目" }"""
        val state = CaptureDraft("next draft", listOf(PendingCapture(identity, request)))

        assertEquals(state, decode(encode(state)))
        assertFalse(state.toString().contains(state.body))
        assertFalse(state.pending.toString().contains(request))
    }

    @Test
    fun rejectsTruncationAndTrailingBytes() {
        val encoded = encode(CaptureDraft("more than empty"))
        for (size in 0 until encoded.size) {
            assertThrows(IOException::class.java) { decode(encoded.copyOf(size)) }
        }
        assertThrows(IOException::class.java) { decode(encoded + 0.toByte()) }
    }

    @Test
    fun rejectsUnsupportedVersionAndOversizedLength() {
        // 6 is not a version this codec writes; the newest one is 5.
        val wrongVersion = encode(CaptureDraft()).also { it[3] = 6 }
        val oversizedBody = encode(CaptureDraft()).also { ByteBuffer.wrap(it).putInt(4, Int.MAX_VALUE) }
        assertThrows(IOException::class.java) { decode(wrongVersion) }
        assertThrows(IOException::class.java) { decode(oversizedBody) }
    }

    @Test
    fun roundTripsQueuedAndInFlightStates() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val queued = PendingCapture(identity, """{"content_id":"${"a".repeat(64)}"}""", PendingSendState.Queued)
        val inFlight = PendingCapture(identity, """{"content_id":"${"b".repeat(64)}"}""", PendingSendState.InFlight)
        val decoded = decode(encode(CaptureDraft(pendings = listOf(queued, inFlight))))
        assertEquals(listOf(PendingSendState.Queued, PendingSendState.InFlight), decoded.pendings.map { it.state })
        assertEquals(listOf(queued, inFlight), decoded.pendings)
    }

    @Test
    fun readsVersionFourPendingAsInFlight() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val pending =
            PendingCapture(identity, """{"content_id":"${"a".repeat(64)}"}""", PendingSendState.InFlight)
        val decoded = decode(encodeVersionFour("draft", listOf(pending)))
        assertEquals(listOf(pending), decoded.pendings)
        assertEquals(PendingSendState.InFlight, decoded.pendings.single().state)
    }

    @Test
    fun duplicateContentIdsInVersionFourAreKeptButIsolatedAsInFlight() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val id = "c".repeat(64)
        val request = """{"content_id":"$id"}"""
        val queuedDuplicate =
            PendingCapture(identity, request, PendingSendState.Queued)
        val second = PendingCapture(identity, request, PendingSendState.Queued)
        val decoded = decode(encodeVersionFour("draft", listOf(queuedDuplicate, second)))
        assertEquals(2, decoded.pendings.size)
        assertTrue(decoded.pendings.all { it.state == PendingSendState.InFlight })
        assertEquals(listOf(id, id), decoded.pendings.map { it.contentId })
    }

    @Test
    fun restoredVersionFourPendingCoexistingWithNodeRowHasUniqueDisplayKeys() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        val id = "d".repeat(64)
        val pending = PendingCapture(identity, """{"content_id":"$id"}""")
        val decoded = decode(encodeVersionFour("", listOf(pending)))
        val queue = restorePendingQueue(decoded.pendings, decoded, 10L)
        val entries =
            buildTimelineEntries(
                captures = listOf(
                    Capture(
                        id = id,
                        body = "node",
                        createdAtMicros = 10L,
                        archived = false,
                        pinned = false,
                        token = "token",
                    ),
                ),
                sending = queue.values.map { PendingRowUi(it.key, it.row, it.pending.state) },
                previews = CapturePreviews(),
                archiveView = ArchiveView.Inbox,
                pinnedOnly = false,
                nowMicros = 100L,
            )
        assertEquals(entries.size, entries.map { it.key }.toSet().size)
        assertEquals(id, entries.single { !it.pending }.key)
        assertTrue(entries.single { it.pending }.needsReview)
        assertTrue(entries.single { it.pending }.key.startsWith(PENDING_CONFLICT_PREFIX))
    }

    @Test
    fun rejectsCorruptionThatStillDecodesAsText() {
        val changedBody = encode(CaptureDraft("body")).also { it[8] = 'B'.code.toByte() }
        assertThrows(IOException::class.java) { decode(changedBody) }
    }

    @Test
    fun refusesToWriteIncompletePendingCapture() {
        val identity = AuthorizationIdentity(clusterId = "cluster", nodeId = "node", clientId = "client")
        assertThrows(IOException::class.java) {
            encode(CaptureDraft(pendings = listOf(PendingCapture(identity.copy(clientId = ""), "{}"))))
        }
        assertThrows(IOException::class.java) {
            encode(CaptureDraft(pendings = listOf(PendingCapture(identity, " "))))
        }
    }

    private fun encode(state: CaptureDraft): ByteArray =
        ByteArrayOutputStream().also { CaptureJournalCodec.write(state, it) }.toByteArray()

    private fun decode(bytes: ByteArray): CaptureDraft = CaptureJournalCodec.read(bytes.inputStream())

    private fun encodeVersionFour(body: String, pendings: List<PendingCapture>): ByteArray {
        val digest = MessageDigest.getInstance("SHA-256")
        val bytes = ByteArrayOutputStream()
        val checksummed = DigestOutputStream(bytes, digest)
        val output = DataOutputStream(checksummed)
        output.writeInt(0x4d4f5404)
        fun writeText(value: String) {
            val encoded = value.toByteArray(Charsets.UTF_8)
            output.writeInt(encoded.size)
            output.write(encoded)
        }
        writeText(body)
        output.writeByte(0)
        output.writeByte(0)
        output.writeInt(pendings.size)
        for (pending in pendings) {
            writeText(pending.identity.clusterId)
            writeText(pending.identity.nodeId)
            writeText(pending.identity.clientId)
            writeText(pending.requestJson)
        }
        checksummed.on(false)
        output.write(digest.digest())
        return bytes.toByteArray()
    }

    @Test
    fun readsVersionOneJournalWithoutReplyTarget() {
        val body = "v1 の下書き"
        assertEquals(CaptureDraft(body), decode(encodeVersionOne(body)))
    }

    private fun encodeVersionOne(body: String): ByteArray {
        val digest = MessageDigest.getInstance("SHA-256")
        val bytes = ByteArrayOutputStream()
        val checksummed = DigestOutputStream(bytes, digest)
        val output = DataOutputStream(checksummed)
        output.writeInt(0x4d4f5401)
        val encoded = body.toByteArray(Charsets.UTF_8)
        output.writeInt(encoded.size)
        output.write(encoded)
        output.writeByte(0)
        checksummed.on(false)
        output.write(digest.digest())
        return bytes.toByteArray()
    }
}
