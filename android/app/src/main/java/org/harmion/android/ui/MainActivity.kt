package org.harmion.android.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Apps
import androidx.compose.material.icons.rounded.Group
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import com.journeyapps.barcodescanner.ScanContract
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.MutableStateFlow
import org.harmion.android.HarmionApplication
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.PolicyEvaluator
import org.harmion.android.core.RuntimeSettings
import org.harmion.android.core.RuntimeSnapshot
import org.harmion.android.core.runCatchingCancellable
import org.harmion.android.core.widgetDisplayState
import androidx.glance.appwidget.updateAll
import org.harmion.android.widget.HarmionWidget
import org.harmion.android.ui.theme.HarmionTheme

class MainActivity : FragmentActivity() {
    private val scanned = MutableStateFlow<String?>(null)
    private val syncRequests = MutableStateFlow(0)
    private val conflictRequests = MutableStateFlow<ConflictRequest?>(null)

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (intent.getBooleanExtra("sync", false)) syncRequests.value += 1
        readConflictRequest(intent)?.let { conflictRequests.value = it }
    }

    /**
     * A foreground start is always allowed, so retry the opted-in always-on
     * service here: a background process start may have been refused earlier.
     */
    override fun onStart() {
        super.onStart()
        RuntimeSettings.ensureKeepAlive(this)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (intent?.getBooleanExtra("sync", false) == true) syncRequests.value += 1
        readConflictRequest(intent)?.let { conflictRequests.value = it }
        val scanLauncher =
            registerForActivityResult(ScanContract()) { result ->
                scanned.value = result?.contents
            }
        val cameraPermission =
            registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
                if (granted) {
                    scanLauncher.launch(harmionScanOptions())
                }
            }
        val notificationPermission =
            registerForActivityResult(ActivityResultContracts.RequestPermission()) {}
        val requestScan = {
            if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                scanLauncher.launch(harmionScanOptions())
            } else {
                cameraPermission.launch(Manifest.permission.CAMERA)
            }
            true
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        setContent {
            HarmionTheme {
                val application = LocalContext.current.applicationContext as HarmionApplication
                val controller = application.runtime
                val policy = application.policy
                var initialized by remember { mutableStateOf(controller.isInitialized) }
                if (!initialized) {
                    OnboardingScreen(
                        controller = controller,
                        scanned = scanned,
                        onScan = requestScan,
                        onInitialized = { initialized = true },
                    )
                } else {
                    val snapshot by controller.snapshot.collectAsStateWithLifecycle()
                    MainScaffold(
                        controller = controller,
                        policy = policy,
                        snapshot = snapshot,
                        syncRequests = syncRequests,
                        conflictRequests = conflictRequests,
                    )
                }
            }
        }
    }

    private fun readConflictRequest(intent: Intent?): ConflictRequest? {
        if (intent == null) return null
        val requested =
            intent.action == ACTION_OPEN_CONFLICTS ||
                intent.getBooleanExtra(EXTRA_CONFLICT, false)
        if (!requested) return null
        val contentId =
            intent.getStringExtra(EXTRA_CONTENT_ID)?.takeIf { CONTENT_ID.matches(it) }
        // The request is one-shot: rotation must not reopen a screen the user
        // already left.
        intent.removeExtra(EXTRA_CONFLICT)
        intent.removeExtra(EXTRA_CONTENT_ID)
        intent.action = null
        return ConflictRequest(contentId)
    }

    companion object {
        const val ACTION_OPEN_CONFLICTS = "org.harmion.android.action.OPEN_CONFLICTS"
        const val EXTRA_CONFLICT = "conflict"
        const val EXTRA_CONTENT_ID = "content_id"
        private val CONTENT_ID = Regex("^[0-9a-fA-F]{64}$")
    }
}

