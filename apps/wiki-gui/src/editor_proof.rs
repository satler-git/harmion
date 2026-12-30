//! Experimental proof for W-11's editor surface.
//!
//! It drives `text_editor` directly instead of `markdown_editor`:
//!
//! - wiki syntax is decorated from `wiki-core`'s document/inline parse, and
//! - a table is a `Row::Block` widget whose cells are editable in place, and
//! - a closed code fence away from the caret is a `Row::Block` widget with a language label,
//!   line numbers and a hover-only copy button, and
//! - a wiki embed away from the caret is a `Row::Block` widget whose cap holds the collapse
//!   toggle, the target title, a snippet label and the open/menu buttons, over a quiet preview
//!   body; nested embeds indent, depth 4 and beyond fall back to a link, and an unresolved
//!   target shows a short quiet placeholder.
//!
//! The proof is isolated behind `--line-look-proof`. The Folio shell (the
//! default since 2026-12-24) shares `editor_view` and this module's widgets.

use crate::folio_theme::{
    ACCENT, ACCENT_QUIET, BG, BLOCK_RADIUS, CARET, CODE_BG, CONTROL_BORDER, DANGER, ELEVATED,
    EMBED_BODY_LINE_GAP, EMBED_BODY_PAD_BOTTOM, EMBED_BODY_PAD_TOP, EMBED_BRACKET,
    EMBED_BRACKET_FOCUS, EMBED_BRACKET_GUTTER, EMBED_BRACKET_PITCH, EMBED_BRACKET_RETURN,
    EMBED_BRACKET_WIDTH, EMBED_CAP_HEIGHT, EMBED_CAP_HEIGHT_READ_ONLY, EMBED_TITLE_GAP,
    FIND_ACTIVE, FIND_MATCH, HAIRLINE, HAIRLINE_STRONG, HIT_TARGET, HORIZONTAL_RULE_WIDTH,
    INLINE_CODE_BG, INLINE_CODE_TEXT, LINE_BODY, LINE_CODE, LINE_CODE_EDITOR, LINE_EMBED,
    LINE_EMBED_BODY, LINE_TITLE, MISSING_BODY, RADIUS_ACTION, RADIUS_CONTROL, RADIUS_ICON,
    RADIUS_ROUND, RADIUS_TINY, SCRIM_POPOVER, SURFACE, SURFACE_HOVER, SURFACE_RAISED, TEXT,
    TEXT_FAINT, TEXT_MUTED, TYPE_BODY, TYPE_CAPTION, TYPE_CODE_EDITOR, TYPE_DETAIL,
    TYPE_EMBED_BODY, TYPE_EMBED_TITLE, TYPE_H1, TYPE_H2, TYPE_H3, TYPE_INLINE_CODE, TYPE_LABEL,
    TYPE_SMALL,
};
use crate::icons;
use crate::source::{Conflict, InterpreterDisplay};
use crate::syntax;
use crate::ui::icon;
use anti_webui::prelude::*;
use harmion_wiki_core::{
    BlockKind, CodeBlock, ColumnPosition, CompletionPart, CompletionTrigger, Document, Embed,
    FenceSpec, GUIDE_DASH_OFF, GUIDE_DASH_ON, InlineKind, KeyInput, LinkCompletionCandidate,
    LinkTarget, ListMarker, RowPosition, TableBlock, TableCell, TableCellPos, completion_patch,
    completion_trigger_at, context_for, delete_table_column, delete_table_row, embed_removal_range,
    evaluate as evaluate_edit_rule, hidden_line_indices, indent_guides, inline_elements,
    inline_spans, insert_table_column, insert_table_row, is_rule_key, line_index_of,
    parse_document, parse_markdown_table, rank_link_candidates, retain_folds, reveal_folds,
    table_column_width_ratios, task_item_at, toggle_fold, toggle_task_at, unescape_table_cell,
    update_table_cell, visible_list_controls,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

const KNOWN_TITLES: &[&str] = &["Folio", "今日のデイリー"];

pub(crate) type TitleSet = Rc<RefCell<BTreeSet<String>>>;

pub(crate) fn title_set(titles: impl IntoIterator<Item = String>) -> TitleSet {
    Rc::new(RefCell::new(titles.into_iter().collect()))
}

/// How a body link was activated (D-52).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkGesture {
    /// A plain click: the current tab.
    Current,
    /// The primary modifier (Ctrl/Cmd) or a middle click: a background tab in
    /// this window.
    Background,
    /// The command palette's `Shift+Enter`: a new background tab in this
    /// window without switching to it.
    BackgroundNew,
    /// The primary modifier plus Shift: a new foreground tab in this window.
    NewTab,
    /// A new window opened in the foreground.
    NewWindow,
    /// Shift-click (or the palette's smart send): a background tab in the
    /// most recently focused other window, creating one when none exists.
    SendToWindow,
}

/// Where the clicked link sits in the host body, when the click came from the
/// body itself. The chooser uses this to normalize the clicked link to an
/// `id:` reference without touching a stale or shifted range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkClick {
    /// The editor the click came from. A tab body and an in-place embed each
    /// have their own editor, so normalization edits this one, not the tab's.
    pub(crate) editor: EditorRef,
    /// Byte range of the whole `[[...]]` link.
    pub(crate) range: Range<usize>,
    /// The raw `[[...]]` target, the part before `|`.
    pub(crate) target: String,
    /// The displayed label: the authored label, or the target when unlabelled.
    pub(crate) label: String,
    /// The link source exactly as it was clicked.
    pub(crate) source: String,
}

/// One body link activation: the target, the click gesture and, for host-body
/// links, the clicked source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkActivation {
    /// The document buffer the clicked link belongs to. A tab body passes the
    /// tab's buffer id; an editable embed passes the target buffer's id (the
    /// embedding side wires this when it builds its `editor_view` call).
    pub(crate) source_id: String,
    /// The raw `[[...]]` target, the part before `|`.
    pub(crate) target: String,
    pub(crate) gesture: LinkGesture,
    pub(crate) click: Option<LinkClick>,
}

/// A link click claimed at `pointer_down`, before the editor places the caret.
/// `pointer_up` without a drag activates it; a drag keeps the normal text
/// selection gesture instead.
struct PendingLinkClick {
    activation: LinkActivation,
    position: PointF,
    button: PointerButton,
}

/// Opens a body link. The activation carries the source buffer id and, for a
/// host-body click, the clicked editor and link location, so the shell can
/// normalize the link in the right buffer and editor.
pub(crate) type LinkOpener = Rc<dyn Fn(&LinkActivation)>;

/// The gesture a click asks for. The primary modifier (Ctrl/Cmd) wins over
/// Shift: Ctrl+Shift+click opens a foreground tab, Ctrl+click a background
/// tab, and Shift+click sends the page to another window (or opens one when
/// no other window exists).
pub(crate) fn link_gesture(modifiers: Modifiers) -> LinkGesture {
    if modifiers.primary() {
        if modifiers.shift {
            LinkGesture::NewTab
        } else {
            LinkGesture::Background
        }
    } else if modifiers.shift {
        LinkGesture::SendToWindow
    } else {
        LinkGesture::Current
    }
}

/// The wiki link at a byte of the text, from the inline spans. A web link, a
/// non-link byte or a link without a target returns `None`.
fn link_hit_at(text: &str, at: usize, editor: EditorRef) -> Option<LinkClick> {
    let spans = inline_spans(text);
    let index = spans
        .iter()
        .position(|span| span.kind == InlineKind::Link && (span.start..span.end).contains(&at))?;
    let span = &spans[index];
    let target = span
        .target
        .as_ref()
        .filter(|target| !target.trim().is_empty())?
        .clone();
    let label = span.label.clone().unwrap_or_else(|| target.clone());
    let mut start = span.start;
    let mut end = span.end;
    // A labelled link has its target hidden before the label; the syntax
    // markers are `[[` and `]]`. Adjacent bold/italic markers are not part of
    // the link.
    if index > 0 {
        let hidden = &spans[index - 1];
        if hidden.kind == InlineKind::Hidden && hidden.end == start {
            start = hidden.start;
        }
    }
    if let Some(marker) = spans.iter().rev().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.end == start
            && text.get(candidate.start..candidate.end) == Some("[[")
    }) {
        start = marker.start;
    }
    // An empty label (`[[target|]]`) has a `|` marker between the link span
    // and `]]`; include it so the whole source is replaced.
    if let Some(marker) = spans.iter().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.start == end
            && text.get(candidate.start..candidate.end) == Some("|")
    }) {
        end = marker.end;
    }
    if let Some(marker) = spans.iter().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.start == end
            && text.get(candidate.start..candidate.end) == Some("]]")
    }) {
        end = marker.end;
    }
    Some(LinkClick {
        editor,
        range: start..end,
        target,
        label,
        source: text.get(start..end)?.to_owned(),
    })
}

/// The wiki link target at a byte of the text. A web link, a non-link byte or
/// a link without a target returns `None`.
#[cfg(test)]
fn link_at(text: &str, at: usize) -> Option<String> {
    let spans = inline_spans(text);
    spans
        .into_iter()
        .find(|span| span.kind == InlineKind::Link && (span.start..span.end).contains(&at))
        .and_then(|span| span.target)
        .filter(|target| !target.trim().is_empty())
}

/// Whether a wiki link target names a page the title set does not know. `id:`
/// targets name a Content and cannot be proven missing; a `#fragment` is not
/// part of the page title. The title set holds both titles and aliases.
fn link_is_missing(target: &str, titles: &BTreeSet<String>) -> bool {
    let target = target.trim();
    if target.starts_with("id:") {
        return false;
    }
    let title = target.split('#').next().unwrap_or(target).trim();
    !titles.contains(title)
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

pub(crate) fn hash_of(s: &str) -> u64 {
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

/// Where the caret should land when a move focuses a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellCaret {
    Start,
    End,
}

/// Tracks the current node of each table cell so focus survives a commit-triggered rebuild.
#[derive(Clone)]
struct CellFocus {
    refs: Rc<RefCell<HashMap<CellKey, NodeRef>>>,
    restore: Rc<Cell<Option<CellKey>>>,
    restore_caret: Rc<Cell<Option<(CellKey, CellCaret)>>>,
    /// View-local table state (source toggle, active cell, scroll offset)
    /// keyed by the table block's start byte, surviving row rebuilds.
    tables: Rc<RefCell<HashMap<usize, Rc<TableUiState>>>>,
    table_owner: Option<Owner>,
    /// The embedded editor subtree's focus signal and host. A table cell is a
    /// separate input below the host, so focus moving to it still counts as
    /// focus in the embedded target.
    subtree_focus: Option<(Signal<bool>, NodeRef)>,
    /// True only while this editor's own host or one of its table cells is
    /// focused, not a nested embed editor below it. Nested page embeds use it
    /// to colour only the level being edited.
    direct_focus: Option<Signal<bool>>,
}

impl CellFocus {
    fn new() -> Self {
        Self {
            refs: Rc::new(RefCell::new(HashMap::new())),
            restore: Rc::new(Cell::new(None)),
            restore_caret: Rc::new(Cell::new(None)),
            tables: Rc::new(RefCell::new(HashMap::new())),
            table_owner: Owner::current(),
            subtree_focus: None,
            direct_focus: None,
        }
    }

    fn table_state(&self, key: usize) -> Rc<TableUiState> {
        if let Some(state) = self.tables.borrow().get(&key) {
            return state.clone();
        }
        let state = TableUiState::new(self.table_owner);
        let state = Rc::new(state);
        self.tables.borrow_mut().insert(key, state.clone());
        state
    }

    fn focus_key(&self, key: CellKey) {
        self.focus_key_with_caret(key, None);
    }

    fn focus_key_with_caret(&self, key: CellKey, caret: Option<CellCaret>) {
        if let Some(reference) = self.refs.borrow().get(&key).copied()
            && reference.get().is_some()
        {
            if let Some(caret) = caret {
                Self::place_cell_caret(reference, caret);
            }
            self.clear_restore();
            reference.focus();
        } else {
            self.set_restore(Some(key), caret);
        }
    }

    fn set_restore(&self, key: Option<CellKey>, caret: Option<CellCaret>) {
        self.restore.set(key);
        self.restore_caret.set(key.zip(caret));
        anti_webui::core::tree::with_doc(|document| document.mark_paint());
    }

    fn clear_restore(&self) {
        self.restore.set(None);
        self.restore_caret.set(None);
    }

    fn place_cell_caret(reference: NodeRef, caret: CellCaret) {
        let Some(id) = reference.get() else {
            return;
        };
        anti_webui::core::tree::with_doc(|document| {
            let Some(edit) = document.get_mut(id).and_then(|node| match &mut node.kind {
                anti_webui::core::tree::NodeKind::Edit(edit) => Some(edit),
                _ => None,
            }) else {
                return;
            };
            let offset = match caret {
                CellCaret::Start => 0,
                CellCaret::End => edit.text.len(),
            };
            if edit.anchor != offset || edit.focus != offset {
                edit.select_range(offset, offset);
                document.mark_paint();
            }
        });
    }

    fn with_subtree_focus(
        mut self,
        focus: Signal<bool>,
        host: NodeRef,
        direct_focus: Option<Signal<bool>>,
    ) -> Self {
        self.subtree_focus = Some((focus, host));
        self.direct_focus = direct_focus;
        self
    }

    /// Updates the embedded target's focus signal from the actual focused
    /// node, counting any descendant of the editor host (a table cell, for
    /// example) as focused. The direct signal is true only for the host itself
    /// or one of its registered table cells, so a nested editor does not light
    /// up its ancestors' brackets.
    fn sync_subtree_focus(&self) {
        let Some((focus, host)) = self.subtree_focus else {
            return;
        };
        let Some(host) = host.get() else {
            focus.set(false);
            if let Some(direct) = self.direct_focus {
                direct.set(false);
            }
            return;
        };
        let (subtree, direct_now) = anti_webui::core::tree::with_doc(|document| {
            let focused = document.state.focused;
            let direct_now = focused.is_some_and(|id| {
                id == host
                    || self
                        .refs
                        .borrow()
                        .values()
                        .any(|reference| reference.get() == Some(id))
            });
            let mut current = focused;
            let mut subtree = false;
            while let Some(id) = current {
                if id == host {
                    subtree = true;
                    break;
                }
                current = document.nodes.get(id).and_then(|node| node.parent);
            }
            (subtree, direct_now)
        });
        focus.set(subtree);
        if let Some(direct) = self.direct_focus {
            direct.set(direct_now);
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
            let caret = self
                .restore_caret
                .take()
                .filter(|(stored, _)| *stored == key)
                .map(|(_, caret)| caret);
            if let Some(caret) = caret {
                Self::place_cell_caret(reference, caret);
            }
            reference.focus();
        }
    }
}

/// Replace one table cell only if its captured span still holds `expected`.
///
/// Matches `wiki_core::replace_table_cells`' escaping, including the space that keeps a
/// trailing backslash from escaping the next cell's pipe in a compact table. Returns whether
/// the span was valid and the replacement submitted.
#[cfg(test)]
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
    let escaped = harmion_wiki_core::escape_table_cell(draft);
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
    pub(crate) resolver: Rc<StaticEmbedResolver>,
    /// Body links the proof was asked to open, in click order.
    pub(crate) links: Rc<RefCell<Vec<LinkActivation>>>,
    /// Folded list-item line starts, like a tab's view state.
    pub(crate) folded: Signal<Vec<usize>>,
}

impl Proof {
    pub(crate) fn new() -> Self {
        let source = signal(SAMPLE.to_owned());
        let editor = editor_ref();
        let host = node_ref();
        let cells = Rc::new(RefCell::new(Vec::new()));
        let resolver = Rc::new(StaticEmbedResolver::default());
        Self {
            source,
            editor,
            host,
            cells,
            resolver,
            links: Rc::new(RefCell::new(Vec::new())),
            folded: signal(Vec::new()),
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
        resolver,
        links,
        folded,
    } = proof;
    let decorated_cells = cells.clone();
    let titles = title_set(KNOWN_TITLES.iter().map(|title| (*title).to_owned()));
    let opened = links.clone();
    let opener: LinkOpener = Rc::new(move |activation: &LinkActivation| {
        opened.borrow_mut().push(activation.clone());
    });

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
                // Match the shell's body-column padding so the fold gutter to
                // the left of the text stays inside the scroll viewport.
                .pl(24.0_f32)
                .child(editor_view(
                    source,
                    editor,
                    host,
                    decorated_cells,
                    titles,
                    resolver,
                    opener,
                    "proof",
                    sans.as_str(),
                    EditorOptions {
                        folded: Some(folded),
                        ..Default::default()
                    },
                )),
        )
        .child(
            div()
                .w(380.0_f32)
                .h_full()
                .overflow_y_scroll()
                .p(14.0_f32)
                .bg(CODE_BG)
                .rounded(RADIUS_CONTROL)
                .child(
                    text(move || source.get())
                        .font_family(mono.as_str())
                        .text_size(TYPE_DETAIL)
                        .text_color(TEXT_MUTED),
                ),
        )
}

/// How one editor surface differs from the main body editor. An embedded
/// target is edited with its own view handles and a depth one level deeper;
/// a snippet is shown and edited as plain monospace text.
/// In-page find highlights: every match plus the active one, in body bytes.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct FindHighlights {
    pub(crate) matches: Vec<Range<usize>>,
    pub(crate) active: Option<Range<usize>>,
}

#[derive(Clone)]
pub(crate) struct EditorOptions {
    /// The depth of an embed directly in this editor's body. The main body
    /// starts at 1; an embed at depth 1 starts its own body at depth 2.
    pub(crate) base_depth: usize,
    /// The occurrence path of this editor, used to give each embedded view its
    /// own editor handles without colliding with another occurrence.
    pub(crate) path: String,
    /// A snippet: plain monospace editing without wiki decorations.
    pub(crate) code: bool,
    /// The syntax language for a snippet code editor. `None` on page editors,
    /// whose code fences carry their own language.
    pub(crate) code_language: Option<String>,
    /// Where Escape returns focus, when this editor is an embedded target.
    pub(crate) return_focus: Option<NodeRef>,
    /// An embedded target keeps rendering its blocks while it is not focused:
    /// its initial caret must not turn a whole-document embed back into source.
    pub(crate) caret_source_needs_focus: bool,
    /// How far a wide block (table, code block, embed) may extend past the
    /// body column on each side. `None` keeps blocks inside the column.
    pub(crate) breakout: Option<Signal<f32>>,
    /// Set while this editor (an in-place embedded target) has focus, so its
    /// cap can show the focus border and the key that ends editing.
    pub(crate) focus: Option<Signal<bool>>,
    /// Set while this editor node itself (not a descendant editor) is focused;
    /// nested page embeds use it to colour only their own typing level.
    pub(crate) direct_focus: Option<Signal<bool>>,
    /// Free margin left of the 800px column. Page embeds use it to decide
    /// whether brackets sit outside the column or reserve a 24px band inside.
    pub(crate) bracket_margin: Option<Signal<f32>>,
    /// Body text size/line height; `None` uses the main body scale. In-place
    /// page embeds use the 14px embed body scale.
    pub(crate) body_size: Option<f32>,
    pub(crate) body_line_height: Option<f32>,
    /// Folded list-item line starts, kept by the tab's view state rather than
    /// the document buffer. Folding is local and is not part of undo.
    pub(crate) folded: Option<Signal<Vec<usize>>>,
    /// Called when this editor receives focus. The shell keeps the handle so a
    /// modal can return focus to an in-place embed editor as well as the tab body.
    pub(crate) on_focus: Option<Rc<dyn Fn()>>,
    /// The scrolling body container, for anchoring scroll position when a
    /// pending attachment is replaced by its image.
    pub(crate) scroll: Option<NodeRef>,
    /// In-page find highlights, shown on the main body editor only.
    pub(crate) find_highlights: Option<Signal<FindHighlights>>,
    /// `[[...]]` link completion popup, wired on the main body editor.
    pub(crate) completion: Option<CompletionBinding>,
    /// Right-click on a body link opens the shell's link menu at the pointer.
    pub(crate) link_context: Option<Rc<dyn Fn(LinkActivation, PointF)>>,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            base_depth: 1,
            path: String::new(),
            code: false,
            code_language: None,
            return_focus: None,
            caret_source_needs_focus: false,
            breakout: None,
            focus: None,
            direct_focus: None,
            bracket_margin: None,
            body_size: None,
            body_line_height: None,
            folded: None,
            on_focus: None,
            scroll: None,
            find_highlights: None,
            completion: None,
            link_context: None,
        }
    }
}

/// One open `[[...]]` completion popup.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompletionPopup {
    pub(crate) editor: EditorRef,
    pub(crate) trigger: CompletionTrigger,
    pub(crate) line_start: usize,
    pub(crate) query: String,
    pub(crate) candidates: Vec<LinkCompletionCandidate>,
    pub(crate) create_title: Option<String>,
    pub(crate) selected: usize,
    /// Caret rectangle in window logical pixels.
    pub(crate) caret: RectF,
}

/// Reactive state of the link completion popup for one window.
#[derive(Clone)]
pub(crate) struct CompletionUi {
    pub(crate) open: Signal<Option<CompletionPopup>>,
    pub(crate) root: NodeRef,
    pub(crate) list_viewport: NodeRef,
    pub(crate) list_scroll: Signal<f32>,
    /// Set only by an actual text edit. Selecting or moving the caret (for
    /// example clicking a link) must not open completion by itself.
    armed: Rc<Cell<bool>>,
}

impl CompletionUi {
    pub(crate) fn new() -> Self {
        Self {
            open: signal(None),
            root: node_ref(),
            list_viewport: node_ref(),
            list_scroll: signal(0.0_f32),
            armed: Rc::new(Cell::new(false)),
        }
    }

    pub(crate) fn close(&self) {
        if self.open.get_untracked().is_some() {
            self.open.set(None);
        }
        if (self.list_scroll.get_untracked()).abs() > 0.01 {
            self.list_scroll.set(0.0_f32);
        }
    }
}

/// The editor-side handles of the link completion popup.
#[derive(Clone)]
pub(crate) struct CompletionBinding {
    pub(crate) ui: CompletionUi,
    pub(crate) candidates: Rc<dyn Fn() -> Vec<LinkCompletionCandidate>>,
    pub(crate) on_create: Rc<dyn Fn(&str)>,
}

fn focus_is_inside(reference: NodeRef) -> bool {
    let Some(root) = reference.get() else {
        return false;
    };
    anti_webui::core::tree::with_doc(|document| {
        let mut current = document.state.focused;
        while let Some(id) = current {
            if id == root {
                return true;
            }
            current = document.nodes.get(id).and_then(|node| node.parent);
        }
        false
    })
}

impl CompletionBinding {
    /// Recomputes the trigger and candidates from the editor's current text
    /// and caret. Called after edits, selection moves and focus changes.
    pub(crate) fn refresh(&self, editor: EditorRef, host: NodeRef) {
        let Some(host_id) = host.get() else {
            self.ui.close();
            return;
        };
        let Some((text, caret, preedit, read_only)) = editor.with(|data| {
            (
                data.text.to_string(),
                data.focus,
                data.preedit.is_some(),
                data.read_only,
            )
        }) else {
            self.ui.close();
            return;
        };
        let focused =
            anti_webui::core::tree::with_doc(|document| document.state.focused == Some(host_id));
        if !focused || preedit || read_only {
            self.ui.close();
            return;
        }
        let armed = self.ui.armed.replace(false);
        let Some(trigger) = completion_trigger_at(&text, caret) else {
            self.ui.close();
            return;
        };
        if trigger.part != CompletionPart::Target {
            self.ui.close();
            return;
        }
        let query = trigger.query.trim().to_owned();
        let all = (self.candidates)();
        let candidates = rank_link_candidates(&all, &query, 20);
        let create_title = (!query.is_empty()
            && !all.iter().any(|candidate| candidate.title == query))
        .then(|| query.clone());
        let total = candidates.len() + usize::from(create_title.is_some());
        if total == 0 {
            self.ui.close();
            return;
        }
        let line_start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
        let caret_rect = editor.caret_logical_rect().unwrap_or_default();
        let previous = self.ui.open.get_untracked();
        if previous.is_none() && !armed {
            // A click, focus change or programmatic selection placed the caret
            // inside a link. Completion belongs to typing, not navigation.
            self.ui.close();
            return;
        }
        let same = previous.as_ref().is_some_and(|popup| {
            popup.trigger == trigger
                && popup.line_start == line_start
                && popup.query == query
                && popup.candidates == candidates
                && popup.create_title == create_title
        });
        let selected = if same {
            previous
                .as_ref()
                .map_or(0, |popup| popup.selected.min(total - 1))
        } else {
            0
        };
        if !same {
            self.ui.list_scroll.set(0.0_f32);
        }
        let popup = CompletionPopup {
            editor,
            trigger,
            line_start,
            query,
            candidates,
            create_title,
            selected,
            caret: caret_rect,
        };
        if previous.as_ref() != Some(&popup) {
            self.ui.open.set(Some(popup));
        }
        // The row layout from the edit has not been positioned yet when this
        // runs; refresh the caret rect once layout has placed the new text.
        let ui = self.ui.clone();
        after_layout(move || {
            let Some(mut popup) = ui.open.get_untracked() else {
                return;
            };
            if popup.editor != editor {
                return;
            }
            if let Some(caret) = editor.caret_logical_rect()
                && popup.caret != caret
            {
                popup.caret = caret;
                ui.open.set(Some(popup));
            }
        });
    }

    /// Called when the editor loses focus: keep the popup only while focus
    /// moved into the popup itself (for a click on a candidate row).
    pub(crate) fn editor_blurred(&self) {
        if !focus_is_inside(self.ui.root) {
            self.ui.close();
        }
    }
}

fn completion_highlight_range(title: &str, query: &str) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let wanted: Vec<char> = query
        .chars()
        .map(|ch| ch.to_lowercase().next().unwrap_or(ch))
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let chars: Vec<(usize, char)> = title.char_indices().collect();
    if wanted.len() > chars.len() {
        return None;
    }
    for start in 0..=chars.len() - wanted.len() {
        if (0..wanted.len()).all(|offset| {
            chars[start + offset]
                .1
                .to_lowercase()
                .next()
                .unwrap_or(chars[start + offset].1)
                == wanted[offset]
        }) {
            let from = chars[start].0;
            let to = chars
                .get(start + wanted.len())
                .map_or(title.len(), |(byte, _)| *byte);
            return Some(from..to);
        }
    }
    None
}

fn completion_title_view(title: &str, query: &str) -> View {
    let (sans, _) = super::fonts();
    let Some(range) = completion_highlight_range(title, query) else {
        return text(title.to_owned())
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT)
            .whitespace_nowrap()
            .into_view();
    };
    let mut runs: Vec<Run> = Vec::with_capacity(3);
    if range.start > 0 {
        runs.push(span(&title[..range.start]).text_color(TEXT).into());
    }
    runs.push(span(&title[range.clone()]).text_color(ACCENT).into());
    if range.end < title.len() {
        runs.push(span(&title[range.end..]).text_color(TEXT).into());
    }
    rich_text(runs)
        .font_family(sans.as_str())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .whitespace_nowrap()
        .into_view()
}

pub(crate) fn completion_move(ui: &CompletionUi, delta: isize) {
    let Some(mut popup) = ui.open.get_untracked() else {
        return;
    };
    let total = popup.candidates.len() + usize::from(popup.create_title.is_some());
    if total == 0 {
        return;
    }
    let next = (popup.selected as isize + delta).clamp(0, total as isize - 1) as usize;
    if next == popup.selected {
        return;
    }
    popup.selected = next;
    ui.open.set(Some(popup.clone()));
    let visible = 8.0_f32;
    let row_height = 30.0_f32;
    let offset = if next < popup.candidates.len() {
        let current = ui.list_scroll.get_untracked();
        let row_top = next as f32 * row_height;
        let view_h = visible * row_height;
        let max = (popup.candidates.len() as f32 * row_height - view_h).max(0.0);
        let wanted = if row_top < current {
            row_top
        } else if row_top + row_height > current + view_h {
            row_top + row_height - view_h
        } else {
            current
        };
        wanted.clamp(0.0, max)
    } else {
        (popup.candidates.len() as f32 * row_height - visible * row_height).max(0.0)
    };
    if (offset - ui.list_scroll.get_untracked()).abs() > 0.5 {
        ui.list_scroll.set(offset);
        ui.list_viewport.scroll_to(0.0, offset);
    }
}

pub(crate) fn completion_commit_index(
    ui: &CompletionUi,
    popup: &CompletionPopup,
    index: usize,
    on_create: &Rc<dyn Fn(&str)>,
    restore_focus: bool,
) {
    let create = popup.create_title.is_some() && index == popup.candidates.len();
    let title = if create {
        popup.create_title.clone().unwrap_or_default()
    } else {
        let Some(candidate) = popup.candidates.get(index) else {
            ui.close();
            return;
        };
        candidate.title.clone()
    };
    ui.close();
    let Some((text, caret)) = popup
        .editor
        .with(|data| (data.text.to_string(), data.focus))
    else {
        return;
    };
    let Some(trigger) = completion_trigger_at(&text, caret) else {
        return;
    };
    if trigger.part != CompletionPart::Target {
        return;
    }
    let line_start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
    let line = &text[line_start..line_end];
    let patch = completion_patch(line, &trigger, &title);
    let range = (line_start + patch.range.start)..(line_start + patch.range.end);
    let caret_at = line_start + patch.caret;
    popup
        .editor
        .replace_and_select(range, &patch.insert, caret_at, caret_at);
    // A completed target with an alias (`[[title|label]]`) keeps the caret
    // before `|`, which still looks like a trigger; keep the popup closed.
    ui.close();
    if create {
        on_create(&title);
    } else if restore_focus {
        popup.editor.focus();
    }
}

fn completion_key(ui: &CompletionUi, on_create: &Rc<dyn Fn(&str)>, event: &KeyboardEvent) -> bool {
    if ui.open.get_untracked().is_none() {
        return false;
    }
    let handle = |event: &KeyboardEvent| {
        event.prevent_default();
        event.stop_propagation();
    };
    match &event.key {
        Key::Named(NamedKey::ArrowDown) => {
            completion_move(ui, 1);
            handle(event);
            true
        }
        Key::Named(NamedKey::ArrowUp) => {
            completion_move(ui, -1);
            handle(event);
            true
        }
        Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Tab) => {
            if let Some(popup) = ui.open.get_untracked() {
                let index = popup.selected;
                completion_commit_index(ui, &popup, index, on_create, false);
            }
            handle(event);
            true
        }
        Key::Named(NamedKey::Escape) => {
            let editor = ui.open.get_untracked().map(|popup| popup.editor);
            ui.close();
            if let Some(editor) = editor {
                editor.focus();
            }
            handle(event);
            true
        }
        // Vim's `<C-e>` cancels the completion without accepting the selection.
        key if event.modifiers.primary()
            && !event.modifiers.alt
            && !event.modifiers.shift
            && key.is_char('e') =>
        {
            let editor = ui.open.get_untracked().map(|popup| popup.editor);
            ui.close();
            if let Some(editor) = editor {
                editor.focus();
            }
            handle(event);
            true
        }
        key if event.modifiers.primary()
            && !event.modifiers.alt
            && !event.modifiers.shift
            && (key.is_char('n') || key.is_char('p')) =>
        {
            let delta = if key.is_char('n') { 1 } else { -1 };
            completion_move(ui, delta);
            handle(event);
            true
        }
        _ => false,
    }
}

/// Renders the active link completion popup as a window-level overlay.
pub(crate) fn completion_popup_view(
    ui: CompletionUi,
    window_width: Signal<f32>,
    window_height: Signal<f32>,
    on_create: Rc<dyn Fn(&str)>,
) -> View {
    let ui_for_view = ui.clone();
    let create_for_view = on_create.clone();
    dyn_view(move || {
        let Some(popup) = ui_for_view.open.get() else {
            return div().into_view();
        };
        let width = window_width.get().max(0.0);
        let height = window_height.get().max(0.0);
        let (sans, _) = super::fonts();
        let candidate_count = popup.candidates.len();
        let has_list = candidate_count > 0;
        let list_height = (candidate_count as f32 * 30.0).min(240.0);
        let has_create = popup.create_title.is_some();
        let create_height = if has_create {
            4.0 + (if has_list { 1.0 } else { 0.0 }) + 34.0
        } else {
            0.0
        };
        let popup_width = 360.0_f32;
        let popup_height = 2.0 + 8.0 + if has_list { list_height } else { 0.0 } + create_height;
        let max_x = (width - popup_width - 12.0).max(12.0);
        let x = popup.caret.x.clamp(12.0, max_x);
        let below = popup.caret.y + popup.caret.height + 4.0;
        let y = if height > 0.0 && below + popup_height > height - 12.0 {
            (popup.caret.y - 4.0 - popup_height).max(12.0)
        } else {
            below
        };
        let mut popup_view = div()
            .absolute()
            .left(x)
            .top(y)
            .z_index(60)
            .w(popup_width)
            .flex()
            .flex_col()
            .bg(ELEVATED)
            .border(1.0_f32)
            .border_color(HAIRLINE_STRONG)
            .rounded(BLOCK_RADIUS)
            .p(4.0_f32)
            .overflow_clip()
            .shadow(BoxShadow {
                offset_x: 0.0,
                offset_y: 12.0,
                blur: 32.0,
                spread: 0.0,
                color: rgba(0x000000a0),
                inset: false,
            })
            .focusable()
            .node_ref(ui_for_view.root)
            .on_key_down({
                let ui = ui_for_view.clone();
                let on_create = create_for_view.clone();
                move |event| {
                    completion_key(&ui, &on_create, event);
                }
            })
            .on_focus_change({
                let ui = ui_for_view.clone();
                move |focused| {
                    if !focused {
                        ui.close();
                    }
                }
            });
        if has_list {
            let mut list = div().w_full().flex().flex_col().pb(2.0_f32);
            for (index, candidate) in popup.candidates.iter().enumerate() {
                let selected = index == popup.selected;
                let click_ui = ui_for_view.clone();
                let click_popup = popup.clone();
                let click_create = create_for_view.clone();
                let row = div()
                    .w_full()
                    .h(30.0_f32)
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded(RADIUS_ICON)
                    .px(10.0_f32)
                    .bg(if selected {
                        SURFACE_HOVER
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(|style| style.bg(SURFACE_HOVER))
                    .cursor(CursorIcon::Pointer)
                    .access(|access| access.role(Role::Button))
                    .on_click(move |event| {
                        event.stop_propagation();
                        completion_commit_index(
                            &click_ui,
                            &click_popup,
                            index,
                            &click_create,
                            true,
                        );
                    })
                    .child(completion_title_view(&candidate.title, &popup.query));
                list = list.child(row);
            }
            let total_height = candidate_count as f32 * 30.0;
            let max_scroll = (total_height - list_height).max(0.0);
            let scroll = ui_for_view.list_scroll.get().clamp(0.0, max_scroll);
            let scroll_ui = ui_for_view.clone();
            let restore_scroll = scroll;
            let restore_viewport = ui_for_view.list_viewport;
            if scroll > 0.5 {
                after_layout(move || {
                    if restore_viewport.get().is_some() {
                        restore_viewport.scroll_to(0.0, restore_scroll);
                    }
                });
            }
            let scroll_area = div()
                .w_full()
                .h(list_height)
                .overflow_y_scroll()
                .scrollbar_color(Color::TRANSPARENT)
                .node_ref(ui_for_view.list_viewport)
                .on_scrolled(move |offset| {
                    scroll_ui.list_scroll.set(offset.y.clamp(0.0, max_scroll));
                })
                .child(list);
            let mut viewport = div()
                .relative()
                .w_full()
                .h(list_height)
                .flex_none()
                .child(scroll_area);
            if total_height > list_height + 0.5 {
                let track_height = (list_height - 4.0_f32).max(0.0);
                let thumb_height = (track_height * list_height / total_height)
                    .max(24.0_f32)
                    .min(track_height);
                let thumb_top = if max_scroll > 0.0 {
                    (track_height - thumb_height) * (scroll / max_scroll)
                } else {
                    0.0
                };
                viewport = viewport.child(
                    div()
                        .absolute()
                        .right(2.0_f32)
                        .top(2.0_f32)
                        .w(4.0_f32)
                        .h(track_height)
                        .rounded(2.0_f32)
                        .bg(HAIRLINE)
                        .pointer_events_none()
                        .child(
                            div()
                                .absolute()
                                .left(0.0_f32)
                                .top(thumb_top)
                                .w(4.0_f32)
                                .h(thumb_height)
                                .rounded(2.0_f32)
                                .bg(CONTROL_BORDER),
                        ),
                );
            }
            popup_view = popup_view.child(viewport);
        }
        if let Some(title) = &popup.create_title {
            let mut create_area = div().w_full().flex_none().flex().flex_col().pt(4.0_f32);
            if has_list {
                create_area = create_area.child(div().w_full().h(1.0_f32).flex_none().bg(HAIRLINE));
            }
            let selected = popup.selected == candidate_count;
            let click_ui = ui_for_view.clone();
            let click_popup = popup.clone();
            let click_create = create_for_view.clone();
            let create_row = div()
                .w_full()
                .h(34.0_f32)
                .flex_none()
                .flex()
                .items_center()
                .rounded(RADIUS_CONTROL)
                .px(10.0_f32)
                .bg(if selected {
                    SURFACE_HOVER
                } else {
                    Color::TRANSPARENT
                })
                .hover(|style| style.bg(SURFACE_HOVER))
                .cursor(CursorIcon::Pointer)
                .access(|access| access.role(Role::Button))
                .on_click(move |event| {
                    event.stop_propagation();
                    completion_commit_index(
                        &click_ui,
                        &click_popup,
                        candidate_count,
                        &click_create,
                        true,
                    );
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(8.0_f32)
                        .child(icon(icons::ADD, 14.0_f32).text_color(ACCENT))
                        .child(
                            text(format!("『{title}』を作成"))
                                .font_family(sans.as_str())
                                .text_size(TYPE_SMALL)
                                .text_color(ACCENT)
                                .whitespace_nowrap(),
                        ),
                );
            create_area = create_area.child(create_row);
            popup_view = popup_view.child(create_area);
        }
        popup_view.into_view()
    })
}

/// The wiki editor shared by the proof and the reworked shell.
#[allow(clippy::too_many_arguments)]
pub(crate) fn editor_view(
    source: Signal<String>,
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    titles: TitleSet,
    embeds: Rc<dyn EmbedResolver>,
    links: LinkOpener,
    source_id: &str,
    sans: &str,
    options: EditorOptions,
) -> TextEditor {
    let base_depth = options.base_depth;
    let path = options.path;
    let code = options.code;
    let code_language = options.code_language;
    let return_focus = options.return_focus;
    let caret_source_needs_focus = options.caret_source_needs_focus;
    let breakout = options.breakout;
    let bracket_margin = options.bracket_margin;
    let focus_signal = options.focus;
    let direct_focus = options.direct_focus;
    let body_size_option = options.body_size;
    let body_height_option = options.body_line_height;
    let folded = options.folded;
    let on_focus = options.on_focus;
    let scroll = options.scroll;
    let find_highlights = options.find_highlights;
    let completion = options.completion;
    let link_context = options.link_context;
    let last_rows: Rc<RefCell<Option<Vec<Row>>>> = Rc::new(RefCell::new(None));
    // A grammar is compiled off-thread by the highlighter. Re-run the editor's
    // decorations once it arrives so Tree-sitter colours appear without a
    // keystroke; the preview rows re-render through their own dyn_view.
    let syntax_ready = crate::syntax::ready();
    effect(move || {
        let _ = syntax_ready.get();
        editor.redecorate();
    });
    if let Some(highlights) = find_highlights {
        effect(move || {
            let _ = highlights.get();
            editor.redecorate();
        });
    }
    let focus = match focus_signal {
        Some(signal) => CellFocus::new().with_subtree_focus(signal, host, direct_focus),
        None => CellFocus::new(),
    };
    let key_focus = focus.clone();
    let click_links = links.clone();
    let pending_link: Rc<RefCell<Option<PendingLinkClick>>> = Rc::new(RefCell::new(None));
    let previous_selection: Rc<Cell<Option<(usize, usize)>>> = Rc::new(Cell::new(Some((0, 0))));
    let source_id = source_id.to_owned();
    let context_source_id = source_id.clone();
    let (body_font, body_size, body_height) = if code {
        (super::fonts().1.clone(), TYPE_CODE_EDITOR, LINE_CODE_EDITOR)
    } else {
        (
            sans.to_owned(),
            body_size_option.unwrap_or(TYPE_BODY),
            body_height_option.unwrap_or(LINE_BODY),
        )
    };
    let mut editor_widget = text_editor()
        .value(source)
        .editor_ref(editor)
        .node_ref(host)
        .font_family(body_font.as_str())
        .text_size(body_size)
        .text_color(TEXT)
        .caret_color(CARET)
        .line_height(LineHeight::Relative(body_height))
        .select_text()
        .w_full();
    if focus_signal.is_some() || on_focus.is_some() || completion.is_some() {
        let focus = focus.clone();
        let has_focus_signal = focus_signal.is_some();
        let focus_completion = completion.clone();
        editor_widget = editor_widget.on_focus_change(move |focused| {
            if has_focus_signal {
                focus.sync_subtree_focus();
            }
            if focused {
                if let Some(callback) = &on_focus {
                    callback();
                }
                if let Some(binding) = &focus_completion {
                    binding.refresh(editor, host);
                }
            } else if let Some(binding) = &focus_completion {
                binding.editor_blurred();
            }
        });
    }
    if !code {
        let edit_editor = editor;
        let edit_folds = folded;
        let edit_completion = completion.clone();
        let auto_source = source;
        let auto_host = host;
        let auto_focus = focus.clone();
        let auto_previous_selection = previous_selection.clone();
        editor_widget = editor_widget.on_edit(move |edit| {
            if let Some(binding) = &edit_completion {
                binding.ui.armed.set(true);
            }
            auto_enter_table_source(
                edit_editor,
                auto_source,
                auto_host,
                &auto_focus,
                edit,
                auto_previous_selection.get(),
            );
            let Some(text) = edit_editor.with(|data| data.text.to_string()) else {
                return;
            };
            if let Some(fold_signal) = edit_folds {
                let current = fold_signal.get_untracked();
                let mapped = map_folds_after_edit(&current, edit);
                let next = retain_folds(&text, &mapped);
                if next != current {
                    fold_signal.set(next);
                }
            }
        });
    } else if folded.is_some() || completion.is_some() {
        let edit_editor = editor;
        let edit_folds = folded;
        let edit_completion = completion.clone();
        editor_widget = editor_widget.on_edit(move |edit| {
            if let Some(binding) = &edit_completion {
                binding.ui.armed.set(true);
            }
            let Some(text) = edit_editor.with(|data| data.text.to_string()) else {
                return;
            };
            if let Some(fold_signal) = edit_folds {
                let current = fold_signal.get_untracked();
                let mapped = map_folds_after_edit(&current, edit);
                let next = retain_folds(&text, &mapped);
                if next != current {
                    fold_signal.set(next);
                }
            }
        });
    }
    if !code {
        let select_editor = editor;
        let select_folds = folded;
        let select_completion = completion.clone();
        let select_previous = previous_selection;
        editor_widget = editor_widget.on_select(move |anchor, focus| {
            select_previous.set(Some((anchor, focus)));
            if let Some(fold_signal) = select_folds {
                let Some(text) = select_editor.with(|data| data.text.to_string()) else {
                    return;
                };
                let current = fold_signal.get_untracked();
                if !current.is_empty() {
                    let next = reveal_folds(&text, &current, anchor.min(focus));
                    if next != current {
                        fold_signal.set(next);
                        select_editor.redecorate();
                    }
                }
            }
            if let Some(binding) = &select_completion {
                binding.refresh(select_editor, host);
            }
        });
    } else if folded.is_some() || completion.is_some() {
        let select_editor = editor;
        let select_folds = folded;
        let select_completion = completion.clone();
        editor_widget = editor_widget.on_select(move |anchor, focus| {
            if let Some(fold_signal) = select_folds {
                let Some(text) = select_editor.with(|data| data.text.to_string()) else {
                    return;
                };
                let current = fold_signal.get_untracked();
                if !current.is_empty() {
                    let next = reveal_folds(&text, &current, anchor.min(focus));
                    if next != current {
                        fold_signal.set(next);
                        select_editor.redecorate();
                    }
                }
            }
            if let Some(binding) = &select_completion {
                binding.refresh(select_editor, host);
            }
        });
    }
    let key_completion = completion.clone();
    if !code {
        let decorate_path = path.clone();
        let decorate_rows_cache = last_rows.clone();
        let list_metrics = ListMetrics::body(crate::fonts().0.as_str(), body_size, body_height);
        let decorate_completion = completion.clone();
        editor_widget = editor_widget
            .decorate(move |cx| {
                let preedit = editor.with(|data| data.preedit.is_some()).unwrap_or(false);
                if let Some(binding) = &decorate_completion {
                    if preedit {
                        binding.ui.close();
                    } else if anti_webui::core::tree::with_doc(|document| {
                        document.state.focused == host.get()
                    }) {
                        binding.refresh(editor, host);
                    }
                }
                let folds = folded
                    .map(|signal| signal.get_untracked())
                    .unwrap_or_default();
                decorate_rows(
                    cx,
                    editor,
                    source,
                    cells.clone(),
                    titles.clone(),
                    embeds.clone(),
                    focus.clone(),
                    base_depth,
                    decorate_path.clone(),
                    host,
                    caret_source_needs_focus,
                    preedit,
                    decorate_rows_cache.clone(),
                    breakout,
                    bracket_margin,
                    &folds,
                    folded,
                    list_metrics,
                    scroll,
                    find_highlights.map(|signal| signal.get_untracked()),
                )
            })
            // A plain click opens the link in the current tab; the primary
            // modifier (Ctrl/Cmd) opens a background tab, primary+Shift a
            // foreground tab, Shift sends it to another window (smart MRU
            // send), and a middle click (e.g. a three-finger tap) opens a
            // background tab. The link is found and claimed at `pointer_down`,
            // before the editor can place a caret and reveal the line's source
            // syntax, and activated at `pointer_up` only when it was a click
            // rather than a text-selection drag.
            .on_pointer_down({
                let source_id = source_id.clone();
                let pending_link = pending_link.clone();
                move |event| {
                    let Some(button) = event.button else {
                        return;
                    };
                    if button != PointerButton::Primary && button != PointerButton::Middle {
                        return;
                    }
                    if button == PointerButton::Primary && event.modifiers.alt {
                        pending_link.borrow_mut().take();
                        return;
                    }
                    let Some(mut activation) = link_at_pointer(editor, &source_id, event) else {
                        pending_link.borrow_mut().take();
                        return;
                    };
                    if button == PointerButton::Middle {
                        activation.gesture = LinkGesture::Background;
                    }
                    *pending_link.borrow_mut() = Some(PendingLinkClick {
                        activation,
                        position: event.position,
                        button,
                    });
                    event.prevent_default();
                }
            })
            .on_pointer_up({
                let pending_link = pending_link.clone();
                move |event| {
                    let Some(pending) = pending_link.borrow_mut().take() else {
                        return;
                    };
                    if event.button != Some(pending.button) {
                        *pending_link.borrow_mut() = Some(pending);
                        return;
                    }
                    let slop = anti_webui::core::tree::with_doc(|document| document.scale.pxf(4.0));
                    if pending.position.distance(event.position) >= slop {
                        // A drag selects text; it is not a link click.
                        return;
                    }
                    click_links(&pending.activation);
                }
            })
            .on_pointer_move({
                let pending_link = pending_link.clone();
                move |event| {
                    let Some(position) = pending_link
                        .borrow()
                        .as_ref()
                        .map(|pending| pending.position)
                    else {
                        return;
                    };
                    let slop = anti_webui::core::tree::with_doc(|document| document.scale.pxf(4.0));
                    if position.distance(event.position) >= slop {
                        // Any drag cancels the pending link, even if the
                        // pointer later returns near the press point.
                        pending_link.borrow_mut().take();
                    }
                }
            });
        if let Some(open_context) = link_context {
            let context_source = context_source_id.clone();
            editor_widget = editor_widget.on_aux_click(move |event| {
                if !matches!(event.button, Some(PointerButton::Secondary)) {
                    return;
                }
                let Some(activation) = link_at_pointer(editor, &context_source, event) else {
                    return;
                };
                event.stop_propagation();
                open_context(activation, event.position);
            });
        }
    } else if let Some(language) = code_language {
        let decorate_rows_cache = last_rows.clone();
        editor_widget = editor_widget.decorate(move |cx| {
            let preedit = editor.with(|data| data.preedit.is_some()).unwrap_or(false);
            syntax_rows(cx, &language, preedit, &decorate_rows_cache)
        });
    }
    editor_widget.on_key_down(move |event| {
        if event.is_default_prevented() {
            return;
        }
        // An active IME composition owns its keys: Escape and the surround
        // markers must not interrupt it or rewrite the text underneath.
        if editor.with(|data| data.preedit.is_some()).unwrap_or(false) {
            if let Some(binding) = &key_completion {
                binding.ui.close();
            }
            return;
        }
        if let Some(binding) = &key_completion
            && completion_key(&binding.ui, &binding.on_create, event)
        {
            return;
        }
        if event.key == Key::Named(NamedKey::Escape)
            && let Some(target) = return_focus
        {
            event.prevent_default();
            target.focus();
            return;
        }
        if !code {
            if !event.modifiers.shift
                && !event.modifiers.primary()
                && !event.modifiers.alt
                && !event.modifiers.logo
            {
                let entered = match &event.key {
                    Key::Named(NamedKey::ArrowUp) => {
                        enter_table_from_body(editor, host, &key_focus, true, folded)
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        enter_table_from_body(editor, host, &key_focus, false, folded)
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        enter_table_horizontally(editor, host, &key_focus, true, folded)
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        enter_table_horizontally(editor, host, &key_focus, false, folded)
                    }
                    _ => false,
                };
                if entered {
                    event.prevent_default();
                    event.stop_propagation();
                    return;
                }
            }
            if skip_fold_motion(editor, host, folded, event) {
                return;
            }
            if toggle_task_key(editor, host, event) {
                return;
            }
            if apply_edit_rules(editor, host, event) {
                return;
            }
            auto_surround(editor, host, event);
        }
    })
}

/// Maps folded line-start offsets across one edit so an edit above a fold
/// shifts it instead of silently dropping it. A fold whose own line was
/// replaced is clamped to the start of the replacement and `retain_folds`
/// drops it if it is no longer a list item with children.
fn map_folds_after_edit(folds: &[usize], edit: &TextEdit) -> Vec<usize> {
    let delta = edit.new_end as isize - edit.old_end as isize;
    folds
        .iter()
        .map(|&start| {
            if start < edit.start {
                start
            } else if start >= edit.old_end {
                (start as isize + delta).max(0) as usize
            } else {
                edit.start + (start - edit.start).min(edit.new_end - edit.start)
            }
        })
        .collect()
}

/// Vertical arrow movement skips a folded subtree's hidden row instead of
/// landing on it (which would reveal the fold). Only the focused main editor
/// moves; an embedded editor or table cell keeps its own arrows.
fn skip_fold_motion(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    event: &KeyboardEvent,
) -> bool {
    let Some(folded) = folded else {
        return false;
    };
    if event.is_default_prevented() || event.modifiers.line() {
        return false;
    }
    let down = match event.key {
        Key::Named(NamedKey::ArrowDown) => true,
        Key::Named(NamedKey::ArrowUp) => false,
        _ => return false,
    };
    let Some(host_id) = host.get() else {
        return false;
    };
    if anti_webui::core::tree::with_doc(|d| d.state.focused) != Some(host_id) {
        return false;
    }
    let folds = folded.get_untracked();
    if folds.is_empty() {
        return false;
    }
    let Some((text, anchor, focus)) = editor.with(|e| (e.text.to_string(), e.anchor, e.focus))
    else {
        return false;
    };
    let hidden: BTreeSet<usize> = hidden_line_indices(&text, &folds).into_iter().collect();
    if hidden.is_empty() {
        return false;
    }
    let mut starts = vec![0usize];
    for (at, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(at + 1);
        }
    }
    let current = line_index_of(&text, focus);
    let next = if down {
        current + 1
    } else {
        match current.checked_sub(1) {
            Some(line) => line,
            None => return false,
        }
    };
    if !hidden.contains(&next) {
        return false;
    }
    let target = if down {
        (next..starts.len()).find(|line| !hidden.contains(line))
    } else {
        (0..next).rev().find(|line| !hidden.contains(line))
    };
    let line_end = |line: usize| {
        starts
            .get(line + 1)
            .map(|start| start.saturating_sub(1))
            .unwrap_or(text.len())
    };
    let offset = match target {
        Some(line) => {
            let start = starts[line];
            let end = line_end(line);
            let column = focus.saturating_sub(starts[current]);
            let mut at = (start + column).min(end);
            while at > start && !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        }
        // A folded parent at the end of the body keeps the caret on its line.
        None if down => line_end(current),
        None => starts[current],
    };
    let next_anchor = if event.modifiers.shift {
        anchor
    } else {
        offset
    };
    event.prevent_default();
    editor.select(next_anchor, offset);
    true
}

/// The link under a right-click, without touching the caret: the editor's
/// layout has not changed, so the pointer's byte decides directly.
fn link_at_pointer(
    editor: EditorRef,
    source_id: &str,
    event: &PointerEvent,
) -> Option<LinkActivation> {
    let at = editor.offset_at(event.position)?;
    let text = editor.text();
    if link_is_in_code_or_embed(&text, at) {
        return None;
    }
    let click = link_hit_at(&text, at, editor)?;
    Some(LinkActivation {
        source_id: source_id.to_owned(),
        target: click.target.clone(),
        gesture: link_gesture(event.modifiers),
        click: Some(click),
    })
}

/// Whether a byte sits inside a code or embed block.
fn link_is_in_code_or_embed(text: &str, at: usize) -> bool {
    parse_document(text).is_ok_and(|document| {
        document.blocks.iter().any(|block| {
            block.start <= at
                && at < block.end
                && matches!(block.kind, BlockKind::Code(_) | BlockKind::Embed(_))
        })
    })
}

/// The rule input one keyboard event maps to, or `None` when the key is a
/// shortcut, a modifier combination the rules do not own, or text a rule
/// should not touch (for example a multi-character paste from the keymap).
fn rule_key_input(event: &KeyboardEvent) -> Option<KeyInput> {
    let modifiers = event.modifiers;
    if modifiers.primary() || modifiers.alt || modifiers.logo {
        return None;
    }
    match &event.key {
        Key::Named(NamedKey::Enter) => Some(KeyInput::Enter),
        Key::Named(NamedKey::Backspace) => Some(KeyInput::Backspace),
        Key::Named(NamedKey::Tab) => Some(if modifiers.shift {
            KeyInput::ShiftTab
        } else {
            KeyInput::Tab
        }),
        Key::Character(_) => {
            let single = |text: &str| {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) => Some(ch),
                    _ => None,
                }
            };
            let ch = event
                .text
                .as_deref()
                .and_then(single)
                .or_else(|| match &event.key {
                    Key::Character(text) => single(text),
                    _ => None,
                })?;
            Some(KeyInput::Char(ch))
        }
        _ => None,
    }
}

/// Applies the declarative editing rules (auto-pairing, empty-pair deletion,
/// list continuation and indent/outdent) as one undoable replacement. Returns
/// whether the key was consumed so the built-in editor key handling (and the
/// shell's Tab focus movement) does not also run.
fn apply_edit_rules(editor: EditorRef, host: NodeRef, event: &KeyboardEvent) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    let Some(input) = rule_key_input(event) else {
        return false;
    };
    if !is_rule_key(input) {
        return false;
    }
    let Some(host_id) = host.get() else {
        return false;
    };
    if anti_webui::core::tree::with_doc(|d| d.state.focused) != Some(host_id) {
        return false;
    }
    let Some((text, anchor, focus, preedit, read_only)) = editor.with(|e| {
        (
            e.text.to_string(),
            e.anchor,
            e.focus,
            e.preedit.is_some(),
            e.read_only,
        )
    }) else {
        return false;
    };
    if preedit || read_only {
        return false;
    }
    let context = context_for(&text, anchor, focus, preedit);
    let Some(patch) = evaluate_edit_rule(input, &context) else {
        return false;
    };
    event.prevent_default();
    if patch.range.is_empty() && patch.insert.is_empty() {
        if patch.caret != focus {
            editor.select(patch.caret, patch.caret);
        }
    } else {
        editor.replace_and_select(patch.range, &patch.insert, patch.caret, patch.caret);
    }
    true
}

/// Types around the selection: `*`, `` ` ``, `~` and `[` wrap it instead of replacing it, and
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
            Some("~") => ("~", "~"),
            Some("[") => ("[[", "]]"),
            _ => return,
        }
    };
    let Some((range, replacement, anchor, focus)) = editor
        .with(|e| {
            if e.read_only || !e.has_selection() {
                return None;
            }
            let (start, end) = e.selection_range();
            let selected = &e.text[start..end];
            let inner_start = start + open.len();
            let inner_end = inner_start + selected.len();
            // Symmetric markers keep the inner text selected so pressing the
            // same marker again nests it (`*a*` -> `**a**`, `~a~` -> `~~a~~`).
            // The bracket pair is a complete link and collapses inside it.
            let (anchor, focus) = if open == close {
                (inner_start, inner_end)
            } else {
                (inner_end, inner_end)
            };
            Some((
                start..end,
                format!("{open}{selected}{close}"),
                anchor,
                focus,
            ))
        })
        .flatten()
    else {
        return;
    };
    event.prevent_default();
    editor.replace_and_select(range, &replacement, anchor, focus);
}

/// The inline controls derive their line box from the body text size and
/// relative line height (15px x 1.75 in the main body, 14px x 1.65 inside a
/// nested page embed) and the font's own baseline.
const LIST_GUTTER: f32 = 18.0;
/// The task checkbox's layout width (28px hit target with a -2px right margin).
const TASK_MARKER_SLOT: f32 = 26.0;
const LIST_INDENT_STEP: f32 = 33.0;
/// The dot box is the 18px marker slot; its 5px dot is centred.
const LIST_MARKER_CENTER: f32 = LIST_GUTTER / 2.0;
const GUIDE_WIDTH: f32 = 2.0;

/// Metrics of the body line box, measured from the body font.
#[derive(Clone, Copy)]
struct ListMetrics {
    line_height: f32,
    /// Distance from the top of the line box to the baseline.
    baseline: f32,
    /// The body font, for measuring marker text widths.
    font: &'static str,
    text_size: f32,
}

impl ListMetrics {
    fn body(font: &'static str, text_size: f32, line_height_ratio: f32) -> Self {
        let line_height = text_size * line_height_ratio;
        let style = Style::default()
            .font_family(font)
            .text_size(text_size)
            .line_height(LineHeight::Relative(line_height_ratio));
        let mut computed = ComputedStyle::default();
        style.apply_to(&mut computed);
        let shape = anti_webui::core::text::ShapeStyle::from_computed(&computed, Scale::ONE);
        let baseline = anti_webui::core::text::with_text(|ts| {
            let mut layout = anti_webui::core::text::TextLayout::default();
            layout.shape(ts, "Mg", 1, &shape);
            layout.break_lines(None);
            layout.first_baseline()
        });
        Self {
            line_height,
            baseline,
            font,
            text_size,
        }
    }

    /// Width of `text` in the body font, in logical pixels.
    fn measure(&self, text: &str) -> f32 {
        let style = Style::default()
            .font_family(self.font)
            .text_size(self.text_size);
        anti_webui::core::text::shape_glyphs(text, &style).width
    }

    /// How far below the baseline the line box reaches. An inline widget's
    /// margin box is baseline-aligned, so a negative bottom margin of the
    /// descent lets a line-height box cover exactly the line without changing
    /// the row height.
    fn descent(&self) -> f32 {
        self.line_height - self.baseline
    }

    fn centered_margin(&self, height: f32) -> f32 {
        self.line_height / 2.0 - self.descent() - height / 2.0
    }

    /// X of the parent marker's dot centre for a guide anchor.
    ///
    /// List levels are indented by fixed [`LIST_INDENT_STEP`] steps (the
    /// proportional body font's spaces are too narrow for nesting), so the
    /// guide must use the same step instead of the space advance. `anchor` is
    /// `indent_bytes - 1`; each two bytes of indent is one level, and the guide
    /// sits on the parent level's dot column.
    fn guide_x(&self, anchor: usize) -> f32 {
        (anchor / 2) as f32 * LIST_INDENT_STEP + LIST_MARKER_CENTER
    }
}

/// The 5px bullet dot inside its 18px slot (editor.elyx).
fn list_dot_view(metrics: ListMetrics) -> View {
    div()
        .size(18.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .mb(metrics.centered_margin(18.0))
        .child(div().size(5.0_f32).rounded(RADIUS_ROUND).bg(TEXT_MUTED))
        .into_view()
}

/// A numbered list marker on an inactive line. The text inherits the body
/// line height, so cancelling its descent keeps the inline widget's margin
/// box on the body line instead of growing the row and floating the number.
fn list_number_view(shown: String, metrics: ListMetrics) -> View {
    text(shown)
        .text_color(TEXT_FAINT)
        .mb(-metrics.descent())
        .into_view()
}

/// Fixed-width indentation for a nested list line, so the proportional body
/// font's narrow spaces do not collapse the hierarchy.
fn indent_view(width: f32, metrics: ListMetrics) -> View {
    div()
        .w(width)
        .h(metrics.line_height)
        .flex_none()
        .mb(-metrics.descent())
        .into_view()
}

/// A tab shown as two spaces instead of a missing-glyph box. Two spaces is
/// the shared indent step of lists, rules and the outliner; the spaces inherit
/// the surrounding font and line height so the text after the tab lines up.
fn tab_view() -> View {
    text("  ").into_view()
}

/// A GFM task checkbox on an inactive line. Clicking toggles the source as one
/// undoable edit without moving the caret; the click listener also stops the
/// editor from placing the caret on the widget.
fn task_checkbox_view(
    editor: EditorRef,
    line_start: usize,
    checked: bool,
    metrics: ListMetrics,
) -> View {
    // The visible box stays 16px, but the clickable root covers the 28px hit
    // target. The negative right margin keeps the old 26px layout width and
    // the bottom margin keeps the line box height unchanged.
    let mut root = div()
        .w(HIT_TARGET)
        .h(HIT_TARGET)
        .mr(-(HIT_TARGET - 26.0_f32))
        .flex()
        .items_center()
        .justify_start()
        .mb(metrics.centered_margin(16.0) - (HIT_TARGET - 16.0_f32) / 2.0)
        .cursor(CursorIcon::Pointer);
    let mut box_view = div()
        .size(16.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_TINY);
    if checked {
        // The glyph is nudged right and down a hair for optical centering and
        // stroked a fraction so the check keeps its weight inside the 16px box.
        box_view = box_view.bg(ACCENT).child(
            icon(icons::CHECK, 11.5_f32)
                .ml(0.4_f32)
                .mt(0.4_f32)
                .text_color(BG)
                .text_stroke(0.3_f32, BG),
        );
    } else {
        box_view = box_view.border(1.5_f32).border_color(HAIRLINE_STRONG);
    }
    root = root.child(box_view);
    root = root
        // Toggling is data-only: claim the press so the editor does not take
        // focus or restore the previous caret line (which reflows the row).
        .on_pointer_down(move |event| {
            event.prevent_default();
            event.stop_propagation();
        });
    root.on_click(move |event| {
        event.stop_propagation();
        let Some((text, anchor, focus)) = editor.with(|e| (e.text.to_string(), e.anchor, e.focus))
        else {
            return;
        };
        let Some(toggle) = toggle_task_at(&text, line_start) else {
            return;
        };
        editor.replace_and_select_without_scroll(
            toggle.start..toggle.end,
            if toggle.checked { "x" } else { " " },
            anchor,
            focus,
        );
    })
    .into_view()
}

/// The fold chevron in the left gutter. The inline box has no width, so the
/// parent line's text does not move; the clickable icon sits to the left of
/// the marker and stops the editor from placing the caret.
fn fold_chevron_view(
    editor: EditorRef,
    folded: Signal<Vec<usize>>,
    line_start: usize,
    is_folded: bool,
    metrics: ListMetrics,
    gutter_shift: f32,
) -> View {
    // A negative left margin of the hit width makes the inline box take no
    // room in the line while its 28px-wide rect (which hit-testing needs)
    // sits in the left gutter. The height stays the row's line height so the
    // chevron remains centred on its line. The 12px left padding keeps the
    // 14px icon on the old 18px gutter column instead of shifting it left.
    div()
        .w(HIT_TARGET)
        .h(metrics.line_height)
        .ml(-HIT_TARGET)
        .relative()
        .left(-gutter_shift)
        .pl(12.0_f32)
        .mb(-metrics.descent())
        .flex()
        .items_center()
        .justify_start()
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| {
            let Some((text, anchor, focus)) =
                editor.with(|e| (e.text.to_string(), e.anchor, e.focus))
            else {
                return;
            };
            let current = folded.get_untracked();
            let next = toggle_fold(&text, &current, line_start);
            if next == current {
                return;
            }
            // Folding must never leave the caret on a hidden line: move it to
            // the parent item before the fold is applied.
            if next.contains(&line_start) {
                let hidden: BTreeSet<usize> =
                    hidden_line_indices(&text, &next).into_iter().collect();
                let anchor_hidden = hidden.contains(&line_index_of(&text, anchor));
                let focus_hidden = hidden.contains(&line_index_of(&text, focus));
                if anchor_hidden || focus_hidden {
                    editor.select(line_start, line_start);
                }
            }
            folded.set(next);
            editor.redecorate();
        })
        .child(
            icon(
                if is_folded {
                    icons::CHEVRON_RIGHT
                } else {
                    icons::EXPAND_MORE
                },
                14.0_f32,
            )
            .text_color(TEXT_FAINT),
        )
        .into_view()
}

/// A quiet ellipsis after a folded item's line, matching Android's " …".
fn fold_ellipsis_view(metrics: ListMetrics) -> View {
    div()
        .h(metrics.line_height)
        .mb(-metrics.descent())
        .flex()
        .items_center()
        .child(text(" …").text_color(TEXT_FAINT))
        .into_view()
}

/// One row background image holding every guide on a line. The image is as
/// tall as the dash period and tiles down the row's whole height: wrapped
/// continuation lines and padding inside the line container stay covered, so
/// a solid guide never breaks at a wrap or a row gap, and a dashed guide keeps
/// its 3px-on / 6px-off rhythm across rows. Columns are transparent except on
/// the guides' 2px strokes.
fn guide_tile(guides: &[(f32, bool)]) -> (ImageSource, f32) {
    let period = GUIDE_DASH_ON + GUIDE_DASH_OFF;
    let lefts: Vec<(u32, bool)> = guides
        .iter()
        .map(|&(x, dashed)| ((x - GUIDE_WIDTH / 2.0).max(0.0).round() as u32, dashed))
        .collect();
    let width = lefts
        .iter()
        .map(|(x, _)| x + GUIDE_WIDTH as u32)
        .max()
        .unwrap_or(1);
    let height = period.round() as u32;
    let key = format!(
        "{width}x{height}:{}",
        lefts
            .iter()
            .map(|(x, dashed)| format!("{x}{}", if *dashed { 'd' } else { 's' }))
            .collect::<Vec<_>>()
            .join(",")
    );
    thread_local! {
        static TILES: RefCell<HashMap<String, (ImageSource, f32)>> =
            RefCell::new(HashMap::new());
    }
    TILES.with(|tiles| {
        if let Some(tile) = tiles.borrow().get(&key) {
            return tile.clone();
        }
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let on_rows = GUIDE_DASH_ON.round() as u32;
        for &(left, dashed) in &lefts {
            let color = if dashed { HAIRLINE } else { HAIRLINE_STRONG };
            let rgba = [
                (color.r * 255.0).round() as u8,
                (color.g * 255.0).round() as u8,
                (color.b * 255.0).round() as u8,
                (color.a * 255.0).round() as u8,
            ];
            let rows = if dashed { on_rows.min(height) } else { height };
            for y in 0..rows {
                for dx in 0..(GUIDE_WIDTH as u32) {
                    let x = left + dx;
                    if x < width {
                        let at = ((y * width + x) * 4) as usize;
                        pixels[at..at + 4].copy_from_slice(&rgba);
                    }
                }
            }
        }
        let tile = (ImageSource::rgba(width, height, pixels), period);
        tiles.borrow_mut().insert(key, tile.clone());
        tile
    })
}

/// Adds a strikethrough to the body of a completed task, keeping any inline
/// styles (bold, italic, links, code) under it. Overlapping marks are split at
/// their boundaries so the renderer keeps every style.
fn add_strikethrough(look: &mut LineLook, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let mut marks = std::mem::take(&mut look.marks);
    marks.sort_by_key(|(range, _)| range.start);
    let mut boundaries = BTreeSet::new();
    boundaries.insert(start);
    boundaries.insert(end);
    for (range, _) in &marks {
        if range.start > start && range.start < end {
            boundaries.insert(range.start);
        }
        if range.end > start && range.end < end {
            boundaries.insert(range.end);
        }
    }
    let mut out: Vec<(Range<usize>, Rc<Style>)> = Vec::new();
    for (range, style) in &marks {
        if range.end <= start || range.start >= end {
            out.push((range.clone(), style.clone()));
        } else {
            if range.start < start {
                out.push((range.start..start, style.clone()));
            }
            if range.end > end {
                out.push((end..range.end, style.clone()));
            }
        }
    }
    let points: Vec<usize> = boundaries.into_iter().collect();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a >= b {
            continue;
        }
        let base = marks
            .iter()
            .find(|(range, _)| range.start <= a && b <= range.end)
            .map(|(_, style)| style.clone());
        let mut style = match base {
            Some(style) => (*style).clone(),
            None => Style::default(),
        };
        style.strikethrough = Some(true);
        out.push((a..b, Rc::new(style)));
    }
    out.sort_by_key(|(range, _)| range.start);
    look.marks = out;
}

/// `Ctrl+Enter` toggles the task checkbox on the caret's line, keeping the
/// caret where it was. Only the focused main editor handles it so a table cell
/// or another editor never toggles the body behind it.
fn toggle_task_key(editor: EditorRef, host: NodeRef, event: &KeyboardEvent) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    if !(event.modifiers.primary() && event.key == Key::Named(NamedKey::Enter)) {
        return false;
    }
    let Some(host_id) = host.get() else {
        return false;
    };
    if anti_webui::core::tree::with_doc(|d| d.state.focused) != Some(host_id) {
        return false;
    }
    let Some((range, checked, anchor, focus)) = editor
        .with(|e| {
            if e.read_only {
                return None;
            }
            let toggle = toggle_task_at(&e.text, e.focus)?;
            Some((toggle.start..toggle.end, toggle.checked, e.anchor, e.focus))
        })
        .flatten()
    else {
        return false;
    };
    event.prevent_default();
    editor.replace_and_select(range, if checked { "x" } else { " " }, anchor, focus);
    true
}

/// Rows for a snippet editor: plain code lines with Tree-sitter marks.
fn syntax_rows(
    cx: &DecorateContext,
    language: &str,
    preedit: bool,
    last_rows: &Rc<RefCell<Option<Vec<Row>>>>,
) -> Vec<Row> {
    if preedit {
        if let Some(rows) = last_rows.borrow().as_ref() {
            return rows.clone();
        }
        return (0..cx.line_count())
            .map(|_| Row::Line(Rc::new(LineLook::default())))
            .collect();
    }
    let mut looks = vec![LineLook::default(); cx.line_count()];
    apply_syntax_marks(cx, &mut looks, 0, cx.text, language);
    let rows: Vec<Row> = (0..looks.len())
        .map(|line| Row::Line(Rc::new(looks[line].clone())))
        .collect();
    *last_rows.borrow_mut() = Some(rows.clone());
    rows
}

/// Adds whole-block Tree-sitter colours to `looks` starting at `first_line`.
/// `source` is the exact code passed to the highlighter; its displayed lines
/// map onto the editor's lines. The caller keeps IME preedit and closed
/// preview blocks out of this path.
fn apply_syntax_marks(
    cx: &DecorateContext,
    looks: &mut [LineLook],
    first_line: usize,
    source: &str,
    language: &str,
) {
    if source.is_empty() || language.trim().is_empty() {
        return;
    }
    let colors = crate::syntax::highlight(language, source);
    if colors.is_empty() {
        return;
    }
    let line_count = cx.line_count().min(looks.len());
    let mut offset = 0usize;
    for (index, raw) in source.split_inclusive('\n').enumerate() {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let target = first_line + index;
        if target >= line_count {
            break;
        }
        let line_end = offset + line.len();
        for (range, style) in &colors {
            if range.end <= offset || range.start >= line_end {
                continue;
            }
            let start = range.start.saturating_sub(offset).min(line.len());
            let end = range.end.saturating_sub(offset).min(line.len());
            if start < end {
                looks[target].marks.push((start..end, style.clone()));
            }
        }
        looks[target].marks.sort_by_key(|(range, _)| range.start);
        offset += raw.len();
    }
}

#[allow(clippy::too_many_arguments)]
/// Overlays find-match backgrounds onto a line's existing mark spans without
/// overlapping them: marks are split at highlight boundaries and gaps inside a
/// match get a background-only mark.
fn apply_find_highlights(look: &mut LineLook, highlights: &[(Range<usize>, Color)]) {
    if highlights.is_empty() {
        return;
    }
    let mut old = std::mem::take(&mut look.marks);
    old.sort_by_key(|(range, _)| range.start);
    let mut result: Vec<(Range<usize>, Rc<Style>)> = Vec::new();
    for (range, style) in &old {
        let mut cuts = vec![range.start, range.end];
        for (highlight, _) in highlights {
            if highlight.start > range.start && highlight.start < range.end {
                cuts.push(highlight.start);
            }
            if highlight.end > range.start && highlight.end < range.end {
                cuts.push(highlight.end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start >= end {
                continue;
            }
            let background = highlights
                .iter()
                .find(|(highlight, _)| highlight.start <= start && end <= highlight.end)
                .map(|(_, color)| *color);
            match background {
                Some(color) => {
                    let mut combined = (**style).clone();
                    combined.background = Some(color);
                    result.push((start..end, Rc::new(combined)));
                }
                None => result.push((start..end, style.clone())),
            }
        }
    }
    for (highlight, color) in highlights {
        let mut cursor = highlight.start;
        for (range, _) in &old {
            if range.end <= cursor || range.start >= highlight.end {
                continue;
            }
            if range.start > cursor {
                result.push((
                    cursor..range.start.min(highlight.end),
                    Rc::new(Style::default().bg(*color)),
                ));
            }
            cursor = cursor.max(range.end.min(highlight.end));
            if cursor >= highlight.end {
                break;
            }
        }
        if cursor < highlight.end {
            result.push((cursor..highlight.end, Rc::new(Style::default().bg(*color))));
        }
    }
    result.sort_by_key(|(range, _)| range.start);
    look.marks = result;
}

/// Lines that are a standalone Markdown thematic break (`---`, surrounding
/// whitespace allowed) outside fenced blocks and the leading template
/// frontmatter delimiters.
fn horizontal_rule_lines(cx: &DecorateContext, document: Option<&Document>) -> BTreeSet<usize> {
    let Some(document) = document else {
        return BTreeSet::new();
    };
    let line_count = cx.line_count();
    if line_count == 0 {
        return BTreeSet::new();
    }
    let mut excluded = BTreeSet::new();
    for block in &document.blocks {
        if matches!(
            block.kind,
            BlockKind::Code(_) | BlockKind::Table(_) | BlockKind::Embed(_)
        ) {
            let first = block.start_line.saturating_sub(1);
            let last = block
                .end_line
                .saturating_sub(1)
                .min(line_count.saturating_sub(1));
            excluded.extend(first..=last);
        }
    }
    // Template frontmatter is delimited by `---` at the start of the body and
    // the matching closing line. Those two delimiters stay source text.
    if cx.text.starts_with("---\n") || cx.text.starts_with("---\r\n") {
        for line in 1..line_count {
            let range = cx.line(line);
            let content = &cx.text[range.clone()];
            let content = content.strip_suffix('\r').unwrap_or(content);
            if content == "---" {
                excluded.insert(0);
                excluded.insert(line);
                break;
            }
        }
    }
    let mut rules = BTreeSet::new();
    for line in 0..line_count {
        if excluded.contains(&line) {
            continue;
        }
        let range = cx.line(line);
        if cx.text[range].trim() == "---" {
            rules.insert(line);
        }
    }
    rules
}

/// A 1.5px `CONTROL_BORDER` divider occupying the body line height, so
/// revealing the raw `---` on the caret line does not shift the rows around it.
fn horizontal_rule_view(metrics: ListMetrics) -> View {
    div()
        .w_full()
        .h(metrics.line_height)
        .flex()
        .items_center()
        .child(div().w_full().h(HORIZONTAL_RULE_WIDTH).bg(CONTROL_BORDER))
        .into_view()
}

#[allow(clippy::too_many_arguments)]
fn decorate_rows(
    cx: &DecorateContext,
    editor: EditorRef,
    source: Signal<String>,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    titles: TitleSet,
    embeds: Rc<dyn EmbedResolver>,
    focus: CellFocus,
    base_depth: usize,
    path: String,
    parent_host: NodeRef,
    caret_source_needs_focus: bool,
    preedit: bool,
    last_rows: Rc<RefCell<Option<Vec<Row>>>>,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    folds: &[usize],
    folded: Option<Signal<Vec<usize>>>,
    metrics: ListMetrics,
    scroll: Option<NodeRef>,
    find_highlights: Option<FindHighlights>,
) -> Vec<Row> {
    // text-buffer §4.2: while an IME composition is active, keep the rows that
    // were settled before it started. No reparse, no marker/widget/color
    // switching, and no text rewrite until the composition ends.
    if preedit {
        if let Some(rows) = last_rows.borrow().as_ref() {
            return rows.clone();
        }
        return (0..cx.line_count())
            .map(|_| Row::Line(Rc::new(LineLook::default())))
            .collect();
    }
    let line_count = cx.line_count();
    let focused = anti_webui::core::tree::with_doc(|d| d.state.focused) == parent_host.get();
    // Without focus no line is the caret's line: the preview shows every
    // marker as rich content instead of keeping the last caret line as source.
    let _ = caret_source_needs_focus;
    let caret_line = if focused {
        cx.line_of(cx.focus)
    } else {
        usize::MAX
    };
    let selection = cx.selection();
    let mono = super::fonts().1.as_str();
    let mut looks: Vec<LineLook> = vec![LineLook::default(); line_count];
    let hidden_lines: BTreeSet<usize> = if folded.is_some() && !folds.is_empty() {
        hidden_line_indices(cx.text, folds).into_iter().collect()
    } else {
        BTreeSet::new()
    };
    let guides = indent_guides(cx.text, folds);
    let controls: HashMap<usize, _> = if folded.is_some() {
        visible_list_controls(cx.text, &[], folds)
            .into_iter()
            .map(|control| (control.line_start, control))
            .collect()
    } else {
        HashMap::new()
    };
    let document = parse_document(cx.text).ok();
    let rule_lines = horizontal_rule_lines(cx, document.as_ref());
    // Leading whitespace is drawn at the same fixed 33px step the indent
    // guides use, on the caret/selection line too. The raw source never decides
    // the visual indent, so entering a list line no longer shifts it left or
    // lets a guide run through the text. Tabs become two-space boxes (the
    // shared indent step) so they never render as missing-glyph squares.
    let protected_lines: BTreeSet<usize> = document
        .as_ref()
        .map(|document| {
            let mut lines = BTreeSet::new();
            for block in &document.blocks {
                if matches!(
                    block.kind,
                    BlockKind::Code(_) | BlockKind::Table(_) | BlockKind::Embed(_)
                ) {
                    let first = block.start_line.saturating_sub(1);
                    let last = block
                        .end_line
                        .saturating_sub(1)
                        .min(line_count.saturating_sub(1));
                    lines.extend(first..=last);
                }
            }
            lines
        })
        .unwrap_or_default();
    let measure_prefix = |text: &str| -> f32 {
        if text.contains('\t') {
            metrics.measure(&text.replace('\t', "  "))
        } else {
            metrics.measure(text)
        }
    };
    // The raw source prefix of a line the caret or selection is in: leading
    // whitespace plus the list marker. Those lines keep every source byte as
    // text (no replacement or zero-width pad widget) and align the body with a
    // line padding instead, so caret and selection rectangles map 1:1.
    let mut marker_ranges: Vec<Option<(usize, usize, f32, bool)>> = vec![None; line_count];
    if let Some(document) = &document {
        for block in &document.blocks {
            let BlockKind::Bullet { marker, .. } = &block.kind else {
                continue;
            };
            let first = block.start_line.saturating_sub(1);
            if first >= line_count {
                continue;
            }
            let range = cx.line(first);
            let line = &cx.text[range.clone()];
            if let Some(task) =
                task_item_at(cx.text, range.start).filter(|task| task.start == range.start)
            {
                marker_ranges[first] = Some((
                    task.marker_start - range.start,
                    task.marker_end - range.start,
                    TASK_MARKER_SLOT,
                    true,
                ));
                continue;
            }
            let (start, end, slot) = match marker {
                ListMarker::Bullet(ch) => match line.find(*ch) {
                    Some(at) => {
                        let mut end = at + ch.len_utf8();
                        if line.as_bytes().get(end) == Some(&b' ') {
                            end += 1;
                        }
                        (at, end, LIST_GUTTER)
                    }
                    None => continue,
                },
                ListMarker::Ordered { number, delimiter } => {
                    let marker_text = format!("{number}{delimiter}");
                    let Some(at) = line.find(&marker_text) else {
                        continue;
                    };
                    let mut end = at + marker_text.len();
                    if line.as_bytes().get(end) == Some(&b' ') {
                        end += 1;
                    }
                    let shown = if line.as_bytes().get(end - 1) == Some(&b' ') {
                        format!("{number}{delimiter} ")
                    } else {
                        marker_text
                    };
                    (at, end, metrics.measure(&shown))
                }
            };
            marker_ranges[first] = Some((start, end, slot, false));
        }
    }
    let mut leading_ws = vec![0usize; line_count];
    let mut indent_widths = vec![0.0f32; line_count];
    let mut raw_prefix = vec![false; line_count];
    let mut prefix_padding = vec![0.0f32; line_count];
    let mut prefix_raw_width = vec![0.0f32; line_count];
    for (line, look) in looks.iter_mut().enumerate() {
        let range = cx.line(line);
        let line_text = &cx.text[range.clone()];
        let ws = line_text
            .bytes()
            .take_while(|byte| *byte == b' ' || *byte == b'\t')
            .count();
        leading_ws[line] = ws;
        let protected = protected_lines.contains(&line);
        let width = if ws > 0 && !protected {
            let cols: usize = line_text[..ws]
                .bytes()
                .map(|byte| if byte == b'\t' { 2 } else { 1 })
                .sum();
            let levels = cols.div_ceil(2);
            let width = levels as f32 * LIST_INDENT_STEP;
            indent_widths[line] = width;
            width
        } else {
            0.0
        };
        let marker = marker_ranges[line];
        let prefix_end = marker.map_or(ws, |(_, end, _, _)| end);
        let raw = if protected || prefix_end == 0 {
            false
        } else if let Some((_, _, _, whole_line)) = marker {
            if whole_line {
                line == caret_line
                    || (!selection.is_empty()
                        && selection.start < range.start + prefix_end
                        && range.start < selection.end)
            } else {
                (line == caret_line
                    && cx.focus >= range.start
                    && cx.focus <= range.start + prefix_end)
                    || (!selection.is_empty()
                        && selection.start <= range.start + prefix_end
                        && range.start <= selection.end)
            }
        } else {
            (line == caret_line && cx.focus >= range.start && cx.focus <= range.start + ws)
                || (!selection.is_empty()
                    && selection.start <= range.start + ws
                    && range.start <= selection.end)
        };
        if raw {
            raw_prefix[line] = true;
            let raw_width = measure_prefix(&line_text[..prefix_end]);
            let desired = width + marker.map_or(0.0, |(_, _, slot, _)| slot);
            prefix_raw_width[line] = raw_width;
            prefix_padding[line] = (desired - raw_width).max(0.0).ceil();
        } else if ws > 0 && !protected && width > 0.0 {
            let key = hash_of(&format!("lead {line} {ws} {marker:?}"));
            look.replace.push((
                0..ws,
                Some(Widget::new(key, move || indent_view(width, metrics))),
            ));
        }
        let tab_from = if protected || raw_prefix[line] { 0 } else { ws };
        for (at, byte) in line_text.bytes().enumerate().skip(tab_from) {
            if byte == b'\t' {
                let key = hash_of(&format!("tab {line} {at}"));
                look.replace
                    .push((at..at + 1, Some(Widget::new(key, tab_view))));
            }
        }
    }
    let spans = inline_spans(cx.text);
    let elements = inline_elements(cx.text);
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
            // Only the element the caret or selection touches/enters expands
            // to its raw source. Other elements on the same line stay rich so
            // the row does not reflow while editing elsewhere.
            let touched = elements
                .iter()
                .find(|element| element.start <= span.start && span.end <= element.end)
                .is_some_and(|element| {
                    if selection.start == selection.end {
                        focused && cx.focus >= element.start && cx.focus <= element.end
                    } else {
                        selection.start <= element.end && element.start <= selection.end
                    }
                });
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
                    if touched {
                        // The caret is in the span: keep the source bytes as
                        // plain body text with no chip padding so the caret
                        // and selection map 1:1 to the source string.
                        if span.strike {
                            let style = Style {
                                strikethrough: Some(true),
                                ..Default::default()
                            };
                            look.marks.push((start..end, Rc::new(style)));
                        }
                    } else {
                        // A slightly raised background and a softly tinted text
                        // colour separate inline code from body text without a
                        // heavy chip; a thin hairline border reads as a code span.
                        let mut style = Style::default()
                            .bg(INLINE_CODE_BG)
                            .text_color(INLINE_CODE_TEXT)
                            .text_size(TYPE_INLINE_CODE)
                            .px(1.5_f32);
                        if span.strike {
                            style.strikethrough = Some(true);
                        }
                        look.marks.push((start..end, Rc::new(style)));
                    }
                }
                InlineKind::Link | InlineKind::WebLink => {
                    let missing = matches!(span.kind, InlineKind::Link)
                        && span
                            .target
                            .as_deref()
                            .is_some_and(|target| link_is_missing(target, &titles.borrow()));
                    // Resolved links are accent without an underline; an
                    // unresolved title is a quiet body color with a dashed
                    // underline. Both show the pointer cursor on hover.
                    let style = if missing {
                        Style::default()
                            .text_color(MISSING_BODY)
                            .underline()
                            .cursor(CursorIcon::Pointer)
                    } else {
                        Style::default()
                            .text_color(ACCENT)
                            .cursor(CursorIcon::Pointer)
                    };
                    let style = if span.bold { style.bold() } else { style };
                    let style = if span.italic { style.italic() } else { style };
                    let mut style = style;
                    if span.strike {
                        style.strikethrough = Some(true);
                    }
                    look.marks.push((start..end, Rc::new(style)));
                    if missing {
                        look.dashed.push(start..end);
                    }
                }
                InlineKind::Text => {
                    if span.bold || span.italic || span.strike {
                        let style = Style::default();
                        let style = if span.bold { style.bold() } else { style };
                        let style = if span.italic { style.italic() } else { style };
                        let mut style = style;
                        if span.strike {
                            style.strikethrough = Some(true);
                        }
                        look.marks.push((start..end, Rc::new(style)));
                    }
                }
            }
        }
    }

    // Block syntax: headings, lists, quotes and code fences.
    let mut table_at = vec![None; line_count];
    let mut code_header_at = vec![None; line_count];
    let mut code_footer_at = vec![None; line_count];
    let mut embed_at = vec![None; line_count];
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
                    // typeScale: h1 24 / h2 19 / h3 16; level 4 shares h3.
                    let size = match level {
                        1 => TYPE_H1,
                        2 => TYPE_H2,
                        _ => TYPE_H3,
                    };
                    let (top, bottom) = match level {
                        1 => (12.0_f32, 8.0_f32),
                        2 => (10.0_f32, 6.0_f32),
                        _ => (8.0_f32, 4.0_f32),
                    };
                    look.style = Some(Rc::new(
                        Style::default()
                            .bold()
                            .text_size(size)
                            .text_color(TEXT)
                            .pt(top)
                            .pb(bottom),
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
                    let indent_width = indent_widths[first];
                    if let Some(task) = task_item_at(cx.text, line_range.start)
                        .filter(|task| task.start == line_range.start)
                    {
                        // A task line's marker includes the checkbox and its
                        // trailing space. On inactive lines the marker becomes
                        // the checkbox widget and a checked item's body is
                        // struck through; the caret's line keeps raw source
                        // with no zero-width pad widget, aligned by its line
                        // padding and wrapping at the raw prefix width.
                        let start = task.marker_start - line_range.start;
                        let end = task.marker_end - line_range.start;
                        if raw_prefix[first] {
                            look.marks.push((
                                start..end,
                                Rc::new(Style::default().text_color(TEXT_FAINT)),
                            ));
                        } else {
                            let key = hash_of(&format!(
                                "task {first} {} {}",
                                task.checked, task.marker_start
                            ));
                            let editor_for_click = editor;
                            let line_start = line_range.start;
                            let checked = task.checked;
                            look.replace.push((
                                start..end,
                                Some(Widget::new(key, move || {
                                    task_checkbox_view(
                                        editor_for_click,
                                        line_start,
                                        checked,
                                        metrics,
                                    )
                                })),
                            ));
                        }
                        if task.checked {
                            add_strikethrough(look, end, line.len());
                        }
                        look.hanging_indent = if raw_prefix[first] {
                            prefix_raw_width[first]
                        } else {
                            indent_width + TASK_MARKER_SLOT
                        };
                    } else {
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
                            let touched = raw_prefix[first];
                            match marker {
                                ListMarker::Bullet(_) => {
                                    look.hanging_indent = if touched {
                                        prefix_raw_width[first]
                                    } else {
                                        indent_width + LIST_GUTTER
                                    };
                                    if touched {
                                        look.marks.push((
                                            start..end,
                                            Rc::new(Style::default().text_color(TEXT_FAINT)),
                                        ));
                                    } else {
                                        let key = hash_of(&format!("list {first} dot"));
                                        look.replace.push((
                                            start..end,
                                            Some(Widget::new(key, move || list_dot_view(metrics))),
                                        ));
                                    }
                                }
                                ListMarker::Ordered { number, delimiter } => {
                                    let shown = if line.as_bytes().get(end - 1) == Some(&b' ') {
                                        format!("{number}{delimiter} ")
                                    } else {
                                        format!("{number}{delimiter}")
                                    };
                                    look.hanging_indent = if touched {
                                        prefix_raw_width[first]
                                    } else {
                                        indent_width + metrics.measure(&shown)
                                    };
                                    if touched {
                                        look.marks.push((
                                            start..end,
                                            Rc::new(Style::default().text_color(TEXT_FAINT)),
                                        ));
                                    } else {
                                        let key = hash_of(&format!("list {first} {shown}"));
                                        look.replace.push((
                                            start..end,
                                            Some(Widget::new(key, move || {
                                                list_number_view(shown.clone(), metrics)
                                            })),
                                        ));
                                    }
                                }
                            }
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
                    let touched = |line: usize| -> bool {
                        let range = cx.line(line);
                        line == caret_line
                            || (selection.start < range.end && range.start < selection.end)
                    };
                    if code.closed && last > first {
                        // The body is always editable source. It keeps the
                        // preview's frame, line numbers and metrics, so moving
                        // the caret into the fence never changes the layout.
                        let body_start = first + 1;
                        let body_count = last.saturating_sub(body_start);
                        let number_width = code_number_width(body_count);
                        let line_metrics =
                            ListMetrics::body(super::fonts().1.as_str(), TYPE_DETAIL, LINE_CODE);
                        let mono_owned = mono.to_owned();
                        for (offset, line) in (body_start..last).enumerate() {
                            if line >= line_count {
                                break;
                            }
                            let look = &mut looks[line];
                            look.style = Some(Rc::new(code_body_line_style(mono, number_width)));
                            let number = offset + 1;
                            let key = hash_of(&format!(
                                "code-line-number {line} {number} {number_width}"
                            ));
                            let mono_for_line = mono_owned.clone();
                            look.replace.push((
                                0..0,
                                Some(Widget::new(key, move || {
                                    code_line_number_view(
                                        number,
                                        number_width,
                                        line_metrics,
                                        &mono_for_line,
                                    )
                                })),
                            ));
                        }
                        apply_syntax_marks(cx, &mut looks, body_start, &code.text, &code.language);
                        // The opening and closing fence lines stay editable at
                        // the caret. Away from the caret they are the preview
                        // header and footer, at exactly the same height.
                        if touched(first) {
                            looks[first].style = Some(Rc::new(code_header_line_style(mono)));
                        } else {
                            code_header_at[first] = Some(index);
                        }
                        if touched(last) {
                            looks[last].style = Some(Rc::new(code_footer_line_style(mono)));
                        } else {
                            code_footer_at[last] = Some(index);
                        }
                    } else {
                        // An unclosed fence stays plain editable source; it has
                        // no header or closing line to frame.
                        for look in looks.iter_mut().skip(first).take(last - first + 1) {
                            look.style = Some(Rc::new(
                                Style::default()
                                    .bg(CODE_BG)
                                    .text_color(TEXT)
                                    .text_size(TYPE_CODE_EDITOR)
                                    .font_family(mono)
                                    .px(10.0_f32),
                            ));
                        }
                    }
                }
                BlockKind::Embed(embed) => {
                    // An unclosed fence embed stays editable source, like an unclosed code fence.
                    let closed = !matches!(embed, Embed::Fence { closed: false, .. });
                    let caret_inside = (first..=last).contains(&caret_line);
                    let selection_touches =
                        selection.start < block.end && block.start < selection.end;
                    if closed && !caret_inside && !selection_touches {
                        embed_at[first] = Some(index);
                    }
                }
                _ => {}
            }
        }
    }

    // The raw-prefix alignment padding and the indent guides share the line's
    // row style. Guides are a tiled row background, so they cover the whole
    // line container: wrapped continuation lines and padding stay continuous
    // instead of drawing a fixed-height inline box on the first visual line.
    for (line, look) in looks.iter_mut().enumerate() {
        let mut style = look.style.as_deref().cloned().unwrap_or_default();
        let mut styled = false;
        if prefix_padding[line] > 0.0 {
            style.padding_left = Some(style.padding_left.unwrap_or(0.0) + prefix_padding[line]);
            styled = true;
        }
        let line_guides: Vec<(f32, bool)> = guides
            .iter()
            .filter(|guide| guide.line == line)
            .map(|guide| (metrics.guide_x(guide.anchor), guide.dashed))
            .collect();
        if !line_guides.is_empty() {
            let (image, period) = guide_tile(&line_guides);
            let any_dashed = line_guides.iter().any(|(_, dashed)| *dashed);
            let phase = if any_dashed {
                -((line as f32 * metrics.line_height) % period)
            } else {
                0.0
            };
            style.background_image = Some(Some(image));
            style.background_size = Some(BackgroundSize::Auto);
            style.background_repeat = Some(BackgroundRepeat::RepeatY);
            style.background_position = Some((Length::Px(0.0), Length::Px(phase)));
            styled = true;
        }
        if styled {
            look.style = Some(Rc::new(style));
        }
    }

    // Fold chevrons stay in the left gutter on every visible line. Their
    // inline boxes have zero width, so they never shift the body text.
    for (line, look) in looks.iter_mut().enumerate() {
        if hidden_lines.contains(&line) {
            continue;
        }
        let line_range = cx.line(line);
        if let Some(fold_signal) = folded
            && let Some(control) = controls.get(&line_range.start)
            && control.line_start == line_range.start
        {
            if control.folded && control.has_children {
                let key = hash_of(&format!("fold-ellipsis {line} {}", control.line_start));
                look.replace.push((
                    line_range.len()..line_range.len(),
                    Some(Widget::new(key, move || fold_ellipsis_view(metrics))),
                ));
            }
            if control.has_children {
                // The chevron sits in the left gutter, so it stays available on
                // the caret line too and folding never strands the active item.
                let anchor = control
                    .marker_start
                    .saturating_sub(line_range.start)
                    .min(line_range.len());
                let key = hash_of(&format!(
                    "fold {line} {} {}",
                    control.folded, control.marker_start
                ));
                let line_start = control.line_start;
                let is_folded = control.folded;
                let gutter_shift = if raw_prefix[line] {
                    let ws = leading_ws[line];
                    let range = cx.line(line);
                    prefix_padding[line] + measure_prefix(&cx.text[range.start..range.start + ws])
                } else {
                    0.0
                };
                look.replace.push((
                    anchor..anchor,
                    Some(Widget::new(key, move || {
                        fold_chevron_view(
                            editor,
                            fold_signal,
                            line_start,
                            is_folded,
                            metrics,
                            gutter_shift,
                        )
                    })),
                ));
            }
        }
    }

    if let Some(find) = &find_highlights {
        for (line, look) in looks.iter_mut().enumerate() {
            let line_range = cx.line(line);
            let mut highlights = Vec::new();
            for range in &find.matches {
                if range.start >= line_range.end || range.end <= line_range.start {
                    continue;
                }
                let start = range.start.max(line_range.start) - line_range.start;
                let end = range.end.min(line_range.end) - line_range.start;
                if start >= end {
                    continue;
                }
                let active = find.active.as_ref().is_some_and(|active| active == range);
                highlights.push((start..end, if active { FIND_ACTIVE } else { FIND_MATCH }));
            }
            apply_find_highlights(look, &highlights);
        }
    }

    for look in &mut looks {
        look.marks.sort_by_key(|(range, _)| range.start);
        // A zero-width widget at an offset must sort before a replacement that
        // starts at the same offset (the fold chevron before the marker box).
        look.replace
            .sort_by_key(|(range, _)| (range.start, range.end));
    }

    let mut rows = Vec::with_capacity(line_count);
    let mut line = 0usize;
    let mut embed_ordinal = 0usize;
    while line < line_count {
        if hidden_lines.contains(&line) {
            // Folded descendants become one zero-height row, so their lines
            // disappear without changing the source text or undo history.
            let first_hidden = line;
            while line < line_count && hidden_lines.contains(&line) {
                line += 1;
            }
            let covered = line - first_hidden;
            let key = hash_of(&format!("fold-hidden {first_hidden} {covered}"));
            rows.push(Row::Block {
                lines: covered,
                style: Some(Rc::new(Style::default().h(0.0_f32))),
                widget: Widget::new(key, div),
            });
            continue;
        }
        if let Some(index) = table_at[line] {
            let block = &document.as_ref().expect("table requires a document").blocks[index];
            let BlockKind::Table(table) = &block.kind else {
                unreachable!();
            };
            let covered = (block.end_line - block.start_line + 1).min(line_count - line);
            let widget = table_widget(
                block.start,
                block.end,
                table.clone(),
                editor,
                source,
                metrics.line_height,
                cells.clone(),
                focus.clone(),
                titles.clone(),
            );
            rows.push(Row::Block {
                lines: covered,
                style: Some(Rc::new(Style::default().py(6.0_f32))),
                widget,
            });
            line += covered;
        } else if let Some(index) = code_header_at[line] {
            let block = &document
                .as_ref()
                .expect("code block requires a document")
                .blocks[index];
            let BlockKind::Code(code) = &block.kind else {
                unreachable!();
            };
            let widget = code_header_widget(block.start, code.clone(), mono);
            rows.push(Row::Block {
                lines: 1,
                style: None,
                widget,
            });
            line += 1;
        } else if let Some(index) = code_footer_at[line] {
            let block = &document
                .as_ref()
                .expect("code block requires a document")
                .blocks[index];
            let widget = code_footer_widget(block.start);
            rows.push(Row::Block {
                lines: 1,
                style: None,
                widget,
            });
            line += 1;
        } else if let Some(index) = embed_at[line] {
            let block = &document.as_ref().expect("embed requires a document").blocks[index];
            let BlockKind::Embed(embed) = &block.kind else {
                unreachable!();
            };
            let covered = (block.end_line - block.start_line + 1).min(line_count - line);
            let request = embed_ref(embed);
            let depth = base_depth;
            let state = embeds.resolve(&request, depth);
            let source_text = cx.text[block.start..block.end]
                .trim_end_matches('\n')
                .to_owned();
            let key = embed_cache_key(&request);
            let occurrence = embed_occurrence(&path, embed_ordinal, &key);
            embed_ordinal += 1;
            let widget = embed_block_widget(
                block.start,
                request,
                state,
                depth,
                source_text,
                embeds.clone(),
                occurrence,
                parent_host,
                breakout,
                bracket_margin,
                Some(editor),
                scroll,
            );
            rows.push(Row::Block {
                lines: covered,
                style: Some(Rc::new(Style::default().py(4.0_f32))),
                widget,
            });
            line += covered;
        } else if rule_lines.contains(&line) {
            let range = cx.line(line);
            let selection_overlaps =
                !selection.is_empty() && selection.start < range.end && range.start < selection.end;
            if line != caret_line && !selection_overlaps {
                let key = hash_of(&format!("rule {line} {}", metrics.line_height));
                rows.push(Row::Block {
                    lines: 1,
                    style: None,
                    widget: Widget::new(key, move || horizontal_rule_view(metrics)),
                });
            } else {
                rows.push(Row::Line(Rc::new(looks[line].clone())));
            }
            line += 1;
        } else {
            rows.push(Row::Line(Rc::new(looks[line].clone())));
            line += 1;
        }
    }
    *last_rows.borrow_mut() = Some(rows.clone());
    rows
}

/// Gives a wide block the breakout margins on both sides. The block's own
/// background and chrome stretch, while the matching inner padding keeps its
/// text on the 800px column.
fn breakout_root(div: Div, breakout: Option<Signal<f32>>) -> Div {
    match breakout {
        Some(signal) => div.dyn_style(move |mut style| {
            let amount = signal.get();
            style.margin_left = Some(Length::Px(-amount));
            style.margin_right = Some(Length::Px(-amount));
            style
        }),
        None => div,
    }
}

fn breakout_padding(div: Div, breakout: Option<Signal<f32>>, left: f32, right: f32) -> Div {
    match breakout {
        Some(signal) => div.dyn_style(move |mut style| {
            let amount = signal.get();
            style.padding_left = Some(left + amount);
            style.padding_right = Some(right + amount);
            style
        }),
        None => div.pl(left).pr(right),
    }
}

fn breakout_popup_right(div: Div, breakout: Option<Signal<f32>>) -> Div {
    match breakout {
        Some(signal) => div.dyn_style(move |mut style| {
            let amount = signal.get();
            style.inset_right = Some(Length::Px(6.0 + amount));
            style
        }),
        None => div.right(6.0_f32),
    }
}

/// Lines of a code string with their byte offsets into the original text.
/// `str::lines` drops a trailing line ending and would lose the offset of a
/// CRLF's `\r`, so keep both the source offset and the displayed line.
fn code_lines_with_offsets(code: &str) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for raw in code.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        lines.push((offset, line.to_owned()));
        offset += raw.len();
    }
    lines
}

/// One line of a code block, coloured from whole-block Tree-sitter ranges.
/// `line_offset` is the line's byte offset in the parsed code; ranges are
/// clipped to the line, so multi-line comments and strings stay correct.
fn code_line_view(
    line: &str,
    line_offset: usize,
    colors: &[(Range<usize>, Rc<Style>)],
    mono: &str,
) -> RichText {
    let foreground = syntax::palette().foreground;
    let line_end = line_offset + line.len();
    let mut runs: Vec<_> = Vec::new();
    let mut cursor = 0usize;
    for (range, style) in colors {
        if range.end <= line_offset || range.start >= line_end {
            continue;
        }
        let start = range.start.saturating_sub(line_offset).min(line.len());
        let end = range.end.saturating_sub(line_offset).min(line.len());
        if end <= cursor || start >= end {
            continue;
        }
        let start = start.max(cursor);
        if !line.is_char_boundary(start) || !line.is_char_boundary(end) {
            continue;
        }
        if start > cursor {
            runs.push(span(line[cursor..start].to_owned()).text_color(foreground));
        }
        runs.push(span(line[start..end].to_owned()).shared_style(style.clone()));
        cursor = end;
        if cursor >= line.len() {
            break;
        }
    }
    if cursor < line.len() {
        runs.push(span(line[cursor..].to_owned()).text_color(foreground));
    }
    if runs.is_empty() {
        runs.push(span(String::new()).text_color(foreground));
    }
    rich_text(runs)
        .font_family(mono)
        .text_size(TYPE_DETAIL)
        .line_height(LineHeight::Relative(LINE_CODE))
        .select_text()
}

/// Code fence geometry. The preview and editable forms share these numbers so
/// entering or leaving the fence never changes any row's height or inset.
const CODE_BLOCK_PAD_X: f32 = 16.0;
const CODE_BLOCK_HEADER_HEIGHT: f32 = 36.0;
const CODE_BLOCK_HEADER_GAP: f32 = 6.0;
const CODE_BLOCK_LINE_GAP: f32 = 3.0;
const CODE_BLOCK_NUMBER_GAP: f32 = 14.0;
const CODE_BLOCK_FOOTER_HEIGHT: f32 = 12.0;
const CODE_BLOCK_FOOTER_GAP: f32 = 5.0;

fn code_number_width(lines: usize) -> f32 {
    let digits = lines.max(1).to_string().len();
    (digits as f32 * 7.5_f32).max(12.0_f32)
}

fn code_body_line_style(mono: &str, number_width: f32) -> Style {
    Style::default()
        .bg(CODE_BG)
        .font_family(mono)
        .text_size(TYPE_DETAIL)
        .line_height(LineHeight::Relative(LINE_CODE))
        .text_color(TEXT)
        .pl(CODE_BLOCK_PAD_X + number_width + CODE_BLOCK_NUMBER_GAP)
        .pr(CODE_BLOCK_PAD_X)
        .pb(CODE_BLOCK_LINE_GAP)
}

fn code_header_line_style(mono: &str) -> Style {
    Style::default()
        .bg(CODE_BG)
        .rounded_t(BLOCK_RADIUS)
        .font_family(mono)
        .text_size(TYPE_LABEL)
        .text_color(TEXT_FAINT)
        .h(CODE_BLOCK_HEADER_HEIGHT)
        .mt(CODE_BLOCK_HEADER_GAP)
        .pl(CODE_BLOCK_PAD_X)
        .pr(6.0_f32)
        .flex()
        .items_center()
}

fn code_footer_line_style(mono: &str) -> Style {
    Style::default()
        .bg(CODE_BG)
        .rounded_b(BLOCK_RADIUS)
        .font_family(mono)
        .text_size(TYPE_LABEL)
        .text_color(TEXT_FAINT)
        .h(CODE_BLOCK_FOOTER_HEIGHT)
        .mb(CODE_BLOCK_FOOTER_GAP)
        .pl(CODE_BLOCK_PAD_X)
        .pr(6.0_f32)
        .flex()
        .items_center()
}

/// The line number of an editable code line. It is a zero-width inline box in
/// the left gutter, like the list markers, so it never shifts the code text.
fn code_line_number_view(
    number: usize,
    number_width: f32,
    metrics: ListMetrics,
    mono: &str,
) -> View {
    div()
        .relative()
        .w(0.0_f32)
        .h(metrics.line_height)
        .mb(-metrics.descent())
        .select_none()
        .child(
            div()
                .absolute()
                .left(-(number_width + CODE_BLOCK_NUMBER_GAP))
                .top(0.0_f32)
                .w(number_width)
                .h(metrics.line_height)
                .flex()
                .items_center()
                .justify_end()
                .child(
                    text(number.to_string())
                        .font_family(mono)
                        .text_size(TYPE_CAPTION)
                        .line_height(LineHeight::Relative(LINE_CODE))
                        .text_color(TEXT_FAINT),
                ),
        )
        .into_view()
}

fn code_header_widget(start: usize, code: CodeBlock, mono: &str) -> Widget {
    let language = if code.language.trim().is_empty() {
        "text".to_owned()
    } else {
        code.language.clone()
    };
    let body = code.text.clone();
    let key = hash_of(&format!(
        "code-header {start} {language:?} {}",
        hash_of(&body)
    ));
    let mono = mono.to_owned();
    Widget::new(key, move || {
        let body = body.clone();
        let language = language.clone();
        let mono = mono.clone();
        let copy_button = div()
            .size(HIT_TARGET)
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_ICON)
            .cursor(CursorIcon::Pointer)
            .hover(|style| style.bg(SURFACE_RAISED))
            .access(|access| access.label("コードをコピー"))
            .on_click(move |event| {
                event.stop_propagation();
                set_clipboard(ClipboardKind::Clipboard, body.clone());
            })
            .child(icon(icons::CONTENT_COPY, 14.0_f32));
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(div().w_full().h(CODE_BLOCK_HEADER_GAP))
            .child(
                div()
                    .w_full()
                    .h(CODE_BLOCK_HEADER_HEIGHT)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .bg(CODE_BG)
                    .rounded_t(BLOCK_RADIUS)
                    .pl(CODE_BLOCK_PAD_X)
                    .pr(6.0_f32)
                    .child(
                        text(language)
                            .font_family(mono.as_str())
                            .text_size(TYPE_LABEL)
                            .text_color(TEXT_FAINT),
                    )
                    .child(copy_button),
            )
            .into_view()
    })
}

fn code_footer_widget(start: usize) -> Widget {
    let key = hash_of(&format!("code-footer {start}"));
    Widget::new(key, move || {
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(CODE_BLOCK_FOOTER_HEIGHT)
                    .bg(CODE_BG)
                    .rounded_b(BLOCK_RADIUS),
            )
            .child(div().w_full().h(CODE_BLOCK_FOOTER_GAP))
            .into_view()
    })
}

// ---------------------------------------------------------------------------
// Embeds
// ---------------------------------------------------------------------------

/// One embed, owned so a widget can be built after the parse that found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EmbedRef {
    Page(LinkTarget),
    Fence { spec: FenceSpec, body: String },
    Query { text: String },
    Interpreter { provider: String, args: String },
}

/// An attachment original's display data. The bytes are `None` until the
/// original arrives (or when it could not be read); the filename and metadata
/// still come from the Content attributes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AttachmentContent {
    pub(crate) name: String,
    pub(crate) media_type: String,
    pub(crate) hash: String,
    /// Domain-separated proof that this Content references these bytes.
    pub(crate) binding: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) bytes: Option<Arc<[u8]>>,
    /// Why the original could not be read, when it is known. `None` while it
    /// is still pending or after it arrived.
    pub(crate) failure: Option<crate::source::AttachmentFailure>,
}

/// The content an embed points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EmbedContent {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    /// The syntax highlighting language; the cap shows it for snippet embeds only.
    pub(crate) language: String,
    pub(crate) body: String,
    /// An Interpreter answer that only covers part of the requested result.
    pub(crate) partial: bool,
    /// Interpreter v2 `displays[]`, rendered in order.
    pub(crate) displays: Vec<InterpreterDisplay>,
    /// Pretty-printed `data` JSON, shown when `displays` is empty.
    pub(crate) data_text: String,
    /// Interpreter v2 opaque watermark, shown quietly when present.
    pub(crate) watermark: Option<String>,
    /// Attachment metadata and bytes when `kind == "attachment"`.
    pub(crate) attachment: Option<AttachmentContent>,
}

/// One match of a `!{{ query }}` collection in Content ID order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CollectionItem {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    pub(crate) body: String,
    /// The source list knows the page but its body could not be read.
    pub(crate) unreadable: bool,
}

/// The resolved value of a `!{{ query }}` collection. The query and terms stay
/// in the source line; this is the display-only result (D-19).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CollectionContent {
    pub(crate) query: String,
    pub(crate) items: Vec<CollectionItem>,
    /// Matches past the display limit.
    pub(crate) hidden: usize,
}

/// What a resolver knows about one embed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum EmbedState {
    Resolved(EmbedContent),
    Collection(CollectionContent),
    QueryInvalid,
    Unresolved,
    /// An Interpreter provider could not be reached (not connected, transport
    /// failure). Shown as a quiet one-line placeholder, not a danger state.
    InterpreterUnavailable,
    /// The provider registration changed since it was described. The source
    /// refreshed its description; the user re-runs with the new schema/digest.
    InterpreterMismatch {
        message: String,
    },
    /// A running call was cancelled (409 `interpreter_cancelled` or a local
    /// cancel). Shown as a quiet cancellation state, not an error.
    InterpreterCancelled,
    /// A call is in flight on a worker thread; the block offers cancel.
    InterpreterRunning {
        invocation_id: String,
    },
    /// An Interpreter provider answered with an error code and message.
    InterpreterError {
        code: Option<i64>,
        contract_code: String,
        message: String,
    },
}

/// The view handles for editing one embedded target in place. The target's
/// text is the shared `source` signal; `editor`, `host` and `cells` belong to
/// this occurrence only, so the same target can also be open in a tab or in
/// another embed without sharing editor state.
pub(crate) struct EmbedEdit {
    pub(crate) source: Signal<String>,
    pub(crate) editor: EditorRef,
    pub(crate) host: NodeRef,
    pub(crate) cells: Rc<RefCell<Vec<NodeRef>>>,
    pub(crate) titles: TitleSet,
    pub(crate) embeds: Rc<dyn EmbedResolver>,
    pub(crate) links: LinkOpener,
    pub(crate) on_change: Rc<dyn Fn(&str)>,
    /// The target buffer's own save failure, shown inside the embed so it is
    /// never confused with the host page's error.
    pub(crate) save_error: Signal<Option<String>>,
    /// The target buffer's revision conflict, shown inside the embed with the
    /// same two explicit actions as the page-level notice.
    pub(crate) conflict: Signal<Option<Conflict>>,
    /// The explicit conflict actions, wired to the target buffer's reload and
    /// overwrite paths.
    pub(crate) reload: Rc<dyn Fn()>,
    pub(crate) resume: Rc<dyn Fn()>,
    /// Called when this occurrence's editor receives focus.
    pub(crate) on_focus: Option<Rc<dyn Fn()>>,
}

/// Resolves embed targets for the decorator.
///
/// `resolve` runs on every decoration, so an implementation must answer from
/// memory and never start a synchronous RPC. The shell prefetches into a cache
/// when the body changes; the decorator only reads that cache.
pub(crate) trait EmbedResolver {
    fn resolve(&self, embed: &EmbedRef, depth: usize) -> EmbedState;

    /// Opens resolved content in the shell. The default does nothing.
    fn open(&self, _id: &str, _title: &str, _kind: &str) {}

    /// Whether a depth 1–2 target can be edited in place right now.
    fn is_editable(&self, _embed: &EmbedRef, _id: &str, _depth: usize) -> bool {
        false
    }

    /// The known page titles/aliases for styling links in read-only previews.
    fn titles(&self) -> TitleSet {
        title_set(std::iter::empty())
    }

    /// The editing view of a depth 1–2 target, or `None` for a read-only
    /// preview. `path` identifies this occurrence, so each embed in the
    /// document gets its own view handles over the shared buffer.
    fn edit(&self, _embed: &EmbedRef, _id: &str, _depth: usize, _path: &str) -> Option<EmbedEdit> {
        None
    }

    /// Re-runs an Interpreter embed. The default does nothing (the proof
    /// resolver has no provider); the shell invalidates its cache entry and
    /// lets the prefetch effect call the provider again.
    fn rerun(&self, _embed: &EmbedRef) {}

    /// Cancels a running Interpreter invocation through `interpreter-cancel`.
    fn cancel(&self, _invocation_id: &str) {}

    /// Opens an attachment image in the shell's full-screen viewer.
    fn open_attachment(
        &self,
        _name: &str,
        _bytes: &Arc<[u8]>,
        _width: Option<u32>,
        _height: Option<u32>,
    ) {
    }

    /// Copies an attachment original to the system clipboard.
    fn copy_attachment(&self, _name: &str, _bytes: &Arc<[u8]>, _media_type: &str) {}

    /// Saves an attachment original to a user-chosen file.
    fn save_attachment(&self, _name: &str, _bytes: &Arc<[u8]>) {}

    /// Opens an attachment original in an external application.
    fn open_attachment_external(&self, _name: &str, _bytes: &Arc<[u8]>, _media_type: &str) {}

    /// Retries reading a missing attachment original.
    fn retry_attachment(&self, _embed: &EmbedRef) {}

    /// Remembers that this embed occurrence is showing a pending attachment
    /// row, so the resolved image can anchor the scroll position.
    fn note_pending_attachment(&self, _path: &str) {}

    /// Whether this occurrence was showing a pending attachment row.
    fn take_pending_attachment(&self, _path: &str) -> bool {
        false
    }

    /// A per-window generation that advances whenever a menu opens or the
    /// shell sees an interaction outside it. Menus close when it moves.
    fn menu_generation(&self) -> Option<Signal<u64>> {
        None
    }

    /// Advances the menu generation (closing any other open menu) and returns
    /// the new value. The shell records that value for the menu it opens.
    fn claim_menu(&self) -> u64 {
        0
    }
}

/// One open/close state for an in-page menu (embed cap, attachment actions,
/// Interpreter). It closes when the shell advances the menu generation, which
/// happens on outside clicks, Escape, scrolling, other menu opens and any
/// other interaction the shell handles.
#[derive(Clone)]
struct MenuHandle {
    menu: Signal<bool>,
    opened_at: Rc<Cell<u64>>,
    resolver: Rc<dyn EmbedResolver>,
}

impl MenuHandle {
    fn new(menu: Signal<bool>, resolver: Rc<dyn EmbedResolver>) -> Self {
        let opened_at = Rc::new(Cell::new(u64::MAX));
        if let Some(generation) = resolver.menu_generation() {
            let menu_signal = menu;
            let opened = opened_at.clone();
            effect(move || {
                let current = generation.get();
                if menu_signal.get_untracked() && opened.get() != current {
                    menu_signal.set(false);
                }
            });
        }
        Self {
            menu,
            opened_at,
            resolver,
        }
    }

    fn is_open(&self) -> bool {
        self.menu.get()
    }

    fn open(&self) {
        if self.menu.get_untracked() {
            return;
        }
        self.opened_at.set(self.resolver.claim_menu());
        self.menu.set(true);
    }

    fn close(&self) {
        if self.menu.get_untracked() {
            self.menu.set(false);
        }
    }

    fn toggle(&self) {
        if self.menu.get_untracked() {
            self.close();
        } else {
            self.open();
        }
    }
}

/// An in-memory resolver: the proof fills it directly, the shell backs it with a
/// prefetched signal cache.
#[derive(Clone, Default)]
pub(crate) struct StaticEmbedResolver {
    entries: Rc<RefCell<HashMap<String, EmbedState>>>,
    opened: Rc<RefCell<Vec<(String, String, String)>>>,
    opened_attachments: Rc<RefCell<Vec<String>>>,
    retried_attachments: Rc<RefCell<Vec<String>>>,
    copied_attachments: Rc<RefCell<Vec<String>>>,
    saved_attachments: Rc<RefCell<Vec<String>>>,
    externally_opened_attachments: Rc<RefCell<Vec<String>>>,
    reruns: Rc<RefCell<Vec<String>>>,
    cancels: Rc<RefCell<Vec<String>>>,
}

impl StaticEmbedResolver {
    #[cfg(test)]
    pub(crate) fn insert(&self, embed: &EmbedRef, state: EmbedState) {
        self.entries
            .borrow_mut()
            .insert(embed_cache_key(embed), state);
    }

    #[cfg(test)]
    pub(crate) fn opened(&self) -> Vec<(String, String, String)> {
        self.opened.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn opened_attachments(&self) -> Vec<String> {
        self.opened_attachments.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn retried_attachments(&self) -> Vec<String> {
        self.retried_attachments.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn copied_attachments(&self) -> Vec<String> {
        self.copied_attachments.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn saved_attachments(&self) -> Vec<String> {
        self.saved_attachments.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn externally_opened_attachments(&self) -> Vec<String> {
        self.externally_opened_attachments.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn reruns(&self) -> Vec<String> {
        self.reruns.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn cancels(&self) -> Vec<String> {
        self.cancels.borrow().clone()
    }
}

impl EmbedResolver for StaticEmbedResolver {
    fn resolve(&self, embed: &EmbedRef, _depth: usize) -> EmbedState {
        if let Some(state) = intrinsic_embed_state(embed) {
            return state;
        }
        self.entries
            .borrow()
            .get(&embed_cache_key(embed))
            .cloned()
            .unwrap_or(EmbedState::Unresolved)
    }

    fn open(&self, id: &str, title: &str, kind: &str) {
        self.opened
            .borrow_mut()
            .push((id.to_owned(), title.to_owned(), kind.to_owned()));
    }

    fn open_attachment(
        &self,
        name: &str,
        _bytes: &Arc<[u8]>,
        _width: Option<u32>,
        _height: Option<u32>,
    ) {
        self.opened_attachments.borrow_mut().push(name.to_owned());
    }

    fn retry_attachment(&self, embed: &EmbedRef) {
        self.retried_attachments
            .borrow_mut()
            .push(embed_cache_key(embed));
    }

    fn copy_attachment(&self, name: &str, _bytes: &Arc<[u8]>, _media_type: &str) {
        self.copied_attachments.borrow_mut().push(name.to_owned());
    }

    fn save_attachment(&self, name: &str, _bytes: &Arc<[u8]>) {
        self.saved_attachments.borrow_mut().push(name.to_owned());
    }

    fn open_attachment_external(&self, name: &str, _bytes: &Arc<[u8]>, _media_type: &str) {
        self.externally_opened_attachments
            .borrow_mut()
            .push(name.to_owned());
    }

    fn rerun(&self, embed: &EmbedRef) {
        self.reruns.borrow_mut().push(embed_cache_key(embed));
    }

    fn cancel(&self, invocation_id: &str) {
        self.cancels.borrow_mut().push(invocation_id.to_owned());
    }
}

/// A read-only resolver for the body of one collection item. It hides the item
/// itself (and earlier items on the path) from nested collection queries, so a
/// self-reference or cycle never expands itself again. Editing is disabled
/// because collection items are read-only; opening still delegates.
struct SeenResolver {
    inner: Rc<dyn EmbedResolver>,
    seen: BTreeSet<String>,
}

impl EmbedResolver for SeenResolver {
    fn resolve(&self, embed: &EmbedRef, depth: usize) -> EmbedState {
        match self.inner.resolve(embed, depth) {
            EmbedState::Collection(mut collection) => {
                collection
                    .items
                    .retain(|item| !self.seen.contains(&item.id));
                EmbedState::Collection(collection)
            }
            state => state,
        }
    }

    fn open(&self, id: &str, title: &str, kind: &str) {
        self.inner.open(id, title, kind);
    }

    fn is_editable(&self, _embed: &EmbedRef, _id: &str, _depth: usize) -> bool {
        false
    }

    fn edit(&self, _embed: &EmbedRef, _id: &str, _depth: usize, _path: &str) -> Option<EmbedEdit> {
        None
    }

    fn titles(&self) -> TitleSet {
        self.inner.titles()
    }

    fn rerun(&self, embed: &EmbedRef) {
        self.inner.rerun(embed);
    }

    fn cancel(&self, invocation_id: &str) {
        self.inner.cancel(invocation_id);
    }

    fn open_attachment(
        &self,
        name: &str,
        bytes: &Arc<[u8]>,
        width: Option<u32>,
        height: Option<u32>,
    ) {
        self.inner.open_attachment(name, bytes, width, height);
    }

    fn copy_attachment(&self, name: &str, bytes: &Arc<[u8]>, media_type: &str) {
        self.inner.copy_attachment(name, bytes, media_type);
    }

    fn save_attachment(&self, name: &str, bytes: &Arc<[u8]>) {
        self.inner.save_attachment(name, bytes);
    }

    fn open_attachment_external(&self, name: &str, bytes: &Arc<[u8]>, media_type: &str) {
        self.inner.open_attachment_external(name, bytes, media_type);
    }

    fn retry_attachment(&self, embed: &EmbedRef) {
        self.inner.retry_attachment(embed);
    }

    fn note_pending_attachment(&self, path: &str) {
        self.inner.note_pending_attachment(path);
    }

    fn take_pending_attachment(&self, path: &str) -> bool {
        self.inner.take_pending_attachment(path)
    }

    fn menu_generation(&self) -> Option<Signal<u64>> {
        self.inner.menu_generation()
    }

    fn claim_menu(&self) -> u64 {
        self.inner.claim_menu()
    }
}

/// Whether an embed names a fragment of a page (`![[id#heading]]`). Fragment
/// embeds stay read-only: editing them in place would silently edit the whole
/// page instead of the named section.
pub(crate) fn embed_has_fragment(embed: &EmbedRef) -> bool {
    matches!(embed, EmbedRef::Page(target) if target.fragment.is_some())
}

/// The cache key of an embed, shared by the decorator's resolver and the shell's prefetch.
pub(crate) fn embed_cache_key(embed: &EmbedRef) -> String {
    match embed {
        EmbedRef::Page(target) => match &target.id {
            Some(id) => format!("page:id:{id}"),
            None => format!(
                "page:title:{}",
                target.title.as_deref().unwrap_or(target.raw.as_str())
            ),
        },
        EmbedRef::Fence { spec, body } => match &spec.id {
            Some(id) => format!("snippet:{id}"),
            None => format!("snippet:{}:{:x}", spec.preset, hash_of(body)),
        },
        EmbedRef::Query { text } => format!("query:{text}"),
        EmbedRef::Interpreter { provider, args } => format!("interpreter:{provider}:{args}"),
    }
}

/// Identifies one embed occurrence inside an editor independently of its byte
/// offset: the ordinal among the editor's embed blocks plus the target key.
/// Editing above an embed keeps the occurrence, so its editor handles (focus,
/// selection, undo) survive the redecorate.
fn embed_occurrence(parent: &str, ordinal: usize, key: &str) -> String {
    format!("{parent}/{ordinal}:{key}")
}

/// The state a resolver can answer without a lookup: an authored `!` fence keeps
/// its body in the source. Query and interpreter embeds need evaluation or a
/// provider call, so the shell's prefetch cache resolves them instead.
pub(crate) fn intrinsic_embed_state(embed: &EmbedRef) -> Option<EmbedState> {
    match embed {
        EmbedRef::Fence { spec, body } if spec.id.is_none() => {
            let body = body.trim_end().to_owned();
            if body.trim().is_empty() {
                None
            } else {
                Some(EmbedState::Resolved(EmbedContent {
                    kind: "snippet".to_owned(),
                    language: spec.language.clone(),
                    body,
                    ..EmbedContent::default()
                }))
            }
        }
        _ => None,
    }
}

/// The embed blocks of a body, in source order. The shell's prefetch walks these
/// to find nested embeds without parsing the document itself.
pub(crate) fn embeds_in(body: &str) -> Vec<EmbedRef> {
    let Ok(document) = parse_document(body) else {
        return Vec::new();
    };
    document
        .blocks
        .iter()
        .filter_map(|block| match &block.kind {
            BlockKind::Embed(embed) => Some(embed_ref(embed)),
            _ => None,
        })
        .collect()
}

fn embed_ref(embed: &Embed) -> EmbedRef {
    match embed {
        Embed::Page(target) => EmbedRef::Page(target.clone()),
        Embed::Fence { spec, body, .. } => EmbedRef::Fence {
            spec: spec.clone(),
            body: body.clone(),
        },
        Embed::Query { text, .. } => EmbedRef::Query { text: text.clone() },
        Embed::Interpreter { provider, args } => EmbedRef::Interpreter {
            provider: provider.clone(),
            args: args.clone(),
        },
    }
}

fn embed_fallback_title(embed: &EmbedRef) -> String {
    match embed {
        EmbedRef::Page(target) => target
            .label
            .clone()
            .or_else(|| target.title.clone())
            .unwrap_or_else(|| target.raw.clone()),
        EmbedRef::Fence { spec, .. } => {
            if spec.preset.is_empty() {
                spec.language.clone()
            } else {
                spec.preset.clone()
            }
        }
        EmbedRef::Query { text } => text.clone(),
        EmbedRef::Interpreter { provider, .. } => provider.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn embed_block_widget(
    start: usize,
    embed: EmbedRef,
    state: EmbedState,
    depth: usize,
    source_text: String,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    editor: Option<EditorRef>,
    scroll: Option<NodeRef>,
) -> Widget {
    // An editable target keeps its widget across saves: its body comes from
    // the shared buffer, not from the resolved copy, so rebuilding would only
    // drop the editor's focus and selection. The cap's identity still takes
    // part in the key so a rename or a deletion rebuilds it.
    let editable = matches!(
        &state,
        EmbedState::Resolved(content)
            if !content.id.is_empty() && resolver.is_editable(&embed, &content.id, depth)
    );
    let state_key = match (&state, editable) {
        (EmbedState::Resolved(content), true) => format!(
            "{:?}:{:?}:{:?}:{:?}",
            content.id, content.title, content.kind, content.language
        ),
        (EmbedState::Resolved(content), false) if content.kind == "attachment" => {
            // Never format the original bytes into the widget key.
            let attachment = content.attachment.as_ref();
            format!(
                "attachment:{:?}:{:?}:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}",
                content.id,
                content.title,
                attachment.map_or("", |a| a.hash.as_str()),
                attachment.is_some_and(|a| a.bytes.is_some()),
                attachment.map_or("", |a| a.name.as_str()),
                attachment.map_or("", |a| a.media_type.as_str()),
                attachment.and_then(|a| a.width),
                attachment.and_then(|a| a.height),
                attachment.and_then(|a| a.failure.as_ref()),
            )
        }
        _ => format!("{state:?}"),
    };
    let key = hash_of(&format!("embed {start} {depth} {state_key} {source_text}"));
    let unlink = editor.map(|editor| EmbedUnlink {
        editor,
        start,
        source: source_text.clone(),
        page: matches!(embed, EmbedRef::Page(_)),
    });
    Widget::new(key, move || {
        embed_block_view(
            &embed,
            &state,
            depth,
            &source_text,
            resolver.clone(),
            path.clone(),
            parent_host,
            breakout,
            bracket_margin,
            unlink.clone(),
            scroll,
        )
    })
}

/// The single undoable edit that unlinks an embed block, matching the Android
/// rule: a page embed drops the leading `!` and keeps its link (target, label,
/// fragment and leading indentation stay); every other embed deletes its whole
/// line, including the line's newline. `None` when the block moved or no longer
/// matches the source, so a stale click changes nothing.
fn unlink_embed_range(body: &str, start: usize, source: &str, page: bool) -> Option<Range<usize>> {
    let end = start.checked_add(source.len())?;
    if end > body.len() || !body.is_char_boundary(start) || !body.is_char_boundary(end) {
        return None;
    }
    if body.get(start..end) != Some(source) {
        return None;
    }
    if page {
        let line_end = body[start..]
            .find('\n')
            .map_or(body.len(), |index| start + index);
        let line = &body[start..line_end];
        let bang = line.find('!')?;
        if !line[..bang].chars().all(|c| c == ' ' || c == '\t') {
            return None;
        }
        if !line[bang..].starts_with("![[") {
            return None;
        }
        Some(start + bang..start + bang + 1)
    } else {
        let (from, to) = embed_removal_range(body, start, source.len())?;
        Some(from..to)
    }
}

/// A captured embed occurrence that can be unlinked from its host editor.
#[derive(Clone)]
struct EmbedUnlink {
    editor: EditorRef,
    start: usize,
    source: String,
    page: bool,
}

impl EmbedUnlink {
    fn run(&self) {
        let Some(body) = self.editor.with(|editor| editor.text.clone()) else {
            return;
        };
        let Some(range) = unlink_embed_range(&body, self.start, &self.source, self.page) else {
            return;
        };
        self.editor.replace(range, "");
    }
}

/// One embed block: the cap, the body preview and the bottom closing line. The
/// cap holds every operation; collapsing leaves the cap alone.
#[allow(clippy::too_many_arguments)]
fn embed_block_view(
    embed: &EmbedRef,
    state: &EmbedState,
    depth: usize,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    if matches!(embed, EmbedRef::Interpreter { .. }) {
        return interpreter_block_view(embed, state, source_text, resolver, None, unlink);
    }
    match state {
        EmbedState::QueryInvalid => {
            return query_invalid_view(embed, source_text, resolver, unlink);
        }
        EmbedState::Collection(collection) => {
            return collection_block_view(
                embed,
                collection,
                depth,
                resolver,
                path,
                parent_host,
                bracket_margin,
                unlink,
                scroll,
            );
        }
        _ => {}
    }
    let EmbedState::Resolved(content) = state else {
        return unresolved_embed_view(embed, source_text, resolver, unlink);
    };
    let content = content.clone();
    if content.kind == "attachment" {
        return attachment_block_view(embed, &content, resolver, breakout, &path, scroll);
    }
    // A fragment embed is read-only like depth 3: the preview shows the page
    // but offers no in-place editor, and its nested embeds fall back to links.
    let depth = if embed_has_fragment(embed) {
        depth.max(3)
    } else {
        depth
    };
    // Resolved page embeds (including their nested occurrences) use the flat
    // Variant 1 layout: no background, no per-depth indent, left brackets.
    // Snippets, query embeds and Interpreter keep their boxed presentation.
    if matches!(embed, EmbedRef::Page(_)) && content.kind != "snippet" {
        return page_embed_block_view(
            embed,
            &content,
            depth,
            resolver,
            path,
            parent_host,
            bracket_margin,
            unlink,
            scroll,
        );
    }
    // Only wide attachments break out of the 800px column; tables, code,
    // embeds and Interpreter stay inside it like Elyx's editor column.
    let breakout = None;
    let collapsed = signal(false);
    let menu = signal(false);
    let focused = signal(false);
    let cap = embed_cap(
        embed,
        &content,
        depth,
        collapsed,
        menu,
        focused,
        resolver.clone(),
        path.clone(),
        parent_host,
        breakout,
        unlink,
    );
    let body_embed = embed.clone();
    let body_content = content.clone();
    let body_resolver = resolver.clone();
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            embed_body_view(
                &body_embed,
                body_content.clone(),
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                breakout,
                bracket_margin,
                focused,
                scroll,
            )
        }
    });
    breakout_root(div().flex().flex_col(), breakout)
        .child(cap)
        .child(body)
        .into_view()
}

#[allow(clippy::too_many_arguments)]
fn embed_cap(
    embed: &EmbedRef,
    content: &EmbedContent,
    depth: usize,
    collapsed: Signal<bool>,
    menu: Signal<bool>,
    focused: Signal<bool>,
    resolver: Rc<dyn EmbedResolver>,
    _path: String,
    _parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> Div {
    let (sans, mono) = super::fonts();
    let title = content.title.clone();
    let is_snippet = content.kind == "snippet";
    // A snippet shows its language/format whether it is transcluded with
    // `![[id]]` or authored as a `!` fence; a page shows none.
    let label = if is_snippet || matches!(embed, EmbedRef::Fence { .. }) {
        content.language.clone()
    } else {
        String::new()
    };
    // Depth 3 is read-only by design (D-34/D-56): only in-place editing at
    // depth 1–2 exists, so depth 3 keeps the quiet open-only cap. It still
    // folds like the shallower caps.
    let read_only = depth >= 3;
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let title_color = if read_only { TEXT_MUTED } else { TEXT };
    let toggle = div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.label("折りたたみ"))
        .on_click(move |event| {
            event.stop_propagation();
            collapsed.update(|value| *value = !*value);
        })
        .child(dyn_view(move || {
            let symbol = if collapsed.get() {
                icons::CHEVRON_RIGHT
            } else {
                icons::EXPAND_MORE
            };
            icon(symbol, 15.0_f32).text_color(TEXT_FAINT)
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer);
    if !title.is_empty() && !is_snippet {
        left = left.child(
            text(title.clone())
                .font_family(sans.as_str())
                .text_size(TYPE_EMBED_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(title_color)
                .max_w(480.0_f32)
                .select_text(),
        );
    }
    if !label.is_empty() {
        left = left.child(
            text(label)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(if is_snippet { TEXT_MUTED } else { TEXT_FAINT }),
        );
    }
    let mut actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .flex_none();
    let id = content.id.clone();
    if !id.is_empty() && !is_snippet {
        let open_resolver = resolver.clone();
        let open_id = id.clone();
        let open_title = title.clone();
        let open_kind = content.kind.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("ページで開く"))
                .on_click(move |event| {
                    event.stop_propagation();
                    open_resolver.open(&open_id, &open_title, &open_kind);
                })
                .child(icon(icons::OPEN_IN_NEW, 15.0_f32).text_color(TEXT_FAINT)),
        );
    }
    if is_snippet {
        let copy_body = content.body.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("コードをコピー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    set_clipboard(ClipboardKind::Clipboard, copy_body.clone());
                })
                .child(icon(icons::CONTENT_COPY, 14.0_f32).text_color(TEXT_MUTED)),
        );
    }
    // Depth 3 is read-only: it offers open only, no menu.
    if !read_only {
        let menu_toggle = menu_handle.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("メニュー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    menu_toggle.toggle();
                })
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(TEXT_FAINT)),
        );
    }
    let popup = {
        let menu_resolver = resolver.clone();
        let menu_handle = menu_handle.clone();
        let menu_id = id.clone();
        let menu_title = title.clone();
        let menu_kind = content.kind.clone();
        let menu_sans = sans.clone();
        let menu_unlink = unlink.clone();
        dyn_view(move || {
            if !menu_handle.is_open() {
                return div().absolute().into_view();
            }
            let mut items = breakout_popup_right(
                div()
                    .absolute()
                    .top(38.0_f32)
                    .z_index(30)
                    .flex()
                    .flex_col()
                    .p(4.0_f32)
                    .gap(2.0_f32)
                    .bg(ELEVATED)
                    .border(1.0_f32)
                    .border_color(HAIRLINE)
                    .rounded(RADIUS_CONTROL),
                breakout,
            );
            if !menu_id.is_empty() {
                let open_resolver = menu_resolver.clone();
                let open_menu = menu_handle.clone();
                let open_id = menu_id.clone();
                let open_title = menu_title.clone();
                let open_kind = menu_kind.clone();
                items = items.child(embed_menu_item(
                    "ページで開く",
                    &menu_sans,
                    move || {
                        open_menu.close();
                        open_resolver.open(&open_id, &open_title, &open_kind);
                    },
                ));
            }
            if let Some(unlink) = menu_unlink.clone() {
                let unlink_menu = menu_handle.clone();
                items = items.child(embed_menu_item("リンク解除", &menu_sans, move || {
                    unlink_menu.close();
                    unlink.run();
                }));
            }
            items.into_view()
        })
    };
    let horizontal = if is_snippet { 8.0_f32 } else { 6.0_f32 };
    let cap = div()
        .flex()
        .flex_row()
        .w_full()
        .h(if is_snippet { 30.0_f32 } else { 40.0_f32 })
        .items_center()
        .gap(6.0_f32)
        .bg(if is_snippet { CODE_BG } else { SURFACE_RAISED })
        .rounded_t(BLOCK_RADIUS)
        .relative()
        .dyn_style(move |mut style| {
            if focused.get() {
                style.background = Some(ACCENT_QUIET);
            }
            if collapsed.get() {
                style.radius_bottom_left = Some(BLOCK_RADIUS);
                style.radius_bottom_right = Some(BLOCK_RADIUS);
            }
            style
        });
    breakout_padding(cap, breakout, horizontal, horizontal)
        .child(toggle)
        .child(left)
        .child(div().flex_1())
        .child(actions)
        .child(popup)
}

fn embed_menu_item(label: &str, sans: &str, action: impl Fn() + 'static) -> Div {
    div()
        .min_h(HIT_TARGET)
        .px(10.0_f32)
        .py(6.0_f32)
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            action();
        })
        .child(
            text(label.to_owned())
                .font_family(sans)
                .text_size(TYPE_DETAIL)
                .text_color(TEXT),
        )
}

/// The largest width and height a picture can take when fitted into a box:
/// `contain`. With `allow_upscale` false a smaller original keeps its natural
/// size instead of stretching to the box.
pub(crate) fn contain_size(
    natural_width: f32,
    natural_height: f32,
    max_width: f32,
    max_height: f32,
    allow_upscale: bool,
) -> (f32, f32) {
    if natural_width <= 0.0 || natural_height <= 0.0 || max_width <= 0.0 || max_height <= 0.0 {
        return (0.0, 0.0);
    }
    let mut scale = (max_width / natural_width).min(max_height / natural_height);
    if !allow_upscale {
        scale = scale.min(1.0);
    }
    (natural_width * scale, natural_height * scale)
}

/// A restrained height limit for an inline image relative to the window.
/// Large pictures are viewed in the lightbox; the body keeps them compact so
/// one image does not push the surrounding prose off screen.
fn inline_image_max_height() -> f32 {
    let height = anti_webui::core::tree::with_doc(|document| {
        document.scale.to_logical(document.viewport.height as f32)
    });
    if height.is_finite() && height > 0.0 {
        (height * 0.5).clamp(180.0, 400.0)
    } else {
        400.0
    }
}

fn image_action_button(
    symbol: &'static icons::Symbol,
    label: &'static str,
    action: impl Fn() + 'static,
) -> Div {
    div()
        .size(28.0_f32)
        .rounded(RADIUS_ICON)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .bg(SCRIM_POPOVER)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            action();
        })
        .child(icon(symbol, 14.0_f32).text_color(TEXT_MUTED))
}

/// An attachment image is inline: no cap, no frame, no closing line. The
/// filename and actions are hidden until hover; a missing original shows the
/// filename and a quiet retry icon instead.
fn attachment_block_view(
    embed: &EmbedRef,
    content: &EmbedContent,
    resolver: Rc<dyn EmbedResolver>,
    breakout: Option<Signal<f32>>,
    path: &str,
    scroll: Option<NodeRef>,
) -> View {
    let (_sans, mono) = super::fonts();
    let attachment = content.attachment.clone().unwrap_or_default();
    let name = if attachment.name.is_empty() {
        content.title.clone()
    } else {
        attachment.name.clone()
    };
    let Some(bytes) = attachment.bytes.clone() else {
        resolver.note_pending_attachment(path);
        return pending_attachment_view(embed, &name, mono, resolver, attachment.failure.as_ref());
    };
    let just_replaced_pending = resolver.take_pending_attachment(path);
    let is_image = attachment.media_type.starts_with("image/");
    if !is_image {
        return div()
            .w_full()
            .h(120.0_f32)
            .flex()
            .items_center()
            .justify_center()
            .bg(SURFACE)
            .rounded(RADIUS_CONTROL)
            .child(
                text(name)
                    .font_family(mono.as_str())
                    .text_size(TYPE_CAPTION)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    let hovered = signal(false);
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let open_resolver = resolver.clone();
    let open_menu = menu_handle.clone();
    let open_name = name.clone();
    let open_bytes = bytes.clone();
    let open_width = attachment.width;
    let open_height = attachment.height;
    let media_type = attachment.media_type.clone();
    let natural = attachment
        .width
        .zip(attachment.height)
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map(|(width, height)| (width as f32, height as f32));
    let available_width = signal(0.0_f32);
    let max_height = inline_image_max_height();
    let fitted = move || -> (f32, f32) {
        match natural {
            Some((width, height)) => {
                let available = {
                    let current = available_width.get();
                    if current > 0.0 { current } else { 800.0 }
                };
                contain_size(width, height, available, max_height, false)
            }
            None => (0.0, 0.0),
        }
    };
    let mut picture = img(ImageSource::Bytes(bytes.clone()))
        .rounded(RADIUS_CONTROL)
        .cursor(CursorIcon::Pointer)
        .on_click(move |event| {
            event.stop_propagation();
            open_menu.close();
            open_resolver.open_attachment(&open_name, &open_bytes, open_width, open_height);
        });
    if natural.is_some() {
        picture = picture.dyn_style(move |mut style| {
            let (width, height) = fitted();
            if width > 0.0 && height > 0.0 {
                style.width = Some(Length::Px(width));
                style.height = Some(Length::Px(height));
            } else {
                style.width = Some(Length::Percent(100.0));
            }
            style.max_width = Some(Length::Percent(100.0));
            style.max_height = Some(Length::Px(max_height));
            style.object_fit = Some(ObjectFit::Contain);
            style
        });
    } else {
        picture = picture
            .w_full()
            .max_h(max_height)
            .object_fit(ObjectFit::Contain)
            .aspect_ratio({
                let (width, height) = attachment.width.zip(attachment.height).unwrap_or((4, 3));
                width as f32 / height.max(1) as f32
            });
    }
    let chip_name = name.clone();
    let chip = dyn_view(move || {
        if !hovered.get() {
            return div().into_view();
        }
        div()
            .absolute()
            .left(16.0_f32)
            .bottom(16.0_f32)
            .h(24.0_f32)
            .flex()
            .items_center()
            .justify_center()
            .px(8.0_f32)
            .rounded(RADIUS_ICON)
            .bg(SCRIM_POPOVER)
            .child(
                text(chip_name.clone())
                    .font_family(mono.as_str())
                    .text_size(TYPE_LABEL)
                    .text_color(TEXT_MUTED),
            )
            .into_view()
    });
    let action_resolver = resolver.clone();
    let action_name = name.clone();
    let action_bytes = bytes.clone();
    let action_media_type = media_type.clone();
    let action_menu = menu_handle.clone();
    let actions = dyn_view(move || {
        if !hovered.get() && !action_menu.is_open() {
            return div().into_view();
        }
        let copy_resolver = action_resolver.clone();
        let copy_name = action_name.clone();
        let copy_bytes = action_bytes.clone();
        let copy_media_type = action_media_type.clone();
        let save_resolver = action_resolver.clone();
        let save_name = action_name.clone();
        let save_bytes = action_bytes.clone();
        let open_resolver = action_resolver.clone();
        let open_name = action_name.clone();
        let open_bytes = action_bytes.clone();
        let open_media_type = action_media_type.clone();
        let copy_menu = action_menu.clone();
        let save_menu = action_menu.clone();
        let external_menu = action_menu.clone();
        div()
            .absolute()
            .right(12.0_f32)
            .top(12.0_f32)
            .flex()
            .flex_row()
            .gap(4.0_f32)
            .child(image_action_button(
                icons::CONTENT_COPY,
                "画像をコピー",
                move || {
                    copy_menu.close();
                    copy_resolver.copy_attachment(&copy_name, &copy_bytes, &copy_media_type);
                },
            ))
            .child(image_action_button(
                icons::DOWNLOAD,
                "名前を付けて保存",
                move || {
                    save_menu.close();
                    save_resolver.save_attachment(&save_name, &save_bytes);
                },
            ))
            .child(image_action_button(
                icons::OPEN_IN_NEW,
                "外部アプリで開く",
                move || {
                    external_menu.close();
                    open_resolver.open_attachment_external(
                        &open_name,
                        &open_bytes,
                        &open_media_type,
                    )
                },
            ))
            .into_view()
    });
    let context_menu = {
        let menu_resolver = resolver.clone();
        let menu_name = name.clone();
        let menu_bytes = bytes.clone();
        let menu_media_type = media_type.clone();
        let sans = crate::fonts().0.clone();
        let menu_handle = menu_handle.clone();
        dyn_view(move || {
            if !menu_handle.is_open() {
                return div().into_view();
            }
            div()
                .absolute()
                .right(8.0_f32)
                .top(46.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL)
                .child(embed_menu_item("画像をコピー", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let media_type = menu_media_type.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        resolver.copy_attachment(&name, &bytes, &media_type);
                    }
                }))
                .child(embed_menu_item("名前を付けて保存", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        resolver.save_attachment(&name, &bytes);
                    }
                }))
                .child(embed_menu_item("外部アプリで開く", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let media_type = menu_media_type.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        resolver.open_attachment_external(&name, &bytes, &media_type);
                    }
                }))
                .into_view()
        })
    };
    let mut inner = div()
        .relative()
        .flex_none()
        .dyn_style(move |mut style| {
            let (width, height) = fitted();
            if width > 0.0 && height > 0.0 {
                style.width = Some(Length::Px(width));
                style.height = Some(Length::Px(height));
            }
            style
        })
        .child(picture)
        .child(actions)
        .child(context_menu)
        .child(chip);
    if natural.is_none() {
        inner = inner.w_full();
    }
    let aux_menu = menu_handle.clone();
    let mut root = div()
        .on_resized(move |width, _| available_width.set_if_changed(width))
        .on_hover(move |value| hovered.set(value))
        .on_aux_click(move |event| {
            if matches!(event.button, Some(PointerButton::Secondary)) {
                event.stop_propagation();
                aux_menu.toggle();
            }
        })
        .child(inner);
    if just_replaced_pending && let Some(scroll) = scroll {
        let node = node_ref();
        let anchor_node = node;
        let corrected = std::rc::Rc::new(Cell::new(false));
        root = root.node_ref(node).on_resized(move |_, new_height| {
            if corrected.replace(true) {
                return;
            }
            let Some(top) = anchor_node.offset_in(scroll).map(|point| point.y) else {
                corrected.set(false);
                return;
            };
            let offset = scroll.scroll_offset();
            let delta = new_height - PENDING_ATTACHMENT_HEIGHT;
            if delta > 0.0 && top < offset.y {
                scroll.scroll_to(offset.x, offset.y + delta);
            }
        });
    }
    // An image wider than the 800px column breaks out into the free margin
    // (attachments.elyx) when the height cap still lets it fill that space.
    // When the height cap makes the fitted image narrower than the breakout
    // area, centering keeps it aligned with the 800px column instead of
    // pinning it to the breakout's left edge.
    let wide = attachment.width.is_some_and(|width| width > 800);
    if wide {
        breakout_root(root.flex().justify_center(), breakout).into_view()
    } else {
        root.w_full().into_view()
    }
}

/// Height of the compact pending attachment row. The resolved-image anchor
/// correction uses this to compute the height delta when the original arrives.
const PENDING_ATTACHMENT_HEIGHT: f32 = 48.0;

fn pending_attachment_view(
    embed: &EmbedRef,
    name: &str,
    mono: &str,
    resolver: Rc<dyn EmbedResolver>,
    failure: Option<&crate::source::AttachmentFailure>,
) -> View {
    let status = match failure {
        None => "同期待ち",
        Some(crate::source::AttachmentFailure::Missing(_)) => "見つかりません",
        Some(crate::source::AttachmentFailure::Unsupported(_)) => "未対応",
        Some(
            crate::source::AttachmentFailure::Unavailable(_)
            | crate::source::AttachmentFailure::Rejected(_),
        ) => "取得できません",
    };
    let retry_embed = embed.clone();
    let retry = div()
        .size(HIT_TARGET)
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("再読み込み"))
        .on_click(move |event| {
            event.stop_propagation();
            resolver.retry_attachment(&retry_embed);
        })
        .child(icon(icons::REFRESH, 15.0_f32).text_color(TEXT_MUTED));
    div()
        .w_full()
        .h(PENDING_ATTACHMENT_HEIGHT)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(12.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .min_w(0.0_f32)
                .child(icon(icons::PHOTO, 15.0_f32).text_color(TEXT_MUTED))
                .child(
                    text(name.to_owned())
                        .font_family(mono)
                        .text_size(TYPE_SMALL)
                        .text_color(TEXT_MUTED)
                        .max_w(560.0_f32),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(4.0_f32)
                .flex_none()
                .child(
                    text(status)
                        .font_family(crate::fonts().0.as_str())
                        .text_size(TYPE_CAPTION)
                        .text_color(TEXT_MUTED),
                )
                .child(retry),
        )
        .into_view()
}

/// A resolved page embed in Variant 1 revised form: no background, no
/// per-depth indent, and a left `[` bracket for every expanded level. Snippets,
/// query embeds, Interpreter, unresolved embeds and depth 4+ links keep their
/// existing presentation.
#[allow(clippy::too_many_arguments)]
fn page_embed_block_view(
    embed: &EmbedRef,
    content: &EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    let collapsed = signal(false);
    let menu = signal(false);
    let focused = signal(false);
    let direct_focus = signal(false);
    let read_only = depth >= 3 || embed_has_fragment(embed);
    let cap = page_embed_cap(
        content,
        collapsed,
        menu,
        resolver.clone(),
        unlink,
        read_only,
    );
    let body_embed = embed.clone();
    let body_content = content.clone();
    let body_resolver = resolver.clone();
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            page_embed_body_view(
                &body_embed,
                body_content.clone(),
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                bracket_margin,
                focused,
                direct_focus,
                scroll,
            )
        }
    });
    let bracket = div()
        .absolute()
        .top(0.0_f32)
        .bottom(0.0_f32)
        .w(EMBED_BRACKET_RETURN)
        .border_l(EMBED_BRACKET_WIDTH)
        .border_t(EMBED_BRACKET_WIDTH)
        .border_b(EMBED_BRACKET_WIDTH)
        .border_color(EMBED_BRACKET)
        .pointer_events_none()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            let offset = if narrow && depth == 1 {
                0.0
            } else {
                -(EMBED_BRACKET_GUTTER - EMBED_BRACKET_PITCH * depth.saturating_sub(1) as f32)
            };
            style.inset_left = Some(Length::Px(offset));
            style.display = Some(if collapsed.get() {
                Display::None
            } else {
                Display::Flex
            });
            style.border_color = Some(if direct_focus.get() {
                EMBED_BRACKET_FOCUS
            } else {
                EMBED_BRACKET
            });
            style
        });
    let wrapper = div()
        .w_full()
        .flex()
        .flex_col()
        .relative()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            if narrow && depth == 1 {
                style.padding_left = Some(EMBED_BRACKET_GUTTER);
            }
            style
        });
    wrapper.child(bracket).child(cap).child(body).into_view()
}

/// A resolved `!{{ query }}` collection in the same flat Variant 1 layout as
/// a page embed: no background, a left `[` bracket per depth, and one read-only
/// page preview per match in Content ID order. The query line itself stays
/// editable from the source when the caret enters it.
#[allow(clippy::too_many_arguments)]
fn collection_block_view(
    _embed: &EmbedRef,
    collection: &CollectionContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    let collapsed = signal(false);
    let menu = signal(false);
    let query_title = if collection.query.trim().is_empty() {
        "条件".to_owned()
    } else {
        collection.query.clone()
    };
    let cap_content = EmbedContent {
        title: query_title,
        kind: "query".to_owned(),
        ..EmbedContent::default()
    };
    let read_only = depth >= 3;
    let cap = page_embed_cap(
        &cap_content,
        collapsed,
        menu,
        resolver.clone(),
        unlink,
        read_only,
    );
    let body_collection = collection.clone();
    let body_resolver = resolver;
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            collection_body_view(
                &body_collection,
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                bracket_margin,
                scroll,
            )
        }
    });
    let bracket = div()
        .absolute()
        .top(0.0_f32)
        .bottom(0.0_f32)
        .w(EMBED_BRACKET_RETURN)
        .border_l(EMBED_BRACKET_WIDTH)
        .border_t(EMBED_BRACKET_WIDTH)
        .border_b(EMBED_BRACKET_WIDTH)
        .border_color(EMBED_BRACKET)
        .pointer_events_none()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            let offset = if narrow && depth == 1 {
                0.0
            } else {
                -(EMBED_BRACKET_GUTTER - EMBED_BRACKET_PITCH * depth.saturating_sub(1) as f32)
            };
            style.inset_left = Some(Length::Px(offset));
            style.display = Some(if collapsed.get() {
                Display::None
            } else {
                Display::Flex
            });
            style
        });
    let wrapper = div()
        .w_full()
        .flex()
        .flex_col()
        .relative()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            if narrow && depth == 1 {
                style.padding_left = Some(EMBED_BRACKET_GUTTER);
            }
            style
        });
    wrapper.child(bracket).child(cap).child(body).into_view()
}

#[allow(clippy::too_many_arguments)]
fn collection_body_view(
    collection: &CollectionContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    scroll: Option<NodeRef>,
) -> View {
    let sans = crate::fonts().0.clone();
    let mut column = div()
        .flex()
        .flex_col()
        .w_full()
        .pt(EMBED_BODY_PAD_TOP)
        .pb(EMBED_BODY_PAD_BOTTOM)
        .gap(EMBED_BODY_LINE_GAP);
    if collection.items.is_empty() {
        column = column.child(
            text("該当なし")
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        );
    }
    let item_depth = depth + 1;
    for (index, item) in collection.items.iter().enumerate() {
        if item.unreadable {
            column = column.child(collection_unreadable_view(item, sans.as_str()));
            continue;
        }
        let item_path = format!("{path}/item-{index}:{}", item.id);
        let content = EmbedContent {
            id: item.id.clone(),
            title: item.title.clone(),
            kind: item.kind.clone(),
            body: item.body.clone(),
            ..EmbedContent::default()
        };
        let item_embed = EmbedRef::Page(LinkTarget {
            raw: item.id.clone(),
            id: Some(item.id.clone()),
            title: Some(item.title.clone()),
            fragment: None,
            label: None,
        });
        let item_resolver: Rc<dyn EmbedResolver> = Rc::new(SeenResolver {
            inner: resolver.clone(),
            seen: BTreeSet::from([item.id.clone()]),
        });
        if item_depth >= 4 {
            column = column.child(embed_link_view(
                &item_embed,
                &EmbedState::Resolved(content),
                item_resolver,
            ));
        } else {
            column = column.child(page_embed_block_view(
                &item_embed,
                &content,
                item_depth,
                item_resolver,
                item_path,
                parent_host,
                bracket_margin,
                None,
                scroll,
            ));
        }
    }
    if collection.hidden > 0 {
        column = column.child(
            text(format!("他 {} 件", collection.hidden))
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        );
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

fn collection_unreadable_view(item: &CollectionItem, sans: &str) -> View {
    let title = if item.title.is_empty() {
        item.id.clone()
    } else {
        item.title.clone()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .py(2.0_f32)
        .child(icon(icons::LINK_OFF, 14.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED)
                .max_w(360.0_f32),
        )
        .child(
            text("読み込めません")
                .font_family(sans)
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        )
        .into_view()
}

fn page_embed_cap_left(
    title: &str,
    sans: &str,
    read_only: bool,
    collapsed: Signal<bool>,
    menu_handle: MenuHandle,
) -> Div {
    let toggle_menu = menu_handle;
    let toggle = div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.label("折りたたみ"))
        .on_click(move |event| {
            event.stop_propagation();
            toggle_menu.close();
            collapsed.update(|value| *value = !*value);
        })
        .child(dyn_view(move || {
            let symbol = if collapsed.get() {
                icons::CHEVRON_RIGHT
            } else {
                icons::EXPAND_MORE
            };
            let color = if read_only || collapsed.get() {
                TEXT_FAINT
            } else {
                TEXT_MUTED
            };
            icon(symbol, 15.0_f32).text_color(color)
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(EMBED_TITLE_GAP)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer)
        .child(toggle);
    if !title.is_empty() {
        left = left.child(
            text(title.to_owned())
                .font_family(sans)
                .text_size(TYPE_EMBED_TITLE)
                .line_height(LineHeight::Relative(LINE_TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if read_only { TEXT_MUTED } else { TEXT })
                .max_w(480.0_f32)
                .select_text(),
        );
    }
    left
}

fn page_embed_cap(
    content: &EmbedContent,
    collapsed: Signal<bool>,
    menu: Signal<bool>,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
    read_only: bool,
) -> Div {
    let sans = crate::fonts().0.clone();
    let title = content.title.clone();
    let id = content.id.clone();
    let kind = content.kind.clone();
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let left = page_embed_cap_left(
        title.as_str(),
        sans.as_str(),
        read_only,
        collapsed,
        menu_handle.clone(),
    );
    let mut actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .flex_none();
    if !id.is_empty() {
        let open_resolver = resolver.clone();
        let open_menu = menu_handle.clone();
        let open_id = id.clone();
        let open_title = title.clone();
        let open_kind = kind.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("ページで開く"))
                .on_click(move |event| {
                    event.stop_propagation();
                    open_menu.close();
                    open_resolver.open(&open_id, &open_title, &open_kind);
                })
                .child(icon(icons::OPEN_IN_NEW, 15.0_f32).text_color(TEXT_MUTED)),
        );
    }
    if !read_only {
        let menu_toggle = menu_handle.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("メニュー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    menu_toggle.toggle();
                })
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(TEXT_MUTED)),
        );
    }
    let popup = {
        let menu_resolver = resolver.clone();
        let menu_handle = menu_handle.clone();
        let menu_id = id.clone();
        let menu_title = title.clone();
        let menu_kind = kind.clone();
        let menu_sans = sans.clone();
        let menu_unlink = unlink.clone();
        dyn_view(move || {
            if read_only || !menu_handle.is_open() {
                return div().absolute().into_view();
            }
            let mut items = div()
                .absolute()
                .top(38.0_f32)
                .right(6.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL);
            if !menu_id.is_empty() {
                let open_resolver = menu_resolver.clone();
                let open_menu = menu_handle.clone();
                let open_id = menu_id.clone();
                let open_title = menu_title.clone();
                let open_kind = menu_kind.clone();
                items = items.child(embed_menu_item(
                    "ページで開く",
                    &menu_sans,
                    move || {
                        open_menu.close();
                        open_resolver.open(&open_id, &open_title, &open_kind);
                    },
                ));
            }
            if let Some(unlink) = menu_unlink.clone() {
                let unlink_menu = menu_handle.clone();
                items = items.child(embed_menu_item("リンク解除", &menu_sans, move || {
                    unlink_menu.close();
                    unlink.run();
                }));
            }
            items.into_view()
        })
    };
    let height = if read_only {
        EMBED_CAP_HEIGHT_READ_ONLY
    } else {
        EMBED_CAP_HEIGHT
    };
    div()
        .w_full()
        .h(height)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(6.0_f32)
        .relative()
        .child(left)
        .child(div().flex_1())
        .child(actions)
        .child(popup)
}

#[allow(clippy::too_many_arguments)]
fn page_embed_body_view(
    embed: &EmbedRef,
    content: EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    focused: Signal<bool>,
    direct_focus: Signal<bool>,
    scroll: Option<NodeRef>,
) -> View {
    let sans = crate::fonts().0.clone();
    if depth <= 2
        && !content.id.is_empty()
        && !embed_has_fragment(embed)
        && let Some(edit) = resolver.edit(embed, &content.id, depth, &path)
    {
        let EmbedEdit {
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            on_change,
            save_error,
            conflict,
            reload,
            resume,
            on_focus,
        } = edit;
        let error_sans = sans.clone();
        let editor_widget = editor_view(
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            content.id.as_str(),
            sans.as_str(),
            EditorOptions {
                base_depth: depth + 1,
                path,
                code: false,
                code_language: None,
                return_focus: Some(parent_host),
                caret_source_needs_focus: true,
                breakout: None,
                focus: Some(focused),
                direct_focus: Some(direct_focus),
                bracket_margin,
                body_size: Some(TYPE_EMBED_BODY),
                body_line_height: Some(LINE_EMBED_BODY),
                folded: None,
                on_focus,
                scroll,
                find_highlights: None,
                completion: None,
                link_context: None,
            },
        )
        .read_only(false)
        .on_change(move |text| on_change(text));
        let error_view = dyn_view(move || match save_error.get() {
            Some(message) => text(message)
                .font_family(error_sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER)
                .mt(6.0_f32)
                .into_view(),
            None => div().into_view(),
        });
        let conflict_view = dyn_view(move || match conflict.get() {
            Some(conflict) => embed_conflict_notice(&conflict, reload.clone(), resume.clone()),
            None => div().into_view(),
        });
        return div()
            .w_full()
            .flex()
            .flex_col()
            .pt(EMBED_BODY_PAD_TOP)
            .pb(EMBED_BODY_PAD_BOTTOM)
            .on_pointer_down(embed_editor_bottom_padding_handler(
                editor,
                EMBED_BODY_PAD_BOTTOM,
            ))
            .child(editor_widget)
            .child(conflict_view)
            .child(error_view)
            .into_view();
    }
    if content.body.trim().is_empty() {
        return div().into_view();
    }
    let body = content.body.clone();
    let titles = resolver.titles();
    let document = parse_document(&body).ok();
    let lines: Vec<String> = body.lines().map(str::to_owned).collect();
    let mut block_at: Vec<Option<usize>> = vec![None; lines.len()];
    if let Some(document) = &document {
        for (index, block) in document.blocks.iter().enumerate() {
            let first = block.start_line.saturating_sub(1);
            if first < lines.len() {
                block_at[first] = Some(index);
            }
        }
    }
    let mut column = div()
        .flex()
        .flex_col()
        .w_full()
        .pt(EMBED_BODY_PAD_TOP)
        .pb(EMBED_BODY_PAD_BOTTOM)
        .gap(EMBED_BODY_LINE_GAP);
    let mut line = 0usize;
    let mut embed_ordinal = 0usize;
    while line < lines.len() {
        if let Some(index) = block_at[line] {
            let block = &document.as_ref().expect("embed requires a document").blocks[index];
            if let BlockKind::Embed(embed) = &block.kind {
                let covered = (block.end_line - block.start_line + 1).min(lines.len() - line);
                let request = embed_ref(embed);
                let source_text = body[block.start..block.end]
                    .trim_end_matches('\n')
                    .to_owned();
                let nested_depth = depth + 1;
                let state = resolver.resolve(&request, nested_depth);
                let occurrence = embed_occurrence(&path, embed_ordinal, &embed_cache_key(&request));
                embed_ordinal += 1;
                let nested = if nested_depth >= 4 {
                    embed_link_view(&request, &state, resolver.clone())
                } else {
                    embed_block_view(
                        &request,
                        &state,
                        nested_depth,
                        &source_text,
                        resolver.clone(),
                        occurrence,
                        parent_host,
                        None,
                        bracket_margin,
                        None,
                        scroll,
                    )
                };
                column = column.child(nested);
                line += covered;
                continue;
            }
        }
        column = column.child(embed_body_inline_view(&lines[line], &titles));
        line += 1;
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

#[allow(clippy::too_many_arguments)]
fn embed_body_inline_view(line: &str, titles: &TitleSet) -> View {
    let sans = crate::fonts().0.clone();
    let title_guard = titles.borrow();
    let mut runs: Vec<Run> = Vec::new();
    for piece in inline_spans(line) {
        if matches!(piece.kind, InlineKind::Marker | InlineKind::Hidden) {
            continue;
        }
        let slice = &line[piece.start..piece.end];
        if slice.is_empty() {
            continue;
        }
        let mut style = Style::default();
        match piece.kind {
            InlineKind::Code => {
                style = style
                    .bg(INLINE_CODE_BG)
                    .text_color(INLINE_CODE_TEXT)
                    .text_size(TYPE_INLINE_CODE)
                    .px(1.5_f32);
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
        return text(line.to_owned())
            .font_family(sans.as_str())
            .text_size(TYPE_EMBED_BODY)
            .line_height(LineHeight::Relative(LINE_EMBED_BODY))
            .text_color(TEXT_MUTED)
            .select_text()
            .into_view();
    }
    rich_text(runs)
        .font_family(sans.as_str())
        .text_size(TYPE_EMBED_BODY)
        .line_height(LineHeight::Relative(LINE_EMBED_BODY))
        .text_color(TEXT_MUTED)
        .select_text()
        .into_view()
}

fn embed_editor_bottom_padding_handler(
    editor: EditorRef,
    height: f32,
) -> impl Fn(&PointerEvent) + 'static {
    move |event| {
        if event.button != Some(PointerButton::Primary) {
            return;
        }
        let bottom = window_scale().px(height);
        if event.local.y < (event.rect.height - bottom) as f32 {
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        event.prevent_drag();
        let end = editor.with(|data| data.text.len()).unwrap_or(0);
        editor.select(end, end);
        editor.focus();
    }
}

fn claim_pointer(_: &PointerEvent) {}

#[allow(clippy::too_many_arguments)]
fn embed_body_view(
    embed: &EmbedRef,
    content: EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    focused: Signal<bool>,
    scroll: Option<NodeRef>,
) -> View {
    let (sans, mono) = super::fonts();
    let is_snippet = content.kind == "snippet";
    let code = is_snippet || !content.language.trim().is_empty();
    if depth <= 2
        && !content.id.is_empty()
        && !embed_has_fragment(embed)
        && let Some(edit) = resolver.edit(embed, &content.id, depth, &path)
    {
        let EmbedEdit {
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            on_change,
            save_error,
            conflict,
            reload,
            resume,
            on_focus,
        } = edit;
        let error_sans = sans.clone();
        let mut editor_widget = editor_view(
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            content.id.as_str(),
            sans.as_str(),
            EditorOptions {
                base_depth: depth + 1,
                path,
                code,
                code_language: is_snippet.then(|| content.language.clone()),
                return_focus: Some(parent_host),
                caret_source_needs_focus: true,
                breakout: None,
                bracket_margin,
                focus: Some(focused),
                direct_focus: None,
                body_size: None,
                body_line_height: None,
                folded: None,
                on_focus,
                scroll,
                find_highlights: None,
                completion: None,
                link_context: None,
            },
        )
        .read_only(false)
        .on_change(move |text| on_change(text));
        if code {
            editor_widget = editor_widget.gutter(Gutter {
                style: Rc::new(
                    Style::default()
                        .font_family(mono.as_str())
                        .text_size(TYPE_CAPTION)
                        .line_height(LineHeight::Relative(LINE_CODE))
                        .text_color(TEXT_FAINT),
                ),
                current: None,
                digits: 1,
                padding: (0.0, 14.0),
            });
        }
        let error_view = dyn_view(move || match save_error.get() {
            Some(message) => text(message)
                .font_family(error_sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER)
                .mt(6.0_f32)
                .into_view(),
            None => div().into_view(),
        });
        let conflict_view = dyn_view(move || match conflict.get() {
            Some(conflict) => embed_conflict_notice(&conflict, reload.clone(), resume.clone()),
            None => div().into_view(),
        });
        let mut frame = div()
            .w_full()
            .bg(CODE_BG)
            .rounded_b(BLOCK_RADIUS)
            .pt(8.0_f32)
            .pb(12.0_f32)
            .on_pointer_down(embed_editor_bottom_padding_handler(editor, 12.0_f32));
        if !is_snippet {
            frame = frame.border_b(1.0_f32).border_color(HAIRLINE_STRONG);
        }
        return breakout_padding(frame, breakout, 16.0_f32, 16.0_f32)
            .child(editor_widget)
            .child(conflict_view)
            .child(error_view)
            .into_view();
    }
    if content.body.trim().is_empty() {
        return div().into_view();
    }
    let body = content.body.clone();
    let document = parse_document(&body).ok();
    let line_layout = code_lines_with_offsets(&body);
    let lines: Vec<String> = line_layout.iter().map(|(_, line)| line.clone()).collect();
    let line_offsets: Vec<usize> = line_layout.iter().map(|(offset, _)| *offset).collect();
    let digits = lines.len().max(1).to_string().len();
    let number_width = (digits as f32 * 7.5_f32).max(12.0_f32);
    let mut block_at: Vec<Option<usize>> = vec![None; lines.len()];
    if let Some(document) = &document {
        for (index, block) in document.blocks.iter().enumerate() {
            let first = block.start_line.saturating_sub(1);
            if first < lines.len() {
                block_at[first] = Some(index);
            }
        }
    }
    let mut frame = div()
        .flex()
        .flex_col()
        .w_full()
        .bg(CODE_BG)
        .rounded_b(BLOCK_RADIUS)
        .pt(8.0_f32)
        .pb(12.0_f32)
        .gap(3.0_f32);
    if !is_snippet {
        frame = frame.border_b(1.0_f32).border_color(HAIRLINE_STRONG);
    }
    let mut column = breakout_padding(frame, breakout, 16.0_f32, 16.0_f32);
    let mut line = 0usize;
    let mut embed_ordinal = 0usize;
    while line < lines.len() {
        if let Some(index) = block_at[line] {
            let block = &document.as_ref().expect("embed requires a document").blocks[index];
            if let BlockKind::Embed(embed) = &block.kind {
                let covered = (block.end_line - block.start_line + 1).min(lines.len() - line);
                let request = embed_ref(embed);
                let source_text = body[block.start..block.end]
                    .trim_end_matches('\n')
                    .to_owned();
                let nested_depth = depth + 1;
                let state = resolver.resolve(&request, nested_depth);
                let occurrence = embed_occurrence(&path, embed_ordinal, &embed_cache_key(&request));
                embed_ordinal += 1;
                let nested = if nested_depth >= 4 {
                    embed_link_view(&request, &state, resolver.clone())
                } else {
                    div()
                        .w_full()
                        .pl(10.0_f32)
                        .border_l(2.0_f32)
                        .border_color(HAIRLINE_STRONG)
                        .child(embed_block_view(
                            &request,
                            &state,
                            nested_depth,
                            &source_text,
                            resolver.clone(),
                            occurrence,
                            parent_host,
                            None,
                            bracket_margin,
                            None,
                            scroll,
                        ))
                        .into_view()
                };
                column = column.child(nested);
                line += covered;
                continue;
            }
        }
        if code {
            let line_view: View = if is_snippet {
                let language = content.language.clone();
                let code_body = body.clone();
                let mono_for_line = mono.clone();
                let line_text = lines[line].clone();
                let line_offset = line_offsets.get(line).copied().unwrap_or(0);
                dyn_view(move || {
                    let colors = syntax::highlight(&language, &code_body);
                    code_line_view(&line_text, line_offset, &colors, &mono_for_line)
                })
                .into_view()
            } else {
                text(lines[line].clone())
                    .font_family(mono.as_str())
                    .text_size(TYPE_DETAIL)
                    .line_height(LineHeight::Relative(LINE_CODE))
                    .text_color(TEXT_MUTED)
                    .select_text()
                    .into_view()
            };
            column = column.child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .gap(14.0_f32)
                    .child(
                        text((line + 1).to_string())
                            .font_family(mono.as_str())
                            .text_size(TYPE_CAPTION)
                            .line_height(LineHeight::Relative(LINE_CODE))
                            .text_color(TEXT_FAINT)
                            .text_align(TextAlign::Right)
                            .w(number_width),
                    )
                    .child(line_view),
            );
        } else {
            column = column.child(
                text(lines[line].clone())
                    .font_family(sans.as_str())
                    .text_size(TYPE_EMBED_BODY)
                    .line_height(LineHeight::Relative(LINE_EMBED))
                    .text_color(TEXT_MUTED)
                    .select_text(),
            );
        }
        line += 1;
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

/// The embed-local revision-conflict notice. It reuses the page notice's copy
/// and the same two explicit actions, without a danger color: the server
/// answered, so this is a conflict, not a failure.
fn embed_conflict_notice(conflict: &Conflict, reload: Rc<dyn Fn()>, resume: Rc<dyn Fn()>) -> View {
    let sans = crate::fonts().0.clone();
    let fields = conflict
        .fields
        .iter()
        .map(|field| field.label())
        .collect::<Vec<_>>()
        .join("・");
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(8.0_f32)
        .mt(6.0_f32)
        .px(8.0_f32)
        .py(4.0_f32)
        .rounded(RADIUS_ICON)
        .bg(SURFACE)
        .child(
            text("別の端末で更新されました（解決はノードアプリ）")
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    if !fields.is_empty() {
        row = row.child(
            text(format!("競合: {fields}"))
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    }
    row.child(embed_conflict_action("読み直す", move || reload()))
        .child(embed_conflict_action(
            "この端末の下書きで上書き",
            move || resume(),
        ))
        .into_view()
}

fn embed_conflict_action(label: &str, click: impl Fn() + 'static) -> Div {
    let sans = crate::fonts().0.clone();
    div()
        .h(28.0_f32)
        .px(8.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |_| click())
        .child(
            text(label.to_owned())
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        )
}

/// The depth fallback: a normal link, with a quiet icon showing it came from an embed.
fn embed_link_view(embed: &EmbedRef, state: &EmbedState, resolver: Rc<dyn EmbedResolver>) -> View {
    if let EmbedRef::Query { .. } = embed {
        // A query has no single target page to open: at the depth limit it
        // shows a quiet non-clickable state instead of a link.
        let sans = crate::fonts().0.as_str();
        return div()
            .flex()
            .flex_row()
            .items_center()
            .gap(6.0_f32)
            .py(2.0_f32)
            .child(icon(icons::LINK_OFF, 12.0_f32).text_color(TEXT_FAINT))
            .child(
                text("深すぎる")
                    .font_family(sans)
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    if let EmbedRef::Interpreter { provider, args } = embed {
        // An Interpreter has no target page to open, so its depth-4 fallback is
        // plain non-clickable text instead of a link.
        let sans = crate::fonts().0.as_str();
        let args = args.trim();
        let label = if args.is_empty() {
            provider.clone()
        } else {
            format!("{provider}({args})")
        };
        return div()
            .flex()
            .flex_row()
            .items_center()
            .gap(6.0_f32)
            .py(2.0_f32)
            .child(icon(icons::LINK_OFF, 12.0_f32).text_color(TEXT_FAINT))
            .child(
                text(label)
                    .font_family(sans)
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    let sans = crate::fonts().0.as_str();
    let (title, id, kind) = match state {
        EmbedState::Resolved(content) => {
            let title = if content.title.is_empty() {
                embed_fallback_title(embed)
            } else {
                content.title.clone()
            };
            (title, content.id.clone(), content.kind.clone())
        }
        EmbedState::Collection(collection) => {
            (collection.query.clone(), String::new(), "query".to_owned())
        }
        EmbedState::QueryInvalid => (embed_fallback_title(embed), String::new(), String::new()),
        _ => (embed_fallback_title(embed), String::new(), String::new()),
    };
    let open_title = title.clone();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .py(2.0_f32)
        .cursor(if id.is_empty() {
            CursorIcon::Default
        } else {
            CursorIcon::Pointer
        })
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            if !id.is_empty() {
                resolver.open(&id, &open_title, &kind);
            }
        })
        .child(icon(icons::LINK, 12.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(ACCENT)
                .underline(),
        )
        .into_view()
}

/// An unresolved target: one quiet 36px row, without a cap or a warning color.
/// Only the muted unlink icon, the target name and the menu are shown.
fn unresolved_embed_view(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
) -> View {
    quiet_embed_row(embed, source_text, resolver, None, unlink)
}

/// A `!{{ query }}` whose condition cannot be parsed. The source stays
/// editable (put the caret on its line); the row only says why nothing is
/// expanded.
fn query_invalid_view(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
) -> View {
    quiet_embed_row(embed, source_text, resolver, Some("条件が不正です"), unlink)
}

fn quiet_embed_row(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    message: Option<&str>,
    unlink: Option<EmbedUnlink>,
) -> View {
    let sans = crate::fonts().0.as_str();
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver);
    let title = embed_fallback_title(embed);
    let copy_text = source_text.to_owned();
    let menu_unlink = unlink.clone();
    let popup_menu = menu_handle.clone();
    let popup = div()
        .absolute()
        .right(4.0_f32)
        .top(36.0_f32)
        .z_index(30)
        .child(dyn_view(move || {
            if !popup_menu.is_open() {
                return div().into_view();
            }
            let copy = copy_text.clone();
            let copy_menu = popup_menu.clone();
            let mut items = div()
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL)
                .child(embed_menu_item("参照をコピー", sans, move || {
                    copy_menu.close();
                    set_clipboard(ClipboardKind::Clipboard, copy.clone());
                }));
            if let Some(unlink) = menu_unlink.clone() {
                let unlink_menu = popup_menu.clone();
                items = items.child(embed_menu_item("リンク解除", sans, move || {
                    unlink_menu.close();
                    unlink.run();
                }));
            }
            items.into_view()
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer)
        .child(icon(icons::LINK_OFF, 14.0_f32).text_color(TEXT_FAINT));
    if !title.is_empty() {
        left = left.child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED)
                .max_w(560.0_f32)
                .select_text(),
        );
    }
    if let Some(message) = message {
        left = left.child(
            text(message.to_owned())
                .font_family(sans)
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        );
    }
    let more_menu = menu_handle.clone();
    div()
        .w_full()
        .h(36.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .pl(12.0_f32)
        .pr(8.0_f32)
        .bg(SURFACE)
        .rounded(RADIUS_CONTROL)
        .relative()
        .child(left)
        .child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("メニュー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    more_menu.toggle();
                })
                .child(icon(icons::MORE_HORIZ, 14.0_f32).text_color(TEXT_FAINT)),
        )
        .child(popup)
        .into_view()
}

/// The Interpreter frame: the same quiet cap and closing line as an embed,
/// with the provider name and kind on the left and rerun/menu on the right.
/// Its body is the provider's `display` text (no markdown formatting is
/// applied in this proof surface).
fn interpreter_block_view(
    embed: &EmbedRef,
    state: &EmbedState,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> View {
    let EmbedRef::Interpreter { provider, .. } = embed else {
        return unresolved_embed_view(embed, source_text, resolver, unlink);
    };
    match state {
        EmbedState::Resolved(content) => {
            let has_body = !content.body.trim().is_empty()
                || !content.displays.is_empty()
                || !content.data_text.trim().is_empty();
            let collapsed = signal(false);
            let fold = has_body.then_some(collapsed);
            let cap = interpreter_cap(
                embed,
                provider,
                source_text,
                resolver.clone(),
                content.partial,
                content.watermark.as_deref(),
                fold,
                breakout,
                unlink,
            );
            let mut column = div().flex().flex_col().child(cap);
            if has_body {
                let body_content = content.clone();
                let titles = resolver.titles();
                column = column.child(dyn_view(move || {
                    if collapsed.get() {
                        div().into_view()
                    } else {
                        interpreter_body_view(&body_content, &titles, breakout)
                    }
                }));
            }
            breakout_root(column, breakout).into_view()
        }
        EmbedState::InterpreterUnavailable => {
            interpreter_line_view(embed, provider, icons::LINK_OFF, "未接続", None, resolver)
        }
        EmbedState::InterpreterMismatch { .. } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            "定義が更新されました",
            Some("再実行してください".to_owned()),
            resolver,
        ),
        EmbedState::InterpreterCancelled => interpreter_line_view(
            embed,
            provider,
            icons::CLOSE,
            "キャンセルしました",
            None,
            resolver,
        ),
        EmbedState::InterpreterRunning { invocation_id } => {
            interpreter_running_view(embed, provider, invocation_id, resolver)
        }
        EmbedState::InterpreterError {
            code,
            contract_code,
            message,
        } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            interpreter_error_heading(*code, contract_code),
            Some(interpreter_error_detail(*code, contract_code, message)),
            resolver,
        ),
        EmbedState::Unresolved => interpreter_unresolved_view(provider),
        EmbedState::Collection(_) | EmbedState::QueryInvalid => {
            unresolved_embed_view(embed, source_text, resolver, unlink)
        }
    }
}

/// Splits a registered provider name into its provider part and kind for the
/// cap (for example `wiki/backlinks` shows `wiki` and `backlinks`, matching
/// the mockup's two labels). A name without `/` shows only itself.
fn interpreter_labels(provider: &str) -> (String, String) {
    match provider.rsplit_once('/') {
        Some((name, kind)) if !name.is_empty() && !kind.is_empty() => {
            (name.to_owned(), kind.to_owned())
        }
        _ => (provider.to_owned(), String::new()),
    }
}

/// The quiet inline error detail: the server's code (when it sent one) and
/// its short message. The full error is already logged to stderr.
fn interpreter_error_heading(code: Option<i64>, contract_code: &str) -> &'static str {
    match contract_code {
        "interpreter_mismatch" => "定義が更新されました",
        "interpreter_buffer_exhausted" => "応答を処理できません",
        "interpreter_invalid_response" => "応答を解釈できません",
        "interpreter_capacity" => "混雑しています",
        "interpreter_timeout" => "時間切れ",
        "interpreter_input_too_large" => "入力が大きすぎます",
        "interpreter_unavailable" => "未接続",
        "forbidden" => "権限がありません",
        "not_found" => "見つかりません",
        _ => match code {
            Some(403) => "権限がありません",
            Some(404) => "見つかりません",
            Some(413) => "入力が大きすぎます",
            Some(429) => "混雑しています",
            Some(503) => "未接続",
            Some(504) => "時間切れ",
            _ => "実行できませんでした",
        },
    }
}

fn interpreter_error_detail(code: Option<i64>, contract_code: &str, message: &str) -> String {
    let message = short_interpreter_error(message);
    let label = if !contract_code.is_empty() && contract_code != "interpreter_error" {
        Some(contract_code.to_owned())
    } else {
        code.map(|code| code.to_string())
    };
    match label {
        Some(label) => format!("{label} {message}"),
        None => message,
    }
}

fn short_interpreter_error(message: &str) -> String {
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        return "実行できませんでした".to_owned();
    }
    let mut short: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        short.push('…');
    }
    short
}

fn interpreter_icon_action(
    symbol: &'static icons::Symbol,
    label: &'static str,
    color: Color,
    click: impl Fn() + 'static,
) -> Div {
    div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(icon(symbol, 15.0_f32).text_color(color))
}

#[allow(clippy::too_many_arguments)]
fn interpreter_cap(
    embed: &EmbedRef,
    provider: &str,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    partial: bool,
    watermark: Option<&str>,
    collapsed: Option<Signal<bool>>,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> Div {
    let (sans, mono) = super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let collapse_menu = menu_handle.clone();
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer);
    if let Some(collapsed) = collapsed {
        left = left.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("折りたたみ"))
                .on_click(move |event| {
                    event.stop_propagation();
                    collapse_menu.close();
                    collapsed.update(|value| *value = !*value);
                })
                .child(dyn_view(move || {
                    let symbol = if collapsed.get() {
                        icons::CHEVRON_RIGHT
                    } else {
                        icons::EXPAND_MORE
                    };
                    icon(symbol, 15.0_f32).text_color(TEXT_FAINT)
                })),
        );
    }
    left = left.child(
        text(title)
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .max_w(480.0_f32)
            .select_text(),
    );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT),
        );
    }
    if partial {
        left = left.child(
            text("一部")
                .font_family(sans.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_MUTED),
        );
    }
    if let Some(watermark) = watermark.filter(|watermark| !watermark.is_empty()) {
        let shown: String = watermark.chars().take(120).collect();
        left = left.child(
            text(shown)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .max_w(240.0_f32)
                .select_text(),
        );
    }
    let rerun_embed = embed.clone();
    let rerun_resolver = resolver.clone();
    let rerun_menu = menu_handle.clone();
    let refresh = interpreter_icon_action(icons::REFRESH, "再実行", TEXT_MUTED, move || {
        rerun_menu.close();
        rerun_resolver.rerun(&rerun_embed);
    });
    let more_menu = menu_handle.clone();
    let more = interpreter_icon_action(icons::MORE_HORIZ, "メニュー", TEXT_MUTED, move || {
        more_menu.toggle();
    });
    let copy_text = source_text.to_owned();
    let menu_unlink = unlink.clone();
    let popup_menu = menu_handle.clone();
    let popup = dyn_view(move || {
        if !popup_menu.is_open() {
            return div().absolute().into_view();
        }
        let copy = copy_text.clone();
        let copy_menu = popup_menu.clone();
        let mut items = breakout_popup_right(
            div()
                .absolute()
                .top(38.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL),
            breakout,
        )
        .child(embed_menu_item(
            "参照をコピー",
            sans.as_str(),
            move || {
                copy_menu.close();
                set_clipboard(ClipboardKind::Clipboard, copy.clone());
            },
        ));
        if let Some(unlink) = menu_unlink.clone() {
            let unlink_menu = popup_menu.clone();
            items = items.child(embed_menu_item(
                "リンク解除",
                sans.as_str(),
                move || {
                    unlink_menu.close();
                    unlink.run();
                },
            ));
        }
        items.into_view()
    });
    breakout_padding(
        div()
            .flex()
            .flex_row()
            .w_full()
            .h(36.0_f32)
            .items_center()
            .gap(8.0_f32)
            .bg(SURFACE_RAISED)
            .rounded_t(BLOCK_RADIUS)
            .relative()
            .dyn_style(move |mut style| {
                if collapsed.is_some_and(|signal| signal.get()) {
                    style.radius_bottom_left = Some(BLOCK_RADIUS);
                    style.radius_bottom_right = Some(BLOCK_RADIUS);
                }
                style
            }),
        breakout,
        16.0_f32,
        6.0_f32,
    )
    .child(left)
    .child(div().flex_1())
    .child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(2.0_f32)
            .flex_none()
            .child(refresh)
            .child(more),
    )
    .child(popup)
}

/// The quiet row shown while an Interpreter call is still running. The cancel
/// control sends `interpreter-cancel` from another connection; the result then
/// arrives as a normal cancellation state.
fn interpreter_running_view(
    _embed: &EmbedRef,
    provider: &str,
    invocation_id: &str,
    resolver: Rc<dyn EmbedResolver>,
) -> View {
    let (sans, mono) = super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let cancel_id = invocation_id.to_owned();
    let cancel = interpreter_icon_action(icons::CLOSE, "キャンセル", TEXT_FAINT, move || {
        resolver.cancel(&cancel_id);
    });
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(icons::SCHEDULE, 15.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT_MUTED)
                .flex_none(),
        );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .flex_none(),
        );
    }
    left = left.child(
        text("実行中")
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .flex_none(),
    );
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h(40.0_f32)
        .pl(16.0_f32)
        .pr(6.0_f32)
        .py(4.0_f32)
        .items_center()
        .gap(8.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(left)
        .child(cancel)
        .into_view()
}

/// One quiet line for an Interpreter error or unavailable provider. Only the
/// rerun icon is offered; no danger color and no menu.
fn interpreter_line_view(
    embed: &EmbedRef,
    provider: &str,
    symbol: &'static icons::Symbol,
    heading: &str,
    detail: Option<String>,
    resolver: Rc<dyn EmbedResolver>,
) -> View {
    let (sans, mono) = super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let rerun_embed = embed.clone();
    let refresh = interpreter_icon_action(icons::REFRESH, "再実行", TEXT_FAINT, move || {
        resolver.rerun(&rerun_embed);
    });
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(symbol, 15.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT_MUTED)
                .flex_none(),
        );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .flex_none(),
        );
    }
    left = left.child(
        text(heading.to_owned())
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .flex_none(),
    );
    if let Some(detail) = detail {
        left = left.child(
            text(detail)
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED)
                .max_w(420.0_f32),
        );
    }
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h(40.0_f32)
        .pl(16.0_f32)
        .pr(6.0_f32)
        .py(4.0_f32)
        .items_center()
        .gap(8.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(left)
        .child(refresh)
        .into_view()
}

/// The Interpreter target is not resolved yet (or is beyond the depth limit):
/// a quiet placeholder with no menu and no action.
fn interpreter_unresolved_view(provider: &str) -> View {
    let (sans, mono) = super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(icons::LINK_OFF, 15.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT_MUTED)
                .flex_none(),
        );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .flex_none(),
        );
    }
    left = left.child(
        text("参照不可")
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .flex_none(),
    );
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h(40.0_f32)
        .pl(16.0_f32)
        .pr(6.0_f32)
        .py(4.0_f32)
        .items_center()
        .gap(8.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(left)
        .into_view()
}

/// Above this line count, interpreter prose is drawn as one block text node
/// instead of one child widget per line.
const MAX_INTERPRETER_RENDERED_LINES: usize = 200;

fn interpreter_line_count(body: &str) -> usize {
    body.split('\n').count()
}

fn push_interpreter_plain_text(mut column: Div, body: &str, font: &str, size: f32) -> Div {
    if interpreter_line_count(body) > MAX_INTERPRETER_RENDERED_LINES {
        return column.child(
            text(body.to_owned())
                .font_family(font)
                .text_size(size)
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
    }
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        let shown = if line.is_empty() { " " } else { line };
        column = column.child(
            text(shown.to_owned())
                .font_family(font)
                .text_size(size)
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
    }
    column
}

fn push_interpreter_markdown(mut column: Div, body: &str, titles: &TitleSet) -> Div {
    if interpreter_line_count(body) > MAX_INTERPRETER_RENDERED_LINES {
        let (sans, _) = super::fonts();
        return push_interpreter_plain_text(column, body, sans.as_str(), 14.0_f32);
    }
    let (sans, _) = super::fonts();
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            column = column.child(div().h(6.0_f32));
        } else if let Some(heading) = markdown_heading(line) {
            column = column.child(
                text(heading.to_owned())
                    .font_family(sans.as_str())
                    .text_size(TYPE_SMALL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT_MUTED)
                    .select_text(),
            );
        } else {
            column = column.child(embed_body_inline_view(line, titles));
        }
    }
    column
}

/// The text of an ATX Markdown heading line (`## Title`), if the line is one.
fn markdown_heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some(rest.trim_end())
}

/// Render the Interpreter result in `displays[]` order. `text/plain` stays
/// monospace, `text/markdown` uses the safe inline preview renderer, raster
/// images become inline pictures with their `alt` label, and anything invalid
/// falls back to a quiet row. An empty `displays` falls back to the pretty
/// `data` JSON (or the legacy `body` + `language` pair).
fn interpreter_body_view(
    content: &EmbedContent,
    titles: &TitleSet,
    breakout: Option<Signal<f32>>,
) -> View {
    let (sans, mono) = super::fonts();
    let mut column = breakout_padding(
        div()
            .flex()
            .flex_col()
            .w_full()
            .bg(SURFACE)
            .rounded_b(BLOCK_RADIUS)
            .border_b(1.0_f32)
            .border_color(HAIRLINE_STRONG)
            .pt(10.0_f32)
            .pb(12.0_f32)
            .gap(3.0_f32),
        breakout,
        16.0_f32,
        16.0_f32,
    );
    if content.displays.is_empty() && !content.body.is_empty() {
        let media_type = content.language.trim();
        match media_type {
            "text/markdown" => {
                column = push_interpreter_markdown(column, &content.body, titles);
            }
            "" | "text/plain" | "application/json" => {
                column =
                    push_interpreter_plain_text(column, &content.body, mono.as_str(), 12.5_f32);
            }
            other => {
                column = column.child(
                    text(other.to_owned())
                        .font_family(mono.as_str())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_FAINT),
                );
                column =
                    push_interpreter_plain_text(column, &content.body, sans.as_str(), 14.0_f32);
            }
        }
    } else if content.displays.is_empty() {
        let data = if content.data_text.trim().is_empty() {
            "null".to_owned()
        } else {
            content.data_text.clone()
        };
        column = push_interpreter_plain_text(column, &data, mono.as_str(), 12.5_f32);
    } else {
        for display in &content.displays {
            match display {
                InterpreterDisplay::Text { media_type, text } => {
                    if media_type == "text/markdown" {
                        column = push_interpreter_markdown(column, text, titles);
                    } else {
                        column = push_interpreter_plain_text(column, text, mono.as_str(), 12.5_f32);
                    }
                }
                InterpreterDisplay::Image { bytes, alt, .. } => {
                    let max_height = inline_image_max_height().min(360.0_f32);
                    let label = alt
                        .clone()
                        .filter(|alt| !alt.trim().is_empty())
                        .unwrap_or_else(|| "画像".to_owned());
                    column = column.child(
                        img(ImageSource::Bytes(bytes.clone()))
                            .max_w(Length::Percent(100.0))
                            .max_h(max_height)
                            .object_fit(ObjectFit::Contain)
                            .access(move |access| access.label(label.clone())),
                    );
                }
                InterpreterDisplay::Fallback {
                    media_type,
                    text: body,
                } => {
                    if !media_type.is_empty() {
                        column = column.child(
                            text(media_type.clone())
                                .font_family(mono.as_str())
                                .text_size(TYPE_LABEL)
                                .text_color(TEXT_FAINT),
                        );
                    }
                    column = push_interpreter_plain_text(column, body, sans.as_str(), 14.0_f32);
                }
            }
        }
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

const TABLE_COL_MIN: f32 = 120.0;
const TABLE_COL_MAX: f32 = 320.0;
const TABLE_CELL_PAD_X: f32 = 24.0;
const TABLE_CELL_LINE: f32 = 1.5;
const TABLE_SOURCE_LINE: f32 = 1.65;
pub(crate) const TABLE_SCROLLBAR_HEIGHT: f32 = 4.0;
pub(crate) const TABLE_SCROLLBAR_HIT_HEIGHT: f32 = 12.0;
const TABLE_SCROLLBAR_MARGIN: f32 = 2.0;
const TABLE_TOOLBAR_HEIGHT: f32 = 32.0;
const TABLE_TOOLBAR_GAP: f32 = 6.0;

#[derive(Clone, Copy)]
enum TableToolIcon {
    RowAdd,
    RowDelete,
    ColumnAdd,
    ColumnDelete,
    Source,
}

/// The row/column tool icons match the SVGs in `mockups/folio-desktop/assets/icons`:
/// rows are horizontal bands and columns are vertical bands, with the same
/// plus/minus arm in each orientation.
fn table_tool_icon_paths(icon: TableToolIcon) -> &'static [&'static str] {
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
struct TableUiState {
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

fn owned_value<T>(owner: Option<Owner>, f: impl FnOnce() -> T) -> T {
    match owner {
        Some(owner) => owner.with(f),
        None => f(),
    }
}

impl TableUiState {
    fn new(owner: Option<Owner>) -> Self {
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
struct TableContext {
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
fn auto_enter_table_source(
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

fn focused_edit_in_preedit() -> bool {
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
fn focused_editor_in_preedit() -> bool {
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
fn text_selection_active(editor: EditorRef) -> bool {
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
fn focused_edit_caret_on_last_line() -> bool {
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
fn focused_edit_caret_on_first_line() -> bool {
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
fn focused_edit_caret_at_start() -> bool {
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
fn focused_edit_caret_collapsed() -> bool {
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
fn focused_edit_caret_at_end() -> bool {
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

fn table_columns(table: &TableBlock) -> usize {
    table
        .rows
        .iter()
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(0)
        .max(1)
}

/// The same row and column, clamped to the cells a malformed row actually has.
fn clamped_table_cell(table: &TableBlock, row: usize, col: usize) -> Option<TableCellPos> {
    let row_cells = table.rows.get(row)?.cells.len();
    if row_cells == 0 {
        return None;
    }
    Some(TableCellPos {
        row,
        col: col.min(row_cells - 1),
    })
}

fn table_entry_target_line(start_line: usize, end_line: usize, up: bool) -> usize {
    if up { end_line - 1 } else { start_line - 1 }
}

/// Enter the table immediately above (`up`) or below the body caret via an
/// unmodified vertical arrow. Only a collapsed caret on the visual edge next
/// to the table takes the move.
fn enter_table_from_body(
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

fn caret_at_line_start(text: &str, caret: usize) -> bool {
    caret == 0 || text.as_bytes().get(caret - 1) == Some(&b'\n')
}

fn caret_at_line_end(text: &str, caret: usize) -> bool {
    caret == text.len() || text.as_bytes().get(caret) == Some(&b'\n')
}

/// Enter the table next to the caret with an unmodified horizontal arrow.
///
/// `left` means ArrowLeft at the start of the line after a table, which lands
/// at the end of the table's last cell. Otherwise ArrowRight at the end of the
/// line before a table lands at the start of the header's first cell. Only a
/// collapsed caret on the exact byte edge takes the move.
fn enter_table_horizontally(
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

fn table_column_widths(table: &TableBlock, available: f32, sans: &str) -> Vec<f32> {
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

fn table_cell_display_text(text: &str) -> String {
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

fn table_cell_rich(cell_text: &str, header: bool, titles: &TitleSet) -> View {
    let (sans, _) = super::fonts();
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

fn table_tool_button(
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
    let (sans, _) = super::fonts();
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

fn table_toolbar_row(ctx: &TableContext, columns: usize) -> View {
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

fn table_source_view(ctx: &TableContext) -> View {
    let (_, mono) = super::fonts();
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

fn table_frame_view(ctx: &TableContext, table: &TableBlock) -> View {
    let (sans, _) = super::fonts();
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
fn table_max_scroll(inner_width: f32, content_width: f32) -> f32 {
    (content_width - inner_width).max(0.0)
}

/// Scrolls the table viewport horizontally by a logical delta, carrying the
/// sub-pixel part between events so small touchpad deltas accumulate instead
/// of being rounded away one by one.
fn table_scroll_by(viewport: NodeRef, rest: &Cell<f32>, dx: f32) {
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
fn sync_table_metrics(state: &TableUiState) {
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

fn table_thumb_width(track_width: f32, inner_width: f32, content_width: f32) -> f32 {
    if track_width <= 0.0 || inner_width <= 0.0 || content_width <= 0.0 {
        return 0.0;
    }
    (track_width * inner_width / content_width)
        .max(24.0_f32.min(track_width))
        .min(track_width)
}

fn table_thumb_fraction(track_width: f32, inner_width: f32, content_width: f32) -> f32 {
    if track_width <= 0.0 {
        return 1.0;
    }
    (table_thumb_width(track_width, inner_width, content_width) / track_width).clamp(0.0, 1.0)
}

fn table_scroll_for_left(left: f32, thumb: f32, max_scroll: f32) -> f32 {
    let travel = (1.0 - thumb).max(0.0);
    if travel <= 0.0 || max_scroll <= 0.0 {
        return 0.0;
    }
    (left.clamp(0.0, travel) / travel * max_scroll).clamp(0.0, max_scroll)
}

fn table_scrollbar_view(ctx: &TableContext) -> View {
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
fn table_widget(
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
fn cell_field(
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
    let (sans, _) = super::fonts();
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

#[cfg(test)]
mod tests {
    use super::*;
    use anti_webui::core::Ui;
    use anti_webui::core::event::*;
    use anti_webui::core::geometry::{PointF, RectI, Scale, SizeI};
    use anti_webui::core::tree::{NodeId, NodeKind, with_doc};

    fn mount(proof: Proof) -> Ui {
        mount_at_scale(proof, Scale(100))
    }

    fn mount_at_scale(proof: Proof, scale: Scale) -> Ui {
        let mut ui = Ui::new(move || proof_layout(proof.clone()));
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1280, 900),
            scale,
        });
        ui.handle_event(WindowEvent::Focused(true));
        ui.update();
        ui
    }

    #[test]
    fn table_horizontal_scroll_returns_to_left_at_every_scale() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
        );
        // A long page makes the table a nested scroller, whose children are
        // positioned by the scroll offset instead of a layer origin.
        let filler = (0..60)
            .map(|i| format!("段落{i}の本文"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let source = format!("{source}\n{filler}\n");
        for scale in [Scale(120), Scale(100), Scale(150), Scale(144), Scale(96)] {
            let proof = Proof::new();
            proof.source.set(source.clone());
            let mut ui = mount_at_scale(proof.clone(), scale);
            ui.update();
            let (scroll_node, track, max_scroll) = with_doc(|d| {
                let (id, node) = d
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.computed.overflow_x == Overflow::Scroll
                            && !matches!(node.kind, NodeKind::Edit(_))
                            && node.content_size.width > node.padding_abs().width
                    })
                    .expect("horizontal table scroller");
                let (track, _) = table_scrollbar_nodes(d).expect("custom scrollbar");
                (
                    id,
                    track,
                    node.content_size.width - node.padding_abs().width,
                )
            });
            assert!(max_scroll > 0, "scale {scale:?} overflows");
            let pad_rect = with_doc(|d| {
                let node = &d.nodes[scroll_node];
                d.rect_to_window(node, node.padding_abs())
            });
            let table_center = PointF::new(
                pad_rect.x as f32 + pad_rect.width as f32 * 0.5,
                pad_rect.y as f32 + pad_rect.height as f32 * 0.5,
            );
            let track_rect = with_doc(|d| d.window_rect(track).expect("track"));
            let bar_point = PointF::new(
                track_rect.x as f32 + track_rect.width as f32 * 0.5,
                track_rect.y as f32 + track_rect.height as f32 * 0.5,
            );

            let assert_geometry = |ui: &mut Ui, label: &str| {
                ui.update();
                with_doc(|d| {
                    let node = &d.nodes[scroll_node];
                    let pad = d.rect_to_window(node, node.padding_abs());
                    let field = proof.cells.borrow()[0].get().expect("first cell");
                    let rect = d.window_rect(field).expect("cell laid out");
                    assert_eq!(
                        rect.x,
                        pad.x - node.scroll.x,
                        "{label} at scale {scale:?}: painted cell follows the native scroll"
                    );
                    let padding = d.nodes[field].resolved.padding.left;
                    assert_eq!(
                        padding,
                        d.scale.px(12.0),
                        "{label} at scale {scale:?}: cell padding is converted once"
                    );
                    let content = d.rect_to_window(&d.nodes[field], d.nodes[field].content_abs());
                    if node.scroll.x == 0 {
                        assert_eq!(
                            content.x,
                            pad.x + padding,
                            "{label} at scale {scale:?}: the first cell's text starts at the viewport edge plus its padding"
                        );
                    }
                });
            };
            let assert_left = |ui: &mut Ui, label: &str| {
                // Let `on_scrolled` mirror the native offset into the thumb.
                ui.update();
                assert_geometry(ui, label);
                with_doc(|d| {
                    let node = &d.nodes[scroll_node];
                    assert_eq!(
                        node.scroll.x, 0,
                        "{label} at scale {scale:?}: native scroll is zero"
                    );
                    let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
                    let thumb_left = d.nodes[thumb].computed.translate_x;
                    assert!(
                        thumb_left.abs() < 0.01,
                        "{label} at scale {scale:?}: the thumb is at the left edge, got {thumb_left}"
                    );
                });
            };
            let scroll_event =
                |ui: &mut Ui, position: PointF, dx: f32, source: ScrollSource, time: u32| {
                    ui.handle_event(WindowEvent::Scroll {
                        position,
                        delta_x: dx,
                        delta_y: 0.0,
                        modifiers: Modifiers::default(),
                        source,
                        phase: ScrollPhase::Single,
                        time,
                    });
                    ui.update();
                };

            // Wheel over the table content, right then left.
            scroll_event(&mut ui, table_center, 100_000.0, ScrollSource::Wheel, 0);
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "wheel right at scale {scale:?}"
            );
            assert_geometry(&mut ui, "wheel right");
            scroll_event(&mut ui, table_center, -100_000.0, ScrollSource::Wheel, 1);
            assert_left(&mut ui, "wheel left");

            // Wheel over the custom bar, right then left.
            scroll_event(&mut ui, bar_point, 100_000.0, ScrollSource::Wheel, 2);
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "bar wheel right at scale {scale:?}"
            );
            assert_geometry(&mut ui, "bar wheel right");
            scroll_event(&mut ui, bar_point, -100_000.0, ScrollSource::Wheel, 3);
            assert_left(&mut ui, "bar wheel left");

            // Small fractional touchpad deltas over the bar accumulate and
            // still reach the left edge instead of rounding each event away.
            for step in 0..10 {
                scroll_event(&mut ui, bar_point, 0.4, ScrollSource::Touchpad, 10 + step);
            }
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "fractional bar scroll right accumulates at scale {scale:?}"
            );
            assert_geometry(&mut ui, "fractional bar right");
            for step in 0..200 {
                scroll_event(&mut ui, bar_point, -0.4, ScrollSource::Touchpad, 100 + step);
            }
            assert_left(&mut ui, "fractional bar left");

            // Drag the thumb to the right, then back to the left edge.
            let drag = |ui: &mut Ui, from: PointF, to: PointF, time: u32| {
                press(ui, from, time);
                ui.handle_event(WindowEvent::PointerMoved {
                    position: to,
                    modifiers: Modifiers::default(),
                });
                release(ui, to, time + 5);
                ui.update();
            };
            let (track_rect, thumb_rect) = with_doc(|d| {
                let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
                (
                    d.window_rect(track).expect("track"),
                    d.window_rect(thumb).expect("thumb"),
                )
            });
            let y = track_rect.y as f32 + track_rect.height as f32 * 0.5;
            let thumb_center = PointF::new(thumb_rect.x as f32 + thumb_rect.width as f32 * 0.5, y);
            drag(
                &mut ui,
                thumb_center,
                PointF::new(track_rect.right() as f32 - 1.0, y),
                400,
            );
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "thumb drag right at scale {scale:?}"
            );
            assert_geometry(&mut ui, "thumb drag right");
            let thumb_rect = with_doc(|d| {
                let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
                d.window_rect(thumb).expect("thumb")
            });
            let thumb_center = PointF::new(thumb_rect.x as f32 + thumb_rect.width as f32 * 0.5, y);
            drag(
                &mut ui,
                thumb_center,
                PointF::new(track_rect.x as f32, y),
                410,
            );
            assert_left(&mut ui, "thumb drag left");

            // Focusing a far cell scrolls the table right; moving focus back
            // to the first cell must restore the exact left edge.
            let start = cell_center(&proof, 5);
            click(&mut ui, start, 500);
            assert_eq!(
                focused_cell(&proof),
                Some(5),
                "clicking a visible cell focuses it at scale {scale:?}"
            );
            for column in 0..4 {
                let index = 5 + column;
                let end = cell_text(&proof, index).len();
                set_cell_caret(&proof, index, end, end);
                ui.update();
                named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
                assert_eq!(
                    focused_cell(&proof),
                    Some(index + 1),
                    "right moves between cells at scale {scale:?}"
                );
            }
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "focus right cell scrolls at scale {scale:?}"
            );
            assert_geometry(&mut ui, "focus right cell");
            for index in (1..=9).rev() {
                set_cell_caret(&proof, index, 0, 0);
                ui.update();
                named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
            }
            assert_left(&mut ui, "focus back to the first cell");

            // Scrolling left by wheel while a cell stays focused also
            // returns the table to the exact left edge.
            scroll_event(&mut ui, table_center, 100_000.0, ScrollSource::Wheel, 600);
            assert!(
                with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
                "wheel right with a focused cell at scale {scale:?}"
            );
            scroll_event(&mut ui, table_center, -100_000.0, ScrollSource::Wheel, 601);
            assert_left(&mut ui, "wheel left with a focused cell");
        }
    }

    fn table_scrollbar_nodes(
        document: &anti_webui::core::tree::Document,
    ) -> Option<(NodeId, NodeId)> {
        let track_height = document.scale.px_min1(TABLE_SCROLLBAR_HIT_HEIGHT);
        let thumb_height = document.scale.px_min1(TABLE_SCROLLBAR_HEIGHT);
        document.nodes.iter().find_map(|(track, node)| {
            if !node.visible || node.rect.width <= 100 || node.rect.height != track_height {
                return None;
            }
            let thumb = node.children.iter().copied().find(|&child| {
                let thumb = &document.nodes[child];
                thumb.rect.height == thumb_height
                    && matches!(thumb.computed.background, HAIRLINE_STRONG | CONTROL_BORDER)
            })?;
            Some((track, thumb))
        })
    }

    /// Mounts only the body editor with the in-place page-embed geometry, so
    /// the shared editor path is exercised without the proof's side panel.
    fn mount_embed_editor(proof: Proof) -> Ui {
        let Proof {
            source,
            editor,
            host,
            cells,
            resolver,
            folded: _,
            links: _,
        } = proof;
        let (sans, _) = crate::fonts();
        let sans = sans.clone();
        let titles = title_set(KNOWN_TITLES.iter().map(|title| (*title).to_owned()));
        let embeds: Rc<dyn EmbedResolver> = resolver;
        let opener: LinkOpener = Rc::new(|_: &LinkActivation| {});
        let mut ui = Ui::new(move || {
            let options = EditorOptions {
                base_depth: 2,
                path: "embed-test".to_owned(),
                caret_source_needs_focus: true,
                body_size: Some(TYPE_EMBED_BODY),
                body_line_height: Some(LINE_EMBED_BODY),
                ..Default::default()
            };
            div()
                .w_full()
                .h_full()
                .p(16.0_f32)
                .overflow_y_scroll()
                .child(editor_view(
                    source,
                    editor,
                    host,
                    cells.clone(),
                    titles.clone(),
                    embeds.clone(),
                    opener.clone(),
                    "embed-test",
                    sans.as_str(),
                    options,
                ))
        });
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

    fn click_with(ui: &mut Ui, p: PointF, button: PointerButton, modifiers: Modifiers, time: u32) {
        for pressed in [true, false] {
            ui.handle_event(WindowEvent::PointerButton {
                position: p,
                button,
                pressed,
                modifiers,
                time: if pressed { time } else { time + 5 },
            });
        }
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

    fn cell_selection(proof: &Proof, index: usize) -> (usize, usize) {
        let id = proof.cells.borrow()[index].get().expect("cell node");
        with_doc(|document| {
            let NodeKind::Edit(edit) = &document.nodes[id].kind else {
                panic!("cell is an edit");
            };
            (edit.anchor, edit.focus)
        })
    }

    fn cell_text(proof: &Proof, index: usize) -> String {
        let id = proof.cells.borrow()[index].get().expect("cell node");
        with_doc(|document| {
            let NodeKind::Edit(edit) = &document.nodes[id].kind else {
                panic!("cell is an edit");
            };
            edit.text.clone()
        })
    }

    fn set_cell_caret(proof: &Proof, index: usize, anchor: usize, focus: usize) {
        let id = proof.cells.borrow()[index].get().expect("cell node");
        with_doc(|document| {
            let Some(edit) = document.get_mut(id).and_then(|node| match &mut node.kind {
                NodeKind::Edit(edit) => Some(edit),
                _ => None,
            }) else {
                panic!("cell is an edit");
            };
            edit.select_range(anchor, focus);
            document.mark_paint();
        });
    }

    fn focused_cell(proof: &Proof) -> Option<usize> {
        let focused = with_doc(|document| document.state.focused);
        proof
            .cells
            .borrow()
            .iter()
            .position(|reference| reference.get() == focused)
    }

    fn focused_body(proof: &Proof) -> bool {
        with_doc(|document| document.state.focused) == proof.host.get()
    }

    fn middle_cell_offset(proof: &Proof, index: usize) -> usize {
        let id = proof.cells.borrow()[index].get().expect("cell node");
        with_doc(|document| {
            let NodeKind::Edit(edit) = &document.nodes[id].kind else {
                panic!("cell is an edit");
            };
            let mut ys: Vec<i32> = Vec::new();
            let mut offsets = Vec::new();
            for offset in 0..=edit.text.len() {
                if !edit.text.is_char_boundary(offset) {
                    continue;
                }
                let y = edit
                    .layout
                    .caret_rect(
                        edit.to_display(offset),
                        anti_webui::core::text::Affinity::Downstream,
                        1,
                    )
                    .y;
                if ys.last() != Some(&y) {
                    ys.push(y);
                    offsets.push(offset);
                }
            }
            assert!(
                ys.len() >= 3,
                "the cell wraps into at least three visual lines: {ys:?}"
            );
            offsets[ys.len() / 2]
        })
    }

    fn caret_marked(marked: &str) -> (String, usize) {
        let caret = marked.find('|').expect("caret marker");
        let mut source = marked.to_owned();
        source.remove(caret);
        (source, caret)
    }

    fn press_undo(ui: &mut Ui) {
        key(ui, Key::Character("z".into()), None, Modifiers::PRIMARY);
    }

    fn start_preedit(ui: &mut Ui) {
        ui.handle_event(WindowEvent::Ime(ImeUpdate {
            preedit: Some(("にほ".into(), None)),
            commit: None,
            delete_surrounding: None,
        }));
        ui.update();
    }

    fn row_rect(proof: &Proof, index: usize) -> RectI {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[index];
            d.window_rect(row).expect("row laid out")
        })
    }

    /// The rect of a plain line's text, which hugs the glyphs rather than the row.
    fn line_text_rect(proof: &Proof, index: usize) -> RectI {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[index];
            let text = d.nodes[row].children.first().copied().unwrap_or(row);
            d.window_rect(text).expect("line text laid out")
        })
    }

    /// The window x of a source byte's glyph on a row, accounting for the
    /// raw-prefix line padding and the replaced marker boxes.
    fn glyph_x(proof: &Proof, row: usize, source_byte: usize) -> i32 {
        use anti_webui::core::text::editor::RowLink;
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let text = d.nodes[row_id]
                .children
                .first()
                .copied()
                .expect("the row's text node");
            let node = &d.nodes[text];
            let NodeKind::Text(t) = &node.kind else {
                panic!("row text node");
            };
            let link: &RowLink = t.row.as_deref().expect("row link");
            let shown = link.to_display(source_byte);
            let rect = t
                .layout
                .caret_rect(shown, anti_webui::core::text::Affinity::Downstream, 1);
            let window_rect = d.window_rect(text).expect("text laid out");
            window_rect.x + rect.x
        })
    }

    /// Where the body text starts after the row's inline indentation/marker
    /// boxes: the right edge of its last positive-width inline box.
    #[allow(dead_code)]
    fn body_start_x(proof: &Proof, row: usize) -> i32 {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let text = d.nodes[row_id]
                .children
                .first()
                .copied()
                .expect("the row's text node");
            d.nodes[text]
                .children
                .iter()
                .filter_map(|id| d.window_rect(*id))
                .filter(|rect| rect.width > 0)
                .map(|rect| rect.right())
                .max()
                .unwrap_or(d.window_rect(text).expect("text laid out").x)
        })
    }

    /// A point whose `offset_at` lands inside `range`, found by scanning the line.
    fn point_in_line_range(proof: &Proof, index: usize, range: std::ops::Range<usize>) -> PointF {
        let rect = line_text_rect(proof, index);
        let mut fallback = at(rect, 0.0, 0.5);
        for step in 0..=200 {
            let point = PointF::new(
                rect.x as f32 + rect.width as f32 * (step as f32 / 200.0),
                rect.y as f32 + rect.height as f32 * 0.5,
            );
            if let Some(at) = proof.editor.offset_at(point) {
                if range.contains(&at) {
                    return point;
                }
                fallback = point;
            }
        }
        fallback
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

    fn hairline_bottom_lines(proof: &Proof) -> usize {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut count = 0;
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                let computed = &d.nodes[id].computed;
                let bar = computed.background == HAIRLINE_STRONG;
                let border =
                    computed.border_bottom_width >= 1.0 && computed.border_color == HAIRLINE_STRONG;
                if bar || border {
                    count += 1;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            count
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

    fn row_text_node(proof: &Proof, row: usize) -> anti_webui::core::tree::NodeId {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            d.nodes[row_id]
                .children
                .iter()
                .copied()
                .find(|&child| d.nodes[child].is_text())
                .expect("row text node")
        })
    }

    /// The window y of a text node's first baseline.
    fn text_first_baseline_y(node: anti_webui::core::tree::NodeId) -> f32 {
        with_doc(|d| {
            let rect = d.window_rect(node).expect("text laid out");
            let NodeKind::Text(t) = &d.nodes[node].kind else {
                panic!("text node");
            };
            let baseline = t
                .layout
                .layout
                .lines()
                .next()
                .expect("text has a line")
                .metrics()
                .baseline;
            rect.y as f32 + baseline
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
            for (typed, open, close) in [
                ("*", "*", "*"),
                ("`", "`", "`"),
                ("~", "~", "~"),
                ("[", "[[", "]]"),
            ] {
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
                let expected_selection = if open == close {
                    (start + open.len(), start + open.len() + selected.len())
                } else {
                    (caret, caret)
                };
                assert_eq!(
                    selection(&proof),
                    expected_selection,
                    "{label}: typing {typed:?} keeps the right inner range"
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
        assert_eq!(selection(&proof), (start + 1, start + 1 + "word".len()));
    }

    #[test]
    fn typing_tilde_twice_wraps_a_selected_link_and_undoes() {
        let proof = Proof::new();
        let source = "前 [[honyahonya]] 後";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("[[honyahonya]]").unwrap();
        let end = start + "[[honyahonya]]".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        typ(&mut ui, "~");
        assert_eq!(
            proof.source.get_untracked(),
            "前 ~[[honyahonya]]~ 後",
            "the first tilde wraps the selection instead of replacing it"
        );
        assert_eq!(
            selection(&proof),
            (start + 1, end + 1),
            "the inner link stays selected for the second tilde"
        );

        typ(&mut ui, "~");
        assert_eq!(proof.source.get_untracked(), "前 ~~[[honyahonya]]~~ 後");
        assert_eq!(selection(&proof), (start + 2, end + 2));

        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "前 ~[[honyahonya]]~ 後");
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), source);
    }

    #[test]
    fn pressing_star_twice_nests_bold_around_the_selection() {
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
        assert_eq!(selection(&proof), (start + 1, end + 1));
        typ(&mut ui, "*");
        assert_eq!(proof.source.get_untracked(), "before **word** after");
        assert_eq!(selection(&proof), (start + 2, end + 2));
    }

    #[test]
    fn markers_without_a_selection_auto_pair_around_the_caret() {
        for (typed, pair, source, caret) in [
            ("[", "[]", "ab", 1usize),
            ("(", "()", "ab", 1),
            ("*", "**", "", 0),
            ("`", "``", "", 0),
        ] {
            let proof = Proof::new();
            proof.source.set(source.to_owned());
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            typ(&mut ui, typed);
            let expected = format!("{}{pair}{}", &source[..caret], &source[caret..]);
            assert_eq!(
                proof.source.get_untracked(),
                expected,
                "typing {typed:?} inserts its pair"
            );
            assert_eq!(
                selection(&proof),
                (caret + 1, caret + 1),
                "the caret sits inside the pair"
            );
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
    fn wiki_markers_hide_away_from_the_caret_and_expand_only_the_touched_element() {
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
        let bold = source.find("強調").unwrap();
        proof.editor.select(bold, bold);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "**強調** と 斜体 と code、Folio と 未作成。",
            "only the element under the caret reveals its source"
        );

        let italic = source.find("斜体").unwrap();
        proof.editor.select(italic, italic);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "強調 と *斜体* と code、Folio と 未作成。",
            "the previous element collapses again and the new one expands"
        );

        let code = source.find("code").unwrap();
        proof.editor.select(code, code);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "強調 と 斜体 と `code`、Folio と 未作成。",
            "inline code reveals its backticks only while touched"
        );

        let folio = source.find("[[Folio]]").unwrap() + 2;
        proof.editor.select(folio, folio + "Folio".len());
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[2], "強調 と 斜体 と code、[[Folio]] と 未作成。",
            "a selection expands the selected link and leaves its neighbours rich"
        );
        assert_eq!(rows[7], "<block>", "the table is one block row");
    }

    #[test]
    fn id_links_and_all_inline_kinds_stay_rich_away_from_the_caret() {
        let proof = Proof::new();
        let source = "前  **強調** と *斜体* と `code` と [[id:abc|表示名]] と ~~古い~~ 末尾\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();

        let tail = source.find("末尾").unwrap();
        proof.editor.select(tail, tail);
        ui.update();
        let rich = displayed_rows(&proof)[0].clone();
        assert_eq!(
            rich, "前  強調 と 斜体 と code と 表示名 と 古い 末尾",
            "editing another position keeps every inline element rich"
        );
        let row_struck = || {
            let host = proof.host.get().expect("editor node");
            with_doc(|d| {
                let row = d.nodes[host].children[0];
                let text = d.nodes[row].children[0];
                let NodeKind::Text(t) = &d.nodes[text].kind else {
                    panic!("row text node");
                };
                t.rich.as_ref().is_some_and(|rich| {
                    rich.spans
                        .iter()
                        .any(|span| span.style.strikethrough == Some(true))
                })
            })
        };
        assert!(row_struck(), "strike stays styled");

        let link_start = source.find("[[id:abc|表示名]]").unwrap();
        let link_end = link_start + "[[id:abc|表示名]]".len();
        let label = source.find("表示名").unwrap();
        proof.editor.select(label, label);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "前  強調 と 斜体 と code と [[id:abc|表示名]] と 古い 末尾",
            "entering the id link reveals its raw source with no omission"
        );

        // While the link is expanded all of its source bytes map 1:1 onto the
        // display string, so the caret and selection stay on source offsets.
        proof.editor.select(link_start, link_end);
        ui.update();
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[0];
            let text = d.nodes[row].children[0];
            let NodeKind::Text(t) = &d.nodes[text].kind else {
                panic!("row text node");
            };
            let link = t.row.as_ref().expect("row link");
            let base = link.to_display(link_start);
            for offset in link_start..=link_end {
                assert_eq!(
                    link.to_display(offset) - base,
                    offset - link_start,
                    "byte {offset} maps 1:1 to the displayed source"
                );
            }
            let selected = link.selected.clone().expect("selection laid out");
            assert_eq!(link.to_source(selected.start), link_start);
            assert_eq!(link.to_source(selected.end), link_end);
        });
        assert!(
            row_struck(),
            "the untouched strikethrough keeps its style on its content"
        );

        let strike = source.find("古い").unwrap();
        proof.editor.select(strike, strike);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "前  強調 と 斜体 と code と 表示名 と ~~古い~~ 末尾",
            "the strikethrough element expands only itself"
        );

        let bold = source.find("強調").unwrap();
        proof.editor.select(bold, bold);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "前  **強調** と 斜体 と code と 表示名 と 古い 末尾",
            "the id link collapses back to its resolved title"
        );

        let italic = source.find("斜体").unwrap();
        proof.editor.select(italic, italic);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "前  強調 と *斜体* と code と 表示名 と 古い 末尾",
            "emphasis reveals its own markers"
        );

        let code = source.find("code").unwrap();
        proof.editor.select(code, code);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "前  強調 と 斜体 と `code` と 表示名 と 古い 末尾",
            "inline code reveals its backticks"
        );
    }

    #[test]
    fn a_single_click_navigates_an_untouched_id_link_on_the_edited_line() {
        let proof = Proof::new();
        let source = "前  **太字** と [[id:abc|表示名]] 末尾\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let tail = source.find("末尾").unwrap();
        proof.editor.select(tail, tail);
        ui.update();
        assert!(
            displayed_rows(&proof)[0].contains("表示名")
                && !displayed_rows(&proof)[0].contains("id:abc"),
            "the link is rich before the click"
        );

        let label_start = source.find("表示名").unwrap();
        let point = point_in_line_range(&proof, 0, label_start..label_start + "表示名".len());
        click(&mut ui, point, 0);

        let opened = proof.links.borrow();
        assert_eq!(opened.len(), 1, "the first click opens the link");
        assert_eq!(opened[0].target, "id:abc");
        assert_eq!(opened[0].gesture, LinkGesture::Current);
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
    fn showing_the_table_toolbar_does_not_move_the_table_or_caret() {
        let proof = Proof::new();
        proof
            .source
            .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
        let mut ui = mount(proof.clone());
        ui.update();
        let before = proof.cells.borrow()[2].rect().expect("body cell laid out");

        click(&mut ui, cell_center(&proof, 2), 0);
        ui.update();

        let after = proof.cells.borrow()[2].rect().expect("body cell laid out");
        assert_eq!(
            after.y, before.y,
            "the floating toolbar must not shift the table or its caret"
        );
        assert_eq!(after.height, before.height);
        let toolbar_visible = with_doc(|d| {
            d.nodes
                .values()
                .any(|node| node.visible && matches!(node.kind, NodeKind::Svg(_)))
        });
        assert!(
            toolbar_visible,
            "focusing a cell shows the floating toolbar"
        );
    }

    #[test]
    fn wide_tables_scroll_to_the_far_end_by_wheel_and_drag() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        let center = cell_center(&proof, 0);
        let (scroll_node, max_scroll) = with_doc(|d| {
            let (id, node) = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .expect("horizontal table scroller");
            (id, node.content_size.width - node.padding_abs().width)
        });
        assert!(max_scroll > 0, "the table is wider than its viewport");

        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: 100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 0,
        });
        ui.update();
        with_doc(|d| {
            assert_eq!(
                d.nodes[scroll_node].scroll.x, max_scroll,
                "a horizontal wheel reaches the far right edge"
            );
        });
        let rightmost = proof.cells.borrow()[9].rect().expect("rightmost cell");
        with_doc(|d| {
            let node = &d.nodes[scroll_node];
            let pad = d.rect_to_window(node, node.padding_abs());
            assert!(
                rightmost.right() <= pad.right() + 1,
                "the far-right cell is fully reachable: {rightmost:?} in {pad:?}"
            );
        });

        // Reset to the left, then drag the custom scrollbar thumb to the end.
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: -100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 10,
        });
        ui.update();
        with_doc(|d| {
            assert_eq!(d.nodes[scroll_node].scroll.x, 0, "the wheel resets left");
        });

        // Shift turns a vertical wheel into horizontal scrolling over the table.
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: 0.0,
            delta_y: 100_000.0,
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 15,
        });
        ui.update();
        with_doc(|d| {
            assert_eq!(
                d.nodes[scroll_node].scroll.x, max_scroll,
                "Shift+wheel scrolls the table horizontally"
            );
        });
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: -100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 18,
        });
        ui.update();
        let track = with_doc(|d| {
            table_scrollbar_nodes(d)
                .map(|(track, _)| d.window_rect(track).expect("scrollbar track laid out"))
                .expect("custom table scrollbar")
        });
        let y = track.y as f32 + track.height as f32 * 0.5;

        // Clicking the track past the thumb jumps to the end and updates the
        // native scroll offset the table paints and hit-tests with.
        let click_x = track.right() as f32 - 1.0;
        click(&mut ui, PointF::new(click_x, y), 20);
        ui.update();
        with_doc(|d| {
            assert_eq!(
                d.nodes[scroll_node].scroll.x, max_scroll,
                "a scrollbar track click past the thumb reaches the end"
            );
        });
        let thumb = with_doc(|d| {
            table_scrollbar_nodes(d)
                .and_then(|(_, thumb)| d.window_rect(thumb))
                .expect("scrollbar thumb laid out")
        });
        assert!(
            (thumb.right() as f32 - track.right() as f32).abs() <= 2.0,
            "the thumb reaches the right end after the track click: {thumb:?} in {track:?}"
        );

        // Reset left, then drag the thumb to the far right.
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: -100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 25,
        });
        ui.update();
        let thumb = with_doc(|d| {
            table_scrollbar_nodes(d)
                .and_then(|(_, thumb)| d.window_rect(thumb))
                .expect("scrollbar thumb laid out")
        });
        let thumb_center = thumb.x as f32 + thumb.width as f32 * 0.5;
        let start = PointF::new(thumb_center, y);
        let end = PointF::new(track.right() as f32 - 1.0, y);
        press(&mut ui, start, 30);
        ui.handle_event(WindowEvent::PointerMoved {
            position: end,
            modifiers: Modifiers::default(),
        });
        release(&mut ui, end, 35);
        ui.update();
        with_doc(|d| {
            assert_eq!(
                d.nodes[scroll_node].scroll.x, max_scroll,
                "dragging the thumb reaches the far right edge"
            );
        });
    }

    #[test]
    fn bar_visible_table_scroll_does_not_layout_or_rebuild() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        let (scroll_node, track, thumb, root) = with_doc(|d| {
            let scroll_node = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .map(|(id, _)| id)
                .expect("horizontal table scroller");
            let (track, thumb) =
                table_scrollbar_nodes(d).expect("custom scrollbar track and thumb");
            (scroll_node, track, thumb, d.root.expect("root"))
        });
        let cells_before: Vec<_> = proof
            .cells
            .borrow()
            .iter()
            .filter_map(|reference| reference.get())
            .collect();
        let center = cell_center(&proof, 0);

        // A layout pass would lay the track out again and replace this
        // deliberately impossible content size with the real one. The root is
        // included so a page-wide invalidation cannot slip past the check.
        let sentinel = SizeI::new(12345, 12345);
        with_doc(|d| {
            d.nodes[track].content_size = sentinel;
            d.nodes[root].content_size = sentinel;
        });

        let mut previous_x = with_doc(|d| d.nodes[scroll_node].scroll.x);
        let mut time = 0;
        for i in 0..8 {
            ui.handle_event(WindowEvent::Scroll {
                position: center,
                delta_x: 40.0,
                delta_y: 0.0,
                modifiers: Modifiers::default(),
                source: ScrollSource::Touchpad,
                phase: if i == 0 {
                    ScrollPhase::Began
                } else {
                    ScrollPhase::Moved
                },
                time,
            });
            time += 8;
            ui.update();
            let (x, measured) = with_doc(|d| {
                (
                    d.nodes[scroll_node].scroll.x,
                    (d.nodes[track].content_size, d.nodes[root].content_size),
                )
            });
            assert!(
                x > previous_x,
                "the horizontal scroll advances the table: {previous_x} -> {x}"
            );
            assert_eq!(
                measured,
                (sentinel, sentinel),
                "scrolling the bar-visible table must not run a layout pass"
            );
            previous_x = x;
        }
        let cells_after: Vec<_> = proof
            .cells
            .borrow()
            .iter()
            .filter_map(|reference| reference.get())
            .collect();
        assert_eq!(
            cells_after, cells_before,
            "scrolling must not rebuild the table nodes"
        );

        with_doc(|d| {
            let inner = d
                .scale
                .to_logical(d.nodes[scroll_node].padding_abs().width as f32);
            let content = d
                .scale
                .to_logical(d.nodes[scroll_node].content_size.width as f32);
            let max_scroll = table_max_scroll(inner, content);
            let scroll = d.scale.to_logical(d.nodes[scroll_node].scroll.x as f32);
            let track_width = d.scale.to_logical(d.nodes[track].rect.width as f32);
            let thumb_width = table_thumb_width(track_width, inner, content);
            let expected = if max_scroll > 0.0 {
                (track_width - thumb_width).max(0.0) * (scroll / max_scroll)
            } else {
                0.0
            };
            let actual = d.nodes[thumb].computed.translate_x;
            assert!(
                (actual - expected).abs() < 0.1,
                "the thumb's translate_x is the logical scrollbar position: {actual} vs {expected}"
            );
            let thumb_rect = d.window_rect(thumb).expect("thumb laid out");
            let track_rect = d.window_rect(track).expect("track laid out");
            let painted_left = d.scale.to_logical((thumb_rect.x - track_rect.x) as f32);
            assert!(
                (painted_left - expected).abs() <= 1.0,
                "the translated thumb paints at the expected logical position: {painted_left} vs {expected}"
            );
        });

        // Repeat with a focused cell: the scroll must still be layout-free.
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: -100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time,
        });
        ui.update();
        click(&mut ui, center, time + 10);
        assert_eq!(focused_cell(&proof), Some(0));
        with_doc(|d| {
            d.nodes[track].content_size = sentinel;
            d.nodes[root].content_size = sentinel;
        });
        previous_x = with_doc(|d| d.nodes[scroll_node].scroll.x);
        time += 20;
        for i in 0..6 {
            ui.handle_event(WindowEvent::Scroll {
                position: center,
                delta_x: 40.0,
                delta_y: 0.0,
                modifiers: Modifiers::default(),
                source: ScrollSource::Touchpad,
                phase: if i == 0 {
                    ScrollPhase::Began
                } else {
                    ScrollPhase::Moved
                },
                time,
            });
            time += 8;
            ui.update();
            let (x, measured) = with_doc(|d| {
                (
                    d.nodes[scroll_node].scroll.x,
                    (d.nodes[track].content_size, d.nodes[root].content_size),
                )
            });
            assert!(
                x > previous_x,
                "a focused cell still scrolls horizontally: {previous_x} -> {x}"
            );
            assert_eq!(
                measured,
                (sentinel, sentinel),
                "a focused cell must not make horizontal scrolling layout"
            );
            previous_x = x;
        }
    }

    #[test]
    fn table_scrollbar_visual_thumb_and_color_states_are_paint_only() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();

        let (track, thumb, root, track_rect, thumb_rect) = with_doc(|d| {
            let (track, thumb) =
                table_scrollbar_nodes(d).expect("custom scrollbar track and thumb");
            (
                track,
                thumb,
                d.root.expect("root"),
                d.window_rect(track).expect("track laid out"),
                d.window_rect(thumb).expect("thumb laid out"),
            )
        });
        let (track_height, thumb_height) = with_doc(|d| {
            (
                d.scale.to_logical(track_rect.height as f32),
                d.scale.to_logical(thumb_rect.height as f32),
            )
        });
        assert!(
            (track_height - TABLE_SCROLLBAR_HIT_HEIGHT).abs() < 0.8,
            "the hit area is about 12px tall: {track_height}"
        );
        assert!(
            (thumb_height - TABLE_SCROLLBAR_HEIGHT).abs() < 0.8,
            "the visible thumb is 4px tall: {thumb_height}"
        );
        with_doc(|d| {
            assert_eq!(d.nodes[track].computed.background, Color::TRANSPARENT);
            assert_eq!(d.nodes[thumb].computed.background, HAIRLINE_STRONG);
        });

        let sentinel = SizeI::new(23456, 23456);
        let arm = |track: NodeId, root: NodeId| {
            with_doc(|d| {
                d.nodes[track].content_size = sentinel;
                d.nodes[root].content_size = sentinel;
            });
        };
        let measured = |track: NodeId, root: NodeId| {
            with_doc(|d| (d.nodes[track].content_size, d.nodes[root].content_size))
        };
        let thumb_color = || with_doc(|d| d.nodes[thumb].computed.background);

        arm(track, root);
        hover_at(
            &mut ui,
            PointF::new(
                track_rect.x as f32 + track_rect.width as f32 / 2.0,
                track_rect.y as f32 + track_rect.height as f32 / 2.0,
            ),
        );
        assert_eq!(thumb_color(), CONTROL_BORDER);
        assert_eq!(measured(track, root), (sentinel, sentinel));
        hover_at(&mut ui, PointF::new(2.0, 2.0));
        assert_eq!(thumb_color(), HAIRLINE_STRONG);
        assert_eq!(measured(track, root), (sentinel, sentinel));

        arm(track, root);
        press(
            &mut ui,
            PointF::new(
                thumb_rect.x as f32 + thumb_rect.width as f32 / 2.0,
                thumb_rect.y as f32 + thumb_rect.height as f32 / 2.0,
            ),
            100,
        );
        ui.update();
        assert_eq!(thumb_color(), CONTROL_BORDER);
        assert_eq!(measured(track, root), (sentinel, sentinel));
        release(
            &mut ui,
            PointF::new(
                thumb_rect.x as f32 + thumb_rect.width as f32 / 2.0,
                thumb_rect.y as f32 + thumb_rect.height as f32 / 2.0,
            ),
            110,
        );
        ui.update();
        hover_at(&mut ui, PointF::new(2.0, 2.0));
        assert_eq!(thumb_color(), HAIRLINE_STRONG);
        assert_eq!(measured(track, root), (sentinel, sentinel));

        click(&mut ui, cell_center(&proof, 0), 200);
        hover_at(&mut ui, PointF::new(2.0, 2.0));
        assert_eq!(
            thumb_color(),
            CONTROL_BORDER,
            "a focused table cell keeps the thumb on control-border"
        );
        proof.host.focus();
        ui.update();
        assert_eq!(
            thumb_color(),
            HAIRLINE_STRONG,
            "leaving the table restores the resting thumb color"
        );
    }

    #[test]
    fn scrollbar_wheel_scrolls_horizontally_and_passes_vertical_scroll_through() {
        let long = "長い列のテキスト".repeat(30);
        let filler = (0..80)
            .map(|i| format!("段落{i}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n\n{filler}"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        let (scroll_node, track, page_scroll) = with_doc(|d| {
            let scroll_node = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .map(|(id, _)| id)
                .expect("horizontal table scroller");
            let (track, _) = table_scrollbar_nodes(d).expect("custom scrollbar track");
            let page_scroll = {
                let mut current = d.nodes[scroll_node].parent;
                loop {
                    let id = current.expect("page vertical scroller");
                    if d.nodes[id].computed.overflow_y == Overflow::Scroll {
                        break id;
                    }
                    current = d.nodes[id].parent;
                }
            };
            (scroll_node, track, page_scroll)
        });
        let (track_rect, page_can_scroll) = with_doc(|d| {
            let track = d.window_rect(track).expect("track laid out");
            let page = &d.nodes[page_scroll];
            (track, page.content_size.height > page.padding_abs().height)
        });
        assert!(page_can_scroll, "the long page can scroll vertically");
        let track_center = PointF::new(
            track_rect.x as f32 + track_rect.width as f32 * 0.5,
            track_rect.y as f32 + track_rect.height as f32 * 0.5,
        );

        let before = with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
        ui.handle_event(WindowEvent::Scroll {
            position: track_center,
            delta_x: 30.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Touchpad,
            phase: ScrollPhase::Single,
            time: 0,
        });
        ui.update();
        let after_horizontal =
            with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
        assert_eq!(
            after_horizontal.0 - before.0,
            with_doc(|d| d.scale.px(d.scale.to_logical(30.0))),
            "a horizontal scroll over the bar is converted from physical to logical pixels and advances the table once"
        );
        assert_eq!(
            after_horizontal.1, before.1,
            "a horizontal scroll over the bar does not scroll the page vertically"
        );

        ui.handle_event(WindowEvent::Scroll {
            position: track_center,
            delta_x: 0.0,
            delta_y: 1.0,
            modifiers: Modifiers::default().with_shift(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 10,
        });
        ui.update();
        let after_shift =
            with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
        let expected_shift = with_doc(|d| {
            let physical =
                anti_webui::core::settings::settings().scroll.wheel_step * d.scale.as_f64() as f32;
            d.scale.px(d.scale.to_logical(physical))
        });
        assert_eq!(
            after_shift.0 - after_horizontal.0,
            expected_shift,
            "Shift+vertical wheel over the bar reaches the table once"
        );
        assert_eq!(
            after_shift.1, before.1,
            "Shift+vertical wheel is consumed as horizontal scrolling"
        );

        ui.handle_event(WindowEvent::Scroll {
            position: track_center,
            delta_x: 0.0,
            delta_y: 30.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Touchpad,
            phase: ScrollPhase::Single,
            time: 20,
        });
        ui.update();
        let after_vertical =
            with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
        assert_eq!(
            after_vertical.0, after_shift.0,
            "a plain vertical scroll over the bar does not move the table horizontally"
        );
        assert!(
            after_vertical.1 > after_shift.1,
            "a plain vertical scroll over the bar passes through to the page"
        );
    }

    #[test]
    fn scrolled_table_cells_hit_test_where_they_are_painted_and_hide_the_bar_when_narrow() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | 末尾 |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        let (scroll_node, max_scroll) = with_doc(|d| {
            let (id, node) = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .expect("horizontal table scroller");
            (id, node.content_size.width - node.padding_abs().width)
        });
        ui.handle_event(WindowEvent::Scroll {
            position: cell_center(&proof, 0),
            delta_x: 100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 0,
        });
        ui.update();
        with_doc(|d| {
            assert_eq!(d.nodes[scroll_node].scroll.x, max_scroll);
        });

        // Click the bottom-right corner of the last cell, inside the hidden
        // native scrollbar's grab zone: the click still places the caret at
        // the end of that cell's text.
        let cell = proof.cells.borrow()[9].rect().expect("last cell");
        let point = PointF::new(cell.right() as f32 - 4.0, cell.bottom() as f32 - 3.0);
        click(&mut ui, point, 10);
        let field = proof.cells.borrow()[9].get().expect("last cell field");
        with_doc(|d| {
            assert_eq!(d.state.focused, Some(field), "the clicked cell has focus");
            let caret = d.nodes[field].edit().expect("cell edit").selection_range();
            assert_eq!(caret.0, caret.1, "the click collapses the selection");
            assert!(
                caret.0 > 0,
                "the caret lands at the clicked end of the cell text"
            );
        });
        typ(&mut ui, "Z");
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        ui.update();
        let after = proof.source.get_untracked();
        assert!(
            after.contains("末尾Z |"),
            "the edited cell commits: {after}"
        );

        let narrow = Proof::new();
        narrow
            .source
            .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
        let _ui = mount(narrow.clone());
        with_doc(|d| {
            let scroller = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                })
                .map(|(_, node)| node)
                .expect("table viewport");
            assert!(
                scroller.content_size.width <= scroller.padding_abs().width,
                "the narrow table fits its viewport"
            );
            assert!(
                table_scrollbar_nodes(d).is_none(),
                "no scrollbar is shown when the columns fit"
            );
        });
    }

    #[test]
    fn table_cells_clip_and_wrap_long_unbreakable_inline_code() {
        let token = "harmion_node_0123456789abcdef_long_unbreakable_token_v2".repeat(3);
        let source = format!(
            "| 左 | コード | 右 | 末尾 |\n| :--- | :--- | :--- | :--- |\n| a | `{token}` | b | c |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        let token_node = find_text_node(&proof, &token).expect("the inline code text is rendered");
        let field = proof.cells.borrow()[5].get().expect("body code cell");
        with_doc(|d| {
            let overlay = d.nodes[token_node].parent.expect("cell overlay");
            let wrapper = d.nodes[overlay].parent.expect("cell wrapper");
            assert_eq!(
                wrapper,
                d.nodes[field].parent.expect("field wrapper"),
                "the token belongs to the expected code cell"
            );
            let wrapper_rect = d.window_rect(wrapper).expect("cell wrapper laid out");
            let text_rect = d.window_rect(token_node).expect("token text laid out");
            assert_eq!(
                d.nodes[wrapper].computed.overflow_x,
                Overflow::Hidden,
                "the cell clips horizontal overflow"
            );
            assert_eq!(
                d.nodes[wrapper].computed.overflow_y,
                Overflow::Hidden,
                "the cell clips vertical overflow"
            );
            assert!(
                text_rect.right() <= wrapper_rect.right(),
                "a long token stays inside its own cell and never paints over the next column: {text_rect:?} in {wrapper_rect:?}"
            );
            assert!(
                text_rect.x >= wrapper_rect.x,
                "the wrapped text starts at the cell's left edge: {text_rect:?} in {wrapper_rect:?}"
            );
            assert!(
                text_rect.height > TYPE_SMALL.ceil() as i32 + 2,
                "the unbreakable token wraps onto more than one line: {text_rect:?}"
            );
            let NodeKind::Text(data) = &d.nodes[token_node].kind else {
                panic!("the token node is text");
            };
            assert!(
                data.layout.size().width <= text_rect.width,
                "the shaped line box is no wider than the laid-out text box"
            );
        });

        // The editing cell wraps and clips the same token instead of letting
        // it escape the cell while focused.
        click(&mut ui, cell_center(&proof, 5), 0);
        ui.update();
        with_doc(|d| {
            let wrapper = d.nodes[field].parent.expect("cell wrapper");
            let wrapper_rect = d.window_rect(wrapper).expect("cell wrapper laid out");
            let field_rect = d.window_rect(field).expect("editing field laid out");
            assert!(field_rect.x >= wrapper_rect.x && field_rect.right() <= wrapper_rect.right());
            assert_eq!(d.nodes[field].computed.overflow_x, Overflow::Hidden);
            let edit = d.nodes[field].edit().expect("cell edit");
            assert!(
                edit.content_size.width <= d.nodes[field].padding_abs().width + 1,
                "the editing text wraps within the cell"
            );
        });
    }

    #[test]
    fn fitting_tables_have_no_scrollbar_and_wide_eight_column_tables_scroll_far() {
        let fitting = Proof::new();
        fitting.source.set(
            "| A | B | C | D |\n| :--- | :--- | :--- | :--- |\n| 1 | 2 | 3 | 4 |\n".to_owned(),
        );
        let mut fit_ui = mount(fitting.clone());
        fit_ui.update();
        with_doc(|d| {
            let (id, scroller) = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                })
                .expect("table viewport");
            let _ = id;
            let pad = scroller.padding_abs();
            assert_eq!(
                scroller.content_size.width, pad.width,
                "a fitting table fills the viewport exactly with no rounded sliver"
            );
            assert!(scroller.content_size.width <= pad.width + 1);
            assert!(
                table_scrollbar_nodes(d).is_none(),
                "a fitting table shows no scrollbar"
            );
        });

        let cells: Vec<String> = (0..8)
            .map(|column| format!("列{column} {}", "長いセルの内容".repeat(8)))
            .collect();
        let header = (0..8)
            .map(|column| format!("見出し{column}"))
            .collect::<Vec<_>>()
            .join(" | ");
        let body = cells.join(" | ");
        let separators = (0..8).map(|_| "---").collect::<Vec<_>>().join(" | ");
        let source = format!("| {header} |\n| {separators} |\n| {body} |\n");
        let wide = Proof::new();
        wide.source.set(source);
        let mut ui = mount(wide.clone());
        ui.update();
        let (scroll_node, max_scroll, track, thumb) = with_doc(|d| {
            let (scroll_id, node) = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                })
                .expect("horizontal table scroller");
            let max_scroll = node.content_size.width - node.padding_abs().width;
            let (track, thumb) = table_scrollbar_nodes(d).expect("scrollbar track and thumb");
            (scroll_id, max_scroll, track, thumb)
        });
        assert!(
            max_scroll >= 800,
            "an eight-column table keeps its readable column widths and scrolls far: {max_scroll}"
        );
        let widths: Vec<i32> = with_doc(|d| {
            (0..8)
                .map(|column| {
                    let field = wide.cells.borrow()[4 + column].get().expect("body cell");
                    let wrapper = d.nodes[field].parent.expect("cell wrapper");
                    d.nodes[wrapper].rect.width
                })
                .collect()
        });
        assert!(
            widths.iter().all(|&width| width >= 120),
            "each column keeps a readable minimum width: {widths:?}"
        );
        with_doc(|d| {
            let track_rect = d.window_rect(track).expect("track laid out");
            let thumb_rect = d.window_rect(thumb).expect("thumb laid out");
            assert!(
                thumb_rect.width < track_rect.width - 24,
                "a far-scrolling table shows a proportionally shorter thumb: {thumb_rect:?} in {track_rect:?}"
            );
        });
        ui.handle_event(WindowEvent::Scroll {
            position: cell_center(&wide, 0),
            delta_x: 100_000.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Wheel,
            phase: ScrollPhase::Single,
            time: 0,
        });
        ui.update();
        with_doc(|d| {
            assert_eq!(d.nodes[scroll_node].scroll.x, max_scroll);
        });
        let rightmost = wide.cells.borrow()[15].rect().expect("rightmost cell");
        with_doc(|d| {
            let node = &d.nodes[scroll_node];
            let pad = d.rect_to_window(node, node.padding_abs());
            assert!(
                rightmost.right() <= pad.right() + 1,
                "scrolling reaches the far-right column: {rightmost:?} in {pad:?}"
            );
            assert!(
                rightmost.right() >= pad.right() - 4,
                "the far-right column is fully visible at the end: {rightmost:?} in {pad:?}"
            );
        });
    }

    #[test]
    fn dragging_the_table_scrollbar_never_selects_table_or_editor_text() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | 末尾 |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        ui.update();
        proof.host.focus();
        ui.update();
        proof.editor.select(1, 3);
        ui.update();
        let host = proof.host.get().expect("editor host");
        let before_selection = selection(&proof);
        let before_doc_selection = with_doc(|d| d.state.selection);
        let (track, thumb) = with_doc(|d| {
            let (bar, thumb) = table_scrollbar_nodes(d).expect("scrollbar track and thumb");
            (
                d.window_rect(bar).expect("track laid out"),
                d.window_rect(thumb).expect("thumb laid out"),
            )
        });
        let y = track.y as f32 + track.height as f32 * 0.5;
        let start = PointF::new(thumb.x as f32 + thumb.width as f32 * 0.5, y);
        let end = PointF::new(track.right() as f32 - 1.0, y);
        press(&mut ui, start, 30);
        ui.handle_event(WindowEvent::PointerMoved {
            position: PointF::new((start.x + end.x) * 0.5, y),
            modifiers: Modifiers::default(),
        });
        ui.handle_event(WindowEvent::PointerMoved {
            position: end,
            modifiers: Modifiers::default(),
        });
        release(&mut ui, end, 35);
        ui.update();

        assert_eq!(
            selection(&proof),
            before_selection,
            "dragging the scrollbar leaves the editor selection untouched"
        );
        with_doc(|d| {
            assert_eq!(d.state.focused, Some(host), "the scrollbar takes no focus");
            assert_eq!(
                d.state.selection, before_doc_selection,
                "no document text selection starts from the scrollbar drag"
            );
            for reference in proof.cells.borrow().iter() {
                let Some(id) = reference.get() else {
                    continue;
                };
                assert_ne!(d.state.focused, Some(id), "no table cell gains focus");
                if let Some(edit) = d.nodes[id].edit() {
                    assert!(
                        !edit.has_selection(),
                        "no table cell text is selected by the drag"
                    );
                }
            }
        });
    }

    #[test]
    fn the_editor_and_table_cells_use_the_accent_caret() {
        let proof = Proof::new();
        proof
            .source
            .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
        let mut ui = mount(proof.clone());
        ui.update();
        proof.host.focus();
        ui.update();
        with_doc(|d| {
            let host = proof.host.get().expect("editor host");
            assert_eq!(d.nodes[host].computed.caret_color, Some(CARET));
            let field = proof.cells.borrow()[2].get().expect("cell field");
            assert_eq!(d.nodes[field].computed.caret_color, Some(CARET));
            assert_eq!(
                anti_webui::core::paint::caret_width(d),
                1,
                "the caret is one physical pixel wide at this scale"
            );
        });
    }

    #[test]
    fn an_editing_cell_stretches_to_a_wrapped_row_height() {
        let long = "折り返すセルの長いテキストを何度も繰り返す。".repeat(12);
        let proof = Proof::new();
        proof
            .source
            .set(format!("| 左 | 右 |\n| :--- | :--- |\n| 短い | {long} |\n"));
        let mut ui = mount(proof.clone());
        ui.update();
        click(&mut ui, cell_center(&proof, 2), 0);
        ui.update();
        let field = proof.cells.borrow()[2].get().expect("editing cell");
        with_doc(|d| {
            let wrapper = d.nodes[field].parent.expect("cell wrapper");
            let row = d.nodes[wrapper].parent.expect("table row");
            let field_rect = d.window_rect(field).expect("field laid out");
            let wrapper_rect = d.window_rect(wrapper).expect("wrapper laid out");
            let row_rect = d.window_rect(row).expect("row laid out");
            assert!(
                row_rect.height > (TYPE_SMALL * TABLE_CELL_LINE).ceil() as i32 + 4,
                "the neighboring cell wrapped: {row_rect:?}"
            );
            assert_eq!(
                field_rect.height, wrapper_rect.height,
                "the edit field fills its cell wrapper"
            );
            assert!(
                (field_rect.height - row_rect.height).abs() <= 1,
                "the edit field matches the wrapped row height: {field_rect:?} in {row_rect:?}"
            );
        });
    }

    #[test]
    fn table_cells_use_muted_text_and_semibold_headers() {
        let proof = Proof::new();
        let mut ui = mount(proof.clone());
        ui.update();
        let cells: Vec<NodeId> = proof
            .cells
            .borrow()
            .iter()
            .filter_map(|reference| reference.get())
            .collect();
        assert_eq!(cells.len(), 6, "SAMPLE has a 2-column, 3-row table");
        with_doc(|document| {
            for &cell in &cells[..2] {
                assert_eq!(
                    document.nodes[cell].computed.color, TEXT_MUTED,
                    "header text is muted like the mockup"
                );
                assert_eq!(
                    document.nodes[cell].computed.font_weight,
                    FontWeight::SEMIBOLD,
                    "the header row is semibold"
                );
                assert_eq!(document.nodes[cell].computed.font_size, 13.0);
            }
            for &cell in &cells[2..] {
                assert_eq!(
                    document.nodes[cell].computed.color, TEXT_MUTED,
                    "body cell text is muted like the mockup"
                );
                assert_eq!(
                    document.nodes[cell].computed.font_weight,
                    FontWeight::NORMAL
                );
                assert_eq!(document.nodes[cell].computed.font_size, 13.0);
            }
        });

        click(&mut ui, cell_center(&proof, 3), 0);
        ui.update();
        let focused_cell = proof.cells.borrow()[3].get().expect("body cell");
        with_doc(|document| {
            assert_eq!(document.state.focused, Some(focused_cell));
            assert_eq!(
                document.nodes[focused_cell].computed.color, TEXT,
                "the focused cell keeps readable text"
            );
        });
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

    const TRAILING_TABLE: &str = "| A | B |\n| :--- | :--- |\n| c | d |";

    /// Clicks the blank strip inside the trailing table row, just above the
    /// row's 6px bottom padding.
    fn click_trailing_table_margin(ui: &mut Ui, proof: &Proof) {
        let rows = displayed_rows(proof);
        let last = rows.len() - 1;
        assert_eq!(rows[last], "<block>", "the document ends in the table");
        let rect = row_rect(proof, last);
        click(
            ui,
            PointF::new(rect.x as f32 + 80.0, rect.bottom() as f32 - 14.0),
            50,
        );
    }

    /// Clicks the blank strip inside a document-start table row, just above
    /// the table's body.
    fn click_leading_table_margin(ui: &mut Ui, proof: &Proof) {
        let rows = displayed_rows(proof);
        assert_eq!(rows[0], "<block>", "the document starts with the table");
        let rect = row_rect(proof, 0);
        click(
            ui,
            PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
            50,
        );
    }

    #[test]
    fn clicking_below_a_trailing_table_inserts_and_focuses_an_empty_line() {
        let proof = Proof::new();
        proof.source.set(TRAILING_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        assert_eq!(
            proof.source.get_untracked(),
            TRAILING_TABLE,
            "showing a trailing table does not dirty the document"
        );
        assert_eq!(
            displayed_rows(&proof).len(),
            1,
            "the table is still the last row before the click"
        );

        click_trailing_table_margin(&mut ui, &proof);

        let expected = format!("{TRAILING_TABLE}\n");
        assert_eq!(proof.source.get_untracked(), expected);
        assert_eq!(
            selection(&proof),
            (expected.len(), expected.len()),
            "the caret lands on the inserted trailing line"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "the editor takes focus on the trailing line"
        );
        assert_eq!(
            displayed_rows(&proof).len(),
            2,
            "the table row is followed by the inserted empty-line row"
        );

        press_undo(&mut ui);
        assert_eq!(
            proof.source.get_untracked(),
            TRAILING_TABLE,
            "one undo removes the inserted empty line"
        );
    }

    #[test]
    fn down_from_the_last_table_row_commits_the_draft_and_appends_a_line() {
        let proof = Proof::new();
        proof.source.set(TRAILING_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);
        typ(&mut ui, "!");
        assert_eq!(
            proof.source.get_untracked(),
            TRAILING_TABLE,
            "the draft stays in the cell until it is committed"
        );

        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

        let expected = "| A | B |\n| :--- | :--- |\n| c | d! |\n";
        assert_eq!(proof.source.get_untracked(), expected);
        assert_eq!(selection(&proof), (expected.len(), expected.len()));
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "focus moves to the body editor"
        );

        press_undo(&mut ui);
        assert_eq!(
            proof.source.get_untracked(),
            "| A | B |\n| :--- | :--- |\n| c | d! |",
            "one undo removes only the inserted line, keeping the committed cell"
        );
    }

    #[test]
    fn clicking_below_a_trailing_table_commits_the_cell_draft_first() {
        let proof = Proof::new();
        proof.source.set(TRAILING_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);
        typ(&mut ui, "!");

        click_trailing_table_margin(&mut ui, &proof);

        assert_eq!(
            proof.source.get_untracked(),
            "| A | B |\n| :--- | :--- |\n| c | d! |\n"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
    }

    #[test]
    fn a_table_followed_by_a_body_line_keeps_its_normal_down_movement() {
        for source in [
            "| A | B |\n| :--- | :--- |\n| c | d |\nafter\n",
            "| A | B |\n| :--- | :--- |\n| c | d |\n",
        ] {
            let destination = source.find("after").unwrap_or(source.len());
            let proof = Proof::new();
            proof.source.set(source.to_owned());
            let mut ui = mount(proof.clone());
            click(&mut ui, cell_center(&proof, 3), 0);

            named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

            assert_eq!(
                proof.source.get_untracked(),
                source,
                "down does not insert a line when one follows the table"
            );
            assert_eq!(
                selection(&proof),
                (destination, destination),
                "down moves the caret to the existing following line"
            );
            assert_eq!(
                with_doc(|document| document.state.focused),
                proof.host.get()
            );
        }
    }

    #[test]
    fn a_saved_trailing_table_with_one_newline_exposes_a_clickable_empty_line() {
        let source = "| A | B |\n| :--- | :--- |\n| c | d |\n";
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let rows = displayed_rows(&proof);
        assert_eq!(
            rows,
            vec!["<block>".to_owned(), String::new()],
            "the saved trailing newline is still a body line below the table"
        );

        let empty_line = row_rect(&proof, 1);
        click(&mut ui, at(empty_line, 0.5, 0.5), 10);

        assert_eq!(
            proof.source.get_untracked(),
            source,
            "clicking the existing empty line does not edit"
        );
        assert_eq!(
            selection(&proof),
            (source.len(), source.len()),
            "the caret lands on the empty line after the table"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
    }

    #[test]
    fn down_from_the_last_table_row_moves_to_the_saved_empty_line_after_it() {
        let source = "| A | B |\n| :--- | :--- |\n| c | d |\n";
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);
        typ(&mut ui, "!");

        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

        let expected = "| A | B |\n| :--- | :--- |\n| c | d! |\n";
        assert_eq!(
            proof.source.get_untracked(),
            expected,
            "the draft is committed without adding another line"
        );
        assert_eq!(
            selection(&proof),
            (expected.len(), expected.len()),
            "the caret moves to the existing empty line"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
        assert_eq!(
            displayed_rows(&proof),
            vec!["<block>".to_owned(), String::new()],
            "no second empty line is inserted"
        );
    }

    #[test]
    fn down_does_not_escape_a_trailing_table_during_ime_preedit() {
        let proof = Proof::new();
        proof.source.set(TRAILING_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);
        start_preedit(&mut ui);

        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

        assert_eq!(proof.source.get_untracked(), TRAILING_TABLE);
        let cell = proof.cells.borrow()[3].get().expect("body cell");
        assert_eq!(
            with_doc(|document| document.state.focused),
            Some(cell),
            "preedit keeps the caret in the cell"
        );
    }

    #[test]
    fn a_trailing_table_escapes_inside_an_embedded_editor() {
        let proof = Proof::new();
        proof.source.set(TRAILING_TABLE.to_owned());
        let mut ui = mount_embed_editor(proof.clone());

        click_trailing_table_margin(&mut ui, &proof);
        assert_eq!(proof.source.get_untracked(), format!("{TRAILING_TABLE}\n"));
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );

        // The same escape is available from the last row's cell.
        press_undo(&mut ui);
        click(&mut ui, cell_center(&proof, 3), 100);
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), format!("{TRAILING_TABLE}\n"));
    }

    const ARROW_TABLE: &str = "| A | B |\n| :--- | :--- |\n| a | b |\n| c | d |\n";

    #[test]
    fn up_from_a_document_start_header_commits_the_draft_and_inserts_a_leading_line() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 0), 0);
        set_cell_caret(&proof, 0, 1, 1);
        typ(&mut ui, "X");
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

        let committed = ARROW_TABLE.replacen("| A | B |", "| AX | B |", 1);
        let expected = format!("\n{committed}");
        assert_eq!(proof.source.get_untracked(), expected);
        assert_eq!(
            selection(&proof),
            (0, 0),
            "the caret lands on the inserted leading line"
        );
        assert!(focused_body(&proof));

        press_undo(&mut ui);
        assert_eq!(
            proof.source.get_untracked(),
            committed,
            "one undo removes only the inserted leading line, keeping the committed cell"
        );
    }

    #[test]
    fn clicking_above_a_document_start_table_inserts_and_focuses_a_leading_line() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        assert_eq!(
            proof.source.get_untracked(),
            ARROW_TABLE,
            "showing a document-start table does not insert a line"
        );
        assert_eq!(
            displayed_rows(&proof),
            vec!["<block>".to_owned(), String::new()]
        );

        click_leading_table_margin(&mut ui, &proof);

        assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
        assert_eq!(selection(&proof), (0, 0));
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
        assert_eq!(
            displayed_rows(&proof),
            vec![String::new(), "<block>".to_owned(), String::new()]
        );

        press_undo(&mut ui);
        assert_eq!(
            proof.source.get_untracked(),
            ARROW_TABLE,
            "one undo removes the inserted leading line"
        );
    }

    #[test]
    fn clicking_above_a_document_start_table_commits_the_cell_draft_first() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);
        typ(&mut ui, "!");
        assert!(
            with_doc(|d| d
                .nodes
                .values()
                .any(|n| n.visible && matches!(n.kind, NodeKind::Svg(_)))),
            "the table toolbar is visible while the cell is active"
        );

        click_leading_table_margin(&mut ui, &proof);

        assert_eq!(
            proof.source.get_untracked(),
            "\n| A | B |\n| :--- | :--- |\n| a | b! |\n| c | d |\n"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
        assert!(
            !with_doc(|d| {
                d.nodes
                    .values()
                    .any(|n| n.visible && matches!(n.kind, NodeKind::Svg(_)))
            }),
            "leaving the cell hides the table toolbar"
        );
    }

    #[test]
    fn leading_table_margin_ignores_modifiers_selection_and_ime_preedit() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        let rect = row_rect(&proof, 0);
        let point = PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0);

        click_with(
            &mut ui,
            point,
            PointerButton::Primary,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            0,
        );
        assert_eq!(proof.source.get_untracked(), ARROW_TABLE);

        proof.editor.select(1, 4);
        ui.update();
        click(&mut ui, point, 20);
        assert_eq!(
            proof.source.get_untracked(),
            ARROW_TABLE,
            "a text selection suppresses the leading margin click"
        );

        proof.editor.select(0, 0);
        ui.update();
        click(&mut ui, cell_center(&proof, 3), 40);
        start_preedit(&mut ui);
        click(&mut ui, point, 60);
        assert_eq!(
            proof.source.get_untracked(),
            ARROW_TABLE,
            "IME preedit suppresses the leading margin click"
        );
    }

    #[test]
    fn up_does_not_escape_a_document_start_table_during_ime_preedit() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 0), 0);
        start_preedit(&mut ui);

        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

        assert_eq!(proof.source.get_untracked(), ARROW_TABLE);
        let cell = proof.cells.borrow()[0].get().expect("header cell");
        assert_eq!(
            with_doc(|document| document.state.focused),
            Some(cell),
            "preedit keeps the caret in the header cell"
        );
    }

    #[test]
    fn a_leading_margin_is_absent_when_a_line_precedes_the_table() {
        let source = format!("before\n{ARROW_TABLE}");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        let table_row = displayed_rows(&proof)
            .iter()
            .position(|row| row == "<block>")
            .expect("table row");
        let rect = row_rect(&proof, table_row);
        click(
            &mut ui,
            PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
            0,
        );
        assert_eq!(
            proof.source.get_untracked(),
            source,
            "a table with a preceding line has no leading insertion margin"
        );
        assert!(!proof.source.get_untracked().starts_with('\n'));
    }

    #[test]
    fn a_document_start_table_escapes_inside_an_embedded_editor() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount_embed_editor(proof.clone());

        click_leading_table_margin(&mut ui, &proof);
        assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );

        press_undo(&mut ui);
        click(&mut ui, cell_center(&proof, 0), 100);
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
    }

    #[test]
    fn arrow_up_and_down_move_between_cells_and_commit_drafts() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 2), 0);
        set_cell_caret(&proof, 2, 1, 1);
        typ(&mut ui, "!");
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

        let after_up = source.replacen("| a | b |", "| a! | b |", 1);
        assert_eq!(proof.source.get_untracked(), after_up);
        assert_eq!(
            focused_cell(&proof),
            Some(0),
            "Up commits the draft and moves to the header row's same column"
        );

        click(&mut ui, cell_center(&proof, 3), 100);
        set_cell_caret(&proof, 3, 1, 1);
        typ(&mut ui, "?");
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

        let after_down = after_up.replacen("| b |", "| b? |", 1);
        assert_eq!(proof.source.get_untracked(), after_down);
        assert_eq!(
            focused_cell(&proof),
            Some(5),
            "Down commits the draft and moves to the next row's same column"
        );
    }

    #[test]
    fn up_from_the_header_escapes_to_the_line_before_the_table() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 0), 0);
        set_cell_caret(&proof, 0, 1, 1);
        typ(&mut ui, "X");
        set_cell_caret(&proof, 0, 0, 0);
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

        let expected = source.replacen("| A | B |", "| AX | B |", 1);
        assert_eq!(proof.source.get_untracked(), expected);
        assert_eq!(
            selection(&proof),
            ("before".len(), "before".len()),
            "Up leaves the caret at the end of the previous body line"
        );
        assert!(focused_body(&proof));
    }

    #[test]
    fn wrapped_cell_arrows_keep_moving_inside_until_the_visual_edge() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!("| H |\n| :--- |\n| {long} |\n| z |\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 1), 0);
        let middle = middle_cell_offset(&proof, 1);
        set_cell_caret(&proof, 1, middle, middle);
        ui.update();
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(1),
            "Up on a middle visual line stays in the cell"
        );
        assert_eq!(proof.source.get_untracked(), source);

        set_cell_caret(&proof, 1, middle, middle);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(1),
            "Down on a middle visual line stays in the cell"
        );
        assert_eq!(proof.source.get_untracked(), source);

        set_cell_caret(&proof, 1, 0, 0);
        ui.update();
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(0),
            "Up from the first visual line enters the header row"
        );

        click(&mut ui, cell_center(&proof, 1), 100);
        let end = cell_text(&proof, 1).len();
        set_cell_caret(&proof, 1, end, end);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "Down from the last visual line enters the next row"
        );
        assert_eq!(proof.source.get_untracked(), source);
    }

    #[test]
    fn left_and_right_move_between_cells_wrap_rows_and_commit_drafts() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 2), 0);
        set_cell_caret(&proof, 2, 1, 1);
        typ(&mut ui, "!");
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());

        let after_right = source.replacen("| a | b |", "| a! | b |", 1);
        assert_eq!(proof.source.get_untracked(), after_right);
        assert_eq!(focused_cell(&proof), Some(3));
        assert_eq!(
            cell_selection(&proof, 3),
            (0, 0),
            "Right commits and lands at the next cell's start"
        );

        typ(&mut ui, "?");
        set_cell_caret(&proof, 3, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        let after_left = after_right.replacen("| b |", "| ?b |", 1);
        assert_eq!(proof.source.get_untracked(), after_left);
        assert_eq!(focused_cell(&proof), Some(2));
        assert_eq!(
            cell_selection(&proof, 2),
            (2, 2),
            "Left commits and lands at the previous cell's end"
        );

        set_cell_caret(&proof, 2, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(1),
            "Left at column 0 wraps to the previous row's rightmost cell"
        );
        assert_eq!(
            cell_selection(&proof, 1),
            (1, 1),
            "the wrapped-to cell is entered at its end"
        );
        assert_eq!(proof.source.get_untracked(), after_left);

        set_cell_caret(&proof, 1, 1, 1);
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "Right at the rightmost column wraps to the next row's first cell"
        );
        assert_eq!(
            cell_selection(&proof, 2),
            (0, 0),
            "the wrapped-to cell is entered at its start"
        );
        assert_eq!(proof.source.get_untracked(), after_left);
    }

    #[test]
    fn horizontal_edges_escape_to_body_lines_or_stay_without_inserting() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 0), 0);
        set_cell_caret(&proof, 0, 0, 0);
        typ(&mut ui, "Z");
        set_cell_caret(&proof, 0, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        let after_top = source.replacen("| A | B |", "| ZA | B |", 1);
        assert_eq!(proof.source.get_untracked(), after_top);
        assert!(focused_body(&proof));
        assert_eq!(
            selection(&proof),
            ("before".len(), "before".len()),
            "Left from the top-left cell escapes to the previous line's end"
        );

        click(&mut ui, cell_center(&proof, 5), 100);
        set_cell_caret(&proof, 5, 1, 1);
        typ(&mut ui, "W");
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        let after_bottom = after_top.replacen("| c | d |", "| c | dW |", 1);
        assert_eq!(proof.source.get_untracked(), after_bottom);
        assert!(focused_body(&proof));
        let after_start = after_bottom.find("after").expect("body line after table");
        assert_eq!(
            selection(&proof),
            (after_start, after_start),
            "Right from the bottom-right cell escapes to the next line's start"
        );

        let trailing = format!("before\n{}", ARROW_TABLE.trim_end_matches('\n'));
        let proof = Proof::new();
        proof.source.set(trailing.clone());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 5), 200);
        set_cell_caret(&proof, 5, 1, 1);
        typ(&mut ui, "!");
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(
            proof.source.get_untracked(),
            trailing,
            "Right at a document-end table does not insert an empty line"
        );
        assert_eq!(focused_cell(&proof), Some(5));
        assert_eq!(cell_text(&proof, 5), "d!");
        assert_eq!(
            cell_selection(&proof, 5),
            (2, 2),
            "the caret and draft stay at the cell end"
        );
        assert!(
            !proof.editor.undo(),
            "staying at the trailing cell adds no undo step"
        );

        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 0), 300);
        set_cell_caret(&proof, 0, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), ARROW_TABLE);
        assert_eq!(focused_cell(&proof), Some(0));
        assert!(
            !proof.editor.undo(),
            "Left at the document-start cell adds no undo step"
        );
    }

    #[test]
    fn table_entry_target_line_is_the_entered_row() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let document = parse_document(&source).expect("document");
        let block = document
            .blocks
            .iter()
            .find(|block| matches!(block.kind, BlockKind::Table(_)))
            .expect("table block");
        assert_eq!(
            table_entry_target_line(block.start_line, block.end_line, true),
            block.end_line - 1,
            "up enters and reveals the last row"
        );
        assert_eq!(
            table_entry_target_line(block.start_line, block.end_line, false),
            block.start_line - 1,
            "down enters and reveals the header row"
        );
    }

    #[test]
    fn live_cell_focus_clears_a_stale_restore_before_rebuild() {
        let proof = Proof::new();
        proof.source.set(ARROW_TABLE.to_owned());
        let mut ui = mount(proof.clone());
        let references = proof.cells.borrow().clone();
        assert!(references.len() >= 2, "table cells built");
        let focus = CellFocus::new();
        let stale = CellKey { table: 0, index: 0 };
        let live = CellKey { table: 0, index: 1 };
        focus.register(stale, references[0]);
        focus.register(live, references[1]);
        references[1].focus();
        ui.update();
        assert_eq!(
            with_doc(|document| document.state.focused),
            references[1].get(),
            "the live cell owns focus"
        );

        focus.set_restore(Some(stale), Some(CellCaret::Start));
        focus.focus_key_with_caret(live, Some(CellCaret::Start));
        assert_eq!(
            focus.restore.get(),
            None,
            "a successful live focus clears the old restore"
        );
        assert_eq!(focus.restore_caret.get(), None);

        // A later rebuild may still register the old cell; the cleared restore
        // must not pull focus back to it.
        focus.restore_after_rebuild(stale, references[0]);
        ui.update();
        assert_eq!(
            with_doc(|document| document.state.focused),
            references[1].get(),
            "the stale cell does not steal focus on rebuild"
        );
    }

    #[test]
    fn body_arrows_enter_the_adjacent_table_on_the_visual_edge() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        proof.host.focus();
        let before_end = source.find('\n').expect("line before the table");
        proof.editor.select(before_end, before_end);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(0),
            "Down from the line above enters the header row's first cell"
        );
        assert_eq!(cell_selection(&proof, 0), (0, 0));
        assert_eq!(proof.source.get_untracked(), source);

        proof.host.focus();
        let after_start = source.find("after").expect("line after the table");
        proof.editor.select(after_start, after_start);
        ui.update();
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(4),
            "Up from the line below enters the last row's first cell"
        );
        assert_eq!(cell_selection(&proof, 4), (0, 0));
        assert_eq!(proof.source.get_untracked(), source);

        let long = "長い本文行のテキスト".repeat(30);
        let wrapped = format!("{long}\n{ARROW_TABLE}{long}\n");
        let proof = Proof::new();
        proof.source.set(wrapped.clone());
        let mut ui = mount(proof.clone());

        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert!(
            focused_body(&proof),
            "Down on the first visual line of a wrapped line does not enter the table"
        );
        assert_eq!(focused_cell(&proof), None);

        proof.host.focus();
        let before_end = long.len();
        proof.editor.select(before_end, before_end);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(0),
            "Down on the last visual line of the line above enters the header"
        );

        proof.host.focus();
        let below_start = wrapped.find(ARROW_TABLE).expect("table start") + ARROW_TABLE.len();
        proof.editor.select(below_start, below_start);
        ui.update();
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(4),
            "Up on the first visual line of the line below enters the last row"
        );

        proof.host.focus();
        proof.editor.select(wrapped.len(), wrapped.len());
        ui.update();
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert!(
            focused_body(&proof),
            "Up on a later visual line of the wrapped line below does not enter the table"
        );
        assert_eq!(focused_cell(&proof), None);
        assert_eq!(proof.source.get_untracked(), wrapped);
    }

    #[test]
    fn arrow_cell_moves_do_not_dirty_the_buffer_or_add_undo() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());

        click(&mut ui, cell_center(&proof, 2), 0);
        set_cell_caret(&proof, 2, 1, 1);
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(3));
        set_cell_caret(&proof, 3, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(2));
        set_cell_caret(&proof, 2, 0, 0);
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(0));
        set_cell_caret(&proof, 0, 1, 1);
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(1));
        set_cell_caret(&proof, 1, 1, 1);
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(3));
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(1));

        proof.host.focus();
        let before_end = source.find('\n').expect("line before table");
        proof.editor.select(before_end, before_end);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(0));
        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert!(focused_body(&proof));

        assert_eq!(proof.source.get_untracked(), source);
        assert!(
            !proof.editor.undo(),
            "moving between cells and body lines records no undo step"
        );
    }

    #[test]
    fn arrows_do_not_move_cells_during_ime_selection_editing_or_shift() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 2), 0);
        set_cell_caret(&proof, 2, 1, 1);
        start_preedit(&mut ui);
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "IME preedit keeps every arrow in the composing cell"
        );
        assert_eq!(proof.source.get_untracked(), source);

        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 2), 100);
        for key in [
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
        ] {
            set_cell_caret(&proof, 2, 0, 2);
            named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_cell(&proof),
                Some(2),
                "a non-collapsed selection does not move between cells"
            );
        }
        assert_eq!(proof.source.get_untracked(), source);

        set_cell_caret(&proof, 2, 1, 1);
        typ(&mut ui, "x");
        let draft = cell_text(&proof, 2);
        assert!(draft.len() > 1, "typing created an uncommitted draft");
        set_cell_caret(&proof, 2, 1, 1);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "Left and Right inside the draft text keep editing the same cell"
        );
        assert_eq!(proof.source.get_untracked(), source);

        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 2), 200);
        set_cell_caret(&proof, 2, 0, 0);
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowDown),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "Shift+ArrowDown extends a cell selection instead of moving rows"
        );
        assert_eq!(proof.source.get_untracked(), source);

        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let before_end = source.find('\n').expect("line before table");
        proof.editor.select(before_end, before_end);
        ui.update();
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowDown),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        assert!(
            focused_body(&proof),
            "Shift+ArrowDown in body text does not enter the table"
        );
        assert_eq!(focused_cell(&proof), None);

        proof.host.focus();
        proof.editor.select(before_end, before_end);
        ui.update();
        start_preedit(&mut ui);
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert!(
            focused_body(&proof),
            "body IME preedit keeps the arrow out of an adjacent table"
        );
        assert_eq!(focused_cell(&proof), None);
    }

    #[test]
    fn moving_between_wide_table_cells_scrolls_the_target_into_view() {
        let long = "長い列のテキスト".repeat(30);
        let source = format!(
            "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
        );
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 5), 0);

        for column in 0..4 {
            let index = 5 + column;
            assert_eq!(focused_cell(&proof), Some(index));
            let end = cell_text(&proof, index).len();
            set_cell_caret(&proof, index, end, end);
            ui.update();
            named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        }
        assert_eq!(focused_cell(&proof), Some(9));
        ui.update();
        ui.update();

        let (scroll_node, target) = with_doc(|document| {
            let (id, _) = document
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .expect("horizontal table scroller");
            let target = proof.cells.borrow()[9].get().expect("rightmost cell");
            (id, target)
        });
        with_doc(|document| {
            let scroller = &document.nodes[scroll_node];
            assert!(
                scroller.scroll.x > 0,
                "moving right in a wide table scrolls it horizontally"
            );
            let pad = document.rect_to_window(scroller, scroller.padding_abs());
            let cell = document
                .window_rect(target)
                .expect("rightmost cell laid out");
            assert!(
                cell.x >= pad.x - 1 && cell.right() <= pad.right() + 1,
                "the destination cell is visible in the viewport: {cell:?} in {pad:?}"
            );
        });
    }

    #[test]
    fn arrows_move_between_table_cells_inside_an_embedded_editor() {
        let source = format!("before\n{ARROW_TABLE}after\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount_embed_editor(proof.clone());

        click(&mut ui, cell_center(&proof, 2), 0);
        set_cell_caret(&proof, 2, 1, 1);
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
        assert_eq!(focused_cell(&proof), Some(3));
        assert_eq!(cell_selection(&proof, 3), (0, 0));
        assert_eq!(proof.source.get_untracked(), source);

        click(&mut ui, cell_center(&proof, 0), 100);
        set_cell_caret(&proof, 0, 0, 0);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        assert!(
            focused_body(&proof),
            "the embedded editor's own body takes focus at the previous line"
        );
        assert_eq!(selection(&proof), ("before".len(), "before".len()));
        assert_eq!(proof.source.get_untracked(), source);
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
        assert!(after.contains("| x\\ | b |"), "{after}");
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
    fn body_and_headings_follow_the_mockups_type_scale() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n# H1\n\n## H2\n\n### H3\n\n#### H4\n\nbody".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let size = |wanted: &str| {
            let host = proof.host.get().expect("editor node");
            with_doc(|d| {
                let mut stack = vec![host];
                while let Some(id) = stack.pop() {
                    if let NodeKind::Text(t) = &d.nodes[id].kind
                        && t.text.trim_end() == wanted
                    {
                        return d.nodes[id].computed.font_size;
                    }
                    stack.extend(d.nodes[id].children.iter().copied());
                }
                panic!("{wanted} drawn");
            })
        };
        assert_eq!(size("intro"), 15.0, "body is 15px");
        assert_eq!(size("body"), 15.0, "body is 15px");
        assert_eq!(size("H1"), 24.0, "h1 is 24px");
        assert_eq!(size("H2"), 19.0, "h2 is 19px");
        assert_eq!(size("H3"), 16.0, "h3 is 16px");
        assert_eq!(size("H4"), 16.0, "level 4 shares h3");
    }

    fn find_text_containing(proof: &Proof, needle: &str) -> Option<anti_webui::core::tree::NodeId> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text.contains(needle)
                {
                    return Some(id);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    fn rich_span_colors(proof: &Proof, needle: &str) -> Vec<Color> {
        let node = find_text_containing(proof, needle)
            .unwrap_or_else(|| panic!("no text node containing {needle:?}"));
        with_doc(|d| {
            let NodeKind::Text(t) = &d.nodes[node].kind else {
                panic!("the node is text");
            };
            t.rich
                .as_ref()
                .unwrap_or_else(|| panic!("{needle:?} is rich text"))
                .spans
                .iter()
                .filter_map(|span| span.style.color)
                .collect()
        })
    }

    fn wait_for_grammar(ui: &mut Ui, language: &str, code: &str) {
        let initially_ready = !crate::syntax::highlight(language, code).is_empty();
        let before = crate::syntax::ready_count();
        let _ = crate::syntax::highlight(language, code);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            anti_webui::core::channel::pump();
            ui.update();
            if !crate::syntax::highlight(language, code).is_empty()
                && (initially_ready || crate::syntax::ready_count() > before)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the {language} grammar did not compile"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Drain the ready notification into the editor's redecorate effect too.
        anti_webui::core::channel::pump();
        ui.update();
    }

    #[test]
    fn a_closed_rust_block_uses_the_tree_sitter_palette_after_its_grammar_arrives() {
        let rust = "/* first line\n   second line */\n// comment\nfn main() {\n    let value: usize = 42;\n    let text = \"hello\";\n}\n";
        let proof = Proof::new();
        proof
            .source
            .set(format!("intro\n\n```rust\n{rust}```\n\nafter\n"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        wait_for_grammar(&mut ui, "rust", rust);
        let p = crate::syntax::palette();
        let main = rich_span_colors(&proof, "fn main() {");
        assert!(main.contains(&p.keyword), "{main:?}");
        assert!(main.contains(&p.function), "{main:?}");
        let comment_line = rich_span_colors(&proof, "second line */");
        assert!(
            comment_line.contains(&p.comment),
            "multi-line comments keep their colour on later lines: {comment_line:?}"
        );
        let number_line = rich_span_colors(&proof, "let value: usize = 42;");
        assert!(number_line.contains(&p.kind), "{number_line:?}");
        assert!(number_line.contains(&p.number), "{number_line:?}");
        let string_line = rich_span_colors(&proof, "let text = \"hello\";");
        assert!(string_line.contains(&p.string), "{string_line:?}");
    }

    #[test]
    fn an_editing_rust_code_block_colours_its_lines_through_line_look() {
        let rust = "fn main() {\n    let value: usize = 42;\n}\n";
        let source = format!("intro\n\n```rust\n{rust}```\n");
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let at = source.find("let value").unwrap();
        proof.editor.select(at, at);
        ui.update();

        wait_for_grammar(&mut ui, "rust", rust);
        let p = crate::syntax::palette();
        let main = rich_span_colors(&proof, "fn main() {");
        assert!(main.contains(&p.keyword), "{main:?}");
        let value_line = rich_span_colors(&proof, "let value: usize = 42;");
        assert!(value_line.contains(&p.kind), "{value_line:?}");
        assert!(value_line.contains(&p.number), "{value_line:?}");
    }

    #[test]
    fn a_ledger_snippet_fence_preview_uses_the_syntax_palette() {
        let ledger =
            "; comment\n2026-12-16 * 買い物\n    Expenses:Food   $10.00\n    Assets:Cash\n";
        let source = format!("intro\n\n!```hledger|ledger\n{ledger}```\n");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        wait_for_grammar(&mut ui, "ledger", ledger);

        let p = crate::syntax::palette();
        let comment = rich_span_colors(&proof, "; comment");
        assert!(comment.contains(&p.comment), "{comment:?}");
        let expense = rich_span_colors(&proof, "Expenses:Food");
        assert!(expense.contains(&p.property), "account: {expense:?}");
        assert!(expense.contains(&p.number), "amount: {expense:?}");
        let cash = rich_span_colors(&proof, "Assets:Cash");
        assert!(cash.contains(&p.property), "account: {cash:?}");
    }

    #[test]
    fn a_closed_nix_block_uses_the_tree_sitter_palette_after_its_grammar_arrives() {
        let nix = "{ pkgs ? import <nixpkgs> {} }:\nlet\n  # greeting comment\n  name = \"folio\";\n  path = ./flake.nix;\n  built = builtins.toString 42;\nin {\n  inherit name;\n  message = \"Hello ${name}!\";\n  value = built;\n}\n";
        let proof = Proof::new();
        proof.source.set(format!("intro\n\n```nix\n{nix}```\n"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        wait_for_grammar(&mut ui, "nix", nix);

        let p = crate::syntax::palette();
        let keyword = rich_span_colors(&proof, "let");
        assert!(keyword.contains(&p.keyword), "let: {keyword:?}");
        let comment = rich_span_colors(&proof, "# greeting comment");
        assert!(comment.contains(&p.comment), "comment: {comment:?}");
        let string = rich_span_colors(&proof, "name = \"folio\";");
        assert!(string.contains(&p.string), "string: {string:?}");
        let path = rich_span_colors(&proof, "path = ./flake.nix;");
        assert!(path.contains(&p.escape), "path: {path:?}");
        let builtins = rich_span_colors(&proof, "builtins.toString 42;");
        assert!(builtins.contains(&p.constant), "builtins: {builtins:?}");
        assert!(
            builtins.contains(&p.function),
            "builtin function: {builtins:?}"
        );
        assert!(builtins.contains(&p.number), "number: {builtins:?}");
        let property = rich_span_colors(&proof, "inherit name;");
        assert!(property.contains(&p.property), "property: {property:?}");
        let interpolation = rich_span_colors(&proof, "message = \"Hello ${name}!\";");
        assert!(
            interpolation.contains(&p.string),
            "interpolation string: {interpolation:?}"
        );
        assert!(
            interpolation.contains(&p.punctuation),
            "interpolation delimiter: {interpolation:?}"
        );
        assert!(
            interpolation.iter().any(|&color| {
                color == p.variable || color == p.property || color == p.operator
            }),
            "interpolation value: {interpolation:?}"
        );
    }

    #[test]
    fn closed_code_block_away_from_caret_keeps_its_chrome_and_line_numbers() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "<block>", "the opening fence is the header row");
        assert_eq!(rows[3], "fn main() {}");
        assert_eq!(rows[4], "let x = 1;");
        assert_eq!(rows[5], "<block>", "the closing fence is the footer row");

        let texts = text_nodes(&proof);
        let trimmed: Vec<&str> = texts.iter().map(|text| text.trim_end()).collect();
        assert!(trimmed.contains(&"rust"), "{texts:?}");
        assert!(trimmed.contains(&"1"), "{texts:?}");
        assert!(trimmed.contains(&"2"), "{texts:?}");
        assert!(trimmed.contains(&"fn main() {}"), "{texts:?}");
        assert!(trimmed.contains(&"let x = 1;"), "{texts:?}");
        assert!(!texts.iter().any(|text| text.contains("```")), "{texts:?}");
        assert_eq!(
            text_font_family(&proof, "fn main() {}"),
            Some(crate::fonts().1.clone()),
            "the rendered code uses the mono font"
        );
    }

    #[test]
    fn clicking_the_code_fence_header_and_footer_reveals_their_source_lines() {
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
            "clicking the header places the caret on the opening fence"
        );

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "```rust");
        assert_eq!(rows[3], "fn main() {}");
        assert_eq!(rows[4], "let x = 1;");
        assert_eq!(
            rows[5], "<block>",
            "the closing fence stays the footer until it is clicked"
        );
        assert_eq!(
            text_font_family(&proof, "let x = 1;"),
            Some(crate::fonts().1.clone()),
            "editable code lines use the mono font"
        );

        let footer = row_rect(&proof, 5);
        click(&mut ui, at(footer, 0.5, 0.5), 10);
        let close = source.rfind("```").unwrap();
        assert_eq!(
            selection(&proof),
            (close, close),
            "clicking the footer places the caret on the closing fence"
        );
        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "<block>");
        assert_eq!(rows[5], "```");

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
            "leaving the opening fence turns it back into the header"
        );
        assert_eq!(displayed_rows(&proof)[5], "<block>");
    }

    #[test]
    fn code_fence_caret_motion_keeps_frame_line_numbers_and_geometry() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows_before = displayed_rows(&proof);
        let rects_before = (
            row_rect(&proof, 2),
            row_rect(&proof, 3),
            row_rect(&proof, 4),
            row_rect(&proof, 5),
        );
        let text_before = (line_text_rect(&proof, 3), line_text_rect(&proof, 4));
        let after_block_before = row_rect(&proof, 6);
        let number_before = find_text_node(&proof, "1").expect("line number 1");
        let number_rect_before = with_doc(|d| d.window_rect(number_before).expect("laid out"));
        assert!(
            find_text_node(&proof, "rust").is_some(),
            "the header keeps its language label"
        );
        assert!(
            find_text_node(&proof, &icons::CONTENT_COPY.ch.to_string()).is_some(),
            "the header keeps its copy control"
        );

        let body = source.find("let x = 1;").unwrap() + 3;
        proof.editor.select(body, body);
        ui.update();
        assert_eq!(
            displayed_rows(&proof),
            rows_before,
            "the caret inside the body keeps every row"
        );
        assert_eq!(
            rects_before,
            (
                row_rect(&proof, 2),
                row_rect(&proof, 3),
                row_rect(&proof, 4),
                row_rect(&proof, 5),
            ),
            "entering the code body does not move or resize the block"
        );
        assert_eq!(
            text_before,
            (line_text_rect(&proof, 3), line_text_rect(&proof, 4),),
            "the code text stays at the same x and y"
        );
        let number_after = find_text_node(&proof, "1").expect("line number 1");
        assert_eq!(
            number_rect_before,
            with_doc(|d| d.window_rect(number_after).expect("laid out")),
            "line numbers stay aligned while editing"
        );
        assert!(
            find_text_node(&proof, "rust").is_some(),
            "the header survives while editing the body"
        );
        assert!(find_text_node(&proof, "2").is_some());

        // The raw opening and closing fence lines remain editable, at the same
        // header/footer heights as the frames they replace.
        let open = source.find("```rust").unwrap();
        proof.editor.select(open + 1, open + 1);
        ui.update();
        assert_eq!(displayed_rows(&proof)[2], "```rust");
        assert_eq!(
            row_rect(&proof, 3),
            rects_before.1,
            "editing the opening fence does not move the code below it"
        );
        assert_eq!(
            row_rect(&proof, 5),
            rects_before.3,
            "the footer keeps its place while the opening fence is edited"
        );

        let close = source.rfind("```").unwrap();
        proof.editor.select(close + 1, close + 1);
        ui.update();
        assert_eq!(displayed_rows(&proof)[5], "```");
        assert_eq!(
            row_rect(&proof, 6),
            after_block_before,
            "editing the closing fence keeps the following line in place"
        );
        assert_eq!(row_rect(&proof, 3), rects_before.1);

        proof.editor.select(0, 0);
        ui.update();
        assert_eq!(displayed_rows(&proof), rows_before);
        assert_eq!(
            row_rect(&proof, 5),
            rects_before.3,
            "leaving the fence restores the same geometry"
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
    fn code_block_copy_button_is_always_visible_and_copies_the_body() {
        let proof = Proof::new();
        let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let copy_icon = icons::CONTENT_COPY.ch.to_string();
        let icon_node =
            find_text_node(&proof, &copy_icon).expect("copy icon is visible without hover");
        let button_rect = with_doc(|d| {
            let mut id = icon_node;
            while d.nodes[id].listeners.click.is_none() {
                id = d.nodes[id].parent.expect("copy button listens for clicks");
            }
            d.window_rect(id).expect("copy button laid out")
        });
        let point = at(button_rect, 0.5, 0.5);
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
            find_text_node(&proof, &copy_icon).is_some(),
            "the copy button stays visible when the pointer leaves"
        );
    }

    fn page_embed(id: &str) -> EmbedRef {
        EmbedRef::Page(LinkTarget {
            raw: format!("id:{id}"),
            id: Some(id.to_owned()),
            title: None,
            fragment: None,
            label: None,
        })
    }

    fn resolved(id: &str, title: &str, body: &str) -> EmbedState {
        EmbedState::Resolved(EmbedContent {
            id: id.to_owned(),
            title: title.to_owned(),
            kind: "page".to_owned(),
            language: String::new(),
            body: body.to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        })
    }

    fn attachment_embed(id: &str, name: &str, bytes: Option<Vec<u8>>) -> EmbedState {
        EmbedState::Resolved(EmbedContent {
            id: id.to_owned(),
            title: name.to_owned(),
            kind: "attachment".to_owned(),
            language: String::new(),
            body: String::new(),
            partial: false,
            attachment: Some(AttachmentContent {
                name: name.to_owned(),
                media_type: "image/png".to_owned(),
                hash: format!("{:064x}", 1),
                binding: String::new(),
                width: Some(4),
                height: Some(3),
                bytes: bytes.map(|bytes| Arc::from(bytes.into_boxed_slice())),
                failure: None,
            }),
            ..EmbedContent::default()
        })
    }

    fn tiny_png() -> Vec<u8> {
        let mut png = vec![0u8; 33];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&4u32.to_be_bytes());
        png[20..24].copy_from_slice(&3u32.to_be_bytes());
        png
    }

    fn image_node(proof: &Proof) -> Option<anti_webui::core::tree::NodeId> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if matches!(d.nodes[id].kind, NodeKind::Image(_)) {
                    return Some(id);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    fn click_text_node(ui: &mut Ui, proof: &Proof, glyph: &str) -> RectI {
        let icon_node = find_text_node(proof, glyph).expect("the icon is drawn");
        let rect = with_doc(|d| {
            let mut id = icon_node;
            while d.nodes[id].listeners.click.is_none() {
                id = d.nodes[id].parent.expect("the icon sits in a button");
            }
            d.window_rect(id).expect("the button is laid out")
        });
        click(ui, at(rect, 0.5, 0.5), 0);
        rect
    }

    fn more_button_rect(proof: &Proof) -> RectI {
        let icon_node = find_text_node(proof, &icons::MORE_HORIZ.ch.to_string())
            .expect("the more icon is drawn");
        with_doc(|d| {
            let mut id = icon_node;
            while d.nodes[id].listeners.click.is_none() {
                id = d.nodes[id].parent.expect("the icon sits in a button");
            }
            d.window_rect(id).expect("the more button is laid out")
        })
    }

    fn assert_more_button_does_not_move(proof: Proof, menu_label: &str) {
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let before = more_button_rect(&proof);
        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
        let after = more_button_rect(&proof);
        assert_eq!(
            before, after,
            "opening the embed menu must not move or resize the more button"
        );
        assert!(
            text_nodes(&proof).iter().any(|text| text == menu_label),
            "the menu did not open: {:?}",
            text_nodes(&proof)
        );
    }

    fn drag_select_and_copy(ui: &mut Ui, proof: &Proof, needle: &str) -> String {
        let node = find_text_containing(proof, needle).expect("the selectable text");
        let rect = with_doc(|d| d.window_rect(node).expect("the text is laid out"));
        let from = PointF::new(
            rect.x as f32 + 1.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        );
        let to = PointF::new(rect.x as f32 + rect.width as f32 - 1.0, from.y);
        press(ui, from, 100);
        ui.handle_event(WindowEvent::PointerMoved {
            position: to,
            modifiers: Modifiers::default(),
        });
        release(ui, to, 105);
        ui.update();
        assert_ne!(
            with_doc(|d| d.state.focused),
            proof.host.get(),
            "the host editor must not take the selection"
        );
        let selected = with_doc(|d| {
            d.state
                .selection
                .map(|selection| anti_webui::core::text::selection::selected_text(d, &selection))
                .unwrap_or_default()
        });
        assert!(
            selected.contains(needle),
            "the drag selected {selected:?}, expected {needle:?}"
        );
        ui.take_requests();
        key(ui, Key::Character("c".into()), None, Modifiers::PRIMARY);
        ui.take_requests()
            .into_iter()
            .find_map(|request| match request {
                anti_webui::core::platform::PlatformRequest::SetClipboard {
                    kind: ClipboardKind::Clipboard,
                    text,
                } if text.contains(needle) => Some(text),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Ctrl+C did not copy the selected {selected:?}"))
    }

    #[test]
    fn an_embed_away_from_the_caret_is_one_block_and_the_caret_shows_its_source() {
        let proof = Proof::new();
        let source = "intro\n\n![[id:p2]]\n\nafter\n";
        proof.source.set(source.to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "referenced body"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "<block>", "the embed is one block row: {rows:?}");
        assert!(
            !rows.iter().any(|row| row.contains("![[")),
            "the source line is not a row: {rows:?}"
        );
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "Two"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "referenced body"),
            "{texts:?}"
        );

        let caret = source.find("![[id:p2]]").unwrap();
        proof.editor.select(caret, caret);
        ui.update();
        assert_eq!(
            displayed_rows(&proof)[2],
            "![[id:p2]]",
            "the caret's line shows the source"
        );
    }

    #[test]
    fn a_canonical_fence_embed_shows_its_label_and_body_and_a_page_embed_shows_no_label() {
        let id = "a".repeat(64);
        let proof = Proof::new();
        proof
            .source
            .set(format!("intro\n\n!```hledger|ledger||{id}\n```\n"));
        proof.resolver.insert(
            &EmbedRef::Fence {
                spec: FenceSpec {
                    preset: "hledger".to_owned(),
                    language: "ledger".to_owned(),
                    kinds: vec!["ledger".to_owned()],
                    id: Some(id.clone()),
                },
                body: String::new(),
            },
            EmbedState::Resolved(EmbedContent {
                id: id.clone(),
                title: "買い物ジャーナル".to_owned(),
                kind: "snippet".to_owned(),
                language: "ledger".to_owned(),
                body: "2026-11-16 買い物".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "ledger"), "{texts:?}");
        assert!(
            !texts.iter().any(|text| text == "買い物ジャーナル"),
            "a snippet fence has no title in its cap: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "2026-11-16 買い物"),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::CONTENT_COPY.ch.to_string()),
            "a snippet cap offers copy: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| *text == icons::OPEN_IN_NEW.ch.to_string()),
            "a snippet cap has no open button: {texts:?}"
        );

        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&proof);
        assert!(
            !texts.iter().any(|text| text == "ledger"),
            "a page embed carries no label: {texts:?}"
        );
    }

    #[test]
    fn an_unclosed_fence_embed_stays_editable_source() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n!```hledger|ledger\n2026-11-16 買い物\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let rows = displayed_rows(&proof);
        assert!(
            rows.iter().any(|row| row == "!```hledger|ledger"),
            "{rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row == "<block>"),
            "an unclosed embed fence stays editable source: {rows:?}"
        );
    }

    #[test]
    fn an_unresolved_embed_shows_the_quiet_placeholder_without_panicking() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:missing]]\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert_eq!(displayed_rows(&proof)[2], "<block>");
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "id:missing"), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::LINK_OFF.ch.to_string()),
            "the quiet row carries the unlink icon: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
            "the quiet row keeps the menu: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| *text == icons::WARNING.ch.to_string()),
            "the placeholder has no warning icon: {texts:?}"
        );
    }

    #[test]
    fn depth_four_falls_back_to_a_link_instead_of_a_block() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:a]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
        proof
            .resolver
            .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
        proof
            .resolver
            .insert(&page_embed("c"), resolved("c", "C", "![[id:d]]"));
        proof
            .resolver
            .insert(&page_embed("d"), resolved("d", "D", "deep"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        for title in ["A", "B", "C", "D"] {
            assert!(texts.iter().any(|text| text == title), "{title}: {texts:?}");
        }
        let expand = icons::EXPAND_MORE.ch.to_string();
        let blocks = texts.iter().filter(|text| *text == &expand).count();
        assert_eq!(
            blocks, 3,
            "a, b and the read-only depth-3 block c fold; d is a link: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| *text == icons::LINK.ch.to_string()),
            "the depth-4 fallback keeps a quiet embed icon: {texts:?}"
        );
    }

    #[test]
    fn a_depth_three_embed_offers_open_only() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:a]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
        proof
            .resolver
            .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
        proof
            .resolver
            .insert(&page_embed("c"), resolved("c", "C", "read only"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "C"), "{texts:?}");
        let count = |glyph: &str| texts.iter().filter(|text| *text == glyph).count();
        assert_eq!(
            count(&icons::EXPAND_MORE.ch.to_string()),
            3,
            "depth 3 still folds: {texts:?}"
        );
        assert_eq!(
            count(&icons::MORE_HORIZ.ch.to_string()),
            2,
            "depth 3 has no menu: {texts:?}"
        );
        assert_eq!(
            count(&icons::OPEN_IN_NEW.ch.to_string()),
            3,
            "every resolved embed still opens: {texts:?}"
        );
    }

    #[test]
    fn a_page_transclusion_of_a_snippet_shows_its_language_label_and_line_numbers() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:s1]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("s1"),
            EmbedState::Resolved(EmbedContent {
                id: "s1".to_owned(),
                title: "買い物ジャーナル".to_owned(),
                kind: "snippet".to_owned(),
                language: "ledger".to_owned(),
                body: "2026-11-16 買い物".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "ledger"), "{texts:?}");
        assert!(
            !texts.iter().any(|text| text == "買い物ジャーナル"),
            "a snippet has no title in its cap: {texts:?}"
        );
        assert!(texts.iter().any(|text| text == "1"), "{texts:?}");
    }

    #[test]
    fn a_multi_digit_snippet_preview_keeps_line_numbers_aligned() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:s1]]\n".to_owned());
        let body = (1..=12)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        proof.resolver.insert(
            &page_embed("s1"),
            EmbedState::Resolved(EmbedContent {
                id: "s1".to_owned(),
                title: "Journal".to_owned(),
                kind: "snippet".to_owned(),
                language: "ledger".to_owned(),
                body,
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        for wanted in ["1", "9", "10", "11", "12"] {
            assert!(
                texts.iter().any(|text| text == wanted),
                "missing line number {wanted}: {texts:?}"
            );
        }
        let one = find_text_node(&proof, "1").expect("line 1");
        let ten = find_text_node(&proof, "10").expect("line 10");
        with_doc(|document| {
            assert_eq!(
                document.nodes[one].computed.text_align,
                TextAlign::Right,
                "line numbers are right aligned"
            );
            assert_eq!(
                document.nodes[ten].computed.text_align,
                TextAlign::Right,
                "multi-digit line numbers are right aligned"
            );
            let one_width = document.window_rect(one).expect("line 1 laid out").width;
            let ten_width = document.window_rect(ten).expect("line 10 laid out").width;
            assert!(
                one_width > 12,
                "two-digit snippets widen the line-number box past the old 12px: {one_width}"
            );
            assert_eq!(
                ten_width, one_width,
                "every line number shares the same box width"
            );
        });
    }

    #[test]
    fn collapsing_an_embed_keeps_the_title_row_and_drops_the_body() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert!(
            text_nodes(&proof).iter().any(|text| text == "body text"),
            "the body is shown when expanded"
        );

        click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text == "Two"),
            "the title stays: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "body text"),
            "the body is gone: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::CHEVRON_RIGHT.ch.to_string()),
            "the toggle turns to the collapsed chevron: {texts:?}"
        );
    }

    #[test]
    fn collapsing_a_page_embed_hides_its_bracket() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let bracket_visible = || {
            with_doc(|document| {
                let mut stack: Vec<NodeId> = document.root.into_iter().collect();
                while let Some(id) = stack.pop() {
                    let computed = &document.nodes[id].computed;
                    if computed.border_left_width == EMBED_BRACKET_WIDTH
                        && computed.border_top_width == EMBED_BRACKET_WIDTH
                        && computed.border_bottom_width == EMBED_BRACKET_WIDTH
                    {
                        return Some(computed.display != Display::None);
                    }
                    stack.extend(document.nodes[id].children.iter().copied());
                }
                None
            })
        };
        assert_eq!(bracket_visible(), Some(true), "expanded shows the bracket");

        click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

        assert_eq!(
            bracket_visible(),
            Some(false),
            "a collapsed page embed keeps only its title row and hides the bracket"
        );
    }

    #[test]
    fn the_embed_fold_button_background_is_hover_only_in_both_states() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let glyph = icons::EXPAND_MORE.ch.to_string();
        let icon = find_text_node(&proof, &glyph).expect("fold icon");
        let button = with_doc(|document| {
            let mut id = icon;
            while document.nodes[id].listeners.click.is_none() {
                id = document.nodes[id].parent.expect("fold button");
            }
            id
        });
        let rect = with_doc(|document| document.window_rect(button).expect("laid out"));
        let background = || with_doc(|document| document.nodes[button].computed.background);
        assert_eq!(background(), Color::TRANSPARENT, "expanded rest has no box");
        hover_at(&mut ui, at(rect, 0.5, 0.5));
        assert_eq!(background(), SURFACE_HOVER, "expanded hover shows the box");
        click(&mut ui, at(rect, 0.5, 0.5), 0);
        assert_eq!(
            background(),
            SURFACE_HOVER,
            "the collapsed button keeps the same hover box while hovered"
        );
        hover_at(&mut ui, PointF::new(2.0, 898.0));
        assert_eq!(
            background(),
            Color::TRANSPARENT,
            "collapsed rest has no box either"
        );
    }

    #[test]
    fn the_open_button_asks_the_resolver_to_open_the_target() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        click_text_node(&mut ui, &proof, &icons::OPEN_IN_NEW.ch.to_string());
        assert_eq!(
            proof.resolver.opened(),
            vec![("p2".to_owned(), "Two".to_owned(), "page".to_owned())]
        );
        assert_eq!(
            selection(&proof),
            (0, 0),
            "clicking open does not move the editor caret"
        );
    }

    #[test]
    fn the_embed_menu_offers_open_and_no_reference_copy() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert!(
            !text_nodes(&proof).iter().any(|text| text == "参照をコピー"),
            "the menu starts closed"
        );

        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "ページで開く"), "{texts:?}");
        assert!(
            !texts.iter().any(|text| text == "参照をコピー"),
            "the embed menu follows the mockup and drops the copy item: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "リンク解除"),
            "the embed menu offers unlink: {texts:?}"
        );
    }

    #[test]
    fn opening_embed_menus_does_not_move_the_more_button() {
        let page = Proof::new();
        page.source.set("intro\n\n![[id:p2]]\n".to_owned());
        page.resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
        assert_more_button_does_not_move(page, "ページで開く");

        let snippet = Proof::new();
        snippet.source.set("intro\n\n![[id:s1]]\n".to_owned());
        snippet.resolver.insert(
            &page_embed("s1"),
            EmbedState::Resolved(EmbedContent {
                id: "s1".to_owned(),
                title: "Journal".to_owned(),
                kind: "snippet".to_owned(),
                language: "rust".to_owned(),
                body: "let x = 1;".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        assert_more_button_does_not_move(snippet, "ページで開く");

        let interpreter = Proof::new();
        interpreter
            .source
            .set("intro\n\n![wiki/backlinks()]\n".to_owned());
        interpreter.resolver.insert(
            &interpreter_embed("wiki/backlinks", ""),
            EmbedState::Resolved(EmbedContent {
                id: String::new(),
                title: "wiki/backlinks".to_owned(),
                kind: "interpreter".to_owned(),
                language: "text/plain".to_owned(),
                body: "linked pages".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        assert_more_button_does_not_move(interpreter, "参照をコピー");
    }

    #[test]
    fn unlinking_a_page_embed_keeps_a_normal_link_and_one_undo_restores_it() {
        let proof = Proof::new();
        let source = "intro\n\n  ![[id:p2|Two#sec]]\n";
        proof.source.set(source.to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
        click_text_node(&mut ui, &proof, "リンク解除");
        let unlinked = "intro\n\n  [[id:p2|Two#sec]]\n";
        assert_eq!(
            proof.source.get_untracked(),
            unlinked,
            "only the leading `!` is removed; indentation, label and fragment stay"
        );
        assert!(
            displayed_rows(&proof)[2] != "<block>",
            "the unlinked line is prose again: {:?}",
            displayed_rows(&proof)
        );

        let label_start = unlinked.find("Two#sec").unwrap();
        let body_now = proof.editor.text();
        assert_eq!(
            link_at(&body_now, label_start + 1).as_deref(),
            Some("id:p2"),
            "the unlinked line is a normal link in the body {:?}",
            body_now
        );
        assert!(
            !link_is_in_code_or_embed(&body_now, label_start + 1),
            "the unlinked line is not in an embed"
        );
        proof.host.focus();
        proof.editor.select(label_start, label_start);
        ui.update();
        let link = point_in_line_range(&proof, 2, label_start..label_start + "Two#sec".len());
        click(&mut ui, link, 10);
        let opened = proof.links.borrow();
        assert_eq!(opened.len(), 1, "the unlinked embed opens as a normal link");
        assert_eq!(opened[0].target, "id:p2");
        drop(opened);

        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(
            proof.source.get_untracked(),
            source,
            "one undo restores the embed"
        );
    }

    #[test]
    fn unlinking_a_snippet_fence_deletes_its_whole_block_and_one_undo_restores_it() {
        let proof = Proof::new();
        let source = "intro\n!```hledger|ledger\n2026-11-16 買い物\n```\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
        click_text_node(&mut ui, &proof, "リンク解除");
        assert_eq!(
            proof.source.get_untracked(),
            "intro\nafter\n",
            "the fence block's lines and newline are removed without leaving a blank line"
        );
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), source);
    }

    #[test]
    fn a_query_collection_renders_matches_in_order_and_quiet_states() {
        let item = |id: &str, title: &str, body: &str| CollectionItem {
            id: id.to_owned(),
            title: title.to_owned(),
            kind: "page".to_owned(),
            body: body.to_owned(),
            unreadable: false,
        };
        let query = EmbedRef::Query {
            text: "kind=wiki".to_owned(),
        };
        let proof = Proof::new();
        proof.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
        proof.resolver.insert(
            &query,
            EmbedState::Collection(CollectionContent {
                query: "kind=wiki".to_owned(),
                items: vec![item("a", "Alpha", "body A"), item("b", "Beta", "body B")],
                hidden: 2,
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&proof);
        for expected in ["Alpha", "body A", "Beta", "body B", "他 2 件"] {
            assert!(
                texts.iter().any(|text| text == expected),
                "missing {expected}: {texts:?}"
            );
        }
        let empty = Proof::new();
        empty.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
        empty.resolver.insert(
            &query,
            EmbedState::Collection(CollectionContent {
                query: "kind=wiki".to_owned(),
                items: Vec::new(),
                hidden: 0,
            }),
        );
        let mut ui = mount(empty.clone());
        empty.host.focus();
        empty.editor.select(0, 0);
        ui.update();
        assert!(
            text_nodes(&empty).iter().any(|text| text == "該当なし"),
            "{:?}",
            text_nodes(&empty)
        );

        let invalid = Proof::new();
        invalid
            .source
            .set("intro\n\n!{{ kind=wiki, user.score > 5 }}\n".to_owned());
        invalid.resolver.insert(
            &EmbedRef::Query {
                text: "kind=wiki, user.score > 5".to_owned(),
            },
            EmbedState::QueryInvalid,
        );
        let mut ui = mount(invalid.clone());
        invalid.host.focus();
        invalid.editor.select(0, 0);
        ui.update();
        assert!(
            text_nodes(&invalid)
                .iter()
                .any(|text| text == "条件が不正です"),
            "{:?}",
            text_nodes(&invalid)
        );

        let unreadable = Proof::new();
        unreadable
            .source
            .set("intro\n\n!{{ kind=wiki }}\n".to_owned());
        unreadable.resolver.insert(
            &query,
            EmbedState::Collection(CollectionContent {
                query: "kind=wiki".to_owned(),
                items: vec![CollectionItem {
                    id: "gone".to_owned(),
                    title: "Gone".to_owned(),
                    kind: "page".to_owned(),
                    body: String::new(),
                    unreadable: true,
                }],
                hidden: 0,
            }),
        );
        let mut ui = mount(unreadable.clone());
        unreadable.host.focus();
        unreadable.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&unreadable);
        assert!(texts.iter().any(|text| text == "Gone"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "読み込めません"),
            "{texts:?}"
        );
    }

    #[test]
    fn query_collection_renders_inline_markdown_without_the_source_markers() {
        let item = CollectionItem {
            id: "a".to_owned(),
            title: "Alpha".to_owned(),
            kind: "page".to_owned(),
            body: "[[id:abc|02:43]] **bold** `code`".to_owned(),
            unreadable: false,
        };
        let query = EmbedRef::Query {
            text: "kind=wiki".to_owned(),
        };
        let proof = Proof::new();
        proof.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
        proof.resolver.insert(
            &query,
            EmbedState::Collection(CollectionContent {
                query: "kind=wiki".to_owned(),
                items: vec![item],
                hidden: 0,
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text == "02:43 bold code"),
            "the item body is rendered as inline rich text: {texts:?}"
        );
        assert!(
            texts.iter().all(|text| {
                !text.contains("[[") && !text.contains("**") && !text.contains('`')
            }),
            "the inline source markers are hidden: {texts:?}"
        );
        let node = find_text_containing(&proof, "02:43").expect("the link label");
        let (selectable, has_code_background) = with_doc(|document| {
            let node = &document.nodes[node];
            let NodeKind::Text(text) = &node.kind else {
                panic!("the rendered link is text");
            };
            let spans = text.rich.as_ref().expect("rich text spans");
            (
                node.computed.user_select,
                spans
                    .spans
                    .iter()
                    .any(|span| span.style.background == Some(INLINE_CODE_BG)),
            )
        });
        assert_eq!(
            selectable,
            UserSelect::Text,
            "the rich preview keeps document text selection opt-in"
        );
        assert!(has_code_background, "inline code has its own background");
        assert!(
            rich_span_colors(&proof, "02:43").contains(&ACCENT),
            "the resolved link label keeps the accent colour"
        );
    }

    #[test]
    fn read_only_embed_body_and_cap_title_can_be_selected_and_copied() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("p2"),
            resolved("p2", "Copy Me", "[[id:abc|02:43]] **bold** `code`"),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let title = drag_select_and_copy(&mut ui, &proof, "Copy Me");
        assert!(title.contains("Copy Me"), "the cap title copied: {title:?}");

        let body = drag_select_and_copy(&mut ui, &proof, "02:43");
        assert!(body.contains("02:43"), "the body copied: {body:?}");
        assert!(
            !body.contains("[["),
            "the copied body is the rendered text: {body:?}"
        );
    }

    #[test]
    fn tapping_read_only_embed_bottom_padding_keeps_the_host_caret() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let body = find_text_containing(&proof, "body text").expect("the read-only body");
        let point = with_doc(|document| {
            let column = document.nodes[body]
                .parent
                .expect("the body line sits in its column");
            let rect = document
                .window_rect(column)
                .expect("the body column is laid out");
            PointF::new(
                rect.x as f32 + rect.width as f32 / 2.0,
                rect.y as f32 + rect.height as f32 - 4.0,
            )
        });
        click(&mut ui, point, 0);

        assert_eq!(
            selection(&proof),
            (0, 0),
            "the host caret does not jump to the embed source line"
        );
        assert_ne!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "the read-only body takes focus instead of the host editor"
        );
    }

    #[test]
    fn a_query_collection_is_source_while_the_caret_is_inside() {
        let proof = Proof::new();
        let source = "!{{ kind=wiki }}\n\nafter\n";
        proof.source.set(source.to_owned());
        let query = EmbedRef::Query {
            text: "kind=wiki".to_owned(),
        };
        proof.resolver.insert(
            &query,
            EmbedState::Collection(CollectionContent {
                query: "kind=wiki".to_owned(),
                items: vec![CollectionItem {
                    id: "a".to_owned(),
                    title: "Alpha".to_owned(),
                    kind: "page".to_owned(),
                    body: "body A".to_owned(),
                    unreadable: false,
                }],
                hidden: 0,
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert_eq!(
            displayed_rows(&proof)[0],
            "!{{ kind=wiki }}",
            "the caret line keeps the editable source"
        );
        assert!(!text_nodes(&proof).iter().any(|text| text == "Alpha"));

        let after = source.find("after").expect("after line");
        proof.editor.select(after, after);
        ui.update();
        assert_eq!(displayed_rows(&proof)[0], "<block>");
        assert!(text_nodes(&proof).iter().any(|text| text == "Alpha"));
    }

    #[test]
    fn a_query_at_the_depth_limit_shows_a_quiet_state() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:a]]\n".to_owned());
        proof
            .resolver
            .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
        proof
            .resolver
            .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
        proof
            .resolver
            .insert(&page_embed("c"), resolved("c", "C", "!{{ kind=wiki }}"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "深すぎる"), "{texts:?}");
    }

    #[test]
    fn unlinking_a_query_deletes_its_line_and_one_undo_restores_it() {
        let proof = Proof::new();
        let source = "intro\n!{{ tag:foo }}\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
        click_text_node(&mut ui, &proof, "リンク解除");
        assert_eq!(proof.source.get_untracked(), "intro\nafter\n");
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), source);
    }

    #[test]
    fn unlinking_an_interpreter_deletes_its_line_and_one_undo_restores_it() {
        let proof = Proof::new();
        let source = "intro\n![wiki/backlinks()]\nafter\n";
        proof.source.set(source.to_owned());
        proof.resolver.insert(
            &interpreter_embed("wiki/backlinks", ""),
            EmbedState::Resolved(EmbedContent {
                id: String::new(),
                title: "wiki/backlinks".to_owned(),
                kind: "interpreter".to_owned(),
                language: "text/plain".to_owned(),
                body: "linked pages".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
        click_text_node(&mut ui, &proof, "リンク解除");
        assert_eq!(proof.source.get_untracked(), "intro\nafter\n");
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), source);
    }

    #[test]
    fn unlink_embed_range_rejects_a_stale_block() {
        let body = "intro\n![[id:p2]]\n";
        let start = body.find("![[id:p2]]").unwrap();
        let source = "![[id:p2]]";
        assert_eq!(
            unlink_embed_range(body, start, source, true),
            Some(start..start + 1)
        );
        assert_eq!(
            unlink_embed_range("intro\n![[id:p3]]\n", start, source, true),
            None,
            "a changed block leaves the body alone"
        );
        assert_eq!(
            unlink_embed_range("intro\n  ![[id:p2]]\n", start, source, true),
            None,
            "a shifted block leaves the body alone"
        );
        assert_eq!(
            unlink_embed_range("intro\n![[id:p2]]\nafter\n", start, source, false),
            Some(start..start + source.len() + 1),
            "a non-page embed deletes its line including the newline"
        );
        let last = "intro\n![[id:p2]]";
        assert_eq!(
            unlink_embed_range(last, start, source, false),
            Some(start..last.len()),
            "a final line without a newline is deleted whole"
        );
    }

    #[test]
    fn link_at_reads_the_target_of_a_wiki_link_only() {
        let text = "a [[Folio]] b";
        assert_eq!(link_at(text, 5).as_deref(), Some("Folio"));
        assert_eq!(link_at(text, 0), None, "a plain byte is not a link");
        assert_eq!(link_at(text, 13), None, "past the link");
        let labelled = "a [[Folio|表示名]] b";
        let label = labelled.find("表示名").unwrap();
        assert_eq!(
            link_at(labelled, label + 1).as_deref(),
            Some("Folio"),
            "a labelled link resolves through its target"
        );
        assert_eq!(
            link_at("see https://example.org/x", 6),
            None,
            "a web link is not a wiki link"
        );
        assert_eq!(link_at("[[  ]]", 2), None, "an empty target");

        let editor = editor_ref();
        let hit = link_hit_at(text, 5, editor).expect("a wiki link");
        assert_eq!(hit.range, 2..11);
        assert_eq!(hit.target, "Folio");
        assert_eq!(hit.label, "Folio");
        assert_eq!(hit.source, "[[Folio]]");
        assert_eq!(hit.editor, editor, "the click keeps its source editor");

        let labelled = "a [[Folio|表示名]] b";
        let label = labelled.find("表示名").unwrap();
        let hit = link_hit_at(labelled, label + 1, editor).expect("a labelled wiki link");
        assert_eq!(hit.range, 2..labelled.find("]]").unwrap() + 2);
        assert_eq!(hit.target, "Folio");
        assert_eq!(hit.label, "表示名");
        assert_eq!(hit.source, "[[Folio|表示名]]");

        let bold = "**[[Folio]]**";
        let hit = link_hit_at(bold, 5, editor).expect("a link inside bold text");
        assert_eq!(hit.range, 2..11);
        assert_eq!(hit.source, "[[Folio]]");

        let empty_label = "a [[Folio|]] b";
        let hit = link_hit_at(empty_label, 5, editor).expect("an empty-label link");
        assert_eq!(
            hit.range,
            2..empty_label.find("]]").unwrap() + 2,
            "the empty-label pipe is part of the link range"
        );
        assert_eq!(hit.label, "Folio");
        assert_eq!(hit.source, "[[Folio|]]");

        let fragment = "a [[Dup#節]] b";
        let hit = link_hit_at(fragment, 5, editor).expect("a fragment link");
        assert_eq!(hit.target, "Dup#節");
        assert_eq!(hit.source, "[[Dup#節]]");
    }

    #[test]
    fn links_in_code_and_embed_blocks_are_not_activatable() {
        let code = "intro\n\n```rust\nlet link = \"[[Dup]]\";\n```\n";
        let at = code.find("[[Dup]]").unwrap() + 2;
        assert!(link_is_in_code_or_embed(code, at));
        assert!(!link_is_in_code_or_embed(code, code.find("intro").unwrap()));

        let embed = "![[Dup]]\n";
        let at = embed.find("[[Dup]]").unwrap() + 2;
        assert!(link_is_in_code_or_embed(embed, at));
    }

    #[test]
    fn link_decoration_resolves_aliases_and_heading_fragments() {
        let titles = title_set(["Folio".to_owned(), "別名".to_owned()]);
        let titles = titles.borrow();
        assert!(!link_is_missing("Folio", &titles));
        assert!(!link_is_missing("Folio#節", &titles));
        assert!(!link_is_missing("別名#節", &titles));
        assert!(!link_is_missing("id:abc#節", &titles));
        assert!(link_is_missing("未作成", &titles));
    }

    #[test]
    fn missing_links_use_a_quiet_dashed_underline_and_both_link_kinds_point() {
        let proof = Proof::new();
        proof.source.set("[[Missing]] and [[Folio]]\n".to_owned());
        let _ui = mount(proof.clone());
        let node = find_text_containing(&proof, "Missing").expect("the link text");
        let spans = with_doc(|d| {
            let NodeKind::Text(t) = &d.nodes[node].kind else {
                panic!("a text node");
            };
            let rich = t.rich.as_deref().expect("the styled link spans");
            let missing = t.text.find("Missing").expect("missing label");
            let resolved = t.text.find("Folio").expect("resolved label");
            let style_of = |at: usize| {
                rich.spans
                    .iter()
                    .find(|span| span.range.contains(&at))
                    .map(|span| {
                        (
                            span.style.color,
                            span.style.underline,
                            span.style.cursor,
                            span.dashed_underline,
                        )
                    })
                    .expect("a span at the glyph")
            };
            (style_of(missing), style_of(resolved))
        });
        assert_eq!(spans.0.0, Some(MISSING_BODY), "missing links are quieter");
        assert_eq!(spans.0.1, Some(true), "missing links are underlined");
        assert!(spans.0.3, "the missing underline is dashed");
        assert_eq!(
            spans.0.2,
            Some(Some(CursorIcon::Pointer)),
            "missing links point"
        );
        assert_eq!(spans.1.0, Some(ACCENT), "resolved links stay accent");
        assert_eq!(
            spans.1.2,
            Some(Some(CursorIcon::Pointer)),
            "resolved links point"
        );
        assert!(!spans.1.3, "resolved links have no dash mark");
    }

    #[test]
    fn a_single_click_navigates_a_link_even_when_its_markers_reveal_under_the_pointer() {
        let proof = Proof::new();
        proof.source.set("intro\n[[Folio|Label]]".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        // Inactive line hides `[[` and `|Folio`; press on the visible label.
        let label_start = proof.source.get_untracked().find("Label").unwrap();
        let link = point_in_line_range(&proof, 1, label_start..label_start + 5);
        click(&mut ui, link, 0);

        let opened = proof.links.borrow();
        assert_eq!(opened.len(), 1, "the first click opens the link");
        assert_eq!(opened[0].target, "Folio");
        assert_eq!(opened[0].gesture, LinkGesture::Current);
    }

    #[test]
    fn clicking_a_link_opens_it_with_the_click_gesture_and_a_plain_byte_does_not() {
        let proof = Proof::new();
        proof.source.set("[[Folio]]\nplain".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let link = point_in_line_range(&proof, 0, 2..7);
        click(&mut ui, link, 0);
        let opened = proof.links.borrow();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].target, "Folio");
        assert_eq!(opened[0].gesture, LinkGesture::Current);
        let clicked = opened[0].click.as_ref().expect("host body link location");
        assert_eq!(clicked.range, 0..9);
        assert_eq!(clicked.label, "Folio");
        assert_eq!(clicked.source, "[[Folio]]");
        drop(opened);

        proof.links.borrow_mut().clear();
        click_with(
            &mut ui,
            link,
            PointerButton::Primary,
            Modifiers::PRIMARY,
            100,
        );
        assert_eq!(proof.links.borrow().len(), 1);
        assert_eq!(proof.links.borrow()[0].target, "Folio");
        assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::Background);

        // Ctrl+Shift opens a foreground tab.
        proof.links.borrow_mut().clear();
        click_with(
            &mut ui,
            link,
            PointerButton::Primary,
            Modifiers::PRIMARY.with_shift(),
            200,
        );
        assert_eq!(proof.links.borrow().len(), 1);
        assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::NewTab);

        // Shift alone sends the page to another window (smart MRU send).
        proof.links.borrow_mut().clear();
        click_with(
            &mut ui,
            link,
            PointerButton::Primary,
            Modifiers::default().with_shift(),
            220,
        );
        assert_eq!(proof.links.borrow().len(), 1);
        assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::SendToWindow);

        proof.links.borrow_mut().clear();
        click(&mut ui, point_in_line_range(&proof, 1, 10..15), 300);
        assert!(
            proof.links.borrow().is_empty(),
            "a non-link byte must not navigate: {:?}",
            proof.links.borrow()
        );
    }

    /// A middle click (Linux/Wayland three-finger tap) opens the link in a
    /// background tab, the same as Ctrl/Cmd+click.
    #[test]
    fn a_middle_click_opens_a_background_tab() {
        let proof = Proof::new();
        proof.source.set("[[Folio]]\nplain".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let link = point_in_line_range(&proof, 0, 2..7);
        click_with(
            &mut ui,
            link,
            PointerButton::Middle,
            Modifiers::default(),
            0,
        );

        assert_eq!(proof.links.borrow().len(), 1);
        assert_eq!(proof.links.borrow()[0].target, "Folio");
        assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::Background);
    }

    fn interpreter_embed(provider: &str, args: &str) -> EmbedRef {
        EmbedRef::Interpreter {
            provider: provider.to_owned(),
            args: args.to_owned(),
        }
    }

    #[test]
    fn an_unresolved_interpreter_has_a_quiet_placeholder_without_a_menu() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n![wiki/backlinks()]\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "参照不可"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "wiki"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "backlinks"), "{texts:?}");
        assert!(
            !texts
                .iter()
                .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
            "an unresolved interpreter offers no menu: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| *text == icons::REFRESH.ch.to_string()),
            "an unresolved interpreter offers no rerun: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| {
                *text == icons::EXPAND_MORE.ch.to_string()
                    || *text == icons::CHEVRON_RIGHT.ch.to_string()
            }),
            "an unresolved interpreter has no fold chevron: {texts:?}"
        );
    }

    #[test]
    fn an_interpreter_depth_four_fallback_is_plain_text_not_a_link() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:p2#sec]]\n".to_owned());
        proof.resolver.insert(
            &EmbedRef::Page(LinkTarget {
                raw: "id:p2#sec".to_owned(),
                id: Some("p2".to_owned()),
                title: None,
                fragment: Some("sec".to_owned()),
                label: None,
            }),
            resolved("p2", "Two", "body\n\n![wiki/foo()]\n"),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let node = find_text_node(&proof, "wiki/foo").expect("the fallback text is drawn");
        with_doc(|document| {
            let color = document.nodes[node].computed.color;
            assert_eq!(
                color, TEXT_MUTED,
                "the fallback is quiet text, not an accent link"
            );
            let parent = document.nodes[node]
                .parent
                .expect("the fallback text has a wrapper");
            assert!(
                document.nodes[parent].listeners.click.is_none(),
                "the fallback wrapper does not open anything"
            );
            let mut stack = vec![parent];
            let mut fold = false;
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && (text.text == icons::EXPAND_MORE.ch.to_string()
                        || text.text == icons::CHEVRON_RIGHT.ch.to_string())
                {
                    fold = true;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            assert!(
                !fold,
                "the depth-4 interpreter fallback row has no fold chevron"
            );
        });
    }

    #[test]
    fn an_interpreter_block_has_a_rounded_bottom_body() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n![wiki/backlinks()]\n".to_owned());
        proof.resolver.insert(
            &interpreter_embed("wiki/backlinks", ""),
            EmbedState::Resolved(EmbedContent {
                id: String::new(),
                title: "wiki/backlinks".to_owned(),
                kind: "interpreter".to_owned(),
                language: "text/plain".to_owned(),
                body: "linked pages".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let node = find_text_node(&proof, "linked pages").expect("the display is drawn");
        with_doc(|document| {
            let parent = document.nodes[node].parent.expect("body text has a parent");
            assert_eq!(
                document.nodes[parent].computed.radius_bottom_right, 10.0,
                "the interpreter body's bottom corners are rounded"
            );
        });
    }

    #[test]
    fn an_interpreter_result_folds_from_the_cap_and_keeps_rerun_and_menu() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![hledger()]\n".to_owned());
        proof.resolver.insert(
            &interpreter_embed("hledger", ""),
            EmbedState::Resolved(EmbedContent {
                id: String::new(),
                title: "hledger".to_owned(),
                kind: "interpreter".to_owned(),
                language: "text/plain".to_owned(),
                body: "linked pages".to_owned(),
                partial: false,
                attachment: None,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let cap_radii = |proof: &Proof| -> (f32, f32) {
            let provider = find_text_node(proof, "hledger")
                .unwrap_or_else(|| panic!("provider label in {:?}", text_nodes(proof)));
            with_doc(|document| {
                let mut id = provider;
                loop {
                    let computed = &document.nodes[id].computed;
                    if computed.background == SURFACE_RAISED {
                        return (computed.radius_bottom_left, computed.radius_bottom_right);
                    }
                    id = document.nodes[id]
                        .parent
                        .expect("the interpreter cap is an ancestor");
                }
            })
        };
        assert!(find_text_node(&proof, "linked pages").is_some());
        let before = cap_radii(&proof);
        assert_ne!(before.0, BLOCK_RADIUS, "expanded cap bottom stays square");

        click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

        assert!(
            find_text_node(&proof, "linked pages").is_none(),
            "folding hides the display immediately"
        );
        assert!(
            find_text_node(&proof, &icons::CHEVRON_RIGHT.ch.to_string()).is_some(),
            "the folded cap shows the collapsed chevron"
        );
        let texts = text_nodes(&proof);
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::REFRESH.ch.to_string()),
            "folding keeps the rerun control: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
            "folding keeps the menu control: {texts:?}"
        );
        assert_eq!(
            cap_radii(&proof),
            (BLOCK_RADIUS, BLOCK_RADIUS),
            "a folded cap has all four corners rounded"
        );

        click_text_node(&mut ui, &proof, &icons::CHEVRON_RIGHT.ch.to_string());

        assert!(
            find_text_node(&proof, "linked pages").is_some(),
            "expanding brings the display back"
        );
        let after = cap_radii(&proof);
        assert_ne!(after.0, BLOCK_RADIUS, "expanded cap bottom returns square");
    }

    #[test]
    fn interpreter_error_and_unavailable_lines_have_no_fold_chevron() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n![wiki/error()]\n\n![wiki/unavailable()]\n".to_owned());
        proof.resolver.insert(
            &interpreter_embed("wiki/error", ""),
            EmbedState::InterpreterError {
                code: Some(500),
                contract_code: "interpreter_error".to_owned(),
                message: "provider failed".to_owned(),
            },
        );
        proof.resolver.insert(
            &interpreter_embed("wiki/unavailable", ""),
            EmbedState::InterpreterUnavailable,
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text == "実行できませんでした"),
            "{texts:?}"
        );
        assert!(texts.iter().any(|text| text == "未接続"), "{texts:?}");
        assert!(
            !texts.iter().any(|text| {
                *text == icons::EXPAND_MORE.ch.to_string()
                    || *text == icons::CHEVRON_RIGHT.ch.to_string()
            }),
            "one-line error and unavailable rows have no fold chevron: {texts:?}"
        );
    }

    #[test]
    fn interpreter_displays_render_text_markdown_and_images_in_order() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![demo/mixed()]\n".to_owned());
        proof.resolver.insert(
            &interpreter_embed("demo/mixed", ""),
            EmbedState::Resolved(EmbedContent {
                kind: "interpreter".to_owned(),
                displays: vec![
                    InterpreterDisplay::Text {
                        media_type: "text/plain".to_owned(),
                        text: "plain line".to_owned(),
                    },
                    InterpreterDisplay::Text {
                        media_type: "text/markdown".to_owned(),
                        text: "## heading\n\n**bold** item".to_owned(),
                    },
                    InterpreterDisplay::Image {
                        media_type: "image/png".to_owned(),
                        bytes: Arc::from(tiny_png().into_boxed_slice()),
                        alt: Some("graph".to_owned()),
                    },
                    InterpreterDisplay::Fallback {
                        media_type: "text/html".to_owned(),
                        text: "<b>raw</b>".to_owned(),
                    },
                ],
                data_text: "{}".to_owned(),
                partial: true,
                watermark: Some("w1".to_owned()),
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "plain line"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text.contains("heading")),
            "{texts:?}"
        );
        assert!(texts.iter().any(|text| text.contains("bold")), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "text/html"),
            "the unknown media type keeps its label: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "<b>raw</b>"),
            "unknown media type text is never interpreted as markup: {texts:?}"
        );
        assert!(texts.iter().any(|text| text == "一部"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "w1"), "{texts:?}");
        assert!(image_node(&proof).is_some(), "the base64 image is drawn");
    }

    #[test]
    fn interpreter_empty_displays_render_the_data_json_fallback() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![demo/data()]\n".to_owned());
        let data = serde_json::to_string_pretty(&serde_json::json!({
            "pages": [{"id": "p2"}]
        }))
        .expect("json");
        proof.resolver.insert(
            &interpreter_embed("demo/data", ""),
            EmbedState::Resolved(EmbedContent {
                kind: "interpreter".to_owned(),
                data_text: data,
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text.contains("\"id\": \"p2\"")),
            "empty displays fall back to pretty data JSON: {texts:?}"
        );
    }

    #[test]
    fn interpreter_many_lines_render_as_a_single_block_text_node() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![demo/long()]\n".to_owned());
        let last = MAX_INTERPRETER_RENDERED_LINES + 50;
        let body = (0..=last)
            .map(|index| format!("row {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        proof.resolver.insert(
            &interpreter_embed("demo/long", ""),
            EmbedState::Resolved(EmbedContent {
                kind: "interpreter".to_owned(),
                displays: vec![InterpreterDisplay::Text {
                    media_type: "text/plain".to_owned(),
                    text: body,
                }],
                ..EmbedContent::default()
            }),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        let row_nodes: Vec<&String> = texts
            .iter()
            .filter(|text| text.starts_with("row "))
            .collect();
        assert_eq!(
            row_nodes.len(),
            1,
            "many lines must not become one child widget per line: {}",
            row_nodes.len()
        );
        assert!(row_nodes[0].contains("row 0"), "{:?}", row_nodes[0]);
        assert!(
            row_nodes[0].contains(&format!("row {last}")),
            "the block keeps all lines: {:?}",
            row_nodes[0]
        );
    }

    #[test]
    fn interpreter_running_block_offers_cancel_and_reports_it() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n![wiki/backlinks()]\n".to_owned());
        let invocation_id = "ef".repeat(32);
        proof.resolver.insert(
            &interpreter_embed("wiki/backlinks", ""),
            EmbedState::InterpreterRunning {
                invocation_id: invocation_id.clone(),
            },
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "実行中"), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::CLOSE.ch.to_string()),
            "the running block offers cancel: {texts:?}"
        );
        click_text_node(&mut ui, &proof, &icons::CLOSE.ch.to_string());
        assert_eq!(proof.resolver.cancels(), vec![invocation_id]);
    }

    #[test]
    fn interpreter_mismatch_and_cancelled_states_are_quiet_and_rerunnable() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n![wiki/mismatch()]\n\n![wiki/cancelled()]\n".to_owned());
        proof.resolver.insert(
            &interpreter_embed("wiki/mismatch", ""),
            EmbedState::InterpreterMismatch {
                message: "manifest changed".to_owned(),
            },
        );
        proof.resolver.insert(
            &interpreter_embed("wiki/cancelled", ""),
            EmbedState::InterpreterCancelled,
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text == "定義が更新されました"),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "再実行してください"),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "キャンセルしました"),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| *text == icons::REFRESH.ch.to_string()),
            "both states keep the rerun control: {texts:?}"
        );
        click_text_node(&mut ui, &proof, &icons::REFRESH.ch.to_string());
        assert_eq!(
            proof.resolver.reruns().len(),
            1,
            "the rerun control asks the resolver to re-run the embed"
        );
    }

    #[test]
    fn an_attachment_embed_is_an_inline_image_without_a_cap_or_filename() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:att]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("att"),
            attachment_embed("att", "receipt.png", Some(tiny_png())),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        assert!(image_node(&proof).is_some(), "the image is drawn");
        let texts = text_nodes(&proof);
        assert!(
            !texts.iter().any(|text| text == "receipt.png"),
            "the filename is hidden without hover: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| *text == icons::OPEN_IN_NEW.ch.to_string()),
            "an attachment has no cap or open button: {texts:?}"
        );
        assert_eq!(
            hairline_bottom_lines(&proof),
            0,
            "an attachment has no closing line"
        );
    }

    #[test]
    fn an_attachment_filename_appears_only_while_hovered() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:att]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("att"),
            attachment_embed("att", "receipt.png", Some(tiny_png())),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let image = image_node(&proof).expect("the image is drawn");
        let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));

        hover_at(&mut ui, at(rect, 0.5, 0.5));
        let texts = text_nodes(&proof);
        assert!(
            texts.iter().any(|text| text == "receipt.png"),
            "hover shows the filename: {texts:?}"
        );

        leave(&mut ui);
        let texts = text_nodes(&proof);
        assert!(
            !texts.iter().any(|text| text == "receipt.png"),
            "the filename hides again: {texts:?}"
        );
    }

    #[test]
    fn a_missing_attachment_shows_its_filename_and_a_quiet_retry() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:att]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("att"),
            attachment_embed("att", "receipt.png", None),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        assert!(image_node(&proof).is_none(), "no image before bytes arrive");
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == "receipt.png"), "{texts:?}");
        let refresh = icons::REFRESH.ch.to_string();
        assert!(texts.contains(&refresh), "{texts:?}");
        click_text_node(&mut ui, &proof, &refresh);
        assert_eq!(
            proof.resolver.retried_attachments(),
            vec!["page:id:att".to_owned()]
        );
    }

    #[test]
    fn clicking_an_attachment_image_asks_to_open_it() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:att]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("att"),
            attachment_embed("att", "receipt.png", Some(tiny_png())),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let image = image_node(&proof).expect("the image is drawn");
        let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
        click(&mut ui, at(rect, 0.5, 0.5), 0);
        assert_eq!(
            proof.resolver.opened_attachments(),
            vec!["receipt.png".to_owned()]
        );
    }

    #[test]
    fn an_attachment_context_menu_offers_copy_save_and_external_open() {
        let proof = Proof::new();
        proof.source.set("intro\n\n![[id:att]]\n".to_owned());
        proof.resolver.insert(
            &page_embed("att"),
            attachment_embed("att", "receipt.png", Some(tiny_png())),
        );
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let image = image_node(&proof).expect("the image is drawn");
        let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
        let right_click = at(rect, 0.5, 0.5);
        for (label, check) in [
            (
                "画像をコピー",
                Box::new(|resolver: &StaticEmbedResolver| resolver.copied_attachments())
                    as Box<dyn Fn(&StaticEmbedResolver) -> Vec<String>>,
            ),
            (
                "名前を付けて保存",
                Box::new(|resolver: &StaticEmbedResolver| resolver.saved_attachments()),
            ),
            (
                "外部アプリで開く",
                Box::new(|resolver: &StaticEmbedResolver| resolver.externally_opened_attachments()),
            ),
        ] {
            click_with(
                &mut ui,
                right_click,
                PointerButton::Secondary,
                Modifiers::default(),
                0,
            );
            let texts = text_nodes(&proof);
            assert!(texts.iter().any(|text| text == label), "{texts:?}");
            click_text_node(&mut ui, &proof, label);
            assert_eq!(check(&proof.resolver), vec!["receipt.png".to_owned()]);
        }
    }

    #[test]
    fn contain_size_keeps_the_aspect_ratio_and_never_upscales_inline() {
        assert_eq!(
            contain_size(120.0, 80.0, 800.0, 630.0, false),
            (120.0, 80.0)
        );
        assert_eq!(
            contain_size(2000.0, 4000.0, 960.0, 630.0, false),
            (315.0, 630.0)
        );
        let (width, height) = contain_size(4.0, 3.0, 1000.0, 580.0, true);
        assert!(
            (width / height - 4.0 / 3.0).abs() < 0.001,
            "{width}x{height}"
        );
        assert!(height <= 580.0);
    }

    #[test]
    fn attachment_widget_key_tracks_metadata_changes() {
        fn widget_key(state: EmbedState) -> u64 {
            let resolver: Rc<dyn EmbedResolver> = Rc::new(StaticEmbedResolver::default());
            embed_block_widget(
                0,
                page_embed("att"),
                state,
                3,
                "![[id:att]]".to_owned(),
                resolver,
                "doc".to_owned(),
                node_ref(),
                None,
                None,
                None,
                None,
            )
            .key
        }
        let base = attachment_embed("att", "receipt.png", Some(tiny_png()));
        let base_key = widget_key(base.clone());
        assert_eq!(widget_key(base.clone()), base_key);
        let changed = |mutate: fn(&mut AttachmentContent)| {
            let mut state = base.clone();
            let EmbedState::Resolved(content) = &mut state else {
                panic!("resolved attachment");
            };
            mutate(content.attachment.as_mut().expect("attachment"));
            widget_key(state)
        };
        assert_ne!(
            changed(|attachment| attachment.name = "other.png".to_owned()),
            base_key
        );
        assert_ne!(
            changed(|attachment| attachment.media_type = "image/jpeg".to_owned()),
            base_key
        );
        assert_ne!(changed(|attachment| attachment.width = Some(99)), base_key);
        assert_ne!(changed(|attachment| attachment.height = Some(99)), base_key);
    }

    /// The first click-listening node inside a row, laid out in window space.
    fn row_clickable_rect(proof: &Proof, row: usize) -> Option<RectI> {
        let host = proof.host.get()?;
        with_doc(|d| {
            let row_id = *d.nodes[host].children.get(row)?;
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                if d.nodes[id].listeners.click.is_some()
                    && let Some(rect) = d.window_rect(id)
                {
                    return Some(rect);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    /// The scroll container around the proof's editor column.
    fn scroll_container(proof: &Proof) -> NodeId {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut current = Some(host);
            while let Some(id) = current {
                if d.nodes[id].computed.overflow_y == Overflow::Scroll {
                    return id;
                }
                current = d.nodes[id].parent;
            }
            panic!("the editor has a vertical scroll container");
        })
    }

    fn scroll_offset_y(scroll: NodeId) -> i32 {
        with_doc(|d| d.nodes[scroll].scroll.y)
    }

    fn scroll_to_y(ui: &mut Ui, scroll: NodeId, y: i32) {
        with_doc(|d| {
            d.nodes[scroll].scroll.y = y;
            d.mark_scrolled(scroll);
        });
        ui.update();
    }

    /// The task checkbox clickable box anywhere in the editor, including rows
    /// that only get nodes after scrolling away from the caret.
    fn checkbox_rect(proof: &Proof) -> Option<RectI> {
        let host = proof.host.get()?;
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if d.nodes[id].listeners.click.is_some()
                    && let Some(rect) = d.window_rect(id)
                    && rect.height < 40
                {
                    return Some(rect);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
    }

    fn long_task_document() -> String {
        let mut source = String::new();
        for index in 0..80 {
            source.push_str(&format!("line {index}\n"));
        }
        source.push_str("- [ ] todo\n");
        source
    }

    fn row_has_background(proof: &Proof, row: usize, color: Color) -> bool {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                if d.nodes[id].computed.background == color {
                    return true;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            false
        })
    }

    fn row_background_height(proof: &Proof, row: usize, color: Color) -> Option<f32> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if node.computed.background == color
                    && let Some(Length::Px(height)) = node.style.base.height
                {
                    return Some(height);
                }
                stack.extend(node.children.iter().copied());
            }
            None
        })
    }

    fn row_has_border(proof: &Proof, row: usize, color: Color) -> bool {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if node.computed.border_color == color && node.computed.border_left_width > 0.0 {
                    return true;
                }
                stack.extend(node.children.iter().copied());
            }
            false
        })
    }

    /// Guide strokes painted by a row's background tile, expanded to window
    /// rectangles. A solid guide covers the whole line container; a dashed
    /// guide is cut into its on-runs.
    fn row_guide_rects(proof: &Proof, row: usize) -> Vec<RectI> {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let Some(row_rect) = d.window_rect(row_id) else {
                return Vec::new();
            };
            let Some(ImageSource::Pixels(pixels)) = &d.nodes[row_id].computed.background_image
            else {
                return Vec::new();
            };
            let width = pixels.width as usize;
            let height = pixels.height as usize;
            let colored = |x: usize, y: usize| -> bool {
                let at = (y * width + x) * 4;
                pixels.data.get(at + 3).copied().unwrap_or(0) > 0
            };
            let rows: Vec<bool> = (0..height)
                .map(|y| (0..width).any(|x| colored(x, y)))
                .collect();
            let _ = rows;
            let mut columns = Vec::new();
            let mut x = 0;
            while x < width {
                if !(0..height).any(|y| colored(x, y)) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < width && (0..height).any(|y| colored(x, y)) {
                    x += 1;
                }
                let pattern: Vec<bool> = (0..height).map(|y| colored(start, y)).collect();
                columns.push((start, x - start, pattern));
            }
            let mut out = Vec::new();
            for (col, col_width, pattern) in columns {
                if pattern.iter().all(|on| *on) {
                    out.push(RectI::new(
                        row_rect.x + col as i32,
                        row_rect.y,
                        col_width as i32,
                        row_rect.height,
                    ));
                    continue;
                }
                let phase = match &d.nodes[row_id].computed.background_position {
                    (_, Length::Px(value)) => (-*value).round() as i32,
                    _ => 0,
                };
                let mut y = 0;
                while y < row_rect.height {
                    let sample = ((y + phase).rem_euclid(height as i32)) as usize;
                    if !pattern[sample] {
                        y += 1;
                        continue;
                    }
                    let start = y;
                    while y < row_rect.height {
                        let sample = ((y + phase).rem_euclid(height as i32)) as usize;
                        if !pattern[sample] {
                            break;
                        }
                        y += 1;
                    }
                    out.push(RectI::new(
                        row_rect.x + col as i32,
                        row_rect.y + start,
                        col_width as i32,
                        y - start,
                    ));
                }
            }
            out
        })
    }

    fn row_has_dot(proof: &Proof, row: usize) -> bool {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if node.computed.background == TEXT_MUTED
                    && let Some(rect) = d.window_rect(id)
                    && rect.width <= 5
                    && rect.height <= 5
                {
                    return true;
                }
                stack.extend(node.children.iter().copied());
            }
            false
        })
    }

    fn row_has_text(proof: &Proof, row: usize, wanted: &str) -> bool {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row_id = d.nodes[host].children[row];
            let mut stack = vec![row_id];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text == wanted
                {
                    return true;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            false
        })
    }

    fn has_strikethrough(proof: &Proof, wanted: &str) -> bool {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text.trim_end_matches(' ') == wanted
                    && let Some(rich) = &t.rich
                    && rich
                        .spans
                        .iter()
                        .any(|span| span.style.strikethrough == Some(true))
                {
                    return true;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            false
        })
    }

    #[test]
    fn list_bullets_draw_a_dot_and_tasks_draw_checkboxes_on_inactive_lines() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- item\n- [ ] todo\n- [x] done\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[1], "item", "the bullet marker is replaced by a dot");
        assert!(row_has_dot(&proof, 1), "the bullet draws a 5px dot");
        assert_eq!(rows[2], "todo", "the task marker is replaced by a checkbox");
        assert!(
            row_has_border(&proof, 2, HAIRLINE_STRONG),
            "an open checkbox has a border"
        );
        assert_eq!(rows[3], "done");
        assert!(
            row_has_background(&proof, 3, ACCENT),
            "a checked checkbox has an accent face"
        );
        assert!(
            has_strikethrough(&proof, "done"),
            "a checked task body is struck through"
        );
        assert!(!has_strikethrough(&proof, "todo"));
    }

    #[test]
    fn a_bullet_marker_expands_near_the_marker_only_and_collapses_on_blur() {
        let proof = Proof::new();
        proof.source.set("intro\n- item\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        // Caret inside the body: the marker stays the rich dot.
        proof.editor.select(9, 9);
        ui.update();
        assert_eq!(displayed_rows(&proof)[1], "item");
        assert!(
            row_has_dot(&proof, 1),
            "the body caret shows the bullet dot"
        );

        // Right next to `- ` the raw source expands and keeps its space.
        proof.editor.select(8, 8);
        ui.update();
        assert_eq!(
            displayed_rows(&proof)[1],
            "- item",
            "the near marker keeps the hyphen's space"
        );
        assert!(!row_has_dot(&proof, 1));

        // Leaving the editor restores the rich preview for the last line.
        proof.editor.select(9, 9);
        ui.update();
        proof.host.blur();
        ui.update();
        assert_eq!(
            displayed_rows(&proof)[1],
            "item",
            "blur returns the last caret line to the rich preview"
        );
        assert!(row_has_dot(&proof, 1));
    }

    #[test]
    fn clicking_a_task_checkbox_toggles_one_undoable_edit_and_keeps_the_caret() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- [ ] todo\n- [x] done\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let caret = selection(&proof);

        let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox is clickable");
        click(&mut ui, at(checkbox, 0.5, 0.5), 10);
        assert_eq!(
            proof.source.get_untracked(),
            "intro\n- [x] todo\n- [x] done\n"
        );
        assert_eq!(selection(&proof), caret, "the click keeps the caret");
        assert!(row_has_background(&proof, 1, ACCENT));
        assert!(has_strikethrough(&proof, "todo"));

        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(
            proof.source.get_untracked(),
            "intro\n- [ ] todo\n- [x] done\n",
            "one undo restores the checkbox"
        );
        assert_eq!(selection(&proof), caret);
    }

    #[test]
    fn clicking_a_task_checkbox_without_editor_focus_does_not_restore_focus_or_caret() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- [ ] todo\n- [ ] second\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let caret = selection(&proof);
        proof.host.blur();
        ui.update();
        assert_ne!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "the editor starts unfocused"
        );

        let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox is clickable");
        click(&mut ui, at(checkbox, 0.5, 0.5), 10);

        assert_eq!(
            proof.source.get_untracked(),
            "intro\n- [x] todo\n- [ ] second\n"
        );
        assert_eq!(
            selection(&proof),
            caret,
            "the previous caret is neither restored nor moved"
        );
        assert_ne!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "toggling a task must not focus the editor"
        );
        assert_eq!(
            displayed_rows(&proof)[1],
            "todo",
            "the row stays in its rich state instead of revealing source syntax"
        );
        assert!(row_has_background(&proof, 1, ACCENT));
    }

    #[test]
    fn clicking_a_task_checkbox_without_focus_does_not_scroll_to_the_old_caret() {
        let source = long_task_document();
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let scroll = scroll_container(&proof);
        scroll_to_y(&mut ui, scroll, 950);
        let before = scroll_offset_y(scroll);
        assert!(before > 0, "the view starts scrolled away from the caret");

        proof.host.blur();
        ui.update();
        let checkbox = checkbox_rect(&proof).expect("task checkbox is visible");
        assert!(checkbox.y >= 0 && checkbox.y < 900, "{checkbox:?}");

        click(&mut ui, at(checkbox, 0.5, 0.5), 10);

        assert_eq!(
            proof.source.get_untracked(),
            source.replace("- [ ] todo", "- [x] todo")
        );
        assert_eq!(
            scroll_offset_y(scroll),
            before,
            "toggling must not scroll the old caret line back into view"
        );
        assert_ne!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "toggling must not focus the editor"
        );
    }

    #[test]
    fn clicking_a_task_checkbox_while_focused_keeps_scroll_and_selection() {
        let source = long_task_document();
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let scroll = scroll_container(&proof);
        scroll_to_y(&mut ui, scroll, 950);
        let before = scroll_offset_y(scroll);
        assert!(before > 0, "the caret line is off-screen");
        let caret = selection(&proof);
        let checkbox = checkbox_rect(&proof).expect("task checkbox is visible");
        assert!(checkbox.y >= 0 && checkbox.y < 900, "{checkbox:?}");

        click(&mut ui, at(checkbox, 0.5, 0.5), 10);

        assert_eq!(
            proof.source.get_untracked(),
            source.replace("- [ ] todo", "- [x] todo")
        );
        assert_eq!(
            scroll_offset_y(scroll),
            before,
            "toggling keeps the viewport where the user clicked"
        );
        assert_eq!(
            selection(&proof),
            caret,
            "the previous caret selection is preserved"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get(),
            "the editor keeps its focus"
        );
    }

    #[test]
    fn programmatic_select_still_scrolls_an_unfocused_editor() {
        let source = long_task_document();
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let scroll = scroll_container(&proof);
        scroll_to_y(&mut ui, scroll, 0);
        assert_eq!(scroll_offset_y(scroll), 0);

        proof.host.blur();
        ui.update();
        let target = source.find("todo").expect("task text");
        proof.editor.select(target, target);
        ui.update();

        assert!(
            scroll_offset_y(scroll) > 0,
            "programmatic selection still follows an off-screen match (Ctrl+F)"
        );
        assert_ne!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
    }

    #[test]
    fn ctrl_enter_toggles_the_task_on_the_caret_line() {
        let proof = Proof::new();
        proof.source.set("intro\n- [ ] todo\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let at = proof.source.get_untracked().find("todo").unwrap();
        proof.editor.select(at, at);
        ui.update();

        key(
            &mut ui,
            Key::Named(NamedKey::Enter),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "intro\n- [x] todo\n");
        assert_eq!(selection(&proof), (at, at), "the caret stays put");
    }

    #[test]
    fn the_caret_line_keeps_the_task_source_markers() {
        let proof = Proof::new();
        proof.source.set("intro\n- [ ] todo\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let at = proof.source.get_untracked().find("todo").unwrap();
        proof.editor.select(at, at);
        ui.update();
        let row = displayed_rows(&proof)[1].clone();
        assert!(
            row.starts_with("- [ ]") && row.ends_with("todo"),
            "the caret's line shows the raw task marker: {row:?}"
        );
        assert!(!row_has_border(&proof, 1, HAIRLINE_STRONG));
    }

    #[test]
    fn fold_chevron_hides_children_and_is_view_state_outside_undo() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- parent\n  - child1\n  - child2\n- sibling\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(rows[1], "parent");
        assert_eq!(rows[2], "child1");
        assert_eq!(rows[3], "child2");
        assert_eq!(rows[4], "sibling");

        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);
        assert_eq!(
            proof.folded.get_untracked(),
            vec![proof.source.get_untracked().find("- parent").unwrap()]
        );
        let rows = displayed_rows(&proof);
        assert_eq!(rows[1], "parent");
        assert_eq!(rows[2], "<block>", "the folded subtree collapses");
        assert!(
            !rows
                .iter()
                .any(|row| row == "  child1" || row == "  child2")
        );
        assert_eq!(rows[3], "sibling");

        // Undo is about the body; the fold is view state and stays folded.
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert!(!proof.folded.get_untracked().is_empty());

        // Moving the caret into a hidden line opens the fold.
        let child = proof.source.get_untracked().find("child2").unwrap();
        proof.editor.select(child, child);
        ui.update();
        assert!(
            proof.folded.get_untracked().is_empty(),
            "a hidden line reveals itself when the caret enters"
        );
        assert_eq!(displayed_rows(&proof)[3], "  - child2");

        // Clicking the chevron again folds and unfolds.
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
        click(&mut ui, at(chevron, 0.5, 0.5), 20);
        assert!(!proof.folded.get_untracked().is_empty());
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
        click(&mut ui, at(chevron, 0.5, 0.5), 30);
        assert!(proof.folded.get_untracked().is_empty());
    }

    #[test]
    fn editing_a_folded_subtree_keeps_valid_folds_and_drops_empty_ones() {
        let proof = Proof::new();
        proof.source.set("intro\n- parent\n  - child\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let parent = proof.source.get_untracked().find("- parent").unwrap();
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);
        assert_eq!(proof.folded.get_untracked(), vec![parent]);

        // Editing the child text keeps the fold: the parent still has children.
        let child = proof.source.get_untracked().find("child").unwrap();
        proof
            .editor
            .replace(child..child + "child".len(), "renamed");
        ui.update();
        assert_eq!(proof.folded.get_untracked(), vec![parent]);

        // Removing the child line drops the now-childless fold.
        let line = proof.source.get_untracked().find("  - renamed").unwrap();
        let end = proof.source.get_untracked()[line..]
            .find('\n')
            .map(|at| line + at)
            .unwrap();
        proof.editor.replace(line..end + 1, "");
        ui.update();
        assert!(
            proof.folded.get_untracked().is_empty(),
            "a fold with no children is dropped"
        );
    }

    #[test]
    fn indent_guides_draw_solid_siblings_and_a_dashed_parent_connection() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- a\n  - b\n  - c\n- d\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let row_b = row_guide_rects(&proof, 2);
        let row_c = row_guide_rects(&proof, 3);
        let solid = |rects: &[RectI]| -> Vec<RectI> {
            rects.iter().copied().filter(|r| r.height > 10).collect()
        };
        let dashed = |rects: &[RectI]| -> Vec<RectI> {
            rects.iter().copied().filter(|r| r.height <= 4).collect()
        };
        let solid_b = solid(&row_b);
        let solid_c = solid(&row_c);
        assert_eq!(solid_b.len(), 1, "one solid guide at the item's depth");
        assert_eq!(solid_c.len(), 1);
        assert_eq!(solid_b[0].x, solid_c[0].x, "same depth uses the same x");
        assert_eq!(
            solid_b[0].x,
            dashed(&row_b).first().map_or(solid_b[0].x, |r| r.x),
            "the parent connection sits on the parent marker's column"
        );
        assert!(
            row_guide_rects(&proof, 1).is_empty(),
            "depth 0 has no solid guide"
        );
        assert!(
            dashed(&row_b).is_empty() || solid_b[0].x == dashed(&row_b)[0].x,
            "a coincident dashed connection is covered by the solid guide"
        );
    }
    #[test]
    fn adjacent_indent_guides_touch_without_a_gap() {
        let proof = Proof::new();
        proof.source.set("intro\n- a\n  - b\n  - c\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let b_rect = row_rect(&proof, 2);
        let c_rect = row_rect(&proof, 3);
        let solid_b = row_guide_rects(&proof, 2)
            .into_iter()
            .find(|r| r.height > 10)
            .expect("b has a solid guide");
        let solid_c = row_guide_rects(&proof, 3)
            .into_iter()
            .find(|r| r.height > 10)
            .expect("c has a solid guide");
        assert_eq!(solid_b.y, b_rect.y, "the guide starts at the row top");
        assert_eq!(
            solid_b.height, b_rect.height,
            "the guide covers the body line height"
        );
        assert_eq!(solid_b.bottom(), c_rect.y, "adjacent guides meet");
        assert_eq!(solid_c.y, c_rect.y);
        assert_eq!(solid_b.x, solid_c.x);
    }

    #[test]
    fn nested_dashed_guides_and_blank_lines_share_the_parent_x() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- a\n  - b\n    - c\n\n    - d\n  - e\n- f\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let solid_b = row_guide_rects(&proof, 2)
            .into_iter()
            .find(|r| r.height > 10)
            .expect("b has a solid guide");
        let child = row_guide_rects(&proof, 3);
        let dashed_xs: Vec<i32> = child
            .iter()
            .filter(|r| r.height <= 4)
            .map(|r| r.x)
            .collect();
        assert!(
            dashed_xs.contains(&solid_b.x),
            "the nested dashed guide uses the parent's x, not 0: {dashed_xs:?} vs {}",
            solid_b.x
        );
        assert!(
            child.iter().any(|r| r.height > 10 && r.x > solid_b.x),
            "the child depth sits further right"
        );
        let blank = row_guide_rects(&proof, 4);
        assert!(
            blank.iter().any(|r| r.height <= 4 && r.x == solid_b.x),
            "a blank line keeps the parent guide x: {blank:?}"
        );
    }

    #[test]
    fn active_list_lines_keep_the_body_indent_and_stay_clear_of_guides() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- a\n  - b\n  - c\n- d\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let b = proof.source.get_untracked().find("- b").unwrap() + 2;
        proof.editor.select(b, b);
        ui.update();

        let active_b = glyph_x(&proof, 2, 4);
        let sibling_c = glyph_x(&proof, 3, 4);
        assert_eq!(
            active_b, sibling_c,
            "the caret line's body stays at the preview indent"
        );
        for guide in row_guide_rects(&proof, 2) {
            assert!(
                guide.right() <= active_b,
                "a guide never crosses the caret line's text: {guide:?} vs {active_b}"
            );
        }

        let a = proof.source.get_untracked().find("- a").unwrap() + 2;
        proof.editor.select(a, a);
        ui.update();
        let active_a = glyph_x(&proof, 1, 2);
        let sibling_d = glyph_x(&proof, 4, 2);
        assert_eq!(
            active_a, sibling_d,
            "a top-level caret line keeps the same body start"
        );
    }

    #[test]
    fn left_walks_through_a_raw_bullet_prefix_without_zero_width_sticking() {
        let proof = Proof::new();
        proof.source.set("  - item".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(4, 4);
        ui.update();

        // The caret line keeps the leading spaces and marker as raw text with
        // no zero-width pad widget in the prefix.
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[0];
            assert_eq!(
                d.nodes[row].children.len(),
                1,
                "the raw bullet row holds only its text node"
            );
        });

        let mut xs = Vec::new();
        for _ in 0..4 {
            xs.push(proof.editor.caret_logical_rect().expect("caret laid out").x);
            named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        }
        xs.push(proof.editor.caret_logical_rect().expect("caret laid out").x);
        assert_eq!(selection(&proof), (0, 0));
        for pair in xs.windows(2) {
            assert!(
                pair[0] > pair[1] + 0.5,
                "each Left step through the raw prefix moves the caret: {xs:?}"
            );
        }
    }

    #[test]
    fn selecting_link_text_in_a_bullet_uses_only_the_text_width() {
        let proof = Proof::new();
        proof.source.set("- メール".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let end = proof.source.get_untracked().len();
        proof.editor.select(end, end);
        ui.update();
        named(
            &mut ui,
            NamedKey::ArrowLeft,
            Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::default()
            },
        );
        ui.update();

        let (anchor, focus) = selection(&proof);
        let (start, end) = (anchor.min(focus), anchor.max(focus));
        assert_eq!(
            proof.source.get_untracked()[start..end].to_owned(),
            "メール",
            "Ctrl+Shift+Left selects the word after the raw marker"
        );
        let host = proof.host.get().expect("editor node");
        let rect = with_doc(|d| {
            let row = d.nodes[host].children[0];
            let text = d.nodes[row].children[0];
            let NodeKind::Text(t) = &d.nodes[text].kind else {
                panic!("row text node");
            };
            let selected = t.row.as_ref().and_then(|link| link.selected.clone());
            assert_eq!(selected, Some(start..end));
            let rects = t.layout.range_rects(start, end, 0, 0);
            assert_eq!(rects.len(), 1);
            rects[0]
        });
        // The same word laid out as plain text gives the reference width; the
        // raw bullet selection must not include its marker or a pad box.
        let plain = Proof::new();
        plain.source.set("メール".to_owned());
        let mut plain_ui = mount(plain.clone());
        plain.host.focus();
        plain.editor.select(0, "メール".len());
        plain_ui.update();
        let plain_host = plain.host.get().expect("plain editor node");
        let word = with_doc(|d| {
            let row = d.nodes[plain_host].children[0];
            let text = d.nodes[row].children[0];
            let NodeKind::Text(t) = &d.nodes[text].kind else {
                panic!("plain text node");
            };
            t.layout.range_rects(0, "メール".len(), 0, 0)[0].width as f32
        });
        assert!(
            (rect.width as f32 - word).abs() <= 1.0,
            "selection width {} matches the plain word width {word}",
            rect.width
        );
    }

    #[test]
    fn wrapped_list_rows_keep_the_indent_guide_over_their_whole_height() {
        let proof = Proof::new();
        let long = "とても長い項目の文章を何度も繰り返して折り返しを発生させる。".repeat(8);
        proof.source.set(format!("- a\n  - {long}\n  - c\n"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let row = row_rect(&proof, 1);
        let line = ListMetrics::body(crate::fonts().0.as_str(), TYPE_BODY, LINE_BODY).line_height;
        assert!(
            row.height as f32 > line * 1.8,
            "the list item wraps onto another visual line: {row:?}"
        );
        let guides = row_guide_rects(&proof, 1);
        assert!(!guides.is_empty());
        for guide in guides {
            assert_eq!(guide.y, row.y);
            assert_eq!(
                guide.height, row.height,
                "a solid guide covers the whole wrapped row container"
            );
        }
    }

    #[test]
    fn tab_inserts_two_spaces_on_plain_lines_and_selections() {
        let proof = Proof::new();
        proof.source.set("a".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();
        named(&mut ui, NamedKey::Tab, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "a  ");
        assert_eq!(selection(&proof), (3, 3));

        proof.source.set("a\nb".to_owned());
        proof.editor.select(0, 3);
        ui.update();
        named(&mut ui, NamedKey::Tab, Modifiers::default());
        assert_eq!(
            proof.source.get_untracked(),
            "  a\n  b",
            "a multi-line Tab indents each line by the same two spaces"
        );
    }

    #[test]
    fn tab_characters_render_as_space_boxes_without_tofu() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\t- item\nplain\ttext\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert!(!rows.iter().any(|row| row.contains('\t')), "{rows:?}");
        assert_eq!(
            rows[1], "item",
            "the leading tab is indentation, not a glyph"
        );
        assert!(
            rows[2].contains("plain") && rows[2].contains("text"),
            "{rows:?}"
        );
        let host = proof.host.get().expect("editor node");
        let row2 = with_doc(|d| d.nodes[host].children[2]);
        let has_space_box = with_doc(|d| {
            let mut stack = vec![row2];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text == "  "
                {
                    return true;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            false
        });
        assert!(has_space_box, "the tab is drawn as two spaces");
    }

    #[test]
    fn long_list_lines_wrap_with_a_hanging_indent() {
        let proof = Proof::new();
        let text = format!(
            "- {}\n",
            "長い箇条書きの行を折り返しても本文の開始位置に揃える。".repeat(12)
        );
        proof.source.set(text);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();

        let host = proof.host.get().expect("editor node");
        let offsets = with_doc(|d| {
            let row = d.nodes[host].children[0];
            let mut stack = vec![row];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text.contains("長い")
                {
                    let lines: Vec<f32> = t
                        .layout
                        .layout
                        .lines()
                        .map(|line| line.metrics().offset)
                        .collect();
                    return Some(lines);
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            None
        })
        .expect("the wrapped bullet text");
        assert!(offsets.len() >= 2, "the line wraps: {offsets:?}");
        assert!(
            offsets[1] > offsets[0] + 1.0,
            "continuation lines use the hanging indent: {offsets:?}"
        );
    }

    #[test]
    fn ordered_markers_sit_on_the_body_baseline_without_growing_the_row() {
        let proof = Proof::new();
        proof.source.set("intro\n1. item\n- bullet\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let marker = find_text_node(&proof, "1. ").expect("numbered marker text");
        let ordered_body = row_text_node(&proof, 1);
        let marker_baseline = text_first_baseline_y(marker);
        let body_baseline = text_first_baseline_y(ordered_body);
        assert!(
            (marker_baseline - body_baseline).abs() <= 1.0,
            "the number sits on the body baseline: marker {marker_baseline}, body {body_baseline}"
        );
        let ordered_row = row_rect(&proof, 1);
        let bullet_row = row_rect(&proof, 2);
        assert!(
            (ordered_row.height - bullet_row.height).abs() <= 1,
            "the numbered row stays as tall as a bullet row: {ordered_row:?} vs {bullet_row:?}"
        );
    }

    #[test]
    fn multi_digit_ordered_markers_keep_the_body_column_and_wrap_indent() {
        let proof = Proof::new();
        let long = "長い番号付きリストの行を折り返しても本文の開始位置に揃える。".repeat(12);
        proof
            .source
            .set(format!("intro\n9. nine\n10. {long}\n100. hundred\n"));
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let marker_right =
            |node| with_doc(|d| d.window_rect(node).expect("marker rect laid out").right());
        let nine = find_text_node(&proof, "9. ").expect("9 marker");
        let ten = find_text_node(&proof, "10. ").expect("10 marker");
        let hundred = find_text_node(&proof, "100. ").expect("100 marker");
        let nine_start = body_start_x(&proof, 1);
        let ten_start = body_start_x(&proof, 2);
        let hundred_start = body_start_x(&proof, 3);
        assert!(
            ten_start > nine_start,
            "a two-digit number widens its column: 9 starts at {nine_start}, 10 at {ten_start}"
        );
        assert!(
            hundred_start > ten_start,
            "a three-digit number widens its column: 10 starts at {ten_start}, 100 at {hundred_start}"
        );
        assert!(
            ten_start >= marker_right(ten) && hundred_start >= marker_right(hundred),
            "the body never overlaps the marker: 9 ends at {}, 10 starts at {ten_start}, 10 ends at {}, 100 starts at {hundred_start}, 100 ends at {}",
            marker_right(nine),
            marker_right(ten),
            marker_right(hundred)
        );

        let wrapped = row_text_node(&proof, 2);
        let (text_x, offsets) = with_doc(|d| {
            let rect = d.window_rect(wrapped).expect("wrapped body laid out");
            let NodeKind::Text(t) = &d.nodes[wrapped].kind else {
                panic!("row text node");
            };
            let offsets: Vec<f32> = t
                .layout
                .layout
                .lines()
                .map(|line| line.metrics().offset)
                .collect();
            (rect.x as f32, offsets)
        });
        assert!(offsets.len() >= 2, "the two-digit item wraps: {offsets:?}");
        let continuation = text_x + offsets[1];
        assert!(
            (continuation - ten_start as f32).abs() <= 1.0,
            "the wrapped line starts at the body column: {continuation} vs {ten_start}"
        );
    }

    #[test]
    fn active_ordered_line_keeps_the_raw_marker_and_aligns_with_the_inactive_line() {
        let proof = Proof::new();
        proof.source.set("intro\n1. item\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let body_byte = proof.source.get_untracked().find("item").expect("body");
        let inactive_body_x = glyph_x(&proof, 1, body_byte);
        let inactive_baseline = text_first_baseline_y(row_text_node(&proof, 1));

        proof.editor.select(body_byte, body_byte);
        ui.update();

        let rows = displayed_rows(&proof);
        assert!(
            rows[1].starts_with("1. "),
            "the active line shows the raw marker: {:?}",
            rows[1]
        );
        let active_body_x = glyph_x(&proof, 1, body_byte);
        let active_baseline = text_first_baseline_y(row_text_node(&proof, 1));
        assert!(
            (active_body_x - inactive_body_x).abs() <= 1,
            "the body column is stable across the active/inactive line: {active_body_x} vs {inactive_body_x}"
        );
        assert!(
            (active_baseline - inactive_baseline).abs() <= 1.0,
            "the body baseline is stable across the active/inactive line: {active_baseline} vs {inactive_baseline}"
        );
    }

    #[test]
    fn task_checkbox_and_fold_chevron_center_on_the_line() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- [ ] todo\n- parent\n  - child\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox");
        let checkbox_row = row_rect(&proof, 1);
        assert!(
            (2 * checkbox.y + checkbox.height - (2 * checkbox_row.y + checkbox_row.height)).abs()
                <= 2,
            "checkbox is centered on its line: {checkbox:?} in {checkbox_row:?}"
        );
        let chevron = row_clickable_rect(&proof, 2).expect("fold chevron");
        let chevron_row = row_rect(&proof, 2);
        assert_eq!(chevron.y, chevron_row.y);
        assert_eq!(chevron.height, chevron_row.height);
    }

    #[test]
    fn code_block_lines_have_no_list_guides_or_fold_chevrons() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n```md\n- fake\n  - fake child\n```\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let fake = proof.source.get_untracked().find("- fake").unwrap();
        proof.editor.select(fake, fake);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[2], "- fake", "the caret shows the code source");
        assert_eq!(rows[3], "  - fake child");
        assert!(
            row_guide_rects(&proof, 2).is_empty(),
            "code lines draw no indent guides"
        );
        assert!(
            row_guide_rects(&proof, 3).is_empty(),
            "code child lines draw no indent guides"
        );
        assert!(
            row_clickable_rect(&proof, 2).is_none(),
            "code lines draw no fold chevron"
        );
        assert!(row_clickable_rect(&proof, 3).is_none());
    }

    #[test]
    fn arrow_keys_skip_a_folded_subtree_without_unfolding_it() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- parent\n  - child\n- sibling\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);
        let parent = proof.source.get_untracked().find("- parent").unwrap();
        assert_eq!(proof.folded.get_untracked(), vec![parent]);

        proof.editor.select(parent, parent);
        ui.update();
        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        let text = proof.source.get_untracked();
        let sibling = text.find("- sibling").unwrap();
        assert_eq!(
            selection(&proof),
            (sibling, sibling),
            "down skips the hidden child to the next visible line"
        );
        assert_eq!(
            proof.folded.get_untracked(),
            vec![parent],
            "moving down keeps the fold"
        );

        named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(
            selection(&proof),
            (parent, parent),
            "up skips the hidden child back to the parent"
        );
        assert_eq!(
            proof.folded.get_untracked(),
            vec![parent],
            "moving up keeps the fold"
        );
    }

    #[test]
    fn folding_moves_a_hidden_caret_to_the_parent_line() {
        let proof = Proof::new();
        proof.source.set("intro\n- parent\n  - child\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let child = proof.source.get_untracked().find("child").unwrap();
        proof.editor.select(child, child);
        ui.update();
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);

        let parent = proof.source.get_untracked().find("- parent").unwrap();
        assert_eq!(proof.folded.get_untracked(), vec![parent]);
        assert_eq!(
            selection(&proof),
            (parent, parent),
            "the caret moves to the folded parent instead of hiding"
        );
        assert_eq!(displayed_rows(&proof)[2], "<block>");
    }

    #[test]
    fn a_folded_line_shows_the_quiet_ellipsis() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n- parent\n  - child\n- sibling\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        assert!(!row_has_text(&proof, 1, " …"));
        let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);
        assert!(
            row_has_text(&proof, 1, " …"),
            "a folded item ends with a quiet ellipsis"
        );
        assert!(!row_has_text(&proof, 3, " …"));
    }

    #[test]
    fn ctrl_enter_keeps_the_selection_on_the_checkbox() {
        let proof = Proof::new();
        proof.source.set("intro\n- [ ] todo\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let box_at = proof.source.get_untracked().find('[').unwrap() + 1;
        proof.editor.select(box_at, box_at);
        ui.update();
        key(
            &mut ui,
            Key::Named(NamedKey::Enter),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "intro\n- [x] todo\n");
        assert_eq!(selection(&proof), (box_at, box_at));
    }

    #[test]
    fn the_active_line_folds_and_unfolds_with_its_chevron() {
        let proof = Proof::new();
        proof.source.set("intro\n- parent\n  - child\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let parent = proof.source.get_untracked().find("- parent").unwrap();
        proof.editor.select(parent, parent);
        ui.update();
        let chevron = row_clickable_rect(&proof, 1).expect("active line chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 10);
        assert_eq!(proof.folded.get_untracked(), vec![parent]);
        assert_eq!(displayed_rows(&proof)[2], "<block>");
        assert_eq!(selection(&proof), (parent, parent));
        let chevron = row_clickable_rect(&proof, 1).expect("active line chevron");
        click(&mut ui, at(chevron, 0.5, 0.5), 20);
        assert!(proof.folded.get_untracked().is_empty());
    }

    #[test]
    fn fold_offsets_follow_edits_above_them() {
        let insert_above = TextEdit {
            start: 0,
            old_end: 0,
            new_end: 3,
            start_point: (0, 0),
            old_end_point: (0, 0),
            new_end_point: (0, 3),
        };
        assert_eq!(
            map_folds_after_edit(&[0, 6, 10], &insert_above),
            vec![3, 9, 13]
        );
        let delete_above = TextEdit {
            start: 0,
            old_end: 2,
            new_end: 0,
            start_point: (0, 0),
            old_end_point: (0, 2),
            new_end_point: (0, 0),
        };
        assert_eq!(map_folds_after_edit(&[6, 10], &delete_above), vec![4, 8]);
    }
    #[test]
    fn auto_paired_edit_is_one_undo_step() {
        let proof = Proof::new();
        proof.source.set("ab".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();

        typ(&mut ui, "[");
        assert_eq!(proof.source.get_untracked(), "a[]b");
        assert_eq!(selection(&proof), (2, 2));
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(
            proof.source.get_untracked(),
            "ab",
            "one undo removes the whole automatic pair"
        );
        assert_eq!(selection(&proof), (1, 1));
    }

    #[test]
    fn double_bracket_and_closing_skip_work_in_the_editor() {
        let proof = Proof::new();
        proof.source.set("ab".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();

        typ(&mut ui, "[");
        typ(&mut ui, "[");
        assert_eq!(proof.source.get_untracked(), "a[[]]b");
        assert_eq!(selection(&proof), (3, 3), "the caret is inside [[|]]");
        typ(&mut ui, "]");
        assert_eq!(
            proof.source.get_untracked(),
            "a[[]]b",
            "typing the closing bracket steps over it"
        );
        assert_eq!(selection(&proof), (4, 4));
        typ(&mut ui, "]");
        assert_eq!(proof.source.get_untracked(), "a[[]]b");
        assert_eq!(selection(&proof), (5, 5));
    }

    #[test]
    fn backspace_removes_an_empty_pair_as_one_undo_step() {
        let proof = Proof::new();
        proof.source.set("ab".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(1, 1);
        ui.update();

        typ(&mut ui, "(");
        assert_eq!(proof.source.get_untracked(), "a()b");
        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "ab");
        assert_eq!(selection(&proof), (1, 1));
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "a()b");
    }

    #[test]
    fn snake_case_typing_is_not_doubled() {
        let proof = Proof::new();
        proof.source.set("attachment".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(10, 10);
        ui.update();

        typ(&mut ui, "_");
        assert_eq!(proof.source.get_untracked(), "attachment_");
        assert_eq!(selection(&proof), (11, 11));
    }

    #[test]
    fn japanese_text_does_not_suppress_symmetric_marker_auto_pairs() {
        for marker in ["*", "_", "~"] {
            let proof = Proof::new();
            proof.source.set("日本語".to_owned());
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(9, 9);
            ui.update();

            typ(&mut ui, marker);
            assert_eq!(
                proof.source.get_untracked(),
                format!("日本語{marker}{marker}"),
                "typing {marker:?} beside Japanese auto-pairs"
            );
            assert_eq!(selection(&proof), (10, 10));
        }
    }

    #[test]
    fn list_enter_continues_and_one_undo_restores_the_line() {
        let proof = Proof::new();
        proof.source.set("  - foo".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(7, 7);
        ui.update();

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "  - foo\n  - ");
        assert_eq!(selection(&proof), (12, 12));
        key(
            &mut ui,
            Key::Character("z".into()),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(proof.source.get_untracked(), "  - foo");
        assert_eq!(selection(&proof), (7, 7));
    }

    #[test]
    fn task_enter_continues_with_an_unchecked_box() {
        let proof = Proof::new();
        proof.source.set("  - [ ] bar".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(11, 11);
        ui.update();

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "  - [ ] bar\n  - [ ] ");
        assert_eq!(selection(&proof), (20, 20));
    }

    #[test]
    fn enter_on_an_empty_task_leaves_the_marker_and_outdents() {
        let proof = Proof::new();
        proof.source.set("  - [ ] ".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(8, 8);
        ui.update();

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "- [ ] ");
        assert_eq!(selection(&proof), (6, 6));
    }

    #[test]
    fn code_fence_enter_does_not_continue_a_list() {
        let proof = Proof::new();
        proof.source.set("```\n- foo".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(9, 9);
        ui.update();

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "```\n- foo\n");
        assert_eq!(selection(&proof), (10, 10));
    }

    #[test]
    fn three_backticks_auto_close_a_code_fence_in_the_editor() {
        for (marked, expected) in [
            ("|", "```|```"),
            ("  |", "  ```|```"),
            ("  !|", "  !```|```"),
        ] {
            let (source, caret) = caret_marked(marked);
            let proof = Proof::new();
            proof.source.set(source);
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            typ(&mut ui, "```");
            let (expected_source, expected_caret) = caret_marked(expected);
            assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
            assert_eq!(
                selection(&proof),
                (expected_caret, expected_caret),
                "{marked}"
            );
        }
    }

    #[test]
    fn enter_expands_an_auto_closed_code_fence_in_the_editor() {
        for (marked, expected) in [
            ("```|```", "```\n|\n```"),
            ("  ```|```", "  ```\n  |\n  ```"),
            ("  !```|```", "  !```\n  |\n  ```"),
            ("```rust|```", "```rust\n|\n```"),
            ("  ```rust|```", "  ```rust\n  |\n  ```"),
            ("```c++|```", "```c++\n|\n```"),
        ] {
            let (source, caret) = caret_marked(marked);
            let proof = Proof::new();
            proof.source.set(source);
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            named(&mut ui, NamedKey::Enter, Modifiers::default());
            let (expected_source, expected_caret) = caret_marked(expected);
            assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
            assert_eq!(
                selection(&proof),
                (expected_caret, expected_caret),
                "{marked}"
            );
        }

        // A language typed after auto-closing the fence stays on the opening line.
        let (source, caret) = caret_marked("|");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        typ(&mut ui, "```");
        typ(&mut ui, "rust");
        assert_eq!(proof.source.get_untracked(), "```rust```");
        assert_eq!(selection(&proof), (7, 7));
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "```rust\n\n```");
        assert_eq!(selection(&proof), (8, 8));
    }

    #[test]
    fn backspace_deletes_an_auto_closed_code_fence_pair_in_the_editor() {
        for (marked, expected) in [
            ("```|```", "``|"),
            ("  ```|```", "  ``|"),
            ("  !```|```", "  !``|"),
            ("```|```  ", "``|  "),
        ] {
            let (source, caret) = caret_marked(marked);
            let proof = Proof::new();
            proof.source.set(source);
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            named(&mut ui, NamedKey::Backspace, Modifiers::default());
            let (expected_source, expected_caret) = caret_marked(expected);
            assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
            assert_eq!(
                selection(&proof),
                (expected_caret, expected_caret),
                "{marked}"
            );
        }
    }

    #[test]
    fn closing_fence_typed_inside_a_fence_does_not_auto_close_in_the_editor() {
        for (marked, expected) in [("```\n|", "```\n```|"), ("```\n  |", "```\n  ```|")] {
            let (source, caret) = caret_marked(marked);
            let proof = Proof::new();
            proof.source.set(source);
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            typ(&mut ui, "```");
            let (expected_source, expected_caret) = caret_marked(expected);
            assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
            assert_eq!(
                selection(&proof),
                (expected_caret, expected_caret),
                "{marked}"
            );
        }
    }

    #[test]
    fn mid_line_backticks_keep_inline_code_behavior_in_the_editor() {
        for (marked, expected) in [("text | text", "text `|` text"), ("x``|", "x```|`")] {
            let (source, caret) = caret_marked(marked);
            let proof = Proof::new();
            proof.source.set(source);
            let mut ui = mount(proof.clone());
            proof.host.focus();
            proof.editor.select(caret, caret);
            ui.update();

            typ(&mut ui, "`");
            let (expected_source, expected_caret) = caret_marked(expected);
            assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
            assert_eq!(
                selection(&proof),
                (expected_caret, expected_caret),
                "{marked}"
            );
        }
    }

    #[test]
    fn ime_preedit_never_runs_code_fence_rules_in_the_editor() {
        let (source, caret) = caret_marked("``|");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        start_preedit(&mut ui);
        typ(&mut ui, "`");
        assert_eq!(
            proof.source.get_untracked(),
            "```",
            "the third backtick does not auto-close during preedit"
        );
        assert_eq!(selection(&proof), (3, 3));

        let (source, caret) = caret_marked("```|```");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        start_preedit(&mut ui);
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(
            proof.source.get_untracked(),
            "```\n```",
            "Enter does not expand a closed fence during preedit"
        );
        assert_eq!(selection(&proof), (4, 4));

        let (source, caret) = caret_marked("```|```");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        start_preedit(&mut ui);
        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        assert_eq!(
            proof.source.get_untracked(),
            "`````",
            "Backspace does not pair-delete a fence during preedit"
        );
        assert_eq!(selection(&proof), (2, 2));
    }

    #[test]
    fn code_fence_edits_are_single_undo_steps_in_the_editor() {
        let (source, caret) = caret_marked("``|");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        typ(&mut ui, "`");
        assert_eq!(proof.source.get_untracked(), "``````");
        assert_eq!(selection(&proof), (3, 3));
        press_undo(&mut ui);
        assert_eq!(proof.source.get_untracked(), "``");
        assert_eq!(selection(&proof), (2, 2));

        let (source, caret) = caret_marked("```rust|```");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        named(&mut ui, NamedKey::Enter, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "```rust\n\n```");
        assert_eq!(selection(&proof), (8, 8));
        press_undo(&mut ui);
        assert_eq!(proof.source.get_untracked(), "```rust```");
        assert_eq!(selection(&proof), (7, 7));

        let (source, caret) = caret_marked("```|```");
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();
        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "``");
        assert_eq!(selection(&proof), (2, 2));
        press_undo(&mut ui);
        assert_eq!(proof.source.get_untracked(), "``````");
        assert_eq!(selection(&proof), (3, 3));
    }

    #[test]
    fn tab_indents_a_list_line_and_keeps_editor_focus() {
        let proof = Proof::new();
        proof.source.set("  - foo".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(5, 5);
        ui.update();

        named(&mut ui, NamedKey::Tab, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "    - foo");
        assert_eq!(selection(&proof), (7, 7), "the caret follows the line");
        assert_eq!(
            with_doc(|d| d.state.focused),
            proof.host.get(),
            "Tab stays in the editor instead of moving focus"
        );

        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        named(&mut ui, NamedKey::Tab, shift);
        assert_eq!(proof.source.get_untracked(), "  - foo");
        assert_eq!(selection(&proof), (5, 5));
        assert_eq!(with_doc(|d| d.state.focused), proof.host.get());
    }

    #[test]
    fn backspace_at_the_list_marker_outdents_or_removes_it() {
        let proof = Proof::new();
        proof.source.set("  - foo".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(4, 4);
        ui.update();

        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "- foo");
        assert_eq!(selection(&proof), (2, 2));

        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        assert_eq!(proof.source.get_untracked(), "foo");
        assert_eq!(selection(&proof), (0, 0));
    }

    #[test]
    fn ctrl_word_motion_and_ctrl_t_are_not_consumed_by_the_rules() {
        let proof = Proof::new();
        proof.source.set("one two".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(7, 7);
        ui.update();

        key(
            &mut ui,
            Key::Named(NamedKey::ArrowLeft),
            None,
            Modifiers::PRIMARY,
        );
        let (_, focus) = selection(&proof);
        assert!(focus < 7, "Ctrl+Left still moves by word");
        assert_eq!(proof.source.get_untracked(), "one two");
    }

    #[test]
    fn japanese_mixed_text_uses_character_class_word_motion_and_deletion() {
        let source = "漢字とひらがな、カタカナ、カーソル、人々、abc_123、[[リンク]] 終わり";
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let selected_range = || {
            let (anchor, focus) = selection(&proof);
            (anchor.min(focus), anchor.max(focus))
        };
        let cursor_start = source.find("カーソル").unwrap();
        let cursor_end = cursor_start + "カーソル".len();

        proof.editor.select(cursor_end, cursor_end);
        ui.update();
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowLeft),
            None,
            Modifiers::PRIMARY,
        );
        assert_eq!(selection(&proof), (cursor_start, cursor_start));

        proof.editor.select(cursor_start, cursor_start);
        ui.update();
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowLeft),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        );
        let punct_start = cursor_start - "、".len();
        assert_eq!(
            selected_range(),
            (punct_start, cursor_start),
            "Ctrl+Shift+Left stops after the punctuation run"
        );
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowLeft),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        );
        assert_eq!(
            selected_range(),
            (source.find("カタカナ").unwrap(), cursor_start),
            "the next stop is the katakana word before the punctuation"
        );

        let link_start = source.find("[[リンク]]").unwrap();
        proof.editor.select(link_start, link_start);
        ui.update();
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowRight),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        );
        assert_eq!(selected_range(), (link_start, link_start + 2));
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowRight),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        );
        assert_eq!(
            selected_range(),
            (link_start, link_start + "[[リンク".len())
        );
        key(
            &mut ui,
            Key::Named(NamedKey::ArrowRight),
            None,
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        );
        assert_eq!(
            selected_range(),
            (link_start, link_start + "[[リンク]]".len()),
            "the closing brackets are their own punctuation run"
        );

        let people_start = source.find("人々").unwrap();
        let people_end = people_start + "人々".len();
        proof.editor.select(people_end, people_end);
        ui.update();
        named(&mut ui, NamedKey::Backspace, Modifiers::PRIMARY);
        assert_eq!(
            proof.source.get_untracked(),
            source.replace("人々", ""),
            "Ctrl+Backspace deletes the whole kanji word with 々"
        );

        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let abc_start = source.find("abc_123").unwrap();
        proof.editor.select(abc_start, abc_start);
        ui.update();
        named(&mut ui, NamedKey::Delete, Modifiers::PRIMARY);
        assert_eq!(
            proof.source.get_untracked(),
            source.replace("abc_123", ""),
            "Ctrl+Delete removes the ASCII alphanumeric word"
        );
    }

    #[test]
    fn headings_have_vertical_room_before_and_after() {
        let proof = Proof::new();
        proof
            .source
            .set("intro\n\n# H1\n\n## H2\n\n### H3\n\nbody\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let padding = |row: usize| {
            let host = proof.host.get().expect("editor node");
            with_doc(|document| {
                let row = document.nodes[host].children[row];
                (
                    document.nodes[row].computed.padding_top,
                    document.nodes[row].computed.padding_bottom,
                )
            })
        };
        assert_eq!(padding(0), (0.0, 0.0), "body lines keep no heading padding");
        for (row, label) in [(2, "H1"), (4, "H2"), (6, "H3")] {
            let (top, bottom) = padding(row);
            assert!(top > 0.0, "{label} has room above: {top}");
            assert!(bottom > 0.0, "{label} has room below: {bottom}");
        }
    }

    #[test]
    fn a_standalone_rule_line_draws_a_quiet_line_until_the_caret_reaches_it() {
        let proof = Proof::new();
        let source = "intro\n---\n  ---  \n----\nafter\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(rows[1], "<block>", "a lone --- line becomes a rule");
        assert_eq!(
            rows[2], "<block>",
            "surrounding whitespace is allowed around a rule"
        );
        assert_eq!(rows[3], "----", "four dashes are not a rule");
        assert!(
            row_has_background(&proof, 1, CONTROL_BORDER),
            "the rule is drawn in the stronger control border colour"
        );
        assert_eq!(
            row_background_height(&proof, 1, CONTROL_BORDER),
            Some(HORIZONTAL_RULE_WIDTH),
            "the rule is 1.5px thick"
        );
        let before = row_rect(&proof, 1);

        // The caret line shows the source instead of the rule.
        let rule_start = source.find("---\n").expect("first rule");
        proof.editor.select(rule_start + 1, rule_start + 1);
        ui.update();
        assert_eq!(displayed_rows(&proof)[1], "---");
        assert_eq!(
            row_rect(&proof, 1),
            before,
            "revealing the source keeps the rule row's height"
        );

        // A selection overlapping the line also reveals the raw source.
        let second = source.find("  ---  ").expect("second rule");
        proof.editor.select(0, second + 2);
        ui.update();
        let rows = displayed_rows(&proof);
        assert_eq!(rows[1], "---");
        assert_eq!(rows[2].trim(), "---");
    }

    #[test]
    fn rule_lines_skip_code_fences_and_frontmatter_delimiters() {
        let proof = Proof::new();
        let source = "---\nuser.status: active\n---\n\nintro\n\n---\n\n```\n---\n```\n\n---\n";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        let intro = source.find("intro").expect("intro");
        proof.editor.select(intro, intro);
        ui.update();

        let rows = displayed_rows(&proof);
        assert_eq!(
            rows[0], "---",
            "the opening frontmatter delimiter stays source"
        );
        assert_eq!(rows[1], "user.status: active");
        assert_eq!(
            rows[2], "---",
            "the closing frontmatter delimiter stays source"
        );
        assert_eq!(rows[6], "<block>", "a rule after frontmatter renders");
        assert!(
            row_has_background(&proof, 6, CONTROL_BORDER),
            "the rendered rule has the control border colour"
        );
        assert_eq!(
            row_background_height(&proof, 6, CONTROL_BORDER),
            Some(HORIZONTAL_RULE_WIDTH),
            "the rendered rule is 1.5px thick"
        );
        assert_eq!(rows[8], "<block>", "the opening fence is code chrome");
        assert_eq!(rows[9], "---", "--- inside a code fence stays code");
        assert_eq!(rows[10], "<block>", "the closing fence is code chrome");
        assert_eq!(rows[12], "<block>", "a later rule still renders");
    }

    #[test]
    fn inline_code_has_a_distinct_background_text_colour_and_padding() {
        let proof = Proof::new();
        proof.source.set("a `code` b\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let node = find_text_containing(&proof, "code").expect("code text drawn");
        let (color, padding) = with_doc(|document| {
            let NodeKind::Text(text) = &document.nodes[node].kind else {
                panic!("inline code is text");
            };
            let span = text
                .rich
                .as_ref()
                .expect("rich text")
                .spans
                .iter()
                .find(|span| span.style.background == Some(INLINE_CODE_BG))
                .expect("a span carries the inline-code background");
            (span.style.color, span.style.padding_left.unwrap_or(0.0))
        });
        assert_eq!(color, Some(INLINE_CODE_TEXT));
        assert!(padding > 0.0, "inline code gets a little horizontal room");
    }

    #[test]
    fn checked_checkbox_checkmark_is_stroked_and_centred_in_its_box() {
        let proof = Proof::new();
        proof.source.set("intro\n- [x] done\n".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();

        let glyph = find_text_containing(&proof, &icons::CHECK.ch.to_string())
            .expect("the checked box draws its check glyph");
        with_doc(|document| {
            assert!(
                !document.nodes[glyph].computed.text_strokes.is_empty(),
                "the check mark gets a slightly heavier stroke"
            );
            let icon = document.nodes[glyph]
                .parent
                .expect("glyph sits in its icon box");
            assert!(
                matches!(
                    document.nodes[icon].computed.margin_left,
                    Length::Px(value) if value > 0.0
                ),
                "the mark is nudged for optical centring"
            );
        });
    }
}
