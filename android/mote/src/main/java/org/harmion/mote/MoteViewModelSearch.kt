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

/** Updates the live search query and the filter it runs in. Called for every input change. */
internal fun MoteViewModel.setSearch(query: String, view: ArchiveView, pinnedOnly: Boolean) {
    requestedSearchQuery = query
    searchView = view
    searchPinnedOnly = pinnedOnly
    val trimmed = query.trim()
    if (trimmed.isEmpty() || _state.value.connection != MoteConnection.Ready || repository == null) {
        cancelSearch()
        change { copy(search = MoteSearchUi(query = query)) }
        return
    }
    startSearch(query, trimmed, view, pinnedOnly, refresh = false)
}

internal fun MoteViewModel.startSearch(
    rawQuery: String,
    trimmed: String,
    view: ArchiveView,
    pinnedOnly: Boolean,
    refresh: Boolean,
) {
    cancelSearch()
    val generation = searchGeneration
    val captures = repository
    if (captures == null || _state.value.connection != MoteConnection.Ready) {
        change {
            copy(search = if (refresh) search.copy(query = rawQuery, loading = false, failure = null) else MoteSearchUi(query = rawQuery))
        }
        return
    }
    change {
        copy(
            search = if (refresh) {
                search.copy(query = rawQuery, loading = true, failure = null)
            } else {
                MoteSearchUi(query = rawQuery, loading = true)
            },
        )
    }
    searchJob = viewModelScope.launch {
        try {
            delay(SEARCH_DEBOUNCE_MS)
            // Each page is published as it arrives: the first hits appear without waiting for
            // a broad result set to finish paging, and a write only waits for one node call.
            captures.search(trimmed, view, pinnedOnly) { page ->
                if (generation != searchGeneration || repository !== captures) return@search
                change {
                    copy(search = search.copy(query = rawQuery, hits = page, loading = true, failure = null))
                }
            }
            if (generation != searchGeneration || repository !== captures) return@launch
            change { copy(search = search.copy(query = rawQuery, loading = false, failure = null)) }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            if (generation != searchGeneration || repository !== captures) return@launch
            val code = (error as? HarmionException)?.code
            android.util.Log.w("Mote", "search failure: ${code ?: error.javaClass.simpleName}")
            if (code in connectionErrorCodes) {
                val (connection, reason) = connectionFailure(error)
                connectionJob?.cancel()
                updateConnection(connection, reason)
            } else {
                val failure = searchFailureFor(code)
                change {
                    copy(search = search.copy(query = rawQuery, hits = emptyList(), loading = false, failure = failure))
                }
            }
        }
    }
    scheduleSearchSnoozeRefresh(view)
}

/** Re-run when a snooze deadline passes so Inbox/Snoozed search membership stays current. */
internal fun MoteViewModel.scheduleSearchSnoozeRefresh(view: ArchiveView) {
    searchSnoozeJob?.cancel()
    searchSnoozeJob = null
    if (view == ArchiveView.Archived) return
    if (requestedSearchQuery.trim().isEmpty()) return
    val now = System.currentTimeMillis() * 1_000L
    val nearest = nextSnoozeDeadline(_state.value.captures, now) ?: return
    searchSnoozeJob = viewModelScope.launch {
        val waitMillis = ((nearest - now) / 1_000L).coerceAtLeast(50L) + 100L
        delay(waitMillis)
        if (requestedSearchQuery.trim().isNotEmpty()) refreshSearch()
    }
}

/** Re-runs the current search after subscription changes or a reconnect. */
internal fun MoteViewModel.refreshSearch() {
    val query = requestedSearchQuery
    val trimmed = query.trim()
    if (trimmed.isEmpty()) return
    if (_state.value.connection != MoteConnection.Ready || repository == null) return
    startSearch(query, trimmed, searchView, searchPinnedOnly, refresh = true)
}

internal fun MoteViewModel.cancelSearch() {
    searchGeneration++
    searchJob?.cancel()
    searchJob = null
    searchSnoozeJob?.cancel()
    searchSnoozeJob = null
}
