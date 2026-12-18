package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.relocation.BringIntoViewRequester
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
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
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
import androidx.compose.material.icons.outlined.Image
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
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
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
import androidx.compose.ui.layout.onSizeChanged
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
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.mikepenz.aboutlibraries.ui.compose.android.produceLibraries
import com.mikepenz.aboutlibraries.ui.compose.m3.LibrariesContainer
import com.mikepenz.aboutlibraries.ui.compose.variant.LibraryDetailMode
import kotlinx.coroutines.delay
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
fun FolioApp(viewModel: FolioViewModel) {
    androidx.compose.runtime.CompositionLocalProvider(LocalOriginals provides viewModel) {
        FolioContent(viewModel)
    }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun FolioContent(viewModel: FolioViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    BackHandler(
        enabled =
            state.search || state.settings || state.sync || state.allPages ||
                state.about || state.licenses || state.finishing || state.canNavigateBack,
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
    val saveFailedText = stringResource(R.string.state_save_failed)
    val createFailedText = stringResource(R.string.state_create_failed)
    val newPageTitle = stringResource(R.string.action_new_page)
    var shownOutsideError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(state.saveFailed, state.createFailed, state.current) {
        val message =
            when {
                state.current != null -> null
                state.createFailed -> createFailedText
                state.saveFailed -> saveFailedText
                else -> null
            }
        if (message == null) {
            shownOutsideError = null
        } else if (message != shownOutsideError) {
            shownOutsideError = message
            android.widget.Toast.makeText(context, message, android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    var templatesOpen by remember { mutableStateOf(false) }
    var linkedId by remember { mutableStateOf<String?>(null) }
    var ambiguousContentLink by remember { mutableStateOf<AmbiguousLinkRequest?>(null) }
    val openLink: (String) -> Unit = { id ->
        if (state.index.page(id) != null) {
            linkedId = null
            viewModel.openSaving(id)
        } else {
            linkedId = id
        }
    }
    linkedId?.let { id ->
        LinkedContentDialog(
            id = id,
            index = state.index,
            onOpen = openLink,
            onDismiss = { linkedId = null },
            textSize = state.textSize,
            onCreateLink = { title ->
                linkedId = null
                viewModel.createSaving(title)
            },
            onAmbiguousLink = { title ->
                val candidates = state.index.pagesWithTitle(title)
                if (candidates.size > 1) {
                    linkedId = null
                    ambiguousContentLink = AmbiguousLinkRequest(title, candidates, null)
                }
            },
        )
    }
    ambiguousContentLink?.let { request ->
        AmbiguousLinkSheet(
            request = request,
            onDismiss = { ambiguousContentLink = null },
            onChoose = { target, _ ->
                ambiguousContentLink = null
                openLink(target.id)
            },
        )
    }
    var tabsOpen by remember { mutableStateOf(false) }
    val open = state.current
    var pageMenuOpen by remember(open?.id) { mutableStateOf(false) }
    var globalMenuOpen by remember { mutableStateOf(false) }
    var linksOpen by remember(open?.id) { mutableStateOf(false) }
    val links = remember(open?.id, state.index) { open?.let { buildLinkList(it, state.index) } }
    val hasLinks = links?.isEmpty == false
    LaunchedEffect(hasLinks) { if (!hasLinks) linksOpen = false }
    val navigation: @Composable () -> Unit = {
        FloatingNavigation(
            count = state.tabs.size,
            showHistory = open != null,
            showLinks = open != null,
            showNew = open == null || state.tabs.isEmpty(),
            canGoBack = state.canNavigateBack,
            canGoForward = state.forward.isNotEmpty(),
            canOpenLinks = hasLinks,
            onBack = viewModel::navBack,
            onForward = viewModel::historyForward,
            onLinks = { if (hasLinks) linksOpen = true },
            onSearch = viewModel::openSearch,
            onNew = viewModel::newTab,
            onTabs = { tabsOpen = true },
            onMenu = { if (open != null) pageMenuOpen = true else globalMenuOpen = true },
        )
    }
    if (tabsOpen) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { tabsOpen = false },
            sheetState = sheetState,
            containerColor = FolioColors.Surface,
        ) {
            TransparentSheetBars()
            // The add button is a floating control at the bottom-right of the
            // tab list, where it stays easy to reach. Short lists keep the last
            // row clear of it, and a long list has enough bottom padding to
            // scroll any row out from under the button.
            Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
                LazyColumn(
                    modifier = Modifier.fillMaxWidth().heightIn(max = 520.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    contentPadding = PaddingValues(top = 8.dp, bottom = 96.dp),
                ) {
                    items(state.tabs, key = { it.key }) { tab ->
                        val page = tab.page?.let(state.index::page)
                        val title =
                            page?.title?.ifBlank { stringResource(R.string.untitled) }
                                ?: if (tab.home) {
                                    stringResource(R.string.label_home)
                                } else {
                                    stringResource(R.string.action_new_tab)
                                }
                        val excerpt = page?.body?.lineSequence()?.firstOrNull { it.isNotBlank() }
                        val selected = tab.key == state.activeTab
                        Row(
                            modifier = Modifier.fillMaxWidth()
                                .clip(RoundedCornerShape(14.dp))
                                .background(if (selected) FolioColors.PrimaryContainer else FolioColors.Surface1)
                                .clickable { tabsOpen = false; viewModel.selectTab(tab.key) }
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(
                                    title,
                                    color = if (selected) FolioColors.OnPrimaryContainer else FolioColors.OnSurface,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (!excerpt.isNullOrBlank()) {
                                    Text(
                                        excerpt,
                                        color = if (selected) FolioColors.OnPrimaryContainer else FolioColors.OnSurfaceVariant,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.padding(top = 2.dp),
                                    )
                                }
                            }
                            IconAction(
                                Icons.Outlined.Close,
                                stringResource(R.string.close_tab, title),
                                tint = if (selected) FolioColors.OnPrimaryContainer else FolioColors.OnSurfaceVariant,
                            ) {
                                if (state.tabs.size == 1) tabsOpen = false
                                viewModel.closeTab(tab.key)
                            }
                        }
                    }
                }
                Box(
                    Modifier.align(Alignment.BottomEnd).padding(end = 4.dp, bottom = 4.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    val fabShape = RoundedCornerShape(16.dp)
                    Surface(shape = fabShape, color = FolioColors.PrimaryContainer, shadowElevation = 6.dp) {
                        IconAction(
                            Icons.Outlined.Add,
                            stringResource(R.string.action_new_tab),
                            tint = FolioColors.OnPrimaryContainer,
                            buttonSize = 56.dp,
                            iconSize = 24.dp,
                            shape = fabShape,
                        ) {
                            tabsOpen = false
                            viewModel.newTab()
                        }
                    }
                }
            }
        }
    }
    val saveableScreens = rememberSaveableStateHolder()
    val screenKey =
        when {
            state.licenses -> "licenses"
            state.about -> "about"
            state.search -> "search"
            state.sync -> "sync"
            state.settings -> "settings"
            state.allPages -> "all-pages"
            open != null -> "page:${state.activeTab}:${open.id}"
            else -> "home"
        }
    saveableScreens.SaveableStateProvider(screenKey) {
        when {
            state.licenses -> LicenseScreen(onBack = viewModel::closeLicenses)
            state.about -> AboutScreen(
                onBack = viewModel::closeAbout,
                onLicenses = viewModel::openLicenses,
            )
            state.search -> SearchScreen(
                state = state,
                onBack = viewModel::closeSearch,
                onOpen = viewModel::openFromSearch,
                onCreate = viewModel::createSaving,
                onQueryChange = viewModel::setSearchQuery,
                onTabs = { tabsOpen = true },
                onDaily = viewModel::openDaily,
            )
            state.sync -> SyncScreen(
                status = state.status,
                cached = state.cached,
                onBack = viewModel::closeSync,
                onRetry = viewModel::retry,
            )
            state.settings -> SettingsScreen(
                state = state,
                onBack = viewModel::closeSettings,
                onSelectDaily = viewModel::setDailyTemplate,
                onListContinuation = viewModel::setListContinuation,
                onSelectTextSize = viewModel::setTextSize,
                onLinkTrace = viewModel::setLinkTrace,
                onAbout = viewModel::openAbout,
                onSync = viewModel::openSync,
            )
            open != null && !state.allPages -> key(state.activeTab, open.id) {
                EditorScreen(
                    navigation = navigation,
                    linksOpen = linksOpen,
                    links = links,
                    onLinksOpen = { if (hasLinks) linksOpen = true },
                    onLinksClose = { linksOpen = false },
                    initialPosition = viewModel.position(state.activeTab, open.id),
                    onPosition = { position -> state.activeTab?.let { viewModel.rememberPosition(it, open.id, position) } },
                    page = open,
                    index = state.index,
                    pages = state.pages,
                    status = state.status,
                    draft = state.draft ?: open.body,
                    editSession = state.editSession,
                    listContinuation = state.listContinuation,
                    textSize = state.textSize,
                    frecency = state.frecency,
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
                    onMissingLink = { target, index -> traceMissingLink(state, open, target, index) },
                    bodyReadOnly = state.finishing && !state.titleSaving,
                    cached = state.cached,
                    pageMenuOpen = pageMenuOpen,
                    onPageMenuClose = { pageMenuOpen = false },
                    onHome = viewModel::home,
                    onDaily = viewModel::openDaily,
                    onAllPages = viewModel::openAllPages,
                    onTemplates = { templatesOpen = true },
                    onSync = viewModel::openSync,
                    onSettings = viewModel::openSettings,
                )
            }
            state.allPages -> AllPagesScreen(
                state = state,
                onOpen = viewModel::openFromAllPages,
                onRetry = viewModel::retry,
                onSearch = viewModel::openSearch,
                onBack = viewModel::closeAllPages,
                onCreate = { viewModel.createSaving(newPageTitle) },
                onMenu = { globalMenuOpen = true },
            )
            else -> HomeScreen(
                navigation = navigation,
                state = state,
                onOpen = viewModel::open,
                onRetry = viewModel::retry,
                onDaily = viewModel::openDaily,
                onAllPages = viewModel::openAllPages,
                onCreate = { viewModel.createSaving(newPageTitle) },
            )
        }
    }
    if (templatesOpen) {
        TemplatePickerScreen(
            templates = state.pages.filter { it.isTemplate },
            onSearch = viewModel::searchTemplates,
            onDismiss = { templatesOpen = false },
            onCreate = { templateId, title ->
                templatesOpen = false
                viewModel.createFromTemplate(templateId, title)
            },
        )
    }
    if (globalMenuOpen) {
        GlobalMenuSheet(
            onDismiss = { globalMenuOpen = false },
            onHome = viewModel::home,
            onDaily = viewModel::openDaily,
            onAllPages = viewModel::openAllPages,
            onTemplates = { templatesOpen = true },
            onSync = viewModel::openSync,
            onSettings = viewModel::openSettings,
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
) {
    val visiblePages = state.pages.filterNot { it.isSettings }
    val recent =
        state.recentIds
            .mapNotNull(state.index::page)
            .filterNot { it.isSettings }
            .ifEmpty { visiblePages.take(10) }
            .take(10)
    Box(Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Column(modifier = Modifier.fillMaxSize()) {
            TopBar(
                title = stringResource(R.string.label_home),
                status = state.status,
                onRetry = onRetry,
            )
            ConnectionLines(state, onRetry)
            DailyCard(onClick = onDaily)
            if (visiblePages.isEmpty()) {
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
                                visiblePages.size > recent.size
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
    onBack: () -> Unit,
    onCreate: () -> Unit,
    onMenu: () -> Unit,
) {
    var sort by rememberSaveable { mutableStateOf(AllPagesSort.Updated) }
    val pages =
        remember(state.pages, state.index, sort) {
            val visible = state.pages.filterNot { it.isSettings }
            when (sort) {
                AllPagesSort.Updated -> visible
                AllPagesSort.Links ->
                    visible.sortedWith(
                        compareByDescending<Page> {
                            state.index.linksOf(it.id).size + state.index.backlinks(it.id).size
                        }.thenByDescending { it.updatedAt }.thenBy { it.id },
                    )
                AllPagesSort.Orphans ->
                    visible
                        .filter { state.index.backlinks(it.id).isEmpty() }
                        .sortedWith(compareBy<Page> { it.updatedAt }.thenBy { it.id })
            }
        }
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
                MenuButton(onClick = onMenu)
            }
            SortSelector(sort) { sort = it }
            ConnectionLines(state, onRetry)
            if (pages.isEmpty() && state.pages.none { !it.isSettings }) {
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
    onRetry: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 16.dp, top = 16.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineLarge,
            color = FolioColors.OnSurface,
        )
        Spacer(Modifier.weight(1f))
        StatusDot(status, onRetry = onRetry)
    }
}

@Composable
private fun ConnectionLines(state: FolioViewModel.State, onRetry: () -> Unit) {
    when (state.status) {
        FolioViewModel.Status.Denied ->
            StatusLine(stringResource(R.string.state_denied), stringResource(R.string.action_retry), onRetry)
        else -> Unit
    }
    if (state.externalChange) {
        StatusLine(stringResource(R.string.state_conflict_open_blocked))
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

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun GlobalMenuSheet(
    onDismiss: () -> Unit,
    onHome: () -> Unit,
    onDaily: () -> Unit,
    onAllPages: () -> Unit,
    onTemplates: () -> Unit,
    onSync: () -> Unit,
    onSettings: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState, containerColor = FolioColors.Surface1) {
        TransparentSheetBars()
        Column(Modifier.fillMaxWidth().padding(vertical = 12.dp)) {
            MenuSheetRow(stringResource(R.string.label_home), Icons.Outlined.Home) { onDismiss(); onHome() }
            MenuSheetRow(stringResource(R.string.daily_today), Icons.Outlined.Today) { onDismiss(); onDaily() }
            MenuSheetRow(stringResource(R.string.action_all_pages), Icons.Outlined.List) { onDismiss(); onAllPages() }
            MenuSheetRow(stringResource(R.string.action_templates), Icons.Outlined.Description) {
                onDismiss()
                onTemplates()
            }
            MenuSheetRow(stringResource(R.string.action_sync), Icons.Outlined.Sync) { onDismiss(); onSync() }
            MenuSheetRow(stringResource(R.string.action_settings), Icons.Outlined.Settings) { onDismiss(); onSettings() }
        }
    }
}

@Composable
private fun MenuSheetRow(
    label: String,
    icon: ImageVector,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(horizontal = 24.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tint = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
        Text(
            text = label,
            color = if (enabled) FolioColors.OnSurface else FolioColors.Outline,
            fontSize = 15.sp,
            modifier = Modifier.padding(start = 16.dp),
        )
    }
}

@Composable
private fun TemplatePickerScreen(
    templates: List<Page>,
    onSearch: suspend (String) -> List<Page>,
    onDismiss: () -> Unit,
    onCreate: (String, String) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    var results by remember { mutableStateOf<List<Page>?>(null) }
    LaunchedEffect(query, templates) {
        if (query.isBlank()) {
            results = null
            return@LaunchedEffect
        }
        delay(150)
        results = runCatching { onSearch(query) }.getOrDefault(emptyList())
    }
    val visible = if (query.isBlank()) templates else results.orEmpty()
    BackHandler(onBack = onDismiss)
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
            BackButton(onDismiss)
            Text(
                text = stringResource(R.string.action_templates),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Surface(
            color = FolioColors.Surface2,
            shape = RoundedCornerShape(26.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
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
                val fieldStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp, lineHeight = 20.sp)
                BasicTextField(
                    value = query,
                    onValueChange = { query = it },
                    singleLine = true,
                    textStyle = fieldStyle,
                    cursorBrush = SolidColor(FolioColors.Primary),
                    modifier = Modifier.weight(1f).padding(horizontal = 10.dp, vertical = 15.dp),
                    decorationBox = { inner ->
                        Box {
                            if (query.isEmpty()) {
                                Text(
                                    text = stringResource(R.string.template_search_hint),
                                    style = fieldStyle.copy(color = FolioColors.Outline),
                                )
                            }
                            inner()
                        }
                    },
                )
                Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    if (query.isNotEmpty()) {
                        IconAction(
                            Icons.Outlined.Close,
                            label = stringResource(R.string.action_clear_search),
                            tint = FolioColors.Outline,
                            buttonSize = 48.dp,
                            iconSize = 18.dp,
                        ) { query = "" }
                    }
                }
            }
        }
        if (templates.isEmpty() || visible.isEmpty()) {
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                Text(
                    text =
                        stringResource(
                            if (templates.isEmpty()) R.string.label_templates_empty else R.string.template_search_empty,
                        ),
                    color = FolioColors.Outline,
                    fontSize = 13.sp,
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxWidth().weight(1f),
                contentPadding = PaddingValues(bottom = 24.dp),
            ) {
                items(visible, key = { it.id }) { template ->
                    val preview =
                        template.body
                            .lineSequence()
                            .filter { it.isNotBlank() }
                            .take(2)
                            .joinToString(" ")
                    val title = template.title.ifBlank { stringResource(R.string.action_new_page) }
                    Column {
                        Column(
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button) { onCreate(template.id, title) }
                                    .padding(horizontal = 20.dp, vertical = 11.dp),
                        ) {
                            Text(
                                text = title,
                                color = FolioColors.OnSurface,
                                fontSize = 15.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (preview.isNotEmpty()) {
                                Text(
                                    text = preview,
                                    color = FolioColors.OnSurfaceVariant,
                                    fontSize = 12.5.sp,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(top = 2.dp),
                                )
                            }
                        }
                        HorizontalDivider(color = FolioColors.Hairline)
                    }
                }
            }
        }
    }
}

private enum class AllPagesSort(@StringRes val label: Int) {
    Updated(R.string.action_sort_updated),
    Links(R.string.action_sort_links),
    Orphans(R.string.action_sort_orphans),
}

@Composable
private fun IconAction(
    icon: ImageVector,
    label: String,
    tint: Color = FolioColors.OnSurface,
    buttonSize: Dp = 48.dp,
    iconSize: Dp = 22.dp,
    enabled: Boolean = true,
    shape: androidx.compose.ui.graphics.Shape = CircleShape,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(buttonSize)
                .clip(shape)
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
    showNew: Boolean,
    canGoBack: Boolean,
    canGoForward: Boolean,
    canOpenLinks: Boolean,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onLinks: () -> Unit,
    onSearch: () -> Unit,
    onNew: () -> Unit,
    onTabs: () -> Unit,
    onMenu: () -> Unit,
) {
    Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
        Surface(
            shape = CircleShape,
            color = FolioColors.Surface2,
            shadowElevation = 4.dp,
            modifier = Modifier.animateContentSize(animationSpec = tween(180)),
        ) {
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
                if (showNew) {
                    IconAction(Icons.Outlined.Add, stringResource(R.string.action_new_tab), onClick = onNew)
                }
                TabCountButton(count, onTabs)
                IconAction(
                    icon = Icons.Outlined.MoreVert,
                    label = stringResource(R.string.action_menu),
                    tint = FolioColors.OnSurfaceVariant,
                    onClick = onMenu,
                )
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
    onDaily: () -> Unit,
) {
    val query = state.searchQuery
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val visiblePages = remember(state.pages) { state.pages.filterNot { it.isSettings } }
    val results = state.searchResults
    val needsCreate = state.searchNeedsCreate && !state.searchLoading && !state.searchFailed
    val now = remember { System.currentTimeMillis() * 1000L }
    val today = remember { LocalDate.now().toString() }
    val daily = remember(visiblePages, today) {
        findDailyPage(visiblePages, today)
    }
    val suggestions =
        remember(visiblePages, state.recentIds, state.index, state.frecency, now, daily) {
            frecencyOrder(visiblePages, state.frecency, now, limit = 20)
                .filterNot { it.id == daily?.id }
                .ifEmpty {
                    state.recentIds
                        .mapNotNull(state.index::page)
                        .filterNot { it.isSettings || it.id == daily?.id }
                        .take(20)
                }
        }
    val titleHits = remember(results) { results.filter { it.titleMatch } }
    val bodyHits = remember(results) { results.filterNot { it.titleMatch } }
    // The placeholder and the field must share a line height, or the caret
    // changes size and vertical position between the empty and typed states.
    val fieldStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp, lineHeight = 20.sp)
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding().imePadding()) {
        if (state.externalChange) {
            StatusLine(stringResource(R.string.state_conflict_open_blocked))
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().weight(1f),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            if (query.isBlank()) {
                item {
                    if (daily != null) {
                        PageRow(daily, onOpen)
                    } else {
                        CreateNamedRow(today) { onDaily() }
                    }
                }
                items(suggestions, key = { it.id }) { page -> PageRow(page, onOpen) }
            } else {
                if (state.searchLoading) {
                    item { StatusLine(stringResource(R.string.search_loading)) }
                }
                if (state.searchFailed) {
                    item { StatusLine(stringResource(R.string.search_error)) }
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
        if (query.isNotBlank() && !state.searchLoading && needsCreate) {
            CreateNamedRow(query.trim(), onCreate)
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
                        textStyle = fieldStyle,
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
                                        style = fieldStyle.copy(color = FolioColors.Outline),
                                    )
                                }
                                inner()
                            }
                        },
                    )
                    // Reserve the clear action's width even while it is hidden,
                    // so typing does not shrink the field and move the caret.
                    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                        if (query.isNotEmpty()) {
                            IconAction(
                                icon = Icons.Outlined.Close,
                                label = stringResource(R.string.action_clear_search),
                                tint = FolioColors.Outline,
                                buttonSize = 48.dp,
                                iconSize = 18.dp,
                            ) { onQueryChange("") }
                        }
                    }
                }
            }
            if (state.activeTab != null) TabCountButton(state.tabs.size, onTabs)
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
private fun StatusDot(
    status: FolioViewModel.Status,
    onRetry: (() -> Unit)? = null,
) {
    val description = statusText(status)
    val retry = onRetry
    val retryable = retry != null &&
        (status == FolioViewModel.Status.Failed || status == FolioViewModel.Status.Denied)
    val action =
        if (retryable) {
            Modifier.clickable(role = Role.Button, onClick = { retry() })
        } else {
            Modifier
        }
    Box(
        modifier = Modifier
            .size(48.dp)
            .then(action)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        when (status) {
            FolioViewModel.Status.Connecting, FolioViewModel.Status.AwaitingApproval ->
                CircularProgressIndicator(
                    modifier = Modifier.size(13.dp),
                    color = FolioColors.OnSurfaceVariant,
                    strokeWidth = 1.5.dp,
                )
            FolioViewModel.Status.Ready ->
                Box(Modifier.size(8.dp).clip(CircleShape).background(FolioColors.Primary))
            FolioViewModel.Status.Denied, FolioViewModel.Status.Failed ->
                Box(Modifier.size(8.dp).clip(CircleShape).background(MaterialTheme.colorScheme.error))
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
internal fun BackButton(onBack: () -> Unit) {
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


private data class TableCellFocus(val segmentIndex: Int, val row: Int, val column: Int)

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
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
    frecency: Map<String, Visit> = emptyMap(),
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
    onSaveEmbeddedAttribute: suspend (Page, String, String, String?, String?) -> Page?,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onCreateLinked: (String) -> Unit = onCreate,
    onRename: (String) -> Unit,
    onSetTemplate: (Boolean) -> Unit,
    onOpenDay: (Long) -> Unit,
    onSetAttribute: (String, String, String?, String?) -> Unit,
    onReload: () -> Unit,
    onOverwrite: () -> Unit,
    onDelete: () -> Unit,
    onRetry: () -> Unit,
    onMissingLink: (String, LinkIndex) -> Unit = { _, _ -> },
    onClose: (() -> Unit)? = null,
    pageMenuOpen: Boolean = false,
    onPageMenuClose: () -> Unit = {},
    onHome: () -> Unit = {},
    onDaily: () -> Unit = {},
    onAllPages: () -> Unit = {},
    onTemplates: () -> Unit = {},
    onSync: () -> Unit = {},
    onSettings: () -> Unit = {},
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
    var editingEmbed by remember(editSession) { mutableStateOf<EmbeddedEdit?>(null) }
    var activeTableCell by remember(editSession) { mutableStateOf<TableCellFocus?>(null) }
    var ambiguousLink by remember(editSession) { mutableStateOf<AmbiguousLinkRequest?>(null) }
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
    var bodyHasFocus by remember(editSession) { mutableStateOf(false) }
    val cursorRequester = remember { BringIntoViewRequester() }
    var viewportHeight by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    val imeOpen = WindowInsets.ime.getBottom(density) > 0
    val bottomReserve = if (navigation != null) 72.dp else if (imeOpen) 64.dp else 16.dp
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
    fun currentTable(segmentIndex: Int): Pair<Block.Table, String>? {
        val layout = layoutEditor(baseBody, segments, currentTexts())
        val body = layout.body
        val start = layout.widgetStarts.getOrNull(segmentIndex) ?: return null
        val document = runCatching { FolioDocuments.parse(body) }.getOrNull() ?: return null
        val table =
            document.blocks
                .filterIsInstance<Block.Table>()
                .firstOrNull { it.range.start == start }
                ?: return null
        return table to body
    }

    fun updateTable(segmentIndex: Int, cells: List<List<String>>, align: List<TableAlignment>) {
        val (table, body) = currentTable(segmentIndex) ?: run {
            tableError = true
            return
        }
        val plan = planTableSave(table, cells, align)
        val updated =
            runCatching {
                if (plan.structural) {
                    replaceTable(body, table, renderTable(cells, align))
                } else {
                    replaceTableCells(body, table, plan.cells)
                }
            }.getOrNull() ?: run {
                tableError = true
                return
            }
        recordHistory(focusedSegment, coalesce = true)
        val document = runCatching { FolioDocuments.parse(updated) }.getOrNull()
        val newSegments =
            document?.let { editorSegments(it, updated) }
                ?: listOf(TextSegment(0, updated.length))
        val reconciled = reconcileTexts(texts, newSegments, updated)
        texts.clear()
        texts.addAll(reconciled)
        baseBody = updated
        segments = newSegments
        foldedSegments.clear()
        tableError = false
        onChange(updated)
    }

    fun withTable(
        segmentIndex: Int,
        block: (Block.Table, List<List<String>>, List<TableAlignment>) -> Unit,
    ) {
        val (table, _) = currentTable(segmentIndex) ?: return
        val columns = tableColumns(table)
        block(table, editableTableCells(table, columns), editableTableAlignments(table, columns))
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
        activeTableCell = null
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
    val canFold = focusedItem != null && outlineHasChildren(focusedText, focusedItem)
    val focusedFolded = focusedItem != null && focusedItem.start in focusedFolds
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

    fun findEditorLinkSource(target: String): EditorLinkSource? {
        val title = authoredLinkTitle(target)
        for (segmentIndex in segments.indices) {
            if (segments[segmentIndex] !is TextSegment) continue
            val text = texts.getOrNull(segmentIndex)?.text ?: continue
            val link = linkRanges(text).firstOrNull { authoredLinkTitle(it.target) == title } ?: continue
            return EditorLinkSource(segmentIndex, link.start, link.end)
        }
        return null
    }

    fun showAmbiguousLink(title: String, source: EditorLinkSource?) {
        val candidates = index.pagesWithTitle(title)
        if (candidates.size <= 1) return
        focusManager.clearFocus()
        keyboard?.hide()
        ambiguousLink =
            AmbiguousLinkRequest(
                title = title,
                candidates = candidates,
                source = source?.takeIf { !finishing && !externalChange },
            )
    }

    fun openAmbiguousTarget(target: LinkTarget) {
        if (!target.ambiguous) return
        val raw = target.target ?: target.title
        showAmbiguousLink(target.title, findEditorLinkSource(raw))
    }

    fun openLinkAt(segmentIndex: Int, link: SourceLink) {
        val target = link.target
        val id = index.resolve(target) ?: canonicalContentId(target)
        if (id != null) {
            if (id != page.id) onOpen(id)
            return
        }
        val raw = target.trim()
        if (raw.startsWith("id:")) return
        val title = authoredLinkTitle(raw)
        if (title.isEmpty()) return
        val count = index.titleCount(title)
        when {
            count > 1 ->
                showAmbiguousLink(
                    title,
                    EditorLinkSource(segmentIndex, link.start, link.end),
                )
            count == 0 -> onCreate(title)
            else -> Unit
        }
    }

    fun chooseAmbiguous(request: AmbiguousLinkRequest, target: Page, mode: AmbiguousOpenMode) {
        ambiguousLink = null
        val source = request.source
        if (mode == AmbiguousOpenMode.Always && source != null && !finishing && !externalChange) {
            val value = texts.getOrNull(source.segment)
            val segment = segments.getOrNull(source.segment)
            if (value != null && segment is TextSegment) {
                val updated = normalizeAmbiguousLink(value.text, source, target)
                if (updated != null && updated != value.text) {
                    val delta = updated.length - value.text.length
                    fun mapOffset(offset: Int): Int =
                        when {
                            offset <= source.start -> offset
                            offset >= source.end -> (offset + delta).coerceIn(0, updated.length)
                            else -> (source.start + (offset - source.start)).coerceIn(0, updated.length)
                        }
                    val selection =
                        TextRange(
                            mapOffset(value.selection.start),
                            mapOffset(value.selection.end),
                        )
                    applyTextChange(
                        source.segment,
                        value.copy(text = updated, selection = selection, composition = null),
                        coalesce = false,
                    )
                }
            }
        }
        if (target.id != page.id) onOpen(target.id)
    }

    /**
     * Re-reads the block structure after the writer pauses. A newly typed code
     * fence, table or `![[...]]` line becomes a widget without closing the page,
     * and the caret stays on the same character. Nothing is reparsed while the
     * IME is composing or while the shape is unchanged.
     */
    fun reparseNow() {
        if (finishing || externalChange) return
        if (activeTableCell != null ||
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

    fun replaceBlock(segmentIndex: Int, replacement: String) {
        val segment = segments.getOrNull(segmentIndex) as? WidgetSegment ?: return
        val layout = layoutEditor(baseBody, segments, currentTexts())
        val body = layout.body
        val start = layout.segmentStarts[segmentIndex]
        if (start < 0) return
        val length = segment.end - segment.start
        if (length <= 0) return
        val blockEnd = (start + length).coerceAtMost(body.length)
        val contentEnd =
            when {
                blockEnd > start && body[blockEnd - 1] == '\n' &&
                    blockEnd > start + 1 && body[blockEnd - 2] == '\r' -> blockEnd - 2
                blockEnd > start && body[blockEnd - 1] == '\n' -> blockEnd - 1
                else -> blockEnd
            }
        val newBody = body.replaceRange(start, contentEnd, replacement)
        recordHistory(focusedSegment, coalesce = false)
        applyHistorySnapshot(EditorSnapshot(newBody, start + replacement.length))
    }

    fun removeBlock(segmentIndex: Int) {
        val segment = segments.getOrNull(segmentIndex) ?: return
        val layout = layoutEditor(baseBody, segments, currentTexts())
        val body = layout.body
        val start = layout.segmentStarts[segmentIndex]
        if (start < 0) return
        val length =
            when (segment) {
                is WidgetSegment -> {
                    val blockEnd = (start + segment.end - segment.start).coerceAtMost(body.length)
                    when {
                        blockEnd > start && body[blockEnd - 1] == '\n' &&
                            blockEnd > start + 1 && body[blockEnd - 2] == '\r' -> blockEnd - 2 - start
                        blockEnd > start && body[blockEnd - 1] == '\n' -> blockEnd - 1 - start
                        else -> blockEnd - start
                    }
                }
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
            else -> null
        }
    val saveFailedText = stringResource(R.string.state_save_failed)
    val deleteFailedText = stringResource(R.string.state_delete_failed)
    val createFailedText = stringResource(R.string.state_create_failed)
    val tableErrorText = stringResource(R.string.state_table_stale)
    LaunchedEffect(pageMenuOpen) {
        if (pageMenuOpen) {
            focusManager.clearFocus()
            keyboard?.hide()
        }
    }
    var shownError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(saveFailed, deleteFailed, createFailed, tableError) {
        val message =
            when {
                deleteFailed -> deleteFailedText
                createFailed -> createFailedText
                tableError -> tableErrorText
                saveFailed -> saveFailedText
                else -> null
            }
        if (message == null) {
            shownError = null
        } else if (message != shownError) {
            shownError = message
            android.widget.Toast.makeText(context, message, android.widget.Toast.LENGTH_SHORT).show()
        }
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
            modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 16.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onClose != null) {
                BackButton(onClose)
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
            if (dailyDate(page) != null) {
                IconAction(
                    icon = Icons.Outlined.ChevronLeft,
                    label = stringResource(R.string.action_prev_day),
                    tint = FolioColors.OnSurfaceVariant,
                    buttonSize = 48.dp,
                    iconSize = 20.dp,
                    onClick = { onOpenDay(-1) },
                )
                IconAction(
                    icon = Icons.Outlined.ChevronRight,
                    label = stringResource(R.string.action_next_day),
                    tint = FolioColors.OnSurfaceVariant,
                    buttonSize = 48.dp,
                    iconSize = 20.dp,
                    onClick = { onOpenDay(1) },
                )
            }
            StatusDot(status, onRetry = onRetry)
        }
        if (notice != null) {
            Text(
                text = notice,
                color =
                    if (deletedRemotely) {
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
                .onSizeChanged { viewportHeight = it.height }
                .pointerInput(Unit) {
                    detectTapGestures {
                        focusManager.clearFocus()
                        keyboard?.hide()
                    }
                }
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
        val scrollMinHeight = maxOf(maxHeight - bottomReserve, 0.dp)
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .padding(bottom = bottomReserve)
                    .verticalScroll(bodyScroll)
                    .heightIn(min = scrollMinHeight)
                    .padding(vertical = 8.dp),
        ) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 18.dp)) {
            PageHeader(
                page = page,
                onTitleClick = if (canRenameTitle) ::startRenaming else null,
                titleEditor = if (renameOpen) {
                    {
                        InlineTitleEditor(
                            current = page.title,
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
                enabled = !finishing && !externalChange,
                editing = propertyEdit,
                adding = propertyAdd,
                onStartEdit = {
                    if (!finishing && !externalChange) {
                        propertyAdd = false
                        propertyEdit = it
                    }
                },
                onStartAdd = {
                    if (!finishing && !externalChange) {
                        propertyEdit = null
                        propertyAdd = true
                    }
                },
                onSave = { existing, key, value ->
                    propertyAdd = false
                    propertyEdit = null
                    onSetAttribute("user", key, value, existing?.key)
                },
                onDelete = { property ->
                    propertyAdd = false
                    propertyEdit = null
                    onSetAttribute("user", property.key, null, null)
                },
                onDismiss = {
                    propertyAdd = false
                    propertyEdit = null
                },
            )
            Spacer(Modifier.height(6.dp))
            }
            if (codeLanguage != null) {
                BasicTextField(
                    value = codeText,
                    onValueChange = {
                        codeText = it
                        onChange(it.text)
                    },
                    readOnly = bodyReadOnly,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 8.dp),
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
                            onMissingLink = onMissingLink,
                            onOpenLink = { link -> openLinkAt(segmentIndex, link) },
                            onKeyEvent = { event -> handleEditorKey(segmentIndex, event) },
                            cursorRequester = if (segmentIndex == focusedSegment) cursorRequester else null,
                            cursorInset = bottomReserve,
                            scrollKey = viewportHeight * 2 + if (imeOpen) 1 else 0,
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
                                .padding(horizontal = 18.dp)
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
                        Box(Modifier.fillMaxWidth().padding(horizontal = 18.dp)) {
                        when (val block = segment.block) {
                            is Block.Table -> {
                                val cell = activeTableCell?.takeIf { it.segmentIndex == segmentIndex }
                                EditableTableWidget(
                                    table = block,
                                    enabled = !finishing && !externalChange,
                                    activeRow = cell?.row,
                                    activeColumn = cell?.column,
                                    onCellChange = { row, column, value ->
                                        withTable(segmentIndex) { table, cells, align ->
                                            val columns = tableColumns(table)
                                            val next =
                                                cells.map { it.toMutableList() }.toMutableList()
                                            if (row in next.indices && column in next[row].indices) {
                                                next[row][column] = value
                                                updateTable(segmentIndex, next, align.take(columns))
                                            }
                                        }
                                    },
                                    onCellFocus = { row, column, focused ->
                                        val target = TableCellFocus(segmentIndex, row, column)
                                        if (focused) {
                                            activeTableCell = target
                                        } else if (activeTableCell == target) {
                                            activeTableCell = null
                                        }
                                    },
                                    onVisibleRow = { row, excerpt -> recordVisible(segmentIndex, row, excerpt) },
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
                                    onEditQuery =
                                        if (finishing || externalChange) {
                                            null
                                        } else {
                                            { query -> replaceBlock(segmentIndex, "!{{$query}}") }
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
                                    textSize = textSize,
                                    onCreateLink = onCreate,
                                    onAmbiguousLink = { title -> showAmbiguousLink(title, null) },
                                )
                            else -> Unit
                        }
                        }
                }
            }
            }
            }
            Spacer(Modifier.height(40.dp))
            Spacer(Modifier.weight(1f))
        }
        val activeCell = activeTableCell
        val bottomBar =
            when {
                !imeOpen && navigation != null -> BottomBarMode.Navigation
                codeLanguage == null && bodyHasFocus && imeOpen && activeCell == null ->
                    BottomBarMode.Editor
                codeLanguage == null && activeCell != null && imeOpen -> BottomBarMode.Table
                else -> BottomBarMode.Hidden
            }
        Box(
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth(),
        ) {
            AnimatedContent(
                targetState = bottomBar,
                transitionSpec = {
                    when {
                        targetState == BottomBarMode.Navigation ->
                            (fadeIn(tween(180)) +
                                expandHorizontally(
                                    expandFrom = Alignment.CenterHorizontally,
                                    animationSpec = tween(220, easing = FastOutSlowInEasing),
                                ))
                                .togetherWith(fadeOut(tween(130)) + shrinkVertically(tween(160)))
                        initialState == BottomBarMode.Navigation ->
                            (fadeIn(tween(160)) +
                                expandVertically(
                                    expandFrom = Alignment.Bottom,
                                    animationSpec = tween(200, easing = FastOutSlowInEasing),
                                ))
                                .togetherWith(
                                    fadeOut(tween(120)) +
                                        shrinkHorizontally(
                                            shrinkTowards = Alignment.CenterHorizontally,
                                            animationSpec = tween(160),
                                        ),
                                )
                        else -> fadeIn(tween(160)).togetherWith(fadeOut(tween(120)))
                    }
                },
                modifier = Modifier.fillMaxWidth(),
                contentAlignment = Alignment.BottomCenter,
                label = "bottomBar",
            ) { mode ->
                when (mode) {
                    BottomBarMode.Navigation -> {
                        val nav = navigation
                        if (nav != null) {
                            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { nav() }
                        }
                    }
                    BottomBarMode.Editor -> {
                        EditorToolbar(
                            value = focusedValue,
                            pages = pages,
                            visits = frecency,
                            enabled = !finishing,
                            canUndo = canUndo,
                            canRedo = canRedo,
                            canFold = canFold,
                            folded = focusedFolded,
                            canMoveUp = canMoveUp,
                            canMoveDown = canMoveDown,
                            onCreate = onCreate,
                            onCreateLinked = onCreateLinked,
                            onInsertImage = { pickImage?.invoke() },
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
                    BottomBarMode.Table -> {
                        val cell = activeCell
                        val table =
                            cell?.let {
                                (segments.getOrNull(it.segmentIndex) as? WidgetSegment)?.block as? Block.Table
                            }
                        if (cell != null && table != null) {
                            val columns = tableColumns(table)
                            TableToolbar(
                                enabled = !finishing && !externalChange,
                                alignment = table.align.getOrNull(cell.column) ?: TableAlignment.NONE,
                                canDeleteRow = table.rows.size > 1,
                                canDeleteColumn = columns > 1,
                                onAddRow = {
                                    withTable(cell.segmentIndex) { current, cells, align ->
                                        updateTable(cell.segmentIndex, addRow(cells, tableColumns(current)), align)
                                    }
                                },
                                onDeleteRow = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        val next = deleteRow(cells)
                                        updateTable(cell.segmentIndex, next, align)
                                        if (cell.row >= next.size) activeTableCell = null
                                    }
                                },
                                onAddColumn = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        updateTable(cell.segmentIndex, addColumn(cells), align + TableAlignment.NONE)
                                    }
                                },
                                onDeleteColumn = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        val next = deleteColumn(cells)
                                        val nextAlign = align.dropLast(1)
                                        updateTable(cell.segmentIndex, next, nextAlign)
                                        if (cell.column >= (next.firstOrNull()?.size ?: 1)) activeTableCell = null
                                    }
                                },
                                onAlign = { option ->
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        val next = align.toMutableList()
                                        if (cell.column in next.indices) {
                                            next[cell.column] = option
                                            updateTable(cell.segmentIndex, cells, next)
                                        }
                                    }
                                },
                            )
                        }
                    }
                    BottomBarMode.Hidden -> Unit
                }
            }
        }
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
        if (linksOpen && !linkList.isEmpty) {
            LinksSheet(
                links = linkList,
                onDismiss = onLinksClose,
                onOpen = onOpen,
                onCreate = onCreate,
                onAmbiguous = { target -> openAmbiguousTarget(target) },
            )
        }
        ambiguousLink?.let { request ->
            AmbiguousLinkSheet(
                request = request,
                onDismiss = { ambiguousLink = null },
                onChoose = { target, mode -> chooseAmbiguous(request, target, mode) },
            )
        }
        if (deleteOpen) {
            DeletePageDialog(
                onDelete = {
                    deleteOpen = false
                    onDelete()
                },
                onDismiss = { deleteOpen = false },
            )
        }
    }
    if (pageMenuOpen) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = false)
        ModalBottomSheet(
            onDismissRequest = onPageMenuClose,
            sheetState = sheetState,
            containerColor = FolioColors.Surface1,
        ) {
            TransparentSheetBars()
            // Fill the screen so an upward drag first expands the sheet's top
            // edge to the top of the screen; only content taller than the
            // expanded sheet scrolls after that.
            Column(
                Modifier
                    .fillMaxWidth()
                    .fillMaxHeight()
                    .verticalScroll(rememberScrollState())
                    .padding(vertical = 8.dp),
            ) {
                MenuSheetRow(stringResource(R.string.label_home), Icons.Outlined.Home) {
                    onPageMenuClose()
                    onHome()
                }
                MenuSheetRow(stringResource(R.string.daily_today), Icons.Outlined.Today) {
                    onPageMenuClose()
                    onDaily()
                }
                MenuSheetRow(stringResource(R.string.action_all_pages), Icons.Outlined.List) {
                    onPageMenuClose()
                    onAllPages()
                }
                MenuSheetRow(stringResource(R.string.action_templates), Icons.Outlined.Description) {
                    onPageMenuClose()
                    onTemplates()
                }
                MenuSheetRow(stringResource(R.string.action_sync), Icons.Outlined.Sync) {
                    onPageMenuClose()
                    onSync()
                }
                MenuSheetRow(stringResource(R.string.action_settings), Icons.Outlined.Settings) {
                    onPageMenuClose()
                    onSettings()
                }
                HorizontalDivider(Modifier.padding(vertical = 6.dp))
                if (canRenameTitle) {
                    MenuSheetRow(stringResource(R.string.action_rename_title), Icons.Outlined.Description) {
                        onPageMenuClose()
                        startRenaming()
                    }
                }
                MenuSheetRow(
                    stringResource(R.string.action_add_property),
                    Icons.Outlined.List,
                    enabled = !finishing,
                ) {
                    onPageMenuClose()
                    propertyEdit = null
                    propertyAdd = true
                }
                MenuSheetRow(
                    stringResource(
                        if (page.isTemplate) R.string.action_remove_template else R.string.action_make_template,
                    ),
                    Icons.Outlined.Description,
                    enabled = !finishing && !externalChange,
                ) {
                    onPageMenuClose()
                    onSetTemplate(!page.isTemplate)
                }
                if (deleteEnabled) {
                    MenuSheetRow(
                        stringResource(R.string.action_delete_page),
                        Icons.Outlined.Close,
                        enabled = !finishing && !externalChange,
                    ) {
                        onPageMenuClose()
                        deleteOpen = true
                    }
                }
            }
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

private enum class BottomBarMode {
    Navigation,
    Editor,
    Table,
    Hidden,
}

@Composable
private fun EditorToolbar(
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
private fun ToolbarOverflow(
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
private fun OverflowRow(label: String, enabled: Boolean, onClick: () -> Unit) {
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
private fun ToolbarIconAction(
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
@Composable
private fun PropertiesSection(
    page: Page,
    enabled: Boolean,
    editing: PageAttribute?,
    adding: Boolean,
    onStartEdit: (PageAttribute) -> Unit,
    onStartAdd: () -> Unit,
    onSave: (PageAttribute?, String, String) -> Unit,
    onDelete: (PageAttribute) -> Unit,
    onDismiss: () -> Unit,
) {
    val properties = visibleProperties(page)
    val editingActive = adding || editing != null
    var expanded by rememberSaveable(page.id) { mutableStateOf(false) }
    LaunchedEffect(editingActive) { if (editingActive) expanded = true }
    if (properties.isEmpty() && !editingActive) return
    Column(modifier = Modifier.fillMaxWidth().padding(top = 6.dp).animateContentSize()) {
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(enabled = !editingActive, role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 2.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text =
                    if (properties.isEmpty()) {
                        stringResource(R.string.label_properties)
                    } else {
                        stringResource(R.string.properties_count, properties.size)
                    },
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
                var shown = false
                for (property in properties) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    if (editing != null && editing.id == property.id) {
                        InlinePropertyEditor(
                            existing = property,
                            enabled = enabled,
                            onSave = { key, value -> onSave(property, key, value) },
                            onDelete = { onDelete(property) },
                            onDismiss = onDismiss,
                        )
                    } else {
                        Row(
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 44.dp)
                                    .clickable(
                                        enabled = enabled && !editingActive,
                                        role = Role.Button,
                                    ) { onStartEdit(property) }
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
                                Icons.Outlined.ChevronRight,
                                contentDescription = null,
                                tint = FolioColors.Outline,
                                modifier = Modifier.padding(start = 6.dp).size(18.dp),
                            )
                        }
                    }
                    shown = true
                }
                if (adding) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    InlinePropertyEditor(
                        existing = null,
                        enabled = enabled,
                        onSave = { key, value -> onSave(null, key, value) },
                        onDelete = null,
                        onDismiss = onDismiss,
                    )
                    shown = true
                }
                if (!adding) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    Row(
                        modifier =
                            Modifier
                                .fillMaxWidth()
                                .clickable(
                                    enabled = enabled && !editingActive,
                                    role = Role.Button,
                                    onClick = onStartAdd,
                                )
                                .padding(horizontal = 12.dp, vertical = 11.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            Icons.Outlined.Add,
                            contentDescription = null,
                            tint = if (enabled && !editingActive) FolioColors.Primary else FolioColors.Outline,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = stringResource(R.string.action_add_property),
                            color = if (enabled && !editingActive) FolioColors.Primary else FolioColors.Outline,
                            fontSize = 12.sp,
                            modifier = Modifier.padding(start = 8.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun InlinePropertyEditor(
    existing: PageAttribute?,
    enabled: Boolean,
    onSave: (String, String) -> Unit,
    onDelete: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    var key by remember(existing?.id) { mutableStateOf(existing?.key ?: "") }
    var value by remember(existing?.id) { mutableStateOf(existing?.value ?: "") }
    var keyFocused by remember { mutableStateOf(false) }
    var valueFocused by remember { mutableStateOf(false) }
    var hadFocus by remember { mutableStateOf(false) }
    var finished by remember { mutableStateOf(false) }
    val keyFocus = remember { FocusRequester() }
    val valueFocus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    fun end(commit: Boolean) {
        if (finished) return
        finished = true
        focusManager.clearFocus(force = true)
        keyboard?.hide()
        if (!commit) {
            onDismiss()
            return
        }
        val trimmed = key.trim()
        if (trimmed.isEmpty()) onDismiss() else onSave(trimmed, value)
    }
    LaunchedEffect(existing?.id) {
        if (existing == null) keyFocus.requestFocus() else valueFocus.requestFocus()
    }
    LaunchedEffect(keyFocused, valueFocused) {
        if (keyFocused || valueFocused) {
            hadFocus = true
        } else if (hadFocus && !finished) {
            // Moving between the two fields passes through a frame with neither
            // focused; only leave the editor when focus actually went elsewhere.
            kotlinx.coroutines.delay(30)
            if (!keyFocused && !valueFocused) {
                hadFocus = false
                end(commit = true)
            }
        }
    }
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        InlinePropertyField(
            value = key,
            onValueChange = { key = it },
            placeholder = stringResource(R.string.label_key),
            focused = keyFocused,
            enabled = enabled,
            textStyle = TextStyle(color = FolioColors.OnSurfaceVariant, fontSize = 12.sp, lineHeight = 18.sp),
            focusRequester = keyFocus,
            imeAction = ImeAction.Next,
            onFocusChanged = { keyFocused = it },
            onImeAction = { valueFocus.requestFocus() },
            modifier = Modifier.weight(0.36f),
        )
        Spacer(Modifier.width(10.dp))
        InlinePropertyField(
            value = value,
            onValueChange = { value = it },
            placeholder = stringResource(R.string.label_value),
            focused = valueFocused,
            enabled = enabled,
            textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 13.sp, lineHeight = 19.sp),
            focusRequester = valueFocus,
            imeAction = ImeAction.Done,
            onFocusChanged = { valueFocused = it },
            onImeAction = { end(commit = true) },
            modifier = Modifier.weight(1f),
        )
        if (onDelete != null) {
            Text(
                text = stringResource(R.string.action_delete),
                color = MaterialTheme.colorScheme.error,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .clickable(enabled = enabled, role = Role.Button) {
                            if (finished) return@clickable
                            finished = true
                            focusManager.clearFocus(force = true)
                            keyboard?.hide()
                            onDelete()
                        }
                        .padding(start = 8.dp, top = 10.dp, bottom = 10.dp, end = 2.dp),
            )
        }
    }
}

@Composable
private fun InlinePropertyField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    focused: Boolean,
    enabled: Boolean,
    textStyle: TextStyle,
    focusRequester: FocusRequester,
    imeAction: ImeAction,
    onFocusChanged: (Boolean) -> Unit,
    onImeAction: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier) {
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            singleLine = true,
            enabled = enabled,
            textStyle = textStyle,
            cursorBrush = SolidColor(FolioColors.Primary),
            keyboardOptions = KeyboardOptions(imeAction = imeAction),
            keyboardActions =
                KeyboardActions(
                    onNext = { onImeAction() },
                    onDone = { onImeAction() },
                ),
            modifier =
                Modifier
                    .fillMaxWidth()
                    .focusRequester(focusRequester)
                    .onFocusChanged { onFocusChanged(it.isFocused) }
                    .padding(vertical = 4.dp),
            decorationBox = { inner ->
                Box {
                    if (value.isEmpty()) {
                        Text(
                            text = placeholder,
                            style = textStyle.copy(color = FolioColors.Outline),
                        )
                    }
                    inner()
                }
            },
        )
        HorizontalDivider(
            color = if (focused) FolioColors.Primary else FolioColors.OutlineVariant,
        )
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
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            AboutCard(stringResource(R.string.label_version)) {
                AboutInfo(stringResource(R.string.label_app), BuildConfig.VERSION_NAME, emphasis = true)
                AboutInfo(
                    stringResource(R.string.label_build),
                    stringResource(
                        if (BuildConfig.OFFICIAL_RELEASE) R.string.build_official else R.string.build_dev,
                    ),
                )
                AboutInfo(stringResource(R.string.label_build_type), BuildConfig.BUILD_TYPE)
                AboutInfo(stringResource(R.string.label_build_time), aboutBuildTime(BuildConfig.BUILD_TIME))
                AboutInfo(stringResource(R.string.label_package), BuildConfig.APPLICATION_ID)
            }
            AboutCard(stringResource(R.string.label_revision)) {
                AboutInfo(
                    stringResource(R.string.label_commit),
                    BuildConfig.GIT_REVISION.ifBlank { "—" } +
                        if (BuildConfig.GIT_DIRTY) " (変更あり)" else "",
                    emphasis = true,
                )
                AboutInfo(
                    stringResource(R.string.label_branch),
                    BuildConfig.GIT_BRANCH.ifBlank { "—" },
                )
            }
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(FolioColors.Surface1)
                        .clickable(role = Role.Button, onClick = onLicenses)
                        .padding(horizontal = 16.dp, vertical = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.label_licenses),
                    color = FolioColors.OnSurface,
                    fontSize = 14.sp,
                )
            }
        }
    }
}

@Composable
private fun AboutCard(
    title: String,
    content: @Composable androidx.compose.foundation.layout.ColumnScope.() -> Unit,
) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .background(FolioColors.Surface1)
                .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = title,
            color = FolioColors.Outline,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
        )
        content()
    }
}

@Composable
private fun AboutInfo(
    label: String,
    value: String,
    emphasis: Boolean = false,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = label,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            modifier = Modifier.width(88.dp),
        )
        Text(
            text = value,
            color = FolioColors.OnSurface,
            fontSize = 13.sp,
            textAlign = TextAlign.End,
            fontWeight = if (emphasis) FontWeight.SemiBold else FontWeight.Normal,
            modifier = Modifier.weight(1f),
        )
    }
}

