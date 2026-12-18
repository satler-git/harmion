package org.harmion.sdk

import android.content.Context
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONArray
import org.json.JSONObject

/** One subscription notification, normalized for Kotlin callers. */
sealed interface SubscriptionEvent {
    data object SnapshotChunk : SubscriptionEvent

    data class SnapshotEnd(val contents: Map<String, JSONObject>) : SubscriptionEvent

    data class Changes(
        val upserted: List<String>,
        val removed: List<String>,
        val contents: Map<String, JSONObject>,
    ) : SubscriptionEvent

    data object Idle : SubscriptionEvent

    data object ResetRequired : SubscriptionEvent
}

/**
 * A save receipt. [editToken] is the basis this write produced and is returned
 * even when [view] is null, so an accepted save never leaves the caller on an
 * older basis. [view] is null when the node accepted the save but the read
 * response exceeded its size limit; [viewError] then says why. A null view is
 * not a deletion.
 */
data class SaveResult(
    val updateId: String,
    val editToken: String,
    val createdAt: Long?,
    val updatedAt: Long?,
    /** Conflicted field references; empty when the receipt withheld them. */
    val conflicts: JSONArray?,
    val deletionConflict: Boolean,
    val view: JSONObject?,
    val viewError: String? = null,
) {
    /** Whether this save left the Content in a field or deletion conflict. */
    val conflicted: Boolean
        get() = deletionConflict || (conflicts?.length() ?: 0) > 0
}

internal fun saveResultFrom(response: JSONObject): SaveResult {
    val updateId =
        (response.opt("update_id") as? String)?.takeIf { it.isNotBlank() }
            ?: throw HarmionException("invalid_response", "save response has no update_id")
    val editToken = response.optString("edit_token").takeIf { it.isNotEmpty() }.orEmpty()
    val view = response.optJSONObject("view")
    return SaveResult(
        updateId = updateId,
        editToken = editToken,
        createdAt = response.optString("created_at").toLongOrNull(),
        updatedAt = response.optString("updated_at").toLongOrNull(),
        conflicts = response.optJSONArray("conflicts"),
        deletionConflict = response.optBoolean("deletion_conflict"),
        view = view,
        viewError = response.optString("view_error").ifEmpty { null },
    )
}

/** Non-secret identity of a node authorization. A new approval can change [clientId]. */
data class AuthorizationIdentity(val clusterId: String, val nodeId: String, val clientId: String)

data class QueryPage(val items: List<JSONObject>, val next: String?)

data class SearchPage(val items: List<JSONObject>, val next: String?)

/**
 * Authorized client session for one node.
 *
 * [authorize] runs the existing integrated connection flow: the app starts a
 * request, the node's approval activity lets the owner review it, and the app
 * completes the PKCE exchange. Tokens live in Keystore-encrypted storage and are
 * refreshed without extending the owner-approved absolute expiry.
 */
private fun searchPageFrom(response: JSONObject): SearchPage {
    val items =
        response.optJSONArray("items")?.let { array ->
            (0 until array.length()).map { array.getJSONObject(it) }
        } ?: emptyList()
    return SearchPage(items = items, next = pageCursor(response))
}

/** `optString` renders JSON null as the string "null"; a missing or null cursor is terminal. */
internal fun pageCursor(response: JSONObject): String? =
    if (response.isNull("next")) null else response.optString("next").ifEmpty { null }

