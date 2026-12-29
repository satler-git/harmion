use super::*;

pub(super) const TABLE_COL_MIN: f32 = 120.0;
pub(super) const TABLE_COL_MAX: f32 = 320.0;
pub(super) const TABLE_CELL_PAD_X: f32 = 24.0;
pub(super) const TABLE_CELL_LINE: f32 = 1.5;
pub(super) const TABLE_SOURCE_LINE: f32 = 1.65;
pub(crate) const TABLE_SCROLLBAR_HEIGHT: f32 = 4.0;
pub(crate) const TABLE_SCROLLBAR_HIT_HEIGHT: f32 = 12.0;
pub(super) const TABLE_SCROLLBAR_MARGIN: f32 = 2.0;
pub(super) const TABLE_TOOLBAR_HEIGHT: f32 = 32.0;
pub(super) const TABLE_TOOLBAR_GAP: f32 = 6.0;

#[derive(Clone, Copy)]
pub(super) enum TableToolIcon {
    RowAdd,
    RowDelete,
    ColumnAdd,
    ColumnDelete,
    Source,
}

/// The row/column tool icons match the SVGs in `mockups/folio-desktop/assets/icons`:
/// rows are horizontal bands and columns are vertical bands, with the same
/// plus/minus arm in each orientation.
pub(super) fn table_tool_icon_paths(icon: TableToolIcon) -> &'static [&'static str] {
    match icon {
        TableToolIcon::RowAdd => &[
            "M2 4h13v5H2z",
            "M2 11h13v5H2z",
            "M18 5h2v10h-2z",
            "M14 9h10v2H14z",
        ],
        TableToolIcon::RowDelete => &["M2 4h13v5H2z", "M2 11h13v5H2z", "M14 9h10v2H14z"],
        TableToolIcon::ColumnAdd => &[
            "M4 2h5v12H4z",
            "M11 2h5v12h-5z",
            "M17 13h2v10h-2z",
            "M13 17h10v2H13z",
        ],
        TableToolIcon::ColumnDelete => &["M4 2h5v12H4z", "M11 2h5v12h-5z", "M13 17h10v2H13z"],
        TableToolIcon::Source => &[],
    }
}

/// View-local state of one table block, keyed by its start byte and shared
/// across its widget rebuilds.
pub(super) struct TableUiState {
    owner: Option<Owner>,
    source_mode: Signal<bool>,
    /// True while the source view was opened by a newly established table
    /// rather than by the toolbar toggle. Only this mode closes when focus
    /// leaves the table.
    source_auto: Cell<bool>,
    /// Caret offset in the source draft to restore when the source editor is
    /// first focused after an automatic switch.
    source_caret: Cell<Option<usize>>,
    source_draft: Signal<String>,
    source_trailing_newline: Cell<bool>,
    source_input: NodeRef,
    source_editor: EditorRef,
    root: NodeRef,
    active: Signal<Option<TableCellPos>>,
    viewport: NodeRef,
    /// The rendered outer width of the table viewport, in logical pixels.
    viewport_width: Signal<f32>,
    /// The content width the table viewport measured after layout, in logical pixels.
    content_width: Signal<f32>,
    /// The viewport's inner (padding box) width as laid out, in logical pixels.
    inner_width: Signal<f32>,
    /// The native horizontal scroll offset mirrored for painting the scrollbar.
    scroll_x: Signal<f32>,
    /// Fractional logical pixels carried between scroll events over the custom bar.
    bar_scroll_rest: Cell<f32>,
    /// Whether the pointer is over the custom scrollbar's hit area.
    scrollbar_hover: Signal<bool>,
    /// Fraction of the scrollbar track under the pointer while dragging.
    scrollbar_drag: Signal<Option<f32>>,
    /// Whether any cell of this table currently has keyboard focus.
    focused: Signal<bool>,
    cell_drafts: RefCell<HashMap<usize, Signal<String>>>,
    cell_focus: RefCell<HashMap<usize, Signal<bool>>>,
    cell_refs: RefCell<HashMap<usize, NodeRef>>,
}

pub(super) fn owned_value<T>(owner: Option<Owner>, f: impl FnOnce() -> T) -> T {
    match owner {
        Some(owner) => owner.with(f),
        None => f(),
    }
}

impl TableUiState {
    pub(super) fn new(owner: Option<Owner>) -> Self {
        Self {
            owner,
            source_mode: owned_value(owner, || signal(false)),
            source_auto: Cell::new(false),
            source_caret: Cell::new(None),
            source_draft: owned_value(owner, || signal(String::new())),
            source_trailing_newline: Cell::new(false),
            source_input: owned_value(owner, node_ref),
            source_editor: owned_value(owner, editor_ref),
            root: owned_value(owner, node_ref),
            active: owned_value(owner, || signal(None)),
            viewport: owned_value(owner, node_ref),
            viewport_width: owned_value(owner, || signal(800.0_f32)),
            content_width: owned_value(owner, || signal(0.0_f32)),
            inner_width: owned_value(owner, || signal(0.0_f32)),
            scroll_x: owned_value(owner, || signal(0.0_f32)),
            bar_scroll_rest: Cell::new(0.0),
            scrollbar_hover: owned_value(owner, || signal(false)),
            scrollbar_drag: owned_value(owner, || signal(None)),
            focused: owned_value(owner, || signal(false)),
            cell_drafts: RefCell::new(HashMap::new()),
            cell_focus: RefCell::new(HashMap::new()),
            cell_refs: RefCell::new(HashMap::new()),
        }
    }

    fn cell_draft(&self, index: usize, text: &str) -> Signal<String> {
        if let Some(draft) = self.cell_drafts.borrow().get(&index).copied() {
            if draft.get_untracked() != text {
                draft.set(text.to_owned());
            }
            return draft;
        }
        let draft = owned_value(self.owner, || signal(text.to_owned()));
        self.cell_drafts.borrow_mut().insert(index, draft);
        draft
    }

    fn cell_focus(&self, index: usize) -> Signal<bool> {
        if let Some(focus) = self.cell_focus.borrow().get(&index).copied() {
            if focus.get_untracked() {
                focus.set(false);
            }
            return focus;
        }
        let focus = owned_value(self.owner, || signal(false));
        self.cell_focus.borrow_mut().insert(index, focus);
        focus
    }

    fn cell_ref(&self, index: usize) -> NodeRef {
        if let Some(reference) = self.cell_refs.borrow().get(&index).copied() {
            return reference;
        }
        let reference = owned_value(self.owner, node_ref);
        self.cell_refs.borrow_mut().insert(index, reference);
        reference
    }

    /// Whether the keyboard focus is on one of this table's cell inputs.
    fn cell_focused(&self) -> bool {
        anti_webui::core::tree::with_doc(|document| {
            let focused = document.state.focused;
            focused.is_some()
                && self
                    .cell_refs
                    .borrow()
                    .values()
                    .any(|reference| reference.get() == focused)
        })
    }

    /// The table block with the active cell's uncommitted draft applied, so a
    /// toolbar click that blurred the cell can combine both edits.
    fn block_with_active_draft(&self, block: &str) -> String {
        let Some(position) = self.active.get_untracked() else {
            return block.to_owned();
        };
        let Some(table) = parse_markdown_table(block) else {
            return block.to_owned();
        };
        let columns = table.column_count().max(1);
        if position.row >= table.rows.len() || position.col >= columns {
            return block.to_owned();
        }
        let index = position.row * columns + position.col;
        let Some(draft) = self.cell_drafts.borrow().get(&index).copied() else {
            return block.to_owned();
        };
        let draft = draft.get_untracked();
        let current = &table.rows[position.row][position.col];
        if unescape_table_cell(current) == draft {
            return block.to_owned();
        }
        update_table_cell(block, position, &draft)
            .map_or_else(|| block.to_owned(), |result| result.text)
    }
}

#[derive(Clone)]
pub(super) struct TableContext {
    start: usize,
    block_start: usize,
    block_end: usize,
    editor: EditorRef,
    source: Signal<String>,
    line_height: f32,
    focus: CellFocus,
    state: Rc<TableUiState>,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    titles: TitleSet,
}

impl TableContext {
    fn block_source(&self) -> Option<String> {
        self.editor.with(|data| {
            data.text
                .get(self.block_start..self.block_end)
                .map(str::to_owned)
        })?
    }

    fn current_table(&self) -> Option<TableBlock> {
        let block = self.block_source()?;
        let document = parse_document(&block).ok()?;
        document
            .blocks
            .into_iter()
            .find_map(|block| match block.kind {
                BlockKind::Table(table) => Some(table),
                _ => None,
            })
    }

    /// Whether this table is the final block of the document with no body line
    /// after it. A document ending in a newline already has an empty line after
    /// the table, so it does not need an escape line.
    fn is_document_tail(&self, text: &str) -> bool {
        if text.is_empty() || text.ends_with('\n') {
            return false;
        }
        self.table_extent(text)
            .is_some_and(|(_, end_line)| end_line == text.split('\n').count())
    }

    /// Whether this table is the first block of the document with no body
    /// line before it.
    fn is_document_head(&self, text: &str) -> bool {
        !text.is_empty() && self.block_start == 0 && self.table_extent(text).is_some()
    }

    /// The end byte and 1-based end line of this table block in `text`.
    fn table_extent(&self, text: &str) -> Option<(usize, usize)> {
        let document = parse_document(text).ok()?;
        document
            .blocks
            .into_iter()
            .find(|block| {
                block.start == self.block_start && matches!(block.kind, BlockKind::Table(_))
            })
            .map(|block| (block.end, block.end_line))
    }

    /// Commits the active cell's uncommitted draft, if there is one.
    fn commit_active_draft(&self) {
        let Some(block) = self.block_source() else {
            return;
        };
        let updated = self.state.block_with_active_draft(&block);
        if updated != block {
            self.focus.clear_restore();
            self.editor
                .replace(self.block_start..self.block_end, &updated);
        }
    }

