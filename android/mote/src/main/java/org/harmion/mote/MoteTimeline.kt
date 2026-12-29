package org.harmion.mote

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.withContext

internal const val CollapsedShortLines = 7
internal const val SearchShortLines = 4
internal const val MaxTextWidthFraction = .97f

// A fixed finger distance keeps short and long captures equally easy to dismiss.
internal val SwipeThreshold = 48.dp

// The swipe surface must outrun the threshold even when the bubble is only one character
// wide; the extra width is transparent and never part of the bubble.
internal val MinSwipeSurface = 56.dp

internal fun gapPadding(micros: Long?): Dp = when {
    micros == null || micros < 15L * 60 * 1_000_000 -> 0.dp
    micros < 2L * 60 * 60 * 1_000_000 -> 8.dp
    else -> 18.dp
}

/** Day groups and the same-day gap of each row, derived off the UI thread. */
internal data class TimelineGroups(
    val groups: List<Pair<LocalDate?, List<TimelineEntry>>>,
    val gaps: Map<String, Long?>,
)

internal fun deriveTimelineGroups(
    entries: List<TimelineEntry>,
    zone: ZoneId,
    groupByDay: Boolean,
    timeOf: (Capture) -> Long?,
): TimelineGroups {
    val groups =
        if (groupByDay) {
            entries.asReversed().groupBy { timeOf(it.capture)?.atZone(zone)?.toLocalDate() }.toList()
        } else {
            listOf(null to entries.asReversed())
        }
    val gaps = HashMap<String, Long?>()
    if (groupByDay) {
        var previous: Long? = null
        var previousDay: LocalDate? = null
        for (entry in entries) {
            val time = timeOf(entry.capture)
            val day = time?.atZone(zone)?.toLocalDate()
            gaps[entry.key] = if (time != null && previous != null && day == previousDay) time - previous else null
            if (time != null) {
                previous = time
                previousDay = day
            } else {
                previous = null
                previousDay = null
            }
        }
    }
    return TimelineGroups(groups, gaps)
}

