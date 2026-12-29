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

internal fun MoteViewModel.openLong() {
    // A row write or a queued send does not stop the long capture from opening.
    if (!_state.value.longCaptureAvailable) return
    if (longRecord != null) {
        change { copy(longCaptureVisible = true, longCapture = longCapture?.copy(message = null)) }
        return
    }
    // The composer may hold a photo the long capture cannot carry; the send queue is separate.
    if (_state.value.submitting || _state.value.photoId != null) return
    val movedDraft = _state.value.draft.takeIf { it.isNotBlank() }
    localLongOperation {
        draftWriter?.join()
        persistLong(LongCaptureRecord(Requests.randomIdHex(), draft = movedDraft.orEmpty()))
        if (movedDraft != null) {
            // Continue the short draft in the long capture instead of leaving a duplicate.
            change { copy(draft = "", replyTo = null) }
            // Keep the queue: moving the draft into the long capture must not drop an unconfirmed create.
            runCatchingCancellable { persistJournal { it.copy(body = "", replyTo = null) } }
        }
        change { copy(longCaptureVisible = true, longCapture = longCapture?.copy(message = null)) }
    }
}

internal fun MoteViewModel.leaveLong() = change {
    copy(longCaptureVisible = false, longCapture = longCapture?.copy(message = null))
}

internal fun MoteViewModel.setLongDraft(body: String) {
    val current = longRecord ?: return
    if (!_state.value.longCaptureVisible || _state.value.busy || current.pending != null) return
    if (draftTooLong(body)) {
        longMessage("追記の下書きが長すぎます。")
        return
    }
    change { copy(longCapture = longCapture?.copy(draft = body, message = null)) }
    if (longDraftWriter?.isActive == true) return
    longDraftWriter = viewModelScope.launch {
        while (!_state.value.busy) {
            val record = longRecord ?: break
            val latest = _state.value.longCapture?.draft ?: break
            if (record.pending != null || record.draft == latest) break
            try {
                persistLong(record.copy(draft = latest), publish = false)
            } catch (_: IOException) {
                longMessage("端末に下書きを保存できません。アプリを閉じる前に本文を退避してください。")
                break
            }
        }
    }
}

internal fun MoteViewModel.appendLong() {
    if (_state.value.longCapture?.draft?.isNotBlank() != true || longRecord?.pending != null) return
    runLong(MoteHapticEvent.LongAppended) { record -> append(record) }
}

internal fun MoteViewModel.finishLong() {
    val draft = _state.value.longCapture?.draft ?: return
    val current = longRecord ?: return
    if (current.pending != null || !_state.value.longCaptureVisible || _state.value.busy) return
    if (current.identity == null && draft.isBlank()) {
        localLongOperation {
            longDraftWriter?.join()
            persistLong(null)
            change { copy(message = "long capture を閉じました。") }
        }
        return
    }
    runLong(MoteHapticEvent.LongFinished) { record ->
        if (record.draft.isNotBlank()) append(record)
        finish(checkNotNull(longRecord).copy(draft = ""))
        change { copy(message = "long capture を保存しました。") }
    }
}

internal fun MoteViewModel.checkLong() {
    if (longRecord?.pending == null) return
    runLong { record ->
        checkPending(record)
        if (record.pending?.kind == LongCaptureKind.Finish) {
            haptic(MoteHapticEvent.LongFinished)
            change { copy(message = "long capture を保存しました。") }
        } else {
            longMessage("Harmion の現在の本文を採用しました。")
        }
    }
}

internal fun MoteViewModel.forgetLong() {
    if (!_state.value.longCaptureVisible || longRecord == null || _state.value.busy) return
    localLongOperation {
        longDraftWriter?.join()
        persistLong(null)
        change { copy(message = "端末の long capture 記録だけを破棄しました。") }
        haptic(MoteHapticEvent.Deleted)
    }
}

/**
 * Deletes the long draft. When the draft has already reached Harmion, the session is
 * closed and the Content is deleted as well; an unsent local draft is discarded.
 */
internal fun MoteViewModel.deleteLongDraft() {
    val record = longRecord ?: return
    val state = _state.value
    if (state.busy || longSaveJob?.isActive == true) return
    if (record.pending != null) {
        longOrHomeMessage("結果が未確定のため削除できません。先に照合してください。")
        return
    }
    if (record.identity == null) {
        localLongOperation {
            longDraftWriter?.join()
            persistLong(null)
            change { copy(longCaptureVisible = false, message = "下書きを削除しました。") }
            haptic(MoteHapticEvent.Deleted)
        }
        return
    }
    if (state.connection != MoteConnection.Ready) {
        longOrHomeMessage("Harmion に接続してから削除してください。")
        return
    }
    mutate(onFailure = { error -> longOrHomeMessage(longFailure(error)) }) { captures ->
        longDraftWriter?.join()
        try {
            captures.deleteDraftSession(record.id)
        } catch (error: HarmionException) {
            // A draft deleted from another device is already in the desired state.
            if (error.code != "http_404" && error.code != "http_410") throw error
        }
        persistLong(null)
        change { copy(longCaptureVisible = false, message = "下書きを削除しました。") }
        haptic(MoteHapticEvent.Deleted)
    }
}

