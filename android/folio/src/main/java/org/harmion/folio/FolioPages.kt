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
import org.harmion.folio.core.rewriteTitleLinks as coreRewriteTitleLinks
import org.harmion.folio.core.CollectionTerm
import org.harmion.folio.core.collectionMembers
import org.harmion.sdk.Filter
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.Requests
import org.harmion.sdk.SaveResult
import org.json.JSONObject
import org.harmion.folio.FolioViewModel.Status
import org.harmion.folio.FolioViewModel.Origin
import org.harmion.folio.FolioViewModel.Tab
import org.harmion.folio.FolioViewModel.SearchReturn
import org.harmion.folio.FolioViewModel.ReadingPosition
import org.harmion.folio.FolioViewModel.State
import org.harmion.folio.FolioViewModel.CollectionKey
import org.harmion.folio.FolioViewModel.CollectionRead

/**
 * Renames a page by writing `wiki.title`. Daily pages are period identifiers
 * and are not renamed here. Only the title is sent so the body keeps its own
 * basis.
 */
internal fun FolioViewModel.rename(title: String) {
    val state = _state.value
    if (!state.editing || state.finishing || state.externalChange) return
    val page = state.current ?: return
    val trimmed = title.trim()
    if (trimmed.isEmpty() || trimmed == page.title) return
    if (dailyDate(page) != null) return
    val token = state.editToken ?: return
    val oldTitle = page.title
    _state.value = state.copy(finishing = true, titleSaving = true, saving = true, saveFailed = false)
    viewModelScope.launch {
        // Only the title: sending the body here would add a body candidate
        // that can conflict with a concurrent body edit.
        var failed =
            !save(
                page.id,
                token,
                null,
                retryToken = true,
                attributes = mapOf("title" to trimmed),
                attributeNamespace = WIKI,
            )
        if (!failed) {
            val updates = rewriteTitleReferences(_state.value.pages, page.id, oldTitle, trimmed)
            for (update in updates) {
                val latest = _state.value.pages.firstOrNull { it.id == update.page.id } ?: continue
                if (pendingDrafts.containsKey(latest.id)) {
                    Log.w("Folio", "rename link update skipped for pending draft ${latest.id}")
                    failed = true
                    continue
                }
                if (!save(
                        latest.id,
                        latest.token,
                        update.body,
                        retryToken = true,
                        allowClosed = true,
                    )
                ) {
                    Log.w("Folio", "rename link update failed for ${latest.id}")
                    failed = true
                }
            }
        }
        _state.value =
            _state.value.copy(
                finishing = false,
                titleSaving = false,
                saving = false,
                saveFailed = _state.value.saveFailed || failed,
            )
    }
}

internal data class RenameLinkUpdate(val page: Page, val body: String)

/**
 * Bodies of pages that reference [oldTitle] and can be rewritten for the
 * renamed page. The source page is left alone, and code/embed rules come from
 * `wiki-core::rewrite_title_links`.
 */
internal fun rewriteTitleReferences(
    pages: List<Page>,
    sourceId: String,
    oldTitle: String,
    newTitle: String,
): List<RenameLinkUpdate> =
    pages
        .asSequence()
        .filter { it.id != sourceId }
        .mapNotNull { page ->
            coreRewriteTitleLinks(page.body, oldTitle, newTitle)?.let { body ->
                RenameLinkUpdate(page, body)
            }
        }
        .toList()

/**
 * Creates a page from the editor after flushing the current draft. Opening a
 * suggestion from the link completion bar must not drop the last keystrokes.
 */
