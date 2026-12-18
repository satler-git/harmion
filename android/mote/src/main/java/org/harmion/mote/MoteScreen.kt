package org.harmion.mote

import android.Manifest
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.togetherWith
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imeAnimationTarget
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalIconToggleButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TimeInput
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import org.harmion.sdk.NodeConflicts

private const val CollapsedShortLines = 7
private const val SearchShortLines = 4
private const val MaxTextWidthFraction = .97f

// A fixed finger distance keeps short and long captures equally easy to dismiss.
private val SwipeThreshold = 48.dp

// The swipe surface must outrun the threshold even when the bubble is only one character
// wide; the extra width is transparent and never part of the bubble.
private val MinSwipeSurface = 56.dp

private fun gapPadding(micros: Long?): Dp = when {
    micros == null || micros < 15L * 60 * 1_000_000 -> 0.dp
    micros < 2L * 60 * 60 * 1_000_000 -> 8.dp
    else -> 18.dp
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun MoteScreen(
    state: MoteUiState,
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
    onReleasePending: () -> Unit,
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
    val canMutate = ready && !state.busy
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
    var selectedId by rememberSaveable { mutableStateOf<String?>(null) }
    var deleteSnapshot by remember { mutableStateOf<Capture?>(null) }
    var confirmRelease by remember { mutableStateOf(false) }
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
    val byId = remember(allCaptures) { allCaptures.associateBy(Capture::id) }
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
        wikiSelection.all { it.canCopyToWiki(nowMicros) && it.id !in state.archivePreviews }
    val imeVisible = WindowInsets.isImeVisible
    var pendingLongOpen by remember { mutableStateOf(false) }
    val localLongId = state.longCapture?.captureId
    val filtered = remember(
        allCaptures,
        archiveView,
        pinnedOnly,
        nowMicros,
        state.archivePreviews,
        localLongId,
    ) {
        val projected = allCaptures.mapNotNull { item ->
            if (item.sessionOpen && item.id == localLongId) null
            else state.archivePreviews[item.id]?.let { preview ->
                item.copy(archived = preview.archived, archivedAtMicros = preview.archivedAtMicros)
            } ?: item
        }
        CaptureFilter(archiveView, pinnedOnly, nowMicros).applyTo(projected)
    }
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
        // Wake at the nearest deadline instead of polling the whole minute.
        val nearest = state.captures.asSequence()
            .mapNotNull { it.snoozedUntilMicros }
            .filter { it > nowMicros }
            .minOrNull()
        val waitMillis = nearest
            ?.let { ((it - nowMicros) / 1_000L).coerceIn(250L, 30_000L) }
            ?: 30_000L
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

    fun dismissInput() {
        focusManager.clearFocus()
        keyboard?.hide()
    }

    fun openSearch() {
        if (searchActive) return
        selecting = false
        selectedIds.clear()
        searchPreView = archiveView
        searchPrePinned = pinnedOnly
        searchActive = true
    }

    fun closeSearch() {
        archiveView = searchPreView
        pinnedOnly = searchPrePinned
        searchQuery = ""
        searchActive = false
        dismissInput()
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
        if (state.busy || state.pending || !state.draftAvailable) return
        onReply(capture)
        requestReplyFocus = true
    }

    SideEffect {
        if (selected == null && (state.snapshotLoaded || state.cacheLoaded)) selectedId = null
        if (deleteTarget == null) deleteSnapshot = null
        if (!state.pending) confirmRelease = false
    }

    LaunchedEffect(filtered) {
        val ids = filtered.mapTo(HashSet(), Capture::id)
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
        val index = timelineItemIndex(
            filtered,
            id,
            ZoneId.systemDefault(),
            groupByDay = archiveView != ArchiveView.Archived,
            timeOf = { it.displayTime(archiveView, nowMicros) },
        )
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
        val index = timelineItemIndex(
            latestFiltered,
            request.id,
            ZoneId.systemDefault(),
            groupByDay = latestArchiveView != ArchiveView.Archived,
            timeOf = { it.displayTime(latestArchiveView, latestNowMicros) },
        )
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
        if (submitted != previousSubmission && filtered.any { it.id == submitted }) {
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
            state = long, onLeave = onLeaveLong, onDraft = onLongDraft, onAppend = onAppendLong,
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
                ?: if (state.longCaptureStorageFailed) "端末の long capture 記録を読み込めません。long capture 入力は停止しています。" else null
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
                            selected, byId, backdrop, topPadding, dockPadding,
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
                                    archiveView = archiveView,
                                    archivePreviews = state.archivePreviews,
                                    listState = searchList,
                                    topPadding = homeTopPadding,
                                    bottomPadding = homeDockPadding,
                                    loading = state.search.loading,
                                    timeOf = timeOf,
                                    enabled = canMutate,
                                    updating = state.archivePreviews.keys,
                                    hapticsEnabled = preferences.haptics,
                                    selecting = selecting,
                                    selectedIds = selectedIds,
                                    replyTo = state.replyTo,
                                    canReply = !state.busy && !state.pending && state.draftAvailable,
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
                                captures = filtered,
                                listState = homeList,
                                backdrop = backdrop,
                                topPadding = homeTopPadding,
                                bottomPadding = homeDockPadding,
                                groupByDay = archiveView != ArchiveView.Archived,
                                timeOf = timeOf,
                                enabled = canMutate,
                                updating = state.archivePreviews.keys,
                                hapticsEnabled = preferences.haptics,
                                selecting = selecting,
                                selectedIds = selectedIds,
                                expandedIds = expandedIds,
                                replyTo = state.replyTo,
                                byId = byId,
                                highlightId = highlightId,
                                canReply = !state.busy && !state.pending && state.draftAvailable,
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
                    canDelete = canMutate && selected.id !in state.archivePreviews,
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
                                if (state.wikiCopyGranted) wikiSources = wikiSelection.toList()
                                else onAuthorize()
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
                    onRelease = { confirmRelease = true },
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
                inFlight = selected.id in state.archivePreviews,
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
                    "端末の long capture 記録を読み込めません。long capture 入力は停止しています。",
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
            canReply = !state.busy && !state.pending && state.draftAvailable,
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
            canMutate && deleteTarget.id !in state.archivePreviews,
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
            onDismiss = { wikiSources = null },
            onDate = { date ->
                wikiSources = null
                onCopyToWiki(sources, date)
            },
        )
    }
    if (confirmRelease && state.pending && state.draftAvailable) {
        AlertDialog(
            onDismissRequest = { confirmRelease = false },
            text = { Text("下書きの編集を再開しますか？") },
            confirmButton = {
                TextButton(enabled = !state.busy, onClick = { confirmRelease = false; onReleasePending() }) { Text("編集を再開") }
            },
            dismissButton = { TextButton(onClick = { confirmRelease = false }) { Text("キャンセル") } },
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

@Composable
private fun HomeHeader(
    state: MoteUiState,
    searchActive: Boolean,
    searchQuery: String,
    searchFocus: FocusRequester,
    onOpenSearch: () -> Unit,
    onCloseSearch: () -> Unit,
    onSearchQuery: (String) -> Unit,
    onConnect: () -> Unit,
    onAuthorize: () -> Unit,
    onSync: () -> Unit,
    onOpenSettings: () -> Unit,
    backdrop: MoteBackdrop,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val ready = state.connection == MoteConnection.Ready
    val syncing = state.syncRequestBusy || state.sync.inFlight
    BlurredBar(
        backdrop,
        modifier.fillMaxWidth(),
        tint = colors.background.copy(alpha = if (backdrop.blurSupported) .06f else .55f),
    ) {
        if (searchActive) {
            Row(
                Modifier.fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                    .heightIn(min = 62.dp)
                    .padding(start = 8.dp, end = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onCloseSearch) {
                    MoteIcon(MoteGlyph.Back, "検索を閉じる", tint = colors.onSurface)
                }
                Spacer(Modifier.width(6.dp))
                SearchField(
                    value = searchQuery,
                    onValueChange = onSearchQuery,
                    focusRequester = searchFocus,
                    modifier = Modifier.weight(1f),
                )
                HeaderStatus(state, ready, onConnect, onAuthorize, onOpenSettings)
            }
        } else {
            Row(
                Modifier.fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                    .heightIn(min = 54.dp)
                    .padding(start = 14.dp, end = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                HeaderStatus(state, ready, onConnect, onAuthorize, onOpenSettings)
                SearchEntry(onClick = onOpenSearch, modifier = Modifier.weight(1f))
                Spacer(Modifier.width(2.dp))
                SyncButton(
                    ready = ready,
                    syncing = syncing,
                    enabled = ready,
                    onClick = onSync,
                )
                IconButton(onClick = onOpenSettings) {
                    MoteIcon(MoteGlyph.Settings, "設定", tint = colors.onSurfaceVariant)
                }
            }
        }
    }
}

@Composable
private fun SearchEntry(onClick: () -> Unit, modifier: Modifier = Modifier) {
    val colors = MaterialTheme.colorScheme
    Box(
        modifier.height(48.dp).clip(RoundedCornerShape(24.dp))
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.CenterStart,
    ) {
        Surface(
            modifier = Modifier.fillMaxWidth().height(40.dp),
            shape = RoundedCornerShape(20.dp),
            color = colors.surfaceContainer,
            contentColor = colors.onSurfaceVariant,
            border = BorderStroke(1.dp, colors.outlineVariant),
        ) {
            Row(
                Modifier.fillMaxSize().padding(horizontal = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                MoteIcon(MoteGlyph.Search, null, Modifier.size(18.dp), tint = colors.onSurfaceVariant)
                Text("検索", style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant, maxLines = 1)
            }
        }
    }
}

@Composable
private fun SearchField(
    value: String,
    onValueChange: (String) -> Unit,
    focusRequester: FocusRequester,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val interactions = remember { MutableInteractionSource() }
    val focused by interactions.collectIsFocusedAsState()
    val imeVisible = WindowInsets.isImeVisible
    var wasImeVisible by remember { mutableStateOf(false) }
    // A dismissed IME must not leave a blinking cursor in an unfocused-looking field.
    LaunchedEffect(imeVisible) {
        if (wasImeVisible && !imeVisible) focusManager.clearFocus()
        wasImeVisible = imeVisible
    }
    val stroke by animateColorAsState(
        if (focused) colors.primary.copy(alpha = .65f) else colors.outlineVariant,
        tween(140),
        label = "search focus",
    )
    val shape = RoundedCornerShape(22.dp)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        modifier = modifier
            .height(44.dp)
            .focusRequester(focusRequester)
            .background(colors.surfaceContainer, shape)
            .border(1.dp, stroke, shape)
            .semantics { contentDescription = "capture を検索" },
        singleLine = true,
        textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.onSurface),
        interactionSource = interactions,
        cursorBrush = SolidColor(colors.primary),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = {
            focusManager.clearFocus()
            keyboard?.hide()
        }),
        decorationBox = { inner ->
            Row(
                Modifier.fillMaxSize().padding(start = 14.dp, end = if (value.isNotEmpty()) 0.dp else 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                MoteIcon(MoteGlyph.Search, null, Modifier.size(18.dp), tint = colors.primary)
                Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty()) {
                        Text("検索", style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
                    }
                    inner()
                }
                if (value.isNotEmpty()) {
                    Box(
                        Modifier.size(44.dp).clip(CircleShape)
                            .clickable(role = Role.Button) { onValueChange("") }
                            .semantics { contentDescription = "検索語を消す" },
                        contentAlignment = Alignment.Center,
                    ) {
                        MoteIcon(MoteGlyph.Close, null, Modifier.size(15.dp), tint = colors.onSurfaceVariant)
                    }
                }
            }
        },
    )
}

@Composable
private fun HeaderStatus(
    state: MoteUiState,
    ready: Boolean,
    onConnect: () -> Unit,
    onAuthorize: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    when {
        state.connection == MoteConnection.NeedsApproval -> {
            IconButton(onClick = onAuthorize) { MoteIcon(MoteGlyph.Link, "承認をリクエスト", tint = colors.tertiary) }
        }
        state.connection == MoteConnection.Loading || state.connection == MoteConnection.Approving -> {
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = colors.tertiary)
            }
        }
        !ready -> {
            IconButton(onClick = onConnect) { MoteIcon(MoteGlyph.Link, "再接続", tint = colors.tertiary) }
        }
        state.sync.lastError != null || state.sync.blockedCode != null || !state.sync.enabled || !state.sync.permitted -> {
            IconButton(onClick = onOpenSettings) {
                MoteIcon(MoteGlyph.Alert, "同期の状態", tint = colors.tertiary)
            }
        }
        else -> Unit
    }
}

@Composable
private fun SyncButton(
    ready: Boolean,
    syncing: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val angle = remember { Animatable(0f) }
    LaunchedEffect(syncing) {
        if (syncing) {
            angle.snapTo(0f)
            while (true) {
                angle.animateTo(angle.value + 360f, tween(durationMillis = 900, easing = LinearEasing))
            }
        } else {
            angle.snapTo(0f)
        }
    }
    IconButton(
        onClick = { if (!syncing) onClick() },
        enabled = enabled,
    ) {
        MoteIcon(
            MoteGlyph.Sync,
            if (syncing) "同期中" else "今すぐ同期",
            Modifier.size(21.dp).rotate(angle.value),
            tint = if (syncing) colors.primary else if (ready) colors.onSurfaceVariant else colors.onSurfaceVariant.copy(alpha = .38f),
        )
    }
}

@Composable
private fun CachedReconnectChip(
    state: MoteUiState,
    onConnect: () -> Unit,
    onAuthorize: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (state.connection == MoteConnection.Ready) return
    val colors = MaterialTheme.colorScheme
    val busy = state.connection == MoteConnection.Loading || state.connection == MoteConnection.Approving
    val action = when (state.connection) {
        MoteConnection.NeedsApproval -> onAuthorize
        else -> onConnect
    }
    Surface(
        modifier = modifier.padding(top = 7.dp).clip(CircleShape)
            .then(if (busy) Modifier else Modifier.clickable(onClick = action)),
        shape = CircleShape,
        color = colors.surfaceContainerHigh.copy(alpha = .92f),
        contentColor = colors.onSurface,
    ) {
        Box(Modifier.padding(horizontal = 12.dp, vertical = 7.dp)) {
            when (state.connection) {
                MoteConnection.Loading, MoteConnection.Approving ->
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = colors.tertiary)
                MoteConnection.NeedsApproval ->
                    MoteIcon(MoteGlyph.Link, "承認をリクエスト", Modifier.size(17.dp), colors.tertiary)
                MoteConnection.Unavailable, MoteConnection.Failed ->
                    MoteIcon(MoteGlyph.Link, "再接続", Modifier.size(17.dp), colors.tertiary)
                MoteConnection.Ready -> Unit
            }
        }
    }
}

