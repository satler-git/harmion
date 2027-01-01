package org.harmion.mote

import java.time.LocalDate
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.CachedSubscriptionEvent
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.PreloadedSubscription
import org.harmion.sdk.Requests
import org.harmion.sdk.ResolvedSettings
import org.json.JSONObject

internal const val CAPTURE_KIND = "capture"
internal const val CAPTURE_NAMESPACE = "capture"
private const val SEARCH_PAGE = 32
private const val MAX_SEARCH_HITS = 20_000
private const val CREATED_AT = "created_at_micros"
private const val ARCHIVED = "archived"
private const val ARCHIVED_AT = "archived_at_micros"
private const val PINNED = "pinned"
private const val SNOOZED_UNTIL = "snoozed_until_micros"
private const val SESSION_OPEN = "session_open"
private const val REPLY_TO = "reply_to"

internal sealed interface CaptureSnapshot {
    /** The last complete snapshot restored from the SDK cache. */
    data class Saved(val items: List<Capture>, val savedAtMicros: Long) : CaptureSnapshot

    /** A complete snapshot received from the node. */
    data class Ready(val items: List<Capture>, val savedAtMicros: Long) : CaptureSnapshot

    /** Only the captures changed or removed since the previous snapshot. */
    data class Changed(
        val upserted: List<Capture>,
        val removedIds: List<String>,
        val savedAtMicros: Long,
    ) : CaptureSnapshot

    /** No complete snapshot exists for this authorization and condition. */
    data object Unavailable : CaptureSnapshot

    /** The node reset the subscription; the previous list stays visible but is not live. */
    data object Refetching : CaptureSnapshot
}

internal fun captureCondition(): JSONObject = Requests.kindIs(CAPTURE_KIND)

