//! Experimental proof for W-11's editor surface.
//!
//! It drives `text_editor` directly instead of `markdown_editor`:
//!
//! - wiki syntax is decorated from `wiki-core`'s document/inline parse, and
//! - a table is a `Row::Block` widget whose cells are editable in place, and
//! - a closed code fence away from the caret is a `Row::Block` widget with a language label,
//!   line numbers and a hover-only copy button.
//!
//! The proof is isolated behind `--line-look-proof`; the production shell keeps
//! its current behaviour until the rework replaces it.

use crate::folio_theme::{
    ACCENT, BG, CODE_BG, HAIRLINE, HAIRLINE_STRONG, MISSING, SURFACE, SURFACE_RAISED, TEXT,
    TEXT_FAINT, TEXT_MUTED,
};
use crate::ui::icon;
use anti_webui::prelude::*;
use anti_webui_symbols_outlined as icons;
use harmion_wiki_core::{
    BlockKind, CodeBlock, InlineKind, ListMarker, TableBlock, TableCell, escape_table_cell,
    inline_spans, parse_document, unescape_table_cell,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

const KNOWN_TITLES: &[&str] = &["Folio", "今日のデイリー"];

pub(crate) type TitleSet = Rc<RefCell<BTreeSet<String>>>;

pub(crate) fn title_set(titles: impl IntoIterator<Item = String>) -> TitleSet {
    Rc::new(RefCell::new(titles.into_iter().collect()))
}

pub(crate) const SAMPLE: &str = "# Folio の編集

**強調** と *斜体* と `code`、[[Folio]] と [[未作成]]。

- 箇条書き
- もう一つ

| 名前 | 本文 |
| :--- | :--- |
| [[Folio|表示名]] | 値 |
| a \\| b | 空 |

```
let x = 1;
```
";

fn hash_of(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Identifies a table cell across rebuilds of its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CellKey {
    table: usize,
    index: usize,
}

/// Tracks the current node of each table cell so focus survives a commit-triggered rebuild.
#[derive(Clone)]
struct CellFocus {
    refs: Rc<RefCell<HashMap<CellKey, NodeRef>>>,
    restore: Rc<Cell<Option<CellKey>>>,
}

impl CellFocus {
    fn new() -> Self {
        Self {
            refs: Rc::new(RefCell::new(HashMap::new())),
            restore: Rc::new(Cell::new(None)),
        }
    }

    fn register(&self, key: CellKey, reference: NodeRef) {
        self.refs.borrow_mut().insert(key, reference);
    }

    /// A focus event can arrive from a node that a blur triggered rebuild already replaced.
    /// Move the focus to its replacement.
    fn focused(&self, key: CellKey, reference: NodeRef) {
        let current = self.refs.borrow().get(&key).copied();
        if let Some(current) = current
            && current != reference
        {
            current.focus();
        }
    }

    /// Focus the newly built node when a commit from this cell replaced the row.
    fn restore_after_rebuild(&self, key: CellKey, reference: NodeRef) {
        if self.restore.get() == Some(key) {
            self.restore.set(None);
            reference.focus();
        }
    }
}

/// Replace one table cell only if its captured span still holds `expected`.
///
/// Matches `wiki_core::replace_table_cells`' escaping, including the space that keeps a
/// trailing backslash from escaping the next cell's pipe in a compact table. Returns whether
/// the span was valid and the replacement submitted.
fn replace_table_cell(
    editor: &EditorRef,
    start: usize,
    end: usize,
    expected: &str,
    draft: &str,
) -> bool {
    let Some(body) = editor.with(|e| e.text.clone()) else {
        return false;
    };
    if start > end
        || end > body.len()
        || !body.is_char_boundary(start)
        || !body.is_char_boundary(end)
    {
        return false;
    }
    if &body[start..end] != expected {
        return false;
    }
    let escaped = escape_table_cell(draft);
    let replacement = if escaped.ends_with('\\') && body.as_bytes().get(end) == Some(&b'|') {
        format!("{escaped} ")
    } else {
        escaped
    };
    if body.get(start..end) != Some(replacement.as_str()) {
        editor.replace(start..end, &replacement);
    }
    true
}

/// Handles the proof tests need to reach: the editor node and the table cells.
#[derive(Clone)]
pub(crate) struct Proof {
    pub(crate) source: Signal<String>,
    pub(crate) editor: EditorRef,
    pub(crate) host: NodeRef,
    pub(crate) cells: Rc<RefCell<Vec<NodeRef>>>,
}

impl Proof {
    pub(crate) fn new() -> Self {
        let source = signal(SAMPLE.to_owned());
        let editor = editor_ref();
        let host = node_ref();
        let cells = Rc::new(RefCell::new(Vec::new()));
        Self {
            source,
            editor,
            host,
            cells,
        }
    }
}

pub(crate) fn proof_layout(proof: Proof) -> impl IntoView {
    let (sans, mono) = super::fonts();
    let Proof {
        source,
        editor,
        host,
        cells,
    } = proof;
    let decorated_cells = cells.clone();
    let titles = title_set(KNOWN_TITLES.iter().map(|title| (*title).to_owned()));

    div()
        .flex()
        .flex_row()
        .w_full()
        .h_full()
        .p(28.0_f32)
        .gap(28.0_f32)
        .bg(BG)
        .child(
            div()
                .flex_1()
                .min_w(0.0_f32)
                .h_full()
                .overflow_y_scroll()
                .child(editor_view(
                    source,
                    editor,
                    host,
                    decorated_cells,
                    titles,
                    sans.as_str(),
                )),
        )
        .child(
            div()
                .w(380.0_f32)
                .h_full()
                .overflow_y_scroll()
                .p(14.0_f32)
                .bg(CODE_BG)
                .rounded(8.0_f32)
                .child(
                    text(move || source.get())
                        .font_family(mono.as_str())
                        .text_size(12.5_f32)
                        .text_color(TEXT_MUTED),
                ),
        )
}

/// The wiki editor shared by the proof and the reworked shell.
pub(crate) fn editor_view(
    source: Signal<String>,
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    titles: TitleSet,
    sans: &str,
) -> TextEditor {
    let focus = CellFocus::new();
    text_editor()
        .value(source)
        .editor_ref(editor)
        .node_ref(host)
        .font_family(sans)
        .text_size(16.0_f32)
        .text_color(TEXT)
        .line_height(LineHeight::Relative(1.65_f32))
        .w_full()
        .decorate(move |cx| decorate_rows(cx, editor, cells.clone(), titles.clone(), focus.clone()))
        .on_key_down(move |event| auto_surround(editor, host, event))
}

/// Types around the selection: `*`, `` ` `` and `[` wrap it instead of replacing it, and
/// `Ctrl+B` makes the selection bold. Only the focused main editor wraps; keys in a table cell
/// (or another editor descendant) leave the main editor's selection alone.
fn auto_surround(editor: EditorRef, host: NodeRef, event: &KeyboardEvent) {
    if event.is_default_prevented() {
        return;
    }
    let Some(host_id) = host.get() else {
        return;
    };
    if anti_webui::core::tree::with_doc(|d| d.state.focused) != Some(host_id) {
        return;
    }
    let m = event.modifiers;
    let (open, close) = if m.primary() && !m.shift && !m.alt && event.key.is_char('b') {
        ("*", "*")
    } else if !m.types_text() {
        return;
    } else {
        match event.text.as_deref() {
            Some("*") => ("*", "*"),
            Some("`") => ("`", "`"),
            Some("[") => ("[[", "]]"),
            _ => return,
        }
    };
    let Some((range, replacement, caret)) = editor
        .with(|e| {
            if e.read_only || !e.has_selection() {
                return None;
            }
            let (start, end) = e.selection_range();
            let selected = &e.text[start..end];
            let caret = start + open.len() + selected.len();
            Some((start..end, format!("{open}{selected}{close}"), caret))
        })
        .flatten()
    else {
        return;
    };
    event.prevent_default();
    editor.replace_and_select(range, &replacement, caret, caret);
}

fn decorate_rows(
    cx: &DecorateContext,
    editor: EditorRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    titles: TitleSet,
    focus: CellFocus,
) -> Vec<Row> {
    let line_count = cx.line_count();
    let caret_line = cx.line_of(cx.focus);
    let selection = cx.selection();
    let mono = super::fonts().1.as_str();
    let mut looks: Vec<LineLook> = vec![LineLook::default(); line_count];
    let document = parse_document(cx.text).ok();
    let spans = inline_spans(cx.text);
    let mut spans_on_line: Vec<Vec<usize>> = vec![Vec::new(); line_count];
    if line_count > 0 {
        for (index, span) in spans.iter().enumerate() {
            if span.end <= span.start {
                continue;
            }
            let first = cx.line_of(span.start).min(line_count - 1);
            let last = cx.line_of(span.end - 1).min(line_count - 1);
            for on_line in spans_on_line[first..=last].iter_mut() {
                on_line.push(index);
            }
        }
    }

    // Inline wiki/Markdown syntax: hide markers away from the caret, style the content.
    for (line, look) in looks.iter_mut().enumerate() {
        let range = cx.line(line);
        for &span_index in &spans_on_line[line] {
            let span = &spans[span_index];
            if span.end <= range.start || span.start >= range.end {
                continue;
            }
            let start = span.start.max(range.start) - range.start;
            let end = span.end.min(range.end) - range.start;
            if start >= end {
                continue;
            }
            let touched =
                line == caret_line || (selection.start < span.end && span.start < selection.end);
            match span.kind {
                InlineKind::Marker | InlineKind::Hidden => {
                    if touched {
                        look.marks
                            .push((start..end, Rc::new(Style::default().text_color(TEXT_FAINT))));
                    } else {
                        look.replace.push((start..end, None));
                    }
                }
                InlineKind::Code => {
                    look.marks.push((
                        start..end,
                        Rc::new(
                            Style::default()
                                .bg(CODE_BG)
                                .text_color(TEXT)
                                .text_size(14.0_f32),
                        ),
                    ));
                }
                InlineKind::Link | InlineKind::WebLink => {
                    let missing = matches!(span.kind, InlineKind::Link)
                        && span
                            .target
                            .as_deref()
                            .is_some_and(|target| !titles.borrow().contains(target));
                    let style = if missing {
                        Style::default().text_color(MISSING)
                    } else {
                        Style::default().text_color(ACCENT).underline()
                    };
                    let style = if span.bold { style.bold() } else { style };
                    let style = if span.italic { style.italic() } else { style };
                    look.marks.push((start..end, Rc::new(style)));
                }
                InlineKind::Text => {
                    if span.bold || span.italic {
                        let style = Style::default();
                        let style = if span.bold { style.bold() } else { style };
                        let style = if span.italic { style.italic() } else { style };
                        look.marks.push((start..end, Rc::new(style)));
                    }
                }
            }
        }
    }

    // Block syntax: headings, lists, quotes and code fences.
    let mut table_at = vec![None; line_count];
    let mut code_at = vec![None; line_count];
    if let Some(document) = &document {
        for (index, block) in document.blocks.iter().enumerate() {
            let first = block.start_line.saturating_sub(1);
            let last = block
                .end_line
                .saturating_sub(1)
                .min(line_count.saturating_sub(1));
            if first >= line_count {
                continue;
            }
            match &block.kind {
                BlockKind::Table(_) => {
                    table_at[first] = Some(index);
                }
                BlockKind::Heading { level, .. } => {
                    let look = &mut looks[first];
                    let size = match level {
                        1 => 30.0_f32,
                        2 => 24.0_f32,
                        3 => 20.0_f32,
                        _ => 17.0_f32,
                    };
                    look.style = Some(Rc::new(
                        Style::default().bold().text_size(size).text_color(TEXT),
                    ));
                    let line_range = cx.line(first);
                    let line = &cx.text[line_range.clone()];
                    let mut prefix = line.bytes().take_while(|&b| b == b'#').count();
                    while line.as_bytes().get(prefix) == Some(&b' ') {
                        prefix += 1;
                    }
                    if prefix > 0 {
                        let touched = first == caret_line
                            || (selection.start < line_range.start + prefix
                                && line_range.start < selection.end);
                        if touched {
                            look.marks.push((
                                0..prefix,
                                Rc::new(Style::default().text_color(TEXT_FAINT)),
                            ));
                        } else {
                            look.replace.push((0..prefix, None));
                        }
                    }
                }
                BlockKind::Bullet { marker, .. } => {
                    let look = &mut looks[first];
                    let line_range = cx.line(first);
                    let line = &cx.text[line_range.clone()];
                    let prefix = match marker {
                        ListMarker::Bullet(ch) => line.find(*ch).map(|at| {
                            let mut end = at + ch.len_utf8();
                            if line.as_bytes().get(end) == Some(&b' ') {
                                end += 1;
                            }
                            (at, end)
                        }),
                        ListMarker::Ordered { number, delimiter } => {
                            let marker = format!("{number}{delimiter}");
                            line.find(&marker).map(|at| {
                                let mut end = at + marker.len();
                                if line.as_bytes().get(end) == Some(&b' ') {
                                    end += 1;
                                }
                                (at, end)
                            })
                        }
                    };
                    if let Some((start, end)) = prefix {
                        let touched = first == caret_line
                            || (selection.start < line_range.start + end
                                && line_range.start < selection.end);
                        if touched {
                            look.marks.push((
                                start..end,
                                Rc::new(Style::default().text_color(TEXT_FAINT)),
                            ));
                        } else {
                            let label = match marker {
                                ListMarker::Bullet(_) => "•".to_owned(),
                                ListMarker::Ordered { number, delimiter } => {
                                    format!("{number}{delimiter}")
                                }
                            };
                            let key = hash_of(&format!("list {first} {label}"));
                            look.replace.push((
                                start..end,
                                Some(Widget::new(key, move || {
                                    text(label.clone()).text_color(TEXT_FAINT).into_view()
                                })),
                            ));
                        }
                    }
                }
                BlockKind::Quote { .. } => {
                    for (line, look) in looks
                        .iter_mut()
                        .enumerate()
                        .skip(first)
                        .take(last - first + 1)
                    {
                        let line_range = cx.line(line);
                        let content = &cx.text[line_range.clone()];
                        look.style = Some(Rc::new(
                            Style::default()
                                .pl(12.0_f32)
                                .border_l(2.0_f32)
                                .border_color(HAIRLINE_STRONG)
                                .text_color(TEXT_MUTED),
                        ));
                        if let Some(at) = content.find('>') {
                            let mut end = at + 1;
                            if content.as_bytes().get(end) == Some(&b' ') {
                                end += 1;
                            }
                            let touched = line == caret_line
                                || (selection.start < line_range.start + end
                                    && line_range.start < selection.end);
                            if touched {
                                look.marks.push((
                                    at..end,
                                    Rc::new(Style::default().text_color(TEXT_FAINT)),
                                ));
                            } else {
                                look.replace.push((at..end, None));
                            }
                        }
                    }
                }
                BlockKind::Code(code) => {
                    for look in looks.iter_mut().skip(first).take(last - first + 1) {
                        look.style = Some(Rc::new(
                            Style::default()
                                .bg(CODE_BG)
                                .text_color(TEXT)
                                .text_size(13.5_f32)
                                .font_family(mono)
                                .px(10.0_f32),
                        ));
                    }
                    let caret_inside = (first..=last).contains(&caret_line);
                    let selection_touches =
                        selection.start < block.end && block.start < selection.end;
                    if code.closed && !caret_inside && !selection_touches {
                        code_at[first] = Some(index);
                    }
                }
                _ => {}
            }
        }
    }

    for look in &mut looks {
        look.marks.sort_by_key(|(range, _)| range.start);
        look.replace.sort_by_key(|(range, _)| range.start);
    }

    let mut rows = Vec::with_capacity(line_count);
    let mut line = 0usize;
    while line < line_count {
        if let Some(index) = table_at[line] {
            let block = &document.as_ref().expect("table requires a document").blocks[index];
            let BlockKind::Table(table) = &block.kind else {
                unreachable!();
            };
            let covered = (block.end_line - block.start_line + 1).min(line_count - line);
            let widget = table_widget(
                block.start,
                table.clone(),
                editor,
                cells.clone(),
                focus.clone(),
            );
            rows.push(Row::Block {
                lines: covered,
                style: Some(Rc::new(Style::default().py(6.0_f32))),
                widget,
            });
            line += covered;
        } else if let Some(index) = code_at[line] {
            let block = &document
                .as_ref()
                .expect("code block requires a document")
                .blocks[index];
            let BlockKind::Code(code) = &block.kind else {
                unreachable!();
            };
            let covered = (block.end_line - block.start_line + 1).min(line_count - line);
            let widget = code_block_widget(block.start, code.clone(), mono);
            rows.push(Row::Block {
                lines: covered,
                style: Some(Rc::new(Style::default().py(6.0_f32))),
                widget,
            });
            line += covered;
        } else {
            rows.push(Row::Line(Rc::new(looks[line].clone())));
            line += 1;
        }
    }
    rows
}

fn code_block_widget(start: usize, code: CodeBlock, mono: &str) -> Widget {
    let key = hash_of(&format!("code {start}"));
    let mono = mono.to_owned();
    Widget::new(key, move || {
        let hovered = signal(false);
        let lines: Vec<&str> = code.text.lines().collect();
        let digits = lines.len().max(1).to_string().len();
        let number_width = (digits as f32 * 7.5_f32).max(12.0_f32);
        let language = if code.language.trim().is_empty() {
            "text".to_owned()
        } else {
            code.language.clone()
        };
        let body = code.text.clone();
        let mut rows = div()
            .flex()
            .flex_col()
            .w_full()
            .pl(16.0_f32)
            .pr(16.0_f32)
            .pb(14.0_f32)
            .gap(3.0_f32);
        for (index, line) in lines.iter().enumerate() {
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .gap(14.0_f32)
                    .child(
                        text((index + 1).to_string())
                            .font_family(mono.as_str())
                            .text_size(12.0_f32)
                            .line_height(LineHeight::Relative(1.45_f32))
                            .text_color(TEXT_FAINT)
                            .text_align(TextAlign::Right)
                            .w(number_width),
                    )
                    .child(
                        text((*line).to_owned())
                            .font_family(mono.as_str())
                            .text_size(12.5_f32)
                            .line_height(LineHeight::Relative(1.45_f32))
                            .text_color(TEXT_MUTED),
                    ),
            );
        }
        let copy_button = move || {
            let body = body.clone();
            div()
                .size(28.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .rounded(6.0_f32)
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_RAISED))
                .access(|access| access.label("コードをコピー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    set_clipboard(ClipboardKind::Clipboard, body.clone());
                })
                .child(icon(icons::CONTENT_COPY, 14.0_f32))
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(10.0_f32)
            .bg(CODE_BG)
            .overflow_hidden()
            .on_hover(move |inside| hovered.set(inside))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .h(36.0_f32)
                    .pl(16.0_f32)
                    .pr(6.0_f32)
                    .items_center()
                    .justify_between()
                    .child(
                        text(language)
                            .font_family(mono.as_str())
                            .text_size(11.0_f32)
                            .text_color(TEXT_FAINT),
                    )
                    .child(show(move || hovered.get(), copy_button)),
            )
            .child(rows)
            .into_view()
    })
}

