package org.harmion.mote

import android.app.Application
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.IOException
import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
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
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.Requests
import org.harmion.sdk.ResolvedSettings

internal const val WATCHDOG_TIMEOUT_MILLIS = 35_000L
internal const val PREVIOUS_CONNECTION_JOIN_MILLIS = 1_500L
internal val MOTE_READ_KINDS = listOf(CAPTURE_KIND, "attachment", HARMION_SETTINGS_KIND)
internal val MOTE_WRITE_KINDS = listOf(CAPTURE_KIND, "attachment", CAPTURE_COPY_KIND)

/**
 * Arms a single timeout for the live subscription's first confirmation. Every
 * subscription event that proves the node answered cancels it.
 */
internal class MoteWatchdog(
    private val timeoutMillis: Long = WATCHDOG_TIMEOUT_MILLIS,
    private val wait: suspend (Long) -> Unit = { delay(it) },
    private val onTimeout: suspend () -> Unit,
) {
    private var job: Job? = null

    fun arm(scope: CoroutineScope) {
        cancel()
        job =
            scope.launch {
                wait(timeoutMillis)
                onTimeout()
            }
    }

    fun cancel() {
        job?.cancel()
        job = null
    }
}

/**
 * Applies a disk snapshot to the current list. Once a live snapshot has been
 * shown, a reconnect must reconcile the contents to the disk baseline without
 * dropping the Ready connection state or flashing the cached presentation.
 */
internal fun reconcileSavedCaptures(
    state: MoteUiState,
    snapshot: CaptureSnapshot.Saved,
): MoteUiState {
    val items = snapshot.items
    if (!state.snapshotLoaded) {
        return state.copy(
            captures = items,
            cacheLoaded = true,
            cacheSavedAtMicros = snapshot.savedAtMicros,
            previews = state.previews.reconcile(items),
        )
    }
    val incomingIds = items.mapTo(HashSet(items.size)) { it.id }
    val removed = state.captures.mapNotNull { capture -> capture.id.takeUnless { it in incomingIds } }
    val updated = applyCaptureChanges(state.captures, items, removed)
    if (updated === state.captures) return state
    return state.copy(
        captures = updated,
        previews = state.previews.reconcile(items, removed),
    )
}

/** The next state for a differential event, or null when it changes nothing visible. */
internal fun applyCaptureChangedState(
    state: MoteUiState,
    snapshot: CaptureSnapshot.Changed,
): MoteUiState? {
    val updated = applyCaptureChanges(state.captures, snapshot.upserted, snapshot.removedIds)
    if (updated === state.captures && state.connection == MoteConnection.Ready) return null
    return state.copy(
        connection = MoteConnection.Ready,
        captures = updated,
        snapshotLoaded = true,
        cacheLoaded = false,
        cacheSavedAtMicros = snapshot.savedAtMicros,
        previews = state.previews.reconcile(snapshot.upserted, snapshot.removedIds),
    )
}

/**
 * Disarms the watchdog before deciding whether the event is a no-op, so an
 * unchanged Changed event can still early-return without leaving a stale
 * timeout that later marks a healthy connection Unavailable.
 */
internal fun handleCaptureChanged(
    state: MoteUiState,
    snapshot: CaptureSnapshot.Changed,
    watchdog: MoteWatchdog?,
): MoteUiState? {
    watchdog?.cancel()
    return applyCaptureChangedState(state, snapshot)
}

internal fun MoteViewModel.onAppForeground() {
    if (appForeground) return
    appForeground = true
    scheduleAutoReconnect()
}

internal fun MoteViewModel.onAppBackground() {
    appForeground = false
    val next =
        MoteAppLifecycle.background(
            connection = _state.value.connection,
            cancelAutoReconnect = { cancelAutoReconnect() },
            cancelConnection = { connectionJob?.cancel() },
            cancelSyncPoll = {
                syncPollJob?.cancel()
                syncPollJob = null
            },
        )
    if (next != _state.value.connection) {
        // Returning to the foreground reopens this through the bounded
        // reconnect policy; cached captures stay visible meanwhile.
        updateConnection(next, preserveTransient = true)
    }
}

internal fun MoteViewModel.connect() = startConnection(approve = false)

