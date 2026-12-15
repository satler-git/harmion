package org.harmion.folio

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal data class EmbeddedEdit(val page: Page, val language: String?)

/** The operation that failed, so closing can retry the same write, not just the body. */
private sealed interface EmbeddedFailure {
    data object Body : EmbeddedFailure

    data class Title(val title: String) : EmbeddedFailure

    data class Attribute(
        val namespace: String,
        val key: String,
        val value: String?,
        val previousKey: String? = null,
    ) : EmbeddedFailure
}

/**
 * Edits the Content behind an embedded block with the full page editor, without
 * navigating the host page away. Saves go to the target Content; title,
 * properties and section widgets are edited with the same UI as a normal page.
 */
@Composable
internal fun EmbeddedEditor(
    target: Page,
    index: LinkIndex,
    pages: List<Page>,
    status: FolioViewModel.Status,
    listContinuation: Boolean,
    textSize: BodyTextSize,
    language: String? = null,
    editDepthRemaining: Int = 2,
    onSaveBody: suspend (Page, String) -> Page?,
    onSaveTitle: suspend (Page, String) -> Page?,
    onSaveAttribute: suspend (Page, String, String, String?, String?) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onOpenDay: (Long) -> Unit,
    onDismiss: () -> Unit,
    cached: Boolean = false,
) {
    val scope = rememberCoroutineScope()
    val saveMutex = remember(target.id) { Mutex() }
    var page by remember(target.id) { mutableStateOf(target) }
    var draft by remember(target.id) { mutableStateOf(target.body) }
    var savedBody by remember(target.id) { mutableStateOf(target.body) }
    var editSession by remember(target.id) { mutableIntStateOf(1) }
    var failure by remember(target.id) { mutableStateOf<EmbeddedFailure?>(null) }
    var closing by remember(target.id) { mutableStateOf(false) }
    var discardOpen by remember(target.id) { mutableStateOf(false) }
    val failed = failure != null

    suspend fun saveBody(): Boolean =
        saveMutex.withLock {
            if (draft == savedBody) {
                if (failure == EmbeddedFailure.Body) failure = null
                return@withLock true
            }
            val saved = onSaveBody(page, draft)
            if (saved == null) {
                // Keep a failed title/attribute; retryClose retries it before the
                // body, so replacing it with Body would silently drop that write.
                if (failure == null || failure == EmbeddedFailure.Body) {
                    failure = EmbeddedFailure.Body
                }
                false
            } else {
                if (failure == EmbeddedFailure.Body) failure = null
                page = saved
                savedBody = saved.body
                true
            }
        }

    suspend fun saveTitle(title: String): Boolean {
        val saved = saveMutex.withLock { onSaveTitle(page, title) }
        if (saved == null) {
            failure = EmbeddedFailure.Title(title)
            return false
        }
        if (failure is EmbeddedFailure.Title) failure = null
        page = saved
        if (draft == savedBody) savedBody = saved.body
        return true
    }

    suspend fun saveAttribute(
        namespace: String,
        key: String,
        value: String?,
        previousKey: String? = null,
    ): Boolean {
        val saved = saveMutex.withLock { onSaveAttribute(page, namespace, key, value, previousKey) }
        if (saved == null) {
            failure = EmbeddedFailure.Attribute(namespace, key, value, previousKey)
            return false
        }
        if (failure is EmbeddedFailure.Attribute) failure = null
        page = saved
        return true
    }

    fun close() {
        if (closing) return
        // A failed save means closing would throw the only copy away. Ask
        // explicitly instead of dismissing the dialog.
        if (failed) {
            discardOpen = true
            return
        }
        closing = true
        scope.launch {
            if (saveBody()) {
                onDismiss()
            } else {
                closing = false
                discardOpen = true
            }
        }
    }

    fun leave(action: () -> Unit) {
        if (closing) return
        if (failed) {
            discardOpen = true
            return
        }
        closing = true
        scope.launch {
            if (saveBody()) {
                onDismiss()
                action()
            } else {
                closing = false
                discardOpen = true
            }
        }
    }

    fun rename(title: String) {
        val trimmed = title.trim()
        if (trimmed.isEmpty() || trimmed == page.title) return
        scope.launch { saveTitle(trimmed) }
    }

    fun setAttribute(namespace: String, key: String, value: String?, previousKey: String? = null) {
        scope.launch { saveAttribute(namespace, key, value, previousKey) }
    }

    fun retryClose() {
        if (closing) return
        discardOpen = false
        closing = true
        scope.launch {
            val retried =
                when (val current = failure) {
                    null -> true
                    EmbeddedFailure.Body -> saveBody()
                    is EmbeddedFailure.Title -> saveTitle(current.title)
                    is EmbeddedFailure.Attribute ->
                        saveAttribute(current.namespace, current.key, current.value, current.previousKey)
                }
            if (retried && saveBody()) {
                onDismiss()
            } else {
                closing = false
                discardOpen = true
            }
        }
    }

    LaunchedEffect(draft) {
        if (draft == savedBody) return@LaunchedEffect
        delay(700)
        saveBody()
    }

    if (discardOpen) {
        AlertDialog(
            onDismissRequest = { discardOpen = false },
            title = { Text(stringResource(R.string.state_save_failed)) },
            text = { Text(stringResource(R.string.embedded_discard_warning)) },
            confirmButton = {
                TextButton(onClick = { retryClose() }) {
                    Text(stringResource(R.string.action_retry))
                }
            },
            dismissButton = {
                Row {
                    TextButton(onClick = { discardOpen = false }) {
                        Text(stringResource(R.string.action_keep_editing))
                    }
                    TextButton(
                        onClick = {
                            discardOpen = false
                            onDismiss()
                        },
                    ) {
                        Text(stringResource(R.string.action_discard))
                    }
                }
            },
        )
    }

    Dialog(
        onDismissRequest = { close() },
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(modifier = Modifier.fillMaxSize(), color = FolioColors.Surface) {
            EditorScreen(
                page = page,
                index = index,
                pages = pages,
                status = status,
                draft = draft,
                editSession = editSession,
                listContinuation = listContinuation,
                textSize = textSize,
                codeLanguage = language,
                editDepthRemaining = (editDepthRemaining - 1).coerceAtLeast(0),
                finishing = closing,
                saveFailed = failed,
                externalChange = false,
                deletedRemotely = false,
                deleteFailed = false,
                deleting = false,
                deleteEnabled = false,
                onChange = {
                    draft = it
                    if (failure == EmbeddedFailure.Body) failure = null
                },
                onSaveEmbedded = onSaveBody,
                onSaveEmbeddedTitle = onSaveTitle,
                onSaveEmbeddedAttribute = onSaveAttribute,
                onOpen = { id -> leave { onOpen(id) } },
                onCreate = { title -> leave { onCreate(title) } },
                onRename = ::rename,
                onSetTemplate = {},
                onOpenDay = { days -> leave { onOpenDay(days) } },
                onSetAttribute = ::setAttribute,
                onReload = {
                    val current = index.page(target.id) ?: page
                    page = current
                    draft = current.body
                    savedBody = current.body
                    failure = null
                    editSession += 1
                },
                onOverwrite = {},
                onDelete = {},
                onRetry = {},
                onClose = ::close,
                cached = cached,
            )
        }
    }
}
