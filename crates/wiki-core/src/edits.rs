//! Pure line editing shared by the editor toolbar and Enter/Backspace handling.
//!
//! Kotlin passes text plus UTF-16 selection; the FFI converts to bytes and back.
//! These functions own the list/quote/indent rules; the UI only rebuilds a
//! `TextFieldValue` from the returned text and selection.

use crate::outline_edit::{line_index_of, protected_block_lines};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub indent: String,
    pub marker: String,
    pub ordered: bool,
    pub number: Option<u32>,
    pub delimiter: char,
    pub content: String,
}

#[derive(Debug, Clone, Copy)]
struct Prefix {
    indent: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy)]
struct LineEdit {
    at: usize,
    remove: usize,
    insert: &'static str,
}

fn line_start(text: &str, offset: usize) -> usize {
    let at = offset.min(text.len());
    text[..at].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    let at = offset.min(text.len());
    text[at..].find('\n').map_or(text.len(), |index| at + index)
}

fn leading_whitespace(text: &str, start: usize) -> usize {
    text[start..]
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}

fn selection_start(text: &str, offset: usize) -> usize {
    offset.min(text.len())
}

fn last_line_offset(text: &str, start: usize, end: usize) -> usize {
    if end > start && text.as_bytes().get(end - 1) == Some(&b'\n') {
        end - 1
    } else {
        end
    }
}

fn selected_lines(text: &str, start: usize, end: usize) -> Vec<usize> {
    let first = line_start(text, start);
    let last = line_start(text, last_line_offset(text, start, end));
    let mut lines = Vec::new();
    let mut line = first;
    loop {
        lines.push(line);
        let line_end = line_end(text, line);
        if line_end >= last {
            break;
        }
        line = line_end + 1;
    }
    lines
}

fn list_prefix(line: &str) -> Option<Prefix> {
    let indent = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let rest = &line[indent..];
    let marker_len = if rest.starts_with(['-', '*', '+']) {
        1
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        let after_digits = rest.as_bytes().get(digits).copied()?;
        if !matches!(after_digits, b'.' | b')') {
            return None;
        }
        digits + 1
    };
    let after = rest.as_bytes().get(marker_len).copied()?;
    if !matches!(after, b' ' | b'\t') {
        return None;
    }
    Some(Prefix {
        indent,
        end: indent + marker_len + 1,
    })
}

fn quote_prefix(line: &str) -> Option<Prefix> {
    let indent = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let rest = &line[indent..];
    if !rest.starts_with('>') {
        return None;
    }
    let after = rest.as_bytes().get(1).copied();
    let end = indent + 1 + usize::from(matches!(after, Some(b' ' | b'\t')));
    Some(Prefix { indent, end })
}

fn apply_line_edits(text: &str, edits: &[LineEdit], start: usize, end: usize) -> Edit {
    if edits.is_empty() {
        return Edit {
            text: text.to_owned(),
            start,
            end,
        };
    }
    let mut ordered = edits.to_vec();
    ordered.sort_by_key(|edit| edit.at);
    let map = |offset: usize| {
        let mut shift: isize = 0;
        for edit in &ordered {
            if offset < edit.at {
                break;
            }
            if offset < edit.at + edit.remove {
                return (edit.at as isize + shift + edit.insert.len() as isize) as usize;
            }
            shift += edit.insert.len() as isize - edit.remove as isize;
        }
        (offset as isize + shift) as usize
    };
    let new_start = map(start);
    let new_end = map(end);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for edit in &ordered {
        out.push_str(&text[cursor..edit.at]);
        out.push_str(edit.insert);
        cursor = edit.at + edit.remove;
    }
    out.push_str(&text[cursor..]);
    Edit {
        text: out,
        start: new_start,
        end: new_end,
    }
}