internal fun MoteViewModel.longOrHomeMessage(message: String) {
    change { copy(message = message) }
    if (_state.value.longCaptureVisible) longMessage(message)
}

/** Appends selected short captures as separate blocks and removes the originals. */
internal fun MoteViewModel.pushToLong(ids: List<String>) {
    val state = _state.value
    if (state.busy) return
    if (longRecord?.pending != null) {
        change { copy(message = "long capture の結果が未確定です。先に照合してください。") }
        return
    }
    if (state.connection != MoteConnection.Ready) {
        change { copy(message = "Harmion に接続してから long capture へ移動してください。") }
        return
    }
    val selected = state.captures
        .filter { it.id in ids && !it.isLong && (it.body.isNotBlank() || it.photoId != null) }
        .sortedWith(compareBy(Capture::createdAtMicros, Capture::id))
    if (selected.isEmpty()) return
    mutate(onFailure = { error -> change { copy(message = longFailure(error)) } }) { captures ->
        longDraftWriter?.join()
        val record = longRecord ?: LongCaptureRecord(Requests.randomIdHex())
        val parts = buildList {
            record.draft.trim().takeIf { it.isNotEmpty() }?.let(::add)
            selected.forEach { item ->
                item.body.trim().takeIf { it.isNotEmpty() }?.let(::add)
                item.photoId?.let { add("![[id:$it]]") }
            }
        }
        LongCaptureSession(captures) { persistLong(it) }.append(
            record.copy(draft = parts.joinToString("\n\n")),
        )
        change { copy(longCaptureVisible = true, longCapture = longRecord?.toUi()) }
        var failed = 0
        for (item in selected) {
            try {
                captures.delete(item)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if ((error as? HarmionException)?.code in connectionErrorCodes) throw error
                failed++
            }
        }
        val summary = if (failed == 0) {
            "${selected.size}件を long capture に移動しました。"
        } else {
            "${selected.size}件を long capture に移動しました。${failed}件は削除できませんでした。"
        }
        longMessage(summary)
    }
}

/**
 * Long captures save in the background: the screen is not globally busy and the user can
 * leave it while the frozen write completes. The journal/pending state still serializes the
 * node write and keeps it crash-recoverable.
 */
internal fun MoteViewModel.runLong(
    hapticEvent: MoteHapticEvent? = null,
    operation: suspend LongCaptureSession.(LongCaptureRecord) -> Unit,
) {
    if (!_state.value.longCaptureVisible || longRecord == null) return
    if (longSaveJob?.isActive == true) return
    val captures = repository ?: return
    if (_state.value.connection != MoteConnection.Ready) {
        longMessage("Harmion に接続してから保存してください。")
        return
    }
    longSaveJob = viewModelScope.launch {
        try {
            sessionUse.withLock {
                if (captures !== repository || _state.value.connection != MoteConnection.Ready) return@withLock
                longDraftWriter?.join()
                val record = checkNotNull(longRecord)
                val draft = checkNotNull(_state.value.longCapture).draft
                longMessage(null)
                val input = record.copy(draft = draft)
                if (input != record) persistLong(input, publish = false)
                LongCaptureSession(captures) { persistLong(it) }.operation(input)
                hapticEvent?.let(::haptic)
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            when ((error as? HarmionException)?.code) {
                "not_authorized", "http_401", "oauth_invalid_grant", "node_unavailable", "reauthorize" -> {
                    val (connection, reason) = connectionFailure(error)
                    connectionJob?.cancel()
                    updateConnection(connection, reason)
                }
                else -> longMessage(longFailure(error))
            }
        } finally {
            longSaveJob = null
        }
    }
}

internal fun MoteViewModel.localLongOperation(action: suspend () -> Unit) {
    beginWrite()
    viewModelScope.launch {
        try {
            action()
        } catch (_: IOException) {
            if (_state.value.longCaptureVisible) longMessage("端末の long capture 記録を更新できませんでした。")
            else change { copy(message = "端末に long capture セッションを作成できませんでした。") }
        } finally {
            endWrite()
        }
    }
}

internal suspend fun MoteViewModel.persistLong(record: LongCaptureRecord?, publish: Boolean = true) {
    withContext(Dispatchers.IO) { longJournal.write(record) }
    longRecord = record
    if (publish) change {
        copy(longCapture = record?.toUi(), longCaptureVisible = record != null && longCaptureVisible)
    }
}

internal fun LongCaptureRecord.toUi() = LongCaptureUi(
    captureId = id,
    body = body,
    draft = draft,
    pending = pending != null,
    finishing = pending?.kind == LongCaptureKind.Finish,
    canFinishLocally = identity == null,
)

internal fun MoteViewModel.longMessage(message: String?) = change {
    copy(longCapture = longCapture?.copy(message = message))
}
