package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties

/**
 * The table as it sits in the page. Cells are the text fields themselves, so a
 * tap starts editing without a separate dialog or edit screen.
 */
@Composable
internal fun EditableTableWidget(
    table: Block.Table,
    enabled: Boolean,
    activeRow: Int?,
    activeColumn: Int?,
    onCellChange: (Int, Int, String) -> Unit,
    onCellFocus: (Int, Int, Boolean) -> Unit,
    onVisibleRow: ((Int, String?) -> Unit)? = null,
) {
    val columns = tableColumns(table)
    val cells = editableTableCells(table, columns)
    val align = editableTableAlignments(table, columns)
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp)),
    ) {
        table.rows.forEachIndexed { rowIndex, _ ->
            if (rowIndex > 0) {
                HorizontalDivider(color = if (rowIndex == 1) TableStrongLine else TableSoftLine)
            }
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .then(if (onVisibleRow == null) Modifier else Modifier.onGloballyPositioned { coordinates ->
                            val excerpt = if (coordinates.boundsInWindow().height > 0f) {
                                cells.getOrNull(rowIndex).orEmpty().joinToString("  ").trim()
                            } else null
                            onVisibleRow(rowIndex, excerpt)
                        }),
            ) {
                for (cellIndex in 0 until columns) {
                    key(rowIndex, cellIndex) {
                        val active = rowIndex == activeRow && cellIndex == activeColumn
                        BasicTextField(
                            value = cells.getOrNull(rowIndex)?.getOrNull(cellIndex).orEmpty(),
                            onValueChange = { value -> onCellChange(rowIndex, cellIndex, value) },
                            singleLine = true,
                            enabled = enabled,
                            textStyle =
                                TextStyle(
                                    color = if (rowIndex == 0) FolioColors.OnSurface else FolioColors.BodyText,
                                    fontSize = 13.sp,
                                    lineHeight = 20.sp,
                                    fontWeight = if (rowIndex == 0) FontWeight.SemiBold else FontWeight.Normal,
                                    textAlign = tableTextAlign(align.getOrNull(cellIndex)),
                                ),
                            cursorBrush = SolidColor(FolioColors.Primary),
                            modifier =
                                Modifier
                                    .weight(1f)
                                    .then(
                                        if (active) {
                                            Modifier
                                                .background(FolioColors.Surface1, RoundedCornerShape(4.dp))
                                                .border(1.dp, FolioColors.Primary, RoundedCornerShape(4.dp))
                                        } else {
                                            Modifier
                                        },
                                    )
                                    .tableColumnDivider(cellIndex)
                                    .onFocusChanged { state ->
                                        onCellFocus(rowIndex, cellIndex, state.isFocused)
                                    }
                                    .padding(horizontal = 10.dp, vertical = 7.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun tableTextAlign(alignment: TableAlignment?): TextAlign =
    when (alignment) {
        TableAlignment.LEFT -> TextAlign.Start
        TableAlignment.CENTER -> TextAlign.Center
        TableAlignment.RIGHT -> TextAlign.End
        else -> TextAlign.Start
    }

/** IME toolbar shown while a table cell is focused. */
@Composable
internal fun TableToolbar(
    enabled: Boolean,
    alignment: TableAlignment?,
    canDeleteRow: Boolean,
    canDeleteColumn: Boolean,
    onAddRow: () -> Unit,
    onDeleteRow: () -> Unit,
    onAddColumn: () -> Unit,
    onDeleteColumn: () -> Unit,
    onAlign: (TableAlignment) -> Unit,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val moreLabel = stringResource(R.string.action_more)
    Surface(color = FolioColors.Surface1, shadowElevation = 8.dp, modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TableToolbarAction(stringResource(R.string.table_add_row), enabled) { onAddRow() }
            TableToolbarAction(
                stringResource(R.string.table_delete_row),
                enabled && canDeleteRow,
            ) { onDeleteRow() }
            TableToolbarAction(stringResource(R.string.table_add_column), enabled) { onAddColumn() }
            TableToolbarAction(
                stringResource(R.string.table_delete_column),
                enabled && canDeleteColumn,
            ) { onDeleteColumn() }
            Spacer(Modifier.weight(1f))
            Box {
                Box(
                    modifier =
                        Modifier
                            .size(48.dp)
                            .semantics { contentDescription = moreLabel }
                            .clickable(enabled = enabled, role = Role.Button) { menuOpen = true },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = "⋯",
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 18.sp,
                        lineHeight = 24.sp,
                    )
                }
                if (menuOpen) {
                    BackHandler { menuOpen = false }
                    Popup(
                        alignment = Alignment.BottomEnd,
                        offset = IntOffset(-8, -8),
                        onDismissRequest = { menuOpen = false },
                        properties =
                            PopupProperties(
                                focusable = false,
                                dismissOnBackPress = true,
                                dismissOnClickOutside = true,
                            ),
                    ) {
                        Surface(
                            color = FolioColors.Surface1,
                            shape = RoundedCornerShape(14.dp),
                            shadowElevation = 10.dp,
                            modifier = Modifier.width(120.dp),
                        ) {
                            Column(Modifier.padding(vertical = 6.dp)) {
                                for (option in listOf(TableAlignment.NONE, TableAlignment.LEFT, TableAlignment.CENTER, TableAlignment.RIGHT)) {
                                    val current = alignment == option
                                    Text(
                                        text = stringResource(alignmentRes(option)),
                                        color = if (current) FolioColors.Primary else FolioColors.OnSurface,
                                        fontSize = 14.sp,
                                        modifier =
                                            Modifier
                                                .fillMaxWidth()
                                                .clickable(enabled = enabled, role = Role.Button) {
                                                    menuOpen = false
                                                    onAlign(option)
                                                }
                                                .padding(horizontal = 18.dp, vertical = 11.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TableToolbarAction(label: String, enabled: Boolean, onClick: () -> Unit) {
    Box(
        modifier =
            Modifier
                .heightIn(min = 48.dp)
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = if (enabled) FolioColors.Primary else FolioColors.Outline,
            fontSize = 13.sp,
            lineHeight = 18.sp,
        )
    }
}

private fun alignmentRes(alignment: TableAlignment): Int =
    when (alignment) {
        TableAlignment.NONE -> R.string.align_none
        TableAlignment.LEFT -> R.string.align_left
        TableAlignment.CENTER -> R.string.align_center
        TableAlignment.RIGHT -> R.string.align_right
    }