/** The node is authoritative; only the local draft and its frozen create request live in Mote. */
internal class CaptureRepository(
    private val session: HarmionSession,
    override val identity: AuthorizationIdentity,
    /** Serializes node calls with session close and the writes that share this session. */
    private val sessionUse: Mutex,
    private val preloaded: PreloadedSubscription? = null,
) : LongCaptureNode, WikiCopyNode {
    fun observe(): Flow<CaptureSnapshot> =
        captureSnapshots(session.observeCached(captureCondition(), identity, preloaded))

    fun closePreloaded() {
        preloaded?.close()
    }

    fun prepareCreate(body: String, replyTo: String? = null, photoId: String? = null): PendingCapture {
        require(body.isNotBlank() || photoId != null)
        return PendingCapture(
            identity,
            captureCreateRequest(Requests.randomIdHex(), body, open = false, replyTo = replyTo, photoId = photoId),
        )
    }

    /** A pause-free nudge for the node scheduler; the node still applies its own policy. */
    suspend fun requestSync() = session.requestSync()

    /** Reads every `harmion-settings` Content; missing or forbidden reads return defaults. */
    suspend fun readSettings(): ResolvedSettings =
        readMoteSettings { session.queryAll(settingsCondition(), identity) }

    /**
     * Live search against the node's Search API. Only the body is searched; the current
     * archive view and pin filter are pushed into the Query condition. Fetches the fixed
     * result set only for this request; no local index is kept.
     *
     * [onPage] reports the hits after every page, so the first results can be shown while
     * the rest is still arriving. The session lock covers one node call at a time, never
     * the whole result set, so a broad search cannot hold up a write.
     */
    suspend fun search(
        query: String,
        view: ArchiveView,
        pinnedOnly: Boolean,
        onPage: suspend (List<CaptureSearchHit>) -> Unit,
    ) {
        val fields = listOf(Requests.searchBody())
        var hits = mutableListOf<CaptureSearchHit>()
        val seen = mutableSetOf<String>()
        var restarted = false
        var condition = captureSearchCondition(view, pinnedOnly, nowMicros())
        var page = sessionUse.withLock { session.search(query, fields, condition, SEARCH_PAGE) }
        while (true) {
            currentCoroutineContext().ensureActive()
            mergeSearchHits(hits, seen, parseSearchHits(page.items))
            if (hits.size > MAX_SEARCH_HITS) {
                throw HarmionException("search_too_many", "too many search results")
            }
            onPage(hits.toList())
            val next = page.next ?: return
            page = sessionUse.withLock {
                try {
                    session.searchNext(next, SEARCH_PAGE)
                } catch (error: HarmionException) {
                    // A cursor expires after five minutes; restart the fixed search once.
                    if (error.code == "http_410" && !restarted) {
                        restarted = true
                        hits = mutableListOf()
                        seen.clear()
                        condition = captureSearchCondition(view, pinnedOnly, nowMicros())
                        session.search(query, fields, condition, SEARCH_PAGE)
                    } else {
                        throw error
                    }
                }
            }
        }
    }

    suspend fun syncStatus(): NodeStatus =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { session.status() }

    /** Always reuse the exact payload and authorization identity, even on manual retry. */
    suspend fun create(pending: PendingCapture, descriptor: String? = null): String {
        if (pending.identity != identity) {
            throw HarmionException("pending_authorization_changed", "pending capture belongs to another approval")
        }
        // A null view is allowed on success. The receipt, not the view or peer sync, confirms the save.
        val result = if (descriptor == null) session.save(pending.requestJson, pending.identity) else {
            session.saveOriginals(pending.requestJson, listOf(descriptor), identity)
        }
        check(result.updateId.isNotBlank()) { "missing save receipt" }
        return JSONObject(pending.requestJson).getString("content_id")
    }

    suspend fun preparePhoto(photo: StagedPhoto) = session.prepareOriginal(photo.id, photo.name, photo.media, photo.bytes, identity)

    suspend fun photo(id: String): ByteArray? {
        val attrs = session.get(id, identity).getJSONObject("content").getJSONArray("attributes")
        for (index in 0 until attrs.length()) {
            val attr = attrs.getJSONObject(index)
            if (attr.optString("namespace") == "attachment" && attr.optString("key") == "size") {
                val size = attr.optLong("value", -1)
                if (size in 1..MAX_PHOTO.toLong()) return session.readOriginal(id, size.toInt(), identity)
            }
        }
        return null
    }

    suspend fun prepareWikiCopy(
        captures: List<Capture>,
        date: LocalDate,
        settings: ResolvedSettings,
    ): PendingWikiCopy {
        return preparePendingWikiCopy(
            identity = identity,
            captures = captures,
            date = date,
            zone = settings.resolveTimezone(),
            supportsBatch = { session.supportsSaveBatch(identity) },
            readCurrent = { id -> currentView(id) },
            encodeBatch = { requests -> session.prepareBatch(requests) },
        )
    }

    override suspend fun saveWikiBatch(encoded: String, count: Int) { session.saveBatch(encoded, count, identity) }

    override suspend fun resumeWikiBatch(pending: PendingWikiCopy): WikiBatchResume {
        val copied =
            try {
                session.get(pending.contentId, identity)
                true
            } catch (error: HarmionException) {
                if (error.code == "http_404" || error.code == "not_found") false else throw error
            }
        if (copied) return WikiBatchResume.Completed
        // The batch never committed (its create content is absent). Rebuild it
        // from fresh source views so it cannot send a token captured before a
        // restart or another device's update.
        val now = nowMicros()
        val requests = mutableListOf(pending.requestJson)
        for (sourceId in pending.sourceIds) {
            val current = currentView(sourceId)
            val capture = current.capture()
            val digest = pending.sourceDigests[sourceId]
            if (current.hasDeletionConflict || current.hasConflicts ||
                !capture.canCopyToWiki(now) ||
                (digest != null && capture.wikiSourceDigest() != digest)
            ) {
                return WikiBatchResume.Fallback
            }
            requests += Requests.edit(sourceId, current.token, archiveEditFields(true, now))
        }
        if (!session.supportsSaveBatch(identity)) {
            throw HarmionException("batch_unsupported", "unsupported node")
        }
        return WikiBatchResume.Send(session.prepareBatch(requests))
    }

    override suspend fun createWikiCopy(requestJson: String) {
        val receipt = session.save(requestJson, identity)
        check(receipt.updateId.isNotBlank()) { "missing save receipt" }
    }

    override suspend fun archiveWikiSource(id: String, digest: String?): Boolean {
        val current = currentView(id)
        if (current.hasDeletionConflict || current.hasAttributeConflict(ARCHIVED) ||
            current.hasAttributeConflict(ARCHIVED_AT) || current.hasAttributeConflict(SNOOZED_UNTIL)
        ) changed()
        // The archive may already have landed before its progress was recorded.
        if (current.attributeFlag(ARCHIVED)) return true
        val capture = current.capture()
        if (!capture.canCopyToWiki(nowMicros()) || capture.wikiSourceDigest() != digest) return false
        val receipt = session.save(Requests.edit(id, current.token, archiveEditFields(true, nowMicros())), identity)
        if (receipt.conflicted) changed()
        check(receipt.updateId.isNotBlank()) { "missing save receipt" }
        return true
    }

    override fun createLongRequest(id: String, body: String): String = captureCreateRequest(id, body, open = true)

    override fun appendLongRequest(id: String, token: String, body: String): String =
        boundedRequest(Requests.edit(id, token, listOf(Requests.body(body))))

    override fun finishLongRequest(id: String, token: String): String =
        Requests.edit(id, token, listOf(Requests.attribute(CAPTURE_NAMESPACE, SESSION_OPEN, false)))

    override suspend fun saveLong(request: String): String = session.save(request, identity).updateId

    override suspend fun readLong(id: String): LongCaptureView = currentView(id).longCapture()

    /**
     * Archive and its timestamp change together; restoring removes the timestamp.
     * A null [archivedAtMicros] keeps a pre-timestamp archive without inventing one.
     */
    suspend fun setArchived(capture: Capture, value: Boolean, archivedAtMicros: Long?) {
        val current = currentView(capture.id)
        if (current.hasDeletionConflict || current.hasAttributeConflict(ARCHIVED) ||
            current.hasAttributeConflict(ARCHIVED_AT) ||
            current.hasAttributeConflict(SNOOZED_UNTIL) ||
            current.attributeFlag(ARCHIVED) != capture.archived
        ) changed()
        if (capture.archived == value) return
        val fields = archiveEditFields(value, archivedAtMicros)
        session.save(Requests.edit(capture.id, current.token, fields), identity)
    }

    suspend fun setPinned(capture: Capture, value: Boolean) = patch(capture, PINNED, capture.pinned, value)

    /**
     * Snoozing an unarchived capture hides it until [untilMicros]. Clearing it
     * removes the attribute so the capture returns to the inbox in place.
     */
    suspend fun setSnoozed(capture: Capture, untilMicros: Long?) {
        val current = currentView(capture.id)
        if (current.attributeFlag(ARCHIVED)) {
            throw HarmionException("capture_archived", "archived capture cannot be snoozed")
        }
        if (current.hasDeletionConflict || current.hasAttributeConflict(SNOOZED_UNTIL) ||
            current.attributeTimestamp(SNOOZED_UNTIL) != capture.snoozedUntilMicros
        ) changed()
        if (capture.snoozedUntilMicros == untilMicros) return
        val fields = if (untilMicros != null) {
            listOf(Requests.attribute(CAPTURE_NAMESPACE, SNOOZED_UNTIL, untilMicros))
        } else {
            listOf(Requests.unsetAttribute(CAPTURE_NAMESPACE, SNOOZED_UNTIL))
        }
        session.save(Requests.edit(capture.id, current.token, fields), identity)
    }

    private suspend fun patch(capture: Capture, key: String, expected: Boolean, value: Boolean) {
        val current = currentView(capture.id)
        if (current.hasDeletionConflict || current.hasAttributeConflict(key) ||
            current.attributeFlag(key) != expected
        ) changed()
        if (expected == value) return
        session.save(
            Requests.edit(capture.id, current.token, listOf(Requests.attribute(CAPTURE_NAMESPACE, key, value))),
            identity,
        )
    }

    suspend fun delete(capture: Capture) {
        val current = currentView(capture.id)
        if (current.attributeFlag(SESSION_OPEN) || current.hasAttributeConflict(SESSION_OPEN)) {
            throw HarmionException("capture_session_open", "open capture session cannot be deleted")
        }
        // Delete only the confirmed record. Do not automatically delete multi-Kind or derived data.
        if (current.kinds != setOf(CAPTURE_KIND)) {
            throw HarmionException("capture_shared", "capture has other kinds")
        }
        if (current.hasDeletionConflict || current.hasConflicts ||
            current.capture().copy(token = capture.token) != capture
        ) changed()
        // A fresh get verifies visibility and the displayed values. Delete with
        // that fresh basis: the displayed token may come from the disk cache and
        // a delete from it can create a deletion conflict on the current state.
        session.save(Requests.delete(capture.id, current.token), identity)
    }

    /**
     * Compares a fresh node read against the fixed create request. Only an
     * exact match of the create contents with no visible conflict is adoptable.
     */
    suspend fun verifyPendingCreate(pending: PendingCapture): PendingCreateVerification {
        if (pending.identity != identity) {
            throw HarmionException("pending_authorization_changed", "pending capture belongs to another approval")
        }
        val id = pending.contentId
        if (id.isEmpty()) return PendingCreateVerification.Mismatch
        val view =
            try {
                session.get(id, identity)
            } catch (error: HarmionException) {
                if (error.code == "http_404" || error.code == "not_found") {
                    return PendingCreateVerification.NotFound
                }
                throw error
            }
        return if (pendingCreateMatches(pending, view, id)) {
            PendingCreateVerification.Matched
        } else {
            PendingCreateVerification.Mismatch
        }
    }

    /** Closes an open draft session and deletes its Content, with the displayed values checked first. */
    suspend fun deleteDraftSession(capture: Capture) = deleteSession(capture.id, capture)

    /** The local journal owns this draft, so there is no snapshot projection to compare with. */
    suspend fun deleteDraftSession(id: String) = deleteSession(id, null)

    private suspend fun deleteSession(id: String, expected: Capture?) {
        val current = currentView(id)
        if (current.kinds != setOf(CAPTURE_KIND)) {
            throw HarmionException("capture_shared", "capture has other kinds")
        }
        if (current.hasDeletionConflict || current.hasConflicts) changed()
        if (expected != null && current.capture().copy(token = expected.token) != expected) changed()
        if (!current.attributeFlag(SESSION_OPEN)) {
            // Already closed; delete with the freshly read token.
            if (expected == null && current.hasAttributeConflict(SESSION_OPEN)) changed()
            session.save(Requests.delete(id, current.token), identity)
            return
        }
        if (current.hasAttributeConflict(SESSION_OPEN)) changed()
        val body = current.capture().body
        session.save(
            Requests.edit(id, current.token, listOf(Requests.attribute(CAPTURE_NAMESPACE, SESSION_OPEN, false))),
            identity,
        )
        val closed = currentView(id)
        if (closed.attributeFlag(SESSION_OPEN) || closed.hasDeletionConflict || closed.hasConflicts ||
            closed.kinds != setOf(CAPTURE_KIND) || closed.capture().body != body
        ) changed()
        session.save(Requests.delete(id, closed.token), identity)
    }

    suspend fun editBody(capture: Capture, body: String) {
        require(body.isNotBlank() || capture.photoId != null)
        val current = currentView(capture.id)
        val latest = current.capture()
        if (latest.isLong || current.hasDeletionConflict || current.hasConflicts ||
            latest.body != capture.body || latest.archived != capture.archived ||
            latest.pinned != capture.pinned || latest.sessionOpen != capture.sessionOpen ||
            latest.replyTo != capture.replyTo
        ) changed()
        if (latest.body == body) return
        val request = boundedRequest(Requests.edit(capture.id, current.token, listOf(Requests.body(body))))
        session.save(request, identity)
    }

    private suspend fun currentView(id: String): CaptureReadView = CaptureReadView(session.get(id, identity), id)
}

