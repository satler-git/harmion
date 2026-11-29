package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Documents
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale

private const val INLINE_BACKLINKS = 20

@Composable
private fun SectionTitle(text: String) {
    Text(
        text = text,
        color = FolioColors.OnSurfaceVariant,
        fontSize = 12.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.3.sp,
        modifier = Modifier.padding(top = 26.dp, bottom = 2.dp),
    )
}

@Composable
private fun RelatedRow(entry: Related, index: LinkIndex, onOpen: (String) -> Unit) {
    val target = index.page(entry.page) ?: return
    val via = index.page(entry.via)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button) { onOpen(target.id) }
            .padding(vertical = 9.dp),
    ) {
        Text(
            text = target.title.ifEmpty { stringResource(R.string.untitled) },
            color = FolioColors.OnSurface,
            fontSize = 14.sp,
            fontWeight = FontWeight.SemiBold,
        )
        if (via != null) {
            Text(
                text = stringResource(R.string.related_via, via.title),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 11.sp,
            )
        }
    }
}

@Composable
fun FolioApp(viewModel: FolioViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    BackHandler(enabled = state.current != null) {
        if (state.editing) viewModel.done() else viewModel.back()
    }
    val listState = rememberLazyListState()
    val open = state.current
    when {
        state.settings -> SettingsScreen(onBack = viewModel::closeSettings)
        open == null -> PageList(state, listState, viewModel::open, viewModel::retry, viewModel::openSettings)
        state.editing -> key(open.id) {
            EditorScreen(
                page = open,
                index = state.index,
                draft = state.draft ?: open.body,
                editSession = state.editSession,
                finishing = state.finishing,
                saveFailed = state.saveFailed,
                externalChange = state.externalChange,
                deletedRemotely = state.deletedRemotely,
                onChange = viewModel::updateBody,
                onDone = viewModel::done,
            )
        }
        else -> key(open.id) { PageScreen(open, state, viewModel::back, viewModel::open, viewModel::edit) }
    }
}

@Composable
private fun PageList(
    state: FolioViewModel.State,
    listState: LazyListState,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSettings: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 20.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.app_name),
                style = MaterialTheme.typography.headlineLarge,
                color = FolioColors.OnSurface,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = stringResource(R.string.action_settings),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
                modifier = Modifier
                    .clickable(role = Role.Button, onClick = onSettings)
                    .padding(horizontal = 8.dp, vertical = 10.dp),
            )
        }
        when (state.status) {
            FolioViewModel.Status.Connecting -> StatusLine(stringResource(R.string.state_connecting))
            FolioViewModel.Status.AwaitingApproval ->
                StatusLine(stringResource(R.string.state_awaiting_approval))
            FolioViewModel.Status.Denied ->
                StatusLine(stringResource(R.string.state_denied), stringResource(R.string.action_retry), onRetry)
            FolioViewModel.Status.Failed ->
                StatusLine(stringResource(R.string.state_unavailable), stringResource(R.string.action_retry), onRetry)
            FolioViewModel.Status.Ready -> Unit
        }
        PageLazyList(state, listState, onOpen)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun PageLazyList(
    state: FolioViewModel.State,
    listState: LazyListState,
    onOpen: (String) -> Unit,
) {
    LazyColumn(state = listState, modifier = Modifier.fillMaxSize()) {
        var month = ""
        for (page in state.pages) {
            val label = monthLabel(page.updatedAt)
            if (label.isNotEmpty() && label != month) {
                month = label
                stickyHeader(key = "m-$label") { MonthHeader(label) }
            }
            item(key = page.id) { PageRow(page, onOpen) }
        }
    }
}

@Composable
private fun StatusLine(text: String, action: String? = null, onAction: () -> Unit = {}) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, color = FolioColors.OnSurfaceVariant, fontSize = 13.sp, modifier = Modifier.weight(1f))
        if (action != null) {
            Text(
                text = action,
                color = FolioColors.Primary,
                fontSize = 13.sp,
                modifier = Modifier
                    .clickable(role = Role.Button, onClick = onAction)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
private fun MonthHeader(label: String) {
    Text(
        text = label,
        color = FolioColors.Outline,
        fontSize = 11.sp,
        letterSpacing = 0.4.sp,
        modifier = Modifier
            .fillMaxWidth()
            .background(FolioColors.Surface)
            .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 4.dp),
    )
}

@Composable
private fun PageRow(page: Page, onOpen: (String) -> Unit) {
    Column(modifier = Modifier.background(FolioColors.Surface)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button) { onOpen(page.id) }
                .padding(horizontal = 20.dp, vertical = 13.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = page.title.ifEmpty { stringResource(R.string.untitled) },
                color = if (page.body.isBlank()) FolioColors.Outline else FolioColors.OnSurface,
                fontSize = 14.5.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (page.isTemplate) Tag(stringResource(R.string.label_template))
            if (page.updatedAt > 0) {
                Text(
                    text = shortDate(page.updatedAt),
                    color = FolioColors.Outline,
                    fontSize = 11.sp,
                    modifier = Modifier.padding(start = 10.dp),
                )
            }
        }
        Spacer(Modifier.fillMaxWidth().padding(horizontal = 20.dp).height(1.dp).background(FolioColors.Hairline))
    }
}