@Composable
private fun DetailHeader(
    capture: Capture,
    canDelete: Boolean,
    onBack: () -> Unit,
    onDelete: () -> Unit,
    backdrop: MoteBackdrop,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    BlurredBar(
        backdrop,
        modifier.fillMaxWidth(),
        tint = colors.background.copy(alpha = if (backdrop.blurSupported) .06f else .55f),
    ) {
        Row(
            Modifier.fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .heightIn(min = 54.dp)
                .padding(start = 4.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack) { MoteIcon(MoteGlyph.Back, "戻る", tint = colors.onSurface) }
            Text(
                if (capture.isLong) "long capture" else "short capture",
                Modifier.weight(1f).semantics { heading() },
                style = MaterialTheme.typography.titleLarge,
                color = colors.onSurface,
            )
            IconButton(onClick = onDelete, enabled = canDelete) {
                MoteIcon(
                    MoteGlyph.Delete,
                    "削除",
                    tint = if (canDelete) colors.error else colors.onSurfaceVariant.copy(alpha = .38f),
                )
            }
        }
    }
}

@Composable
private fun MessageBanner(
    text: String,
    modifier: Modifier = Modifier,
    onDismiss: (() -> Unit)?,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        color = colors.surfaceContainerHigh.copy(alpha = .96f),
        contentColor = colors.onSurface,
        shadowElevation = 3.dp,
    ) {
        Row(
            Modifier.padding(start = 12.dp, end = 4.dp, top = 7.dp, bottom = 7.dp)
                .semantics { liveRegion = LiveRegionMode.Polite },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            MoteIcon(MoteGlyph.Alert, null, Modifier.size(16.dp), colors.secondary)
            Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            if (onDismiss != null) {
                IconButton(onClick = onDismiss) { MoteIcon(MoteGlyph.Close, "閉じる", Modifier.size(16.dp)) }
            }
        }
    }
}

/**
 * Only an undecided approval owns the whole screen. Connecting and reconnect
 * failures keep the home and the composer so the local draft stays writable.
 */
internal fun blocksHomeForConnection(connection: MoteConnection): Boolean =
    connection == MoteConnection.NeedsApproval || connection == MoteConnection.Approving

@Composable
private fun ConnectionStatus(connection: MoteConnection, onAuthorize: () -> Unit, modifier: Modifier) {
    when (connection) {
        MoteConnection.Approving -> CenteredState("承認を待っています", "Harmion でアクセスを許可してください。", modifier, loading = true) {
            TextButton(onClick = onAuthorize) { Text("承認をやり直す") }
        }
        MoteConnection.NeedsApproval -> CenteredState("Harmion とつなぐ", null, modifier, mark = true) {
            Button(onClick = onAuthorize) { Text("承認をリクエスト") }
        }
        else -> Unit
    }
}

