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

internal fun MoteViewModel.acceptShare(body: String) {
    if (body.isBlank() || body.length > MAX_DRAFT_CHARS) return
    returnFromShare = true
    change { copy(sharedVisible = true) }
    viewModelScope.launch {
        shareLoaded.await()
        shareUse.withLock {
            if (!_state.value.sharedVisible || !_state.value.sharedAvailable) return@withLock
            if (_state.value.sharedDraft.isNotBlank() || _state.value.sharedPending) {
                if (_state.value.sharedDraft != body) {
                    change { copy(sharedMessage = "前の共有メモを表示しています。今回の共有内容で上書きしていません。") }
                }
                return@withLock
            }
            change { copy(sharedDraft = body, sharedMessage = null) }
            try {
                persistShared(CaptureDraft(body))
            } catch (_: IOException) {
                change { copy(sharedMessage = "端末に保存できませんでした。本文は画面に残しています。") }
            }
        }
    }
}

internal fun MoteViewModel.openShared() {
    if (_state.value.busy || _state.value.sharedDraft.isBlank()) return
    returnFromShare = false
    change { copy(sharedVisible = true) }
}

internal fun MoteViewModel.setSharedDraft(body: String) {
    val state = _state.value
    if (!state.sharedVisible || !state.sharedAvailable || state.sharedPending || state.busy || body.length > MAX_DRAFT_CHARS) return
    change { copy(sharedDraft = body, sharedMessage = null) }
    if (shareWriter?.isActive == true) return
    shareWriter = viewModelScope.launch {
        shareUse.withLock {
            while (!_state.value.busy && !_state.value.sharedPending) {
                val latest = _state.value.sharedDraft
                if (latest == sharedOnDisk.body) break
                try {
                    persistShared(CaptureDraft(latest))
                } catch (_: IOException) {
                    change { copy(sharedMessage = "端末に下書きを保存できません。本文をコピーして退避できます。") }
                    break
                }
            }
        }
    }
}

internal fun MoteViewModel.sendShared() {
    val state = _state.value
    if (!state.sharedVisible || !state.sharedAvailable || state.sharedDraft.isBlank()) return
    mutate(onFailure = { error -> change { copy(sharedMessage = mutationFailure(error, true)) } }) { captures ->
        shareUse.withLock {
            val body = _state.value.sharedDraft
            val pending = sharedOnDisk.pending ?: captures.prepareCreate(body)
            persistShared(CaptureDraft(body, pending))
            change { copy(sharedPending = true, sharedMessage = null) }
            captures.create(pending)
            haptic(MoteHapticEvent.Saved)
            try {
                persistShared(CaptureDraft())
            } catch (_: IOException) {
                change { copy(sharedMessage = "Harmion に保存しましたが、端末の保留記録を消去できませんでした。") }
                return@withLock
            }
            closeShared(clear = true)
        }
    }
}

internal fun MoteViewModel.releaseSharedPending() {
    val current = _state.value
    if (!current.sharedVisible || !current.sharedAvailable || !current.sharedPending || current.busy) return
    change { copy(busy = true) }
    viewModelScope.launch {
        try {
            shareUse.withLock {
                persistShared(CaptureDraft(_state.value.sharedDraft))
                change { copy(sharedPending = false, sharedMessage = null) }
            }
        } catch (_: IOException) {
            change { copy(sharedMessage = "保留を解除できませんでした。") }
        } finally {
            change { copy(busy = false) }
        }
    }
}

internal fun MoteViewModel.cancelShared() {
    if (!_state.value.sharedVisible || _state.value.busy) return
    change { copy(busy = true) }
    viewModelScope.launch {
        try {
            shareUse.withLock {
                val canClear = _state.value.sharedAvailable && !_state.value.sharedPending
                if (canClear) persistShared(CaptureDraft())
                closeShared(clear = canClear)
            }
        } catch (_: IOException) {
            change { copy(sharedMessage = "端末の共有下書きを消去できませんでした。") }
        } finally {
            change { copy(busy = false) }
        }
    }
}

internal fun MoteViewModel.closeShared(clear: Boolean) {
    val returnToSender = returnFromShare
    returnFromShare = false
    change {
        copy(
            sharedVisible = false,
            sharedDraft = if (clear) "" else sharedDraft,
            sharedPending = if (clear) false else sharedPending,
            sharedMessage = null,
            sharedReturn = sharedReturn + if (returnToSender) 1 else 0,
        )
    }
}

internal suspend fun MoteViewModel.persistShared(record: CaptureDraft) {
    withContext(Dispatchers.IO) { shareJournal.write(record) }
    sharedOnDisk = record
}
