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
    internal val _state = MutableStateFlow(MoteUiState())
    val state: StateFlow<MoteUiState> = _state
    internal val _hapticEvents = MutableSharedFlow<MoteHapticEvent>(extraBufferCapacity = 8)
    val hapticEvents: SharedFlow<MoteHapticEvent> = _hapticEvents
    internal var connectionJob: Job? = null
    internal var connectionGeneration = 0L
    internal var autoReconnectJob: Job? = null
    internal var appForeground = false
    internal var lastConnectionMessage: String? = null
    internal var draftWriter: Job? = null
    internal var repository: CaptureRepository? = null
    internal var draftOnDisk: CaptureDraft? = null
    internal var syncPollJob: Job? = null
    internal var frozen: PendingCapture? = null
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
            // flash the connection screen. The SDK scopes it to the stored principal.
            try {
                val saved = withContext(Dispatchers.IO) {
                    Harmion.loadSaved(application, captureCondition())?.let { cached ->
                        Triple(cached.identity, captureItems(cached.items), cached.savedAtMicros)
                    }
                }
                if (saved != null) {
                    cachedIdentity = saved.first
                    change {
                        copy(
                            captures = saved.second,
                            cacheLoaded = true,
                            cacheSavedAtMicros = saved.third,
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
            try {
                val draft = withContext(Dispatchers.IO) { journal.load() }
                frozen = draft.pending
                draftOnDisk = draft
                change {
                    copy(
                        draft = draft.body, photoId = draft.photoId,
                        pending = draft.pending != null,
                        draftAvailable = true,
                        replyTo = draft.replyTo,
                    )
                }
            } catch (_: IOException) {
                // Do not overwrite a journal we could not recover.
                change { copy(message = "端末の下書きを読み込めないため入力を停止しました。") }
            }
            draftLoaded.complete(Unit)
            try {
                longRecord = withContext(Dispatchers.IO) { longJournal.load() }
                change { copy(longCaptureAvailable = true, longCapture = longRecord?.toUi()) }
            } catch (_: IOException) {
                change { copy(longCaptureStorageFailed = true) }
            }
            try {
                sharedOnDisk = withContext(Dispatchers.IO) { shareJournal.load() }
                change { copy(sharedAvailable = true, sharedDraft = sharedOnDisk.body, sharedPending = sharedOnDisk.pending != null) }
            } catch (_: IOException) {
                change { copy(sharedMessage = "前の共有メモを読み込めないため保存を停止しています。") }
            } finally {
                shareLoaded.complete(Unit)
            }
            try {
                wikiCopy = withContext(Dispatchers.IO) { wikiCopyJournal.load() }
                resumeWikiCopyOnSnapshot = wikiCopy?.let { it.batch == null } == true
                change { copy(wikiCopyAvailable = true, wikiCopyPending = wikiCopy != null) }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                change { copy(message = "端末の Wiki 送信記録を読み込めません。") }
            }
            connect()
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
        val state = _state.value
        val draft = CaptureDraft(state.draft, replyTo = state.replyTo, photoId = state.photoId)
        val flushDraft = draftFlushNeeded(state.draftAvailable, frozen != null, draft, draftOnDisk)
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
                        if (flushDraft) runCatching { journal.write(draft) }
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
}