private fun aboutBuildTime(raw: String): String =
    runCatching {
        java.time.OffsetDateTime
            .parse(raw)
            .format(DateTimeFormatter.ofPattern("yyyy/M/d HH:mm"))
    }.getOrDefault(raw)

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
    onLinkTrace: (Boolean) -> Unit,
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
            Box {
                SettingsRow(
                    title = stringResource(R.string.settings_daily_template),
                    value =
                        state.dailyTemplateId?.let { state.index.page(it)?.title }
                            ?: stringResource(R.string.action_none),
                ) { picker = true }
                DropdownMenu(
                    expanded = picker,
                    onDismissRequest = { picker = false },
                    modifier = Modifier.width(240.dp),
                ) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.action_none)) },
                        onClick = {
                            onSelectDaily(null)
                            picker = false
                        },
                    )
                    for (template in state.pages.filter { it.isTemplate }) {
                        val preview =
                            template.body
                                .lineSequence()
                                .filter { it.isNotBlank() }
                                .take(2)
                                .joinToString(" ")
                        DropdownMenuItem(
                            text = {
                                Column {
                                    Text(
                                        text = template.title.ifEmpty { stringResource(R.string.untitled) },
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    if (preview.isNotEmpty()) {
                                        Text(
                                            text = preview,
                                            color = FolioColors.Outline,
                                            fontSize = 11.sp,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            },
                            onClick = {
                                onSelectDaily(template.id)
                                picker = false
                            },
                        )
                    }
                }
            }
            SettingsSectionLabel(R.string.settings_section_display)
            Box {
                SettingsRow(
                    title = stringResource(R.string.settings_text_size),
                    value = stringResource(textSizeLabel(state.textSize)),
                ) { textSizePicker = true }
                DropdownMenu(
                    expanded = textSizePicker,
                    onDismissRequest = { textSizePicker = false },
                    modifier = Modifier.width(200.dp),
                ) {
                    for (size in BodyTextSize.entries) {
                        DropdownMenuItem(
                            text = {
                                Text(
                                    text = stringResource(textSizeLabel(size)),
                                    color = if (size == state.textSize) FolioColors.Primary else FolioColors.OnSurface,
                                )
                            },
                            onClick = {
                                onSelectTextSize(size)
                                textSizePicker = false
                            },
                        )
                    }
                }
            }
            SettingsSectionLabel(R.string.settings_section_editing)
            SettingsToggle(
                title = stringResource(R.string.settings_list_continuation),
                checked = state.listContinuation,
                onCheckedChange = onListContinuation,
            )
            if (BuildConfig.DEBUG) {
                SettingsToggle(
                    title = stringResource(R.string.settings_link_trace),
                    checked = state.linkTrace,
                    onCheckedChange = onLinkTrace,
                )
            }
            SettingsSectionLabel(R.string.settings_section_sync)
            SettingsRow(
                title = stringResource(R.string.settings_node_status),
                value = statusText(state.status, state.cached),
            ) { onSync() }
            SettingsSectionLabel(R.string.settings_section_about)
            SettingsRow(title = stringResource(R.string.settings_about)) { onAbout() }
            Spacer(Modifier.height(24.dp))
        }
    }}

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
