package org.harmion.folio

import android.app.Application
import android.util.Log
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.harmion.sdk.AuthorizationRequest
import org.harmion.sdk.Filter
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.Requests
import org.harmion.sdk.SubscriptionEvent

private const val WIKI = "wiki"
private const val CONNECT_TIMEOUT_MS = 8_000L
private const val SNAPSHOT_TIMEOUT_MS = 20_000L
private const val DEBOUNCE_MS = 700L

class FolioViewModel(app: Application) : AndroidViewModel(app) {

    enum class Status { Connecting, AwaitingApproval, Denied, Failed, Ready }

    data class State(
        val status: Status = Status.Connecting,
        val pages: List<Page> = emptyList(),
        val index: LinkIndex = LinkIndex(emptyList()),
        val open: String? = null,
        val history: List<String> = emptyList(),
        val editing: Boolean = false,
        val draft: String? = null,
        val savedBody: String? = null,
        val saving: Boolean = false,
        val finishing: Boolean = false,
        val saveFailed: Boolean = false,
        val editToken: String? = null,
        val editSession: Int = 0,
        val externalChange: Boolean = false,
        val deletedRemotely: Boolean = false,
        val conflicts: Boolean = false,
        val settings: Boolean = false,
        val creating: Boolean = false,
        val createFailed: Boolean = false,
    ) {
        val current: Page? get() = open?.let { index.page(it) }
    }

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    private var job: Job? = null
    private var session: HarmionSession? = null
    private var saveJob: Job? = null
    private val startMutex = Mutex()
    private val drafts = DraftStore(app)

    private var pendingDraft: Draft? = drafts.load()

    init {
        start()
    }

    /** Reconnects. [forceAuthorize] opens a fresh approval instead of trusting a stored grant. */
    fun start(forceAuthorize: Boolean = false) {
        val previous = job
        job = viewModelScope.launch {
            startMutex.withLock {
                runSession(forceAuthorize, previous)
            }
        }
    }

    private suspend fun runSession(forceAuthorize: Boolean, previous: Job?) {
        previous?.let {
            it.cancelAndJoin()
            closeSession()
        }
            val self = currentCoroutineContext()[Job]
            try {
                _state.value = _state.value.copy(status = Status.Connecting)
                val opened = withTimeout(CONNECT_TIMEOUT_MS) { Harmion.connect(getApplication()) }
                session = opened
                val authorized = withContext(Dispatchers.IO) {
                    !forceAuthorize && opened.isAuthorized()
                }
                if (!authorized) {
                    if (self?.isActive != true) return
                    _state.value = _state.value.copy(status = Status.AwaitingApproval)
                    val scope = Filter.Kinds(listOf(WIKI))
                    opened.authorize(AuthorizationRequest(read = scope, write = scope), "Folio")
                }
                observe(opened, self)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: HarmionException) {
                publishFailure(failure.code)
            } catch (_: Exception) {
                publishFailure(null)
            }
    }

    fun retry() = start(forceAuthorize = _state.value.status == Status.Denied)

    private suspend fun observe(session: HarmionSession, self: Job?) {
        val watchdog = viewModelScope.launch {
            delay(SNAPSHOT_TIMEOUT_MS)
            if (self?.isActive == true && _state.value.status != Status.Ready) {
                publishFailure("timeout")
            }
        }
        try {
            session
                .observe(Requests.kindIs(WIKI))
                .collect { event ->
                    when (event) {
                        SubscriptionEvent.SnapshotChunk, SubscriptionEvent.Idle -> Unit
                        is SubscriptionEvent.SnapshotEnd -> publish(event.contents.values.mapNotNull(::pageFrom))
                        is SubscriptionEvent.Changes -> {
                            val merged = _state.value.pages.associateBy { it.id }.toMutableMap()
                            event.removed.forEach(merged::remove)
                            for (id in event.upserted) {
                                val view = event.contents[id] ?: continue
                                pageFrom(view)?.let { merged[it.id] = it }
                            }
                            publish(merged.values.toList())
                        }
                        // The SDK re-subscribes on its own; restarting here would
                        // open a second session and cancel the collector.
                        SubscriptionEvent.ResetRequired -> Unit
                    }
                }
        } finally {
            watchdog.cancel()
        }
    }