class HarmionSession internal constructor(
    private val context: Context,
    internal val node: NodeClient,
    private val store: TokenStore,
) : AutoCloseable {
    // One session owns this app's authorization. Separate sessions/processes
    // sharing TokenStore are not serialized by this mutex.
    private val sessionMutex = Mutex()
    // close() cannot wait on the coroutine mutex (authorize may need Main).
    private val handle = AtomicLong()
    private var handleConnection: NodeConnection? = null
    private var credentials: StoredCredentials? = null
    // Foreground heartbeats refresh the node-side client lease. The lease is a
    // deadline, so a killed process expires without leaving a permanent hold.
    private val foregroundScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val foregroundLock = Any()
    private var foregroundJob: Job? = null
    private val foregroundGeneration = AtomicLong()

    fun status(): NodeStatus = node.status()

    /**
     * Asks the node for an early sync pass. The node still applies its own
     * scheduling policy; this is not an owner-confirmed manual sync.
     */
    suspend fun requestSync() =
        withContext(Dispatchers.IO) { node.requestSync() }

    /**
     * Keeps the node warm while this client is visible. The node grants a
     * background grace lease on each heartbeat; stopping the heartbeat lets the
     * lease expire instead of stopping the node immediately.
     */
    fun setForeground(active: Boolean) {
        val generation = foregroundGeneration.incrementAndGet()
        synchronized(foregroundLock) {
            if (!active) {
                foregroundJob?.cancel()
                foregroundJob = null
                // Binder calls are synchronous; onStop must not block the main thread.
                foregroundScope.launch {
                    // A quick onStop/onStart must not drop the new foreground lease.
                    if (foregroundGeneration.get() == generation) {
                        runCatching { node.releaseNode() }
                    }
                }
                return
            }
            if (handle.get() == CLOSED_HANDLE) return
            if (foregroundJob?.isActive == true) return
            foregroundJob =
                foregroundScope.launch {
                    while (isActive) {
                        runCatching { node.ensureRunning() }
                        delay(FOREGROUND_HEARTBEAT_MILLIS)
                    }
                }
        }
    }

    fun nodeSummary(): JSONObject = node.nodeSummary()

    /** Advisory check for stored authorization; guarded operations check again before I/O. */
    suspend fun isAuthorized(): Boolean {
        // The node may have stopped while this app was away. Start it before
        // asking for discovery, or an approved client looks unauthorized and is
        // sent back through the approval flow just because the runtime was cold.
        ensureRunning()
        val stored = store.load() ?: return false
        // Discovery is briefly rate-limited and the listener is published just
        // after the runtime starts. Treat those as transient; a discovery error
        // must not look like "not authorized" and launch a fresh approval.
        val connection = awaitConnection()
        return stored.identity().matches(connection)
    }

    /** Returns the current stored authorization's non-secret identity without refreshing it. */
    suspend fun authorizationIdentity(): AuthorizationIdentity =
        serialized {
            ensureRunning()
            checkedAuthorization().stored.identity()
        }

    /** Read the node's current grant for apps whose linked content can belong to any Kind. */
    suspend fun hasReadAllGrant(): Boolean =
        permissions().optJSONObject("read")?.optString("type") == "all"

    /** Advisory only. Each save still checks the current grant on the node. */
    suspend fun hasWriteGrantForKind(kind: String, expected: AuthorizationIdentity): Boolean {
        val write = permissions(expected).optJSONObject("write") ?: return false
        return when (write.optString("type")) {
            "all" -> true
            "kinds" -> write.optJSONArray("kinds")?.let { kinds ->
                (0 until kinds.length()).any { kinds.optString(it) == kind }
            } == true
            else -> false
        }
    }

    private suspend fun permissions(expected: AuthorizationIdentity? = null): JSONObject = authed(expected) { handle ->
        nativeReply(HarmionNative.callRaw(handle, "permissions", "")) { it.getJSONObject("response") }
    }

    suspend fun authorize(request: AuthorizationRequest, appName: String): Authorization =
        serialized {
            require(
                appName.isNotBlank() &&
                    appName.toByteArray(Charsets.UTF_8).size <= 128 &&
                    appName.none { it.isISOControl() },
            ) { "appName must be 1-128 UTF-8 bytes without control characters" }
            ensureRunning()
            val connection = awaitConnection()
            val anonymous =
                nativeReply(HarmionNative.anonymous(connection.discoveryJson())) { it.getLong("handle") }
            try {
                val resumable =
                    store.loadPendingApproval()?.takeIf { pending ->
                        pending.nodeId == connection.nodeId &&
                            pending.clusterId == connection.clusterId &&
                            System.currentTimeMillis() - pending.createdAtMillis <= PENDING_APPROVAL_TTL_MILLIS
                    }
                val completed =
                    if (resumable != null) {
                        // The approval may have finished while the app was gone or while a
                        // previous authorize coroutine was cancelled. Reuse the same connection
                        // request so the owner's approval is not stranded on an orphaned one.
                        resumeApproval(anonymous, resumable)
                            ?: startApproval(anonymous, connection, request, appName)
                    } else {
                        startApproval(anonymous, connection, request, appName)
                    }
                finishApproval(connection, completed)
            } finally {
                HarmionNative.close(anonymous)
            }
        }

    private suspend fun startApproval(
        anonymous: Long,
        connection: NodeConnection,
        request: AuthorizationRequest,
        appName: String,
    ): CompletedApproval {
        val verifier = Requests.pkceVerifier()
        val challenge = Requests.pkceChallenge(verifier)
        val state = Requests.randomIdHex(16)
        val offer = request.toOfferJson(appName, challenge, state)
        val started =
            nativeReply(HarmionNative.connectStart(anonymous, offer.toString())) {
                it.getJSONObject("response")
            }
        val pending =
            PendingApproval(
                connectionId = started.getString("connection_id"),
                requestSecret = started.getString("request_secret"),
                verifier = verifier,
                nodeId = connection.nodeId,
                clusterId = connection.clusterId,
                createdAtMillis = System.currentTimeMillis(),
            )
        // Persist before opening the owner UI. A process death between these steps used to
        // leave an approval that the app could never complete.
        store.savePendingApproval(pending)
        openApprovalUi(pending)
        return CompletedApproval(
            connectionId = pending.connectionId,
            requestSecret = pending.requestSecret,
            reply = pollApproval(anonymous, pending),
        )
    }

    private suspend fun resumeApproval(
        anonymous: Long,
        pending: PendingApproval,
    ): CompletedApproval? {
        try {
            // Give an approval that landed just before restart a chance to finish silently.
            repeat(2) {
                when (approvalStatus(anonymous, pending)) {
                    "approved" ->
                        return CompletedApproval(
                            connectionId = pending.connectionId,
                            requestSecret = pending.requestSecret,
                            reply = completeApproval(anonymous, pending),
                        )
                    "denied", "expired", "completed" -> {
                        store.clearPendingApproval()
                        return null
                    }
                    else -> delay(700L)
                }
            }
            // The previous approval sheet is usually gone after process death. Ask for a new
            // token for the same connection request so the owner's approval still applies.
            try {
                openApprovalUi(pending)
            } catch (error: HarmionException) {
                if (error.code != "unknown_connection") throw error
                // The owner may have approved between the final poll and beginApproval.
                if (approvalStatus(anonymous, pending) == "approved") {
                    return CompletedApproval(
                        connectionId = pending.connectionId,
                        requestSecret = pending.requestSecret,
                        reply = completeApproval(anonymous, pending),
                    )
                }
                store.clearPendingApproval()
                return null
            }
            return CompletedApproval(
                connectionId = pending.connectionId,
                requestSecret = pending.requestSecret,
                reply = pollApproval(anonymous, pending),
            )
        } catch (error: HarmionException) {
            if (error.code == "unknown_connection") {
                store.clearPendingApproval()
                return null
            }
            throw error
        }
    }

    private suspend fun openApprovalUi(pending: PendingApproval) {
        val token = node.beginApproval(pending.connectionId, pending.requestSecret)
        withContext(Dispatchers.Main) { node.launchApproval(pending.connectionId, token) }
    }

    private suspend fun pollApproval(
        anonymous: Long,
        pending: PendingApproval,
    ): JSONObject {
        val deadline = System.currentTimeMillis() + APPROVAL_TIMEOUT_MILLIS
        while (System.currentTimeMillis() < deadline) {
            when (approvalStatus(anonymous, pending)) {
                "approved" -> return completeApproval(anonymous, pending)
                "denied" -> {
                    store.clearPendingApproval()
                    throw HarmionException("denied", "the owner denied this request")
                }
                "expired" -> {
                    store.clearPendingApproval()
                    throw HarmionException("approval_expired", "the approval request expired")
                }
                "completed" -> {
                    store.clearPendingApproval()
                    throw HarmionException("completed", "this request was already completed")
                }
                else -> delay(APPROVAL_POLL_MILLIS)
            }
        }
        // The decision can land just as the polling window closes. Check once more before
        // reporting a timeout; the node's connection request has a longer TTL on purpose.
        when (runCatching { approvalStatus(anonymous, pending) }.getOrNull()) {
            "approved" -> return completeApproval(anonymous, pending)
            "denied" -> {
                store.clearPendingApproval()
                throw HarmionException("denied", "the owner denied this request")
            }
            "expired" -> {
                store.clearPendingApproval()
                throw HarmionException("approval_expired", "the approval request expired")
            }
            "completed" -> {
                store.clearPendingApproval()
                throw HarmionException("completed", "this request was already completed")
            }
        }
        throw HarmionException("approval_timeout", "approval timed out")
    }

    private suspend fun approvalStatus(anonymous: Long, pending: PendingApproval): String =
        nativeReply(
            HarmionNative.connectStatus(
                anonymous,
                JSONObject()
                    .put("connection_id", pending.connectionId)
                    .put("request_secret", pending.requestSecret)
                    .toString(),
            ),
        ) { it.getJSONObject("response") }.optString("status")

    private suspend fun completeApproval(anonymous: Long, pending: PendingApproval): JSONObject =
        nativeReply(
            HarmionNative.connectComplete(
                anonymous,
                JSONObject()
                    .put("connection_id", pending.connectionId)
                    .put("request_secret", pending.requestSecret)
                    .put("code_verifier", pending.verifier)
                    .toString(),
            ),
        ) { it.getJSONObject("response") }

    private suspend fun finishApproval(
        connection: NodeConnection,
        approval: CompletedApproval,
    ): Authorization {
        val reply = approval.reply
        val stored =
            StoredCredentials(
                nodeId = connection.nodeId,
                clusterId = connection.clusterId,
                clientId = reply.getString("client_id"),
                accessToken = reply.getString("access_token"),
                refreshToken = reply.getString("refresh_token"),
                expiresAtMillis =
                    System.currentTimeMillis() + reply.optLong("expires_in", 600L) * 1000L,
                scope = reply.optString("scope"),
            )
        if (!stored.identity().matches(connection)) {
            throw HarmionException("not_authorized", "the node changed during approval")
        }
        // The approval is already consumed by connect-complete. Registering the
        // caller is still needed for approved discovery, but a transient rate
        // limit or a node restart must not discard the credentials the owner
        // just approved; otherwise the next attempt asks the owner again.
        var registered = node.registerCaller(approval.connectionId, approval.requestSecret)
        repeat(2) {
            if (registered) return@repeat
            delay(1_200L)
            registered = node.registerCaller(approval.connectionId, approval.requestSecret)
        }
        if (!registered) {
            android.util.Log.w(
                "HarmionSession",
                "caller registration failed after approval; keeping the issued credentials",
            )
        }
        withContext(NonCancellable) {
            // Refresh reads the saved credentials. Retire the old client before replacing them.
            val previous = store.load()?.identity()
            if (previous != null && previous.matches(connection) && previous.clientId != stored.clientId) {
                try {
                    callAuthorized(previous) { handle ->
                        nativeReply(HarmionNative.callRaw(handle, "revoke-self", "")) { Unit }
                    }
                } catch (error: HarmionException) {
                    if (error.code != "http_401") {
                        android.util.Log.w("HarmionSession", "Previous grant revocation failed: ${error.code}")
                    }
                }
            }
            installCredentials(stored)
            store.clearPendingApproval()
        }
        return Authorization(
            clientId = stored.clientId,
            accessToken = stored.accessToken,
            refreshToken = stored.refreshToken,
            expiresInSeconds = reply.optLong("expires_in", 600L),
            scope = stored.scope,
        )
    }

    private data class CompletedApproval(
        val connectionId: String,
        val requestSecret: String,
        val reply: JSONObject,
    )

    suspend fun supportsSaveBatch(expected: AuthorizationIdentity): Boolean = authed(expected) { handle ->
        nativeReply(HarmionNative.callRaw(handle, "capabilities", "")) { it.getJSONObject("response").optBoolean("save_batch_v1") }
    }

    /** The first request supplies the batch ID. Persist the returned bytes for explicit replay. */
    fun prepareBatch(requests: List<String>): String =
        nativeReply(HarmionNative.encodeBatch(JSONArray(requests).toString())) { it.getString("hex") }

    suspend fun saveBatch(encoded: String, count: Int, expected: AuthorizationIdentity): List<SaveResult> =
        authed(expected) { handle ->
            nativeReply(HarmionNative.callRaw(handle, "save-batch", encoded)) {
                val reply = it.getJSONObject("response")
                val items = reply.getJSONArray("results")
                if (!reply.optBoolean("saved") || items.length() != count) throw HarmionException("invalid_response", "invalid batch receipt")
                List(count) { index ->
                    saveResultFrom(items.getJSONObject(index)).also { item ->
                        if (item.editToken.isEmpty()) throw HarmionException("invalid_response", "missing batch edit token")
                    }
                }
            }
        }

    suspend fun save(requestJson: String): SaveResult = saveAuthed(requestJson, null)

    /** Saves only under [expected], including any retry after refreshing the access token. */
    suspend fun save(requestJson: String, expected: AuthorizationIdentity): SaveResult =
        saveAuthed(requestJson, expected)

    private suspend fun saveAuthed(requestJson: String, expected: AuthorizationIdentity?): SaveResult =
        authed(expected) { handle ->
            val response =
                nativeReply(HarmionNative.save(handle, requestJson)) {
                    it.getJSONObject("response")
                }
            saveResultFrom(response)
        }

    suspend fun createContent(
        body: String,
        attributes: Map<String, Any?> = emptyMap(),
        userAttributes: Map<String, String> = emptyMap(),
        kinds: List<String> = emptyList(),
        contentId: String = Requests.randomIdHex(),
        requestId: String = Requests.randomIdHex(),
        namespace: String = "app",
    ): SaveResult {
        val fields = mutableListOf(Requests.body(body))
        attributes.forEach { (key, value) -> fields += Requests.attribute(namespace, key, value) }
        userAttributes.forEach { (key, value) -> fields += Requests.attribute("user", key, value) }
        kinds.forEach { fields += Requests.kind(it) }
        return save(Requests.create(contentId, fields, requestId))
    }

    suspend fun editContent(
        contentId: String,
        token: String,
        body: String? = null,
        attributes: Map<String, Any?> = emptyMap(),
        kinds: List<String> = emptyList(),
        requestId: String = Requests.randomIdHex(),
        namespace: String = "app",
    ): SaveResult {
        val fields = mutableListOf<JSONObject>()
        body?.let { fields += Requests.body(it) }
        attributes.forEach { (key, value) -> fields += Requests.attribute(namespace, key, value) }
        kinds.forEach { fields += Requests.kind(it) }
        require(fields.isNotEmpty()) { "edit needs at least one changed field" }
        return save(Requests.edit(contentId, token, fields, requestId))
    }

    suspend fun deleteContent(
        contentId: String,
        token: String,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult = save(Requests.delete(contentId, token, requestId))

    /** Removes one attribute while keeping the rest of the Content. */
    /** Adds or removes one Content kind, such as `template`. */
    suspend fun setKind(
        contentId: String,
        token: String,
        kind: String,
        member: Boolean,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult =
        save(
            Requests.edit(
                contentId,
                token,
                listOf(Requests.kind(kind, member)),
                requestId,
            ),
        )

    suspend fun clearAttribute(
        contentId: String,
        token: String,
        namespace: String,
        key: String,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult =
        save(
            Requests.edit(
                contentId,
                token,
                listOf(Requests.unsetAttribute(namespace, key)),
                requestId,
            ),
        )


    suspend fun saveOriginals(request: String, descriptors: List<String>, expected: AuthorizationIdentity): SaveResult =
        authed(expected) { handle -> nativeReply(HarmionNative.saveOriginals(handle, request, descriptors.joinToString(","))) { saveResultFrom(it.getJSONObject("response")) } }

    suspend fun prepareOriginal(id: String, name: String, media: String, data: ByteArray, expected: AuthorizationIdentity): String =
        authed(expected) { handle -> nativeReply(HarmionNative.prepareOriginal(handle, id, name, media, data)) { it.getJSONObject("response").getString("descriptor") } }

    suspend fun readOriginal(id: String, size: Int, expected: AuthorizationIdentity? = null): ByteArray {
        require(size in 0..10 * 1024 * 1024)
        return authed(expected) { handle ->
            val bytes = ByteArray(size)
            nativeReply(HarmionNative.readOriginal(handle, id, bytes)) { bytes }
        }
    }

    suspend fun get(contentId: String): JSONObject = getAuthed(contentId, null)

    /** Reads only under [expected], including any retry after refreshing the access token. */
    suspend fun get(contentId: String, expected: AuthorizationIdentity): JSONObject =
        getAuthed(contentId, expected)

    private suspend fun getAuthed(contentId: String, expected: AuthorizationIdentity?): JSONObject =
        authed(expected) { handle ->
            nativeReply(HarmionNative.get(handle, contentId)) { it.getJSONObject("response") }
        }

    suspend fun query(condition: JSONObject, limit: Int = 32): QueryPage =
        authed { handle ->
            val response =
                nativeReply(HarmionNative.query(handle, condition.toString(), limit)) { it }
            val items =
                response.optJSONArray("items")?.let { array ->
                    (0 until array.length()).map { array.getJSONObject(it) }
                } ?: emptyList()
            QueryPage(items = items, next = pageCursor(response))
        }

    /**
     * Standard node Search API. [fields] is the ordered list of visible fields
     * to search; an empty list means body only. The returned items carry their
     * requested field excerpts, and [SearchPage.next] continues the same fixed
     * result set while the node retains it.
     */
    suspend fun search(
        text: String,
        fields: List<JSONObject> = emptyList(),
        condition: JSONObject = Requests.and(),
        limit: Int = 32,
    ): SearchPage =
        authed { handle ->
            val response =
                nativeReply(
                    HarmionNative.search(
                        handle,
                        text,
                        JSONArray(fields).toString(),
                        condition.toString(),
                        limit,
                    ),
                ) { it }
            searchPageFrom(response)
        }

    suspend fun searchNext(cursor: String, limit: Int = 32): SearchPage =
        authed { handle ->
            val response =
                nativeReply(HarmionNative.searchNext(handle, cursor, limit)) { it }
            searchPageFrom(response)
        }

    /** A complete paginated read, scoped to the same principal across pages. */
    suspend fun queryAll(condition: JSONObject, expected: AuthorizationIdentity): List<JSONObject> {
        val items = mutableListOf<JSONObject>()
        var cursor: String? = null
        do {
            val next = cursor
            val page = authed(expected) { handle ->
                val reply = if (next == null) HarmionNative.query(handle, condition.toString(), 32)
                    else HarmionNative.queryNext(handle, next, 32)
                nativeReply(reply) { it }
            }
            val rows = page.getJSONArray("items")
            for (index in 0 until rows.length()) items.add(rows.getJSONObject(index))
            cursor = if (page.isNull("next")) null else page.getString("next")
        } while (cursor != null)
        return items
    }

    /** Owner-only historical replication confirmation. */
    suspend fun syncStatus(updateId: String? = null): JSONObject =
        authed { handle ->
            nativeReply(HarmionNative.syncStatus(handle, updateId.orEmpty())) {
                it.getJSONObject("response")
            }
        }

    /**
     * Live subscription. A reset (process restart, expired cursor or changed
     * grants) is reported and then re-subscribed after fetching a new snapshot.
     */
    fun observe(condition: JSONObject): Flow<SubscriptionEvent> = observeAuthed(condition, null)

    /** Observes only under [expected]. After a 401 refresh, collection fails with `reauthorize`. */
    fun observe(condition: JSONObject, expected: AuthorizationIdentity): Flow<SubscriptionEvent> =
        observeAuthed(condition, expected)

    /**
     * Persistent subscription observation.
     *
     * Emits the stored snapshot (or [CachedSubscriptionEvent.Unavailable]) from
     * the stored credentials before any node or token work, then checks the
     * authorization against the current node and opens the live stream. Mote
     * also calls [Harmion.loadSaved] on cold start to avoid waiting for the flow
     * to start.
     *
     * A reset emits [CachedSubscriptionEvent.Refetching] and keeps the previous
     * snapshot visible; the replacement becomes visible only after the new
     * `snapshot_end`.
     */
    fun observeCached(condition: JSONObject): Flow<CachedSubscriptionEvent> =
        observeCachedAuthed(condition, null)

    fun observeCached(condition: JSONObject, expected: AuthorizationIdentity): Flow<CachedSubscriptionEvent> =
        observeCachedAuthed(condition, expected)

    private fun observeCachedAuthed(
        condition: JSONObject,
        expected: AuthorizationIdentity?,
    ): Flow<CachedSubscriptionEvent> = flow {
        val conditionJson = condition.toString()
        var identity = expected

        // Offline-first: emit the stored snapshot using the stored credentials before
        // any node or token work. The live loop below reopens it under the checked
        // authorization and resumes from its cursor.
        val stored = try {
            withContext(Dispatchers.IO) { store.load() }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }
        val local = stored?.identity()
        if (local != null && (expected == null || local == expected)) {
            try {
                val opened = withContext(Dispatchers.IO) { openCache(local, conditionJson) }
                try {
                    if (opened.state == "unavailable") {
                        emit(CachedSubscriptionEvent.Unavailable)
                    } else {
                        emit(
                            CachedSubscriptionEvent.Snapshot(
                                opened.items,
                                opened.savedAtMicros ?: 0L,
                                live = false,
                            ),
                        )
                    }
                } finally {
                    withContext(NonCancellable + Dispatchers.IO) {
                        runCatching { nativeReply(HarmionNative.cacheClose(0L, opened.handle)) { it } }
                    }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                emit(CachedSubscriptionEvent.Unavailable)
            }
        } else {
            emit(CachedSubscriptionEvent.Unavailable)
        }
        while (true) {
            var subscription: LiveCachedSubscription? = null
            var unattachedCache = 0L
            try {
                val auth = serialized {
                    ensureRunning()
                    readyAuthorization(identity)
                }
                identity = auth.stored.identity()
                val opened = withContext(Dispatchers.IO) {
                    openCache(auth.stored.identity(), conditionJson)
                }
                unattachedCache = opened.handle
                var index = if (opened.state == "unavailable") null else opened.items.toMutableMap()
                val live = serialized {
                    ensureRunning()
                    val current = readyAuthorization(identity)
                    identity = current.stored.identity()
                    val handle = connect(current)
                    try {
                        nativeReply(HarmionNative.cacheSubscribe(handle, opened.handle)) { }
                    } catch (error: Throwable) {
                        HarmionNative.close(handle)
                        throw error
                    }
                    // Ownership of the cache handle transfers to the live subscription.
                    unattachedCache = 0L
                    LiveCachedSubscription(
                        handle = handle,
                        cache = opened.handle,
                        identity = current.stored.identity(),
                        accessToken = current.stored.accessToken,
                    )
                }
                subscription = live
                var resets = 0
                while (true) {
                    val event = try {
                        withContext(Dispatchers.IO) {
                            nativeReply(HarmionNative.cacheNext(live.handle, live.cache)) { it }
                        }
                    } catch (error: HarmionException) {
                        if (error.code != "http_401") throw error
                        serialized<Nothing> { subscriptionExpired(live.identity, live.accessToken, error) }
                    }
                    // Don't publish a result from a poll spanning a change of authorization.
                    serialized { checkedAuthorization(live.identity) }
                    when (val kind = event.getString("kind")) {
                        "snapshot_chunk" -> Unit
                        "snapshot_end" -> {
                            resets = 0
                            val contents = jsonContents(event.optJSONObject("contents"))
                            index = contents.toMutableMap()
                            emit(
                                CachedSubscriptionEvent.Snapshot(
                                    contents,
                                    event.optLong("saved_at_micros", 0L),
                                    live = true,
                                ),
                            )
                        }
                        "changes" -> {
                            val updated =
                                index ?: throw HarmionException("invalid_response", "change before snapshot")
                            strings(event, "removed").forEach(updated::remove)
                            updated.putAll(jsonContents(event.optJSONObject("contents")))
                            index = updated
                            emit(
                                CachedSubscriptionEvent.Snapshot(
                                    updated.toMap(),
                                    event.optLong("saved_at_micros", 0L),
                                    live = true,
                                ),
                            )
                        }
                        "idle" -> Unit
                        // The native cache keeps the previous file visible while it
                        // starts a fresh staged subscription.
                        "reset_required" -> {
                            if (++resets > 3) {
                                throw HarmionException(
                                    "subscription_reset_limit",
                                    "too many subscription resets",
                                )
                            }
                            emit(CachedSubscriptionEvent.Refetching)
                        }
                        else -> throw HarmionException("invalid_response", "unknown event $kind")
                    }
                }
            } finally {
                subscription?.let { live ->
                    withContext(NonCancellable + Dispatchers.IO) {
                        try {
                            runCatching { nativeReply(HarmionNative.cacheClose(live.handle, live.cache)) { it } }
                        } finally {
                            HarmionNative.close(live.handle)
                        }
                    }
                }
                if (unattachedCache != 0L) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        runCatching {
                            nativeReply(HarmionNative.cacheClose(0L, unattachedCache)) { it }
                        }
                    }
                }
            }
            delay(RESET_DELAY_MILLIS)
        }
    }

    private fun openCache(identity: AuthorizationIdentity, condition: String): NativeCache {
        val reply =
            nativeReply(
                HarmionNative.cacheOpen(
                    context.noBackupFilesDir.absolutePath,
                    identity.scopeJson(),
                    condition,
                ),
            ) { it }
        val handle = reply.optLong("cache", 0L)
        return try {
            NativeCache(
                handle = handle,
                state = reply.optString("state"),
                items = jsonContents(reply.optJSONObject("items")),
                savedAtMicros =
                    if (reply.has("saved_at_micros") && !reply.isNull("saved_at_micros")) {
                        reply.getLong("saved_at_micros")
                    } else {
                        null
                    },
            )
        } catch (error: Exception) {
            if (handle != 0L) {
                runCatching { nativeReply(HarmionNative.cacheClose(0L, handle)) { it } }
            }
            throw error
        }
    }

    private fun observeAuthed(
        condition: JSONObject,
        expected: AuthorizationIdentity?,
    ): Flow<SubscriptionEvent> = flow {
        val conditionJson = condition.toString()
        var identity = expected
        while (true) {
            var subscription: LiveSubscription? = null
            try {
                serialized {
                    ensureRunning()
                    val auth = readyAuthorization(identity)
                    identity = auth.stored.identity()
                    // Publish before leaving the IO context: cancellation may discard its result.
                    subscription = openSubscription(auth, conditionJson)
                }
                val live = checkNotNull(subscription)
                while (true) {
                    val event = try {
                        // The long poll must not hold sessionMutex or delay saves.
                        withContext(Dispatchers.IO) {
                            nativeReply(HarmionNative.subscriptionNext(live.handle, live.id)) { it }
                        }
                    } catch (error: HarmionException) {
                        if (error.code != "http_401") throw error
                        serialized<Nothing> { subscriptionExpired(live.identity, live.accessToken, error) }
                    }
                    // Don't publish a result from a poll spanning a change of authorization.
                    serialized { checkedAuthorization(live.identity) }
                    when (val kind = event.getString("kind")) {
                        "snapshot_chunk" -> emit(SubscriptionEvent.SnapshotChunk)
                        "snapshot_end" ->
                            emit(SubscriptionEvent.SnapshotEnd(jsonContents(event.optJSONObject("contents"))))
                        "changes" ->
                            emit(
                                SubscriptionEvent.Changes(
                                    upserted = strings(event, "upserted"),
                                    removed = strings(event, "removed"),
                                    contents = jsonContents(event.optJSONObject("contents")),
                                ),
                            )
                        "idle" -> emit(SubscriptionEvent.Idle)
                        "reset_required" -> {
                            emit(SubscriptionEvent.ResetRequired)
                            break
                        }
                        else -> throw HarmionException("invalid_response", "unknown event $kind")
                    }
                }
            } finally {
                subscription?.let { live ->
                    withContext(NonCancellable + Dispatchers.IO) {
                        try {
                            HarmionNative.unsubscribe(live.handle, live.id)
                        } finally {
                            HarmionNative.close(live.handle)
                        }
                    }
                }
            }
            delay(RESET_DELAY_MILLIS)
        }
    }

    /** Each subscription owns an independent native handle until its final unsubscribe. */
    private data class LiveSubscription(
        val handle: Long,
        val id: Long,
        val identity: AuthorizationIdentity,
        val accessToken: String,
    )

    /** The cache handle owns the native subscription and its resume cursor. */
    private data class LiveCachedSubscription(
        val handle: Long,
        val cache: Long,
        val identity: AuthorizationIdentity,
        val accessToken: String,
    )

    private suspend fun openSubscription(auth: CheckedAuthorization, condition: String): LiveSubscription {
        currentCoroutineContext().ensureActive()
        val ownedHandle = connect(auth)
        try {
            val id = nativeReply(HarmionNative.subscribe(ownedHandle, condition)) {
                it.getLong("subscription")
            }
            return LiveSubscription(ownedHandle, id, auth.stored.identity(), auth.stored.accessToken)
        } catch (error: Throwable) {
            HarmionNative.close(ownedHandle)
            if (error is HarmionException && error.code == "http_401") {
                subscriptionExpired(auth.stored.identity(), auth.stored.accessToken, error)
            }
            throw error
        }
    }

    private suspend fun subscriptionExpired(
        identity: AuthorizationIdentity,
        failedAccess: String,
        error: HarmionException,
    ): Nothing {
        refreshAfterFailure(identity, failedAccess)
        throw HarmionException("reauthorize", "subscription authorization expired; reconnect", error)
    }

    private fun strings(json: JSONObject, name: String): List<String> {
        val array = json.optJSONArray(name) ?: return emptyList()
        return (0 until array.length()).map { array.getString(it) }
    }

    private suspend fun <T> serialized(block: suspend () -> T): T =
        withContext(Dispatchers.IO) { sessionMutex.withLock { block() } }

    private fun ensureRunning() {
        if (handle.get() == CLOSED_HANDLE || !node.ensureRunning()) {
            throw HarmionException("node_unavailable", "the Harmion node could not start")
        }
    }

    /** The runtime reports running slightly before discovery is published. */
    private suspend fun awaitConnection(): NodeConnection {
        var last: HarmionException? = null
        repeat(6) {
            if (handle.get() == CLOSED_HANDLE) {
                throw HarmionException("node_unavailable", "the Harmion session is closed")
            }
            try {
                return node.connectionInfo()
            } catch (error: HarmionException) {
                last = error
                delay(600)
            }
        }
        throw HarmionException(
            "node_unavailable",
            last?.message ?: "node discovery is not ready",
            last,
        )
    }

    private fun StoredCredentials.identity(): AuthorizationIdentity =
        AuthorizationIdentity(clusterId = clusterId, nodeId = nodeId, clientId = clientId)

    private fun AuthorizationIdentity.matches(connection: NodeConnection): Boolean =
        nodeId == connection.nodeId && clusterId == connection.clusterId

    private data class CheckedAuthorization(val connection: NodeConnection, val stored: StoredCredentials)

    // All authorization/handle transitions below run on IO with sessionMutex held.
    private suspend fun checkedAuthorization(expected: AuthorizationIdentity? = null): CheckedAuthorization {
        val connection = awaitConnection()
        val stored = checkedCredentials(expected)
        if (!stored.identity().matches(connection)) {
            throw HarmionException("not_authorized", "the authorization belongs to another node or cluster")
        }
        val active = credentials
        if (active != stored) {
            // Same identity with a different token: don't use a stale cached native handle.
            invalidate()
            credentials = stored
        }
        return CheckedAuthorization(connection, stored)
    }

    private fun checkedCredentials(expected: AuthorizationIdentity?): StoredCredentials {
        val stored = store.load() ?: throw HarmionException("not_authorized", "call authorize() first")
        val identity = stored.identity()
        val active = credentials
        if ((expected != null && expected != identity) || (active != null && active.identity() != identity)) {
            throw HarmionException("not_authorized", "the authorization identity changed")
        }
        return stored
    }

    private suspend fun readyAuthorization(expected: AuthorizationIdentity?): CheckedAuthorization {
        val auth = checkedAuthorization(expected)
        return if (System.currentTimeMillis() >= auth.stored.expiresAtMillis - EXPIRY_SKEW_MILLIS) {
            refresh(auth)
        } else {
            auth
        }
    }

    private suspend fun <T> authed(expected: AuthorizationIdentity? = null, block: (Long) -> T): T =
        serialized { callAuthorized(expected, block) }

    // Caller holds sessionMutex (including authorize's credential replacement).
    private suspend fun <T> callAuthorized(expected: AuthorizationIdentity?, block: (Long) -> T): T {
        ensureRunning()
        val first = readyAuthorization(expected)
        currentCoroutineContext().ensureActive()
        return try {
            block(ensureHandle(first))
        } catch (error: HarmionException) {
            if (error.code != "http_401") throw error
            val second = refreshAfterFailure(first.stored.identity(), first.stored.accessToken)
            currentCoroutineContext().ensureActive()
            block(ensureHandle(second))
        }
    }

    private fun connect(auth: CheckedAuthorization): Long =
        nativeReply(
            HarmionNative.connectWithClient(
                auth.connection.discoveryJson(),
                auth.stored.accessToken,
                auth.stored.identity().clientId,
            ),
        ) { it.getLong("handle") }

    private fun ensureHandle(auth: CheckedAuthorization): Long {
        if (handleConnection != auth.connection) invalidate()
        val existing = handle.get()
        if (existing == CLOSED_HANDLE) {
            throw HarmionException("node_unavailable", "the Harmion session is closed")
        }
        if (existing != 0L) return existing
        val opened = connect(auth)
        if (!handle.compareAndSet(0L, opened)) {
            HarmionNative.close(opened)
            throw HarmionException("node_unavailable", "the Harmion session is closed")
        }
        handleConnection = auth.connection
        return opened
    }

    /** Reuse the winner's credentials when a subscription raced another refresh. */
    private suspend fun refreshAfterFailure(
        expected: AuthorizationIdentity,
        failedAccess: String,
    ): CheckedAuthorization {
        val auth = checkedAuthorization(expected)
        if (auth.stored.accessToken != failedAccess) return auth
        invalidate()
        return refresh(auth)
    }

    private suspend fun refresh(auth: CheckedAuthorization): CheckedAuthorization {
        currentCoroutineContext().ensureActive()
        // The server rotates the refresh token. Don't lose its replacement to cancellation.
        return withContext(NonCancellable) {
            val stored = auth.stored
            val connection = auth.connection
            val origin = connection.oauthOrigin
                ?: throw HarmionException("not_authorized", "the node has no OAuth origin")
            val root = connection.oauthRoot
                ?: throw HarmionException("not_authorized", "the node has no OAuth trust root")
            val reply = nativeReply(
                HarmionNative.oauthRefresh(origin, root.toHex(), stored.clientId, stored.refreshToken),
            ) { it }
            val current = checkedAuthorization(stored.identity())
            if (current.stored != stored) return@withContext current
            val refreshed = stored.copy(
                accessToken = reply.getString("access_token"),
                refreshToken = reply.getString("refresh_token"),
                expiresAtMillis =
                    System.currentTimeMillis() + reply.optLong("expires_in", 600L) * 1000L,
                scope = reply.optString("scope", stored.scope),
            )
            installCredentials(refreshed)
            current.copy(stored = checkedCredentials(stored.identity()))
        }
    }

    private fun installCredentials(stored: StoredCredentials) {
        store.save(stored)
        invalidate()
        credentials = stored
    }

    private fun invalidate() {
        val previous = handle.getAndUpdate { if (it == CLOSED_HANDLE) CLOSED_HANDLE else 0L }
        if (previous > 0L) HarmionNative.close(previous)
        handleConnection = null
    }

    override fun close() {
        synchronized(foregroundLock) {
            foregroundJob?.cancel()
            foregroundJob = null
        }
        foregroundScope.cancel()
        val previous = handle.getAndSet(CLOSED_HANDLE)
        if (previous > 0L) HarmionNative.close(previous)
        node.close()
    }

    private companion object {
        const val CLOSED_HANDLE = -1L
        const val APPROVAL_TIMEOUT_MILLIS = 12 * 60 * 1000L
        const val PENDING_APPROVAL_TTL_MILLIS = 15 * 60 * 1000L
        const val APPROVAL_POLL_MILLIS = 1000L
        const val EXPIRY_SKEW_MILLIS = 60 * 1000L
        const val FOREGROUND_HEARTBEAT_MILLIS = 60 * 1000L
        const val RESET_DELAY_MILLIS = 1000L
    }
}

/** Entry point. */
object Harmion {
    /** Binds to the node app and returns a session bound to it. */
    suspend fun connect(context: Context): HarmionSession {
        val node = NodeClient.bind(context)
        return HarmionSession(context.applicationContext, node, TokenStore(context.applicationContext))
    }

    /**
     * Restores the last complete snapshot for the stored authorization without
     * contacting the node. Returns null when no snapshot was ever stored for
     * that principal and condition; an empty result is a real saved snapshot.
     * Reads the cache file, so call this off the main thread.
     */
    fun loadSaved(context: Context, condition: JSONObject): SavedSubscription? {
        val application = context.applicationContext
        val stored = TokenStore(application).load() ?: return null
        val identity = stored.authorizationIdentity()
        var handle = 0L
        return try {
            val reply =
                nativeReply(
                    HarmionNative.cacheOpen(
                        application.noBackupFilesDir.absolutePath,
                        identity.scopeJson(),
                        condition.toString(),
                    ),
                ) { it }
            handle = reply.optLong("cache", 0L)
            if (reply.optString("state") == "unavailable") {
                null
            } else {
                SavedSubscription(
                    identity = identity,
                    items = jsonContents(reply.optJSONObject("items")),
                    savedAtMicros =
                        if (reply.has("saved_at_micros") && !reply.isNull("saved_at_micros")) {
                            reply.getLong("saved_at_micros")
                        } else {
                            0L
                        },
                )
            }
        } catch (_: HarmionException) {
            null
        } finally {
            if (handle != 0L) {
                runCatching { nativeReply(HarmionNative.cacheClose(0L, handle)) { it } }
            }
        }
    }
}

internal fun StoredCredentials.authorizationIdentity(): AuthorizationIdentity =
    AuthorizationIdentity(clusterId = clusterId, nodeId = nodeId, clientId = clientId)
