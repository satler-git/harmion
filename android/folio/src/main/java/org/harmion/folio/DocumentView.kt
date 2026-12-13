package org.harmion.folio

import android.util.LruCache
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private object DocumentCache {
    private val cache = object : LruCache<String, Document>(16) {}

    fun parse(page: Page): Document? {
        val key = page.id + "\u0000" + page.body
        cache.get(key)?.let { return it }
        val document = runCatching { FolioDocuments.parse(page.body) }.getOrNull() ?: return null
        cache.put(key, document)
        return document
    }
}

/**
 * Renders one page body from the shared block model. Tables, embeds and code
 * are widgets; the rest is inline Markdown over the block text.
 *
 * [depth] is the host page's embed depth (0). Embeds render to depth 3; a
 * depth-4 embed shows 深すぎる and is opened from its cap. [seen] breaks cycles.
 * [fragment] narrows the body to a `#section` (a `#^block` reference is not
 * supported and shows a placeholder).
 */
@Composable
fun DocumentBody(
    page: Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int = 0,
    seen: Set<String> = emptySet(),
    fragment: String? = null,
    interactive: Boolean = true,
    onEditTarget: ((Page, String?) -> Unit)? = null,
) {
    val document = remember(page.id, page.body) { DocumentCache.parse(page) }
    val path = seen + page.id
    if (document == null) {
        Column {
            Text(
                text = stringResource(R.string.state_parse_failed),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
                modifier = Modifier.padding(bottom = 6.dp),
            )
            Text(
                text = page.body,
                color = FolioColors.BodyText,
                fontSize = 15.sp,
                lineHeight = 28.sp,
            )
        }
        return
    }
    val blocks = remember(document, fragment) { blocksForFragment(document, fragment) }
    if (blocks == null) {
        Text(
            text = stringResource(R.string.embed_fragment_missing),
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
        )
        return
    }
    Column {
        for (block in blocks) {
            DocBlockView(block, page, index, onOpen, depth, path, interactive, onEditTarget)
        }
    }
}

@Composable
private fun DocBlockView(
    block: Block,
    host: Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
    interactive: Boolean,
    onEditTarget: ((Page, String?) -> Unit)?,
) {
    val resolve: (String) -> Page? = { target -> index.resolve(target)?.let(index::page) }
    when (block) {
        is Block.Heading ->
            Text(
                text = inlineText(block.text, resolve, onOpen),
                color = FolioColors.OnSurface,
                fontSize = headingSize(block.level),
                lineHeight = headingLine(block.level),
                fontWeight = FontWeight.Bold,
                modifier =
                    Modifier.padding(
                        top = if (block.level == 1) 20.dp else 14.dp,
                        bottom = 4.dp,
                    ),
            )

        is Block.Paragraph ->
            Text(
                text = inlineText(block.text, resolve, onOpen),
                color = FolioColors.BodyText,
                fontSize = 15.sp,
                lineHeight = 28.sp,
                modifier = Modifier.padding(vertical = 3.dp),
            )

        is Block.Quote ->
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .height(IntrinsicSize.Min)
                        .padding(start = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Box(
                    modifier =
                        Modifier
                            .width(3.dp)
                            .fillMaxHeight()
                            .background(FolioColors.OutlineVariant, RoundedCornerShape(2.dp)),
                )
                Spacer(Modifier.width(9.dp))
                Text(
                    text = inlineText(block.text, resolve, onOpen),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 14.sp,
                    lineHeight = 21.sp,
                    modifier = Modifier.weight(1f),
                )
            }

        is Block.Bullet ->
            Row(
                modifier =
                    Modifier
                        .drawBehind {
                            repeat(block.depth) { level ->
                                val x = (level * 18 + 9).dp.toPx()
                                drawLine(
                                    FolioColors.OutlineVariant,
                                    Offset(x, 0f),
                                    Offset(x, size.height),
                                    strokeWidth = 1.dp.toPx(),
                                )
                            }
                        }
                        .padding(start = (block.depth * 18).dp, top = 2.dp, bottom = 2.dp),
            ) {
                val task = taskText(block.text)
                Text(
                    text =
                        task?.let { if (it.checked) "☑" else "☐" }
                            ?: listMarker(block.marker),
                    color = FolioColors.Outline,
                    fontSize = 14.sp,
                    modifier = Modifier.padding(end = 6.dp),
                )
                Text(
                    text = inlineText(task?.body ?: block.text, resolve, onOpen),
                    color = FolioColors.BodyText,
                    fontSize = 15.sp,
                    lineHeight = 26.sp,
                )
            }

        is Block.Code -> CodeView(block.text, block.language)

        is Block.Table -> TableWidget(block, index, onOpen)

        is Block.Embed -> EmbedWidget(block, host, index, onOpen, depth, path, interactive, onEditTarget = onEditTarget)
    }
}

