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

internal fun MoteViewModel.copyToWiki(selected: List<Capture>, date: LocalDate) {
    val state = _state.value
    if (!state.wikiCopyAvailable || !state.wikiCopyGranted || wikiCopy != null || selected.isEmpty()) return
    val now = System.currentTimeMillis() * 1_000L
    if (selected.any { !it.canCopyToWiki(now) || it.id in state.previews.ids }) return
    runWikiCopy(freshBatch = true) { captures ->
        captures.prepareWikiCopy(selected, date, _state.value.settings).also { persistWikiCopy(it) }
    }
}

/** Refreshes `harmion-settings` for the current Ready connection. */
internal fun MoteViewModel.refreshWikiSettings() {
    val captures = repository ?: return
    refreshWikiSettingsFrom(captures)
}

/** Refreshes `harmion-settings` without disturbing the capture list or transfer state. */
internal fun MoteViewModel.refreshWikiSettingsFrom(captures: CaptureRepository) {
    if (repository !== captures || _state.value.connection != MoteConnection.Ready) return
    settingsJob?.cancel()
    settingsJob =
        viewModelScope.launch {
            val resolved = captures.readSettings()
            if (repository === captures && _state.value.connection == MoteConnection.Ready) {
                change { copy(settings = resolved) }
            }
        }
}

internal fun MoteViewModel.resumeWikiCopy() {
    if (!_state.value.wikiCopyGranted) return
    val pending = wikiCopy ?: return
    runWikiCopy { pending }
}

internal fun MoteViewModel.runWikiCopy(
    freshBatch: Boolean = false,
    prepare: suspend (CaptureRepository) -> PendingWikiCopy,
) {
    mutate(
        onBegin = { change { copy(wikiCopyBusy = true) } },
        onFinished = { change { copy(wikiCopyBusy = false) } },
        onFailure = { error ->
            val message = when ((error as? HarmionException)?.code) {
                "pending_authorization_changed" -> "送信時と承認先が異なるため、Wiki への送信を再開できません。"
                "batch_unsupported" -> "Wiki へ送るにはノードを更新してください。"
                "http_409" -> "選んだメモが競合しています。最新状態を確認してください。"
                "capture_too_large", "http_413", "invalid_request" -> "選んだメモが長すぎます。件数を減らしてください。"
                "capture_changed", "http_404", "http_410" -> "選んだメモの最新状態を確認してください。"
                "http_403" -> "Wiki への送信に必要な Harmion の権限がありません。"
                else -> "Wiki への送信を完了できませんでした。"
            }
            change { copy(message = message) }
        },
    ) { captures ->
        val skipped =
            finishWikiCopy(
                prepare(captures),
                captures,
                freshBatch = freshBatch,
                persist = ::persistWikiCopy,
            )
        haptic(MoteHapticEvent.Saved)
        change { copy(message = if (skipped == 0) "Wiki に送りました。" else "Wiki に送りました。変更された${skipped}件はアーカイブしていません。") }
    }
}

internal suspend fun MoteViewModel.persistWikiCopy(pending: PendingWikiCopy?) {
    withContext(Dispatchers.IO) { wikiCopyJournal.write(pending) }
    wikiCopy = pending
    change { copy(wikiCopyPending = pending != null) }
}
