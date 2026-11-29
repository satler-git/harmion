package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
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
    var createOpen by remember { mutableStateOf(false) }
    val open = state.current
    when {
        state.settings -> SettingsScreen(onBack = viewModel::closeSettings)
        open == null ->
            PageList(
                state = state,
                listState = listState,
                onOpen = viewModel::open,
                onRetry = viewModel::retry,
                onSettings = viewModel::openSettings,
                onCreate = { createOpen = true },
            )
        else -> key(open.id) {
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
                onOpen = viewModel::openSaving,
                onReload = viewModel::reloadRemote,
                onOverwrite = viewModel::overwriteLocal,
                onDone = viewModel::done,
            )
        }
    }
    if (createOpen) {
        CreatePageDialog(
            onDismiss = { createOpen = false },
            onCreate = { title ->
                createOpen = false
                viewModel.create(title)
            },
        )
    }
}

@Composable
private fun PageList(
    state: FolioViewModel.State,
    listState: LazyListState,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSettings: () -> Unit,
    onCreate: () -> Unit,
) {
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet(drawerContainerColor = FolioColors.Surface1) {
                Spacer(Modifier.height(24.dp))
                NavigationDrawerItem(
                    label = {
                        Text(stringResource(R.string.action_new_page), fontSize = 15.sp)
                    },
                    selected = false,
                    onClick = {
                        scope.launch { drawerState.close() }
                        onCreate()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp),
                )
                NavigationDrawerItem(
                    label = {
                        Text(stringResource(R.string.action_settings), fontSize = 15.sp)
                    },
                    selected = false,
                    onClick = {
                        scope.launch { drawerState.close() }
                        onSettings()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp),
                )
            }
        },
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
                )
                Spacer(Modifier.width(8.dp))
                StatusDot(state.status)
                Spacer(Modifier.weight(1f))
                MenuButton(onClick = { scope.launch { drawerState.open() } })
            }
            when (state.status) {
                FolioViewModel.Status.Denied ->
                    StatusLine(stringResource(R.string.state_denied), stringResource(R.string.action_retry), onRetry)
                FolioViewModel.Status.Failed ->
                    StatusLine(stringResource(R.string.state_unavailable), stringResource(R.string.action_retry), onRetry)
                else -> Unit
            }
            if (state.createFailed) {
                StatusLine(stringResource(R.string.state_create_failed))
            }
            if (state.pages.isEmpty()) {
                Box(
                    modifier = Modifier.fillMaxWidth().weight(1f),
                    contentAlignment = Alignment.Center,
                ) {
                    if (state.status == FolioViewModel.Status.Ready) {
                        Button(
                            onClick = onCreate,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = FolioColors.PrimaryContainer,
                                contentColor = FolioColors.OnPrimaryContainer,
                            ),
                        ) {
                            Text(stringResource(R.string.action_new_page), fontSize = 14.sp)
                        }
                    }
                }
            } else {
                PageLazyList(state, listState, onOpen, Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun StatusDot(status: FolioViewModel.Status) {
    val description = when (status) {
        FolioViewModel.Status.Ready -> stringResource(R.string.status_ready)
        FolioViewModel.Status.Connecting -> stringResource(R.string.state_connecting)
        FolioViewModel.Status.AwaitingApproval -> stringResource(R.string.state_awaiting_approval)
        FolioViewModel.Status.Denied -> stringResource(R.string.state_denied)
        FolioViewModel.Status.Failed -> stringResource(R.string.state_unavailable)
    }
    val semantics = Modifier.semantics { contentDescription = description }
    when (status) {
        FolioViewModel.Status.Connecting, FolioViewModel.Status.AwaitingApproval -> {
            CircularProgressIndicator(
                modifier = semantics.size(13.dp),
                color = FolioColors.OnSurfaceVariant,
                strokeWidth = 1.5.dp,
            )
        }
        FolioViewModel.Status.Ready -> {
            Box(
                Modifier
                    .then(semantics)
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(FolioColors.Primary),
            )
        }
        FolioViewModel.Status.Denied, FolioViewModel.Status.Failed -> {
            Box(
                Modifier
                    .then(semantics)
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(MaterialTheme.colorScheme.error),
            )
        }
    }
}

@Composable
private fun MenuButton(onClick: () -> Unit) {
    val label = stringResource(R.string.action_menu)
    Box(
        modifier = Modifier
            .size(48.dp)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(20.dp)) {
            val stroke = 1.6.dp.toPx()
            val ys = listOf(size.height * 0.25f, size.height * 0.5f, size.height * 0.75f)
            for (y in ys) {
                drawLine(
                    color = FolioColors.OnSurface,
                    start = Offset(0f, y),
                    end = Offset(size.width, y),
                    strokeWidth = stroke,
                    cap = StrokeCap.Round,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun PageLazyList(
    state: FolioViewModel.State,
    listState: LazyListState,
    onOpen: (String) -> Unit,
    modifier: Modifier = Modifier.fillMaxSize(),
) {
    LazyColumn(state = listState, modifier = modifier) {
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
private fun CreatePageDialog(
    onDismiss: () -> Unit,
    onCreate: (String) -> Unit,
) {
    var title by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.action_new_page),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(14.dp))
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.label_title)) },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions =
                        KeyboardActions(onDone = { if (title.isNotBlank()) onCreate(title) }),
                    colors =
                        OutlinedTextFieldDefaults.colors(
                            focusedTextColor = FolioColors.OnSurface,
                            unfocusedTextColor = FolioColors.OnSurface,
                            focusedBorderColor = FolioColors.Primary,
                            unfocusedBorderColor = FolioColors.OutlineVariant,
                            focusedLabelColor = FolioColors.Primary,
                            unfocusedLabelColor = FolioColors.OnSurfaceVariant,
                            cursorColor = FolioColors.Primary,
                        ),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                )
                Spacer(Modifier.height(16.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(
                            text = stringResource(R.string.action_cancel),
                            color = FolioColors.OnSurfaceVariant,
                            fontSize = 13.sp,
                        )
                    }
                    TextButton(
                        onClick = { if (title.isNotBlank()) onCreate(title) },
                        enabled = title.isNotBlank(),
                    ) {
                        Text(
                            text = stringResource(R.string.action_create),
                            color = if (title.isNotBlank()) FolioColors.Primary else FolioColors.Outline,
                            fontSize = 13.sp,
                        )
                    }
                }
            }
        }
    }
    LaunchedEffect(Unit) { focus.requestFocus() }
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
private val monthFormatter: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy年M月", Locale.getDefault())

