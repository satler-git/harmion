//! Cursor helpers that are text rules rather than UI: link completion context,
//! wrapping a selection, headings and code fences.

use crate::Edit;

/// Clamp a byte offset to a character boundary. FFI callers convert UTF-16
/// positions, so an offset can land inside a multi-byte character; a raw slice
/// would panic (CF-6).
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCompletion {
    pub start: usize,
    pub query: String,
}

/// The open `[[` before the cursor, with no `]]` or newline in between.
pub fn link_completion(text: &str, cursor: usize) -> Option<LinkCompletion> {
    if cursor == 0 || cursor > text.len() {
        return None;
    }
    let cursor = boundary(text, cursor);
    let start = text[..cursor].rfind("[[")?;
    let between = &text[start + 2..cursor];
    if between.contains("]]") || between.contains('\n') {
        return None;
    }
    Some(LinkCompletion {
        start,
        query: between.to_owned(),
    })
}

/// Replace `[[query` with `[[title]]`; do not duplicate a following `]]`.
pub fn apply_link_completion(text: &str, start: usize, query: &str, title: &str) -> Edit {
    let start = boundary(text, start);
    let after_at = boundary(
        text,
        start
            .saturating_add(2)
            .saturating_add(query.len())
            .min(text.len()),
    );
    let before = &text[..start];
    let mut after = &text[after_at..];
    if let Some(rest) = after.strip_prefix("]]") {
        after = rest;
    }
    let new_text = format!("{before}[[{title}]]{after}");
    let cursor = before.len() + 2 + title.len() + 2;
    Edit {
        text: new_text,
        start: cursor,
        end: cursor,
    }
}

/// Wrap the selection, or insert the pair at the cursor and keep it selected.
pub fn wrap_selection(text: &str, start: usize, end: usize, prefix: &str, suffix: &str) -> Edit {
    let start = boundary(text, start);
    let end = boundary(text, end).max(start);
    let selected = &text[start..end];
    let new_text = format!(
        "{}{prefix}{selected}{suffix}{}",
        &text[..start],
        &text[end..]
    );
    let inner = start + prefix.len();
    let selection_end = if selected.is_empty() {
        inner
    } else {
        inner + selected.len()
    };
    Edit {
        text: new_text,
        start: inner,
        end: selection_end,
    }
}

/// Toggle a `# ` heading marker on the cursor's line.
pub fn toggle_heading_line(text: &str, cursor: usize) -> Edit {
    let cursor = cursor.min(text.len());
    let start = text[..cursor].rfind('\n').map_or(0, |index| index + 1);
    let line = &text[start..];
    if let Some(rest) = line.strip_prefix("# ") {
        let new_text = format!("{}{rest}", &text[..start]);
        let cursor = cursor.saturating_sub(2).max(start);
        Edit {
            text: new_text,
            start: cursor,
            end: cursor,
        }
    } else {
        let new_text = format!("{}# {line}", &text[..start]);
        let cursor = cursor + 2;
        Edit {
            text: new_text,
            start: cursor,
            end: cursor,
        }
    }
}

/// Wrap the cursor line or selected lines in an empty fenced code block.
pub fn wrap_code_block(text: &str, start: usize, end: usize) -> Edit {
    let start = text[..start.min(text.len())]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = text[end.min(text.len())..]
        .find('\n')
        .map_or(text.len(), |index| end.min(text.len()) + index);
    let selected = &text[start..end];
    let body = selected.trim_end_matches('\n');
    let block = if body.trim().is_empty() {
        "```\n\n```"
    } else {
        "```\n"
    };
    let new_text = if body.trim().is_empty() {
        format!("{}{block}{}", &text[..start], &text[end..])
    } else {
        format!("{}{block}{body}\n```{}", &text[..start], &text[end..])
    };
    let cursor = if body.trim().is_empty() {
        start + 4
    } else {
        // Inside the block, before the newline that closes the fence.
        start + block.len() + body.len()
    };
    Edit {
        text: new_text,
        start: cursor,
        end: cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_open_link_and_applies_it() {
        let text = "see [[Ti";
        let completion = link_completion(text, text.len()).unwrap();
        assert_eq!(completion.start, 4);
        assert_eq!(completion.query, "Ti");
        let edit = apply_link_completion(text, completion.start, &completion.query, "Title");
        assert_eq!(edit.text, "see [[Title]]");
        assert_eq!(edit.start, 13);
    }

    #[test]
    fn wraps_and_keeps_the_selection() {
        let edit = wrap_selection("abc", 1, 2, "**", "**");
        assert_eq!(edit.text, "a**b**c");
        assert_eq!((edit.start, edit.end), (3, 4));
    }

    #[test]
    fn non_boundary_offsets_do_not_panic() {
        // Offsets from the FFI can land inside a multi-byte character (CF-6).
        let text = "aé";
        let edit = apply_link_completion(text, 1, "", "T");
        assert!(edit.text.contains("[[T]]"), "{}", edit.text);
        let edit = wrap_selection("aé", 1, 2, "**", "**");
        assert!(!edit.text.is_empty());
        assert!(link_completion("aé", 2).is_none());
    }

    #[test]
    fn toggles_a_heading() {
        assert_eq!(toggle_heading_line("a", 1).text, "# a");
        assert_eq!(toggle_heading_line("# a", 3).text, "a");
    }

    #[test]
    fn wraps_a_blank_line_with_the_caret_inside() {
        let edit = wrap_code_block("", 0, 0);
        assert_eq!(edit.text, "```\n\n```");
        assert_eq!(edit.start, 4);
    }

    #[test]
    fn wraps_a_selection_with_the_caret_before_the_closing_fence() {
        let edit = wrap_code_block("line", 0, 4);
        assert_eq!(edit.text, "```\nline\n```");
        assert_eq!(edit.start, 8);
    }
}
