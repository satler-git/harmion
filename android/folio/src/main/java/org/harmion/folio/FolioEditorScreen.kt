package org.harmion.folio

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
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
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChevronLeft
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material.icons.outlined.Today
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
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
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.harmion.sdk.NodeConflicts
import org.harmion.folio.core.canonicalContentId
import org.harmion.folio.core.TableCellPos
import org.harmion.folio.core.TableEditResult

internal data class TableCellFocus(val segmentIndex: Int, val row: Int, val column: Int)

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

    fun applyTableBody(updated: String) {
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
        applyTableBody(updated)
    }

    fun updateTableBlock(
        segmentIndex: Int,
        row: Int,
        col: Int,
        edit: (String, Int, Int) -> TableEditResult?,
    ): TableCellPos? {
        val (table, body) = currentTable(segmentIndex) ?: run {
            tableError = true
            return null
        }
        val block = body.substring(table.range.start, table.range.end)
        val result = edit(block, row, col) ?: run {
            tableError = true
            return null
        }
        val updated = body.replaceRange(table.range.start, table.range.end, result.text)
        applyTableBody(updated)
        return result.focus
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
        val candidates = index.candidates(title)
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
                val start = layout.segmentStarts.getOrNull(index)
                val length =
                    if (segment is WidgetSegment) segment.end - segment.start else texts[index].text.length
                start != null && segment::class == next::class && start == next.start &&
                    start + length == next.end &&
                    (segment !is CodeSegment || next !is CodeSegment || segment.block.language == next.block.language)
            }
        ) {
            return
        }
        val segmentStart = layout.segmentStarts.getOrNull(focusedSegment) ?: return
        val offset = segmentStart + value.selection.min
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
        val start = layout.segmentStarts.getOrNull(segmentIndex) ?: return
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
        val start = layout.segmentStarts.getOrNull(segmentIndex) ?: return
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
                            index = index,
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
                                canDeleteRow = cell.row > 0 && table.rows.size > 1,
                                canDeleteColumn = columns > 1,
                                onAddRow = {
                                    withTable(cell.segmentIndex) { current, cells, align ->
                                        updateTableBlock(
                                            cell.segmentIndex,
                                            cell.row,
                                            cell.column,
                                            ::insertTableRowBelow,
                                        )?.let { focus ->
                                            activeTableCell = cell.copy(row = focus.row, column = focus.col)
                                        }
                                    }
                                },
                                onDeleteRow = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        updateTableBlock(
                                            cell.segmentIndex,
                                            cell.row,
                                            cell.column,
                                            ::deleteTableRowAt,
                                        )?.let { focus ->
                                            activeTableCell = cell.copy(row = focus.row, column = focus.col)
                                        }
                                    }
                                },
                                onAddColumn = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        updateTableBlock(
                                            cell.segmentIndex,
                                            cell.row,
                                            cell.column,
                                            ::insertTableColumnRight,
                                        )?.let { focus ->
                                            activeTableCell = cell.copy(row = focus.row, column = focus.col)
                                        }
                                    }
                                },
                                onDeleteColumn = {
                                    withTable(cell.segmentIndex) { _, cells, align ->
                                        updateTableBlock(
                                            cell.segmentIndex,
                                            cell.row,
                                            cell.column,
                                            ::deleteTableColumnAt,
                                        )?.let { focus ->
                                            activeTableCell = cell.copy(row = focus.row, column = focus.col)
                                        }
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
