package org.harmion.folio

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.harmion.sdk.Alignment as TableAlignment
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Block.Embed as DocEmbed
import org.harmion.sdk.Documents
import org.harmion.sdk.ListMarker

/**
 * Renders one page body from the shared block model. Tables, embeds and code
 * are widgets; the rest is inline Markdown over the block text.
 *
 * [depth] is the host page's embed depth (0). Embeds render to depth 3; a
 * depth-4 embed shows 深すぎる and is opened from its cap. [seen] breaks cycles.
 */
@Composable
fun DocumentBody(
    page: Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int = 0,
    seen: Set<String> = emptySet(),
) {
    val document = remember(page.id, page.body) {
        runCatching { Documents.parse(page.body) }.getOrNull()
    }
    val path = seen + page.id
    if (document == null) {
        Text(
            text = page.body,
            color = FolioColors.BodyText,
            fontSize = 15.sp,
            lineHeight = 28.sp,
        )
        return
    }
    Column {
        for (block in document.blocks) {
            DocBlockView(block, index, onOpen, depth, path)
        }
    }
}

@Composable
private fun DocBlockView(
    block: DocBlock,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
) {
    val resolve: (String) -> Page? = { target -> index.resolve(target)?.let(index::page) }
    when (block) {
        is DocBlock.Heading ->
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

        is DocBlock.Paragraph ->
            Text(
                text = inlineText(block.text, resolve, onOpen),
                color = FolioColors.BodyText,
                fontSize = 15.sp,
                lineHeight = 28.sp,
                modifier = Modifier.padding(vertical = 3.dp),
            )

        is DocBlock.Quote ->
            Text(
                text = inlineText(block.text, resolve, onOpen),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 14.sp,
                lineHeight = 24.sp,
                modifier = Modifier.padding(start = 12.dp, top = 4.dp, bottom = 4.dp),
            )

        is DocBlock.Bullet ->
            Row(
                modifier =
                    Modifier.padding(
                        start = (block.depth * 18).dp,
                        top = 2.dp,
                        bottom = 2.dp,
                    ),
            ) {
                Text(
                    text = listMarker(block.marker),
                    color = FolioColors.Outline,
                    fontSize = 14.sp,
                    modifier = Modifier.padding(end = 6.dp),
                )
                Text(
                    text = inlineText(block.text, resolve, onOpen),
                    color = FolioColors.BodyText,
                    fontSize = 15.sp,
                    lineHeight = 26.sp,
                )
            }

        is DocBlock.Code -> CodeView(block.text, block.language)

        is DocBlock.Table -> TableView(block)

        is DocBlock.Embed -> EmbedView(block, index, onOpen, depth, path)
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
        is ListMarker.Ordered -> "${marker.number}."
    }

@Composable
private fun CodeView(text: String, language: String) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .background(FolioColors.Surface1, RoundedCornerShape(10.dp))
                .padding(12.dp),
    ) {
        if (language.isNotEmpty()) {
            Text(text = language, color = FolioColors.Outline, fontSize = 10.sp)
        }
        Text(
            text = text,
            color = FolioColors.CodeText,
            fontSize = 12.sp,
            lineHeight = 20.sp,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.padding(top = if (language.isEmpty()) 0.dp else 6.dp),
        )
    }
}

@Composable
private fun TableView(block: DocBlock.Table) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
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
                        .padding(horizontal = 10.dp, vertical = 7.dp),
            ) {
                row.cells.forEachIndexed { cellIndex, cell ->
                    if (cellIndex > 0) {
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(
                        text = cell.text.ifEmpty { " " },
                        color = if (rowIndex == 0) FolioColors.OnSurface else FolioColors.BodyText,
                        fontWeight = if (rowIndex == 0) FontWeight.SemiBold else FontWeight.Normal,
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

private fun tableAlign(alignment: TableAlignment?): TextAlign =
    when (alignment) {
        TableAlignment.LEFT -> TextAlign.Start
        TableAlignment.CENTER -> TextAlign.Center
        TableAlignment.RIGHT -> TextAlign.End
        else -> TextAlign.Start
    }

@Composable
private fun EmbedView(
    embed: DocEmbed,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
) {
    when (embed) {
        is DocEmbed.Page -> PageEmbed(embed, index, onOpen, depth, path)
        is DocEmbed.Fence -> FenceEmbed(embed, index, onOpen)
        is DocEmbed.Query ->
            MarkerEmbed(
                title = stringResource(R.string.embed_kind_query),
                marker = "!{{ ${embed.text} }}",
            )
        is DocEmbed.Interpreter ->
            MarkerEmbed(
                title = embed.provider,
                marker = "![${embed.provider}(${embed.args})]",
            )
    }
}

@Composable
private fun PageEmbed(
    embed: DocEmbed.Page,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    depth: Int,
    path: Set<String>,
) {
    val target =
        embed.id?.let(index::page)
            ?: embed.title?.let { title -> index.resolve(title)?.let(index::page) }
    if (target == null) {
        val message = if (embed.id != null) R.string.embed_deleted else R.string.embed_uncreated
        CapFrame(
            title = embed.title ?: embed.id ?: "",
            kind = stringResource(R.string.embed_kind_page),
        ) {
            Text(
                text = stringResource(message),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
        }
        return
    }
    val untitled = stringResource(R.string.untitled)
    val base = target.title.ifEmpty { untitled }
    CapFrame(
        title = embed.fragment?.let { "$base › $it" } ?: base,
        kind = stringResource(R.string.embed_kind_page),
        onClick = { onOpen(target.id) },
    ) {
        when {
            path.contains(target.id) ->
                Text(
                    text = stringResource(R.string.embed_cycle),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            depth + 1 > 3 ->
                Text(
                    text = stringResource(R.string.embed_too_deep),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            else -> DocumentBody(target, index, onOpen, depth + 1, path)
        }
    }
}

@Composable
private fun FenceEmbed(
    embed: DocEmbed.Fence,
    index: LinkIndex,
    onOpen: (String) -> Unit,
) {
    val target = embed.spec.id?.let(index::page)
    if (embed.spec.id != null && target == null) {
        CapFrame(
            title = embed.spec.preset,
            kind = stringResource(R.string.embed_kind_snippet),
        ) {
            Text(
                text = stringResource(R.string.embed_unavailable),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
        }
        return
    }
    val onClick: (() -> Unit)? = target?.let { page -> { onOpen(page.id) } }
    CapFrame(
        title = target?.title?.takeIf { it.isNotEmpty() } ?: embed.spec.preset,
        kind = stringResource(if (target == null) R.string.embed_kind_code else R.string.embed_kind_snippet),
        onClick = onClick,
    ) {
        CodeView(target?.body ?: embed.body, embed.spec.language)
    }
}

@Composable
private fun MarkerEmbed(title: String, marker: String) {
    CapFrame(title = title, kind = "") {
        Text(
            text = marker,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
        )
    }
}

@Composable
private fun CapFrame(
    title: String,
    kind: String,
    onClick: (() -> Unit)? = null,
    body: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(12.dp)),
    ) {
        val click =
            onClick?.let { action -> Modifier.clickable(role = Role.Button, onClick = action) }
                ?: Modifier
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .then(click)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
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
        }
        HorizontalDivider(color = FolioColors.OutlineVariant)
        Column(modifier = Modifier.padding(12.dp), content = body)
    }
}
