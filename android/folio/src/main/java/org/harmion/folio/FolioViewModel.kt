package org.harmion.folio

import android.app.Application
import android.util.Log
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.retryWhen
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.AuthorizationRequest
import org.harmion.sdk.CachedSubscriptionEvent
import org.harmion.folio.core.parseTemplate as coreParseTemplate
import org.harmion.folio.core.CollectionTerm
import org.harmion.folio.core.collectionMembers
import org.harmion.sdk.Filter
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.Requests
import org.harmion.sdk.SaveResult
import java.time.LocalDate
import org.json.JSONObject

private const val WIKI = "wiki"
private const val CONNECT_TIMEOUT_MS = 8_000L
// A resumed subscription with no changes is confirmed by the node's 20-second idle reply.
private const val SNAPSHOT_TIMEOUT_MS = 35_000L
private const val STATUS_TIMEOUT_MS = 5_000L
private const val DEBOUNCE_MS = 700L
private const val SEARCH_DEBOUNCE_MS = 150L
private const val SEARCH_PAGE = 32
private const val SEARCH_LIMIT = 50
private val SUBSCRIPTION_RETRY_CODES =
    setOf("transport", "io", "timeout", "node_unavailable", "http_503", "reauthorize")

/** The node answers a stale or missing edit token with one of these. */
private val TOKEN_RETRY_CODES =
    setOf("http_400", "invalid_request", "http_410", "token_expired")

/** A body write the node refused; it is not merely an unknown outcome. */
private val REJECTED_WRITE_CODES =
    setOf(
        "http_400", "http_403", "http_404", "http_409", "http_413",
        "invalid_request", "forbidden", "not_found", "request_id_reuse",
    )

/** What happened to a body write whose earlier result was not known. */
internal enum class BodyWriteRecovery { None, Recovered, NotCommitted, Blocked, Unknown }

/** Classify a failed retry of an earlier body write. */
internal fun recoveryAfterWriteFailure(code: String?): BodyWriteRecovery =
    when {
        code == null -> BodyWriteRecovery.Unknown
        code in TOKEN_RETRY_CODES -> BodyWriteRecovery.NotCommitted
        code in REJECTED_WRITE_CODES -> BodyWriteRecovery.Blocked
        else -> BodyWriteRecovery.Unknown
    }

/** The exact request sent for a write, so a lost receipt can be retried. */
private data class UnresolvedBodyWrite(
    val requestId: String,
    val token: String,
    val body: String?,
    val requestJson: String,
    val descriptors: List<String> = emptyList(),
)

/** A page this device created that no subscription snapshot has confirmed yet. */
internal data class PendingCreate(val page: Page, val at: Long)

internal const val PENDING_CREATE_TTL_MICROS = 300_000_000L

/**
 * Keeps a locally created page in the page set until a snapshot contains it.
 * A snapshot captured before the create can arrive after it; without this the
 * page disappears from the list and links to it stay unresolved.
 */
internal fun retainPendingCreates(
    incoming: List<Page>,
    current: List<Page>,
    pending: Map<String, PendingCreate>,
    now: Long,
    confirm: Boolean = false,
    ttlMicros: Long = PENDING_CREATE_TTL_MICROS,
): Pair<List<Page>, Map<String, PendingCreate>> {
    val incomingIds = incoming.mapTo(HashSet()) { it.id }
    val kept =
        pending.filterValues { entry ->
            now - entry.at <= ttlMicros &&
                (!confirm || entry.page.id !in incomingIds)
        }
    val protected =
        kept.values
            .mapNotNull { entry -> current.firstOrNull { it.id == entry.page.id } ?: entry.page }
            .filter { it.id !in incomingIds }
    return if (protected.isEmpty()) incoming to kept else (incoming + protected) to kept
}

/** Microseconds since the epoch, as the node reports them. */
private fun nowMicros(): Long = System.currentTimeMillis() * 1000

class FolioViewModel(app: Application) : AndroidViewModel(app) {

    enum class Status { Connecting, AwaitingApproval, Denied, Failed, Ready }

    /** The screen a page was opened from, used to restore it on Back. */
    enum class Origin { Home, AllPages, Search }

    data class Tab(
        val key: Long,
        val page: String?,
        val history: List<String>,
        val forward: List<String> = emptyList(),
        /** A Home tab has no page; opening a page from it creates a new tab. */
        val home: Boolean = false,
    )
    /**
     * The tab state Search was opened over. Search is an overlay, not a tab
     * state: leaving a result restores this snapshot without touching the tab
     * history.
     */
    data class SearchReturn(
        val tabKey: Long?,
        val tab: Tab?,
        val open: String?,
        val history: List<String>,
        val forward: List<String>,
        val origin: Origin,
        val allPages: Boolean,
    )
    data class ReadingPosition(val scroll: Int, val segment: Int, val start: Int, val end: Int, val excerpt: String)

    private var nextTab = 0L
    private val positions = mutableMapOf<Pair<Long, String>, ReadingPosition>()
    fun position(tab: Long?, page: String?) = if (tab != null && page != null) positions[tab to page] else null
    fun rememberPosition(tab: Long, page: String, position: ReadingPosition) {
        if (_state.value.tabs.any { it.key == tab }) positions[tab to page] = position
    }

    data class State(
        val tabs: List<Tab> = emptyList(),
        val activeTab: Long? = null,
        val status: Status = Status.Connecting,
        val pages: List<Page> = emptyList(),
        val index: LinkIndex = LinkIndex(emptyList()),
        val open: String? = null,
        val history: List<String> = emptyList(),
        /** Pages Back left behind, oldest first, so Forward can return to them. */
        val forward: List<String> = emptyList(),
        val origin: Origin = Origin.Home,
        val editing: Boolean = false,
        val draft: String? = null,
        val savedBody: String? = null,
        val saving: Boolean = false,
        val finishing: Boolean = false,
        val titleSaving: Boolean = false,
        val saveFailed: Boolean = false,
        val deleting: Boolean = false,
        val editToken: String? = null,
        val editSession: Int = 0,
        val externalChange: Boolean = false,
        val deletedRemotely: Boolean = false,
        val deleteFailed: Boolean = false,
        val cached: Boolean = false,
        val live: Boolean = false,
        val conflicts: Boolean = false,
        val settings: Boolean = false,
        val creating: Boolean = false,
        val createFailed: Boolean = false,
        val recentIds: List<String> = emptyList(),
        val frecency: Map<String, Visit> = emptyMap(),
        val allPages: Boolean = false,
        val sync: Boolean = false,
        val search: Boolean = false,
        val searchQuery: String = "",
        val searchResults: List<SearchHit> = emptyList(),
        val searchLoading: Boolean = false,
        val searchFailed: Boolean = false,
        val searchNeedsCreate: Boolean = false,
        val searchReturn: SearchReturn? = null,
        val dailyTemplateId: String? = null,
        val listContinuation: Boolean = true,
        val textSize: BodyTextSize = BodyTextSize.Medium,
        val linkTrace: Boolean = false,
        val about: Boolean = false,
        val licenses: Boolean = false,
    ) {
        val current: Page? get() = open?.let { index.page(it) }

        /**
         * Whether Back has a destination. False at the root page of a tab that
         * was opened from Home; the UI must let the system Back exit instead of
         * calling back().
         */
        val canNavigateBack: Boolean
            get() = open != null && (history.isNotEmpty() || origin != Origin.Home)
    }

    private val recents = RecentStore(app)
    private val settingsStore = SettingsStore(app)
    private val _state =
        MutableStateFlow(
            State(
                recentIds = recents.load(),
                frecency = recents.loadVisits(),
                dailyTemplateId = settingsStore.dailyTemplate(),
                listContinuation = settingsStore.listContinuation(),
                textSize = settingsStore.textSize(),
                linkTrace = settingsStore.linkTrace(),
            ),
        )
    val state: StateFlow<State> = _state.asStateFlow()

    private var job: Job? = null
    private var searchJob: Job? = null
    private var session: HarmionSession? = null
    /// Cancels only the debounce; a write that already reached the node keeps its
    /// result.
    private var debounceJob: Job? = null
    /// Serializes writes so a queued save starts from the basis the previous one
    /// returned, not from the token captured at the keystroke.
    private val writeMutex = Mutex()
    private val startMutex = Mutex()
    private val drafts = DraftStore(app)
    private var saveTicket = 0L
    private var editEpoch = 0L
    private var startupOpen = false
    /** Identity of the preloaded cache; the bound node must match it. */
    private var cachedIdentity: AuthorizationIdentity? = null

    /**
     * Unpublished drafts, one per page. A draft for a page the user is not
     * editing must survive edits on another page; the single-slot store used to
     * drop it.
     */
    private val pendingImages = PendingImages(java.io.File(app.noBackupFilesDir, "pending-images")).apply { restore() }
    private val pendingDrafts = drafts.loadAll().mapValues { (_, draft) ->
        // Discover originals from versions that kept only a page body in the draft.
        draft.copy(images = pendingImages.references(draft.body, draft.images))
    }.toMutableMap()
    private var draftSeq: Long = pendingDrafts.values.maxOfOrNull { it.seq } ?: 0L
    private var retryJob: Job? = null
    /**
     * Bodies and body versions this device wrote, so neither a subscription
     * echo nor this device's own earlier save after a restart is a remote edit.
     */
    private val writeLogStore = WriteLogStore(app)
    private val localWrites = WriteLog(onChanged = writeLogStore::save).also(writeLogStore::loadInto)
    /** Serializes page-set changes with subscription snapshots. */
    private val pageSetMutex = Mutex()
    /** Pages created here that the next subscription snapshot must confirm. */
    private val pendingCreates = mutableMapOf<String, PendingCreate>()
    /** Pages deleted here; a snapshot captured before the delete must not revive them. */
    private val recentlyDeleted = mutableMapOf<String, Long>()
    /** A local daily-template choice that the cluster has not confirmed yet. */
    private var dailyTemplateDirty = false
    private var pendingDailyTemplate: String? = null
    private var dailyTemplateSyncJob: Job? = null
    /** A body write whose receipt was lost; the next save must resolve it first. */
    private val unresolvedBodyWrites = mutableMapOf<String, UnresolvedBodyWrite>()
    private var backgrounded = false
    private var resyncWhenLive = false
    /** A visible approval owns the connection; returning to the app must not start another. */
    private var approvalInFlight = false

    init {
        viewModelScope.launch {
            // Restore the last complete subscription snapshot before connecting, so a
            // cold start with the node unreachable still opens the pages on this device.
            pruneImages(null)
            preloadCache()
            start()
        }
    }