/// Add or remove list markers on the selected lines. Blank lines get `- ` when
/// the whole selection is blank.
pub fn toggle_bullet(text: &str, start: usize, end: usize) -> Edit {
    let start = selection_start(text, start);
    let end = selection_start(text, end);
    let lines = selected_lines(text, start, end);
    let non_blank: Vec<usize> = lines
        .iter()
        .copied()
        .filter(|line| !text[*line..line_end(text, *line)].trim().is_empty())
        .collect();
    if non_blank.is_empty() {
        let edits: Vec<LineEdit> = lines
            .iter()
            .map(|line| LineEdit {
                at: *line,
                remove: 0,
                insert: "- ",
            })
            .collect();
        return apply_line_edits(text, &edits, start, end);
    }
    let all_bulleted = non_blank
        .iter()
        .all(|line| list_prefix(&text[*line..line_end(text, *line)]).is_some());
    let mut edits = Vec::new();
    for line in &lines {
        let line_text = &text[*line..line_end(text, *line)];
        let Some(prefix) = list_prefix(line_text) else {
            continue;
        };
        if all_bulleted {
            edits.push(LineEdit {
                at: line + prefix.indent,
                remove: prefix.end - prefix.indent,
                insert: "",
            });
        } else if &line_text[prefix.indent..prefix.indent + 1] != "-" {
            edits.push(LineEdit {
                at: line + prefix.indent,
                remove: prefix.end - prefix.indent,
                insert: "- ",
            });
        }
    }
    if !all_bulleted {
        for line in &lines {
            let line_text = &text[*line..line_end(text, *line)];
            if line_text.trim().is_empty() || list_prefix(line_text).is_some() {
                continue;
            }
            let indent = line_text
                .find(|ch: char| ch != ' ' && ch != '\t')
                .unwrap_or(line_text.len());
            edits.push(LineEdit {
                at: line + indent,
                remove: 0,
                insert: "- ",
            });
        }
    }
    apply_line_edits(text, &edits, start, end)
}

/// Add or remove `> ` on the selected lines, keeping indentation.
pub fn toggle_quote(text: &str, start: usize, end: usize) -> Edit {
    let start = selection_start(text, start);
    let end = selection_start(text, end);
    let lines = selected_lines(text, start, end);
    let non_blank: Vec<usize> = lines
        .iter()
        .copied()
        .filter(|line| !text[*line..line_end(text, *line)].trim().is_empty())
        .collect();
    if non_blank.is_empty() {
        let edits: Vec<LineEdit> = lines
            .iter()
            .map(|line| LineEdit {
                at: *line,
                remove: 0,
                insert: "> ",
            })
            .collect();
        return apply_line_edits(text, &edits, start, end);
    }
    let all_quoted = non_blank
        .iter()
        .all(|line| quote_prefix(&text[*line..line_end(text, *line)]).is_some());
    let mut edits = Vec::new();
    for line in &lines {
        let line_text = &text[*line..line_end(text, *line)];
        if line_text.trim().is_empty() {
            continue;
        }
        let prefix = quote_prefix(line_text);
        let indent = prefix.map_or_else(
            || {
                line_text
                    .find(|ch: char| ch != ' ' && ch != '\t')
                    .unwrap_or(line_text.len())
            },
            |prefix| prefix.indent,
        );
        if all_quoted {
            if let Some(prefix) = prefix {
                edits.push(LineEdit {
                    at: line + indent,
                    remove: prefix.end - indent,
                    insert: "",
                });
            }
        } else if prefix.is_some() {
            edits.push(LineEdit {
                at: line + indent,
                remove: prefix.unwrap().end - indent,
                insert: "> ",
            });
        } else {
            edits.push(LineEdit {
                at: line + indent,
                remove: 0,
                insert: "> ",
            });
        }
    }
    apply_line_edits(text, &edits, start, end)
}

fn map_outdent(offset: usize, line_start: usize, length: usize) -> usize {
    if offset >= line_start + length {
        offset - length
    } else if offset > line_start {
        line_start
    } else {
        offset
    }
}

