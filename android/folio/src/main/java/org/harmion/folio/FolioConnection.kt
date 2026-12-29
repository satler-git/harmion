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
import org.harmion.folio.FolioViewModel.Status
import org.harmion.folio.FolioViewModel.Origin
import org.harmion.folio.FolioViewModel.Tab
import org.harmion.folio.FolioViewModel.SearchReturn
import org.harmion.folio.FolioViewModel.ReadingPosition
import org.harmion.folio.FolioViewModel.State
import org.harmion.folio.FolioViewModel.CollectionKey
import org.harmion.folio.FolioViewModel.CollectionRead

/** Reconnects. [forceAuthorize] opens a fresh approval instead of trusting a stored grant. */
internal fun FolioViewModel.start(forceAuthorize: Boolean = false) {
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

internal suspend fun FolioViewModel.preloadCache() {
    val saved =
        withContext(Dispatchers.IO) {
            runCatchingCancellable { Harmion.openSaved(getApplication(), wikiCondition()) }.getOrNull()
        } ?: return
    var retained = false
    try {
        if (saved.items.isEmpty()) return
        cachedIdentity = saved.identity
        val pages =
            withContext(Dispatchers.Default) { saved.items.values.mapNotNull(::pageFrom) }
        if (pages.isEmpty() || _state.value.live) return
        publish(pages, live = false)
        if (_state.value.live) return
        preloadedHandoff.hold(saved)
        retained = true
        preloadedCache = true
    } finally {
        if (!retained) saved.close()
    }
}

/**
 * Drops pages restored from disk when a new approval may identify a different
 * principal. The live snapshot that follows carries the new authorization's reads.
 */
internal fun FolioViewModel.clearCachedPages() {
    val state = _state.value
    cachedIdentity = null
    preloadedCache = false
    preloadedHandoff.discard()
    unresolvedBodyWrites.clear()
    pendingCreates.clear()
    if (!state.cached && !state.live && state.pages.isEmpty()) return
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

internal suspend fun FolioViewModel.runSession(forceAuthorize: Boolean) {
    val self = currentCoroutineContext()[Job]
    var watchdog: Job? = null
    fun startWatchdog() {
        watchdog?.cancel()
        // Cover the whole connection attempt, not only the subscription:
        // a blocked binder call for node start can outlive withTimeout and
        // otherwise leave the status spinner up indefinitely. The loop checks
        // that this session's job is still current, so an orphaned watchdog
        // cannot publish a false "timeout" for a newer session while the old
        // runSession unwinds.
        watchdog = viewModelScope.launch {
            var connecting = 0L
            while (isActive) {
                delay(500)
                if (self?.isActive == false) return@launch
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
    }
    try {
        _state.value = _state.value.copy(status = Status.Connecting)
        startWatchdog()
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
        var authorized = !forceAuthorize
        if (authorized) {
            try {
                authorized =
                    withTimeout(STATUS_TIMEOUT_MS) {
                        withContext(Dispatchers.IO) {
                            authorizedForRead(
                                isAuthorized = { opened.isAuthorized() },
                                hasReadAllGrant = { opened.hasReadAllGrant() },
                            )
                        }
                    }
            } catch (failure: HarmionException) {
                if (!requiresReapproval(failure.code)) throw failure
                authorized = false
            }
        }
        var needsApproval = !authorized
        while (true) {
            if (needsApproval) {
                if (self?.isActive != true) return
                // A live session may have already ended its first watchdog;
                // the reapproval connection needs the same Connecting bound.
                startWatchdog()
                authorizeSession(opened)
                needsApproval = false
            }
            try {
                observeCached(opened)
                return
            } catch (failure: HarmionException) {
                // Stored credentials can look authorized while the node rejects
                // the first real call (for example an old refresh family). Run
                // the approval flow, which resumes a pending approval if one
                // exists, instead of stopping at a failure screen.
                if (!requiresReapproval(failure.code)) throw failure
                needsApproval = true
            }
        }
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

/**
 * Runs the owner approval flow and drops pages from the previous principal when
 * the new approval identifies a different client.
 */
private suspend fun FolioViewModel.authorizeSession(opened: HarmionSession) {
    val previousIdentity = cachedIdentity
    // Re-approval may identify a different principal, so the preloaded handle
    // must not survive into the new authorization.
    preloadedHandoff.discard()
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
    val identity = withTimeout(STATUS_TIMEOUT_MS) { opened.authorizationIdentity() }
    if (previousIdentity != null && previousIdentity != identity) clearCachedPages()
    // Approval is done; waiting for the first live snapshot is an ordinary
    // connection phase and must be covered by the watchdog.
    _state.value = _state.value.copy(status = Status.Connecting)
}

/** Bounded status read for the identity check; a slow node must not hang the UI. */
internal suspend fun FolioViewModel.nodeStatus(session: HarmionSession): NodeStatus? =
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

internal fun FolioViewModel.retry() = start(forceAuthorize = _state.value.status == Status.Denied)

/** The activity left the foreground. Its socket may be frozen or closed. */
internal fun FolioViewModel.onBackground() {
    backgrounded = true
    // Stop the subscription/retry loop. Otherwise its ensureRunning calls
    // keep refreshing the node lease and defeat the background grace.
    // An approval screen transition leaves the activity briefly, but the
    // approval owns this job; cancelling it would abort authorize().
    if (!backgroundStopsSession(approvalInFlight)) return
    job?.cancel()
    session?.setForeground(false)
}

/**
 * Returning from another app reopens the subscription instead of trusting a
 * socket that the OS froze while the app was in the background. The live
 * snapshot that follows resumes sync and retries the open draft.
 */
internal fun FolioViewModel.onForeground() {
    if (!backgrounded) return
    backgrounded = false
    session?.setForeground(true)
    if (!foregroundResumesSession(approvalInFlight) || !reconnectOnReturn(_state.value.status)) return
    resyncWhenLive = true
    // The init loader calls start() once drafts and recents are in memory; a
    // foreground that lands before it must not open a session against an empty
    // draft set, which would miss the pending replay.
    if (persistedStateLoaded) start()
}

internal suspend fun FolioViewModel.observeCached(initial: HarmionSession) {
    val identity = withTimeout(STATUS_TIMEOUT_MS) { initial.authorizationIdentity() }
    var pendingPreload = preloadedHandoff.take(identity)
    var connected = initial
    var retries = 0
    var needsBinding = false
    try {
        flow {
            if (needsBinding) {
                connected = rebind(identity)
                needsBinding = false
            }
            // Hand the handle to the first flow collection only. The SDK owns it
            // from then on; a retry must open the cache normally instead of
            // receiving an already consumed wrapper.
            val handoff = pendingPreload
            pendingPreload = null
            try {
                emitAll(connected.observeCached(wikiCondition(), identity, handoff))
            } finally {
                handoff?.close()
            }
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
                    is CachedSubscriptionEvent.Changes -> {
                        retries = 0
                        preloadedCache = false
                        val changed =
                            withContext(Dispatchers.Default) {
                                changedPages(event.changedIds, event.items)
                            }
                        cachedIdentity = identity
                        publishDelta(changed, event.removedIds, live = event.live)
                    }
                    is CachedSubscriptionEvent.Snapshot -> {
                        if (event.live) {
                            retries = 0
                            preloadedCache = false
                        }
                        // A flow restart can replay the stored copy after a live
                        // snapshot, and the preload already published it once.
                        if (
                            shouldPublishCachedSnapshot(
                                live = event.live,
                                stateLive = _state.value.live,
                                preloaded = preloadedCache,
                            )
                        ) {
                            if (!event.live && !_state.value.live) preloadedCache = true
                            paged(event.items).let { pages ->
                                cachedIdentity = identity
                                publish(pages, live = event.live, confirmCreates = event.live)
                            }
                        }
                    }
                }
            }
    } finally {
        // The flow may be cancelled before its first collection starts.
        pendingPreload?.close()
    }
}

internal suspend fun FolioViewModel.rebind(identity: AuthorizationIdentity): HarmionSession {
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


internal suspend fun FolioViewModel.paged(items: Map<String, JSONObject>): List<Page> =
    withContext(Dispatchers.Default) { items.values.mapNotNull(::pageFrom) }

/** Convert only the IDs a differential event changed. */
internal fun changedPages(
    changedIds: List<String>,
    items: Map<String, JSONObject>,
    convert: (JSONObject) -> Page? = ::pageFrom,
): List<Page> =
    changedIds.mapNotNull { id ->
        items[id]?.let(convert)?.takeIf { it.id == id }
    }

internal data class PageDeltaResult(
    val pages: List<Page>,
    val changed: Boolean,
)

/** Merge only the changed and removed pages into the current live page set. */
internal fun applyPageDelta(
    state: FolioViewModel.State,
    changedPages: List<Page>,
    removedIds: List<String>,
    pendingIds: Set<String>,
): PageDeltaResult {
    val removed = removedIds.toSet()
    val effective =
        changedPages.filter { page ->
            page.id !in removed &&
                (page.id in pendingIds || state.index.page(page.id) != page)
        }
    val effectiveRemoved =
        removedIds.any { id -> id in pendingIds || state.index.page(id) != null }
    if (effective.isEmpty() && !effectiveRemoved) {
        return PageDeltaResult(state.pages, changed = false)
    }
    val changedById = effective.associateBy(Page::id)
    // Pending local creates are re-added by publishLocked unless the node
    // explicitly changed or removed that ID in this event.
    val base = state.pages.filterNot { it.id in pendingIds }
    val baseIds = HashSet<String>(base.size)
    val incoming = ArrayList<Page>(base.size + effective.size)
    for (page in base) {
        baseIds += page.id
        if (page.id in removed) continue
        incoming += changedById[page.id] ?: page
    }
    for (page in effective) {
        if (page.id in removed || page.id in baseIds) continue
        incoming += page
    }
    return PageDeltaResult(incoming, changed = true)
}

/**
 * Apply a differential subscription event. Only [changedPages] are converted
 * by the caller; existing unchanged [Page] instances stay in the page set.
 */
internal suspend fun FolioViewModel.publishDelta(
    changedPages: List<Page>,
    removedIds: List<String>,
    live: Boolean = true,
) {
    pageSetMutex.withLock {
        val state = _state.value
        val pendingIds = pendingCreates.keys.toSet()
        val delta = applyPageDelta(state, changedPages, removedIds, pendingIds)
        if (!delta.changed) {
            if (live && !state.live) publishLocked(state.pages, live, confirmCreates = false)
            return@publishDelta
        }
        for (id in removedIds) pendingCreates.remove(id)
        publishLocked(delta.pages, live, confirmCreates = true)
    }
}

/**
 * Replaces the page set. [live] is false only for a snapshot restored from the
 * SDK's disk cache, which must not mark the session ready or hide the
 * connection state.
 */
internal suspend fun FolioViewModel.publish(
    pages: List<Page>,
    live: Boolean = true,
    confirmCreates: Boolean = false,
) = pageSetMutex.withLock {
    publishLocked(pages, live, confirmCreates)
}

internal suspend fun FolioViewModel.publishLocked(
    pages: List<Page>,
    live: Boolean,
    confirmCreates: Boolean,
) {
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
    // The merge builds the graph once for the final page set. It reuses the
    // existing graph when that set is unchanged, so every other case copies the
    // bodies into native memory once.
    val previous =
        _state.mergePageSnapshot(
            sorted,
            live,
            writeLog = localWrites,
        ) { merged, previousIndex ->
            withContext(Dispatchers.Default) { previousIndex.reconcile(merged) }
        }
    if ((watchedRemote(previous) && !previous.externalChange) ||
        (previous.editing && previous.open != null && sorted.none { it.id == previous.open })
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
internal fun FolioViewModel.clearConfirmedUnresolved(pages: List<Page>) {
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
internal suspend fun FolioViewModel.clearAcknowledgedOpenDraft() {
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
internal fun FolioViewModel.retryPendingDrafts() {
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

internal fun Page.imagesOk(draft: Draft, state: FolioViewModel.State): Boolean =
    draft.images.all { state.index.page(it.id) != null }

/**
 * Sends the open page's pending body once a connection is back. A failed
 * background save is retried here instead of waiting for another keystroke;
 * a remote change still wins, because the banner blocks the save.
 */
internal fun FolioViewModel.retryOpenDraft() {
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

internal fun FolioViewModel.publishFailure(code: String?) {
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
        preloadedCache = false
        preloadedHandoff.discard()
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

internal suspend fun FolioViewModel.closeSession() {
    searchJob?.cancel()
    searchJob = null
    val current = session ?: return
    session = null
    preloadedHandoff.discard()
    withContext(NonCancellable + Dispatchers.IO) { current.close() }
}
