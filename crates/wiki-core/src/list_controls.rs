//! List controls shared by the editors: GFM task items, foldable list items,
//! and indent guides. Ported from Android's `ListControls.kt`, `Outliner.kt`
//! and `EditorTextRun.kt` so both surfaces agree on the rules.
//!
//! Offsets are bytes here; the FFI converts them to UTF-16 for Kotlin.

use crate::Edit;
use crate::document::indent_columns;
use crate::outline_edit::{
    OutlineEditItem, boundary, fold_range_with, hidden_line_indices_with, line_end_at,
    line_index_of, line_start_at, outline_item_at, protected_block_lines,
};
use std::collections::{BTreeMap, BTreeSet};

/// A GFM task item line (`- [ ]`, `* [x]`, `+ [X]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    /// Byte offset of the line start.
    pub start: usize,
    /// Byte offset of the line end, before the newline.
    pub end: usize,
    /// Leading indentation in columns (tabs count as two, like the block parser).
    pub indent: usize,
    /// Byte offset of the bullet (`-`, `*`, `+`).
    pub marker_start: usize,
    /// Byte offset after the checkbox and its trailing whitespace.
    pub marker_end: usize,
    /// Byte offset of the ` ` / `x` / `X` inside the brackets.
    pub checkbox_start: usize,
    pub checked: bool,
}

fn parse_task_line(text: &str, start: usize, end: usize) -> Option<TaskItem> {
    let line = &text[start..end];
    let indent_bytes = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let marker = *line.as_bytes().get(indent_bytes)?;
    if !matches!(marker, b'-' | b'*' | b'+') {
        return None;
    }
    let mut at = indent_bytes + 1;
    let spaces_start = at;
    while matches!(line.as_bytes().get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    if at == spaces_start || line.as_bytes().get(at) != Some(&b'[') {
        return None;
    }
    let state = *line.as_bytes().get(at + 1)?;
    if !matches!(state, b' ' | b'x' | b'X') || line.as_bytes().get(at + 2) != Some(&b']') {
        return None;
    }
    let checkbox_start = start + at + 1;
    at += 3;
    while matches!(line.as_bytes().get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    Some(TaskItem {
        start,
        end,
        indent: indent_columns(line),
        marker_start: start + indent_bytes,
        marker_end: start + at,
        checkbox_start,
        checked: state != b' ',
    })
}

/// The task item on the line containing `offset`. Task lines inside code,
/// table and embed blocks are not interactive.
pub fn task_item_at(text: &str, offset: usize) -> Option<TaskItem> {
    let start = line_start_at(text, offset);
    let end = line_end_at(text, start);
    let protected = protected_block_lines(text);
    task_item_at_with(text, start, end, &protected)
}

fn task_item_at_with(
    text: &str,
    start: usize,
    end: usize,
    protected: &BTreeSet<usize>,
) -> Option<TaskItem> {
    if protected.contains(&line_index_of(text, start)) {
        return None;
    }
    parse_task_line(text, start, end)
}

/// The checkbox change a toggle makes, without rewriting the whole text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskToggle {
    /// Byte range of the ` ` / `x` / `X` character.
    pub start: usize,
    pub end: usize,
    /// The state after the toggle.
    pub checked: bool,
}

/// The checkbox change for the task on the line containing `offset`.
pub fn toggle_task_at(text: &str, offset: usize) -> Option<TaskToggle> {
    let task = task_item_at(text, offset)?;
    Some(TaskToggle {
        start: task.checkbox_start,
        end: task.checkbox_start + 1,
        checked: !task.checked,
    })
}

/// Toggles the task on the line containing `offset` and puts the caret in its
/// text after the checkbox, matching Android's `toggleTaskAt`.
pub fn toggle_task(text: &str, offset: usize) -> Option<Edit> {
    let task = task_item_at(text, offset)?;
    let next = if task.checked { ' ' } else { 'x' };
    let mut text_after = String::with_capacity(text.len());
    text_after.push_str(&text[..task.checkbox_start]);
    text_after.push(next);
    text_after.push_str(&text[task.checkbox_start + 1..]);
    let end = task.end;
    let mut caret = (task.checkbox_start + 2).min(end);
    while caret < end && text.as_bytes().get(caret) == Some(&b' ') {
        caret += 1;
    }
    Some(Edit {
        text: text_after,
        start: caret,
        end: caret,
    })
}

/// Cycles the bullet or task on the line containing `offset` through three
/// states: ordinary bullet, unchecked task, checked task, then back to an
/// ordinary bullet. Indentation and the original `-` / `*` / `+` marker are
/// preserved, and the caret keeps its position relative to the content.
/// Ordered list lines and protected block lines return `None`.
pub fn cycle_task_at(text: &str, offset: usize) -> Option<Edit> {
    let start = line_start_at(text, offset);
    let end = line_end_at(text, start);
    let protected = protected_block_lines(text);
    if protected.contains(&line_index_of(text, start)) {
        return None;
    }
    let caret = boundary(text, offset).clamp(start, end);
    if let Some(task) = parse_task_line(text, start, end) {
        if task.checked {
            // `- [x] ` becomes `- `: remove the checkbox and its trailing
            // whitespace while keeping the bullet and the spacing before it.
            let remove_start = task.checkbox_start.checked_sub(1)?;
            let remove_end = task.marker_end;
            let mut text_after = String::with_capacity(text.len());
            text_after.push_str(&text[..remove_start]);
            text_after.push_str(&text[remove_end..]);
            let new_caret = if caret < remove_start {
                caret
            } else if caret >= remove_end {
                caret - (remove_end - remove_start)
            } else {
                remove_start
            };
            return Some(Edit {
                text: text_after,
                start: new_caret,
                end: new_caret,
            });
        }
        // `- [ ] ` becomes `- [x] ` without changing the line length.
        let mut text_after = String::with_capacity(text.len());
        text_after.push_str(&text[..task.checkbox_start]);
        text_after.push('x');
        text_after.push_str(&text[task.checkbox_start + 1..]);
        return Some(Edit {
            text: text_after,
            start: caret,
            end: caret,
        });
    }
    let item = outline_item_at(text, start)?;
    if item.start != start || item.ordered {
        return None;
    }
    // `- ` becomes `- [ ] ` at the content start, preserving the marker,
    // indentation and any spaces between the marker and the content.
    let insert_at = item.content_start;
    let mut text_after = String::with_capacity(text.len() + 4);
    text_after.push_str(&text[..insert_at]);
    text_after.push_str("[ ] ");
    text_after.push_str(&text[insert_at..]);
    let new_caret = if caret >= insert_at { caret + 4 } else { caret };
    Some(Edit {
        text: text_after,
        start: new_caret,
        end: new_caret,
    })
}

/// One list line's control on an inactive line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListControl {
    pub line_start: usize,
    pub marker_start: usize,
    pub marker_end: usize,
    /// `None` for an ordinary bullet or ordered item; a task has true/false.
    pub checked: Option<bool>,
    pub has_children: bool,
    pub folded: bool,
}

