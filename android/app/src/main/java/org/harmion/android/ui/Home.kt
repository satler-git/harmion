package org.harmion.android.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CloudDone
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.Group
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.harmion.android.core.NodePhase
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.runCatchingCancellable
import org.harmion.android.core.SyncBlockCode
import org.harmion.android.core.RuntimeSnapshot
import org.harmion.android.core.readSyncOutcome
import org.harmion.android.ui.theme.HarmionSuccess

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun HomeScreen(
    controller: NodeRuntimeController,
    snapshot: RuntimeSnapshot?,
    onOpenConflicts: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var phase by remember { mutableStateOf(SyncActionPhase.Idle) }
    var feedback by remember { mutableStateOf<String?>(null) }
    var feedbackIsError by remember { mutableStateOf(false) }
    var attempt by remember { mutableIntStateOf(0) }
    val health by controller.health.collectAsStateWithLifecycle()
    var recovering by remember { mutableStateOf(false) }

    fun recover() {
        if (recovering) return
        recovering = true
        scope.launch {
            runCatchingCancellable { controller.restart() }
            recovering = false
        }
    }

    val running = snapshot?.running == true
    // sync.enabled in the status snapshot is fixed at runtime start. Use the
    // user setting for the switch state, and ignore a stale auto-sync block
    // while the setting is already on.
    val autoSyncEnabled = controller.settings().autoSync
    val blocked =
        snapshot?.syncBlockedCode?.takeUnless {
            it == SyncBlockCode.AUTO_SYNC_DISABLED && autoSyncEnabled
        }
    val autoSyncOff = !autoSyncEnabled
    val blockedReason =
        snapshot?.syncBlockedMessage?.takeIf { it.isNotBlank() } ?: syncBlockedLabel(blocked)
    val inFlight = snapshot?.inflight?.isNotEmpty() == true
    val statusTitle =
        when {
            health.phase == NodePhase.STARTING -> "起動しています"
            health.phase == NodePhase.FAILED -> "起動できません"
            !running -> "停止中"
            autoSyncOff -> "手動同期のみ"
            blocked != null -> "同期を待機中"
            inFlight -> "同期しています"
            else -> "待機中"
        }
    val statusBody =
        when {
            inFlight -> "${snapshot.inflight.size} 台と同期中"
            else -> null
        }

    fun startSync() {
        val current = ++attempt
        phase = SyncActionPhase.Running
        feedback = null
        feedbackIsError = false
        scope.launch {
            val result = runCatchingCancellable { controller.syncNow(force = true) }
            if (current != attempt) return@launch
            result
                .onSuccess { reply ->
                    val outcome = readSyncOutcome(reply)
                    val total = outcome.synced + outcome.unreachable + outcome.failed
                    when {
                        outcome.failed > 0 -> {
                            phase = SyncActionPhase.Idle
                            feedbackIsError = true
                            feedback =
                                if (outcome.synced == 0) {
                                    "同期できませんでした（${outcome.failed} 台で失敗）"
                                } else {
                                    "一部の peer と同期できませんでした" +
                                        "（${outcome.failed}/$total 台）"
                                }
                        }
                        outcome.unreachable > 0 -> {
                            phase = SyncActionPhase.Idle
                            feedbackIsError = false
                            feedback =
                                if (outcome.synced == 0) {
                                    "接続できませんでした（${outcome.unreachable} 台）"
                                } else {
                                    "同期しました（${outcome.unreachable} 台に接続できません）"
                                }
                        }
                        outcome.synced == 0 -> {
                            phase = SyncActionPhase.Idle
                            feedbackIsError = false
                            feedback = "同期対象の peer がいません。"
                        }
                        else -> {
                            phase = SyncActionPhase.Done
                            delay(SUCCESS_DISPLAY_MILLIS)
                            if (current == attempt) phase = SyncActionPhase.Idle
                        }
                    }
                }
                .onFailure {
                    phase = SyncActionPhase.Idle
                    feedbackIsError = true
                    feedback = "同期できませんでした: ${errorLabel(it)}"
                }
        }
    }

    LazyColumn(
        modifier = Modifier.fillMaxWidth(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item {
            Surface(
                shape = MaterialTheme.shapes.extraLarge,
                color = MaterialTheme.colorScheme.primaryContainer,
                contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier =
                        Modifier.background(
                            Brush.linearGradient(
                                listOf(
                                    MaterialTheme.colorScheme.primaryContainer,
                                    MaterialTheme.colorScheme.tertiaryContainer,
                                ),
                            ),
                        ).padding(24.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        if (inFlight) {
                            LoadingIndicator(modifier = Modifier.size(34.dp))
                        } else {
                            Icon(
                                if (running) Icons.Rounded.CloudDone else Icons.Rounded.CloudOff,
                                contentDescription = null,
                                modifier = Modifier.size(34.dp),
                            )
                        }
                        Column {
                            Text(
                                shortId(snapshot?.clusterId),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.75f),
                            )
                            Text(
                                statusTitle,
                                style = MaterialTheme.typography.headlineSmall,
                                fontWeight = FontWeight.Bold,
                            )
                        }
                    }
                    statusBody?.let {
                        Text(
                            it,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.85f),
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        StatusPill(
                            text = membershipLabel(snapshot?.membership),
                            container = MaterialTheme.colorScheme.surface.copy(alpha = 0.45f),
                            contentColor = MaterialTheme.colorScheme.onSurface,
                        )
                        StatusPill(
                            text = "${snapshot?.peers ?: 0} 台",
                            container = MaterialTheme.colorScheme.surface.copy(alpha = 0.45f),
                            contentColor = MaterialTheme.colorScheme.onSurface,
                            icon = Icons.Rounded.Group,
                        )
                        StatusPill(
                            text = formatBytes(snapshot?.databaseBytes ?: 0),
                            container = MaterialTheme.colorScheme.surface.copy(alpha = 0.45f),
                            contentColor = MaterialTheme.colorScheme.onSurface,
                            icon = Icons.Rounded.Storage,
                        )
                    }
                    if (health.phase == NodePhase.FAILED) {
                        Button(
                            onClick = { recover() },
                            enabled = !recovering,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            if (recovering) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.onPrimary,
                                )
                            } else {
                                Icon(
                                    Icons.Rounded.Refresh,
                                    contentDescription = null,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                            Text(
                                if (recovering) "再試行しています…" else "再試行",
                                modifier = Modifier.padding(start = 8.dp),
                            )
                        }
                    }
                }
            }
        }

        item { PendingJoinCard(controller) }

        item { ConflictsSection(controller, running, onOpenConflicts) }

        if (!autoSyncOff && blocked != null) {
            item {
                HarmionCard(containerColor = MaterialTheme.colorScheme.errorContainer) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(Icons.Rounded.CloudOff, contentDescription = null)
                        Column(Modifier.weight(1f)) {
                            Text("自動同期を停止中", style = MaterialTheme.typography.titleSmall)
                            Text(blockedReason, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        }

        item {
            HarmionCard {
                SectionHeader("同期")
                snapshot?.lastSuccessAtMicros?.let {
                    InfoRow(
                        "最終成功",
                        formatMicrosWithClock(it),
                    )
                }
                snapshot?.unreachable?.takeIf { it > 0 }?.let {
                    InfoRow("未接続の peer", "$it 台")
                }
                snapshot?.lastError?.let {
                    Text(
                        syncErrorLabel(it) ?: it,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
                SyncActionButton(
                    phase = phase,
                    enabled = running && phase != SyncActionPhase.Running,
                    onClick = { startSync() },
                )
                feedback?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.bodySmall,
                        color =
                            if (feedbackIsError) {
                                MaterialTheme.colorScheme.error
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                        modifier =
                            Modifier.semantics {
                                liveRegion = LiveRegionMode.Polite
                            },
                    )
                }
            }
        }

        item {
            HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                InfoRow("ノードID", shortId(snapshot?.nodeId), emphasis = true)
            }
        }

        item { Spacer(Modifier.height(8.dp)) }
    }
}

private enum class SyncActionPhase {
    Idle,
    Running,
    Done,
}

/**
 * The sync action doubles as its own progress and result display: the button
 * turns green and shows a check for a moment after a manual sync succeeds, so
 * the result is visible without a separate snackbar.
 */
@Composable
private fun SyncActionButton(
    phase: SyncActionPhase,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val done = phase == SyncActionPhase.Done
    val containerColor by
        animateColorAsState(
            targetValue =
                if (done) HarmionSuccess.container else MaterialTheme.colorScheme.primary,
            animationSpec = tween(320),
            label = "syncButtonContainer",
        )
    val contentColor by
        animateColorAsState(
            targetValue =
                if (done) HarmionSuccess.onContainer else MaterialTheme.colorScheme.onPrimary,
            animationSpec = tween(320),
            label = "syncButtonContent",
        )
    val checkScale by
        animateFloatAsState(
            targetValue = if (done) 1f else 0.7f,
            animationSpec =
                spring(
                    dampingRatio = Spring.DampingRatioMediumBouncy,
                    stiffness = Spring.StiffnessMedium,
                ),
            label = "syncCheckScale",
        )
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier =
            Modifier.fillMaxWidth().semantics {
                liveRegion = LiveRegionMode.Polite
            },
        colors =
            ButtonDefaults.buttonColors(
                containerColor = containerColor,
                contentColor = contentColor,
            ),
    ) {
        AnimatedContent(
            targetState = phase,
            transitionSpec = {
                (fadeIn(tween(180)) + scaleIn(initialScale = 0.85f)) togetherWith
                    fadeOut(tween(120))
            },
            label = "syncButtonContent",
        ) { shown ->
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when (shown) {
                    SyncActionPhase.Idle ->
                        Icon(
                            Icons.Rounded.Refresh,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                    SyncActionPhase.Running ->
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = contentColor,
                        )
                    SyncActionPhase.Done ->
                        Icon(
                            Icons.Rounded.CheckCircle,
                            contentDescription = null,
                            modifier =
                                Modifier.size(20.dp)
                                    .graphicsLayer {
                                        scaleX = checkScale
                                        scaleY = checkScale
                                    },
                        )
                }
                Text(
                    when (shown) {
                        SyncActionPhase.Idle -> "今すぐ同期"
                        SyncActionPhase.Running -> "同期しています…"
                        SyncActionPhase.Done -> "同期しました"
                    },
                )
            }
        }
    }
}

private const val SUCCESS_DISPLAY_MILLIS = 2_800L
