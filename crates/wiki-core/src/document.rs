//! Block model shared by the editors and renderers.
//!
//! A body is split into top-level blocks. Every block covers whole lines, so a
//! client can replace it by line range; `start`/`end` are byte offsets into the
//! original body and `end` includes the last line's newline. Inline syntax
//! (links, bold, inline code) stays in the block text and is not modelled here.
//!
//! Embeds are block-level by design: a `![[...]]`, `!{{...}}`, `![](provider)`
//! or `!`-fenced block is an embed only when it is the whole line. Inline
//! occurrences stay part of the paragraph and render as links.
//!
//! Tables keep each cell's trimmed text and its absolute byte span, so a table
//! editor can replace one cell without rewriting the table (which would add
//! diff noise against Neovim). Escaped pipes (`\|`) are kept in the cell text.

use crate::{FenceSpec, ParseError, parse_info};

/// A parsed body. Blocks are in source order and do not overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    /// Byte offset of the first character of the block.
    pub start: usize,
    /// Byte offset just past the block, including the last line's newline.
    pub end: usize,
    /// 1-based first line.
    pub start_line: usize,
    /// 1-based last line (inclusive).
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Heading {
        level: u8,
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
        /// Leading whitespace in columns (space = 1, tab = 2).
        indent: usize,
        /// `indent / 2`; the shared convention is two spaces per level.
        depth: usize,
        text: String,
    },
    Code(CodeBlock),
    Table(TableBlock),
    Embed(Embed),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    Bullet(char),
    Ordered { number: u64, delimiter: char },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlock {
    /// Info string after the fence, trimmed.
    pub info: String,
    /// First word of `info` (syntax highlighting), or empty.
    pub language: String,
    /// Body without the closing fence; lines joined with `\n`.
    pub text: String,
    /// `false` when the document ended before the closing fence.
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBlock {
    pub align: Vec<Alignment>,
    /// The header row first, then the body rows. The delimiter row is not a row.
    pub rows: Vec<TableRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    /// 1-based line number.
    pub line: usize,
    pub cells: Vec<TableCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    /// Trimmed cell text, with escapes kept (`a \| b`).
    pub text: String,
    /// Absolute byte span of the trimmed text in the body.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Embed {
    Page(LinkTarget),
    Fence {
        spec: FenceSpec,
        /// Authored body (empty for the canonical, body-less form).
        body: String,
        closed: bool,
    },
    Query {
        /// Text between `!{{` and `}}`, trimmed.
        text: String,
        /// Typed collection conditions, if the body uses the supported Query subset.
        terms: Option<Vec<crate::CollectionTerm>>,
    },
    Interpreter {
        provider: String,
        /// Raw arguments between the outer parentheses.
        args: String,
    },
}

/// A `![[...]]` target. `raw` is the text between the brackets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkTarget {
    pub raw: String,
    pub id: Option<String>,
    pub title: Option<String>,
    pub fragment: Option<String>,
    pub label: Option<String>,
}

