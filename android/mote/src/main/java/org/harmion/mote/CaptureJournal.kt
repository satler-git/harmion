package org.harmion.mote

import android.content.Context
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import org.harmion.sdk.AuthorizationIdentity
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.security.DigestInputStream
import java.security.DigestOutputStream
import java.security.MessageDigest

internal data class CaptureDraft(
    val body: String = "",
    /** Creates this device committed locally, oldest first, still missing a receipt. */
    val pendings: List<PendingCapture> = emptyList(),
    /** Target of the reply being composed; null for an ordinary capture. */
    val replyTo: String? = null,
    val photoId: String? = null,
) {
    /** The oldest create still missing a receipt, or null when the queue is empty. */
    val pending: PendingCapture? get() = pendings.firstOrNull()

    override fun toString(): String = "CaptureDraft(redacted)"
}

internal enum class PendingSendState { Queued, InFlight }

internal data class PendingCapture(
    val identity: AuthorizationIdentity,
    val requestJson: String,
    /** Queued means never handed to the node; InFlight may already have been accepted. */
    val state: PendingSendState = PendingSendState.InFlight,
) {
    /**
     * The Content ID the frozen request creates. It is fixed before the network so a row
     * can be shown at once; an unreadable request reports an empty ID instead of throwing.
     */
    val contentId: String =
        runCatching { org.json.JSONObject(requestJson).getString("content_id") }.getOrDefault("")

    override fun toString(): String = "PendingCapture(redacted)"
}

/** One locally committed create and the row that stands in for it until the node confirms it. */
internal data class QueuedCapture(val key: String, val pending: PendingCapture, val row: Capture)

internal data class PendingCreateContent(
    val body: String?,
    val createdAtMicros: Long?,
    val replyTo: String?,
    val photoId: String?,
)

/** The fixed values of a create request; null when the request has no command fields. */
internal fun pendingCreateContent(pending: PendingCapture): PendingCreateContent? {
    val fields = runCatching {
        org.json.JSONObject(pending.requestJson).optJSONObject("command")?.optJSONArray("fields")
    }.getOrNull() ?: return null
    var body: String? = null
    var createdAt: Long? = null
    var replyTo: String? = null
    var photoId: String? = null
    for (index in 0 until fields.length()) {
        val field = fields.optJSONObject(index) ?: continue
        when (field.optString("field")) {
            "body" -> body = field.optString("text")
            "attribute" -> {
                if (field.optString("namespace") != CAPTURE_NAMESPACE) continue
                when (field.optString("key")) {
                    "created_at_micros" -> createdAt = captureTimestamp(field.opt("value"))
                    "reply_to" -> replyTo = field.optString("value").takeIf { it.isNotBlank() }
                    "photo_id" -> photoId = field.optString("value").takeIf { it.isNotBlank() }
                }
            }
        }
    }
    return PendingCreateContent(body, createdAt, replyTo, photoId)
}

/**
 * The row shown for a create this device committed but the node has not confirmed.
 * Values come from the frozen request, so the row survives a restart with an empty composer.
 */
internal fun pendingCaptureRow(pending: PendingCapture, draft: CaptureDraft, nowMicros: Long): Capture {
    val content = pendingCreateContent(pending)
    return Capture(
        // An unreadable request still gets a stable row so its content is never dropped silently.
        id = pending.contentId.ifEmpty { "pending:" + pending.requestJson.hashCode().toUInt().toString(16) },
        body = content?.body?.takeIf { it.isNotEmpty() } ?: draft.body,
        createdAtMicros = content?.createdAtMicros ?: nowMicros,
        archived = false,
        pinned = false,
        // No edit token exists before the node confirms the create; the row takes no write.
        token = "",
        replyTo = content?.replyTo ?: draft.replyTo,
        photoId = content?.photoId ?: draft.photoId,
    )
}

/** One local draft and the creates it has committed but not confirmed. Callers serialize all access. */
internal class CaptureJournal(context: Context, shared: Boolean = false) {
    private val applicationContext = context.applicationContext
    private val file = DurableJournalFile(if (shared) "mote-share-journal" else "mote-capture-journal", "capture journal") {
        applicationContext.noBackupFilesDir
    }