// Bound the encoded request before it is journaled; the node enforces its own binary limits.
internal const val MAX_REQUEST_BYTES = 1024 * 1024

/**
 * The exact create request for one short or long capture. It is built before the network so
 * a capture can be committed locally and shown while the session is not ready yet.
 */
internal fun captureCreateRequest(
    id: String,
    body: String,
    open: Boolean,
    replyTo: String? = null,
    photoId: String? = null,
): String = boundedRequest(
    Requests.create(
        id,
        buildList {
            add(Requests.body(body))
            add(Requests.kind(CAPTURE_KIND))
            add(Requests.attribute(CAPTURE_NAMESPACE, CREATED_AT, nowMicros()))
            if (photoId != null) {
                add(Requests.attribute(CAPTURE_NAMESPACE, "photo_id", photoId))
            }
            if (open) add(Requests.attribute(CAPTURE_NAMESPACE, SESSION_OPEN, true))
            if (replyTo != null) add(Requests.attribute(CAPTURE_NAMESPACE, REPLY_TO, replyTo))
        },
    ),
)

internal fun boundedRequest(request: String): String {
    if (request.toByteArray(Charsets.UTF_8).size > MAX_REQUEST_BYTES) {
        throw HarmionException("capture_too_large", "encoded capture is too large")
    }
    return request
}