impl ListControl {
    pub fn is_task(&self) -> bool {
        self.checked.is_some()
    }
}

/// The control for the list item starting on `line_start`, if it has one.
pub fn list_control_for_line(
    text: &str,
    line_start: usize,
    folded_starts: &[usize],
) -> Option<ListControl> {
    let protected = protected_block_lines(text);
    list_control_for_line_with(text, line_start, folded_starts, &protected)
}

fn list_control_for_line_with(
    text: &str,
    line_start: usize,
    folded_starts: &[usize],
    protected: &BTreeSet<usize>,
) -> Option<ListControl> {
    let start = line_start_at(text, line_start);
    if protected.contains(&line_index_of(text, start)) {
        return None;
    }
    let item = outline_item_at(text, start)?;
    if item.start != start {
        return None;
    }
    let has_children = fold_range_with(text, &item, protected).is_some();
    if let Some(task) = task_item_at_with(text, start, item.end, protected) {
        return Some(ListControl {
            line_start: start,
            marker_start: task.marker_start,
            marker_end: task.marker_end,
            checked: Some(task.checked),
            has_children,
            folded: folded_starts.contains(&start),
        });
    }
    if !has_children {
        return None;
    }
    Some(ListControl {
        line_start: start,
        marker_start: item.marker_start,
        marker_end: item.end,
        checked: None,
        has_children: true,
        folded: folded_starts.contains(&start),
    })
}