/// Split a body into blocks.
///
/// A malformed `!` fence (invalid preset or id, or a canonical form with a
/// body) returns [`ParseError`]; the caller can fall back to rendering the body
/// as plain text.
pub fn parse_document(body: &str) -> Result<Document, ParseError> {
    let lines = split_lines(body);
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        if line.content.trim().is_empty() {
            i += 1;
            continue;
        }

        if let Some(open) = fence_open(line.content) {
            let (kind, end_i) = parse_fence(body, &lines, i, open)?;
            blocks.push(block(lines[i], lines[end_i], i, end_i, kind));
            i = end_i + 1;
            continue;
        }
        if let Some(target) = page_embed(line.content) {
            blocks.push(block(
                line,
                line,
                i,
                i,
                BlockKind::Embed(Embed::Page(target)),
            ));
            i += 1;
            continue;
        }
        if let Some(text) = query_embed(line.content) {
            let terms = crate::parse_collection_query(&text);
            blocks.push(block(
                line,
                line,
                i,
                i,
                BlockKind::Embed(Embed::Query { text, terms }),
            ));
            i += 1;
            continue;
        }
        if let Some((provider, args)) = interpreter_embed(line.content) {
            blocks.push(block(
                line,
                line,
                i,
                i,
                BlockKind::Embed(Embed::Interpreter { provider, args }),
            ));
            i += 1;
            continue;
        }
        if let Some((level, text)) = heading(line.content) {
            blocks.push(block(line, line, i, i, BlockKind::Heading { level, text }));
            i += 1;
            continue;
        }
        if let Some((marker, indent, text)) = bullet(line.content) {
            blocks.push(block(
                line,
                line,
                i,
                i,
                BlockKind::Bullet {
                    marker,
                    indent,
                    depth: indent / 2,
                    text,
                },
            ));
            i += 1;
            continue;
        }
        if let Some(text) = quote_line(line.content) {
            let start_i = i;
            let mut end_i = i;
            let mut parts = vec![text];
            while end_i + 1 < lines.len() {
                let Some(next) = quote_line(lines[end_i + 1].content) else {
                    break;
                };
                parts.push(next);
                end_i += 1;
            }
            blocks.push(block(
                lines[start_i],
                lines[end_i],
                start_i,
                end_i,
                BlockKind::Quote {
                    text: parts.join("\n"),
                },
            ));
            i = end_i + 1;
            continue;
        }
        if is_table_start(&lines, i) {
            let (table, end_i) = parse_table(&lines, i);
            blocks.push(block(line, lines[end_i], i, end_i, BlockKind::Table(table)));
            i = end_i + 1;
            continue;
        }

        let start_i = i;
        let mut end_i = i;
        while end_i + 1 < lines.len() && !is_block_start(&lines, end_i + 1) {
            end_i += 1;
        }
        let text = lines[start_i..=end_i]
            .iter()
            .map(|line| line.content)
            .collect::<Vec<_>>()
            .join("\n");
        blocks.push(block(
            lines[start_i],
            lines[end_i],
            start_i,
            end_i,
            BlockKind::Paragraph { text },
        ));
        i = end_i + 1;
    }

    Ok(Document { blocks })
}

fn block(first: Line<'_>, last: Line<'_>, start_i: usize, end_i: usize, kind: BlockKind) -> Block {
    Block {
        kind,
        start: first.start,
        end: last.end,
        start_line: start_i + 1,
        end_line: end_i + 1,
    }
}

#[derive(Clone, Copy)]
struct Line<'a> {
    content: &'a str,
    start: usize,
    end: usize,
}

fn split_lines(body: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for raw in body.split_inclusive('\n') {
        let content = raw.strip_suffix('\n').unwrap_or(raw);
        let content = content.strip_suffix('\r').unwrap_or(content);
        out.push(Line {
            content,
            start: offset,
            end: offset + raw.len(),
        });
        offset += raw.len();
    }
    out
}

struct FenceOpen<'a> {
    len: usize,
    ch: char,
    info: &'a str,
    embed: bool,
}

fn fence_open(content: &str) -> Option<FenceOpen<'_>> {
    let trimmed = content.trim_start_matches([' ', '\t']);
    let (embed, rest) = match trimmed.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    let ch = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = rest.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    // The fence characters are ASCII, so the char count is the byte index.
    let info = rest[len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some(FenceOpen {
        len,
        ch,
        info,
        embed,
    })
}

/// Whether a closing line matches the marker and width of this opening line.
pub fn closes_code_fence(opening: &str, closing: &str) -> bool {
    fence_open(opening).is_some_and(|open| is_closing_fence(closing, open.ch, open.len))
}

fn is_closing_fence(content: &str, ch: char, len: usize) -> bool {
    let trimmed = content.trim_start_matches([' ', '\t']).trim_end();
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    count >= len && trimmed[count..].trim().is_empty()
}