internal fun changed(): Nothing = throw HarmionException("capture_changed", "capture changed before the operation")

private fun nowMicros(): Long = System.currentTimeMillis() * 1_000L

internal fun captureItems(contents: Map<String, JSONObject>): List<Capture> =
    contents.map { (id, view) -> CaptureReadView(view, id).capture() }

internal fun captureSnapshots(events: Flow<CachedSubscriptionEvent>): Flow<CaptureSnapshot> = flow {
    val byId = LinkedHashMap<String, Capture>()
    events.collect { event ->
        when (event) {
            is CachedSubscriptionEvent.Snapshot -> {
                val items = captureItems(event.items)
                byId.clear()
                for (item in items) byId[item.id] = item
                emit(
                    if (event.live) {
                        CaptureSnapshot.Ready(items, event.savedAtMicros)
                    } else {
                        CaptureSnapshot.Saved(items, event.savedAtMicros)
                    },
                )
            }
            is CachedSubscriptionEvent.Changes -> {
                val removed = event.removedIds.filter { byId.remove(it) != null }
                val changed = mutableListOf<Capture>()
                for ((id, view) in event.items) {
                    val capture = CaptureReadView(view, id).capture()
                    if (byId[id] != capture) {
                        byId[id] = capture
                        changed += capture
                    }
                }
                if (changed.isNotEmpty() || removed.isNotEmpty()) {
                    emit(CaptureSnapshot.Changed(changed, removed, event.savedAtMicros))
                }
            }
            CachedSubscriptionEvent.Unavailable -> {
                byId.clear()
                emit(CaptureSnapshot.Unavailable)
            }
            CachedSubscriptionEvent.Refetching -> emit(CaptureSnapshot.Refetching)
        }
    }
}.flowOn(Dispatchers.Default)

