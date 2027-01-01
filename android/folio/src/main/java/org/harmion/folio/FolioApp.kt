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
internal val LINK_PULL_DISTANCE = 48.dp
internal val LINK_PULL_VELOCITY = 600.dp // per second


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
    val saveTooLargeText = stringResource(R.string.state_save_too_large)
    val createFailedText = stringResource(R.string.state_create_failed)
    val draftsUnavailableText = stringResource(R.string.state_drafts_unavailable)
    val newPageTitle = stringResource(R.string.action_new_page)
    var shownOutsideError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(
        state.draftLoadFailed,
        state.saveTooLarge,
        state.saveFailed,
        state.createFailed,
        state.current,
    ) {
        val message =
            when {
                state.draftLoadFailed -> draftsUnavailableText
                // Reported even while the page is open: the draft is not being
                // sent, and the user must learn why (AA-5).
                state.saveTooLarge -> saveTooLargeText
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
                val candidates = state.index.candidates(title)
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
                onSetTimezone = viewModel::setTimezone,
                onSetDayStart = viewModel::setDayStart,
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
