package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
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
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.mikepenz.aboutlibraries.ui.compose.android.produceLibraries
import com.mikepenz.aboutlibraries.ui.compose.m3.LibrariesContainer
import com.mikepenz.aboutlibraries.ui.compose.variant.LibraryDetailMode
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
private fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        color = FolioColors.OnSurfaceVariant,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier =
            modifier
                .semantics { heading() }
                .padding(top = 26.dp, bottom = 4.dp),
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
            .padding(vertical = 10.dp),
    ) {
        Text(
            text = target.title.ifEmpty { stringResource(R.string.untitled) },
            color = FolioColors.OnSurface,
            fontSize = 14.5.sp,
            fontWeight = FontWeight.SemiBold,
        )
        if (via != null) {
            Text(
                text = stringResource(R.string.related_via, via.title),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
        }
    }
}

@Composable
fun FolioApp(viewModel: FolioViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    BackHandler(
        enabled =
            state.search || state.settings || state.sync || state.allPages ||
                state.about || state.licenses || state.current != null,
    ) {
        when {
            state.licenses -> viewModel.closeLicenses()
            state.about -> viewModel.closeAbout()
            state.search -> viewModel.closeSearch()
            state.sync -> viewModel.closeSync()
            state.settings -> viewModel.closeSettings()
            state.editing -> viewModel.done()
            state.current != null -> viewModel.back()
            state.allPages -> viewModel.closeAllPages()
        }
    }
    var createOpen by remember { mutableStateOf(false) }
    var templatesOpen by remember { mutableStateOf(false) }
    val open = state.current
    when {
        state.licenses ->
            LicenseScreen(onBack = viewModel::closeLicenses)
        state.about ->
            AboutScreen(
                onBack = viewModel::closeAbout,
                onLicenses = viewModel::openLicenses,
            )
        state.search ->
            SearchScreen(
                state = state,
                onBack = viewModel::closeSearch,
                onOpen = viewModel::open,
                onCreate = { viewModel.create(it) },
            )
        state.settings ->
            SettingsScreen(
                state = state,
                onBack = viewModel::closeSettings,
                onSelectDaily = viewModel::setDailyTemplate,
                onListContinuation = viewModel::setListContinuation,
                onSelectTextSize = viewModel::setTextSize,
                onAbout = viewModel::openAbout,
            )
        state.sync ->
            SyncScreen(
                status = state.status,
                onBack = viewModel::closeSync,
                onRetry = viewModel::retry,
            )
        open != null ->
            key(open.id) {
                EditorScreen(
                    page = open,
                    index = state.index,
                    pages = state.pages,
                    draft = state.draft ?: open.body,
                    editSession = state.editSession,
                    listContinuation = state.listContinuation,
                    textSize = state.textSize,
                    finishing = state.finishing,
                    saveFailed = state.saveFailed,
                    externalChange = state.externalChange,
                    deletedRemotely = state.deletedRemotely,
                    onChange = viewModel::updateBody,
                    onOpen = viewModel::openSaving,
                    onCreate = viewModel::create,
                    onSetAttribute = viewModel::setAttribute,
                    onReload = viewModel::reloadRemote,
                    onOverwrite = viewModel::overwriteLocal,
                    onDone = viewModel::done,
                )
            }
        state.allPages ->
            AllPagesScreen(
                state = state,
                onOpen = viewModel::open,
                onRetry = viewModel::retry,
                onSearch = viewModel::openSearch,
                onDaily = viewModel::openDaily,
                onBack = viewModel::closeAllPages,
                onCreate = { createOpen = true },
                onTemplates = { templatesOpen = true },
                onSync = viewModel::openSync,
                onSettings = viewModel::openSettings,
            )
        else ->
            HomeScreen(
                state = state,
                onOpen = viewModel::open,
                onRetry = viewModel::retry,
                onSearch = viewModel::openSearch,
                onDaily = viewModel::openDaily,
                onAllPages = viewModel::openAllPages,
                onCreate = { createOpen = true },
                onTemplates = { templatesOpen = true },
                onSync = viewModel::openSync,
                onSettings = viewModel::openSettings,
            )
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
    if (templatesOpen) {
        TemplatePickerDialog(
            templates = state.pages.filter { it.isTemplate },
            onDismiss = { templatesOpen = false },
            onCreate = { templateId, title ->
                templatesOpen = false
                viewModel.createFromTemplate(templateId, title)
            },
        )
    }
}

@Composable
private fun HomeScreen(
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSearch: () -> Unit,
    onDaily: () -> Unit,
    onAllPages: () -> Unit,
    onCreate: () -> Unit,
    onTemplates: () -> Unit,
    onSync: () -> Unit,
    onSettings: () -> Unit,
) {
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val recent =
        state.recentIds
            .mapNotNull(state.index::page)
            .ifEmpty { state.pages.take(10) }
            .take(10)
    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            FolioDrawer(
                drawerState = drawerState,
                allPagesSelected = false,
                onNew = onCreate,
                onDaily = onDaily,
                onAllPages = onAllPages,
                onTemplates = onTemplates,
                onSync = onSync,
                onSettings = onSettings,
            )
        },
    ) {
        Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
            TopBar(
                title = stringResource(R.string.app_name),
                status = state.status,
                onSearch = onSearch,
                onMenu = { scope.launch { drawerState.open() } },
            )
            ConnectionLines(state, onRetry)
            DailyRow(onClick = onDaily)
            if (state.pages.isEmpty()) {
                EmptyCreate(
                    ready = state.status == FolioViewModel.Status.Ready,
                    onCreate = onCreate,
                    modifier = Modifier.weight(1f),
                )
            } else {
                LazyColumn(
                    modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(bottom = 24.dp),
                ) {
                    item {
                        SectionTitle(
                            stringResource(R.string.label_recent),
                            Modifier.padding(horizontal = 20.dp),
                        )
                    }
                    items(recent, key = { it.id }) { page -> PageRow(page, onOpen) }
                }
            }
        }
    }
}