fn parse_fence(
    body: &str,
    lines: &[Line<'_>],
    open_i: usize,
    open: FenceOpen<'_>,
) -> Result<(BlockKind, usize), ParseError> {
    let mut close_i = None;
    let mut j = open_i + 1;
    while j < lines.len() {
        if is_closing_fence(lines[j].content, open.ch, open.len) {
            close_i = Some(j);
            break;
        }
        j += 1;
    }
    let closed = close_i.is_some();
    let end_i = close_i.unwrap_or(lines.len() - 1);
    // The closing fence line is not part of the body; an unclosed fence runs to EOF.
    let body_last = if closed {
        end_i.saturating_sub(1)
    } else {
        end_i
    };
    let text = if body_last > open_i {
        let first = lines[open_i + 1].start;
        let last = lines[body_last].end;
        let raw = &body[first..last];
        let raw = raw.strip_suffix('\n').unwrap_or(raw);
        raw.strip_suffix('\r').unwrap_or(raw).to_owned()
    } else {
        String::new()
    };

    let kind = if open.embed {
        let spec = parse_info(open.info, open_i + 1)?;
        if spec.id.is_some() && !text.trim().is_empty() {
            return Err(ParseError {
                line: open_i + 1,
                message: "canonical `!` fenced block must not have a body".to_owned(),
            });
        }
        BlockKind::Embed(Embed::Fence {
            spec,
            body: text,
            closed,
        })
    } else {
        BlockKind::Code(CodeBlock {
            info: open.info.to_owned(),
            language: open
                .info
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned(),
            text,
            closed,
        })
    };
    Ok((kind, end_i))
}

/// The heading on one line: a 1-6 `#` marker, whitespace, then non-empty text.
/// Shared with `outline()` so the outline and the rendered blocks agree.
pub(crate) fn heading(content: &str) -> Option<(u8, String)> {
    let trimmed = content.trim_start();
    let level = trimmed.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim().to_owned();
    // A bare marker run (`###`) is not a heading: `outline()` skips it too.
    (!text.is_empty()).then_some((level as u8, text))
}

fn bullet(content: &str) -> Option<(ListMarker, usize, String)> {
    let indent_bytes = content.len() - content.trim_start_matches([' ', '\t']).len();
    let indent = indent_columns(&content[..indent_bytes]);
    let rest = &content[indent_bytes..];

    let first = rest.chars().next()?;
    if matches!(first, '-' | '*' | '+') {
        let after = &rest[first.len_utf8()..];
        if after.is_empty() || after.starts_with([' ', '\t']) {
            return Some((
                ListMarker::Bullet(first),
                indent,
                after.trim_start().to_owned(),
            ));
        }
    }

    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after_digits = &rest[digits..];
        if let Some(delimiter) = after_digits.chars().next()
            && matches!(delimiter, '.' | ')')
        {
            let after = &after_digits[1..];
            if after.is_empty() || after.starts_with([' ', '\t']) {
                let number = rest[..digits].parse().unwrap_or(1);
                return Some((
                    ListMarker::Ordered { number, delimiter },
                    indent,
                    after.trim_start().to_owned(),
                ));
            }
        }
    }
    None
}

/// Columns of a leading-whitespace run. A tab counts as two columns, the same
/// unit as the two-space list indent used for `depth`. This is the single
/// definition shared with the outline editor.
pub(crate) fn indent_columns(line: &str) -> usize {
    let mut width = 0;
    for ch in line.chars() {
        match ch {
            ' ' => width += 1,
            '\t' => width += 2,
            _ => break,
        }
    }
    width
}

fn quote_line(content: &str) -> Option<String> {
    let trimmed = content.trim_start();
    let rest = trimmed.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest).to_owned())
}

fn page_embed(content: &str) -> Option<LinkTarget> {
    let trimmed = content.trim();
    let inner = trimmed.strip_prefix("![[")?.strip_suffix("]]")?;
    if inner.contains("]]") {
        return None;
    }
    Some(parse_link_target(inner))
}

fn query_embed(content: &str) -> Option<String> {
    let trimmed = content.trim();
    let inner = trimmed.strip_prefix("!{{")?.strip_suffix("}}")?;
    Some(inner.trim().to_owned())
}

fn interpreter_embed(content: &str) -> Option<(String, String)> {
    let trimmed = content.trim();
    let inner = trimmed.strip_prefix("![")?.strip_suffix(']')?;
    if inner.starts_with('[') {
        return None;
    }
    let open = inner.find('(')?;
    if !inner.ends_with(')') {
        return None;
    }
    let provider = inner[..open].trim();
    if !is_provider(provider) {
        return None;
    }
    let args = inner[open + 1..inner.len() - 1].trim();
    Some((provider.to_owned(), args.to_owned()))
}