/// Indent or outdent the selected lines and the following deeper lines.
pub fn indent_selection(text: &str, start: usize, end: usize, indent: bool, unit: &str) -> Edit {
    let start = selection_start(text, start);
    let end = selection_start(text, end);
    let first_line = line_start(text, start);
    let base_indent = leading_whitespace(text, first_line);
    let last_selected_start = line_start(text, last_line_offset(text, start, end));
    let mut block_end = line_end(text, last_selected_start);
    let mut scan = block_end;
    while scan < text.len() {
        let next_start = scan + 1;
        let next_end = line_end(text, next_start);
        if next_start > text.len()
            || text[next_start..next_end].trim().is_empty()
            || leading_whitespace(text, next_start) <= base_indent
        {
            break;
        }
        block_end = next_end;
        scan = next_end;
    }
    let mut affected = Vec::new();
    let mut line = first_line;
    loop {
        affected.push(line);
        let line_end = line_end(text, line);
        if line_end >= block_end {
            break;
        }
        line = line_end + 1;
    }
    // Never indent or outdent lines inside a protected code, table or embed
    // block. A subtree that contains one is left untouched as a whole so the
    // operation cannot leave the block half-indented or split from its parent.
    let protected = protected_block_lines(text);
    if affected
        .iter()
        .any(|line| protected.contains(&line_index_of(text, *line)))
    {
        return Edit {
            text: text.to_owned(),
            start,
            end,
        };
    }
    let mut new_start = start;
    let mut new_end = end;
    let mut out = String::with_capacity(text.len());
    let mut position = 0;
    for line_start in affected {
        let line_end = line_end(text, line_start);
        out.push_str(&text[position..line_start]);
        let line = &text[line_start..line_end];
        if indent {
            if start >= line_start {
                new_start += unit.len();
            }
            if end >= line_start {
                new_end += unit.len();
            }
            out.push_str(unit);
            out.push_str(line);
        } else if let Some(rest) = line.strip_prefix(unit) {
            out.push_str(rest);
            if start >= line_start {
                new_start = map_outdent(new_start, line_start, unit.len());
            }
            if end >= line_start {
                new_end = map_outdent(new_end, line_start, unit.len());
            }
        } else {
            out.push_str(line);
        }
        position = line_end;
    }
    out.push_str(&text[position..]);
    Edit {
        text: out,
        start: new_start,
        end: new_end,
    }
}

/// Backspace at the start of a list line: outdent one level or drop the marker.
pub fn backspace_outdent(text: &str, cursor: usize, unit: &str) -> Option<Edit> {
    let cursor = cursor.min(text.len());
    let line_start = line_start(text, cursor);
    if cursor != line_start {
        return None;
    }
    let line_end = line_end(text, line_start);
    let line = &text[line_start..line_end];
    let item = parse_list_item(line)?;
    let replacement = if item.indent.len() >= unit.len() {
        line[unit.len()..].to_owned()
    } else {
        let marker_end = item.indent.len() + item.marker.len();
        let after = if line.as_bytes().get(marker_end) == Some(&b' ') {
            marker_end + 1
        } else {
            marker_end
        };
        line[..item.indent.len()].to_owned() + &line[after..]
    };
    let new_text = text[..line_start].to_owned() + &replacement + &text[line_end..];
    Some(Edit {
        text: new_text,
        start: line_start,
        end: line_start,
    })
}

/// Parse one list line; `None` when the line is not a list item.
pub fn parse_list_item(line: &str) -> Option<ListItem> {
    let indent = leading_whitespace(line, 0);
    let rest = &line[indent..];
    let (marker_len, ordered, number, delimiter) = if rest.starts_with(['-', '*', '+']) {
        (1, false, None, ' ')
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        let delimiter = *rest.as_bytes().get(digits)? as char;
        if !matches!(delimiter, '.' | ')') {
            return None;
        }
        (digits + 1, true, rest[..digits].parse().ok(), delimiter)
    };
    if !matches!(rest.as_bytes().get(marker_len), Some(b' ' | b'\t')) {
        return None;
    }
    Some(ListItem {
        indent: line[..indent].to_owned(),
        marker: rest[..marker_len].to_owned(),
        ordered,
        number,
        delimiter,
        content: rest[marker_len + 1..].to_owned(),
    })
}

