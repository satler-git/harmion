package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.FormatIndentDecrease
import androidx.compose.material.icons.outlined.FormatIndentIncrease
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.outlined.FormatQuote
import androidx.compose.material.icons.outlined.Redo
import androidx.compose.material.icons.outlined.Undo
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties

@Composable
internal fun ConflictBanner(
    fields: Set<String>,
    deletion: Boolean,
    failed: Boolean,
    onResolve: () -> Unit,
) {
    val body = stringResource(R.string.conflict_field_body)
    val kinds = stringResource(R.string.conflict_field_kinds)
    val deleted = stringResource(R.string.conflict_field_deletion)
    val labels =
        fields.sorted().map { field ->
            when (field) {
                "body" -> body
                "kinds" -> kinds
                else -> field.replace('/', '.')
            }
        } + if (deletion) listOf(deleted) else emptyList()
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .background(FolioColors.Surface1)
                .padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = stringResource(R.string.label_conflict),
                color = MaterialTheme.colorScheme.error,
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = labels.joinToString("、"),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
            if (failed) {
                Text(
                    text = stringResource(R.string.state_resolve_failed),
                    color = MaterialTheme.colorScheme.error,
                    fontSize = 11.sp,
                )
            }
        }
        Text(
            text = stringResource(R.string.action_resolve),
            color = FolioColors.Primary,
            fontSize = 12.sp,
            modifier =
                Modifier
                    .clickable(role = Role.Button, onClick = onResolve)
                    .padding(horizontal = 8.dp, vertical = 8.dp),
        )
    }
}

internal enum class BottomBarMode {
    Navigation,
    Editor,
    Table,
    Hidden,
}