@Composable
private fun AllPagesScreen(
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSearch: () -> Unit,
    onDaily: () -> Unit,
    onBack: () -> Unit,
    onCreate: () -> Unit,
    onTemplates: () -> Unit,
    onSync: () -> Unit,
    onSettings: () -> Unit,
) {
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    var sort by rememberSaveable { mutableStateOf(AllPagesSort.Updated) }
    val pages =
        remember(state.pages, state.index, sort) {
            when (sort) {
                AllPagesSort.Updated -> state.pages
                AllPagesSort.Links ->
                    state.pages.sortedWith(
                        compareByDescending<Page> {
                            state.index.linksOf(it.id).size + state.index.backlinks(it.id).size
                        }.thenByDescending { it.updatedAt }.thenBy { it.id },
                    )
                AllPagesSort.Orphans ->
                    state.pages
                        .filter { state.index.backlinks(it.id).isEmpty() }
                        .sortedWith(compareBy<Page> { it.updatedAt }.thenBy { it.id })
            }
        }
    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            FolioDrawer(
                drawerState = drawerState,
                allPagesSelected = true,
                onNew = onCreate,
                onDaily = onDaily,
                onAllPages = {},
                onTemplates = onTemplates,
                onSync = onSync,
                onSettings = onSettings,
            )
        },
    ) {
        Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                BackButton(onBack)
                Text(
                    text = stringResource(R.string.action_all_pages),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                SearchButton(onSearch)
                SortMenu(sort) { sort = it }
                MenuButton(onClick = { scope.launch { drawerState.open() } })
            }
            ConnectionLines(state, onRetry)
            if (state.pages.isEmpty()) {
                EmptyCreate(
                    ready = state.status == FolioViewModel.Status.Ready,
                    onCreate = onCreate,
                    modifier = Modifier.weight(1f),
                )
            } else if (pages.isEmpty()) {
                Box(modifier = Modifier.fillMaxWidth().weight(1f))
            } else {
                PageLazyList(
                    pages = pages,
                    grouped = sort == AllPagesSort.Updated,
                    onOpen = onOpen,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@Composable
private fun SyncScreen(
    status: FolioViewModel.Status,
    onBack: () -> Unit,
    onRetry: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.action_sync),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                StatusDot(status)
                Spacer(Modifier.width(10.dp))
                Text(statusText(status), color = FolioColors.OnSurface, fontSize = 15.sp)
            }
            if (status == FolioViewModel.Status.Denied || status == FolioViewModel.Status.Failed) {
                TextButton(onClick = onRetry) {
                    Text(stringResource(R.string.action_retry))
                }
            }
        }
    }
}