@Composable
private fun CenteredState(
    title: String, note: String?, modifier: Modifier, loading: Boolean = false, mark: Boolean = false,
    glyph: MoteGlyph = MoteGlyph.Inbox, action: @Composable () -> Unit = {},
) {
    BoxWithSafeHorizontal(modifier) {
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            when {
                loading -> CircularProgressIndicator(Modifier.size(25.dp), strokeWidth = 2.dp)
                mark -> MoteMark(Modifier.size(44.dp), MaterialTheme.colorScheme.primary)
                else -> MoteIcon(glyph, null, Modifier.size(30.dp), MaterialTheme.colorScheme.secondary)
            }
            Spacer(Modifier.height(4.dp))
            Text(title, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
            if (note != null) {
                Text(note, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
            }
            action()
        }
    }
}

@Composable
private fun BoxWithSafeHorizontal(modifier: Modifier, content: @Composable BoxScope.() -> Unit) {
    Box(modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)), content = content)
}

@Composable
private fun SearchMessage(
    text: String,
    modifier: Modifier = Modifier,
    topPadding: Dp = 0.dp,
    bottomPadding: Dp = 0.dp,
    loading: Boolean = false,
    glyph: MoteGlyph? = null,
    action: (@Composable () -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    BoxWithSafeHorizontal(modifier.padding(top = topPadding, bottom = bottomPadding)) {
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (loading) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            } else if (glyph != null) {
                Box(
                    Modifier.size(52.dp).background(colors.surfaceContainer, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    MoteIcon(glyph, null, Modifier.size(24.dp), tint = colors.onSurfaceVariant)
                }
            }
            Text(
                text,
                Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium,
                color = colors.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            if (action != null) action()
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun HomeDock(
    state: MoteUiState,
    ready: Boolean,
    canMutate: Boolean,
    archiveView: ArchiveView,
    pinnedOnly: Boolean,
    replyTarget: Capture?,
    replyMissing: Boolean,
    dockHeight: (Int) -> Unit,
    focusRequester: androidx.compose.ui.focus.FocusRequester,
    onDraft: (String) -> Unit,
    onSubmit: () -> Unit,
    editing: Boolean,
    onCancelEdit: () -> Unit,
    onArchiveView: (ArchiveView) -> Unit,
    onPinnedOnly: (Boolean) -> Unit,
    onRelease: () -> Unit,
    onOpenLong: () -> Unit,
    onCancelReply: () -> Unit,
    onDeleteLongDraft: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val editingCapture = if (editing) state.captures.firstOrNull { it.id == state.editingId } else null
    val canSubmit = ready && state.draftAvailable && !state.busy && (state.draft.isNotBlank() || (if (editing) editingCapture?.photoId else state.photoId) != null) &&
        (!editing || state.draft != editingCapture?.body)
    val canOpenLong = state.longCaptureAvailable && !state.busy
    val canStartLong = canOpenLong && !state.pending
    val long = state.longCapture
    Box(modifier.fillMaxWidth().onSizeChanged { dockHeight(it.height) }) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
            Column(
                // safeDrawing already unions the IME with the navigation bar, so the dock
                // gets one bottom inset that changes without a separate visibility branch.
                Modifier.widthIn(max = 680.dp).fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal))
                    .padding(horizontal = 20.dp, vertical = 7.dp),
                verticalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                CollapsibleFilterBlock {
                    if (long != null) {
                        LongDraftCard(
                            long, canOpenLong,
                            onClick = onOpenLong,
                            onLongClick = onDeleteLongDraft,
                        )
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                        Spacer(Modifier.weight(1f))
                        FilterRow(
                            ready = ready || state.cacheLoaded,
                            archiveView = archiveView,
                            pinnedOnly = pinnedOnly,
                            onArchiveView = onArchiveView,
                            onPinnedOnly = onPinnedOnly,
                        )
                    }
                }
                if (state.replyTo != null) {
                    ReplyComposerStrip(
                        target = replyTarget,
                        missing = replyMissing,
                        onCancel = onCancelReply,
                    )
                }
                if (state.pending && !state.busy) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text("送信結果を確認できません", Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, color = colors.tertiary)
                        TextButton(onClick = onRelease, enabled = !state.busy) { Text("下書きを編集") }
                    }
                }
                val photoModel: MoteViewModel = androidx.lifecycle.viewmodel.compose.viewModel()
                var photoMenu by remember { mutableStateOf(false) }
                if (!editing) {
                    state.photoId?.let { id ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            CapturePhoto(id, draft = true, ready = ready)
                            IconButton(onClick = { photoModel.setPhoto(null) }, enabled = !state.busy && !state.pending) {
                                MoteIcon(MoteGlyph.Close, "写真を外す", Modifier.size(20.dp), colors.onSurfaceVariant)
                            }
                        }
                    }
                }
                MoteComposer(
                    state.draft,
                    onDraft,
                    placeholder = if (editing) "short capture を編集…" else null,
                    accessibilityLabel = if (editing) "short capture を編集" else "short capture を書く",
                    enabled = state.draftAvailable,
                    readOnly = state.pending || state.busy,
                    focusRequester = focusRequester,
                    translucent = false,
                    actionCount = if (editing) 2 else 1,
                    leading = if (editing) null else ({
                        Box {
                            PhotoToggle(photoMenu, state.draftAvailable && !state.pending && !state.busy) {
                                photoMenu = !photoMenu
                            }
                            PhotoMenu(
                                open = photoMenu,
                                canLong = canStartLong && long == null && state.photoId == null,
                                onLong = onOpenLong,
                                close = { photoMenu = false },
                            )
                        }
                    }),
                ) {
                    if (editing) {
                        IconButton(onClick = onCancelEdit, enabled = !state.busy && !state.pending) {
                            MoteIcon(MoteGlyph.Close, "編集をやめる", Modifier.size(20.dp), colors.onSurfaceVariant)
                        }
                    }
                    MoteSendButton(canSubmit, if (editing) "保存" else if (state.pending) "再送" else "送信", onSubmit)
                }
            }
        }
    }
}

@Composable
private fun SearchFilterDock(
    ready: Boolean,
    archiveView: ArchiveView,
    pinnedOnly: Boolean,
    dockHeight: (Int) -> Unit,
    onArchiveView: (ArchiveView) -> Unit,
    onPinnedOnly: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Box(modifier.fillMaxWidth().background(colors.background).onSizeChanged { dockHeight(it.height) }) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
            Column(
                Modifier.widthIn(max = 680.dp).fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal))
                    .padding(horizontal = 20.dp, vertical = 7.dp),
            ) {
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Spacer(Modifier.weight(1f))
                    FilterRow(
                        ready = ready,
                        archiveView = archiveView,
                        pinnedOnly = pinnedOnly,
                        onArchiveView = onArchiveView,
                        onPinnedOnly = onPinnedOnly,
                    )
                }
            }
        }
    }
}

@Composable
private fun CollapsibleFilterBlock(content: @Composable ColumnScope.() -> Unit) {
    val density = LocalDensity.current
    // WindowInsets.ime is updated on every frame of the system IME animation,
    // so tying the filter height to it keeps the fold in step with the keyboard
    // instead of guessing a duration.
    val imeBottom = with(density) {
        WindowInsets.ime.asPaddingValues().calculateBottomPadding().toPx()
    }
    val imeTarget = with(density) {
        WindowInsets.imeAnimationTarget.asPaddingValues().calculateBottomPadding().toPx()
    }
    var imeMax by remember { mutableStateOf(0f) }
    SideEffect {
        if (imeTarget > 0f) imeMax = imeTarget
        if (imeBottom > imeMax) imeMax = imeBottom
    }
    val fraction = if (imeMax <= 0f) 1f else (1f - imeBottom / imeMax).coerceIn(0f, 1f)
    Column(
        Modifier.fillMaxWidth()
            .clipToBounds()
            .collapseTo(fraction)
            .graphicsLayer { alpha = fraction },
        verticalArrangement = Arrangement.spacedBy(5.dp),
        content = content,
    )
}

private fun Modifier.collapseTo(fraction: Float): Modifier = layout { measurable, constraints ->
    val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
    val height = (placeable.height * fraction).roundToInt().coerceIn(0, placeable.height)
    layout(placeable.width, height) {
        // Keep the row next to the composer visible; the long-draft card above it clips first.
        placeable.place(0, height - placeable.height)
    }
}