@Composable
internal fun EditorToolbar(
    value: TextFieldValue?,
    pages: List<Page>,
    visits: Map<String, Visit> = emptyMap(),
    enabled: Boolean,
    canUndo: Boolean,
    canRedo: Boolean,
    canFold: Boolean,
    folded: Boolean,
    canMoveUp: Boolean,
    canMoveDown: Boolean,
    onCreate: (String) -> Unit,
    onCreateLinked: (String) -> Unit,
    onInsertImage: (() -> Unit)?,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onFold: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onApply: (TextFieldValue) -> Unit,
) {
    if (!enabled) return
    val visiblePages = remember(pages) { pages.filterNot { it.isSettings } }
    val completion =
        value?.let {
            val cursor = it.selection.start
            val openAt = it.text.lastIndexOf("[[", cursor - 1)
            if (openAt >= 0 && cursor - openAt <= 512) {
                linkCompletion(it.text, cursor)
            } else {
                null
            }
        }
    val now = remember { System.currentTimeMillis() * 1000L }
    val candidates =
        remember(visiblePages, completion?.query, visits, now) {
            completion?.let { linkCandidates(visiblePages, it.query, visits = visits, now = now) }.orEmpty()
        }
    val create = completion != null && completion.query.isNotBlank() &&
        searchNeedsCreate(visiblePages, completion.query)
    Surface(
        color = FolioColors.Surface1,
        shadowElevation = 8.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column {
            if (completion != null && value != null) {
                for (page in candidates) {
                    Row(
                        modifier =
                            Modifier
                                .fillMaxWidth()
                                .clickable(role = Role.Button) {
                                    onApply(applyLinkCompletion(value, completion, page.title))
                                }
                                .padding(horizontal = 20.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = page.title,
                            color = FolioColors.OnSurface,
                            fontSize = 14.5.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        if (page.body.isBlank()) Tag(stringResource(R.string.label_empty_page))
                        if (page.isTemplate) Tag(stringResource(R.string.label_template))
                    }
                }
                if (create) {
                    CreateNamedRow(completion.query.trim()) { title ->
                        onApply(applyLinkCompletion(value, completion, title))
                        onCreateLinked(title)
                    }
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier =
                        Modifier
                            .weight(1f)
                            .horizontalScroll(rememberScrollState())
                            .padding(horizontal = 2.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(0.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (onInsertImage != null) {
                        ToolbarIconAction(
                            icon = Icons.Outlined.Image,
                            description = stringResource(R.string.original_insert),
                            enabled = value != null,
                            onClick = onInsertImage,
                        )
                    }
                    ToolbarIconAction(
                        icon = Icons.Outlined.Undo,
                        description = stringResource(R.string.action_undo),
                        enabled = canUndo,
                        onClick = onUndo,
                    )
                    ToolbarIconAction(
                        icon = Icons.Outlined.Redo,
                        description = stringResource(R.string.action_redo),
                        enabled = canRedo,
                        onClick = onRedo,
                    )
                    ToolbarDivider()
                    ToolbarTextAction(
                        label = "#",
                        description = stringResource(R.string.label_heading),
                        enabled = value != null,
                        fontSize = 18.sp,
                    ) {
                        if (value != null) onApply(toggleHeadingLine(value))
                    }
                    ToolbarTextAction(
                        label = "[[]]",
                        description = stringResource(R.string.label_link),
                        enabled = value != null,
                        fontSize = 13.sp,
                    ) {
                        if (value != null) onApply(wrapSelection(value, "[[", "]]"))
                    }
                    ToolbarIconAction(
                        icon = Icons.AutoMirrored.Outlined.FormatListBulleted,
                        description = stringResource(R.string.action_bullet),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(toggleBulletLines(value))
                    }
                    ToolbarIconAction(
                        icon = Icons.Outlined.FormatQuote,
                        description = stringResource(R.string.action_quote),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(toggleQuoteLines(value))
                    }
                    ToolbarIconAction(
                        icon = Icons.Outlined.Code,
                        description = stringResource(R.string.action_code_block),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(wrapCodeBlock(value))
                    }
                }
                ToolbarIconAction(
                    icon = Icons.Outlined.FormatIndentDecrease,
                    description = stringResource(R.string.action_outdent),
                    enabled = value != null,
                ) {
                    if (value != null) {
                        onApply(indentSelection(value.text, value.selection, indent = false))
                    }
                }
                ToolbarIconAction(
                    icon = Icons.Outlined.FormatIndentIncrease,
                    description = stringResource(R.string.action_indent),
                    enabled = value != null,
                ) {
                    if (value != null) {
                        onApply(indentSelection(value.text, value.selection, indent = true))
                    }
                }
                ToolbarOverflow(
                    canFold = canFold,
                    folded = folded,
                    canMoveUp = canMoveUp,
                    canMoveDown = canMoveDown,
                    onFold = onFold,
                    onMoveUp = onMoveUp,
                    onMoveDown = onMoveDown,
                )
            }
        }
    }
}

@Composable
internal fun ToolbarOverflow(
    canFold: Boolean,
    folded: Boolean,
    canMoveUp: Boolean,
    canMoveDown: Boolean,
    onFold: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box {
        ToolbarIconAction(
            icon = Icons.Outlined.MoreVert,
            description = stringResource(R.string.action_more),
            enabled = true,
            onClick = { open = true },
        )
        if (open) {
            BackHandler { open = false }
            Popup(
                alignment = Alignment.BottomEnd,
                offset = IntOffset(-8, -8),
                onDismissRequest = { open = false },
                properties = PopupProperties(
                    focusable = false,
                    dismissOnBackPress = true,
                    dismissOnClickOutside = true,
                ),
            ) {
                Surface(
                    color = FolioColors.Surface1,
                    shape = RoundedCornerShape(14.dp),
                    shadowElevation = 10.dp,
                    modifier = Modifier.width(240.dp),
                ) {
                    Column(Modifier.padding(vertical = 6.dp)) {
                        fun close(action: () -> Unit) {
                            open = false
                            action()
                        }
                        OverflowRow(
                            stringResource(if (folded) R.string.action_unfold else R.string.action_fold),
                            canFold,
                        ) { close(onFold) }
                        OverflowRow(stringResource(R.string.action_move_up), canMoveUp) { close(onMoveUp) }
                        OverflowRow(stringResource(R.string.action_move_down), canMoveDown) { close(onMoveDown) }
                    }
                }
            }
        }
    }
}

@Composable
internal fun OverflowRow(label: String, enabled: Boolean, onClick: () -> Unit) {
    Text(
        text = label,
        color = if (enabled) FolioColors.OnSurface else FolioColors.Outline,
        fontSize = 14.sp,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 18.dp, vertical = 11.dp),
    )
}

@Composable
internal fun ToolbarDivider() {
    Box(
        modifier =
            Modifier
                .padding(horizontal = 1.dp)
                .size(width = 1.dp, height = 48.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier
                .size(width = 1.dp, height = 18.dp)
                .background(FolioColors.Hairline),
        )
    }
}

@Composable
internal fun ToolbarTextAction(
    label: String,
    description: String,
    enabled: Boolean = true,
    fontSize: androidx.compose.ui.unit.TextUnit = 14.sp,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(width = 38.dp, height = 48.dp)
                .clip(RoundedCornerShape(10.dp))
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline,
            fontSize = fontSize,
            fontWeight = FontWeight.SemiBold,
        )
    }
}

@Composable
internal fun ToolbarIconAction(
    icon: ImageVector,
    description: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(width = 38.dp, height = 48.dp)
                .clip(RoundedCornerShape(10.dp))
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            icon,
            contentDescription = null,
            tint = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline,
            modifier = Modifier.size(20.dp),
        )
    }
}