@Composable
private fun TopBar(
    title: String,
    status: FolioViewModel.Status,
    onSearch: () -> Unit,
    onMenu: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 20.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineLarge,
            color = FolioColors.OnSurface,
        )
        Spacer(Modifier.width(8.dp))
        StatusDot(status)
        Spacer(Modifier.weight(1f))
        SearchButton(onSearch)
        MenuButton(onClick = onMenu)
    }
}

@Composable
private fun ConnectionLines(state: FolioViewModel.State, onRetry: () -> Unit) {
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
    if (state.deletedRemotely) {
        StatusLine(stringResource(R.string.state_deleted_remotely))
    }
}

@Composable
private fun EmptyCreate(
    ready: Boolean,
    onCreate: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(modifier = modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        if (ready) {
            Button(
                onClick = onCreate,
                colors = ButtonDefaults.buttonColors(
                    containerColor = FolioColors.PrimaryContainer,
                    contentColor = FolioColors.OnPrimaryContainer,
                ),
            ) {
                Text(stringResource(R.string.action_new_page), fontSize = 15.sp)
            }
        }
    }
}

@Composable
private fun FolioDrawer(
    drawerState: DrawerState,
    allPagesSelected: Boolean,
    onNew: () -> Unit,
    onDaily: () -> Unit,
    onAllPages: () -> Unit,
    onTemplates: () -> Unit,
    onSync: () -> Unit,
    onSettings: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    fun close(action: () -> Unit) {
        scope.launch { drawerState.close() }
        action()
    }
    ModalDrawerSheet(drawerContainerColor = FolioColors.Surface1) {
        Spacer(Modifier.height(24.dp))
        DrawerItem(R.string.action_new_page, selected = false) { close(onNew) }
        DrawerItem(R.string.daily_today, selected = false) { close(onDaily) }
        DrawerItem(R.string.action_all_pages, selected = allPagesSelected) { close(onAllPages) }
        DrawerItem(R.string.action_templates, selected = false) { close(onTemplates) }
        DrawerItem(R.string.action_sync, selected = false) { close(onSync) }
        DrawerItem(R.string.action_settings, selected = false) { close(onSettings) }
    }
}

@Composable
private fun DrawerItem(@StringRes label: Int, selected: Boolean, onClick: () -> Unit) {
    NavigationDrawerItem(
        label = { Text(stringResource(label), fontSize = 16.sp) },
        selected = selected,
        onClick = onClick,
        modifier = Modifier.padding(horizontal = 12.dp),
    )
}

private enum class AllPagesSort(@StringRes val label: Int) {
    Updated(R.string.action_sort_updated),
    Links(R.string.action_sort_links),
    Orphans(R.string.action_sort_orphans),
}

@Composable
private fun SortMenu(sort: AllPagesSort, onSort: (AllPagesSort) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        Text(
            text = stringResource(sort.label),
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            modifier =
                Modifier
                    .clickable(role = Role.Button) { expanded = true }
                    .padding(horizontal = 10.dp, vertical = 10.dp),
        )
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            for (option in AllPagesSort.entries) {
                DropdownMenuItem(
                    text = { Text(stringResource(option.label), fontSize = 13.sp) },
                    onClick = {
                        expanded = false
                        onSort(option)
                    },
                )
            }
        }
    }
}

