package org.harmion.mote

import android.app.Application
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.IOException
import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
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
        if (!current.draftAvailable || current.submitting || current.editingId != null) {
            cameraFile?.delete()
            return@launch
        }
        beginWrite()
        var staged: String? = null
        try {
            draftWriter?.join()
            staged = uri?.let { withContext(Dispatchers.IO) { photos.stage(it) } }
            persist(journalRecord(current.draft, current.replyTo, staged))
            change { copy(photoId = staged, message = null) }
            current.photoId?.let(photos::remove)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            staged?.let(photos::remove)
            change { copy(message = "写真を保存できません。10 MiB 以下の画像を選んでください。") }
        } finally {
            cameraFile?.delete()
            endWrite()
        }
    }
}

internal fun MoteViewModel.setDraft(body: String) {
    if (!_state.value.draftAvailable) return
    if (draftTooLong(body)) {
        change { copy(message = "short capture が長すぎます。") }
        return
    }
    change { copy(draft = body, message = null) }
    if (_state.value.editingId == null) scheduleDraftWrite()
}

/** Starts (or changes) the reply target of the short-capture composer. */
internal fun MoteViewModel.startReply(capture: Capture) {
    val state = _state.value
    if (!state.draftAvailable || state.submitting || state.editingId != null) return
    if (state.captures.none { it.id == capture.id }) return
    change { copy(replyTo = capture.id, message = null) }
    scheduleDraftWrite()
}

internal fun MoteViewModel.cancelReply() {
    if (_state.value.replyTo == null) return
    change { copy(replyTo = null) }
    scheduleDraftWrite()
}
internal fun MoteViewModel.beginEdit(capture: Capture) {
    val state = _state.value
    if (state.editingId != null || capture.isLong || !state.draftAvailable || state.submitting ||
        state.connection != MoteConnection.Ready || state.captures.none { it.id == capture.id }
    ) return
    editBackupDraft = state.draft
    editBackupReplyTo = state.replyTo
    editCapture = capture
    change { copy(editingId = capture.id, draft = capture.body, replyTo = null, message = null) }
}

internal fun MoteViewModel.cancelEdit() {
    val state = _state.value
    if (state.editingId == null) return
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
        runCatchingCancellable { persist(journalRecord(backupDraft, backupReplyTo, state.photoId)) }
    }
}


