package org.harmion.mote

import android.app.Application
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.IOException
import java.time.LocalDate
import java.util.Collections
import java.util.IdentityHashMap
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
import kotlinx.coroutines.runBlocking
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
import org.harmion.sdk.PreloadedSubscription
import org.harmion.sdk.Requests

internal class MoteViewModel(application: Application) : AndroidViewModel(application) {
    internal val linkPreviews = LinkPreviews(application)
    internal val journal = CaptureJournal(application)
    internal val shareJournal = CaptureJournal(application, shared = true)
    internal val draftLoaded = CompletableDeferred<Unit>()
    internal val shareLoaded = CompletableDeferred<Unit>()
    internal val shareUse = Mutex()
    internal var shareWriter: Job? = null
    internal var sharedOnDisk = CaptureDraft()
    internal var returnFromShare = false
    internal val longJournal = LongCaptureJournal(application)
    internal val wikiCopyJournal = WikiCopyJournal(application)
    internal var wikiCopy: PendingWikiCopy? = null
    internal var resumeWikiCopyOnSnapshot = false
    internal var longRecord: LongCaptureRecord? = null
    internal var longSaveJob: Job? = null
    internal var longDraftWriter: Job? = null
    internal val sessionUse = Mutex()
    /** Serializes every write to the capture journal, including the flush on clear. */
    internal val journalUse = Mutex()
    internal val _state = MutableStateFlow(MoteUiState())
    val state: StateFlow<MoteUiState> = _state
    internal val _hapticEvents = MutableSharedFlow<MoteHapticEvent>(extraBufferCapacity = 8)
    val hapticEvents: SharedFlow<MoteHapticEvent> = _hapticEvents
    internal var connectionJob: Job? = null
    internal var connectionGeneration = 0L
    /** The session opened by the current connection generation. */
    internal var connectionSession: HarmionSession? = null
    /** Sessions already closed by [closeConnectionSession]; guarded by [sessionUse]. */
    internal val closedConnectionSessions: MutableSet<HarmionSession> =
        Collections.newSetFromMap(IdentityHashMap())
    internal var autoReconnectJob: Job? = null
    internal var appForeground = false
    internal var lastConnectionMessage: String? = null
    internal var draftWriter: Job? = null
    internal var repository: CaptureRepository? = null
    internal var draftOnDisk: CaptureDraft? = null
    internal var syncPollJob: Job? = null
    internal var settingsJob: Job? = null
    /** Creates committed locally, oldest first, keyed by the row ID shown for each. */
    internal val queue = LinkedHashMap<String, QueuedCapture>()
    internal var senderJob: Job? = null
    internal var editBackupDraft: String? = null
    internal var editBackupReplyTo: String? = null
    internal var editCapture: Capture? = null
    internal var noticeSequence = 0L
    internal var searchJob: Job? = null
    internal var searchSnoozeJob: Job? = null
    internal var searchGeneration = 0L
    internal var requestedSearchQuery = ""
    internal var searchView = ArchiveView.Inbox
    internal var searchPinnedOnly = false
    /** Identity of the preloaded SDK cache; compared with the bound node. */
    internal var cachedIdentity: AuthorizationIdentity? = null
    /** Opened cache handle handed to the first live subscription. */
    internal var preloadedCache: PreloadedSubscription? = null
    /** Ephemeral verification result for each pending queue key. */
    internal val pendingChecks = mutableMapOf<String, PendingCheck>()