fn parse_link_target(inner: &str) -> LinkTarget {
    let raw = inner.trim().to_owned();
    let (target, label) = match raw.split_once('|') {
        Some((target, label)) => (target.trim(), Some(label.trim().to_owned())),
        None => (raw.as_str(), None),
    };
    let (head, fragment) = match target.split_once('#') {
        Some((head, fragment)) => (head.trim(), Some(fragment.trim()).filter(|f| !f.is_empty())),
        None => (target, None),
    };
    let fragment = fragment.map(str::to_owned);
    let (id, title) = match head.strip_prefix("id:") {
        Some(id) => (
            Some(id.trim())
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            None,
        ),
        None => (
            None,
            Some(head.trim())
                .filter(|title| !title.is_empty())
                .map(str::to_owned),
        ),
    };
    LinkTarget {
        raw,
        id,
        title,
        fragment,
        label,
    }
}

fn is_provider(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'))
}

fn is_table_start(lines: &[Line<'_>], i: usize) -> bool {
    if i + 1 >= lines.len() || !has_table_separator(lines[i].content) {
        return false;
    }
    is_delimiter_row(lines[i + 1].content)
}

/// A `|` that separates table cells, not the label separator inside a
/// `[[target|label]]` / `![[target|label]]` link.
fn has_table_separator(content: &str) -> bool {
    let bytes = content.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'|') {
            i += 2;
            continue;
        }
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            let rest = &content[i + 2..];
            if let Some(end) = rest.find("]]") {
                i += 2 + end + 2;
                continue;
            }
        }
        if bytes[i] == b'|' {
            return true;
        }
        i += 1;
    }
    false
}

fn is_delimiter_row(content: &str) -> bool {
    let trimmed = content.trim();
    trimmed.contains('-')
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

fn parse_table(lines: &[Line<'_>], i: usize) -> (TableBlock, usize) {
    let align = parse_cells(lines[i + 1].content, lines[i + 1].start)
        .into_iter()
        .map(|cell| alignment(&cell.text))
        .collect();
    let mut rows = vec![table_row(lines, i)];
    let mut j = i + 2;
    while j < lines.len() {
        let content = lines[j].content;
        if content.trim().is_empty()
            || !has_table_separator(content)
            || fence_open(content).is_some()
            || page_embed(content).is_some()
            || query_embed(content).is_some()
            || interpreter_embed(content).is_some()
            || heading(content).is_some()
            || bullet(content).is_some()
            || quote_line(content).is_some()
        {
            break;
        }
        rows.push(table_row(lines, j));
        j += 1;
    }
    (TableBlock { align, rows }, j - 1)
}

fn table_row(lines: &[Line<'_>], i: usize) -> TableRow {
    TableRow {
        line: i + 1,
        cells: parse_cells(lines[i].content, lines[i].start),
    }
}

fn alignment(text: &str) -> Alignment {
    let left = text.starts_with(':');
    let right = text.ends_with(':');
    match (left, right) {
        (true, true) => Alignment::Center,
        (true, false) => Alignment::Left,
        (false, true) => Alignment::Right,
        (false, false) => Alignment::None,
    }
}

/// Split a table line into trimmed cells with absolute byte spans.
fn parse_cells(content: &str, line_start: usize) -> Vec<TableCell> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let bytes = content.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'|') {
            i += 2;
            continue;
        }
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            let rest = &content[i + 2..];
            if let Some(end) = rest.find("]]") {
                i += 2 + end + 2;
                continue;
            }
        }
        if bytes[i] == b'|' {
            spans.push((start, i));
            start = i + 1;
        }
        i += 1;
    }
    spans.push((start, bytes.len()));

    if cell_is_empty(&content[spans[0].0..spans[0].1]) && content.trim_start().starts_with('|') {
        spans.remove(0);
    }
    if let Some(last) = spans.last()
        && cell_is_empty(&content[last.0..last.1])
        && content.trim_end().ends_with('|')
    {
        spans.pop();
    }

    spans
        .into_iter()
        .map(|(start, end)| {
            let raw = &content[start..end];
            let text = raw.trim();
            if text.is_empty() {
                // A whitespace-only cell has no text to span. Keep a zero-width
                // position at the end of the cell so `start <= end` holds.
                let at = line_start + start + (raw.len() - raw.trim_start().len());
                TableCell {
                    text: String::new(),
                    start: at,
                    end: at,
                }
            } else {
                let lead = raw.len() - raw.trim_start().len();
                let trail = raw.len() - raw.trim_end().len();
                TableCell {
                    text: text.to_owned(),
                    start: line_start + start + lead,
                    end: line_start + end - trail,
                }
            }
        })
        .collect()
}

