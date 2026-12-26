//! Structural Markdown table editing shared by the editors.
//!
//! A structural edit parses the table, changes rows, columns or one cell and
//! renders the canonical form (`| a | b |`, LF, no indentation). A final
//! newline is kept when the input block had one.
//! 0-based row indices include the header at row 0; data rows start at row 1.

use crate::table::{TableAlignment, unescape_table_cell};

/// Parsed rows (header first) and delimiter-row alignments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableData {
    pub rows: Vec<Vec<String>>,
    pub align: Vec<TableAlignment>,
}

impl TableData {
    /// The number of columns in the table.
    pub fn column_count(&self) -> usize {
        self.rows
            .iter()
            .map(Vec::len)
            .chain(std::iter::once(self.align.len()))
            .max()
            .unwrap_or(0)
            .max(1)
    }

    /// Render the table in canonical form.
    pub fn to_markdown(&self) -> String {
        render_table_with_links(&self.rows, &self.align)
    }

    /// Max content display width for each column.
    pub fn column_display_widths(&self) -> Vec<usize> {
        table_column_display_widths(&self.rows)
    }

    /// Content-based width ratios for each column, summing to 1.
    pub fn column_width_ratios(&self) -> Vec<f64> {
        table_column_width_ratios(&self.rows)
    }
}

/// A 0-based cell position. Row 0 is the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableCellPos {
    pub row: usize,
    pub col: usize,
}

/// Which side of a row or column to insert on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowPosition {
    Above,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnPosition {
    Left,
    Right,
}

/// One structural table operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableOperation {
    InsertRowAbove,
    InsertRowBelow,
    DeleteRow,
    InsertColumnLeft,
    InsertColumnRight,
    DeleteColumn,
    SetCell(String),
}

/// The rewritten table and the cell that should take focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableEditResult {
    pub text: String,
    pub focus: TableCellPos,
}

/// Parse a Markdown table block into rows and alignments.
///
/// Returns `None` when the block is not a table (missing header/delimiter or
/// an empty line inside the block).
pub fn parse_markdown_table(block: &str) -> Option<TableData> {
    let lines: Vec<&str> = block
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let lines = &lines[..end];
    if lines.len() < 2 || lines.iter().any(|line| line.trim().is_empty()) {
        return None;
    }
    let delimiter = parse_row_cells(lines[1]);
    if delimiter.is_empty() {
        return None;
    }
    let align: Vec<TableAlignment> = delimiter
        .iter()
        .map(|cell| parse_alignment(cell))
        .collect::<Option<Vec<_>>>()?;

    let mut rows = Vec::with_capacity(lines.len() - 1);
    rows.push(parse_row_cells(lines[0]));
    for line in &lines[2..] {
        rows.push(parse_row_cells(line));
    }
    let columns = rows
        .iter()
        .map(Vec::len)
        .chain(std::iter::once(align.len()))
        .max()
        .unwrap_or(0)
        .max(1);
    for row in &mut rows {
        row.resize(columns, String::new());
    }
    let mut align = align;
    align.resize(columns, TableAlignment::None);
    Some(TableData { rows, align })
}

/// Parse one table line, keeping escaped pipes and `[[target|label]]` pipes.
fn parse_row_cells(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'|') {
            i += 2;
            continue;
        }
        if bytes[i] == b'['
            && bytes.get(i + 1) == Some(&b'[')
            && let Some(end) = line[i + 2..].find("]]")
        {
            i += 2 + end + 2;
            continue;
        }
        if bytes[i] == b'|' {
            spans.push((start, i));
            start = i + 1;
        }
        i += 1;
    }
    spans.push((start, bytes.len()));

    if spans
        .first()
        .is_some_and(|(from, to)| line[*from..*to].trim().is_empty())
        && line.trim_start().starts_with('|')
    {
        spans.remove(0);
    }
    if spans
        .last()
        .is_some_and(|(from, to)| line[*from..*to].trim().is_empty())
        && line.trim_end().ends_with('|')
    {
        spans.pop();
    }
    spans
        .into_iter()
        .map(|(from, to)| line[from..to].trim().to_owned())
        .collect()
}

