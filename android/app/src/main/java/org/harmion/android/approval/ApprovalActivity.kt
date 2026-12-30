package org.harmion.android.approval

import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.WindowManager
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Apps
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toBitmap
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.lifecycleScope
import java.security.MessageDigest
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.harmion.android.HarmionApplication
import org.harmion.android.core.runCatchingCancellable
import org.harmion.android.ui.HarmionCard
import org.harmion.android.ui.SectionHeader
import org.harmion.android.ui.APPROVE_TOMBSTONE_NOTICE
import org.harmion.android.ui.ConnectionApprovalPlan
import org.harmion.android.ui.absoluteMicros
import org.harmion.android.ui.connectionApprovalPlan
import org.harmion.android.ui.connectionProviderLines
import org.harmion.android.ui.errorLabel
import org.harmion.android.ui.grantSummary
import org.harmion.android.ui.sanitizeUntrusted
import org.harmion.android.ui.theme.HarmionTheme
import org.harmion.sdk.Hex
import org.harmion.sdk.NodeClient
import org.json.JSONObject

/**
 * The requesting app may open its own approval, and the node app may open it
 * from its Apps screen. The caller must still hold a token registered in
 * [ApprovalRegistry] for the request. Any third package is rejected.
 */
internal fun approvalLauncherAllowed(
    launchedFrom: String?,
    pendingPackage: String,
    nodePackage: String,
): Boolean =
    launchedFrom != null && (launchedFrom == pendingPackage || launchedFrom == nodePackage)

/**
 * Dialog-style approval activity.
 *
 * The launching app is verified twice: the bound service issued the token to the
 * Binder caller's UID/package/signing certificate, and this activity checks the
 * package Android reports as the launcher. A token alone cannot approve a
 * request for a different app.
 */
class ApprovalActivity : FragmentActivity() {
    private var previousGrants by mutableStateOf<org.json.JSONObject?>(null)

    private val connectionId: String? by lazy {
        intent.getStringExtra(NodeClient.EXTRA_CONNECTION_ID)
    }
    private val token: String? by lazy {
        intent.getStringExtra(NodeClient.EXTRA_APPROVAL_TOKEN)
    }
    private var tokenValid = false