@Composable
private fun Tag(text: String) {
    Text(
        text = text,
        color = FolioColors.Outline,
        fontSize = 10.sp,
        modifier = Modifier
            .padding(start = 8.dp)
            .background(FolioColors.Surface2, RoundedCornerShape(4.dp))
            .padding(horizontal = 5.dp, vertical = 2.dp),
    )
}

@Composable
private fun PageScreen(
    page: Page,
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
    onEdit: () -> Unit,
) {
    val index = state.index
    val related = remember(page.id, index) { index.related(page.id) }
    val backlinks = remember(page.id, index) { index.backlinks(page.id) }

    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            if (state.status == FolioViewModel.Status.Failed) {
                Text(
                    text = stringResource(R.string.state_unavailable),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                )
            }
            Spacer(Modifier.weight(1f))
            Text(
                text = stringResource(R.string.action_edit),
                color = FolioColors.Primary,
                fontSize = 13.sp,
                modifier = Modifier
                    .clickable(role = Role.Button, onClick = onEdit)
                    .padding(horizontal = 12.dp, vertical = 12.dp),
            )
        }
        LazyColumn(state = rememberLazyListState(), modifier = Modifier.fillMaxSize()) {
            item {
                Column(modifier = Modifier.padding(horizontal = 20.dp)) {
                    Text(
                        text = page.title.ifEmpty { stringResource(R.string.untitled) },
                        style = MaterialTheme.typography.titleLarge,
                        color = FolioColors.OnSurface,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                    if (page.updatedAt > 0) {
                        Text(
                            text = longDate(page.updatedAt),
                            color = FolioColors.Outline,
                            fontSize = 11.sp,
                            modifier = Modifier.padding(top = 6.dp),
                        )
                    }
                    if (page.conflicts.isNotEmpty() || page.deletedConflict) {
                        Text(
                            text = stringResource(R.string.label_conflict),
                            color = FolioColors.OnSurfaceVariant,
                            fontSize = 12.sp,
                            modifier = Modifier.padding(top = 6.dp),
                        )
                    }
                    SelectionContainer {
                        Column(modifier = Modifier.padding(top = 14.dp)) {
                            DocumentBody(page, index, onOpen)
                        }
                    }
                    if (related.isNotEmpty()) {
                        SectionTitle(stringResource(R.string.section_related))
                        for (entry in related) {
                            RelatedRow(entry, index, onOpen)
                        }
                    }
                    if (backlinks.isNotEmpty()) {
                        SectionTitle(stringResource(R.string.section_backlinks))
                        for (source in backlinks.take(INLINE_BACKLINKS)) {
                            SimpleRow(source, onOpen)
                        }
                    }
                    Spacer(Modifier.height(40.dp))
                }
            }
        }
    }
}

@Composable
private fun BackButton(onBack: () -> Unit) {
    val label = stringResource(R.string.action_back)
    Column(
        modifier = Modifier
            .size(48.dp)
            .clickable(role = Role.Button, onClick = onBack)
            .clearAndSetSemantics {
                contentDescription = label
                role = Role.Button
            },
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text("←", color = FolioColors.OnSurface, fontSize = 20.sp, modifier = Modifier.padding(top = 12.dp))
    }
}

