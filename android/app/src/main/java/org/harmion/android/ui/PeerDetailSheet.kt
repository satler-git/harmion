package org.harmion.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PeerDetailSheet(
    member: JSONObject,
    sync: JSONObject?,
    pending: JSONObject?,
    self: Boolean,
    syncAvailable: Boolean,
    identityKnown: Boolean,
    onDismiss: () -> Unit,
    onCopy: (String, String) -> Unit,
    onRetire: () -> Unit,
) {
    val nodeId = member.optString("node_id")
    val state = member.optString("state")
    val (container, content) = memberStateColors(state)
    val successAt = sync?.optString("last_success_at")?.toLongOrNull()
    val failure = sync?.optJSONObject("last_failure")
    val failureAt = failure?.optString("attempted_at")?.toLongOrNull()
    val failureCode = failure?.optString("code")
    val unconfirmedLocal = sync?.optString("unconfirmed_local")?.toIntOrNull()
    val sheetState = rememberBottomSheetState(initialValue = SheetValue.Hidden)
    var retireExpanded by remember(nodeId) { mutableStateOf(false) }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier =
                Modifier.fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "peer の詳細",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Text(
                        shortId(nodeId),
                        style = MaterialTheme.typography.headlineSmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
                StatusPill(memberStateLabel(state), container = container, contentColor = content)
            }

            Text(
                "ノードID",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Surface(
                shape = MaterialTheme.shapes.small,
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                modifier = Modifier.fillMaxWidth(),
            ) {
                SelectionContainer {
                    Text(
                        nodeId,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }
            TextButton(onClick = { onCopy("ノードID", nodeId) }) {
                Text("ノードIDをコピー")
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            if (!self) {
                InfoRow(
                    "最終同期",
                    when {
                        !syncAvailable -> "取得できません"
                        successAt != null -> absoluteMicros(successAt)
                        else -> "記録なし"
                    },
                )
                if (failureAt != null) {
                    InfoRow(
                        "最終失敗",
                        "${syncFailureLabel(failureCode)}（${absoluteMicros(failureAt)}）",
                    )
                }
                unconfirmedLocal?.let {
                    InfoRow("相手が未確認の更新", "${it} 件")
                }
                sync?.optString("acknowledged_through")?.takeIf { it.isNotBlank() }?.let {
                    InfoRow("相手が確認済みの位置", it)
                }
                sync?.optString("remote_high")?.takeIf { it.isNotBlank() }?.let {
                    InfoRow("相手の最新位置", it)
                }
            }
            pending?.let {
                InfoRow("退役の確認", "この peer 宛ての退役届があります")
            }

            if (state != "retired" && !self && identityKnown) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                if (retireExpanded) {
                    Button(
                        onClick = onRetire,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp),
                        colors =
                            ButtonDefaults.buttonColors(
                                containerColor = MaterialTheme.colorScheme.error,
                                contentColor = MaterialTheme.colorScheme.onError,
                            ),
                    ) {
                        Icon(Icons.Rounded.Block, contentDescription = null, modifier = Modifier.size(18.dp))
                        Text("この peer を退役させる", modifier = Modifier.padding(start = 8.dp))
                    }
                } else {
                    TextButton(
                        onClick = { retireExpanded = true },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("退役")
                        Spacer(Modifier.weight(1f))
                        Icon(
                            Icons.Rounded.ExpandMore,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}