/** Apply only the changed and removed captures, keeping unchanged instances. */
internal fun applyCaptureChanges(
    current: List<Capture>,
    upserted: List<Capture>,
    removedIds: List<String>,
): List<Capture> {
    if (upserted.isEmpty() && removedIds.isEmpty()) return current
    val removed = removedIds.toSet()
    val changedById = HashMap<String, Capture>(upserted.size)
    for (capture in upserted) changedById[capture.id] = capture
    var changed = false
    val seen = HashSet<String>(upserted.size)
    val out = ArrayList<Capture>(current.size + upserted.size)
    for (item in current) {
        if (item.id in removed) {
            changed = true
            continue
        }
        val replacement = changedById[item.id]
        if (replacement != null) {
            seen += item.id
            if (replacement != item) changed = true
            out += replacement
        } else {
            out += item
        }
    }
    for (item in upserted) {
        if (item.id in removed || item.id in seen) continue
        out += item
        changed = true
    }
    return if (changed) out else current
}

private fun invalidSnapshot(): Nothing = throw HarmionException("invalid_response", "incomplete capture view")

/**
 * Archiving cancels a pending snooze in the same edit. Kept separate so the
 * invariant is testable without a node session.
 */
internal fun archiveEditFields(archived: Boolean, archivedAtMicros: Long?): List<JSONObject> =
    if (archived) {
        listOfNotNull(
            Requests.attribute(CAPTURE_NAMESPACE, ARCHIVED, true),
            archivedAtMicros?.let { Requests.attribute(CAPTURE_NAMESPACE, ARCHIVED_AT, it) },
            Requests.unsetAttribute(CAPTURE_NAMESPACE, SNOOZED_UNTIL),
        )
    } else {
        listOf(
            Requests.attribute(CAPTURE_NAMESPACE, ARCHIVED, false),
            Requests.unsetAttribute(CAPTURE_NAMESPACE, ARCHIVED_AT),
        )
    }

// Harmion's canonical decimal serializer may emit an integer using scientific notation.
// Android's JSONObject reads that form as Double; accept only exact integral microseconds.
internal fun captureTimestamp(value: Any?): Long? {
    if (value is Long) return value
    if (value is Int) return value.toLong()
    if (value !is Double || !value.isFinite() || kotlin.math.abs(value) >= 9_007_199_254_740_992.0) return null
    val integer = value.toLong()
    return integer.takeIf { it.toDouble() == value }
}