@Composable
private fun BlockView(block: Block) {
    when (block) {
        is Block.Heading -> Text(
            text = block.text,
            color = FolioColors.OnSurface,
            fontSize = when (block.level) {
                1 -> 21.sp
                2 -> 18.sp
                else -> 16.sp
            },
            fontWeight = FontWeight.Bold,
            modifier = Modifier.padding(top = if (block.level == 1) 20.dp else 16.dp, bottom = 4.dp),
        )

        is Block.Paragraph -> Text(
            text = block.text,
            color = FolioColors.BodyText,
            fontSize = 15.sp,
            lineHeight = 28.sp,
            modifier = Modifier.padding(vertical = 3.dp),
        )

        is Block.Bullet -> Row(
            modifier = Modifier.padding(start = (block.depth * 18).dp, top = 2.dp, bottom = 2.dp),
        ) {
            Text("・", color = FolioColors.Outline, fontSize = 15.sp, modifier = Modifier.padding(end = 6.dp))
            Text(block.text, color = FolioColors.BodyText, fontSize = 15.sp, lineHeight = 26.sp)
        }

        is Block.Code -> Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .background(FolioColors.Surface1, RoundedCornerShape(10.dp))
                .padding(12.dp),
        ) {
            if (block.language.isNotEmpty()) {
                Text(block.language, color = FolioColors.Outline, fontSize = 10.sp)
            }
            Text(
                text = block.text,
                color = FolioColors.CodeText,
                fontSize = 12.sp,
                lineHeight = 20.sp,
                fontFamily = FontFamily.Monospace,
                modifier = Modifier.padding(top = if (block.language.isEmpty()) 0.dp else 6.dp),
            )
        }

        is Block.Embed -> Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .background(FolioColors.Surface1, RoundedCornerShape(10.dp))
                .padding(12.dp),
        ) {
            val page = block.page
            if (page == null) {
                Text(
                    text = block.text,
                    color = FolioColors.Outline,
                    fontSize = 13.sp,
                )
            } else {
                Text(
                    text = page.title.ifEmpty { stringResource(R.string.untitled) },
                    color = FolioColors.OnSurface,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                val preview = page.body.lineSequence()
                    .filter { it.isNotBlank() && !it.startsWith("```") }
                    .take(3)
                    .joinToString("\n")
                if (preview.isNotEmpty()) {
                    Text(
                        text = preview,
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 12.sp,
                        lineHeight = 20.sp,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(top = 6.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun SimpleRow(page: Page, onOpen: (String) -> Unit) {
    Text(
        text = page.title.ifEmpty { stringResource(R.string.untitled) },
        color = FolioColors.OnSurface,
        fontSize = 14.sp,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button) { onOpen(page.id) }
            .padding(vertical = 11.dp),
    )
}

private val shortFormatter: DateTimeFormatter = DateTimeFormatter.ofLocalizedDate(FormatStyle.SHORT)
private val longFormatter: DateTimeFormatter = DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM)
private val monthFormatter: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy年M月", Locale.getDefault())

private fun zoned(micros: Long) = Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault())

private fun shortDate(micros: Long): String =
    if (micros <= 0) "" else shortFormatter.format(zoned(micros))

private fun longDate(micros: Long): String =
    if (micros <= 0) "" else longFormatter.format(zoned(micros))

private fun monthLabel(micros: Long): String =
    if (micros <= 0) "" else monthFormatter.format(zoned(micros))

@Composable
private fun CodeEditor(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    readOnly: Boolean,
    modifier: Modifier,
) {
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        readOnly = readOnly,
        modifier =
            modifier
                .padding(vertical = 8.dp)
                .background(FolioColors.Surface1, RoundedCornerShape(10.dp))
                .padding(12.dp),
        textStyle =
            TextStyle(
                color = FolioColors.CodeText,
                fontSize = 12.sp,
                lineHeight = 20.sp,
                fontFamily = FontFamily.Monospace,
            ),
        cursorBrush = SolidColor(FolioColors.Primary),
    )
}

private fun initialTexts(
    segments: List<EditorSegment>,
    body: String,
): SnapshotStateList<TextFieldValue> =
    mutableStateListOf<TextFieldValue>().apply {
        segments.forEach { segment ->
            val text =
                when (segment) {
                    is TextSegment -> body.substring(segment.start, segment.end)
                    is CodeSegment -> body.substring(segment.start, segment.end)
                    is WidgetSegment -> ""
                }
            add(TextFieldValue(text, TextRange(text.length)))
        }
    }

@Composable
private fun EditorScreen(
    page: Page,
    index: LinkIndex,
    draft: String,
    editSession: Int,
    finishing: Boolean,
    saveFailed: Boolean,
    externalChange: Boolean,
    deletedRemotely: Boolean,
    onChange: (String) -> Unit,
    onDone: () -> Unit,
) {
    var baseBody by remember(editSession) { mutableStateOf(draft) }
    var segments by remember(editSession) {
        mutableStateOf<List<EditorSegment>>(
            runCatching { Documents.parse(baseBody) }.getOrNull()
                ?.let { editorSegments(it, baseBody) }
                ?: listOf(TextSegment(0, baseBody.length)),
        )
    }
    var texts by remember(editSession) { mutableStateOf(initialTexts(segments, baseBody)) }
    var editingTable by remember { mutableStateOf<Pair<DocBlock.Table, String>?>(null) }
    var tableError by remember { mutableStateOf(false) }
    val host = remember(page, baseBody) { page.copy(body = baseBody) }
    val initialFocus = remember { FocusRequester() }
    val initialText = segments.indexOfLast { it is TextSegment || it is CodeSegment }
    LaunchedEffect(editSession) {
        if (initialText >= 0) initialFocus.requestFocus()
    }
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onDone)
            val notice = when {
                finishing -> stringResource(R.string.state_saving)
                deletedRemotely -> stringResource(R.string.state_deleted_remotely)
                externalChange -> stringResource(R.string.state_changed_elsewhere)
                saveFailed -> stringResource(R.string.state_save_failed)
                tableError -> stringResource(R.string.state_table_stale)
                else -> null
            }
            if (notice != null) {
                Text(notice, color = FolioColors.OnSurfaceVariant, fontSize = 12.sp)
            }
        }
        Column(
            modifier =
                Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 8.dp),
        ) {
            segments.forEachIndexed { segmentIndex, segment ->
                when (segment) {
                    is TextSegment ->
                        BasicTextField(
                            value = texts[segmentIndex],
                            onValueChange = { value ->
                                texts[segmentIndex] = value
                                tableError = false
                                onChange(assembleBody(baseBody, segments, texts.map { it.text }))
                            },
                            readOnly = finishing,
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .defaultMinSize(minHeight = 24.dp)
                                    .then(
                                        if (segmentIndex == initialText) {
                                            Modifier.focusRequester(initialFocus)
                                        } else {
                                            Modifier
                                        },
                                    ),
                            textStyle =
                                TextStyle(
                                    color = FolioColors.BodyText,
                                    fontSize = 15.sp,
                                    lineHeight = 26.sp,
                                ),
                            cursorBrush = SolidColor(FolioColors.Primary),
                            visualTransformation = SourceStyle,
                        )
                    is CodeSegment ->
                        CodeEditor(
                            value = texts[segmentIndex],
                            onValueChange = { value ->
                                texts[segmentIndex] = value
                                tableError = false
                                onChange(assembleBody(baseBody, segments, texts.map { it.text }))
                            },
                            readOnly = finishing,
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .then(
                                        if (segmentIndex == initialText) {
                                            Modifier.focusRequester(initialFocus)
                                        } else {
                                            Modifier
                                        },
                                    ),
                        )
                    is WidgetSegment ->
                        when (val block = segment.block) {
                            is DocBlock.Table -> {
                                TableWidget(
                                    block = block,
                                    index = index,
                                    onOpen = {},
                                    onEdit =
                                        if (finishing || externalChange) {
                                            null
                                        } else {
                                            {
                                                val currentTexts = texts.map { it.text }
                                                val current =
                                                    assembleBody(
                                                        baseBody,
                                                        segments,
                                                        currentTexts,
                                                    )
                                                val tableStart =
                                                    editorOffset(
                                                        baseBody,
                                                        segments,
                                                        currentTexts,
                                                        segmentIndex,
                                                    )
                                                val currentDocument =
                                                    runCatching { Documents.parse(current) }
                                                        .getOrNull()
                                                val table =
                                                    currentDocument?.blocks
                                                        ?.filterIsInstance<DocBlock.Table>()
                                                        ?.firstOrNull { it.range.start == tableStart }
                                                if (table != null) {
                                                    editingTable = table to current
                                                    tableError = false
                                                } else {
                                                    tableError = true
                                                }
                                            }
                                        },
                                )
                            }
                            is DocBlock.Embed ->
                                EmbedWidget(
                                    embed = block,
                                    host = host,
                                    index = index,
                                    onOpen = {},
                                    depth = 0,
                                    path = setOf(host.id),
                                    interactive = false,
                                )
                            else -> Unit
                        }
                }
            }
        }
        editingTable?.let { (table, bodyAtOpen) ->
            TableEditorDialog(
                table = table,
                onDismiss = { editingTable = null },
                onSave = { cells ->
                    val updated = replaceTableCells(bodyAtOpen, table, cells)
                    val newSegments =
                        runCatching { Documents.parse(updated) }.getOrNull()
                            ?.let { editorSegments(it, updated) }
                            ?: listOf(TextSegment(0, updated.length))
                    if (!sameShape(segments, newSegments)) {
                        texts = initialTexts(newSegments, updated)
                    }
                    baseBody = updated
                    segments = newSegments
                    onChange(updated)
                    editingTable = null
                },
            )
        }
    }
}

@Composable
private fun SettingsScreen(onBack: () -> Unit) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.action_settings),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp)) {
            Text(
                text = stringResource(R.string.settings_version, BuildConfig.VERSION_NAME),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
            )
        }
    }
}
