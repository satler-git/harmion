package org.harmion.mote

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.HarmionException
import org.harmion.sdk.Requests

internal const val CAPTURE_COPY_KIND = "capture-copy"

internal fun Capture.canCopyToWiki(nowMicros: Long): Boolean =
    !isLong && !archived && !isSnoozed(nowMicros) && !conflicted &&
        (body.isNotBlank() || photoId != null)

private val timeLabel = DateTimeFormatter.ofPattern("HH:mm", Locale.ROOT)
internal val contentIdPattern = Regex("[0-9a-fA-F]{64}")

internal fun Capture.wikiSourceDigest(): String {
    val digest = java.security.MessageDigest.getInstance("SHA-256")
    // Photo IDs are fixed-width hex. The separator also distinguishes an absent photo.
    digest.update(photoId.orEmpty().toByteArray(Charsets.UTF_8))
    digest.update(0.toByte())
    return digest.digest(body.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
}

internal fun freezeWikiCopy(
    identity: AuthorizationIdentity,
    captures: List<Capture>,
    date: LocalDate,
    zone: ZoneId,
): PendingWikiCopy {
    val sorted = captures.sortedWith(compareBy(Capture::createdAtMicros, Capture::id))
    val body = sorted.joinToString("\n\n") { capture ->
        require(contentIdPattern.matches(capture.id))
        val time = capture.createdAtMicros?.let {
            Instant.ofEpochSecond(Math.floorDiv(it, 1_000_000L), Math.floorMod(it, 1_000_000L) * 1_000)
                .atZone(zone).format(timeLabel)
        } ?: "時刻不明"
        buildString {
            append("[[id:${capture.id}|$time]]")
            if (capture.body.isNotEmpty()) append(' ').append(capture.body)
            capture.photoId?.let { id ->
                require(contentIdPattern.matches(id))
                append("\n\n![[id:$id]]")
            }
        }
    }
    val id = Requests.randomIdHex()
    val request = boundedRequest(Requests.create(id, listOf(
        Requests.body(body),
        Requests.kind("wiki"),
        Requests.kind(CAPTURE_COPY_KIND),
        Requests.attribute("wiki", "daily-ext-date", date.toString()),
    )))
    return PendingWikiCopy(identity, id, request, sorted.map(Capture::id), sorted.associate { it.id to it.wikiSourceDigest() })
}

internal data class PendingWikiCopy(
    val identity: AuthorizationIdentity,
    val contentId: String,
    val requestJson: String,
    val sourceIds: List<String>,
    val sourceDigests: Map<String, String>,
    val skipped: Int = 0,
    val created: Boolean = false,
    val archivedCount: Int = 0,
    val batch: String? = null,
) {
    override fun toString(): String = "PendingWikiCopy(redacted)"
}

internal interface WikiCopyNode {
    val identity: AuthorizationIdentity
    suspend fun saveWikiBatch(encoded: String, count: Int)
    suspend fun createWikiCopy(requestJson: String)
    suspend fun archiveWikiSource(id: String, digest: String?): Boolean
}

/** The persisted progress always trails the last confirmed node write. */
internal suspend fun finishWikiCopy(
    pending: PendingWikiCopy,
    node: WikiCopyNode,
    persist: suspend (PendingWikiCopy?) -> Unit,
): Int {
    if (pending.identity != node.identity) {
        throw HarmionException("pending_authorization_changed", "pending Wiki copy belongs to another approval")
    }
    pending.batch?.let { encoded ->
        try {
            node.saveWikiBatch(encoded, 1 + pending.sourceIds.size)
        } catch (failure: HarmionException) {
            if (failure.code in setOf("http_400","http_403","http_404","http_409","http_410","http_413")) persist(null)
            throw failure
        }
        persist(null)
        return 0
    }
    var progress = pending
    if (!progress.created) {
        node.createWikiCopy(progress.requestJson)
        progress = progress.copy(created = true)
        persist(progress)
    }
    for (index in progress.archivedCount until progress.sourceIds.size) {
        val id = progress.sourceIds[index]
        val archived = node.archiveWikiSource(id, progress.sourceDigests[id])
        progress = progress.copy(archivedCount = index + 1, skipped = progress.skipped + if (archived) 0 else 1)
        persist(progress)
    }
    persist(null)
    return progress.skipped
}