/// List controls visible on inactive lines, in source order. `active_lines`
/// are zero-based line indices.
pub fn visible_list_controls(
    text: &str,
    active_lines: &[usize],
    folded_starts: &[usize],
) -> Vec<ListControl> {
    if text.is_empty() {
        return Vec::new();
    }
    let protected = protected_block_lines(text);
    let hidden: BTreeSet<usize> = hidden_line_indices_with(text, folded_starts, &protected)
        .into_iter()
        .collect();
    let active: BTreeSet<usize> = active_lines.iter().copied().collect();
    let mut out = Vec::new();
    let mut line_start = 0;
    let mut line_index = 0;
    while line_start <= text.len() {
        let line_end = line_end_at(text, line_start);
        if !hidden.contains(&line_index)
            && !active.contains(&line_index)
            && let Some(control) =
                list_control_for_line_with(text, line_start, folded_starts, &protected)
        {
            out.push(control);
        }
        if line_end >= text.len() {
            break;
        }
        line_start = line_end + 1;
        line_index += 1;
    }
    out
}

/// One visible list line, with the indent column that anchors its guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListGuideItem {
    /// Zero-based line index.
    pub line: usize,
    pub start: usize,
    pub end: usize,
    /// Indent width in columns.
    pub depth: usize,
    /// Leading indent columns before the guide's column: the last column of
    /// the item's indent, or 0 for a top-level item.
    /// Guides at the same depth share it, so solid and dashed guides land on
    /// one x; blank and non-list lines use it too.
    pub anchor: usize,
}

fn guide_anchor(item: &OutlineEditItem) -> usize {
    item.indent.saturating_sub(1)
}

fn list_guide_items_with(
    text: &str,
    protected: &BTreeSet<usize>,
    hidden: &BTreeSet<usize>,
) -> Vec<ListGuideItem> {
    let mut out = Vec::new();
    let mut line_start = 0;
    let mut line_index = 0;
    while line_start <= text.len() {
        let line_end = line_end_at(text, line_start);
        if !hidden.contains(&line_index)
            && !protected.contains(&line_index)
            && let Some(item) = outline_item_at(text, line_start)
            && item.start == line_start
        {
            out.push(ListGuideItem {
                line: line_index,
                start: line_start,
                end: item.end,
                depth: item.indent,
                anchor: guide_anchor(&item),
            });
        }
        if line_end >= text.len() {
            break;
        }
        line_start = line_end + 1;
        line_index += 1;
    }
    out
}

/// Visible list lines, hidden by folds excluded, in source order.
pub fn list_guide_items(text: &str, folded_starts: &[usize]) -> Vec<ListGuideItem> {
    let protected = protected_block_lines(text);
    let hidden: BTreeSet<usize> = hidden_line_indices_with(text, folded_starts, &protected)
        .into_iter()
        .collect();
    list_guide_items_with(text, &protected, &hidden)
}

/// One guide segment on a visible line. `dashed` marks the parent connection
/// across a child block; solid guides mark a depth with two or more siblings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndentGuide {
    /// Zero-based line index the guide is drawn on.
    pub line: usize,
    /// Indent column before the guide's column on that line. It is the same
    /// for every line at the same depth, including non-list and blank lines
    /// that carry no indent of their own.
    pub anchor: usize,
    pub dashed: bool,
}

/// One visible indent guide together with the parent list item it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndentGuideWithOwner {
    /// Zero-based line index the guide is drawn on.
    pub line: usize,
    /// Indent column before the guide's column on that line.
    pub anchor: usize,
    pub dashed: bool,
    /// Byte offset of the owning parent list item's line start.
    pub owner_start: usize,
    /// Whether the owning parent can be folded. Parents whose subtree crosses
    /// a protected code, table or embed block are not foldable.
    pub foldable: bool,
}