internal fun FolioViewModel.createSaving(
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

internal fun FolioViewModel.recordRecent(id: String) {
    val state = _state.value
    val ids = updatedRecents(state.recentIds, id)
    val now = nowMicros()
    val visits =
        prunedVisits(
            state.frecency.toMutableMap().apply {
                this[id] = Visit((this[id]?.count ?: 0) + 1, now)
            },
            now,
        )
    _state.value = state.copy(recentIds = ids, frecency = visits)
    recents.save(ids)
    recents.saveVisits(visits)
}

internal fun FolioViewModel.open(id: String) {
    openInternal(id, null)
}

/** Opens a search result and remembers that Back should return to the query. */
internal fun FolioViewModel.openFromSearch(id: String) {
    openSaving(id, Origin.Search)
}

/** Opens a row from the all-pages list and remembers that Back should return there. */
internal fun FolioViewModel.openFromAllPages(id: String) {
    openSaving(id, Origin.AllPages)
}

/** Whether [page]'s current body is a version this device saved itself. */
internal fun FolioViewModel.isOwnBody(page: Page): Boolean =
    localWrites.containsBody(page.id, page.body) ||
        (page.bodyUpdateId?.isNotEmpty() == true &&
            localWrites.containsVersion(page.id, page.bodyUpdateId))

/**
 * Keeps a draft that is newer than the node's body. If the node already has
 * an earlier save from this device (the cache or an interrupted process left
 * the draft's base behind), rebase the draft instead of calling it another
 * device's edit.
 */
internal fun FolioViewModel.pendingDraftFor(page: Page): Draft? {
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

internal fun FolioViewModel.openInternal(id: String, origin: Origin?, newTab: Boolean = false) {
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
internal fun FolioViewModel.openSaving(id: String) {
    openSaving(id, null)
}

/**
 * Opens [id] after flushing the open page's draft, keeping [origin] so Back
 * returns to the list or search the row came from. A failed flush or an
 * unresolved conflict leaves that screen up instead of dropping the draft.
 */
internal fun FolioViewModel.openSaving(id: String, origin: Origin?) {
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
internal fun FolioViewModel.reloadRemote() {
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
internal fun FolioViewModel.overwriteLocal() {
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
            runCatchingCancellable {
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
internal fun FolioViewModel.create(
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

internal fun FolioViewModel.createFromTemplate(templateId: String, title: String) {
    val template = _state.value.index.page(templateId) ?: return
    val parsed = coreParseTemplate(template.body)
    val settings = _state.value.resolvedSettings
    val now = nowMicros()
    val today = dailyToday(settings, now)
    createSaving(
        title = title,
        body =
            renderTemplate(
                parsed.body,
                title.trim(),
                today,
                templateNowString(today, today, settings, now),
            ),
        userAttributes = parsed.attributes.associate { it.key to it.value },
    )
}

internal fun FolioViewModel.done() {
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
internal fun FolioViewModel.home() {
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
internal fun FolioViewModel.finishToHomeTab() {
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

internal fun FolioViewModel.finishToHome() {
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
internal fun FolioViewModel.delete() {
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
                            runCatchingCancellable {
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

internal suspend fun FolioViewModel.deletePage(live: HarmionSession, id: String, token: String): Boolean {
    var current = token
    repeat(2) { attempt ->
        if (attempt == 0 && current.isEmpty()) {
            val fresh =
                runCatchingCancellable {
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
                    runCatchingCancellable {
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

internal suspend fun FolioViewModel.applyDeletion(id: String) = pageSetMutex.withLock {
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
    _state.publishState(next)
    recents.save(next.recentIds)
    recents.saveVisits(next.frecency)
}

/**
 * Saves a body directly to a page embedded in the open page. The host draft
 * and its edit token are untouched; the embedded page is replaced in the
 * shared index so every occurrence refreshes. Returns null when the node
 * rejects the write or no writable target is available.
 */
internal suspend fun FolioViewModel.saveEmbeddedBody(page: Page, body: String): Page? =
    saveEmbedded(page, body = body, namespace = WIKI)

/** Saves the embedded page's `wiki.title`; its body is left untouched. */
internal suspend fun FolioViewModel.saveEmbeddedTitle(page: Page, title: String): Page? =
    saveEmbedded(page, attributes = mapOf("title" to title), namespace = WIKI)