    /// The trailing-table escape: commit any cell draft, append one empty line
    /// at the document end, and focus its caret. Returns false unless this
    /// table is the last thing in the document.
    fn escape_to_trailing_line(&self) -> bool {
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        if !self.is_document_tail(&text) {
            return false;
        }
        self.commit_active_draft();
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        let end = text.len();
        self.state.active.set(None);
        self.focus.clear_restore();
        self.editor
            .replace_and_select(end..end, "\n", end + 1, end + 1);
        self.editor.focus();
        true
    }

    /// Leaves the table downward from its last row: commits any cell draft,
    /// moves to the line after the table when one exists, or appends an empty
    /// trailing line when the table is the document's last line.
    fn leave_table_down(&self) -> bool {
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        if self.table_extent(&text).is_none() {
            return false;
        }
        self.commit_active_draft();
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        let Some((block_end, end_line)) = self.table_extent(&text) else {
            return false;
        };
        let line_count = text.split('\n').count();
        self.state.active.set(None);
        self.focus.clear_restore();
        if end_line < line_count {
            // The next line already exists (including the empty line left by
            // a saved trailing newline): move there without editing.
            self.editor.select(block_end, block_end);
        } else if !text.ends_with('\n') {
            let end = text.len();
            self.editor
                .replace_and_select(end..end, "\n", end + 1, end + 1);
        } else {
            return false;
        }
        self.editor.focus();
        true
    }

    fn apply_block_text(&self, new_block: &str, focus: Option<TableCellPos>) -> bool {
        self.apply_block_text_with_caret(new_block, focus, None)
    }

    fn apply_block_text_with_caret(
        &self,
        new_block: &str,
        focus: Option<TableCellPos>,
        caret: Option<CellCaret>,
    ) -> bool {
        let Some(table) = parse_markdown_table(new_block) else {
            return false;
        };
        let columns = table.column_count().max(1);
        if let Some(position) = focus
            && position.row < table.rows.len()
            && position.col < columns
        {
            self.focus.set_restore(
                Some(CellKey {
                    table: self.start,
                    index: position.row * columns + position.col,
                }),
                caret,
            );
        }
        self.editor
            .replace(self.block_start..self.block_end, new_block);
        true
    }

    fn commit_cell_text(
        &self,
        position: TableCellPos,
        expected: &str,
        draft: &str,
        target: Option<TableCellPos>,
    ) -> bool {
        self.commit_cell_text_with_caret(position, expected, draft, target, None)
    }

    fn commit_cell_text_with_caret(
        &self,
        position: TableCellPos,
        expected: &str,
        draft: &str,
        target: Option<TableCellPos>,
        caret: Option<CellCaret>,
    ) -> bool {
        let Some(block) = self.block_source() else {
            return false;
        };
        let Some(table) = parse_markdown_table(&block) else {
            return false;
        };
        let Some(current) = table
            .rows
            .get(position.row)
            .and_then(|row| row.get(position.col))
        else {
            return false;
        };
        if current != expected {
            return false;
        }
        let columns = self.current_table().map_or_else(
            || table.column_count().max(1),
            |table| table_columns(&table),
        );
        let changed = unescape_table_cell(current) != draft;
        let next_block = if changed {
            match update_table_cell(&block, position, draft) {
                Some(result) => result.text,
                None => return false,
            }
        } else {
            block
        };
        match target {
            Some(target) => {
                if changed {
                    self.apply_block_text_with_caret(&next_block, Some(target), caret);
                } else {
                    self.focus.focus_key_with_caret(
                        CellKey {
                            table: self.start,
                            index: target.row * columns + target.col,
                        },
                        caret,
                    );
                }
            }
            None => {
                if changed {
                    self.apply_block_text(&next_block, None);
                }
            }
        }
        true
    }

    fn leave_cell_for_editor(&self, offset: usize) {
        self.state.active.set(None);
        self.focus.clear_restore();
        self.editor.select(offset, offset);
        self.editor.focus();
    }

    fn insert_leading_line(&self) {
        self.state.active.set(None);
        self.focus.clear_restore();
        self.editor.replace_and_select(0..0, "\n", 0, 0);
        self.editor.focus();
    }

    /// Commits the header cell's draft and makes a new empty first line for a
    /// document that starts with this table.
    fn escape_to_leading_line(&self, position: TableCellPos, expected: &str, draft: &str) -> bool {
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        if self.block_start != 0 || self.table_extent(&text).is_none() {
            return false;
        }
        if !self.commit_cell_text(position, expected, draft, None) {
            return false;
        }
        self.insert_leading_line();
        true
    }

    /// Commits any active cell draft and inserts one empty line before a
    /// document-start table, moving focus and the caret to that line.
    fn escape_to_document_start_line(&self) -> bool {
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        if !self.is_document_head(&text) {
            return false;
        }
        self.commit_active_draft();
        self.insert_leading_line();
        true
    }

    /// Commit the cell draft and leave for the line before the table, at its end.
    fn escape_before_table(&self, position: TableCellPos, expected: &str, draft: &str) -> bool {
        let Some(offset) = self.block_start.checked_sub(1) else {
            return false;
        };
        if !self.commit_cell_text(position, expected, draft, None) {
            return false;
        }
        self.leave_cell_for_editor(offset);
        true
    }

    /// Commit the cell draft and leave for the line after the table, at its start.
    fn escape_after_table(&self, position: TableCellPos, expected: &str, draft: &str) -> bool {
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        let Some((_, end_line)) = self.table_extent(&text) else {
            return false;
        };
        if end_line >= text.split('\n').count() {
            return false;
        }
        if !self.commit_cell_text(position, expected, draft, None) {
            return false;
        }
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        let Some((block_end, _)) = self.table_extent(&text) else {
            return false;
        };
        self.leave_cell_for_editor(block_end);
        true
    }

    /// Handles an unmodified arrow key inside a cell. Returns true when the
    /// key moved to another cell or left the table and must not reach the
    /// cell's built-in caret motion.
    fn cell_arrow(&self, position: TableCellPos, expected: &str, draft: &str, key: &Key) -> bool {
        if !focused_edit_caret_collapsed() {
            return false;
        }
        let Some(block) = self.block_source() else {
            return false;
        };
        let Some(parsed) = parse_markdown_table(&block) else {
            return false;
        };
        let Some(current) = parsed
            .rows
            .get(position.row)
            .and_then(|row| row.get(position.col))
        else {
            return false;
        };
        if current != expected {
            return false;
        }
        let Some(table) = self.current_table() else {
            return false;
        };
        let last_row = table.rows.len().saturating_sub(1);
        let row_columns = table
            .rows
            .get(position.row)
            .map_or(0, |row| row.cells.len());
        if position.col >= row_columns || table.rows.is_empty() {
            return false;
        }
        let move_to = |target: TableCellPos, caret: Option<CellCaret>| {
            self.commit_cell_text_with_caret(position, expected, draft, Some(target), caret)
        };
        match key {
            Key::Named(NamedKey::ArrowUp) => {
                if !focused_edit_caret_on_first_line() {
                    return false;
                }
                if position.row == 0 {
                    if self.block_start == 0 {
                        return self.escape_to_leading_line(position, expected, draft);
                    } else {
                        self.escape_before_table(position, expected, draft);
                    }
                    return true;
                }
                let Some(target) = clamped_table_cell(&table, position.row - 1, position.col)
                else {
                    return false;
                };
                move_to(target, None)
            }
            Key::Named(NamedKey::ArrowDown) => {
                if !focused_edit_caret_on_last_line() {
                    return false;
                }
                if position.row >= last_row {
                    return self.leave_table_down();
                }
                let Some(target) = clamped_table_cell(&table, position.row + 1, position.col)
                else {
                    return false;
                };
                move_to(target, None)
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if !focused_edit_caret_at_start() {
                    return false;
                }
                if position.col > 0 {
                    return move_to(
                        TableCellPos {
                            row: position.row,
                            col: position.col - 1,
                        },
                        Some(CellCaret::End),
                    );
                }
                if position.row > 0 {
                    let Some(previous) = table.rows.get(position.row - 1) else {
                        return false;
                    };
                    let Some(last_column) = previous.cells.len().checked_sub(1) else {
                        return false;
                    };
                    return move_to(
                        TableCellPos {
                            row: position.row - 1,
                            col: last_column,
                        },
                        Some(CellCaret::End),
                    );
                }
                if self.block_start > 0 {
                    self.escape_before_table(position, expected, draft);
                }
                true
            }
            Key::Named(NamedKey::ArrowRight) => {
                if !focused_edit_caret_at_end() {
                    return false;
                }
                if position.col + 1 < row_columns {
                    return move_to(
                        TableCellPos {
                            row: position.row,
                            col: position.col + 1,
                        },
                        Some(CellCaret::Start),
                    );
                }
                if position.row < last_row {
                    let Some(next) = table.rows.get(position.row + 1) else {
                        return false;
                    };
                    if next.cells.is_empty() {
                        return false;
                    }
                    return move_to(
                        TableCellPos {
                            row: position.row + 1,
                            col: 0,
                        },
                        Some(CellCaret::Start),
                    );
                }
                // The document-end table has no line after it: stay at the
                // cell's end without inserting anything or dirtying the buffer.
                self.escape_after_table(position, expected, draft);
                true
            }
            _ => false,
        }
    }

