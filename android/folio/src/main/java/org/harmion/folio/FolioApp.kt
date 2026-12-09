package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ChevronLeft
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.FormatIndentDecrease
import androidx.compose.material.icons.outlined.FormatIndentIncrease
import androidx.compose.material.icons.outlined.FormatQuote
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.Redo
import androidx.compose.material.icons.outlined.Undo
import androidx.compose.material.icons.outlined.UnfoldLess
import androidx.compose.material.icons.outlined.UnfoldMore
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material.icons.outlined.Today
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.key
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.Saver
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.mikepenz.aboutlibraries.ui.compose.android.produceLibraries
import com.mikepenz.aboutlibraries.ui.compose.m3.LibrariesContainer
import com.mikepenz.aboutlibraries.ui.compose.variant.LibraryDetailMode
import kotlinx.coroutines.launch
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.util.Locale
import org.harmion.sdk.NodeConflicts
import org.harmion.folio.core.canonicalContentId

/** Overscroll pull-up thresholds. Tune these on a device. */
private val LINK_PULL_DISTANCE = 48.dp
private val LINK_PULL_VELOCITY = 600.dp // per second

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
fun FolioApp(viewModel: FolioViewModel) {
    androidx.compose.runtime.CompositionLocalProvider(LocalOriginals provides viewModel) { FolioContent(viewModel) }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun FolioContent(viewModel: FolioViewModel) {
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
            state.allPages -> viewModel.closeAllPages()
            state.editing -> viewModel.done()
            state.current != null -> viewModel.back()
        }
    }
    var createOpen by remember { mutableStateOf(false) }
    var templatesOpen by remember { mutableStateOf(false) }
    var linkedId by remember { mutableStateOf<String?>(null) }
    val openLink: (String) -> Unit = { id ->
        if (state.index.page(id) != null) {
            linkedId = null
            viewModel.openSaving(id)
        } else {
            linkedId = id
        }
    }
    linkedId?.let { id ->
        LinkedContentDialog(id, state.index, openLink, onDismiss = { linkedId = null })
    }
    var tabsOpen by remember { mutableStateOf(false) }
    val open = state.current
    var linksOpen by remember(open?.id) { mutableStateOf(false) }
    val links =
        remember(open?.id, state.index) {
            open?.let { buildLinkList(it, state.index) }
        }
    val hasLinks = links?.isEmpty == false
    LaunchedEffect(hasLinks) {
        if (!hasLinks) linksOpen = false
    }
    val navigation: @Composable () -> Unit = {
        FloatingNavigation(
            count = state.tabs.size,
            showHistory = open != null,
            showLinks = open != null,
            canGoBack = state.history.isNotEmpty(),
            canGoForward = state.forward.isNotEmpty(),
            canOpenLinks = hasLinks,
            onBack = viewModel::historyBack,
            onForward = viewModel::historyForward,
            onLinks = { if (hasLinks) linksOpen = true },
            onSearch = viewModel::openSearch,
            onNew = viewModel::newTab,
            onTabs = { tabsOpen = true },
        )
    }
    if (tabsOpen) {
        androidx.compose.material3.ModalBottomSheet(
            onDismissRequest = { tabsOpen = false },
            containerColor = FolioColors.Surface,
        ) {
            LazyColumn(contentPadding = PaddingValues(12.dp)) {
                items(state.tabs, key = { it.key }) { tab ->
                    val page = tab.page?.let(state.index::page)
                    val title = page?.title?.ifBlank { stringResource(R.string.untitled) }
                        ?: stringResource(R.string.action_new_tab)
                    val excerpt = viewModel.position(tab.key, tab.page)?.excerpt?.takeIf { it.isNotBlank() }
                        ?: page?.body?.lineSequence()?.firstOrNull { it.isNotBlank() }
                    val selected = tab.key == state.activeTab
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .background(if (selected) FolioColors.PrimaryContainer else FolioColors.Surface1),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f).selectable(selected = selected, role = Role.Tab) {
                            tabsOpen = false
                            viewModel.selectTab(tab.key)
                        }.padding(12.dp)) {
                            Text(title, fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (!excerpt.isNullOrBlank()) Text(excerpt, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.padding(top = 4.dp), color = FolioColors.OnSurfaceVariant,
                                style = MaterialTheme.typography.bodySmall)
                        }
                        IconAction(Icons.Outlined.Close, stringResource(R.string.close_tab, title)) {
                            if (state.tabs.size == 1) tabsOpen = false
                            viewModel.closeTab(tab.key)
                        }
                    }
                }
                item {
                    Box(Modifier.fillMaxWidth().padding(vertical = 4.dp), contentAlignment = Alignment.Center) {
                        Surface(shape = CircleShape, color = FolioColors.Surface2) {
                            IconAction(Icons.Outlined.Add, stringResource(R.string.action_new_tab), tint = FolioColors.Primary) {
                                tabsOpen = false
                                viewModel.newTab()
                            }
                        }
                    }
                }
            }
        }
    }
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
                onOpen = viewModel::openFromSearch,
                onCreate = viewModel::createSaving,
                onQueryChange = viewModel::setSearchQuery,
                onTabs = { tabsOpen = true },
            )
        state.sync ->
            SyncScreen(
                status = state.status,
                cached = state.cached,
                onBack = viewModel::closeSync,
                onRetry = viewModel::retry,
            )
        state.settings ->
            SettingsScreen(
                state = state,
                onBack = viewModel::closeSettings,
                onSelectDaily = viewModel::setDailyTemplate,
                onListContinuation = viewModel::setListContinuation,
                onSelectTextSize = viewModel::setTextSize,
                onAbout = viewModel::openAbout,
                onSync = viewModel::openSync,
            )
        open != null && !state.allPages ->
            key(state.activeTab, open.id) {
                val tabKey = state.activeTab
                val drawerState = rememberDrawerState(DrawerValue.Closed)
                val scope = rememberCoroutineScope()
                ModalNavigationDrawer(
                    drawerState = drawerState,
                    // The body is a text surface: an edge swipe here competes with
                    // selecting text at the left margin. Open it from the button.
                    gesturesEnabled = false,
                    drawerContent = {
                        FolioDrawer(
                            drawerState = drawerState,
                            homeSelected = false,
                            allPagesSelected = false,
                            onHome = viewModel::home,
                            onDaily = viewModel::openDaily,
                            onAllPages = viewModel::openAllPages,
                            onTemplates = { templatesOpen = true },
                            onSync = viewModel::openSync,
                            onSettings = viewModel::openSettings,
                        )
                    },
                ) {
                    EditorScreen(
                        navigation = navigation,
                        linksOpen = linksOpen,
                        links = links,
                        onLinksOpen = { if (hasLinks) linksOpen = true },
                        onLinksClose = { linksOpen = false },
                        initialPosition = viewModel.position(state.activeTab, open.id),
                        onPosition = { position -> tabKey?.let { viewModel.rememberPosition(it, open.id, position) } },
                        page = open,
                        index = state.index,
                        pages = state.pages,
                        status = state.status,
                        draft = state.draft ?: open.body,
                        editSession = state.editSession,
                        listContinuation = state.listContinuation,
                        textSize = state.textSize,
                        finishing = state.finishing,
                        saveFailed = state.saveFailed,
                        createFailed = state.createFailed,
                        externalChange = state.externalChange,
                        deletedRemotely = state.deletedRemotely,
                        deleteFailed = state.deleteFailed,
                        deleting = state.deleting,
                        onChange = viewModel::updateBody,
                        onEmbeddedEditor = viewModel::embeddedEditorChanged,
                        onSaveEmbedded = viewModel::saveEmbeddedBody,
                        onSaveEmbeddedTitle = viewModel::saveEmbeddedTitle,
                        onSaveEmbeddedAttribute = viewModel::saveEmbeddedAttribute,
                        onOpen = openLink,
                        onCreate = viewModel::createSaving,
                        onCreateLinked = { title -> viewModel.createSaving(title, openInNewTab = true) },
                        onRename = viewModel::rename,
                        onSetTemplate = viewModel::setTemplate,
                        onOpenDay = viewModel::openDay,
                        onSetAttribute = viewModel::setAttribute,
                        onReload = viewModel::reloadRemote,
                        onOverwrite = viewModel::overwriteLocal,
                        onDelete = viewModel::delete,
                        onRetry = viewModel::retry,
                        onDone = viewModel::done,
                        bodyReadOnly = state.finishing && !state.titleSaving,
                        cached = state.cached,
                        onMenu = { scope.launch { drawerState.open() } },
                    )
                }
            }
        state.allPages ->
            AllPagesScreen(
                state = state,
                onOpen = viewModel::openFromAllPages,
                onRetry = viewModel::retry,
                onSearch = viewModel::openSearch,
                onHome = viewModel::home,
                onDaily = viewModel::openDaily,
                onBack = viewModel::closeAllPages,
                onCreate = { createOpen = true },
                onTemplates = { templatesOpen = true },
                onSync = viewModel::openSync,
                onSettings = viewModel::openSettings,
            )
        else ->
            HomeScreen(
                navigation = navigation,
                state = state,
                onOpen = viewModel::open,
                onRetry = viewModel::retry,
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
                viewModel.createSaving(title)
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
    navigation: @Composable () -> Unit,
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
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
                homeSelected = true,
                allPagesSelected = false,
                onHome = {},
                onDaily = onDaily,
                onAllPages = onAllPages,
                onTemplates = onTemplates,
                onSync = onSync,
                onSettings = onSettings,
            )
        },
    ) {
        Box(Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
            Column(modifier = Modifier.fillMaxSize()) {
                TopBar(
                    title = stringResource(R.string.label_home),
                    status = state.status,
                    onMenu = { scope.launch { drawerState.open() } },
                )
                ConnectionLines(state, onRetry)
                DailyCard(onClick = onDaily)
                if (state.pages.isEmpty()) {
                    EmptyCreate(
                        ready = state.status == FolioViewModel.Status.Ready,
                        onCreate = onCreate,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    LazyColumn(
                        modifier = Modifier.weight(1f),
                        contentPadding = PaddingValues(bottom = 72.dp),
                    ) {
                        item {
                            HomeSectionHeader(
                                title = stringResource(R.string.label_recent),
                                action = stringResource(R.string.label_all).takeIf {
                                    state.pages.size > recent.size
                                },
                                onAction = onAllPages,
                            )
                        }
                        items(recent, key = { it.id }) { page -> PageRow(page, onOpen) }
                    }
                }
            }
            Box(Modifier.align(Alignment.BottomCenter)) { navigation() }
        }
    }
}

