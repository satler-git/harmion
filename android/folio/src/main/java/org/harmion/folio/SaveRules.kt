package org.harmion.folio

import java.security.MessageDigest

/**
 * Rules the save, leave, and snapshot-reconciliation paths share.
 *
 * Saves send `normalizeBody(text)` but the editor keeps the raw text, so a page
 * with text that only differs by the trailing newline would be written again on
 * every close. These helpers keep the comparison and the draft in one place.
 */

/** Whether the node already stores [text]; a save would write the same body. */
internal fun bodyEqualsPage(text: String, pageBody: String): Boolean =
    FolioDocuments.normalizeBody(text) == pageBody

/**
 * Whether an action that would leave the open editor must wait. A conflict or an
 * in-flight write cannot be flushed by starting another screen: doing so would
 * leave the local body behind with no visible way to save it.
 */
internal fun leaveBlocked(editing: Boolean, finishing: Boolean, externalChange: Boolean): Boolean =
    finishing || (editing && externalChange)

/**
 * Whether returning to the app should reopen the subscription. A denial stays
 * until the user retries explicitly. Leaving for the node approval screen
 * cancels the in-flight session, so returning while approval is pending must
 * resume that approval rather than leave the spinner up forever.
 */
internal fun reconnectOnReturn(status: FolioViewModel.Status): Boolean =
    status != FolioViewModel.Status.Denied

/** Result of checking a cached page against the node right before a write. */
internal enum class FreshBasisOutcome { Proceed, AlreadyStored, Conflict, Unwritable }

internal data class FreshBasis(
    val outcome: FreshBasisOutcome,
    val base: String,
    val token: String,
)

/**
 * Reconcile the cached basis held by the editor with a fresh node view before
 * sending a body write. The node accepts a write from an older basis as a
 * sibling candidate, which turns a stale cache or draft token into a conflict.
 */
internal fun reconcileFreshBasis(
    localBase: String,
    localToken: String,
    localBody: String?,
    freshBody: String,
    freshToken: String,
    ownBody: Boolean,
): FreshBasis {
    if (localBody != null && bodyEqualsPage(localBody, freshBody)) {
        return FreshBasis(FreshBasisOutcome.AlreadyStored, freshBody, freshToken)
    }
    // Never fall back to the local token: a fresh view without a writable token
    // (read-only or missing grant) must stop the write instead of sending the
    // old basis.
    if (freshToken.isEmpty()) {
        return FreshBasis(FreshBasisOutcome.Unwritable, localBase, localToken)
    }
    if (freshBody == localBase || ownBody) {
        return FreshBasis(FreshBasisOutcome.Proceed, freshBody, freshToken)
    }
    return FreshBasis(FreshBasisOutcome.Conflict, localBase, localToken)
}

/**
 * A draft keeps the basis it was written against. Whenever a newer basis is
 * known (a fresh node view or a save receipt), carry it into the draft so a
 * later restart does not resend the old token as a sibling write.
 */
internal fun Draft.withBasis(base: String, token: String): Draft {
    if (base != this.base && token.isEmpty()) return this
    if (this.base == base && (token.isEmpty() || this.token == token)) return this
    return copy(base = base, token = token)
}

/**
 * The draft to keep after a body write: the normalized body the node saved, but
 * only while the user has not typed past [written] in the meantime.
 */
internal fun draftAfterSave(written: String?, current: String?, savedBody: String): String? =
    if (written != null && current == written) savedBody else current

/**
 * What one subscription snapshot means for the open editor's body.
 *
 * [acknowledged] means the node already has the text in the editor,
 * [ownAdvance] means it is an echo of an earlier local save that moves the
 * basis under newer text, and [changed] is a body edit from another writer.
 */
internal data class BodySnapshotDecision(
    val changed: Boolean,
    val acknowledged: Boolean,
    val ownAdvance: Boolean,
    val adoptBasis: Boolean,
    val recordVersion: Boolean,
)

/**
 * Classify a body snapshot.
 *
 * A node that returns `body_update_id` identifies the selected body version,
 * so this client's own echoes and older versions are known exactly. The
 * `notOlder`/body-fingerprint path remains for nodes that predate the field.
 */
