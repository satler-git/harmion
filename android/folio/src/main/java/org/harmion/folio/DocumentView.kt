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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.outlined.CheckBoxOutlineBlank
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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
    textSize: BodyTextSize = BodyTextSize.Medium,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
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
                fontSize = textSize.bodySp.sp,
                lineHeight = textSize.lineSp.sp,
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
    val bulletItems =
        remember(blocks) {
            blocks.mapIndexedNotNull { blockIndex, block ->
                (block as? Block.Bullet)?.let { it.indent to blockIndex }
            }
        }
    val guides = remember(blocks) { guideLines(bulletItems) }
    val dashed = remember(blocks) { dashedGuides(bulletItems) }
    Column {
        blocks.forEachIndexed { blockIndex, block ->
            DocBlockView(
                block = block,
                host = page,
                index = index,
                onOpen = onOpen,
                depth = depth,
                path = path,
                interactive = interactive,
                onEditTarget = onEditTarget,
                textSize = textSize,
                onCreateLink = onCreateLink,
                onAmbiguousLink = onAmbiguousLink,
                showGuide = blockIndex in guides,
                dashedDepths =
                    dashed
                        .filter { blockIndex in it.fromLine..it.toLine }
                        .map { it.depth }
                        .distinct(),
            )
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
    textSize: BodyTextSize,
    onCreateLink: ((String) -> Unit)?,
    onAmbiguousLink: ((String) -> Unit)?,
    showGuide: Boolean,
    dashedDepths: List<Int> = emptyList(),
) {
    val resolve: (String) -> Page? = { target -> index.resolve(target)?.let(index::page) }
    val titleCount: (String) -> Int = index::titleCount
    fun inlineOf(text: String): InlineRendering =
        inlineRendering(text, resolve, onOpen, onCreateLink, onAmbiguousLink, titleCount)
    when (block) {
        is Block.Heading ->
            InlineMarkdownText(
                rendered = inlineOf(block.text),
                color = FolioColors.OnSurface,
                fontSize = headingSize(block.level),
                lineHeight = maxOf(textSize.lineSp, headingLine(block.level)).sp,
                fontWeight = headingWeight(block.level),
                modifier =
                    Modifier.padding(
                        top = if (block.level == 1) 20.dp else 14.dp,
                        bottom = 4.dp,
                    ),
            )

        is Block.Paragraph ->
            InlineMarkdownText(
                rendered = inlineOf(block.text),
                color = FolioColors.BodyText,
                fontSize = textSize.bodySp.sp,
                lineHeight = textSize.lineSp.sp,
                modifier = Modifier.padding(vertical = 3.dp),
            )

        is Block.Quote ->
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .height(IntrinsicSize.Min)
                        .padding(vertical = 4.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Box(
                    modifier =
                        Modifier
                            .width(3.dp)
                            .fillMaxHeight()
                            .background(FolioColors.OutlineVariant, RoundedCornerShape(2.dp)),
                )
                Spacer(Modifier.width(5.dp))
                InlineMarkdownText(
                    rendered = inlineOf(block.text),
                    color = FolioColors.BodyText,
                    fontSize = textSize.bodySp.sp,
                    lineHeight = (textSize.lineSp - 4).coerceAtLeast(1).sp,
                    modifier = Modifier.weight(1f),
                )
            }

        is Block.Bullet -> {
            val density = LocalDensity.current
            val leadingSp = block.indent * textSize.bodySp / 3f
            val leading = with(density) { leadingSp.sp.toDp() }
            val lineHeight = with(density) { textSize.lineSp.sp.toDp() }
            val guideX = with(density) { (guideOffsetEm(block.indent) * textSize.bodySp).sp.toDp() }
            val dashedXs =
                dashedDepths.map { depth ->
                    with(density) { (guideOffsetEm(depth) * textSize.bodySp).sp.toDp() }
                }
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .drawBehind {
                            if (showGuide) {
                                val x = guideX.toPx()
                                drawLine(
                                    FolioColors.Outline,
                                    Offset(x, 0f),
                                    Offset(x, size.height),
                                    strokeWidth = 2.dp.toPx(),
                                )
                            }
                            if (dashedXs.isNotEmpty()) {
                                val dash =
                                    PathEffect.dashPathEffect(
                                        floatArrayOf(GUIDE_DASH_ON.toPx(), GUIDE_DASH_OFF.toPx()),
                                        0f,
                                    )
                                for (guide in dashedXs) {
                                    val x = guide.toPx()
                                    drawLine(
                                        FolioColors.Outline,
                                        Offset(x, 0f),
                                        Offset(x, size.height),
                                        strokeWidth = 2.dp.toPx(),
                                        pathEffect = dash,
                                    )
                                }
                            }
                        }
                        .padding(start = leading, top = 2.dp, bottom = 2.dp),
                verticalAlignment = Alignment.Top,
            ) {
                val task = taskText(block.text)
                if (task != null) {
                    Box(
                        modifier = Modifier.height(lineHeight).width(22.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector =
                                if (task.checked) {
                                    Icons.Filled.CheckBox
                                } else {
                                    Icons.Outlined.CheckBoxOutlineBlank
                                },
                            contentDescription = null,
                            tint = if (task.checked) FolioColors.Primary else FolioColors.Outline,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    Text(
                        text = listMarker(block.marker),
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = textSize.bodySp.sp,
                        lineHeight = textSize.lineSp.sp,
                        modifier = Modifier.padding(end = 6.dp),
                    )
                }
                InlineMarkdownText(
                    rendered = inlineOf(task?.body ?: block.text),
                    color = FolioColors.BodyText,
                    fontSize = textSize.bodySp.sp,
                    lineHeight = textSize.lineSp.sp,
                    modifier = Modifier.weight(1f),
                )
            }
        }

        is Block.Code -> CodeView(block.text, block.language)

        is Block.Table -> TableWidget(block, index, onOpen, onCreateLink, onAmbiguousLink)

        is Block.Embed ->
            EmbedWidget(
                embed = block,
                host = host,
                index = index,
                onOpen = onOpen,
                depth = depth,
                path = path,
                interactive = interactive,
                onEditTarget = onEditTarget,
                textSize = textSize,
                onCreateLink = onCreateLink,
                onAmbiguousLink = onAmbiguousLink,
            )
    }
}

private fun headingSize(level: Int) =
    when (level) {
        1 -> 24.sp
        2 -> 21.sp
        3 -> 18.sp
        else -> 16.sp
    }

private fun headingLine(level: Int) =
    when (level) {
        1 -> 32
        2 -> 28
        3 -> 26
        else -> 24
    }

private fun headingWeight(level: Int) =
    if (level <= 2) FontWeight.Bold else FontWeight.SemiBold

private fun listMarker(marker: ListMarker): String =
    when (marker) {
        is ListMarker.Bullet -> "●"
        is ListMarker.Ordered -> "${marker.number}${marker.delimiter}"
    }


@Composable
internal fun TableWidget(
    block: Block.Table,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
    onVisibleRow: ((Int, String?) -> Unit)? = null,
) {
    val resolve: (String) -> Page? = { target -> index.resolve(target)?.let(index::page) }
    val columns = block.rows.maxOfOrNull { it.cells.size } ?: 0
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp)),
    ) {
        block.rows.forEachIndexed { rowIndex, row ->
            if (rowIndex > 0) {
                HorizontalDivider(color = if (rowIndex == 1) TableStrongLine else TableSoftLine)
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
                        }),
            ) {
                for (cellIndex in 0 until columns) {
                    val text =
                        row.cells
                            .getOrNull(cellIndex)
                            ?.text
                            ?.let(::unescapeTableCell)
                            .orEmpty()
                    InlineMarkdownText(
                        rendered =
                            inlineRendering(
                                text = if (text.isEmpty()) " " else text,
                                resolve = resolve,
                                onOpen = onOpen,
                                onCreate = onCreateLink,
                                onAmbiguous = onAmbiguousLink,
                                titleCount = index::titleCount,
                            ),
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
                        modifier =
                            Modifier
                                .weight(1f)
                                .tableColumnDivider(cellIndex)
                                .padding(horizontal = 10.dp, vertical = 7.dp),
                    )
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
    textSize: BodyTextSize = BodyTextSize.Medium,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
) {
    when (embed) {
        is Block.Embed.Page ->
            PageEmbed(embed, host, index, onOpen, depth, path, interactive, onRemove, onEditTarget, textSize, onCreateLink, onAmbiguousLink)
        is Block.Embed.Fence -> FenceEmbed(embed, index, onOpen, interactive, onRemove, onEditTarget)
        is Block.Embed.Query ->
            CollectionEmbed(embed, index, onOpen, depth, path, onRemove, onEditQuery, textSize, onCreateLink, onAmbiguousLink)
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
    textSize: BodyTextSize = BodyTextSize.Medium,
    onCreateLink: ((String) -> Unit)? = null,
    onAmbiguousLink: ((String) -> Unit)? = null,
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
                textSize,
                onCreateLink,
                onAmbiguousLink,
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
                    .heightIn(min = 40.dp)
                    .then(click)
                    .padding(start = 12.dp, end = 0.dp),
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
                    Box(
                        modifier =
                            Modifier
                                .size(48.dp)
                                .clickable(role = Role.Button) {
                                    keyboard?.hide()
                                    menuOpen = true
                                }
                                .semantics { contentDescription = menu },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "⋯",
                            color = FolioColors.OnSurfaceVariant,
                            fontSize = 16.sp,
                        )
                    }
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
