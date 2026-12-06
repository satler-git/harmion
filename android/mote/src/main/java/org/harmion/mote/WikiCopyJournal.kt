package org.harmion.mote

import android.content.Context
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import org.harmion.sdk.AuthorizationIdentity
import org.json.JSONArray
import org.json.JSONObject

internal class WikiCopyJournal(context: Context) {
    private val application = context.applicationContext
    private val file = DurableJournalFile("mote-wiki-copy-journal", "Wiki copy journal") {
        application.noBackupFilesDir
    }

    fun load(): PendingWikiCopy? = file.load(WikiCopyJournalCodec::read)

    fun write(pending: PendingWikiCopy?) = file.write { WikiCopyJournalCodec.write(pending, it) }
}

internal object WikiCopyJournalCodec {
    fun read(source: InputStream): PendingWikiCopy? {
        val input = DataInputStream(source)
        if (input.readInt() != VERSION) throw IOException("Unknown Wiki copy journal version")
        val size = input.readInt()
        if (size !in 0..MAX_BYTES) throw IOException("Invalid Wiki copy journal size")
        val bytes = ByteArray(size).also(input::readFully)
        if (input.read() != -1) throw IOException("Trailing Wiki copy journal data")
        if (size == 0) return null
        val record = JSONObject(bytes.toString(Charsets.UTF_8))
        val sourceIds = record.getJSONArray("sources").let { ids ->
            List(ids.length()) { ids.getString(it) }
        }
        val pending = PendingWikiCopy(
            identity = AuthorizationIdentity(
                record.getString("cluster"), record.getString("node"), record.getString("client"),
            ),
            contentId = record.getString("id"),
            requestJson = record.getString("request"),
            sourceIds = sourceIds,
            sourceDigests = record.optJSONObject("digests")?.let { obj -> sourceIds.associateWith { obj.getString(it) } }.orEmpty(),
            batch = if (record.has("batch")) record.getString("batch") else null,
            skipped = record.optInt("skipped"),
            created = record.getBoolean("created"),
            archivedCount = record.getInt("archived"),
        )
        if (!contentIdPattern.matches(pending.contentId) ||
            JSONObject(pending.requestJson).getString("content_id") != pending.contentId ||
            sourceIds.isEmpty() || sourceIds.any { !contentIdPattern.matches(it) } ||
            sourceIds.toSet().size != sourceIds.size || pending.archivedCount !in 0..sourceIds.size ||
            (!pending.created && pending.archivedCount != 0)
        ) throw IOException("Invalid Wiki copy journal")
        return pending
    }

    fun write(pending: PendingWikiCopy?, target: OutputStream) {
        val bytes = pending?.let {
            JSONObject()
                .put("cluster", it.identity.clusterId).put("node", it.identity.nodeId).put("client", it.identity.clientId)
                .put("id", it.contentId).put("request", it.requestJson).put("sources", JSONArray(it.sourceIds))
                .apply { if (it.sourceDigests.isNotEmpty()) put("digests", JSONObject(it.sourceDigests)) }
                .apply { it.batch?.let { encoded -> put("batch", encoded) } }
                .put("skipped", it.skipped).put("created", it.created).put("archived", it.archivedCount)
                .toString().toByteArray(Charsets.UTF_8)
        } ?: ByteArray(0)
        if (bytes.size > MAX_BYTES) throw IOException("Wiki copy journal is too large")
        val output = DataOutputStream(target)
        output.writeInt(VERSION)
        output.writeInt(bytes.size)
        output.write(bytes)
    }

    private const val VERSION = 1
    private const val MAX_BYTES = 4 * 1024 * 1024
}
