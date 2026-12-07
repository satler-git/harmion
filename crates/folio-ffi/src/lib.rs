//! Folio document semantics over UniFFI.
//!
//! This crate is only linked by the Folio app. The SDK data plane
//! (`client-ffi`) must not depend on `wiki-core` or expose parsing.

uniffi::setup_scaffolding!();

use harmion_wiki_core as core;
use std::collections::{BTreeMap, HashMap};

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

#[uniffi::export]
pub fn canonical_content_id(target: String) -> Option<String> {
    core::canonical_content_id(&target)
}

#[uniffi::export]
pub fn collection_members(ids: Vec<String>, ancestors: Vec<String>) -> Vec<String> {
    core::collection_members(ids, &ancestors)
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

struct Utf16Offsets {
    byte_to_utf16: HashMap<usize, i32>,
    utf16_to_byte: BTreeMap<i32, usize>,
}

impl Utf16Offsets {
    fn new(body: &str) -> Self {
        let mut byte_to_utf16 = HashMap::new();
        let mut utf16_to_byte = BTreeMap::new();
        let mut utf16 = 0i32;
        for (byte, character) in body.char_indices() {
            byte_to_utf16.insert(byte, utf16);
            utf16_to_byte.insert(utf16, byte);
            utf16 += character.len_utf16() as i32;
        }
        byte_to_utf16.insert(body.len(), utf16);
        utf16_to_byte.insert(utf16, body.len());
        Self {
            byte_to_utf16,
            utf16_to_byte,
        }
    }

    fn at(&self, byte: usize) -> i32 {
        *self.byte_to_utf16.get(&byte).unwrap_or(&0)
    }

    fn byte_at(&self, utf16: i32) -> usize {
        self.utf16_to_byte
            .range(..=utf16)
            .next_back()
            .map_or(0, |(_, byte)| *byte)
    }
}

fn block_json(offsets: &Utf16Offsets, block: &core::Block) -> Block {
    let kind = match &block.kind {
        core::BlockKind::Heading { level, text } => BlockKind::Heading {
            level: i32::from(*level),
            text: text.clone(),
        },
        core::BlockKind::Paragraph { text } => BlockKind::Paragraph { text: text.clone() },
        core::BlockKind::Quote { text } => BlockKind::Quote { text: text.clone() },
        core::BlockKind::Bullet {
            marker,
            indent,
            depth,
            text,
        } => BlockKind::Bullet {
            marker: list_marker(marker),
            indent: *indent as i32,
            depth: *depth as i32,
            text: text.clone(),
        },
        core::BlockKind::Code(code) => BlockKind::Code {
            info: code.info.clone(),
            language: code.language.clone(),
            text: code.text.clone(),
            closed: code.closed,
        },
        core::BlockKind::Table(table) => BlockKind::Table {
            align: table.align.iter().copied().map(alignment).collect(),
            rows: table
                .rows
                .iter()
                .map(|row| TableRow {
                    line: row.line as i32,
                    cells: row
                        .cells
                        .iter()
                        .map(|cell| TableCell {
                            text: cell.text.clone(),
                            start: offsets.at(cell.start),
                            end: offsets.at(cell.end),
                        })
                        .collect(),
                })
                .collect(),
        },
        core::BlockKind::Embed(embed) => BlockKind::Embed {
            embed: embed_json(embed),
        },
    };
    Block {
        start: offsets.at(block.start),
        end: offsets.at(block.end),
        start_line: block.start_line as i32,
        end_line: block.end_line as i32,
        kind,
    }
}

fn list_marker(marker: &core::ListMarker) -> ListMarker {
    match marker {
        core::ListMarker::Bullet(marker) => ListMarker::Bullet {
            marker: marker.to_string(),
        },
        core::ListMarker::Ordered { number, delimiter } => ListMarker::Ordered {
            number: *number as i64,
            delimiter: delimiter.to_string(),
        },
    }
}

fn alignment(value: core::Alignment) -> Alignment {
    match value {
        core::Alignment::None => Alignment::None,
        core::Alignment::Left => Alignment::Left,
        core::Alignment::Center => Alignment::Center,
        core::Alignment::Right => Alignment::Right,
    }
}

fn embed_json(embed: &core::Embed) -> Embed {
    match embed {
        core::Embed::Page(target) => Embed::Page {
            raw: target.raw.clone(),
            id: target.id.clone(),
            title: target.title.clone(),
            fragment: target.fragment.clone(),
            label: target.label.clone(),
        },
        core::Embed::Fence { spec, body, closed } => Embed::Fence {
            spec: FenceSpec {
                preset: spec.preset.clone(),
                language: spec.language.clone(),
                kinds: spec.kinds.clone(),
                id: spec.id.clone(),
            },
            body: body.clone(),
            closed: *closed,
        },
        core::Embed::Query { text, terms } => Embed::Query {
            text: text.clone(),
            terms: terms.as_ref().map(|terms| {
                terms
                    .iter()
                    .map(|term| match term {
                        core::CollectionTerm::Kind(name) => {
                            CollectionTerm::Kind { name: name.clone() }
                        }
                        core::CollectionTerm::StringEquals {
                            namespace,
                            key,
                            value,
                        } => CollectionTerm::StringEquals {
                            namespace: namespace.clone(),
                            key: key.clone(),
                            value: value.clone(),
                        },
                    })
                    .collect()
            }),
        },
        core::Embed::Interpreter { provider, args } => Embed::Interpreter {
            provider: provider.clone(),
            args: args.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks_with_utf16_offsets() {
        let document = parse_document("# あ\n\n> a\n> b\n".to_owned()).unwrap();
        assert_eq!(document.blocks.len(), 2);
        assert!(matches!(
            document.blocks[0].kind,
            BlockKind::Heading { level: 1, .. }
        ));
        assert!(matches!(
            document.blocks[1].kind,
            BlockKind::Quote { ref text } if text == "a\nb"
        ));
        assert_eq!(document.blocks[1].start, 5);
    }

    #[test]
    fn normalizes_bodies() {
        assert_eq!(normalize_body("text".to_owned()), "text\n");
        assert_eq!(normalize_body("".to_owned()), "\n");
    }
}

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
mod inline_link_tests {
    use super::*;

    #[test]
    fn inline_offsets_are_utf16() {
        let spans = inline_spans("a **あ**".to_owned());
        let bold = spans
            .iter()
            .find(|span| matches!(span.kind, InlineKind::Text) && span.bold)
            .unwrap();
        assert_eq!((bold.start, bold.end), (4, 5));
    }

    #[test]
    fn links_keep_raw_target_and_label() {
        let links = parse_links("[[A|B]] and `[[x]]`".to_owned());
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].raw, "A|B");
        assert_eq!(links[0].target, "A");
        assert_eq!(links[0].label.as_deref(), Some("B"));
    }
}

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

fn outline_item_core(offsets: &Utf16Offsets, item: &OutlineItem) -> core::OutlineEditItem {
    core::OutlineEditItem {
        start: offsets.byte_at(item.start),
        end: offsets.byte_at(item.end),
        indent: item.indent as usize,
        marker_start: offsets.byte_at(item.marker_start),
        content_start: offsets.byte_at(item.content_start),
        ordered: item.ordered,
    }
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
    core::outline_has_children(&text, &outline_item_core(&offsets, &item))
}

#[uniffi::export]
pub fn outline_subtree_end(text: String, item: OutlineItem) -> i32 {
    let offsets = Utf16Offsets::new(&text);
    let end = core::outline_subtree_end(&text, &outline_item_core(&offsets, &item));
    offsets.at(end)
}

#[uniffi::export]
pub fn fold_range(text: String, item: OutlineItem) -> Option<OutlineRange> {
    let offsets = Utf16Offsets::new(&text);
    core::fold_range(&text, &outline_item_core(&offsets, &item)).map(|(start, end)| OutlineRange {
        start: offsets.at(start),
        end: offsets.at(end),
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
pub struct PageRef {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Related {
    pub page: String,
    pub via: String,
    pub weight: i32,
}

static NEXT_GRAPH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static GRAPHS: std::sync::LazyLock<std::sync::Mutex<BTreeMap<u64, core::LinkGraph>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(BTreeMap::new()));

fn graph_with<R>(handle: u64, action: impl FnOnce(&core::LinkGraph) -> R) -> Option<R> {
    let graphs = GRAPHS.lock().ok()?;
    graphs.get(&handle).map(action)
}

#[uniffi::export]
pub fn link_graph_new(pages: Vec<PageRef>, bodies: HashMap<String, String>) -> i64 {
    let pages = pages
        .into_iter()
        .map(|page| core::PageRef {
            id: page.id,
            title: page.title,
            updated_at: page.updated_at,
        })
        .collect();
    let bodies = bodies.into_iter().collect();
    let handle = NEXT_GRAPH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut graphs) = GRAPHS.lock() {
        graphs.insert(handle, core::LinkGraph::new(pages, &bodies));
    }
    handle as i64
}

#[uniffi::export]
pub fn link_graph_free(handle: i64) {
    if let Ok(mut graphs) = GRAPHS.lock() {
        graphs.remove(&(handle.max(0) as u64));
    }
}

#[uniffi::export]
pub fn link_graph_resolve(handle: i64, authored: String) -> Option<String> {
    graph_with(handle.max(0) as u64, |graph| graph.resolve(&authored)).flatten()
}

#[uniffi::export]
pub fn link_graph_title_count(handle: i64, title: String) -> i32 {
    graph_with(handle.max(0) as u64, |graph| {
        graph.title_count(&title) as i32
    })
    .unwrap_or(0)
}

#[uniffi::export]
pub fn link_graph_links_of(handle: i64, id: String) -> Vec<String> {
    graph_with(handle.max(0) as u64, |graph| graph.links_of(&id)).unwrap_or_default()
}

#[uniffi::export]
pub fn link_graph_backlinks(handle: i64, id: String) -> Vec<String> {
    graph_with(handle.max(0) as u64, |graph| graph.backlinks(&id)).unwrap_or_default()
}

#[uniffi::export]
pub fn link_graph_related(handle: i64, id: String, limit: i32) -> Vec<Related> {
    graph_with(handle.max(0) as u64, |graph| {
        graph
            .related(&id, limit.max(0) as usize)
            .into_iter()
            .map(|related| Related {
                page: related.page,
                via: related.via,
                weight: related.weight as i32,
            })
            .collect()
    })
    .unwrap_or_default()
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LinkCompletion {
    pub start: i32,
    pub query: String,
}

#[uniffi::export]
pub fn link_completion(text: String, cursor: i32) -> Option<LinkCompletion> {
    let offsets = Utf16Offsets::new(&text);
    core::link_completion(&text, offsets.byte_at(cursor)).map(|completion| LinkCompletion {
        start: offsets.at(completion.start),
        query: completion.query,
    })
}

#[uniffi::export]
pub fn apply_link_completion(text: String, start: i32, query: String, title: String) -> EditorEdit {
    let offsets = Utf16Offsets::new(&text);
    edit_json(core::apply_link_completion(
        &text,
        offsets.byte_at(start),
        &query,
        &title,
    ))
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
pub fn render_template(body: String, title: String, today: String, yesterday: String) -> String {
    core::render_template(&body, &title, &today, &yesterday)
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
mod ffi_ops_tests {
    use super::*;

    #[test]
    fn editor_ops_use_utf16_selections() {
        let edit = toggle_bullet("あい".to_owned(), 2, 2);
        assert_eq!(edit.text, "- あい");
        assert_eq!(edit.start, 4);
        let edit = toggle_quote("".to_owned(), 0, 0);
        assert_eq!(edit.text, "> ");
    }

    #[test]
    fn outline_moves_a_subtree() {
        let text = "- a\n  - a1\n- b".to_owned();
        let item = outline_item_at(text.clone(), 0).unwrap();
        assert!(outline_has_children(text.clone(), item.clone()));
        let edit = move_outline_item(text, 0, 0, false).unwrap();
        assert_eq!(edit.text, "- b\n- a\n  - a1");
    }

    #[test]
    fn link_graph_resolves_and_frees() {
        let handle = link_graph_new(
            vec![
                PageRef {
                    id: "a".into(),
                    title: "A".into(),
                    updated_at: 0,
                },
                PageRef {
                    id: "b".into(),
                    title: "B".into(),
                    updated_at: 0,
                },
            ],
            HashMap::from([("a".to_owned(), "[[B]]".to_owned())]),
        );
        assert_eq!(
            link_graph_resolve(handle, "B".to_owned()).as_deref(),
            Some("b")
        );
        assert_eq!(link_graph_backlinks(handle, "b".to_owned()), vec!["a"]);
        link_graph_free(handle);
        assert!(link_graph_resolve(handle, "B".to_owned()).is_none());
    }

    #[test]
    fn templates_and_tables_round_trip() {
        assert_eq!(
            render_template(
                "{title} {today|%Y/%m/%d}".into(),
                "T".into(),
                "2026-12-01".into(),
                "2026-11-30".into(),
            ),
            "T 2026/12/01"
        );
        let out = replace_table_cells(
            "|a|b|".into(),
            vec![
                TableCellSpan { start: 1, end: 2 },
                TableCellSpan { start: 3, end: 4 },
            ],
            vec![vec!["A".into(), "B".into()]],
        )
        .unwrap();
        assert_eq!(out, "|A|B|");
    }

    #[test]
    fn japanese_table_cells_use_utf16_spans() {
        let body = "| あ | い |\n|---|---|\n".to_owned();
        let document = parse_document(body.clone()).unwrap();
        let BlockKind::Table { rows, .. } = &document.blocks[0].kind else {
            panic!("expected table");
        };
        let spans = rows
            .iter()
            .flat_map(|row| {
                row.cells.iter().map(|cell| TableCellSpan {
                    start: cell.start,
                    end: cell.end,
                })
            })
            .collect();
        let out = replace_table_cells(body, spans, vec![vec!["A".into(), "I".into()]]).unwrap();
        assert_eq!(out, "| A | I |\n|---|---|\n");
    }

    #[test]
    fn table_cell_spans_clamp_to_the_body() {
        let out = replace_table_cells(
            "| あ |".into(),
            vec![TableCellSpan {
                start: -5,
                end: 999,
            }],
            vec![vec!["x".into()]],
        );
        assert_eq!(out.as_deref(), Some("x"));
    }

    #[test]
    fn japanese_fence_removal_uses_utf16_length() {
        let mut body = String::from("a\n");
        body.push_str("!```hledger\n");
        for line in 1..=10 {
            body.push_str(&format!("日本語の行{line}\n"));
        }
        body.push_str("```\n");
        let offsets = Utf16Offsets::new(&body);
        let document = parse_document(body.clone()).unwrap();
        let block = document
            .blocks
            .iter()
            .find(|block| {
                matches!(
                    &block.kind,
                    BlockKind::Embed {
                        embed: Embed::Fence { .. }
                    }
                )
            })
            .expect("fence embed");
        // `Document` already reports UTF-16 offsets, as Kotlin passes them.
        let start = block.start;
        let end = block.end;
        let range = embed_removal_range(body.clone(), start, end - start).unwrap();
        assert_eq!((range.start, range.end), (start, end));
        let mut removed = body;
        removed.replace_range(offsets.byte_at(range.start)..offsets.byte_at(range.end), "");
        assert_eq!(removed, "a\n");
    }

    #[test]
    fn highlight_ranges_are_utf16_and_land_on_characters() {
        assert_eq!(
            search_highlight("abc㈱".to_owned(), "株".to_owned()),
            vec![HighlightRange { start: 3, end: 4 }]
        );
        assert_eq!(
            search_highlight("ＡＢＣ".to_owned(), "abc".to_owned()),
            vec![HighlightRange { start: 0, end: 3 }]
        );
    }
}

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
    let select_font = resvg::usvg::FontResolver::default_font_selector();
    let options = resvg::usvg::Options {
        font_resolver: resvg::usvg::FontResolver {
            select_font: Box::new(move |font, database| {
                if database.is_empty() {
                    *database = svg_fonts();
                }
                select_font(font, database)
            }),
            ..Default::default()
        },
        font_family: "sans-serif".to_owned(),
        image_href_resolver: resvg::usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let text = std::str::from_utf8(&bytes).ok()?;
    let tree = resvg::usvg::Tree::from_str(text, &options).ok()?;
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
mod svg_text_tests {
    #[test]
    fn renders_text_only_diagram_labels() {
        // CI runners may have no system fonts; the renderer then draws no text.
        let fonts = super::svg_fonts();
        let has_font = fonts
            .query(&resvg::usvg::fontdb::Query {
                families: &[resvg::usvg::fontdb::Family::SansSerif],
                ..Default::default()
            })
            .is_some();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><text x="2" y="28" font-family="sans-serif" font-size="24">Folio</text></svg>"#;
        let png = super::svg_preview(svg.as_bytes().to_vec()).unwrap();
        let image = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert_eq!((image.width(), image.height()), (120, 40));
        if has_font {
            assert!(image.pixels().iter().any(|p| p.alpha() > 0));
        }
    }
}
