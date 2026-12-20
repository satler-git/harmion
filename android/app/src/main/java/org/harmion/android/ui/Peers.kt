package org.harmion.android.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.pm.PackageManager
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.journeyapps.barcodescanner.ScanContract
import kotlinx.coroutines.launch
import org.harmion.android.HarmionApplication
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.runCatchingCancellable
import org.harmion.android.ui.theme.HarmionSuccess
import org.harmion.sdk.Hex
import org.json.JSONObject

@Composable
fun PeersScreen(controller: NodeRuntimeController) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val application = context.applicationContext as HarmionApplication
    val activity = context as? FragmentActivity
    var invite by remember { mutableStateOf<String?>(null) }
    var members by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var pendingRetirements by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var syncByNode by remember { mutableStateOf<Map<String, JSONObject>>(emptyMap()) }
    var syncStatusError by remember { mutableStateOf<String?>(null) }
    var selfNodeId by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var notice by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var approvalOpen by remember { mutableStateOf(false) }
    var approvalCode by remember { mutableStateOf("") }
    var approvalBusy by remember { mutableStateOf(false) }
    var approvalError by remember { mutableStateOf<String?>(null) }
    var approvalNotice by remember { mutableStateOf<String?>(null) }
    var detailedNodeId by remember { mutableStateOf<String?>(null) }
    var retireTarget by remember { mutableStateOf<String?>(null) }
    var retireError by remember { mutableStateOf<String?>(null) }
    var resolveTarget by remember { mutableStateOf<JSONObject?>(null) }
    var dismissTarget by remember { mutableStateOf<JSONObject?>(null) }
    var resolveError by remember { mutableStateOf<String?>(null) }
    val snapshot by controller.snapshot.collectAsStateWithLifecycle()
    val active = snapshot?.membership == "active"

    val scanLauncher =
        rememberLauncherForActivityResult(ScanContract()) { result ->
            result?.contents?.let { approvalCode = it }
        }
    val cameraPermission =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) {
                scanLauncher.launch(harmionScanOptions())
            } else {
                approvalError = "カメラ権限が必要です"
            }
        }
    fun scanApproval() {
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED
        ) {
            scanLauncher.launch(harmionScanOptions())
        } else {
            cameraPermission.launch(Manifest.permission.CAMERA)
        }
    }

    fun reload() {
        loading = true
        scope.launch {
            runCatchingCancellable {
                loadPeersData(controller)
            }.onSuccess { data ->
                members = data.members
                pendingRetirements = data.pendingRetirements
                syncByNode = data.syncByNode
                syncStatusError = data.syncStatusError
                selfNodeId = data.selfNodeId
                invite = data.invite
                error = null
            }.onFailure { error = errorLabel(it) }
            loading = false
        }
    }

    fun copy(label: String, value: String) {
        context.getSystemService(ClipboardManager::class.java)
            .setPrimaryClip(ClipData.newPlainText(label, value))
        Toast.makeText(context, "コピーしました", Toast.LENGTH_SHORT).show()
    }

    fun retire(nodeId: String) {
        val currentActivity = activity
        val body = Hex.decodeOrNull(nodeId)
        if (currentActivity == null || body == null) {
            retireError = "この画面から退役を実行できません。"
            return
        }
        busy = true
        retireError = null
        scope.launch {
            val result =
                runCatchingCancellable {
                    callOwnerOperation(controller, application, currentActivity, "retire", body)
                }
            busy = false
            result
                .onSuccess {
                    retireTarget = null
                    notice = "peer を退役しました。"
                    actionError = null
                    reload()
                }
                .onFailure { retireError = errorLabel(it) }
        }
    }

    fun resolveRetirement(certificateId: String, confirm: Boolean) {
        val currentActivity = activity
        val body = Hex.decodeOrNull(certificateId)
        if (currentActivity == null || body == null) {
            resolveError = "この画面から退役を確定できません。"
            return
        }
        busy = true
        resolveError = null
        scope.launch {
            val result =
                runCatchingCancellable {
                    callOwnerOperation(
                        controller,
                        application,
                        currentActivity,
                        if (confirm) "confirm-retirement" else "dismiss-retirement",
                        body,
                    )
                }
            busy = false
            result
                .onSuccess {
                    resolveTarget = null
                    dismissTarget = null
                    notice = if (confirm) "退役を確定しました。" else "退役を却下しました。"
                    actionError = null
                    reload()
                }
                .onFailure {
                    resolveError = errorLabel(it)
                    actionError = errorLabel(it)
                }
        }
    }

    LaunchedEffect(Unit) { reload() }

    val selfId = selfNodeId.ifBlank { snapshot?.nodeId.orEmpty() }
    val inflightIds = snapshot?.inflight?.toSet().orEmpty()
    val syncAvailable = syncStatusError == null
    val detailed =
        detailedNodeId?.let { id -> members.firstOrNull { it.optString("node_id") == id } }

    LazyColumn(
        modifier = Modifier.fillMaxWidth(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        // Show one direction at a time: a node that is still waiting for
        // admission cannot invite others, and an active node no longer has a
        // pending request to display.
        if (!active) {
            item { PendingJoinCard(controller) }
        } else {
            item {
                PeersInviteCard(
                    invite = invite,
                    loading = loading,
                    onReload = { reload() },
                )
            }
        }

        if (active) {
            item {
                OutlinedButton(
                    onClick = {
                        approvalCode = ""
                        approvalError = null
                        approvalNotice = null
                        approvalOpen = true
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Rounded.QrCodeScanner, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("参加要求を承認", modifier = Modifier.padding(start = 8.dp))
                }
                approvalNotice?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall)
                }
            }
        }

        error?.let {
            item {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        it,
                        modifier = Modifier.padding(14.dp),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        }

        notice?.let {
            item {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = HarmionSuccess.accentContainer,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(it, modifier = Modifier.padding(14.dp), style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
        actionError?.let {
            item {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(it, modifier = Modifier.padding(14.dp), style = MaterialTheme.typography.bodyMedium)
                }
            }
        }

        syncStatusError?.let { message ->
            item {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.tertiaryContainer,
                    contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(
                            Icons.Rounded.WarningAmber,
                            contentDescription = null,
                            modifier = Modifier.size(20.dp),
                        )
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(message, style = MaterialTheme.typography.bodySmall)
                            TextButton(onClick = { reload() }) { Text("再試行") }
                        }
                    }
                }
            }
        }

        if (pendingRetirements.isNotEmpty()) {
            item {
                SectionHeader("確認待ちの退役")
            }
            items(pendingRetirements, key = { it.optString("certificate_id") }) { pending ->
                PendingRetirementCard(
                    pending = pending,
                    busy = busy,
                    error = if (resolveTarget?.optString("certificate_id") ==
                        pending.optString("certificate_id")
                    ) {
                        resolveError
                    } else {
                        null
                    },
                    selfNodeId = selfId,
                    onConfirm = {
                        resolveError = null
                        resolveTarget = pending
                    },
                    onDismiss = {
                        resolveError = null
                        dismissTarget = pending
                    },
                )
            }
        }

        item {
            SectionHeader("メンバー")
        }

        if (members.isEmpty()) {
            item {
                EmptyState(
                    icon = Icons.Rounded.PersonAdd,
                    title = "メンバーがいません",
                )
            }
        }

        items(members, key = { it.optString("node_id") }) { member ->
            val nodeId = member.optString("node_id")
            MemberCard(
                member = member,
                sync = syncByNode[nodeId],
                pending = pendingRetirements.firstOrNull {
                    it.optString("target") == nodeId
                },
                self = nodeId == selfId,
                inFlight = nodeId in inflightIds,
                syncAvailable = syncAvailable,
                onClick = {
                    retireError = null
                    resolveError = null
                    detailedNodeId = nodeId
                },
            )
        }

        item { Spacer(Modifier.size(8.dp)) }
    }

    detailed?.let { member ->
        PeerDetailSheet(
            member = member,
            sync = syncByNode[member.optString("node_id")],
            pending = pendingRetirements.firstOrNull {
                it.optString("target") == member.optString("node_id")
            },
            self = member.optString("node_id") == selfId,
            syncAvailable = syncAvailable,
            identityKnown = selfId.isNotBlank(),
            onDismiss = { detailedNodeId = null },
            onCopy = ::copy,
            onRetire = {
                detailedNodeId = null
                retireError = null
                retireTarget = member.optString("node_id")
            },
        )
    }

    retireTarget?.let { nodeId ->
        RetirePeerDialog(
            nodeId = nodeId,
            busy = busy,
            error = retireError,
            onDismiss = { retireTarget = null },
            onConfirm = { retire(nodeId) },
        )
    }

    resolveTarget?.let { pending ->
        ResolveRetirementDialog(
            pending = pending,
            selfId = selfId,
            busy = busy,
            error = resolveError,
            onDismiss = { resolveTarget = null },
            onConfirm = { resolveRetirement(pending.optString("certificate_id"), true) },
        )
    }

    dismissTarget?.let { pending ->
        DismissRetirementDialog(
            pending = pending,
            busy = busy,
            error = resolveError,
            onDismiss = { dismissTarget = null },
            onConfirm = { resolveRetirement(pending.optString("certificate_id"), false) },
        )
    }

    if (approvalOpen) {
        ApprovalDialog(
            code = approvalCode,
            busy = approvalBusy,
            error = approvalError,
            activityAvailable = activity != null,
            onCodeChange = { approvalCode = it },
            onDismiss = { approvalOpen = false },
            onScan = { scanApproval() },
            onApprove = {
                val bytes = PeerCode.decode(approvalCode) ?: return@ApprovalDialog
                approvalBusy = true
                approvalError = null
                scope.launch {
                    runCatchingCancellable {
                        approveNodeRequest(controller, application, activity, bytes)
                    }.onSuccess {
                        approvalOpen = false
                        approvalNotice = "承認しました。相手の同期後にメンバーへ反映されます。"
                        reload()
                    }.onFailure {
                        approvalError = errorLabel(it)
                    }
                    approvalBusy = false
                }
            },
        )
    }
}