/// Enter inside a list item. `old` must be `new` without the inserted newline.
pub fn continue_list(
    old: &str,
    new_text: &str,
    caret: usize,
    composing: bool,
    unit: &str,
) -> Option<Edit> {
    if composing || caret == 0 || caret > new_text.len() {
        return None;
    }
    if new_text.as_bytes().get(caret - 1) != Some(&b'\n') {
        return None;
    }
    let break_at = caret - 1;
    let without_break = new_text[..break_at].to_owned() + &new_text[caret..];
    if old != without_break {
        return None;
    }
    let line_start = old[..break_at].rfind('\n').map_or(0, |index| index + 1);
    let line = &old[line_start..break_at];
    let item = parse_list_item(line)?;
    if item.content.trim().is_empty() {
        if item.indent.is_empty() {
            let text = old[..line_start].to_owned() + &old[break_at..];
            return Some(Edit {
                text,
                start: line_start,
                end: line_start,
            });
        }
        let reduced = item.indent.strip_suffix(unit).unwrap_or(&item.indent);
        let replacement = format!("{reduced}{} ", item.marker);
        let text = old[..line_start].to_owned() + &replacement + &old[break_at..];
        let caret = line_start + reduced.len() + item.marker.len() + 1;
        return Some(Edit {
            text,
            start: caret,
            end: caret,
        });
    }
    let next = if item.ordered {
        format!("{}{} ", item.number.unwrap_or(1) + 1, item.delimiter)
    } else {
        format!("{} ", item.marker)
    };
    let insertion = format!("{}{next}", item.indent);
    let text = new_text[..caret].to_owned() + &insertion + &new_text[caret..];
    let caret = caret + insertion.len();
    Some(Edit {
        text,
        start: caret,
        end: caret,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullets_toggle_and_normalize() {
        let added = toggle_bullet("hello", 5, 5);
        assert_eq!((added.text.as_str(), added.start), ("- hello", 7));
        let removed = toggle_bullet("- hello", 7, 7);
        assert_eq!((removed.text.as_str(), removed.start), ("hello", 5));
        assert_eq!(toggle_bullet("1. a", 4, 4).text, "a");
        assert_eq!(toggle_bullet("- a\nb\n\nc", 0, 10).text, "- a\n- b\n\n- c");
    }

    #[test]
    fn quotes_keep_indent_and_normalize() {
        assert_eq!(toggle_quote("a\nb", 0, 3).text, "> a\n> b");
        assert_eq!(toggle_quote("  > a\n  b", 0, 9).text, "  > a\n  > b");
        assert_eq!(toggle_quote("", 0, 0).text, "> ");
    }

    #[test]
    fn indent_moves_descendants() {
        let edit = indent_selection("  - a\n    - b\n- c", 4, 4, true, "  ");
        assert_eq!(edit.text, "    - a\n      - b\n- c");
        assert_eq!(edit.start, 6);
    }

    #[test]
    fn indent_never_touches_protected_blocks() {
        let text = "- parent\n  ```\n  let x = 1;\n  ```\n- next";
        let edit = indent_selection(text, 2, 2, true, "  ");
        assert_eq!(edit.text, text);
        assert_eq!((edit.start, edit.end), (2, 2));

        let fenced = "```\n- fake\n```\n- real";
        let fake = fenced.find("- fake").unwrap() + 2;
        assert_eq!(
            indent_selection(fenced, fake, fake, true, "  ").text,
            fenced
        );

        // The block is a sibling, not a descendant, so the list above it
        // still indents normally.
        let sibling = "- a\n  - b\n```\n- fake\n```\n- c";
        let edit = indent_selection(sibling, 2, 2, true, "  ");
        assert_eq!(edit.text, "  - a\n    - b\n```\n- fake\n```\n- c");
    }

    #[test]
    fn backspace_outdents_or_removes_marker() {
        assert_eq!(backspace_outdent("    - a", 0, "  ").unwrap().text, "  - a");
        assert_eq!(backspace_outdent("- a", 0, "  ").unwrap().text, "a");
        assert!(backspace_outdent("  - a", 3, "  ").is_none());
    }

    #[test]
    fn enter_continues_and_increments() {
        let edit = continue_list("- a", "- a\n", 4, false, "  ").unwrap();
        assert_eq!((edit.text.as_str(), edit.start), ("- a\n- ", 6));
        let edit = continue_list("1. a", "1. a\n", 5, false, "  ").unwrap();
        assert_eq!(edit.text, "1. a\n2. ");
    }
}
