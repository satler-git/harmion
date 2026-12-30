package org.harmion.android.ui

import android.content.Intent
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Apps
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.harmion.android.HarmionApplication
import org.harmion.android.approval.ApprovalRegistry
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.runCatchingCancellable
import org.harmion.sdk.AdminRequests
import org.harmion.sdk.NodeClient
import org.json.JSONObject

@Composable
fun AppsScreen(controller: NodeRuntimeController) {
    val context = LocalContext.current
    val application = context.applicationContext as HarmionApplication
    val activity = context as? androidx.fragment.app.FragmentActivity
    val scope = rememberCoroutineScope()
    var connections by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var apps by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var interpreterList by remember { mutableStateOf<JSONObject?>(null) }
    var managing by remember { mutableStateOf<JSONObject?>(null) }
    var revokingProvider by remember { mutableStateOf<InterpreterProviderView?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var errorTitle by remember { mutableStateOf("アプリ一覧を取得できませんでした") }
    var providerBusy by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(true) }
    var refresh by remember { mutableIntStateOf(0) }
    var firstResume by remember { mutableStateOf(true) }

    fun reload() {
        loading = true
        error = null
        errorTitle = "アプリ一覧を取得できませんでした"
        scope.launch {
            val failures = mutableListOf<String>()
            // Fetch independently: a failure in one list must not hide data from
            // the other, and an empty node still shows its empty state.
            val nextConnections =
                runCatchingCancellable {
                    withContext(Dispatchers.IO) {
                        val admin = controller.adminClient()
                        try {
                            admin.connections()
                        } finally {
                            admin.close()
                        }
                    }
                }.onFailure { failures += "接続アプリ: ${errorLabel(it)}" }
                    .getOrDefault(emptyList())
            val nextApps =
                runCatchingCancellable {
                    withContext(Dispatchers.IO) {
                        val admin = controller.adminClient()
                        try {
                            admin.apps()
                        } finally {
                            admin.close()
                        }
                    }
                }.onFailure { failures += "認可済みアプリ: ${errorLabel(it)}" }
                    .getOrDefault(emptyList())
            val nextInterpreter =
                runCatchingCancellable {
                    withContext(Dispatchers.IO) {
                        val admin = controller.adminClient()
                        try {
                            admin.interpreterList()
                        } finally {
                            admin.close()
                        }
                    }
                }.onFailure { failures += "Interpreter Provider: ${errorLabel(it)}" }
                    .getOrNull()
            connections = nextConnections
            apps = nextApps
            interpreterList = nextInterpreter
            error = failures.takeIf { it.isNotEmpty() }?.joinToString("\n")
            loading = false
        }
    }

    // Reload when returning from the approval screen, without firing twice on
    // first composition.
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (firstResume) firstResume = false else refresh++
    }
    LaunchedEffect(refresh) { reload() }

    val pending = connections.filter { it.optString("status") == "pending" }
    val pendingWithGrants =
        pending.map { connection ->
            connection to ApprovalRegistry.grantForConnection(connection.optString("connection_id"))
        }
    val verifiedPending = pendingWithGrants.filter { it.second != null }
    val unverifiedPending = pendingWithGrants.filter { it.second == null }.map { it.first }
    val approved = connections.filter { it.optString("status") == "approved" }
    val revokedAppIds =
        apps.filter { it.optBoolean("revoked") }
            .mapNotNull { it.optString("app_id").takeIf(String::isNotEmpty) }
            .toSet()
    val visibleApps =
        apps.filterNot { app ->
            app.optBoolean("revoked") || app.optBoolean("internal")
        }
    // A revoked credential invalidates its existing connection; keep it out of the
    // active list instead of showing an approved connection that can no longer work.
    val visibleApproved =
        approved.filterNot { connection ->
            val appId = connection.optString("app_id").ifEmpty { connection.optString("client_id") }
            appId in revokedAppIds
        }
    val interpreterModel = parseInterpreterList(interpreterList)
    val approvedProviderNames = interpreterModel.approvedNames

    fun openApproval(connectionId: String, token: String) {
        val intent =
            Intent(NodeClient.ACTION_APPROVE)
                .setClassName(NodeClient.NODE_PACKAGE, NodeClient.APPROVAL_ACTIVITY)
                .putExtra(NodeClient.EXTRA_CONNECTION_ID, connectionId)
                .putExtra(NodeClient.EXTRA_APPROVAL_TOKEN, token)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
    }

    fun approveProvider(provider: InterpreterProviderView) {
        if (providerBusy) return
        providerBusy = true
        val replace = provider.name in approvedProviderNames
        scope.launch {
            runCatchingCancellable {
                withContext(Dispatchers.IO) {
                    val admin = controller.adminClient()
                    try {
                        application.ownerAdmin.interpreterApprove(
                            admin,
                            activity,
                            provider.providerId,
                            provider.manifestDigest,
                            replace = replace,
                        )
                    } finally {
                        admin.close()
                    }
                }
            }.onSuccess {
                val message =
                    if (provider.tombstone) {
                        "Provider「${provider.name}」を承認し、名前の tombstone を解除しました"
                    } else {
                        "Provider「${provider.name}」を承認しました"
                    }
                Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
                reload()
            }.onFailure {
                errorTitle = "操作できませんでした"
                error = errorLabel(it)
            }
            providerBusy = false
        }
    }

    fun revokeProvider(provider: InterpreterProviderView) {
        if (providerBusy) return
        providerBusy = true
        scope.launch {
            runCatchingCancellable {
                withContext(Dispatchers.IO) {
                    val admin = controller.adminClient()
                    try {
                        application.ownerAdmin.interpreterRevoke(
                            admin,
                            activity,
                            provider.providerId,
                        )
                    } finally {
                        admin.close()
                    }
                }
            }.onSuccess {
                Toast.makeText(
                    context,
                    "Provider「${provider.name}」を revoke しました。同名の再登録は承認待ちになります",
                    Toast.LENGTH_SHORT,
                ).show()
                revokingProvider = null
                reload()
            }.onFailure {
                errorTitle = "操作できませんでした"
                error = errorLabel(it)
            }
            providerBusy = false
        }
    }

    fun updateGrants(app: JSONObject, grants: JSONObject, revoked: Boolean, expiresAt: String?) {
        scope.launch {
            runCatchingCancellable {
                withContext(Dispatchers.IO) {
                    val admin = controller.adminClient()
                    try {
                        val body =
                            AdminRequests.changeGrants(
                                appId = app.getString("app_id"),
                                grants = grants,
                                revoked = revoked,
                                expiresAt = expiresAt,
                            )
                        application.ownerAdmin.call(
                            admin,
                            activity,
                            "change-grants",
                            body.toString().toByteArray(Charsets.UTF_8),
                        )
                    } finally {
                        admin.close()
                    }
                }
            }.onSuccess {
                if (revoked) {
                    org.harmion.android.service.CallerAccess.revokeApp(
                        context,
                        app.optString("app_id"),
                    )
                    Toast.makeText(context, "認可を失効しました", Toast.LENGTH_SHORT).show()
                }
                managing = null
                reload()
            }.onFailure {
                errorTitle = "操作できませんでした"
                error = errorLabel(it)
            }
        }
    }

    LazyColumn(
        modifier = Modifier.fillMaxWidth(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    SectionHeader("接続アプリ")
                }
                IconButton(onClick = { reload() }) {
                    Icon(Icons.Rounded.Refresh, contentDescription = "再読み込み")
                }
            }
        }

        if (loading && connections.isEmpty()) {
            item { CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.dp) }
        }

        if (verifiedPending.isNotEmpty()) {
            item { SectionHeader("承認待ち") }
            items(verifiedPending, key = { it.first.optString("connection_id") }) { (connection, grant) ->
                val verifiedGrant = requireNotNull(grant)
                PendingCard(
                    connection = connection,
                    grant = verifiedGrant,
                    plan =
                        interpreterList?.let { list ->
                            connectionApprovalPlan(connection, list)
                        },
                    approvalAvailable =
                        canApprovePendingConnection(
                            interpreterListLoaded = interpreterList != null,
                            hasVerifiedGrant = true,
                        ),
                    onOpenApproval = {
                        openApproval(connection.optString("connection_id"), verifiedGrant.token)
                    },
                )
            }
        }

        if (unverifiedPending.isNotEmpty()) {
            item { SectionHeader("未検証の接続要求") }
            items(unverifiedPending, key = { it.optString("connection_id") }) { connection ->
                UnverifiedPendingCard(
                    connection = connection,
                    plan =
                        interpreterList?.let { list ->
                            connectionApprovalPlan(connection, list)
                        },
                )
            }
        }

        if (visibleApps.isNotEmpty()) {
            item { SectionHeader("認可済みアプリ") }
            items(visibleApps, key = { it.optString("app_id") }) { app ->
                AppCredentialCard(app = app, onManage = { managing = app })
            }
        }

        if (visibleApproved.isNotEmpty()) {
            item { SectionHeader("承認済み") }
            items(visibleApproved, key = { it.optString("connection_id") }) { connection ->
                val connectionName = untrustedName(connection)
                HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Surface(
                            shape = MaterialTheme.shapes.medium,
                            color = MaterialTheme.colorScheme.tertiaryContainer,
                        ) {
                            Icon(
                                Icons.Rounded.CheckCircle,
                                contentDescription = null,
                                modifier = Modifier.padding(10.dp).size(20.dp),
                            )
                        }
                        Column(Modifier.weight(1f)) {
                            Text(
                                connectionName,
                                style = MaterialTheme.typography.titleSmall,
                            )
                            Text(
                                "接続 ${shortId(connection.optString("connection_id"))}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    val grants = connection.optJSONObject("grants")
                    grantSummary(grants).forEach {
                        Text("・$it", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }

        if (interpreterModel.providers.isNotEmpty()) {
            item {
                SectionHeader("Interpreter Provider")
                interpreterListSummary(interpreterModel).forEach {
                    Text(
                        it,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            items(
                interpreterModel.providers,
                key = { "provider:${it.providerId}" },
            ) { provider ->
                InterpreterProviderCard(
                    provider = provider,
                    replace = provider.name in approvedProviderNames,
                    busy = providerBusy,
                    onApprove = { approveProvider(provider) },
                    onRevoke = { revokingProvider = provider },
                )
            }
        }

        if (!loading &&
            visibleApps.isEmpty() &&
            visibleApproved.isEmpty() &&
            pending.isEmpty() &&
            interpreterModel.providers.isEmpty() &&
            error == null
        ) {
            item {
                EmptyState(
                    icon = Icons.Rounded.Apps,
                    title = "接続中のアプリはありません",
                )
            }
        }

        error?.let { message ->
            item {
                HarmionCard(containerColor = MaterialTheme.colorScheme.errorContainer) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(Icons.Rounded.ErrorOutline, contentDescription = null)
                        Column(Modifier.weight(1f)) {
                            Text(errorTitle, style = MaterialTheme.typography.titleSmall)
                            Text(message, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                    OutlinedButton(
                        onClick = { reload() },
                        enabled = !loading,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                        Text("再試行", modifier = Modifier.padding(start = 8.dp))
                    }
                }
            }
        }

        item { androidx.compose.foundation.layout.Spacer(Modifier.size(8.dp)) }
    }

    managing?.let { app ->
        AppManageSheet(
            app = app,
            onDismiss = { managing = null },
            onSave = { grants, expiresAt -> updateGrants(app, grants, revoked = false, expiresAt) },
            onRevoke = {
                // Revocation is a separate action: discard unsaved permission edits
                // and revoke the credential that is currently registered.
                updateGrants(
                    app,
                    sanitizeGrants(app.optJSONObject("grants")),
                    revoked = true,
                    expiresAt = null,
                )
            },
        )
    }

    revokingProvider?.let { provider ->
        AlertDialog(
            onDismissRequest = { if (!providerBusy) revokingProvider = null },
            title = { Text("Provider を失効") },
            text = { Text(interpreterRevokeSummary(provider.providerId, provider.name)) },
            confirmButton = {
                TextButton(
                    onClick = { revokeProvider(provider) },
                    enabled = !providerBusy,
                ) { Text("失効") }
            },
            dismissButton = {
                TextButton(
                    onClick = { revokingProvider = null },
                    enabled = !providerBusy,
                ) { Text("キャンセル") }
            },
        )
    }
}

@Composable
private fun PendingCard(
    connection: JSONObject,
    grant: ApprovalRegistry.Grant,
    plan: ConnectionApprovalPlan?,
    approvalAvailable: Boolean,
    onOpenApproval: () -> Unit,
) {
    val displayName = untrustedName(connection)
    HarmionCard {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.primaryContainer,
            ) {
                Icon(
                    Icons.Rounded.Apps,
                    contentDescription = null,
                    modifier = Modifier.padding(10.dp).size(20.dp),
                )
            }
            Column(Modifier.weight(1f)) {
                Text(
                    "接続要求",
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    "ID ${shortId(connection.optString("connection_id"))}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Text("検証済みの呼び出し元", style = MaterialTheme.typography.labelLarge)
        Text(
            "パッケージ: ${sanitizeUntrusted(grant.packageName)}",
            style = MaterialTheme.typography.bodySmall,
        )
        Text("UID: ${grant.uid}", style = MaterialTheme.typography.bodySmall)
        Text(
            "署名証明書 (SHA-256): ${sanitizeUntrusted(grant.certificateSha256)}",
            style = MaterialTheme.typography.bodySmall,
        )
        Text(
            "未検証の表示名: $displayName",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        PendingConnectionDetails(connection, plan)
        if (!approvalAvailable) {
            Text(
                "Interpreter Provider 一覧を取得できないため承認できません。",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        Button(
            onClick = onOpenApproval,
            enabled = approvalAvailable,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("承認画面を開く") }
    }
}

@Composable
private fun UnverifiedPendingCard(
    connection: JSONObject,
    plan: ConnectionApprovalPlan?,
) {
    val displayName = untrustedName(connection)
    HarmionCard {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
            ) {
                Icon(
                    Icons.Rounded.Apps,
                    contentDescription = null,
                    modifier = Modifier.padding(10.dp).size(20.dp),
                )
            }
            Column(Modifier.weight(1f)) {
                Text(
                    "未検証の表示名: $displayName",
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    "接続要求 ${shortId(connection.optString("connection_id"))}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Text(
            "この端末のアプリからの要求として確認できません。",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
        )
        PendingConnectionDetails(connection, plan)
    }
}

@Composable
private fun PendingConnectionDetails(
    connection: JSONObject,
    plan: ConnectionApprovalPlan?,
) {
    val grants = connection.optJSONObject("grants")
    val lines = grantSummary(grants)
    if (lines.isEmpty()) {
        Text(
            "権限の詳細を取得できませんでした。",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
        )
    } else {
        lines.forEach { Text("・$it", style = MaterialTheme.typography.bodySmall) }
    }
    val providerLines = connectionProviderLines(connection)
    if (providerLines.isNotEmpty()) {
        Text("Provider", style = MaterialTheme.typography.labelLarge)
        providerLines.forEach { Text("・$it", style = MaterialTheme.typography.bodySmall) }
    }
    if (plan != null) {
        if (plan.providerNames.any { it in plan.tombstonedNames }) {
            Text(
                APPROVE_TOMBSTONE_NOTICE,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        if (plan.replace) {
            Text(
                "既存の承認済み Provider を置き換えます",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
            plan.expectedManifestDigests.forEach { (name, digest) ->
                Text(
                    "${sanitizeUntrusted(name)} = ${sanitizeUntrusted(digest)}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

private fun untrustedName(value: JSONObject): String =
    sanitizeUntrusted(if (value.isNull("name")) "" else value.optString("name"))
        .ifEmpty { "アプリ" }

@Composable
private fun AppCredentialCard(app: JSONObject, onManage: () -> Unit) {
    val grants = app.optJSONObject("grants")
    val displayName = untrustedName(app)
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.secondaryContainer,
            ) {
                Icon(
                    Icons.Rounded.Apps,
                    contentDescription = null,
                    modifier = Modifier.padding(10.dp).size(20.dp),
                )
            }
            Column(Modifier.weight(1f)) {
                Text(
                    displayName,
                    style = MaterialTheme.typography.titleSmall,
                )
                Text(
                    "ID ${shortId(app.optString("app_id"))}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            StatusPill(if (app.optBoolean("revoked")) "失効" else "有効")
        }
        app.optString("expires_at").toLongOrNull()?.let {
            InfoRow("認可期限", if (it > Long.MAX_VALUE / 2) "無期限" else absoluteMicros(it))
        }
        grantSummary(grants).forEach {
            Text("・$it", style = MaterialTheme.typography.bodySmall)
        }
        OutlinedButton(onClick = onManage, modifier = Modifier.fillMaxWidth()) {
            Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
            Text("権限を管理", modifier = Modifier.padding(start = 8.dp))
        }
    }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun AppManageSheet(
    app: JSONObject,
    onDismiss: () -> Unit,
    onSave: (JSONObject, String?) -> Unit,
    onRevoke: () -> Unit,
) {
    val grants =
        remember(app) {
            app.optJSONObject("grants")?.let { JSONObject(it.toString()) } ?: JSONObject()
        }
    var provideText by remember(app) {
        mutableStateOf(stringArray(grants.optJSONArray("provide_patterns")).joinToString(", "))
    }
    var callText by remember(app) {
        mutableStateOf(stringArray(grants.optJSONArray("call_patterns")).joinToString(", "))
    }
    var extension by remember(app) { mutableStateOf(0) }
    val providePatterns = parsePatternText(provideText)
    val callPatterns = parsePatternText(callText)
    val displayName = untrustedName(app)

    androidx.compose.material3.ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState =
            androidx.compose.material3.rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                displayName,
                style = MaterialTheme.typography.headlineSmall,
            )
            Text("provide_patterns", style = MaterialTheme.typography.labelLarge)
            OutlinedTextField(
                value = provideText,
                onValueChange = { provideText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("パターン") },
            )
            if (providePatterns.isEmpty()) {
                Text(
                    NO_PERMISSION,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else if (providePatterns.any(::isWildcardPattern)) {
                Text(
                    PROVIDE_WILDCARD_DELEGATION,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Text("call_patterns", style = MaterialTheme.typography.labelLarge)
            OutlinedTextField(
                value = callText,
                onValueChange = { callText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("パターン") },
            )
            if (callPatterns.isEmpty()) {
                Text(
                    NO_PERMISSION,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else if (callPatterns.any(::isWildcardPattern)) {
                Text(
                    CALL_WILDCARD_DELEGATION,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Text("認可期限", style = MaterialTheme.typography.labelLarge)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(0 to "変更なし", 30 to "30日", 90 to "90日", 365 to "1年").forEach { (days, label) ->
                    androidx.compose.material3.FilterChip(
                        selected = extension == days,
                        onClick = { extension = days },
                        label = { Text(label) },
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(onClick = onDismiss, modifier = Modifier.weight(1f)) { Text("キャンセル") }
                Button(
                    onClick = {
                        val updated = grantSpecJson(grants, providePatterns, callPatterns)
                        val expiresAt =
                            if (extension > 0) {
                                ((System.currentTimeMillis() + extension * 86_400_000L) * 1000).toString()
                            } else {
                                null
                            }
                        onSave(updated, expiresAt)
                    },
                    modifier = Modifier.weight(1f),
                ) { Text("保存") }
            }
            Button(
                onClick = onRevoke,
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                ),
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
            ) { Text("認可を失効") }
            androidx.compose.foundation.layout.Spacer(Modifier.size(24.dp))
        }
    }
}

@Composable
private fun InterpreterProviderCard(
    provider: InterpreterProviderView,
    replace: Boolean,
    busy: Boolean,
    onApprove: () -> Unit,
    onRevoke: () -> Unit,
) {
    val safeTitle = sanitizeUntrusted(provider.title)
    val safeName = sanitizeUntrusted(provider.name)
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text(
                    safeTitle.ifEmpty { safeName },
                    style = MaterialTheme.typography.titleSmall,
                )
                Text(
                    safeName,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            StatusPill(sanitizeUntrusted(provider.status))
        }
        Text(
            "owner: ${sanitizeUntrusted(provider.ownerDisplay)}",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            "manifest_digest: ${sanitizeUntrusted(provider.manifestDigest)}",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            "reads: ${
                if (provider.reads.isEmpty()) {
                    "なし"
                } else {
                    provider.reads.joinToString(", ") { sanitizeUntrusted(it) }
                }
            }",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (provider.connected) {
            Text(
                "connected: true",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (provider.tombstone) {
            Text(
                APPROVE_TOMBSTONE_NOTICE,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        if (provider.status == "pending" && replace) {
            Text(
                "既存の承認済み Provider を置き換えます",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        if (provider.status == "pending" || provider.status == "approved") {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (provider.status == "pending") {
                    Button(
                        onClick = onApprove,
                        enabled = !busy,
                        modifier = Modifier.weight(1f),
                    ) { Text("承認") }
                }
                OutlinedButton(
                    onClick = onRevoke,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                ) { Text("失効") }
            }
        }
    }
}
