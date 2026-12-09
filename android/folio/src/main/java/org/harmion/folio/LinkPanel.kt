package org.harmion.folio

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The 2-hop guide is this wide; children are inset by the same amount. */
private val GUIDE_WIDTH = 2.dp
private val GUIDE_LEFT = 12.dp
private val GUIDE_CONTENT = 27.dp
private val GROUP_GAP = 18.dp

/**
 * The page's links in one list: direct links first, then 2-hop routes. There are
 * no direction labels or section headings; a 2-hop route is a row with a guide
 * and children beneath it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LinksSheet(
    pageTitle: String,
    links: LinkList,
    onDismiss: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
) {
    val open: (String) -> Unit = { id ->
        onDismiss()
        onOpen(id)
    }
    val create: (String) -> Unit = { title ->
        onDismiss()
        onCreate(title)
    }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 22.dp, topEnd = 22.dp),
        containerColor = FolioColors.Surface1,
        contentColor = FolioColors.OnSurface,
        dragHandle = { BottomSheetDefaults.DragHandle() },
    ) {
        Column(modifier = Modifier.fillMaxWidth().fillMaxHeight()) {
            Text(
                text = pageTitle.ifEmpty { stringResource(R.string.untitled) },
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 20.dp).padding(bottom = 6.dp).semantics { heading() },
            )
            LazyColumn(
                modifier = Modifier.fillMaxWidth().weight(1f),
                contentPadding = PaddingValues(start = 20.dp, top = 2.dp, end = 20.dp, bottom = 44.dp),
            ) {
                var hasRows = false
                itemsIndexed(
                    links.plainDirect,
                    key = { _, target -> "d-" + (target.id ?: target.target ?: target.title) },
                ) { row, target ->
                    LinkRow(
                        target = target,
                        child = false,
                        showDivider = row > 0,
                        onOpen = open,
                        onCreate = create,
                    )
                }
                hasRows = links.plainDirect.isNotEmpty()

                links.groups.forEach { group ->
                    if (hasRows) {
                        item(key = "gap-" + group.via.id) { Spacer(Modifier.height(GROUP_GAP)) }
                    }
                    item(key = "via-" + group.via.id) {
                        LinkRow(
                            target = LinkTarget(group.via, group.via.title, null, false),
                            child = false,
                            showDivider = false,
                            via = true,
                            onOpen = open,
                            onCreate = create,
                        )
                    }
                    itemsIndexed(
                        group.targets,
                        key = { _, target -> "h-" + group.via.id + "-" + target.id },
                    ) { row, target ->
                        LinkRow(
                            target = LinkTarget(target, target.title, null, false),
                            child = true,
                            showDivider = row > 0,
                            onOpen = open,
                            onCreate = create,
                        )
                    }
                    hasRows = true
                }
            }
        }
    }
}

@Composable
private fun LinkRow(
    target: LinkTarget,
    child: Boolean,
    showDivider: Boolean,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    via: Boolean = false,
) {
    val page = target.page
    val enabled = page != null || target.creatable
    val unresolvedId = target.target?.trim()?.startsWith("id:") == true
    val title =
        when {
            page != null -> page.title.ifEmpty { stringResource(R.string.untitled) }
            unresolvedId -> stringResource(R.string.embed_unresolved)
            else -> target.title
        }
    val tag =
        when {
            target.target == null -> null
            target.creatable -> stringResource(R.string.embed_uncreated)
            unresolvedId -> null
            else -> stringResource(R.string.embed_unresolved)
        }
    val excerpt = remember(page?.body) { page?.bodyExcerpt() }
    val verticalPadding = if (child) 11.dp else 13.dp
    val titleSize = if (child) 15.sp else 16.sp
    val titleWeight = if (child) FontWeight.Medium else FontWeight.SemiBold
    val excerptSize = if (child) 13.sp else 13.5.sp
    val titleColor = if (enabled) FolioColors.OnSurface else FolioColors.Outline
    val createLabel =
        if (target.target != null && target.creatable) {
            stringResource(R.string.action_create_named, target.title)
        } else {
            null
        }

    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .then(
                    if (child) {
                        Modifier.drawBehind {
                            val x = GUIDE_LEFT.toPx() + GUIDE_WIDTH.toPx() / 2f
                            drawLine(
                                color = FolioColors.Primary.copy(alpha = 0.26f),
                                start = Offset(x, 0f),
                                end = Offset(x, size.height),
                                strokeWidth = GUIDE_WIDTH.toPx(),
                            )
                        }
                    } else {
                        Modifier
                    },
                )
                .clickable(
                    enabled = enabled,
                    role = Role.Button,
                    onClickLabel = createLabel,
                ) {
                    if (page != null) onOpen(page.id) else if (target.creatable) onCreate(target.title)
                },
        verticalAlignment = Alignment.Top,
    ) {
        if (child) Spacer(Modifier.width(GUIDE_CONTENT))
        Column(modifier = Modifier.weight(1f)) {
            if (showDivider) HorizontalDivider(color = FolioColors.Hairline)
            Column(
                modifier =
                    Modifier.padding(
                        top = verticalPadding,
                        bottom = if (via) 10.dp else verticalPadding,
                    ),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = title,
                        color = titleColor,
                        fontSize = titleSize,
                        lineHeight = if (child) 22.sp else 24.sp,
                        fontWeight = titleWeight,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (tag != null) {
                        Text(
                            text = tag,
                            color = FolioColors.Outline,
                            fontSize = 10.sp,
                            modifier =
                                Modifier
                                    .padding(start = 8.dp)
                                    .background(FolioColors.Surface2, RoundedCornerShape(4.dp))
                                    .padding(horizontal = 5.dp, vertical = 2.dp),
                        )
                    }
                }
                if (!excerpt.isNullOrBlank()) {
                    Text(
                        text = excerpt,
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = excerptSize,
                        lineHeight = if (child) 19.sp else 20.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(top = 3.dp),
                    )
                }
            }
        }
    }
}