internal data class ConflictRequest(val contentId: String?)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MainScaffold(
    controller: NodeRuntimeController,
    policy: PolicyEvaluator,
    snapshot: RuntimeSnapshot?,
    syncRequests: MutableStateFlow<Int>,
    conflictRequests: MutableStateFlow<ConflictRequest?>,
) {
    var tab by rememberSaveable { mutableIntStateOf(0) }
    val lifecycleOwner = LocalLifecycleOwner.current
    val scope = rememberCoroutineScope()
    val conflicts =
        viewModel<ConflictsViewModel>(factory = ConflictsViewModel.factory(controller))
    val conflictRequest by conflictRequests.collectAsStateWithLifecycle()
    LaunchedEffect(conflictRequest) {
        val request = conflictRequest ?: return@LaunchedEffect
        conflicts.open(request.contentId)
        conflictRequests.value = null
    }

    // Keep the runtime only while the screen is actually started. Releasing on
    // composition disposal alone would keep the node alive after HOME because a
    // stopped activity keeps its composition.
    DisposableEffect(lifecycleOwner, controller) {
        var acquired = false
        val observer =
            LifecycleEventObserver { _, event ->
                when (event) {
                    Lifecycle.Event.ON_START -> {
                        if (!acquired) {
                            acquired = true
                            controller.acquire()
                            scope.launch {
                                controller.refreshPolicy()
                                controller.ensureStarted()
                            }
                        }
                    }
                    Lifecycle.Event.ON_STOP,
                    Lifecycle.Event.ON_DESTROY -> {
                        if (acquired) {
                            acquired = false
                            controller.release()
                        }
                    }
                    else -> Unit
                }
            }
        lifecycleOwner.lifecycle.addObserver(observer)
        if (lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            acquired = true
            controller.acquire()
            scope.launch {
                controller.refreshPolicy()
                controller.ensureStarted()
            }
        }
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            if (acquired) controller.release()
        }
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    val syncCount by syncRequests.collectAsStateWithLifecycle()
    LaunchedEffect(syncCount) {
        if (syncCount > 0) runCatchingCancellable { controller.syncNow(force = true) }
    }
    val widgetState = snapshot.widgetDisplayState()
    // Key the effect on only what the widget shows. LaunchedEffect cancels the
    // previous update job, so a stream of snapshots cannot stack launches.
    LaunchedEffect(widgetState) {
        RuntimeSettings.writeWidgetState(context, widgetState.status, widgetState.peers)
        try {
            HarmionWidget().updateAll(context)
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Throwable) {
            // A widget refresh failure must not break the screen.
        }
    }

    if (conflicts.route != null) {
        ConflictFlowScreen(conflicts)
        return
    }

    val tabs =
        listOf(
            Dest(0, "ホーム", Icons.Rounded.Home),
            Dest(1, "Peer", Icons.Rounded.Group),
            Dest(2, "アプリ", Icons.Rounded.Apps),
            Dest(3, "設定", Icons.Rounded.Settings),
        )
    val current = tabs[tab]
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            LargeTopAppBar(
                title = {
                    Text(current.title, style = MaterialTheme.typography.headlineMedium)
                },
                scrollBehavior = scrollBehavior,
            )
        },
        bottomBar = {
            NavigationBar {
                tabs.forEach { item ->
                    NavigationBarItem(
                        selected = tab == item.index,
                        onClick = { tab = item.index },
                        icon = { Icon(item.icon, contentDescription = null) },
                        label = { Text(item.title) },
                    )
                }
            }
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize().nestedScroll(scrollBehavior.nestedScrollConnection)) {
            when (tab) {
                0 -> HomeScreen(controller, snapshot, conflicts::openList)
                1 -> PeersScreen(controller)
                2 -> AppsScreen(controller)
                else -> SettingsScreen(controller, policy)
            }
        }
    }
}

private data class Dest(
    val index: Int,
    val title: String,
    val icon: androidx.compose.ui.graphics.vector.ImageVector,
)