@Composable
private fun HomeSectionHeader(
    title: String,
    action: String?,
    onAction: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 26.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.8.sp,
            modifier = Modifier.semantics { heading() },
        )
        Spacer(Modifier.weight(1f))
        if (action != null) {
            Text(
                text = action,
                color = FolioColors.Primary,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .clickable(role = Role.Button, onClick = onAction)
                        .padding(horizontal = 12.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
private fun AllPagesScreen(
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSearch: () -> Unit,
    onHome: () -> Unit,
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
                homeSelected = false,
                allPagesSelected = true,
                onHome = onHome,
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
                MenuButton(onClick = { scope.launch { drawerState.open() } })
            }
            SortSelector(sort) { sort = it }
            ConnectionLines(state, onRetry)
            if (state.pages.isEmpty()) {
                EmptyCreate(
                    ready = state.status == FolioViewModel.Status.Ready,
                    onCreate = onCreate,
                    modifier = Modifier.weight(1f),
                )
            } else if (pages.isEmpty()) {
                Box(
                    modifier = Modifier.fillMaxWidth().weight(1f),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.label_no_orphans),
                        color = FolioColors.Outline,
                        fontSize = 13.sp,
                    )
                }
            } else {
                PageLazyList(
                    pages = pages,
                    sort = sort,
                    index = state.index,
                    onOpen = onOpen,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@Composable
private fun SortSelector(sort: AllPagesSort, onSort: (AllPagesSort) -> Unit) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 4.dp)
                .background(FolioColors.Surface2, RoundedCornerShape(999.dp))
                .padding(4.dp),
    ) {
        for (option in AllPagesSort.entries) {
            val selected = option == sort
            Box(
                modifier =
                    Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(999.dp))
                        .background(if (selected) FolioColors.PrimaryContainer else Color.Transparent)
                        .selectable(
                            selected = selected,
                            role = Role.RadioButton,
                        ) { onSort(option) }
                        .padding(vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(option.label),
                    color = if (selected) FolioColors.OnPrimaryContainer else FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun SyncScreen(
    status: FolioViewModel.Status,
    cached: Boolean,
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
                Text(statusText(status, cached), color = FolioColors.OnSurface, fontSize = 15.sp)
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
        MenuButton(onClick = onMenu)
    }
}

@Composable
private fun ConnectionLines(state: FolioViewModel.State, onRetry: () -> Unit) {
    when (state.status) {
        FolioViewModel.Status.Denied ->
            StatusLine(stringResource(R.string.state_denied), stringResource(R.string.action_retry), onRetry)
        FolioViewModel.Status.Failed ->
            StatusLine(
                stringResource(
                    if (state.cached) R.string.state_offline else R.string.state_unavailable,
                ),
                stringResource(R.string.action_retry),
                onRetry,
            )
        else -> Unit
    }
    if (state.externalChange) {
        StatusLine(stringResource(R.string.state_conflict_open_blocked))
    }
    if (state.saveFailed) {
        StatusLine(stringResource(R.string.state_save_failed))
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
    homeSelected: Boolean,
    allPagesSelected: Boolean,
    onHome: () -> Unit,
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
        DrawerItem(R.string.label_home, Icons.Outlined.Home, selected = homeSelected) { close(onHome) }
        DrawerItem(R.string.daily_today, Icons.Outlined.Today, selected = false) { close(onDaily) }
        DrawerItem(
            R.string.action_all_pages,
            Icons.Outlined.List,
            selected = allPagesSelected,
        ) { close(onAllPages) }
        DrawerItem(R.string.action_templates, Icons.Outlined.Description, selected = false) {
            close(onTemplates)
        }
        DrawerItem(R.string.action_sync, Icons.Outlined.Sync, selected = false) { close(onSync) }
        DrawerItem(R.string.action_settings, Icons.Outlined.Settings, selected = false) {
            close(onSettings)
        }
    }
}

@Composable
private fun DrawerItem(
    @StringRes label: Int,
    icon: ImageVector,
    selected: Boolean,
    onClick: () -> Unit,
) {
    NavigationDrawerItem(
        label = { Text(stringResource(label), fontSize = 15.sp) },
        icon = { Icon(icon, contentDescription = null, modifier = Modifier.size(20.dp)) },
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
private fun IconAction(
    icon: ImageVector,
    label: String,
    tint: Color = FolioColors.OnSurface,
    buttonSize: Dp = 48.dp,
    iconSize: Dp = 22.dp,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(buttonSize)
                .clip(CircleShape)
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(iconSize))
    }
}

@Composable
private fun FloatingNavigation(
    count: Int,
    showHistory: Boolean,
    showLinks: Boolean,
    canGoBack: Boolean,
    canGoForward: Boolean,
    canOpenLinks: Boolean,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onLinks: () -> Unit,
    onSearch: () -> Unit,
    onNew: () -> Unit,
    onTabs: () -> Unit,
) {
    Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
        Surface(shape = CircleShape, color = FolioColors.Surface2, shadowElevation = 4.dp) {
            Row(Modifier.padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                if (showHistory) {
                    IconAction(
                        icon = Icons.AutoMirrored.Outlined.ArrowBack,
                        label = stringResource(R.string.action_back),
                        tint = if (canGoBack) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canGoBack,
                        onClick = onBack,
                    )
                    IconAction(
                        icon = Icons.AutoMirrored.Outlined.ArrowForward,
                        label = stringResource(R.string.action_forward),
                        tint = if (canGoForward) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canGoForward,
                        onClick = onForward,
                    )
                }
                if (showLinks) {
                    IconAction(
                        icon = Icons.Outlined.Link,
                        label = stringResource(R.string.action_links),
                        tint = if (canOpenLinks) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canOpenLinks,
                        onClick = onLinks,
                    )
                }
                SearchButton(onSearch)
                IconAction(Icons.Outlined.Add, stringResource(R.string.action_new_tab), onClick = onNew)
                TabCountButton(count, onTabs)
            }
        }
    }
}

/**
 * One tab outline with the count inside, on the same transparent background as
 * the other navigation icons (the clarity of Firefox's tab counter). The shape
 * is drawn from Compose primitives; no external drawable is copied.
 */
@Composable
private fun TabCountButton(count: Int, onTabs: () -> Unit) {
    val label = stringResource(R.string.tab_count, count)
    Box(Modifier.size(48.dp).clip(CircleShape).clickable(role = Role.Button, onClick = onTabs)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) {
        Box(
            Modifier
                .size(width = 24.dp, height = 20.dp)
                .border(1.5.dp, FolioColors.OnSurface, RoundedCornerShape(5.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = count.toString(),
                color = FolioColors.OnSurface,
                fontSize =
                    when {
                        count < 10 -> 11.sp
                        count < 100 -> 9.5.sp
                        else -> 8.sp
                    },
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().offset(y = (-3.5).dp),
            )
        }
    }
}

@Composable
private fun SearchButton(onClick: () -> Unit) {
    IconAction(
        icon = Icons.Outlined.Search,
        label = stringResource(R.string.action_search),
        tint = FolioColors.OnSurfaceVariant,
        iconSize = 20.dp,
        onClick = onClick,
    )
}

@Composable
private fun SearchScreen(
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onQueryChange: (String) -> Unit,
    onTabs: () -> Unit,
) {
    val query = state.searchQuery
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (query.isEmpty() && (state.open != null || state.activeTab == null)) focus.requestFocus() }
    val results = remember(state.pages, query) { searchPages(state.pages, query) }
    val needsCreate = remember(state.pages, query) { searchNeedsCreate(state.pages, query) }
    val recent =
        remember(state.recentIds, state.index) {
            state.recentIds.mapNotNull(state.index::page).ifEmpty { state.pages.take(10) }.take(10)
        }
    val titleHits = remember(results) { results.filter { it.titleMatch } }
    val bodyHits = remember(results) { results.filterNot { it.titleMatch } }
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding().imePadding()) {
        if (state.externalChange) {
            StatusLine(stringResource(R.string.state_conflict_open_blocked))
        }
        if (state.saveFailed) {
            StatusLine(stringResource(R.string.state_save_failed))
        }
        if (state.createFailed) {
            StatusLine(stringResource(R.string.state_create_failed))
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().weight(1f),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            if (query.isBlank()) {
                if (recent.isNotEmpty()) item {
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
                if (titleHits.isNotEmpty()) {
                    item { SearchGroupHeader(R.string.search_group_pages) }
                    items(titleHits, key = { "t-" + it.page.id }) { hit ->
                        SearchRow(hit, query, onOpen)
                    }
                }
                if (bodyHits.isNotEmpty()) {
                    item { SearchGroupHeader(R.string.search_group_body) }
                    items(bodyHits, key = { "b-" + it.page.id }) { hit ->
                        SearchRow(hit, query, onOpen)
                    }
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 12.dp, top = 6.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Surface(
                color = FolioColors.Surface2,
                shape = RoundedCornerShape(26.dp),
                modifier = Modifier.weight(1f),
            ) {
                Row(
                    modifier = Modifier.padding(start = 14.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Outlined.Search,
                        contentDescription = null,
                        tint = FolioColors.Outline,
                        modifier = Modifier.size(18.dp),
                    )
                    BasicTextField(
                        value = query,
                        onValueChange = onQueryChange,
                        singleLine = true,
                        textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                        cursorBrush = SolidColor(FolioColors.Primary),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        modifier =
                            Modifier
                                .weight(1f)
                                .focusRequester(focus)
                                .padding(horizontal = 10.dp, vertical = 15.dp),
                        decorationBox = { inner ->
                            Box {
                                if (query.isEmpty()) {
                                    Text(
                                        text = stringResource(R.string.search_hint),
                                        color = FolioColors.Outline,
                                        fontSize = 15.sp,
                                    )
                                }
                                inner()
                            }
                        },
                    )
                    if (query.isNotEmpty()) {
                        IconAction(
                            icon = Icons.Outlined.Close,
                            label = stringResource(R.string.action_clear_search),
                            tint = FolioColors.Outline,
                            buttonSize = 40.dp,
                            iconSize = 18.dp,
                        ) { onQueryChange("") }
                    }
                }
            }
            if (state.activeTab != null && state.open == null) TabCountButton(state.tabs.size, onTabs)
        }
    }
}

@Composable
private fun SearchGroupHeader(@StringRes label: Int) {
    Text(
        text = stringResource(label),
        color = FolioColors.Outline,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .semantics { heading() }
            .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 2.dp),
    )
}

@Composable
private fun CreateNamedRow(title: String, onCreate: (String) -> Unit) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(16.dp))
                .clickable(role = Role.Button) { onCreate(title) }
                .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier =
                Modifier
                    .size(30.dp)
                    .background(FolioColors.Surface2, RoundedCornerShape(9.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.Add,
                contentDescription = null,
                tint = FolioColors.Primary,
                modifier = Modifier.size(18.dp),
            )
        }
        Text(
            text = stringResource(R.string.action_create_named, title),
            color = FolioColors.OnSurface,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 10.dp),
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
    IconAction(
        icon = Icons.Outlined.Menu,
        label = stringResource(R.string.action_menu),
        iconSize = 22.dp,
        onClick = onClick,
    )
}

@Composable
private fun EditorPageMenu(
    isTemplate: Boolean, finishing: Boolean, externalChange: Boolean,
    deleteEnabled: Boolean, canInsert: Boolean, onOpen: () -> Unit,
    canRename: Boolean, onRename: () -> Unit,
    onInsert: () -> Unit, onProperty: () -> Unit, onTemplate: () -> Unit, onDelete: () -> Unit,
) {
    var pageMenu by remember { mutableStateOf(false) }
    Box {
        PageMenuButton(onClick = {
            onOpen()
            pageMenu = true
        })
        DropdownMenu(expanded = pageMenu, onDismissRequest = { pageMenu = false }) {
            if (canRename) DropdownMenuItem(
                text = { Text(stringResource(R.string.action_rename_title)) },
                onClick = { pageMenu = false; onRename() },
            )
            ImageMenuItem(canInsert && !finishing && !externalChange) {
                pageMenu = false
                onInsert()
            }
            DropdownMenuItem(
                text = {
                    Text(
                        text = stringResource(R.string.action_add_property),
                        fontSize = 13.sp,
                    )
                },
                enabled = !finishing,
                onClick = {
                    pageMenu = false
                    onProperty()
                },
            )
            DropdownMenuItem(
                text = {
                    Text(
                        text =
                            stringResource(
                                if (isTemplate) {
                                    R.string.action_remove_template
                                } else {
                                    R.string.action_make_template
                                },
                            ),
                        fontSize = 13.sp,
                    )
                },
                enabled = !finishing && !externalChange,
                onClick = {
                    pageMenu = false
                    onTemplate()
                },
            )
            if (deleteEnabled) {
                HorizontalDivider()
                DropdownMenuItem(
                    text = {
                        Text(
                            text = stringResource(R.string.action_delete_page),
                            color = MaterialTheme.colorScheme.error,
                            fontSize = 13.sp,
                        )
                    },
                    enabled = !finishing,
                    onClick = {
                        pageMenu = false
                        onDelete()
                    },
                )
            }
        }
    }
}

@Composable
private fun PageMenuButton(onClick: () -> Unit) {
    IconAction(
        icon = Icons.Outlined.MoreVert,
        label = stringResource(R.string.action_page_menu),
        tint = FolioColors.OnSurfaceVariant,
        iconSize = 22.dp,
        onClick = onClick,
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun PageLazyList(
    pages: List<Page>,
    sort: AllPagesSort,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    modifier: Modifier = Modifier.fillMaxSize(),
) {
    val listState = rememberLazyListState()
    LazyColumn(
        state = listState,
        modifier = modifier,
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        if (sort == AllPagesSort.Updated) {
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
            items(pages, key = { it.id }) { page ->
                val trailing =
                    if (sort == AllPagesSort.Links) {
                        stringResource(
                            R.string.count_links,
                            index.linksOf(page.id).size + index.backlinks(page.id).size,
                        )
                    } else {
                        null
                    }
                PageRow(page, onOpen, trailing = trailing)
            }
        }
    }
}

@Composable
private fun statusText(status: FolioViewModel.Status, cached: Boolean = false): String =
    when (status) {
        FolioViewModel.Status.Ready -> stringResource(R.string.status_ready)
        FolioViewModel.Status.Connecting -> stringResource(R.string.state_connecting)
        FolioViewModel.Status.AwaitingApproval -> stringResource(R.string.state_awaiting_approval)
        FolioViewModel.Status.Denied -> stringResource(R.string.state_denied)
        FolioViewModel.Status.Failed ->
            stringResource(if (cached) R.string.state_offline else R.string.state_unavailable)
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
private fun PageRow(page: Page, onOpen: (String) -> Unit, trailing: String? = null) {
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
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (page.isTemplate) Tag(stringResource(R.string.label_template))
            val detail = trailing ?: shortDateLabel(page.updatedAt)
            if (detail.isNotEmpty()) {
                Text(
                    text = detail,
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
    IconAction(
        icon = Icons.AutoMirrored.Outlined.ArrowBack,
        label = stringResource(R.string.action_back),
        onClick = onBack,
    )
}

@Composable
private fun CodeEditor(
    value: TextFieldValue,
    language: String,
    onValueChange: (TextFieldValue) -> Unit,
    onKeyEvent: (KeyEvent) -> Boolean,
    readOnly: Boolean,
    modifier: Modifier,
    onVisibleLine: (String?) -> Unit,
    onDelete: (() -> Unit)?,
) {
    val context = LocalContext.current
    var focused by remember { mutableStateOf(false) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val lineNumbers =
        remember(value.text) {
            val lines = value.text.split('\n')
            val last = lines.indexOfLast { it.isNotEmpty() }
            var offset = 0
            var codeLine = 0
            buildList {
                lines.forEachIndexed { index, line ->
                    val fence = (index == 0 && isFenceLine(line)) ||
                        (index == last && index > 0 && org.harmion.folio.core.closesCodeFence(lines.first(), line))
                    if (index <= last && !fence) {
                        add(offset to (++codeLine).toString())
                    }
                    offset += line.length + 1
                }
            }
        }
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(FolioColors.Surface1)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp)),
    ) {
        CodeHeader(
            language = language,
            onCopy = { copyCode(context, codeFenceBody(value.text)) },
            onDelete = onDelete,
        )
        HorizontalDivider(color = FolioColors.OutlineVariant)
        val display = remember(value.text, focused) { codeDisplayRange(value.text, hideFences = !focused) }
        val measured = layout?.takeIf { it.layoutInput.text.text == value.text.substring(display) }
        fun displayed(offset: Int) = (offset - display.first).coerceIn(0, display.last + 1 - display.first)
        Row(
            Modifier.fillMaxWidth().padding(vertical = 4.dp).drawBehind {
                val codeLayout = measured ?: return@drawBehind
                lineNumbers.forEachIndexed { index, (offset, _) ->
                    if (index % 2 == 0) return@forEachIndexed
                    val end = value.text.indexOf('\n', offset).let { if (it < 0) value.text.length else it }
                    val top = codeLayout.getLineTop(codeLayout.getLineForOffset(displayed(offset)))
                    val bottom = codeLayout.getLineBottom(codeLayout.getLineForOffset(displayed(end)))
                    drawRect(
                        color = FolioColors.Surface2.copy(alpha = 0.45f),
                        topLeft = Offset(0f, top),
                        size = Size(size.width, bottom - top),
                    )
                }
            }.padding(end = 12.dp),
        ) {
            Box(Modifier.padding(start = 10.dp, end = 4.dp).width(28.dp)) {
                if (measured != null) for ((offset, number) in lineNumbers) {
                    val top = measured.getLineTop(measured.getLineForOffset(displayed(offset)))
                    Text(
                        text = number,
                        color = FolioColors.Outline,
                        fontSize = 11.sp,
                        lineHeight = 20.sp,
                        style = TextStyle(lineHeightStyle = editorLineHeightStyle),
                        fontFamily = FontFamily.Monospace,
                        textAlign = TextAlign.End,
                        modifier = Modifier.fillMaxWidth().offset { IntOffset(0, top.toInt()) },
                    )
                }
            }
            BasicTextField(
                value = value,
                onValueChange = onValueChange,
                readOnly = readOnly,
                modifier = modifier.weight(1f).padding(start = 4.dp).reportVisibleLine(layout, onVisibleLine)
                    .onFocusChanged { focused = it.isFocused }
                    .onPreviewKeyEvent(onKeyEvent),
                textStyle = TextStyle(
                    color = FolioColors.CodeText,
                    fontSize = 12.sp,
                    lineHeight = 20.sp,
                    lineHeightStyle = editorLineHeightStyle,
                    fontFamily = FontFamily.Monospace,
                ),
                cursorBrush = SolidColor(FolioColors.Primary),
                visualTransformation = remember(language, focused) { CodeStyle(language, hideFences = !focused) },
                onTextLayout = { layout = it },
            )
        }
    }
}


@Composable
internal fun EditorScreen(
    page: Page,
    index: LinkIndex,
    pages: List<Page>,
    status: FolioViewModel.Status,
    draft: String,
    editSession: Int,
    listContinuation: Boolean,
    textSize: BodyTextSize,
    codeLanguage: String? = null,
    editDepthRemaining: Int = 2,
    finishing: Boolean,
    saveFailed: Boolean,
    createFailed: Boolean = false,
    externalChange: Boolean,
    deletedRemotely: Boolean,
    deleteFailed: Boolean,
    deleting: Boolean,
    deleteEnabled: Boolean = true,
    onChange: (String) -> Unit,
    onEmbeddedEditor: (Boolean) -> Unit = {},
    onSaveEmbedded: suspend (Page, String) -> Page?,
    onSaveEmbeddedTitle: suspend (Page, String) -> Page?,
    onSaveEmbeddedAttribute: suspend (Page, String, String, String?) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onCreateLinked: (String) -> Unit = onCreate,
    onRename: (String) -> Unit,
    onSetTemplate: (Boolean) -> Unit,
    onOpenDay: (Long) -> Unit,
    onSetAttribute: (String, String, String?) -> Unit,
    onReload: () -> Unit,
    onOverwrite: () -> Unit,
    onDelete: () -> Unit,
    onRetry: () -> Unit,
    onDone: () -> Unit,
    onMenu: (() -> Unit)? = null,
    cached: Boolean = false,
    bodyReadOnly: Boolean = finishing,
    navigation: (@Composable () -> Unit)? = null,
    linksOpen: Boolean = false,
    links: LinkList? = null,
    onLinksOpen: () -> Unit = {},
    onLinksClose: () -> Unit = {},
    initialPosition: FolioViewModel.ReadingPosition? = null,
    onPosition: (FolioViewModel.ReadingPosition) -> Unit = {},
) {
    var baseBody by remember(editSession) { mutableStateOf(draft) }
    var segments by remember(editSession) {
        mutableStateOf<List<EditorSegment>>(
            runCatching { FolioDocuments.parse(baseBody) }.getOrNull()
                ?.let { editorSegments(it, baseBody) }
                ?: listOf(TextSegment(0, baseBody.length)),
        )
    }
    val texts = remember(editSession) {
        initialTexts(segments, baseBody).also { values ->
            initialPosition?.let { pos ->
                values.getOrNull(pos.segment)?.let { value ->
                    values[pos.segment] = value.copy(selection = TextRange(
                        pos.start.coerceIn(0, value.text.length), pos.end.coerceIn(0, value.text.length)))
                }
            }
        }
    }
    var codeText by remember(editSession) { mutableStateOf(TextFieldValue(draft)) }
    // The ViewModel retains the current draft across configuration changes.
    // Reparse it to restore the table's absolute cell spans.
    val tableTargetSaver = Saver<Pair<Block.Table, String>?, Int>(
        save = { target -> target?.first?.range?.start },
        restore = { start ->
            runCatching { FolioDocuments.parse(draft) }.getOrNull()?.blocks
                ?.filterIsInstance<Block.Table>()?.firstOrNull { it.range.start == start }
                ?.let { it to draft }
        },
    )
    var editingTable by rememberSaveable(page.id, editSession, stateSaver = tableTargetSaver) {
        mutableStateOf<Pair<Block.Table, String>?>(null)
    }
    var editingEmbed by remember(editSession) { mutableStateOf<EmbeddedEdit?>(null) }
    var tableError by remember { mutableStateOf(false) }
    val host = remember(page, baseBody) { page.copy(body = baseBody) }
    val linkList = links ?: remember(page.id, index) { buildLinkList(page, index) }
    var renameOpen by remember(page.id) { mutableStateOf(false) }
    var deleteOpen by remember(page.id) { mutableStateOf(false) }
    var resolveFailed by remember(page.id) { mutableStateOf(false) }
    val context = LocalContext.current
    val initialText = segments.indexOfLast { it is TextSegment }
    var focusedSegment by remember(editSession) { mutableIntStateOf(initialPosition?.segment?.takeIf { it in segments.indices } ?: maxOf(initialText, 0)) }
    var propertyEdit by remember { mutableStateOf<PageAttribute?>(null) }
    var propertyAdd by remember { mutableStateOf(false) }
    val history = remember(editSession) { EditorHistory() }
    var canUndo by remember(editSession) { mutableStateOf(false) }
    var canRedo by remember(editSession) { mutableStateOf(false) }
    val foldedSegments = remember(editSession) { mutableStateMapOf<Int, Set<Int>>() }
    val historyFocus = remember { FocusRequester() }
    var historyFocusSegment by remember { mutableIntStateOf(-1) }
    var historyFocusTick by remember { mutableIntStateOf(0) }
    val codeFocus = remember { FocusRequester() }
    var editingCodeSegment by remember(editSession) { mutableIntStateOf(-1) }
    var codeFocusTick by remember { mutableIntStateOf(0) }
    var reparseTick by remember(editSession) { mutableIntStateOf(0) }
    val bodyScroll = rememberScrollState(initialPosition?.scroll ?: 0)
    val visibleLines = remember(editSession, segments) { mutableStateMapOf<Pair<Int, Int>, String>() }
    fun recordVisible(segment: Int, row: Int, excerpt: String?) {
        val key = segment to row
        if (excerpt.isNullOrBlank()) visibleLines.remove(key) else visibleLines[key] = excerpt.takeExcerptPrefix()
    }
    LaunchedEffect(editSession, segments) {
        androidx.compose.runtime.snapshotFlow {
            val value = texts.getOrNull(focusedSegment)
            val selection = value?.selection ?: TextRange.Zero
            FolioViewModel.ReadingPosition(bodyScroll.value, focusedSegment, selection.start, selection.end,
                visibleLines.keys.minWithOrNull(compareBy({ it.first }, { it.second }))?.let(visibleLines::get).orEmpty())
        }.collect { onPosition(it) }
    }
    val editorScope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val bottomFocus = remember { FocusRequester() }
    val lastText = segments.indexOfLast { it is TextSegment }
    var bodyHasFocus by remember(editSession) { mutableStateOf(false) }
    val density = LocalDensity.current
    val imeOpen = WindowInsets.ime.getBottom(density) > 0
    val canRenameTitle = dailyDate(page) == null && !finishing && !externalChange
    val titleHeightPx = with(density) { (2.dp + 33.sp.toDp()).toPx() }
    val titleScrolledOff by
        remember(titleHeightPx) {
            derivedStateOf { bodyScroll.value >= titleHeightPx }
        }

    fun startRenaming() {
        if (!canRenameTitle || renameOpen) return
        editorScope.launch {
            bodyScroll.scrollTo(0)
            renameOpen = true
        }
    }

    fun focusBodyEnd() {
        if (!bodyReadOnly) {
            if (codeLanguage != null) {
                codeText = codeText.copy(selection = TextRange(codeText.text.length))
            } else if (lastText >= 0) {
                val value = texts[lastText]
                texts[lastText] = value.copy(selection = TextRange(value.text.length))
            }
            if (codeLanguage != null || lastText >= 0) {
                bottomFocus.requestFocus()
                keyboard?.show()
            }
        }
    }

    fun currentTexts(): List<String> = texts.map { it.text }
    fun currentBody(): String = assembleBody(baseBody, segments, currentTexts())
    fun snapshotAt(segment: Int = focusedSegment): EditorSnapshot {
        val body = currentBody()
        val safe = segment.coerceIn(0, (texts.size - 1).coerceAtLeast(0))
        val start =
            if (texts.isEmpty()) {
                0
            } else {
                editorSegmentStart(baseBody, segments, currentTexts(), safe).coerceAtLeast(0)
            }
        val local = texts.getOrNull(safe)?.selection?.start ?: 0
        return EditorSnapshot(body, start + local)
    }
    fun refreshHistoryFlags() {
        canUndo = history.canUndo
        canRedo = history.canRedo
    }
    fun recordHistory(segment: Int = focusedSegment, coalesce: Boolean = true) {
        history.record(snapshotAt(segment), coalesce = coalesce)
        refreshHistoryFlags()
    }
    fun applyHistorySnapshot(snapshot: EditorSnapshot) {
        val newBody = snapshot.body
        val document = runCatching { FolioDocuments.parse(newBody) }.getOrNull()
        val newSegments =
            document?.let { editorSegments(it, newBody) }
                ?: listOf(TextSegment(0, newBody.length))
        val fresh = initialTexts(newSegments, newBody)
        val target = textSegmentIndexForOffset(newSegments, snapshot.selection)
        if (target != null) {
            val segment = newSegments[target]
            val local =
                (snapshot.selection - segment.start)
                    .coerceIn(0, fresh[target].text.length)
            fresh[target] = fresh[target].copy(selection = TextRange(local), composition = null)
        }
        baseBody = newBody
        segments = newSegments
        texts.clear()
        texts.addAll(fresh)
        foldedSegments.clear()
        editingTable = null
        tableError = false
        if (target != null) {
            focusedSegment = target
            if (newSegments[target] is CodeSegment) {
                editingCodeSegment = target
                codeFocusTick++
            } else {
                editingCodeSegment = -1
                historyFocusSegment = target
                historyFocusTick++
            }
        }
        onChange(newBody)
    }
    val pickImage = rememberImagePicker(page.id, { snapshotAt().selection }) { id, position ->
        val body = currentBody()
        val offset = position.coerceIn(0, body.length)
        val prefix = if (offset > 0 && body[offset - 1] != '\n') "\n" else ""
        val inserted = "${prefix}![[id:$id]]\n"
        recordHistory(coalesce = false)
        applyHistorySnapshot(EditorSnapshot(body.replaceRange(offset, offset, inserted), offset + inserted.length))
    }

    fun undoEdit() {
        val previous = history.undo(snapshotAt()) ?: return
        applyHistorySnapshot(previous)
        refreshHistoryFlags()
    }
    fun redoEdit() {
        val next = history.redo(snapshotAt()) ?: return
        applyHistorySnapshot(next)
        refreshHistoryFlags()
    }
    LaunchedEffect(historyFocusTick) {
        if (historyFocusSegment >= 0) historyFocus.requestFocus()
    }
    LaunchedEffect(codeFocusTick) {
        if (codeFocusTick > 0 && editingCodeSegment >= 0) codeFocus.requestFocus()
    }
    val focusedValue =
        (segments.getOrNull(focusedSegment) as? TextSegment)
            ?.let { texts.getOrNull(focusedSegment) }
    val focusedText = focusedValue?.text.orEmpty()
    val focusedItem = focusedValue?.let { outlineItemAt(it.text, it.selection.min) }
    val focusedFolds = foldedSegments[focusedSegment].orEmpty()
    val focusedFolded = focusedItem != null && focusedItem.start in focusedFolds
    val canFold = focusedItem != null && outlineHasChildren(focusedText, focusedItem)
    val canMoveUp =
        focusedValue != null &&
            canMoveOutlineItem(focusedText, focusedValue.selection, up = true)
    val canMoveDown =
        focusedValue != null &&
            canMoveOutlineItem(focusedText, focusedValue.selection, up = false)

    fun reconcileFolds(segmentIndex: Int, value: TextFieldValue) {
        val current = foldedSegments[segmentIndex].orEmpty()
        val retained = retainFolds(value.text, current)
        val cursorLine = lineIndexOf(value.text, value.selection.min)
        val unfolded =
            retained.filterNot {
                hiddenLineIndices(value.text, setOf(it)).contains(cursorLine)
            }.toSet()
        if (unfolded != current) foldedSegments[segmentIndex] = unfolded
    }

    fun applyTextChange(
        segmentIndex: Int,
        next: TextFieldValue,
        coalesce: Boolean = true,
    ) {
        val old = texts.getOrNull(segmentIndex) ?: return
        if (next.text == old.text) {
            texts[segmentIndex] = next
            reconcileFolds(segmentIndex, next)
            if (old.composition != null && next.composition == null) reparseTick++
            return
        }
        recordHistory(segmentIndex, coalesce)
        texts[segmentIndex] = next
        reconcileFolds(segmentIndex, next)
        tableError = false
        onChange(assembleBody(baseBody, segments, currentTexts()))
        reparseTick++
    }

    /**
     * Re-reads the block structure after the writer pauses. A newly typed code
     * fence, table or `![[...]]` line becomes a widget without closing the page,
     * and the caret stays on the same character. Nothing is reparsed while the
     * IME is composing or while the shape is unchanged.
     */
    fun reparseNow() {
        if (finishing || externalChange) return
        if (editingTable != null ||
            editingEmbed != null ||
            renameOpen ||
            deleteOpen ||
            propertyEdit != null ||
            propertyAdd
        ) {
            return
        }
        val value = texts.getOrNull(focusedSegment) ?: return
        if (value.composition != null) return
        val layout = layoutEditor(baseBody, segments, currentTexts())
        val body = layout.body
        val document = runCatching { FolioDocuments.parse(body) }.getOrNull() ?: return
        val nextSegments = editorSegments(document, body)
        if (segments.size == nextSegments.size &&
            segments.indices.all { index ->
                val segment = segments[index]
                val next = nextSegments[index]
                val start = layout.segmentStarts[index]
                val length =
                    if (segment is WidgetSegment) segment.end - segment.start else texts[index].text.length
                segment::class == next::class && start == next.start && start + length == next.end &&
                    (segment !is CodeSegment || next !is CodeSegment || segment.block.language == next.block.language)
            }
        ) {
            return
        }
        val offset = layout.segmentStarts[focusedSegment] + value.selection.min
        val fresh = initialTexts(nextSegments, body)
        val target = textSegmentIndexForOffset(nextSegments, offset)
        if (target != null) {
            val segment = nextSegments[target]
            val local = (offset - segment.start).coerceIn(0, fresh[target].text.length)
            fresh[target] = fresh[target].copy(selection = TextRange(local), composition = null)
        }
        val previousFolds = foldedSegments.toMap()
        baseBody = body
        segments = nextSegments
        texts.clear()
        texts.addAll(fresh)
        foldedSegments.clear()
        for ((index, starts) in previousFolds) {
            val text = fresh.getOrNull(index)?.text ?: continue
            val retained = retainFolds(text, starts)
            if (retained.isNotEmpty()) foldedSegments[index] = retained
        }
        tableError = false
        if (target != null) {
            focusedSegment = target
            if (nextSegments[target] is CodeSegment) {
                editingCodeSegment = target
                if (bodyHasFocus) codeFocusTick++
            } else {
                editingCodeSegment = -1
                historyFocusSegment = target
                if (bodyHasFocus) historyFocusTick++
            }
        }
    }

    LaunchedEffect(reparseTick) {
        if (reparseTick > 0) {
            kotlinx.coroutines.delay(250)
            reparseNow()
        }
    }

    fun removeBlock(segmentIndex: Int) {
        val segment = segments.getOrNull(segmentIndex) ?: return
        val layout = layoutEditor(baseBody, segments, currentTexts())
        val body = layout.body
        val start = layout.segmentStarts[segmentIndex]
        if (start < 0) return
        val length = when (segment) {
            is WidgetSegment -> segment.end - segment.start
            is CodeSegment -> texts[segmentIndex].text.length
            else -> return
        }
        val range =
            if (segment is WidgetSegment && segment.block is Block.Embed.Page && body.startsWith("![[", start)) {
                start..start
            } else {
                embedRemovalRange(body, start, length) ?: return
            }
        val newBody = body.removeRange(range.first, range.last + 1)
        recordHistory(focusedSegment, coalesce = false)
        applyHistorySnapshot(EditorSnapshot(newBody, range.first))
    }

    fun moveFocused(up: Boolean) {
        val value = texts.getOrNull(focusedSegment) ?: return
        val moved = moveOutlineItem(value.text, value.selection, up) ?: return
        recordHistory(focusedSegment, coalesce = false)
        texts[focusedSegment] = moved
        foldedSegments[focusedSegment] = emptySet()
        tableError = false
        onChange(assembleBody(baseBody, segments, currentTexts()))
    }

    fun toggleFocusedFold() {
        val value = texts.getOrNull(focusedSegment) ?: return
        val item = outlineItemAt(value.text, value.selection.min) ?: return
        if (!outlineHasChildren(value.text, item)) return
        foldedSegments[focusedSegment] =
            toggleFold(value.text, foldedSegments[focusedSegment].orEmpty(), item.start)
    }

    fun handleEditorKey(segmentIndex: Int, event: KeyEvent): Boolean {
        if (event.type != KeyEventType.KeyDown) return false
        if (finishing) return false
        if (event.isCtrlPressed && event.key == Key.Z) {
            if (event.isShiftPressed) redoEdit() else undoEdit()
            return true
        }
        if (event.isCtrlPressed && event.key == Key.Y) {
            redoEdit()
            return true
        }
        if (event.isAltPressed && event.key == Key.DirectionUp) {
            moveFocused(up = true)
            return true
        }
        if (event.isAltPressed && event.key == Key.DirectionDown) {
            moveFocused(up = false)
            return true
        }
        val value = texts.getOrNull(segmentIndex) ?: return false
        return when {
            event.key == Key.MoveHome &&
                !event.isShiftPressed &&
                !event.isCtrlPressed -> {
                val cursor = value.selection.min
                val from = cursor - 1
                val newline =
                    if (from < 0) -1 else value.text.lastIndexOf('\n', from)
                val lineStart = newline + 1
                if (value.selection != TextRange(lineStart)) {
                    val updated =
                        value.copy(selection = TextRange(lineStart), composition = null)
                    texts[segmentIndex] = updated
                    reconcileFolds(segmentIndex, updated)
                }
                true
            }
            event.key == Key.Tab -> {
                applyTextChange(
                    segmentIndex,
                    indentSelection(value.text, value.selection, indent = !event.isShiftPressed),
                    coalesce = false,
                )
                true
            }
            event.key == Key.Backspace -> {
                val result = backspaceOutdent(value.text, value.selection)
                if (result != null) {
                    applyTextChange(segmentIndex, result, coalesce = false)
                    true
                } else {
                    false
                }
            }
            else -> false
        }
    }
    val notice =
        when {
            deleting -> stringResource(R.string.state_deleting)
            finishing -> stringResource(R.string.state_saving)
            deletedRemotely -> stringResource(R.string.state_deleted_remotely)
            saveFailed -> stringResource(R.string.state_save_failed)
            deleteFailed -> stringResource(R.string.state_delete_failed)
            createFailed -> stringResource(R.string.state_create_failed)
            tableError -> stringResource(R.string.state_table_stale)
            else -> null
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
            BackButton {
                if (renameOpen) {
                    focusManager.clearFocus()
                    renameOpen = false
                    keyboard?.hide()
                } else {
                    onDone()
                }
            }
            if (onMenu != null) {
                MenuButton(onClick = {
                    focusManager.clearFocus()
                    keyboard?.hide()
                    onMenu()
                })
            }
            if (titleScrolledOff) {
                Text(
                    text = page.title.ifEmpty { stringResource(R.string.untitled) },
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier =
                        Modifier
                            .weight(1f)
                            .padding(start = 8.dp)
                            .then(
                                if (canRenameTitle) {
                                    Modifier.clickable(
                                        role = Role.Button,
                                        onClickLabel = stringResource(R.string.action_rename_title),
                                    ) { startRenaming() }
                                } else {
                                    Modifier
                                },
                            ),
                )
            } else {
                Spacer(Modifier.weight(1f))
            }
            StatusDot(status)
            if (dailyDate(page) != null) {
                IconAction(
                    icon = Icons.Outlined.ChevronLeft,
                    label = stringResource(R.string.action_prev_day),
                    tint = FolioColors.OnSurfaceVariant,
                    buttonSize = 40.dp,
                    iconSize = 20.dp,
                    onClick = { onOpenDay(-1) },
                )
                IconAction(
                    icon = Icons.Outlined.ChevronRight,
                    label = stringResource(R.string.action_next_day),
                    tint = FolioColors.OnSurfaceVariant,
                    buttonSize = 40.dp,
                    iconSize = 20.dp,
                    onClick = { onOpenDay(1) },
                )
            }
            EditorPageMenu(
                isTemplate = page.isTemplate, finishing = finishing, externalChange = externalChange,
                deleteEnabled = deleteEnabled, canInsert = pickImage != null && focusedValue != null,
                onOpen = { focusManager.clearFocus(); keyboard?.hide() },
                canRename = canRenameTitle, onRename = ::startRenaming,
                onInsert = { pickImage?.invoke() },
                onProperty = { propertyEdit = null; propertyAdd = true },
                onTemplate = { onSetTemplate(!page.isTemplate) },
                onDelete = { deleteOpen = true },
            )
        }
        if (notice != null) {
            Text(
                text = notice,
                color =
                    if (saveFailed || deletedRemotely || createFailed) {
                        MaterialTheme.colorScheme.error
                    } else {
                        FolioColors.OnSurfaceVariant
                    },
                fontSize = 12.sp,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 4.dp),
            )
        }
        if (page.conflicts.isNotEmpty() || page.deletedConflict) {
            ConflictBanner(
                fields = page.conflicts,
                deletion = page.deletedConflict,
                failed = resolveFailed,
                onResolve = { resolveFailed = !NodeConflicts.open(context, page.id) },
            )
        }
        if (status == FolioViewModel.Status.Failed || status == FolioViewModel.Status.Denied) {
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .background(FolioColors.Surface1)
                        .padding(start = 20.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = statusText(status, cached),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(R.string.action_retry),
                    color = FolioColors.Primary,
                    fontSize = 12.sp,
                    modifier =
                        Modifier
                            .clickable(role = Role.Button, onClick = onRetry)
                            .padding(horizontal = 8.dp, vertical = 8.dp),
                )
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
        BoxWithConstraints(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .pointerInput(linkList.isEmpty, imeOpen) {
                    val distanceThreshold = LINK_PULL_DISTANCE.toPx()
                    val velocityThreshold = LINK_PULL_VELOCITY.toPx()
                    awaitEachGesture {
                        val down =
                            awaitFirstDown(
                                requireUnconsumed = false,
                                pass = PointerEventPass.Initial,
                            )
                        if (linkList.isEmpty || imeOpen || bodyScroll.value < bodyScroll.maxValue) {
                            return@awaitEachGesture
                        }
                        val samples = ArrayDeque<Pair<Long, Float>>()
                        samples.addLast(down.uptimeMillis to down.position.y)
                        var distance = 0f
                        while (true) {
                            val event = awaitPointerEvent(PointerEventPass.Initial)
                            val change = event.changes.firstOrNull { it.id == down.id } ?: break
                            distance = maxOf(distance, down.position.y - change.position.y)
                            val now = change.uptimeMillis
                            samples.addLast(now to change.position.y)
                            while (samples.size > 2 && now - samples.first().first > 120L) {
                                samples.removeFirst()
                            }
                            if (!change.pressed) {
                                val first = samples.first()
                                val last = samples.last()
                                val elapsed = (last.first - first.first).coerceAtLeast(1L)
                                val velocity = (first.second - last.second) / (elapsed / 1000f)
                                if (
                                    shouldOpenLinks(
                                        atBottom = bodyScroll.value >= bodyScroll.maxValue,
                                        keyboardOpen = imeOpen,
                                        hasLinks = !linkList.isEmpty,
                                        distance = distance,
                                        velocity = velocity,
                                        distanceThreshold = distanceThreshold,
                                        velocityThreshold = velocityThreshold,
                                    )
                                ) {
                                    onLinksOpen()
                                }
                                break
                            }
                        }
                    }
                },
        ) {
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .verticalScroll(bodyScroll)
                    .heightIn(min = maxHeight)
                    .padding(vertical = 8.dp),
        ) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp)) {
            PageHeader(
                page = page,
                onTitleClick = if (canRenameTitle) ::startRenaming else null,
                titleEditor = if (renameOpen) {
                    {
                        InlineTitleEditor(
                            current = page.title,
                            existingTitles = pages.filter { it.id != page.id }.map { it.title },
                            onRename = {
                                renameOpen = false
                                onRename(it)
                            },
                            onDismiss = { renameOpen = false },
                        )
                    }
                } else {
                    null
                },
            )
            PropertiesSection(
                page = page,
                onEdit = { propertyEdit = it },
                onAdd = {
                    propertyEdit = null
                    propertyAdd = true
                },
            )
            Spacer(Modifier.height(6.dp))
            if (codeLanguage != null) {
                BasicTextField(
                    value = codeText,
                    onValueChange = {
                        codeText = it
                        onChange(it.text)
                    },
                    readOnly = bodyReadOnly,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp).focusRequester(bottomFocus),
                    textStyle =
                        TextStyle(
                            color = FolioColors.CodeText,
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp,
                            lineHeight = 20.sp,
                        ),
                    cursorBrush = SolidColor(FolioColors.Primary),
                    visualTransformation = remember(codeLanguage) { CodeStyle(codeLanguage) },
                )
            } else {
            segments.forEachIndexed { segmentIndex, segment ->
                when (segment) {
                    is TextSegment -> {
                        val modifier =
                            Modifier
                                .then(if (segmentIndex == lastText) Modifier.focusRequester(bottomFocus) else Modifier)
                                .then(
                                    if (segmentIndex == historyFocusSegment &&
                                        historyFocusTick > 0
                                    ) {
                                        Modifier.focusRequester(historyFocus)
                                    } else {
                                        Modifier
                                    },
                                )
                                .onFocusChanged { state ->
                                    if (state.isFocused || focusedSegment == segmentIndex) {
                                        bodyHasFocus = state.isFocused
                                    }
                                    if (state.isFocused) {
                                        focusedSegment = segmentIndex
                                        editingCodeSegment = -1
                                    }
                                }
                        EditorTextRun(
                            index = index,
                            value = texts[segmentIndex],
                            segmentIndex = segmentIndex,
                            textSize = textSize,
                            readOnly = bodyReadOnly,
                            foldedStarts = foldedSegments[segmentIndex].orEmpty(),
                            onValueChange = { value ->
                                val continued =
                                    if (listContinuation) {
                                        continueList(texts[segmentIndex].text, value)
                                    } else {
                                        null
                                    }
                                applyTextChange(segmentIndex, continued ?: value)
                            },
                            onVisibleLine = { recordVisible(segmentIndex, 0, it) },
                            onToggleFold = { lineStart ->
                                foldedSegments[segmentIndex] =
                                    toggleFold(
                                        texts[segmentIndex].text,
                                        foldedSegments[segmentIndex].orEmpty(),
                                        lineStart,
                                    )
                            },
                            onOpenLink = { target ->
                                val id = index.resolve(target) ?: canonicalContentId(target)
                                if (id != null) {
                                    if (id != page.id) onOpen(id)
                                } else {
                                    val title = target.substringBefore('#').trim()
                                    if (title.isNotEmpty() && !title.startsWith("id:") && index.titleCount(title) == 0) {
                                        onCreate(title)
                                    }
                                }
                            },
                            onKeyEvent = { event -> handleEditorKey(segmentIndex, event) },
                            modifier = modifier,
                        )
                    }
                    is CodeSegment ->
                        CodeEditor(
                            onVisibleLine = { recordVisible(segmentIndex, 0, it) },
                            value = texts[segmentIndex],
                            language = segment.block.language,
                            onValueChange = { applyTextChange(segmentIndex, it) },
                            onKeyEvent = { handleEditorKey(segmentIndex, it) },
                            readOnly = bodyReadOnly,
                            modifier = Modifier
                                .then(if (editingCodeSegment == segmentIndex) Modifier.focusRequester(codeFocus) else Modifier)
                                .onFocusChanged {
                                    if (it.isFocused || focusedSegment == segmentIndex) {
                                        bodyHasFocus = it.isFocused
                                    }
                                    if (it.isFocused) focusedSegment = segmentIndex
                                },
                            onDelete = if (finishing || externalChange) null else { { removeBlock(segmentIndex) } },
                        )
                    is WidgetSegment ->
                        when (val block = segment.block) {
                            is Block.Table -> {
                                TableWidget(
                                    onVisibleRow = { row, excerpt -> recordVisible(segmentIndex, row, excerpt) },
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
                                                    runCatching { FolioDocuments.parse(current) }
                                                        .getOrNull()
                                                val table =
                                                    currentDocument?.blocks
                                                        ?.filterIsInstance<Block.Table>()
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
                            is Block.Embed ->
                                EmbedWidget(
                                    embed = block,
                                    host = host,
                                    index = index,
                                    onOpen = onOpen,
                                    depth = 0,
                                    path = setOf(host.id),
                                    interactive = true,
                                    onRemove =
                                        if (finishing || externalChange) {
                                            null
                                        } else {
                                            { removeBlock(segmentIndex) }
                                        },
                                    onEditTarget =
                                        if (finishing || externalChange || editDepthRemaining <= 0) {
                                            null
                                        } else {
                                            { target, language ->
                                                if (target.id != host.id) {
                                                    onEmbeddedEditor(true)
                                                    editingEmbed = EmbeddedEdit(target, language)
                                                }
                                            }
                                        },
                                )
                            else -> Unit
                        }
                }
            }
            }
            }
            val editSpace = Modifier.fillMaxWidth().clickable(
                enabled = !bodyReadOnly,
                onClickLabel = stringResource(R.string.action_edit_body_end),
                onClick = ::focusBodyEnd,
            )
            Spacer(editSpace.height(if (navigation == null) 40.dp else 72.dp))
            Spacer(editSpace.weight(1f))
        }
        if (!imeOpen && navigation != null) {
            Box(Modifier.align(Alignment.BottomCenter)) { navigation() }
        }
        }
        if (codeLanguage == null && bodyHasFocus && imeOpen) {
            EditorToolbar(
                value = focusedValue,
            pages = pages,
            enabled = !finishing,
            canUndo = canUndo,
            canRedo = canRedo,
            canFold = canFold,
            folded = focusedFolded,
            canMoveUp = canMoveUp,
            canMoveDown = canMoveDown,
            onCreate = onCreate,
            onCreateLinked = onCreateLinked,
            onUndo = { undoEdit() },
            onRedo = { redoEdit() },
            onFold = { toggleFocusedFold() },
            onMoveUp = { moveFocused(up = true) },
            onMoveDown = { moveFocused(up = false) },
            onApply = { value ->
                if (focusedValue != null) {
                    applyTextChange(focusedSegment, value, coalesce = false)
                }
            },
        )
        }
        editingTable?.let { (table, bodyAtOpen) ->
            TableEditorDialog(
                table = table,
                enabled = !finishing && !externalChange,
                onDismiss = { editingTable = null },
                onSave = { cells, align ->
                    recordHistory(focusedSegment, coalesce = false)
                    val plan = planTableSave(table, cells, align)
                    val updated =
                        if (plan.structural) {
                            replaceTable(bodyAtOpen, table, renderTable(cells, align))
                        } else {
                            replaceTableCells(bodyAtOpen, table, plan.cells)
                        }
                    val newSegments =
                        runCatching { FolioDocuments.parse(updated) }.getOrNull()
                            ?.let { editorSegments(it, updated) }
                            ?: listOf(TextSegment(0, updated.length))
                    val reconciled = reconcileTexts(texts, newSegments, updated)
                    texts.clear()
                    texts.addAll(reconciled)
                    baseBody = updated
                    segments = newSegments
                    foldedSegments.clear()
                    onChange(updated)
                    editingTable = null
                },
            )
        }
        editingEmbed?.let { edit ->
            EmbeddedEditor(
                target = edit.page,
                index = index,
                pages = pages,
                status = status,
                listContinuation = listContinuation,
                textSize = textSize,
                language = edit.language,
                editDepthRemaining = editDepthRemaining,
                onSaveBody = onSaveEmbedded,
                onSaveTitle = onSaveEmbeddedTitle,
                onSaveAttribute = onSaveEmbeddedAttribute,
                onOpen = onOpen,
                onCreate = onCreate,
                onOpenDay = onOpenDay,
                onDismiss = { editingEmbed = null; onEmbeddedEditor(false) },
                cached = cached,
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
        if (linksOpen && !linkList.isEmpty) {
            LinksSheet(
                pageTitle = page.title,
                links = linkList,
                onDismiss = onLinksClose,
                onOpen = onOpen,
                onCreate = onCreate,
            )
        }
        if (deleteOpen) {
            DeletePageDialog(
                title = page.title.ifEmpty { stringResource(R.string.untitled) },
                onDelete = {
                    deleteOpen = false
                    onDelete()
                },
                onDismiss = { deleteOpen = false },
            )
        }
    }
}


/**
 * Which fields conflict, and the way out: resolution stays in the node app (D-42).
 */
@Composable
private fun ConflictBanner(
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EditorToolbar(
    value: TextFieldValue?,
    pages: List<Page>,
    enabled: Boolean,
    canUndo: Boolean,
    canRedo: Boolean,
    canFold: Boolean,
    folded: Boolean,
    canMoveUp: Boolean,
    canMoveDown: Boolean,
    onCreate: (String) -> Unit,
    onCreateLinked: (String) -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onFold: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onApply: (TextFieldValue) -> Unit,
) {
    if (!enabled) return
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
            FlowRow(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 4.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(1.dp),
                verticalArrangement = Arrangement.spacedBy(1.dp),
            ) {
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
                if (value != null && value.selection.collapsed) {
                    ToolbarIconAction(
                        icon = if (folded) Icons.Outlined.UnfoldMore else Icons.Outlined.UnfoldLess,
                        description =
                            stringResource(
                                if (folded) R.string.action_unfold else R.string.action_fold,
                            ),
                        enabled = canFold,
                        onClick = onFold,
                    )
                    ToolbarIconAction(
                        icon = Icons.Outlined.KeyboardArrowUp,
                        description = stringResource(R.string.action_move_up),
                        enabled = canMoveUp,
                        onClick = onMoveUp,
                    )
                    ToolbarIconAction(
                        icon = Icons.Outlined.KeyboardArrowDown,
                        description = stringResource(R.string.action_move_down),
                        enabled = canMoveDown,
                        onClick = onMoveDown,
                    )
                } else {
                    ToolbarTextAction(
                        label = "B",
                        description = stringResource(R.string.label_bold),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(wrapSelection(value, "**"))
                    }
                    ToolbarIconAction(
                        icon = Icons.Outlined.Link,
                        description = stringResource(R.string.label_link),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(wrapSelection(value, "[[", "]]"))
                    }
                    ToolbarTextAction(
                        label = "H",
                        description = stringResource(R.string.label_heading),
                        enabled = value != null,
                    ) {
                        if (value != null) onApply(toggleHeadingLine(value))
                    }
                }
                ToolbarDivider()
                ToolbarTextAction(
                    label = "[[",
                    description = stringResource(R.string.action_insert_link),
                    enabled = value != null,
                ) {
                    if (value != null) onApply(wrapSelection(value, "[[", "]]"))
                }
                ToolbarTextAction(
                    label = "•",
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
            }
        }
    }
}

@Composable
private fun ToolbarDivider() {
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
private fun ToolbarTextAction(
    label: String,
    description: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(width = 48.dp, height = 48.dp)
                .clip(RoundedCornerShape(10.dp))
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline,
            fontSize = 14.sp,
            fontWeight = FontWeight.SemiBold,
        )
    }
}

@Composable
private fun ToolbarIconAction(
    icon: ImageVector,
    description: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(width = 48.dp, height = 48.dp)
                .clip(RoundedCornerShape(10.dp))
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            icon,
            contentDescription = null,
            tint = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline,
            modifier = Modifier.size(18.dp),
        )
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
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 2.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.properties_count, properties.size),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                letterSpacing = 0.8.sp,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = if (expanded) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore,
                contentDescription = null,
                tint = FolioColors.Outline,
                modifier = Modifier.size(18.dp),
            )
        }
        if (expanded) {
            Column(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 2.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp))
                        .background(FolioColors.Surface1),
            ) {
                for ((index, property) in properties.withIndex()) {
                    if (index > 0) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    Row(
                        modifier =
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clickable(role = Role.Button) { onEdit(property) }
                                .padding(start = 12.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = property.key,
                            color = FolioColors.OnSurfaceVariant,
                            fontSize = 12.sp,
                            lineHeight = 18.sp,
                            modifier = Modifier.weight(0.38f).padding(end = 10.dp),
                        )
                        Text(
                            text = property.value.ifBlank { "—" },
                            color = FolioColors.OnSurface,
                            fontSize = 13.sp,
                            lineHeight = 19.sp,
                            modifier = Modifier.weight(0.62f),
                        )
                        Icon(
                            imageVector = Icons.Outlined.ChevronRight,
                            contentDescription = null,
                            tint = FolioColors.Outline,
                            modifier = Modifier.padding(start = 6.dp).size(18.dp),
                        )
                    }
                }
                HorizontalDivider(
                    color = FolioColors.Hairline,
                    modifier = Modifier.padding(horizontal = 12.dp),
                )
                Row(
                    modifier =
                        Modifier
                            .fillMaxWidth()
                            .clickable(role = Role.Button, onClick = onAdd)
                            .padding(horizontal = 12.dp, vertical = 11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Add,
                        contentDescription = null,
                        tint = FolioColors.Primary,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = stringResource(R.string.action_add_property),
                        color = FolioColors.Primary,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(start = 8.dp),
                    )
                }
            }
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
private fun DailyCard(onClick: () -> Unit) {
    val today = LocalDate.now()
    val date = today.format(DateTimeFormatter.ofPattern("M月d日 EEEE", Locale.JAPANESE))
    Surface(
        onClick = onClick,
        color = FolioColors.PrimaryContainer,
        contentColor = FolioColors.OnPrimaryContainer,
        shape = RoundedCornerShape(20.dp),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 18.dp, vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = date,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = stringResource(R.string.daily_today),
                    color = FolioColors.OnPrimaryContainer.copy(alpha = 0.72f),
                    fontSize = 12.sp,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
            Icon(
                Icons.Outlined.ChevronRight,
                contentDescription = null,
                tint = FolioColors.OnPrimaryContainer,
                modifier = Modifier.size(20.dp),
            )
        }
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
    onSync: () -> Unit,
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
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp),
        ) {
            SettingsSectionLabel(R.string.settings_daily)
            SettingsRow(
                title = stringResource(R.string.settings_daily_template),
                value =
                    state.dailyTemplateId?.let { state.index.page(it)?.title }
                        ?: stringResource(R.string.action_none),
            ) { picker = true }
            SettingsSectionLabel(R.string.settings_section_display)
            SettingsRow(
                title = stringResource(R.string.settings_text_size),
                value = stringResource(textSizeLabel(state.textSize)),
            ) { textSizePicker = true }
            SettingsSectionLabel(R.string.settings_section_editing)
            SettingsToggle(
                title = stringResource(R.string.settings_list_continuation),
                checked = state.listContinuation,
                onCheckedChange = onListContinuation,
            )
            SettingsSectionLabel(R.string.settings_section_sync)
            SettingsRow(
                title = stringResource(R.string.settings_node_status),
                value = statusText(state.status, state.cached),
            ) { onSync() }
            SettingsSectionLabel(R.string.settings_section_about)
            SettingsRow(title = stringResource(R.string.settings_about)) { onAbout() }
            Spacer(Modifier.height(24.dp))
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

@Composable
private fun SettingsSectionLabel(@StringRes label: Int) {
    Text(
        text = stringResource(label),
        color = FolioColors.Outline,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .semantics { heading() }
            .padding(top = 22.dp, bottom = 4.dp),
    )
}

@Composable
private fun SettingsRow(
    title: String,
    value: String? = null,
    onClick: () -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button, onClick = onClick)
                .padding(vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurface,
            fontSize = 15.sp,
            modifier = Modifier.weight(1f),
        )
        if (value != null) {
            Text(
                text = value,
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 12.dp),
            )
        }
        Icon(
            Icons.Outlined.ChevronRight,
            contentDescription = null,
            tint = FolioColors.Outline,
            modifier = Modifier.padding(start = 6.dp).size(18.dp),
        )
    }
    HorizontalDivider(color = FolioColors.Hairline)
}

@Composable
private fun SettingsToggle(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .toggleable(
                    value = checked,
                    role = Role.Switch,
                    onValueChange = onCheckedChange,
                )
                .padding(vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurface,
            fontSize = 15.sp,
            modifier = Modifier.weight(1f),
        )
        Switch(checked = checked, onCheckedChange = null)
    }
    HorizontalDivider(color = FolioColors.Hairline)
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