fn parse_alignment(cell: &str) -> Option<TableAlignment> {
    let mut inner = cell.trim();
    let left = inner.starts_with(':');
    if left {
        inner = &inner[1..];
    }
    let right = inner.ends_with(':');
    if right {
        inner = &inner[..inner.len() - 1];
    }
    if inner.is_empty() || !inner.bytes().all(|byte| byte == b'-') {
        return None;
    }
    Some(match (left, right) {
        (true, true) => TableAlignment::Center,
        (true, false) => TableAlignment::Left,
        (false, true) => TableAlignment::Right,
        (false, false) => TableAlignment::None,
    })
}

/// Apply one structural operation to a table block.
///
/// Row 0 is the header and cannot be deleted or have a row inserted above it.
/// Deleting may remove the last data row, leaving a header-only table; a table
/// always keeps at least one column. Returns `None` when the input is not a
/// table, the cell is out of range, or the operation would break those bounds.
pub fn edit_table(
    block: &str,
    cell: TableCellPos,
    operation: &TableOperation,
) -> Option<TableEditResult> {
    let trailing_newline = block.ends_with('\n');
    let mut table = parse_markdown_table(block)?;
    let columns = table.column_count();
    if cell.row >= table.rows.len() || cell.col >= columns {
        return None;
    }
    let focus = match operation {
        TableOperation::InsertRowAbove => {
            if cell.row == 0 {
                return None;
            }
            table.rows.insert(cell.row, vec![String::new(); columns]);
            TableCellPos {
                row: cell.row,
                col: cell.col,
            }
        }
        TableOperation::InsertRowBelow => {
            table
                .rows
                .insert(cell.row + 1, vec![String::new(); columns]);
            TableCellPos {
                row: cell.row + 1,
                col: cell.col,
            }
        }
        TableOperation::DeleteRow => {
            if cell.row == 0 {
                return None;
            }
            table.rows.remove(cell.row);
            let row = if cell.row < table.rows.len() {
                cell.row
            } else {
                table.rows.len() - 1
            };
            TableCellPos { row, col: cell.col }
        }
        TableOperation::InsertColumnLeft => {
            for row in &mut table.rows {
                row.insert(cell.col, String::new());
            }
            table.align.insert(cell.col, TableAlignment::None);
            cell
        }
        TableOperation::InsertColumnRight => {
            let at = cell.col + 1;
            for row in &mut table.rows {
                row.insert(at, String::new());
            }
            table.align.insert(at, TableAlignment::None);
            TableCellPos {
                row: cell.row,
                col: at,
            }
        }
        TableOperation::DeleteColumn => {
            if columns <= 1 {
                return None;
            }
            for row in &mut table.rows {
                row.remove(cell.col);
            }
            if cell.col < table.align.len() {
                table.align.remove(cell.col);
            }
            let col = if cell.col + 1 < columns {
                cell.col
            } else {
                cell.col - 1
            };
            TableCellPos { row: cell.row, col }
        }
        TableOperation::SetCell(text) => {
            table.rows[cell.row][cell.col] = escape_table_cell_with_links(text.trim());
            cell
        }
    };
    let mut text = table.to_markdown();
    if trailing_newline {
        text.push('\n');
    }
    Some(TableEditResult { text, focus })
}

pub fn insert_table_row(
    block: &str,
    cell: TableCellPos,
    position: RowPosition,
) -> Option<TableEditResult> {
    let operation = match position {
        RowPosition::Above => TableOperation::InsertRowAbove,
        RowPosition::Below => TableOperation::InsertRowBelow,
    };
    edit_table(block, cell, &operation)
}

pub fn delete_table_row(block: &str, cell: TableCellPos) -> Option<TableEditResult> {
    edit_table(block, cell, &TableOperation::DeleteRow)
}

pub fn insert_table_column(
    block: &str,
    cell: TableCellPos,
    position: ColumnPosition,
) -> Option<TableEditResult> {
    let operation = match position {
        ColumnPosition::Left => TableOperation::InsertColumnLeft,
        ColumnPosition::Right => TableOperation::InsertColumnRight,
    };
    edit_table(block, cell, &operation)
}

pub fn delete_table_column(block: &str, cell: TableCellPos) -> Option<TableEditResult> {
    edit_table(block, cell, &TableOperation::DeleteColumn)
}

