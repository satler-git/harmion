package org.harmion.mote

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp

@Composable
internal fun HomeHeader(
    state: MoteUiState,
    searchActive: Boolean,
    searchQuery: String,
    searchFocus: FocusRequester,
    onOpenSearch: () -> Unit,
    onCloseSearch: () -> Unit,
    onSearchFocusChanged: (Boolean) -> Unit,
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
                    onFocusChanged = onSearchFocusChanged,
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
internal fun HeaderStatus(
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
internal fun SyncButton(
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
internal fun CachedReconnectChip(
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
internal fun MessageBanner(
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
internal fun ConnectionStatus(connection: MoteConnection, onAuthorize: () -> Unit, modifier: Modifier) {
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
internal fun CenteredState(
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
internal fun BoxWithSafeHorizontal(modifier: Modifier, content: @Composable BoxScope.() -> Unit) {
    Box(modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)), content = content)
}
