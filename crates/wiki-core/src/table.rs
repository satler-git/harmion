//! Table cell rewriting and canonical table rendering.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

/// Keep one cell on one line and escape a pipe that is not already escaped.
pub fn escape_table_cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                out.push_str("\\|");
                chars.next();
            }
            '|' => out.push_str("\\|"),
            '\r' => {}
            '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// For display only: a cell keeps `\|` in the source, but shows the pipe.
pub fn unescape_table_cell(text: &str) -> String {
    text.replace("\\|", "|")
}

/// Replace only the edited cell spans; pipes, padding and the delimiter row stay.
pub fn replace_table_cells(
    body: &str,
    spans: &[(usize, usize)],
    edited: &[Vec<String>],
) -> Option<String> {
    let cells: Vec<(usize, usize)> = spans.to_vec();
    let flat: Vec<&String> = edited.iter().flatten().collect();
    if flat.len() != cells.len() {
        return None;
    }
    let mut replacements = Vec::with_capacity(cells.len());
    for ((start, end), cell) in cells.iter().zip(flat) {
        let escaped = escape_table_cell(cell);
        let replacement = if escaped.ends_with('\\')
            && *end < body.len()
            && body.as_bytes().get(*end) == Some(&b'|')
        {
            format!("{escaped} ")
        } else {
            escaped
        };
        replacements.push((*start, *end, replacement));
    }
    replacements.sort_by_key(|replacement| std::cmp::Reverse(replacement.0));
    let mut out = body.to_owned();
    for (start, end, text) in replacements {
        if start > end || end > out.len() {
            return None;
        }
        out.replace_range(start..end, &text);
    }
    Some(out)
}

/// Canonical table text for a structural edit (rows, columns or alignment).
pub fn render_table(rows: &[Vec<String>], align: &[TableAlignment]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut out = String::new();
    for (row_index, row) in rows.iter().enumerate() {
        out.push_str("| ");
        for column in 0..columns {
            if column > 0 {
                out.push_str(" | ");
            }
            out.push_str(&escape_table_cell(
                row.get(column).map_or("", String::as_str),
            ));
        }
        out.push_str(" |");
        if row_index == 0 {
            out.push('\n');
            out.push_str("| ");
            for column in 0..columns {
                if column > 0 {
                    out.push_str(" | ");
                }
                out.push_str(
                    match align.get(column).copied().unwrap_or(TableAlignment::None) {
                        TableAlignment::None => "---",
                        TableAlignment::Left => ":---",
                        TableAlignment::Center => ":---:",
                        TableAlignment::Right => "---:",
                    },
                );
            }
            out.push_str(" |");
        }
        if row_index + 1 < rows.len() {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_pipes_and_newlines() {
        assert_eq!(escape_table_cell("a|b\nc"), "a\\|b c");
        assert_eq!(escape_table_cell("a\\|b"), "a\\|b");
    }

    #[test]
    fn replaces_only_the_cell_spans() {
        let body = "|a|b|";
        let spans = [(1, 2), (3, 4)];
        let edited = vec![vec!["A".to_owned(), "B".to_owned()]];
        let out = replace_table_cells(body, &spans, &edited).unwrap();
        assert_eq!(out, "|A|B|");
    }

    #[test]
    fn renders_a_canonical_table() {
        let rows = vec![vec!["a".to_owned()], vec!["b".to_owned()]];
        assert_eq!(
            render_table(&rows, &[TableAlignment::Left]),
            "| a |\n| :--- |\n| b |"
        );
    }
}

/// A line that opens or closes a fenced code block.
pub fn is_fence_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

/// The body of a fenced block, without its opening and closing fence lines.
pub fn code_fence_body(text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.first().is_some_and(|line| is_fence_line(line)) {
        lines.remove(0);
    }
    if let Some(last) = lines.iter().rposition(|line| !line.trim().is_empty())
        && is_fence_line(lines[last])
    {
        lines.truncate(last);
    }
    lines.join("\n").trim_end_matches('\n').to_owned()
}

#[cfg(test)]
mod fence_tests {
    use super::*;

    #[test]
    fn extracts_the_body_without_fences() {
        assert_eq!(code_fence_body("```rust\nx\n```"), "x");
        assert!(is_fence_line("  ~~~"));
        assert!(!is_fence_line("x"));
    }
}
