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
    RADIUS_ROUND, RADIUS_TINY, SCRIM_POPOVER, SUCCESS, SURFACE, SURFACE_HOVER, SURFACE_RAISED,
    TEXT, TEXT_FAINT, TEXT_MUTED, TYPE_BODY, TYPE_CAPTION, TYPE_CODE_EDITOR, TYPE_DETAIL,
    TYPE_EMBED_BODY, TYPE_EMBED_TITLE, TYPE_H1, TYPE_H2, TYPE_H3, TYPE_INLINE_CODE, TYPE_LABEL,
    TYPE_SMALL,
};
use crate::icons;
use crate::source::Conflict;
use crate::syntax;
use crate::ui::icon;
use anti_webui::prelude::*;
use harmion_wiki_core::{
    BlockKind, CodeBlock, ColumnPosition, CompletionPart, CompletionTrigger, Document, Edit, Embed,
    GUIDE_DASH_OFF, GUIDE_DASH_ON, InlineKind, KeyInput, LinkCompletionCandidate, LinkTarget,
    ListMarker, RowPosition, TableBlock, TableCell, TableCellPos, completion_patch,
    completion_trigger_at, context_for, cycle_task_at, delete_table_column, delete_table_row,
    embed_removal_range, evaluate as evaluate_edit_rule, fold_range, foldable_outline_starts,
    folded_hidden_item_count, hidden_line_indices, indent_guides, indent_guides_with_owners,
    indent_selection_with_folds, inline_elements, inline_spans, insert_table_column,
    insert_table_row, is_rule_key, line_index_of, move_outline_item_with_folds, outline_item_at,
    outline_parent_at, parse_document, parse_markdown_table, rank_link_candidates,
    remap_folds_across_edit, retain_folds, reveal_folds, table_column_width_ratios, task_item_at,
    toggle_fold, toggle_task_at, unescape_table_cell, update_table_cell, visible_list_controls,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

mod link;
#[cfg(test)]
use link::link_at;
pub(crate) use link::{
    LinkActivation, LinkClick, LinkGesture, LinkKind, LinkOpener, TitleSet, link_gesture, title_set,
};
use link::{PendingLinkClick, link_hit_at, link_is_missing};

mod embed;
use self::embed::*;
pub(crate) use self::embed::{
    AttachmentContent, AttachmentSaveDone, CollectionContent, CollectionItem, EmbedContent,
    EmbedEdit, EmbedRef, EmbedResolver, EmbedState, contain_size, embed_cache_key,
    embed_has_fragment, embeds_in, intrinsic_embed_state,
};
mod interpreter;
#[cfg(test)]
use harmion_wiki_core::FenceSpec;
use interpreter::interpreter_block_view;
mod table;
use self::table::*;
#[allow(unused_imports)]
pub(crate) use self::table::{TABLE_SCROLLBAR_HEIGHT, TABLE_SCROLLBAR_HIT_HEIGHT};

const KNOWN_TITLES: &[&str] = &["Folio", "今日のデイリー"];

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
    let pending_guide: Rc<RefCell<Option<PendingGuideClick>>> = Rc::new(RefCell::new(None));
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
                let previous = auto_source.get_untracked();
                let mapped = remap_folds_across_edit(&previous, &text, &current)
                    .unwrap_or_else(|| map_folds_after_edit(&current, edit));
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
        let auto_source = source;
        editor_widget = editor_widget.on_edit(move |edit| {
            if let Some(binding) = &edit_completion {
                binding.ui.armed.set(true);
            }
            let Some(text) = edit_editor.with(|data| data.text.to_string()) else {
                return;
            };
            if let Some(fold_signal) = edit_folds {
                let current = fold_signal.get_untracked();
                let previous = auto_source.get_untracked();
                let mapped = remap_folds_across_edit(&previous, &text, &current)
                    .unwrap_or_else(|| map_folds_after_edit(&current, edit));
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
                let pending_guide = pending_guide.clone();
                move |event| {
                    let Some(button) = event.button else {
                        return;
                    };
                    if button != PointerButton::Primary && button != PointerButton::Middle {
                        return;
                    }
                    if button == PointerButton::Primary && event.modifiers.alt {
                        pending_link.borrow_mut().take();
                        pending_guide.borrow_mut().take();
                        return;
                    }
                    if button == PointerButton::Primary
                        && let Some(hit) =
                            guide_hit_at_pointer(editor, host, folded, event.position, list_metrics)
                    {
                        *pending_guide.borrow_mut() = Some(PendingGuideClick {
                            owner_start: hit.owner_start,
                            position: event.position,
                            button,
                        });
                        pending_link.borrow_mut().take();
                        event.prevent_default();
                        event.stop_propagation();
                        return;
                    }
                    pending_guide.borrow_mut().take();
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
                let pending_guide = pending_guide.clone();
                move |event| {
                    if let Some(pending) = pending_guide.borrow_mut().take() {
                        if event.button != Some(pending.button) {
                            *pending_guide.borrow_mut() = Some(pending);
                            return;
                        }
                        let slop =
                            anti_webui::core::tree::with_doc(|document| document.scale.pxf(4.0));
                        if pending.position.distance(event.position) < slop
                            && let Some(owner_start) = pending.owner_start
                        {
                            toggle_fold_owner(editor, folded, owner_start);
                        }
                        event.prevent_default();
                        event.stop_propagation();
                        return;
                    }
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
                let pending_guide = pending_guide.clone();
                move |event| {
                    let slop = anti_webui::core::tree::with_doc(|document| document.scale.pxf(4.0));
                    let guide_position = pending_guide
                        .borrow()
                        .as_ref()
                        .map(|pending| pending.position);
                    if let Some(position) = guide_position
                        && position.distance(event.position) >= slop
                    {
                        pending_guide.borrow_mut().take();
                    }
                    let link_position = pending_link
                        .borrow()
                        .as_ref()
                        .map(|pending| pending.position);
                    if let Some(position) = link_position
                        && position.distance(event.position) >= slop
                    {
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
                if activation.kind == LinkKind::Wiki {
                    open_context(activation, event.position);
                }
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
            if move_outline_key(editor, host, folded, event) {
                return;
            }
            if skip_fold_motion(editor, host, folded, event) {
                return;
            }
            if fold_shortcut_key(editor, host, folded, event) {
                return;
            }
            if toggle_task_key(editor, host, event) {
                return;
            }
            if cycle_task_key(editor, host, folded, event) {
                return;
            }
            if indent_outline_key(editor, host, folded, event) {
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
    if event.is_default_prevented() || event.modifiers.line() || event.modifiers.alt {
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
        target: click.target,
        kind: click.kind,
        gesture: link_gesture(event.modifiers),
        click: click.click,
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

/// Types around the selection: `*`, `` ` ``, `~`, `[` and `(` wrap it instead of replacing it,
/// and `Ctrl+B` makes the selection bold. Only the focused main editor wraps; keys in a table cell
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
            Some("[") => ("[", "]"),
            Some("(") => ("(", ")"),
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
            // Every marker keeps the inner text selected so pressing the same
            // marker again nests it (`*a*` -> `**a**`, `~a~` -> `~~a~~`,
            // `[a]` -> `[[a]]`), and the caret can step out to follow with
            // another marker.
            let (anchor, focus) = (inner_start, inner_end);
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
/// Half-width of the pointer target around a guide's 2px column. Adjacent
/// guide columns are 33px apart, so their hit regions stay disjoint.
const GUIDE_HIT_HALF_WIDTH: f32 = 12.0;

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
        // Claim the press like the task checkbox: the editor's link hit-test
        // otherwise runs at the pointer in the left gutter and opens a link
        // that begins the line, while the click also toggles the fold.
        .on_pointer_down(move |event| {
            event.prevent_default();
            event.stop_propagation();
        })
        .on_click(move |event| {
            event.stop_propagation();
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

/// A quiet ellipsis and hidden item count after a folded item's line.
fn fold_ellipsis_view(metrics: ListMetrics, count: usize) -> View {
    let label = if count > 0 {
        format!(" … {count}")
    } else {
        " …".to_owned()
    };
    div()
        .h(metrics.line_height)
        .mb(-metrics.descent())
        .flex()
        .items_center()
        .child(text(label).text_color(TEXT_FAINT))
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
    if !(event.modifiers.primary()
        && !event.modifiers.shift
        && !event.modifiers.alt
        && event.key == Key::Named(NamedKey::Enter))
    {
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

fn host_is_focused(host: NodeRef) -> bool {
    let Some(host_id) = host.get() else {
        return false;
    };
    anti_webui::core::tree::with_doc(|d| d.state.focused) == Some(host_id)
}

fn editor_edit_state(editor: EditorRef) -> Option<(String, usize, usize, bool, bool)> {
    editor.with(|e| {
        (
            e.text.to_string(),
            e.anchor,
            e.focus,
            e.preedit.is_some(),
            e.read_only,
        )
    })
}

fn line_start_offset(text: &str, offset: usize) -> usize {
    let at = offset.min(text.len());
    text[..at].rfind('\n').map_or(0, |index| index + 1)
}

/// Whether any line the selection touches is a list item, including a task or
/// ordered item.
fn selection_touches_list(text: &str, anchor: usize, focus: usize) -> bool {
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let last = if end > start && text.as_bytes().get(end - 1) == Some(&b'\n') {
        end - 1
    } else {
        end
    };
    let mut line_start = line_start_offset(text, start);
    loop {
        if outline_item_at(text, line_start).is_some() {
            return true;
        }
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |index| line_start + index);
        if line_end >= last {
            return false;
        }
        line_start = line_end + 1;
    }
}

/// The smallest byte replacement that turns `old` into `new`, kept on UTF-8
/// character boundaries.
fn minimal_replacement<'a>(old: &str, new: &'a str) -> Option<(Range<usize>, &'a str)> {
    if old == new {
        return None;
    }
    let mut prefix = 0;
    let mut old_chars = old.chars();
    let mut new_chars = new.chars();
    loop {
        match (old_chars.next(), new_chars.next()) {
            (Some(a), Some(b)) if a == b => prefix += a.len_utf8(),
            _ => break,
        }
    }
    let mut suffix = 0;
    let mut old_rev = old[prefix..].chars().rev();
    let mut new_rev = new[prefix..].chars().rev();
    loop {
        match (old_rev.next(), new_rev.next()) {
            (Some(a), Some(b)) if a == b => suffix += a.len_utf8(),
            _ => break,
        }
    }
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    Some((prefix..old_end, &new[prefix..new_end]))
}

/// Applies a core edit as one undoable replace. When `folds` is given, the
/// already-remapped fold starts replace the interim mapping done by `on_edit`.
fn apply_core_edit(
    editor: EditorRef,
    old_text: &str,
    edit: &Edit,
    folds: Option<(Signal<Vec<usize>>, Vec<usize>)>,
) {
    let Some((range, replacement)) = minimal_replacement(old_text, &edit.text) else {
        return;
    };
    editor.replace_and_select(range, replacement, edit.start, edit.end);
    if let Some((fold_signal, folds)) = folds
        && fold_signal.get_untracked() != folds
    {
        fold_signal.set(folds);
        editor.redecorate();
    }
}

/// The deepest visible folded item whose subtree contains `offset`.
fn visible_fold_ancestor_start(
    text: &str,
    folds: &[usize],
    hidden: &BTreeSet<usize>,
    offset: usize,
) -> Option<usize> {
    let mut found = None;
    for &start in folds {
        if hidden.contains(&line_index_of(text, start)) {
            continue;
        }
        let Some(item) = outline_item_at(text, start) else {
            continue;
        };
        if item.start != start {
            continue;
        }
        let Some((_, end)) = fold_range(text, &item) else {
            continue;
        };
        if offset > item.end && offset <= end {
            found = Some(start);
        }
    }
    found
}

fn apply_fold_state(
    editor: EditorRef,
    text: &str,
    fold_signal: Signal<Vec<usize>>,
    next: Vec<usize>,
    anchor: usize,
    focus: usize,
    fallback_owner: Option<usize>,
) {
    if !next.is_empty() {
        let hidden: BTreeSet<usize> = hidden_line_indices(text, &next).into_iter().collect();
        let anchor_hidden = hidden.contains(&line_index_of(text, anchor));
        let focus_hidden = hidden.contains(&line_index_of(text, focus));
        if anchor_hidden || focus_hidden {
            let from = if focus_hidden { focus } else { anchor };
            let target = visible_fold_ancestor_start(text, &next, &hidden, from).or_else(|| {
                fallback_owner.filter(|owner| !hidden.contains(&line_index_of(text, *owner)))
            });
            if let Some(target) = target {
                editor.select(target, target);
            }
        }
    }
    if fold_signal.get_untracked() != next {
        fold_signal.set(next);
        editor.redecorate();
    }
}

#[derive(Clone, Copy)]
struct GuideHit {
    /// The foldable owner's line-start offset, or `None` when the guide's
    /// owner crosses a protected block and must not fold.
    owner_start: Option<usize>,
}

/// A pointer press on a guide column, claimed until the pointer is released
/// without dragging away from the press point.
struct PendingGuideClick {
    owner_start: Option<usize>,
    position: PointF,
    button: PointerButton,
}

fn toggle_fold_owner(
    editor: EditorRef,
    folded: Option<Signal<Vec<usize>>>,
    owner_start: usize,
) -> bool {
    let Some(fold_signal) = folded else {
        return false;
    };
    let Some((text, anchor, focus, preedit, read_only)) = editor_edit_state(editor) else {
        return false;
    };
    if preedit || read_only {
        return false;
    }
    let current = fold_signal.get_untracked();
    let next = toggle_fold(&text, &current, owner_start);
    if next == current {
        return false;
    }
    apply_fold_state(
        editor,
        &text,
        fold_signal,
        next,
        anchor,
        focus,
        Some(owner_start),
    );
    true
}

/// The guide nearest the pointer on the pointer's line, if the pointer is
/// within the guide column's hit width. The row's left edge is taken from the
/// laid-out row under the pointer, so wrapped continuation lines and active
/// raw-prefix padding use the same `guide_x(anchor)` coordinate as the
/// background image.
fn guide_hit_at_pointer(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    pointer: PointF,
    metrics: ListMetrics,
) -> Option<GuideHit> {
    let fold_signal = folded?;
    let (text, preedit, read_only) = editor.with(|data| {
        (
            data.text.to_string(),
            data.preedit.is_some(),
            data.read_only,
        )
    })?;
    if preedit || read_only {
        return None;
    }
    let offset = editor.offset_at(pointer)?;
    let line = line_index_of(&text, offset);
    let folds = fold_signal.get_untracked();
    let guides = indent_guides_with_owners(&text, &folds);
    if guides.is_empty() {
        return None;
    }
    let host_id = host.get()?;
    let row_left = anti_webui::core::tree::with_doc(|document| {
        let host = document.nodes.get(host_id)?;
        host.children.iter().find_map(|&child| {
            let rect = document.window_rect(child)?;
            let top = rect.y as f32;
            let bottom = (rect.y + rect.height) as f32;
            (pointer.y >= top && pointer.y < bottom).then_some(rect.x)
        })
    })?;
    let mut best: Option<(f32, Option<usize>)> = None;
    for guide in guides.iter().filter(|guide| guide.line == line) {
        let center = row_left as f32 + metrics.guide_x(guide.anchor);
        let distance = (pointer.x - center).abs();
        if distance <= GUIDE_HIT_HALF_WIDTH
            && best.is_none_or(|(best_distance, _)| distance < best_distance)
        {
            best = Some((distance, guide.foldable.then_some(guide.owner_start)));
        }
    }
    best.map(|(_, owner_start)| GuideHit { owner_start })
}

/// `Alt+↑/↓` moves the item on the caret's line, together with its subtree,
/// one sibling up or down. Handled before `skip_fold_motion` so Alt never
/// becomes a vertical caret move or a hidden-row skip.
fn move_outline_key(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    event: &KeyboardEvent,
) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    let m = event.modifiers;
    if !m.alt || m.primary() || m.shift || m.logo {
        return false;
    }
    let up = match event.key {
        Key::Named(NamedKey::ArrowUp) => true,
        Key::Named(NamedKey::ArrowDown) => false,
        _ => return false,
    };
    let Some(fold_signal) = folded else {
        return false;
    };
    if !host_is_focused(host) {
        return false;
    }
    let Some((text, anchor, focus, preedit, read_only)) = editor_edit_state(editor) else {
        return false;
    };
    if preedit || read_only {
        return false;
    }
    event.prevent_default();
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let current = fold_signal.get_untracked();
    if let Some((mut edit, folds)) = move_outline_item_with_folds(&text, start, end, up, &current) {
        if anchor > focus {
            std::mem::swap(&mut edit.start, &mut edit.end);
        }
        apply_core_edit(editor, &text, &edit, Some((fold_signal, folds)));
    }
    true
}

/// `Ctrl+.` toggles the current or enclosing foldable item; `Ctrl+Shift+.`
/// folds every foldable item or unfolds all of them.
fn fold_shortcut_key(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    event: &KeyboardEvent,
) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    let m = event.modifiers;
    let toggle = m.primary() && !m.alt && !m.shift && event.key.is_char('.');
    let all =
        m.primary() && !m.alt && m.shift && (event.key.is_char('.') || event.key.is_char('>'));
    if !toggle && !all {
        return false;
    }
    let Some(fold_signal) = folded else {
        return false;
    };
    if !host_is_focused(host) {
        return false;
    }
    let Some((text, anchor, focus, preedit, read_only)) = editor_edit_state(editor) else {
        return false;
    };
    if preedit || read_only {
        return false;
    }
    event.prevent_default();
    if event.repeat {
        return true;
    }
    let current = fold_signal.get_untracked();
    if toggle {
        let Some(owner) = outline_parent_at(&text, focus) else {
            return true;
        };
        let next = toggle_fold(&text, &current, owner);
        if next != current {
            apply_fold_state(editor, &text, fold_signal, next, anchor, focus, Some(owner));
        }
    } else {
        let next = if current.is_empty() {
            foldable_outline_starts(&text)
        } else {
            Vec::new()
        };
        if next != current {
            apply_fold_state(editor, &text, fold_signal, next, anchor, focus, None);
        }
    }
    true
}

/// `Ctrl+Shift+L` cycles the caret line's bullet through plain bullet,
/// unchecked task and checked task.
fn cycle_task_key(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    event: &KeyboardEvent,
) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    let m = event.modifiers;
    if !(m.primary() && m.shift && !m.alt && event.key.is_char('l')) {
        return false;
    }
    if folded.is_none() || !host_is_focused(host) {
        return false;
    }
    let Some((text, anchor, focus, preedit, read_only)) = editor_edit_state(editor) else {
        return false;
    };
    if preedit || read_only {
        return false;
    }
    event.prevent_default();
    let Some(mut edit) = cycle_task_at(&text, focus) else {
        return true;
    };
    if anchor != focus {
        let Some((range, replacement)) = minimal_replacement(&text, &edit.text) else {
            return true;
        };
        let map = |offset: usize| -> usize {
            if range.start == range.end {
                if offset >= range.start {
                    offset + replacement.len()
                } else {
                    offset
                }
            } else if offset < range.start {
                offset
            } else if offset >= range.end {
                offset - (range.end - range.start) + replacement.len()
            } else {
                range.start + (offset - range.start).min(replacement.len())
            }
        };
        edit.start = map(anchor);
        edit.end = map(focus);
    }
    apply_core_edit(editor, &text, &edit, None);
    true
}

/// Tab / Shift+Tab on any list line moves the selected line or lines and their
/// descendants one two-space level, keeping the hierarchy intact.
fn indent_outline_key(
    editor: EditorRef,
    host: NodeRef,
    folded: Option<Signal<Vec<usize>>>,
    event: &KeyboardEvent,
) -> bool {
    if event.is_default_prevented() {
        return false;
    }
    let m = event.modifiers;
    if m.primary() || m.alt || m.logo || event.key != Key::Named(NamedKey::Tab) {
        return false;
    }
    let Some(fold_signal) = folded else {
        return false;
    };
    if !host_is_focused(host) {
        return false;
    }
    let Some((text, anchor, focus, preedit, read_only)) = editor_edit_state(editor) else {
        return false;
    };
    if preedit || read_only || !selection_touches_list(&text, anchor, focus) {
        return false;
    }
    event.prevent_default();
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let current = fold_signal.get_untracked();
    let (mut edit, folds) =
        indent_selection_with_folds(&text, start, end, !m.shift, "  ", &current);
    if edit.text == text {
        return true;
    }
    if anchor > focus {
        std::mem::swap(&mut edit.start, &mut edit.end);
    }
    apply_core_edit(editor, &text, &edit, Some((fold_signal, folds)));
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
                let count = folded_hidden_item_count(cx.text, control.line_start);
                let key = hash_of(&format!(
                    "fold-ellipsis {line} {} {count}",
                    control.line_start
                ));
                look.replace.push((
                    line_range.len()..line_range.len(),
                    Some(Widget::new(key, move || fold_ellipsis_view(metrics, count))),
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
type SaveAttachmentResult = Result<Option<std::path::PathBuf>, String>;

#[derive(Clone, Default)]
pub(crate) struct StaticEmbedResolver {
    entries: Rc<RefCell<HashMap<String, EmbedState>>>,
    opened: Rc<RefCell<Vec<(String, String, String)>>>,
    opened_attachments: Rc<RefCell<Vec<String>>>,
    retried_attachments: Rc<RefCell<Vec<String>>>,
    copied_attachments: Rc<RefCell<Vec<String>>>,
    saved_attachments: Rc<RefCell<Vec<String>>>,
    externally_opened_attachments: Rc<RefCell<Vec<String>>>,
    copy_result: Rc<RefCell<Option<Result<(), String>>>>,
    save_result: Rc<RefCell<Option<SaveAttachmentResult>>>,
    notifications: Rc<RefCell<Vec<String>>>,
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

    #[cfg(test)]
    pub(crate) fn set_copy_result(&self, result: Result<(), String>) {
        *self.copy_result.borrow_mut() = Some(result);
    }

    #[cfg(test)]
    pub(crate) fn set_save_result(&self, result: SaveAttachmentResult) {
        *self.save_result.borrow_mut() = Some(result);
    }

    #[cfg(test)]
    pub(crate) fn notifications(&self) -> Vec<String> {
        self.notifications.borrow().clone()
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

    fn copy_attachment(
        &self,
        name: &str,
        _bytes: &Arc<[u8]>,
        _media_type: &str,
    ) -> Result<(), String> {
        self.copied_attachments.borrow_mut().push(name.to_owned());
        self.copy_result.borrow().clone().unwrap_or(Ok(()))
    }

    fn save_attachment(&self, name: &str, _bytes: &Arc<[u8]>, done: AttachmentSaveDone) {
        self.saved_attachments.borrow_mut().push(name.to_owned());
        let outcome = self
            .save_result
            .borrow()
            .clone()
            .unwrap_or_else(|| Ok(Some(std::path::PathBuf::from(name))));
        done(outcome);
    }

    fn notify(&self, message: &str) {
        self.notifications.borrow_mut().push(message.to_owned());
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

    fn copy_attachment(
        &self,
        name: &str,
        bytes: &Arc<[u8]>,
        media_type: &str,
    ) -> Result<(), String> {
        self.inner.copy_attachment(name, bytes, media_type)
    }

    fn save_attachment(&self, name: &str, bytes: &Arc<[u8]>, done: AttachmentSaveDone) {
        self.inner.save_attachment(name, bytes, done);
    }

    fn notify(&self, message: &str) {
        self.inner.notify(message);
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

#[cfg(test)]
mod tests;