internal fun MoteViewModel.scheduleDraftWrite() {
    if (draftWriter?.isActive == true) return
    draftWriter = viewModelScope.launch {
        while (isActive) {
            if (_state.value.editingId != null) break
            val current = _state.value
            val latest = journalRecord(current.draft, current.replyTo, current.photoId)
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

/**
 * Commits the composer to the local queue and returns at once.
 *
 * The create request is fixed before the network, so the body moves out of the composer in
 * one durable step (docs/apps/mote/recovery.md). The node is asked afterwards; a missing
 * receipt leaves the capture as 未送信 instead of holding the input.
 */
internal fun MoteViewModel.submit() {
    val state = _state.value
    if (!state.draftAvailable || state.submitting) return
    if (state.editingId != null) {
        submitEdit()
        return
    }
    val body = state.draft
    if (body.isBlank() && state.photoId == null) return
    if (draftTooLong(body)) {
        change { copy(message = "short capture が長すぎます。") }
        return
    }
    val replyTo = state.replyTo
    val photoId = state.photoId
    val identity = repository?.identity ?: cachedIdentity
    if (identity == null) {
        change { copy(message = "Harmion に接続してから送信してください。") }
        return
    }
    change { copy(submitting = true, message = null) }
    viewModelScope.launch {
        var rowId: String? = null
        try {
            draftWriter?.join()
            val photo = photoId?.let { withContext(Dispatchers.IO) { photos.load(it) } }
            val pending = PendingCapture(
                identity,
                captureCreateRequest(Requests.randomIdHex(), body, open = false, replyTo = replyTo, photoId = photo?.id),
            )
            rowId = enqueue(pending, CaptureDraft(body, replyTo = replyTo, photoId = photoId))
            // One local transaction moves the body into the queue; until it lands the input stays.
            persist(journalRecord("", replyTo = null, photoId = null))
            // The create is durable, so the composer is free for the next capture.
            change { copy(draft = "", photoId = null, replyTo = null) }
        } catch (error: CancellationException) {
            throw error
        } catch (_: IOException) {
            rowId?.let(::dequeue)
            change { copy(message = "端末に保存できませんでした。本文は画面に残しています。") }
            return@launch
        } catch (error: Exception) {
            rowId?.let(::dequeue)
            change { copy(message = mutationFailure(error, true)) }
            return@launch
        } finally {
            change { copy(submitting = false) }
        }
        haptic(MoteHapticEvent.Queued)
        drainQueue()
    }
}

/** Sends queued creates in order. A create that cannot be confirmed stays queued for 再送. */
internal fun MoteViewModel.drainQueue() {
    if (senderJob?.isActive == true) return
    if (queue.isEmpty()) return
    val captures = repository ?: return
    if (_state.value.connection != MoteConnection.Ready) return
    // Started after the job is recorded: a lazy start keeps a second call from entering too.
    val job = viewModelScope.launch(start = CoroutineStart.LAZY) {
        try {
            while (isActive) {
                val current = repository ?: break
                if (_state.value.connection != MoteConnection.Ready) break
                val entry = queue.values.firstOrNull() ?: break
                if (entry.pending.identity != current.identity) {
                    change { copy(message = "承認が変わったため、未送信の capture を送信できません。") }
                    break
                }
                if (!sendQueued(current, entry)) break
            }
        } finally {
            senderJob = null
        }
    }
    senderJob = job
    job.start()
}

/** Sends one queued create. Returns false when the queue must wait for an explicit retry. */
private suspend fun MoteViewModel.sendQueued(captures: CaptureRepository, entry: QueuedCapture): Boolean {
    val pending = entry.pending
    val descriptor = if (entry.row.photoId == null) {
        null
    } else {
        val photo = withContext(Dispatchers.IO) { photos.load(entry.row.photoId) }
        if (photo == null) {
            // The staged original is gone; sending the create would point at a missing attachment.
            change { copy(message = "添付の写真が見つからないため送信できません。") }
            return false
        }
        try {
            captures.preparePhoto(photo)
        } catch (error: CancellationException) {
            throw error
        } catch (error: HarmionException) {
            if (error.code != "http_403" && error.code != "forbidden") throw error
            connectionJob?.cancel()
            updateConnection(MoteConnection.NeedsApproval, "写真を送るには添付の権限を承認してください。")
            return false
        }
    }
    val submittedId = try {
        captures.create(pending, descriptor)
    } catch (error: CancellationException) {
        throw error
    } catch (error: Exception) {
        if ((error as? HarmionException)?.code in connectionErrorCodes) {
            val (connection, reason) = connectionFailure(error)
            connectionJob?.cancel()
            updateConnection(connection, reason)
        } else {
            change { copy(message = mutationFailure(error, true)) }
        }
        return false
    }
    dequeue(entry.row.id)
    entry.row.photoId?.let(photos::remove)
    change { copy(submittedCaptureId = submittedId, message = "Harmion に保存しました。") }
    haptic(MoteHapticEvent.Saved)
    return true
}

/** Retries every queued create the user asked to send again. */
internal fun MoteViewModel.retryPending() {
    if (queue.isEmpty()) return
    change { copy(message = null) }
    drainQueue()
}

/**
 * Takes one queued create back out of the queue and returns its body to the composer.
 * The node copy, if the create already landed, is left alone; the subscription shows it.
 */
internal fun MoteViewModel.cancelPending(row: Capture) {
    val entry = queue.remove(row.id) ?: return
    syncQueue()
    change { copy(draft = entry.row.body, photoId = entry.row.photoId, replyTo = entry.row.replyTo, message = null) }
    viewModelScope.launch {
        runCatchingCancellable { persist(journalRecord(entry.row.body, entry.row.replyTo, entry.row.photoId)) }
    }
    scheduleDraftWrite()
}
