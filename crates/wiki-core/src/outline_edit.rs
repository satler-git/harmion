//! Outline item ranges, folding and sibling moves. Offsets are bytes here; the
//! FFI converts them to UTF-16 for Kotlin.

use crate::Edit;
use crate::document::{BlockKind, indent_columns, parse_document};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEditItem {
    pub start: usize,
    pub end: usize,
    pub indent: usize,
    pub marker_start: usize,
    pub content_start: usize,
    pub ordered: bool,
}

/// Clamp a byte offset to a character boundary. Callers convert UTF-16
/// positions, so an offset can land inside a multi-byte character (AM-10).
pub(crate) fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub(crate) fn line_start_at(text: &str, offset: usize) -> usize {
    let at = boundary(text, offset);
    text[..at].rfind('\n').map_or(0, |index| index + 1)
}

pub(crate) fn line_end_at(text: &str, line_start: usize) -> usize {
    let at = boundary(text, line_start);
    text[at..].find('\n').map_or(text.len(), |index| at + index)
}

/// Leading indentation width in columns. Shares the tab width with the block
/// parser so the outline and the renderer agree on nesting.
fn leading_width(line: &str) -> usize {
    indent_columns(line)
}

/// The span of the line after `at`, or `None` when `at` or the next line's
/// start is not a character boundary. Callers may pass an arbitrary byte
/// offset, so the slice must never split a character.
fn next_line_span(text: &str, at: usize) -> Option<(usize, usize)> {
    if !text.is_char_boundary(at) {
        return None;
    }
    let next_start = at.checked_add(1)?;
    if !text.is_char_boundary(next_start) {
        return None;
    }
    Some((next_start, line_end_at(text, next_start)))
}

fn outline_prefix(line: &str) -> Option<(usize, usize, bool)> {
    let indent_bytes = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let rest = &line[indent_bytes..];
    let (marker_len, ordered) = if rest.starts_with(['-', '*', '+']) {
        (1, false)
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        let delimiter = *rest.as_bytes().get(digits)?;
        if !matches!(delimiter, b'.' | b')') {
            return None;
        }
        (digits + 1, true)
    };
    let mut end = indent_bytes + marker_len;
    let mut spaces = 0;
    while let Some(byte) = line.as_bytes().get(end)
        && matches!(byte, b' ' | b'\t')
    {
        end += 1;
        spaces += 1;
    }
    (spaces > 0).then_some((indent_bytes, end, ordered))
}

/// The list item on the line containing `offset`.
pub fn outline_item_at(text: &str, offset: usize) -> Option<OutlineEditItem> {
    let start = line_start_at(text, offset);
    let end = line_end_at(text, start);
    let line = &text[start..end];
    let (indent_bytes, content_start, ordered) = outline_prefix(line)?;
    Some(OutlineEditItem {
        start,
        end,
        indent: leading_width(line),
        marker_start: start + indent_bytes,
        content_start: start + content_start,
        ordered,
    })
}

/// The end of the last line in the item's subtree.
pub fn outline_subtree_end(text: &str, item: &OutlineEditItem) -> usize {
    let mut at = item.end;
    let mut subtree_end = item.end;
    while at < text.len() {
        let Some((next_start, next_end)) = next_line_span(text, at) else {
            break;
        };
        let line = &text[next_start..next_end];
        if line.trim().is_empty() {
            at = next_end;
            continue;
        }
        if leading_width(line) <= item.indent {
            break;
        }
        subtree_end = next_end;
        at = next_end;
    }
    subtree_end
}

/// True when the item owns a non-blank child line.
pub fn outline_has_children(text: &str, item: &OutlineEditItem) -> bool {
    let mut at = item.end;
    while at < text.len() {
        let Some((next_start, next_end)) = next_line_span(text, at) else {
            return false;
        };
        let line = &text[next_start..next_end];
        if !line.trim().is_empty() {
            return leading_width(line) > item.indent;
        }
        at = next_end;
    }
    false
}

/// Zero-based line indices covered by code, table and embed blocks. List
/// controls and folds never draw or hide inside these blocks.
///
/// While the author is mid-edit a canonical `!` fence can be temporarily
/// invalid, making `parse_document` fail. Protection must not disappear in
/// that moment, so a conservative fence/table/embed line scan takes over.
pub(crate) fn protected_block_lines(text: &str) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let Ok(document) = parse_document(text) else {
        return protected_block_lines_fallback(text);
    };
    for block in document.blocks {
        if matches!(
            block.kind,
            BlockKind::Code(_) | BlockKind::Table(_) | BlockKind::Embed(_)
        ) {
            for line in block.start_line.saturating_sub(1)..block.end_line {
                out.insert(line);
            }
        }
    }
    out
}