private fun headingSize(level: Int) =
    when (level) {
        1 -> 24.sp
        2 -> 20.sp
        3 -> 18.sp
        else -> 16.sp
    }

private fun headingLine(level: Int) =
    when (level) {
        1 -> 32.sp
        2 -> 28.sp
        3 -> 26.sp
        else -> 24.sp
    }

private fun listMarker(marker: ListMarker): String =
    when (marker) {
        is ListMarker.Bullet -> "・"
        is ListMarker.Ordered -> "${marker.number}${marker.delimiter}"
    }


@Composable
internal fun TableWidget(
    block: Block.Table,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    onVisibleRow: ((Int, String?) -> Unit)? = null,
    onEdit: (() -> Unit)? = null,
) {
    val resolve: (String) -> Page? = { target -> index.resolve(target)?.let(index::page) }
    val columns = block.rows.maxOfOrNull { it.cells.size } ?: 0
    Column(modifier = Modifier.fillMaxWidth()) {
        val edit = onEdit
        if (edit != null) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                horizontalArrangement = Arrangement.End,
            ) {
                Text(
                    text = stringResource(R.string.action_edit_table),
                    color = FolioColors.Primary,
                    fontSize = 12.sp,
                    modifier =
                        Modifier
                            .clickable(role = Role.Button, onClick = edit)
                            .padding(horizontal = 4.dp, vertical = 6.dp),
                )
            }
        }
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .padding(top = if (edit == null) 8.dp else 0.dp, bottom = 8.dp)
                    .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp)),
        ) {
            block.rows.forEachIndexed { rowIndex, row ->
                if (rowIndex > 0) {
                    HorizontalDivider(color = FolioColors.OutlineVariant)
                }
                Row(
                    modifier =
                        Modifier
                            .fillMaxWidth()
                            .then(if (onVisibleRow == null) Modifier else Modifier.onGloballyPositioned { coordinates ->
                                val excerpt = if (coordinates.boundsInWindow().height > 0f) {
                                    row.cells.joinToString("  ") { unescapeTableCell(it.text) }.trim()
                                } else null
                                onVisibleRow(rowIndex, excerpt)
                            })
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                ) {
                    for (cellIndex in 0 until columns) {
                        if (cellIndex > 0) {
                            Spacer(Modifier.width(8.dp))
                        }
                        val text =
                            row.cells
                                .getOrNull(cellIndex)
                                ?.text
                                ?.let(::unescapeTableCell)
                                .orEmpty()
                        Text(
                            text =
                                if (text.isEmpty()) {
                                    AnnotatedString(" ")
                                } else {
                                    inlineText(text, resolve, onOpen)
                                },
                            color =
                                if (rowIndex == 0) {
                                    FolioColors.OnSurface
                                } else {
                                    FolioColors.BodyText
                                },
                            fontWeight =
                                if (rowIndex == 0) {
                                    FontWeight.SemiBold
                                } else {
                                    FontWeight.Normal
                                },
                            fontSize = 13.sp,
                            lineHeight = 20.sp,
                            textAlign = tableAlign(block.align.getOrNull(cellIndex)),
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

private fun tableAlign(alignment: TableAlignment?): TextAlign =
    when (alignment) {
        TableAlignment.LEFT -> TextAlign.Start
        TableAlignment.CENTER -> TextAlign.Center
        TableAlignment.RIGHT -> TextAlign.End
        else -> TextAlign.Start
    }

@Composable
internal fun EmbedWidget(
    embed: Block.Embed,
    host: Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
    interactive: Boolean = true,
    onRemove: (() -> Unit)? = null,
    onEditQuery: ((String) -> Unit)? = null,
    onEditTarget: ((Page, String?) -> Unit)? = null,
) {
    when (embed) {
        is Block.Embed.Page ->
            PageEmbed(embed, host, index, onOpen, depth, path, interactive, onRemove, onEditTarget)
        is Block.Embed.Fence -> FenceEmbed(embed, index, onOpen, interactive, onRemove, onEditTarget)
        is Block.Embed.Query ->
            CollectionEmbed(embed, index, onOpen, depth, path, onRemove, onEditQuery)
        is Block.Embed.Interpreter ->
            MarkerEmbed(
                title = embed.provider,
                marker = "![${embed.provider}(${embed.args})]",
                kind = stringResource(R.string.embed_kind_interpreter),
                onRemove = onRemove,
            )
    }
}

@Composable
private fun PageEmbed(
    embed: Block.Embed.Page,
    host: Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
    interactive: Boolean,
    onRemove: (() -> Unit)? = null,
    onEditTarget: ((Page, String?) -> Unit)? = null,
) {
    // `![[#section]]` refers to a section of the page it is written on.
    val fragmentOnly = embed.id == null && embed.title == null && embed.fragment != null
    val target =
        if (fragmentOnly) {
            host
        } else {
            index.resolve(embed.raw)?.let(index::page) ?: embed.id?.let(index::page)
        }
    if (target == null) {
        val title = embed.title
        val message =
            when {
                embed.id != null -> R.string.embed_unresolved
                title != null && index.titleCount(title) > 1 -> R.string.embed_ambiguous
                else -> R.string.embed_uncreated
            }
        val missing: @Composable () -> Unit = {
            CapFrame(
                title = capTitle(embed),
                kind = stringResource(R.string.embed_kind_page),
                onRemove = onRemove,
            ) {
                Text(
                    text = stringResource(message),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            }
        }
        val imageId = embed.id
        if (imageId == null) missing() else PendingImage(host.id, imageId, onRemove) {
            AttachmentEmbed(imageId, onRemove, missing)
        }
        return
    }
    val untitled = stringResource(R.string.untitled)
    if ("attachment" in target.kinds) {
        OriginalImage(target, onRemove)
        return
    }
    val base = target.title.ifEmpty { untitled }
    val fragment = embed.fragment
    // A same-page section is not a cycle; a real self-embed is.
    val samePageSection = target.id == host.id && fragment != null
    val cycle = path.contains(target.id) && !samePageSection
    val tooDeep = depth + 1 > 3
    val blockRef = fragment?.startsWith("^") == true
    val editTarget =
        if (interactive && !cycle && !tooDeep && !blockRef &&
            canEditEmbeddedPage(depth, target.token, fragment) && onEditTarget != null
        ) {
            { onEditTarget(target, null) }
        } else {
            null
        }
    var collapsed by rememberSaveable(embed.raw) { mutableStateOf(false) }
    CapFrame(
        title = fragment?.let { "$base › $it" } ?: base,
        kind = stringResource(R.string.embed_kind_page),
        onClick = if (interactive) { { onOpen(target.id) } } else null,
        onEdit = editTarget,
        collapsed = collapsed,
        onToggle = if (!cycle && !tooDeep && !blockRef) { { collapsed = !collapsed } } else null,
        onOpenPage = if (interactive) { { onOpen(target.id) } } else null,
        onRemove = onRemove,
    ) {
        when {
            cycle ->
                Text(
                    text = stringResource(R.string.embed_cycle),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            tooDeep ->
                Text(
                    text = stringResource(R.string.embed_too_deep),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            blockRef ->
                Text(
                    text = stringResource(R.string.embed_block_ref),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            collapsed -> CollapsedPreview(target.body) { collapsed = false }
            target.body.isBlank() && editTarget != null -> {
                TextButton(onClick = editTarget) {
                    Text(stringResource(R.string.action_edit_embed))
                }
            }
            else -> DocumentBody(
                target,
                index,
                onOpen,
                depth + 1,
                path,
                fragment,
                interactive,
                onEditTarget,
            )
        }
    }
}

private fun capTitle(embed: Block.Embed.Page): String =
    embed.label
        ?: embed.title
        ?: embed.fragment?.let { "… › $it" }
        ?: ""

@Composable
private fun FenceEmbed(
    embed: Block.Embed.Fence,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    interactive: Boolean,
    onRemove: (() -> Unit)? = null,
    onEditTarget: ((Page, String?) -> Unit)? = null,
) {
    val target = embed.spec.id?.let(index::page)
    if (embed.spec.id != null && target == null) {
        CapFrame(
            title = embed.spec.preset,
            kind = stringResource(R.string.embed_kind_snippet),
            onRemove = onRemove,
        ) {
            Text(
                text = stringResource(R.string.embed_unavailable),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
        }
        return
    }
    val onClick: (() -> Unit)? =
        if (interactive) target?.let { page -> { onOpen(page.id) } } else null
    val editTarget =
        if (interactive && target != null && target.token.isNotEmpty() &&
            onEditTarget != null
        ) {
            { onEditTarget(target, embed.spec.language) }
        } else {
            null
        }
    var collapsed by rememberSaveable(embed.body, embed.spec.preset) { mutableStateOf(false) }
    CapFrame(
        title = target?.title?.takeIf { it.isNotEmpty() } ?: embed.spec.preset,
        kind = stringResource(if (target == null) R.string.embed_kind_code else R.string.embed_kind_snippet),
        onClick = onClick,
        onEdit = editTarget,
        collapsed = collapsed,
        onToggle = { collapsed = !collapsed },
        onOpenPage = onClick,
        onRemove = onRemove,
    ) {
        if (collapsed) {
            CollapsedPreview(target?.body ?: embed.body) { collapsed = false }
        } else {
            CodeView(target?.body ?: embed.body, embed.spec.language)
        }
    }
}

@Composable
private fun MarkerEmbed(
    title: String,
    marker: String,
    kind: String = "",
    onRemove: (() -> Unit)? = null,
) {
    CapFrame(title = title, kind = kind, onRemove = onRemove) {
        Text(
            text = marker,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
        )
    }
}

@Composable
internal fun CapFrame(
    title: String,
    kind: String,
    onClick: (() -> Unit)? = null,
    onEdit: (() -> Unit)? = null,
    collapsed: Boolean? = null,
    onToggle: (() -> Unit)? = null,
    onOpenPage: (() -> Unit)? = null,
    onRemove: (() -> Unit)? = null,
    body: @Composable ColumnScope.() -> Unit,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val keyboard = LocalSoftwareKeyboardController.current
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(12.dp)),
    ) {
        val titleAction = onEdit ?: onClick
        val click =
            titleAction?.let { action -> Modifier.clickable(role = Role.Button, onClick = action) }
                ?: Modifier
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .then(click)
                    .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = title,
                color = FolioColors.OnSurface,
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (kind.isNotEmpty()) {
                Text(
                    text = kind,
                    color = FolioColors.Outline,
                    fontSize = 10.sp,
                    modifier = Modifier.padding(start = 8.dp),
                )
            }
            if (onToggle != null || onEdit != null || onOpenPage != null || onRemove != null) {
                val menu = stringResource(R.string.action_menu)
                Box {
                    Text(
                        text = "⋯",
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 16.sp,
                        modifier =
                            Modifier
                                .clickable(role = Role.Button) {
                                    keyboard?.hide()
                                    menuOpen = true
                                }
                                .semantics { contentDescription = menu }
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                    DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                        if (onToggle != null) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text =
                                            stringResource(
                                                if (collapsed == true) {
                                                    R.string.action_expand
                                                } else {
                                                    R.string.action_collapse
                                                },
                                            ),
                                        fontSize = 13.sp,
                                    )
                                },
                                onClick = {
                                    menuOpen = false
                                    onToggle()
                                },
                            )
                        }
                        if (onEdit != null) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = stringResource(R.string.action_edit_embed),
                                        fontSize = 13.sp,
                                    )
                                },
                                onClick = {
                                    menuOpen = false
                                    onEdit()
                                },
                            )
                        }
                        if (onOpenPage != null) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = stringResource(R.string.action_open_page),
                                        fontSize = 13.sp,
                                    )
                                },
                                onClick = {
                                    menuOpen = false
                                    onOpenPage()
                                },
                            )
                        }
                        if (onRemove != null) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = stringResource(R.string.action_remove_embed),
                                        fontSize = 13.sp,
                                    )
                                },
                                onClick = {
                                    menuOpen = false
                                    onRemove()
                                },
                            )
                        }
                    }
                }
            }
        }
        HorizontalDivider(color = FolioColors.OutlineVariant)
        Column(modifier = Modifier.padding(12.dp), content = body)
    }
}

@Composable
private fun CollapsedPreview(text: String, onExpand: () -> Unit) {
    val preview = embedPreview(text)
    if (preview.isNotEmpty()) {
        Text(
            text = preview,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
    Text(
        text = stringResource(R.string.action_expand),
        color = FolioColors.Primary,
        fontSize = 12.sp,
        modifier =
            Modifier
                .padding(top = 6.dp)
                .clickable(role = Role.Button, onClick = onExpand),
    )
}

/** The first lines of [body], used by a collapsed embed. */
internal fun embedPreview(body: String, maxLines: Int = 2, maxChars: Int = 120): String {
    val text =
        body
            .lineSequence()
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .take(maxLines)
            .joinToString(" ")
    return if (text.length > maxChars) text.take(maxChars).trimEnd() + "…" else text
}

/** Depth 2 and below is editable; a fragment and a read-only token are not. */
internal fun canEditEmbeddedPage(depth: Int, token: String, fragment: String?): Boolean =
    depth <= 1 && token.isNotEmpty() && fragment == null
