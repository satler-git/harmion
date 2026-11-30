package org.harmion.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONTokener

@Composable
internal fun ConflictFlowScreen(viewModel: ConflictsViewModel) {
    val route = viewModel.route ?: return
    BackHandler { viewModel.back() }
    Box(Modifier.fillMaxSize()) {
        when (route) {
            ConflictRoute.All -> ConflictListScreen(viewModel)
            is ConflictRoute.Detail -> ConflictDetailScreen(viewModel)
        }
        viewModel.merge?.let { MergeScreen(viewModel, it) }
        viewModel.diff?.let { DiffScreen(viewModel, it) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ConflictListScreen(viewModel: ConflictsViewModel) {
    val state = viewModel.list
    var filter by rememberSaveable { mutableIntStateOf(0) }
    val filtered =
        remember(state.items, filter) {
            state.items.filter { item ->
                when (filter) {
                    1 -> item.fields.any { it == ConflictField.Body }
                    2 -> item.fields.any { it is ConflictField.Attribute }
                    3 -> item.fields.any { it is ConflictField.Kind }
                    4 -> item.deletionConflict
                    else -> true
                }
            }
        }
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            TopAppBar(
                title = { Text("競合") },
                navigationIcon = {
                    IconButton(onClick = viewModel::back) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "戻る")
                    }
                },
                actions = {
                    IconButton(onClick = viewModel::refreshList) {
                        Icon(Icons.Rounded.Refresh, contentDescription = "再取得")
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            if (state.loading && state.items.isNotEmpty()) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            Row(
                Modifier.fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf("すべて", "本文", "属性", "kind", "削除").forEachIndexed { index, label ->
                    FilterChip(
                        selected = filter == index,
                        onClick = { filter = index },
                        label = { Text(label) },
                    )
                }
            }
            state.error?.let {
                Text(
                    it,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            when {
                state.loading && state.items.isEmpty() -> Box(Modifier.weight(1f)) { LoadingPane() }
                state.error != null && state.items.isEmpty() ->
                    Box(Modifier.weight(1f)) { ErrorPane(state.error) { viewModel.refreshList() } }
                filtered.isEmpty() ->
                    Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                        Text(
                            if (state.items.isEmpty()) "競合はありません" else "該当する競合はありません",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                else ->
                    LazyColumn(
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        items(filtered, key = { it.contentId }) { item ->
                            ConflictListRow(item) { viewModel.openDetail(item.contentId) }
                        }
                        if (state.truncated) {
                            item {
                                Text(
                                    "先頭 ${state.items.size} 件を表示しています",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
            }
        }
    }
}

@Composable
private fun ConflictListRow(item: ConflictSummary, onClick: () -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick),
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    item.preview,
                    style = MaterialTheme.typography.bodyLarge,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                val fields =
                    buildList {
                        addAll(item.fields.map { it.label })
                        if (item.deletionConflict) add("削除")
                    }
                if (fields.isNotEmpty()) {
                    Text(
                        fields.joinToString(" · "),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    item.shortId,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Icon(
                Icons.Rounded.ChevronRight,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ConflictDetailScreen(viewModel: ConflictsViewModel) {
    val state = viewModel.detail ?: return
    val showSave = state.detail != null && !state.detail.deleted && state.selected.isNotEmpty()
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            TopAppBar(
                title = { Text("競合") },
                navigationIcon = {
                    IconButton(onClick = viewModel::back) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "戻る")
                    }
                },
                actions = {
                    IconButton(onClick = { viewModel.openDetail(state.contentId) }) {
                        Icon(Icons.Rounded.Refresh, contentDescription = "再取得")
                    }
                },
            )
        },
        bottomBar = {
            if (showSave) {
                Surface(tonalElevation = 3.dp) {
                    Row(
                        modifier = Modifier.fillMaxWidth().navigationBarsPadding().padding(16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            "${state.selected.size} 件",
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.weight(1f),
                        )
                        Button(onClick = viewModel::saveSelections, enabled = !state.busy) {
                            Text(if (state.busy) "保存中" else "保存")
                        }
                    }
                }
            }
        },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            if (state.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            when {
                state.loading && state.detail == null -> LoadingPane()
                state.error != null && state.detail == null ->
                    ErrorPane(state.error) { viewModel.openDetail(state.contentId) }
                state.detail != null ->
                    Box(Modifier.weight(1f)) {
                        DetailContent(viewModel, state, state.detail)
                    }
            }
        }
    }
}

@Composable
private fun DetailContent(
    viewModel: ConflictsViewModel,
    state: ConflictDetailState,
    detail: ConflictDetail,
) {
    LazyColumn(
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    detail.current.body.lineSequence().map(String::trim)
                        .firstOrNull { it.isNotEmpty() }?.take(120) ?: "本文なし",
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    detail.contentId.take(8),
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        state.feedback?.let { message ->
            item { Text(message, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary) }
        }
        state.error?.let { message ->
            item { Text(message, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
        }
        if (detail.deleted) {
            item { DeletedCard(viewModel, state.busy) }
        }
        if (detail.deletionConflict) {
            item { DeletionConflictCard(viewModel, state.busy) }
        }
        items(detail.groups, key = { it.field.key }) { group ->
            FieldCard(viewModel, detail, state, group)
        }
        if (!detail.hasOpenConflicts) {
            item {
                Text(
                    "競合はありません",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun DeletedCard(viewModel: ConflictsViewModel, busy: Boolean) {
    var confirm by remember { mutableStateOf(false) }
    HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        Text("削除済み", style = MaterialTheme.typography.titleSmall)
        OutlinedButton(onClick = { confirm = true }, enabled = !busy) { Text("復元") }
    }
    if (confirm) {
        ConfirmDialog(
            title = "復元",
            text = "本文と属性・kind を復元します。",
            confirmLabel = "復元",
            onConfirm = {
                confirm = false
                viewModel.restoreContent()
            },
            onDismiss = { confirm = false },
        )
    }
}

@Composable
private fun DeletionConflictCard(viewModel: ConflictsViewModel, busy: Boolean) {
    var confirmDelete by remember { mutableStateOf(false) }
    HarmionCard(containerColor = MaterialTheme.colorScheme.errorContainer) {
        Text("削除と編集が競合", style = MaterialTheme.typography.titleSmall)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = viewModel::keepContent, enabled = !busy) { Text("残す") }
            Button(
                onClick = { confirmDelete = true },
                enabled = !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError,
                ),
            ) { Text("削除") }
        }
    }
    if (confirmDelete) {
        ConfirmDialog(
            title = "削除を確定",
            text = "この Content を削除します。",
            confirmLabel = "削除",
            destructive = true,
            onConfirm = {
                confirmDelete = false
                viewModel.deleteContent()
            },
            onDismiss = { confirmDelete = false },
        )
    }
}

@Composable
private fun FieldCard(
    viewModel: ConflictsViewModel,
    detail: ConflictDetail,
    state: ConflictDetailState,
    group: FieldGroup,
) {
    var editingAttribute by remember(group.field.key) { mutableStateOf(false) }
    val selectedIndex = state.selected[group.field.key]
    val selectedCandidate = selectedIndex?.let { group.candidates.getOrNull(it) }
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(group.field.label, style = MaterialTheme.typography.titleSmall)
                Spacer(Modifier.weight(1f))
                if (group.candidates.size > 1) {
                    Pill("${group.candidates.size} 候補")
                }
            }
            group.candidates.forEachIndexed { index, candidate ->
                CandidateRow(
                    index = index,
                    candidate = candidate,
                    selected = selectedIndex == index,
                    current = detail.isCurrent(group.field, candidate),
                    enabled = !detail.deleted,
                    onSelect = { viewModel.selectCandidate(group.field.key, index) },
                )
            }
            when (group.field) {
                ConflictField.Body ->
                    if (!detail.deleted) {
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton(onClick = viewModel::openDiff) { Text("差分") }
                            TextButton(onClick = { viewModel.openMerge(manual = false) }) { Text("マージ") }
                            TextButton(onClick = { viewModel.openMerge(manual = true) }) { Text("編集") }
                        }
                    }
                is ConflictField.Attribute ->
                    if (!detail.deleted) {
                        TextButton(onClick = { editingAttribute = true }) { Text("編集") }
                    }
                is ConflictField.Kind -> {
                    val kind = group.field
                    val selectedValue = selectedCandidate?.value as? CandidateValue.Kind
                    if (selectedValue?.member == false && detail.current.kinds.contains(kind.name)) {
                        Text(
                            "この kind を外すと、他のアプリから見えなくなります。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
        }
    }
    if (editingAttribute) {
        val initial =
            (group.candidates.firstOrNull { detail.isCurrent(group.field, it) }
                ?: group.candidates.first()).value as? CandidateValue.Attribute
        AttributeEditorDialog(
            initial = initial,
            onDismiss = { editingAttribute = false },
            onSave = { value, absent ->
                editingAttribute = false
                viewModel.saveAttribute(group, value, absent)
            },
        )
    }
}

@Composable
private fun CandidateRow(
    index: Int,
    candidate: Candidate,
    selected: Boolean,
    current: Boolean,
    enabled: Boolean,
    onSelect: () -> Unit,
) {
    var expanded by remember(candidate) { mutableStateOf(false) }
    val collapsible = candidate.value is CandidateValue.Body && candidate.lines > 8
    Row(
        modifier = Modifier.fillMaxWidth()
            .selectable(
                selected = selected,
                enabled = enabled,
                onClick = onSelect,
                role = Role.RadioButton,
            )
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        RadioButton(selected = selected, onClick = null, enabled = enabled)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    "候補 ${index + 1}",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (current) Pill("現在", MaterialTheme.colorScheme.primaryContainer, MaterialTheme.colorScheme.onPrimaryContainer)
                if (candidate.versions.size > 1) Pill("${candidate.versions.size} 版")
            }
            when (val value = candidate.value) {
                is CandidateValue.Body ->
                    SelectionContainer {
                        Text(
                            value.text,
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                            maxLines = if (collapsible && !expanded) 8 else Int.MAX_VALUE,
                            overflow = if (collapsible && !expanded) TextOverflow.Ellipsis else TextOverflow.Clip,
                        )
                    }
                is CandidateValue.Attribute ->
                    SelectionContainer {
                        Text(
                            candidate.display,
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                        )
                    }
                is CandidateValue.Kind ->
                    Text(candidate.display, style = MaterialTheme.typography.bodyMedium)
            }
            if (collapsible) {
                TextButton(onClick = { expanded = !expanded }) {
                    Text(if (expanded) "閉じる" else "全文")
                }
            }
        }
    }
}

@Composable
private fun AttributeEditorDialog(
    initial: CandidateValue.Attribute?,
    onDismiss: () -> Unit,
    onSave: (value: Any?, absent: Boolean) -> Unit,
) {
    val initialValue = initial?.value
    var stringMode by remember { mutableStateOf(initialValue is String) }
    var text by remember {
        mutableStateOf(
            when {
                initial == null || initial.absent -> ""
                initialValue is String -> initialValue
                else -> attributeText(initialValue)
            },
        )
    }
    var error by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("値を編集") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(
                        selected = stringMode,
                        onClick = { stringMode = true },
                        label = { Text("文字列") },
                    )
                    FilterChip(
                        selected = !stringMode,
                        onClick = { stringMode = false },
                        label = { Text("JSON") },
                    )
                }
                OutlinedTextField(
                    value = text,
                    onValueChange = {
                        text = it
                        error = null
                    },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 120.dp),
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    label = { Text("値") },
                    isError = error != null,
                    supportingText = { error?.let { Text(it) } },
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    if (stringMode) {
                        onSave(text, false)
                    } else {
                        val parsed =
                            runCatching { JSONTokener(text).nextValue() }
                                .getOrElse {
                                    error = "JSON を確認してください。"
                                    return@TextButton
                                }
                        onSave(parsed, false)
                    }
                },
            ) { Text("保存") }
        },
        dismissButton = {
            Row {
                TextButton(
                    onClick = {
                        onSave(null, true)
                    },
                ) { Text("未設定") }
                TextButton(onClick = onDismiss) { Text("キャンセル") }
            }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MergeScreen(viewModel: ConflictsViewModel, state: MergeState) {
    var confirm by remember { mutableStateOf(false) }
    val markers = containsConflictMarkers(state.text)
    val replaceCount =
        if (state.manual) {
            state.group.candidates.sumOf { it.versions.size }
        } else {
            (state.group.candidates.getOrNull(state.left)?.versions?.size ?: 0) +
                (state.group.candidates.getOrNull(state.right)?.versions?.size ?: 0)
        }
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            TopAppBar(
                title = { Text("本文をマージ") },
                navigationIcon = {
                    IconButton(onClick = viewModel::closeMerge) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "戻る")
                    }
                },
            )
        },
        bottomBar = {
            Surface(tonalElevation = 3.dp) {
                Row(
                    modifier = Modifier.fillMaxWidth().navigationBarsPadding().padding(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Spacer(Modifier.weight(1f))
                    Button(
                        onClick = { confirm = true },
                        enabled = state.editing && !state.loading && state.text.isNotBlank() && !markers,
                    ) { Text("保存") }
                }
            }
        },
    ) { padding ->
        Column(
            Modifier.padding(padding)
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (state.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            CandidatePicker("左", state.group.candidates.size, state.left, viewModel::setMergeLeft)
            CandidatePreview("左", state.group.candidates.getOrNull(state.left))
            CandidatePicker("右", state.group.candidates.size, state.right, viewModel::setMergeRight)
            CandidatePreview("右", state.group.candidates.getOrNull(state.right))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = { viewModel.generateMerge() },
                    enabled = !state.loading && state.left != state.right,
                ) { Text(if (state.text.isEmpty()) "マージ案を作成" else "再作成") }
            }
            if (state.baseOptions.isNotEmpty()) {
                Text("共通祖先を選択", style = MaterialTheme.typography.titleSmall)
                state.baseOptions.forEachIndexed { index, version ->
                    OutlinedButton(
                        onClick = { viewModel.generateMerge(version) },
                        enabled = !state.loading,
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("祖先 ${index + 1}  ${version.take(12)}") }
                }
            }
            state.feedback?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            state.error?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
            if (markers) {
                Text(
                    "競合マーカーを解消してください。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            if (state.editing || state.text.isNotEmpty()) {
                OutlinedTextField(
                    value = state.text,
                    onValueChange = viewModel::updateMergeText,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 220.dp, max = 420.dp),
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    label = { Text("本文") },
                    visualTransformation = ConflictMarkerTransformation(MaterialTheme.colorScheme.error),
                )
            }
        }
    }
    if (confirm) {
        ConfirmDialog(
            title = "本文を保存",
            text =
                if (state.manual) {
                    "本文の競合 $replaceCount 版を置換します。"
                } else {
                    "置換する版: $replaceCount"
                },
            confirmLabel = "保存",
            onConfirm = {
                confirm = false
                viewModel.saveMerge()
            },
            onDismiss = { confirm = false },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DiffScreen(viewModel: ConflictsViewModel, state: DiffState) {
    val left = state.group.candidates.getOrNull(state.left)
    val right = state.group.candidates.getOrNull(state.right)
    val diff = remember(left, right) {
        if (left == null || right == null) {
            DiffResult(emptyList(), false)
        } else {
            unifiedDiff(left.display, right.display)
        }
    }
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            TopAppBar(
                title = { Text("差分") },
                navigationIcon = {
                    IconButton(onClick = viewModel::closeDiff) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "戻る")
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            CandidatePicker("左", state.group.candidates.size, state.left, viewModel::setDiffLeft)
            CandidatePicker("右", state.group.candidates.size, state.right, viewModel::setDiffRight)
            if (diff.truncated) {
                LazyColumn(
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    item {
                        Text(
                            "差分が大きすぎます。候補の全文を確認してください。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                    items(listOfNotNull(left, right)) { candidate ->
                        HarmionCard(containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
                            SelectionContainer(Modifier.fillMaxWidth()) {
                                Text(
                                    candidate.display,
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                )
                            }
                        }
                    }
                }
            } else {
                LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                    items(diff.lines) { line ->
                        val background =
                            when (line.kind) {
                                DiffKind.Added -> MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.35f)
                                DiffKind.Removed -> MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.35f)
                                DiffKind.Context -> Color.Transparent
                            }
                        Row(
                            modifier = Modifier.fillMaxWidth().background(background).padding(horizontal = 8.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.Top,
                        ) {
                            Text(
                                line.oldLine?.toString().orEmpty(),
                                modifier = Modifier.width(34.dp),
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                textAlign = TextAlign.End,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                line.newLine?.toString().orEmpty(),
                                modifier = Modifier.width(34.dp),
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                textAlign = TextAlign.End,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                when (line.kind) {
                                    DiffKind.Added -> "+"
                                    DiffKind.Removed -> "-"
                                    DiffKind.Context -> " "
                                },
                                modifier = Modifier.width(14.dp),
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            )
                            SelectionContainer(Modifier.weight(1f)) {
                                Text(
                                    line.text.ifEmpty { " " },
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CandidatePicker(
    label: String,
    count: Int,
    selected: Int,
    onSelect: (Int) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(label, style = MaterialTheme.typography.labelMedium, modifier = Modifier.width(20.dp))
        Row(
            Modifier.horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            repeat(count) { index ->
                FilterChip(
                    selected = selected == index,
                    onClick = { onSelect(index) },
                    label = { Text("${index + 1}") },
                )
            }
        }
    }
}

@Composable
private fun CandidatePreview(label: String, candidate: Candidate?) {
    if (candidate == null) return
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(label, style = MaterialTheme.typography.labelMedium, modifier = Modifier.width(20.dp))
        SelectionContainer(Modifier.weight(1f)) {
            Text(
                candidate.display.take(400),
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 4,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun Pill(
    text: String,
    container: Color = MaterialTheme.colorScheme.secondaryContainer,
    content: Color = MaterialTheme.colorScheme.onSecondaryContainer,
) {
    Surface(shape = MaterialTheme.shapes.extraSmall, color = container, contentColor = content) {
        Text(
            text,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            style = MaterialTheme.typography.labelSmall,
        )
    }
}

@Composable
private fun LoadingPane() {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.dp)
    }
}

@Composable
private fun ErrorPane(message: String, onRetry: () -> Unit) {
    Column(
        modifier = Modifier.fillMaxSize().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(message, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
        OutlinedButton(onClick = onRetry) { Text("再取得") }
    }
}

@Composable
private fun ConfirmDialog(
    title: String,
    text: String,
    confirmLabel: String,
    destructive: Boolean = false,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = {
            TextButton(
                onClick = onConfirm,
                colors =
                    if (destructive) {
                        ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)
                    } else {
                        ButtonDefaults.textButtonColors()
                    },
            ) { Text(confirmLabel) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("キャンセル") }
        },
    )
}

@Suppress("DEPRECATION")
private class ConflictMarkerTransformation(private val color: Color) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val plain = text.text
        val annotated =
            buildAnnotatedString {
                append(plain)
                var offset = 0
                plain.split('\n').forEach { line ->
                    if (line.startsWith("<<<<<<<") || line.startsWith("=======") || line.startsWith(">>>>>>>")) {
                        addStyle(SpanStyle(color = color, fontWeight = FontWeight.Bold), offset, offset + line.length)
                    }
                    offset += line.length + 1
                }
            }
        return TransformedText(annotated, OffsetMapping.Identity)
    }
}
