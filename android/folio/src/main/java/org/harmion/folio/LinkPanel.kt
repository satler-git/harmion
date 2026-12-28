package org.harmion.folio

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallReceived
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Icon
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The 2-hop guide is this wide; children are inset by the same amount. */
private val GUIDE_WIDTH = 2.dp
private val GUIDE_LEFT = 12.dp
private val GUIDE_CONTENT = 27.dp

/**
 * The page's links in one list: direct links first, then 2-hop routes. There are
 * no direction labels or section headings; a 2-hop route is a row with a guide
 * and children beneath it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LinksSheet(
    links: LinkList,
    onDismiss: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onAmbiguous: (LinkTarget) -> Unit = {},
) {
    val open: (String) -> Unit = { id ->
        onDismiss()
        onOpen(id)
    }
    val create: (String) -> Unit = { title ->
        onDismiss()
        onCreate(title)
    }
    val ambiguous: (LinkTarget) -> Unit = { target ->
        onDismiss()
        onAmbiguous(target)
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
        TransparentSheetBars()
        Column(modifier = Modifier.fillMaxWidth().fillMaxHeight()) {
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
                        onAmbiguous = ambiguous,
                    )
                }
                hasRows = links.plainDirect.isNotEmpty()

                links.groups.forEach { group ->
                    item(key = "via-" + (group.via.id ?: group.via.target ?: group.via.title)) {
                        LinkRow(
                            target = group.via,
                            child = false,
                            showDivider = hasRows,
                            onOpen = open,
                            onCreate = create,
                            onAmbiguous = ambiguous,
                        )
                    }
                    itemsIndexed(
                        group.targets,
                        key = { _, target ->
                            "h-" + (group.via.id ?: group.via.target ?: group.via.title) + "-" +
                                (target.id ?: target.target ?: target.title)
                        },
                    ) { row, target ->
                        LinkRow(
                            target = target,
                            child = true,
                            showDivider = row > 0,
                            onOpen = open,
                            onCreate = create,
                            onAmbiguous = ambiguous,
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
    onAmbiguous: (LinkTarget) -> Unit,
) {
    val page = target.page
    val enabled = page != null || target.creatable || target.ambiguous
    val unresolvedId = target.target?.trim()?.startsWith("id:") == true
    val title =
        when {
            page != null -> page.title.ifEmpty { stringResource(R.string.untitled) }
            unresolvedId -> stringResource(R.string.embed_unresolved)
            else -> target.title
        }
    val excerpt = remember(page?.body) { page?.bodyExcerpt() }
    val verticalPadding = if (child) 11.dp else 13.dp
    val titleSize = if (child) 15.sp else 16.sp
    val titleWeight = if (child) FontWeight.Medium else FontWeight.SemiBold
    val excerptSize = if (child) 13.sp else 13.5.sp
    val titleColor =
        when {
            page != null -> FolioColors.OnSurface
            else -> FolioColors.MissingLink
        }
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
                    when {
                        page != null -> onOpen(page.id)
                        target.ambiguous -> onAmbiguous(target)
                        target.creatable -> onCreate(target.title)
                    }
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
                        bottom = verticalPadding,
                    ),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (target.backlink) {
                        Icon(
                            Icons.AutoMirrored.Outlined.CallReceived,
                            contentDescription = stringResource(R.string.label_backlink),
                            tint = FolioColors.OnSurfaceVariant,
                            modifier = Modifier.padding(end = 6.dp).size(14.dp),
                        )
                    }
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
