package org.harmion.mote

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.harmion.sdk.NodeConflicts

@Composable
internal fun DetailHeader(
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
internal fun CaptureDetail(
    capture: Capture,
    byId: Map<String, Capture>,
    backdrop: MoteBackdrop,
    topPadding: Dp,
    bottomPadding: Dp,
    previews: Map<String, LinkPreviewState>,
    onLinkPreview: (String) -> Unit,
    onOpenReplyTarget: (Capture) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    var resolveFailed by remember(capture.id) { mutableStateOf(false) }
    val body = capture.body.ifBlank { "（本文なし）" }
    val slices = remember(body, capture.isLong) { if (capture.isLong) threadSlices(body) else emptyList() }
    val replyTarget = capture.replyTo?.let(byId::get)
    val firstLink = remember(capture.body) { firstUrl(capture.body) }
    val preview = rememberLinkPreview(firstLink, previews, onLinkPreview)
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
                    item(key = "body") {
                        LinkifiedText(
                            body,
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.onSurface,
                        )
                    }
                }
                if (preview != null) {
                    item(key = "link-preview") {
                        LinkPreviewCard(
                            preview,
                            large = true,
                            showHost = true,
                            modifier = Modifier.padding(top = 12.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun ConflictNotice(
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
internal fun DetailActions(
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
internal fun RowScope.DetailAction(glyph: MoteGlyph, label: String, enabled: Boolean, onClick: () -> Unit) {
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
internal fun SelectionDock(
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