@Composable
internal fun CaptureTimeline(
    entries: List<TimelineEntry>,
    previews: Map<String, LinkPreviewState>,
    onLinkPreview: (String) -> Unit,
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
    onRetryPending: (String) -> Unit,
    onCancelPending: (String) -> Unit,
    onCheckPending: (String) -> Unit,
    onAdoptPending: (String) -> Unit,
) {
    val zone = ZoneId.systemDefault()
    val today = LocalDate.now(zone)
    // Grouping and gap derivation walk every row; keep it off the main thread (M-1).
    val timelineGroups by
        produceState(
            initialValue = TimelineGroups(emptyList(), emptyMap()),
            entries,
            zone,
            groupByDay,
            timeOf,
        ) {
            value =
                withContext(Dispatchers.Default) {
                    deriveTimelineGroups(entries, zone, groupByDay, timeOf)
                }
        }
    val groups = timelineGroups.groups
    val gaps = timelineGroups.gaps
    val latest = entries.lastOrNull()?.key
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
                    items(entries, key = TimelineEntry::key, contentType = { "capture" }) { entry ->
                        val capture = entry.capture
                        val pending = entry.pending
                        CaptureRow(
                            capture = capture,
                            pending = pending,
                            needsReview = entry.needsReview,
                            pendingKey = entry.pendingKey,
                            pendingCheck = entry.check,
                            previews = previews,
                            onLinkPreview = onLinkPreview,
                            timeMicros = timeOf(capture),
                            enabled = enabled && capture.id !in updating && !pending,
                            canReply = canReply && capture.id !in updating && !pending,
                            hapticsEnabled = hapticsEnabled,
                            gapBeforeMicros = gaps[entry.key],
                            selecting = selecting,
                            selected = !pending && capture.id in selectedIds,
                            expanded = !pending && capture.id in expandedIds,
                            isReplyTarget = !pending && replyTo == capture.id,
                            replyTarget = capture.replyTo?.let(byId::get),
                            highlighted = !pending && capture.id == highlightId,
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
                            onRetryPending = onRetryPending,
                            onCancelPending = onCancelPending,
                            onCheckPending = onCheckPending,
                            onAdoptPending = onAdoptPending,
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

internal fun timelineItemIndex(
    entries: List<TimelineEntry>,
    targetKey: String,
    zone: ZoneId,
    groupByDay: Boolean,
    timeOf: (Capture) -> Long?,
): Int? {
    if (!groupByDay) {
        val index = entries.asReversed().indexOfFirst { it.key == targetKey }
        return index.takeIf { it >= 0 }
    }
    val days = entries.asReversed().groupBy { timeOf(it.capture)?.atZone(zone)?.toLocalDate() }
    var index = 0
    for ((_, group) in days) {
        for (entry in group) {
            if (entry.key == targetKey) return index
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
internal suspend fun revealListItem(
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
internal fun TimelineDay(day: LocalDate?, today: LocalDate) {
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
internal fun CaptureRow(
    capture: Capture,
    pending: Boolean = false,
    needsReview: Boolean = false,
    pendingKey: String? = null,
    pendingCheck: PendingCheck = PendingCheck.Idle,
    previews: Map<String, LinkPreviewState> = emptyMap(),
    onLinkPreview: (String) -> Unit = {},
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
    onRetryPending: (String) -> Unit = {},
    onCancelPending: (String) -> Unit = {},
    onCheckPending: (String) -> Unit = {},
    onAdoptPending: (String) -> Unit = {},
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
    val highlightRanges = remember(preview, searchMode, searchQuery) {
        if (searchMode) searchHighlightRanges(preview, searchQuery) else emptyList()
    }
    val highlightStyle = remember(colors) {
        SpanStyle(
            color = colors.onPrimaryContainer,
            background = colors.primaryContainer,
            fontWeight = FontWeight.SemiBold,
        )
    }
    val firstLink = remember(capture.body, searchMode) { if (searchMode) null else firstUrl(capture.body) }
    val previewCard = rememberLinkPreview(firstLink, previews, onLinkPreview)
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
                                enabled = !pending && !(selecting && capture.isLong),
                                hapticFeedbackEnabled = hapticsEnabled && !selecting,
                                onClickLabel = when {
                                    pending -> "未送信の capture"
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
                            pending -> colors.surfaceContainerHighest
                            selecting && selected -> colors.primaryContainer
                            capture.isLong -> colors.surfaceContainer
                            else -> colors.surfaceContainerHigh
                        },
                        border = when {
                            pending -> BorderStroke(1.dp, colors.tertiary)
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
                                LinkifiedText(
                                    text = preview,
                                    style = MaterialTheme.typography.bodyMedium,
                                    maxLines = 3,
                                    overflow = TextOverflow.Ellipsis,
                                    highlightRanges = highlightRanges,
                                    highlightStyle = if (searchMode) highlightStyle else null,
                                )
                                previewCard?.let { LinkPreviewCard(it) }
                            } else {
                                if (searchMode || capture.body.isNotBlank() || capture.photoId == null) LinkifiedText(
                                    text = preview,
                                    style = MaterialTheme.typography.bodyMedium,
                                    maxLines = when {
                                        searchMode -> SearchShortLines
                                        expanded -> Int.MAX_VALUE
                                        else -> CollapsedShortLines
                                    },
                                    overflow = if (!searchMode && expanded) TextOverflow.Clip else TextOverflow.Ellipsis,
                                    highlightRanges = highlightRanges,
                                    highlightStyle = if (searchMode) highlightStyle else null,
                                    onTextLayout = { layout ->
                                        if (!searchMode && !expanded) foldable = layout.hasVisualOverflow
                                    },
                                )
                                previewCard?.let { LinkPreviewCard(it) }
                                if (!selecting && !searchMode) {
                                    when {
                                        pending -> {
                                            val key = pendingKey ?: capture.id
                                            Row(
                                                Modifier.fillMaxWidth(),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                            ) {
                                                val label = when {
                                                    !needsReview -> "未送信"
                                                    pendingCheck == PendingCheck.Matched -> "一致"
                                                    else -> "要確認"
                                                }
                                                Text(
                                                    label,
                                                    color = if (needsReview) colors.error else colors.tertiary,
                                                    style = MaterialTheme.typography.labelSmall,
                                                )
                                                Spacer(Modifier.weight(1f))
                                                when {
                                                    needsReview && pendingCheck == PendingCheck.Matched -> {
                                                        TextButton(
                                                            onClick = { onAdoptPending(key) },
                                                            modifier = Modifier.heightIn(min = 28.dp),
                                                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                                        ) { Text("現在値を採用", style = MaterialTheme.typography.labelSmall) }
                                                    }
                                                    needsReview -> {
                                                        TextButton(
                                                            onClick = { onCheckPending(key) },
                                                            enabled = pendingCheck != PendingCheck.Checking,
                                                            modifier = Modifier.heightIn(min = 28.dp),
                                                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                                        ) {
                                                            Text(
                                                                if (pendingCheck == PendingCheck.Checking) "確認中" else "確認",
                                                                style = MaterialTheme.typography.labelSmall,
                                                            )
                                                        }
                                                    }
                                                    else -> {
                                                        TextButton(
                                                            onClick = { onRetryPending(key) },
                                                            modifier = Modifier.heightIn(min = 28.dp),
                                                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                                        ) { Text("再送", style = MaterialTheme.typography.labelSmall) }
                                                    }
                                                }
                                                TextButton(
                                                    onClick = { onCancelPending(key) },
                                                    modifier = Modifier.heightIn(min = 28.dp),
                                                    contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                                ) { Text("取り消し", style = MaterialTheme.typography.labelSmall) }
                                            }
                                        }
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
internal fun ReplyQuote(target: Capture?, onOpen: (() -> Unit)?) {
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
internal fun CaptureTimeGutter(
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
internal fun CaptureMetadata(capture: Capture) {
    val date = capture.createdAtMicros?.atZone(ZoneId.systemDefault())
    val time = date?.format(detailTime) ?: "日時不明"
    val labels = buildList {
        add(time)
        if (capture.sessionOpen) add("下書き")
        if (capture.pinned) add("ピン留め済み")
    }
    Text(labels.joinToString("  ·  "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
