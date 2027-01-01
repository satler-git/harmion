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
import kotlinx.coroutines.flow.update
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
import org.harmion.sdk.PreloadedSubscription
import org.harmion.sdk.Requests
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.SaveResult
import org.harmion.sdk.FOLIO_DAILY_TEMPLATE
import java.time.LocalDate
import org.json.JSONObject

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

    internal var nextTab = 0L
    internal val positions = mutableMapOf<Pair<Long, String>, ReadingPosition>()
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
        /** The draft is over the 1 MiB save request limit and is not being sent. */
        val saveTooLarge: Boolean = false,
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
        /** The persisted drafts could not be read; their pages must not be saved. */
        val draftLoadFailed: Boolean = false,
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
        val resolvedSettings: ResolvedSettings = ResolvedSettings(),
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

    internal val recents = RecentStore(app)
    internal val settingsStore = SettingsStore(app)
    /**
     * Starts empty; [loadPersistedState] fills the persisted values on IO before
     * the first session starts. Reading them in the constructor blocked the main
     * thread on drafts, staged images, recents and settings.
     */
    internal val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    internal var job: Job? = null
    internal var searchJob: Job? = null
    internal var session: HarmionSession? = null
    /// Cancels only the debounce; a write that already reached the node keeps its
    /// result.
    internal var debounceJob: Job? = null
    /// Serializes writes so a queued save starts from the basis the previous one
    /// returned, not from the token captured at the keystroke.
    internal val writeMutex = Mutex()
    internal val startMutex = Mutex()
    internal val drafts = DraftStore(app)
    internal var saveTicket = 0L
    internal var editEpoch = 0L
    internal var startupOpen = false
    /** Identity of the preloaded cache; the bound node must match it. */
    internal var cachedIdentity: AuthorizationIdentity? = null
    /** The stored snapshot is already visible from the preload or an earlier flow. */
    internal var preloadedCache = false
    /** The unused preloaded cache handle for the first matching live observation. */
    internal val preloadedHandoff = PreloadedHandoff<PreloadedSubscription> { it.identity }

    internal val pendingImages = PendingImages(java.io.File(app.noBackupFilesDir, "pending-images"))
    /**
     * Unpublished drafts, one per page. A draft for a page the user is not
     * editing must survive edits on another page; the single-slot store used to
     * drop it. Filled by [loadPersistedState] on IO before the first session
     * starts; a draft loaded after an autosave could otherwise be overwritten by
     * the body on screen.
     */
    internal val pendingDrafts = mutableMapOf<String, Draft>()
    internal var draftSeq: Long = 0L
    internal var retryJob: Job? = null
    /**
     * Bodies and body versions this device wrote, so neither a subscription
     * echo nor this device's own earlier save after a restart is a remote edit.
     */
    internal val writeLogStore = WriteLogStore(app)
    internal val localWrites = WriteLog(onChanged = { scheduleWriteLogSave() })
    /** The pending debounced write-log save; [onCleared] flushes it once. */
    internal var writeLogJob: Job? = null
    /** Whether the persisted write log is in memory; never overwrite it before then. */
    internal var writeLogLoaded = false
    /** Serializes page-set changes with subscription snapshots. */
    internal val pageSetMutex = Mutex()
    /** Pages created here that the next subscription snapshot must confirm. */
    internal val pendingCreates = mutableMapOf<String, PendingCreate>()
    /** Pages deleted here; a snapshot captured before the delete must not revive them. */
    internal val recentlyDeleted = mutableMapOf<String, Long>()
    /** Local settings edits the cluster has not confirmed yet, keyed by `namespace.key`. */
    internal val pendingSettings = mutableMapOf<String, PendingSetting>()
    /** Serializes settings reads and writes so a stale read cannot undo a local write. */
    internal val settingsMutex = Mutex()
    internal var settingsSyncJob: Job? = null
    internal var settingsRefreshJob: Job? = null
    /** A body write whose receipt was lost; the next save must resolve it first. */
    internal val unresolvedBodyWrites = mutableMapOf<String, UnresolvedBodyWrite>()
    internal var backgrounded = false
    internal var resyncWhenLive = false
    /** A visible approval owns the connection; returning to the app must not start another. */
    internal var approvalInFlight = false
    /** Whether [loadPersistedState] finished; a session must not start before it. */
    internal var persistedStateLoaded = false

    init {
        viewModelScope.launch {
            var loaded = false
            for (attempt in 0 until LOAD_ATTEMPTS) {
                try {
                    loadPersistedState()
                    loaded = true
                    break
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    Log.w("Folio", "cannot load persisted state (attempt ${attempt + 1})", failure)
                    if (attempt < LOAD_ATTEMPTS - 1) delay(LOAD_RETRY_MS)
                }
            }
            persistedStateLoaded = true
            if (loaded) {
                // Restore the last complete subscription snapshot before connecting, so a
                // cold start with the node unreachable still opens the pages on this device.
                pruneImages(null)
            } else {
                // The store refuses to replace a draft it never read, so an edit to
                // such a page stays in memory instead of overwriting the file. Keep
                // connecting: offline viewing must still work.
                _state.update { it.copy(draftLoadFailed = true) }
            }
            preloadCache()
            start()
        }
    }

    /** The persisted state read on IO, applied on Main once the load finishes. */
    private class LoadedState(
        val drafts: Map<String, Draft>,
        val recentIds: List<String>,
        val frecency: Map<String, Visit>,
        val dailyTemplate: String?,
        val listContinuation: Boolean,
        val textSize: BodyTextSize,
        val linkTrace: Boolean,
    )

    /**
     * Reads what the constructor used to load on the main thread: drafts, staged
     * images, recents/frecency, settings and the write log. It runs on IO and
     * must finish before [start] so no session replays or overwrites a draft
     * that is not in memory yet.
     */
    private suspend fun loadPersistedState() {
        val loaded =
            withContext(Dispatchers.IO) {
                pendingImages.restore()
                val loadedDrafts =
                    drafts.loadAll().mapValues { (_, draft) ->
                        // Discover originals from versions that kept only a page body in the draft.
                        draft.copy(images = pendingImages.references(draft.body, draft.images))
                    }
                writeLogStore.loadInto(localWrites)
                LoadedState(
                    drafts = loadedDrafts,
                    recentIds = recents.load(),
                    frecency = recents.loadVisits(),
                    dailyTemplate = settingsStore.dailyTemplate(),
                    listContinuation = settingsStore.listContinuation(),
                    textSize = settingsStore.textSize(),
                    linkTrace = settingsStore.linkTrace(),
                )
            }
        // Apply on Main with an atomic update: a plain read-modify-write from IO
        // could drop a setting the user changed while the load was running.
        writeLogLoaded = true
        pendingDrafts.putAll(loaded.drafts)
        draftSeq = pendingDrafts.values.maxOfOrNull { it.seq } ?: 0L
        _state.update { current ->
            current.copy(
                recentIds = loaded.recentIds,
                frecency = loaded.frecency,
                // Fill a setting only while it still holds its default; a change
                // made during the load must win over the persisted value.
                resolvedSettings =
                    if (FOLIO_DAILY_TEMPLATE in pendingSettings) {
                        current.resolvedSettings
                    } else {
                        current.resolvedSettings.copy(folioDailyTemplate = loaded.dailyTemplate)
                    },
                listContinuation = if (current.listContinuation) loaded.listContinuation else current.listContinuation,
                textSize = if (current.textSize == BodyTextSize.Medium) loaded.textSize else current.textSize,
                linkTrace = if (!current.linkTrace) loaded.linkTrace else current.linkTrace,
            )
        }
    }

    /**
     * Persists the write log off the main thread. The log is a heuristic for
     * recognizing this device's own echoes, so a short debounce coalesces one
     * save burst; [onCleared] flushes the last snapshot.
     */
    private fun scheduleWriteLogSave() {
        writeLogJob?.cancel()
        writeLogJob =
            viewModelScope.launch {
                delay(WRITE_LOG_DEBOUNCE_MS)
                withContext(Dispatchers.IO) { writeLogStore.save(localWrites) }
            }
    }
    internal data class CollectionKey(val session: HarmionSession, val identity: AuthorizationIdentity, val query: String)
    internal class CollectionRead {
        val pages = MutableStateFlow<Result<CollectionResult>?>(null)
        var readers = 0
        var job: Job? = null
        /** The session this reader was created for; a reconnect replaces it. */
        var live: HarmionSession? = null
        /** Relaunches the subscription after a background stop. */
        var restart: (() -> Unit)? = null
    }

    // Accessed on the main dispatcher by collection composables. Leave subscription slots for other apps.
    internal val collections = mutableMapOf<CollectionKey, CollectionRead>()
    internal val collectionSlots = Semaphore(3)
    internal val querySlots = Semaphore(1)

    internal val originalCache = java.io.File(app.cacheDir, "originals")

    override fun onCleared() {
        job?.cancel()
        preloadedHandoff.discard()
        // Close the native link graph instead of waiting for GC to finalize it.
        _state.closeStateIndex()
        stopCollectionReads(collections.values)
        collections.clear()
        // The debounced write-log save lives in viewModelScope, which dies with
        // this ViewModel; write the last snapshot once on the flush thread.
        writeLogJob?.cancel()
        val current = session
        session = null
        val pending = _state.value
        val durableDraft = pending.open?.let(pendingDrafts::get)
        // The debounce can be cancelled with this ViewModel, even offline.
        // A draft with staged images is replayed through the atomic save path.
        Thread {
            try {
                // Never write the log before it was read, or an early clear would
                // replace the persisted log with an empty one.
                if (writeLogLoaded) runCatching { writeLogStore.save(localWrites) }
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
                                    runCatchingCancellable {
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
