package org.harmion.mote

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imeAnimationTarget
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalIconToggleButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun HomeDock(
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
internal fun CollapsibleFilterBlock(content: @Composable ColumnScope.() -> Unit) {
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

internal fun Modifier.collapseTo(fraction: Float): Modifier = layout { measurable, constraints ->
    val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
    val height = (placeable.height * fraction).roundToInt().coerceIn(0, placeable.height)
    layout(placeable.width, height) {
        // Keep the row next to the composer visible; the long-draft card above it clips first.
        placeable.place(0, height - placeable.height)
    }
}

@Composable
internal fun LongDraftCard(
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
internal fun FilterRow(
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
internal fun ReplyComposerStrip(target: Capture?, missing: Boolean, onCancel: () -> Unit) {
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