    fn tab_from_cell(&self, position: TableCellPos, expected: &str, draft: &str, backwards: bool) {
        let Some(block) = self.block_source() else {
            return;
        };
        let Some(table) = parse_markdown_table(&block) else {
            return;
        };
        let Some(current) = table
            .rows
            .get(position.row)
            .and_then(|row| row.get(position.col))
        else {
            return;
        };
        if current != expected {
            return;
        }
        let columns = table.column_count().max(1);
        let rows = table.rows.len().max(1);
        let index = position.row * columns + position.col;
        let last_index = rows * columns - 1;
        let changed = unescape_table_cell(current) != draft;
        if backwards {
            let target_index = if index == 0 { last_index } else { index - 1 };
            let target = TableCellPos {
                row: target_index / columns,
                col: target_index % columns,
            };
            if changed {
                if let Some(result) = update_table_cell(&block, position, draft) {
                    self.apply_block_text(&result.text, Some(target));
                }
            } else {
                self.focus.focus_key(CellKey {
                    table: self.start,
                    index: target_index,
                });
            }
            return;
        }
        if index < last_index {
            let target_index = index + 1;
            let target = TableCellPos {
                row: target_index / columns,
                col: target_index % columns,
            };
            if changed {
                if let Some(result) = update_table_cell(&block, position, draft) {
                    self.apply_block_text(&result.text, Some(target));
                }
            } else {
                self.focus.focus_key(CellKey {
                    table: self.start,
                    index: target_index,
                });
            }
            return;
        }
        // The last cell of the last row: commit the edit and append a row,
        // then focus the new row's first cell (design §5.9).
        let edited = if changed {
            match update_table_cell(&block, position, draft) {
                Some(result) => result.text,
                None => return,
            }
        } else {
            block
        };
        let Some(result) = insert_table_row(&edited, position, RowPosition::Below) else {
            return;
        };
        let target = TableCellPos {
            row: result.focus.row,
            col: 0,
        };
        self.apply_block_text(&result.text, Some(target));
    }

    fn table_block_for_toolbar(&self) -> Option<String> {
        let block = self.block_source()?;
        Some(self.state.block_with_active_draft(&block))
    }

    fn insert_row_below(&self, position: TableCellPos) {
        let Some(block) = self.table_block_for_toolbar() else {
            return;
        };
        if let Some(result) = insert_table_row(&block, position, RowPosition::Below) {
            self.apply_block_text(&result.text, Some(result.focus));
        }
    }

    fn delete_row(&self, position: TableCellPos) {
        let Some(block) = self.table_block_for_toolbar() else {
            return;
        };
        if let Some(result) = delete_table_row(&block, position) {
            self.apply_block_text(&result.text, Some(result.focus));
        }
    }

    fn insert_column_right(&self, position: TableCellPos) {
        let Some(block) = self.table_block_for_toolbar() else {
            return;
        };
        if let Some(result) = insert_table_column(&block, position, ColumnPosition::Right) {
            self.apply_block_text(&result.text, Some(result.focus));
        }
    }

    fn delete_column(&self, position: TableCellPos) {
        let Some(block) = self.table_block_for_toolbar() else {
            return;
        };
        if let Some(result) = delete_table_column(&block, position) {
            self.apply_block_text(&result.text, Some(result.focus));
        }
    }

    /// Writes the source draft back to the body block. The draft can be
    /// temporarily invalid Markdown while the user is typing; it is applied
    /// only when the source view closes. Returns the byte offset just after
    /// the committed block in the body, whether or not the text changed.
    fn commit_source_draft(&self) -> usize {
        let draft = self.state.source_draft.get_untracked();
        let mut replacement = draft;
        if self.state.source_trailing_newline.get() && !replacement.ends_with('\n') {
            replacement.push('\n');
        }
        let new_end = self.block_start + replacement.len();
        if let Some(block) = self.block_source()
            && block != replacement
        {
            self.focus.clear_restore();
            self.editor
                .replace(self.block_start..self.block_end, &replacement);
        }
        new_end
    }

    /// Commits the source draft and leaves the source view, restoring the
    /// table UI.
    fn close_source_view(&self) -> usize {
        let new_end = self.commit_source_draft();
        self.state.source_auto.set(false);
        self.state.source_caret.set(None);
        self.state.source_mode.set(false);
        new_end
    }

    /// An automatically opened source view closes when keyboard focus leaves
    /// this table. A manual source view stays open until the toolbar toggles it
    /// off, matching the existing design.
    fn release_auto_source(&self) {
        if !self.state.source_mode.get_untracked() || !self.state.source_auto.get() {
            return;
        }
        self.close_source_view();
    }

    /// Whether the source editor caret is on the first or last visual line of
    /// its logical line. Compare the caret's laid-out y with the real text
    /// start or end, not the row's virtual trailing space or a stale layout.
    fn source_caret_on_visual_edge(&self, last: bool) -> bool {
        let Some((caret, len, empty, line_index, line_count, line_len)) =
            self.state.source_editor.with(|data| {
                let line_index = data.line_of(data.focus);
                let line = data.line(line_index);
                (
                    data.focus,
                    data.text.len(),
                    data.text.is_empty(),
                    line_index,
                    data.line_count(),
                    line.end - line.start,
                )
            })
        else {
            return false;
        };
        if empty {
            return true;
        }
        if last {
            if caret == len {
                return true;
            }
            if line_index + 1 != line_count {
                return false;
            }
        } else {
            if caret == 0 {
                return true;
            }
            if line_index != 0 {
                return false;
            }
        }
        let Some(editor_id) = self.state.source_input.get() else {
            return false;
        };
        let edge = if last { line_len } else { 0 };
        anti_webui::core::tree::with_doc(|document| {
            let host = document.get(editor_id)?;
            let mut stack = host.children.clone();
            while let Some(id) = stack.pop() {
                let Some(node) = document.get(id) else {
                    continue;
                };
                if let anti_webui::core::tree::NodeKind::Text(text) = &node.kind
                    && let Some(row) = &text.row
                    && row.host == editor_id
                    && let Some(current) = row.caret
                {
                    let edge_display = row.to_display(edge);
                    let current_y = text
                        .layout
                        .caret_rect(current, anti_webui::core::text::Affinity::Downstream, 1)
                        .y;
                    let edge_y = text
                        .layout
                        .caret_rect(
                            edge_display,
                            anti_webui::core::text::Affinity::Downstream,
                            1,
                        )
                        .y;
                    return Some(current_y == edge_y);
                }
                stack.extend(node.children.iter().copied());
            }
            None
        })
        .unwrap_or(false)
    }

    /// Whether the source editor caret is on the first visual line of the
    /// source text.
    fn source_caret_on_first_visual_line(&self) -> bool {
        self.source_caret_on_visual_edge(false)
    }

    /// Whether the source editor caret is on the last visual line of the
    /// source text.
    fn source_caret_on_last_visual_line(&self) -> bool {
        self.source_caret_on_visual_edge(true)
    }

    /// Selects `offset` in the body editor and queues its focus. The editor's
    /// normal caret scrolling brings the target line into view, matching cell
    /// escape.
    fn focus_body_at(&self, offset: usize) {
        self.editor.select(offset, offset);
        self.editor.focus();
    }

    /// Commits the source draft and moves to the body line before (`before`)
    /// or after the table. A table at the document edge gets one empty line.
    fn leave_source_for_body(&self, before: bool) -> bool {
        if self.block_source().is_none() {
            return false;
        }
        let new_end = self.close_source_view();
        self.state.active.set(None);
        self.focus.clear_restore();
        let Some(text) = self.editor.with(|data| data.text.to_string()) else {
            return false;
        };
        if before {
            if self.block_start == 0 {
                self.editor.replace_and_select(0..0, "\n", 0, 0);
                self.editor.focus();
            } else {
                self.focus_body_at(self.block_start - 1);
            }
            return true;
        }
        // `new_end` is the end of the committed source replacement even when
        // the draft is no longer valid table source. A following byte means
        // an existing line; at EOF, a trailing newline already supplies the
        // empty final line. Only a table ending without a newline inserts one.
        let end = new_end.min(text.len());
        if end < text.len() {
            self.focus_body_at(end);
        } else if text.ends_with('\n') {
            self.focus_body_at(text.len());
        } else {
            let at = text.len();
            self.editor.replace_and_select(at..at, "\n", at + 1, at + 1);
            self.editor.focus();
        }
        true
    }

    /// Handles an unmodified arrow key at the edge of the source editor.
    /// Returns true when the key committed the source and left the table.
    fn source_arrow_escape(&self, key: &Key) -> bool {
        if !self.state.source_mode.get_untracked() {
            return false;
        }
        if self
            .state
            .source_editor
            .with(|data| data.preedit.is_some())
            .unwrap_or(true)
        {
            return false;
        }
        if text_selection_active(self.state.source_editor) {
            return false;
        }
        let Some((caret, len)) = self
            .state
            .source_editor
            .with(|data| (data.focus, data.text.len()))
        else {
            return false;
        };
        let triggered = match key {
            Key::Named(NamedKey::ArrowUp) => self.source_caret_on_first_visual_line(),
            Key::Named(NamedKey::ArrowLeft) => caret == 0,
            Key::Named(NamedKey::ArrowDown) => self.source_caret_on_last_visual_line(),
            Key::Named(NamedKey::ArrowRight) => caret == len,
            _ => return false,
        };
        if !triggered {
            return false;
        }
        let upward = matches!(key, Key::Named(NamedKey::ArrowUp | NamedKey::ArrowLeft));
        self.leave_source_for_body(upward)
    }

    fn toggle_source(&self) {
        if self.state.source_mode.get_untracked() {
            self.close_source_view();
            self.editor.focus();
        } else {
            let Some(original) = self.block_source() else {
                return;
            };
            let block = self.state.block_with_active_draft(&original);
            if block != original {
                self.focus.clear_restore();
                self.editor
                    .replace(self.block_start..self.block_end, &block);
            }
            let trailing = block.ends_with('\n');
            self.state.source_trailing_newline.set(trailing);
            let shown = if trailing {
                &block[..block.len() - 1]
            } else {
                block.as_str()
            };
            self.state.source_auto.set(false);
            self.state.source_caret.set(None);
            self.state.source_draft.set(shown.to_owned());
            self.state.active.set(None);
            self.state.source_mode.set(true);
        }
    }
}

