//! Folio document semantics over UniFFI.
//!
//! This crate is only linked by the Folio app. The SDK data plane
//! (`client-ffi`) must not depend on `wiki-core` or expose parsing.

uniffi::setup_scaffolding!();

use harmion_wiki_core as core;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FolioError {
    #[error("invalid document: {detail}")]
    Parse { detail: String },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Block {
    pub start: i32,
    pub end: i32,
    pub start_line: i32,
    pub end_line: i32,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum BlockKind {
    Heading {
        level: i32,
        text: String,
    },
    Paragraph {
        text: String,
    },
    Quote {
        text: String,
    },
    Bullet {
        marker: ListMarker,
        indent: i32,
        depth: i32,
        text: String,
    },
    Code {
        info: String,
        language: String,
        text: String,
        closed: bool,
    },
    Table {
        align: Vec<Alignment>,
        rows: Vec<TableRow>,
    },
    Embed {
        embed: Embed,
    },
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum ListMarker {
    Bullet { marker: String },
    Ordered { number: i64, delimiter: String },
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TableRow {
    pub line: i32,
    pub cells: Vec<TableCell>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TableCell {
    pub text: String,
    pub start: i32,
    pub end: i32,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum Embed {
    Page {
        raw: String,
        id: Option<String>,
        title: Option<String>,
        fragment: Option<String>,
        label: Option<String>,
    },
    Fence {
        spec: FenceSpec,
        body: String,
        closed: bool,
    },
    Query {
        text: String,
        terms: Option<Vec<CollectionTerm>>,
    },
    Interpreter {
        provider: String,
        args: String,
    },
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum CollectionTerm {
    Kind {
        name: String,
    },
    StringEquals {
        namespace: String,
        key: String,
        value: String,
    },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CollectionAttribute {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CollectionCandidate {
    pub id: String,
    pub kinds: Vec<String>,
    pub attributes: Vec<CollectionAttribute>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CollectionSelection {
    pub ids: Vec<String>,
    pub hidden: i32,
}

struct Candidate {
    id: String,
    kinds: Vec<String>,
    attributes: Vec<CollectionAttribute>,
}

impl core::CollectionCandidate for Candidate {
    fn content_id(&self) -> &str {
        &self.id
    }

    fn has_kind(&self, kind: &str) -> bool {
        self.kinds.iter().any(|candidate| candidate == kind)
    }

    fn attribute_matches(&self, namespace: &str, key: &str, value: &str) -> bool {
        self.attributes
            .iter()
            .filter(|attribute| attribute.namespace == namespace && attribute.key == key)
            .any(|attribute| {
                attribute.value == value || attribute.values.iter().any(|item| item == value)
            })
    }
}

#[uniffi::export]
pub fn canonical_content_id(target: String) -> Option<String> {
    core::canonical_content_id(&target)
}

#[uniffi::export]
pub fn collection_members(ids: Vec<String>, ancestors: Vec<String>) -> Vec<String> {
    core::collection_members(ids, &ancestors)
}

#[uniffi::export]
pub fn collection_max_items() -> i32 {
    core::COLLECTION_MAX_ITEMS as i32
}

#[uniffi::export]
pub fn select_collection(
    terms: Vec<CollectionTerm>,
    candidates: Vec<CollectionCandidate>,
    ancestors: Vec<String>,
    limit: i32,
) -> CollectionSelection {
    let terms: Vec<core::CollectionTerm> = terms
        .into_iter()
        .map(|term| match term {
            CollectionTerm::Kind { name } => core::CollectionTerm::Kind(name),
            CollectionTerm::StringEquals {
                namespace,
                key,
                value,
            } => core::CollectionTerm::StringEquals {
                namespace,
                key,
                value,
            },
        })
        .collect();
    let candidates: Vec<Candidate> = candidates
        .into_iter()
        .map(|candidate| Candidate {
            id: candidate.id,
            kinds: candidate.kinds,
            attributes: candidate.attributes,
        })
        .collect();
    let references: Vec<&Candidate> = candidates.iter().collect();
    let (selected, hidden) =
        core::select_collection(&terms, &references, &ancestors, limit.max(0) as usize);
    CollectionSelection {
        ids: selected.into_iter().map(|item| item.id.clone()).collect(),
        hidden: hidden as i32,
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FenceSpec {
    pub preset: String,
    pub language: String,
    pub kinds: Vec<String>,
    pub id: Option<String>,
}

/// Parse a wiki body with the shared block model. Offsets are UTF-16 code
/// units, matching Kotlin strings.
#[uniffi::export]
pub fn parse_document(body: String) -> Result<Document, FolioError> {
    let document = core::parse_document(&body).map_err(|error| FolioError::Parse {
        detail: error.to_string(),
    })?;
    let offsets = Utf16Offsets::new(&body);
    Ok(Document {
        blocks: document
            .blocks
            .iter()
            .map(|block| block_json(&offsets, block))
            .collect(),
    })
}

/// A saved body always ends with one newline; an empty body is one blank line.
#[uniffi::export]
pub fn normalize_body(body: String) -> String {
    core::normalize_body(&body)
}

/// Rewrite title-based wiki links to a renamed page. Canonical `id:` links,
/// labels, fragments, code fences and inline code follow the core rules.
#[uniffi::export]
pub fn rewrite_title_links(text: String, old_title: String, new_title: String) -> Option<String> {
    core::rewrite_title_links(&text, &old_title, &new_title)
}

mod convert;
use convert::*;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum InlineKind {
    Text,
    Code,
    Link,
    Marker,
    Hidden,
    WebLink,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct InlineSpan {
    pub start: i32,
    pub end: i32,
    pub kind: InlineKind,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub target: Option<String>,
    pub label: Option<String>,
}

/// Inline Markdown spans for one text run. Offsets are UTF-16 code units.
#[uniffi::export]
pub fn inline_spans(text: String) -> Vec<InlineSpan> {
    let offsets = Utf16Offsets::new(&text);
    core::inline_spans(&text)
        .into_iter()
        .map(|span| InlineSpan {
            start: offsets.at(span.start),
            end: offsets.at(span.end),
            kind: match span.kind {
                core::InlineKind::Text => InlineKind::Text,
                core::InlineKind::Code => InlineKind::Code,
                core::InlineKind::Link => InlineKind::Link,
                core::InlineKind::WebLink => InlineKind::WebLink,
                core::InlineKind::Marker => InlineKind::Marker,
                core::InlineKind::Hidden => InlineKind::Hidden,
            },
            bold: span.bold,
            italic: span.italic,
            strike: span.strike,
            target: span.target,
            label: span.label,
        })
        .collect()
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Link {
    pub raw: String,
    pub target: String,
    pub label: Option<String>,
    pub embed: bool,
    pub line: i32,
    pub start: i32,
    pub end: i32,
}

/// Links in a body, skipping fenced and inline code. Offsets are UTF-16.
#[uniffi::export]
pub fn parse_links(text: String) -> Vec<Link> {
    let offsets = Utf16Offsets::new(&text);
    core::parse_links(&text)
        .into_iter()
        .map(|link| Link {
            raw: link.raw,
            target: link.target,
            label: link.label,
            embed: link.embed,
            line: link.line as i32,
            start: offsets.at(link.start),
            end: offsets.at(link.end),
        })
        .collect()
}

#[cfg(test)]
mod inline_link_tests;

#[derive(Debug, Clone, uniffi::Record)]
pub struct EditorEdit {
    pub text: String,
    pub start: i32,
    pub end: i32,
}

fn edit_json(edit: core::Edit) -> EditorEdit {
    let offsets = Utf16Offsets::new(&edit.text);
    EditorEdit {
        start: offsets.at(edit.start),
        text: edit.text,
        end: offsets.at(edit.end),
    }
}

#[uniffi::export]
pub fn toggle_bullet(text: String, start: i32, end: i32) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::toggle_bullet(
        &text,
        offsets.byte_at(start),
        offsets.byte_at(end),
    ))
}

#[uniffi::export]
pub fn toggle_quote(text: String, start: i32, end: i32) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::toggle_quote(
        &text,
        offsets.byte_at(start),
        offsets.byte_at(end),
    ))
}

#[uniffi::export]
pub fn indent_selection(
    text: String,
    start: i32,
    end: i32,
    indent: bool,
    unit: String,
) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::indent_selection(
        &text,
        offsets.byte_at(start),
        offsets.byte_at(end),
        indent,
        &unit,
    ))
}

#[uniffi::export]
pub fn backspace_outdent(text: String, cursor: i32, unit: String) -> Option<EditorEdit> {
    let offsets = Utf16Offsets::new(&text);
    core::backspace_outdent(&text, offsets.byte_at(cursor), &unit).map(edit_json)
}

#[uniffi::export]
pub fn continue_list(
    old: String,
    new_text: String,
    caret: i32,
    composing: bool,
    unit: String,
) -> Option<EditorEdit> {
    let offsets = Utf16Offsets::new(&new_text);
    core::continue_list(&old, &new_text, offsets.byte_at(caret), composing, &unit).map(edit_json)
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct OutlineItem {
    pub start: i32,
    pub end: i32,
    pub indent: i32,
    pub marker_start: i32,
    pub content_start: i32,
    pub ordered: bool,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct OutlineRange {
    pub start: i32,
    pub end: i32,
}

fn outline_item_json(offsets: &Utf16Offsets, item: core::OutlineEditItem) -> OutlineItem {
    OutlineItem {
        start: offsets.at(item.start),
        end: offsets.at(item.end),
        indent: item.indent as i32,
        marker_start: offsets.at(item.marker_start),
        content_start: offsets.at(item.content_start),
        ordered: item.ordered,
    }
}

/// The byte offset of the end of the line containing `byte` (the `\n` itself,
/// or the end of the text). `byte` must be a character boundary.
fn line_end_byte(text: &str, byte: usize) -> usize {
    let at = byte.min(text.len());
    text[at..].find('\n').map_or(text.len(), |index| at + index)
}

fn outline_item_core(
    offsets: &Utf16Offsets,
    text: &str,
    item: &OutlineItem,
) -> core::OutlineEditItem {
    core::OutlineEditItem {
        start: offsets.byte_at(item.start),
        // The outline walk resumes on the next line, so `end` must land on a
        // line end; a mid-line offset would slice inside a character.
        end: line_end_byte(text, offsets.byte_at(item.end)),
        indent: item.indent.max(0) as usize,
        marker_start: offsets.byte_at(item.marker_start),
        content_start: offsets.byte_at(item.content_start),
        ordered: item.ordered,
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ListControl {
    pub line_start: i32,
    pub marker_start: i32,
    pub marker_end: i32,
    pub checked: Option<bool>,
    pub has_children: bool,
    pub folded: bool,
}

fn list_control_json(offsets: &Utf16Offsets, control: core::ListControl) -> ListControl {
    ListControl {
        line_start: offsets.at(control.line_start),
        marker_start: offsets.at(control.marker_start),
        marker_end: offsets.at(control.marker_end),
        checked: control.checked,
        has_children: control.has_children,
        folded: control.folded,
    }
}

/// The list control for the line starting at `line_start`, using the same
/// protected-block rules as the Rust editor.
#[uniffi::export]
pub fn list_control_for_line(
    text: String,
    line_start: i32,
    folded_starts: Vec<i32>,
) -> Option<ListControl> {
    let offsets = Utf16Offsets::new(&text);
    let starts: Vec<usize> = folded_starts
        .into_iter()
        .map(|start| offsets.byte_at(start))
        .collect();
    core::list_control_for_line(&text, offsets.byte_at(line_start), &starts)
        .map(|control| list_control_json(&offsets, control))
}

/// List controls visible on inactive lines. `active_lines` are zero-based line
/// indices; folded starts and returned offsets are UTF-16 code units.
#[uniffi::export]
pub fn visible_list_controls(
    text: String,
    active_lines: Vec<i32>,
    folded_starts: Vec<i32>,
) -> Vec<ListControl> {
    let offsets = Utf16Offsets::new(&text);
    let active: Vec<usize> = active_lines
        .into_iter()
        .map(|line| line.max(0) as usize)
        .collect();
    let starts: Vec<usize> = folded_starts
        .into_iter()
        .map(|start| offsets.byte_at(start))
        .collect();
    core::visible_list_controls(&text, &active, &starts)
        .into_iter()
        .map(|control| list_control_json(&offsets, control))
        .collect()
}

#[uniffi::export]
pub fn outline_item_at(text: String, offset: i32) -> Option<OutlineItem> {
    let offsets = Utf16Offsets::new(&text);
    core::outline_item_at(&text, offsets.byte_at(offset))
        .map(|item| outline_item_json(&offsets, item))
}

#[uniffi::export]
pub fn outline_has_children(text: String, item: OutlineItem) -> bool {
    let offsets = Utf16Offsets::new(&text);
    core::outline_has_children(&text, &outline_item_core(&offsets, &text, &item))
}

#[uniffi::export]
pub fn outline_subtree_end(text: String, item: OutlineItem) -> i32 {
    let offsets = Utf16Offsets::new(&text);
    let end = core::outline_subtree_end(&text, &outline_item_core(&offsets, &text, &item));
    offsets.at(end)
}

#[uniffi::export]
pub fn fold_range(text: String, item: OutlineItem) -> Option<OutlineRange> {
    let offsets = Utf16Offsets::new(&text);
    core::fold_range(&text, &outline_item_core(&offsets, &text, &item)).map(|(start, end)| {
        OutlineRange {
            start: offsets.at(start),
            end: offsets.at(end),
        }
    })
}

#[uniffi::export]
pub fn hidden_line_indices(text: String, folded_starts: Vec<i32>) -> Vec<i32> {
    let offsets = Utf16Offsets::new(&text);
    let starts: Vec<usize> = folded_starts
        .into_iter()
        .map(|start| offsets.byte_at(start))
        .collect();
    core::hidden_line_indices(&text, &starts)
        .into_iter()
        .map(|line| line as i32)
        .collect()
}

#[uniffi::export]
pub fn toggle_fold(text: String, folded_starts: Vec<i32>, line_start: i32) -> Vec<i32> {
    let offsets = Utf16Offsets::new(&text);
    let starts: Vec<usize> = folded_starts
        .into_iter()
        .map(|start| offsets.byte_at(start))
        .collect();
    core::toggle_fold(&text, &starts, offsets.byte_at(line_start))
        .into_iter()
        .map(|start| offsets.at(start))
        .collect()
}

#[uniffi::export]
pub fn retain_folds(text: String, folded_starts: Vec<i32>) -> Vec<i32> {
    let offsets = Utf16Offsets::new(&text);
    let starts: Vec<usize> = folded_starts
        .into_iter()
        .map(|start| offsets.byte_at(start))
        .collect();
    core::retain_folds(&text, &starts)
        .into_iter()
        .map(|start| offsets.at(start))
        .collect()
}

#[uniffi::export]
pub fn move_outline_item(text: String, start: i32, end: i32, up: bool) -> Option<EditorEdit> {
    let offsets = Utf16Offsets::new(&text);
    core::move_outline_item(&text, offsets.byte_at(start), offsets.byte_at(end), up).map(edit_json)
}

#[uniffi::export]
pub fn can_move_outline_item(text: String, start: i32, up: bool) -> bool {
    let offsets = Utf16Offsets::new(&text);
    core::can_move_outline_item(&text, offsets.byte_at(start), up)
}

#[uniffi::export]
pub fn tap_on_outline_marker(text: String, offset: i32) -> Option<OutlineItem> {
    let offsets = Utf16Offsets::new(&text);
    core::tap_on_outline_marker(&text, offsets.byte_at(offset))
        .map(|item| outline_item_json(&offsets, item))
}

#[uniffi::export]
pub fn line_index_of(text: String, offset: i32) -> i32 {
    let offsets = Utf16Offsets::new(&text);
    core::line_index_of(&text, offsets.byte_at(offset)) as i32
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskItem {
    pub start: i32,
    pub end: i32,
    pub indent: i32,
    pub marker_start: i32,
    pub marker_end: i32,
    pub checkbox_start: i32,
    pub checked: bool,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct TaskToggle {
    pub start: i32,
    pub end: i32,
    pub checked: bool,
}

/// The task item on the line containing UTF-16 `offset`.
#[uniffi::export]
pub fn task_item_at(text: String, offset: i32) -> Option<TaskItem> {
    let offsets = Utf16Offsets::new(&text);
    core::task_item_at(&text, offsets.byte_at(offset)).map(|task| TaskItem {
        start: offsets.at(task.start),
        end: offsets.at(task.end),
        indent: task.indent as i32,
        marker_start: offsets.at(task.marker_start),
        marker_end: offsets.at(task.marker_end),
        checkbox_start: offsets.at(task.checkbox_start),
        checked: task.checked,
    })
}

/// The checkbox range and next state for the task at UTF-16 `offset`.
#[uniffi::export]
pub fn toggle_task_at(text: String, offset: i32) -> Option<TaskToggle> {
    let offsets = Utf16Offsets::new(&text);
    core::toggle_task_at(&text, offsets.byte_at(offset)).map(|toggle| TaskToggle {
        start: offsets.at(toggle.start),
        end: offsets.at(toggle.end),
        checked: toggle.checked,
    })
}

/// Toggle the task at UTF-16 `offset` and return the new text and caret.
#[uniffi::export]
pub fn toggle_task(text: String, offset: i32) -> Option<EditorEdit> {
    let offsets = Utf16Offsets::new(&text);
    core::toggle_task(&text, offsets.byte_at(offset)).map(edit_json)
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PageRef {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub aliases: Vec<String>,
    /// `wiki.type`: `page`, `snippet`, `attachment`, ...
    pub content_type: String,
    /// Creation time in Unix epoch microseconds; zero when unavailable.
    pub created_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PageUpdate {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub aliases: Vec<String>,
    pub content_type: String,
    pub created_at: i64,
    pub body: String,
}

fn core_page_ref(page: PageRef) -> core::PageRef {
    core::PageRef {
        id: page.id,
        title: page.title,
        updated_at: page.updated_at,
        aliases: page.aliases,
        content_type: page.content_type,
        created_at: page.created_at,
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Related {
    pub page: String,
    pub via: String,
    pub weight: i32,
}

#[derive(uniffi::Object)]
pub struct LinkGraphHandle {
    graph: core::LinkGraph,
}

#[uniffi::export]
impl LinkGraphHandle {
    #[uniffi::constructor]
    pub fn new(pages: Vec<PageRef>, bodies: HashMap<String, String>) -> Arc<Self> {
        let pages = pages.into_iter().map(core_page_ref).collect();
        let bodies = bodies.into_iter().collect();
        Arc::new(Self {
            graph: core::LinkGraph::new(pages, &bodies),
        })
    }

    /// Return a fresh immutable snapshot with only the supplied pages updated
    /// or removed. The receiver stays unchanged for readers holding it.
    pub fn apply_delta(&self, upserted: Vec<PageUpdate>, removed: Vec<String>) -> Arc<Self> {
        let upserted = upserted
            .into_iter()
            .map(|update| core::PageUpdate {
                page: core::PageRef {
                    id: update.id,
                    title: update.title,
                    updated_at: update.updated_at,
                    aliases: update.aliases,
                    content_type: update.content_type,
                    created_at: update.created_at,
                },
                body: update.body,
            })
            .collect();
        Arc::new(Self {
            graph: self.graph.apply_delta(upserted, removed),
        })
    }

    pub fn resolve(&self, authored: String) -> Option<String> {
        self.graph.resolve(&authored)
    }

    pub fn resolve_node(&self, authored: String) -> Option<String> {
        self.graph.resolve_node(&authored)
    }

    pub fn title_count(&self, title: String) -> i32 {
        self.graph.title_count(&title) as i32
    }

    /// Ordinary pages carrying exactly `title`, oldest creation first then
    /// Content ID (D-58).
    pub fn title_candidates(&self, title: String) -> Vec<String> {
        self.graph.title_candidates(&title)
    }

    pub fn pages_with_title(&self, title: String) -> Vec<String> {
        self.graph.title_candidates(&title)
    }

    /// Matching pages for an authored target in D-58 order.
    pub fn candidates(&self, authored: String) -> Vec<String> {
        self.graph.candidates(&authored)
    }

    pub fn links_of(&self, id: String) -> Vec<String> {
        self.graph.links_of(&id)
    }

    pub fn backlinks(&self, id: String) -> Vec<String> {
        self.graph.backlinks(&id).to_vec()
    }

    pub fn related(&self, id: String, limit: i32) -> Vec<Related> {
        self.graph
            .related(&id, limit.max(0) as usize)
            .into_iter()
            .map(|related| Related {
                page: related.page,
                via: related.via,
                weight: related.weight as i32,
            })
            .collect()
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LinkCompletion {
    pub start: i32,
    pub end: i32,
    pub query: String,
    pub part: LinkCompletionPart,
    pub embed: bool,
    pub closed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkCompletionPart {
    Target,
    Label,
}

#[uniffi::export]
pub fn link_completion(text: String, cursor: i32) -> Option<LinkCompletion> {
    let offsets = Utf16Offsets::new(&text);
    let cursor = offsets.byte_at(cursor);
    let trigger = core::completion_trigger_at(&text, cursor)?;
    let line_start = text[..cursor].rfind('\n').map_or(0, |at| at + 1);
    Some(LinkCompletion {
        start: offsets.at(line_start + trigger.replace_range.start),
        end: offsets.at(line_start + trigger.replace_range.end),
        query: trigger.query,
        part: match trigger.part {
            core::CompletionPart::Target => LinkCompletionPart::Target,
            core::CompletionPart::Label => LinkCompletionPart::Label,
        },
        embed: trigger.embed,
        closed: trigger.closed,
    })
}

#[uniffi::export]
pub fn apply_link_completion(
    text: String,
    start: i32,
    end: i32,
    part: LinkCompletionPart,
    embed: bool,
    closed: bool,
    title: String,
) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    let byte_start = offsets.byte_at(start);
    let byte_end = offsets.byte_at(end).max(byte_start);
    let line_start = text[..byte_start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[byte_start..]
        .find('\n')
        .map_or(text.len(), |at| byte_start + at);
    let line = &text[line_start..line_end];
    let trigger = core::CompletionTrigger {
        query: String::new(),
        replace_range: (byte_start - line_start)..(byte_end - line_start),
        part: match part {
            LinkCompletionPart::Target => core::CompletionPart::Target,
            LinkCompletionPart::Label => core::CompletionPart::Label,
        },
        embed,
        closed,
    };
    let patch = core::completion_patch(line, &trigger, &title);
    let mut updated = String::with_capacity(text.len() + patch.insert.len());
    updated.push_str(&text[..line_start + patch.range.start]);
    updated.push_str(&patch.insert);
    updated.push_str(&text[line_start + patch.range.end..]);
    let caret = line_start + patch.caret;
    edit_json(core::Edit {
        text: updated,
        start: caret,
        end: caret,
    })
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LinkCompletionCandidate {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub link_count: i32,
}

#[uniffi::export]
pub fn rank_link_candidates(
    candidates: Vec<LinkCompletionCandidate>,
    query: String,
    limit: i32,
) -> Vec<LinkCompletionCandidate> {
    let candidates: Vec<core::LinkCompletionCandidate> = candidates
        .into_iter()
        .map(|candidate| core::LinkCompletionCandidate {
            id: candidate.id,
            title: candidate.title,
            updated_at: candidate.updated_at,
            link_count: candidate.link_count.max(0) as usize,
        })
        .collect();
    core::rank_link_candidates(&candidates, &query, limit.max(0) as usize)
        .into_iter()
        .map(|candidate| LinkCompletionCandidate {
            id: candidate.id,
            title: candidate.title,
            updated_at: candidate.updated_at,
            link_count: candidate.link_count as i32,
        })
        .collect()
}

#[uniffi::export]
pub fn wrap_selection(
    text: String,
    start: i32,
    end: i32,
    prefix: String,
    suffix: String,
) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::wrap_selection(
        &text,
        offsets.byte_at(start),
        offsets.byte_at(end),
        &prefix,
        &suffix,
    ))
}

#[uniffi::export]
pub fn toggle_heading_line(text: String, cursor: i32) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::toggle_heading_line(&text, offsets.byte_at(cursor)))
}

#[uniffi::export]
pub fn wrap_code_block(text: String, start: i32, end: i32) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::wrap_code_block(
        &text,
        offsets.byte_at(start),
        offsets.byte_at(end),
    ))
}

#[uniffi::export]
pub fn normalize_search(text: String) -> String {
    core::normalize_search(&text)
}

#[uniffi::export]
pub fn plain_excerpt(body: String) -> String {
    core::plain_excerpt(&body)
}

#[uniffi::export]
pub fn excerpt(body: String, needle: String, radius: i32) -> String {
    core::excerpt(&body, &needle, radius.max(0) as usize)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HighlightRange {
    pub start: i32,
    pub end: i32,
}

/// UTF-16 ranges of `query` in `text` for highlighting. The core matches on a
/// normalized copy; the ranges always fall on original character boundaries.
#[uniffi::export]
pub fn search_highlight(text: String, query: String) -> Vec<HighlightRange> {
    let offsets = Utf16Offsets::new(&text);
    core::search_highlight(&text, &query)
        .into_iter()
        .map(|(start, end)| HighlightRange {
            start: offsets.at(start),
            end: offsets.at(end),
        })
        .collect()
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct TableCellSpan {
    pub start: i32,
    pub end: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TableCellPos {
    pub row: i32,
    pub col: i32,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum TableOperation {
    InsertRowAbove,
    InsertRowBelow,
    DeleteRow,
    InsertColumnLeft,
    InsertColumnRight,
    DeleteColumn,
    SetCell { text: String },
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum RowPosition {
    Above,
    Below,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum ColumnPosition {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TableEditResult {
    pub text: String,
    pub focus: TableCellPos,
}

fn table_cell_pos(cell: TableCellPos) -> Option<core::TableCellPos> {
    (cell.row >= 0 && cell.col >= 0).then_some(core::TableCellPos {
        row: cell.row as usize,
        col: cell.col as usize,
    })
}

fn table_edit_result(result: core::TableEditResult) -> TableEditResult {
    TableEditResult {
        text: result.text,
        focus: TableCellPos {
            row: result.focus.row as i32,
            col: result.focus.col as i32,
        },
    }
}

/// Apply one structural table operation (rows, columns, or one cell) using
/// the shared canonical rendering. Row 0 is the header and is protected.
#[uniffi::export]
pub fn edit_table(
    block: String,
    cell: TableCellPos,
    operation: TableOperation,
) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    let operation = match operation {
        TableOperation::InsertRowAbove => core::TableOperation::InsertRowAbove,
        TableOperation::InsertRowBelow => core::TableOperation::InsertRowBelow,
        TableOperation::DeleteRow => core::TableOperation::DeleteRow,
        TableOperation::InsertColumnLeft => core::TableOperation::InsertColumnLeft,
        TableOperation::InsertColumnRight => core::TableOperation::InsertColumnRight,
        TableOperation::DeleteColumn => core::TableOperation::DeleteColumn,
        TableOperation::SetCell { text } => core::TableOperation::SetCell(text),
    };
    core::edit_table(&block, cell, &operation).map(table_edit_result)
}

#[uniffi::export]
pub fn insert_table_row(
    block: String,
    cell: TableCellPos,
    position: RowPosition,
) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    let position = match position {
        RowPosition::Above => core::RowPosition::Above,
        RowPosition::Below => core::RowPosition::Below,
    };
    core::insert_table_row(&block, cell, position).map(table_edit_result)
}

#[uniffi::export]
pub fn delete_table_row(block: String, cell: TableCellPos) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    core::delete_table_row(&block, cell).map(table_edit_result)
}

#[uniffi::export]
pub fn insert_table_column(
    block: String,
    cell: TableCellPos,
    position: ColumnPosition,
) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    let position = match position {
        ColumnPosition::Left => core::ColumnPosition::Left,
        ColumnPosition::Right => core::ColumnPosition::Right,
    };
    core::insert_table_column(&block, cell, position).map(table_edit_result)
}

#[uniffi::export]
pub fn delete_table_column(block: String, cell: TableCellPos) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    core::delete_table_column(&block, cell).map(table_edit_result)
}

#[uniffi::export]
pub fn update_table_cell(
    block: String,
    cell: TableCellPos,
    text: String,
) -> Option<TableEditResult> {
    let cell = table_cell_pos(cell)?;
    core::update_table_cell(&block, cell, &text).map(table_edit_result)
}

#[uniffi::export]
pub fn replace_table_cells(
    body: String,
    spans: Vec<TableCellSpan>,
    edited: Vec<Vec<String>>,
) -> Option<String> {
    // Table cell spans come from `Document`, which reports UTF-16 offsets.
    let offsets = Utf16Offsets::new(&body);
    let spans: Vec<(usize, usize)> = spans
        .into_iter()
        .map(|span| {
            (
                offsets.byte_at(span.start.max(0)),
                offsets.byte_at(span.end.max(0)),
            )
        })
        .collect();
    core::replace_table_cells(&body, &spans, &edited)
}

#[uniffi::export]
pub fn render_table(rows: Vec<Vec<String>>, align: Vec<Alignment>) -> String {
    let align: Vec<core::TableAlignment> = align
        .into_iter()
        .map(|alignment| match alignment {
            Alignment::None => core::TableAlignment::None,
            Alignment::Left => core::TableAlignment::Left,
            Alignment::Center => core::TableAlignment::Center,
            Alignment::Right => core::TableAlignment::Right,
        })
        .collect();
    core::render_table(&rows, &align)
}

#[uniffi::export]
pub fn escape_table_cell(text: String) -> String {
    core::escape_table_cell(&text)
}

#[uniffi::export]
pub fn unescape_table_cell(text: String) -> String {
    core::unescape_table_cell(&text)
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum SegmentKind {
    Text,
    Widget,
    Code,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct EditorBlock {
    pub start: i32,
    pub end: i32,
    pub widget: bool,
    pub code: bool,
    pub index: i32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct EditorSegment {
    pub kind: SegmentKind,
    pub start: i32,
    pub end: i32,
    pub separator_start: i32,
    pub block_index: Option<i32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct EditorLayout {
    pub body: String,
    pub widget_starts: Vec<i32>,
    pub segment_starts: Vec<i32>,
}

#[uniffi::export]
pub fn editor_segments(body: String, blocks: Vec<EditorBlock>) -> Vec<EditorSegment> {
    let offsets = Utf16Offsets::new(&body);
    let blocks: Vec<core::EditorBlock> = blocks
        .into_iter()
        .map(|block| core::EditorBlock {
            start: offsets.byte_at(block.start),
            end: offsets.byte_at(block.end),
            widget: block.widget,
            code: block.code,
            index: block.index.max(0) as usize,
        })
        .collect();
    core::editor_segments(&body, &blocks)
        .into_iter()
        .map(|segment| EditorSegment {
            kind: match segment.kind {
                core::SegmentKind::Text => SegmentKind::Text,
                core::SegmentKind::Widget => SegmentKind::Widget,
                core::SegmentKind::Code => SegmentKind::Code,
            },
            start: offsets.at(segment.start),
            end: offsets.at(segment.end),
            separator_start: offsets.at(segment.separator_start),
            block_index: segment.block_index.map(|index| index as i32),
        })
        .collect()
}

#[uniffi::export]
pub fn layout_editor(
    base_body: String,
    segments: Vec<EditorSegment>,
    texts: Vec<String>,
) -> EditorLayout {
    let offsets = Utf16Offsets::new(&base_body);
    let segments: Vec<core::EditorSegment> = segments
        .into_iter()
        .map(|segment| core::EditorSegment {
            kind: match segment.kind {
                SegmentKind::Text => core::SegmentKind::Text,
                SegmentKind::Widget => core::SegmentKind::Widget,
                SegmentKind::Code => core::SegmentKind::Code,
            },
            start: offsets.byte_at(segment.start),
            end: offsets.byte_at(segment.end),
            separator_start: offsets.byte_at(segment.separator_start),
            block_index: segment.block_index.map(|index| index.max(0) as usize),
        })
        .collect();
    let layout = core::layout_editor(&base_body, &segments, &texts);
    let layout_offsets = Utf16Offsets::new(&layout.body);
    EditorLayout {
        body: layout.body,
        widget_starts: layout
            .widget_starts
            .into_iter()
            .map(|start| {
                if start < 0 {
                    start
                } else {
                    layout_offsets.at(start as usize)
                }
            })
            .collect(),
        segment_starts: layout
            .segment_starts
            .into_iter()
            .map(|start| {
                if start < 0 {
                    start
                } else {
                    layout_offsets.at(start as usize)
                }
            })
            .collect(),
    }
}

#[uniffi::export]
pub fn embed_removal_range(body: String, start: i32, length: i32) -> Option<OutlineRange> {
    if start < 0 {
        return None;
    }
    // `start` and `length` are UTF-16 code units, as in Kotlin strings.
    let offsets = Utf16Offsets::new(&body);
    let start = start.max(0);
    let end = start.saturating_add(length.max(0));
    let byte_start = offsets.byte_at(start);
    let byte_length = offsets.byte_at(end).saturating_sub(byte_start);
    core::embed_removal_range(&body, byte_start, byte_length).map(|(from, to)| OutlineRange {
        start: offsets.at(from),
        end: offsets.at(to),
    })
}

#[uniffi::export]
pub fn render_template(
    body: String,
    title: String,
    today: String,
    yesterday: String,
    now: Option<String>,
) -> String {
    let mut vars = core::TemplateVars::for_day(&title, &today);
    vars.yesterday = yesterday;
    if let Some(now) = now {
        vars.now = now;
    }
    core::render_template_with(&body, &vars)
}

#[uniffi::export]
pub fn daily_date(
    date: Option<String>,
    period: Option<String>,
    template: Option<String>,
    title: String,
) -> Option<String> {
    core::daily_date(
        date.as_deref(),
        period.as_deref(),
        template.as_deref(),
        &title,
    )
}

#[uniffi::export]
pub fn daily_start_hour(value: Option<String>) -> i32 {
    i32::from(core::daily_start_hour(value.as_deref()))
}

#[uniffi::export]
pub fn daily_date_for_time(local_date: String, hour: i32, start_hour: i32) -> String {
    let hour = hour.clamp(0, 23) as u8;
    let start_hour = start_hour.clamp(0, i32::from(u8::MAX)) as u8;
    core::daily_date_for_time(&local_date, hour, start_hour)
}

#[uniffi::export]
pub fn daily_priority_match(
    period: Option<String>,
    date: Option<String>,
    template: Option<String>,
    title: String,
    wanted: String,
) -> i32 {
    i32::from(core::daily_priority_match(
        period.as_deref(),
        date.as_deref(),
        template.as_deref(),
        &title,
        &wanted,
    ))
}

#[uniffi::export]
pub fn is_fence_line(line: String) -> bool {
    core::is_fence_line(&line)
}

#[uniffi::export]
pub fn closes_code_fence(opening: String, closing: String) -> bool {
    core::closes_code_fence(&opening, &closing)
}

#[uniffi::export]
pub fn code_fence_body(text: String) -> String {
    core::code_fence_body(&text)
}

#[uniffi::export]
pub fn is_visible_property(namespace: String, key: String) -> bool {
    core::is_visible_property(&namespace, &key)
}

#[cfg(test)]
mod ffi_ops_tests;

#[derive(Debug, Clone, uniffi::Record)]
pub struct TemplateAttribute {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TemplateContent {
    pub body: String,
    pub attributes: Vec<TemplateAttribute>,
}

#[uniffi::export]
pub fn parse_template(body: String) -> TemplateContent {
    let content = core::parse_template(&body);
    TemplateContent {
        body: content.body,
        attributes: content
            .attributes
            .into_iter()
            .map(|attribute| TemplateAttribute {
                key: attribute.key,
                value: attribute.value,
            })
            .collect(),
    }
}

fn svg_fonts() -> std::sync::Arc<resvg::usvg::fontdb::Database> {
    use std::sync::{Arc, OnceLock};
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = resvg::usvg::fontdb::Database::new();
            #[cfg(target_os = "android")]
            {
                fonts.load_fonts_dir("/system/fonts");
                fonts.set_sans_serif_family("Roboto");
                fonts.set_serif_family("Noto Serif");
                fonts.set_monospace_family("Droid Sans Mono");
            }
            #[cfg(not(target_os = "android"))]
            fonts.load_system_fonts();
            Arc::new(fonts)
        })
        .clone()
}

/// Produce a bounded preview without resolving URLs, files, or nested images.
#[uniffi::export]
pub fn svg_preview(bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.len() > 10 * 1024 * 1024 {
        return None;
    }
    let options = resvg::usvg::Options {
        font_family: "sans-serif".to_owned(),
        ..Default::default()
    };
    let font_resolver = resvg::usvg::FontdbResolver::new(svg_fonts);
    let resolvers = resvg::usvg::Resolvers {
        image_href: resvg::usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            resolve_data: Box::new(|_, _, _, _| None),
        },
        font: &font_resolver,
    };
    let text = std::str::from_utf8(&bytes).ok()?;
    let tree = resvg::usvg::Tree::from_str(text, &options, &resolvers).ok()?;
    let size = tree.size();
    let scale = (1280.0 / size.width().max(size.height())).min(1.0);
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    )?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().ok()
}

#[cfg(test)]
mod svg_text_tests;
