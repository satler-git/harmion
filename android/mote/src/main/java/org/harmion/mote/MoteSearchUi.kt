package org.harmion.mote

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

@Composable
internal fun SearchEntry(onClick: () -> Unit, modifier: Modifier = Modifier) {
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
internal fun SearchField(
    value: String,
    onValueChange: (String) -> Unit,
    focusRequester: FocusRequester,
    onFocusChanged: (Boolean) -> Unit = {},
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
    LaunchedEffect(focused) {
        onFocusChanged(focused)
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
internal fun SearchMessage(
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
@Composable
internal fun SearchFilterDock(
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
internal fun SearchResults(
    hits: List<CaptureSearchHit>,
    query: String,
    byId: Map<String, Capture>,
    previews: Map<String, LinkPreviewState>,
    onLinkPreview: (String) -> Unit,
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
                        previews = previews,
                        onLinkPreview = onLinkPreview,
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