@Composable
private fun TemplatePickerDialog(
    templates: List<Page>,
    onDismiss: () -> Unit,
    onCreate: (String, String) -> Unit,
) {
    var selected by remember(templates) { mutableStateOf(templates.firstOrNull()?.id) }
    var title by remember { mutableStateOf("") }
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.action_templates),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                if (templates.isEmpty()) {
                    Text(
                        text = stringResource(R.string.label_templates_empty),
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 13.sp,
                        modifier = Modifier.padding(top = 12.dp),
                    )
                } else {
                    LazyColumn(modifier = Modifier.padding(top = 8.dp).heightIn(max = 260.dp)) {
                        items(templates, key = { it.id }) { template ->
                            val current = template.id == selected
                            Column(
                                modifier =
                                    Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(8.dp))
                                        .clickable(role = Role.Button) { selected = template.id }
                                        .background(
                                            if (current) FolioColors.Surface2 else Color.Transparent,
                                        )
                                        .padding(horizontal = 10.dp, vertical = 8.dp),
                            ) {
                                Text(
                                    text = template.title.ifEmpty { stringResource(R.string.untitled) },
                                    color = FolioColors.OnSurface,
                                    fontSize = 15.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                val preview =
                                    template.body
                                        .lineSequence()
                                        .filter { it.isNotBlank() }
                                        .take(2)
                                        .joinToString(" ")
                                if (preview.isNotEmpty()) {
                                    Text(
                                        text = preview,
                                        color = FolioColors.Outline,
                                        fontSize = 11.sp,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                    OutlinedTextField(
                        value = title,
                        onValueChange = { title = it },
                        label = { Text(stringResource(R.string.label_title), fontSize = 12.sp) },
                        singleLine = true,
                        textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                        colors =
                            OutlinedTextFieldDefaults.colors(
                                focusedBorderColor = FolioColors.Primary,
                                unfocusedBorderColor = FolioColors.Hairline,
                                focusedTextColor = FolioColors.OnSurface,
                                unfocusedTextColor = FolioColors.OnSurface,
                                cursorColor = FolioColors.Primary,
                            ),
                        modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                    )
                }
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 10.dp),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                    TextButton(
                        onClick = { selected?.let { onCreate(it, title) } },
                        enabled = selected != null && title.isNotBlank(),
                    ) {
                        Text(stringResource(R.string.action_create))
                    }
                }
            }
        }
    }
}

@Composable
private fun SearchButton(onClick: () -> Unit) {
    val label = stringResource(R.string.action_search)
    Box(
        modifier =
            Modifier
                .size(48.dp)
                .clickable(role = Role.Button, onClick = onClick)
                .clearAndSetSemantics {
                    contentDescription = label
                    role = Role.Button
                },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(18.dp)) {
            val stroke = 1.6.dp.toPx()
            val color = FolioColors.OnSurfaceVariant
            drawCircle(
                color = color,
                radius = size.minDimension * 0.34f,
                center = Offset(size.width * 0.42f, size.height * 0.42f),
                style = Stroke(width = stroke),
            )
            drawLine(
                color = color,
                start = Offset(size.width * 0.66f, size.height * 0.66f),
                end = Offset(size.width * 0.88f, size.height * 0.88f),
                strokeWidth = stroke,
                cap = StrokeCap.Round,
            )
        }
    }
}

@Composable
private fun SearchScreen(
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val results = remember(state.pages, query) { searchPages(state.pages, query) }
    val needsCreate = remember(state.pages, query) { searchNeedsCreate(state.pages, query) }
    val recent =
        remember(state.recentIds, state.index) {
            state.recentIds.mapNotNull(state.index::page).ifEmpty { state.pages.take(10) }.take(10)
        }
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            BasicTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 16.sp),
                cursorBrush = SolidColor(FolioColors.Primary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                modifier =
                    Modifier
                        .weight(1f)
                        .focusRequester(focus)
                        .padding(horizontal = 4.dp),
                decorationBox = { inner ->
                    Box {
                        if (query.isEmpty()) {
                            Text(
                                text = stringResource(R.string.search_hint),
                                color = FolioColors.Outline,
                                fontSize = 16.sp,
                            )
                        }
                        inner()
                    }
                },
            )
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().weight(1f),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            if (query.isBlank()) {
                item {
                    SectionTitle(
                        stringResource(R.string.label_recent),
                        Modifier.padding(horizontal = 20.dp),
                    )
                }
                items(recent, key = { it.id }) { page -> PageRow(page, onOpen) }
            } else {
                if (needsCreate) {
                    item { CreateNamedRow(query.trim(), onCreate) }
                }
                items(results, key = { it.page.id }) { hit ->
                    SearchRow(hit, query, onOpen)
                }
            }
        }
    }
}

