package org.harmion.android.ui

import android.content.Intent
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Group
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@Composable
internal fun PeersInviteCard(
    invite: String?,
    loading: Boolean,
    onReload: () -> Unit,
) {
    val context = LocalContext.current
    HarmionCard {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                SectionHeader("招待QR")
            }
            IconButton(onClick = onReload) {
                Icon(Icons.Rounded.Refresh, contentDescription = "再読み込み")
            }
        }
        when {
            loading -> CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.dp)
            invite != null -> {
                val code = invite
                val bitmap = remember(code) { QrCode.render(code, 720) }
                if (bitmap == null) {
                    Text("コードが長すぎて QR にできません", style = MaterialTheme.typography.bodySmall)
                } else {
                    Surface(
                        shape = MaterialTheme.shapes.medium,
                        color = Color.White,
                    ) {
                        Image(
                            bitmap = bitmap.asImageBitmap(),
                            contentDescription = "招待コード",
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                FilledTonalButton(
                    onClick = {
                        val send =
                            Intent(Intent.ACTION_SEND)
                                .setType("text/plain")
                                .putExtra(Intent.EXTRA_TEXT, code)
                        context.startActivity(
                            Intent.createChooser(send, null),
                        )
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(
                        Icons.Rounded.Share,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                    Text("共有", modifier = Modifier.padding(start = 8.dp))
                }
            }
            else -> {
                Text(
                    "招待コードを取得できませんでした。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Button(onClick = onReload) { Text("再試行") }
            }
        }
    }
}

@Composable
internal fun MemberCard(
    member: JSONObject,
    sync: JSONObject?,
    pending: JSONObject?,
    self: Boolean,
    inFlight: Boolean,
    syncAvailable: Boolean,
    onClick: () -> Unit,
) {
    val nodeId = member.optString("node_id")
    val state = member.optString("state")
    val syncLine = peerSyncLine(state, self, sync, inFlight, syncAvailable)
    val (container, content) = memberStateColors(state)
    HarmionCard(
        modifier =
            Modifier.fillMaxWidth().clickable(
                onClickLabel = "peer の詳細を表示",
                onClick = onClick,
            ),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = container,
                contentColor = content,
            ) {
                Icon(
                    Icons.Rounded.Group,
                    contentDescription = null,
                    modifier = Modifier.padding(10.dp).size(20.dp),
                )
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        shortId(nodeId),
                        style = MaterialTheme.typography.titleSmall,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (self) {
                        Text(
                            "この端末",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
                syncLine?.let {
                    Text(
                        it.text,
                        style = MaterialTheme.typography.bodySmall,
                        color =
                            if (it.isError) {
                                MaterialTheme.colorScheme.error
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                    )
                }
                StatusPill(memberStateLabel(state), container = container, contentColor = content)
                if (pending != null) {
                    Text(
                        "退役の確認待ち",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
            Icon(
                Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
internal fun PendingRetirementCard(
    pending: JSONObject,
    busy: Boolean,
    error: String?,
    selfNodeId: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val issuer = pending.optString("issuer")
    val target = pending.optString("target")
    HarmionCard(containerColor = MaterialTheme.colorScheme.errorContainer) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Rounded.WarningAmber, contentDescription = null)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("退役の確認待ち", style = MaterialTheme.typography.titleSmall)
                Text(
                    "発行元 ${shortId(issuer)} → 対象 ${shortId(target)}",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
        if (target == selfNodeId) {
            Text(
                "この端末が退役対象です。",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        error?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            OutlinedButton(
                onClick = onDismiss,
                enabled = !busy,
                modifier = Modifier.weight(1f),
            ) { Text(if (busy) "処理中…" else "却下") }
            Button(
                onClick = onConfirm,
                enabled = !busy,
                modifier = Modifier.weight(1f),
                colors =
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
            ) { Text("確定") }
        }
    }
}