    suspend fun readOriginal(id: String, size: Int, hash: String): ByteArray {
        val identity = requireNotNull(cachedIdentity)
        require(size in 0..10 * 1024 * 1024 && hash.matches(Regex("[0-9a-f]{64}")))
        fun matches(bytes: ByteArray) = bytes.size == size &&
            java.security.MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) } == hash
        if (_state.value.index.page(id) == null) {
            val live = requireNotNull(session)
            val attachment = pageFrom(live.get(id, identity))
            check(attachment?.kinds?.contains("attachment") == true && attachment.attributes.any {
                it.namespace == "attachment" && it.key == "hash" && it.value == hash
            })
            return live.readOriginal(id, size, identity).also {
                check(identity == cachedIdentity && live === session)
                check(matches(it))
            }
        }
        fun visible() = identity == cachedIdentity && _state.value.index.page(id)?.attributes?.any {
            it.namespace == "attachment" && it.key == "hash" && it.value == hash
        } == true
        check(visible())
        val dir = java.io.File(originalCache, "${imageScope(identity)}/$id")
        val file = android.util.AtomicFile(java.io.File(dir, hash))
        val cached = withContext(Dispatchers.IO) {
            try { file.readFully().takeIf(::matches) } catch (_: java.io.FileNotFoundException) { null }
        }
        if (cached != null) { check(visible()); return cached }
        val bytes = requireNotNull(session).readOriginal(id, size, identity)
        check(visible())
        withContext(Dispatchers.IO) {
            check(matches(bytes))
            if (dir.mkdirs() || dir.isDirectory) {
                try {
                    val stream = file.startWrite()
                    try { stream.write(bytes); file.finishWrite(stream) }
                    catch (e: java.io.IOException) { file.failWrite(stream) }
                } catch (_: java.io.IOException) { /* The live original is still available. */ }
            }
        }
        check(visible())
        return bytes
    }

    internal suspend fun readLinkedContent(id: String): Page? {
        val identity = cachedIdentity ?: return null
        val live = session ?: return null
        val result = pageFrom(live.get(id, identity))
        return result?.takeIf { identity == cachedIdentity && live === session }
    }

    private data class CollectionKey(val session: HarmionSession, val identity: AuthorizationIdentity, val query: String)
    private class CollectionRead {
        val pages = MutableStateFlow<Result<List<Page>>?>(null)
        var readers = 0
        lateinit var job: Job
    }

    // Accessed on the main dispatcher by collection composables. Leave subscription slots for other apps.
    private val collections = mutableMapOf<CollectionKey, CollectionRead>()
    private val collectionSlots = Semaphore(3)
    private val querySlots = Semaphore(1)

    internal suspend fun readCollection(
        terms: List<CollectionTerm>,
        ancestors: Set<String>,
        connected: Boolean,
        emit: (List<Page>) -> Unit,
    ) {
        val identity = cachedIdentity ?: return
        val condition = Requests.and(*terms.map { term ->
            when (term) {
                is CollectionTerm.Kind -> Requests.kindIs(term.name)
                is CollectionTerm.StringEquals -> Requests.attributeEquals(term.namespace, term.key, term.value)
            }
        }.toTypedArray())
        suspend fun project(items: Map<String, JSONObject>): List<Page> = withContext(Dispatchers.Default) {
            val ids = collectionMembers(items.keys.toList(), ancestors.toList())
            ids.mapNotNull { items[it]?.let(::pageFrom) }
        }
        if (!connected) {
            val saved = withContext(Dispatchers.IO) { Harmion.loadSaved(getApplication(), condition) }
            if (saved?.identity == identity) {
                val pages = project(saved.items)
                if (identity == cachedIdentity) emit(pages)
            }
            return
        }
        val live = session ?: return
        val key = CollectionKey(live, identity, condition.toString())
        val read = collections.getOrPut(key) {
            CollectionRead().also { shared ->
                shared.job = viewModelScope.launch {
                    try {
                        while (isActive) {
                            if (collectionSlots.tryAcquire()) {
                                try {
                                    live.observeCached(condition, identity).collect { event ->
                                        if (event is CachedSubscriptionEvent.Snapshot) {
                                            shared.pages.value = Result.success(paged(event.items).sortedBy(Page::id))
                                        }
                                    }
                                } catch (error: HarmionException) {
                                    if (error.code != "http_429") throw error
                                } finally {
                                    collectionSlots.release()
                                }
                            }
                            // Overflow uses paginated reads until a live slot becomes available.
                            querySlots.acquire()
                            try {
                                val items = live.queryAll(condition, identity)
                                val pages = withContext(Dispatchers.Default) { items.mapNotNull(::pageFrom).sortedBy(Page::id) }
                                shared.pages.value = Result.success(pages)
                            } catch (error: HarmionException) {
                                if (error.code != "http_429") throw error
                            } finally {
                                querySlots.release()
                            }
                            delay(20_000)
                        }
                    } catch (error: CancellationException) {
                        throw error
                    } catch (error: Exception) {
                        shared.pages.value = Result.failure(error)
                    }
                }
            }
        }
        read.readers++
        try {
            read.pages.collect { result ->
                if (result != null && identity == cachedIdentity && live === session) {
                    emit(result.getOrThrow().filterNot { it.id in ancestors })
                }
            }
        } finally {
            if (--read.readers == 0) {
                collections.remove(key)
                read.job.cancel()
            }
        }
    }

    private val originalCache = java.io.File(app.cacheDir, "originals")

    private fun pruneImages(editingPage: String?) {
        val unused = pendingImages.unused(pendingDrafts.values, editingPage)
        if (unused.isNotEmpty()) viewModelScope.launch(Dispatchers.IO) {
            unused.forEach(pendingImages::delete)
        }
    }

    internal suspend fun pendingOriginal(pageId: String, imageId: String): PickedImage? {
        val identity = cachedIdentity ?: return null
        val image = pendingImages.find(imageId) ?: return null
        if (image.scope != imageScope(identity) || _state.value.index.page(pageId) == null) return null
        return withContext(Dispatchers.IO) {
            try { pendingImages.read(image) } catch (_: java.io.FileNotFoundException) { null }
        }?.takeIf { identity == cachedIdentity && _state.value.index.page(pageId) != null }
    }

    internal suspend fun stageOriginal(pageId: String, image: PickedImage): String {
        val identity = requireNotNull(cachedIdentity)
        require(_state.value.open == pageId)
        val ref = StagedImage(imageScope(identity), pageId, Requests.randomIdHex())
        try {
            withContext(Dispatchers.IO) { pendingImages.stage(ref, image) }
            check(cachedIdentity == identity && _state.value.open == pageId)
        } catch (e: Throwable) {
            withContext(Dispatchers.IO + NonCancellable) { pendingImages.delete(ref) }
            throw e
        }
        pendingImages.track(ref)
        return ref.id
    }

    private fun wikiCondition() = Requests.kindIs(WIKI)

    /** Reconnects. [forceAuthorize] opens a fresh approval instead of trusting a stored grant. */
    fun start(forceAuthorize: Boolean = false) {
        if (forceAuthorize) clearCachedPages()
        searchJob?.cancel()
        searchJob = null
        val previous = job
        previous?.cancel()
        // Drop the stale red state immediately; the old long-poll may take a
        // moment to unwind behind startMutex.
        _state.value = _state.value.copy(status = Status.Connecting)
        job = viewModelScope.launch {
            // Keep the lock only around session teardown. The subscription
            // collection below can outlive a long-poll; holding startMutex for
            // it would make foreground reconnect wait for the old poll.
            startMutex.withLock {
                writeMutex.withLock { closeSession() }
            }
            ensureActive()
            runSession(forceAuthorize)
        }
    }

    private suspend fun preloadCache() {
        val saved =
            withContext(Dispatchers.IO) {
                runCatching { Harmion.loadSaved(getApplication(), wikiCondition()) }.getOrNull()
            } ?: return
        if (saved.items.isEmpty()) return
        cachedIdentity = saved.identity
        val pages =
            withContext(Dispatchers.Default) { saved.items.values.mapNotNull(::pageFrom) }
        if (pages.isEmpty() || _state.value.live) return
        publish(pages, live = false)
    }

    /**
     * Drops pages restored from disk when a new approval may identify a different
     * principal. The live snapshot that follows carries the new authorization's reads.
     */
    private fun clearCachedPages() {
        val state = _state.value
        cachedIdentity = null
        unresolvedBodyWrites.clear()
        pendingCreates.clear()
        if (!state.cached) return
        positions.clear()
        _state.value =
            state.copy(
                tabs = emptyList(),
                activeTab = null,
                pages = emptyList(),
                index = LinkIndex(emptyList()),
                cached = false,
                live = false,
                open = null,
                history = emptyList(),
                forward = emptyList(),
                search = false,
                searchQuery = "",
                searchResults = emptyList(),
                searchLoading = false,
                searchFailed = false,
                searchNeedsCreate = false,
                searchReturn = null,
                editing = false,
                draft = null,
                savedBody = null,
                editToken = null,
                saving = false,
                finishing = false,
                saveFailed = false,
                externalChange = false,
                deletedRemotely = false,
            )
    }

    private suspend fun runSession(forceAuthorize: Boolean) {
        val self = currentCoroutineContext()[Job]
        var watchdog: Job? = null
        try {
            _state.value = _state.value.copy(status = Status.Connecting)
            // Cover the whole connection attempt, not only the subscription:
            // a blocked binder call for node start can outlive withTimeout and
            // otherwise leave the status spinner up indefinitely.
            watchdog = viewModelScope.launch {
                var connecting = 0L
                while (isActive) {
                    delay(500)
                    when (_state.value.status) {
                        Status.Ready, Status.Denied, Status.Failed -> return@launch
                        Status.AwaitingApproval -> connecting = 0L
                        Status.Connecting -> {
                            connecting += 500
                            if (connecting >= SNAPSHOT_TIMEOUT_MS) {
                                publishFailure("timeout")
                                self?.cancel()
                                return@launch
                            }
                        }
                    }
                }
            }
            val opened = withTimeout(CONNECT_TIMEOUT_MS) { Harmion.connect(getApplication()) }
            session = opened
            opened.setForeground(!backgrounded)
            // The preloaded file may belong to a node this app no longer targets.
            cachedIdentity?.let { saved ->
                val status = nodeStatus(opened)
                if (status != null &&
                    status.running &&
                    status.clusterId.isNotBlank() &&
                    status.nodeId.isNotBlank() &&
                    (status.clusterId != saved.clusterId || status.nodeId != saved.nodeId)
                ) {
                    clearCachedPages()
                }
            }
            val authorized = withTimeout(STATUS_TIMEOUT_MS) {
                withContext(Dispatchers.IO) { !forceAuthorize && opened.isAuthorized() } && opened.hasReadAllGrant()
            }
            if (!authorized) {
                if (self?.isActive != true) return
                _state.value = _state.value.copy(status = Status.AwaitingApproval)
                val scope = Filter.Kinds(listOf(WIKI))
                approvalInFlight = true
                try {
                    opened.authorize(
                        AuthorizationRequest(read = Filter.All, write = scope),
                        "Folio",
                    )
                } finally {
                    approvalInFlight = false
                }
                // Approval is done; waiting for the first live snapshot is an
                // ordinary connection phase and must be covered by the watchdog.
                _state.value = _state.value.copy(status = Status.Connecting)
            }
            observeCached(opened)
        } catch (timeout: TimeoutCancellationException) {
            publishFailure("timeout")
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: HarmionException) {
            publishFailure(failure.code)
        } catch (_: Exception) {
            publishFailure(null)
        } finally {
            watchdog?.cancel()
        }
    }

    /** Bounded status read for the identity check; a slow node must not hang the UI. */
    private suspend fun nodeStatus(session: HarmionSession): NodeStatus? =
        try {
            withTimeout(STATUS_TIMEOUT_MS) {
                withContext(Dispatchers.IO) { session.status() }
            }
        } catch (timeout: TimeoutCancellationException) {
            null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }

    fun retry() = start(forceAuthorize = _state.value.status == Status.Denied)

    /** The activity left the foreground. Its socket may be frozen or closed. */
    fun onBackground() {
        backgrounded = true
        // Stop the subscription/retry loop. Otherwise its ensureRunning calls
        // keep refreshing the node lease and defeat the background grace.
        job?.cancel()
        session?.setForeground(false)
    }

    /**
     * Returning from another app reopens the subscription instead of trusting a
     * socket that the OS froze while the app was in the background. The live
     * snapshot that follows resumes sync and retries the open draft.
     */
    fun onForeground() {
        if (!backgrounded) return
        backgrounded = false
        session?.setForeground(true)
        if (approvalInFlight || !reconnectOnReturn(_state.value.status)) return
        resyncWhenLive = true
        start()
    }

    private suspend fun observeCached(initial: HarmionSession) {
        val identity = withTimeout(STATUS_TIMEOUT_MS) { initial.authorizationIdentity() }
        var connected = initial
        var retries = 0
        var needsBinding = false
        flow {
            if (needsBinding) {
                connected = rebind(identity)
                needsBinding = false
            }
            emitAll(connected.observeCached(wikiCondition(), identity))
        }
            .retryWhen { error, _ ->
                // A short interruption should neither move the page nor flash the offline banner.
                val code = (error as? HarmionException)?.code
                if (code !in SUBSCRIPTION_RETRY_CODES) return@retryWhen false
                if (retries >= 2) {
                    if (code == "reauthorize" || cachedIdentity != identity) return@retryWhen false
                    publishFailure(code)
                }
                retries = (retries + 1).coerceAtMost(6)
                if (code == "node_unavailable") needsBinding = true
                delay(500L shl (retries - 1))
                true
            }
            .collect { event ->
                when (event) {
                    CachedSubscriptionEvent.Unavailable -> {
                        if (!_state.value.live && _state.value.pages.isEmpty()) {
                            _state.value = _state.value.copy(cached = false)
                        }
                    }
                    // The flow keeps the stored snapshot visible while it refetches;
                    // there is nothing to publish until the new snapshot arrives.
                    CachedSubscriptionEvent.Refetching -> Unit
                    is CachedSubscriptionEvent.Snapshot -> {
                        if (event.live) retries = 0
                        // A flow restart can replay the stored copy after a live
                        // snapshot; never let the older file rewind the page set.
                        if (event.live || !_state.value.live) {
                            paged(event.items).let { pages ->
                                cachedIdentity = identity
                                publish(pages, live = event.live, confirmCreates = event.live)
                            }
                        }
                    }
                }
            }
    }

    private suspend fun rebind(identity: AuthorizationIdentity): HarmionSession {
        val opened = withTimeout(CONNECT_TIMEOUT_MS) { Harmion.connect(getApplication()) }
        try {
            if (withTimeout(STATUS_TIMEOUT_MS) { opened.authorizationIdentity() } != identity) {
                throw HarmionException("not_authorized", "the authorization identity changed")
            }
            writeMutex.withLock {
                closeSession()
                session = opened
            }
            return opened
        } finally {
            if (session !== opened) {
                withContext(NonCancellable + Dispatchers.IO) { opened.close() }
            }
        }
    }


    private suspend fun paged(items: Map<String, JSONObject>): List<Page> =
        withContext(Dispatchers.Default) { items.values.mapNotNull(::pageFrom) }

    /**
     * Replaces the page set. [live] is false only for a snapshot restored from the
     * SDK's disk cache, which must not mark the session ready or hide the
     * connection state.
     */
    private suspend fun publish(
        pages: List<Page>,
        live: Boolean = true,
        confirmCreates: Boolean = false,
    ) = pageSetMutex.withLock {
        publishLocked(pages, live, confirmCreates)
    }

    private suspend fun publishLocked(
        pages: List<Page>,
        live: Boolean,
        confirmCreates: Boolean,
    ) {
        if (!live && _state.value.live) return
        // A snapshot captured before a create can arrive after it. Keep the page
        // the app just made until the node's snapshot includes it. Only a live
        // subscription snapshot confirms it; local saves must not.
        val now = nowMicros()
        val (retainedPages, retainedCreates) =
            retainPendingCreates(
                incoming = pages,
                current = _state.value.pages,
                pending = pendingCreates,
                now = now,
                confirm = confirmCreates,
            )
        tracePendingSnapshot(_state.value, live, confirmCreates, pages, pendingCreates, retainedCreates)
        recentlyDeleted.entries.removeAll { now - it.value > PENDING_CREATE_TTL_MICROS }
        val effectivePages = retainedPages.filterNot { it.id in recentlyDeleted }
        val settingsPage = effectivePages.firstOrNull { "folio-settings" in it.kinds }
        val clusterTemplate =
            settingsPage
                ?.attributes
                ?.firstOrNull { it.namespace == "user" && it.key == "daily-template" }
                ?.value
                ?.takeIf { it.isNotBlank() }
        if (dailyTemplateDirty) {
            if (clusterTemplate == pendingDailyTemplate) {
                dailyTemplateDirty = false
                pendingDailyTemplate = null
            }
        } else if (settingsPage != null && clusterTemplate != _state.value.dailyTemplateId) {
            settingsStore.setDailyTemplate(clusterTemplate)
            _state.value = _state.value.copy(dailyTemplateId = clusterTemplate)
        }
        pendingCreates.clear()
        pendingCreates.putAll(retainedCreates)
        fun watchedRemote(st: FolioViewModel.State): Boolean {
            val id = st.open
            if (id != null) {
                val base = st.savedBody ?: return false
                val incoming = effectivePages.firstOrNull { it.id == id } ?: return false
                return incoming.body != base && !localWrites.containsBody(id, incoming.body)
            }
            // No editor is open, but a stored draft may be about to be retried.
            // A remote change to its page must stop the retry, not be overwritten.
            return pendingDrafts.values.any { draft ->
                val page = effectivePages.firstOrNull { it.id == draft.pageId }
                page != null && page.body != draft.base &&
                    !localWrites.containsBody(draft.pageId, page.body)
            }
        }
        val start = _state.value
        if (watchedRemote(start) && !start.externalChange) editEpoch++
        val sorted = withContext(Dispatchers.Default) {
            effectivePages.sortedWith(compareByDescending<Page> { it.updatedAt }.thenBy { it.id })
        }
        // An unchanged page set keeps the existing graph: a new one would copy
        // every body into native memory again. The index is also the page store,
        // so only a set equal in every field (token, kinds, attributes) may reuse
        // it; older Page objects would be served from it otherwise.
        val before = _state.value
        val snapshotIndex =
            if (sorted == before.pages) {
                before.index
            } else {
                withContext(Dispatchers.Default) { LinkIndex(sorted) }
            }
        val previous =
            _state.mergePageSnapshot(
                sorted,
                snapshotIndex,
                live,
                writeLog = localWrites,
            ) { merged ->
                withContext(Dispatchers.Default) { LinkIndex(merged) }
            }
        if (!live && previous.live) return
        if ((watchedRemote(previous) && !previous.externalChange) ||
            (previous.editing && previous.open != null && snapshotIndex.page(previous.open) == null)
        ) editEpoch++
        // Reopen the last page only once a live snapshot has arrived. Restoring it
        // from disk would show a stale body with a remote-change banner.
        if (live && !startupOpen) {
            startupOpen = true
            val current = _state.value
            if (current.open == null && current.tabs.isEmpty() && !current.search) {
                current.recentIds.firstOrNull()?.let { id ->
                    if (current.index.page(id) != null) open(id)
                }
            }
        }
        val recovered = live && (start.status == Status.Failed || resyncWhenLive)
        if (live) resyncWhenLive = false
        if (dailyTemplateDirty && _state.value.live) {
            syncDailyTemplateToCluster(pendingDailyTemplate)
        }
        clearConfirmedUnresolved(previous.pages)
        clearAcknowledgedOpenDraft()
        retryPendingDrafts()
        if (recovered) retryOpenDraft()
    }

    /** Drops an unresolved write whose body a snapshot now proves is stored. */
    private fun clearConfirmedUnresolved(pages: List<Page>) {
        for ((id, pending) in unresolvedBodyWrites.toList()) {
            val body = pending.body ?: continue
            val page = pages.firstOrNull { it.id == id } ?: continue
            if (bodyEqualsPage(body, page.body)) unresolvedBodyWrites.remove(id)
        }
    }

    /**
     * Drops the open page's draft when a snapshot proves the node already has
     * it. The save response may be lost while its subscription echo still
     * arrives; keeping the draft would later look like an edit of an older base.
     */
    private suspend fun clearAcknowledgedOpenDraft() {
        val state = _state.value
        val id = state.open ?: return
        val page = state.index.page(id) ?: return
        // The snapshot proves the write landed, so its earlier unknown receipt no
        // longer needs to be recovered before a newer body.
        unresolvedBodyWrites[id]?.let { pending ->
            val body = pending.body
            if (body != null && bodyEqualsPage(body, page.body)) unresolvedBodyWrites.remove(id)
        }
        val pending = pendingDrafts[id] ?: return
        if (pending.batch != null || !bodyEqualsPage(pending.body, page.body)) return
        // A staged original that never reached the node is still part of the
        // draft; the body matching does not mean the images are safe to drop.
        if (pending.images.any { state.index.page(it.id) == null }) return
        pendingDrafts.remove(id)
        withContext(Dispatchers.IO) { drafts.clear(id, pending.seq) }
    }

    /**
     * Publishes drafts left over from a previous process, once, when the node is
     * reachable. Each page is independent: a draft that changed on another device
     * stays on disk until the user opens it, and retrying one page never clears
     * another page's draft.
     */
    private fun retryPendingDrafts() {
        if (pendingDrafts.isEmpty()) return
        if (!_state.value.live) return
        if (_state.value.editing || _state.value.finishing) return
        if (retryJob?.isActive == true) return
        retryJob = viewModelScope.launch {
            try {
                val snapshot = pendingDrafts.values.toList()
                for (draft in snapshot) {
                    if (_state.value.editing || !_state.value.live) break
                    // The map is replaced on every keystroke. If this snapshot is
                    // no longer the current draft, leave the newer one alone.
                    if (draft.batch != null || pendingDrafts[draft.pageId] != draft) continue
                    if (draft.images.any { it.scope != cachedIdentity?.let(::imageScope) }) continue
                    val page = _state.value.index.page(draft.pageId)
                    if (page == null) {
                        // The page is gone or is no longer readable in this snapshot.
                        // The node never accepted this body, so it cannot be published
                        // here; keep the draft instead of deleting its only copy. A
                        // later snapshot may make the page readable again.
                        continue
                    }
                    val live = session ?: break
                    // Verify the node's current basis before retrying a closed page.
                    // The snapshot token can lag behind another write.
                    val fresh =
                        try {
                            withContext(Dispatchers.IO) { live.get(draft.pageId) }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (_: Exception) {
                            continue
                        }.let(::pageFrom) ?: continue
                    val decision =
                        reconcileFreshBasis(
                            localBase = page.body,
                            localToken = page.token,
                            localBody = draft.body,
                            freshBody = fresh.body,
                            freshToken = fresh.token,
                            ownBody = isOwnBody(fresh),
                        )
                    if (decision.outcome == FreshBasisOutcome.Conflict ||
                        decision.outcome == FreshBasisOutcome.Unwritable
                    ) continue
                    if (decision.outcome == FreshBasisOutcome.AlreadyStored) {
                        if (fresh.imagesOk(draft, _state.value)) {
                            unresolvedBodyWrites[draft.pageId]?.let { pending ->
                                if (pending.body != null &&
                                    bodyEqualsPage(pending.body, fresh.body)
                                ) {
                                    unresolvedBodyWrites.remove(draft.pageId)
                                }
                            }
                            pendingDrafts.remove(draft.pageId)
                            withContext(Dispatchers.IO) { drafts.clear(draft.pageId, draft.seq) }
                        } else {
                            val updated = draft.withBasis(decision.base, decision.token)
                            if (updated != draft) {
                                pendingDrafts[draft.pageId] = updated
                                withContext(Dispatchers.IO) { drafts.save(updated) }
                            }
                        }
                        continue
                    }
                    if (pendingDrafts[draft.pageId] != draft) continue
                    val basis = draft.withBasis(decision.base, decision.token)
                    if (basis != draft) {
                        pendingDrafts[draft.pageId] = basis
                        withContext(Dispatchers.IO) { drafts.save(basis) }
                    }
                    save(
                        basis.pageId,
                        basis.token,
                        basis.body,
                        retryToken = true,
                        allowClosed = true,
                        requestId = basis.requestId,
                    )
                }
            } finally {
                pruneImages(_state.value.open)
                retryJob = null
            }
        }
    }

    private fun Page.imagesOk(draft: Draft, state: FolioViewModel.State): Boolean =
        draft.images.all { state.index.page(it.id) != null }

    /**
     * Sends the open page's pending body once a connection is back. A failed
     * background save is retried here instead of waiting for another keystroke;
     * a remote change still wins, because the banner blocks the save.
     */
    private fun retryOpenDraft() {
        val state = _state.value
        if (!state.live || !state.editing) return
        if (state.finishing || state.saving || state.externalChange) return
        val page = state.current ?: return
        val text = state.draft ?: return
        val token = state.editToken ?: return
        if (bodyEqualsPage(text, page.body)) return
        val pending = pendingDrafts[page.id] ?: return
        if (pending.batch != null || pending.body != text) return
        if (pending.base != state.savedBody) return
        debounceJob?.cancel()
        _state.value = state.copy(saving = true, saveFailed = false)
        viewModelScope.launch {
            save(page.id, token, text, retryToken = true, requestId = pending.requestId)
        }
    }

    private fun publishFailure(code: String?) {
        val status = when (code) {
            "denied", "approval_denied", "approval_expired", "approval_timeout",
            "not_authorized", "http_401", "oauth_invalid_grant", "reauthorize",
            -> Status.Denied
            else -> Status.Failed
        }
        val state = _state.value
        if (status == Status.Denied) {
            positions.clear()
            unresolvedBodyWrites.clear()
            pendingCreates.clear()
            // A denial or expired approval ends this principal's reads; do not keep
            // showing what the previous grant allowed.
            _state.value =
                state.copy(
                    status = status,
                    tabs = emptyList(),
                    activeTab = null,
                    pages = emptyList(),
                    index = LinkIndex(emptyList()),
                    cached = false,
                    live = false,
                    open = null,
                    history = emptyList(),
                    forward = emptyList(),
                    search = false,
                    searchReturn = null,
                    editing = false,
                    draft = null,
                    savedBody = null,
                    editToken = null,
                    saving = false,
                    finishing = false,
                    saveFailed = false,
                    externalChange = false,
                    deletedRemotely = false,
                )
            return
        }
        _state.value =
            state.copy(
                status = status,
                // Whatever is on screen now comes from memory or disk, not the node.
                cached = state.cached || state.pages.isNotEmpty(),
                live = false,
            )
    }

    private suspend fun closeSession() {
        searchJob?.cancel()
        searchJob = null
        val current = session ?: return
        session = null
        withContext(NonCancellable + Dispatchers.IO) { current.close() }
    }

    fun openSettings() {
        _state.value = _state.value.copy(settings = true)
    }

    fun closeSettings() {
        _state.value = _state.value.copy(settings = false)
    }

    fun openAbout() {
        _state.value = _state.value.copy(about = true, settings = false)
    }

    fun closeAbout() {
        _state.value = _state.value.copy(about = false, settings = true)
    }

    fun openLicenses() {
        _state.value = _state.value.copy(licenses = true, about = false)
    }

    fun closeLicenses() {
        _state.value = _state.value.copy(licenses = false, about = true)
    }

    fun openAllPages() {
        _state.value = _state.value.copy(allPages = true)
    }

    fun closeAllPages() {
        val current = _state.value
        val active = current.activeTab?.let { key -> current.tabs.find { it.key == key } }
        if (current.open == null && active != null && !active.home) {
            closeTab(active.key)
            return
        }
        _state.value =
            _state.value.copy(
                allPages = false,
                origin = if (_state.value.open == null) Origin.Home else _state.value.origin,
            )
    }

    fun openSync() {
        _state.value = _state.value.copy(sync = true)
    }

    fun closeSync() {
        _state.value = _state.value.copy(sync = false)
    }

    private fun leaveForTab(action: () -> Unit) {
        val state = _state.value
        if (state.finishing || state.creating || state.deleting || state.externalChange) return
        val page = state.current
        val draft = state.draft
        val token = state.editToken
        if (page == null || draft == null || token == null || bodyEqualsPage(draft, page.body)) {
            action()
            return
        }
        debounceJob?.cancel()
        _state.value = state.copy(finishing = true)
        viewModelScope.launch {
            val pending = pendingDrafts[page.id]
            val saved = if (!state.live && pending?.body == draft) {
                withContext(Dispatchers.IO) { drafts.save(pending) }
            } else {
                save(page.id, token, draft, retryToken = true)
            }
            if (_state.value.activeTab != state.activeTab || _state.value.open != page.id) return@launch
            _state.value = _state.value.copy(finishing = false, saveFailed = !saved)
            if (saved) action()
        }
    }

    fun newTab() = leaveForTab {
        startupOpen = true
        finishToHome()
        val tab = Tab(++nextTab, null, emptyList())
        val state = _state.value
        _state.value = state.copy(tabs = state.tabs + tab, activeTab = tab.key)
        openSearch()
    }

    private fun showTab(tab: Tab?) {
        finishToHome()
        if (tab == null) return
        if (tab.home) {
            _state.value = _state.value.copy(activeTab = tab.key)
            return
        }
        val state = _state.value
        _state.value = state.copy(activeTab = tab.key)
        if (tab.page != null && state.index.page(tab.page) != null) {
            openInternal(tab.page, Origin.Home)
            _state.value =
                _state.value.copy(
                    history = tab.history,
                    forward = tab.forward,
                    tabs = state.tabs,
                )
        }
    }

    fun selectTab(key: Long) {
        if (key == _state.value.activeTab) return
        leaveForTab { showTab(_state.value.tabs.find { it.key == key }) }
    }

    fun closeTab(key: Long) {
        fun remove() {
            val state = _state.value
            val index = state.tabs.indexOfFirst { it.key == key }
            if (index < 0) return
            val tabs = state.tabs.filterNot { it.key == key }
            _state.value = state.copy(tabs = tabs)
            positions.keys.removeAll { it.first == key }
            if (state.activeTab == key) showTab(tabs.getOrNull(index) ?: tabs.lastOrNull())
        }
        if (_state.value.activeTab == key) leaveForTab(::remove) else remove()
    }

    fun openSearch() {
        val state = _state.value
        searchJob?.cancel()
        searchJob = null
        if (state.search) {
            _state.value =
                state.copy(
                    searchQuery = "",
                    searchResults = emptyList(),
                    searchLoading = false,
                    searchFailed = false,
                    searchNeedsCreate = false,
                )
            return
        }
        val active = state.activeTab?.let { key -> state.tabs.find { it.key == key } }
        _state.value =
            state.copy(
                search = true,
                searchQuery = "",
                searchResults = emptyList(),
                searchLoading = false,
                searchFailed = false,
                searchNeedsCreate = false,
                searchReturn =
                    SearchReturn(
                        tabKey = state.activeTab,
                        tab = active,
                        open = state.open,
                        history = state.history,
                        forward = state.forward,
                        origin = state.origin,
                        allPages = state.allPages,
                    ),
            )
    }

    fun closeSearch() {
        val state = _state.value
        searchJob?.cancel()
        searchJob = null
        val snapshot = state.searchReturn
        if (snapshot == null) {
            _state.value =
                state.copy(
                    search = false,
                    searchQuery = "",
                    searchResults = emptyList(),
                    searchLoading = false,
                    searchFailed = false,
                    searchNeedsCreate = false,
                )
            return
        }
        val pending = snapshot.open?.let(pendingDrafts::get)
        val ownPageBody = snapshot.open?.let(state.index::page)?.let(::isOwnBody) == true
        val next =
            closeSearchState(state, snapshot, pending, ownPageBody).copy(
                searchResults = emptyList(),
                searchLoading = false,
                searchFailed = false,
                searchNeedsCreate = false,
            )
        _state.value = next
        val restored = snapshot.open
        if (restored != null && next.open == restored && state.open != restored) {
            pruneImages(restored)
            recordRecent(restored)
        }
    }

    /** Keeps the query so Back from a search result can return to the results. */
    fun setSearchQuery(query: String) {
        val state = _state.value
        val searching = state.search && query.isNotBlank()
        _state.value =
            state.copy(
                searchQuery = query,
                searchResults = emptyList(),
                searchLoading = searching,
                searchFailed = false,
                searchNeedsCreate = false,
            )
        scheduleSearch(query)
    }

    private fun searchFields(): List<JSONObject> =
        listOf(
            Requests.searchAttribute("wiki", "title"),
            Requests.searchAttribute("wiki", "aliases"),
            Requests.searchAttribute("wiki", "name"),
            Requests.searchAttribute("wiki", "format"),
            Requests.searchAttribute("wiki", "language"),
            Requests.searchBody(),
        )

    /** Search only templates for the template picker's full-screen list. */
    internal suspend fun searchTemplates(query: String): List<Page> {
        val live = session ?: return emptyList()
        if (!_state.value.live) return emptyList()
        val condition = Requests.and(Requests.kindIs(WIKI), Requests.kindIs("template"))
        val page =
            withContext(Dispatchers.IO) {
                live.search(query, searchFields(), condition, SEARCH_PAGE)
            }
        val current = _state.value
        if (live !== session || !current.live) return emptyList()
        return page.items.mapNotNull { item ->
            current.index.page(item.optString("id"))
        }
    }

    private fun scheduleSearch(query: String) {
        searchJob?.cancel()
        searchJob = null
        if (!_state.value.search || query.isBlank()) return
        val live = session
        if (live == null || !_state.value.live) {
            _state.value =
                _state.value.copy(searchLoading = false, searchFailed = true)
            return
        }
        searchJob =
            viewModelScope.launch {
                try {
                    delay(SEARCH_DEBOUNCE_MS)
                    val condition = Requests.kindIs(WIKI)
                    val fields = searchFields()
                    var page =
                        withContext(Dispatchers.IO) {
                            live.search(query, fields, condition, SEARCH_PAGE)
                        }
                    val items = page.items.toMutableList()
                    var next = page.next
                    while (items.size < SEARCH_LIMIT && next != null) {
                        val limit = minOf(SEARCH_PAGE, SEARCH_LIMIT - items.size)
                        page =
                            withContext(Dispatchers.IO) {
                                live.searchNext(requireNotNull(next), limit)
                            }
                        items.addAll(page.items)
                        next = page.next
                    }
                    val current = _state.value
                    if (live !== session || !current.search || current.searchQuery != query) {
                        return@launch
                    }
                    val hits =
                        withContext(Dispatchers.Default) {
                            searchHits(items, current.index)
                        }
                    val trimmed = query.trim()
                    val existing =
                        current.pages.filterNot { it.isSettings }.any {
                            titlesMatch(it.title, trimmed)
                        } ||
                            hits.any { titlesMatch(it.page.title, trimmed) }
                    _state.value =
                        _state.value.copy(
                            searchResults = hits,
                            searchLoading = false,
                            searchFailed = false,
                            searchNeedsCreate = trimmed.isNotEmpty() && !existing,
                        )
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    val current = _state.value
                    if (live === session && current.search && current.searchQuery == query) {
                        _state.value =
                            current.copy(
                                searchResults = emptyList(),
                                searchLoading = false,
                                searchFailed = true,
                                searchNeedsCreate = false,
                            )
                    }
                }
            }
    }

    fun setDailyTemplate(id: String?) {
        settingsStore.setDailyTemplate(id)
        _state.value = _state.value.copy(dailyTemplateId = id)
        dailyTemplateDirty = true
        pendingDailyTemplate = id
        syncDailyTemplateToCluster(id)
    }

    fun setListContinuation(enabled: Boolean) {
        settingsStore.setListContinuation(enabled)
        _state.value = _state.value.copy(listContinuation = enabled)
    }

    fun setTextSize(size: BodyTextSize) {
        settingsStore.setTextSize(size)
        _state.value = _state.value.copy(textSize = size)
    }

    /** Debug-only link-resolution tracing; the setting persists across launches. */
    fun setLinkTrace(enabled: Boolean) {
        settingsStore.setLinkTrace(enabled)
        _state.value = _state.value.copy(linkTrace = enabled)
    }

    /**
     * Sets or (with a null [value]) removes a user attribute together with the
     * current draft. The node rejects writes to other namespaces.
     */
    fun setAttribute(
        namespace: String,
        key: String,
        value: String?,
        previousKey: String? = null,
    ) {
        val state = _state.value
        if (!state.editing || state.finishing || state.externalChange) return
        if (key.isBlank()) return
        val page = state.current ?: return
        val token = state.editToken ?: return
        val attributes =
            buildMap<String, Any?> {
                if (previousKey != null && previousKey != key) put(previousKey, null)
                put(key, value)
            }
        _state.value = state.copy(finishing = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            save(
                page.id,
                token,
                null,
                retryToken = true,
                attributes = attributes,
                attributeNamespace = namespace,
            )
            _state.value = _state.value.copy(finishing = false, saving = false)
        }
    }

    /** Stores the daily template on the cluster so every device sees it. */
    private fun syncDailyTemplateToCluster(id: String?) {
        if (!_state.value.live || session == null) return
        if (dailyTemplateSyncJob?.isActive == true) return
        dailyTemplateSyncJob =
            viewModelScope.launch {
                val live = session ?: return@launch
                val requested = id
                try {
                    writeMutex.withLock {
                        var settings =
                            _state.value.pages.firstOrNull { "folio-settings" in it.kinds }
                        if (settings == null) {
                            val newId = Requests.randomIdHex()
                            val result =
                                withContext(Dispatchers.IO) {
                                    live.createContent(
                                        body = "",
                                        attributes =
                                            mapOf(
                                                "title" to getApplication<android.app.Application>().getString(R.string.label_folio_settings),
                                                "type" to "page",
                                                "schema" to 1,
                                            ),
                                        userAttributes = mapOf("daily-template" to id.orEmpty()),
                                        kinds = listOf(WIKI, "folio-settings"),
                                        contentId = newId,
                                        namespace = WIKI,
                                    )
                                }
                            if (result.conflicted) {
                                Log.w("Folio", "daily template sync conflicted")
                                return@withLock
                            }
                            val raw = result.view ?: withContext(Dispatchers.IO) { live.get(newId) }
                            val page = pageFrom(raw.optJSONObject("view") ?: raw)
                            if (page != null) {
                                pageSetMutex.withLock {
                                    pendingCreates[page.id] = PendingCreate(page, nowMicros())
                                    publishLocked(
                                        _state.value.pages.filterNot { it.id == page.id } + page,
                                        live = true,
                                        confirmCreates = false,
                                    )
                                }
                            }
                        } else {
                            var result: SaveResult? = null
                            var fresh: Page? = null
                            repeat(2) { attempt ->
                                val current =
                                    withContext(Dispatchers.IO) { live.get(settings.id) }
                                        .let(::pageFrom) ?: return@withLock
                                fresh = current
                                val token = current.token
                                if (token.isEmpty()) return@withLock
                                result =
                                    try {
                                        withContext(Dispatchers.IO) {
                                            if (id == null) {
                                                live.clearAttribute(
                                                    current.id,
                                                    token,
                                                    "user",
                                                    "daily-template",
                                                )
                                            } else {
                                                live.editContent(
                                                    current.id,
                                                    token,
                                                    attributes = mapOf("daily-template" to id),
                                                    namespace = "user",
                                                )
                                            }
                                        }
                                    } catch (failure: HarmionException) {
                                        if (attempt == 0 &&
                                            (failure.code == "http_410" ||
                                                failure.code == "token_expired")
                                        ) {
                                            return@repeat
                                        }
                                        throw failure
                                    }
                            }
                            if (result?.conflicted == true) {
                                Log.w("Folio", "daily template sync conflicted")
                                return@withLock
                            }
                            val saved = result?.view?.let(::pageFrom) ?: fresh
                            if (saved != null) {
                                val ordered =
                                    (_state.value.pages.filterNot { it.id == saved.id } + saved)
                                        .sortedWith(
                                            compareByDescending<Page> { it.updatedAt }
                                                .thenBy { it.id },
                                        )
                                val index =
                                    withContext(Dispatchers.Default) { LinkIndex(ordered) }
                                _state.value =
                                    _state.value.copy(
                                        pages = ordered,
                                        index = index,
                                        editToken =
                                            if (_state.value.open == saved.id) {
                                                saved.token
                                            } else {
                                                _state.value.editToken
                                            },
                                    )
                            }
                        }
                    }
                    if (pendingDailyTemplate == requested) {
                        dailyTemplateDirty = false
                        pendingDailyTemplate = null
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    Log.w("Folio", "daily template sync failed", failure)
                }
            }
    }

    /** Opens today's daily page, creating it from the configured template if needed. */
    fun openDaily() {
        val today = LocalDate.now()
        val title = today.toString()
        val origin = if (_state.value.search) Origin.Search else null
        findDailyPage(_state.value.pages, title)?.let {
            openSaving(it.id, origin)
            return
        }
        val template = _state.value.dailyTemplateId?.let { _state.value.index.page(it) }
        val body = template?.let { renderTemplate(it.body, title, today) } ?: ""
        createSaving(
            title = title,
            body = body,
            attributes = dailyAttributes(title, template?.id),
        )
    }

    private fun dailyAttributes(title: String, templateId: String?): Map<String, String> =
        buildMap {
            put("period", "daily")
            put("date", title)
            if (templateId != null) put("template", templateId)
        }

    /**
     * Opens the page before or after the current daily. A missing day is created
     * from the configured daily template, so the arrows keep working across a
     * gap. The current draft is flushed first; a failed flush leaves the page.
     */
    fun openDay(days: Long) {
        val state = _state.value
        if (state.finishing) return
        val page = state.current ?: return
        val date = dailyDate(page) ?: return
        val targetDate = date.plusDays(days)
        val title = targetDate.toString()
        findDailyPage(state.pages, title)?.let {
            openSaving(it.id)
            return
        }
        val template = state.dailyTemplateId?.let(state.index::page)
        val body = template?.let { renderTemplate(it.body, title, targetDate) } ?: ""
        createSaving(
            title = title,
            body = body,
            attributes = dailyAttributes(title, template?.id),
        )
    }

    /** Marks the open page as a template, or removes the kind. */
    fun setTemplate(template: Boolean) {
        val state = _state.value
        if (!state.editing || state.finishing || state.externalChange) return
        val page = state.current ?: return
        if (page.isTemplate == template) return
        val live = session ?: return
        val token = state.editToken ?: page.token
        if (token.isEmpty()) return
        val text = state.draft
        debounceJob?.cancel()
        _state.value = state.copy(finishing = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            try {
                // The debounce was cancelled above; write the last keystrokes
                // before the kind so the body is not left only in the draft.
                if (text != null && !bodyEqualsPage(text, page.body) &&
                    !save(page.id, token, text, retryToken = true)
                ) {
                    return@launch
                }
                // A body save may have rotated the basis. Take the token under
                // the write lock so a write queued behind this one cannot leave
                // the kind write on an older basis.
                val saved =
                    writeMutex.withLock {
                        when (recoverUnresolvedBody(page.id, "")) {
                            BodyWriteRecovery.Blocked, BodyWriteRecovery.Unknown ->
                                throw HarmionException("unresolved_write", "the previous save is unresolved")
                            else -> Unit
                        }
                        val before = _state.value
                        var writeToken =
                            before.editToken?.takeIf { it.isNotEmpty() } ?: page.token
                        if (writeToken.isEmpty()) return@withLock null
                        if (!before.live) {
                            val fresh =
                                runCatching {
                                    withContext(Dispatchers.IO) { live.get(page.id) }
                                }.getOrNull()?.let(::pageFrom) ?: return@withLock null
                            val decision =
                                reconcileFreshBasis(
                                    localBase = before.savedBody ?: page.body,
                                    localToken = writeToken,
                                    localBody = null,
                                    freshBody = fresh.body,
                                    freshToken = fresh.token,
                                    ownBody = isOwnBody(fresh),
                                )
                            if (decision.outcome == FreshBasisOutcome.Conflict) {
                                editEpoch++
                                _state.value =
                                    before.copy(
                                        externalChange = true,
                                        saving = false,
                                        saveFailed = false,
                                    )
                                return@withLock null
                            }
                            if (decision.outcome == FreshBasisOutcome.Unwritable) {
                                _state.value = before.copy(saving = false, saveFailed = true)
                                return@withLock null
                            }
                            writeToken = decision.token
                            val pending = pendingDrafts[page.id]
                            val updated = pending?.withBasis(decision.base, decision.token)
                            if (updated != null && updated != pending) {
                                pendingDrafts[page.id] = updated
                                withContext(Dispatchers.IO) { drafts.save(updated) }
                            }
                            _state.value =
                                before.copy(
                                    savedBody = decision.base,
                                    editToken = decision.token,
                                )
                        }
                        val result =
                            withContext(Dispatchers.IO) {
                                live.setKind(page.id, writeToken, "template", template)
                            }
                        result.view?.let(::pageFrom)
                            ?: withContext(Dispatchers.IO) {
                                runCatching { live.get(page.id) }.getOrNull()?.let { raw ->
                                    pageFrom(raw.optJSONObject("view") ?: raw)
                                }
                            }
                    }
                if (saved != null) {
                    publish(_state.value.pages.filterNot { it.id == saved.id } + saved)
                } else {
                    // The kind write may have landed; do not leave the menu
                    // offering the same action as if nothing happened.
                    _state.value = _state.value.copy(saveFailed = true)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _state.value = _state.value.copy(saveFailed = true)
            } finally {
                _state.value = _state.value.copy(finishing = false, saving = false)
            }
        }
    }

    /**
     * Renames a page by writing `wiki.title`. Daily pages are period identifiers
     * and are not renamed here. Only the title is sent so the body keeps its own
     * basis.
     */
    fun rename(title: String) {
        val state = _state.value
        if (!state.editing || state.finishing || state.externalChange) return
        val page = state.current ?: return
        val trimmed = title.trim()
        if (trimmed.isEmpty() || trimmed == page.title) return
        if (dailyDate(page) != null) return
        val token = state.editToken ?: return
        _state.value = state.copy(finishing = true, titleSaving = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            // Only the title: sending the body here would add a body candidate
            // that can conflict with a concurrent body edit.
            save(
                page.id,
                token,
                null,
                retryToken = true,
                attributes = mapOf("title" to trimmed),
                attributeNamespace = WIKI,
            )
            _state.value = _state.value.copy(finishing = false, titleSaving = false, saving = false)
        }
    }

    /**
     * Creates a page from the editor after flushing the current draft. Opening a
     * suggestion from the link completion bar must not drop the last keystrokes.
     */
    fun createSaving(
        title: String,
        body: String = "",
        attributes: Map<String, Any?> = emptyMap(),
        userAttributes: Map<String, String> = emptyMap(),
        openInNewTab: Boolean = false,
    ) {
        val state = _state.value
        val page = state.current
        val text = state.draft
        val token = state.editToken
        // A conflict or an in-flight write must not be jumped over by creating a
        // new page: the open body would be left only in the single-slot draft.
        if (leaveBlocked(state.editing, state.finishing, state.externalChange)) return
        if (!state.editing || page == null || text == null || token == null ||
            bodyEqualsPage(text, page.body)
        ) {
            create(title, body, attributes, userAttributes, openInNewTab = openInNewTab)
            return
        }
        debounceJob?.cancel()
        _state.value = state.copy(finishing = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            if (save(page.id, token, text, retryToken = true)) {
                _state.value = _state.value.copy(finishing = false, saving = false)
                create(title, body, attributes, userAttributes, openInNewTab = openInNewTab)
            } else {
                _state.value = _state.value.copy(finishing = false, saving = false)
            }
        }
    }

    private fun recordRecent(id: String) {
        val state = _state.value
        val ids = updatedRecents(state.recentIds, id)
        val visits =
            state.frecency.toMutableMap().apply {
                this[id] = Visit((this[id]?.count ?: 0) + 1, nowMicros())
            }
        _state.value = state.copy(recentIds = ids, frecency = visits)
        recents.save(ids)
        recents.saveVisits(visits)
    }

    fun open(id: String) {
        openInternal(id, null)
    }

    /** Opens a search result and remembers that Back should return to the query. */
    fun openFromSearch(id: String) {
        openSaving(id, Origin.Search)
    }

    /** Opens a row from the all-pages list and remembers that Back should return there. */
    fun openFromAllPages(id: String) {
        openSaving(id, Origin.AllPages)
    }

    /** Whether [page]'s current body is a version this device saved itself. */
    private fun isOwnBody(page: Page): Boolean =
        localWrites.containsBody(page.id, page.body) ||
            (page.bodyUpdateId?.isNotEmpty() == true &&
                localWrites.containsVersion(page.id, page.bodyUpdateId))

    /**
     * Keeps a draft that is newer than the node's body. If the node already has
     * an earlier save from this device (the cache or an interrupted process left
     * the draft's base behind), rebase the draft instead of calling it another
     * device's edit.
     */
    private fun pendingDraftFor(page: Page): Draft? {
        val pending = pendingDrafts[page.id] ?: return null
        if (pending.body == page.body) return null
        if (pending.base == page.body) {
            // The body is still the draft's base; only the edit token advanced
            // (for example after a title or property save). Keep the file in
            // step so a background retry uses the current basis.
            val refreshed = pending.withBasis(page.body, page.token)
            if (refreshed == pending) return pending
            pendingDrafts[page.id] = refreshed
            viewModelScope.launch(Dispatchers.IO) { drafts.save(refreshed) }
            return refreshed
        }
        if (!isOwnBody(page)) return pending
        val rebased = pending.withBasis(page.body, page.token)
        pendingDrafts[page.id] = rebased
        viewModelScope.launch(Dispatchers.IO) { drafts.save(rebased) }
        return rebased
    }

    private fun openInternal(id: String, origin: Origin?, newTab: Boolean = false) {
        debounceJob?.cancel()
        editEpoch++
        val state = _state.value
        val page = state.index.page(id) ?: return
        val pending = pendingDrafts[id]
        val pendingForPage = pendingDraftFor(page)
        val pendingBody =
            if (pendingForPage != null) {
                pendingForPage.body
            } else {
                null
            }
        // Search is an overlay, not a tab state: a result opened from it starts
        // the tab's page history fresh and the original tab is restored from
        // SearchReturn when Search closes.
        val fromSearch = origin == Origin.Search
        val history =
            if (newTab || fromSearch) emptyList() else pushHistory(state.open, id, state.history)
        val forward =
            if (newTab || fromSearch || state.open != id) emptyList() else state.forward
        val active = state.tabs.firstOrNull { it.key == state.activeTab }
        val fromHome = !newTab && active?.home == true
        val tab =
            if (newTab || fromHome) {
                Tab(++nextTab, id, emptyList(), emptyList())
            } else {
                Tab(state.activeTab ?: ++nextTab, id, history, forward)
            }
        val tabs =
            when {
                newTab ->
                    state.tabs.map {
                        if (it.key == state.activeTab) {
                            it.copy(
                                page = state.open,
                                history = state.history,
                                forward = state.forward,
                            )
                        } else {
                            it
                        }
                    } + tab
                fromHome -> state.tabs + tab
                state.activeTab == null -> state.tabs + tab
                else -> state.tabs.map { if (it.key == tab.key) tab else it }
            }
        _state.value = state.copy(
            activeTab = tab.key,
            tabs = tabs,
            open = id,
            history = history,
            forward = forward,
            origin = origin ?: state.origin,
            editing = true,
            draft = pendingBody ?: page.body,
            savedBody = page.body,
            editToken = page.token,
            editSession = state.editSession + 1,
            saving = false,
            finishing = false,
            saveFailed = pending?.batch != null,
            createFailed = false,
            externalChange = pendingBody != null && pendingForPage?.base != page.body,
            deletedRemotely = false,
            deleteFailed = false,
            search = false,
            allPages = false,
        )
        pruneImages(id)
        recordRecent(id)
    }

    /** Opens a linked page after flushing the current draft; on failure the page stays. */
    fun openSaving(id: String) {
        openSaving(id, null)
    }

    /**
     * Opens [id] after flushing the open page's draft, keeping [origin] so Back
     * returns to the list or search the row came from. A failed flush or an
     * unresolved conflict leaves that screen up instead of dropping the draft.
     */
    private fun openSaving(id: String, origin: Origin?) {
        val state = _state.value
        // done() and home() also stay on a conflict; opening another page would
        // throw the local draft away, so leave the list/search up.
        if (leaveBlocked(state.editing, state.finishing, state.externalChange)) return
        val page = state.current
        val text = state.draft
        val token = state.editToken
        if (!state.editing || page == null || text == null || token == null ||
            bodyEqualsPage(text, page.body)
        ) {
            openInternal(id, origin)
            return
        }
        debounceJob?.cancel()
        viewModelScope.launch {
            if (save(page.id, token, text, retryToken = true)) openInternal(id, origin)
        }
    }

    /** Discards the local draft and reloads the body the node last published. */
    fun reloadRemote() {
        val state = _state.value
        if (state.finishing) return
        val page = state.current ?: return
        val remote = state.index.page(page.id) ?: return
        debounceJob?.cancel()
        editEpoch++
        unresolvedBodyWrites.remove(page.id)
        pendingDrafts.remove(page.id)
        pruneImages(null)
        viewModelScope.launch(Dispatchers.IO) { drafts.clear(page.id) }
        _state.value = state.copy(
            draft = remote.body,
            savedBody = remote.body,
            editToken = remote.token,
            editSession = state.editSession + 1,
            saving = false,
            finishing = false,
            saveFailed = false,
            externalChange = false,
        )
    }

    /** Saves the local draft over the remote body, after the user chooses to. */
    fun overwriteLocal() {
        val state = _state.value
        if (!state.editing || state.finishing) return
        val page = state.current ?: return
        val text = state.draft ?: return
        val token = state.editToken ?: return
        val live = session ?: return
        debounceJob?.cancel()
        val started = editEpoch
        _state.value = state.copy(finishing = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            // Take a fresh basis so this write replaces the remote body instead of
            // becoming a sibling candidate of it.
            val fresh =
                runCatching {
                    withContext(Dispatchers.IO) { live.get(page.id) }
                }.getOrNull()?.let(::pageFrom)
            val writeToken = fresh?.token?.takeIf { it.isNotEmpty() }
            if (writeToken == null) {
                // Never turn an overwrite into a stale-basis sibling write.
                _state.value =
                    _state.value.copy(finishing = false, saving = false, saveFailed = true)
                return@launch
            }
            if (save(page.id, writeToken, text, retryToken = true, forceOverwrite = true, startedEpoch = started)) {
                _state.value = _state.value.copy(
                    finishing = false,
                    saving = false,
                    externalChange = if (editEpoch == started) false else _state.value.externalChange,
                )
            } else {
                _state.value = _state.value.copy(finishing = false, saving = false)
            }
        }
    }

    /**
     * Creates an empty wiki page with [title] and opens it in the editor. Titles
     * are not identities: a page with the same title is never reused or replaced.
     */
    fun create(
        title: String,
        body: String = "",
        attributes: Map<String, Any?> = emptyMap(),
        userAttributes: Map<String, String> = emptyMap(),
        openInNewTab: Boolean = false,
    ) {
        val state = _state.value
        // Also guards direct callers of create(): never replace an editor that
        // still has an unresolved body.
        if (leaveBlocked(state.editing, state.finishing, state.externalChange)) return
        val trimmed = title.trim()
        if (trimmed.isEmpty() || _state.value.creating) return
        val origin =
            when {
                _state.value.search -> Origin.Search
                _state.value.allPages -> Origin.AllPages
                else -> _state.value.origin
            }
        val live = session
        if (live == null || _state.value.status != Status.Ready) {
            _state.value = _state.value.copy(createFailed = true)
            return
        }
        _state.value = _state.value.copy(creating = true, createFailed = false)
        viewModelScope.launch {
            try {
                val id = Requests.randomIdHex()
                val now = nowMicros()
                val result = withContext(Dispatchers.IO) {
                    live.createContent(
                        body = FolioDocuments.normalizeBody(body),
                        attributes =
                            mapOf(
                                "title" to trimmed,
                                "type" to "page",
                                "schema" to 1,
                            ) + attributes,
                        userAttributes = userAttributes,
                        kinds = listOf(WIKI),
                        contentId = id,
                        namespace = WIKI,
                    )
                }
                localWrites.recordVersion(id, result.updateId)
                val raw = result.view ?: withContext(Dispatchers.IO) { live.get(id) }
                val page = pageFrom(raw.optJSONObject("view") ?: raw)
                if (page == null) {
                    _state.value = _state.value.copy(createFailed = true)
                    return@launch
                }
                // Prefer the receipt clock so the new page sorts with the node s data.
                val created =
                    page.copy(
                        updatedAt =
                            page.updatedAt.takeIf { it > 0 }
                                ?: (result.updatedAt ?: nowMicros()),
                    )
                traceCreated(_state.value, created, result.updateId)
                pageSetMutex.withLock {
                    // Register before the page set is swapped so a snapshot that
                    // was already in flight cannot drop the new page.
                    pendingCreates[created.id] = PendingCreate(created, nowMicros())
                    publishLocked(
                        _state.value.pages.filterNot { it.id == created.id } + created,
                        live = true,
                        confirmCreates = false,
                    )
                }
                openInternal(created.id, origin, newTab = openInNewTab)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                Log.w("Folio", "create failed", failure)
                _state.value = _state.value.copy(createFailed = true)
            } finally {
                _state.value = _state.value.copy(creating = false)
            }
        }
    }

    fun createFromTemplate(templateId: String, title: String) {
        val template = _state.value.index.page(templateId) ?: return
        val parsed = coreParseTemplate(template.body)
        createSaving(
            title = title,
            body = renderTemplate(parsed.body, title.trim(), LocalDate.now()),
            userAttributes = parsed.attributes.associate { it.key to it.value },
        )
    }

    fun done() {
        val state = _state.value
        if (isAtHomeRoot(state)) return
        val pending = state.open?.let(pendingDrafts::get)
        if (pending?.batch != null) {
            viewModelScope.launch { writeMutex.withLock { submitDocumentBatch(pending) } }
            return
        }
        if (!state.editing || state.finishing) return
        debounceJob?.cancel()
        if (state.externalChange) return
        val page = state.current
        val text = state.draft
        val token = state.editToken
        if (page == null || token == null || text == null || bodyEqualsPage(text, page.body)) {
            finishEdit()
            return
        }
        // Freeze input until the final save resolves. Otherwise text typed while the
        // save is in flight is dropped by finishEdit and by clearing the draft.
        _state.value = state.copy(finishing = true, saving = true, saveFailed = false)
        viewModelScope.launch {
            if (save(page.id, token, text, retryToken = true)) {
                finishEdit()
            } else {
                _state.value = _state.value.copy(finishing = false, saving = false)
            }
        }
    }

    /**
     * Leaves the page for the home screen from the full menu. The draft is saved
     * like Back, but the page history is cleared so Home is one action away.
     */
    fun home() {
        val state = _state.value
        if (state.finishing) return
        if (state.open == null) {
            if (state.tabs.isNotEmpty()) {
                finishToHomeTab()
            } else {
                _state.value =
                    state.copy(
                        search = false,
                        allPages = false,
                        settings = false,
                        sync = false,
                        searchQuery = "",
                        searchReturn = null,
                        origin = Origin.Home,
                    )
            }
            return
        }
        debounceJob?.cancel()
        // A remote change is a conflict to resolve, not a reason to drop the local
        // draft: stay like done() does, so the banner and its actions remain.
        if (state.externalChange) return
        val page = state.current
        val text = state.draft
        val token = state.editToken
        if (page == null || token == null || text == null || bodyEqualsPage(text, page.body)) {
            finishToHomeTab()
            return
        }
        _state.value =
            state.copy(
                finishing = true,
                saving = true,
                saveFailed = false,
                search = false,
                allPages = false,
            )
        viewModelScope.launch {
            if (save(page.id, token, text, retryToken = true)) {
                finishToHomeTab()
            } else {
                _state.value = _state.value.copy(finishing = false, saving = false)
            }
        }
    }

    /**
     * Explicit Home (not Back): keep a Home tab active so Home is a real place,
     * and opening a page from it creates a new tab instead of reusing it.
     */
    private fun finishToHomeTab() {
        if (_state.value.tabs.isEmpty()) {
            finishToHome()
            return
        }
        val before = _state.value
        finishToHome()
        val existing = before.tabs.firstOrNull { it.home }
        val tab = existing ?: Tab(++nextTab, null, emptyList(), home = true)
        val tabs = if (existing != null) before.tabs else before.tabs + tab
        _state.value = _state.value.copy(tabs = tabs, activeTab = tab.key)
    }

    private fun finishToHome() {
        pruneImages(null)
        editEpoch++
        _state.value =
            _state.value.copy(
                activeTab = null,
                open = null,
                history = emptyList(),
                forward = emptyList(),
                origin = Origin.Home,
                editing = false,
                draft = null,
                savedBody = null,
                editToken = null,
                saving = false,
                finishing = false,
                saveFailed = false,
                externalChange = false,
                deletedRemotely = false,
                search = false,
                allPages = false,
                searchQuery = "",
                searchReturn = null,
            )
    }

    /**
     * Deletes the open page after the UI confirmation. The editor closes only when
     * the node accepted the deletion; a stale token is refreshed once first.
     */
    fun delete() {
        val state = _state.value
        if (state.finishing) return
        val page = state.current ?: return
        val live = session
        if (live == null) {
            _state.value = state.copy(deleteFailed = true)
            return
        }
        debounceJob?.cancel()
        val token = state.editToken ?: page.token
        _state.value =
            state.copy(
                finishing = true,
                deleting = true,
                saving = false,
                saveFailed = false,
                deleteFailed = false,
            )
        viewModelScope.launch {
            // Wait for a queued body write, then delete from the basis it
            // returned. Using the token captured before the write would make
            // the deletion a sibling of this device's own edit.
            val deleted =
                writeMutex.withLock {
                    when (recoverUnresolvedBody(page.id, "")) {
                        BodyWriteRecovery.Blocked, BodyWriteRecovery.Unknown -> false
                        else -> {
                            val before = _state.value
                            val currentToken = before.editToken ?: token
                            val fresh =
                                runCatching {
                                    withContext(Dispatchers.IO) { live.get(page.id) }
                                }.getOrNull()?.let(::pageFrom)
                            if (fresh == null) return@withLock false
                            val decision =
                                reconcileFreshBasis(
                                    localBase = before.savedBody ?: page.body,
                                    localToken = currentToken,
                                    localBody = null,
                                    freshBody = fresh.body,
                                    freshToken = fresh.token,
                                    ownBody = isOwnBody(fresh),
                                )
                            if (decision.outcome != FreshBasisOutcome.Proceed ||
                                fresh.conflicts.isNotEmpty() ||
                                fresh.deletedConflict
                            ) {
                                if (decision.outcome == FreshBasisOutcome.Conflict) {
                                    editEpoch++
                                    _state.value =
                                        before.copy(
                                            externalChange = true,
                                            finishing = false,
                                            deleting = false,
                                            deleteFailed = false,
                                        )
                                } else {
                                    _state.value =
                                        before.copy(
                                            finishing = false,
                                            deleting = false,
                                            deleteFailed = true,
                                        )
                                }
                                return@withLock false
                            }
                            _state.value =
                                before.copy(
                                    savedBody = decision.base,
                                    editToken = decision.token,
                                )
                            deletePage(live, page.id, decision.token)
                        }
                    }
                }
            if (deleted) {
                applyDeletion(page.id)
            } else {
                _state.value =
                    _state.value.copy(
                        finishing = false,
                        deleting = false,
                        deleteFailed = true,
                    )
            }
        }
    }

    private suspend fun deletePage(live: HarmionSession, id: String, token: String): Boolean {
        var current = token
        repeat(2) { attempt ->
            if (attempt == 0 && current.isEmpty()) {
                val fresh =
                    runCatching {
                        withContext(Dispatchers.IO) { live.get(id) }
                    }.getOrNull()?.let(::pageFrom)
                if (fresh == null || fresh.token.isEmpty()) return false
                current = fresh.token
            }
            try {
                withContext(Dispatchers.IO) { live.deleteContent(id, current) }
                return true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: HarmionException) {
                // A token from the offline cache may predate another device's write.
                if (attempt == 0 && failure.code in TOKEN_RETRY_CODES) {
                    val fresh =
                        runCatching {
                            withContext(Dispatchers.IO) { live.get(id) }
                        }.getOrNull()?.let(::pageFrom)
                    if (fresh != null && fresh.token.isNotEmpty() && fresh.token != current) {
                        current = fresh.token
                        return@repeat
                    }
                }
                Log.w("Folio", "delete failed", failure)
                return false
            } catch (failure: Exception) {
                Log.w("Folio", "delete failed", failure)
                return false
            }
        }
        return false
    }

    private suspend fun applyDeletion(id: String) = pageSetMutex.withLock {
        debounceJob?.cancel()
        editEpoch++
        unresolvedBodyWrites.remove(id)
        pendingCreates.remove(id)
        recentlyDeleted[id] = nowMicros()
        pendingDrafts.remove(id)
        localWrites.clear(id)
        pruneImages(_state.value.open?.takeUnless { it == id })
        withContext(Dispatchers.IO) {
            // Drafts for other pages are independent; only this page's file goes.
            drafts.clear(id)
        }
        val before = _state.value
        val pages = before.pages.filterNot { it.id == id }
        // The graph copies every body, so build it off the main thread. A
        // snapshot may land while it builds; then it is built again from that.
        val index = withContext(Dispatchers.Default) { LinkIndex(pages) }
        val state = _state.value
        val next =
            if (state.pages == before.pages) {
                afterDeletion(state, id, index)
            } else {
                afterDeletion(state, id)
            }
        _state.value = next
        recents.save(next.recentIds)
        recents.saveVisits(next.frecency)
    }

    /**
     * Saves a body directly to a page embedded in the open page. The host draft
     * and its edit token are untouched; the embedded page is replaced in the
     * shared index so every occurrence refreshes. Returns null when the node
     * rejects the write or no writable target is available.
     */
    suspend fun saveEmbeddedBody(page: Page, body: String): Page? =
        saveEmbedded(page, body = body, namespace = WIKI)

    /** Saves the embedded page's `wiki.title`; its body is left untouched. */
    suspend fun saveEmbeddedTitle(page: Page, title: String): Page? =
        saveEmbedded(page, attributes = mapOf("title" to title), namespace = WIKI)

    /** Sets or clears one attribute on an embedded page. */
    suspend fun saveEmbeddedAttribute(
        page: Page,
        namespace: String,
        key: String,
        value: String?,
        previousKey: String? = null,
    ): Page? {
        if (value == null) {
            return saveEmbedded(page, clear = namespace to key)
        }
        return saveEmbedded(
            page,
            attributes = mapOf(key to value),
            namespace = namespace,
            clear = previousKey?.takeIf { it != key }?.let { namespace to it },
        )
    }

    fun embeddedEditorChanged(open: Boolean) {
        val draft = _state.value.open?.let(pendingDrafts::get) ?: return
        // Image registration has its own verified, atomic commit path.
        if (draft.images.isNotEmpty()) return
        if (open) debounceJob?.cancel()
        else if (!_state.value.externalChange && !_state.value.saveFailed && _state.value.draft == draft.body) updateBody(draft.body)
    }

    private suspend fun saveEmbedded(
        page: Page,
        body: String? = null,
        attributes: Map<String, Any?> = emptyMap(),
        namespace: String = WIKI,
        clear: Pair<String, String>? = null,
    ): Page? = writeMutex.withLock {
        val initial = _state.value
        initial.current?.let { host ->
            when (recoverUnresolvedBody(host.id, "")) {
                BodyWriteRecovery.Blocked, BodyWriteRecovery.Unknown -> return@withLock null
                else -> Unit
            }
        }
        val state = _state.value
        val host = state.current
        val draft = host?.id?.let(pendingDrafts::get)
        if (draft?.batch != null) {
            if (draft.batch.target != page.id) return@withLock null
            val saved = submitDocumentBatch(draft) ?: return@withLock null
            // A subsequent edit may have different values from the journaled one.
            return@withLock saved.takeIf {
                (body == null || it.body == FolioDocuments.normalizeBody(body)) &&
                    attributes.all { (key, value) ->
                        if (namespace == WIKI && key == "title") it.title == value
                        else it.attributes.contains(PageAttribute(namespace, key, value.toString()))
                    } && (clear == null || it.attributes.none { attr -> attr.namespace == clear.first && attr.key == clear.second })
            }
        }
        if (host == null || draft == null || !state.editing || bodyEqualsPage(draft.body, state.savedBody ?: host.body)) {
            return@withLock saveEmbeddedOnly(page, body, attributes, namespace, clear)
        }
        if (host.id == page.id || state.externalChange || draft.images.isNotEmpty() || page.token.isEmpty()) return@withLock null
        val live = session ?: return@withLock null
        val principal = cachedIdentity ?: return@withLock null
        val hostToken = state.editToken?.takeIf { it.isNotEmpty() } ?: draft.token
        val childToken = page.token
        var basisDraft: Draft = draft
        var targetBase = page.body
        run {
            // Token strings are freshly minted on every read, so the only safe
            // check is the node's current basis. Verify both pages even while
            // live: a lost receipt or delayed notification can leave both stale.
            val freshHost =
                runCatching {
                    withContext(Dispatchers.IO) { live.get(host.id, principal) }
                }.getOrNull()?.let(::pageFrom) ?: return@withLock null
            val freshChild =
                runCatching {
                    withContext(Dispatchers.IO) { live.get(page.id, principal) }
                }.getOrNull()?.let(::pageFrom) ?: return@withLock null
            targetBase = freshChild.body
            val hostDecision =
                reconcileFreshBasis(
                    localBase = state.savedBody ?: host.body,
                    localToken = hostToken,
                    localBody = draft.body,
                    freshBody = freshHost.body,
                    freshToken = freshHost.token,
                    ownBody = isOwnBody(freshHost),
                )
            if (hostDecision.outcome == FreshBasisOutcome.Conflict) {
                editEpoch++
                _state.value = _state.value.copy(externalChange = true, saving = false, saveFailed = false)
                return@withLock null
            }
            if (hostDecision.outcome == FreshBasisOutcome.Unwritable) {
                _state.value = _state.value.copy(saveFailed = true, saving = false)
                return@withLock null
            }
            val childDecision =
                reconcileFreshBasis(
                    localBase = page.body,
                    localToken = childToken,
                    localBody = body,
                    freshBody = freshChild.body,
                    freshToken = freshChild.token,
                    ownBody = isOwnBody(freshChild),
                )
            if (childDecision.outcome == FreshBasisOutcome.Conflict ||
                childDecision.outcome == FreshBasisOutcome.Unwritable
            ) {
                if (_state.value.open == host.id) {
                    val remoteConflict = childDecision.outcome == FreshBasisOutcome.Conflict
                    _state.value =
                        _state.value.copy(
                            saveFailed = !remoteConflict,
                            saving = false,
                            externalChange = _state.value.externalChange || remoteConflict,
                        )
                }
                return@withLock null
            }
            basisDraft = draft.withBasis(hostDecision.base, hostDecision.token)
            if (basisDraft != draft) {
                pendingDrafts[host.id] = basisDraft
                withContext(Dispatchers.IO) { drafts.save(basisDraft) }
            }
            _state.value =
                _state.value.copy(
                    savedBody = hostDecision.base,
                    editToken = hostDecision.token,
                )
        }
        val fields = buildList {
            body?.let { add(Requests.body(FolioDocuments.normalizeBody(it))) }
            attributes.forEach { (key, value) -> add(Requests.attribute(namespace, key, value)) }
            clear?.let { add(Requests.unsetAttribute(it.first, it.second)) }
        }
        try {
            if (pendingDrafts[host.id] != basisDraft || cachedIdentity != principal) return@withLock null
            val journal =
                basisDraft.copy(
                    seq = ++draftSeq,
                    batch =
                        PendingDocumentBatch(
                            encoded = "",
                            target = page.id,
                            principal = imageScope(principal),
                            hostBody = FolioDocuments.normalizeBody(draft.body),
                            targetBase = targetBase,
                            childFields = fields.map { it.toString() },
                            attempted = false,
                        ),
                )
            pendingDrafts[host.id] = journal
            if (!withContext(NonCancellable + Dispatchers.IO) { drafts.save(journal) }) {
                pendingDrafts[host.id] = basisDraft
                return@withLock null
            }
            localWrites.recordBody(host.id, FolioDocuments.normalizeBody(draft.body))
            submitDocumentBatch(journal)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (_state.value.open == host.id) _state.value = _state.value.copy(saveFailed = true, saving = false)
            null
        }
    }

    private fun batchRejected(failure: Exception): Boolean =
        failure is HarmionException &&
            failure.code in setOf(
                "http_400", "http_403", "http_404", "http_409", "http_410", "http_413",
                "invalid_request", "token_expired", "request_id_reuse",
            )

    private suspend fun releaseDocumentBatch(frozen: Draft) {
        if (pendingDrafts[frozen.pageId] != frozen) return
        val editable = frozen.copy(batch = null, seq = ++draftSeq)
        if (withContext(Dispatchers.IO) { drafts.save(editable) }) pendingDrafts[editable.pageId] = editable
    }

    private fun pageMatchesBatchFields(page: Page, fields: List<String>): Boolean {
        if (fields.isEmpty()) return false
        return fields.all { text ->
            val field = runCatching { JSONObject(text) }.getOrNull() ?: return false
            when (field.optString("field")) {
                "body" -> page.body == FolioDocuments.normalizeBody(field.optString("text"))
                "attribute" -> {
                    val namespace = field.optString("namespace")
                    val key = field.optString("key")
                    if (namespace.isEmpty() || key.isEmpty()) return false
                    if (field.optBoolean("absent")) {
                        if (namespace == WIKI && key == "title") page.title.isEmpty()
                        else page.attributes.none { it.namespace == namespace && it.key == key }
                    } else {
                        val value = if (field.isNull("value")) "" else field.opt("value")?.toString() ?: ""
                        if (namespace == WIKI && key == "title") page.title == value
                        else page.attributes.any {
                            it.namespace == namespace && it.key == key && it.value == value
                        }
                    }
                }
                else -> false
            }
        }
    }

    private suspend fun finishDocumentBatch(
        draft: Draft,
        batch: PendingDocumentBatch,
        pages: List<Page>,
        identity: AuthorizationIdentity,
    ): Page {
        val host = pages.first()
        val target = pages.last()
        host.bodyUpdateId?.takeIf { it.isNotEmpty() }?.let {
            localWrites.recordVersion(draft.pageId, it)
        }
        target.bodyUpdateId?.takeIf { it.isNotEmpty() }?.let {
            localWrites.recordVersion(batch.target, it)
        }
        if (cachedIdentity != identity || pendingDrafts[draft.pageId] != draft) return target
        pendingDrafts.remove(draft.pageId)
        withContext(Dispatchers.IO) { drafts.clear(draft.pageId, draft.seq) }
        if (_state.value.open == draft.pageId) {
            _state.value =
                _state.value.copy(
                    savedBody = host.body,
                    draft = host.body,
                    editToken = host.token,
                    saving = false,
                    saveFailed = false,
                    externalChange = false,
                )
        }
        publish(_state.value.pages.filterNot { it.id == draft.pageId || it.id == batch.target } + pages)
        return target
    }

    /** Both the first submission and explicit recovery verify the basis before sending. */
    private suspend fun submitDocumentBatch(draft: Draft): Page? {
        val initialBatch = draft.batch ?: return null
        val identity = cachedIdentity ?: return null
        val live = session ?: return null
        if (imageScope(identity) != initialBatch.principal || pendingDrafts[draft.pageId] != draft) return null
        var confirmed = false
        var workingDraft = draft
        return try {
            var batch = initialBatch
            if (batch.childFields.isEmpty() && batch.encoded.isNotEmpty()) {
                // Legacy journal cannot be reconstructed safely; keep the draft
                // editable instead of replaying frozen tokens.
                releaseDocumentBatch(draft)
                _state.value = _state.value.copy(saveFailed = true, saving = false)
                return null
            }
            if (batch.attempted) {
                if (batch.encoded.isEmpty()) {
                    releaseDocumentBatch(draft)
                    _state.value = _state.value.copy(saveFailed = true, saving = false)
                    return null
                }
                val hostFresh = pageFrom(live.get(draft.pageId, identity)) ?: return null
                val targetFresh = pageFrom(live.get(batch.target, identity)) ?: return null
                val applied =
                    batch.hostBody.isNotEmpty() &&
                        batch.childFields.isNotEmpty() &&
                        bodyEqualsPage(batch.hostBody, hostFresh.body) &&
                        pageMatchesBatchFields(targetFresh, batch.childFields)
                if (!applied) {
                    // The frozen request is not provably committed and its basis
                    // is no longer current. Do not replay stale tokens.
                    releaseDocumentBatch(draft)
                    _state.value = _state.value.copy(saveFailed = true, saving = false)
                    return null
                }
                return finishDocumentBatch(draft, batch, listOf(hostFresh, targetFresh), identity)
            }
            if (!live.supportsSaveBatch(identity)) {
                throw HarmionException("batch_unsupported", "unsupported node")
            }
            val hostFresh = pageFrom(live.get(draft.pageId, identity)) ?: return null
            val targetFresh = pageFrom(live.get(batch.target, identity)) ?: return null
            val hostBody = batch.hostBody.ifEmpty { FolioDocuments.normalizeBody(draft.body) }
            val hostDecision =
                reconcileFreshBasis(
                    localBase = draft.base.ifEmpty { hostFresh.body },
                    localToken = draft.token,
                    localBody = hostBody,
                    freshBody = hostFresh.body,
                    freshToken = hostFresh.token,
                    ownBody = isOwnBody(hostFresh),
                )
            if (hostDecision.outcome == FreshBasisOutcome.Conflict) {
                if (_state.value.open == draft.pageId) {
                    editEpoch++
                    _state.value =
                        _state.value.copy(externalChange = true, saving = false, saveFailed = false)
                }
                return null
            }
            if (hostDecision.outcome == FreshBasisOutcome.Unwritable) {
                _state.value = _state.value.copy(saveFailed = true, saving = false)
                return null
            }
            val childFields = batch.childFields.map { JSONObject(it) }
            val targetBody =
                childFields.firstOrNull { it.optString("field") == "body" }?.optString("text")
            val targetDecision =
                reconcileFreshBasis(
                    localBase = batch.targetBase.ifEmpty { targetFresh.body },
                    localToken = targetFresh.token,
                    localBody = targetBody,
                    freshBody = targetFresh.body,
                    freshToken = targetFresh.token,
                    ownBody = isOwnBody(targetFresh),
                )
            if (targetDecision.outcome == FreshBasisOutcome.Conflict) {
                if (_state.value.open == draft.pageId) {
                    _state.value = _state.value.copy(saveFailed = true, saving = false)
                }
                return null
            }
            if (targetDecision.outcome == FreshBasisOutcome.Unwritable) {
                _state.value = _state.value.copy(saveFailed = true, saving = false)
                return null
            }
            val hostRequest =
                Requests.edit(
                    draft.pageId,
                    hostDecision.token,
                    listOf(Requests.body(hostBody)),
                )
            val childRequest = Requests.edit(batch.target, targetDecision.token, childFields)
            val encoded = live.prepareBatch(listOf(hostRequest, childRequest))
            val prepared =
                batch.copy(
                    encoded = encoded,
                    targetBase = targetFresh.body,
                    attempted = true,
                )
            val journal = workingDraft.copy(seq = ++draftSeq, batch = prepared)
            if (pendingDrafts[workingDraft.pageId] != workingDraft) return null
            pendingDrafts[workingDraft.pageId] = journal
            if (!withContext(NonCancellable + Dispatchers.IO) { drafts.save(journal) }) {
                pendingDrafts[journal.pageId] = workingDraft
                return null
            }
            workingDraft = journal
            batch = prepared
            val receipts = live.saveBatch(batch.encoded, 2, identity)
            confirmed = true
            // Results follow the request order: the host page then the target.
            receipts.getOrNull(0)?.let { localWrites.recordVersion(draft.pageId, it.updateId) }
            receipts.getOrNull(1)?.let { localWrites.recordVersion(batch.target, it.updateId) }
            val pages = listOf(draft.pageId, batch.target).map { id ->
                pageFrom(live.get(id, identity)) ?: return null
            }
            finishDocumentBatch(workingDraft, batch, pages, identity)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (!confirmed && batchRejected(failure)) releaseDocumentBatch(workingDraft)
            _state.value = _state.value.copy(saveFailed = true, saving = false)
            null
        }
    }

    private suspend fun saveEmbeddedOnly(
        page: Page,
        body: String? = null,
        attributes: Map<String, Any?> = emptyMap(),
        namespace: String = WIKI,
        clear: Pair<String, String>? = null,
    ): Page? {
        val live = session ?: return null
        if (page.id == _state.value.open) return null
        val fresh =
            runCatching {
                withContext(Dispatchers.IO) { live.get(page.id) }
            }.getOrNull()?.let(::pageFrom) ?: return null
        val decision =
            reconcileFreshBasis(
                localBase = page.body,
                localToken = page.token,
                localBody = body,
                freshBody = fresh.body,
                freshToken = fresh.token,
                ownBody = isOwnBody(fresh),
            )
        if (decision.outcome == FreshBasisOutcome.Conflict ||
            decision.outcome == FreshBasisOutcome.Unwritable
        ) return null
        if (decision.outcome == FreshBasisOutcome.AlreadyStored) {
            publish(
                _state.value.pages.filterNot { it.id == fresh.id } + fresh,
                live = _state.value.live,
            )
            return fresh
        }
        var token = decision.token
        var base = decision.base
        if (token.isEmpty()) return null
        repeat(2) { attempt ->
            try {
                val result =
                    withContext(Dispatchers.IO) {
                        if (clear != null) {
                            live.clearAttribute(page.id, token, clear.first, clear.second)
                        } else {
                            live.editContent(
                                page.id,
                                token,
                                body = body?.let(FolioDocuments::normalizeBody),
                                attributes = attributes,
                                namespace = namespace,
                            )
                        }
                    }
                if (body != null) localWrites.recordVersion(page.id, result.updateId)
                val saved =
                    result.view?.let(::pageFrom) ?: run {
                        val fresh =
                            runCatching {
                                withContext(Dispatchers.IO) { live.get(page.id) }
                            }.getOrNull()?.let(::pageFrom)
                        fresh?.copy(
                            body = body ?: fresh.body,
                            updatedAt = result.updatedAt ?: nowMicros(),
                        ) ?: page.copy(
                            body = body ?: page.body,
                            updatedAt = result.updatedAt ?: nowMicros(),
                            token = result.editToken.ifEmpty { token },
                        )
                    }
                if (saved.id == _state.value.open) return null
                publish(_state.value.pages.filterNot { it.id == saved.id } + saved)
                return saved
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: HarmionException) {
                if (attempt == 0 &&
                    (failure.code == "http_410" || failure.code == "token_expired")
                ) {
                    val fresh =
                        runCatching {
                            withContext(Dispatchers.IO) { live.get(page.id) }
                        }.getOrNull()?.let(::pageFrom)
                    if (fresh != null) {
                        val retry =
                            reconcileFreshBasis(
                                localBase = base,
                                localToken = token,
                                localBody = body,
                                freshBody = fresh.body,
                                freshToken = fresh.token,
                                ownBody = isOwnBody(fresh),
                            )
                        when (retry.outcome) {
                            FreshBasisOutcome.Proceed -> {
                                base = retry.base
                                token = retry.token
                                return@repeat
                            }
                            FreshBasisOutcome.AlreadyStored -> {
                                publish(
                                    _state.value.pages.filterNot { it.id == fresh.id } + fresh,
                                    live = _state.value.live,
                                )
                                return fresh
                            }
                            FreshBasisOutcome.Conflict, FreshBasisOutcome.Unwritable -> {
                                return null
                            }
                        }
                    }
                }
                Log.w("Folio", "embedded save failed", failure)
                return null
            } catch (failure: Exception) {
                Log.w("Folio", "embedded save failed", failure)
                return null
            }
        }
        return null
    }

    private fun finishEdit() {
        pruneImages(null)
        editEpoch++
        _state.value = _state.value.copy(
            editing = false,
            draft = null,
            savedBody = null,
            editToken = null,
            saving = false,
            finishing = false,
            saveFailed = false,
        )
        back()
    }

    fun updateBody(text: String) {
        val state = _state.value
        if (state.open?.let(pendingDrafts::get)?.batch != null) return
        if (!state.editing || (state.finishing && !state.titleSaving)) return
        _state.value = state.copy(draft = text)
        val page = state.current ?: return
        val token = state.editToken ?: return
        val draft =
            Draft(
                pageId = page.id,
                body = text,
                token = token,
                base = state.savedBody ?: page.body,
                seq = ++draftSeq,
                images = pendingImages.references(text, pendingDrafts[page.id]?.images.orEmpty()),
            )
        pendingDrafts[page.id] = draft
        viewModelScope.launch(Dispatchers.IO) { drafts.save(draft) }
        if (state.externalChange) return
        debounceJob?.cancel()
        _state.value = _state.value.copy(saving = true, saveFailed = false)
        debounceJob = viewModelScope.launch {
            delay(DEBOUNCE_MS)
            if (!_state.value.editing) return@launch
            // Launch on the view model scope so the next keystroke cancels only
            // the debounce, never a write that already reached the node.
            viewModelScope.launch {
                save(page.id, token, text, retryToken = true, requestId = draft.requestId)
            }
        }
    }

    /**
     * Serializes one write. Returns true only when the result was applied to the
     * current state. The basis is read under the lock, not at the keystroke, so a
     * save that waited for an earlier one starts from the token that earlier save
     * returned.
     */
    private suspend fun save(
        pageId: String,
        token: String,
        text: String?,
        retryToken: Boolean,
        forceOverwrite: Boolean = false,
        startedEpoch: Long = editEpoch,
        allowClosed: Boolean = false,
        attributes: Map<String, Any?> = emptyMap(),
        attributeNamespace: String = "user",
        requestId: String? = null,
    ): Boolean =
        writeMutex.withLock {
            saveAttempt(
                pageId = pageId,
                token = token,
                text = text,
                retryToken = retryToken,
                forceOverwrite = forceOverwrite,
                startedEpoch = startedEpoch,
                allowClosed = allowClosed,
                attributes = attributes,
                attributeNamespace = attributeNamespace,
                requestId = requestId,
            )
        }

    /**
     * Resolves a write whose earlier receipt was lost before a newer write is
     * sent. The node returns the first receipt for the same request id, so the
     * app learns the basis it never saw instead of writing a sibling candidate.
     */
    private suspend fun recoverUnresolvedBody(
        pageId: String,
        incomingRequestId: String,
    ): BodyWriteRecovery {
        val pending = unresolvedBodyWrites[pageId] ?: return BodyWriteRecovery.None
        if (pending.requestId == incomingRequestId) return BodyWriteRecovery.None
        val live = session ?: return BodyWriteRecovery.Unknown
        return try {
            val result =
                if (pending.descriptors.isEmpty()) {
                    live.save(pending.requestJson)
                } else {
                    val identity = cachedIdentity ?: return BodyWriteRecovery.Unknown
                    live.saveOriginals(pending.requestJson, pending.descriptors, identity)
                }
            unresolvedBodyWrites.remove(pageId)
            applyRecoveredBody(pageId, pending, result)
            BodyWriteRecovery.Recovered
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: HarmionException) {
            when (recoveryAfterWriteFailure(failure.code)) {
                BodyWriteRecovery.NotCommitted -> {
                    unresolvedBodyWrites.remove(pageId)
                    BodyWriteRecovery.NotCommitted
                }
                BodyWriteRecovery.Blocked -> {
                    unresolvedBodyWrites.remove(pageId)
                    Log.w("Folio", "unresolved body write rejected: ${failure.code}")
                    BodyWriteRecovery.Blocked
                }
                else -> {
                    Log.w("Folio", "unresolved body write is still unknown: ${failure.code}")
                    BodyWriteRecovery.Unknown
                }
            }
        } catch (failure: Exception) {
            Log.w("Folio", "unresolved body write failed", failure)
            BodyWriteRecovery.Unknown
        }
    }

    /** Applies the receipt recovered for [pending], keeping any newer draft. */
    private suspend fun applyRecoveredBody(
        pageId: String,
        pending: UnresolvedBodyWrite,
        result: SaveResult,
    ) {
        if (pending.body != null) localWrites.recordVersion(pageId, result.updateId)
        val state = _state.value
        val openSame = state.open == pageId
        val current = state.index.page(pageId) ?: return
        // The page moved on (a remote edit) while the earlier receipt was lost.
        // Do not apply that receipt's older body or token over the newer page.
        if (openSame && state.savedBody != null && current.body != state.savedBody &&
            pending.body != null && current.body != pending.body
        ) {
            return
        }
        val saved = result.view?.let(::pageFrom)
        val savedBody = saved?.body ?: pending.body
        val pageBody =
            if (pending.body != null) savedBody ?: current.body else saved?.body ?: current.body
        val page =
            (saved ?: current).copy(
                body = pageBody,
                token = result.editToken.ifEmpty { saved?.token ?: current.token },
                updatedAt = maxOf(saved?.updatedAt ?: 0L, result.updatedAt ?: 0L, current.updatedAt),
                bodyUpdateId =
                    saved?.bodyUpdateId ?: (if (pending.body != null) {
                        result.updateId.takeIf { it.isNotEmpty() }
                    } else null) ?: current.bodyUpdateId,
            )
        val ordered =
            (state.pages.filterNot { it.id == pageId } + page)
                .sortedWith(compareByDescending<Page> { it.updatedAt }.thenBy { it.id })
        val index = withContext(Dispatchers.Default) { LinkIndex(ordered) }
        val bodyForState = savedBody ?: pageBody
        val next =
            state.copy(
                pages = ordered,
                index = index,
                editToken =
                    if (openSame) result.editToken.ifEmpty { pending.token } else state.editToken,
                savedBody = if (openSame && pending.body != null) bodyForState else state.savedBody,
                draft =
                    if (openSame && pending.body != null) {
                        draftAfterSave(pending.body, state.draft, bodyForState)
                    } else {
                        state.draft
                    },
                saving = if (openSame) false else state.saving,
                saveFailed = if (openSame) false else state.saveFailed,
                status = if (state.status == Status.Failed) Status.Ready else state.status,
            )
        _state.value = next
        val draft = pendingDrafts[pageId]
        if (draft != null) {
            val draftBody = if (pending.body != null) bodyForState else page.body
            if (pending.body != null &&
                bodyEqualsPage(draft.body, bodyForState) &&
                draft.images.all { next.index.page(it.id) != null }
            ) {
                pendingDrafts.remove(pageId)
                withContext(Dispatchers.IO) { drafts.clear(pageId, draft.seq) }
            } else {
                val rebased = draft.withBasis(draftBody, result.editToken)
                pendingDrafts[pageId] = rebased
                withContext(Dispatchers.IO) { drafts.save(rebased) }
            }
        }
    }

    /**
     * One write under [writeMutex]. A started write is never cancelled, so the
     * receipt arrives even when a newer keystroke or a page change follows it.
     */
    private suspend fun saveAttempt(
        pageId: String,
        token: String,
        text: String?,
        retryToken: Boolean,
        forceOverwrite: Boolean,
        startedEpoch: Long,
        allowClosed: Boolean,
        attributes: Map<String, Any?>,
        attributeNamespace: String,
        requestId: String?,
    ): Boolean {
        // One logical write keeps one id across the token refresh below, so a lost
        // response can still be matched to its first receipt.
        val writeRequestId = requestId ?: Requests.randomIdHex()
        val live = session
        if (live == null) {
            _state.value = _state.value.copy(saving = false, saveFailed = true)
            return false
        }
        if (pendingDrafts[pageId]?.batch != null) return false
        val ticket = ++saveTicket
        fun current(): Boolean = ticket == saveTicket && (forceOverwrite || startedEpoch == editEpoch)
        fun clearSaving() {
            if (_state.value.open == pageId) {
                _state.value = _state.value.copy(saving = false)
            }
        }
        if (!current()) {
            clearSaving()
            return false
        }
        val body = text?.let(FolioDocuments::normalizeBody)
        // A newer write must not be sent while an earlier body write's outcome is
        // unknown: the old token would name a basis the node may have advanced.
        val initial = _state.value
        if (initial.open == pageId || allowClosed) {
            when (recoverUnresolvedBody(pageId, writeRequestId)) {
                BodyWriteRecovery.Recovered -> {
                    val targetBody =
                        if (initial.open == pageId) _state.value.savedBody
                        else _state.value.index.page(pageId)?.body
                    if (body != null && attributes.isEmpty() &&
                        targetBody != null && bodyEqualsPage(body, targetBody)
                    ) {
                        if (initial.open == pageId) clearAcknowledgedOpenDraft()
                        clearSaving()
                        return true
                    }
                }
                BodyWriteRecovery.NotCommitted, BodyWriteRecovery.None -> Unit
                BodyWriteRecovery.Blocked, BodyWriteRecovery.Unknown -> {
                    if (_state.value.open == pageId) {
                        _state.value = _state.value.copy(saving = false, saveFailed = true)
                    } else {
                        clearSaving()
                    }
                    return false
                }
            }
        }
        if (!current()) {
            clearSaving()
            return false
        }
        val stateNow = _state.value
        val editingThis = stateNow.open == pageId
        // A body write queued before the editor closed, or one the user superseded
        // by opening another page, must not append a second update.
        if (text != null && !allowClosed && !editingThis) {
            clearSaving()
            return false
        }
        // A remote body change must surface as a conflict, never be overwritten by
        // a write that was queued before the change arrived.
        if (!forceOverwrite && editingThis && stateNow.externalChange) {
            clearSaving()
            return false
        }
        var writeToken =
            if (!forceOverwrite && editingThis) {
                stateNow.editToken?.takeIf { it.isNotEmpty() } ?: token
            } else {
                token
            }
        var baseAtStart = if (editingThis) stateNow.savedBody else stateNow.index.page(pageId)?.body
        fun forOpen(): Boolean = current() && _state.value.open == pageId
        fun applied(): Boolean = forOpen() || (allowClosed && current())
        // A page restored from the offline cache can carry an old basis. Writing
        // from it makes the node create a sibling candidate even on one device.
        // Verify the basis once before the first live snapshot arrives, for body,
        // title and property writes alike.
        if (editingThis && !forceOverwrite && !stateNow.live) {
            val fresh =
                try {
                    withContext(Dispatchers.IO) { live.get(pageId) }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    Log.w("Folio", "cannot verify cached basis before save", failure)
                    if (forOpen()) {
                        _state.value = _state.value.copy(saving = false, saveFailed = true)
                    }
                    return false
                }.let(::pageFrom)
            if (fresh == null) {
                if (forOpen()) {
                    _state.value = _state.value.copy(saving = false, saveFailed = true)
                }
                return false
            }
            var acknowledged = false
            var conflicted = false
            var unwritable = false
            var aborted = false
            var refreshedDraft: Draft? = null
            var clearedDraft: Draft? = null
            pageSetMutex.withLock {
                val latest = _state.value
                if (!current() || latest.open != pageId || !latest.editing) {
                    aborted = true
                    return@withLock
                }
                val localBase = latest.savedBody ?: latest.index.page(pageId)?.body.orEmpty()
                val localToken = latest.editToken?.takeIf { it.isNotEmpty() } ?: token
                val own =
                    localWrites.containsBody(pageId, fresh.body) ||
                        (fresh.bodyUpdateId?.isNotEmpty() == true &&
                            localWrites.containsVersion(pageId, fresh.bodyUpdateId))
                val decision =
                    reconcileFreshBasis(
                        localBase = localBase,
                        localToken = localToken,
                        localBody = body,
                        freshBody = fresh.body,
                        freshToken = fresh.token,
                        ownBody = own,
                    )
                val ordered =
                    (latest.pages.filterNot { it.id == fresh.id } + fresh)
                        .sortedWith(compareByDescending<Page> { it.updatedAt }.thenBy { it.id })
                val newIndex = withContext(Dispatchers.Default) { LinkIndex(ordered) }
                when (decision.outcome) {
                    FreshBasisOutcome.AlreadyStored -> {
                        acknowledged = true
                        val pending = pendingDrafts[pageId]
                        if (pending != null &&
                            bodyEqualsPage(pending.body, fresh.body) &&
                            pending.images.all { latest.index.page(it.id) != null }
                        ) {
                            pendingDrafts.remove(pageId)
                            clearedDraft = pending
                        } else if (pending != null) {
                            val updated = pending.withBasis(fresh.body, decision.token)
                            if (updated != pending) {
                                pendingDrafts[pageId] = updated
                                refreshedDraft = updated
                            }
                        }
                        _state.value =
                            latest.copy(
                                pages = ordered,
                                index = newIndex,
                                saving = false,
                                saveFailed = false,
                                savedBody = fresh.body,
                                draft = draftAfterSave(text, latest.draft, fresh.body),
                                editToken = decision.token,
                                externalChange = false,
                                deletedRemotely = false,
                                status =
                                    if (latest.status == Status.Failed) Status.Ready else latest.status,
                            )
                    }
                    FreshBasisOutcome.Conflict -> {
                        conflicted = true
                        editEpoch++
                        _state.value =
                            latest.copy(
                                pages = ordered,
                                index = newIndex,
                                saving = false,
                                saveFailed = false,
                                externalChange = true,
                            )
                    }
                    FreshBasisOutcome.Unwritable -> {
                        unwritable = true
                        _state.value =
                            latest.copy(
                                pages = ordered,
                                index = newIndex,
                                saving = false,
                                saveFailed = true,
                            )
                    }
                    FreshBasisOutcome.Proceed -> {
                        writeToken = decision.token
                        baseAtStart = decision.base
                        val pending = pendingDrafts[pageId]
                        if (pending != null) {
                            val updated = pending.withBasis(decision.base, decision.token)
                            if (updated != pending) {
                                pendingDrafts[pageId] = updated
                                refreshedDraft = updated
                            }
                        }
                        _state.value =
                            latest.copy(
                                pages = ordered,
                                index = newIndex,
                                savedBody = decision.base,
                                editToken = decision.token,
                            )
                    }
                }
            }
            clearedDraft?.let { draft ->
                withContext(Dispatchers.IO) { drafts.clear(pageId, draft.seq) }
            }
            refreshedDraft?.let { draft ->
                withContext(Dispatchers.IO) { drafts.save(draft) }
            }
            if (aborted) {
                clearSaving()
                return false
            }
            if (acknowledged) return true
            if (conflicted || unwritable) return false
            if (!current()) {
                clearSaving()
                return false
            }
        }
        val writeNamespace =
            if (attributes.isEmpty() || attributeNamespace == WIKI) WIKI else attributeNamespace
        return try {
            if (body != null) localWrites.recordBody(pageId, body)
            val pending = pendingImages.references(body, pendingDrafts[pageId]?.images.orEmpty())
            val expected = if (pending.isEmpty()) null else requireNotNull(cachedIdentity)
            if (expected != null) check(pending.all { it.scope == imageScope(expected) })
            val descriptors = if (pending.isEmpty()) emptyList() else pending.mapNotNull { ref ->
                val image = withContext(Dispatchers.IO) {
                    try { pendingImages.read(ref) } catch (_: java.io.FileNotFoundException) { null }
                }
                if (image == null) {
                    // Another page may already have committed this shared image.
                    // Require the node to confirm it exists under the original grant.
                    live.get(ref.id, expected!!)
                    null
                } else live.prepareOriginal(ref.id, image.name, image.media, image.bytes, expected!!)
            }
            val fields = mutableListOf<JSONObject>()
            if (body != null) fields += Requests.body(body)
            attributes.forEach { (key, value) ->
                fields += Requests.attribute(writeNamespace, key, value)
            }
            if (fields.isEmpty()) {
                clearSaving()
                return false
            }
            val request = Requests.edit(pageId, writeToken, fields, writeRequestId)
            // Keep the exact request (and uploaded originals) so a lost receipt
            // can be replayed with the same id before a newer write uses a newer
            // basis.
            unresolvedBodyWrites[pageId] =
                UnresolvedBodyWrite(writeRequestId, writeToken, body, request, descriptors)
            val result =
                if (descriptors.isEmpty()) {
                    live.save(request)
                } else {
                    live.saveOriginals(request, descriptors, expected!!)
                }
            if (pending.isNotEmpty()) {
                val committed = pendingImages.release(pending)
                withContext(Dispatchers.IO) { committed.forEach(pendingImages::delete) }
            }
            if (unresolvedBodyWrites[pageId]?.requestId == writeRequestId) {
                unresolvedBodyWrites.remove(pageId)
            }
            // The receipt identifies the version even when the view is omitted.
            if (text != null) localWrites.recordVersion(pageId, result.updateId)
            val view = result.view
            if (view == null) {
                // The node accepted the save but omitted the view because the
                // response would exceed its size limit. That is not a deletion:
                // the receipt still returns the next basis and the timestamps.
                if (result.viewError != null) Log.i("Folio", "save view omitted: ${result.viewError}")
                if (forOpen()) {
                    val state = _state.value
                    val savedBody = text?.let(FolioDocuments::normalizeBody)
                    _state.value =
                        state.copy(
                            saving = false,
                            saveFailed = false,
                            deletedRemotely = false,
                            savedBody = savedBody ?: state.savedBody,
                            draft =
                                if (savedBody != null) {
                                    draftAfterSave(text, state.draft, savedBody)
                                } else {
                                    state.draft
                                },
                            editToken = result.editToken.ifEmpty { writeToken },
                            status =
                                if (state.status == Status.Failed) {
                                    Status.Ready
                                } else {
                                    state.status
                                },
                        )
                }
                if (text != null) {
                    val pending = pendingDrafts[pageId]
                    if (pending != null && pending.body == text) {
                        pendingDrafts.remove(pageId)
                        withContext(Dispatchers.IO) { drafts.clear(pageId, pending.seq) }
                    } else if (pending != null) {
                        val savedBody = FolioDocuments.normalizeBody(text)
                        val updated = pending.withBasis(savedBody, result.editToken)
                        pendingDrafts[pageId] = updated
                        withContext(Dispatchers.IO) { drafts.save(updated) }
                    }
                }
                return applied()
            }
            val saved =
                pageFrom(view)?.let {
                    val stamped = result.updatedAt ?: 0L
                    if (it.updatedAt <= 0 && stamped > 0) it.copy(updatedAt = stamped) else it
                }
            if (saved == null) {
                if (forOpen()) {
                    _state.value = _state.value.copy(saving = false, saveFailed = true)
                }
                return false
            }
            // The node accepted the write, but a remote event or a newer save may
            // have arrived while it was in flight; never apply over that state.
            var appliedHere = true
            pageSetMutex.withLock {
            if (!current()) {
                appliedHere = false
                return@withLock
            }
            if (forOpen()) {
                val state = _state.value
                val merged = state.pages.filterNot { it.id == saved.id } + saved
                val ordered =
                    merged.sortedWith(
                        compareByDescending<Page> { it.updatedAt }.thenBy { it.id },
                    )
                val newIndex = withContext(Dispatchers.Default) { LinkIndex(ordered) }
                _state.value =
                    state.copy(
                        pages = ordered,
                        index = newIndex,
                        saving = false,
                        saveFailed = false,
                        savedBody = saved.body,
                        // Keep the draft on the normalized body so the leave paths
                        // do not see a difference and write the same text again.
                        draft = draftAfterSave(text, state.draft, saved.body),
                        editToken = result.editToken.ifEmpty { saved.token.ifEmpty { writeToken } },
                        // A successful write proves the node is reachable even
                        // when the live subscription had reported a failure.
                        status = if (state.status == Status.Failed) Status.Ready else state.status,
                    )
            } else if (allowClosed) {
                val state = _state.value
                val ordered =
                    (state.pages.filterNot { it.id == saved.id } + saved)
                        .sortedWith(
                            compareByDescending<Page> { it.updatedAt }.thenBy { it.id },
                        )
                val newIndex = withContext(Dispatchers.Default) { LinkIndex(ordered) }
                _state.value = state.copy(pages = ordered, index = newIndex)
            }
            }
            if (!appliedHere) return false
            val resultApplied = applied()
            if (resultApplied && text != null) {
                val pending = pendingDrafts[pageId]
                if (pending != null) {
                    if (pending.body == text) {
                        pendingDrafts.remove(pageId)
                        withContext(Dispatchers.IO) { drafts.clear(pageId, pending.seq) }
                    } else if (forOpen()) {
                        val updated =
                            pending.withBasis(
                                saved.body,
                                result.editToken.ifEmpty { saved.token },
                            )
                        pendingDrafts[pageId] = updated
                        withContext(Dispatchers.IO) { drafts.save(updated) }
                    }
                }
            }
            resultApplied
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: HarmionException) {
            Log.w("Folio", "page save failed: ${failure.code}")
            if (failure.code !in TOKEN_RETRY_CODES && failure.code in REJECTED_WRITE_CODES) {
                if (unresolvedBodyWrites[pageId]?.requestId == writeRequestId) {
                    unresolvedBodyWrites.remove(pageId)
                }
            }
            if (retryToken && (failure.code == "http_410" || failure.code == "token_expired")) {
                if (unresolvedBodyWrites[pageId]?.requestId == writeRequestId) {
                    unresolvedBodyWrites.remove(pageId)
                }
                if (!forceOverwrite && !current()) return false
                val fresh = runCatching { live.get(pageId) }.getOrNull()?.let(::pageFrom)
                if (fresh != null) {
                    // The get can race a remote event; re-check before using it or resending.
                    if (!forceOverwrite && !current()) return false
                    val state = _state.value
                    if (state.open == pageId || allowClosed) {
                        val ordered =
                            (state.pages.filterNot { it.id == fresh.id } + fresh)
                                .sortedWith(
                                    compareByDescending<Page> { it.updatedAt }.thenBy { it.id },
                                )
                        val newIndex = withContext(Dispatchers.Default) { LinkIndex(ordered) }
                        _state.value =
                            state.copy(
                                pages = ordered,
                                index = newIndex,
                                editToken =
                                    if (state.open == pageId) {
                                        fresh.token.ifEmpty { state.editToken ?: writeToken }
                                    } else {
                                        state.editToken
                                    },
                            )
                    }
                    // Only a body write is compared against the node's body; a
                    // title or property edit is independent of it.
                    if (text != null && !forceOverwrite && baseAtStart != fresh.body) {
                        if (_state.value.open == pageId) {
                            editEpoch++
                            _state.value =
                                _state.value.copy(
                                    externalChange = true,
                                    saving = false,
                                    saveFailed = false,
                                )
                        }
                        return false
                    }
                    if (text == null && !forceOverwrite) {
                        // A stale title/property token can also mean another
                        // writer changed this page. Refresh only when the whole
                        // displayed view still matches the node.
                        val displayed = _state.value.index.page(pageId)
                        if (displayed == null ||
                            fresh.copy(token = "") != displayed.copy(token = "")
                        ) {
                            if (_state.value.open == pageId) {
                                editEpoch++
                                _state.value =
                                    _state.value.copy(
                                        externalChange = true,
                                        saving = false,
                                        saveFailed = false,
                                    )
                            } else {
                                _state.value = _state.value.copy(saveFailed = true)
                            }
                            return false
                        }
                    }
                    if (fresh.token.isNotEmpty()) {
                        return saveAttempt(
                            pageId = pageId,
                            token = fresh.token,
                            text = text,
                            retryToken = false,
                            forceOverwrite = forceOverwrite,
                            startedEpoch = startedEpoch,
                            allowClosed = allowClosed,
                            attributes = attributes,
                            attributeNamespace = attributeNamespace,
                            requestId = writeRequestId,
                        )
                    }
                }
            }
            if (forOpen()) {
                _state.value = _state.value.copy(saving = false, saveFailed = true)
            }
            false
        } catch (failure: Exception) {
            Log.w("Folio", "page save failed", failure)
            if (forOpen()) {
                _state.value = _state.value.copy(saving = false, saveFailed = true)
            }
            false
        }
    }

    fun back() {
        val initial = _state.value
        if (isAtHomeRoot(initial)) return
        if (initial.editing) {
            done()
            return
        }
        debounceJob?.cancel()
        editEpoch++
        val state = _state.value
        val previous = state.history.lastOrNull()
        val page = previous?.let(state.index::page)
        val pending = page?.let(::pendingDraftFor)
        val pendingForPage =
            if (page != null && pending != null && pending.body != page.body) {
                pending
            } else {
                null
            }
        if (page == null) {
            _state.value = returnToTabOrigin(state)
        } else {
            val history = state.history.dropLast(1)
            val forward =
                if (state.open != null && state.open != page.id) {
                    listOf(state.open) + state.forward
                } else {
                    state.forward
                }
            _state.value = state.copy(
                tabs = state.tabs.map {
                    if (it.key == state.activeTab) {
                        it.copy(page = page.id, history = history, forward = forward)
                    } else {
                        it
                    }
                },
                open = page.id,
                history = history,
                forward = forward,
                editing = true,
                draft = pendingForPage?.body ?: page.body,
                savedBody = page.body,
                editToken = page.token,
                editSession = state.editSession + 1,
                saving = false,
                finishing = false,
                saveFailed = false,
                externalChange = pendingForPage != null && pendingForPage.base != page.body,
                deletedRemotely = false,
            )
            recordRecent(page.id)
        }
    }

    /** Bottom-navigation Back: page history first, then the page's origin. */
    fun navBack() {
        val state = _state.value
        if (state.finishing) return
        if (isAtHomeRoot(state)) return
        if (state.history.isNotEmpty()) {
            historyBack()
            return
        }
        if (state.open == null) return
        if (state.editing) done() else back()
    }

    /** Moves to the previous page in this tab without closing the editor. */
    fun historyBack() = leaveForTab { stepHistory(back = true) }

    /** Moves to the page Back left behind, without closing the editor. */
    fun historyForward() = leaveForTab { stepHistory(back = false) }

    private fun stepHistory(back: Boolean) {
        val state = _state.value
        if (!state.editing) return
        val step = stepHistory(state.open, state.history, state.forward, back) ?: return
        val page = state.index.page(step.target) ?: return
        val history = step.history
        val forward = step.forward
        val pending = pendingDraftFor(page)
        val pendingForPage =
            if (pending != null && pending.body != page.body) {
                pending
            } else {
                null
            }
        _state.value =
            state.copy(
                tabs = state.tabs.map {
                    if (it.key == state.activeTab) {
                        it.copy(page = page.id, history = history, forward = forward)
                    } else {
                        it
                    }
                },
                open = page.id,
                history = history,
                forward = forward,
                editing = true,
                draft = pendingForPage?.body ?: page.body,
                savedBody = page.body,
                editToken = page.token,
                editSession = state.editSession + 1,
                saving = false,
                finishing = false,
                saveFailed = false,
                externalChange = pendingForPage != null && pendingForPage.base != page.body,
                deletedRemotely = false,
            )
        recordRecent(page.id)
    }

    override fun onCleared() {
        job?.cancel()
        val current = session
        session = null
        val pending = _state.value
        val durableDraft = pending.open?.let(pendingDrafts::get)
        // The debounce can be cancelled with this ViewModel, even offline.
        // A draft with staged images is replayed through the atomic save path.
        if (durableDraft == null && current == null) return
        Thread {
            try {
                durableDraft?.let(drafts::save)
                if (current != null && durableDraft != null && durableDraft.images.isEmpty() &&
                    pending.live && pending.editing && !pending.externalChange &&
                    !pending.saving && !pending.finishing &&
                    unresolvedBodyWrites[pending.open] == null &&
                    pending.current?.let { !bodyEqualsPage(durableDraft.body, it.body) } == true
                ) {
                    kotlinx.coroutines.runBlocking {
                        withTimeoutOrNull(5_000L) {
                            writeMutex.withLock {
                                if (!_state.value.live || _state.value.externalChange) {
                                    return@withLock
                                }
                                val page = _state.value.current ?: return@withLock
                                val fresh =
                                    runCatching {
                                        withContext(Dispatchers.IO) {
                                            current.get(durableDraft.pageId)
                                        }
                                    }.getOrNull()?.let(::pageFrom) ?: return@withLock
                                val decision =
                                    reconcileFreshBasis(
                                        localBase = pending.savedBody ?: page.body,
                                        localToken = pending.editToken ?: durableDraft.token,
                                        localBody = durableDraft.body,
                                        freshBody = fresh.body,
                                        freshToken = fresh.token,
                                        ownBody = isOwnBody(fresh),
                                    )
                                if (decision.outcome != FreshBasisOutcome.Proceed) {
                                    return@withLock
                                }
                                current.editContent(
                                    durableDraft.pageId,
                                    decision.token,
                                    body = FolioDocuments.normalizeBody(durableDraft.body),
                                    requestId = durableDraft.requestId,
                                )
                            }
                        }
                    }
                }
            } catch (failure: Exception) {
                Log.w("Folio", "final draft flush failed", failure)
            } finally {
                runCatching { current?.close() }
            }
        }.start()
    }
}

/**
 * State after the node accepted [id]'s deletion: the page, its recents entry and
 * its open editor/history entry go away; unrelated pages and their draft stay.
 * [index] is the graph over [State.pages] minus [id] when the caller already
 * built it off the main thread.
 */
internal fun afterDeletion(
    state: FolioViewModel.State,
    id: String,
    index: LinkIndex = LinkIndex(state.pages.filterNot { it.id == id }),
): FolioViewModel.State {
    val pages = state.pages.filterNot { it.id == id }
    val keepOpen = state.open != null && state.open != id
    return state.copy(
        tabs = state.tabs.filterNot { it.page == id }.map {
            it.copy(
                history = it.history.filterNot { entry -> entry == id },
                forward = it.forward.filterNot { entry -> entry == id },
            )
        },
        activeTab =
            if (state.open == id) {
                state.tabs.firstOrNull { it.home }?.key
            } else {
                state.activeTab
            },
        pages = pages,
        index = index,
        open = if (keepOpen) state.open else null,
        history = state.history.filterNot { it == id },
        forward = state.forward.filterNot { it == id },
        searchReturn = if (keepOpen) state.searchReturn else null,
        editing = keepOpen && state.editing,
        draft = if (keepOpen) state.draft else null,
        savedBody = if (keepOpen) state.savedBody else null,
        editToken = if (keepOpen) state.editToken else null,
        recentIds = state.recentIds.filterNot { it == id },
        frecency = state.frecency - id,
        saving = false,
        finishing = false,
        deleting = false,
        saveFailed = false,
        externalChange = if (keepOpen) state.externalChange else false,
        deletedRemotely = false,
        deleteFailed = false,
    )
}


/** Retry a merge when the editor or tab changes while its index is being built. */
internal suspend fun MutableStateFlow<FolioViewModel.State>.mergePageSnapshot(
    pages: List<Page>,
    snapshotIndex: LinkIndex,
    live: Boolean,
    writeLog: WriteLog = WriteLog(),
    buildIndex: suspend (List<Page>) -> LinkIndex,
): FolioViewModel.State =
    getAndUpdate { state ->
        if (!live && state.live) return@getAndUpdate state
        val openId = state.open
        val openIncoming = openId?.let(snapshotIndex::page)
        val localOpen = openId?.let(state.index::page)
        val incomingBody = openIncoming?.body
        // The first live snapshot after a disk cache is authoritative for the
        // basis even when the persisted WriteLog still remembers a newer
        // unacknowledged body. Otherwise the cached token would stay paired
        // with live=true and the next save would skip verification.
        val resuming = live && !state.live
        // Fallback for nodes without body_update_id: a snapshot older than the
        // page the editor already holds is a delayed echo, not a remote edit.
        val notOlder =
            resuming || openIncoming == null || localOpen == null ||
                openIncoming.updatedAt <= 0 || localOpen.updatedAt <= 0 ||
                openIncoming.updatedAt >= localOpen.updatedAt
        val draftBody = state.draft?.let(FolioDocuments::normalizeBody)
        val incomingVersion = openIncoming?.bodyUpdateId
        val ownVersion =
            openId != null && incomingVersion != null &&
                writeLog.containsVersion(openId, incomingVersion)
        val latestOwnVersion =
            ownVersion &&
                (resuming || writeLog.isLatestVersion(openId.orEmpty(), incomingVersion.orEmpty()))
        val ownBody =
            openId != null && incomingBody != null &&
                writeLog.containsBody(openId, incomingBody)
        val latestOwnBody =
            ownBody &&
                (resuming || writeLog.isLatestBody(openId.orEmpty(), incomingBody.orEmpty()))
        val decision =
            decideBodySnapshot(
                editing = state.editing,
                open = openId != null,
                savedBody = state.savedBody,
                draftBody = draftBody,
                incomingBody = incomingBody,
                localVersion = localOpen?.bodyUpdateId,
                incomingVersion = incomingVersion,
                ownVersion = ownVersion,
                latestOwnVersion = latestOwnVersion,
                ownBody = ownBody,
                latestOwnBody = latestOwnBody,
                notOlder = notOlder,
            )
        if (decision.recordVersion && openId != null && incomingVersion != null) {
            writeLog.recordVersion(openId, incomingVersion)
        }
        val changed = decision.changed
        val mergedPages =
            if (!changed && localOpen != null) {
                // Keep a locally edited body, but take the incoming edit token and
                // conflict flags: a body restored from the offline cache carries a
                // token the node may already have retired. Never take the token of
                // an older echo; it would make the next save a sibling candidate.
                pages.map { incoming ->
                    if (incoming.id == openId) {
                        val adopt = decision.adoptBasis
                        localOpen.copy(
                            body =
                                if (decision.acknowledged || decision.ownAdvance) incoming.body
                                else localOpen.body,
                            updatedAt =
                                if (adopt) maxOf(localOpen.updatedAt, incoming.updatedAt)
                                else localOpen.updatedAt,
                            token = if (adopt) incoming.token.ifEmpty { localOpen.token } else localOpen.token,
                            conflicts = incoming.conflicts,
                            deletedConflict = incoming.deletedConflict,
                            attributes = if (adopt) incoming.attributes else localOpen.attributes,
                            bodyUpdateId =
                                if (adopt) incoming.bodyUpdateId ?: localOpen.bodyUpdateId
                                else localOpen.bodyUpdateId,
                        )
                    } else {
                        incoming
                    }
                }
            } else {
                pages
            }
        val mergedIndex =
            when {
                mergedPages == pages -> snapshotIndex
                mergedPages == state.pages -> state.index
                else -> buildIndex(mergedPages)
            }
        val openPage = state.open?.let(mergedIndex::page)
        val openDeleted = state.open != null && state.editing && openPage == null
        val stillOpen = !openDeleted && state.open != null && (openPage != null || state.editing)

        val refreshedToken =
            if (!changed && !openDeleted && state.open != null) {
                openPage?.token?.ifEmpty { state.editToken }
            } else {
                state.editToken
            }
        state.copy(
            status = if (live) FolioViewModel.Status.Ready else state.status,
            pages = mergedPages,
            index = mergedIndex,
            tabs = state.tabs.filter { it.page == null || mergedIndex.page(it.page) != null }
                .map { tab ->
                    tab.copy(
                        history = tab.history.filter { mergedIndex.page(it) != null },
                        forward = tab.forward.filter { mergedIndex.page(it) != null },
                    )
                },
            activeTab =
                if (openDeleted) {
                    state.tabs.firstOrNull { it.home }?.key
                } else {
                    state.activeTab
                },
            open = if (stillOpen) state.open else null,
            history =
                if (stillOpen) {
                    state.history.filter { mergedIndex.page(it) != null }
                } else {
                    emptyList()
                },
            forward =
                if (stillOpen) {
                    state.forward.filter { mergedIndex.page(it) != null }
                } else {
                    emptyList()
                },
            searchReturn = if (openDeleted) null else state.searchReturn,
            editing = if (openDeleted) false else state.editing,
            draft = if (openDeleted) null else state.draft,
            savedBody =
                when {
                    openDeleted -> null
                    decision.acknowledged || decision.ownAdvance -> incomingBody
                    else -> state.savedBody
                },
            editToken = if (openDeleted) null else refreshedToken,
            // The node proving it has the open draft ends a body conflict: there
            // is nothing left to choose between, and a stale banner would make
            // "reload" throw the saved text away.
            externalChange = if (decision.acknowledged) false else state.externalChange || changed,
            deletedRemotely = state.deletedRemotely || openDeleted,
            cached = if (live) false else state.cached || !state.live,
            live = state.live || live,
        )
    }
