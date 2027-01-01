package org.harmion.mote

import android.content.ClipDescription
import android.content.Intent
import android.graphics.Color
import android.os.BadParcelableException
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    private val mote by lazy { ViewModelProvider(this)[MoteViewModel::class.java] }
    private var pendingCaptureId by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        pendingCaptureId = intent.getStringExtra(EXTRA_CAPTURE_ID)
        intent.removeExtra(EXTRA_CAPTURE_ID)
        val initialSharedReturn = mote.state.value.sharedReturn
        // On recreation the original send was already delivered. The retained VM or its
        // journal owns the draft, including edits; the launch intent isn't a backup copy.
        receiveShare(intent, isNewDelivery = savedInstanceState == null)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        setContent {
            MoteTheme {
                val state by mote.state.collectAsStateWithLifecycle()
                val linkPreviews by mote.linkPreviews.state.collectAsStateWithLifecycle()
                // Do not reconcile reminders against the initial empty state or
                // an unavailable cache; only a loaded snapshot is authoritative.
                LaunchedEffect(state.captures, state.snapshotLoaded, state.cacheLoaded) {
                    if (state.snapshotLoaded || state.cacheLoaded) {
                        // Alarm manager binder calls and preferences stay off the main thread (L-2).
                        withContext(Dispatchers.IO) {
                            MoteSnoozes.sync(this@MainActivity, state.captures)
                        }
                    }
                }
                val screenState = rememberSaveableStateHolder()
                var settingsVisible by rememberSaveable { mutableStateOf(false) }
                LaunchedEffect(pendingCaptureId) {
                    if (pendingCaptureId != null) settingsVisible = false
                }
                var preferences by remember { mutableStateOf(MotePreferences.read(this)) }
                val backdrop = rememberMoteBackdrop()
                val haptics = rememberMoteHaptics(preferences.haptics)
                val lifecycleOwner = LocalLifecycleOwner.current
                LaunchedEffect(haptics, lifecycleOwner) {
                    // A write can land after the app goes to the background; do not buzz
                    // from the pocket.
                    lifecycleOwner.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                        mote.hapticEvents.collect { haptics.perform(it) }
                    }
                }
                var handledSharedReturn by remember { mutableLongStateOf(initialSharedReturn) }
                val sharedReturn = state.sharedReturn
                LaunchedEffect(sharedReturn) {
                    if (sharedReturn != handledSharedReturn) {
                        handledSharedReturn = sharedReturn
                        // A newer delivery may already be visible by the time this effect runs.
                        if (!mote.state.value.sharedVisible) moveTaskToBack(true)
                    }
                }

                if (state.sharedVisible) {
                    SharedCaptureScreen(
                        state = state,
                        previews = linkPreviews,
                        onLinkPreview = mote::requestLinkPreview,
                        onDraft = mote::setSharedDraft,
                        onSend = mote::sendShared,
                        onCancel = mote::cancelShared,
                        onReleasePending = mote::releaseSharedPending,
                        onConnect = mote::reconnect,
                        onAuthorize = mote::retryAuthorization,
                    )
                } else if (sharedReturn != handledSharedReturn) {
                    // Don't briefly reveal the inbox while returning to the sharing app.
                    Surface(Modifier.fillMaxSize()) {}
                } else if (settingsVisible) {
                    MoteSettingsScreen(
                        state = state,
                        preferences = preferences,
                        onBack = { settingsVisible = false },
                        onPreferences = {
                            it.write(this)
                            preferences = it
                        },
                        onConnect = mote::reconnect,
                        onAuthorize = mote::retryAuthorization,
                        onSync = mote::requestSync,
                        onOpenShared = mote::openShared,
                    )
                } else {
                    screenState.SaveableStateProvider("home") {
                        MoteScreen(
                            state = state,
                            previews = linkPreviews,
                            onLinkPreview = mote::requestLinkPreview,
                            onDraft = mote::setDraft,
                            onSubmit = mote::submit,
                            onConnect = mote::reconnect,
                            onAuthorize = mote::retryAuthorization,
                            onArchive = mote::archive,
                            onPin = mote::pin,
                            onSnooze = mote::snooze,
                            onDelete = mote::delete,
                            archiveNotice = state.archiveNotice,
                            onUndoArchive = mote::undoArchive,
                            onDismissArchive = mote::dismissArchive,
                            onRetryPending = { mote.retryPending(it) },
                            onCancelPending = { mote.cancelPending(it) },
                            onCheckPending = mote::checkPending,
                            onAdoptPending = mote::adoptPending,
                            onOpenLong = mote::openLong,
                            onLeaveLong = mote::leaveLong,
                            onLongDraft = mote::setLongDraft,
                            onAppendLong = mote::appendLong,
                            onFinishLong = mote::finishLong,
                            onCheckLong = mote::checkLong,
                            onForgetLong = mote::forgetLong,
                            onDeleteLongDraft = mote::deleteLongDraft,
                            onReply = mote::startReply,
                            onCancelReply = mote::cancelReply,
                            onPushToLong = mote::pushToLong,
                            onCopyToWiki = mote::copyToWiki,
                            onRefreshWikiSettings = mote::refreshWikiSettings,
                            onResumeWikiCopy = mote::resumeWikiCopy,
                            onBeginEdit = mote::beginEdit,
                            onCancelEdit = mote::cancelEdit,
                            onSync = mote::requestSync,
                            onSearch = mote::setSearch,
                            preferences = preferences,
                            backdrop = backdrop,
                            onOpenSettings = { settingsVisible = true },
                            openCaptureId = pendingCaptureId,
                            onOpenCaptureHandled = { pendingCaptureId = null },
                        )
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        mote.onAppForeground()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        pendingCaptureId = intent.getStringExtra(EXTRA_CAPTURE_ID)
        intent.removeExtra(EXTRA_CAPTURE_ID)
        receiveShare(intent, isNewDelivery = true)
    }

    override fun onStop() {
        mote.onAppBackground()
        super.onStop()
    }

    private fun receiveShare(incoming: Intent?, isNewDelivery: Boolean) {
        val body = incoming?.sharedText() ?: return
        // Don't keep the incoming payload (or any URI grants) as our current intent.
        setIntent(Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN))
        if (isNewDelivery) mote.acceptShare(body)
    }
}

/** Text handed over by the share sheet or by the text selection menu. */
private fun Intent.sharedText(): String? = when (action) {
    Intent.ACTION_SEND -> sharedSendText()
    Intent.ACTION_PROCESS_TEXT -> selectedText()
    else -> null
}

private fun Intent.sharedSendText(): String? {
    if (type != ClipDescription.MIMETYPE_TEXT_PLAIN) return null
    val extra = try {
        getCharSequenceExtra(Intent.EXTRA_TEXT)
    } catch (_: BadParcelableException) {
        null
    }
    extra?.toString()?.takeIf { it.isNotBlank() }?.let { return it }
    val clip = clipData ?: return null
    if (clip.itemCount != 1 || !clip.description.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN)) return null
    val item = clip.getItemAt(0)
    if (item.uri != null || item.intent != null || item.htmlText != null) return null
    // Read only literal text; coerceToText can resolve content URIs and open files.
    return item.text?.toString()?.takeIf { it.isNotBlank() }
}

/** Mote only captures the selection, so the read-only flag doesn't change the flow. */
private fun Intent.selectedText(): String? {
    val mime = type
    if (mime != null && !mime.startsWith("text/", ignoreCase = true)) return null
    val extra = try {
        getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)
    } catch (_: BadParcelableException) {
        null
    }
    return extra?.toString()?.takeIf { it.isNotBlank() }
}
