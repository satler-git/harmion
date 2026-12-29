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

/**
 * One write under [writeMutex]. A started write is never cancelled, so the
 * receipt arrives even when a newer keystroke or a page change follows it.
 */
internal suspend fun FolioViewModel.saveAttempt(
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
                    _state.publishState(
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
                        ),
                    )
                }
                FreshBasisOutcome.Conflict -> {
                    conflicted = true
                    editEpoch++
                    _state.publishState(
                        latest.copy(
                            pages = ordered,
                            index = newIndex,
                            saving = false,
                            saveFailed = false,
                            externalChange = true,
                        ),
                    )
                }
                FreshBasisOutcome.Unwritable -> {
                    unwritable = true
                    _state.publishState(
                        latest.copy(
                            pages = ordered,
                            index = newIndex,
                            saving = false,
                            saveFailed = true,
                        ),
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
                    _state.publishState(
                        latest.copy(
                            pages = ordered,
                            index = newIndex,
                            savedBody = decision.base,
                            editToken = decision.token,
                        ),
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
            _state.publishState(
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
                ),
            )
        } else if (allowClosed) {
            val state = _state.value
            val ordered =
                (state.pages.filterNot { it.id == saved.id } + saved)
                    .sortedWith(
                        compareByDescending<Page> { it.updatedAt }.thenBy { it.id },
                    )
            val newIndex = withContext(Dispatchers.Default) { LinkIndex(ordered) }
            _state.publishState(state.copy(pages = ordered, index = newIndex))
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
            val fresh = runCatchingCancellable { live.get(pageId) }.getOrNull()?.let(::pageFrom)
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
                    _state.publishState(
                        state.copy(
                            pages = ordered,
                            index = newIndex,
                            editToken =
                                if (state.open == pageId) {
                                    fresh.token.ifEmpty { state.editToken ?: writeToken }
                                } else {
                                    state.editToken
                                },
                        ),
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

internal fun FolioViewModel.back() {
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
internal fun FolioViewModel.navBack() {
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
internal fun FolioViewModel.historyBack() = leaveForTab { stepHistory(back = true) }

/** Moves to the page Back left behind, without closing the editor. */
internal fun FolioViewModel.historyForward() = leaveForTab { stepHistory(back = false) }

internal fun FolioViewModel.stepHistory(back: Boolean) {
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