fn indent_guides_inner(text: &str, folded_starts: &[usize]) -> Vec<IndentGuideWithOwner> {
    let protected = protected_block_lines(text);
    let hidden: BTreeSet<usize> = hidden_line_indices_with(text, folded_starts, &protected)
        .into_iter()
        .collect();
    let items = list_guide_items_with(text, &protected, &hidden);
    let mut out: BTreeMap<(usize, usize, bool), usize> = BTreeMap::new();

    // A depth with at least two siblings under the same parent gets a solid
    // guide on each of those items' own lines. A lone child gets none.
    for (index, current) in items.iter().enumerate() {
        if current.depth == 0 {
            continue;
        }
        let mut parent = None;
        let mut cursor = index;
        while cursor > 0 {
            cursor -= 1;
            if items[cursor].depth < current.depth {
                parent = Some(cursor);
                break;
            }
        }
        let Some(parent) = parent else {
            continue;
        };
        let parent_depth = items[parent].depth;
        let mut siblings = 0;
        let mut scan = parent + 1;
        while scan < items.len() && items[scan].depth > parent_depth {
            if items[scan].depth == current.depth {
                siblings += 1;
            }
            scan += 1;
        }
        if siblings >= 2 {
            out.entry((current.line, current.anchor, false))
                .or_insert(items[parent].start);
        }
    }

    // A parent item with a next sibling at the same depth connects the two
    // across the child block with a dashed guide at the parent's anchor.
    for (index, parent) in items.iter().enumerate() {
        let depth = parent.depth;
        let mut next = index + 1;
        while next < items.len() && items[next].depth > depth {
            next += 1;
        }
        if next == index + 1 {
            continue;
        }
        if next < items.len() && items[next].depth == depth {
            let from = items[index + 1].line;
            let to = items[next - 1].line;
            for line in from..=to {
                if !hidden.contains(&line) && !protected.contains(&line) {
                    out.entry((line, parent.anchor, true))
                        .or_insert(parent.start);
                }
            }
        }
    }

    out.into_iter()
        .map(|((line, anchor, dashed), owner_start)| {
            let foldable = outline_item_at(text, owner_start).is_some_and(|item| {
                item.start == owner_start && fold_range_with(text, &item, &protected).is_some()
            });
            IndentGuideWithOwner {
                line,
                anchor,
                dashed,
                owner_start,
                foldable,
            }
        })
        .collect()
}

/// Solid and dashed indent guides for the visible lines of `text`.
pub fn indent_guides(text: &str, folded_starts: &[usize]) -> Vec<IndentGuide> {
    indent_guides_inner(text, folded_starts)
        .into_iter()
        .map(|guide| IndentGuide {
            line: guide.line,
            anchor: guide.anchor,
            dashed: guide.dashed,
        })
        .collect()
}

/// Solid and dashed indent guides for the visible lines of `text`, each with
/// the foldable parent item that owns it.
pub fn indent_guides_with_owners(text: &str, folded_starts: &[usize]) -> Vec<IndentGuideWithOwner> {
    indent_guides_inner(text, folded_starts)
}

/// The number of list items hidden under `parent_start` when that item is
/// folded. Counts every list item line (bullet, ordered or task) at any depth
/// inside the item's fold range; blank lines, continuation text lines and
/// protected block lines are not counted. Returns 0 when `parent_start` is not
/// a foldable list item (including when its subtree crosses a protected block).
pub fn folded_hidden_item_count(text: &str, parent_start: usize) -> usize {
    let protected = protected_block_lines(text);
    let Some(item) = outline_item_at(text, parent_start) else {
        return 0;
    };
    if item.start != parent_start {
        return 0;
    }
    let Some((from, end)) = fold_range_with(text, &item, &protected) else {
        return 0;
    };
    let mut count = 0;
    let mut line_start = from;
    let mut line_index = line_index_of(text, from);
    while line_start <= end && line_start <= text.len() {
        let line_end = line_end_at(text, line_start);
        if !protected.contains(&line_index)
            && let Some(child) = outline_item_at(text, line_start)
            && child.start == line_start
        {
            count += 1;
        }
        if line_end >= end || line_end >= text.len() {
            break;
        }
        line_start = line_end + 1;
        line_index += 1;
    }
    count
}

/// Drops folds that hide the line containing `offset`, so moving the caret into
/// a folded subtree opens it (Android: 隠れた行へ動かすと開く).
pub fn reveal_folds(text: &str, folded_starts: &[usize], offset: usize) -> Vec<usize> {
    if folded_starts.is_empty() {
        return Vec::new();
    }
    let line = line_index_of(text, offset);
    let protected = protected_block_lines(text);
    let hidden = hidden_line_indices_with(text, folded_starts, &protected);
    if !hidden.contains(&line) {
        return folded_starts.to_vec();
    }
    folded_starts
        .iter()
        .copied()
        .filter(|start| !hidden_line_indices_with(text, &[*start], &protected).contains(&line))
        .collect()
}