    private var request by mutableStateOf<JSONObject?>(null)
    private var appLabel by mutableStateOf<String?>(null)
    private var appIcon by mutableStateOf<ImageBitmap?>(null)
    private var approvalPlan by mutableStateOf(
        ConnectionApprovalPlan(emptyList(), false, emptyMap(), emptySet()),
    )
    private var error by mutableStateOf<String?>(null)
    private var actionError by mutableStateOf<String?>(null)
    private var loaded by mutableStateOf(false)
    private var deciding by mutableStateOf(false)
    private var grant: ApprovalRegistry.Grant? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // The approval screen can grant access to all data and app management:
        // block screenshots/recents and touches that pass through overlays.
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        window.decorView.filterTouchesWhenObscured = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            runCatching { window.setHideOverlayWindows(true) }
        }
        val pending = token?.let { ApprovalRegistry.peek(it) }
        // getLaunchedFromPackage() is API 34+. On older releases the referrer is
        // the only public way to see the launching package; without it the
        // approval screen would crash on the supported API 29-33 range.
        val launchedFrom =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                getLaunchedFromPackage()
            } else {
                @Suppress("DEPRECATION")
                referrer?.takeIf { it.scheme == "android-app" }?.host
            }
        error =
            when {
                connectionId == null || token == null || pending == null ->
                    "承認要求が見つからないか、有効期限が切れています。"
                pending.connectionId != connectionId -> "承認要求が一致しません。"
                launchedFrom == null -> "要求元アプリを確認できません。"
                !approvalLauncherAllowed(launchedFrom, pending.packageName, packageName) ->
                    "要求元アプリが承認要求と一致しません。"
                else -> null
            }
        grant = pending
        tokenValid = error == null
        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    closeRequest()
                }
            },
        )
        setContent {
            HarmionTheme {
                Scaffold(modifier = Modifier.fillMaxSize()) { padding ->
                    ApprovalScreen(
                        request = request,
                        appLabel = appLabel,
                        appIcon = appIcon,
                        grant = grant,
                        previousGrants = previousGrants,
                        plan = approvalPlan,
                        error = error,
                        actionError = actionError,
                        loaded = loaded,
                        deciding = deciding,
                        onAllow = { days -> approve(days) },
                        onDeny = { closeRequest() },
                        onClose = { closeRequest() },
                        modifier = Modifier.padding(padding),
                    )
                }
            }
        }
        if (tokenValid) loadRequest()
    }

    private fun certificateSha256(packageName: String): String? =
        runCatching {
            val info =
                packageManager.getPackageInfo(
                    packageName,
                    PackageManager.GET_SIGNING_CERTIFICATES,
                )
            val signer = info.signingInfo?.apkContentsSigners?.firstOrNull()
                ?: return@runCatching null
            Hex.encode(MessageDigest.getInstance("SHA-256").digest(signer.toByteArray()))
        }.getOrNull()
    private fun loadRequest() {
        val id = connectionId ?: return
        val packageName = token?.let { ApprovalRegistry.peek(it)?.packageName }.orEmpty()
        lifecycleScope.launch {
            val result =
                withContext(Dispatchers.IO) {
                    runCatchingCancellable {
                        val admin = (application as HarmionApplication).runtime.adminClient()
                        try {
                            val request =
                                admin.connections().firstOrNull {
                                    it.optString("connection_id") == id
                                } ?: return@runCatchingCancellable null
                            val label =
                                runCatching {
                                    val info =
                                        packageManager.getPackageInfo(packageName, 0)
                                    packageManager.getApplicationLabel(requireNotNull(info.applicationInfo)).toString()
                                }.getOrNull()
                            // The launcher app's icon is the strongest visual cue
                            // that this approval belongs to the app the user just
                            // used. A failure only falls back to a generic icon.
                            val icon =
                                runCatching {
                                    packageManager
                                        .getApplicationIcon(packageName)
                                        .toBitmap(width = 144, height = 144)
                                        .asImageBitmap()
                                }.getOrNull()
                            val appId =
                                request.optString("app_id").ifEmpty {
                                    request.optString("client_id")
                                }
                            val existing =
                                if (appId.isEmpty()) {
                                    null
                                } else {
                                    // The grant comparison is helpful context, not
                                    // a prerequisite for showing the approval.
                                    runCatching {
                                            admin.apps()
                                                .firstOrNull { it.optString("app_id") == appId }
                                                ?.optJSONObject("grants")
                                        }
                                        .getOrNull()
                                }
                            // Tombstone and replacement warnings come from the
                            // interpreter list. Without it the approval cannot be
                            // shown safely, so fail closed instead of approving
                            // with an empty plan.
                            val interpreter =
                                runCatchingCancellable { admin.interpreterList() }.getOrElse {
                                    throw IllegalStateException(
                                        "Interpreter Provider 一覧を取得できないため承認できません。",
                                        it,
                                    )
                                }
                            val plan = connectionApprovalPlan(request, interpreter)
                            LoadedApproval(request, label, existing, icon, plan)
                        } finally {
                            admin.close()
                        }
                    }
                }
            loaded = true
            result
                .onSuccess { value ->
                    if (value == null) {
                        error = "保留中の承認要求が見つかりません。"
                    } else {
                        request = value.request
                        appLabel = value.label
                        appIcon = value.icon
                        previousGrants = value.previousGrants
                        approvalPlan = value.plan
                    }
                }
                .onFailure { error = errorLabel(it) }
        }
    }

    /**
     * Closing the approval screen is a decision, not a silent dismissal. Leaving
     * the request pending would make the requesting app reopen the screen as
     * soon as it returns to the foreground.
     *
     * The owner must be able to leave immediately. The signature re-check never
     * blocks closing, and the node round-trip is not awaited: the native call has
     * a ~60s client deadline and kotlinx.coroutines cancellation cannot interrupt
     * it, so the screen is finished first and the denial is sent afterwards on a
     * scope that outlives this activity.
     */
    private fun closeRequest() {
        if (deciding) return
        deciding = true
        val current = token
        val pending = current?.let { ApprovalRegistry.peek(it) }
        if (current != null) ApprovalRegistry.consume(current)
        setResult(RESULT_CANCELED)
        finishAndRemoveTask()
        if (pending == null) return
        val app = application as HarmionApplication
        app.appScope.launch {
            runCatchingCancellable {
                val admin = app.runtime.adminClient()
                try {
                    // A null activity is intentional: this runs after the screen
                    // is gone. On an owner-enforced node the denial cannot be
                    // signed without the biometric prompt, so it is dropped.
                    app.ownerAdmin.decideConnection(
                        admin,
                        null,
                        pending.connectionId,
                        false,
                    )
                } finally {
                    admin.close()
                }
            }.onFailure {
                // Best effort: the owner has already left the screen. On an
                // owner-enforced node the denial cannot be signed without the
                // biometric prompt, so it is dropped and the request expires on
                // the node's five-minute TTL. Never silent.
                Log.w("Harmion", "could not tell the node about the denied connection", it)
            }
        }
    }

    private fun approve(expiryDays: Int = 30) {
        if (deciding) return
        actionError = null
        val currentToken =
            token
                ?: run {
                    error = "承認要求を読み込めませんでした。"
                    return
                }
        val pending =
            ApprovalRegistry.peek(currentToken)
                ?: run {
                    error = "承認の有効期限が切れました。"
                    return
                }
        // Re-check the signing certificate at the moment of approval only: the
        // token carries the certificate the service verified, and a package
        // update must not silently change the app behind the approval. Denying
        // or closing stays available even when the signature changed.
        if (certificateSha256(pending.packageName) != pending.certificateSha256) {
            error = "要求元アプリの署名が承認要求と一致しません。"
            return
        }
        // Keep the one-time token until the node confirms the decision. A
        // transient transport error or a cancelled biometric prompt must leave
        // the request retryable instead of dead-ending on "expired".
        deciding = true
        val plan = approvalPlan
        lifecycleScope.launch {
            // A rotation must not cancel the node round-trip once it started: the
            // node may have recorded the approval, and the local caller binding
            // (`rememberApproved`) has to be written too, or `registerCaller`
            // fails afterwards (AA-8).
            val result =
                withContext(NonCancellable + Dispatchers.IO) {
                    runCatchingCancellable {
                        val harmony = application as HarmionApplication
                        val admin = harmony.runtime.adminClient()
                        try {
                            val expiresAt =
                                ((System.currentTimeMillis() + expiryDays * 86_400_000L) * 1000).toString()
                            val result =
                                harmony.ownerAdmin.decideConnection(
                                    admin,
                                    this@ApprovalActivity,
                                    pending.connectionId,
                                    true,
                                    expiresAt = expiresAt,
                                    replace = plan.replace,
                                    expectedManifestDigests =
                                        if (plan.replace) plan.expectedManifestDigests else null,
                                )
                            if (result.optString("status") != "approved") {
                                throw IllegalStateException("承認を完了できませんでした。")
                            }
                            ApprovalRegistry.rememberApproved(
                                pending.connectionId,
                                pending.uid,
                                pending.packageName,
                                pending.certificateSha256,
                            )
                            // Consume here too: a rotation cancels the lifecycle
                            // scope, so the continuation that consumes the token
                            // may never run even though the node approved (AA-8).
                            ApprovalRegistry.consume(currentToken)
                            result
                        } finally {
                            admin.close()
                        }
                    }
                }
            result
                .onSuccess {
                    ApprovalRegistry.consume(currentToken)
                    setResult(RESULT_OK)
                    // The approval runs in its own task (taskAffinity="") so the
                    // requesting app returns to the foreground instead of the
                    // node app's main screen.
                    finishAndRemoveTask()
                }
                .onFailure {
                    actionError = errorLabel(it)
                    deciding = false
                }
        }
    }

}