@Composable
private fun CreateNamedRow(title: String, onCreate: (String) -> Unit) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button) { onCreate(title) }
                .padding(horizontal = 20.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = stringResource(R.string.action_create_named, title),
            color = FolioColors.Primary,
            fontSize = 15.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun SearchRow(hit: SearchHit, query: String, onOpen: (String) -> Unit) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button) { onOpen(hit.page.id) }
                .padding(horizontal = 20.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = highlighted(hit.page.title.ifEmpty { stringResource(R.string.untitled) }, query),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (hit.empty) Tag(stringResource(R.string.label_empty_page))
            if (hit.page.isTemplate) Tag(stringResource(R.string.label_template))
        }
        if (hit.excerpt.isNotEmpty()) {
            Text(
                text = highlighted(hit.excerpt, query),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.5.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
    }
}

private fun highlighted(text: String, query: String): AnnotatedString =
    buildAnnotatedString {
        append(text)
        for (range in searchHighlight(text, query)) {
            addStyle(
                SpanStyle(color = FolioColors.Primary, fontWeight = FontWeight.SemiBold),
                range.first,
                range.last + 1,
            )
        }
    }

@Composable
private fun StatusDot(status: FolioViewModel.Status) {
    val description = statusText(status)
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
    pages: List<Page>,
    grouped: Boolean,
    onOpen: (String) -> Unit,
    modifier: Modifier = Modifier.fillMaxSize(),
) {
    val listState = rememberLazyListState()
    LazyColumn(
        state = listState,
        modifier = modifier,
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        if (grouped) {
            var month = ""
            for (page in pages) {
                val label = monthLabel(page.updatedAt)
                if (label.isNotEmpty() && label != month) {
                    month = label
                    stickyHeader(key = "m-$label") { MonthHeader(label) }
                }
                item(key = page.id) { PageRow(page, onOpen) }
            }
        } else {
            items(pages, key = { it.id }) { page -> PageRow(page, onOpen) }
        }
    }
}