/// The reading view's guide x at `depth`, in body font sizes. The live editor
/// uses the indent character's own x; both use the same value per depth.
pub fn guide_offset_em(depth: usize) -> f32 {
    if depth == 0 {
        0.0
    } else {
        depth as f32 / 3.0 + (depth - 1) as f32 * 0.28
    }
}

/// Dash pattern for the dashed guide: 3dp on, 6dp off (android-design §10).
pub const GUIDE_DASH_ON: f32 = 3.0;
pub const GUIDE_DASH_OFF: f32 = 6.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hidden_line_indices, retain_folds, toggle_fold};

    #[test]
    fn parses_task_items_and_ignores_plain_bullets() {
        let text = "- [ ] todo\n- [x] done\n  * [X] child\n- plain\n1. [ ] ordered";
        let todo = task_item_at(text, 0).unwrap();
        assert_eq!(todo.start, 0);
        assert_eq!(todo.end, 10);
        assert_eq!(todo.marker_start, 0);
        assert_eq!(todo.marker_end, 6);
        assert_eq!(todo.checkbox_start, 3);
        assert!(!todo.checked);
        let done = task_item_at(text, 11).unwrap();
        assert!(done.checked);
        assert_eq!(done.checkbox_start, 14);
        let child = task_item_at(text, 22).unwrap();
        assert_eq!(child.indent, 2);
        assert!(child.checked);
        assert!(task_item_at(text, 37).is_none());
        assert!(task_item_at(text, text.find("ordered").unwrap()).is_none());
    }

    #[test]
    fn toggles_a_task_as_one_edit_and_keeps_other_text() {
        let text = "- [ ] todo\nnext";
        let edit = toggle_task(text, 0).unwrap();
        assert_eq!(edit.text, "- [x] todo\nnext");
        assert_eq!((edit.start, edit.end), (6, 6));
        let back = toggle_task(&edit.text, edit.start).unwrap();
        assert_eq!(back.text, text);
        let toggle = toggle_task_at(text, 0).unwrap();
        assert_eq!((toggle.start, toggle.end, toggle.checked), (3, 4, true));
        assert!(toggle_task(text, text.find("next").unwrap()).is_none());
    }

    #[test]
    fn cycles_bullets_and_tasks_through_three_states_and_preserves_markers() {
        for marker in ['-', '*', '+'] {
            let text = format!("  {marker} item");
            let caret = text.len();
            let open = cycle_task_at(&text, caret).unwrap();
            assert_eq!(open.text, format!("  {marker} [ ] item"));
            assert_eq!((open.start, open.end), (text.len() + 4, text.len() + 4));
            let checked = cycle_task_at(&open.text, open.start).unwrap();
            assert_eq!(checked.text, format!("  {marker} [x] item"));
            assert_eq!((checked.start, checked.end), (open.start, open.end));
            let plain = cycle_task_at(&checked.text, checked.start).unwrap();
            assert_eq!(plain.text, text);
            assert_eq!((plain.start, plain.end), (caret, caret));
        }
    }

    #[test]
    fn task_cycle_preserves_the_caret_relative_to_content() {
        let edit = cycle_task_at("- foo", 3).unwrap();
        assert_eq!(edit.text, "- [ ] foo");
        assert_eq!((edit.start, edit.end), (7, 7));
        let checked = cycle_task_at(&edit.text, edit.start).unwrap();
        assert_eq!(checked.text, "- [x] foo");
        let back = cycle_task_at(&checked.text, checked.start).unwrap();
        assert_eq!(back.text, "- foo");
        assert_eq!((back.start, back.end), (3, 3));
        // A caret inside the checkbox clamps to the content start when the
        // task returns to a plain bullet.
        let inside = cycle_task_at("- [x] foo", 4).unwrap();
        assert_eq!(inside.text, "- foo");
        assert_eq!((inside.start, inside.end), (2, 2));
    }

    #[test]
    fn task_cycle_supports_empty_items_and_rejects_other_lines() {
        let empty = "  - ";
        let open = cycle_task_at(empty, empty.len()).unwrap();
        assert_eq!(open.text, "  - [ ] ");
        assert_eq!((open.start, open.end), (open.text.len(), open.text.len()));
        let checked = cycle_task_at(&open.text, open.start).unwrap();
        assert_eq!(checked.text, "  - [x] ");
        let plain = cycle_task_at(&checked.text, checked.start).unwrap();
        assert_eq!(plain.text, empty);
        assert_eq!((plain.start, plain.end), (empty.len(), empty.len()));

        assert!(cycle_task_at("1. item", 3).is_none());
        assert!(cycle_task_at("plain", 2).is_none());
        let code = "- real\n```\n- [ ] fake\n```\n";
        let fake = code.find("- [ ] fake").unwrap();
        assert!(cycle_task_at(code, fake).is_none());
    }

    #[test]
    fn list_controls_mark_tasks_children_and_folds() {
        let text = "- [ ] parent\n  - child\n- [x] other\n- leaf";
        let parent = list_control_for_line(text, 0, &[]).unwrap();
        assert_eq!(parent.checked, Some(false));
        assert!(parent.has_children);
        assert!(!parent.folded);
        assert_eq!(parent.marker_start, 0);
        assert_eq!(parent.marker_end, 6);
        assert!(list_control_for_line(text, 13, &[]).is_none());
        let other = list_control_for_line(text, 23, &[]).unwrap();
        assert_eq!(other.checked, Some(true));
        assert!(list_control_for_line(text, 35, &[]).is_none());
        let folded = list_control_for_line(text, 0, &[0]).unwrap();
        assert!(folded.folded);

        let visible = visible_list_controls(text, &[0], &[0]);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].line_start, 23);
        let visible = visible_list_controls(text, &[], &[0]);
        assert_eq!(visible.len(), 2);
    }

    #[test]
    fn solid_guides_need_two_siblings_and_use_one_anchor_per_depth() {
        let text = "- a\n  - b\n  - c\n- d";
        let guides = indent_guides(text, &[]);
        // The two children share depth 2 and their anchors are the same
        // line-relative indent column.
        let solid: Vec<_> = guides.iter().filter(|g| !g.dashed).collect();
        assert_eq!(solid.len(), 2);
        assert!(solid.iter().all(|g| g.line == 1 || g.line == 2));
        assert_eq!(solid[0].anchor, 1, "first child anchor is its last indent");
        assert_eq!(solid[1].anchor, 1, "second child anchor is its last indent");
        assert_eq!(solid[0].anchor, solid[1].anchor);

        let lone = "- a\n  - only\n- b";
        assert!(indent_guides(lone, &[]).iter().all(|g| g.dashed));
    }

    #[test]
    fn nested_dashed_guides_use_the_parent_indent_column_on_every_line() {
        let text = "- a\n  - b\n    - c\n\n    - d\n  - e\n- f";
        let guides = indent_guides(text, &[]);
        // Parent `b` is at depth 2 (anchor 1) and its next sibling `e` comes
        // after `c`, the blank line, and `d`.
        let nested: Vec<_> = guides
            .iter()
            .filter(|g| g.dashed && g.anchor == 1)
            .map(|g| (g.line, g.anchor))
            .collect();
        assert_eq!(nested, vec![(2, 1), (3, 1), (4, 1)]);
        // The solid guide on `b` itself is at the same depth and anchor.
        let solid_b = guides
            .iter()
            .find(|g| !g.dashed && g.line == 1)
            .expect("b has a solid guide");
        assert_eq!(solid_b.anchor, 1);
        assert_eq!(nested[0].1, solid_b.anchor);
    }

    #[test]
    fn tab_indented_children_use_column_anchors() {
        // One tab counts as two columns, so depth 2 children anchor at column 1.
        let text = "- a\n\t- b\n\t- c\n- d";
        let guides = indent_guides(text, &[]);
        let solid: Vec<_> = guides
            .iter()
            .filter(|g| !g.dashed && (g.line == 1 || g.line == 2))
            .collect();
        assert_eq!(solid.len(), 2);
        assert!(solid.iter().all(|g| g.anchor == 1));

        // Mixed spaces and tabs at the same depth: the children's solid guides
        // and the dashed connection across their grandchild share the anchor.
        let mixed = "- a\n    - b\n\t\t\t- x\n\t\t- c";
        let guides = indent_guides(mixed, &[]);
        let solid_b = guides
            .iter()
            .find(|g| !g.dashed && g.line == 1)
            .expect("b has a solid guide");
        let solid_c = guides
            .iter()
            .find(|g| !g.dashed && g.line == 3)
            .expect("c has a solid guide");
        let dashed = guides
            .iter()
            .find(|g| g.dashed && g.line == 2)
            .expect("x carries the dashed guide");
        assert_eq!(solid_b.anchor, 3);
        assert_eq!(solid_c.anchor, 3);
        assert_eq!(dashed.anchor, 3);
    }

    #[test]
    fn list_controls_and_guides_ignore_code_table_and_embed_blocks() {
        let code = "- parent\n  ```\n  - fake\n  ```\n- after\n";
        let fake = code.find("- fake").unwrap();
        assert!(list_control_for_line(code, fake, &[]).is_none());
        assert!(
            visible_list_controls(code, &[], &[])
                .iter()
                .all(|control| control.line_start != fake)
        );
        let guides = indent_guides(code, &[]);
        assert!(guides.iter().all(|guide| !(1..=3).contains(&guide.line)));

        let embed = "- parent\n  ![[Page]]\n- after\n";
        let embed_line = embed.find("![[Page]]").unwrap();
        assert!(list_control_for_line(embed, embed_line, &[]).is_none());
        assert!(
            indent_guides(embed, &[])
                .iter()
                .all(|guide| guide.line != 1)
        );

        let table = "- parent\n  | x | y |\n  | - | - |\n  | 1 | 2 |\n- after\n";
        let table_line = table.find("| x |").unwrap();
        assert!(list_control_for_line(table, table_line, &[]).is_none());
        assert!(
            indent_guides(table, &[])
                .iter()
                .all(|guide| !(1..=3).contains(&guide.line))
        );
    }

    #[test]
    fn folds_never_cross_code_table_or_embed_blocks() {
        let code = "- a\n  ```\n  - inside\n  ```\n- b\n";
        assert_eq!(toggle_fold(code, &[], 0), Vec::<usize>::new());
        assert!(hidden_line_indices(code, &[0]).is_empty());
        assert!(retain_folds(code, &[0]).is_empty());

        let table = "- a\n  | x | y |\n  | - | - |\n  | 1 | 2 |\n- b\n";
        assert_eq!(toggle_fold(table, &[], 0), Vec::<usize>::new());
        assert!(hidden_line_indices(table, &[0]).is_empty());

        let embed = "- a\n  ![[Page]]\n- b\n";
        assert_eq!(toggle_fold(embed, &[], 0), Vec::<usize>::new());
        assert!(hidden_line_indices(embed, &[0]).is_empty());
    }

    #[test]
    fn dashed_guides_connect_a_parent_to_its_next_sibling_across_children() {
        let text = "- a\n  - b\n  - c\n- d";
        let guides = indent_guides(text, &[]);
        let dashed: Vec<_> = guides.iter().filter(|g| g.dashed).collect();
        assert_eq!(dashed.len(), 2);
        assert_eq_lines(&dashed, &[1, 2]);
        assert!(dashed.iter().all(|g| g.anchor == 0));

        let no_sibling = "- a\n  - b\n  - c";
        assert!(indent_guides(no_sibling, &[]).iter().all(|g| !g.dashed));
    }

    #[test]
    fn guides_with_owners_link_solid_and_dashed_guides_to_the_right_parent() {
        let text = "- a\n  - b\n    - c\n      - d\n      - e\n    - f\n  - g\n";
        let a = 0;
        let b = text.find("  - b").unwrap();
        let c = text.find("    - c").unwrap();
        let guides = indent_guides_with_owners(text, &[]);
        let at = |line: usize, anchor: usize, dashed: bool| {
            guides
                .iter()
                .find(|guide| {
                    guide.line == line && guide.anchor == anchor && guide.dashed == dashed
                })
                .map(|guide| (guide.owner_start, guide.foldable))
        };
        assert_eq!(at(1, 1, false), Some((a, true)));
        assert_eq!(at(2, 1, true), Some((b, true)));
        assert_eq!(at(3, 1, true), Some((b, true)));
        assert_eq!(at(3, 3, true), Some((c, true)));
        assert_eq!(at(3, 5, false), Some((c, true)));
    }

    #[test]
    fn guides_owned_by_a_block_crossing_parent_are_not_foldable() {
        let text =
            "- root\n  - parent\n    - child\n      ```\n      code\n      ```\n  - sibling\n";
        let root = 0;
        let parent = text.find("  - parent").unwrap();
        let guides = indent_guides_with_owners(text, &[]);
        let solid = guides
            .iter()
            .find(|guide| guide.line == 1 && guide.anchor == 1 && !guide.dashed)
            .expect("parent has a solid guide to root");
        assert_eq!(solid.owner_start, root);
        assert!(!solid.foldable);
        let dashed = guides
            .iter()
            .find(|guide| guide.line == 2 && guide.anchor == 1 && guide.dashed)
            .expect("the parent connection crosses the child line");
        assert_eq!(dashed.owner_start, parent);
        assert!(!dashed.foldable);
    }

    #[test]
    fn folded_hidden_item_count_counts_all_descendant_list_items_only() {
        let text = "- parent\n  - child\n    - grand\n\n  paragraph\n  - child2\n- sibling";
        assert_eq!(folded_hidden_item_count(text, 0), 3);
        let child = text.find("  - child").unwrap();
        assert_eq!(folded_hidden_item_count(text, child), 1);
        let sibling = text.find("- sibling").unwrap();
        assert_eq!(folded_hidden_item_count(text, sibling), 0);
        let paragraph = text.find("  paragraph").unwrap();
        assert_eq!(folded_hidden_item_count(text, paragraph), 0);
        let protected = "- parent\n  ```\n  code\n  ```\n- next";
        assert_eq!(folded_hidden_item_count(protected, 0), 0);
    }

    fn assert_eq_lines(guides: &[&IndentGuide], expected: &[usize]) {
        let lines: Vec<usize> = guides.iter().map(|g| g.line).collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn guides_skip_hidden_lines_and_folds_retain_children() {
        let text = "- a\n  - b\n  - c\n- d";
        let hidden = hidden_line_indices(text, &[0]);
        assert_eq!(hidden, vec![1, 2]);
        assert_eq!(list_guide_items(text, &[0]).len(), 2);
        let guides = indent_guides(text, &[0]);
        assert!(guides.iter().all(|g| g.line == 0 || g.line == 3));
    }

    #[test]
    fn reveal_folds_opens_only_folds_hiding_the_caret() {
        let text = "- a\n  - b\n  - c\n- d";
        let folds = vec![0];
        assert_eq!(reveal_folds(text, &folds, 6), Vec::<usize>::new());
        assert_eq!(reveal_folds(text, &folds, 0), vec![0]);
    }

    #[test]
    fn guide_offset_matches_the_android_reading_view() {
        assert_eq!(guide_offset_em(0), 0.0);
        assert_eq!(guide_offset_em(1), 1.0 / 3.0);
        assert_eq!(guide_offset_em(2), 2.0 / 3.0 + 0.28);
    }
    #[test]
    fn task_lines_inside_code_table_and_embeds_are_not_interactive() {
        let code = "- [ ] real\n```\n- [ ] fake\n```\n";
        assert!(task_item_at(code, 0).is_some());
        let fake = code.find("- [ ] fake").unwrap();
        assert!(task_item_at(code, fake).is_none());
        assert!(toggle_task_at(code, fake).is_none());
        assert!(toggle_task(code, fake).is_none());

        let table = "- [ ] real\n| a | b |\n| - | - |\n| - [ ] fake | x |\n";
        let fake = table.find("- [ ] fake").unwrap();
        assert!(task_item_at(table, fake).is_none());
        assert!(toggle_task_at(table, fake).is_none());

        let embed = "- [ ] real\n![[- [ ] fake]]\n";
        let fake = embed.find("- [ ] fake").unwrap();
        assert!(task_item_at(embed, fake).is_none());
        assert!(toggle_task_at(embed, fake).is_none());

        // A temporarily invalid canonical fence still protects its body.
        let invalid = "- [ ] real\n!```hledger||bad\n- [ ] fake\n```\n";
        let fake = invalid.find("- [ ] fake").unwrap();
        assert!(task_item_at(invalid, fake).is_none());
        assert!(toggle_task_at(invalid, fake).is_none());
    }
}