    init {
        // Connection failures are the only signal that can wake the retry loop. Saves and
        // other writes never trigger it.
        viewModelScope.launch {
            _state.map { it.connection }.distinctUntilChanged().collect { connection ->
                if (AutoReconnectPolicy.shouldAttempt(connection)) scheduleAutoReconnect()
            }
        }
        viewModelScope.launch {
            // Restore the SDK's last complete snapshot first so a cold start does not
            // flash the connection screen. Keep its cache handle for the first live
            // subscription instead of reopening the same file.
            try {
                val saved =
                    withContext(NonCancellable + Dispatchers.IO) {
                        Harmion.openSaved(application, captureCondition())
                    }
                if (!isActive) {
                    saved?.close()
                    throw CancellationException()
                }
                if (saved != null) {
                    preloadedCache = saved
                    cachedIdentity = saved.identity
                    change {
                        copy(
                            captures = captureItems(saved.items),
                            cacheLoaded = true,
                            cacheSavedAtMicros = saved.savedAtMicros,
                        )
                    }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                // A corrupt or unreadable cache is best effort; the node snapshot still wins.
            } catch (_: LinkageError) {
                // The native bridge is checked again when the session connects.
            }
            connect()
        }
        viewModelScope.launch {
            try {
                val draft = withContext(Dispatchers.IO) { journal.load() }
                draftOnDisk = draft
                val now = System.currentTimeMillis() * 1_000L
                val restored = restorePendingQueue(draft.pendings, draft, now)
                queue.clear()
                queue.putAll(restored)
                change {
                    copy(
                        draft = draft.body, photoId = draft.photoId,
                        pending = queue.isNotEmpty(),
                        sending = pendingRows(),
                        draftAvailable = true,
                        replyTo = draft.replyTo,
                    )
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: IOException) {
                // Do not overwrite a journal we could not recover.
                change { copy(message = "端末の下書きを読み込めないため入力を停止しました。") }
            } finally {
                draftLoaded.complete(Unit)
            }
            if (_state.value.connection == MoteConnection.Ready) drainQueue()
        }
        viewModelScope.launch {
            try {
                longRecord = withContext(Dispatchers.IO) { longJournal.load() }
                change { copy(longCaptureAvailable = true, longCapture = longRecord?.toUi()) }
            } catch (error: CancellationException) {
                throw error
            } catch (_: IOException) {
                change { copy(longCaptureStorageFailed = true) }
            }
        }
        viewModelScope.launch {
            try {
                sharedOnDisk = withContext(Dispatchers.IO) { shareJournal.load() }
                change { copy(sharedAvailable = true, sharedDraft = sharedOnDisk.body, sharedPending = sharedOnDisk.pending != null) }
            } catch (error: CancellationException) {
                throw error
            } catch (_: IOException) {
                change { copy(sharedMessage = "前の共有メモを読み込めないため保存を停止しています。") }
            } finally {
                shareLoaded.complete(Unit)
            }
        }
        viewModelScope.launch {
            try {
                wikiCopy = withContext(Dispatchers.IO) { wikiCopyJournal.load() }
                resumeWikiCopyOnSnapshot = wikiCopy?.let { it.batch == null } == true
                change { copy(wikiCopyAvailable = true, wikiCopyPending = wikiCopy != null) }
                if (resumeWikiCopyOnSnapshot &&
                    _state.value.connection == MoteConnection.Ready &&
                    _state.value.snapshotLoaded &&
                    _state.value.wikiCopyGranted &&
                    repository != null &&
                    !_state.value.busy
                ) {
                    resumeWikiCopyOnSnapshot = false
                    resumeWikiCopy()
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                change { copy(message = "端末の Wiki 送信記録を読み込めません。") }
            }
        }
    }

    val photos = MotePhotos(getApplication())
    suspend fun readPhoto(id: String): ByteArray? = repository?.photo(id)

    /**
     * The draft writers run in [viewModelScope], which dies with this ViewModel.
     * A draft typed just before the process goes must still reach its journal, so
     * flush each pending draft once, synchronously and non-cancellable. A frozen
     * request is already durable and must not be overwritten by the body on
     * screen.
     */
    override fun onCleared() {
        preloadedCache?.close()
        preloadedCache = null
        val state = _state.value
        val draft = journalRecord(state.draft, state.replyTo, state.photoId)
        val flushDraft = draftFlushNeeded(state.draftAvailable, draft, draftOnDisk)
        val shared = CaptureDraft(state.sharedDraft)
        val flushShared = state.sharedAvailable && !state.sharedPending && shared != sharedOnDisk
        val longToFlush =
            longRecord?.let { record ->
                state.longCapture?.draft?.takeIf { it != record.draft && record.pending == null }?.let { record to it }
            }
        if (!flushDraft && !flushShared && longToFlush == null) return
        Thread {
            try {
                runBlocking {
                    // The writers may be inside a blocking journal write; wait for
                    // them so the flush cannot race their staging file.
                    draftWriter?.cancelAndJoin()
                    shareWriter?.cancelAndJoin()
                    longDraftWriter?.cancelAndJoin()
                    withContext(NonCancellable + Dispatchers.IO) {
                        if (flushDraft) runCatching { journalUse.withLock { journal.write(draft) } }
                        if (flushShared) runCatching { shareJournal.write(shared) }
                        if (longToFlush != null) {
                            runCatching { longJournal.write(longToFlush.first.copy(draft = longToFlush.second)) }
                        }
                    }
                }
            } catch (_: Exception) {
                // Best effort; each journal keeps its last durable state.
            }
        }.start()
    }

    internal fun requestLinkPreview(url: String) {
        linkPreviews.ensure(url, viewModelScope)
    }

    internal fun change(transform: MoteUiState.() -> MoteUiState) {
        val next = _state.value.transform()
        _state.value = next.copy(longCapture = next.longCapture?.copy(
            canUseNode = next.connection == MoteConnection.Ready,
            busy = next.busy,
        ))
    }

    internal fun haptic(event: MoteHapticEvent) {
        _hapticEvents.tryEmit(event)
    }

    internal fun beginWrite() {
        change { copy(writesInFlight = writesInFlight + 1) }
    }

    /** The journal record for the composer: the body on screen plus every unconfirmed create. */
    internal fun pendingRows(): List<PendingRowUi> =
        queue.values.map { entry ->
            PendingRowUi(
                key = entry.key,
                row = entry.row,
                state = entry.pending.state,
                check = pendingChecks[entry.key] ?: PendingCheck.Idle,
            )
        }

    internal fun journalRecord(
        body: String,
        replyTo: String? = null,
        photoId: String? = null,
    ): CaptureDraft = journalRecord(body, replyTo, photoId, queue.values)

    internal fun journalRecord(
        body: String,
        replyTo: String?,
        photoId: String?,
        entries: Collection<QueuedCapture>,
    ): CaptureDraft = CaptureDraft(body, entries.map { it.pending }, replyTo, photoId)

    /** Rebuilds the visible rows from the queue. The composer is never part of this. */
    internal fun syncQueue() {
        pendingChecks.keys.retainAll(queue.keys)
        change { copy(pending = queue.isNotEmpty(), sending = pendingRows()) }
    }

    /** Commits one create locally and shows its row ahead of the node's receipt. */
    internal fun enqueue(pending: PendingCapture, draft: CaptureDraft): String {
        val row = pendingCaptureRow(pending, draft, System.currentTimeMillis() * 1_000L)
        val used = queue.keys.toMutableSet()
        val key = uniquePendingKey(row.id, used)
        queue[key] = QueuedCapture(key, pending, row)
        syncQueue()
        return key
    }

    internal fun dequeue(rowId: String) {
        queue.remove(rowId)
        syncQueue()
    }

    internal fun endWrite() {
        change { copy(writesInFlight = (writesInFlight - 1).coerceAtLeast(0)) }
    }

    /** Adds or replaces the rows this device projects ahead of the node's echo. */
    internal fun preview(transform: CapturePreviews.() -> CapturePreviews) {
        change { copy(previews = previews.transform()) }
    }

    /** Removes one preview unless a newer write already replaced it. */
    internal fun clearPreview(captureId: String, sequence: Long) {
        change {
            if (previews.archive[captureId]?.sequence != sequence) return@change this
            copy(previews = previews.copy(archive = previews.archive - captureId))
        }
    }
}
