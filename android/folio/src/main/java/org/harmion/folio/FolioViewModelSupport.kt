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

internal const val WIKI = "wiki"
internal const val CONNECT_TIMEOUT_MS = 8_000L
// A resumed subscription with no changes is confirmed by the node's 20-second idle reply.
internal const val SNAPSHOT_TIMEOUT_MS = 35_000L
internal const val STATUS_TIMEOUT_MS = 5_000L
internal const val DEBOUNCE_MS = 700L
internal const val SEARCH_DEBOUNCE_MS = 150L
/** Coalesces write-log records so one save burst serializes the log once. */
internal const val WRITE_LOG_DEBOUNCE_MS = 500L
/** Bounded retries for the persisted-state read before the app runs without it. */
internal const val LOAD_ATTEMPTS = 3
internal const val LOAD_RETRY_MS = 250L
internal const val SEARCH_PAGE = 32
internal const val SEARCH_LIMIT = 50

internal val SUBSCRIPTION_RETRY_CODES =
    setOf("transport", "io", "timeout", "node_unavailable", "http_503", "reauthorize")

/** Failures that invalidate the stored authorization and require a fresh approval flow. */
internal val REAPPROVAL_CODES =
    setOf("oauth_invalid_grant", "not_authorized", "http_401", "reauthorize")

internal fun requiresReapproval(code: String?): Boolean = code in REAPPROVAL_CODES

/**
 * Checks the stored grant. A rejected or expired credential reports false so the
 * session can enter the approval flow; transient failures still propagate.
 */
internal suspend fun authorizedForRead(
    isAuthorized: suspend () -> Boolean,
    hasReadAllGrant: suspend () -> Boolean,
): Boolean =
    try {
        isAuthorized() && hasReadAllGrant()
    } catch (failure: HarmionException) {
        if (requiresReapproval(failure.code)) false else throw failure
    }

/**
 * A visible approval screen moves the activity to the background. The approval
 * owns the session then; normal backgrounding still cancels the loop and drops
 * the node lease.
 */
internal fun backgroundStopsSession(approvalInFlight: Boolean): Boolean = !approvalInFlight

/** Returning while an approval owns the session must not start a second one. */
internal fun foregroundResumesSession(approvalInFlight: Boolean): Boolean = !approvalInFlight

/**
 * The stored snapshot is shown once. A repeated non-live copy from the SDK flow
 * must not republish what the preload already displayed. A non-live copy is
 * still applied to an already-live page set so a change committed to the disk
 * cache while the UI was live is reconciled instead of dropped.
 */
internal fun shouldPublishCachedSnapshot(
    live: Boolean,
    stateLive: Boolean,
    preloaded: Boolean,
): Boolean = live || stateLive || !preloaded

/** The node answers a stale or missing edit token with one of these. */
internal val TOKEN_RETRY_CODES =
    setOf("http_400", "invalid_request", "http_410", "token_expired")

/** A body write the node refused; it is not merely an unknown outcome. */
internal val REJECTED_WRITE_CODES =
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
internal data class UnresolvedBodyWrite(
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
internal fun nowMicros(): Long = System.currentTimeMillis() * 1000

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
    live: Boolean,
    writeLog: WriteLog = WriteLog(),
    buildIndex: suspend (List<Page>) -> LinkIndex,
): FolioViewModel.State =
    mergePageSnapshot(pages, live, writeLog) { next, _ -> buildIndex(next) }

/** Retry a merge when the editor or tab changes while its index is being built. */
internal suspend fun MutableStateFlow<FolioViewModel.State>.mergePageSnapshot(
    pages: List<Page>,
    live: Boolean,
    writeLog: WriteLog = WriteLog(),
    buildIndex: suspend (List<Page>, LinkIndex) -> LinkIndex,
): FolioViewModel.State {
    suspend fun merge(state: FolioViewModel.State): FolioViewModel.State {
        // A non-live disk snapshot may still carry a committed change the UI
        // missed. Merge its contents while keeping an already-live connection
        // state and presentation untouched.
        val openId = state.open
        val openIncoming = openId?.let { id -> pages.firstOrNull { it.id == id } }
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
            if (mergedPages == state.pages) {
                state.index
            } else {
                buildIndex(mergedPages, state.index)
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
        return state.copy(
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
    while (true) {
        val previous = value
        val next = merge(previous)
        if (compareAndSet(previous, next)) {
            // The state now owns [next]; the superseded graph is released once
            // any reader still using it has returned.
            if (previous.index !== next.index) previous.index.close()
            return next
        }
        // Another state won the race; drop the index this attempt built.
        if (next.index !== previous.index) next.index.close()
    }
}

/**
 * Publishes a state that may carry a new link index and releases the index it
 * superseded. In-flight readers keep the native graph alive until they return.
 */
internal fun MutableStateFlow<FolioViewModel.State>.publishState(
    next: FolioViewModel.State,
): FolioViewModel.State {
    val previous = value
    value = next
    if (previous.index !== next.index) previous.index.close()
    return next
}

/** State with every cached page dropped; callers publish it through [publishState]. */
internal fun clearedPagesState(state: FolioViewModel.State): FolioViewModel.State =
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

/** Releases the link graph owned by the current state (ViewModel disposal). */
internal fun MutableStateFlow<FolioViewModel.State>.closeStateIndex() {
    value.index.close()
}
