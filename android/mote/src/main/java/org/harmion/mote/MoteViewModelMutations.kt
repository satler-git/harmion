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

internal fun MoteViewModel.archive(capture: Capture, value: Boolean) = archive(capture, value, offerUndo = true)

internal fun MoteViewModel.archive(
    capture: Capture,
    value: Boolean,
    offerUndo: Boolean,
    restoreArchiveTime: Boolean = false,
) {
    // Undo restores the original position. A legacy capture without a time stays legacy.
    val archiveTime = if (value) {
        if (restoreArchiveTime) capture.archivedAtMicros else System.currentTimeMillis() * 1_000L
    } else {
        null
    }
    val preview = ArchivePreview(
        archived = value,
        sequence = ++noticeSequence,
        archivedAtMicros = archiveTime,
    )
    fun clearPreview() = change {
        if (archivePreviews[capture.id]?.sequence == preview.sequence) {
            copy(archivePreviews = archivePreviews - capture.id)
        } else this
    }
    mutate(
        capture.id,
        onBegin = { change { copy(archivePreviews = archivePreviews + (capture.id to preview)) } },
        onFailure = { error -> clearPreview(); change { copy(message = mutationFailure(error, false)) } },
    ) { captures ->
        captures.setArchived(capture, value, archiveTime)
        if (offerUndo && _state.value.connection == MoteConnection.Ready) {
            change { copy(archiveNotice = ArchiveNotice(capture, value, preview.sequence)) }
        }
        // The subscription normally clears this first. Never mask a later node state indefinitely.
        viewModelScope.launch { delay(8_000); clearPreview() }
    }
}

internal fun MoteViewModel.undoArchive(notice: ArchiveNotice) {
    if (_state.value.archiveNotice?.sequence != notice.sequence || _state.value.busy) return
    dismissArchive(notice)
    // The subscription can lag; the repository verifies the actual attribute before writing.
    archive(
        notice.capture.copy(archived = notice.archived),
        notice.capture.archived,
        offerUndo = false,
        restoreArchiveTime = true,
    )
}

internal fun MoteViewModel.dismissArchive(notice: ArchiveNotice) {
    change { if (archiveNotice?.sequence == notice.sequence) copy(archiveNotice = null) else this }
}

internal fun MoteViewModel.editShort(capture: Capture, body: String) {
    if (capture.isLong || body.isBlank() || body.length > MAX_DRAFT_CHARS || body == capture.body) return
    mutate(
        capture.id,
        onFailure = { error -> change { copy(message = mutationFailure(error, false)) } },
    ) { captures ->
        captures.editBody(capture, body)
    }
}

internal fun MoteViewModel.pin(capture: Capture, value: Boolean) = mutate(capture.id) { it.setPinned(capture, value) }

internal fun MoteViewModel.snooze(capture: Capture, untilMicros: Long?) = mutate(capture.id) { it.setSnoozed(capture, untilMicros) }

internal fun MoteViewModel.delete(capture: Capture) {
    if (capture.sessionOpen && longRecord?.id == capture.id && longRecord?.pending != null) {
        change { copy(message = "結果が未確定のため削除できません。先に照合してください。") }
        return
    }
    mutate(capture.id) { captures ->
        if (capture.sessionOpen) captures.deleteDraftSession(capture) else captures.delete(capture)
        if (longRecord?.id == capture.id) {
            longDraftWriter?.join()
            persistLong(null)
        }
        change { copy(message = "削除しました。") }
        haptic(MoteHapticEvent.Deleted)
    }
}

internal fun MoteViewModel.mutate(
    captureId: String? = null,
    create: Boolean = false,
    onBegin: (() -> Unit)? = null,
    onFailure: ((Exception) -> Unit)? = null,
    onFinished: (() -> Unit)? = null,
    action: suspend (CaptureRepository) -> Unit,
) {
    val captures = repository ?: return
    val state = _state.value
    if (state.connection != MoteConnection.Ready || state.busy ||
        (captureId != null && state.captures.none { it.id == captureId })
    ) return
    change { copy(busy = true, message = null) }
    onBegin?.invoke()
    viewModelScope.launch {
        try {
            sessionUse.withLock {
                if (captures === repository && _state.value.connection == MoteConnection.Ready) action(captures)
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
                else -> if (onFailure != null) onFailure(error) else change { copy(message = mutationFailure(error, create)) }
            }
        } finally {
            change { copy(busy = false) }
            onFinished?.invoke()
        }
    }
}

internal suspend fun MoteViewModel.persist(draft: CaptureDraft) {
    withContext(Dispatchers.IO) { journal.write(draft) }
    draftOnDisk = draft
}