pub fn update_table_cell(block: &str, cell: TableCellPos, text: &str) -> Option<TableEditResult> {
    edit_table(block, cell, &TableOperation::SetCell(text.to_owned()))
}

/// Escape pipes that separate cells, but keep the pipe inside a complete
/// `[[target|label]]` / `![[target|label]]` link so the link keeps its meaning.
/// Newlines are sanitized to spaces just like [`crate::escape_table_cell`].
fn escape_table_cell_with_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with("[[")
            && let Some(close) = rest[2..].find("]]")
        {
            let end = 2 + close + 2;
            for ch in rest[..end].chars() {
                match ch {
                    '\r' => {}
                    '\n' => out.push(' '),
                    other => out.push(other),
                }
            }
            i += end;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        match ch {
            '\\' if rest.starts_with("\\|") => {
                out.push_str("\\|");
                i += 2;
            }
            '|' => {
                out.push_str("\\|");
                i += 1;
            }
            '\r' => i += 1,
            '\n' => {
                out.push(' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += other.len_utf8();
            }
        }
    }
    out
}

fn render_table_with_links(rows: &[Vec<String>], align: &[TableAlignment]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut out = String::new();
    for (row_index, row) in rows.iter().enumerate() {
        out.push_str("| ");
        for column in 0..columns {
            if column > 0 {
                out.push_str(" | ");
            }
            out.push_str(&escape_table_cell_with_links(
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

/// Approximate display columns of `text`: wide CJK and emoji count as two,
/// combining marks and zero-width characters as zero.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_display_width).sum()
}

fn char_display_width(ch: char) -> usize {
    let code = ch as u32;
    if ch.is_control() || is_zero_width(code) {
        return 0;
    }
    if is_wide(code) { 2 } else { 1 }
}

fn is_zero_width(code: u32) -> bool {
    matches!(
        code,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x07A6..=0x07B0
            | 0x07EB..=0x07F3
            | 0x0816..=0x0819
            | 0x081B..=0x0823
            | 0x0825..=0x0827
            | 0x0829..=0x082D
            | 0x0859..=0x085B
            | 0x08D3..=0x08E1
            | 0x08E3..=0x0902
            | 0x093A
            | 0x093C
            | 0x0941..=0x0948
            | 0x094D
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981
            | 0x09BC
            | 0x09C1..=0x09C4
            | 0x09CD
            | 0x09E2..=0x09E3
            | 0x0A01..=0x0A02
            | 0x0A3C
            | 0x0A41..=0x0A42
            | 0x0A47..=0x0A48
            | 0x0A4B..=0x0A4D
            | 0x0A51
            | 0x0A70..=0x0A71
            | 0x0A75
            | 0x0A81..=0x0A82
            | 0x0ABC
            | 0x0AC1..=0x0AC5
            | 0x0AC7..=0x0AC8
            | 0x0ACD
            | 0x0AE2..=0x0AE3
            | 0x0B01
            | 0x0B3C
            | 0x0B3F
            | 0x0B41..=0x0B44
            | 0x0B4D
            | 0x0B56
            | 0x0B62..=0x0B63
            | 0x0B82
            | 0x0BC0
            | 0x0BCD
            | 0x0C00
            | 0x0C3E..=0x0C40
            | 0x0C46..=0x0C48
            | 0x0C4A..=0x0C4D
            | 0x0C55..=0x0C56
            | 0x0C62..=0x0C63
            | 0x0C81
            | 0x0CBC
            | 0x0CBF
            | 0x0CC6
            | 0x0CCC..=0x0CCD
            | 0x0CE2..=0x0CE3
            | 0x0D00..=0x0D01
            | 0x0D3B..=0x0D3C
            | 0x0D41..=0x0D44
            | 0x0D4D
            | 0x0D62..=0x0D63
            | 0x0DCA
            | 0x0DD2..=0x0DD4
            | 0x0DD6
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB4..=0x0EBC
            | 0x0EC8..=0x0ECD
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F71..=0x0F7E
            | 0x0F80..=0x0F84
            | 0x0F86..=0x0F87
            | 0x0F8D..=0x0F97
            | 0x0F99..=0x0FBC
            | 0x0FC6
            | 0x102D..=0x1030
            | 0x1032..=0x1037
            | 0x1039..=0x103A
            | 0x103D..=0x103E
            | 0x1058..=0x1059
            | 0x105E..=0x1060
            | 0x1071..=0x1074
            | 0x1082
            | 0x1085..=0x1086
            | 0x108D
            | 0x109D
            | 0x135D..=0x135F
            | 0x1712..=0x1714
            | 0x1732..=0x1734
            | 0x1752..=0x1753
            | 0x1772..=0x1773
            | 0x17B4..=0x17B5
            | 0x17B7..=0x17BD
            | 0x17C6
            | 0x17C9..=0x17D3
            | 0x17DD
            | 0x180B..=0x180D
            | 0x1885..=0x1886
            | 0x18A9
            | 0x1920..=0x1922
            | 0x1927..=0x1928
            | 0x1932
            | 0x1939..=0x193B
            | 0x1A17..=0x1A18
            | 0x1A1B
            | 0x1A56
            | 0x1A58..=0x1A5E
            | 0x1A60
            | 0x1A62
            | 0x1A65..=0x1A6C
            | 0x1A73..=0x1A7C
            | 0x1A7F
            | 0x1AB0..=0x1AFF
            | 0x1B00..=0x1B03
            | 0x1B34
            | 0x1B36..=0x1B3A
            | 0x1B3C
            | 0x1B42
            | 0x1B6B..=0x1B73
            | 0x1B80..=0x1B81
            | 0x1BA2..=0x1BA5
            | 0x1BA8..=0x1BA9
            | 0x1BAB..=0x1BAD
            | 0x1BE6
            | 0x1BE8..=0x1BE9
            | 0x1BED
            | 0x1BEF..=0x1BF1
            | 0x1C2C..=0x1C33
            | 0x1C36..=0x1C37
            | 0x1CD0..=0x1CD2
            | 0x1CD4..=0x1CE0
            | 0x1CE2..=0x1CE8
            | 0x1CED
            | 0x1CF4
            | 0x1CF8..=0x1CF9
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0x20D0..=0x20FF
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
            | 0xE0100..=0xE01EF
    )
}

fn is_wide(code: u32) -> bool {
    matches!(
        code,
        0x1100..=0x115F
            | 0x231A..=0x231B
            | 0x2329..=0x232A
            | 0x23E9..=0x23EC
            | 0x23F0
            | 0x23F3
            | 0x25FD..=0x25FE
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267F
            | 0x2693
            | 0x26A1
            | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE
            | 0x26C4..=0x26C5
            | 0x26CE
            | 0x26D4
            | 0x26EA
            | 0x26F2..=0x26F3
            | 0x26F5
            | 0x26FA
            | 0x26FD
            | 0x2705
            | 0x270A..=0x270B
            | 0x2728
            | 0x274C
            | 0x274E
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27B0
            | 0x27BF
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x16FE0..=0x16FE4
            | 0x16FF0..=0x16FF1
            | 0x17000..=0x187F7
            | 0x18800..=0x18CD5
            | 0x18D00..=0x18D08
            | 0x1B000..=0x1B2FB
            | 0x1F004
            | 0x1F0CF
            | 0x1F18E
            | 0x1F191..=0x1F19A
            | 0x1F200..=0x1F251
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

/// Max display width of each column's cells, using [`display_width`].
pub fn table_column_display_widths(rows: &[Vec<String>]) -> Vec<usize> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            let width = display_width(&unescape_table_cell(cell));
            widths[index] = widths[index].max(width);
        }
    }
    widths
}

/// Suggested width ratios from cell contents. Empty columns still get a small
/// nonzero share so a width policy never hides them.
pub fn table_column_width_ratios(rows: &[Vec<String>]) -> Vec<f64> {
    let widths = table_column_display_widths(rows);
    if widths.is_empty() {
        return Vec::new();
    }
    let weights: Vec<usize> = widths.into_iter().map(|width| width.max(1)).collect();
    let total: usize = weights.iter().sum();
    weights
        .into_iter()
        .map(|weight| weight as f64 / total as f64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "| 項目 | 値 |\n| :--- | ---: |\n| りんご | 100 |\n| みかん | 200 |";

    fn focus(result: &TableEditResult) -> (usize, usize) {
        (result.focus.row, result.focus.col)
    }

    #[test]
    fn parses_rows_alignments_and_link_pipes() {
        let table =
            parse_markdown_table("| [[id:abc|label]] | x\\|y |\n| :---: | --- |\n| a | b |")
                .unwrap();
        assert_eq!(table.rows.len(), 2);
        assert_eq!(
            table,
            TableData {
                rows: vec![
                    vec!["[[id:abc|label]]".to_owned(), "x\\|y".to_owned()],
                    vec!["a".to_owned(), "b".to_owned()],
                ],
                align: vec![TableAlignment::Center, TableAlignment::None],
            }
        );
        assert_eq!(
            table.to_markdown(),
            "| [[id:abc|label]] | x\\|y |\n| :---: | --- |\n| a | b |"
        );
    }

    #[test]
    fn rejects_non_tables_and_malformed_delimiters() {
        assert!(parse_markdown_table("").is_none());
        assert!(parse_markdown_table("| a |\n").is_none());
        assert!(parse_markdown_table("a | b").is_none());
        assert!(parse_markdown_table("| a |\n| nope |").is_none());
        assert!(parse_markdown_table("| a |\n| --- |\n\n| b |").is_none());
    }

    #[test]
    fn adds_rows_above_and_below_with_focus() {
        let below =
            insert_table_row(TABLE, TableCellPos { row: 1, col: 1 }, RowPosition::Below).unwrap();
        assert_eq!(focus(&below), (2, 1));
        assert_eq!(
            below.text,
            "| 項目 | 値 |\n| :--- | ---: |\n| りんご | 100 |\n|  |  |\n| みかん | 200 |"
        );

        let above =
            insert_table_row(TABLE, TableCellPos { row: 2, col: 0 }, RowPosition::Above).unwrap();
        assert_eq!(focus(&above), (2, 0));
        assert!(above.text.contains("|  |  |\n| みかん | 200 |"));

        // Above the header is not a data row.
        assert!(
            insert_table_row(TABLE, TableCellPos { row: 0, col: 0 }, RowPosition::Above).is_none()
        );
    }

    #[test]
    fn adds_the_first_data_row_below_the_header() {
        let header_only = "| a | b |\n| --- | --- |";
        let result = insert_table_row(
            header_only,
            TableCellPos { row: 0, col: 1 },
            RowPosition::Below,
        )
        .unwrap();
        assert_eq!(focus(&result), (1, 1));
        assert_eq!(result.text, "| a | b |\n| --- | --- |\n|  |  |");
    }

    #[test]
    fn deleting_rows_protects_the_header_and_last_data_row() {
        assert!(delete_table_row(TABLE, TableCellPos { row: 0, col: 0 }).is_none());

        let result = delete_table_row(TABLE, TableCellPos { row: 1, col: 0 }).unwrap();
        assert_eq!(focus(&result), (1, 0));
        assert_eq!(
            result.text,
            "| 項目 | 値 |\n| :--- | ---: |\n| みかん | 200 |"
        );

        let last = delete_table_row(
            "| a |\n| --- |\n| one |\n| two |",
            TableCellPos { row: 2, col: 0 },
        )
        .unwrap();
        assert_eq!(focus(&last), (1, 0));
        assert_eq!(last.text, "| a |\n| --- |\n| one |");

        let single = "| a |\n| --- |\n| one |";
        let header_only = delete_table_row(single, TableCellPos { row: 1, col: 0 }).unwrap();
        assert_eq!(focus(&header_only), (0, 0));
        assert_eq!(header_only.text, "| a |\n| --- |");
        assert!(delete_table_row(&header_only.text, TableCellPos { row: 0, col: 0 }).is_none());
    }

    #[test]
    fn inserts_columns_left_and_right_preserving_alignment() {
        let left =
            insert_table_column(TABLE, TableCellPos { row: 1, col: 1 }, ColumnPosition::Left)
                .unwrap();
        assert_eq!(focus(&left), (1, 1));
        assert_eq!(
            left.text,
            "| 項目 |  | 値 |\n| :--- | --- | ---: |\n| りんご |  | 100 |\n| みかん |  | 200 |"
        );

        let right = insert_table_column(
            TABLE,
            TableCellPos { row: 0, col: 1 },
            ColumnPosition::Right,
        )
        .unwrap();
        assert_eq!(focus(&right), (0, 2));
        assert_eq!(
            right.text,
            "| 項目 | 値 |  |\n| :--- | ---: | --- |\n| りんご | 100 |  |\n| みかん | 200 |  |"
        );
    }

    #[test]
    fn deletes_columns_and_keeps_formatting_and_minimum_one() {
        let result = delete_table_column(TABLE, TableCellPos { row: 1, col: 0 }).unwrap();
        assert_eq!(focus(&result), (1, 0));
        assert_eq!(result.text, "| 値 |\n| ---: |\n| 100 |\n| 200 |");

        let last = delete_table_column(TABLE, TableCellPos { row: 0, col: 1 }).unwrap();
        assert_eq!(focus(&last), (0, 0));
        assert_eq!(last.text, "| 項目 |\n| :--- |\n| りんご |\n| みかん |");

        let single = "| a |\n| --- |\n| one |";
        assert!(delete_table_column(single, TableCellPos { row: 1, col: 0 }).is_none());
    }

    #[test]
    fn updates_cells_with_escaping_and_newline_sanitizing() {
        let result =
            update_table_cell(TABLE, TableCellPos { row: 1, col: 0 }, " 赤|青\n緑 ").unwrap();
        assert_eq!(focus(&result), (1, 0));
        assert_eq!(
            result.text,
            "| 項目 | 値 |\n| :--- | ---: |\n| 赤\\|青 緑 | 100 |\n| みかん | 200 |"
        );
        // Updating again must not double the escape.
        let again =
            update_table_cell(&result.text, TableCellPos { row: 1, col: 0 }, "赤\\|青").unwrap();
        assert!(again.text.contains("| 赤\\|青 | 100 |"));

        let empty = update_table_cell(TABLE, TableCellPos { row: 1, col: 1 }, "  ").unwrap();
        assert!(empty.text.contains("| りんご |  |"));

        let link =
            update_table_cell(TABLE, TableCellPos { row: 1, col: 0 }, "[[id:abc|リンク]]").unwrap();
        assert!(link.text.contains("| [[id:abc|リンク]] | 100 |"));
    }

    #[test]
    fn out_of_range_cells_and_unchanged_newline_policy() {
        assert!(update_table_cell(TABLE, TableCellPos { row: 9, col: 0 }, "x").is_none());
        assert!(update_table_cell(TABLE, TableCellPos { row: 0, col: 9 }, "x").is_none());
        let with_newline = format!("{TABLE}\n");
        let result =
            update_table_cell(&with_newline, TableCellPos { row: 1, col: 1 }, "300").unwrap();
        assert!(result.text.ends_with('\n'));
        assert!(!result.text.ends_with("\n\n"));
    }

    #[test]
    fn display_width_counts_wide_japanese_and_emoji() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("日本語"), 6);
        assert_eq!(display_width("ＡＢＣ"), 6);
        assert_eq!(display_width("📘"), 2);
        assert_eq!(display_width("e\u{301}"), 1);
        assert_eq!(display_width("a\u{200b}b"), 2);
    }

    #[test]
    fn column_width_ratios_use_content_and_fullwidth_widths() {
        let rows = vec![
            vec!["項目".to_owned(), "値".to_owned()],
            vec!["あいう".to_owned(), "1".to_owned()],
        ];
        let widths = table_column_display_widths(&rows);
        assert_eq!(widths, vec![6, 2]);
        let ratios = table_column_width_ratios(&rows);
        assert!((ratios[0] - 0.75).abs() < 1e-9);
        assert!((ratios[1] - 0.25).abs() < 1e-9);

        let empty = vec![vec![String::new(), String::new()]];
        let ratios = table_column_width_ratios(&empty);
        assert_eq!(ratios, vec![0.5, 0.5]);
        assert!(table_column_width_ratios(&[]).is_empty());

        // Escaped pipes count as one displayed character, not two.
        let rows = vec![vec!["a \\| b".to_owned()]];
        assert_eq!(table_column_display_widths(&rows), vec![5]);
    }
}