fn fallback_closing_fence(content: &str, ch: char, len: usize) -> bool {
    let trimmed = content.trim_start_matches([' ', '\t']).trim_end();
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    count >= len && trimmed[count..].trim().is_empty()
}

/// Conservative protected-line scan used when the document does not parse:
/// every fenced code/embed line (through the closing fence, or EOF when
/// unclosed), whole-line embeds, and table rows.
fn protected_block_lines_fallback(text: &str) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let mut fence: Option<(char, usize)> = None;
    for (index, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some((ch, len)) = fence {
            out.insert(index);
            if fallback_closing_fence(line, ch, len) {
                fence = None;
            }
            continue;
        }
        let rest = trimmed.strip_prefix('!').unwrap_or(trimmed);
        if let Some(ch) = rest.chars().next().filter(|c| *c == '`' || *c == '~') {
            let len = rest.chars().take_while(|c| *c == ch).count();
            if len >= 3 {
                out.insert(index);
                fence = Some((ch, len));
                continue;
            }
        }
        if trimmed.starts_with("![[")
            || trimmed.starts_with("!{{")
            || (trimmed.starts_with("![") && trimmed.trim_end().ends_with(")]"))
            || trimmed.starts_with('|')
        {
            out.insert(index);
        }
    }
    out
}

/// Hidden range while the item is folded, unless the fold would cross a code,
/// table or embed block.
pub fn fold_range(text: &str, item: &OutlineEditItem) -> Option<(usize, usize)> {
    let protected = protected_block_lines(text);
    fold_range_with(text, item, &protected)
}

pub(crate) fn fold_range_with(
    text: &str,
    item: &OutlineEditItem,
    protected: &BTreeSet<usize>,
) -> Option<(usize, usize)> {
    if !outline_has_children(text, item) {
        return None;
    }
    let end = outline_subtree_end(text, item);
    if end <= item.end {
        return None;
    }
    if !protected.is_empty() {
        let starts = line_starts(text);
        let first = starts.iter().position(|start| *start == item.end + 1)?;
        let last = starts
            .partition_point(|start| *start <= end)
            .saturating_sub(1);
        if protected.range(first..=last).next().is_some() {
            return None;
        }
    }
    Some((item.end + 1, end))
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0;
    loop {
        starts.push(at);
        let end = line_end_at(text, at);
        if end >= text.len() {
            break;
        }
        at = end + 1;
    }
    starts
}

/// Line indices hidden by the folded line starts.
pub fn hidden_line_indices(text: &str, folded_starts: &[usize]) -> Vec<usize> {
    let protected = protected_block_lines(text);
    hidden_line_indices_with(text, folded_starts, &protected)
}

pub(crate) fn hidden_line_indices_with(
    text: &str,
    folded_starts: &[usize],
    protected: &BTreeSet<usize>,
) -> Vec<usize> {
    if folded_starts.is_empty() {
        return Vec::new();
    }
    let starts = line_starts(text);
    let mut hidden = BTreeSet::new();
    for start in folded_starts {
        let Some(_line) = starts.iter().position(|candidate| candidate == start) else {
            continue;
        };
        let Some(item) = outline_item_at(text, *start) else {
            continue;
        };
        let Some((from, end)) = fold_range_with(text, &item, protected) else {
            continue;
        };
        let mut cursor = from;
        while cursor <= end && cursor <= text.len() {
            if let Some(index) = starts.iter().position(|candidate| *candidate == cursor) {
                hidden.insert(index);
            }
            let line_end = line_end_at(text, cursor);
            if line_end >= end {
                break;
            }
            cursor = line_end + 1;
        }
    }
    hidden.into_iter().collect()
}

/// Toggle the fold at `line_start`; folded descendants are dropped.
pub fn toggle_fold(text: &str, folded_starts: &[usize], line_start: usize) -> Vec<usize> {
    if folded_starts.contains(&line_start) {
        return folded_starts
            .iter()
            .copied()
            .filter(|start| *start != line_start)
            .collect();
    }
    let Some(item) = outline_item_at(text, line_start) else {
        return folded_starts.to_vec();
    };
    let protected = protected_block_lines(text);
    let Some((from, to)) = fold_range_with(text, &item, &protected) else {
        return folded_starts.to_vec();
    };
    let mut next: Vec<usize> = folded_starts
        .iter()
        .copied()
        .filter(|start| !(*start >= from && *start <= to))
        .collect();
    next.push(item.start);
    next.sort_unstable();
    next
}