@Composable
private fun LongDraftCard(
    state: LongCaptureUi,
    enabled: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(18.dp))
            .combinedClickable(
                enabled = enabled,
                onClickLabel = "long capture を再開",
                onLongClickLabel = "下書きの操作",
                onClick = onClick,
                onLongClick = onLongClick,
            ),
        shape = RoundedCornerShape(18.dp),
        color = colors.surfaceContainerHigh,
    ) {
        Row(
            Modifier.padding(start = 13.dp, end = 13.dp, top = 8.dp, bottom = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            MoteIcon(MoteGlyph.Edit, null, Modifier.size(17.dp), colors.primary)
            Column(Modifier.weight(1f)) {
                Text("long capture の下書き", style = MaterialTheme.typography.labelLarge)
                val preview = state.draft.ifBlank { state.body }.trimStart()
                if (preview.isNotEmpty()) {
                    Text(
                        preview, color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun FilterRow(
    ready: Boolean,
    archiveView: ArchiveView,
    pinnedOnly: Boolean,
    onArchiveView: (ArchiveView) -> Unit,
    onPinnedOnly: (Boolean) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val views = listOf(
        ArchiveView.Snoozed to (MoteGlyph.Snooze to "スヌーズ"),
        ArchiveView.Inbox to (MoteGlyph.Inbox to "Inbox"),
        ArchiveView.Archived to (MoteGlyph.Archive to "アーカイブ"),
    )
    SingleChoiceSegmentedButtonRow {
        views.forEachIndexed { index, (view, glyphLabel) ->
            val (glyph, label) = glyphLabel
            SegmentedButton(
                selected = archiveView == view,
                onClick = { onArchiveView(view) },
                enabled = ready,
                shape = SegmentedButtonDefaults.itemShape(index, views.size),
                colors = SegmentedButtonDefaults.colors(
                    activeContainerColor = colors.primaryContainer,
                    activeContentColor = colors.onPrimaryContainer,
                    activeBorderColor = colors.outlineVariant,
                    inactiveContainerColor = colors.surfaceContainerLow,
                    inactiveContentColor = colors.onSurfaceVariant,
                    inactiveBorderColor = colors.outlineVariant,
                ),
                icon = {},
            ) { MoteIcon(glyph, label, Modifier.size(19.dp)) }
        }
    }
    FilledTonalIconToggleButton(
        checked = pinnedOnly, onCheckedChange = onPinnedOnly, enabled = ready,
        colors = IconButtonDefaults.filledTonalIconToggleButtonColors(
            containerColor = colors.surfaceContainer, contentColor = colors.onSurfaceVariant,
            checkedContainerColor = colors.primaryContainer, checkedContentColor = colors.primary,
        ),
    ) { MoteIcon(MoteGlyph.Pin, "ピン留めのみ", Modifier.size(19.dp)) }
}

@Composable
private fun ReplyComposerStrip(target: Capture?, missing: Boolean, onCancel: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(15.dp),
        color = colors.surfaceContainerHigh,
    ) {
        Row(
            Modifier.padding(start = 11.dp, end = 3.dp, top = 3.dp, bottom = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            Box(Modifier.width(2.dp).height(24.dp).background(colors.primary.copy(alpha = .6f), CircleShape))
            MoteIcon(MoteGlyph.Reply, null, Modifier.size(14.dp), colors.primary)
            Text(
                if (missing || target == null) "元の capture は見つかりません" else previewOf(target.body),
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.labelSmall,
                color = colors.onSurfaceVariant,
            )
            IconButton(onClick = onCancel, modifier = Modifier.size(34.dp)) {
                MoteIcon(MoteGlyph.Close, "返信をやめる", Modifier.size(16.dp), colors.onSurfaceVariant)
            }
        }
    }
}

private data class ExpandAnchor(val id: String, val top: Int, val firstIndex: Int, val firstOffset: Int)

private data class ReplyScroll(val id: String, val sequence: Long)

@Composable
private fun SearchResults(
    hits: List<CaptureSearchHit>,
    query: String,
    byId: Map<String, Capture>,
    archiveView: ArchiveView,
    archivePreviews: Map<String, ArchivePreview>,
    listState: LazyListState,
    topPadding: Dp,
    bottomPadding: Dp,
    loading: Boolean,
    timeOf: (Capture) -> Long?,
    enabled: Boolean,
    updating: Set<String>,
    hapticsEnabled: Boolean,
    selecting: Boolean,
    selectedIds: List<String>,
    replyTo: String?,
    canReply: Boolean,
    onSelect: (Capture) -> Unit,
    onReply: (Capture) -> Unit,
    onArchive: (Capture) -> Unit,
    onPin: (Capture) -> Unit,
    onCopy: (Capture) -> Unit,
    onShare: (Capture) -> Unit,
    onDelete: (Capture) -> Unit,
    onEdit: (Capture) -> Unit,
    onEnterSelection: (Capture) -> Unit,
    onToggleSelection: (Capture) -> Unit,
    onOpenReplyTarget: (Capture) -> Unit,
    onMenu: (Capture) -> Unit,
) {
    val rows = remember(hits, byId, archiveView, archivePreviews) {
        hits.mapNotNull { hit ->
            val raw = byId[hit.id] ?: return@mapNotNull null
            val capture = archivePreviews[raw.id]?.let { preview ->
                raw.copy(archived = preview.archived, archivedAtMicros = preview.archivedAtMicros)
            } ?: raw
            val inView = if (archiveView == ArchiveView.Archived) capture.archived else !capture.archived
            if (inView) hit to capture else null
        }
    }
    if (rows.isEmpty()) {
        val waiting = loading
        SearchMessage(
            text = if (waiting) "検索しています" else "一致する capture はありません",
            modifier = Modifier.fillMaxSize(),
            topPadding = topPadding,
            bottomPadding = bottomPadding,
            loading = waiting,
            glyph = if (waiting) null else MoteGlyph.Search,
        )
        return
    }
    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
        contentAlignment = Alignment.TopCenter,
    ) {
        Box(
            Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)),
            contentAlignment = Alignment.TopCenter,
        ) {
            LazyColumn(
                Modifier.widthIn(max = 680.dp).fillMaxSize(),
                state = listState,
                contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = topPadding, bottom = bottomPadding),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(rows, key = { it.first.id }, contentType = { "search" }) { (hit, capture) ->
                    CaptureRow(
                        capture = capture,
                        timeMicros = timeOf(capture),
                        enabled = enabled && capture.id !in updating,
                        canReply = canReply && capture.id !in updating,
                        hapticsEnabled = hapticsEnabled,
                        gapBeforeMicros = null,
                        selecting = selecting,
                        selected = capture.id in selectedIds,
                        expanded = false,
                        highlighted = false,
                        isReplyTarget = replyTo == capture.id,
                        replyTarget = capture.replyTo?.let(byId::get),
                        searchExcerpt = hit.excerpt,
                        searchQuery = query,
                        showDate = true,
                        onSelect = onSelect,
                        onReply = onReply,
                        onArchive = onArchive,
                        onPin = onPin,
                        onCopy = onCopy,
                        onShare = onShare,
                        onDelete = onDelete,
                        onEdit = onEdit,
                        onEnterSelection = onEnterSelection,
                        onToggleSelection = onToggleSelection,
                        onToggleExpand = {},
                        onOpenReplyTarget = onOpenReplyTarget,
                        onMenu = onMenu,
                    )
                }
            }
        }
    }
}

@Composable
private fun CaptureTimeline(
    captures: List<Capture>,
    listState: LazyListState,
    backdrop: MoteBackdrop,
    topPadding: Dp,
    bottomPadding: Dp,
    groupByDay: Boolean,
    timeOf: (Capture) -> Long?,
    enabled: Boolean,
    updating: Set<String>,
    hapticsEnabled: Boolean,
    selecting: Boolean,
    selectedIds: List<String>,
    expandedIds: List<String>,
    replyTo: String?,
    byId: Map<String, Capture>,
    highlightId: String?,
    canReply: Boolean,
    onSelect: (Capture) -> Unit,
    onReply: (Capture) -> Unit,
    onArchive: (Capture) -> Unit,
    onPin: (Capture) -> Unit,
    onCopy: (Capture) -> Unit,
    onShare: (Capture) -> Unit,
    onDelete: (Capture) -> Unit,
    onEdit: (Capture) -> Unit,
    onEnterSelection: (Capture) -> Unit,
    onToggleSelection: (Capture) -> Unit,
    onToggleExpand: (Capture) -> Unit,
    onOpenReplyTarget: (Capture) -> Unit,
    onMenu: (Capture) -> Unit,
) {
    val zone = ZoneId.systemDefault()
    val today = LocalDate.now(zone)
    val groups: List<Pair<LocalDate?, List<Capture>>> = remember(captures, zone, groupByDay, timeOf) {
        if (groupByDay) {
            captures.asReversed().groupBy { timeOf(it)?.atZone(zone)?.toLocalDate() }.toList()
        } else {
            listOf(null to captures.asReversed())
        }
    }
    val gaps = remember(captures, zone, groupByDay, timeOf) {
        val result = HashMap<String, Long?>()
        if (groupByDay) {
            var previous: Long? = null
            var previousDay: LocalDate? = null
            for (capture in captures) {
                val time = timeOf(capture)
                val day = time?.atZone(zone)?.toLocalDate()
                result[capture.id] = if (time != null && previous != null && day == previousDay) time - previous else null
                if (time != null) {
                    previous = time
                    previousDay = day
                } else {
                    previous = null
                    previousDay = null
                }
            }
        }
        result
    }
    val latest = captures.lastOrNull()?.id
    // The timeline is recreated when the filter changes. Do not treat that first value as a
    // new arrival: only follow a capture that appears after this timeline was already shown.
    var observedLatest by remember { mutableStateOf(latest) }
    LaunchedEffect(latest) {
        if (latest == observedLatest) return@LaunchedEffect
        observedLatest = latest
        // Re-check at execution time. A value captured during composition can still be
        // true when a reply jump has just started scrolling, which would yank the list back.
        if (listState.firstVisibleItemIndex == 0 &&
            listState.firstVisibleItemScrollOffset == 0 &&
            !listState.isScrollInProgress
        ) {
            listState.scrollToItem(0)
        }
    }
    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
        contentAlignment = Alignment.TopCenter,
    ) {
        Box(
            Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)),
            contentAlignment = Alignment.TopCenter,
        ) {
            LazyColumn(
                Modifier.widthIn(max = 680.dp).fillMaxSize(),
                state = listState,
                reverseLayout = true,
                contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = topPadding, bottom = bottomPadding),
                verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.Bottom),
            ) {
                groups.forEach { (day, entries) ->
                    items(entries, key = Capture::id, contentType = { "capture" }) { capture ->
                        CaptureRow(
                            capture = capture,
                            timeMicros = timeOf(capture),
                            enabled = enabled && capture.id !in updating,
                            canReply = canReply && capture.id !in updating,
                            hapticsEnabled = hapticsEnabled,
                            gapBeforeMicros = gaps[capture.id],
                            selecting = selecting,
                            selected = capture.id in selectedIds,
                            expanded = capture.id in expandedIds,
                            isReplyTarget = replyTo == capture.id,
                            replyTarget = capture.replyTo?.let(byId::get),
                            highlighted = capture.id == highlightId,
                            onSelect = onSelect,
                            onReply = onReply,
                            onArchive = onArchive,
                            onPin = onPin,
                            onCopy = onCopy,
                            onShare = onShare,
                            onDelete = onDelete,
                            onEdit = onEdit,
                            onEnterSelection = onEnterSelection,
                            onToggleSelection = onToggleSelection,
                            onToggleExpand = onToggleExpand,
                            onOpenReplyTarget = onOpenReplyTarget,
                            onMenu = onMenu,
                        )
                    }
                    if (groupByDay) {
                        item(key = "day:$day", contentType = "day") { TimelineDay(day, today) }
                    }
                }
            }
        }
    }
}

