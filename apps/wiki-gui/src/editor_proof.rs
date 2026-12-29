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
use crate::source::Conflict;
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
    /// An Interpreter provider answered with an error code and message.
    InterpreterError {
        code: Option<i64>,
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
            let has_body = !content.body.trim().is_empty();
            let collapsed = signal(false);
            let fold = has_body.then_some(collapsed);
            let cap = interpreter_cap(
                embed,
                provider,
                source_text,
                resolver.clone(),
                content.partial,
                fold,
                breakout,
                unlink,
            );
            let mut column = div().flex().flex_col().child(cap);
            if has_body {
                let body_content = content.clone();
                column = column.child(dyn_view(move || {
                    if collapsed.get() {
                        div().into_view()
                    } else {
                        interpreter_body_view(&body_content, breakout)
                    }
                }));
            }
            breakout_root(column, breakout).into_view()
        }
        EmbedState::InterpreterUnavailable => {
            interpreter_line_view(embed, provider, icons::LINK_OFF, "未接続", None, resolver)
        }
        EmbedState::InterpreterError { code, message } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            "実行できませんでした",
            Some(interpreter_error_detail(*code, message)),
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
fn interpreter_error_detail(code: Option<i64>, message: &str) -> String {
    let message = short_interpreter_error(message);
    match code {
        Some(code) => format!("{code} {message}"),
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

/// The Interpreter display text. `text/markdown` is shown as plain text in
/// this proof surface rather than pulling in the markdown renderer; JSON is
/// monospace; any other media type is prefixed with its type name.
fn interpreter_body_view(content: &EmbedContent, breakout: Option<Signal<f32>>) -> View {
    let (sans, mono) = super::fonts();
    let media_type = content.language.trim();
    let is_json = media_type == "application/json";
    let known = matches!(
        media_type,
        "" | "text/markdown" | "text/plain" | "application/json"
    );
    let font = if is_json {
        mono.as_str()
    } else {
        sans.as_str()
    };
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
    if !known {
        column = column.child(
            text(media_type.to_owned())
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT),
        );
    }
    for line in content.body.split('\n') {
        let line = line.trim_end_matches('\r');
        let shown = if line.is_empty() { " " } else { line };
        column = column.child(
            text(shown.to_owned())
                .font_family(font)
                .text_size(if is_json { 12.5_f32 } else { 14.0_f32 })
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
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
mod tests;