fn table_widget(
    start: usize,
    table: TableBlock,
    editor: EditorRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    focus: CellFocus,
) -> Widget {
    let key = hash_of(&format!("table {start}"));
    Widget::new(key, move || {
        cells.borrow_mut().clear();
        let mut grid = div().flex().flex_col().w_full().gap(1.0_f32).bg(HAIRLINE);
        let mut index = 0usize;
        for (row_index, row) in table.rows.iter().enumerate() {
            let mut row_div = div().flex().flex_row().w_full().gap(1.0_f32);
            for cell in &row.cells {
                row_div = row_div.child(cell_field(
                    cell,
                    row_index == 0,
                    start,
                    index,
                    editor,
                    &cells,
                    &focus,
                ));
                index += 1;
            }
            grid = grid.child(row_div);
        }
        grid.rounded(6.0_f32).into_view()
    })
}

fn cell_field(
    cell: &TableCell,
    header: bool,
    table: usize,
    index: usize,
    editor: EditorRef,
    cells: &Rc<RefCell<Vec<NodeRef>>>,
    focus: &CellFocus,
) -> View {
    type Commit = Rc<dyn Fn(&str, bool)>;

    let reference = node_ref();
    cells.borrow_mut().push(reference);
    let key = CellKey { table, index };
    let draft = signal(unescape_table_cell(&cell.text));
    let last = Rc::new(RefCell::new(unescape_table_cell(&cell.text)));
    let commit: Commit = {
        let start = cell.start;
        let end = cell.end;
        let expected = cell.text.clone();
        let focus = focus.clone();
        Rc::new(move |text: &str, keep_focus: bool| {
            let unchanged = last.borrow().as_str() == text;
            if unchanged {
                return;
            }
            if keep_focus {
                focus.restore.set(Some(key));
            }
            let applied = replace_table_cell(&editor, start, end, &expected, text);
            if keep_focus {
                focus.restore.set(None);
            }
            if applied {
                *last.borrow_mut() = text.to_owned();
            }
        })
    };
    let submit = commit.clone();
    let blur = commit;
    let field_focus = focus.clone();
    let mut field = text_input()
        .value(draft)
        .node_ref(reference)
        .w_full()
        .px(10.0_f32)
        .py(8.0_f32)
        .bg(if header { SURFACE_RAISED } else { SURFACE })
        .text_color(TEXT)
        .text_size(14.0_f32)
        .on_submit(move |text| submit(text, true))
        .on_focus_change(move |focused| {
            if focused {
                field_focus.focused(key, reference);
            } else {
                blur(&draft.get_untracked(), false);
            }
        });
    if header {
        field = field.bold();
    }
    let view = div()
        .flex_1()
        .min_w(0.0_f32)
        .bg(if header { SURFACE_RAISED } else { SURFACE })
        .child(field)
        .into_view();
    focus.register(key, reference);
    focus.restore_after_rebuild(key, reference);
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use anti_webui::core::Ui;
    use anti_webui::core::event::*;
    use anti_webui::core::geometry::{PointF, RectI, Scale, SizeI};
    use anti_webui::core::tree::{NodeKind, with_doc};

    fn mount(proof: Proof) -> Ui {
        let mut ui = Ui::new(move || proof_layout(proof.clone()));
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1280, 900),
            scale: Scale(100),
        });
        ui.handle_event(WindowEvent::Focused(true));
        ui.update();
        ui
    }

    fn press(ui: &mut Ui, p: PointF, time: u32) {
        ui.handle_event(WindowEvent::PointerButton {
            position: p,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::default(),
            time,
        });
    }

    fn release(ui: &mut Ui, p: PointF, time: u32) {
        ui.handle_event(WindowEvent::PointerButton {
            position: p,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::default(),
            time,
        });
    }

    fn click(ui: &mut Ui, p: PointF, time: u32) {
        press(ui, p, time);
        release(ui, p, time + 5);
        ui.update();
    }

    fn at(r: RectI, fx: f32, fy: f32) -> PointF {
        PointF::new(
            r.x as f32 + r.width as f32 * fx,
            r.y as f32 + r.height as f32 * fy,
        )
    }

    fn key(ui: &mut Ui, key: Key, text: Option<&str>, modifiers: Modifiers) {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: key.clone(),
            text: text.map(Into::into),
            modifiers,
            pressed: true,
            repeat: false,
        }));
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key,
            text: None,
            modifiers,
            pressed: false,
            repeat: false,
        }));
        ui.update();
    }

    fn typ(ui: &mut Ui, s: &str) {
        for c in s.chars() {
            let text = c.to_string();
            key(
                ui,
                Key::Character(text.clone()),
                Some(&text),
                Modifiers::default(),
            );
        }
    }

    fn named(ui: &mut Ui, named_key: NamedKey, modifiers: Modifiers) {
        key(ui, Key::Named(named_key), None, modifiers);
    }

    fn displayed_rows(proof: &Proof) -> Vec<String> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            d.nodes[host]
                .children
                .iter()
                .map(|&div| {
                    let text = d.nodes[div]
                        .children
                        .first()
                        .copied()
                        .filter(|&child| d.nodes[child].is_text());
                    match text.map(|child| &d.nodes[child].kind) {
                        Some(NodeKind::Text(t)) => t.text.trim_end_matches(' ').to_owned(),
                        _ => "<block>".to_owned(),
                    }
                })
                .collect()
        })
    }

    fn cell_center(proof: &Proof, index: usize) -> PointF {
        let cell = proof.cells.borrow()[index];
        at(cell.rect().expect("table cell laid out"), 0.5, 0.5)
    }

    fn selection(proof: &Proof) -> (usize, usize) {
        proof.editor.with(|e| (e.anchor, e.focus)).expect("editor")
    }

    fn row_rect(proof: &Proof, index: usize) -> RectI {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[index];
            d.window_rect(row).expect("row laid out")
        })
    }

    fn text_nodes(proof: &Proof) -> Vec<String> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut texts = Vec::new();
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind {
                    texts.push(t.text.clone());
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            texts
        })
    }

    fn find_text_node(proof: &Proof, wanted: &str) -> Option<anti_webui::core::tree::NodeId> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text == wanted
                {
                    return Some(id);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    fn text_font_family(proof: &Proof, wanted: &str) -> Option<String> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text.trim_end_matches(' ') == wanted
                {
                    return Some(d.nodes[id].computed.font_family.0.to_string());
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    fn hover_at(ui: &mut Ui, point: PointF) {
        ui.handle_event(WindowEvent::PointerMoved {
            position: point,
            modifiers: Modifiers::default(),
        });
        ui.update();
    }

    fn leave(ui: &mut Ui) {
        ui.handle_event(WindowEvent::PointerLeft);
        ui.update();
    }

    #[test]
    fn typing_a_marker_wraps_ascii_and_japanese_selections() {
        for (label, source, selected) in [
            ("ascii", "before word after", "word"),
            ("japanese", "前 日本語 後", "日本語"),
        ] {
            for (typed, open, close) in [("*", "*", "*"), ("`", "`", "`"), ("[", "[[", "]]")] {
                let proof = Proof::new();
                proof.source.set(source.to_owned());
                let mut ui = mount(proof.clone());
                let start = source.find(selected).unwrap();
                let end = start + selected.len();
                proof.host.focus();
                proof.editor.select(start, end);
                ui.update();

                typ(&mut ui, typed);

                let expected = format!(
                    "{}{open}{selected}{close}{}",
                    &source[..start],
                    &source[end..]
                );
                assert_eq!(
                    proof.source.get_untracked(),
                    expected,
                    "{label}: typing {typed:?} wraps the selection"
                );
                let caret = start + open.len() + selected.len();
                assert_eq!(
                    selection(&proof),
                    (caret, caret),
                    "{label}: the caret collapses inside the closing marker(s)"
                );
                let text = proof.source.get_untracked();
                assert!(text[..caret].ends_with(selected), "{label}: {text}");
                assert!(text[caret..].starts_with(close), "{label}: {text}");
            }
        }
    }

    #[test]
    fn wrapped_selection_is_one_undo_step() {
        let proof = Proof::new();
        let source = "before word after";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("word").unwrap();
        let end = start + "word".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        typ(&mut ui, "*");
        assert_eq!(proof.source.get_untracked(), "before *word* after");

        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(
            proof.source.get_untracked(),
            source,
            "one undo restores what was selected"
        );
    }

    #[test]
    fn ctrl_b_wraps_the_selection_like_star() {
        let proof = Proof::new();
        let source = "before word after";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("word").unwrap();
        let end = start + "word".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        key(
            &mut ui,
            Key::Character("b".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "before *word* after");
        let caret = start + 1 + "word".len();
        assert_eq!(selection(&proof), (caret, caret));
    }

    #[test]
    fn markers_without_a_selection_still_insert_literally() {
        for typed in ["*", "`", "["] {
            let proof = Proof::new();
            proof.source.set("ab".to_owned());
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(1, 1);
            ui.update();

            typ(&mut ui, typed);
            assert_eq!(proof.source.get_untracked(), format!("a{typed}b"));
            assert_eq!(selection(&proof), (2, 2));
        }

        let proof = Proof::new();
        proof.source.set("ab".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();
        key(
            &mut ui,
            Key::Character("b".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "ab");
        assert_eq!(selection(&proof), (1, 1));
    }

    #[test]
    fn modifier_combinations_do_not_wrap_the_selection() {
        let combos = [
            ("ctrl+[", Key::Character("[".into()), Modifiers::PRIMARY),
            (
                "alt+[",
                Key::Character("[".into()),
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
            ),
            (
                "ctrl+shift+b",
                Key::Character("b".into()),
                Modifiers {
                    shift: true,
                    ..Modifiers::PRIMARY
                },
            ),
        ];
        for (label, pressed, modifiers) in combos {
            let proof = Proof::new();
            let source = "before word after";
            proof.source.set(source.to_owned());
            let mut ui = mount(proof.clone());
            let start = source.find("word").unwrap();
            let end = start + "word".len();
            proof.host.focus();
            proof.editor.select(start, end);
            ui.update();

            key(&mut ui, pressed, None, modifiers);
            assert_eq!(proof.source.get_untracked(), source, "{label}");
            assert_eq!(
                selection(&proof),
                (start, end),
                "{label}: the selection is preserved"
            );
        }
    }

    #[test]
    fn marker_keys_that_type_other_text_insert_it_without_wrapping() {
        for (pressed, typed) in [("*", "x"), ("`", "y"), ("[", "“")] {
            let proof = Proof::new();
            let source = "before word after";
            proof.source.set(source.to_owned());
            let mut ui = mount(proof.clone());
            let start = source.find("word").unwrap();
            let end = start + "word".len();
            proof.host.focus();
            proof.editor.select(start, end);
            ui.update();

            key(
                &mut ui,
                Key::Character(pressed.into()),
                Some(typed),
                Modifiers::default(),
            );
            assert_eq!(
                proof.source.get_untracked(),
                format!("before {typed} after"),
                "a {pressed:?} key that types {typed:?} inserts its text"
            );
            let caret = start + typed.len();
            assert_eq!(selection(&proof), (caret, caret), "{pressed:?}");
        }
    }

    #[test]
    fn table_cell_keys_do_not_wrap_the_main_editor_selection() {
        let proof = Proof::new();
        let source = "word\n\n| 名前 | 本文 |\n| :--- | :--- |\n| c | d |\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("word").unwrap();
        let end = start + "word".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        let center = cell_center(&proof, 2);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), source);
        assert_eq!(selection(&proof), (start, end));

        typ(&mut ui, "*");
        assert_eq!(proof.source.get_untracked(), source);
        assert_eq!(selection(&proof), (start, end));

        typ(&mut ui, "[");
        assert_eq!(proof.source.get_untracked(), source);
        assert_eq!(selection(&proof), (start, end));

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        ui.update();
        let after = proof.source.get_untracked();
        assert!(after.contains("| *[ | d |"), "{after}");
        assert!(after.contains("word"), "{after}");
        assert!(!after.contains("*word*"), "{after}");
        assert_eq!(selection(&proof), (start, end));
    }

    #[test]
    fn wiki_markers_hide_away_from_the_caret_and_show_on_its_line() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "強調 と 斜体 と code、Folio と 未作成。",
            "markers are hidden on lines the caret is not on"
        );
        assert_eq!(
            rows[4], "箇条書き",
            "the source marker is replaced by a widget"
        );

        let source = proof.source.get_untracked();
        let at = source.find("強調").unwrap();
        proof.editor.select(at, at);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "**強調** と *斜体* と `code`、[[Folio]] と [[未作成]]。",
            "the caret's line shows the wiki source markers"
        );
        assert_eq!(rows[7], "<block>", "the table is one block row");
    }

    #[test]
    fn table_cell_edits_replace_only_the_cell_span() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let before = proof.source.get_untracked();
        assert!(before.contains("| [[Folio|表示名]] | 値 |"));

        let center = cell_center(&proof, 3);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "新しい値");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        ui.update();

        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 新しい値 |"), "{after}");
        assert!(after.contains("| a \\| b | 空 |"), "{after}");

        // Editing a cell that contains a pipe escapes it when committing.
        let center = cell_center(&proof, 4);
        click(&mut ui, center, 100);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "x|y");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        ui.update();
        let after = proof.source.get_untracked();
        assert!(after.contains("| x\\|y | 空 |"), "{after}");
        assert!(after.contains("| 名前 | 本文 |"), "{after}");
    }

    #[test]
    fn japanese_ime_in_a_cell_commits_to_the_buffer() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let center = cell_center(&proof, 3);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        ui.handle_event(WindowEvent::Ime(ImeUpdate {
            preedit: Some(("にほ".into(), None)),
            commit: None,
            delete_surrounding: None,
        }));
        ui.update();
        assert!(!proof.source.get_untracked().contains("にほ"));
        ui.handle_event(WindowEvent::Ime(ImeUpdate {
            preedit: None,
            commit: Some("日本".into()),
            delete_surrounding: None,
        }));
        ui.update();
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        ui.update();
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 日本 |"), "{after}");
    }

    #[test]
    fn leaving_a_cell_commits_its_draft() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let center = cell_center(&proof, 3);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "離脱");
        let next = cell_center(&proof, 4);
        click(&mut ui, next, 100);
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 離脱 |"), "{after}");
    }

    #[test]
    fn enter_with_unchanged_text_does_not_drop_later_edits() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let center = cell_center(&proof, 3);
        click(&mut ui, center, 0);
        // Submitting without a change must not latch the cell as done.
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "後");
        let next = cell_center(&proof, 4);
        click(&mut ui, next, 100);
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 後 |"), "{after}");
    }

    #[test]
    fn double_enter_commits_once_and_keeps_the_cell_editable() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let center = cell_center(&proof, 3);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "改訂");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 改訂 |"), "{after}");
        assert_eq!(after.matches("改訂").count(), 1, "{after}");

        // The rebuilt cell still has focus, so a later edit and blur commit too.
        typ(&mut ui, "追");
        let next = cell_center(&proof, 4);
        click(&mut ui, next, 100);
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 追改訂 |"), "{after}");
    }

    #[test]
    fn clicking_another_cell_keeps_focus_on_it_after_the_row_rebuilds() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        let first = cell_center(&proof, 3);
        click(&mut ui, first, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "移動");
        let second = cell_center(&proof, 4);
        click(&mut ui, second, 100);
        typ(&mut ui, "次");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        let after = proof.source.get_untracked();
        assert!(after.contains("| [[Folio|表示名]] | 移動 |"), "{after}");
        assert!(after.contains("| 次a \\| b | 空 |"), "{after}");
    }

    #[test]
    fn compact_table_trailing_backslash_does_not_escape_the_next_pipe() {
        let proof = Proof::new();
        proof.source.set("|a|b|\n|:-|:-|\n|c|d|\n".to_owned());
        let mut ui = mount(proof.clone());
        let center = cell_center(&proof, 0);
        click(&mut ui, center, 0);
        key(
            &mut ui,
            Key::Character("a".into()),
            None,
            Modifiers::PRIMARY,
        );
        typ(&mut ui, "x\\");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        let after = proof.source.get_untracked();
        assert!(after.contains("|x\\ |b|"), "{after}");
    }

    #[test]
    fn cell_commit_rejects_stale_offsets_and_non_char_boundaries() {
        let proof = Proof::new();
        proof
            .source
            .set("| 日本 | 目標 |\n| :--- | :--- |\n| a | b |\n".to_owned());
        let mut ui = mount(proof.clone());
        ui.update();
        let body = proof.editor.text();
        let jp_start = body.find("日本").unwrap();
        let jp_end = jp_start + "日本".len();
        let target_start = body.find("目標").unwrap();
        let target_end = target_start + "目標".len();

        // Offsets inside a multi-byte character, past the end and reversed are rejected
        // without panicking or touching the buffer.
        assert!(!replace_table_cell(
            &proof.editor,
            jp_start + 1,
            jp_end,
            "日本",
            "新"
        ));
        assert!(!replace_table_cell(
            &proof.editor,
            jp_start,
            body.len() + 5,
            "日本",
            "新"
        ));
        assert!(!replace_table_cell(
            &proof.editor,
            jp_end,
            jp_start,
            "日本",
            "新"
        ));
        // The span no longer holds the captured cell text.
        assert!(!replace_table_cell(
            &proof.editor,
            jp_start,
            jp_end,
            "別",
            "新"
        ));
        assert_eq!(proof.editor.text(), body);

        // Applying a valid edit earlier shifts later spans; their captured offsets are stale.
        assert!(replace_table_cell(
            &proof.editor,
            jp_start,
            jp_end,
            "日本",
            "新しい日本"
        ));
        assert!(!replace_table_cell(
            &proof.editor,
            target_start,
            target_end,
            "目標",
            "変更"
        ));
        let after = proof.editor.text();
        assert!(after.contains("| 新しい日本 | 目標 |"), "{after}");
        ui.update();
        assert!(
            proof
                .source
                .get_untracked()
                .contains("| 新しい日本 | 目標 |")
        );
    }

    #[test]
    fn closed_code_block_away_from_caret_renders_as_one_block_with_chrome() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "<block>", "the closed code fence is one block row");
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("```") || row == "fn main() {}" || row == "let x = 1;"),
            "the source lines are not rows: {rows:?}"
        );

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "rust"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "1"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "2"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "fn main() {}"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "let x = 1;"), "{texts:?}");
        assert!(!texts.iter().any(|text| text.contains("```")), "{texts:?}");
        assert_eq!(
            text_font_family(&proof, "fn main() {}"),
            Some(crate::fonts().1.clone()),
            "the rendered code uses the mono font"
        );
    }

    #[test]
    fn clicking_a_collapsed_code_block_reveals_editable_source_lines() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert_eq!(displayed_rows(&proof)[2], "<block>");

        let block = row_rect(&proof, 2);
        click(&mut ui, at(block, 0.5, 0.5), 0);
        let start = source.find("```rust").unwrap();
        assert_eq!(
            selection(&proof),
            (start, start),
            "clicking a block places the caret at its start"
        );

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "```rust");
        assert_eq!(rows[3], "fn main() {}");
        assert_eq!(rows[4], "let x = 1;");
        assert_eq!(rows[5], "```");
        assert_eq!(
            text_font_family(&proof, "let x = 1;"),
            Some(crate::fonts().1.clone()),
            "editable code lines use the mono font"
        );

        let end = source.find("let x = 1;").unwrap() + "let x = 1;".len();
        proof.editor.select(end, end);
        ui.update();
        typ(&mut ui, "x");
        assert!(
            proof.source.get_untracked().contains("let x = 1;x\n```"),
            "{}",
            proof.source.get_untracked()
        );

        proof.editor.select(0, 0);
        ui.update();
        assert_eq!(
            displayed_rows(&proof)[2],
            "<block>",
            "leaving the block collapses it again"
        );
    }

    #[test]
    fn code_block_label_falls_back_to_text_and_unclosed_fences_stay_source() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n```\nlet x = 1;\n```\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert!(
            text_nodes(&proof).iter().any(|text| text == "text"),
            "an empty info string renders the text label"
        );

        let proof = Proof::new();
        let source = "intro\n\n```rust\nlet x = 1;\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let rows = displayed_rows(&proof);
        assert!(rows.iter().any(|row| row == "```rust"), "{rows:?}");
        assert!(rows.iter().any(|row| row == "let x = 1;"), "{rows:?}");
        assert!(
            !rows.iter().any(|row| row == "<block>"),
            "an unclosed fence stays editable source: {rows:?}"
        );
    }

    #[test]
    fn code_block_copy_button_is_hover_only_and_copies_the_body() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let copy_icon = icons::CONTENT_COPY.ch.to_string();
        assert!(
            find_text_node(&proof, &copy_icon).is_none(),
            "the copy button is hidden without hover"
        );
        let block = row_rect(&proof, 2);
        hover_at(&mut ui, at(block, 0.25, 0.8));
        let icon_node = find_text_node(&proof, &copy_icon).expect("copy icon appears on hover");
        let button_rect = with_doc(|d| {
            let mut id = icon_node;
            while d.nodes[id].listeners.click.is_none() {
                id = d.nodes[id].parent.expect("copy button listens for clicks");
            }
            d.window_rect(id).expect("copy button laid out")
        });
        let point = at(button_rect, 0.5, 0.5);
        hover_at(&mut ui, point);
        ui.take_requests();
        click(&mut ui, point, 10);

        let requests = ui.take_requests();
        assert!(
            requests.iter().any(|request| matches!(
                request,
                anti_webui::core::platform::PlatformRequest::SetClipboard {
                    kind: ClipboardKind::Clipboard,
                    text,
                } if text == "fn main() {}\nlet x = 1;"
            )),
            "{requests:?}"
        );
        assert_eq!(
            selection(&proof),
            (0, 0),
            "clicking copy does not move the editor caret"
        );

        leave(&mut ui);
        assert!(
            find_text_node(&proof, &copy_icon).is_none(),
            "the copy button hides when the pointer leaves"
        );
    }
}