    fun load(): CaptureDraft = file.load(CaptureJournalCodec::read) ?: CaptureDraft()

    fun write(state: CaptureDraft) = file.write { CaptureJournalCodec.write(state, it) }
}

/** Shared filesystem boundary for journal codecs. Callers serialize access to each file. */
internal class DurableJournalFile(
    private val fileName: String,
    private val label: String,
    private val directory: () -> File?,
) {
    fun <T> load(read: (InputStream) -> T): T? = withDirectory("read") { directory ->
        val path = directory.resolve(fileName)
        val input = try {
            Files.newInputStream(path)
        } catch (error: NoSuchFileException) {
            // A staging file is uncommitted, even on the first write. Do not mistake a
            // missing directory or a dangling journal entry for a new installation.
            if (Files.isDirectory(directory) && Files.notExists(path, LinkOption.NOFOLLOW_LINKS)) {
                return@withDirectory null
            }
            throw error
        }
        input.buffered().use(read)
    }

    fun write(write: (OutputStream) -> Unit): Unit = withDirectory("write") { directory ->
        val staging = directory.resolve("$fileName.new")
        val path = directory.resolve(fileName)
        // AtomicFile.finishWrite can log sync/rename failures instead of reporting them.
        // Only allow a sender to proceed after both file contents and replacement are synced.
        FileOutputStream(staging.toFile()).use { file ->
            val buffer = file.buffered()
            write(buffer)
            buffer.flush()
            file.fd.sync()
        }
        Files.move(staging, path, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        val directoryFd = Os.open(directory.toString(), OsConstants.O_RDONLY, 0)
        try {
            Os.fsync(directoryFd)
        } finally {
            Os.close(directoryFd)
        }
    }

    private inline fun <T> withDirectory(operation: String, block: (Path) -> T): T {
        try {
            val directory = directory() ?: throw IOException()
            return block(directory.toPath())
        } catch (_: IOException) {
            throw IOException("Could not $operation $label")
        } catch (_: ErrnoException) {
            throw IOException("Could not $operation $label")
        } catch (_: SecurityException) {
            throw IOException("Could not $operation $label")
        }
    }
}

/** Private, versioned binary envelope; request JSON is sealed and replayed verbatim. */
internal object CaptureJournalCodec {
    private const val MAGIC_VERSION = 0x4d4f5402 // MOT + version 2 (reply target)
    private const val PHOTO_VERSION = 0x4d4f5403
    private const val QUEUE_VERSION = 0x4d4f5404 // version 4 (a queue of unconfirmed creates)
    private const val STATE_VERSION = 0x4d4f5405 // version 5 (queued / in_flight per pending)
    private const val LEGACY_VERSION = 0x4d4f5401 // version 1 (no reply target)
    // Bound reads of corrupt lengths. The local draft can exceed the network request limit.
    private const val MAX_TEXT_BYTES = 8 * 1024 * 1024
    private const val MAX_ID_BYTES = 4096
    private const val MAX_PENDINGS = 64

    fun write(state: CaptureDraft, target: OutputStream) {
        val digest = MessageDigest.getInstance("SHA-256")
        val checksummed = DigestOutputStream(target, digest)
        val output = DataOutputStream(checksummed)
        output.writeInt(STATE_VERSION)
        output.writeText(state.body, MAX_TEXT_BYTES)
        output.writeOptionalText(state.replyTo)
        output.writeOptionalText(state.photoId)
        if (state.pendings.size > MAX_PENDINGS) malformed()
        output.writeInt(state.pendings.size)
        for (pending in state.pendings) {
            output.writePending(pending)
        }
        checksummed.on(false)
        output.write(digest.digest())
    }

    fun read(source: InputStream): CaptureDraft {
        val digest = MessageDigest.getInstance("SHA-256")
        val checksummed = DigestInputStream(source, digest)
        val input = DataInputStream(checksummed)
        val version = input.readInt()
        if (version != MAGIC_VERSION && version != LEGACY_VERSION && version != PHOTO_VERSION &&
            version != QUEUE_VERSION && version != STATE_VERSION
        ) malformed()
        val body = input.readText(MAX_TEXT_BYTES)
        val replyTo = if (version != LEGACY_VERSION) input.readOptionalText() else null
        val photoId = if (version == PHOTO_VERSION || version == QUEUE_VERSION || version == STATE_VERSION) {
            input.readOptionalText()
        } else {
            null
        }
        val rawPendings = if (version == QUEUE_VERSION || version == STATE_VERSION) {
            val count = input.readInt()
            if (count !in 0..MAX_PENDINGS) malformed()
            List(count) { input.readPending(withState = version == STATE_VERSION) }
        } else {
            when (input.readUnsignedByte()) {
                0 -> emptyList()
                1 -> listOf(input.readPending())
                else -> malformed()
            }
        }
        // Old v4 entries carry no send state, so decode as in_flight (safe side).
        // Duplicate content IDs are kept rather than silently dropped, but forced
        // into in_flight so neither copy can be sent automatically.
        val counts = rawPendings.map { it.contentId }.filter { it.isNotEmpty() }.groupingBy { it }.eachCount()
        val pendings = if (counts.values.any { it > 1 }) {
            rawPendings.map { pending ->
                if ((counts[pending.contentId] ?: 0) > 1) {
                    pending.copy(state = PendingSendState.InFlight)
                } else {
                    pending
                }
            }
        } else {
            rawPendings
        }
        val expected = digest.digest()
        checksummed.on(false)
        val checksum = ByteArray(expected.size).also(input::readFully)
        if (!MessageDigest.isEqual(checksum, expected) || input.read() != -1) malformed()
        return CaptureDraft(body, pendings, replyTo, photoId)
    }

    private fun DataOutputStream.writePending(pending: PendingCapture) {
        writeText(pending.identity.clusterId.nonBlank(), MAX_ID_BYTES)
        writeText(pending.identity.nodeId.nonBlank(), MAX_ID_BYTES)
        writeText(pending.identity.clientId.nonBlank(), MAX_ID_BYTES)
        writeText(pending.requestJson.nonBlank(), MAX_TEXT_BYTES)
        writeByte(if (pending.state == PendingSendState.Queued) 0 else 1)
    }

    private fun DataInputStream.readPending(withState: Boolean = false): PendingCapture {
        val identity =
            AuthorizationIdentity(
                readText(MAX_ID_BYTES).nonBlank(),
                readText(MAX_ID_BYTES).nonBlank(),
                readText(MAX_ID_BYTES).nonBlank(),
            )
        val request = readText(MAX_TEXT_BYTES).nonBlank()
        val state =
            if (withState) {
                when (readUnsignedByte()) {
                    0 -> PendingSendState.Queued
                    1 -> PendingSendState.InFlight
                    else -> malformed()
                }
            } else {
                PendingSendState.InFlight
            }
        return PendingCapture(identity, request, state)
    }

    private fun DataOutputStream.writeOptionalText(value: String?) {
        writeByte(if (value == null) 0 else 1)
        if (value != null) writeText(value.nonBlank(), MAX_ID_BYTES)
    }

    private fun DataInputStream.readOptionalText(): String? = when (readUnsignedByte()) {
        0 -> null
        1 -> readText(MAX_ID_BYTES).nonBlank()
        else -> malformed()
    }

    private fun DataOutputStream.writeText(value: String, maxBytes: Int) {
        if (value.length > maxBytes) malformed()
        val buffer = Charsets.UTF_8.newEncoder().encode(CharBuffer.wrap(value))
        if (buffer.remaining() > maxBytes) malformed()
        val bytes = ByteArray(buffer.remaining()).also { buffer.get(it) }
        writeInt(bytes.size)
        write(bytes)
    }

    private fun DataInputStream.readText(maxBytes: Int): String {
        val length = readInt()
        if (length !in 0..maxBytes) malformed()
        val bytes = ByteArray(length).also(::readFully)
        return Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString()
    }

    private fun String.nonBlank(): String = if (isBlank()) malformed() else this

    private fun malformed(): Nothing = throw IOException("Malformed capture journal")
}
