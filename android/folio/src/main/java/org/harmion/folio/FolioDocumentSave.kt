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

/** Sets or clears one attribute on an embedded page. */
internal suspend fun FolioViewModel.saveEmbeddedAttribute(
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

internal fun FolioViewModel.embeddedEditorChanged(open: Boolean) {
    val draft = _state.value.open?.let(pendingDrafts::get) ?: return
    // Image registration has its own verified, atomic commit path.
    if (draft.images.isNotEmpty()) return
    if (open) debounceJob?.cancel()
    else if (!_state.value.externalChange && !_state.value.saveFailed && _state.value.draft == draft.body) updateBody(draft.body)
}

internal suspend fun FolioViewModel.saveEmbedded(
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
            runCatchingCancellable {
                withContext(Dispatchers.IO) { live.get(host.id, principal) }
            }.getOrNull()?.let(::pageFrom) ?: return@withLock null
        val freshChild =
            runCatchingCancellable {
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

/** The node rejects a save request larger than 1 MiB (body plus attributes). */
internal const val SAVE_REQUEST_MAX_BYTES = 1024 * 1024

internal fun FolioViewModel.batchRejected(failure: Exception): Boolean =
    failure is HarmionException &&
        failure.code in setOf(
            "http_400", "http_403", "http_404", "http_409", "http_410", "http_413",
            "invalid_request", "token_expired", "request_id_reuse",
        )

internal suspend fun FolioViewModel.releaseDocumentBatch(frozen: Draft) {
    if (pendingDrafts[frozen.pageId] != frozen) return
    val editable = frozen.copy(batch = null, seq = ++draftSeq)
    if (withContext(Dispatchers.IO) { drafts.save(editable) }) pendingDrafts[editable.pageId] = editable
}

internal fun FolioViewModel.pageMatchesBatchFields(page: Page, fields: List<String>): Boolean {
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

internal suspend fun FolioViewModel.finishDocumentBatch(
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
internal suspend fun FolioViewModel.submitDocumentBatch(draft: Draft): Page? {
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
        // Block the send before the node rejects it, and tell the user why
        // (AA-5). The JSON length bounds the encoded record.
        if (encoded.toByteArray(Charsets.UTF_8).size > SAVE_REQUEST_MAX_BYTES) {
            if (_state.value.open == draft.pageId) {
                _state.value =
                    _state.value.copy(saveTooLarge = true, saving = false, saveFailed = false)
            }
            return null
        }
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

internal suspend fun FolioViewModel.saveEmbeddedOnly(
    page: Page,
    body: String? = null,
    attributes: Map<String, Any?> = emptyMap(),
    namespace: String = WIKI,
    clear: Pair<String, String>? = null,
): Page? {
    val live = session ?: return null
    if (page.id == _state.value.open) return null
    val fresh =
        runCatchingCancellable {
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
                        runCatchingCancellable {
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
                    runCatchingCancellable {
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

internal fun FolioViewModel.finishEdit() {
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

internal fun FolioViewModel.updateBody(text: String) {
    val state = _state.value
    if (state.open?.let(pendingDrafts::get)?.batch != null) return
    if (!state.editing || (state.finishing && !state.titleSaving)) return
    _state.value = state.copy(draft = text)
    val page = state.current ?: return
    val token = state.editToken ?: return
    // Show the limit while typing instead of only after the node rejects the
    // save (AA-5). Attributes count too, so this is a lower bound.
    val tooLarge = text.toByteArray(Charsets.UTF_8).size > SAVE_REQUEST_MAX_BYTES
    if (tooLarge != state.saveTooLarge) {
        _state.value = _state.value.copy(saveTooLarge = tooLarge)
    }
    if (tooLarge) {
        debounceJob?.cancel()
        _state.value = _state.value.copy(saving = false)
        return
    }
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
internal suspend fun FolioViewModel.save(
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
internal suspend fun FolioViewModel.recoverUnresolvedBody(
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
internal suspend fun FolioViewModel.applyRecoveredBody(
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
    _state.publishState(next)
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
