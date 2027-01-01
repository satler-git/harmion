package org.harmion.mote

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TimeInput
import androidx.compose.material3.TimePicker
import androidx.compose.material3.TimePickerDialog
import androidx.compose.material3.TimePickerDialogDefaults
import androidx.compose.material3.TimePickerDisplayMode
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import org.harmion.sdk.ResolvedSettings

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun CaptureActionSheet(
    capture: Capture,
    enabled: Boolean,
    canReply: Boolean,
    onDismiss: () -> Unit,
    onReply: () -> Unit,
    onEdit: () -> Unit,
    onDetail: () -> Unit,
    onSelect: () -> Unit,
    onPin: () -> Unit,
    onSnooze: () -> Unit,
    onCopy: () -> Unit,
    onShare: () -> Unit,
    onArchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var acting by remember { mutableStateOf(false) }
    fun act(action: () -> Unit) {
        if (acting) return
        acting = true
        onDismiss()
        action()
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        sheetMaxWidth = 560.dp,
        scrimColor = Color.Black.copy(alpha = .45f),
        containerColor = colors.surfaceContainer,
        dragHandle = { androidx.compose.material3.BottomSheetDefaults.DragHandle() },
    ) {
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 8.dp),
        ) {
            Text(
                previewOf(capture.body),
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.onSurfaceVariant,
            )
            SheetAction(MoteGlyph.Reply, "返信", canReply) { act(onReply) }
            if (!capture.isLong) {
                SheetAction(MoteGlyph.Edit, "編集", enabled) { act(onEdit) }
            }
            SheetAction(MoteGlyph.Copy, "コピー", capture.body.isNotEmpty()) { act(onCopy) }
            SheetAction(MoteGlyph.Share, "共有", capture.body.isNotEmpty()) { act(onShare) }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(MoteGlyph.Expand, "詳細") { act(onDetail) }
            if (!capture.isLong) {
                SheetAction(MoteGlyph.Check, "選択") { act(onSelect) }
            }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(MoteGlyph.Pin, pinLabel(capture), enabled) { act(onPin) }
            SheetAction(MoteGlyph.Snooze, "スヌーズ", enabled && !capture.archived) { act(onSnooze) }
            SheetAction(if (capture.archived) MoteGlyph.Restore else MoteGlyph.Archive, archiveLabel(capture), enabled) { act(onArchive) }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SheetAction(
                MoteGlyph.Delete,
                if (capture.sessionOpen) "下書きを削除…" else "削除…",
                enabled,
                destructive = true,
            ) { act(onDelete) }
        }
    }
}

@Composable
internal fun SheetAction(
    glyph: MoteGlyph,
    label: String,
    enabled: Boolean = true,
    destructive: Boolean = false,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val tint = when {
        destructive && enabled -> colors.error
        else -> colors.onSurfaceVariant.copy(alpha = if (enabled) 1f else .38f)
    }
    val contentColor = when {
        !enabled -> colors.onSurface.copy(alpha = .38f)
        destructive -> colors.error
        else -> colors.onSurface
    }
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 46.dp)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        MoteIcon(glyph, null, Modifier.size(20.dp), tint)
        Text(label, style = MaterialTheme.typography.bodyLarge, color = contentColor)
    }
}
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SnoozeSheet(
    capture: Capture,
    nowMicros: Long,
    onDismiss: () -> Unit,
    onSnooze: (Long?) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var showPicker by remember { mutableStateOf(false) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        sheetMaxWidth = 560.dp,
        scrimColor = Color.Black.copy(alpha = .45f),
        containerColor = colors.surfaceContainer,
        dragHandle = { androidx.compose.material3.BottomSheetDefaults.DragHandle() },
    ) {
        Column(
            Modifier.fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 12.dp),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                MoteIcon(MoteGlyph.Snooze, null, Modifier.size(20.dp), colors.primary)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text("スヌーズ", style = MaterialTheme.typography.titleMedium)
                    Text(
                        previewOf(capture.body),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.onSurfaceVariant,
                    )
                }
            }
            snoozePresets(nowMicros).forEach { preset ->
                SnoozeRow(preset.label, snoozeWhen(preset.atMicros, nowMicros)) {
                    onSnooze(preset.atMicros)
                }
            }
            HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), color = colors.outlineVariant)
            SnoozeRow("日時を指定", null) { showPicker = true }
            capture.snoozedUntilMicros?.let { until ->
                SnoozeRow("スヌーズ解除", snoozeWhen(until, nowMicros)) { onSnooze(null) }
            }
        }
    }
    if (showPicker) {
        SnoozeDateTimeDialog(
            nowMicros = nowMicros,
            onDismiss = { showPicker = false },
            onPicked = { until ->
                showPicker = false
                onSnooze(until)
            },
        )
    }
}