/// Switch a newly established table to the Markdown source view when a normal
/// body edit leaves the caret inside it. Existing tables and tables formed
/// away from the caret keep the normal table UI.
pub(super) fn auto_enter_table_source(
    editor: EditorRef,
    source: Signal<String>,
    host: NodeRef,
    focus: &CellFocus,
    edit: &TextEdit,
    previous_selection: Option<(usize, usize)>,
) {
    let Some(host_id) = host.get() else {
        return;
    };
    let Some((text, anchor, caret, preedit)) = editor.with(|data| {
        (
            data.text.to_string(),
            data.anchor,
            data.focus,
            data.preedit.is_some(),
        )
    }) else {
        return;
    };
    if preedit || anchor != caret {
        return;
    }
    let Some((prior_anchor, prior_focus)) = previous_selection else {
        return;
    };
    let (selection_start, selection_end) =
        (prior_anchor.min(prior_focus), prior_anchor.max(prior_focus));
    // Only an insertion at the user's caret can establish a table for the
    // editor the user is typing in. Cell commits, trailing-line helpers, and
    // undo paths edit the body programmatically and keep the regular table UI.
    if edit.new_end <= edit.start
        || edit.start != selection_start
        || edit.old_end != selection_end
        || caret != edit.new_end
    {
        return;
    }
    let previous = source.get_untracked();
    // A value effect from outside updates the editor while the signal already
    // holds the new text. Only a local body edit still has the old signal
    // value here, before `after_edit` publishes the new text.
    if previous == text {
        return;
    }
    if anti_webui::core::tree::with_doc(|document| document.state.focused) != Some(host_id) {
        return;
    }
    let Ok(old_document) = parse_document(&previous) else {
        return;
    };
    let Ok(new_document) = parse_document(&text) else {
        return;
    };
    for block in &new_document.blocks {
        let BlockKind::Table(_) = &block.kind else {
            continue;
        };
        let ends_with_newline = text[..block.end].ends_with('\n');
        let visible_end = if ends_with_newline {
            block.end - 1
        } else {
            block.end
        };
        if caret < block.start || caret > visible_end {
            continue;
        }
        let table_text = &text[block.start..block.end];
        // Match the table's own source, not its byte range: an edit above an
        // existing table shifts its range while the table itself is unchanged.
        let was_table = old_document.blocks.iter().any(|old| {
            matches!(old.kind, BlockKind::Table(_))
                && previous.get(old.start..old.end) == Some(table_text)
        });
        if was_table {
            continue;
        }
        let block_text = &text[block.start..block.end];
        let trailing = block_text.ends_with('\n');
        let shown = if trailing {
            &block_text[..block_text.len() - 1]
        } else {
            block_text
        };
        let state = focus.table_state(block.start);
        let offset = caret.saturating_sub(block.start).min(shown.len());
        state.source_auto.set(true);
        state.source_trailing_newline.set(trailing);
        state.source_caret.set(Some(offset));
        state.source_draft.set(shown.to_owned());
        state.active.set(None);
        state.source_mode.set(true);
        return;
    }
}

pub(super) fn focused_edit_in_preedit() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.get(id))
            .is_some_and(|node| {
                matches!(
                    &node.kind,
                    anti_webui::core::tree::NodeKind::Edit(edit) if edit.preedit.is_some()
                )
            })
    })
}

/// Whether the focused node is an editor or edit with an IME composition.
pub(super) fn focused_editor_in_preedit() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.get(id))
            .is_some_and(|node| match &node.kind {
                anti_webui::core::tree::NodeKind::Edit(edit) => edit.preedit.is_some(),
                anti_webui::core::tree::NodeKind::Editor(editor) => editor.preedit.is_some(),
                _ => false,
            })
    })
}

/// Whether this editor or a focused table cell currently has a text selection.
pub(super) fn text_selection_active(editor: EditorRef) -> bool {
    editor
        .with(|data| data.anchor != data.focus)
        .unwrap_or(false)
        || anti_webui::core::tree::with_doc(|document| {
            document.state.selection.is_some()
                || document
                    .state
                    .focused
                    .and_then(|id| document.get(id))
                    .is_some_and(|node| match &node.kind {
                        anti_webui::core::tree::NodeKind::Edit(edit) => edit.has_selection(),
                        _ => false,
                    })
        })
}

/// Whether the focused table cell's caret is on its last visual line, so Down
/// has nowhere left to go inside the cell before leaving the table.
pub(super) fn focused_edit_caret_on_last_line() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        let Some(id) = document.state.focused else {
            return true;
        };
        let Some(node) = document.get(id) else {
            return true;
        };
        let anti_webui::core::tree::NodeKind::Edit(edit) = &node.kind else {
            return true;
        };
        if edit.layout.layout.text_len() == 0 {
            return true;
        }
        let caret = edit.caret_rect(1);
        let end = edit.layout.caret_rect(
            edit.to_display(edit.text.len()),
            anti_webui::core::text::Affinity::Downstream,
            1,
        );
        caret.y == end.y
    })
}

/// Whether the focused table cell's caret is on its first visual line.
pub(super) fn focused_edit_caret_on_first_line() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        let Some(id) = document.state.focused else {
            return true;
        };
        let Some(node) = document.get(id) else {
            return true;
        };
        let anti_webui::core::tree::NodeKind::Edit(edit) = &node.kind else {
            return true;
        };
        if edit.layout.layout.text_len() == 0 {
            return true;
        }
        let caret = edit.caret_rect(1);
        let start = edit.layout.caret_rect(
            edit.to_display(0),
            anti_webui::core::text::Affinity::Downstream,
            1,
        );
        caret.y == start.y
    })
}

/// Whether the focused cell has a collapsed caret at its first byte.
pub(super) fn focused_edit_caret_at_start() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.get(id))
            .and_then(|node| match &node.kind {
                anti_webui::core::tree::NodeKind::Edit(edit) => {
                    Some(edit.anchor == edit.focus && edit.focus == 0)
                }
                _ => None,
            })
            .unwrap_or(false)
    })
}

/// Whether the focused cell has a collapsed caret (no text selection).
pub(super) fn focused_edit_caret_collapsed() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.get(id))
            .and_then(|node| match &node.kind {
                anti_webui::core::tree::NodeKind::Edit(edit) => Some(edit.anchor == edit.focus),
                _ => None,
            })
            .unwrap_or(false)
    })
}

/// Whether the focused cell has a collapsed caret at its last byte.
pub(super) fn focused_edit_caret_at_end() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.get(id))
            .and_then(|node| match &node.kind {
                anti_webui::core::tree::NodeKind::Edit(edit) => {
                    Some(edit.anchor == edit.focus && edit.focus == edit.text.len())
                }
                _ => None,
            })
            .unwrap_or(false)
    })
}

pub(super) fn table_columns(table: &TableBlock) -> usize {
    table
        .rows
        .iter()
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(0)
        .max(1)
}

/// The same row and column, clamped to the cells a malformed row actually has.
pub(super) fn clamped_table_cell(
    table: &TableBlock,
    row: usize,
    col: usize,
) -> Option<TableCellPos> {
    let row_cells = table.rows.get(row)?.cells.len();
    if row_cells == 0 {
        return None;
    }
    Some(TableCellPos {
        row,
        col: col.min(row_cells - 1),
    })
}

pub(super) fn table_entry_target_line(start_line: usize, end_line: usize, up: bool) -> usize {
    if up { end_line - 1 } else { start_line - 1 }
}

/// Enter the table immediately above (`up`) or below the body caret via an
/// unmodified vertical arrow. Only a collapsed caret on the visual edge next
/// to the table takes the move.
pub(super) fn enter_table_from_body(
    editor: EditorRef,
    host: NodeRef,
    focus: &CellFocus,
    up: bool,
    folded: Option<Signal<Vec<usize>>>,
) -> bool {
    let Some(host_id) = host.get() else {
        return false;
    };
    let Some((text, anchor, caret, preedit)) = editor.with(|data| {
        (
            data.text.to_string(),
            data.anchor,
            data.focus,
            data.preedit.is_some(),
        )
    }) else {
        return false;
    };
    if preedit || anchor != caret {
        return false;
    }
    if anti_webui::core::tree::with_doc(|document| document.state.focused) != Some(host_id) {
        return false;
    }
    let at_edge = if up {
        editor.caret_on_first_visual_line()
    } else {
        editor.caret_on_last_visual_line()
    };
    if !at_edge {
        return false;
    }
    let caret_line = line_index_of(&text, caret);
    let hidden: BTreeSet<usize> = folded
        .map(|signal| signal.get_untracked())
        .map(|folds| hidden_line_indices(&text, &folds).into_iter().collect())
        .unwrap_or_default();
    let Ok(document) = parse_document(&text) else {
        return false;
    };
    let Some((start, table, table_line)) = document.blocks.iter().find_map(|block| {
        let BlockKind::Table(table) = &block.kind else {
            return None;
        };
        let adjacent = if up {
            let last = block.end_line - 1;
            caret_line > last && (last + 1..caret_line).all(|line| hidden.contains(&line))
        } else {
            let first = block.start_line - 1;
            first > caret_line && (caret_line + 1..first).all(|line| hidden.contains(&line))
        };
        let target_line = table_entry_target_line(block.start_line, block.end_line, up);
        adjacent.then(|| (block.start, table.clone(), target_line))
    }) else {
        return false;
    };
    if table.rows.is_empty() {
        return false;
    }
    let row = if up { table.rows.len() - 1 } else { 0 };
    if table.rows[row].cells.is_empty() {
        return false;
    }
    let columns = table_columns(&table);
    let key = CellKey {
        table: start,
        index: row * columns,
    };
    if focus
        .tables
        .borrow()
        .get(&start)
        .is_some_and(|state| state.source_mode.get_untracked())
    {
        return false;
    }
    let live = focus.refs.borrow().get(&key).is_some_and(|reference| {
        reference.get().is_some_and(|id| {
            anti_webui::core::tree::with_doc(|document| document.get(id).is_some())
        })
    });
    if !live {
        // The table row has no nodes yet (it was scrolled out of view, or
        // never built). Bring its lines into view and let the rebuild focus
        // the cell when it registers.
        focus.set_restore(Some(key), Some(CellCaret::Start));
        editor.reveal_line(table_line);
        return true;
    }
    focus.focus_key_with_caret(key, Some(CellCaret::Start));
    true
}