@Composable
private fun statusText(status: FolioViewModel.Status): String =
    when (status) {
        FolioViewModel.Status.Ready -> stringResource(R.string.status_ready)
        FolioViewModel.Status.Connecting -> stringResource(R.string.state_connecting)
        FolioViewModel.Status.AwaitingApproval -> stringResource(R.string.state_awaiting_approval)
        FolioViewModel.Status.Denied -> stringResource(R.string.state_denied)
        FolioViewModel.Status.Failed -> stringResource(R.string.state_unavailable)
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
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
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
        color = FolioColors.OnSurfaceVariant,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .fillMaxWidth()
            .background(FolioColors.Surface)
            .semantics { heading() }
            .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 6.dp),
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
                fontSize = 15.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (page.isTemplate) Tag(stringResource(R.string.label_template))
            if (page.updatedAt > 0) {
                Text(
                    text = shortDate(page.updatedAt),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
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
        fontSize = 14.5.sp,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button) { onOpen(page.id) }
            .padding(vertical = 12.dp),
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
    pages: List<Page>,
    draft: String,
    editSession: Int,
    listContinuation: Boolean,
    textSize: BodyTextSize,
    finishing: Boolean,
    saveFailed: Boolean,
    externalChange: Boolean,
    deletedRemotely: Boolean,
    onChange: (String) -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onSetAttribute: (String, String, String?) -> Unit,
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
    var focusedSegment by remember(editSession) { mutableStateOf(maxOf(initialText, 0)) }
    var pageMenu by remember { mutableStateOf(false) }
    var propertyEdit by remember { mutableStateOf<PageAttribute?>(null) }
    var propertyAdd by remember { mutableStateOf(false) }
    LaunchedEffect(editSession) {
        if (initialText >= 0) initialFocus.requestFocus()
    }
    Column(
        modifier =
            Modifier
                .fillMaxSize()
                .background(FolioColors.Surface)
                .safeDrawingPadding()
                .imePadding(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onDone)
            Text(
                text = page.title.ifEmpty { stringResource(R.string.untitled) },
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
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
                Text(
                    text = notice,
                    color =
                        if (saveFailed || deletedRemotely) {
                            MaterialTheme.colorScheme.error
                        } else {
                            FolioColors.OnSurfaceVariant
                        },
                    fontSize = 12.sp,
                )
            }
            Box {
                MenuButton(onClick = { pageMenu = true })
                DropdownMenu(expanded = pageMenu, onDismissRequest = { pageMenu = false }) {
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = stringResource(R.string.action_add_property),
                                fontSize = 13.sp,
                            )
                        },
                        onClick = {
                            pageMenu = false
                            propertyEdit = null
                            propertyAdd = true
                        },
                    )
                }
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
            PropertiesSection(
                page = page,
                onEdit = { propertyEdit = it },
                onAdd = {
                    propertyEdit = null
                    propertyAdd = true
                },
            )
            segments.forEachIndexed { segmentIndex, segment ->
                when (segment) {
                    is TextSegment -> {
                        val interaction = remember(segmentIndex) { MutableInteractionSource() }
                        val focused by interaction.collectIsFocusedAsState()
                        BasicTextField(
                            value = texts[segmentIndex],
                            onValueChange = { value ->
                                val continued =
                                    if (listContinuation) {
                                        continueList(texts[segmentIndex].text, value)
                                    } else {
                                        null
                                    }
                                texts[segmentIndex] = continued ?: value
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
                                    .onFocusChanged { state ->
                                        if (state.isFocused) focusedSegment = segmentIndex
                                    }
                                    .onPreviewKeyEvent { event ->
                                        if (event.type != KeyEventType.KeyDown) {
                                            false
                                        } else {
                                            when {
                                                event.key == Key.MoveHome &&
                                                    !event.isShiftPressed &&
                                                    !event.isCtrlPressed -> {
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
                                                }
                                                event.key == Key.Tab -> {
                                                    val value = texts[segmentIndex]
                                                    texts[segmentIndex] =
                                                        indentSelection(
                                                            value.text,
                                                            value.selection,
                                                            indent = !event.isShiftPressed,
                                                        )
                                                    onChange(
                                                        assembleBody(
                                                            baseBody,
                                                            segments,
                                                            texts.map { it.text },
                                                        ),
                                                    )
                                                    true
                                                }
                                                event.key == Key.Backspace -> {
                                                    val value = texts[segmentIndex]
                                                    val result =
                                                        backspaceOutdent(value.text, value.selection)
                                                    if (result != null) {
                                                        texts[segmentIndex] = result
                                                        onChange(
                                                            assembleBody(
                                                                baseBody,
                                                                segments,
                                                                texts.map { it.text },
                                                            ),
                                                        )
                                                        true
                                                    } else {
                                                        false
                                                    }
                                                }
                                                else -> false
                                            }
                                        }
                                    },
                            textStyle =
                                TextStyle(
                                    color = FolioColors.BodyText,
                                    fontSize = textSize.bodySp.sp,
                                    lineHeight = textSize.lineSp.sp,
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
        EditorCompletionBar(
            value = texts.getOrElse(focusedSegment) { TextFieldValue() },
            pages = pages,
            enabled = !finishing,
            onCreate = onCreate,
            onApply = { value ->
                texts[focusedSegment] = value
                tableError = false
                onChange(assembleBody(baseBody, segments, texts.map { it.text }))
            },
        )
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
        if (propertyAdd || propertyEdit != null) {
            AttributeDialog(
                existing = propertyEdit,
                onDismiss = {
                    propertyAdd = false
                    propertyEdit = null
                },
                onSave = { key, value ->
                    propertyAdd = false
                    propertyEdit = null
                    onSetAttribute("user", key, value)
                },
                onDelete =
                    propertyEdit?.let { property ->
                        {
                            propertyEdit = null
                            propertyAdd = false
                            onSetAttribute("user", property.key, null)
                        }
                    },
            )
        }
    }
}

@Composable
private fun EditorCompletionBar(
    value: TextFieldValue,
    pages: List<Page>,
    enabled: Boolean,
    onCreate: (String) -> Unit,
    onApply: (TextFieldValue) -> Unit,
) {
    if (!enabled) return
    val completion = linkCompletion(value.text, value.selection.start)
    if (completion == null && value.selection.collapsed) return
    val candidates =
        remember(pages, completion?.query) {
            completion?.let { linkCandidates(pages, it.query) }.orEmpty()
        }
    val create = completion != null && completion.query.isNotBlank() &&
        searchNeedsCreate(pages, completion.query)
    Surface(
        color = FolioColors.Surface1,
        shadowElevation = 8.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 6.dp)) {
            if (completion != null) {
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
                    CreateNamedRow(completion.query.trim(), onCreate)
                }
            } else {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ToolbarButton(R.string.label_bold) { onApply(wrapSelection(value, "**")) }
                    ToolbarButton(R.string.label_link) {
                        onApply(wrapSelection(value, "[[", "]]"))
                    }
                    ToolbarButton(R.string.label_heading) { onApply(toggleHeadingLine(value)) }
                }
            }
        }
    }
}

