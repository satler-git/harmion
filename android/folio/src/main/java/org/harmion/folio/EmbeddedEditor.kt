package org.harmion.folio

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal data class EmbeddedEdit(val page: Page, val language: String?)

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
    onSaveAttribute: suspend (Page, String, String, String?) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onOpenDay: (Long) -> Unit,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val saveMutex = remember(target.id) { Mutex() }
    var page by remember(target.id) { mutableStateOf(target) }
    var draft by remember(target.id) { mutableStateOf(target.body) }
    var savedBody by remember(target.id) { mutableStateOf(target.body) }
    var editSession by remember(target.id) { mutableIntStateOf(1) }
    var failed by remember(target.id) { mutableStateOf(false) }
    var closing by remember(target.id) { mutableStateOf(false) }

    suspend fun saveBody(): Boolean =
        saveMutex.withLock {
            if (draft == savedBody) return@withLock true
            val saved = onSaveBody(page, draft)
            if (saved == null) {
                failed = true
                false
            } else {
                page = saved
                savedBody = saved.body
                true
            }
        }

    fun close() {
        if (closing) return
        if (failed) {
            onDismiss()
            return
        }
        closing = true
        scope.launch {
            if (saveBody()) onDismiss() else closing = false
        }
    }

    fun leave(action: () -> Unit) {
        if (closing) return
        closing = true
        scope.launch {
            if (saveBody()) {
                onDismiss()
                action()
            } else {
                closing = false
            }
        }
    }

    fun rename(title: String) {
        val trimmed = title.trim()
        if (trimmed.isEmpty() || trimmed == page.title) return
        scope.launch {
            val saved = saveMutex.withLock { onSaveTitle(page, trimmed) }
            if (saved == null) {
                failed = true
            } else {
                page = saved
                if (draft == savedBody) savedBody = saved.body
            }
        }
    }

    fun setAttribute(namespace: String, key: String, value: String?) {
        scope.launch {
            val saved = saveMutex.withLock { onSaveAttribute(page, namespace, key, value) }
            if (saved == null) failed = true else page = saved
        }
    }

    LaunchedEffect(draft) {
        if (draft == savedBody) return@LaunchedEffect
        delay(700)
        saveBody()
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
                    failed = false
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
                    failed = false
                    editSession += 1
                },
                onOverwrite = {},
                onDelete = {},
                onRetry = {},
                onDone = ::close,
            )
        }
    }
}