pub(super) fn caret_at_line_start(text: &str, caret: usize) -> bool {
    caret == 0 || text.as_bytes().get(caret - 1) == Some(&b'\n')
}

pub(super) fn caret_at_line_end(text: &str, caret: usize) -> bool {
    caret == text.len() || text.as_bytes().get(caret) == Some(&b'\n')
}

/// Enter the table next to the caret with an unmodified horizontal arrow.
///
/// `left` means ArrowLeft at the start of the line after a table, which lands
/// at the end of the table's last cell. Otherwise ArrowRight at the end of the
/// line before a table lands at the start of the header's first cell. Only a
/// collapsed caret on the exact byte edge takes the move.
pub(super) fn enter_table_horizontally(
    editor: EditorRef,
    host: NodeRef,
    focus: &CellFocus,
    left: bool,
    folded: Option<Signal<Vec<usize>>>,
) -> bool {
    let Some(host_id) = host.get() else {
        return false;
    };
    let Some((text, caret, preedit)) =
        editor.with(|data| (data.text.to_string(), data.focus, data.preedit.is_some()))
    else {
        return false;
    };
    if preedit || text_selection_active(editor) {
        return false;
    }
    if anti_webui::core::tree::with_doc(|document| document.state.focused) != Some(host_id) {
        return false;
    }
    if left && !caret_at_line_start(&text, caret) {
        return false;
    }
    if !left && !caret_at_line_end(&text, caret) {
        return false;
    }
    let caret_line = line_index_of(&text, caret);
    let hidden: BTreeSet<usize> = folded
        .map(|signal| signal.get_untracked())
        .map(|folds| hidden_line_indices(&text, &folds).into_iter().collect())
        .unwrap_or_default();
    let Ok(document) = parse_document(&text) else {
        return false;
    };
    let Some((start, table, target_line, row, col)) = document.blocks.iter().find_map(|block| {
        let BlockKind::Table(table) = &block.kind else {
            return None;
        };
        let table_line = block.start_line - 1;
        let last_line = block.end_line - 1;
        let adjacent = if left {
            caret_line > last_line && (last_line + 1..caret_line).all(|line| hidden.contains(&line))
        } else {
            caret_line < table_line
                && (caret_line + 1..table_line).all(|line| hidden.contains(&line))
        };
        if !adjacent {
            return None;
        }
        let row = if left {
            table.rows.len().checked_sub(1)?
        } else {
            0
        };
        let cells = table.rows.get(row)?.cells.len();
        if cells == 0 {
            return None;
        }
        let col = if left { cells - 1 } else { 0 };
        let target_line = table_entry_target_line(block.start_line, block.end_line, left);
        Some((block.start, table.clone(), target_line, row, col))
    }) else {
        return false;
    };
    let columns = table_columns(&table);
    let key = CellKey {
        table: start,
        index: row * columns + col,
    };
    if focus
        .tables
        .borrow()
        .get(&start)
        .is_some_and(|state| state.source_mode.get_untracked())
    {
        return false;
    }
    let target_caret = if left {
        CellCaret::End
    } else {
        CellCaret::Start
    };
    let live = focus.refs.borrow().get(&key).is_some_and(|reference| {
        reference.get().is_some_and(|id| {
            anti_webui::core::tree::with_doc(|document| document.get(id).is_some())
        })
    });
    if !live {
        focus.set_restore(Some(key), Some(target_caret));
        editor.reveal_line(target_line);
        return true;
    }
    focus.focus_key_with_caret(key, Some(target_caret));
    true
}

pub(super) fn table_column_widths(table: &TableBlock, available: f32, sans: &str) -> Vec<f32> {
    let rows: Vec<Vec<String>> = table
        .rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.text.clone()).collect())
        .collect();
    let ratios = table_column_width_ratios(&rows);
    let columns = ratios.len().max(1);
    let mut natural = vec![TABLE_COL_MIN; columns];
    for (row_index, row) in table.rows.iter().enumerate() {
        for (column, cell) in row.cells.iter().enumerate() {
            if column >= columns {
                continue;
            }
            let display = table_cell_display_text(&cell.text);
            let width = if display.is_empty() {
                0.0
            } else {
                let style = Style::default()
                    .font_family(sans)
                    .text_size(TYPE_SMALL)
                    .font_weight(if row_index == 0 {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    });
                anti_webui::core::text::shape_glyphs(&display, &style).width
            };
            natural[column] = natural[column].max(width + TABLE_CELL_PAD_X);
        }
    }
    for width in &mut natural {
        *width = width.clamp(TABLE_COL_MIN, TABLE_COL_MAX);
    }
    let total: f32 = natural.iter().sum();
    if total <= 0.0 {
        return vec![available / columns as f32; columns];
    }
    if total < available {
        let extra = available - total;
        for (column, width) in natural.iter_mut().enumerate() {
            let ratio = ratios.get(column).copied().unwrap_or(1.0 / columns as f64);
            *width += extra * ratio as f32;
        }
    }
    natural
}

pub(super) fn table_cell_display_text(text: &str) -> String {
    let unescaped = unescape_table_cell(text);
    let mut out = String::new();
    for span in inline_spans(&unescaped) {
        if matches!(span.kind, InlineKind::Marker | InlineKind::Hidden) {
            continue;
        }
        out.push_str(&unescaped[span.start..span.end]);
    }
    out
}