@Composable
private fun ToolbarButton(@StringRes label: Int, onClick: () -> Unit) {
    TextButton(onClick = onClick) {
        Text(stringResource(label), fontSize = 13.sp)
    }
}

@Composable
private fun PropertiesSection(
    page: Page,
    onEdit: (PageAttribute) -> Unit,
    onAdd: () -> Unit,
) {
    val properties = visibleProperties(page)
    if (properties.isEmpty()) return
    var expanded by rememberSaveable(page.id) { mutableStateOf(false) }
    Column(modifier = Modifier.fillMaxWidth().padding(top = 6.dp).animateContentSize()) {
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.properties_count, properties.size),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                letterSpacing = 0.8.sp,
            )
        }
        if (expanded) {
            for (property in properties) {
                Row(
                    modifier =
                        Modifier
                            .fillMaxWidth()
                            .then(
                                if (property.editable) {
                                    Modifier.clickable(role = Role.Button) { onEdit(property) }
                                } else {
                                    Modifier
                                },
                            )
                            .padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = property.id,
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 12.sp,
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        text = property.value,
                        color = FolioColors.OnSurface,
                        fontSize = 12.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Text(
                text = stringResource(R.string.action_add_property),
                color = FolioColors.Primary,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .padding(top = 4.dp)
                        .clickable(role = Role.Button, onClick = onAdd),
            )
        }
    }
}

@Composable
private fun AttributeDialog(
    existing: PageAttribute?,
    onSave: (String, String) -> Unit,
    onDelete: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    var key by remember(existing) { mutableStateOf(existing?.key ?: "") }
    var value by remember(existing) { mutableStateOf(existing?.value ?: "") }
    val colors =
        OutlinedTextFieldDefaults.colors(
            focusedBorderColor = FolioColors.Primary,
            unfocusedBorderColor = FolioColors.Hairline,
            focusedTextColor = FolioColors.OnSurface,
            unfocusedTextColor = FolioColors.OnSurface,
            cursorColor = FolioColors.Primary,
        )
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = existing?.id ?: stringResource(R.string.action_add_property),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                OutlinedTextField(
                    value = key,
                    onValueChange = { key = it },
                    label = { Text(stringResource(R.string.label_key), fontSize = 12.sp) },
                    singleLine = true,
                    textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                    colors = colors,
                    modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                )
                OutlinedTextField(
                    value = value,
                    onValueChange = { value = it },
                    label = { Text(stringResource(R.string.label_value), fontSize = 12.sp) },
                    singleLine = true,
                    textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                    colors = colors,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (onDelete != null) {
                        TextButton(onClick = onDelete) {
                            Text(stringResource(R.string.action_delete))
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                    TextButton(
                        onClick = { onSave(key.trim(), value) },
                        enabled = key.isNotBlank(),
                    ) {
                        Text(stringResource(R.string.action_save))
                    }
                }
            }
        }
    }
}

@Composable
private fun DailyRow(onClick: () -> Unit) {
    Column(modifier = Modifier.background(FolioColors.Surface)) {
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .clickable(role = Role.Button, onClick = onClick)
                    .padding(horizontal = 20.dp, vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.daily_today),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = java.time.LocalDate.now().toString(),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.sp,
            )
        }
        Spacer(Modifier.fillMaxWidth().padding(horizontal = 20.dp).height(1.dp).background(FolioColors.Hairline))
    }
}

@Composable
private fun AboutScreen(
    onBack: () -> Unit,
    onLicenses: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.settings_about),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.label_version),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = BuildConfig.VERSION_NAME,
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 13.sp,
                )
            }
            Spacer(
                Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(FolioColors.Hairline),
            )
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button, onClick = onLicenses)
                        .padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.label_licenses),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                )
            }
        }
    }
}

