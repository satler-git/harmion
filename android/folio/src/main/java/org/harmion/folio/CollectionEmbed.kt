package org.harmion.folio

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException

@Composable
internal fun CollectionEmbed(
    embed: Block.Embed.Query,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
    onRemove: (() -> Unit)?,
    onEditQuery: ((String) -> Unit)? = null,
    textSize: BodyTextSize = BodyTextSize.Medium,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
) {
    var editing by remember { mutableStateOf(false) }
    var query by remember(embed.text) { mutableStateOf(embed.text) }
    val model = LocalOriginals.current
    val terms = embed.terms
    if (terms == null || model == null || depth >= 3) {
        CapFrame(
            title = stringResource(R.string.embed_kind_query),
            kind = "",
            onEdit = onEditQuery?.let { { editing = true } },
            onRemove = onRemove,
        ) {
            Text(stringResource(R.string.embed_unresolved), color = FolioColors.OnSurfaceVariant)
        }
        if (editing && onEditQuery != null) {
            CollectionQueryEditor(
                query = query,
                onQueryChange = { query = it },
                onDismiss = {
                    editing = false
                    query = embed.text
                },
                onSave = {
                    editing = false
                    onEditQuery(query.trim())
                },
            )
        }
        return
    }
    val state by model.state.collectAsStateWithLifecycle()
    val result by produceState<Result<CollectionResult>?>(null, model, terms, path, state.status, state.live, state.cached) {
        value = null
        try {
            model.readCollection(terms, path, state.live) { value = Result.success(it) }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            value = Result.failure(error)
        }
    }
    val collection = result?.getOrNull()
    val pages = collection?.pages.orEmpty()
    if (collection != null && pages.isEmpty() && onRemove == null) return
    CapFrame(
        title = stringResource(R.string.embed_kind_query),
        kind = "",
        onEdit = onEditQuery?.let { { editing = true } },
        onRemove = onRemove,
    ) {
        if ((!state.live && pages.isEmpty()) || result?.isFailure == true) {
            Text(stringResource(R.string.embed_unresolved), color = FolioColors.OnSurfaceVariant)
        }
        for (page in pages) {
            key(page.id) {
                DocumentBody(
                    page,
                    index,
                    onOpen,
                    depth = depth + 1,
                    seen = path,
                    textSize = textSize,
                    onCreateLink = onCreateLink,
                    onAmbiguousLink = onAmbiguousLink,
                )
                TextButton(onClick = { onOpen(page.id) }) {
                    Text(stringResource(R.string.action_open_page))
                }
            }
        }
        val hidden = collection?.hidden ?: 0
        if (hidden > 0) {
            Text(
                text = stringResource(R.string.embed_more_items, hidden),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
            )
        }
    }
    if (editing && onEditQuery != null) {
        CollectionQueryEditor(
            query = query,
            onQueryChange = { query = it },
            onDismiss = {
                editing = false
                query = embed.text
            },
            onSave = {
                editing = false
                onEditQuery(query.trim())
            },
        )
    }
}

@Composable
private fun CollectionQueryEditor(
    query: String,
    onQueryChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSave: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.action_edit_embed)) },
        text = {
            BasicTextField(
                value = query,
                onValueChange = { value -> onQueryChange(value.replace("\n", "")) },
                singleLine = true,
                textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            )
        },
        confirmButton = {
            TextButton(onClick = onSave, enabled = query.isNotBlank()) {
                Text(stringResource(R.string.action_save))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_cancel))
            }
        },
    )
}

@Composable
internal fun LinkedContentDialog(
    id: String,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    onDismiss: () -> Unit,
    textSize: BodyTextSize = BodyTextSize.Medium,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
) {
    val model = LocalOriginals.current ?: return
    val state by model.state.collectAsStateWithLifecycle()
    val page by produceState<Result<Page?>?>(null, model, id, state.status, state.live) {
        value = null
        if (!state.live) return@produceState
        try {
            value = Result.success(model.readLinkedContent(id))
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            value = Result.failure(error)
        }
    }
    val target = page?.getOrNull()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = target?.title?.takeIf(String::isNotBlank)?.let { title -> { Text(title) } },
        text = {
            Column(Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState())) {
                when {
                    !state.live || (page != null && target == null) -> Text(stringResource(R.string.embed_unresolved), color = FolioColors.OnSurfaceVariant)
                    target == null -> CircularProgressIndicator()
                    "attachment" in target.kinds -> OriginalImage(target, onRemove = null)
                    else ->
                        DocumentBody(
                            target,
                            index,
                            onOpen,
                            textSize = textSize,
                            onCreateLink = onCreateLink,
                            onAmbiguousLink = onAmbiguousLink,
                        )
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
    )
}

@Composable
internal fun AttachmentEmbed(id: String, onRemove: (() -> Unit)? = null, fallback: @Composable () -> Unit = {}) {
    val model = LocalOriginals.current
    val live = model?.state?.collectAsStateWithLifecycle()?.value?.live == true
    val attachment by produceState<Page?>(null, model, id, live) {
        value = null
        if (!live) return@produceState
        value = try {
            model?.readLinkedContent(id)?.takeIf { "attachment" in it.kinds }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }
    }
    val image = attachment
    if (image != null) OriginalImage(image, onRemove) else fallback()
}