internal fun decideBodySnapshot(
    editing: Boolean,
    open: Boolean,
    savedBody: String?,
    draftBody: String?,
    incomingBody: String?,
    localVersion: String?,
    incomingVersion: String?,
    ownVersion: Boolean,
    latestOwnVersion: Boolean,
    ownBody: Boolean,
    latestOwnBody: Boolean,
    notOlder: Boolean,
): BodySnapshotDecision {
    val none = BodySnapshotDecision(false, false, false, false, false)
    if (!editing || !open || incomingBody == null) return none
    val bodyDiffers = savedBody != null && incomingBody != savedBody
    val draftMatch = draftBody != null && incomingBody == draftBody

    if (incomingVersion != null) {
        // The same version must carry the same body. A different body under the
        // same ID is inconsistent, so surface it rather than silently prefer one.
        if (localVersion != null && incomingVersion == localVersion) {
            return if (bodyDiffers) {
                BodySnapshotDecision(true, false, false, false, false)
            } else {
                BodySnapshotDecision(false, draftMatch, false, true, false)
            }
        }
        // A version we already saved but that is no longer the newest one is a
        // delayed echo. A lost receipt leaves the version unknown, so the body
        // fingerprint identifies it; it counts only while it is the newest body
        // this process sent.
        val staleOwn =
            (ownVersion && !latestOwnVersion) ||
                (!ownVersion && ownBody && !latestOwnBody)
        if (staleOwn) return none
        // An unknown version that is older than the page we already hold is a
        // delayed snapshot, not a remote edit. This keeps the fallback for nodes
        // that mix versioned and older views.
        if (!ownVersion && !ownBody && !notOlder) return none
        val acknowledged = draftMatch
        val ownAdvance = bodyDiffers && (latestOwnVersion || (!ownVersion && latestOwnBody))
        val changed = bodyDiffers && !acknowledged && !ownAdvance
        val adopt = acknowledged || ownAdvance || incomingBody == savedBody
        return BodySnapshotDecision(
            changed = changed,
            acknowledged = acknowledged,
            ownAdvance = ownAdvance,
            adoptBasis = adopt,
            // Learn the version of a save whose receipt was lost.
            recordVersion = adopt && !ownVersion,
        )
    }

    // Older node: the selected body version is absent, so use the version time
    // and this process's own bodies as the fallback.
    val localEcho = draftMatch || ownBody
    val acknowledged = draftMatch && notOlder
    val ownAdvance = bodyDiffers && notOlder && ownBody
    val changed = bodyDiffers && notOlder && !localEcho
    val adopt = acknowledged || ownAdvance || (incomingBody == savedBody && notOlder)
    return BodySnapshotDecision(
        changed = changed,
        acknowledged = acknowledged,
        ownAdvance = ownAdvance,
        adoptBasis = adopt,
        recordVersion = false,
    )
}

/** One recorded value and the page it belongs to. */
internal data class WriteLogEntry(val pageId: String, val value: String)

/**
 * Body versions and bodies this process has sent to the node, per page.
 *
 * A subscription echoes a local save back through the same flow as a remote
 * edit. Saving advances the node's basis before the write's receipt reaches
 * the app, so the echo can arrive first, or an earlier echo can arrive after a
 * newer save. Neither is a remote update, and neither may replace the current
 * edit token with the older basis it carries.
 *
 * The node's selected body update ID identifies a version exactly. Bodies are
 * also kept as fingerprints because a lost receipt never gives the app its
 * update ID; the body echo is then the only evidence that the write landed.
 * Both windows are bounded per page: a body can be large and only a handful of
 * recent writes can still echo.
 */
internal data class WriteLogSnapshot(
    val bodies: Map<String, List<String>>,
    val versions: Map<String, List<String>>,
    /**
     * Global oldest-to-newest order. A Map has no order across pages, so without
     * it a restore that has to trim would drop arbitrary (possibly newest)
     * entries. Empty for a log written before this field existed.
     */
    val bodyOrder: List<WriteLogEntry> = emptyList(),
    val versionOrder: List<WriteLogEntry> = emptyList(),
)