@Composable
private fun LicenseScreen(onBack: () -> Unit) {
    val libraries by produceLibraries(R.raw.aboutlibraries)
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.label_licenses),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        LibrariesContainer(
            libraries = libraries,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            detailMode = LibraryDetailMode.Dialog,
            licenseDialogConfirmText = stringResource(R.string.action_close),
        )
    }
}

@Composable
private fun SettingsScreen(
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onSelectDaily: (String?) -> Unit,
    onListContinuation: (Boolean) -> Unit,
    onSelectTextSize: (BodyTextSize) -> Unit,
    onAbout: () -> Unit,
) {
    var picker by remember { mutableStateOf(false) }
    var textSizePicker by remember { mutableStateOf(false) }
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
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button) { picker = true }
                        .padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.settings_daily),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text =
                        state.dailyTemplateId?.let { state.index.page(it)?.title }
                            ?: stringResource(R.string.action_none),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 13.sp,
                )
            }
            Spacer(
                Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(FolioColors.Hairline),
            )
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button) { textSizePicker = true }
                        .padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.settings_text_size),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(textSizeLabel(state.textSize)),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 13.sp,
                )
            }
            Spacer(
                Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(FolioColors.Hairline),
            )
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .toggleable(
                            value = state.listContinuation,
                            role = Role.Switch,
                            onValueChange = onListContinuation,
                        )
                        .padding(vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.settings_list_continuation),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    modifier = Modifier.weight(1f),
                )
                Switch(checked = state.listContinuation, onCheckedChange = null)
            }
            Spacer(
                Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(FolioColors.Hairline),
            )
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button, onClick = onAbout)
                        .padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.settings_about),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                )
            }
        }
    }
    if (picker) {
        DailyTemplateDialog(
            templates = state.pages.filter { it.isTemplate },
            selected = state.dailyTemplateId,
            onSelect = {
                onSelectDaily(it)
                picker = false
            },
            onDismiss = { picker = false },
        )
    }
    if (textSizePicker) {
        TextSizeDialog(
            selected = state.textSize,
            onSelect = {
                onSelectTextSize(it)
                textSizePicker = false
            },
            onDismiss = { textSizePicker = false },
        )
    }
}

@StringRes
private fun textSizeLabel(size: BodyTextSize): Int =
    when (size) {
        BodyTextSize.Small -> R.string.text_size_small
        BodyTextSize.Medium -> R.string.text_size_medium
        BodyTextSize.Large -> R.string.text_size_large
    }

@Composable
private fun TextSizeDialog(
    selected: BodyTextSize,
    onSelect: (BodyTextSize) -> Unit,
    onDismiss: () -> Unit,
) {
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.settings_text_size),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                for (size in BodyTextSize.entries) {
                    TemplateChoice(
                        title = stringResource(textSizeLabel(size)),
                        current = size == selected,
                    ) {
                        onSelect(size)
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                }
            }
        }
    }
}

@Composable
private fun DailyTemplateDialog(
    templates: List<Page>,
    selected: String?,
    onSelect: (String?) -> Unit,
    onDismiss: () -> Unit,
) {
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.label_daily_template),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                LazyColumn(modifier = Modifier.padding(top = 8.dp).heightIn(max = 300.dp)) {
                    item {
                        TemplateChoice(
                            title = stringResource(R.string.action_none),
                            current = selected == null,
                        ) {
                            onSelect(null)
                        }
                    }
                    items(templates, key = { it.id }) { template ->
                        val preview =
                            template.body
                                .lineSequence()
                                .filter { it.isNotBlank() }
                                .take(2)
                                .joinToString(" ")
                        TemplateChoice(
                            title = template.title.ifEmpty { stringResource(R.string.untitled) },
                            current = selected == template.id,
                            preview = preview,
                        ) {
                            onSelect(template.id)
                        }
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                }
            }
        }
    }
}

@Composable
private fun TemplateChoice(
    title: String,
    current: Boolean,
    preview: String = "",
    onClick: () -> Unit,
) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(8.dp))
                .clickable(role = Role.Button, onClick = onClick)
                .background(if (current) FolioColors.Surface2 else Color.Transparent)
                .padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        Text(
            text = title,
            color = if (current) FolioColors.Primary else FolioColors.OnSurface,
            fontSize = 15.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (preview.isNotEmpty()) {
            Text(
                text = preview,
                color = FolioColors.Outline,
                fontSize = 11.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