private fun timelineItemIndex(
    captures: List<Capture>,
    targetId: String,
    zone: ZoneId,
    groupByDay: Boolean,
    timeOf: (Capture) -> Long?,
): Int? {
    if (!groupByDay) {
        val index = captures.asReversed().indexOfFirst { it.id == targetId }
        return index.takeIf { it >= 0 }
    }
    val days = captures.asReversed().groupBy { timeOf(it)?.atZone(zone)?.toLocalDate() }
    var index = 0
    for ((_, entries) in days) {
        for (capture in entries) {
            if (capture.id == targetId) return index
            index++
        }
        index++
    }
    return null
}

/**
 * Bring one list item into the band that is not covered by the header or the dock.
 * Nothing moves when it is already there, and the correction is the smallest one that works,
 * so a tap on a visible reply quote does not scroll at all.
 */
private suspend fun revealListItem(
    list: LazyListState,
    index: Int,
    safeTop: Int,
    safeBottom: Int,
    margin: Int,
) {
    var info = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }
    if (info == null) {
        list.animateScrollToItem(index)
        info = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }
    }
    val item = info ?: return
    val delta = revealDelta(item.offset, item.size, safeTop, safeBottom, margin)
    if (delta != 0) list.animateScrollBy(delta.toFloat())
}

/** The smallest scroll that puts [itemOffset, itemOffset + itemSize] inside the safe band. */
internal fun revealDelta(
    itemOffset: Int,
    itemSize: Int,
    safeTop: Int,
    safeBottom: Int,
    margin: Int,
): Int {
    val top = safeTop + margin
    val bottom = (safeBottom - margin).coerceAtLeast(top + 1)
    return when {
        // A capture taller than the free band keeps its beginning in view.
        itemSize >= bottom - top -> itemOffset - top
        itemOffset < top -> itemOffset - top
        itemOffset + itemSize > bottom -> itemOffset + itemSize - bottom
        else -> 0
    }
}