private data class LoadedApproval(
    val request: JSONObject,
    val label: String?,
    val previousGrants: JSONObject?,
    val icon: ImageBitmap?,
    val plan: ConnectionApprovalPlan,
)

/**
 * Approval is a full-screen decision, not a dialog: the top half answers "who
 * is asking and what can they do", and the sticky footer holds the irreversible
 * decision. Every card shares the same horizontal inset so the surface edges
 * line up even when the content wraps.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ApprovalScreen(
    request: JSONObject?,
    appLabel: String?,
    appIcon: ImageBitmap?,
    grant: ApprovalRegistry.Grant?,
    previousGrants: JSONObject?,
    plan: ConnectionApprovalPlan,
    error: String?,
    actionError: String?,
    loaded: Boolean,
    deciding: Boolean,
    onAllow: (Int) -> Unit,
    onDeny: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var expiryDays by rememberSaveable { mutableStateOf(30) }
    val canAllow = request != null && request.optJSONObject("grants") != null
    Column(modifier = modifier.fillMaxSize()) {
        Column(
            modifier =
                Modifier.weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            ApprovalHeader(
                appLabel = appLabel,
                appIcon = appIcon,
                grant = grant,
            )
            when {
                error != null -> ErrorPanel(error, onClose)
                request == null && !loaded -> LoadingPanel()
                request == null -> ErrorPanel("要求を読み込めませんでした。", onClose)
                else -> {
                    IdentityCard(grant = grant)
                    PermissionsCard(request = request, plan = plan)
                    RequestDetailsCard(request = request)
                    if (canAllow) {
                        PermissionDeltaCard(request = request, previousGrants = previousGrants)
                    }
                    RequestExpiryCard(request = request)
                    Spacer(Modifier.height(4.dp))
                }
            }
        }
        actionError?.let {
            ErrorBanner(
                it,
                Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp),
            )
        }
        if (request != null && error == null) {
            ApprovalActionBar(
                expiryDays = expiryDays,
                onExpiryChange = { expiryDays = it },
                canAllow = canAllow,
                deciding = deciding,
                onDeny = onDeny,
                onAllow = { onAllow(expiryDays) },
            )
        }
    }
}

@Composable
private fun ApprovalHeader(
    appLabel: String?,
    appIcon: ImageBitmap?,
    grant: ApprovalRegistry.Grant?,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Surface(
            shape = MaterialTheme.shapes.extraLarge,
            color = MaterialTheme.colorScheme.primaryContainer,
            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
            modifier = Modifier.size(64.dp),
        ) {
            Box(Modifier.fillMaxSize().padding(6.dp), contentAlignment = Alignment.Center) {
                if (appIcon != null) {
                    Image(
                        bitmap = appIcon,
                        contentDescription = null,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize(),
                    )
                } else {
                    Icon(
                        Icons.Rounded.Apps,
                        contentDescription = null,
                        modifier = Modifier.size(30.dp),
                    )
                }
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                "接続の承認",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
            )
            Text(
                appLabel ?: "アプリ",
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.SemiBold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                grant?.packageName.orEmpty(),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun IdentityCard(
    grant: ApprovalRegistry.Grant?,
) {
    HarmionCard {
        SectionHeader("要求元")
        DetailField("パッケージ", grant?.packageName.orEmpty())
        DetailField(
            "署名証明書 (SHA-256)",
            grant?.certificateSha256.orEmpty(),
            monospace = true,
        )
    }
}

/**
 * Values chosen by the requesting app. They are useful context, but they are
 * not verified: a malicious app can put anything here, including another app's
 * name. Keep them visually separate from the verified package/signature.
 */
