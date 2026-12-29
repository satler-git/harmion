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
    mutate(
        capture.id,
        onBegin = {
            preview { copy(archive = archive + (capture.id to preview)) }
            haptic(MoteHapticEvent.Changed)
        },
        onFailure = { error ->
            clearPreview(capture.id, preview.sequence)
            change { copy(message = mutationFailure(error, false)) }
        },
    ) { captures ->
        captures.setArchived(capture, value, archiveTime)
        if (offerUndo && _state.value.connection == MoteConnection.Ready) {
            change { copy(archiveNotice = ArchiveNotice(capture, value, preview.sequence)) }
        }
        // The subscription normally clears this first. Never mask a later node state indefinitely.
        viewModelScope.launch { delay(PREVIEW_TTL_MILLIS); clearPreview(capture.id, preview.sequence) }
    }
}

internal fun MoteViewModel.undoArchive(notice: ArchiveNotice) {
    if (_state.value.archiveNotice?.sequence != notice.sequence) return
    dismissArchive(notice)
    // The subscription can lag; the repository verifies the actual attribute before writing.
    archive(
        notice.capture.copy(archived = notice.archived),
        notice.archived,
        offerUndo = false,
        restoreArchiveTime = true,
    )
}

internal fun MoteViewModel.dismissArchive(notice: ArchiveNotice) {
    change { if (archiveNotice?.sequence == notice.sequence) copy(archiveNotice = null) else this }
}

internal fun MoteViewModel.editShort(capture: Capture, body: String) {
    if (capture.isLong || body.isBlank() || draftTooLong(body) || body == capture.body) return
    val edited = body
    mutate(
        capture.id,
        onBegin = {
            preview { copy(body = this.body + (capture.id to edited)) }
            haptic(MoteHapticEvent.Changed)
        },
        onFailure = { error ->
            preview { copy(body = this.body - capture.id) }
            change { copy(message = mutationFailure(error, false)) }
        },
    ) { captures ->
        captures.editBody(capture, edited)
        viewModelScope.launch { delay(PREVIEW_TTL_MILLIS); preview { copy(body = this.body - capture.id) } }
    }
}

internal fun MoteViewModel.pin(capture: Capture, value: Boolean) {
    if (capture.pinned == value) return
    mutate(
        capture.id,
        onBegin = {
            preview { copy(pin = this.pin + (capture.id to value)) }
            haptic(if (value) MoteHapticEvent.PinnedOn else MoteHapticEvent.PinnedOff)
        },
        onFailure = { error ->
            preview { copy(pin = this.pin - capture.id) }
            change { copy(message = mutationFailure(error, false)) }
        },
    ) { captures ->
        captures.setPinned(capture, value)
        viewModelScope.launch { delay(PREVIEW_TTL_MILLIS); preview { copy(pin = this.pin - capture.id) } }
    }
}

internal fun MoteViewModel.snooze(capture: Capture, untilMicros: Long?) {
    if (capture.snoozedUntilMicros == untilMicros) return
    mutate(
        capture.id,
        onBegin = {
            preview { copy(snooze = this.snooze + (capture.id to untilMicros)) }
            haptic(MoteHapticEvent.Changed)
        },
        onFailure = { error ->
            preview { copy(snooze = this.snooze - capture.id) }
            change { copy(message = mutationFailure(error, false)) }
        },
    ) { captures ->
        captures.setSnoozed(capture, untilMicros)
        viewModelScope.launch { delay(PREVIEW_TTL_MILLIS); preview { copy(snooze = this.snooze - capture.id) } }
    }
}

internal fun MoteViewModel.delete(capture: Capture) {
    if (capture.sessionOpen && longRecord?.id == capture.id && longRecord?.pending != null) {
        change { copy(message = "結果が未確定のため削除できません。先に照合してください。") }
        return
    }
    mutate(
        capture.id,
        onBegin = {
            preview { copy(deleted = this.deleted + capture.id) }
            haptic(MoteHapticEvent.Deleted)
        },
        onFailure = { error ->
            preview { copy(deleted = this.deleted - capture.id) }
            change { copy(message = mutationFailure(error, false)) }
        },
    ) { captures ->
        if (capture.sessionOpen) captures.deleteDraftSession(capture) else captures.delete(capture)
        if (longRecord?.id == capture.id) {
            longDraftWriter?.join()
            persistLong(null)
        }
        change { copy(message = "削除しました。") }
        viewModelScope.launch { delay(PREVIEW_TTL_MILLIS); preview { copy(deleted = this.deleted - capture.id) } }
    }
}

/**
 * Runs one write. The row is projected before the node answers, so a tap is never
 * silently dropped and a second write waits on the session instead of replacing this one.
 */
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
    if (state.connection != MoteConnection.Ready ||
        (captureId != null && state.captures.none { it.id == captureId })
    ) return
    change { copy(message = null) }
    beginWrite()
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
            endWrite()
            onFinished?.invoke()
        }
    }
}

/**
 * Writes the current composer and queue snapshot under the journal lock.
 * [excludeQueueKey] omits one entry while still keeping it in memory until the
 * write succeeds; [transform] can override composer fields atomically with the
 * queue state. Returns the written record, or null when [skipIfUnchanged]
 * found nothing new to write.
 */
internal suspend fun MoteViewModel.persistJournal(
    excludeQueueKey: String? = null,
    skipIfUnchanged: Boolean = false,
    transform: (CaptureDraft) -> CaptureDraft = { it },
): CaptureDraft? {
    return journalUse.withLock {
        val state = _state.value
        val entries = queue.values.filter { it.key != excludeQueueKey }
        val draft = transform(journalRecord(state.draft, state.replyTo, state.photoId, entries))
        if (skipIfUnchanged && draft == draftOnDisk) return@withLock null
        withContext(Dispatchers.IO) { journal.write(draft) }
        draftOnDisk = draft
        draft
    }
}

internal suspend fun MoteViewModel.persist(draft: CaptureDraft) {
    journalUse.withLock {
        withContext(Dispatchers.IO) { journal.write(draft) }
        draftOnDisk = draft
    }
}