pub(super) fn table_cell_rich(cell_text: &str, header: bool, titles: &TitleSet) -> View {
    let (sans, _) = crate::fonts();
    let unescaped = unescape_table_cell(cell_text);
    let title_guard = titles.borrow();
    let mut runs: Vec<Run> = Vec::new();
    for piece in inline_spans(&unescaped) {
        if matches!(piece.kind, InlineKind::Marker | InlineKind::Hidden) {
            continue;
        }
        let slice = &unescaped[piece.start..piece.end];
        if slice.is_empty() {
            continue;
        }
        let mut style = Style::default();
        match piece.kind {
            InlineKind::Code => {
                style = style
                    .bg(INLINE_CODE_BG)
                    .text_color(INLINE_CODE_TEXT)
                    .text_size(12.0_f32)
                    .px(1.5_f32)
                    .rounded(2.0_f32);
            }
            InlineKind::Link => {
                let missing = piece
                    .target
                    .as_deref()
                    .is_some_and(|target| link_is_missing(target, &title_guard));
                style = if missing {
                    style.text_color(MISSING_BODY).underline()
                } else {
                    style.text_color(ACCENT)
                };
            }
            InlineKind::WebLink => {
                style = style.text_color(ACCENT);
            }
            _ => {}
        }
        if piece.bold {
            style = style.font_weight(FontWeight::BOLD);
        }
        if piece.italic {
            style = style.italic();
        }
        if piece.strike {
            style.strikethrough = Some(true);
        }
        runs.push(span(slice.to_owned()).shared_style(Rc::new(style)).into());
    }
    if runs.is_empty() {
        return div().into_view();
    }
    rich_text(runs)
        .font_family(sans.as_str())
        .text_size(TYPE_SMALL)
        .line_height(LineHeight::Relative(TABLE_CELL_LINE))
        .text_color(TEXT_MUTED)
        .font_weight(if header {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .break_words()
        .w_full()
        .into_view()
}

pub(super) fn table_tool_button(
    tool_icon: TableToolIcon,
    label: &'static str,
    enabled: bool,
    active: bool,
    restore: Option<NodeRef>,
    click: impl Fn() + 'static,
) -> Div {
    let hovered = signal(false);
    let click = Rc::new(click);
    let click_state = click.clone();
    let (sans, _) = crate::fonts();
    let mut button = div()
        .relative()
        .size(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_ICON)
        .border(1.0_f32)
        .border_color(if active { ACCENT } else { Color::TRANSPARENT })
        .bg(if active {
            ACCENT_QUIET
        } else {
            Color::TRANSPARENT
        })
        .opacity(if enabled { 1.0_f32 } else { 0.45_f32 })
        .cursor(if enabled {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_hover(move |inside| hovered.set(inside));
    if enabled {
        button = button
            .focusable()
            .hover(|style| style.bg(if active { ACCENT_QUIET } else { SURFACE_HOVER }))
            .on_click(move |event| {
                event.stop_propagation();
                click_state();
            });
    } else {
        button = button.focusable().on_focus_change(move |focused| {
            if focused && let Some(target) = restore {
                target.focus();
            }
        });
    }
    let icon_color = move || {
        if active {
            ACCENT
        } else if hovered.get() && enabled {
            TEXT
        } else {
            TEXT_MUTED
        }
    };
    let icon_view = if matches!(tool_icon, TableToolIcon::Source) {
        icon(icons::SOURCE, 14.0_f32)
            .dyn_style(move |style| style.text_color(icon_color()))
            .into_view()
    } else {
        let paths = table_tool_icon_paths(tool_icon);
        svg()
            .view_box(0.0, 0.0, 24.0, 24.0)
            .w(14.0_f32)
            .h(14.0_f32)
            .flex_none()
            .dyn_style(move |style| style.fill(SvgPaint::CurrentColor).text_color(icon_color()))
            .children(
                paths
                    .iter()
                    .map(|path| anti_webui::core::svg::path(*path).fill(SvgPaint::CurrentColor)),
            )
            .into_view()
    };
    button = button.child(icon_view);
    let tooltip = dyn_view(move || {
        if !hovered.get() {
            return div().into_view();
        }
        div()
            .absolute()
            .left(0.0_f32)
            .top(36.0_f32)
            .z_index(80)
            .flex_none()
            .px(8.0_f32)
            .py(4.0_f32)
            .rounded(RADIUS_ICON)
            .bg(ELEVATED)
            .border(1.0_f32)
            .border_color(HAIRLINE)
            .pointer_events_none()
            .child(
                text(label)
                    .font_family(sans.as_str())
                    .text_size(TYPE_CAPTION)
                    .text_color(TEXT)
                    .whitespace_nowrap(),
            )
            .into_view()
    });
    button.child(tooltip)
}

pub(super) fn table_toolbar_row(ctx: &TableContext, columns: usize) -> View {
    let ctx = ctx.clone();
    let state = ctx.state.clone();
    dyn_view(move || {
        let visible = state.source_mode.get() || state.active.get().is_some();
        if !visible {
            return div().into_view();
        }
        let source_mode = state.source_mode.get();
        let active = state.active.get();
        let row_enabled = !source_mode && active.is_some();
        let delete_row_enabled = row_enabled && active.is_some_and(|position| position.row > 0);
        let delete_column_enabled = row_enabled && active.is_some() && columns > 1;
        let ctx_add_row = ctx.clone();
        let ctx_delete_row = ctx.clone();
        let ctx_add_column = ctx.clone();
        let ctx_delete_column = ctx.clone();
        let ctx_source = ctx.clone();
        let restore_focus = if source_mode {
            state.source_input
        } else {
            active
                .and_then(|position| {
                    let index = position.row * columns + position.col;
                    state.cell_refs.borrow().get(&index).copied()
                })
                .unwrap_or(state.source_input)
        };
        let toolbar = div()
            .h(32.0_f32)
            .flex()
            .items_center()
            .gap(2.0_f32)
            .p(2.0_f32)
            .bg(ELEVATED)
            .border(1.0_f32)
            .border_color(CONTROL_BORDER)
            .rounded(RADIUS_CONTROL)
            .child(table_tool_button(
                TableToolIcon::RowAdd,
                "行を追加",
                row_enabled,
                false,
                Some(restore_focus),
                move || {
                    if let Some(position) = ctx_add_row.state.active.get_untracked() {
                        ctx_add_row.insert_row_below(position);
                    }
                },
            ))
            .child(table_tool_button(
                TableToolIcon::RowDelete,
                "行を削除",
                delete_row_enabled,
                false,
                Some(restore_focus),
                move || {
                    if let Some(position) = ctx_delete_row.state.active.get_untracked() {
                        ctx_delete_row.delete_row(position);
                    }
                },
            ))
            .child(div().w(1.0_f32).h(16.0_f32).flex_none().bg(CONTROL_BORDER))
            .child(table_tool_button(
                TableToolIcon::ColumnAdd,
                "列を追加",
                row_enabled,
                false,
                Some(restore_focus),
                move || {
                    if let Some(position) = ctx_add_column.state.active.get_untracked() {
                        ctx_add_column.insert_column_right(position);
                    }
                },
            ))
            .child(table_tool_button(
                TableToolIcon::ColumnDelete,
                "列を削除",
                delete_column_enabled,
                false,
                Some(restore_focus),
                move || {
                    if let Some(position) = ctx_delete_column.state.active.get_untracked() {
                        ctx_delete_column.delete_column(position);
                    }
                },
            ))
            .child(div().w(1.0_f32).h(16.0_f32).flex_none().bg(CONTROL_BORDER))
            .child(table_tool_button(
                TableToolIcon::Source,
                "Markdown ソース",
                true,
                source_mode,
                None,
                move || ctx_source.toggle_source(),
            ));
        div()
            .absolute()
            .left(0.0_f32)
            .right(0.0_f32)
            .top(-(TABLE_TOOLBAR_HEIGHT + TABLE_TOOLBAR_GAP))
            .h(TABLE_TOOLBAR_HEIGHT)
            .flex()
            .items_center()
            .justify_end()
            .z_index(40)
            .pointer_events_none()
            .child(toolbar.pointer_events_auto())
            .into_view()
    })
}

pub(super) fn table_source_view(ctx: &TableContext) -> View {
    let (_, mono) = crate::fonts();
    let state = ctx.state.clone();
    let reference = state.source_input;
    let source_editor = state.source_editor;
    let layout_state = state.clone();
    after_layout(move || {
        if layout_state.source_mode.get_untracked() && reference.get().is_some() {
            if let Some(offset) = layout_state.source_caret.take() {
                let len = source_editor.with(|data| data.text.len()).unwrap_or(offset);
                let offset = offset.min(len);
                source_editor.select(offset, offset);
            }
            reference.focus();
        }
    });
    let release = ctx.clone();
    let key_ctx = ctx.clone();
    div()
        .w_full()
        .bg(CODE_BG)
        .rounded(BLOCK_RADIUS)
        .overflow_clip()
        .px(16.0_f32)
        .py(12.0_f32)
        .child(
            text_editor()
                .value(state.source_draft)
                .node_ref(reference)
                .editor_ref(source_editor)
                .w_full()
                .font_family(mono.as_str())
                .text_size(TYPE_DETAIL)
                .line_height(LineHeight::Relative(TABLE_SOURCE_LINE))
                .text_color(TEXT)
                .caret_color(CARET)
                .on_focus_change(move |focused| {
                    if focused
                        || !release.state.source_auto.get()
                        || !release.state.source_mode.get_untracked()
                    {
                        return;
                    }
                    if !focus_is_inside(release.state.root) {
                        release.release_auto_source();
                    }
                })
                .on_key_down(move |event| {
                    if event.is_default_prevented()
                        || event.modifiers.shift
                        || event.modifiers.primary()
                        || event.modifiers.alt
                        || event.modifiers.logo
                        || !matches!(
                            &event.key,
                            Key::Named(
                                NamedKey::ArrowUp
                                    | NamedKey::ArrowDown
                                    | NamedKey::ArrowLeft
                                    | NamedKey::ArrowRight
                            )
                        )
                    {
                        return;
                    }
                    if key_ctx.source_arrow_escape(&event.key) {
                        event.prevent_default();
                        event.stop_propagation();
                    }
                })
                .select_text(),
        )
        .into_view()
}

pub(super) fn table_frame_view(ctx: &TableContext, table: &TableBlock) -> View {
    let (sans, _) = crate::fonts();
    let scale = window_scale();
    let viewport_width = ctx.state.viewport_width.get();
    let border = scale.px_min1(1.0);
    let outer = scale.px(viewport_width).max(1);
    let inner = (outer - border * 2).max(1);
    let available = scale.to_logical(inner as f32).max(1.0_f32);
    let widths = table_column_widths(table, available, sans.as_str());
    let columns = widths.len().max(1);
    let widths_total: f32 = widths.iter().sum();
    let mut physical: Vec<i32> = widths.iter().map(|width| scale.px_min1(*width)).collect();
    if widths_total <= available + 0.001 {
        // When the table fits, distribute the physical rounding remainder so
        // the columns fill the viewport exactly instead of showing a sliver
        // of scrollable overflow.
        let mut diff = inner - physical.iter().sum::<i32>();
        let mut index = physical.len();
        let mut guard = physical.len() * 8;
        while diff != 0 && guard > 0 && !physical.is_empty() {
            guard -= 1;
            index = (index + physical.len() - 1) % physical.len();
            if diff > 0 {
                physical[index] += 1;
                diff -= 1;
            } else if physical[index] > 1 {
                physical[index] -= 1;
                diff += 1;
            }
        }
    }
    let total_physical: i32 = physical.iter().sum();
    let widths = Rc::new(physical);
    let mut grid = div()
        .flex()
        .flex_col()
        .flex_none()
        .w(Length::Device(total_physical));
    for (row_index, row) in table.rows.iter().enumerate() {
        let mut row_div = div().flex().flex_row().w_full().flex_none();
        if row_index > 0 {
            row_div = row_div.dyn_style(|mut style| {
                style.border_top_width = Some(1.0);
                style.border_color = Some(HAIRLINE);
                style
            });
        }
        for column in 0..columns {
            let width = widths[column];
            if let Some(cell) = row.cells.get(column) {
                let position = TableCellPos {
                    row: row_index,
                    col: column,
                };
                row_div = row_div.child(cell_field(
                    ctx,
                    cell,
                    row_index == 0,
                    position,
                    row_index * columns + column,
                    width,
                    column > 0,
                ));
            } else {
                let mut empty = div()
                    .w(Length::Device(width))
                    .flex_none()
                    .bg(if row_index == 0 {
                        SURFACE_RAISED
                    } else {
                        Color::TRANSPARENT
                    });
                if column > 0 {
                    empty = empty.border_l(1.0_f32).border_color(HAIRLINE);
                }
                row_div = row_div.child(empty);
            }
        }
        grid = grid.child(row_div);
    }
    let scroll_state = ctx.state.clone();
    let scroll_x_set = move |offset: PointF| {
        scroll_state.scroll_x.set(offset.x.max(0.0));
    };
    let resize_state = ctx.state.clone();
    let resize = move |width: f32, _: f32| {
        resize_state.viewport_width.set_if_changed(width);
        sync_table_metrics(&resize_state);
    };
    let sync_state = ctx.state.clone();
    after_layout(move || sync_table_metrics(&sync_state));
    div()
        .w_full()
        .rounded(BLOCK_RADIUS)
        .overflow_x_scroll()
        .scrollbar_color(Color::TRANSPARENT)
        .border(1.0_f32)
        .border_color(HAIRLINE)
        .bg(BG)
        .node_ref(ctx.state.viewport)
        .on_resized(resize)
        .on_scrolled(scroll_x_set)
        .child(grid)
        .into_view()
}

/// The largest horizontal offset the laid-out table can actually scroll:
/// measured content width minus the viewport's inner width. A leftover of
/// one pixel or less from rounding is not a scrollable overflow.
pub(super) fn table_max_scroll(inner_width: f32, content_width: f32) -> f32 {
    (content_width - inner_width).max(0.0)
}

/// Scrolls the table viewport horizontally by a logical delta, carrying the
/// sub-pixel part between events so small touchpad deltas accumulate instead
/// of being rounded away one by one.
pub(super) fn table_scroll_by(viewport: NodeRef, rest: &Cell<f32>, dx: f32) {
    let Some(id) = viewport.get() else {
        return;
    };
    let Some((current, max)) = anti_webui::core::tree::with_doc(|document| {
        let node = document.get(id)?;
        let pad = node.padding_abs();
        Some((
            document.scale.to_logical(node.scroll.x as f32),
            document
                .scale
                .to_logical((node.content_size.width - pad.width).max(0) as f32),
        ))
    }) else {
        return;
    };
    let wanted = (current + rest.get() + dx).clamp(0.0, max);
    viewport.scroll_to(wanted, viewport.scroll_offset().y);
    let actual = viewport.scroll_offset().x;
    rest.set(if wanted <= 0.0 || wanted >= max {
        0.0
    } else {
        wanted - actual
    });
}

/// Reads the table viewport's laid-out content and inner width and keeps the
/// scrollbar signals in step with them. Layout measurement is the only truth
/// for whether and how far the table scrolls.
pub(super) fn sync_table_metrics(state: &TableUiState) {
    let Some(id) = state.viewport.get() else {
        return;
    };
    let Some((content, inner, scroll)) = anti_webui::core::tree::with_doc(|document| {
        let node = document.get(id)?;
        Some((
            document.scale.to_logical(node.content_size.width as f32),
            document.scale.to_logical(node.padding_abs().width as f32),
            document.scale.to_logical(node.scroll.x as f32),
        ))
    }) else {
        return;
    };
    if (state.content_width.get_untracked() - content).abs() > 0.01 {
        state.content_width.set(content);
    }
    if (state.inner_width.get_untracked() - inner).abs() > 0.01 {
        state.inner_width.set(inner);
    }
    let max = table_max_scroll(inner, content);
    let clamped = if max <= 0.0 {
        0.0
    } else {
        scroll.clamp(0.0, max)
    };
    if (state.scroll_x.get_untracked() - clamped).abs() > 0.01 {
        state.scroll_x.set(clamped);
    }
}

pub(super) fn table_thumb_width(track_width: f32, inner_width: f32, content_width: f32) -> f32 {
    if track_width <= 0.0 || inner_width <= 0.0 || content_width <= 0.0 {
        return 0.0;
    }
    (track_width * inner_width / content_width)
        .max(24.0_f32.min(track_width))
        .min(track_width)
}

pub(super) fn table_thumb_fraction(track_width: f32, inner_width: f32, content_width: f32) -> f32 {
    if track_width <= 0.0 {
        return 1.0;
    }
    (table_thumb_width(track_width, inner_width, content_width) / track_width).clamp(0.0, 1.0)
}

pub(super) fn table_scroll_for_left(left: f32, thumb: f32, max_scroll: f32) -> f32 {
    let travel = (1.0 - thumb).max(0.0);
    if travel <= 0.0 || max_scroll <= 0.0 {
        return 0.0;
    }
    (left.clamp(0.0, travel) / travel * max_scroll).clamp(0.0, max_scroll)
}

pub(super) fn table_scrollbar_view(ctx: &TableContext) -> View {
    let state = ctx.state.clone();
    let down_state = state.clone();
    let down_viewport = state.viewport;
    let move_state = state.clone();
    let move_viewport = state.viewport;
    let up_state = state.clone();
    let bar_state = state.clone();
    let hover_state = state.clone();
    let scroll_viewport = state.viewport;
    let scroll_state = state.clone();
    let thumb_state = state;
    div()
        .relative()
        .w_full()
        .h(TABLE_SCROLLBAR_HIT_HEIGHT)
        .flex_none()
        .mt(TABLE_SCROLLBAR_MARGIN)
        .rounded(2.0_f32)
        .bg(Color::TRANSPARENT)
        .cursor(CursorIcon::Pointer)
        .on_hover(move |inside| hover_state.scrollbar_hover.set(inside))
        .dyn_style(move |mut style| {
            let inner_width = bar_state.inner_width.get();
            let content_width = bar_state.content_width.get();
            let overflows = table_max_scroll(inner_width, content_width) > 0.0;
            style.display = Some(if overflows && !bar_state.source_mode.get() {
                Display::Block
            } else {
                Display::None
            });
            style
        })
        .on_scroll(move |event| {
            let horizontal = if event.modifiers.shift && event.delta_x == 0.0 {
                event.delta_y
            } else {
                event.delta_x
            };
            if horizontal == 0.0 {
                return;
            }
            let dx = window_scale().to_logical(horizontal);
            table_scroll_by(scroll_viewport, &scroll_state.bar_scroll_rest, dx);
            event.stop_propagation();
        })
        .on_pointer_down(move |event| {
            event.prevent_default();
            event.stop_propagation();
            event.prevent_drag();
            if event.button != Some(PointerButton::Primary) {
                return;
            }
            down_state.bar_scroll_rest.set(0.0);
            let inner_width = down_state.inner_width.get_untracked();
            let content_width = down_state.content_width.get_untracked();
            let max_scroll = table_max_scroll(inner_width, content_width);
            let track = window_scale().to_logical(event.rect.width as f32);
            if max_scroll <= 0.0 || track <= 0.0 {
                return;
            }
            let pointer = (event.local.x / track).clamp(0.0, 1.0);
            let thumb = table_thumb_fraction(track, inner_width, content_width);
            let current = down_viewport.scroll_offset().x.clamp(0.0, max_scroll);
            let left = (1.0 - thumb) * (current / max_scroll);
            let grab = if pointer >= left && pointer <= left + thumb {
                pointer - left
            } else {
                let desired = (pointer - thumb * 0.5).clamp(0.0, (1.0 - thumb).max(0.0));
                let target = table_scroll_for_left(desired, thumb, max_scroll);
                down_viewport.scroll_to(target, 0.0);
                pointer - desired
            };
            down_state.scrollbar_drag.set(Some(grab));
        })
        .on_pointer_move(move |event| {
            event.prevent_default();
            event.stop_propagation();
            event.prevent_drag();
            let Some(grab) = move_state.scrollbar_drag.get_untracked() else {
                return;
            };
            move_state.bar_scroll_rest.set(0.0);
            let inner_width = move_state.inner_width.get_untracked();
            let content_width = move_state.content_width.get_untracked();
            let max_scroll = table_max_scroll(inner_width, content_width);
            let track = window_scale().to_logical(event.rect.width as f32);
            if max_scroll <= 0.0 || track <= 0.0 {
                return;
            }
            let pointer = (event.local.x / track).clamp(0.0, 1.0);
            let thumb = table_thumb_fraction(track, inner_width, content_width);
            let target = table_scroll_for_left(pointer - grab, thumb, max_scroll);
            move_viewport.scroll_to(target, 0.0);
        })
        .on_pointer_up(move |event| {
            event.prevent_default();
            event.stop_propagation();
            event.prevent_drag();
            up_state.scrollbar_drag.set(None);
        })
        .child(
            div()
                .absolute()
                .top((TABLE_SCROLLBAR_HIT_HEIGHT - TABLE_SCROLLBAR_HEIGHT) * 0.5)
                .left(0.0_f32)
                .h(TABLE_SCROLLBAR_HEIGHT)
                .rounded(2.0_f32)
                .bg(HAIRLINE_STRONG)
                .pointer_events_none()
                .dyn_style(move |mut style| {
                    let inner_width = thumb_state.inner_width.get();
                    let content_width = thumb_state.content_width.get();
                    let max_scroll = table_max_scroll(inner_width, content_width);
                    let scroll = thumb_state.scroll_x.get().clamp(0.0, max_scroll);
                    let track = thumb_state.viewport_width.get().max(1.0);
                    let thumb_width = table_thumb_width(track, inner_width, content_width);
                    let left = if max_scroll > 0.0 {
                        (track - thumb_width).max(0.0) * (scroll / max_scroll)
                    } else {
                        0.0
                    };
                    let color = if thumb_state.scrollbar_hover.get()
                        || thumb_state.scrollbar_drag.get().is_some()
                        || thumb_state.focused.get()
                    {
                        CONTROL_BORDER
                    } else {
                        HAIRLINE_STRONG
                    };
                    style.background = Some(color);
                    style.translate_x = Some(left);
                    style.width = Some(Length::Px(thumb_width));
                    style
                }),
        )
        .into_view()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn table_widget(
    start: usize,
    block_end: usize,
    table: TableBlock,
    editor: EditorRef,
    source: Signal<String>,
    line_height: f32,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    focus: CellFocus,
    titles: TitleSet,
) -> Widget {
    let key = hash_of(&format!("table {start}"));
    Widget::new(key, move || {
        cells.borrow_mut().clear();
        let state = focus.table_state(start);
        let ctx = TableContext {
            start,
            block_start: start,
            block_end,
            editor,
            source,
            line_height,
            focus: focus.clone(),
            state: state.clone(),
            cells: cells.clone(),
            titles: titles.clone(),
        };
        let columns = table
            .rows
            .iter()
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(0)
            .max(1);
        let toolbar = table_toolbar_row(&ctx, columns);
        let body_ctx = ctx.clone();
        let body_table = table.clone();
        let body = dyn_view(move || {
            body_ctx.cells.borrow_mut().clear();
            if body_ctx.state.source_mode.get() {
                table_source_view(&body_ctx)
            } else {
                table_frame_view(&body_ctx, &body_table)
            }
        });
        let scrollbar = table_scrollbar_view(&ctx);
        let head_ctx = ctx.clone();
        let leading = dyn_view(move || {
            let text = head_ctx.source.get();
            if !head_ctx.state.source_mode.get() && head_ctx.is_document_head(&text) {
                let escape = head_ctx.clone();
                div()
                    .w_full()
                    .h(head_ctx.line_height)
                    .flex_none()
                    .cursor(CursorIcon::Text)
                    .on_pointer_down(move |event| {
                        if event.button != Some(PointerButton::Primary)
                            || event.modifiers != Modifiers::default()
                            || escape.state.source_mode.get_untracked()
                            || focused_editor_in_preedit()
                            || text_selection_active(escape.editor)
                        {
                            return;
                        }
                        event.prevent_default();
                        event.stop_propagation();
                        event.prevent_drag();
                        escape.escape_to_document_start_line();
                    })
                    .into_view()
            } else {
                div().into_view()
            }
        });
        let tail_ctx = ctx.clone();
        let trailing = dyn_view(move || {
            let text = tail_ctx.source.get();
            if !tail_ctx.state.source_mode.get() && tail_ctx.is_document_tail(&text) {
                let escape = tail_ctx.clone();
                div()
                    .w_full()
                    .h(tail_ctx.line_height)
                    .flex_none()
                    .cursor(CursorIcon::Text)
                    .on_pointer_down(move |event| {
                        if event.button != Some(PointerButton::Primary) {
                            return;
                        }
                        event.prevent_default();
                        event.stop_propagation();
                        event.prevent_drag();
                        escape.escape_to_trailing_line();
                    })
                    .into_view()
            } else {
                div().into_view()
            }
        });
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .node_ref(state.root)
            .child(leading)
            .child(toolbar)
            .child(body)
            .child(scrollbar)
            .child(trailing)
            .into_view()
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn cell_field(
    ctx: &TableContext,
    cell: &TableCell,
    header: bool,
    position: TableCellPos,
    index: usize,
    width: i32,
    separated_left: bool,
) -> View {
    let reference = ctx.state.cell_ref(index);
    ctx.cells.borrow_mut().push(reference);
    let key = CellKey {
        table: ctx.start,
        index,
    };
    let draft = ctx
        .state
        .cell_draft(index, &unescape_table_cell(&cell.text));
    let focused = ctx.state.cell_focus(index);
    let (sans, _) = crate::fonts();
    let expected = cell.text.clone();
    let key_ctx = ctx.clone();
    let submit_ctx = ctx.clone();
    let submit_expected = expected.clone();
    let field_focus = ctx.focus.clone();
    let register_focus = ctx.focus.clone();
    let focus_ctx = ctx.clone();
    let blur_ctx = ctx.clone();
    let blur_expected = expected.clone();
    let blur_draft = draft;
    let mut field = text_area()
        .value(draft)
        .rows(1)
        .node_ref(reference)
        .select_text()
        .break_words()
        .overflow_clip()
        .w_full()
        .h_full()
        .px(12.0_f32)
        .py(8.0_f32)
        .bg(Color::TRANSPARENT)
        .font_family(sans.as_str())
        .text_size(TYPE_SMALL)
        .line_height(LineHeight::Relative(TABLE_CELL_LINE))
        .text_color(TEXT_MUTED)
        .caret_color(CARET)
        .rounded(3.0_f32)
        .on_submit(move |text| {
            submit_ctx.commit_cell_text(position, &submit_expected, text, Some(position));
        });
    if header {
        field = field.font_weight(FontWeight::SEMIBOLD);
    }
    let key_pos = position;
    let key_expected = cell.text.clone();
    let key_tab_ctx = key_ctx.clone();
    field = field
        .dyn_style(move |style| {
            if focused.get() {
                style
                    .opacity(1.0_f32)
                    .text_color(TEXT)
                    .outline(1.5_f32)
                    .outline_offset(0.0_f32)
                    .outline_color(ACCENT)
            } else {
                style.opacity(0.0_f32)
            }
        })
        .on_key_down(move |event| {
            if event.is_default_prevented() || focused_edit_in_preedit() {
                return;
            }
            let primary = event.modifiers.primary();
            if primary && !event.modifiers.alt && event.key.is_char('z') {
                let draft = draft.get_untracked();
                let table = key_tab_ctx
                    .block_source()
                    .and_then(|block| parse_markdown_table(&block));
                let current = table
                    .as_ref()
                    .and_then(|table| {
                        let text = table.rows.get(key_pos.row)?.get(key_pos.col)?.clone();
                        Some(unescape_table_cell(&text))
                    })
                    .unwrap_or_default();
                let table_columns = table.as_ref().map(|table| table.column_count().max(1));
                let table_rows = table.as_ref().map_or(0, |table| table.rows.len());
                if draft == current {
                    event.prevent_default();
                    event.stop_propagation();
                    if let Some(columns) = table_columns
                        && key_pos.row < table_rows
                        && key_pos.col < columns
                    {
                        key_tab_ctx.focus.set_restore(
                            Some(CellKey {
                                table: key_tab_ctx.start,
                                index: key_pos.row * columns + key_pos.col,
                            }),
                            None,
                        );
                    }
                    let changed = if event.modifiers.shift {
                        key_tab_ctx.editor.redo()
                    } else {
                        key_tab_ctx.editor.undo()
                    };
                    if !changed {
                        key_tab_ctx.focus.clear_restore();
                    }
                }
                return;
            }
            if primary && !event.modifiers.alt && event.key.is_char('y') {
                let draft = draft.get_untracked();
                let table = key_tab_ctx
                    .block_source()
                    .and_then(|block| parse_markdown_table(&block));
                let current = table
                    .as_ref()
                    .and_then(|table| {
                        let text = table.rows.get(key_pos.row)?.get(key_pos.col)?.clone();
                        Some(unescape_table_cell(&text))
                    })
                    .unwrap_or_default();
                let table_columns = table.as_ref().map(|table| table.column_count().max(1));
                let table_rows = table.as_ref().map_or(0, |table| table.rows.len());
                if draft == current {
                    event.prevent_default();
                    event.stop_propagation();
                    if let Some(columns) = table_columns
                        && key_pos.row < table_rows
                        && key_pos.col < columns
                    {
                        key_tab_ctx.focus.set_restore(
                            Some(CellKey {
                                table: key_tab_ctx.start,
                                index: key_pos.row * columns + key_pos.col,
                            }),
                            None,
                        );
                    }
                    if !key_tab_ctx.editor.redo() {
                        key_tab_ctx.focus.clear_restore();
                    }
                    return;
                }
            }
            if !event.modifiers.shift
                && !event.modifiers.primary()
                && !event.modifiers.alt
                && !event.modifiers.logo
                && matches!(
                    &event.key,
                    Key::Named(
                        NamedKey::ArrowUp
                            | NamedKey::ArrowDown
                            | NamedKey::ArrowLeft
                            | NamedKey::ArrowRight
                    )
                )
                && key_tab_ctx.cell_arrow(
                    key_pos,
                    &key_expected,
                    &draft.get_untracked(),
                    &event.key,
                )
            {
                event.prevent_default();
                event.stop_propagation();
                return;
            }
            match &event.key {
                Key::Named(NamedKey::Enter)
                    if !event.modifiers.primary() && !event.modifiers.alt =>
                {
                    event.prevent_default();
                    event.stop_propagation();
                    key_tab_ctx.commit_cell_text(
                        key_pos,
                        &key_expected,
                        &draft.get_untracked(),
                        Some(key_pos),
                    );
                }
                Key::Named(NamedKey::Tab) if !event.modifiers.primary() && !event.modifiers.alt => {
                    event.prevent_default();
                    event.stop_propagation();
                    key_tab_ctx.tab_from_cell(
                        key_pos,
                        &key_expected,
                        &draft.get_untracked(),
                        event.modifiers.shift,
                    );
                }
                _ => {}
            }
        })
        .on_focus_change(move |is_focused| {
            if is_focused {
                field_focus.focused(key, reference);
                focused.set(true);
                focus_ctx.state.active.set(Some(position));
                focus_ctx.state.focused.set(true);
                // A focus event from a node replaced by a rebuild still names
                // this cell's stable NodeRef; move focus to its replacement.
                if let Some(id) = reference.get() {
                    let current =
                        anti_webui::core::tree::with_doc(|document| document.state.focused);
                    if current != Some(id) {
                        reference.focus();
                    }
                }
                after_layout(move || reference.scroll_into_view());
            } else {
                focused.set(false);
                focus_ctx.state.focused.set(focus_ctx.state.cell_focused());
                let inside = focus_is_inside(focus_ctx.state.root);
                let to_toolbar = inside && !focus_ctx.state.cell_focused();
                if !to_toolbar {
                    if focus_ctx.state.active.get_untracked() == Some(position) && !inside {
                        focus_ctx.state.active.set(None);
                    }
                    if let Some(id) = reference.get() {
                        anti_webui::core::tree::with_doc(|document| {
                            if let Some(edit) =
                                document.get_mut(id).and_then(|node| match &mut node.kind {
                                    anti_webui::core::tree::NodeKind::Edit(edit) => Some(edit),
                                    _ => None,
                                })
                                && edit.has_selection()
                            {
                                edit.focus = edit.anchor;
                                document.mark_paint();
                            }
                        });
                    }
                    blur_ctx.commit_cell_text(
                        position,
                        &blur_expected,
                        &blur_draft.get_untracked(),
                        None,
                    );
                }
            }
            focus_ctx.focus.sync_subtree_focus();
        });
    let mut wrapper = div()
        .relative()
        .w(Length::Device(width))
        .flex_none()
        .overflow_clip()
        .bg(if header {
            SURFACE_RAISED
        } else {
            Color::TRANSPARENT
        });
    if separated_left {
        wrapper = wrapper.border_l(1.0_f32).border_color(HAIRLINE);
    }
    let rich = table_cell_rich(&cell.text, header, &ctx.titles);
    let overlay = div()
        .absolute()
        .left(12.0_f32)
        .right(12.0_f32)
        .top(8.0_f32)
        .pointer_events_none()
        .overflow_clip()
        .dyn_style(move |style| {
            if focused.get() {
                style.opacity(0.0_f32)
            } else {
                style.opacity(1.0_f32)
            }
        })
        .child(rich);
    let view = wrapper.child(field).child(overlay).into_view();
    register_focus.register(key, reference);
    register_focus.restore_after_rebuild(key, reference);
    view
}