internal class CaptureReadView(view: JSONObject, expectedId: String) {
    private val content = view.getJSONObject("content")
    private val id = (content.get("id") as? String)?.takeIf { it == expectedId } ?: invalidSnapshot()
    val token = (view.get("edit_token") as? String)?.takeIf { it.isNotEmpty() } ?: invalidSnapshot()
    val kinds: Set<String> = content.getJSONArray("kinds").let { array ->
        (0 until array.length()).map { array.get(it) as? String ?: invalidSnapshot() }.toSet()
    }
    private val attributes = content.getJSONArray("attributes").let { array ->
        buildMap {
            for (i in 0 until array.length()) {
                val entry = array.getJSONObject(i)
                if (entry.getString("namespace") == CAPTURE_NAMESPACE) {
                    put(entry.getString("key"), entry.get("value"))
                }
            }
        }
    }
    private val conflicts = view.getJSONArray("conflicts")
    val hasConflicts: Boolean get() = conflicts.length() > 0
    val conflictFields: Set<String> =
        (0 until conflicts.length()).mapNotNull { index ->
            val field = conflicts.getJSONObject(index)
            when (field.optString("type")) {
                "body" -> "body"
                "kind" -> "kinds"
                "attribute" ->
                    listOf(field.optString("namespace"), field.optString("key"))
                        .filter { it.isNotEmpty() }
                        .joinToString("/")
                        .takeIf { it.isNotEmpty() }
                else -> field.optString("type").takeIf { it.isNotEmpty() }
            }
        }.toSet()
    val hasDeletionConflict: Boolean = view.get("deletion_conflict") as? Boolean ?: invalidSnapshot()

    init {
        if (CAPTURE_KIND !in kinds) invalidSnapshot()
    }

    fun hasAttributeConflict(key: String): Boolean = (0 until conflicts.length()).any { index ->
        val field = conflicts.getJSONObject(index)
        field.optString("type") == "attribute" && field.optString("namespace") == CAPTURE_NAMESPACE &&
            field.optString("key") == key
    }

    fun attributeFlag(key: String): Boolean = attributes[key] == true

    fun attributeTimestamp(key: String): Long? = captureTimestamp(attributes[key])

    private fun body(): String = content.get("body") as? String ?: invalidSnapshot()

    fun longCapture(): LongCaptureView = LongCaptureView(
        body = body(),
        open = attributes[SESSION_OPEN] as? Boolean,
        contested = hasDeletionConflict || kinds != setOf(CAPTURE_KIND) ||
            (0 until conflicts.length()).any { index ->
                val field = conflicts.getJSONObject(index)
                when (field.getString("type")) {
                    "body", "kind" -> true
                    "attribute" -> field.optString("namespace") == CAPTURE_NAMESPACE &&
                        field.optString("key") == SESSION_OPEN
                    else -> true
                }
            },
        token = token,
    )

    fun capture(): Capture = Capture(
        id = id,
        body = body(),
        createdAtMicros = captureTimestamp(attributes[CREATED_AT]),
        archived = attributeFlag(ARCHIVED),
        archivedAtMicros = captureTimestamp(attributes[ARCHIVED_AT]),
        pinned = attributeFlag(PINNED),
        snoozedUntilMicros = captureTimestamp(attributes[SNOOZED_UNTIL]),
        token = token,
        sessionOpen = attributeFlag(SESSION_OPEN),
        isLong = attributes[SESSION_OPEN] is Boolean,
        photoId = attributes["photo_id"] as? String,
        replyTo = (attributes[REPLY_TO] as? String)?.takeIf { it.isNotBlank() },
        conflictFields = conflictFields,
        deletionConflict = hasDeletionConflict,
    )
}

internal enum class PendingCreateVerification { Matched, Mismatch, NotFound }

/**
 * True only when the fresh view matches every fixed value of the create:
 * body, creation time, reply target, photo reference, capture visibility and
 * no field/deletion conflict.
 */
internal fun pendingCreateMatches(pending: PendingCapture, view: JSONObject, id: String): Boolean {
    val expected = pendingCreateContent(pending) ?: return false
    val current =
        try {
            CaptureReadView(view, id)
        } catch (_: Exception) {
            return false
        }
    if (current.hasConflicts || current.hasDeletionConflict) return false
    val capture = current.capture()
    val expectedBody = expected.body ?: return false
    val expectedCreatedAt = expected.createdAtMicros ?: return false
    return capture.id == pending.contentId &&
        capture.body == expectedBody &&
        capture.createdAtMicros == expectedCreatedAt &&
        capture.replyTo == expected.replyTo &&
        capture.photoId == expected.photoId
}