@Composable
private fun RequestDetailsCard(request: JSONObject) {
    val name = sanitizeUntrusted(request.optString("name"))
    val redirect =
        request
            .optString("redirect_uri")
            .takeIf { it.isNotEmpty() }
            ?.let(::sanitizeUntrusted)
            ?.takeIf { it.isNotEmpty() }
    val webOrigin =
        request
            .optString("web_origin")
            .takeIf { it.isNotEmpty() && it != "null" }
            ?.let(::sanitizeUntrusted)
            ?.takeIf { it.isNotEmpty() }
    if (name.isEmpty() && redirect == null && webOrigin == null) return
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        SectionHeader("未検証の表示情報")
        if (name.isNotEmpty()) DetailField("表示名", name)
        redirect?.let { DetailField("リダイレクト先", it) }
        webOrigin?.let { DetailField("Web origin", it) }
    }
}

@Composable
private fun PermissionsCard(request: JSONObject, plan: ConnectionApprovalPlan) {
    val grants = request.optJSONObject("grants")
    val lines = grantSummary(grants)
    val providerLines = connectionProviderLines(request)
    HarmionCard {
        SectionHeader("要求された権限")
        if (grants == null) {
            // Missing grants are not the same as an empty grant set. Refusing to
            // render "no permissions" prevents an unreadable request from looking
            // harmless; the allow button is disabled by the caller as well.
            Surface(
                shape = MaterialTheme.shapes.medium,
                color = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.padding(12.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(
                        Icons.Rounded.ErrorOutline,
                        contentDescription = null,
                        modifier = Modifier.size(20.dp),
                    )
                    Text(
                        "権限情報を取得できません。",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        } else if (lines.isEmpty()) {
            Text(
                "権限は要求されていません。",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                lines.forEach { GrantLine(it) }
            }
        }
        if (providerLines.isNotEmpty()) {
            SectionHeader("Interpreter提供")
            for (line in providerLines) {
                GrantLine(line)
            }
        }
        if (plan.providerNames.any { it in plan.tombstonedNames }) {
            Text(
                APPROVE_TOMBSTONE_NOTICE,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        if (plan.replace) {
            SectionHeader("既存 Provider の置換")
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

@Composable
private fun PermissionDeltaCard(
    request: JSONObject,
    previousGrants: JSONObject?,
) {
    if (previousGrants == null) return
    val requested = grantSummary(request.optJSONObject("grants")).toSet()
    val existing = grantSummary(previousGrants).toSet()
    val added = requested - existing
    val removed = existing - requested
    if (added.isEmpty() && removed.isEmpty()) return
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        if (added.isNotEmpty()) {
            Text(
                "追加される権限",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.error,
            )
            added.sorted().forEach {
                Text("+ $it", style = MaterialTheme.typography.bodySmall)
            }
        }
        if (removed.isNotEmpty()) {
            Text("失われる権限", style = MaterialTheme.typography.labelLarge)
            removed.sorted().forEach {
                Text("− $it", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun RequestExpiryCard(request: JSONObject) {
    val expiresAt = request.optString("expires_at").toLongOrNull() ?: return
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        SectionHeader("要求の有効期限")
        Text(
            absoluteMicros(expiresAt),
            style = MaterialTheme.typography.titleMedium,
        )
    }
}

@Composable
private fun ApprovalActionBar(
    expiryDays: Int,
    onExpiryChange: (Int) -> Unit,
    canAllow: Boolean,
    deciding: Boolean,
    onDeny: () -> Unit,
    onAllow: () -> Unit,
) {
    val options = listOf(30 to "30日", 90 to "90日", 365 to "1年")
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        tonalElevation = 3.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                "認可期限",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                options.forEachIndexed { index, (days, label) ->
                    SegmentedButton(
                        selected = expiryDays == days,
                        onClick = { onExpiryChange(days) },
                        enabled = !deciding,
                        shape = SegmentedButtonDefaults.itemShape(index = index, count = options.size),
                        label = { Text(label, maxLines = 1) },
                    )
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(
                    onClick = onDeny,
                    modifier = Modifier.weight(1f).heightIn(min = 52.dp),
                    enabled = !deciding,
                ) { Text("拒否") }
                Button(
                    onClick = onAllow,
                    modifier = Modifier.weight(1f).heightIn(min = 52.dp),
                    enabled = !deciding && canAllow,
                ) {
                    if (deciding) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                        Spacer(Modifier.size(8.dp))
                    }
                    Text(if (deciding) "処理中…" else "許可")
                }
            }
        }
    }
}

@Composable
private fun DetailField(
    label: String,
    value: String,
    monospace: Boolean = false,
) {
    if (value.isBlank()) return
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Text(
            label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (monospace) {
            Surface(
                shape = MaterialTheme.shapes.small,
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                modifier = Modifier.fillMaxWidth(),
            ) {
                SelectionContainer {
                    Text(
                        value,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }
        } else {
            Text(value, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun GrantLine(text: String) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            Icons.Rounded.CheckCircle,
            contentDescription = null,
            modifier = Modifier.size(18.dp),
            tint = MaterialTheme.colorScheme.primary,
        )
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
    }
}

@Composable
private fun ErrorPanel(message: String, onClose: () -> Unit) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Surface(
            shape = MaterialTheme.shapes.extraLarge,
            color = MaterialTheme.colorScheme.errorContainer,
            contentColor = MaterialTheme.colorScheme.onErrorContainer,
        ) {
            Icon(
                Icons.Rounded.ErrorOutline,
                contentDescription = null,
                modifier = Modifier.padding(18.dp).size(32.dp),
            )
        }
        Text("承認できません", style = MaterialTheme.typography.titleLarge)
        Text(
            message,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier =
                Modifier.semantics {
                    liveRegion = LiveRegionMode.Assertive
                },
        )
        Button(onClick = onClose, modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp)) {
            Text("閉じる")
        }
    }
}

@Composable
private fun ErrorBanner(message: String, modifier: Modifier = Modifier) {
    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
        modifier =
            modifier.fillMaxWidth().semantics {
                liveRegion = LiveRegionMode.Assertive
            },
    ) {
        Row(
            modifier = Modifier.padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                Icons.Rounded.ErrorOutline,
                contentDescription = null,
                modifier = Modifier.size(20.dp),
            )
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("操作を完了できませんでした", style = MaterialTheme.typography.titleSmall)
                Text(message, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun LoadingPanel() {
    Box(Modifier.fillMaxWidth().padding(48.dp), contentAlignment = Alignment.Center) {
        CircularProgressIndicator()
    }
}
