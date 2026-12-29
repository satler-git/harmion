package org.harmion.sdk

import android.content.Context
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONObject

/**
 * Authorized client session for one node.
 *
 * [authorize] runs the existing integrated connection flow: the app starts a
 * request, the node's approval activity lets the owner review it, and the app
 * completes the PKCE exchange. Tokens live in Keystore-encrypted storage and are
 * refreshed without extending the owner-approved absolute expiry.
 */
class HarmionSession internal constructor(
    internal val cacheDirectory: String,
    internal val node: NodeControl,
    internal val store: CredentialStore,
    internal val bridge: SessionBridge = NativeSessionBridge,
) : AutoCloseable {
    // One session owns this app's authorization. Separate sessions/processes
    // sharing TokenStore are not serialized by this mutex.
    private val sessionMutex = Mutex()
    // close() cannot wait on the coroutine mutex (authorize may need Main).
    internal val handle = AtomicLong()
    internal var handleConnection: NodeConnection? = null
    internal var credentials: StoredCredentials? = null
    /**
     * Discovery for the node currently bound to this session. One session talks
     * to one running node; the cache is cleared on any transport/auth failure,
     * session close and every reconnect attempt so a restarted node's new port
     * and certificate are fetched again.
     */
    private val connectionCache = AtomicReference<NodeConnection?>(null)
    // Native client/subscription/cache handles opened by this session. close()
    // drains this registry so a cancelled or abandoned flow cannot leak handles
    // into the native MAX_CLIENTS table.
    private val resourceLock = Any()
    private val resources = mutableMapOf<Long, SessionResource>()
    private var resourcesClosed = false
    private val nextResourceId = AtomicLong()
    // Foreground heartbeats refresh the node-side client lease. The lease is a
    // deadline, so a killed process expires without leaving a permanent hold.
    private val foregroundScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val foregroundLock = Any()
    private var foregroundJob: Job? = null
    private val foregroundGeneration = AtomicLong()

    fun status(): NodeStatus =
        try {
            node.status().also { status -> if (!status.running) clearConnectionCache() }
        } catch (error: HarmionException) {
            if (error.invalidatesConnectionCache()) clearConnectionCache()
            throw error
        }

    /**
     * Asks the node for an early sync pass. The node still applies its own
     * scheduling policy; this is not an owner-confirmed manual sync.
     */
    suspend fun requestSync() =
        try {
            withContext(Dispatchers.IO) { node.requestSync() }
        } catch (error: HarmionException) {
            if (error.invalidatesConnectionCache()) clearConnectionCache()
            throw error
        }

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
                        runCatching {
                            if (!node.ensureRunning()) clearConnectionCache()
                        }
                        delay(FOREGROUND_HEARTBEAT_MILLIS)
                    }
                }
        }
    }

    fun nodeSummary(): JSONObject =
        try {
            node.nodeSummary()
        } catch (error: HarmionException) {
            if (error.invalidatesConnectionCache()) clearConnectionCache()
            throw error
        }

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
        nativeReply(bridge.callRaw(handle, "permissions", "")) { it.getJSONObject("response") }
    }

    suspend fun authorize(request: AuthorizationRequest, appName: String): Authorization =
        authorizeFlow(request, appName)

    suspend fun supportsSaveBatch(expected: AuthorizationIdentity): Boolean =
        supportsSaveBatchFor(expected)

    /** The first request supplies the batch ID. Persist the returned bytes for explicit replay. */
    fun prepareBatch(requests: List<String>): String = encodeBatchRequests(requests)

    suspend fun saveBatch(encoded: String, count: Int, expected: AuthorizationIdentity): List<SaveResult> =
        saveBatchRequest(encoded, count, expected)

    suspend fun save(requestJson: String): SaveResult = saveContent(requestJson, null)

    /** Saves only under [expected], including any retry after refreshing the access token. */
    suspend fun save(requestJson: String, expected: AuthorizationIdentity): SaveResult =
        saveContent(requestJson, expected)

    suspend fun createContent(
        body: String,
        attributes: Map<String, Any?> = emptyMap(),
        userAttributes: Map<String, String> = emptyMap(),
        kinds: List<String> = emptyList(),
        contentId: String = Requests.randomIdHex(),
        requestId: String = Requests.randomIdHex(),
        namespace: String = "app",
    ): SaveResult = createContentRequest(
        body = body,
        attributes = attributes,
        userAttributes = userAttributes,
        kinds = kinds,
        contentId = contentId,
        requestId = requestId,
        namespace = namespace,
    )

    suspend fun editContent(
        contentId: String,
        token: String,
        body: String? = null,
        attributes: Map<String, Any?> = emptyMap(),
        kinds: List<String> = emptyList(),
        requestId: String = Requests.randomIdHex(),
        namespace: String = "app",
    ): SaveResult = editContentRequest(
        contentId = contentId,
        token = token,
        body = body,
        attributes = attributes,
        kinds = kinds,
        requestId = requestId,
        namespace = namespace,
    )

    suspend fun deleteContent(
        contentId: String,
        token: String,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult = deleteContentRequest(contentId, token, requestId)

    /** Removes one attribute while keeping the rest of the Content. */
    /** Adds or removes one Content kind, such as `template`. */
    suspend fun setKind(
        contentId: String,
        token: String,
        kind: String,
        member: Boolean,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult = setKindRequest(contentId, token, kind, member, requestId)

    suspend fun clearAttribute(
        contentId: String,
        token: String,
        namespace: String,
        key: String,
        requestId: String = Requests.randomIdHex(),
    ): SaveResult = clearAttributeRequest(contentId, token, namespace, key, requestId)

    suspend fun saveOriginals(request: String, descriptors: List<String>, expected: AuthorizationIdentity): SaveResult =
        saveOriginalsRequest(request, descriptors, expected)

    suspend fun prepareOriginal(id: String, name: String, media: String, data: ByteArray, expected: AuthorizationIdentity): String =
        prepareOriginalRequest(id, name, media, data, expected)

    suspend fun readOriginal(id: String, size: Int, expected: AuthorizationIdentity? = null): ByteArray =
        readOriginalBytes(id, size, expected)

    suspend fun get(contentId: String): JSONObject = getContent(contentId, null)

    /** Reads only under [expected], including any retry after refreshing the access token. */
    suspend fun get(contentId: String, expected: AuthorizationIdentity): JSONObject =
        getContent(contentId, expected)

    suspend fun query(condition: JSONObject, limit: Int = 32): QueryPage =
        queryContent(condition, limit)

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
    ): SearchPage = searchContent(text, fields, condition, limit)

    suspend fun searchNext(cursor: String, limit: Int = 32): SearchPage =
        searchNextContent(cursor, limit)

    /** A complete paginated read, scoped to the same principal across pages. */
    suspend fun queryAll(condition: JSONObject, expected: AuthorizationIdentity): List<JSONObject> =
        queryAllContent(condition, expected)

    /**
     * Live subscription. A reset (process restart, expired cursor or changed
     * grants) is reported and then re-subscribed after fetching a new snapshot.
     */
    fun observe(condition: JSONObject): Flow<SubscriptionEvent> = observeEvents(condition, null)

    /** Observes only under [expected]. After a 401 refresh, collection fails with `reauthorize`. */
    fun observe(condition: JSONObject, expected: AuthorizationIdentity): Flow<SubscriptionEvent> =
        observeEvents(condition, expected)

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
        observeCachedEvents(condition, null)

    fun observeCached(condition: JSONObject, expected: AuthorizationIdentity): Flow<CachedSubscriptionEvent> =
        observeCachedEvents(condition, expected)

    /**
     * Observes the cached subscription using a snapshot opened by
     * [Harmion.openSaved]. The flow takes ownership of [preloaded] and reuses
     * its open cache handle for the live subscription when the principal
     * matches.
     */
    fun observeCached(
        condition: JSONObject,
        expected: AuthorizationIdentity,
        preloaded: PreloadedSubscription?,
    ): Flow<CachedSubscriptionEvent> =
        observeCachedEvents(condition, expected, preloaded)

    internal suspend fun <T> serialized(block: suspend () -> T): T =
        withContext(Dispatchers.IO) { sessionMutex.withLock { block() } }

    override fun close() {
        synchronized(foregroundLock) {
            foregroundJob?.cancel()
            foregroundJob = null
        }
        foregroundScope.cancel()
        clearConnectionCache()
        val drained =
            synchronized(resourceLock) {
                resourcesClosed = true
                resources.values.toList().also { resources.clear() }
            }
        val previous = handle.getAndSet(CLOSED_HANDLE)
        if (previous > 0L) HarmionNative.close(previous)
        drained.forEach { resource -> runCatching { resource.release() } }
        node.close()
    }

    /** Registers a native handle group owned by this session. Null once closed. */
    internal fun trackResource(): SessionResource? =
        synchronized(resourceLock) {
            if (resourcesClosed || handle.get() == CLOSED_HANDLE) return null
            val id = nextResourceId.incrementAndGet()
            SessionResource(bridge) {
                synchronized(resourceLock) { resources.remove(id) }
            }.also { resources[id] = it }
        }

    internal fun cachedConnection(): NodeConnection? = connectionCache.get()

    internal fun cacheConnection(connection: NodeConnection) {
        connectionCache.compareAndSet(null, connection)
    }

    internal fun clearConnectionCache() {
        connectionCache.set(null)
    }

    internal companion object {
        const val CLOSED_HANDLE = -1L
        private const val FOREGROUND_HEARTBEAT_MILLIS = 60 * 1000L
    }
}