@Composable
private fun TimelineDay(day: LocalDate?, today: LocalDate) {
    val label = when (day) {
        null -> "日時不明"
        today -> "今日"
        today.minusDays(1) -> "昨日"
        else -> if (day.year == today.year) "${day.monthValue}月${day.dayOfMonth}日" else "${day.year}年${day.monthValue}月${day.dayOfMonth}日"
    }
    val colors = MaterialTheme.colorScheme
    Box(Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 3.dp), contentAlignment = Alignment.Center) {
        Text(label, Modifier.semantics { heading() }, color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall)
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun CaptureRow(
    capture: Capture,
    timeMicros: Long?,
    enabled: Boolean,
    canReply: Boolean,
    hapticsEnabled: Boolean,
    gapBeforeMicros: Long?,
    selecting: Boolean,
    selected: Boolean,
    expanded: Boolean,
    highlighted: Boolean,
    isReplyTarget: Boolean,
    replyTarget: Capture?,
    searchExcerpt: String? = null,
    searchQuery: String = "",
    showDate: Boolean = false,
    onSelect: (Capture) -> Unit,
    onReply: (Capture) -> Unit,
    onArchive: (Capture) -> Unit,
    onPin: (Capture) -> Unit,
    onCopy: (Capture) -> Unit,
    onShare: (Capture) -> Unit,
    onDelete: (Capture) -> Unit,
    onEdit: (Capture) -> Unit,
    onEnterSelection: (Capture) -> Unit,
    onToggleSelection: (Capture) -> Unit,
    onToggleExpand: (Capture) -> Unit,
    onOpenReplyTarget: (Capture) -> Unit,
    onMenu: (Capture) -> Unit,
) {
    var foldable by remember(capture.id, capture.body) { mutableStateOf(false) }
    var bubbleWidthPx by remember(capture.id) { mutableIntStateOf(0) }
    val colors = MaterialTheme.colorScheme
    val highlightAmount by animateFloatAsState(
        if (highlighted) 1f else 0f,
        tween(durationMillis = 260),
        label = "reply highlight",
    )
    val haptics = rememberMoteHaptics(hapticsEnabled)
    val density = LocalDensity.current
    val layoutDirection = LocalLayoutDirection.current
    // Reply is a left swipe and archiving is a right swipe. SwipeToDismissBoxValue is
    // physical, so resolve it per layout direction.
    val archiveDirection = if (layoutDirection == LayoutDirection.Ltr) SwipeToDismissBoxValue.StartToEnd else SwipeToDismissBoxValue.EndToStart
    val replyDirection = if (layoutDirection == LayoutDirection.Ltr) SwipeToDismissBoxValue.EndToStart else SwipeToDismissBoxValue.StartToEnd
    // A finger distance, not a fraction of the bubble width: a one-character capture must
    // not need a shorter swipe than a seven-line one.
    val swipeThreshold = with(density) { SwipeThreshold.toPx() }
    val swipe = remember(capture.id, swipeThreshold) {
        SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, positionalThreshold = { swipeThreshold })
    }
    // Tick once when the drag becomes a commit, not when it settles: release and settle
    // already have their own visible response.
    LaunchedEffect(swipe, haptics, enabled, canReply, selecting, archiveDirection, replyDirection) {
        snapshotFlow { swipe.targetValue }
            .distinctUntilChanged()
            .collect { value ->
                val commits = when (value) {
                    archiveDirection -> enabled && !selecting
                    replyDirection -> canReply && !selecting
                    else -> false
                }
                if (commits) haptics.perform(MoteHaptic.Threshold)
            }
    }
    LaunchedEffect(swipe, swipe.settledValue) {
        when (swipe.settledValue) {
            replyDirection -> {
                if (canReply) onReply(capture)
                swipe.reset()
            }
            archiveDirection -> {
                if (enabled) onArchive(capture)
                swipe.reset()
            }
            else -> Unit
        }
    }
    val replyArmed = swipe.targetValue == replyDirection
    val archiveArmed = swipe.targetValue == archiveDirection
    val rawOffset = runCatching { swipe.requireOffset() }.getOrDefault(0f)
    val draggingToReply = if (layoutDirection == LayoutDirection.Ltr) rawOffset < 0f else rawOffset > 0f
    val dragging = kotlin.math.abs(rawOffset) > 0.5f
    val showReply = dragging && (replyArmed || (!archiveArmed && swipe.progress > .01f && draggingToReply))
    val showArchive = dragging && (archiveArmed || (!replyArmed && swipe.progress > .01f && !draggingToReply))
    val showSwipeBackground = showReply || showArchive
    val swipeColor by animateColorAsState(
        when {
            showReply -> colors.primaryContainer
            showArchive -> colors.secondaryContainer
            else -> Color.Transparent
        },
        MaterialTheme.motionScheme.fastEffectsSpec(),
        label = "swipe action",
    )
    val shape = if (capture.isLong) RoundedCornerShape(18.dp) else
        RoundedCornerShape(topStart = 17.dp, topEnd = 17.dp, bottomEnd = 7.dp, bottomStart = 17.dp)
    val searchMode = searchExcerpt != null
    val preview = remember(capture.body, capture.isLong, searchExcerpt) {
        (searchExcerpt ?: capture.body.trimStart()).ifBlank { "（本文なし）" }
    }
    val displayText = remember(preview, searchMode, searchQuery, colors) {
        if (!searchMode) {
            AnnotatedString(preview)
        } else {
            buildAnnotatedString {
                append(preview)
                for (range in searchHighlightRanges(preview, searchQuery)) {
                    addStyle(
                        SpanStyle(
                            color = colors.onPrimaryContainer,
                            background = colors.primaryContainer,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        range.first,
                        range.last + 1,
                    )
                }
            }
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val gutter = 44.dp
        val bubbleMaxWidth = (maxWidth - gutter - 6.dp) * MaxTextWidthFraction
        Box(
            Modifier.fillMaxWidth().padding(top = gapPadding(gapBeforeMicros)),
            contentAlignment = Alignment.BottomEnd,
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.Bottom,
            ) {
                CaptureTimeGutter(capture, timeMicros, selected, Modifier.width(gutter), showDate = showDate)
                Box(Modifier.widthIn(max = bubbleMaxWidth)) {
                    SwipeToDismissBox(
                state = swipe,
                modifier = Modifier.clip(shape),
                enableDismissFromStartToEnd = enabled && !selecting,
                enableDismissFromEndToStart = canReply && !selecting,
                gesturesEnabled = !selecting,
                backgroundContent = {
                    if (showSwipeBackground && bubbleWidthPx > 0) {
                        val pillWidth = with(density) { bubbleWidthPx.toDp() }
                        // Keep the 15.dp inset whenever the pill is wide enough; narrow
                        // captures get as much room as the pill has so the icon is not cut.
                        val iconInset = minOf(15.dp, ((pillWidth - 18.dp) / 2).coerceAtLeast(0.dp))
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.CenterEnd) {
                            Box(
                                Modifier.width(pillWidth).fillMaxHeight()
                                    .clip(shape).background(swipeColor)
                                    .padding(horizontal = iconInset)
                                    .clearAndSetSemantics {},
                                contentAlignment = if (showReply) Alignment.CenterEnd else Alignment.CenterStart,
                            ) {
                                val tint = if (showReply) colors.onPrimaryContainer else colors.onSecondaryContainer
                                MoteIcon(
                                    if (showReply) MoteGlyph.Reply else if (capture.archived) MoteGlyph.Restore else MoteGlyph.Archive,
                                    if (showReply) "返信" else archiveLabel(capture),
                                    Modifier.size(18.dp),
                                    tint,
                                )
                            }
                        }
                    }
                },
            ) {
                Box(Modifier.widthIn(min = MinSwipeSurface), contentAlignment = Alignment.CenterEnd) {
                    // The photo copies on a long press; a plain tap still does what the
                    // bubble does, so the row keeps its tap target.
                    val openCapture = {
                        when {
                            selecting -> if (!capture.isLong) onToggleSelection(capture)
                            searchMode -> onSelect(capture)
                            capture.isLong -> onSelect(capture)
                            expanded -> onSelect(capture)
                            foldable -> onToggleExpand(capture)
                            else -> onSelect(capture)
                        }
                    }
                    Surface(
                        modifier = Modifier
                            .then(if (capture.isLong) Modifier.fillMaxWidth() else Modifier.widthIn(max = bubbleMaxWidth))
                            .onSizeChanged { bubbleWidthPx = it.width }
                            .clip(shape)
                            .combinedClickable(
                                enabled = !(selecting && capture.isLong),
                                hapticFeedbackEnabled = hapticsEnabled && !selecting,
                                onClickLabel = when {
                                    selecting -> "選択"
                                    capture.isLong -> "long capture を開く"
                                    expanded -> "詳細を開く"
                                    foldable -> "全文を表示"
                                    else -> "short capture を開く"
                                },
                                onClick = openCapture,
                                onLongClickLabel = if (selecting) "選択を切り替える" else "capture の操作",
                                onLongClick = {
                                    if (selecting) {
                                        if (!capture.isLong) onToggleSelection(capture)
                                    } else {
                                        onMenu(capture)
                                    }
                                },
                            )
                            .then(if (isReplyTarget) Modifier.border(1.5.dp, colors.primary, shape) else Modifier),
                        shape = shape,
                        color = when {
                            selecting && selected -> colors.primaryContainer
                            capture.isLong -> colors.surfaceContainer
                            else -> colors.surfaceContainerHigh
                        },
                        border = when {
                            highlighted || highlightAmount > .01f -> BorderStroke(1.5.dp, colors.primary.copy(alpha = highlightAmount))
                            capture.isLong -> BorderStroke(1.dp, colors.outlineVariant)
                            else -> null
                        },
                    ) {
                        Column(
                            Modifier.padding(horizontal = 12.dp, vertical = if (capture.isLong) 10.dp else 7.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            if (capture.isLong) {
                                Text(
                                    if (capture.sessionOpen) "long capture・下書き" else "long capture",
                                    color = colors.primary, style = MaterialTheme.typography.labelSmall,
                                )
                            }
                            if (capture.replyTo != null) {
                                ReplyQuote(
                                    target = replyTarget,
                                    onOpen = if (selecting) null else replyTarget?.let { target -> { onOpenReplyTarget(target) } },
                                )
                            }
                            capture.photoId?.let { CapturePhoto(it, draft = false, ready = enabled, onClick = openCapture) }
                            if (capture.isLong) {
                                Text(
                                    displayText,
                                    style = MaterialTheme.typography.bodyMedium,
                                    maxLines = 3,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            } else {
                                if (searchMode || capture.body.isNotBlank() || capture.photoId == null) Text(
                                    text = displayText,
                                    style = MaterialTheme.typography.bodyMedium,
                                    maxLines = when {
                                        searchMode -> SearchShortLines
                                        expanded -> Int.MAX_VALUE
                                        else -> CollapsedShortLines
                                    },
                                    overflow = if (!searchMode && expanded) TextOverflow.Clip else TextOverflow.Ellipsis,
                                    onTextLayout = { layout ->
                                        if (!searchMode && !expanded) foldable = layout.hasVisualOverflow
                                    },
                                )
                                if (!selecting && !searchMode) {
                                    when {
                                        expanded -> {
                                            TextButton(
                                                onClick = { onToggleExpand(capture) },
                                                modifier = Modifier.align(Alignment.End).heightIn(min = 28.dp),
                                                contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                            ) {
                                                MoteIcon(MoteGlyph.Fold, null, Modifier.size(15.dp))
                                                Spacer(Modifier.width(4.dp))
                                                Text("折りたたむ", style = MaterialTheme.typography.labelSmall)
                                            }
                                        }
                                        foldable -> {
                                            IconButton(
                                                onClick = { onToggleExpand(capture) },
                                                modifier = Modifier.align(Alignment.End).size(28.dp),
                                            ) { MoteIcon(MoteGlyph.Unfold, "全文を表示", Modifier.size(16.dp), colors.primary) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        }
    }
}
}

@Composable
private fun ReplyQuote(target: Capture?, onOpen: (() -> Unit)?) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = if (onOpen != null) 36.dp else 24.dp)
            .clip(RoundedCornerShape(10.dp))
            .then(if (onOpen != null) Modifier.clickable(onClick = onOpen) else Modifier)
            .padding(horizontal = 2.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        MoteIcon(
            MoteGlyph.Reply,
            if (target == null) "返信元が見つかりません" else "元のメッセージを表示",
            Modifier.size(16.dp),
            if (target == null) colors.onSurfaceVariant.copy(alpha = .6f) else colors.primary,
        )
        Text(
            text = if (target == null) "元の capture は見つかりません" else previewOf(target.body),
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.labelSmall,
            color = if (target == null) colors.onSurfaceVariant.copy(alpha = .7f) else colors.onSurfaceVariant,
        )
    }
}

@Composable
private fun CaptureTimeGutter(
    capture: Capture,
    timeMicros: Long?,
    selected: Boolean,
    modifier: Modifier = Modifier,
    showDate: Boolean = false,
) {
    val colors = MaterialTheme.colorScheme
    val zone = ZoneId.systemDefault()
    val zoned = timeMicros?.atZone(zone)
    val time = zoned?.format(shortTime) ?: "—"
    val markers = capture.pinned || capture.replyTo != null || selected || capture.conflicted
    Column(
        modifier.padding(bottom = 7.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        if (markers) {
            Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
                if (capture.pinned) MoteIcon(MoteGlyph.Pin, "ピン留め済み", Modifier.size(9.dp), colors.primary)
                if (capture.replyTo != null) MoteIcon(MoteGlyph.Reply, "返信", Modifier.size(9.dp), colors.primary)
                if (capture.conflicted) MoteIcon(MoteGlyph.Alert, "競合", Modifier.size(9.dp), colors.error)
                if (selected) MoteIcon(MoteGlyph.Check, "選択中", Modifier.size(9.dp), colors.primary)
            }
        }
        if (showDate && zoned != null && zoned.toLocalDate() != LocalDate.now(zone)) {
            Text(
                "${zoned.monthValue}/${zoned.dayOfMonth}",
                color = colors.onSurfaceVariant.copy(alpha = .78f),
                style = MaterialTheme.typography.labelSmall,
                maxLines = 1,
            )
        }
        Text(time, color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall, maxLines = 1)
    }
}

@Composable
private fun CaptureMetadata(capture: Capture) {
    val date = capture.createdAtMicros?.atZone(ZoneId.systemDefault())
    val time = date?.format(detailTime) ?: "日時不明"
    val labels = buildList {
        add(time)
        if (capture.sessionOpen) add("下書き")
        if (capture.pinned) add("ピン留め済み")
    }
    Text(labels.joinToString("  ·  "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun CaptureDetail(
    capture: Capture,
    byId: Map<String, Capture>,
    backdrop: MoteBackdrop,
    topPadding: Dp,
    bottomPadding: Dp,
    onOpenReplyTarget: (Capture) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    var resolveFailed by remember(capture.id) { mutableStateOf(false) }
    val body = capture.body.ifBlank { "（本文なし）" }
    val slices = remember(body, capture.isLong) { if (capture.isLong) threadSlices(body) else emptyList() }
    val replyTarget = capture.replyTo?.let(byId::get)
    Box(
        Modifier.fillMaxSize().background(colors.background)
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)),
        contentAlignment = Alignment.TopCenter,
    ) {
        SelectionContainer(Modifier.widthIn(max = 680.dp).fillMaxSize()) {
            LazyColumn(
                contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = topPadding, bottom = bottomPadding),
            ) {
                capture.photoId?.let { id -> item(key = "photo") { CapturePhoto(id, draft = false, ready = true) } }
                item(key = "metadata") {
                    Column(Modifier.padding(bottom = 14.dp)) { CaptureMetadata(capture) }
                }
                if (capture.conflicted) {
                    item(key = "conflict") {
                        ConflictNotice(
                            capture = capture,
                            failed = resolveFailed,
                            onResolve = { resolveFailed = !NodeConflicts.open(context, capture.id) },
                            modifier = Modifier.padding(bottom = 14.dp),
                        )
                    }
                }
                if (capture.replyTo != null) {
                    item(key = "reply") {
                        Box(Modifier.padding(bottom = 14.dp)) {
                            ReplyQuote(
                                target = replyTarget,
                                onOpen = replyTarget?.let { target -> { onOpenReplyTarget(target) } },
                            )
                        }
                    }
                }
                if (capture.isLong) {
                    items(slices, key = { it.start }) { slice -> LongCaptureThreadSlice(body, slice) }
                } else {
                    item(key = "body") { Text(body, style = MaterialTheme.typography.bodyLarge, color = colors.onSurface) }
                }
            }
        }
    }
}

@Composable
private fun ConflictNotice(
    capture: Capture,
    failed: Boolean,
    onResolve: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val labels =
        capture.conflictFields.sorted().map { field ->
            when (field) {
                "body" -> "本文"
                "kinds" -> "種類"
                else -> field.replace('/', '.')
            }
        } + if (capture.deletionConflict) listOf("削除と編集") else emptyList()
    Row(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(colors.surfaceContainerHigh)
            .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        MoteIcon(MoteGlyph.Alert, null, Modifier.size(16.dp), colors.error)
        Spacer(Modifier.width(8.dp))
        Column(Modifier.weight(1f)) {
            Text("競合", color = colors.error, style = MaterialTheme.typography.labelLarge)
            if (labels.isNotEmpty()) {
                Text(
                    labels.joinToString("、"),
                    color = colors.onSurfaceVariant,
                    style = MaterialTheme.typography.labelSmall,
                )
            }
            if (failed) {
                Text(
                    "ノードアプリを開けません",
                    color = colors.error,
                    style = MaterialTheme.typography.labelSmall,
                )
            }
        }
        TextButton(onClick = onResolve) { Text("解決") }
    }
}

@Composable
private fun DetailActions(
    capture: Capture,
    canMutate: Boolean,
    inFlight: Boolean,
    onCopy: () -> Unit,
    onShare: () -> Unit,
    onArchive: () -> Unit,
    onPin: () -> Unit,
    onSnooze: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val enabled = canMutate && !inFlight
    Box(modifier.fillMaxWidth().background(colors.surfaceContainer)) {
        Row(
            Modifier.fillMaxWidth()
                .windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .padding(horizontal = 12.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            DetailAction(MoteGlyph.Archive, if (capture.archived) "戻す" else "アーカイブ", enabled, onArchive)
            DetailAction(MoteGlyph.Snooze, "スヌーズ", enabled && !capture.archived, onSnooze)
            DetailAction(MoteGlyph.Share, "共有", capture.body.isNotEmpty(), onShare)
            DetailAction(MoteGlyph.Pin, if (capture.pinned) "ピン解除" else "ピン", enabled, onPin)
            DetailAction(MoteGlyph.Copy, "コピー", capture.body.isNotEmpty(), onCopy)
        }
    }
}

@Composable
private fun RowScope.DetailAction(glyph: MoteGlyph, label: String, enabled: Boolean, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Column(
        Modifier.weight(1f).clip(RoundedCornerShape(14.dp)).clickable(enabled = enabled, onClick = onClick)
            .padding(vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        MoteIcon(glyph, null, Modifier.size(20.dp), if (enabled) colors.onSurfaceVariant else colors.onSurfaceVariant.copy(alpha = .38f))
        Text(
            label,
            style = MaterialTheme.typography.labelSmall,
            color = if (enabled) colors.onSurface else colors.onSurfaceVariant.copy(alpha = .38f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
        )
    }
}

@Composable
private fun SelectionDock(
    count: Int,
    canPush: Boolean,
    onCancel: () -> Unit,
    onPush: () -> Unit,
    canCopyToWiki: Boolean,
    onWiki: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        modifier = modifier,
        color = colors.surfaceContainer,
        contentColor = colors.onSurface,
    ) {
        Row(
            Modifier.fillMaxWidth()
                .windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .heightIn(min = 62.dp)
                .padding(start = 4.dp, end = 10.dp, bottom = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            IconButton(onClick = onCancel) { MoteIcon(MoteGlyph.Close, "選択をやめる") }
            Text("${count}件", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            FilledTonalButton(
                onClick = onPush,
                enabled = canPush,
                contentPadding = PaddingValues(horizontal = 12.dp),
            ) {
                MoteIcon(MoteGlyph.Expand, null, Modifier.size(17.dp))
                Spacer(Modifier.width(5.dp))
                Text("long capture へ")
            }
            if (onWiki != null) {
                TextButton(onClick = onWiki, enabled = canCopyToWiki) { Text("Wiki へ") }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CaptureActionSheet(
    capture: Capture,
    enabled: Boolean,
    canReply: Boolean,
    onDismiss: () -> Unit,
    onReply: () -> Unit,
    onEdit: () -> Unit,
    onDetail: () -> Unit,
    onSelect: () -> Unit,
    onPin: () -> Unit,
    onSnooze: () -> Unit,
    onCopy: () -> Unit,
    onShare: () -> Unit,
    onArchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var acting by remember { mutableStateOf(false) }
    fun act(action: () -> Unit) {
        if (acting) return
        acting = true
        onDismiss()
        action()
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        sheetMaxWidth = 560.dp,
        scrimColor = Color.Black.copy(alpha = .45f),
        containerColor = colors.surfaceContainer,
        dragHandle = { androidx.compose.material3.BottomSheetDefaults.DragHandle() },
    ) {
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 8.dp),
        ) {
            Text(
                previewOf(capture.body),
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.onSurfaceVariant,
            )
            SheetAction(MoteGlyph.Reply, "返信", canReply) { act(onReply) }
            if (!capture.isLong) {
                SheetAction(MoteGlyph.Edit, "編集", enabled) { act(onEdit) }
            }
            SheetAction(MoteGlyph.Copy, "コピー", capture.body.isNotEmpty()) { act(onCopy) }
            SheetAction(MoteGlyph.Share, "共有", capture.body.isNotEmpty()) { act(onShare) }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(MoteGlyph.Expand, "詳細") { act(onDetail) }
            if (!capture.isLong) {
                SheetAction(MoteGlyph.Check, "選択") { act(onSelect) }
            }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(MoteGlyph.Pin, pinLabel(capture), enabled) { act(onPin) }
            SheetAction(MoteGlyph.Snooze, "スヌーズ", enabled && !capture.archived) { act(onSnooze) }
            SheetAction(if (capture.archived) MoteGlyph.Restore else MoteGlyph.Archive, archiveLabel(capture), enabled) { act(onArchive) }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(
                MoteGlyph.Delete,
                if (capture.sessionOpen) "下書きを削除…" else "削除…",
                enabled,
                destructive = true,
            ) { act(onDelete) }
        }
    }
}

@Composable
private fun SheetAction(
    glyph: MoteGlyph,
    label: String,
    enabled: Boolean = true,
    destructive: Boolean = false,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val tint = when {
        destructive && enabled -> colors.error
        else -> colors.onSurfaceVariant.copy(alpha = if (enabled) 1f else .38f)
    }
    val contentColor = when {
        !enabled -> colors.onSurface.copy(alpha = .38f)
        destructive -> colors.error
        else -> colors.onSurface
    }
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 46.dp)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        MoteIcon(glyph, null, Modifier.size(20.dp), tint)
        Text(label, style = MaterialTheme.typography.bodyLarge, color = contentColor)
    }
}

internal data class SnoozePreset(val label: String, val atMicros: Long)

internal fun snoozePresets(
    nowMicros: Long,
    zone: ZoneId = ZoneId.systemDefault(),
): List<SnoozePreset> {
    val today = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone).toLocalDate()
    fun morning(days: Long): Long =
        today.plusDays(days).atTime(9, 0).atZone(zone).toInstant().toEpochMilli() * 1_000L
    return listOf(
        SnoozePreset("明日の朝", morning(1)),
        SnoozePreset("3日後の朝", morning(3)),
        SnoozePreset("1週間後の朝", morning(7)),
        SnoozePreset("2週間後の朝", morning(14)),
    )
}

internal fun snoozeWhen(
    atMicros: Long,
    nowMicros: Long,
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    val at = Instant.ofEpochMilli(atMicros / 1_000L).atZone(zone)
    val today = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone).toLocalDate()
    val time = at.format(shortTime)
    return when (at.toLocalDate()) {
        today -> "今日 $time"
        today.plusDays(1) -> "明日 $time"
        else -> "${at.monthValue}月${at.dayOfMonth}日 $time"
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SnoozeSheet(
    capture: Capture,
    nowMicros: Long,
    onDismiss: () -> Unit,
    onSnooze: (Long?) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var showPicker by remember { mutableStateOf(false) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        sheetMaxWidth = 560.dp,
        scrimColor = Color.Black.copy(alpha = .45f),
        containerColor = colors.surfaceContainer,
        dragHandle = { androidx.compose.material3.BottomSheetDefaults.DragHandle() },
    ) {
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 12.dp),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                MoteIcon(MoteGlyph.Snooze, null, Modifier.size(20.dp), colors.primary)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text("スヌーズ", style = MaterialTheme.typography.titleMedium)
                    Text(
                        previewOf(capture.body),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.onSurfaceVariant,
                    )
                }
            }
            snoozePresets(nowMicros).forEach { preset ->
                SnoozeRow(preset.label, snoozeWhen(preset.atMicros, nowMicros)) {
                    onSnooze(preset.atMicros)
                }
            }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SnoozeRow("日時を指定", null) { showPicker = true }
            capture.snoozedUntilMicros?.let { until ->
                SnoozeRow("スヌーズ解除", snoozeWhen(until, nowMicros)) { onSnooze(null) }
            }
        }
    }
    if (showPicker) {
        SnoozeDateTimeDialog(
            nowMicros = nowMicros,
            onDismiss = { showPicker = false },
            onPicked = { until ->
                showPicker = false
                onSnooze(until)
            },
        )
    }
}

@Composable
private fun SnoozeRow(label: String, whenText: String?, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        if (whenText != null) {
            Text(whenText, style = MaterialTheme.typography.labelMedium, color = colors.onSurfaceVariant)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WikiCopyDateDialog(
    enabled: Boolean,
    onDismiss: () -> Unit,
    onDate: (LocalDate) -> Unit,
) {
    val today = LocalDate.now()
    var showCalendar by rememberSaveable { mutableStateOf(false) }
    if (showCalendar) {
        val date = rememberDatePickerState(
            initialSelectedDateMillis = today.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
        )
        DatePickerDialog(
            onDismissRequest = onDismiss,
            confirmButton = {
                val millis = date.selectedDateMillis
                TextButton(
                    enabled = enabled && millis != null,
                    onClick = {
                        millis?.let { onDate(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate()) }
                    },
                ) { Text("送る") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        ) {
            DatePicker(state = date)
        }
    } else {
        AlertDialog(
            onDismissRequest = onDismiss,
            title = { Text("掲載日") },
            text = {
                Column {
                    TextButton(onClick = { onDate(today) }, enabled = enabled) { Text("今日") }
                    TextButton(onClick = { onDate(today.minusDays(1)) }, enabled = enabled) { Text("昨日") }
                    TextButton(onClick = { showCalendar = true }, enabled = enabled) { Text("日付を選ぶ") }
                }
            },
            confirmButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SnoozeDateTimeDialog(
    nowMicros: Long,
    onDismiss: () -> Unit,
    onPicked: (Long) -> Unit,
) {
    val zone = ZoneId.systemDefault()
    val now = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone)
    var pickedDate by remember { mutableStateOf(now.toLocalDate()) }
    var showTime by remember { mutableStateOf(false) }
    val dateState = rememberDatePickerState(
        initialSelectedDateMillis = pickedDate.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
    )
    if (!showTime) {
        DatePickerDialog(
            onDismissRequest = onDismiss,
            confirmButton = {
                TextButton(onClick = {
                    val millis = dateState.selectedDateMillis ?: return@TextButton
                    pickedDate = Instant.ofEpochMilli(millis).atZone(ZoneOffset.UTC).toLocalDate()
                    showTime = true
                }) { Text("次へ") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        ) {
            DatePicker(
                state = dateState,
                title = { Text("日付", Modifier.padding(start = 24.dp, top = 16.dp)) },
                headline = null,
                showModeToggle = false,
            )
        }
    } else {
        val default = when {
            pickedDate != now.toLocalDate() -> pickedDate.atTime(9, 0).atZone(zone)
            now.plusHours(1).toLocalDate() == pickedDate -> now.plusHours(1)
            else -> pickedDate.atTime(23, 59).atZone(zone)
        }
        val timeState = rememberTimePickerState(
            initialHour = default.hour,
            initialMinute = default.minute,
            is24Hour = true,
        )
        val until = pickedDate.atTime(timeState.hour, timeState.minute)
            .atZone(zone).toInstant().toEpochMilli() * 1_000L
        val valid = until > nowMicros
        AlertDialog(
            onDismissRequest = onDismiss,
            title = { Text("時刻") },
            text = {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    TimeInput(state = timeState)
                    if (!valid) {
                        Text(
                            "未来の日時を選んでください",
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.labelSmall,
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(enabled = valid, onClick = { onPicked(until) }) { Text("設定") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        )
    }
}

@Composable
private fun DeleteCaptureDialog(capture: Capture, enabled: Boolean, onCancel: () -> Unit, onConfirm: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    AlertDialog(
        onDismissRequest = onCancel,
        icon = { MoteIcon(MoteGlyph.Delete, null, tint = colors.error) },
        text = { Text("削除しますか？") },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = enabled,
                colors = ButtonDefaults.buttonColors(containerColor = colors.errorContainer, contentColor = colors.onErrorContainer),
            ) { Text("削除") }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text("キャンセル") } },
    )
}

@Composable
private fun Modifier.dismissInputOnTap(onDismiss: () -> Unit): Modifier {
    return pointerInput(Unit) {
        detectTapGestures { onDismiss() }
    }
}

internal fun previewOf(body: String): String {
    val singleLine = body.trim().replace('\n', ' ').replace('\r', ' ')
    if (singleLine.length <= 72) return singleLine.ifBlank { "（本文なし）" }
    return singleLine.take(if (singleLine[72].isLowSurrogate()) 71 else 72) + "…"
}

private fun archiveLabel(capture: Capture) = if (capture.archived) "Inbox に戻す" else "アーカイブ"
private fun pinLabel(capture: Capture) = if (capture.pinned) "ピン留め解除" else "ピン留め"
private val shortTime = DateTimeFormatter.ofPattern("HH:mm")
private val detailTime = DateTimeFormatter.ofPattern("yyyy/MM/dd  HH:mm")

private fun Long.atZone(zone: ZoneId): ZonedDateTime =
    Instant.ofEpochSecond(Math.floorDiv(this, 1_000_000L), Math.floorMod(this, 1_000_000L) * 1_000L).atZone(zone)

private fun copyCapture(context: Context, text: String) {
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Mote", text))
    if (android.os.Build.VERSION.SDK_INT < 33) android.widget.Toast.makeText(context, "コピーしました", android.widget.Toast.LENGTH_SHORT).show()
}

private fun shareCapture(context: Context, text: String) {
    val payload = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    context.startActivity(Intent.createChooser(payload, null))
}
