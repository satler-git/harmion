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

    internal val recents = RecentStore(app)
    internal val settingsStore = SettingsStore(app)
    internal val _state =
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

    /**
     * Unpublished drafts, one per page. A draft for a page the user is not
     * editing must survive edits on another page; the single-slot store used to
     * drop it.
     */
    internal val pendingImages = PendingImages(java.io.File(app.noBackupFilesDir, "pending-images")).apply { restore() }
    internal val pendingDrafts = drafts.loadAll().mapValues { (_, draft) ->
        // Discover originals from versions that kept only a page body in the draft.
        draft.copy(images = pendingImages.references(draft.body, draft.images))
    }.toMutableMap()
    internal var draftSeq: Long = pendingDrafts.values.maxOfOrNull { it.seq } ?: 0L
    internal var retryJob: Job? = null
    /**
     * Bodies and body versions this device wrote, so neither a subscription
     * echo nor this device's own earlier save after a restart is a remote edit.
     */
    internal val writeLogStore = WriteLogStore(app)
    internal val localWrites = WriteLog(onChanged = writeLogStore::save).also(writeLogStore::loadInto)
    /** Serializes page-set changes with subscription snapshots. */
    internal val pageSetMutex = Mutex()
    /** Pages created here that the next subscription snapshot must confirm. */
    internal val pendingCreates = mutableMapOf<String, PendingCreate>()
    /** Pages deleted here; a snapshot captured before the delete must not revive them. */
    internal val recentlyDeleted = mutableMapOf<String, Long>()
    /** A local daily-template choice that the cluster has not confirmed yet. */
    internal var dailyTemplateDirty = false
    internal var pendingDailyTemplate: String? = null
    internal var dailyTemplateSyncJob: Job? = null
    /** A body write whose receipt was lost; the next save must resolve it first. */
    internal val unresolvedBodyWrites = mutableMapOf<String, UnresolvedBodyWrite>()
    internal var backgrounded = false
    internal var resyncWhenLive = false
    /** A visible approval owns the connection; returning to the app must not start another. */
    internal var approvalInFlight = false

    init {
        viewModelScope.launch {
            // Restore the last complete subscription snapshot before connecting, so a
            // cold start with the node unreachable still opens the pages on this device.
            pruneImages(null)
            preloadCache()
            start()
        }
    }
    internal data class CollectionKey(val session: HarmionSession, val identity: AuthorizationIdentity, val query: String)
    internal class CollectionRead {
        val pages = MutableStateFlow<Result<List<Page>>?>(null)
        var readers = 0
        lateinit var job: Job
    }

    // Accessed on the main dispatcher by collection composables. Leave subscription slots for other apps.
    internal val collections = mutableMapOf<CollectionKey, CollectionRead>()
    internal val collectionSlots = Semaphore(3)
    internal val querySlots = Semaphore(1)

    internal val originalCache = java.io.File(app.cacheDir, "originals")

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
