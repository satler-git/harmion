package org.harmion.mote

import android.app.Application
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.IOException
import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.retryWhen
import kotlinx.coroutines.isActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.AuthorizationRequest
import org.harmion.sdk.Filter
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.Requests

internal fun MoteViewModel.cameraUnavailable() = change { copy(message = "カメラを開けません。") }

internal fun MoteViewModel.setPhoto(uri: android.net.Uri?, cameraFile: java.io.File? = null) {
    viewModelScope.launch {
        draftLoaded.await()
        val current = _state.value
        if (!current.draftAvailable || current.pending || current.busy || current.editingId != null) {
            cameraFile?.delete()
            return@launch
        }
        change { copy(busy = true) }
        var staged: String? = null
        try {
            draftWriter?.join()
            staged = uri?.let { withContext(Dispatchers.IO) { photos.stage(it) } }
            persist(CaptureDraft(current.draft, replyTo = current.replyTo, photoId = staged))
            change { copy(photoId = staged, message = null) }
            current.photoId?.let(photos::remove)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            staged?.let(photos::remove)
            change { copy(message = "写真を保存できません。10 MiB 以下の画像を選んでください。") }
        } finally {
            cameraFile?.delete()
            change { copy(busy = false) }
        }
    }
}

internal fun MoteViewModel.setDraft(body: String) {
    if (!_state.value.draftAvailable || frozen != null || _state.value.busy) return
    if (body.length > MAX_DRAFT_CHARS) {
        change { copy(message = "short capture が長すぎます。") }
        return
    }
    change { copy(draft = body, message = null) }
    if (_state.value.editingId == null) scheduleDraftWrite()
}

/** Starts (or changes) the reply target of the short-capture composer. */
internal fun MoteViewModel.startReply(capture: Capture) {
    val state = _state.value
    if (!state.draftAvailable || state.pending || state.busy || state.editingId != null) return
    if (state.captures.none { it.id == capture.id }) return
    change { copy(replyTo = capture.id, message = null) }
    scheduleDraftWrite()
}

internal fun MoteViewModel.cancelReply() {
    if (_state.value.replyTo == null || frozen != null) return
    change { copy(replyTo = null) }
    scheduleDraftWrite()
}
internal fun MoteViewModel.beginEdit(capture: Capture) {
    val state = _state.value
    if (state.editingId != null || capture.isLong || !state.draftAvailable || state.pending || state.busy ||
        state.connection != MoteConnection.Ready || state.captures.none { it.id == capture.id }
    ) return
    editBackupDraft = state.draft
    editBackupReplyTo = state.replyTo
    editCapture = capture
    change { copy(editingId = capture.id, draft = capture.body, replyTo = null, message = null) }
}

internal fun MoteViewModel.cancelEdit() {
    val state = _state.value
    if (state.editingId == null || state.busy) return
    val backupDraft = editBackupDraft ?: ""
    val backupReplyTo = editBackupReplyTo
    editBackupDraft = null
    editBackupReplyTo = null
    editCapture = null
    change { copy(editingId = null, draft = backupDraft, replyTo = backupReplyTo, message = null) }
    scheduleDraftWrite()
}

internal fun MoteViewModel.submitEdit() {
    val state = _state.value
    val original = editCapture ?: return
    if (state.editingId == null) return
    val body = state.draft
    if ((body.isBlank() && original.photoId == null) || body == original.body) return
    val backupDraft = editBackupDraft ?: ""
    val backupReplyTo = editBackupReplyTo
    mutate(
        original.id,
        onFailure = { error -> change { copy(message = mutationFailure(error, false)) } },
    ) { captures ->
        captures.editBody(original, body)
        haptic(MoteHapticEvent.Saved)
        draftWriter?.join()
        editBackupDraft = null
        editBackupReplyTo = null
        editCapture = null
        change { copy(editingId = null, draft = backupDraft, replyTo = backupReplyTo, message = null) }
        runCatching { persist(CaptureDraft(backupDraft, replyTo = backupReplyTo, photoId = state.photoId)) }
    }
}


internal fun MoteViewModel.scheduleDraftWrite() {
    if (draftWriter?.isActive == true) return
    draftWriter = viewModelScope.launch {
        while (!_state.value.busy && frozen == null) {
            if (_state.value.editingId != null) break
            val current = _state.value
            val latest = CaptureDraft(current.draft, replyTo = current.replyTo, photoId = current.photoId)
            if (latest == draftOnDisk) break
            try {
                persist(latest)
            } catch (_: IOException) {
                change { copy(message = "端末に下書きを保存できません。アプリを閉じる前に本文を退避してください。") }
                break
            }
        }
    }
}

internal fun MoteViewModel.submit() {
    val state = _state.value
    if (!state.draftAvailable) return
    if (state.editingId != null) {
        submitEdit()
        return
    }
    val body = state.draft
    if (body.isBlank() && state.photoId == null) return
    val replyTo = state.replyTo
    mutate(create = true) { captures ->
        draftWriter?.join()
        val photo = state.photoId?.let { withContext(Dispatchers.IO) { photos.load(it) } }
        if (frozen?.let { it.identity != captures.identity } == true) {
            throw HarmionException("pending_authorization_changed", "approval changed")
        }
        val descriptor = photo?.let {
            try { captures.preparePhoto(it) } catch (e: HarmionException) {
                if (e.code != "http_403" && e.code != "forbidden") throw e
                connectionJob?.cancel()
                updateConnection(MoteConnection.NeedsApproval, "写真を送るには添付の権限を承認してください。")
                return@mutate
            }
        }
        val pending = frozen ?: captures.prepareCreate(body, replyTo, photo?.id).also {
            frozen = it
            change { copy(pending = true) }
        }
        // Do not cross the network boundary until the exact request is durable. A failed
        // journal write also keeps the same in-memory request for the next explicit retry.
        persist(CaptureDraft(body, pending, replyTo, state.photoId))
        val submittedId = captures.create(pending, descriptor)
        change { copy(submittedCaptureId = submittedId) }
        haptic(MoteHapticEvent.Saved)
        try {
            persist(CaptureDraft())
        } catch (_: IOException) {
            change { copy(message = "Harmion に保存済みですが、端末の保留記録を消せませんでした。") }
            return@mutate
        }
        frozen = null
        state.photoId?.let(photos::remove)
        change { copy(draft = "", photoId = null, pending = false, replyTo = null, message = "Harmion に保存しました。") }
    }
}

internal fun MoteViewModel.releasePending() {
    if (frozen == null || !_state.value.draftAvailable || _state.value.busy) return
    change { copy(busy = true, message = null) }
    viewModelScope.launch {
        try {
            draftWriter?.join()
            val state = _state.value
            persist(CaptureDraft(state.draft, replyTo = state.replyTo, photoId = state.photoId))
            frozen = null
            change { copy(pending = false, message = "保留を解除しました。本文は下書きに残っています。") }
        } catch (_: IOException) {
            change { copy(message = "保留を解除できませんでした。") }
        } finally {
            change { copy(busy = false) }
        }
    }
}