    private suspend fun publish(pages: List<Page>) {
        val snapshot = withContext(Dispatchers.Default) {
            val sorted = pages.sortedWith(
                compareByDescending<Page> { it.updatedAt }.thenBy { it.id },
            )
            sorted to LinkIndex(sorted)
        }
        val state = _state.value
        val openPage = state.open?.let(snapshot.second::page)
        val stillOpen = state.open != null && (openPage != null || state.editing)
        val changedExternally = state.editing && openPage != null && state.savedBody != null &&
            openPage.body != state.savedBody
        val deleted = state.open != null && openPage == null && state.editing
        _state.value = state.copy(
            status = Status.Ready,
            pages = snapshot.first,
            index = snapshot.second,
            open = if (stillOpen) state.open else null,
            history =
                if (stillOpen) {
                    state.history.filter { snapshot.second.page(it) != null }
                } else {
                    emptyList()
                },
            externalChange = state.externalChange || changedExternally,
            deletedRemotely = state.deletedRemotely || deleted,
        )
        retryPendingDraft()
    }

    /** Publishes a draft left over from a previous process, once, when the node is reachable. */
    private fun retryPendingDraft() {
        val draft = pendingDraft ?: return
        if (_state.value.status != Status.Ready) return
        if (_state.value.editing) return
        if (_state.value.index.page(draft.pageId) == null) {
            pendingDraft = null
            viewModelScope.launch(Dispatchers.IO) { drafts.clear() }
            return
        }
        viewModelScope.launch {
            if (!save(draft.pageId, draft.token, draft.body, retryToken = true)) {
                _state.value = _state.value.copy(saveFailed = true)
            }
        }
    }

    private fun publishFailure(code: String?) {
        val status = when (code) {
            "denied", "approval_expired", "approval_timeout" -> Status.Denied
            else -> Status.Failed
        }
        _state.value = _state.value.copy(status = status)
    }

