package org.harmion.mote

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.foundation.interaction.DragInteraction
import kotlinx.coroutines.launch
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.toMutableStateList
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

@Composable
internal fun MoteScreen(
    state: MoteUiState,
    previews: Map<String, LinkPreviewState>,
    onLinkPreview: (String) -> Unit,
    onDraft: (String) -> Unit,
    onSubmit: () -> Unit,
    onConnect: () -> Unit,
    onAuthorize: () -> Unit,
    onArchive: (Capture, Boolean) -> Unit,
    onPin: (Capture, Boolean) -> Unit,
    onSnooze: (Capture, Long?) -> Unit,
    onDelete: (Capture) -> Unit,
    onDeleteLongDraft: () -> Unit,
    archiveNotice: ArchiveNotice?,
    onUndoArchive: (ArchiveNotice) -> Unit,
    onDismissArchive: (ArchiveNotice) -> Unit,
    onRetryPending: (String) -> Unit,
    onCancelPending: (String) -> Unit,
    onCheckPending: (String) -> Unit,
    onAdoptPending: (String) -> Unit,
    onOpenLong: () -> Unit,
    onLeaveLong: () -> Unit,
    onLongDraft: (String) -> Unit,
    onAppendLong: () -> Unit,
    onFinishLong: () -> Unit,
    onCheckLong: () -> Unit,
    onForgetLong: () -> Unit,
    onReply: (Capture) -> Unit,
    onCancelReply: () -> Unit,
    onPushToLong: (List<String>) -> Unit,
    onCopyToWiki: (List<Capture>, LocalDate) -> Unit,
    onRefreshWikiSettings: () -> Unit,
    onResumeWikiCopy: () -> Unit,
    onBeginEdit: (Capture) -> Unit,
    onCancelEdit: () -> Unit,
    onSync: () -> Unit,
    onSearch: (String, ArchiveView, Boolean) -> Unit,
    preferences: MotePreferences,
    backdrop: MoteBackdrop,
    onOpenSettings: () -> Unit,
    openCaptureId: String? = null,
    onOpenCaptureHandled: () -> Unit = {},
) {
    val ready = state.connection == MoteConnection.Ready
    // A row write no longer freezes the screen; the row being written disables itself.
    val canMutate = ready
    val context = LocalContext.current
    val notificationPermission = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {}
    fun requestNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        ) return
        notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
    val colors = MaterialTheme.colorScheme
    val density = LocalDensity.current
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val haptics = rememberMoteHaptics(preferences.haptics)
    val homeList = rememberLazyListState()
    var followSubmission by remember { mutableStateOf(false) }
    var previousSubmission by remember { mutableStateOf<String?>(null) }
    var expandAnchor by remember { mutableStateOf<ExpandAnchor?>(null) }
    val replyFocus = remember { androidx.compose.ui.focus.FocusRequester() }
    var requestReplyFocus by remember { mutableStateOf(false) }
    var archiveView by rememberSaveable { mutableStateOf(ArchiveView.Inbox) }
    var nowMicros by remember { mutableLongStateOf(System.currentTimeMillis() * 1_000L) }
    var pinnedOnly by rememberSaveable { mutableStateOf(false) }
    var searchActive by rememberSaveable { mutableStateOf(false) }
    var searchQuery by rememberSaveable { mutableStateOf("") }
    var searchPreView by rememberSaveable { mutableStateOf(ArchiveView.Inbox) }
    var searchPrePinned by rememberSaveable { mutableStateOf(false) }
    val searchFocus = remember { FocusRequester() }
    val searchList = rememberLazyListState()
    var searchDockHeight by rememberSaveable { mutableStateOf(0) }
    var searchFieldFocused by remember { mutableStateOf(false) }
    var selectedId by rememberSaveable { mutableStateOf<String?>(null) }
    var deleteSnapshot by remember { mutableStateOf<Capture?>(null) }
    var confirmDeleteDraft by remember { mutableStateOf(false) }
    var confirmPush by remember { mutableStateOf(false) }
    var wikiSources by remember { mutableStateOf<List<Capture>?>(null) }
    var selecting by rememberSaveable { mutableStateOf(false) }
    val selectedIds = rememberSaveable(
        saver = listSaver(save = { it.toList() }, restore = { it.toMutableStateList() }),
    ) { mutableStateListOf<String>() }
    val expandedIds = rememberSaveable(
        saver = listSaver(save = { it.toList() }, restore = { it.toMutableStateList() }),
    ) { mutableStateListOf<String>() }
    var highlightId by remember { mutableStateOf<String?>(null) }
    var menuTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var snoozeTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingReplyJumpId by remember { mutableStateOf<String?>(null) }
    var replyScroll by remember { mutableStateOf<ReplyScroll?>(null) }
    var replyJumpSequence by remember { mutableLongStateOf(0L) }
    // Home and detail keep separate insets. Sharing them made the timeline use the detail
    // dock's height for its first frame when returning. Save them so a top-level round trip
    // (settings) does not fall back to the 76/164 defaults either.
    var detailHeaderHeight by rememberSaveable { mutableStateOf(0) }
    var homeDockHeight by rememberSaveable { mutableStateOf(0) }
    var homeDockExpandedHeight by rememberSaveable { mutableStateOf(0) }
    var detailDockHeight by rememberSaveable { mutableStateOf(0) }
    val allCaptures = state.captures
    val localLongId = state.longCapture?.captureId
    // The timeline projection, filtering, sorting and ID map are derived on
    // Dispatchers.Default so a full page of captures never runs on the main
    // thread during composition (M-1).
    val timeline by
        produceState(
            initialValue = TimelineDerivation(emptyList(), emptyMap()),
            allCaptures,
            state.sending,
            archiveView,
            pinnedOnly,
            nowMicros,
            state.previews,
            localLongId,
        ) {
            value =
                withContext(Dispatchers.Default) {
                    deriveTimeline(
                        captures = allCaptures,
                        sending = state.sending,
                        previews = state.previews,
                        archiveView = archiveView,
                        pinnedOnly = pinnedOnly,
                        nowMicros = nowMicros,
                        localLongId = localLongId,
                    )
                }
        }
    val byId = timeline.byId
    val filtered = timeline.entries
    val selected = selectedId?.let(byId::get)
    val menuCapture = menuTargetId?.let(byId::get)
    val snoozeTarget = snoozeTargetId?.let(byId::get)
    val deleteTarget = deleteSnapshot?.takeIf { target -> allCaptures.any { it.id == target.id } }
    val replyTarget = state.replyTo?.let(byId::get)
    val pushableIds = selectedIds.filter { id ->
        byId[id]?.let { !it.isLong && it.body.isNotBlank() } == true
    }
    val wikiSelection = selectedIds.mapNotNull(byId::get)
    val canCopyToWiki = canMutate && state.snapshotLoaded && !state.cacheLoaded &&
        state.wikiCopyAvailable && !state.wikiCopyPending &&
        wikiSelection.isNotEmpty() && wikiSelection.size == selectedIds.size &&
        wikiSelection.all { it.canCopyToWiki(nowMicros) && it.id !in state.previews.ids }
    val imeVisible = WindowInsets.isImeVisible
    var pendingLongOpen by remember { mutableStateOf(false) }
    val timeOf: (Capture) -> Long? = remember(archiveView, nowMicros) {
        { capture -> capture.displayTime(archiveView, nowMicros) }
    }
    val headerVisible = selected == null
    val safeTop = WindowInsets.safeDrawing.only(WindowInsetsSides.Top).asPaddingValues().calculateTopPadding()
    val homeTopPadding = safeTop + (if (searchActive) 62.dp else 54.dp) + 4.dp
    val homeDockInset = when {
        imeVisible -> homeDockHeight
        homeDockExpandedHeight != 0 -> homeDockExpandedHeight
        else -> homeDockHeight
    }
    val normalDockPadding = with(density) { (if (homeDockInset == 0) 164.dp else homeDockInset.toDp()) + 6.dp }
    val searchDockPadding = with(density) { (if (searchDockHeight == 0) 60.dp else searchDockHeight.toDp()) + 6.dp }
    val selectionDockPadding = with(density) {
        (if (homeDockExpandedHeight == 0) 164.dp else homeDockExpandedHeight.toDp()) + 6.dp
    }
    val homeDockPadding = when {
        searchActive && selecting -> selectionDockPadding
        searchActive -> searchDockPadding
        else -> normalDockPadding
    }
    val detailTopPadding = with(density) { (if (detailHeaderHeight == 0) 76.dp else detailHeaderHeight.toDp()) + 4.dp }
    val detailDockPadding = with(density) { (if (detailDockHeight == 0) 112.dp else detailDockHeight.toDp()) + 6.dp }
    val topPadding = if (selected == null) homeTopPadding else detailTopPadding
    val dockPadding = if (selected == null) homeDockPadding else detailDockPadding
    val latestFiltered by rememberUpdatedState(filtered)
    val latestArchiveView by rememberUpdatedState(archiveView)
    val latestNowMicros by rememberUpdatedState(nowMicros)
    val currentTopPadding by rememberUpdatedState(topPadding)
    val currentDockPadding by rememberUpdatedState(dockPadding)

    LaunchedEffect(state.captures, nowMicros) {
        // Only a future snooze needs the clock to tick; without one the
        // derivation stays valid and no periodic work runs (M-1).
        val nearest = state.captures.asSequence()
            .filter { it.isSnoozed(nowMicros) }
            .mapNotNull { it.snoozedUntilMicros }
            .minOrNull()
            ?: return@LaunchedEffect
        val waitMillis = ((nearest - nowMicros) / 1_000L).coerceIn(250L, 30_000L)
        delay(waitMillis)
        nowMicros = System.currentTimeMillis() * 1_000L
    }
    LaunchedEffect(openCaptureId, byId, state.snapshotLoaded, state.cacheLoaded) {
        val id = openCaptureId ?: return@LaunchedEffect
        val target = byId[id]
        if (target != null) {
            archiveView = when {
                target.archived -> ArchiveView.Archived
                target.isSnoozed(nowMicros) -> ArchiveView.Snoozed
                else -> ArchiveView.Inbox
            }
            if (pinnedOnly && !target.pinned) pinnedOnly = false
            selectedId = id
            onOpenCaptureHandled()
        } else if (state.snapshotLoaded || state.cacheLoaded) {
            onOpenCaptureHandled()
        }
    }

    fun hideInput() {
        focusManager.clearFocus()
        keyboard?.hide()
    }

    fun openSearch() {
        if (searchActive) return
        selecting = false
        selectedIds.clear()
        searchPreView = archiveView
        searchPrePinned = pinnedOnly
        searchFieldFocused = false
        searchActive = true
    }

    fun closeSearch() {
        archiveView = searchPreView
        pinnedOnly = searchPrePinned
        searchQuery = ""
        searchFieldFocused = false
        searchActive = false
        hideInput()
    }

    fun dismissInput() {
        hideInput()
        if (searchActive && searchQuery.isBlank()) closeSearch()
    }

    LaunchedEffect(searchActive) {
        if (searchActive && selectedId == null) {
            withFrameNanos { }
            if (runCatching { searchFocus.requestFocus() }.isSuccess) keyboard?.show()
        }
    }
    LaunchedEffect(searchActive, archiveView, pinnedOnly) {
        if (searchActive) {
            onSearch(searchQuery, archiveView, pinnedOnly)
        } else if (state.search.query.isNotBlank()) {
            onSearch("", archiveView, pinnedOnly)
        }
    }
    LaunchedEffect(searchActive, searchQuery, archiveView, pinnedOnly) {
        if (searchActive && searchQuery.isNotBlank()) searchList.scrollToItem(0)
    }

    fun toggleExpand(id: String) {
        dismissInput()
        // Anchor the folded row by its top edge, not by whichever row happens to be first.
        val info = homeList.layoutInfo.visibleItemsInfo.firstOrNull { it.key == id }
        expandAnchor = ExpandAnchor(
            id = id,
            top = info?.offset ?: 0,
            firstIndex = homeList.firstVisibleItemIndex,
            firstOffset = homeList.firstVisibleItemScrollOffset,
        )
        if (id in expandedIds) expandedIds.remove(id) else expandedIds.add(id)
    }

    LaunchedEffect(expandedIds.toList()) {
        val anchor = expandAnchor ?: return@LaunchedEffect
        expandAnchor = null
        withFrameNanos { }
        withFrameNanos { }
        val info = homeList.layoutInfo.visibleItemsInfo.firstOrNull { it.key == anchor.id }
        if (info != null) {
            homeList.scrollBy((info.offset - anchor.top).toFloat())
        } else {
            homeList.scrollToItem(anchor.firstIndex, anchor.firstOffset)
        }
    }

    fun leaveSelection() {
        selecting = false
        selectedIds.clear()
    }

    fun enterSelection(capture: Capture) {
        dismissInput()
        selecting = true
        selectedIds.clear()
        selectedIds.add(capture.id)
    }

    fun togglePin(capture: Capture) {
        haptics.perform(if (capture.pinned) MoteHaptic.ToggleOff else MoteHaptic.ToggleOn)
        onPin(capture, !capture.pinned)
    }

    fun archiveFromControl(capture: Capture) {
        haptics.perform(MoteHaptic.Confirm)
        onArchive(capture, !capture.archived)
    }

    fun jumpToReplyTarget(target: Capture) {
        val targetView = when {
            target.archived -> ArchiveView.Archived
            target.isSnoozed(nowMicros) -> ArchiveView.Snoozed
            else -> ArchiveView.Inbox
        }
        if (archiveView != targetView) archiveView = targetView
        if (pinnedOnly && !target.pinned) pinnedOnly = false
        selectedId = null
        highlightId = null
        pendingReplyJumpId = target.id
    }

    fun beginReply(capture: Capture) {
        if (state.submitting || !state.draftAvailable) return
        onReply(capture)
        requestReplyFocus = true
    }

    SideEffect {
        if (selected == null && (state.snapshotLoaded || state.cacheLoaded)) selectedId = null
        if (deleteTarget == null) deleteSnapshot = null
    }

    LaunchedEffect(filtered) {
        val ids = filtered.mapTo(HashSet()) { it.key }
        selectedIds.retainAll { it in ids }
        if (selecting && selectedIds.isEmpty()) selecting = false
    }
    LaunchedEffect(pendingReplyJumpId, filtered, archiveView, pinnedOnly, nowMicros) {
        val id = pendingReplyJumpId ?: return@LaunchedEffect
        val target = allCaptures.firstOrNull { it.id == id }
        if (target == null) {
            pendingReplyJumpId = null
            return@LaunchedEffect
        }
        val index =
            withContext(Dispatchers.Default) {
                timelineItemIndex(
                    filtered,
                    id,
                    ZoneId.systemDefault(),
                    groupByDay = archiveView != ArchiveView.Archived,
                    timeOf = { it.displayTime(archiveView, nowMicros) },
                )
            }
        if (index == null) {
            // While a filter change settles the target may legitimately be absent. If it
            // already matches the filters, it is hidden by the local session projection;
            // drop the request instead of leaving it pending forever.
            val matchesView = when (archiveView) {
                ArchiveView.Snoozed -> target.isSnoozed(nowMicros)
                ArchiveView.Inbox -> !target.archived && !target.isSnoozed(nowMicros)
                ArchiveView.Archived -> target.archived
            }
            if (matchesView && (!pinnedOnly || target.pinned)) {
                pendingReplyJumpId = null
            }
            return@LaunchedEffect
        }
        pendingReplyJumpId = null
        replyScroll = ReplyScroll(id, ++replyJumpSequence)
    }
    LaunchedEffect(replyScroll) {
        val request = replyScroll ?: return@LaunchedEffect
        followSubmission = false
        // Let a filter change and the new list settle before measuring what is on screen.
        withFrameNanos { }
        withFrameNanos { }
        val index =
            withContext(Dispatchers.Default) {
                timelineItemIndex(
                    latestFiltered,
                    request.id,
                    ZoneId.systemDefault(),
                    groupByDay = latestArchiveView != ArchiveView.Archived,
                    timeOf = { it.displayTime(latestArchiveView, latestNowMicros) },
                )
            }
        if (index == null) {
            replyScroll = null
            return@LaunchedEffect
        }
        val viewport = homeList.layoutInfo.viewportSize.height
        val safeTop = with(density) { currentTopPadding.toPx() }.toInt()
        val safeBottom = viewport - with(density) { currentDockPadding.toPx() }.toInt()
        val margin = with(density) { 4.dp.toPx() }.toInt()
        revealListItem(homeList, index, safeTop, safeBottom, margin)
        highlightId = request.id
        replyScroll = null
    }

    LaunchedEffect(homeList) {
        homeList.interactionSource.interactions.collect { interaction ->
            if (interaction is DragInteraction.Start) followSubmission = false
        }
    }
    LaunchedEffect(state.submittedCaptureId, filtered, archiveView, pinnedOnly) {
        if (!followSubmission) return@LaunchedEffect
        if (archiveView != ArchiveView.Inbox || pinnedOnly) {
            followSubmission = false
            return@LaunchedEffect
        }
        val submitted = state.submittedCaptureId
        if (submitted != previousSubmission && filtered.any { it.capture.id == submitted }) {
            homeList.requestScrollToItem(0)
            followSubmission = false
        }
    }

    LaunchedEffect(pendingLongOpen, imeVisible) {
        if (pendingLongOpen && !imeVisible) {
            pendingLongOpen = false
            onOpenLong()
        }
    }
    LaunchedEffect(pendingLongOpen) {
        if (!pendingLongOpen) return@LaunchedEffect
        delay(350L)
        if (pendingLongOpen) {
            pendingLongOpen = false
            onOpenLong()
        }
    }

    LaunchedEffect(highlightId) {
        val id = highlightId ?: return@LaunchedEffect
        delay(2000L)
        if (highlightId == id) highlightId = null
    }

    LaunchedEffect(state.replyTo, state.editingId, requestReplyFocus) {
        if (requestReplyFocus && (state.replyTo != null || state.editingId != null)) {
            requestReplyFocus = false
            replyFocus.requestFocus()
            keyboard?.show()
        }
    }
    val long = state.longCapture
    if (state.longCaptureVisible && long != null) {
        LongCaptureScreen(
            state = long, previews = previews, onLinkPreview = onLinkPreview,
            onLeave = onLeaveLong, onDraft = onLongDraft, onAppend = onAppendLong,
            onFinish = onFinishLong, onCheck = onCheckLong, onForget = onForgetLong,
            onDeleteDraft = onDeleteLongDraft,
            connection = state.connection, onConnect = onConnect, onAuthorize = onAuthorize,
        )
        return
    }

    // Approval is the only state that replaces the home: nothing can be read
    // or written until the request is decided. Connecting and reconnecting stay
    // on the home screen so the composer is available and the local draft can
    // still be written while the node is unreachable.
    if (blocksHomeForConnection(state.connection)) {
        Column(
            Modifier.fillMaxSize()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)),
        ) {
            val startupMessage = state.message?.takeUnless { it in quietSuccessMessages }
                ?: if (state.longCaptureStorageFailed) "端末の long capture 記録を読み込めないため、入力を停止しています。" else null
            if (startupMessage != null) {
                MessageBanner(
                    startupMessage,
                    Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    onDismiss = null,
                )
            }
            ConnectionStatus(state.connection, onAuthorize, Modifier.weight(1f))
        }
        return
    }

    val notice = archiveNotice?.takeIf { ready }
    val snackbar = remember { SnackbarHostState() }
    val undo by rememberUpdatedState(onUndoArchive)
    val dismiss by rememberUpdatedState(onDismissArchive)
    LaunchedEffect(notice?.sequence) {
        if (notice != null) {
            val result = snackbar.showSnackbar(
                message = if (notice.archived) "アーカイブしました" else "Inbox に戻しました",
                actionLabel = "元に戻す",
                withDismissAction = true,
                duration = SnackbarDuration.Long,
            )
            if (result == SnackbarResult.ActionPerformed) undo(notice) else dismiss(notice)
        }
    }

    // The dock owns the IME inset so the composer tracks one inset source while the
    // keyboard opens and closes; padding the whole screen as well made the composer
    // drop past its resting position and bounce back up on close.
    Box(Modifier.fillMaxSize().background(colors.background)) {
        Box(
            Modifier.fillMaxSize()
                .then(if (backdrop.blurSupported) Modifier.moteBackdropSource(backdrop) else Modifier)
                .background(colors.background)
                .dismissInputOnTap { dismissInput() },
        ) {
            when {
                selected != null -> {
                    BackHandler(enabled = deleteTarget == null) { selectedId = null }
                    key(selected.id) {
                        CaptureDetail(
                            selected, byId, backdrop, topPadding, dockPadding, previews, onLinkPreview,
                            onOpenReplyTarget = { target -> jumpToReplyTarget(target) },
                        )
                    }
                }
                else -> {
                    if (searchActive && searchQuery.isNotBlank()) {
                        when {
                            state.connection != MoteConnection.Ready -> {
                                val busy = state.connection == MoteConnection.Loading ||
                                    state.connection == MoteConnection.Approving
                                SearchMessage(
                                    text = if (busy) "接続しています" else "Harmion に未接続",
                                    modifier = Modifier.fillMaxSize(),
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    loading = busy,
                                    glyph = if (busy) null else MoteGlyph.Link,
                                    action = if (busy) null else {
                                        {
                                            FilledTonalButton(
                                                onClick = if (state.connection == MoteConnection.NeedsApproval) onAuthorize else onConnect,
                                            ) {
                                                Text(if (state.connection == MoteConnection.NeedsApproval) "承認をリクエスト" else "再接続")
                                            }
                                        }
                                    },
                                )
                            }
                            state.search.failure != null -> {
                                val failure = state.search.failure
                                SearchMessage(
                                    text = if (failure == SearchFailure.TooBroad) "検索語が広すぎます" else "検索できませんでした",
                                    modifier = Modifier.fillMaxSize(),
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    glyph = MoteGlyph.Alert,
                                    action = if (failure == SearchFailure.Failed) {
                                        { TextButton(onClick = { onSearch(searchQuery, archiveView, pinnedOnly) }) { Text("再試行") } }
                                    } else null,
                                )
                            }
                            state.search.loading && state.search.hits.isEmpty() -> {
                                SearchMessage(
                                    text = "検索しています",
                                    modifier = Modifier.fillMaxSize(),
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    loading = true,
                                )
                            }
                            state.search.hits.isEmpty() -> {
                                SearchMessage(
                                    text = "一致する capture はありません",
                                    modifier = Modifier.fillMaxSize(),
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    glyph = MoteGlyph.Search,
                                )
                            }
                            else -> {
                                SearchResults(
                                    hits = state.search.hits,
                                    query = searchQuery,
                                    byId = byId,
                                    previews = previews,
                                    onLinkPreview = onLinkPreview,
                                    archiveView = archiveView,
                                    capturePreviews = state.previews,
                                    listState = searchList,
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    loading = state.search.loading,
                                    timeOf = timeOf,
                                    enabled = canMutate,
                                    updating = state.previews.ids,
                                    hapticsEnabled = preferences.haptics,
                                    selecting = selecting,
                                    selectedIds = selectedIds,
                                    replyTo = state.replyTo,
                                    canReply = !state.submitting && state.draftAvailable,
                                    onSelect = { dismissInput(); selectedId = it.id },
                                    onReply = { closeSearch(); beginReply(it) },
                                    onArchive = { dismissInput(); onArchive(it, !it.archived) },
                                    onPin = { togglePin(it) },
                                    onCopy = { copyCapture(context, it.body) },
                                    onShare = { shareCapture(context, it.body) },
                                    onDelete = { deleteSnapshot = it },
                                    onEdit = { closeSearch(); requestReplyFocus = true; onBeginEdit(it) },
                                    onEnterSelection = { enterSelection(it) },
                                    onToggleSelection = {
                                        haptics.perform(MoteHaptic.Tick)
                                        if (it.id in selectedIds) selectedIds.remove(it.id) else selectedIds.add(it.id)
                                        if (selectedIds.isEmpty()) selecting = false
                                    },
                                    onOpenReplyTarget = { target -> closeSearch(); jumpToReplyTarget(target) },
                                    onMenu = { dismissInput(); menuTargetId = it.id },
                                )
                            }
                        }
                    } else if (filtered.isEmpty()) {
                        BoxWithSafeHorizontal(Modifier.fillMaxSize()) {
                            Column(
                                Modifier.align(Alignment.Center).padding(horizontal = 24.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                val waitingForFirstList = !state.snapshotLoaded && !state.cacheLoaded
                                Text(
                                    when {
                                        waitingForFirstList && ready -> "読み込み中"
                                        waitingForFirstList && state.connection == MoteConnection.Loading -> "接続しています"
                                        waitingForFirstList -> "Harmion に未接続"
                                        pinnedOnly -> "ピン留めはありません"
                                        archiveView == ArchiveView.Snoozed -> "スヌーズはありません"
                                        archiveView == ArchiveView.Archived -> "アーカイブはありません"
                                        else -> "Inbox は空です"
                                    },
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.onSurfaceVariant,
                                    textAlign = TextAlign.Center,
                                )
                                if (waitingForFirstList && (ready || state.connection == MoteConnection.Loading)) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                                }
                            }
                        }
                    } else {
                        key(archiveView, pinnedOnly) {
                            CaptureTimeline(
                                entries = filtered,
                                previews = previews,
                                onLinkPreview = onLinkPreview,
                                listState = homeList,
                                backdrop = backdrop,
                                topPadding = homeTopPadding,
                                bottomPadding = homeDockPadding,
                                groupByDay = archiveView != ArchiveView.Archived,
                                timeOf = timeOf,
                                enabled = canMutate,
                                updating = state.previews.ids,
                                hapticsEnabled = preferences.haptics,
                                selecting = selecting,
                                selectedIds = selectedIds,
                                expandedIds = expandedIds,
                                replyTo = state.replyTo,
                                byId = byId,
                                highlightId = highlightId,
                                canReply = !state.submitting && state.draftAvailable,
                                onSelect = { dismissInput(); selectedId = it.id },
                                onReply = { beginReply(it) },
                                onArchive = { dismissInput(); onArchive(it, !it.archived) },
                                onPin = { togglePin(it) },
                                onCopy = { copyCapture(context, it.body) },
                                onShare = { shareCapture(context, it.body) },
                                onDelete = { deleteSnapshot = it },
                                onEdit = { requestReplyFocus = true; onBeginEdit(it) },
                                onEnterSelection = { enterSelection(it) },
                                onToggleSelection = {
                                    haptics.perform(MoteHaptic.Tick)
                                    if (it.id in selectedIds) selectedIds.remove(it.id) else selectedIds.add(it.id)
                                    if (selectedIds.isEmpty()) selecting = false
                                },
                                onToggleExpand = { toggleExpand(it.id) },
                                onOpenReplyTarget = { dismissInput(); jumpToReplyTarget(it) },
                                onMenu = { dismissInput(); menuTargetId = it.id },
                                onRetryPending = onRetryPending,
                                onCancelPending = onCancelPending,
                                onCheckPending = onCheckPending,
                                onAdoptPending = onAdoptPending,
                            )
                        }
                    }
                }
            }
        }

        if (selected == null && searchActive && searchQuery.isNotBlank() &&
            state.search.loading && state.search.hits.isNotEmpty()
        ) {
            Box(
                Modifier.align(Alignment.TopCenter).widthIn(max = 680.dp).fillMaxWidth()
                    .padding(top = homeTopPadding - 2.dp, start = 20.dp, end = 20.dp),
            ) {
                LinearProgressIndicator(
                    Modifier.fillMaxWidth().height(2.dp),
                    color = colors.primary,
                    trackColor = Color.Transparent,
                )
            }
        }

        if (selected == null) {
            AnimatedVisibility(
                visible = headerVisible,
                modifier = Modifier.align(Alignment.TopCenter),
                enter = fadeIn() + slideInVertically { -it / 2 },
                exit = fadeOut() + slideOutVertically { -it / 2 },
            ) {
                Box(Modifier.dismissInputOnTap { dismissInput() }) {
                    HomeHeader(
                        state = state,
                        searchActive = searchActive,
                        searchQuery = searchQuery,
                        searchFocus = searchFocus,
                        onOpenSearch = { openSearch() },
                        onCloseSearch = { closeSearch() },
                        onSearchFocusChanged = { focused ->
                            if (focused) {
                                searchFieldFocused = true
                            } else {
                                if (searchFieldFocused && searchActive && searchQuery.isBlank()) {
                                    closeSearch()
                                }
                                searchFieldFocused = false
                            }
                        },
                        onSearchQuery = {
                            searchQuery = it
                            onSearch(it, archiveView, pinnedOnly)
                        },
                        onConnect = onConnect,
                        onAuthorize = onAuthorize,
                        onSync = onSync,
                        onOpenSettings = { dismissInput(); onOpenSettings() },
                        backdrop = backdrop,
                    )
                }
            }
            if (!headerVisible) {
                CachedReconnectChip(
                    state, onConnect, onAuthorize,
                    Modifier.align(Alignment.TopCenter).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top)),
                )
            }
        } else {
            Box(Modifier.align(Alignment.TopCenter).dismissInputOnTap { dismissInput() }) {
                DetailHeader(
                    capture = selected,
                    canDelete = canMutate && selected.id !in state.previews.ids,
                    onBack = { selectedId = null },
                    onDelete = { deleteSnapshot = selected },
                    backdrop = backdrop,
                    modifier = Modifier.onSizeChanged { detailHeaderHeight = it.height },
                )
            }
        }

        if (selected == null) {
            if (selecting) {
                val selectionHeight = with(LocalDensity.current) { homeDockExpandedHeight.toDp() }
                    .takeIf { it > 0.dp } ?: 164.dp
                Box(Modifier.align(Alignment.BottomCenter).height(selectionHeight)) {
                    SelectionDock(
                        count = selectedIds.size,
                        canPush = canMutate && pushableIds.isNotEmpty(),
                        onCancel = { leaveSelection() },
                        onPush = { confirmPush = true },
                        canCopyToWiki = canCopyToWiki,
                        onWiki = if (archiveView == ArchiveView.Inbox && state.wikiCopyAvailable) {
                            {
                                if (state.wikiCopyGranted) {
                                    onRefreshWikiSettings()
                                    wikiSources = wikiSelection.toList()
                                } else {
                                    onAuthorize()
                                }
                            }
                        } else null,
                        modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth(),
                    )
                }
            } else if (searchActive) {
                SearchFilterDock(
                    ready = ready || state.cacheLoaded,
                    archiveView = archiveView,
                    pinnedOnly = pinnedOnly,
                    dockHeight = { searchDockHeight = it },
                    onArchiveView = {
                        if (it != archiveView) {
                            haptics.perform(MoteHaptic.Tick)
                            archiveView = it
                        }
                    },
                    onPinnedOnly = {
                        if (it != pinnedOnly) {
                            haptics.perform(if (it) MoteHaptic.ToggleOn else MoteHaptic.ToggleOff)
                            pinnedOnly = it
                        }
                    },
                    modifier = Modifier.align(Alignment.BottomCenter),
                )
            } else {
                HomeDock(
                    state = state,
                    ready = ready,
                    canMutate = canMutate,
                    archiveView = archiveView,
                    pinnedOnly = pinnedOnly,
                    replyTarget = replyTarget,
                    replyMissing = state.replyTo != null && replyTarget == null,
                    dockHeight = { height ->
                        if (!imeVisible) homeDockExpandedHeight = height
                        homeDockHeight = height
                    },
                    focusRequester = replyFocus,
                    onDraft = onDraft,
                    onSubmit = {
                        previousSubmission = state.submittedCaptureId
                        followSubmission =
                            archiveView == ArchiveView.Inbox && !pinnedOnly &&
                                state.editingId == null && !homeList.canScrollBackward &&
                                !homeList.isScrollInProgress
                        onSubmit()
                    },
                    editing = state.editingId != null,
                    onCancelEdit = onCancelEdit,
                    onArchiveView = {
                        if (it != archiveView) {
                            haptics.perform(MoteHaptic.Tick)
                            archiveView = it
                            leaveSelection()
                        }
                    },
                    onPinnedOnly = {
                        if (it != pinnedOnly) {
                            haptics.perform(if (it) MoteHaptic.ToggleOn else MoteHaptic.ToggleOff)
                            pinnedOnly = it
                            leaveSelection()
                        }
                    },
                    onOpenLong = { dismissInput(); pendingLongOpen = true },
                    onCancelReply = onCancelReply,
                    onDeleteLongDraft = { confirmDeleteDraft = true },
                    modifier = Modifier.align(Alignment.BottomCenter),
                )
            }
        } else {
            DetailActions(
                capture = selected,
                canMutate = canMutate,
                inFlight = selected.id in state.previews.ids,
                onCopy = { copyCapture(context, selected.body) },
                onShare = { shareCapture(context, selected.body) },
                onArchive = { archiveFromControl(selected) },
                onPin = { togglePin(selected) },
                onSnooze = { snoozeTargetId = selected.id },
                modifier = Modifier.align(Alignment.BottomCenter).onSizeChanged { detailDockHeight = it.height },
            )
        }

        // Notices sit below the header at the top of the screen, stacked with the
        // error banner so a transient confirmation never hides behind the dock.
        Column(
            Modifier.align(Alignment.TopCenter)
                .fillMaxWidth()
                .padding(top = topPadding + 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val message = state.message?.takeUnless { it in quietSuccessMessages }
            if (message != null) {
                var dismissed by remember(message) { mutableStateOf(false) }
                if (!dismissed) {
                    MessageBanner(
                        message,
                        Modifier.padding(horizontal = 16.dp),
                        onDismiss = { dismissed = true },
                    )
                }
            } else if (state.longCaptureStorageFailed) {
                MessageBanner(
                    "端末の long capture 記録を読み込めないため、入力を停止しています。",
                    Modifier.padding(horizontal = 16.dp),
                    onDismiss = null,
                )
            }
            if (state.wikiCopyPending && !state.wikiCopyBusy && ready) {
                FilledTonalButton(
                    onClick = if (state.wikiCopyGranted) onResumeWikiCopy else onAuthorize,
                    enabled = canMutate && state.snapshotLoaded && !state.cacheLoaded,
                ) {
                    Text(if (state.wikiCopyGranted) "Wiki への送信を再開" else "Wiki への送信を承認")
                }
            }
            SnackbarHost(
                hostState = snackbar,
                modifier = Modifier.padding(horizontal = 20.dp),
            ) { data ->
                Snackbar(
                    snackbarData = data,
                    modifier = Modifier.padding(vertical = 5.dp),
                    shape = MaterialTheme.shapes.medium,
                    containerColor = colors.surfaceContainerHigh,
                    contentColor = colors.onSurface,
                    actionColor = colors.primary,
                    dismissActionContentColor = colors.onSurfaceVariant,
                )
            }
        }
    }

    menuCapture?.let { target ->
        CaptureActionSheet(
            capture = target,
            enabled = canMutate,
            canReply = !state.submitting && state.draftAvailable,
            onDismiss = { menuTargetId = null },
            onReply = {
                if (searchActive) closeSearch()
                beginReply(target)
            },
            onEdit = {
                if (searchActive) closeSearch()
                requestReplyFocus = true
                onBeginEdit(target)
            },
            onDetail = { selectedId = target.id },
            onSelect = { enterSelection(target) },
            onPin = { togglePin(target) },
            onSnooze = { snoozeTargetId = target.id },
            onCopy = { copyCapture(context, target.body) },
            onShare = { shareCapture(context, target.body) },
            onArchive = { archiveFromControl(target) },
            onDelete = { deleteSnapshot = target },
        )
    }

    snoozeTarget?.let { target ->
        SnoozeSheet(
            capture = target,
            nowMicros = nowMicros,
            onDismiss = { snoozeTargetId = null },
            onSnooze = { until ->
                snoozeTargetId = null
                if (until != null) requestNotificationPermission()
                onSnooze(target, until)
            },
        )
    }

    if (deleteTarget != null) {
        DeleteCaptureDialog(
            deleteTarget,
            canMutate && deleteTarget.id !in state.previews.ids,
            onCancel = { deleteSnapshot = null },
        ) {
            deleteSnapshot = null
            onDelete(deleteTarget)
        }
    }
    if (confirmDeleteDraft) {
        AlertDialog(
            onDismissRequest = { confirmDeleteDraft = false },
            icon = { MoteIcon(MoteGlyph.Delete, null, tint = colors.error) },
            text = { Text("削除しますか？") },
            confirmButton = {
                TextButton(
                    enabled = !state.busy,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.error),
                    onClick = {
                        confirmDeleteDraft = false
                        onDeleteLongDraft()
                    },
                ) { Text("削除") }
            },
            dismissButton = { TextButton(onClick = { confirmDeleteDraft = false }) { Text("キャンセル") } },
        )
    }
    if (confirmPush) {
        AlertDialog(
            onDismissRequest = { confirmPush = false },
            text = { Text("long capture に移動しますか？") },
            confirmButton = {
                TextButton(
                    enabled = canMutate && pushableIds.isNotEmpty(),
                    onClick = {
                        val ids = pushableIds.toList()
                        confirmPush = false
                        leaveSelection()
                        onPushToLong(ids)
                    },
                ) { Text("移動") }
            },
            dismissButton = { TextButton(onClick = { confirmPush = false }) { Text("キャンセル") } },
        )
    }
    wikiSources?.let { sources ->
        WikiCopyDateDialog(
            enabled = canCopyToWiki && state.wikiCopyGranted,
            nowMicros = nowMicros,
            settings = state.settings,
            onDismiss = { wikiSources = null },
            onDate = { date ->
                wikiSources = null
                onCopyToWiki(sources, date)
            },
        )
    }
    BackHandler(enabled = selecting && selected == null) { leaveSelection() }
    BackHandler(enabled = searchActive && !selecting && selected == null) { closeSearch() }
}

private val quietSuccessMessages = setOf(
    "Harmion に保存しました。",
    "削除しました。",
    "long capture を閉じました。",
    "下書きを削除しました。",
    "同期を要求しました。",
)
private data class ExpandAnchor(val id: String, val top: Int, val firstIndex: Int, val firstOffset: Int)

private data class ReplyScroll(val id: String, val sequence: Long)
@Composable
private fun Modifier.dismissInputOnTap(onDismiss: () -> Unit): Modifier {
    return pointerInput(Unit) {
        detectTapGestures { onDismiss() }
    }
}