internal fun MoteViewModel.authorize() {
    cancelAutoReconnect()
    startConnection(approve = true)
}

internal fun MoteViewModel.reconnect() {
    cancelAutoReconnect()
    startConnection(approve = false, force = true)
}

internal fun MoteViewModel.retryAuthorization() {
    cancelAutoReconnect()
    startConnection(approve = true, force = true)
}

private suspend fun MoteViewModel.registerConnectionSession(session: HarmionSession) {
    withContext(NonCancellable) {
        sessionUse.withLock { connectionSession = session }
    }
}

/** Closes one opened session exactly once, releasing its native handle. */
internal suspend fun MoteViewModel.closeConnectionSession(session: HarmionSession) {
    withContext(NonCancellable) {
        sessionUse.withLock {
            if (!closedConnectionSessions.add(session)) return@withLock
            if (connectionSession === session) connectionSession = null
            runCatching { withContext(Dispatchers.IO) { session.close() } }
        }
    }
}

internal fun MoteViewModel.startConnection(approve: Boolean, force: Boolean = false, quiet: Boolean = false) {
    val current = _state.value
    if (current.wikiCopyBusy) return
    if (!force && (current.busy || (approve && current.connection != MoteConnection.NeedsApproval))) return
    if (force && current.busy) change { copy(writesInFlight = 0) }
    if (approve) {
        // A new approval may identify a different principal. Do not keep the
        // previous principal's reads visible while the new scope is fetched.
        clearCachedReads()
    }
    val previous = connectionJob
    val generation = ++connectionGeneration
    if (!quiet && current.draftAvailable && current.wikiCopyAvailable) change { copy(message = null) }
    updateConnection(
        if (approve) MoteConnection.Approving else MoteConnection.Loading,
        preserveTransient = quiet,
    )
    connectionJob = viewModelScope.launch {
        val previousSession = connectionSession
        if (previous != null) {
            previous.cancel()
            val joined =
                withTimeoutOrNull(PREVIOUS_CONNECTION_JOIN_MILLIS) { previous.join() } != null
            if (!joined) {
                // A cancelled native long-poll may not return promptly. Close
                // the old session directly so its handle and refresh grant are
                // released before a fresh session is opened (H-3).
                previousSession?.let { closeConnectionSession(it) }
                withTimeoutOrNull(PREVIOUS_CONNECTION_JOIN_MILLIS) { previous.join() }
            }
        }
        // A superseded generation may have left its session registered.
        connectionSession?.let { closeConnectionSession(it) }
        if (generation != connectionGeneration) return@launch
        val self = coroutineContext[Job]
        val connectionScope = this
        var opened: HarmionSession? = null
        var bound: CaptureRepository? = null
        var watchdog: MoteWatchdog? = null
        var phaseWatchdog: Job? = null
        fun armWatchdog() {
            // A resumed list can take 20 seconds to receive an idle reply.
            val controller =
                watchdog ?: MoteWatchdog(
                    onTimeout = {
                        if (generation == connectionGeneration) {
                            updateConnection(
                                MoteConnection.Unavailable,
                                "Harmion から一覧を取得できませんでした。",
                                preserveTransient = quiet,
                            )
                            self?.cancel()
                        }
                    },
                ).also { watchdog = it }
            controller.arm(connectionScope)
        }
        try {
            phaseWatchdog = launch {
                var loading = 0L
                var approving = 0L
                while (isActive) {
                    delay(500)
                    when (_state.value.connection) {
                        MoteConnection.Ready,
                        MoteConnection.NeedsApproval,
                        MoteConnection.Unavailable,
                        MoteConnection.Failed -> return@launch
                        MoteConnection.Loading -> {
                            approving = 0L
                            loading += 500
                            if (loading >= 35_000L) {
                                if (generation == connectionGeneration) {
                                    updateConnection(
                                        MoteConnection.Unavailable,
                                        "Harmion に接続できませんでした。",
                                        preserveTransient = quiet,
                                    )
                                    self?.cancel()
                                }
                                return@launch
                            }
                        }
                        MoteConnection.Approving -> {
                            loading = 0L
                            approving += 500
                            if (approving >= 12 * 60_000L) {
                                if (generation == connectionGeneration) {
                                    updateConnection(
                                        MoteConnection.NeedsApproval,
                                        "承認の待ち時間が終了しました。",
                                        preserveTransient = quiet,
                                    )
                                    self?.cancel()
                                }
                                return@launch
                            }
                        }
                    }
                }
            }
            val session = withTimeout(8_000L) { Harmion.connect(getApplication()).also { opened = it } }
            if (generation != connectionGeneration) return@launch
            registerConnectionSession(session)
            // The preloaded file may belong to a node this app no longer
            // targets. Compare the local node identity before trusting it.
            cachedIdentity?.let { saved ->
                val status = try {
                    withContext(Dispatchers.IO) { session.status() }
                } catch (error: CancellationException) {
                    throw error
                } catch (_: Exception) {
                    null
                }
                if (status != null &&
                    status.running &&
                    status.clusterId.isNotBlank() &&
                    status.nodeId.isNotBlank() &&
                    (status.clusterId != saved.clusterId || status.nodeId != saved.nodeId)
                ) {
                    clearCachedReads()
                }
            }
            if (approve) {
                session.authorize(
                    AuthorizationRequest(
                        read = Filter.Kinds(MOTE_READ_KINDS),
                        write = Filter.Kinds(MOTE_WRITE_KINDS),
                    ),
                    "Mote",
                )
                updateConnection(MoteConnection.Loading, preserveTransient = quiet)
            }
            val identity = session.authorizationIdentity()
            val wikiCopyGranted = session.hasWriteGrantForKind(CAPTURE_COPY_KIND, identity)
            cachedIdentity?.let { saved ->
                if (saved != identity) clearCachedReads()
            }
            val preloaded = preloadedCache
            preloadedCache = null
            val captures = CaptureRepository(session, identity, sessionUse, preloaded)
            bound = captures
            if (generation != connectionGeneration) return@launch
            repository = captures
            change { copy(wikiCopyGranted = wikiCopyGranted) }
            updateConnection(MoteConnection.Ready, preserveTransient = quiet)
            refreshWikiSettingsFrom(captures)
            refreshSearch()
            startSyncPolling(captures)
            armWatchdog()
            captures.observe().retryWhen { failure, attempt ->
                val retryable = (failure as? HarmionException)?.code in setOf("transport", "timeout", "reauthorize")
                if (appForeground && generation == connectionGeneration && retryable && attempt < 2L) {
                    // Reopen only the read subscription. Outstanding saves are never replayed here.
                    delay(650)
                    true
                } else false
            }.collect { snapshot ->
                if (generation != connectionGeneration) return@collect
                when (snapshot) {
                    CaptureSnapshot.Unavailable -> if (!_state.value.snapshotLoaded) {
                        cachedIdentity = null
                        change {
                            copy(
                                captures = emptyList(),
                                cacheLoaded = false,
                                cacheSavedAtMicros = null,
                            )
                        }
                    }
                    // A flow restart replays the disk snapshot, which can hold a
                    // change committed after the UI became live but before the
                    // previous subscription delivered it. Reconcile its contents
                    // without dropping the Ready state or flashing the cache UI.
                    is CaptureSnapshot.Saved -> {
                        val next = reconcileSavedCaptures(_state.value, snapshot)
                        if (next != _state.value) {
                            change { reconcileSavedCaptures(this, snapshot) }
                        }
                    }
                    CaptureSnapshot.Refetching -> {
                        armWatchdog()
                        change {
                            copy(
                                cacheLoaded = cacheLoaded || snapshotLoaded,
                            )
                        }
                    }
                    is CaptureSnapshot.Ready -> {
                        watchdog?.cancel()
                        watchdog = null
                        change {
                            copy(
                                connection = MoteConnection.Ready,
                                captures = snapshot.items,
                                snapshotLoaded = true,
                                cacheLoaded = false,
                                cacheSavedAtMicros = snapshot.savedAtMicros,
                                previews = previews.reconcile(snapshot.items),
                                message = message.takeUnless { it == lastConnectionMessage },
                            )
                        }
                        lastConnectionMessage = null
                        refreshSearch()
                        refreshWikiSettingsFrom(captures)
                        // A create committed while the session was down goes out as soon as it is back.
                        drainQueue()
                        if (resumeWikiCopyOnSnapshot && wikiCopyGranted && !_state.value.busy) {
                            resumeWikiCopyOnSnapshot = false
                            resumeWikiCopy()
                        }
                    }
                    is CaptureSnapshot.Changed -> {
                        val next = handleCaptureChanged(_state.value, snapshot, watchdog)
                        watchdog = null
                        if (next == null) {
                            return@collect
                        }
                        change {
                            val updated = applyCaptureChangedState(this, snapshot) ?: return@change this
                            updated.copy(
                                message = message.takeUnless { it == lastConnectionMessage },
                            )
                        }
                        lastConnectionMessage = null
                        refreshSearch()
                        refreshWikiSettingsFrom(captures)
                        drainQueue()
                        if (resumeWikiCopyOnSnapshot && wikiCopyGranted && !_state.value.busy) {
                            resumeWikiCopyOnSnapshot = false
                            resumeWikiCopy()
                        }
                    }
                }
            }
            if (generation == connectionGeneration) {
                updateConnection(
                    MoteConnection.Failed,
                    "Harmion との接続が終了しました。",
                    preserveTransient = quiet,
                )
            }
        } catch (_: TimeoutCancellationException) {
            if (generation == connectionGeneration) {
                updateConnection(
                    MoteConnection.Unavailable,
                    "Harmion に接続できませんでした。",
                    preserveTransient = quiet,
                )
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            if (generation == connectionGeneration) {
                val (connection, reason) = connectionFailure(error)
                updateConnection(connection, reason, preserveTransient = quiet)
            }
        } catch (_: LinkageError) {
            if (generation == connectionGeneration) {
                updateConnection(
                    MoteConnection.Failed,
                    "この端末で Harmion を起動できませんでした。",
                    preserveTransient = quiet,
                )
            }
        } finally {
            phaseWatchdog?.cancel()
            watchdog?.cancel()
            bound?.closePreloaded()
            if (bound != null && repository === bound) repository = null
            if (generation == connectionGeneration) {
                syncPollJob?.cancel()
                syncPollJob = null
            }
            opened?.let { closeConnectionSession(it) }
        }
    }
}

/**
 * Cached captures intentionally survive reconnect attempts; mutations stay disabled until
 * Ready. A quiet reconnect only moves the connection state: it leaves the archive undo,
 * the optimistic archive projections, and the current message alone so an automatic
 * retry does not erase something the user is still looking at.
 */
internal fun MoteViewModel.clearCachedReads() {
    cachedIdentity = null
    settingsJob?.cancel()
    settingsJob = null
    preloadedCache?.close()
    preloadedCache = null
    pendingChecks.clear()
    // The previous principal's reservations must not fire after switching.
    MoteSnoozes.reset(getApplication())
    cancelSearch()
    change {
        copy(
            captures = emptyList(),
            snapshotLoaded = false,
            cacheLoaded = false,
            cacheSavedAtMicros = null,
            previews = CapturePreviews(),
            settings = ResolvedSettings(),
            sending = pendingRows(),
            search = MoteSearchUi(query = requestedSearchQuery),
        )
    }
}

internal fun MoteViewModel.updateConnection(
    connection: MoteConnection,
    reason: String? = null,
    preserveTransient: Boolean = false,
) {
    if (!preserveTransient && reason != null) lastConnectionMessage = reason
    // Reauthorization or a different node/cluster is known to be required. The
    // stored copy may belong to the previous principal, so stop displaying it.
    val clearReads = connection == MoteConnection.NeedsApproval
    if (clearReads) {
        cachedIdentity = null
        preloadedCache?.close()
        preloadedCache = null
        pendingChecks.clear()
        MoteSnoozes.reset(getApplication())
    }
    if (connection != MoteConnection.Ready) cancelSearch()
    change {
        copy(
            connection = connection,
            captures = if (clearReads) emptyList() else captures,
            snapshotLoaded = if (clearReads) false else snapshotLoaded,
            cacheLoaded = if (clearReads) false else cacheLoaded,
            cacheSavedAtMicros = if (clearReads) null else cacheSavedAtMicros,
            settings = if (clearReads) ResolvedSettings() else settings,
            archiveNotice = if (preserveTransient) archiveNotice else null,
            previews = if (preserveTransient) previews else CapturePreviews(),
            sending = pendingRows(),
            message = if (preserveTransient) message else reason ?: message,
            sync = if (connection == MoteConnection.Ready) sync else sync.copy(inFlight = false, retrying = 0),
            syncRequestBusy = if (connection == MoteConnection.Ready) syncRequestBusy else false,
            search = if (connection == MoteConnection.Ready) search else search.copy(
                hits = emptyList(),
                loading = false,
                failure = null,
            ),
        )
    }
}

internal fun MoteViewModel.cancelAutoReconnect() {
    autoReconnectJob?.cancel()
    autoReconnectJob = null
}

/**
 * Reconnect only, never resend. This runs while the app is foreground, stops for the
 * owner-approval state, and gives up after a small number of bounded attempts.
 */
internal fun MoteViewModel.scheduleAutoReconnect() {
    if (!appForeground) return
    if (autoReconnectJob?.isActive == true) return
    if (!AutoReconnectPolicy.shouldAttempt(_state.value.connection)) return
    autoReconnectJob = viewModelScope.launch {
        val self = coroutineContext[Job]
        var attemptJob: Job? = null
        try {
            delay(AutoReconnectPolicy.SettleMillis)
            var attempt = 0
            while (isActive && appForeground && attempt < AutoReconnectPolicy.MaxAttempts) {
                if (_state.value.busy) _state.first { !it.busy }
                if (!appForeground) return@launch
                if (!AutoReconnectPolicy.shouldAttempt(_state.value.connection)) return@launch
                if (attempt > 0) delay(AutoReconnectPolicy.RetryDelayMillis)
                if (!appForeground) return@launch
                if (!AutoReconnectPolicy.shouldAttempt(_state.value.connection)) return@launch
                attempt++
                startConnection(approve = false, quiet = true)
                attemptJob = connectionJob
                val outcome = withTimeoutOrNull(AutoReconnectPolicy.AttemptTimeoutMillis) {
                    _state.first { AutoReconnectPolicy.isTerminal(it.connection) }
                }?.connection
                if (outcome == null) {
                    // A stuck connect is cancelled so the next attempt, or the manual
                    // reconnect, is not queued behind it.
                    val job = attemptJob
                    if (job != null && connectionJob === job) {
                        job.cancel()
                        if (_state.value.connection == MoteConnection.Loading) {
                            updateConnection(MoteConnection.Unavailable, preserveTransient = true)
                        }
                    }
                }
                when (outcome ?: _state.value.connection) {
                    MoteConnection.Ready, MoteConnection.NeedsApproval -> return@launch
                    else -> Unit
                }
            }
        } finally {
            if (autoReconnectJob === self) autoReconnectJob = null
            val attempt = attemptJob
            if (attempt?.isActive == true && connectionJob === attempt &&
                _state.value.connection == MoteConnection.Loading
            ) {
                attempt.cancel()
                updateConnection(MoteConnection.Unavailable, preserveTransient = true)
                if (appForeground) scheduleAutoReconnect()
            }
        }
    }
}

internal fun MoteViewModel.startSyncPolling(captures: CaptureRepository) {
    syncPollJob?.cancel()
    syncPollJob = viewModelScope.launch {
        while (isActive && appForeground && repository === captures) {
            runCatchingCancellable { captures.syncStatus() }
                .onSuccess { status -> change { copy(sync = status.toSyncUi()) } }
            delay(5_000L)
        }
    }
}

internal fun MoteViewModel.requestSync() {
    val captures = repository ?: return
    if (_state.value.connection != MoteConnection.Ready || _state.value.syncRequestBusy) return
    change { copy(syncRequestBusy = true, message = null) }
    viewModelScope.launch {
        try {
            captures.requestSync()
            // Keep the control visibly spinning even when the node coalesces the request.
            delay(900L)
            runCatchingCancellable { captures.syncStatus() }
                .onSuccess { status -> change { copy(sync = status.toSyncUi()) } }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            change { copy(message = "同期を要求できませんでした。") }
        } finally {
            change { copy(syncRequestBusy = false) }
        }
    }
}