/// Drop folds whose line no longer has children.
pub fn retain_folds(text: &str, folded_starts: &[usize]) -> Vec<usize> {
    let protected = protected_block_lines(text);
    folded_starts
        .iter()
        .copied()
        .filter(|start| {
            outline_item_at(text, *start).is_some_and(|item| {
                item.start == *start && fold_range_with(text, &item, &protected).is_some()
            })
        })
        .collect()
}

fn map_offset(offset: usize, start: usize, end: usize, shift: isize) -> usize {
    if offset >= start && offset <= end {
        (offset as isize + shift).max(0) as usize
    } else {
        offset
    }
}

/// Move the item and its descendants one sibling up or down.
pub fn move_outline_item(text: &str, start: usize, end: usize, up: bool) -> Option<Edit> {
    let item = outline_item_at(text, start)?;
    let block_end = outline_subtree_end(text, &item);
    let block = text[item.start..block_end].to_owned();

    if !up {
        // Only the item immediately after this subtree is a sibling in the
        // same contiguous list. A blank line or another block ends the list.
        if block_end >= text.len() || text.as_bytes().get(block_end) != Some(&b'\n') {
            return None;
        }
        let next_start = block_end + 1;
        let next_end = line_end_at(text, next_start);
        let line = &text[next_start..next_end];
        if line.trim().is_empty() || leading_width(line) != item.indent {
            return None;
        }
        let sibling = outline_item_at(text, next_start)?;
        let sibling_end = outline_subtree_end(text, &sibling);
        let gap = &text[block_end..sibling.start];
        let sibling_text = &text[sibling.start..sibling_end];
        let new_text = format!(
            "{}{}{}{}{}",
            &text[..item.start],
            sibling_text,
            gap,
            block,
            &text[sibling_end..]
        );
        let shift = (sibling_text.len() + gap.len()) as isize;
        return Some(Edit {
            text: new_text,
            start: map_offset(start, item.start, block_end, shift),
            end: map_offset(end, item.start, block_end, shift),
        });
    }

    let mut previous_start = None;
    let mut at = 0;
    while at < item.start {
        let line_end = line_end_at(text, at);
        let line = &text[at..line_end];
        if !line.trim().is_empty() {
            let width = leading_width(line);
            if width < item.indent {
                return None;
            }
            if width == item.indent {
                previous_start = Some(at);
            }
        }
        if line_end >= item.start {
            break;
        }
        at = line_end + 1;
    }
    let previous = previous_start?;
    let previous_item = outline_item_at(text, previous)?;
    let previous_end = outline_subtree_end(text, &previous_item);
    // A blank line or another block between the siblings ends the list.
    if previous_end + 1 != item.start {
        return None;
    }
    let gap = &text[previous_end..item.start];
    let previous_text = &text[previous..previous_end];
    let new_text = format!(
        "{}{}{}{}{}",
        &text[..previous],
        block,
        gap,
        previous_text,
        &text[block_end..]
    );
    let shift = previous as isize - item.start as isize;
    Some(Edit {
        text: new_text,
        start: map_offset(start, item.start, block_end, shift),
        end: map_offset(end, item.start, block_end, shift),
    })
}

/// True when the item at `start` has a sibling in the requested direction.
pub fn can_move_outline_item(text: &str, start: usize, up: bool) -> bool {
    let Some(item) = outline_item_at(text, start) else {
        return false;
    };
    if !up {
        let block_end = outline_subtree_end(text, &item);
        if block_end >= text.len() || text.as_bytes().get(block_end) != Some(&b'\n') {
            return false;
        }
        let at = block_end + 1;
        let end = line_end_at(text, at);
        let line = &text[at..end];
        return !line.trim().is_empty()
            && leading_width(line) == item.indent
            && outline_item_at(text, at).is_some();
    }
    let mut previous = None;
    let mut at = 0;
    while at < item.start {
        let end = line_end_at(text, at);
        let line = &text[at..end];
        if !line.trim().is_empty() {
            let width = leading_width(line);
            if width < item.indent {
                return false;
            }
            if width == item.indent {
                previous = Some(at);
            }
        }
        if end >= item.start {
            break;
        }
        at = end + 1;
    }
    previous.is_some_and(|at| {
        outline_item_at(text, at).is_some_and(|previous_item| {
            outline_subtree_end(text, &previous_item) + 1 == item.start
        })
    })
}

/// The item whose marker contains `offset`.
pub fn tap_on_outline_marker(text: &str, offset: usize) -> Option<OutlineEditItem> {
    let item = outline_item_at(text, offset)?;
    (offset >= item.marker_start && offset < item.content_start).then_some(item)
}

/// Zero-based line index containing `offset`.
pub fn line_index_of(text: &str, offset: usize) -> usize {
    text[..boundary(text, offset)]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
}