internal class WriteLog(
    private val perPage: Int = 8,
    /**
     * The whole log is bounded as well as each page's window. Without this a
     * long-lived install keeps one entry per page it ever wrote, and the
     * persisted JSON grows with the page count forever.
     */
    private val maxBodies: Int = 512,
    private val maxVersions: Int = 512,
    private val onChanged: (WriteLog) -> Unit = {},
) {
    private val bodies = mutableMapOf<String, ArrayDeque<String>>()
    private val versions = mutableMapOf<String, ArrayDeque<String>>()
    // Global insertion order per window, so the oldest entry can be dropped
    // when the whole log is over its bound.
    private val bodyOrder = LinkedHashSet<Pair<String, String>>()
    private val versionOrder = LinkedHashSet<Pair<String, String>>()

    @Synchronized
    fun recordBody(pageId: String, body: String) {
        insert(bodies, bodyOrder, maxBodies, pageId, fingerprint(body))
        onChanged(this)
    }

    @Synchronized
    fun containsBody(pageId: String, body: String): Boolean =
        bodies[pageId]?.contains(fingerprint(body)) == true

    @Synchronized
    fun isLatestBody(pageId: String, body: String): Boolean =
        bodies[pageId]?.lastOrNull() == fingerprint(body)

    @Synchronized
    fun recordVersion(pageId: String, version: String) {
        if (version.isEmpty()) return
        insert(versions, versionOrder, maxVersions, pageId, version)
        onChanged(this)
    }

    @Synchronized
    fun containsVersion(pageId: String, version: String): Boolean =
        versions[pageId]?.contains(version) == true

    @Synchronized
    fun isLatestVersion(pageId: String, version: String): Boolean =
        versions[pageId]?.lastOrNull() == version

    @Synchronized
    fun clear(pageId: String) {
        bodies.remove(pageId)?.forEach { bodyOrder.remove(pageId to it) }
        versions.remove(pageId)?.forEach { versionOrder.remove(pageId to it) }
        onChanged(this)
    }

    /** The fingerprints and versions needed to recognize this process's saves after a restart. */
    @Synchronized
    fun snapshot(): WriteLogSnapshot =
        WriteLogSnapshot(
            bodies = bodies.mapValues { (_, values) -> values.toList() },
            versions = versions.mapValues { (_, values) -> values.toList() },
            bodyOrder = bodyOrder.map { (pageId, value) -> WriteLogEntry(pageId, value) },
            versionOrder = versionOrder.map { (pageId, value) -> WriteLogEntry(pageId, value) },
        )

    @Synchronized
    fun restore(snapshot: WriteLogSnapshot) {
        bodies.clear()
        versions.clear()
        bodyOrder.clear()
        versionOrder.clear()
        // A log written before the order was persisted has none; fall back to the
        // per-page lists, which are still ordered within each page.
        restoreWindow(bodies, bodyOrder, maxBodies, snapshot.bodyOrder.ifEmpty { entriesOf(snapshot.bodies) })
        restoreWindow(versions, versionOrder, maxVersions, snapshot.versionOrder.ifEmpty { entriesOf(snapshot.versions) })
    }

    /**
     * Rebuilds one window in global order. The per-page window is applied as the
     * entries are added so a legacy log cannot build an unbounded queue; the
     * whole-log bound is applied once at the end.
     */
    private fun restoreWindow(
        window: MutableMap<String, ArrayDeque<String>>,
        order: LinkedHashSet<Pair<String, String>>,
        limit: Int,
        entries: List<WriteLogEntry>,
    ) {
        for (entry in entries) {
            val queue = window.getOrPut(entry.pageId) { ArrayDeque() }
            if (queue.remove(entry.value)) order.remove(entry.pageId to entry.value)
            queue.addLast(entry.value)
            order.add(entry.pageId to entry.value)
            while (queue.size > perPage) order.remove(entry.pageId to queue.removeFirst())
        }
        trim(window, order, limit)
    }

    private fun entriesOf(map: Map<String, List<String>>): List<WriteLogEntry> =
        map.flatMap { (pageId, values) -> values.map { WriteLogEntry(pageId, it) } }

    private fun insert(
        window: MutableMap<String, ArrayDeque<String>>,
        order: LinkedHashSet<Pair<String, String>>,
        limit: Int,
        pageId: String,
        value: String,
    ) {
        val entry = pageId to value
        val queue = window.getOrPut(pageId) { ArrayDeque() }
        queue.remove(value)
        queue.addLast(value)
        order.remove(entry)
        // LinkedHashSet#add appends, and unlike addLast it exists below API 35.
        order.add(entry)
        while (queue.size > perPage) order.remove(pageId to queue.removeFirst())
        trim(window, order, limit)
    }

    /** Drops the globally oldest entries until [order] fits within [limit]. */
    private fun trim(
        window: MutableMap<String, ArrayDeque<String>>,
        order: LinkedHashSet<Pair<String, String>>,
        limit: Int,
    ) {
        while (order.size > limit) {
            val oldest = order.iterator().next()
            order.remove(oldest)
            val (pageId, value) = oldest
            val queue = window[pageId] ?: continue
            queue.remove(value)
            if (queue.isEmpty()) window.remove(pageId)
        }
    }

    private fun fingerprint(body: String): String =
        MessageDigest.getInstance("SHA-256").digest(body.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }
}