private fun zoned(micros: Long) = Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault())

private fun shortDate(micros: Long): String =
    if (micros <= 0) "" else shortFormatter.format(zoned(micros))


private fun monthLabel(micros: Long): String =
    if (micros <= 0) "" else monthFormatter.format(zoned(micros))

@Composable
private fun CodeEditor(
    value: TextFieldValue,
    language: String,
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
        visualTransformation = remember(language) { CodeStyle(language) },
    )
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
    onOpen: (String) -> Unit,
    onReload: () -> Unit,
    onOverwrite: () -> Unit,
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
    val texts = remember(editSession) { initialTexts(segments, baseBody) }
    var editingTable by remember { mutableStateOf<Pair<DocBlock.Table, String>?>(null) }
    var tableError by remember { mutableStateOf(false) }
    val host = remember(page, baseBody) { page.copy(body = baseBody) }
    val related = remember(page.id, index) { index.related(page.id) }
    val backlinks = remember(page.id, index) { index.backlinks(page.id) }
    val initialFocus = remember { FocusRequester() }
    val initialText = segments.indexOfLast { it is TextSegment }
    LaunchedEffect(editSession) {
        if (initialText >= 0) initialFocus.requestFocus()
    }
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onDone)
            Text(
                text = page.title.ifEmpty { stringResource(R.string.untitled) },
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(start = 4.dp),
            )
            val notice = when {
                finishing -> stringResource(R.string.state_saving)
                deletedRemotely -> stringResource(R.string.state_deleted_remotely)
                saveFailed -> stringResource(R.string.state_save_failed)
                tableError -> stringResource(R.string.state_table_stale)
                page.conflicts.isNotEmpty() || page.deletedConflict ->
                    stringResource(R.string.label_conflict)
                else -> null
            }
            if (notice != null) {
                Text(notice, color = FolioColors.OnSurfaceVariant, fontSize = 12.sp)
            }
        }
        if (externalChange) {
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .background(FolioColors.Surface1)
                        .padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.state_changed_elsewhere),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(R.string.action_reload),
                    color = if (finishing) FolioColors.Outline else FolioColors.Primary,
                    fontSize = 12.sp,
                    modifier =
                        Modifier
                            .clickable(
                                enabled = !finishing,
                                role = Role.Button,
                                onClick = onReload,
                            )
                            .padding(horizontal = 8.dp, vertical = 8.dp),
                )
                Text(
                    text = stringResource(R.string.action_overwrite),
                    color = if (finishing) FolioColors.Outline else FolioColors.Primary,
                    fontSize = 12.sp,
                    modifier =
                        Modifier
                            .clickable(
                                enabled = !finishing,
                                role = Role.Button,
                                onClick = onOverwrite,
                            )
                            .padding(horizontal = 8.dp, vertical = 8.dp),
                )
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
                    is TextSegment -> {
                        val interaction = remember(segmentIndex) { MutableInteractionSource() }
                        val focused by interaction.collectIsFocusedAsState()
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
                                    )
                                    .onPreviewKeyEvent { event ->
                                        if (event.type == KeyEventType.KeyDown &&
                                            event.key == Key.MoveHome &&
                                            !event.isShiftPressed &&
                                            !event.isCtrlPressed
                                        ) {
                                            val value = texts[segmentIndex]
                                            val cursor = value.selection.min
                                            val from = cursor - 1
                                            val newline =
                                                if (from < 0) {
                                                    -1
                                                } else {
                                                    value.text.lastIndexOf('\n', from)
                                                }
                                            val lineStart = newline + 1
                                            if (value.selection != TextRange(lineStart)) {
                                                texts[segmentIndex] =
                                                    value.copy(
                                                        selection = TextRange(lineStart),
                                                        composition = null,
                                                    )
                                            }
                                            true
                                        } else {
                                            false
                                        }
                                    },
                            textStyle =
                                TextStyle(
                                    color = FolioColors.BodyText,
                                    fontSize = 15.sp,
                                    lineHeight = 26.sp,
                                ),
                            cursorBrush = SolidColor(FolioColors.Primary),
                            interactionSource = interaction,
                            visualTransformation = livePreview(texts[segmentIndex], focused),
                        )
                    }
                    is CodeSegment ->
                        CodeEditor(
                            value = texts[segmentIndex],
                            language = segment.block.language,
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
                                    onOpen = onOpen,
                                    depth = 0,
                                    path = setOf(host.id),
                                    interactive = false,
                                )
                            else -> Unit
                        }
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
        editingTable?.let { (table, bodyAtOpen) ->
            TableEditorDialog(
                table = table,
                enabled = !finishing && !externalChange,
                onDismiss = { editingTable = null },
                onSave = { cells, align ->
                    val plan = planTableSave(table, cells, align)
                    val updated =
                        if (plan.structural) {
                            replaceTable(bodyAtOpen, table, renderTable(cells, align))
                        } else {
                            replaceTableCells(bodyAtOpen, table, plan.cells)
                        }
                    val newSegments =
                        runCatching { Documents.parse(updated) }.getOrNull()
                            ?.let { editorSegments(it, updated) }
                            ?: listOf(TextSegment(0, updated.length))
                    val reconciled = reconcileTexts(texts, newSegments, updated)
                    texts.clear()
                    texts.addAll(reconciled)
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