#[cfg(test)]
mod tests {
    #[test]
    fn non_boundary_offsets_do_not_panic() {
        use super::*;
        // A UTF-16 offset can land inside a multi-byte character (AM-10).
        assert_eq!(line_index_of("aé", 2), 0);
        assert!(outline_item_at("é", 1).is_none());
        let item = outline_item_at("- é", 4);
        assert!(item.is_none() || item.is_some());
    }

    use super::*;

    #[test]
    fn parses_items_and_subtrees() {
        let text = "- a\n  - b\n- c";
        let item = outline_item_at(text, 0).unwrap();
        assert_eq!(item.indent, 0);
        assert_eq!(item.start, 0);
        assert_eq!(outline_subtree_end(text, &item), 9);
        assert!(outline_has_children(text, &item));
        let child = outline_item_at(text, 6).unwrap();
        assert_eq!(child.indent, 2);
        assert!(!outline_has_children(text, &child));
    }

    #[test]
    fn folding_hides_descendants() {
        let text = "- a\n  - b\n  - c\n- d";
        let hidden = hidden_line_indices(text, &[0]);
        assert_eq!(hidden, vec![1, 2]);
        assert_eq!(toggle_fold(text, &[], 0), vec![0]);
        assert!(retain_folds(text, &[0]).contains(&0));
    }

    #[test]
    fn moves_a_sibling_with_its_children() {
        let text = "- a\n  - a1\n- b";
        let edit = move_outline_item(text, 0, 0, false).unwrap();
        assert_eq!(edit.text, "- b\n- a\n  - a1");
        let edit = move_outline_item(&edit.text, edit.text.find("- a").unwrap(), 0, true).unwrap();
        assert_eq!(edit.text, "- a\n  - a1\n- b");
    }

    #[test]
    fn blank_separated_items_do_not_swap() {
        let text = "- a\n\n- b";
        assert!(move_outline_item(text, 0, 0, false).is_none());
        assert!(move_outline_item(text, 5, 5, true).is_none());
        assert!(!can_move_outline_item(text, 0, false));
        assert!(!can_move_outline_item(text, 5, true));
    }

    #[test]
    fn markers_are_tappable_but_content_is_not() {
        let text = "- a";
        assert!(tap_on_outline_marker(text, 0).is_some());
        assert!(tap_on_outline_marker(text, 2).is_none());
        assert_eq!(line_index_of("a\nb\nc", 4), 2);
    }

    #[test]
    fn an_offset_that_splits_a_character_does_not_panic() {
        // `end` points at the start of `é`, so `end + 1` is inside it. The
        // walk must stop instead of slicing the text there.
        let text = "aé\n";
        let item = OutlineEditItem {
            start: 0,
            end: 1,
            indent: 0,
            marker_start: 0,
            content_start: 0,
            ordered: false,
        };
        assert!(!outline_has_children(text, &item));
        assert_eq!(outline_subtree_end(text, &item), 1);
        assert!(fold_range(text, &item).is_none());
    }

    #[test]
    fn tabs_use_the_block_parser_width() {
        // A tab is two columns, the same unit as the two-space list indent.
        let text = "\t- a\n  - b";
        let item = outline_item_at(text, 0).unwrap();
        assert_eq!(item.indent, 2);
        assert!(!outline_has_children(text, &item));
    }
    #[test]
    fn protected_lines_survive_a_temporarily_invalid_document() {
        use super::*;
        // An invalid canonical id makes `parse_document` fail; code, table and
        // embed protection must still hold while the author is editing.
        let invalid = "- a\n  !```hledger||not-a-valid-id\n  - inside\n  ```\n- b\n";
        assert!(parse_document(invalid).is_err());
        let protected = protected_block_lines(invalid);
        assert!(protected.contains(&1));
        assert!(protected.contains(&2));
        assert!(protected.contains(&3));
        assert_eq!(toggle_fold(invalid, &[], 0), Vec::<usize>::new());
        assert!(hidden_line_indices(invalid, &[0]).is_empty());
        assert!(retain_folds(invalid, &[0]).is_empty());

        // An unclosed fence protects through EOF.
        let unclosed = "- a\n  ```\n  - inside\n";
        let protected = protected_block_lines(unclosed);
        assert!(protected.contains(&1));
        assert!(protected.contains(&2));
        assert_eq!(toggle_fold(unclosed, &[], 0), Vec::<usize>::new());

        // A table row and a whole-line embed are protected even when the
        // document has a broken embed elsewhere.
        let broken = "- a\n  | x | y |\n  ![[Page]]\n  !```bad||bad\n";
        let protected = protected_block_lines(broken);
        assert!(protected.contains(&1));
        assert!(protected.contains(&2));
    }
}