@Composable
internal fun SnoozeRow(label: String, whenText: String?, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        if (whenText != null) {
            Text(whenText, style = MaterialTheme.typography.labelMedium, color = colors.onSurfaceVariant)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun WikiCopyDateDialog(
    enabled: Boolean,
    nowMicros: Long,
    settings: ResolvedSettings,
    onDismiss: () -> Unit,
    onDate: (LocalDate) -> Unit,
) {
    val today = logicalToday(nowMicros, settings)
    var showCalendar by rememberSaveable { mutableStateOf(false) }
    if (showCalendar) {
        val date = rememberDatePickerState(
            initialSelectedDateMillis = today.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
        )
        DatePickerDialog(
            onDismissRequest = onDismiss,
            confirmButton = {
                val millis = date.selectedDateMillis
                TextButton(
                    enabled = enabled && millis != null,
                    onClick = {
                        millis?.let { onDate(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate()) }
                    },
                ) { Text("送る") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        ) {
            DatePicker(state = date)
        }
    } else {
        AlertDialog(
            onDismissRequest = onDismiss,
            title = { Text("掲載日") },
            text = {
                Column {
                    TextButton(onClick = { onDate(today) }, enabled = enabled) { Text("今日") }
                    TextButton(onClick = { onDate(today.minusDays(1)) }, enabled = enabled) { Text("昨日") }
                    TextButton(onClick = { showCalendar = true }, enabled = enabled) { Text("日付を選ぶ") }
                }
            },
            confirmButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SnoozeDateTimeDialog(
    nowMicros: Long,
    onDismiss: () -> Unit,
    onPicked: (Long) -> Unit,
) {
    val zone = ZoneId.systemDefault()
    val now = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone)
    var pickedDate by remember { mutableStateOf(now.toLocalDate()) }
    var showTime by remember { mutableStateOf(false) }
    val dateState = rememberDatePickerState(
        initialSelectedDateMillis = pickedDate.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
    )
    if (!showTime) {
        DatePickerDialog(
            onDismissRequest = onDismiss,
            confirmButton = {
                TextButton(onClick = {
                    val millis = dateState.selectedDateMillis ?: return@TextButton
                    pickedDate = Instant.ofEpochMilli(millis).atZone(ZoneOffset.UTC).toLocalDate()
                    showTime = true
                }) { Text("次へ") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        ) {
            DatePicker(
                state = dateState,
                title = { Text("日付", Modifier.padding(start = 24.dp, top = 16.dp)) },
                headline = null,
                showModeToggle = false,
            )
        }
    } else {
        val default = when {
            pickedDate != now.toLocalDate() -> pickedDate.atTime(9, 0).atZone(zone)
            now.plusHours(1).toLocalDate() == pickedDate -> now.plusHours(1)
            else -> pickedDate.atTime(23, 59).atZone(zone)
        }
        val timeState = rememberTimePickerState(
            initialHour = default.hour,
            initialMinute = default.minute,
            is24Hour = true,
        )
        var inputMode by rememberSaveable { mutableStateOf(false) }
        val displayMode =
            if (inputMode) TimePickerDisplayMode.Input else TimePickerDisplayMode.Picker
        val until = pickedDate.atTime(timeState.hour, timeState.minute)
            .atZone(zone).toInstant().toEpochMilli() * 1_000L
        val valid = until > nowMicros
        TimePickerDialog(
            onDismissRequest = onDismiss,
            title = {
                Text(
                    "${pickedDate.monthValue}月${pickedDate.dayOfMonth}日の時刻",
                    modifier = Modifier.padding(bottom = 20.dp),
                    style = MaterialTheme.typography.labelMedium,
                )
            },
            modeToggleButton = {
                TimePickerDialogDefaults.DisplayModeToggle(
                    onDisplayModeChange = { inputMode = !inputMode },
                    displayMode = displayMode,
                )
            },
            confirmButton = {
                TextButton(enabled = valid, onClick = { onPicked(until) }) { Text("設定") }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text("キャンセル") } },
        ) {
            if (inputMode) {
                TimeInput(state = timeState)
            } else {
                TimePicker(state = timeState)
            }
            if (!valid) {
                Text(
                    "未来の日時を選んでください",
                    modifier = Modifier.padding(top = 8.dp),
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.labelSmall,
                )
            }
        }
    }
}

@Composable
internal fun DeleteCaptureDialog(capture: Capture, enabled: Boolean, onCancel: () -> Unit, onConfirm: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    AlertDialog(
        onDismissRequest = onCancel,
        icon = { MoteIcon(MoteGlyph.Delete, null, tint = colors.error) },
        text = { Text("削除しますか？") },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = enabled,
                colors = ButtonDefaults.buttonColors(containerColor = colors.errorContainer, contentColor = colors.onErrorContainer),
            ) { Text("削除") }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text("キャンセル") } },
    )
}
