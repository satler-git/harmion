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
import org.json.JSONObject
import org.harmion.folio.FolioViewModel.Status
import org.harmion.folio.FolioViewModel.Origin
import org.harmion.folio.FolioViewModel.Tab
import org.harmion.folio.FolioViewModel.SearchReturn
import org.harmion.folio.FolioViewModel.ReadingPosition
import org.harmion.folio.FolioViewModel.State
import org.harmion.folio.FolioViewModel.CollectionKey
import org.harmion.folio.FolioViewModel.CollectionRead

internal fun FolioViewModel.openSettings() {
    _state.value = _state.value.copy(settings = true)
}

internal fun FolioViewModel.closeSettings() {
    _state.value = _state.value.copy(settings = false)
}

internal fun FolioViewModel.openAbout() {
    _state.value = _state.value.copy(about = true, settings = false)
}

internal fun FolioViewModel.closeAbout() {
    _state.value = _state.value.copy(about = false, settings = true)
}

internal fun FolioViewModel.openLicenses() {
    _state.value = _state.value.copy(licenses = true, about = false)
}

internal fun FolioViewModel.closeLicenses() {
    _state.value = _state.value.copy(licenses = false, about = true)
}

internal fun FolioViewModel.openAllPages() {
    _state.value = _state.value.copy(allPages = true)
}

internal fun FolioViewModel.closeAllPages() {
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

internal fun FolioViewModel.openSync() {
    _state.value = _state.value.copy(sync = true)
}

internal fun FolioViewModel.closeSync() {
    _state.value = _state.value.copy(sync = false)
}

internal fun FolioViewModel.leaveForTab(action: () -> Unit) {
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

internal fun FolioViewModel.newTab() = leaveForTab {
    startupOpen = true
    finishToHome()
    val tab = Tab(++nextTab, null, emptyList())
    val state = _state.value
    _state.value = state.copy(tabs = state.tabs + tab, activeTab = tab.key)
    openSearch()
}

internal fun FolioViewModel.showTab(tab: Tab?) {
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

internal fun FolioViewModel.selectTab(key: Long) {
    if (key == _state.value.activeTab) return
    leaveForTab { showTab(_state.value.tabs.find { it.key == key }) }
}

internal fun FolioViewModel.closeTab(key: Long) {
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

internal fun FolioViewModel.openSearch() {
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

internal fun FolioViewModel.closeSearch() {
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
internal fun FolioViewModel.setSearchQuery(query: String) {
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

internal fun FolioViewModel.searchFields(): List<JSONObject> =
    listOf(
        Requests.searchAttribute("wiki", "title"),
        Requests.searchAttribute("wiki", "aliases"),
        Requests.searchAttribute("wiki", "name"),
        Requests.searchAttribute("wiki", "format"),
        Requests.searchAttribute("wiki", "language"),
        Requests.searchBody(),
    )

/** Search only templates for the template picker's full-screen list. */
internal suspend fun FolioViewModel.searchTemplates(query: String): List<Page> {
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

internal fun FolioViewModel.scheduleSearch(query: String) {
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
                    current.pages.filter { it.isNormalPage }.any {
                        titlesMatch(it.title, trimmed)
                    } ||
                        hits.any { it.page.isNormalPage && titlesMatch(it.page.title, trimmed) }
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

internal fun FolioViewModel.setDailyTemplate(id: String?) {
    settingsStore.setDailyTemplate(id)
    dailyTemplateDirty = true
    pendingDailyTemplate = id
    _state.getAndUpdate { it.copy(dailyTemplateId = id) }
    syncDailyTemplateToCluster(id)
}

internal fun FolioViewModel.setListContinuation(enabled: Boolean) {
    settingsStore.setListContinuation(enabled)
    _state.getAndUpdate { it.copy(listContinuation = enabled) }
}

internal fun FolioViewModel.setTextSize(size: BodyTextSize) {
    settingsStore.setTextSize(size)
    _state.getAndUpdate { it.copy(textSize = size) }
}

/** Debug-only link-resolution tracing; the setting persists across launches. */
internal fun FolioViewModel.setLinkTrace(enabled: Boolean) {
    settingsStore.setLinkTrace(enabled)
    _state.getAndUpdate { it.copy(linkTrace = enabled) }
}

/**
 * Sets or (with a null [value]) removes a user attribute together with the
 * current draft. The node rejects writes to other namespaces.
 */
internal fun FolioViewModel.setAttribute(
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
internal fun FolioViewModel.syncDailyTemplateToCluster(id: String?) {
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
                            val current = _state.value
                            _state.publishState(
                                current.copy(
                                    pages = ordered,
                                    index = index,
                                    editToken =
                                        if (current.open == saved.id) {
                                            saved.token
                                        } else {
                                            current.editToken
                                        },
                                ),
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
internal fun FolioViewModel.openDaily() {
    val today = dailyToday(_state.value.pages)
    val title = today.toString()
    val origin = if (_state.value.search) Origin.Search else null
    findDailyPage(_state.value.pages, title)?.let {
        openSaving(it.id, origin)
        return
    }
    val template = _state.value.dailyTemplateId?.let { _state.value.index.page(it) }
    val parsed = template?.let { coreParseTemplate(it.body) }
    val body =
        parsed?.let {
            renderTemplate(
                it.body,
                title,
                today,
                templateNowString(today, today),
            )
        } ?: ""
    createSaving(
        title = title,
        body = body,
        attributes = dailyAttributes(title, template?.id),
        userAttributes = parsed?.attributes?.associate { attribute -> attribute.key to attribute.value }.orEmpty(),
    )
}

internal fun FolioViewModel.dailyAttributes(title: String, templateId: String?): Map<String, String> =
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
internal fun FolioViewModel.openDay(days: Long) {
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
    val effectiveToday = dailyToday(state.pages)
    val parsed = template?.let { coreParseTemplate(it.body) }
    val body =
        parsed?.let {
            renderTemplate(
                it.body,
                title,
                targetDate,
                templateNowString(targetDate, effectiveToday),
            )
        } ?: ""
    createSaving(
        title = title,
        body = body,
        attributes = dailyAttributes(title, template?.id),
        userAttributes = parsed?.attributes?.associate { attribute -> attribute.key to attribute.value }.orEmpty(),
    )
}

/** Marks the open page as a template, or removes the kind. */
internal fun FolioViewModel.setTemplate(template: Boolean) {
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
                            runCatchingCancellable {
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
                            runCatchingCancellable { live.get(page.id) }.getOrNull()?.let { raw ->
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
