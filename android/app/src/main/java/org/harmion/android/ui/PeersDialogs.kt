package org.harmion.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@Composable
internal fun RetirePeerDialog(
    nodeId: String,
    busy: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        icon = {
            Icon(
                Icons.Rounded.Block,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.error,
            )
        },
        title = { Text("この peer を退役させますか？") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "「${shortId(nodeId)}」をクラスタから退役させます。",
                    style = MaterialTheme.typography.bodyMedium,
                )
                Text(
                    "この操作は取り消せません。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = !busy,
                colors =
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onError,
                    )
                    Spacer(Modifier.size(8.dp))
                }
                Text(if (busy) "退役中…" else "退役させる")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("キャンセル") }
        },
    )
}

@Composable
internal fun ResolveRetirementDialog(
    pending: JSONObject,
    selfId: String,
    busy: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val targetsSelf = pending.optString("target") == selfId
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        icon = {
            Icon(
                Icons.Rounded.WarningAmber,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.error,
            )
        },
        title = {
            Text(if (targetsSelf) "この端末を退役させますか？" else "退役を確定しますか？")
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "発行元 ${shortId(pending.optString("issuer"))} の退役届を確定します。" +
                        "対象 ${shortId(pending.optString("target"))} は退役します。",
                    style = MaterialTheme.typography.bodyMedium,
                )
                if (targetsSelf) {
                    Text(
                        "退役対象はこの端末自身です。確定するとこのノードはクラスタから離脱し、" +
                            "同じノードIDでは再参加できません。",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
                Text(
                    "この操作は取り消せません。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = !busy,
                colors =
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onError,
                    )
                    Spacer(Modifier.size(8.dp))
                }
                Text(
                    when {
                        busy -> "確定中…"
                        targetsSelf -> "この端末を退役させる"
                        else -> "確定する"
                    },
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("キャンセル") }
        },
    )
}

@Composable
internal fun DismissRetirementDialog(
    pending: JSONObject,
    busy: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("退役を却下しますか？") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "発行元 ${shortId(pending.optString("issuer"))} の退役届を却下します。" +
                        "対象 ${shortId(pending.optString("target"))} の退役は無効として記録されます。",
                    style = MaterialTheme.typography.bodyMedium,
                )
                Text(
                    "この判断は取り消せません。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = !busy,
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                    Spacer(Modifier.size(8.dp))
                }
                Text(if (busy) "処理中…" else "却下する")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("キャンセル") }
        },
    )
}

@Composable
internal fun ApprovalDialog(
    code: String,
    busy: Boolean,
    error: String?,
    activityAvailable: Boolean,
    onCodeChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onScan: () -> Unit,
    onApprove: () -> Unit,
) {
    val decoded =
        remember(code) {
            runCatching {
                PeerCode.decode(code)?.let { JSONObject(String(it, Charsets.UTF_8)) }
            }.getOrNull()
        }
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("参加要求を承認") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = code,
                    onValueChange = { onCodeChange(it.trim()) },
                    label = { Text("参加要求コード") },
                    minLines = 3,
                    maxLines = 6,
                    modifier = Modifier.fillMaxWidth(),
                )
                decoded?.let {
                    Text(
                        "クラスタ ${shortId(it.optString("cluster_id"))} / " +
                            "ノード ${shortId(it.optString("node_id"))}",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
                TextButton(onClick = onScan, enabled = !busy) {
                    Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(16.dp))
                    Text("QRを読み取る", modifier = Modifier.padding(start = 6.dp))
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && decoded != null && activityAvailable,
                onClick = onApprove,
            ) { Text(if (busy) "承認中…" else "承認") }
        },
        dismissButton = {
            TextButton(onClick = { if (!busy) onDismiss() }) { Text("キャンセル") }
        },
    )
}