    private suspend fun closeSession() {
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

    fun open(id: String) {
        saveJob?.cancel()
        val state = _state.value
        val page = state.index.page(id) ?: return
        _state.value = state.copy(
            open = id,
            history = pushHistory(state.open, id, state.history),
            editing = true,
            draft = page.body,
            savedBody = page.body,
            editToken = page.token,
            editSession = state.editSession + 1,
            saving = false,
            finishing = false,
            saveFailed = false,
            externalChange = false,
            deletedRemotely = false,
        )
    }

    /** Opens a linked page after flushing the current draft; on failure the page stays. */
    fun openSaving(id: String) {
        val state = _state.value
        val page = state.current
        val text = state.draft
        val token = state.editToken
        if (!state.editing || page == null || text == null || token == null || text == page.body) {
            open(id)
            return
        }
        saveJob?.cancel()
        viewModelScope.launch {
            if (save(page.id, token, text, retryToken = true)) open(id)
        }
    }

    /**
     * Creates an empty wiki page with [title] and opens it in the editor. A page
     * with the same title (NFKC, case-insensitive) is opened instead.
     */
    fun create(title: String) {
        val trimmed = title.trim()
        if (trimmed.isEmpty() || _state.value.creating) return
        _state.value.pages.firstOrNull { titlesMatch(it.title, trimmed) }?.let {
            _state.value = _state.value.copy(createFailed = false)
            open(it.id)
            return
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
                val result = withContext(Dispatchers.IO) {
                    live.createContent(
                        body = "",
                        attributes = mapOf("title" to trimmed),
                        kinds = listOf(WIKI),
                        contentId = id,
                        namespace = WIKI,
                    )
                }
                val raw = result.view ?: withContext(Dispatchers.IO) { live.get(id) }
                val page = pageFrom(raw.optJSONObject("view") ?: raw)
                if (page == null) {
                    _state.value = _state.value.copy(createFailed = true)
                    return@launch
                }
                // The node does not write wiki.updated_at for app-created content;
                // keep the new page at the top until the next snapshot.
                val created = page.copy(updatedAt = System.currentTimeMillis() * 1000)
                publish(_state.value.pages.filterNot { it.id == created.id } + created)
                open(created.id)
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

    fun done() {
        val state = _state.value
        if (!state.editing || state.finishing) return
        saveJob?.cancel()
        val page = state.current
        val text = state.draft
        val token = state.editToken
        if (page == null || token == null || text == null || text == page.body) {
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

    private fun finishEdit() {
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
        if (!_state.value.editing || _state.value.finishing) return
        _state.value = _state.value.copy(draft = text)
        saveJob?.cancel()
        val page = _state.value.current ?: return
        val token = _state.value.editToken ?: return
        _state.value = _state.value.copy(saving = true, saveFailed = false)
        val draft = Draft(page.id, text, token)
        pendingDraft = draft
        viewModelScope.launch(Dispatchers.IO) { drafts.save(draft) }
        saveJob = viewModelScope.launch {
            delay(DEBOUNCE_MS)
            if (_state.value.editing) save(page.id, token, text, retryToken = true)
        }
    }

    /** Saves one body. Returns true when the node accepted it and the token was renewed. */
    private suspend fun save(pageId: String, token: String, text: String, retryToken: Boolean): Boolean {
        val live = session
        if (live == null) {
            _state.value = _state.value.copy(saving = false, saveFailed = true)
            return false
        }
        return try {
            val result = live.editContent(pageId, token, body = text)
            val view = result.view
            if (view == null) {
                _state.value = _state.value.copy(saving = false, saveFailed = true, deletedRemotely = true)
                return false
            }
            val saved = pageFrom(view)
            if (saved == null) {
                _state.value = _state.value.copy(saving = false, saveFailed = true)
                return false
            }
            val merged = _state.value.pages.toMutableList()
            val at = merged.indexOfFirst { it.id == saved.id }
            if (at >= 0) merged[at] = saved else merged += saved
            _state.value = _state.value.copy(
                pages = merged,
                saving = false,
                saveFailed = false,
                savedBody = saved.body,
                editToken = saved.token.ifEmpty { token },
            )
            val pending = pendingDraft
            if (pending != null && pending.pageId == pageId && pending.body == text) {
                pendingDraft = null
                withContext(Dispatchers.IO) { drafts.clear() }
            }
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: HarmionException) {
            if (retryToken && (failure.code == "http_410" || failure.code == "token_expired")) {
                val fresh = runCatching { live.get(pageId) }.getOrNull()?.let(::pageFrom)
                if (fresh != null && fresh.token.isNotEmpty()) {
                    _state.value = _state.value.copy(editToken = fresh.token)
                    return save(pageId, fresh.token, text, retryToken = false)
                }
            }
            _state.value = _state.value.copy(saving = false, saveFailed = true)
            false
        } catch (_: Exception) {
            _state.value = _state.value.copy(saving = false, saveFailed = true)
            false
        }
    }

    fun back() {
        if (_state.value.editing) {
            done()
            return
        }
        saveJob?.cancel()
        val state = _state.value
        val previous = state.history.lastOrNull()
        val page = previous?.let(state.index::page)
        if (page == null) {
            _state.value = state.copy(
                open = null,
                history = emptyList(),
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
        } else {
            _state.value = state.copy(
                open = page.id,
                history = state.history.dropLast(1),
                editing = true,
                draft = page.body,
                savedBody = page.body,
                editToken = page.token,
                editSession = state.editSession + 1,
                saving = false,
                finishing = false,
                saveFailed = false,
                externalChange = false,
                deletedRemotely = false,
            )
        }
    }

    override fun onCleared() {
        job?.cancel()
        val current = session
        session = null
        val pending = _state.value
        if (current != null) {
            // Flush the last draft before the process may go away.
            Thread {
                runCatching {
                    if (pending.editing && pending.draft != null && pending.editToken != null) {
                        val page = pending.current
                        if (page != null && page.body != pending.draft) {
                            kotlinx.coroutines.runBlocking {
                                current.editContent(page.id, pending.editToken, body = pending.draft)
                            }
                        }
                    }
                }
                runCatching { current.close() }
            }.start()
        }
    }
}
