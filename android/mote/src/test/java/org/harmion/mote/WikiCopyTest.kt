package org.harmion.mote

import java.io.ByteArrayOutputStream
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.HarmionException
import org.harmion.sdk.ResolvedSettings
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class WikiCopyTest {
    private val identity = AuthorizationIdentity("cluster", "node", "client")
    private val date = LocalDate.parse("2026-12-03")
    private val zone = ZoneId.of("Asia/Tokyo")
    private val text = capture('1', "本文", "2026-12-04T05:32:00Z")
    private val photo = capture('2', "", "2026-12-04T05:33:00Z").copy(photoId = "a".repeat(64))

    @Test
    fun freezesOneCreateWithChronologicalTextAndTheExistingPhotoReference() {
        val pending = freezeWikiCopy(identity, listOf(photo, text), date, zone)
        val request = JSONObject(pending.requestJson)
        val command = request.getJSONObject("command")
        val fields = command.getJSONArray("fields")
        assertEquals(pending.contentId, request.getString("content_id"))
        assertEquals("create", command.getString("type"))
        assertEquals(listOf(text.id, photo.id), pending.sourceIds)
        assertEquals(
            "[[id:${text.id}|14:32]] 本文\n\n[[id:${photo.id}|14:33]]\n\n![[id:${photo.photoId}]]",
            fields.getJSONObject(0).getString("text"),
        )
        assertEquals("wiki", fields.getJSONObject(1).getString("name"))
        assertEquals("capture-copy", fields.getJSONObject(2).getString("name"))
        val dateField = fields.getJSONObject(3)
        assertEquals("wiki", dateField.getString("namespace"))
        assertEquals("daily-ext-date", dateField.getString("key"))
        assertEquals("2026-12-03", dateField.getString("value"))
        assertTrue(photo.canCopyToWiki(Long.MAX_VALUE))
        assertEquals(pending, writeAndRead(pending))
    }

    @Test
    fun timeLabelsUseTheConfiguredTimezoneNotTheDeviceZone() {
        val losAngeles =
            freezeWikiCopy(
                identity,
                listOf(text),
                date,
                ResolvedSettings(timezone = "America/Los_Angeles").resolveTimezone(),
            )
        val losAngelesFields = JSONObject(losAngeles.requestJson).getJSONObject("command").getJSONArray("fields")
        assertEquals(
            "[[id:${text.id}|21:32]] 本文",
            losAngelesFields.getJSONObject(0).getString("text"),
        )

        val utc =
            freezeWikiCopy(
                identity,
                listOf(text),
                date,
                ResolvedSettings(timezone = "UTC").resolveTimezone(),
            )
        val utcFields = JSONObject(utc.requestJson).getJSONObject("command").getJSONArray("fields")
        assertEquals(
            "[[id:${text.id}|05:32]] 本文",
            utcFields.getJSONObject(0).getString("text"),
        )
    }

    @Test
    fun rejectionLeavesAllSourcesInInbox() {
        var journal = freezeWikiCopy(identity, listOf(text, photo), date, zone)
        val frozen = journal
        val node = FakeNode().apply { failCreateBeforeCommit = true }
        assertThrows(HarmionException::class.java) {
            runBlocking { finishWikiCopy(journal, node) { journal = checkNotNull(writeAndRead(it)) } }
        }
        assertEquals(frozen, journal)
        assertTrue(node.archived.isEmpty())
        assertTrue(node.created.isEmpty())
    }

    @Test
    fun reloadReplaysOneCreateAndContinuesAfterLastRecordedArchive() {
        val frozen = freezeWikiCopy(identity, listOf(text, photo), date, zone)
        var journal: PendingWikiCopy? = writeAndRead(frozen)
        val node = FakeNode().apply { loseCreateReceipt = true }
        suspend fun resume() = finishWikiCopy(checkNotNull(journal), node) { journal = writeAndRead(it) }

        assertThrows(HarmionException::class.java) { runBlocking { resume() } }
        assertEquals(frozen, journal)
        assertTrue(node.archived.isEmpty())

        node.loseCreateReceipt = false
        node.loseArchiveReceipt = photo.id
        assertThrows(HarmionException::class.java) { runBlocking { resume() } }
        assertEquals(frozen.copy(created = true, archivedCount = 1), journal)

        node.loseArchiveReceipt = null
        runBlocking { resume() }
        assertEquals(listOf(frozen.requestJson, frozen.requestJson), node.creates)
        assertEquals(setOf(frozen.contentId), node.created)
        assertEquals(listOf(text.id, photo.id, photo.id), node.archiveCalls)
        assertEquals(setOf(text.id, photo.id), node.archived)
        assertNull(journal)
    }

    @Test
    fun changedPhotoStaysInInboxWhileOtherArchivesComplete() = runBlocking {
        val copy = freezeWikiCopy(identity, listOf(text, photo), date, zone)
        assertTrue(photo.copy(photoId = "b".repeat(64)).wikiSourceDigest() != copy.sourceDigests[photo.id])
        val node = FakeNode().apply { current[photo.id] = photo.copy(photoId = null) }
        assertEquals(1, finishWikiCopy(copy, node) { writeAndRead(it) })
        assertEquals(setOf(text.id), node.archived)
    }

    @Test
    fun frozenBatchResumesInOneWrite() = runBlocking {
        val pending = freezeWikiCopy(identity, listOf(text,photo),date,zone).copy(batch="encoded")
        val node = FakeNode()
        var journal = writeAndRead(pending)
        finishWikiCopy(checkNotNull(journal),node) { journal = writeAndRead(it) }
        assertEquals(listOf("encoded" to 3),node.batchCalls)
        assertTrue(node.creates.isEmpty() && node.archiveCalls.isEmpty())
        assertNull(journal)
    }

    @Test
    fun committedBatchResumeClearsTheJournalWithoutReplaying() = runBlocking {
        val pending = freezeWikiCopy(identity, listOf(text, photo), date, zone).copy(batch = "encoded")
        val node = FakeNode().apply { resume = WikiBatchResume.Completed }
        var journal: PendingWikiCopy? = writeAndRead(pending)
        finishWikiCopy(checkNotNull(journal), node) { journal = writeAndRead(it) }
        assertTrue(node.batchCalls.isEmpty())
        assertTrue(node.creates.isEmpty() && node.archiveCalls.isEmpty())
        assertNull(journal)
    }

    @Test
    fun staleBatchFallsBackToFreshPerSourceArchives() = runBlocking {
        val pending = freezeWikiCopy(identity, listOf(text, photo), date, zone).copy(batch = "encoded")
        val node = FakeNode().apply { resume = WikiBatchResume.Fallback }
        var journal: PendingWikiCopy? = writeAndRead(pending)
        finishWikiCopy(checkNotNull(journal), node) { journal = writeAndRead(it) }
        assertTrue(node.batchCalls.isEmpty())
        assertEquals(1, node.created.size)
        assertEquals(setOf(text.id, photo.id), node.archived)
        assertNull(journal)
    }

    @Test
    fun rebuiltBatchIsPersistedBeforeSending() = runBlocking {
        val pending = freezeWikiCopy(identity, listOf(text, photo), date, zone).copy(batch = "old")
        val node = FakeNode().apply { resume = WikiBatchResume.Send("rebuilt") }
        var journal: PendingWikiCopy? = writeAndRead(pending)
        val seen = mutableListOf<String>()
        finishWikiCopy(checkNotNull(journal), node) {
            if (it != null) seen += it.batch.orEmpty()
            journal = writeAndRead(it)
        }
        assertEquals(listOf("rebuilt"), seen)
        assertEquals(listOf("rebuilt" to 3), node.batchCalls)
        assertNull(journal)
    }

    @Test
    fun initialContinuousSendUsesPreparedBatchWithoutResumingOrRegettingSources() = runBlocking {
        val reads = mutableListOf<String>()
        val pending =
            preparePendingWikiCopy(
                identity = identity,
                captures = listOf(text, photo),
                date = date,
                zone = zone,
                supportsBatch = { true },
                readCurrent = { id ->
                    reads += id
                    CaptureReadView(viewFor(id), id)
                },
                encodeBatch = { requests -> "batch:${requests.size}" },
                nowMicros = { 1L },
            )
        assertEquals(listOf(text.id, photo.id), reads)
        assertEquals("batch:3", pending.batch)

        val node = FakeNode()
        var journal: PendingWikiCopy? = writeAndRead(pending)
        finishWikiCopy(checkNotNull(journal), node, freshBatch = true) { journal = writeAndRead(it) }
        assertEquals(listOf(text.id, photo.id), reads)
        assertEquals(0, node.resumeCalls)
        assertEquals(listOf("batch:3" to 3), node.batchCalls)
        assertNull(journal)
    }

    @Test
    fun resumedBatchStillVerifiesThroughResumeWikiBatch() = runBlocking {
        val pending = freezeWikiCopy(identity, listOf(text, photo), date, zone).copy(batch = "encoded")
        val node = FakeNode()
        var journal: PendingWikiCopy? = writeAndRead(pending)
        finishWikiCopy(checkNotNull(journal), node) { journal = writeAndRead(it) }
        assertEquals(1, node.resumeCalls)
        assertEquals(listOf("encoded" to 3), node.batchCalls)
        assertNull(journal)
    }

    private fun capture(id: Char, body: String, at: String) = Capture(
        id = id.toString().repeat(64),
        body = body,
        createdAtMicros = Instant.parse(at).toEpochMilli() * 1_000,
        archived = false,
        pinned = false,
        token = "token",
    )

    private fun writeAndRead(pending: PendingWikiCopy?): PendingWikiCopy? {
        val bytes = ByteArrayOutputStream()
        WikiCopyJournalCodec.write(pending, bytes)
        return WikiCopyJournalCodec.read(bytes.toByteArray().inputStream())
    }

    private fun viewFor(id: String): JSONObject {
        val source = if (id == text.id) text else photo
        val attributes = org.json.JSONArray()
        source.photoId?.let {
            attributes.put(
                JSONObject().put("namespace", "capture").put("key", "photo_id").put("value", it),
            )
        }
        return JSONObject()
            .put("edit_token", "token")
            .put("conflicts", org.json.JSONArray())
            .put("deletion_conflict", false)
            .put(
                "content",
                JSONObject()
                    .put("id", id)
                    .put("body", source.body)
                    .put("kinds", org.json.JSONArray(listOf("capture")))
                    .put("attributes", attributes),
            )
    }

    private inner class FakeNode : WikiCopyNode {
        override val identity = this@WikiCopyTest.identity
        var failCreateBeforeCommit = false
        var loseCreateReceipt = false
        var loseArchiveReceipt: String? = null
        var resume: WikiBatchResume? = null
        var resumeCalls = 0
        val current = mutableMapOf(text.id to text, photo.id to photo)
        val creates = mutableListOf<String>()
        val created = mutableSetOf<String>()
        val archiveCalls = mutableListOf<String>()
        val archived = mutableSetOf<String>()

        override suspend fun saveWikiBatch(encoded: String, count: Int) { batchCalls += encoded to count }
        val batchCalls = mutableListOf<Pair<String,Int>>()

        override suspend fun resumeWikiBatch(pending: PendingWikiCopy): WikiBatchResume {
            resumeCalls++
            return resume ?: pending.batch?.let { WikiBatchResume.Send(it) } ?: WikiBatchResume.Fallback
        }

        override suspend fun createWikiCopy(requestJson: String) {
            creates.add(requestJson)
            if (failCreateBeforeCommit) throw HarmionException("http_403", "save rejected")
            created.add(JSONObject(requestJson).getString("content_id"))
            if (loseCreateReceipt) throw HarmionException("transport", "create response lost")
        }

        override suspend fun archiveWikiSource(id: String, digest: String?): Boolean {
            archiveCalls.add(id)
            if (current.getValue(id).wikiSourceDigest() != digest) return false
            archived.add(id)
            if (loseArchiveReceipt == id) throw HarmionException("transport", "archive response lost")
            return true
        }
    }
}