fn cell_is_empty(raw: &str) -> bool {
    raw.trim().is_empty()
}

fn is_block_start(lines: &[Line<'_>], i: usize) -> bool {
    let content = lines[i].content;
    if content.trim().is_empty()
        || fence_open(content).is_some()
        || page_embed(content).is_some()
        || query_embed(content).is_some()
        || interpreter_embed(content).is_some()
        || heading(content).is_some()
        || bullet(content).is_some()
        || quote_line(content).is_some()
    {
        return true;
    }
    is_table_start(lines, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000001";

    #[test]
    fn blocks_keep_line_and_byte_ranges() {
        let body = "intro\n\n# 見出し\n本文\n";
        let doc = parse_document(body).unwrap();
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(&body[doc.blocks[0].start..doc.blocks[0].end], "intro\n");
        assert_eq!((doc.blocks[0].start_line, doc.blocks[0].end_line), (1, 1));
        assert_eq!(&body[doc.blocks[1].start..doc.blocks[1].end], "# 見出し\n");
        assert_eq!((doc.blocks[1].start_line, doc.blocks[1].end_line), (3, 3));
        assert_eq!(&body[doc.blocks[2].start..doc.blocks[2].end], "本文\n");
    }

    #[test]
    fn headings_need_a_space_and_stop_at_six() {
        let doc = parse_document("# a\n## b\n####### c\n\n#nope\n").unwrap();
        assert_eq!(
            doc.blocks[0].kind,
            BlockKind::Heading {
                level: 1,
                text: "a".into()
            }
        );
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Heading {
                level: 2,
                text: "b".into()
            }
        );
        // Seven hashes and `#nope` are paragraphs.
        assert!(matches!(doc.blocks[2].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(doc.blocks[3].kind, BlockKind::Paragraph { .. }));
    }

    #[test]
    fn bullets_keep_marker_indent_and_depth() {
        let doc = parse_document("- a\n  - b\n1. c\n").unwrap();
        assert_eq!(
            doc.blocks[0].kind,
            BlockKind::Bullet {
                marker: ListMarker::Bullet('-'),
                indent: 0,
                depth: 0,
                text: "a".into()
            }
        );
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Bullet {
                marker: ListMarker::Bullet('-'),
                indent: 2,
                depth: 1,
                text: "b".into()
            }
        );
        assert_eq!(
            doc.blocks[2].kind,
            BlockKind::Bullet {
                marker: ListMarker::Ordered {
                    number: 1,
                    delimiter: '.'
                },
                indent: 0,
                depth: 0,
                text: "c".into()
            }
        );
    }

    #[test]
    fn consecutive_quote_lines_merge() {
        let doc = parse_document("> a\n> b\n\nx\n").unwrap();
        assert_eq!(
            doc.blocks[0].kind,
            BlockKind::Quote {
                text: "a\nb".into()
            }
        );
        assert_eq!((doc.blocks[0].start_line, doc.blocks[0].end_line), (1, 2));
        assert!(matches!(doc.blocks[1].kind, BlockKind::Paragraph { .. }));
    }

    #[test]
    fn fenced_code_hides_markdown_syntax() {
        let body = "```rust\n# not a heading\n![[x]]\n| a | b |\n```\n";
        let doc = parse_document(body).unwrap();
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(
            doc.blocks[0].kind,
            BlockKind::Code(CodeBlock {
                info: "rust".into(),
                language: "rust".into(),
                text: "# not a heading\n![[x]]\n| a | b |".into(),
                closed: true,
            })
        );
        assert_eq!(&body[doc.blocks[0].start..doc.blocks[0].end], body);
    }

    #[test]
    fn tilde_fences_and_unclosed_fences() {
        let closed = parse_document("~~~\nx\n~~~\n").unwrap();
        assert!(matches!(
            &closed.blocks[0].kind,
            BlockKind::Code(code) if code.closed
        ));
        let unclosed = parse_document("~~~\nx\n").unwrap();
        assert!(matches!(
            &unclosed.blocks[0].kind,
            BlockKind::Code(code) if !code.closed && code.text == "x"
        ));
    }

    #[test]
    fn a_tilde_embed_fence_is_an_embed() {
        // The renderer treats `!~~~` like `!````; `scan_embedded_blocks` now
        // agrees.
        let doc = parse_document("!~~~rust\nfn x() {}\n~~~\n").unwrap();
        assert_eq!(doc.blocks.len(), 1);
        assert!(matches!(
            &doc.blocks[0].kind,
            BlockKind::Embed(Embed::Fence { .. })
        ));
    }

    #[test]
    fn a_bare_heading_marker_is_a_paragraph() {
        // `outline()` skips empty titles, so the block parser must not make an
        // empty heading out of `###`.
        let doc = parse_document("###\n#\n# x\n").unwrap();
        assert!(matches!(
            &doc.blocks[0].kind,
            BlockKind::Paragraph { text } if text == "###\n#"
        ));
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Heading {
                level: 1,
                text: "x".into()
            }
        );
    }

    #[test]
    fn a_list_item_after_a_table_is_not_a_table_row() {
        let doc = parse_document("| a | b |\n|---|---|\n| c | d |\n- item | x\n").unwrap();
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        assert_eq!(table.rows.len(), 2);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Bullet { .. }));

        let doc = parse_document("| a | b |\n|---|---|\n| c | d |\n> item | x\n").unwrap();
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        assert_eq!(table.rows.len(), 2);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Quote { .. }));
    }

    #[test]
    fn page_embeds_split_id_label_and_fragment() {
        let doc =
            parse_document("![[id:abc|Title#sec]]\n![[Title#sec]]\n![[Title|label]]\n").unwrap();
        let BlockKind::Embed(Embed::Page(first)) = &doc.blocks[0].kind else {
            panic!("expected page embed");
        };
        assert_eq!(first.id.as_deref(), Some("abc"));
        assert_eq!(first.title, None);
        assert_eq!(first.fragment, None);
        assert_eq!(first.label.as_deref(), Some("Title#sec"));

        let BlockKind::Embed(Embed::Page(second)) = &doc.blocks[1].kind else {
            panic!("expected page embed");
        };
        assert_eq!(second.title.as_deref(), Some("Title"));
        assert_eq!(second.fragment.as_deref(), Some("sec"));

        let BlockKind::Embed(Embed::Page(third)) = &doc.blocks[2].kind else {
            panic!("expected page embed");
        };
        assert_eq!(third.title.as_deref(), Some("Title"));
        assert_eq!(third.label.as_deref(), Some("label"));
    }

    #[test]
    fn fence_embed_uses_the_fence_spec() {
        let body = format!("!```hledger|ledger,free||{ID}\n```\n");
        let doc = parse_document(&body).unwrap();
        let BlockKind::Embed(Embed::Fence { spec, body, closed }) = &doc.blocks[0].kind else {
            panic!("expected fence embed");
        };
        assert_eq!(spec.id.as_deref(), Some(ID));
        assert_eq!(spec.kinds, ["ledger", "free"]);
        assert!(body.is_empty());
        assert!(closed);
    }

    #[test]
    fn authored_fence_embed_keeps_its_body() {
        let doc = parse_document("!```hledger\n2026-11-16 * 買い物\n```\n").unwrap();
        let BlockKind::Embed(Embed::Fence { spec, body, .. }) = &doc.blocks[0].kind else {
            panic!("expected fence embed");
        };
        assert_eq!(spec.id, None);
        assert_eq!(body, "2026-11-16 * 買い物");
    }

    #[test]
    fn query_and_interpreter_embeds_are_block_level() {
        let doc = parse_document("!{{ kind=capture }}\n![ledger/balance(query(x: 1))]\n").unwrap();
        assert_eq!(
            doc.blocks[0].kind,
            BlockKind::Embed(Embed::Query {
                text: "kind=capture".into(),
                terms: Some(vec![crate::CollectionTerm::Kind("capture".into())]),
            })
        );
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Embed(Embed::Interpreter {
                provider: "ledger/balance".into(),
                args: "query(x: 1)".into()
            })
        );
    }

    #[test]
    fn query_embeds_respect_fences_inline_context_and_syntax_errors() {
        let body = "```\n!{{ kind=wiki }}\n```\n\n!{{ kind=wiki }} trailing\n\n文中の !{{ kind=wiki }} は段落\n\n!{{ kind=wiki, user.score > 5 }}\n";
        let doc = parse_document(body).unwrap();
        assert!(matches!(doc.blocks[0].kind, BlockKind::Code(_)));
        assert!(matches!(doc.blocks[1].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(doc.blocks[2].kind, BlockKind::Paragraph { .. }));
        assert_eq!(
            doc.blocks[3].kind,
            BlockKind::Embed(Embed::Query {
                text: "kind=wiki, user.score > 5".into(),
                terms: None,
            })
        );
    }

    #[test]
    fn inline_embeds_stay_in_the_paragraph() {
        let doc = parse_document("今日は ![[買い物メモ]] を見た。\n").unwrap();
        assert!(matches!(doc.blocks[0].kind, BlockKind::Paragraph { .. }));
    }

    #[test]
    fn tables_keep_cells_alignment_and_spans() {
        let body = "| a | b |\n|:--|--:|\n| 1 | 2 |\n";
        let doc = parse_document(body).unwrap();
        assert_eq!(doc.blocks.len(), 1);
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        assert_eq!(table.align, vec![Alignment::Left, Alignment::Right]);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].cells[0].text, "a");
        assert_eq!(table.rows[1].cells[1].text, "2");
        for row in &table.rows {
            for cell in &row.cells {
                assert_eq!(&body[cell.start..cell.end], cell.text.as_str());
            }
        }
        assert_eq!((doc.blocks[0].start_line, doc.blocks[0].end_line), (1, 3));
    }

    #[test]
    fn whitespace_cells_have_zero_width_spans() {
        let body = "| |   | b |\n|---|---|---|\n| || |\n";
        let doc = parse_document(body).unwrap();
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        let cells = &table.rows[0].cells;
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0].text, "");
        assert_eq!(cells[0].start, cells[0].end);
        assert_eq!(cells[1].text, "");
        assert_eq!(cells[1].start, cells[1].end);
        assert_eq!(cells[2].text, "b");
        assert_eq!(&body[cells[2].start..cells[2].end], "b");
        for cell in &table.rows[1].cells {
            assert_eq!(cell.text, "");
            assert_eq!(cell.start, cell.end);
        }
    }

    #[test]
    fn wikilinks_in_table_cells_keep_their_pipe() {
        let body = "| a | b |\n|---|---|\n| [[id:abc|label]] | 2 |\n";
        let doc = parse_document(body).unwrap();
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1].cells.len(), 2);
        assert_eq!(table.rows[1].cells[0].text, "[[id:abc|label]]");
        assert_eq!(table.rows[1].cells[1].text, "2");
    }

    #[test]
    fn a_wikilink_line_after_a_table_is_a_paragraph() {
        let body = "| a | b |\n|---|---|\n| 1 | 2 |\n[[id:abc|Infobox]]\n";
        let doc = parse_document(body).unwrap();
        assert_eq!(doc.blocks.len(), 2);
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table first");
        };
        assert_eq!(table.rows.len(), 2);
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Paragraph {
                text: "[[id:abc|Infobox]]".into()
            }
        );
    }

    #[test]
    fn escaped_pipes_stay_in_the_cell() {
        let body = "| a \\| b | c |\n|---|---|\n";
        let doc = parse_document(body).unwrap();
        let BlockKind::Table(table) = &doc.blocks[0].kind else {
            panic!("expected table");
        };
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(table.rows[0].cells[0].text, "a \\| b");
    }

    #[test]
    fn a_paragraph_stops_before_a_table() {
        let doc = parse_document("text\n| a | b |\n|---|---|\n").unwrap();
        assert!(matches!(doc.blocks[0].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(doc.blocks[1].kind, BlockKind::Table(_)));
    }

    #[test]
    fn malformed_fence_embed_is_an_error() {
        let error = parse_document("!```bad id||x\n```\n").unwrap_err();
        assert_eq!(error.line, 1);
    }

    #[test]
    fn canonical_fence_with_a_body_is_an_error() {
        let body = format!("!```hledger||{ID}\nbody\n```\n");
        assert!(parse_document(&body).is_err());
    }

    #[test]
    fn empty_body_has_no_blocks() {
        assert!(parse_document("").unwrap().blocks.is_empty());
    }
}
