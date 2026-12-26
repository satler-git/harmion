//! Declarative editing rules shared by the Folio editor and the mobile editor.
//!
//! The engine is pure: an input event and the current line context produce an
//! optional [`EditPatch`]. Rules are a fixed, priority-ordered array and the
//! first match wins. Guards that must never fire are evaluated before any rule
//! (an active IME composition) or inside the rule that would otherwise misfire
//! (code fences, inline code, `snake_case`).
//!
//! The GUI applies a patch as one replacement so a single `Ctrl+Z` restores
//! the whole automatic edit.

use std::ops::Range;

/// One key input the rules understand. Other keys pass through untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Char(char),
    Enter,
    Backspace,
    Tab,
    ShiftTab,
}

/// The caret and line context a rule evaluates against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditContext {
    /// Full document text.
    pub text: String,
    /// Selection anchor in bytes.
    pub anchor: usize,
    /// Selection focus (the caret) in bytes.
    pub focus: usize,
    /// Whether an IME composition is active. While true, no rule runs.
    pub preedit: bool,
    /// Whether the caret's line is inside a fenced code block (or is a fence).
    pub in_code_fence: bool,
    /// Whether the caret is inside an inline code span.
    pub in_inline_code: bool,
}

impl EditContext {
    /// The caret byte offset, clamped to a character boundary.
    pub fn cursor(&self) -> usize {
        floor_boundary(&self.text, self.focus.min(self.text.len()))
    }

    /// Whether a range is selected.
    pub fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }

    /// Byte offset of the start of the caret's line.
    pub fn line_start(&self) -> usize {
        let cursor = self.cursor();
        self.text[..cursor].rfind('\n').map_or(0, |at| at + 1)
    }

    /// Byte offset of the end of the caret's line, before the newline.
    pub fn line_end(&self) -> usize {
        let cursor = self.cursor();
        self.text[cursor..]
            .find('\n')
            .map_or(self.text.len(), |at| cursor + at)
    }

    /// The full caret line without its newline.
    pub fn line(&self) -> &str {
        &self.text[self.line_start()..self.line_end()]
    }

    /// The caret line before the cursor.
    pub fn before(&self) -> &str {
        &self.text[self.line_start()..self.cursor()]
    }

    /// The caret line after the cursor.
    pub fn after(&self) -> &str {
        &self.text[self.cursor()..self.line_end()]
    }
}

/// One automatic edit: replace `range` with `insert` and move the caret to
/// `caret` (both in bytes, in the new text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditPatch {
    pub range: Range<usize>,
    pub insert: String,
    pub caret: usize,
}

/// A rule function: pure, returns the patch it wants or `None` to pass.
pub type RuleFn = fn(KeyInput, &EditContext) -> Option<EditPatch>;

/// One entry of the rule table. Lower `priority` runs first.
#[derive(Clone, Copy)]
pub struct Rule {
    pub name: &'static str,
    pub priority: u8,
    pub apply: RuleFn,
}

/// The rule table, already ordered by priority (first match wins).
///
/// Guards are not separate rules: `evaluate` rejects IME preedit and active
/// selections before consulting the table, and each rule checks the code /
/// identifier guards it owns before producing a patch.
pub const RULES: &[Rule] = &[
    Rule {
        name: "pair_skip",
        priority: 0,
        apply: rule_pair_skip,
    },
    Rule {
        name: "code_fence_backspace",
        priority: 5,
        apply: rule_code_fence_backspace,
    },
    Rule {
        name: "empty_pair_delete",
        priority: 10,
        apply: rule_empty_pair_delete,
    },
    Rule {
        name: "backspace_outdent",
        priority: 20,
        apply: rule_backspace_outdent,
    },
    Rule {
        name: "indent_list",
        priority: 30,
        apply: rule_indent_list,
    },
    Rule {
        name: "double_bracket",
        priority: 35,
        apply: rule_double_bracket,
    },
    Rule {
        name: "code_fence_enter",
        priority: 37,
        apply: rule_code_fence_enter,
    },
    Rule {
        name: "list_enter",
        priority: 40,
        apply: rule_list_enter,
    },
    Rule {
        name: "code_fence_auto_close",
        priority: 45,
        apply: rule_code_fence_auto_close,
    },
    Rule {
        name: "auto_pair",
        priority: 50,
        apply: rule_auto_pair,
    },
];

/// Builds the context for a caret, computing the code guards from the text.
pub fn context_for(text: &str, anchor: usize, focus: usize, preedit: bool) -> EditContext {
    let focus = floor_boundary(text, focus.min(text.len()));
    EditContext {
        text: text.to_owned(),
        anchor: floor_boundary(text, anchor.min(text.len())),
        focus,
        preedit,
        in_code_fence: code_fence_at(text, focus),
        in_inline_code: inline_code_at(text, focus),
    }
}

/// Whether any rule can act on `event`. Characters outside the rule alphabet
/// always pass through, so callers can skip building a context for them.
pub fn is_rule_key(event: KeyInput) -> bool {
    match event {
        KeyInput::Char(ch) => matches!(ch, '[' | ']' | '(' | ')' | '*' | '_' | '`' | '~'),
        KeyInput::Enter | KeyInput::Backspace | KeyInput::Tab | KeyInput::ShiftTab => true,
    }
}

/// Evaluates the rule table in priority order. The first matching rule wins.
pub fn evaluate(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if !is_rule_key(event) || ctx.preedit || ctx.has_selection() {
        return None;
    }
    for rule in RULES {
        if let Some(patch) = (rule.apply)(event, ctx) {
            return Some(patch);
        }
    }
    None
}

fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn is_identifier_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn noop(cursor: usize) -> EditPatch {
    EditPatch {
        range: cursor..cursor,
        insert: String::new(),
        caret: cursor,
    }
}

/// Typing a closing symbol right before the same symbol steps over it.
fn rule_pair_skip(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    let KeyInput::Char(ch) = event else {
        return None;
    };
    if !matches!(ch, ']' | ')' | '*' | '_' | '`' | '~') {
        return None;
    }
    let cursor = ctx.cursor();
    if ctx.text[cursor..].starts_with(ch) {
        return Some(EditPatch {
            range: cursor..cursor,
            insert: String::new(),
            caret: cursor + ch.len_utf8(),
        });
    }
    None
}

/// Backspace inside an empty pair removes both halves.
fn rule_empty_pair_delete(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Backspace {
        return None;
    }
    let cursor = ctx.cursor();
    let before = &ctx.text[..cursor];
    let after = &ctx.text[cursor..];
    // Longest pair first so `[[|]]` removes both brackets instead of one.
    const PAIRS: &[(&str, &str)] = &[
        ("[[", "]]"),
        ("[", "]"),
        ("(", ")"),
        ("*", "*"),
        ("_", "_"),
        ("`", "`"),
        ("~", "~"),
    ];
    for (open, close) in PAIRS {
        if before.ends_with(open) && after.starts_with(close) {
            let start = cursor - open.len();
            let end = cursor + close.len();
            return Some(EditPatch {
                range: start..end,
                insert: String::new(),
                caret: start,
            });
        }
    }
    None
}

/// The list structure of one source line. Offsets are bytes in the line.
#[derive(Debug, Clone)]
struct ListLine {
    /// Leading whitespace bytes (` ` / `\t`).
    indent_len: usize,
    /// Bytes from the line start to the content (`- `, `- [ ] `, `1. ` ...).
    content_start: usize,
    /// What a continuation line starts with (`indent` + marker), including the
    /// indentation.
    continuation: String,
}

fn parse_list_line(line: &str) -> Option<ListLine> {
    let indent_len = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let rest = &line[indent_len..];
    let bytes = rest.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) {
        let mut at = 1usize;
        let spaces = at;
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        if at == spaces {
            return None;
        }
        if bytes.get(at) == Some(&b'[')
            && matches!(bytes.get(at + 1), Some(b' ' | b'x' | b'X'))
            && bytes.get(at + 2) == Some(&b']')
        {
            let mut content = at + 3;
            while matches!(bytes.get(content), Some(b' ' | b'\t')) {
                content += 1;
            }
            let bullet = &rest[..1];
            return Some(ListLine {
                indent_len,
                content_start: indent_len + content,
                continuation: format!("{}{bullet} [ ] ", &line[..indent_len]),
            });
        }
        let bullet = &rest[..1];
        return Some(ListLine {
            indent_len,
            content_start: indent_len + at,
            continuation: format!("{}{bullet} ", &line[..indent_len]),
        });
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits) {
        let delimiter = *bytes.get(digits)?;
        if matches!(delimiter, b'.' | b')') {
            let mut at = digits + 1;
            let spaces = at;
            while matches!(bytes.get(at), Some(b' ' | b'\t')) {
                at += 1;
            }
            if at == spaces {
                return None;
            }
            let number: u64 = rest[..digits].parse().ok()?;
            return Some(ListLine {
                indent_len,
                content_start: indent_len + at,
                continuation: format!(
                    "{}{} {}",
                    &line[..indent_len],
                    number + 1,
                    delimiter as char
                ),
            });
        }
    }
    None
}

fn replace_line(line_start: usize, line_end: usize, replacement: &str, caret: usize) -> EditPatch {
    EditPatch {
        range: line_start..line_end,
        insert: replacement.to_owned(),
        caret,
    }
}

/// Backspace at the start of a list line (before the marker or right after
/// it) outdents one level; at the root it drops the marker.
fn rule_backspace_outdent(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Backspace || ctx.in_code_fence || ctx.in_inline_code {
        return None;
    }
    let cursor = ctx.cursor();
    let line_start = ctx.line_start();
    let line_end = ctx.line_end();
    let line = &ctx.text[line_start..line_end];
    let item = parse_list_line(line)?;
    let column = cursor.saturating_sub(line_start);
    let at_line_start = column == 0;
    let at_content = column == item.content_start;
    if !at_line_start && !at_content {
        return None;
    }
    if item.indent_len >= 2 {
        let cut = if line.starts_with('\t') { 1 } else { 2 };
        let replacement = &line[cut..];
        let caret = line_start + column.saturating_sub(cut);
        return Some(replace_line(line_start, line_end, replacement, caret));
    }
    // Root level: remove the marker (and any stray leading whitespace),
    // keeping the content as a plain line.
    let replacement = &line[item.content_start..];
    Some(replace_line(line_start, line_end, replacement, line_start))
}

/// Tab / Shift+Tab on a list line indents or outdents the whole line by one
/// two-space level, regardless of where the caret sits on the line.
fn rule_indent_list(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if !matches!(event, KeyInput::Tab | KeyInput::ShiftTab) || ctx.in_code_fence {
        return None;
    }
    let cursor = ctx.cursor();
    let line_start = ctx.line_start();
    let line_end = ctx.line_end();
    let line = &ctx.text[line_start..line_end];
    let _ = parse_list_line(line)?;
    let column = cursor.saturating_sub(line_start);
    match event {
        KeyInput::Tab => {
            let replacement = format!("  {line}");
            Some(replace_line(
                line_start,
                line_end,
                &replacement,
                line_start + column + 2,
            ))
        }
        KeyInput::ShiftTab => {
            let cut = if line.starts_with('\t') {
                1
            } else if line.starts_with("  ") {
                2
            } else if line.starts_with(' ') {
                1
            } else {
                // Already at the root: consume the key without moving focus,
                // but do not edit the line.
                return Some(noop(cursor));
            };
            let replacement = &line[cut..];
            let caret = line_start + column.saturating_sub(cut);
            Some(replace_line(line_start, line_end, replacement, caret))
        }
        _ => None,
    }
}

/// Typing `[` between an empty `[|]` pair expands to `[[|]]`.
fn rule_double_bracket(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Char('[') {
        return None;
    }
    if ctx.in_code_fence || ctx.in_inline_code {
        return None;
    }
    let cursor = ctx.cursor();
    if ctx.text[..cursor].ends_with('[') && ctx.text[cursor..].starts_with(']') {
        return Some(EditPatch {
            range: cursor..cursor,
            insert: "[]".to_owned(),
            caret: cursor + 1,
        });
    }
    None
}

/// Splits leading indentation and an optional `!` fence marker off `line`,
/// returning `(indent, bang, rest)`.
fn fence_lead(line: &str) -> (&str, &str, &str) {
    let indent_len = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let (indent, rest) = line.split_at(indent_len);
    match rest.strip_prefix('!') {
        Some(rest) => (indent, "!", rest),
        None => (indent, "", rest),
    }
}

/// Typing the third backtick on a bare line closes an empty fenced block.
fn rule_code_fence_auto_close(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Char('`') || ctx.in_code_fence {
        return None;
    }
    let (_, _, rest) = fence_lead(ctx.before());
    if rest != "``" || !ctx.after().trim().is_empty() {
        return None;
    }
    let cursor = ctx.cursor();
    Some(EditPatch {
        range: cursor..cursor,
        insert: "````".to_owned(),
        caret: cursor + 1,
    })
}

/// Enter on ` ```lang|``` ` opens an indented body between the fences.
fn rule_code_fence_enter(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Enter {
        return None;
    }
    let (indent, _, rest) = fence_lead(ctx.before());
    let lang = rest.strip_prefix("```")?;
    if lang.chars().any(|ch| ch == '`' || ch.is_whitespace()) {
        return None;
    }
    let trailing = ctx.after().strip_prefix("```")?;
    if !trailing.trim().is_empty() {
        return None;
    }
    let cursor = ctx.cursor();
    Some(EditPatch {
        range: cursor..cursor,
        insert: format!("\n{indent}\n{indent}"),
        caret: cursor + 1 + indent.len(),
    })
}

/// Backspace on an auto-closed fence removes the closing backticks and the
/// opening backtick that was typed last, leaving the original `` `` `` pair.
fn rule_code_fence_backspace(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Backspace {
        return None;
    }
    let (_, _, rest) = fence_lead(ctx.before());
    if rest != "```" {
        return None;
    }
    let trailing = ctx.after().strip_prefix("```")?;
    if !trailing.trim().is_empty() {
        return None;
    }
    let cursor = ctx.cursor();
    Some(EditPatch {
        range: cursor - 1..cursor + 3,
        insert: String::new(),
        caret: cursor - 1,
    })
}

/// Enter on a list/task line continues the marker; Enter on an empty item
/// outdents one level or leaves the list at the root.
fn rule_list_enter(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    if event != KeyInput::Enter || ctx.in_code_fence || ctx.in_inline_code {
        return None;
    }
    let cursor = ctx.cursor();
    let line_start = ctx.line_start();
    let line_end = ctx.line_end();
    let line = &ctx.text[line_start..line_end];
    let item = parse_list_line(line)?;
    let column = cursor.saturating_sub(line_start);
    if column < item.content_start {
        return None;
    }
    let content = &line[item.content_start..];
    if content.trim().is_empty() {
        if item.indent_len >= 2 {
            let cut = if line.starts_with('\t') { 1 } else { 2 };
            let replacement = &line[cut..];
            let caret = line_start + column.saturating_sub(cut);
            return Some(replace_line(line_start, line_end, replacement, caret));
        }
        let replacement = &line[item.content_start..];
        return Some(replace_line(line_start, line_end, replacement, line_start));
    }
    let insertion = format!("\n{}", item.continuation);
    let caret = cursor + insertion.len();
    Some(EditPatch {
        range: cursor..cursor,
        insert: insertion,
        caret,
    })
}

/// Auto-pairs brackets and symmetric Markdown markers when nothing is
/// selected. Symmetric markers are suppressed next to identifier characters
/// so `snake_case` never doubles an underscore, and inside code they are left
/// alone.
fn rule_auto_pair(event: KeyInput, ctx: &EditContext) -> Option<EditPatch> {
    let KeyInput::Char(ch) = event else {
        return None;
    };
    let (open, close) = match ch {
        '[' => ("[", "]"),
        '(' => ("(", ")"),
        '*' => ("*", "*"),
        '_' => ("_", "_"),
        '`' => ("`", "`"),
        '~' => ("~", "~"),
        _ => return None,
    };
    if ctx.in_code_fence || ctx.in_inline_code {
        return None;
    }
    if open == close {
        let prev = ctx.text[..ctx.cursor()].chars().next_back();
        let next = ctx.text[ctx.cursor()..].chars().next();
        if prev.is_some_and(is_identifier_char) || next.is_some_and(is_identifier_char) {
            return None;
        }
    }
    let cursor = ctx.cursor();
    let insert = format!("{open}{close}");
    Some(EditPatch {
        range: cursor..cursor,
        insert,
        caret: cursor + open.len(),
    })
}

/// Whether the line containing `offset` is a fenced code line or inside one.
fn code_fence_at(text: &str, offset: usize) -> bool {
    let target = text[..offset.min(text.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count();
    let mut fence: Option<(u8, usize)> = None;
    for (line_index, line) in text.split('\n').enumerate() {
        let content = line.trim_end_matches('\r');
        let trimmed = content.trim_start_matches([' ', '\t']);
        let fence_text = trimmed.strip_prefix('!').unwrap_or(trimmed);
        let opening = fence_text
            .as_bytes()
            .first()
            .copied()
            .filter(|byte| *byte == b'`' || *byte == b'~')
            .and_then(|ch| {
                let len = fence_text.bytes().take_while(|byte| *byte == ch).count();
                (len >= 3).then_some((ch, len))
            });
        if let Some((ch, len)) = fence {
            if line_index == target {
                return true;
            }
            let trimmed = content.trim_start_matches([' ', '\t']);
            let run = trimmed.bytes().take_while(|byte| *byte == ch).count();
            if run >= len && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if let Some((ch, len)) = opening {
            if line_index == target {
                return true;
            }
            fence = Some((ch, len));
        }
    }
    false
}

/// Whether `offset` sits inside an inline code span's content.
fn inline_code_at(text: &str, offset: usize) -> bool {
    crate::inline::inline_spans(text).iter().any(|span| {
        span.kind == crate::inline::InlineKind::Code && span.start <= offset && offset <= span.end
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_marked(marked: &str) -> (String, usize) {
        let at = marked.find('|').expect("cursor marker");
        let mut text = marked.to_owned();
        text.remove(at);
        (text, at)
    }

    fn render(text: &str, caret: usize) -> String {
        let mut out = text.to_owned();
        out.insert(caret, '|');
        out
    }

    /// What the editor does with a key when no rule fires.
    fn default_edit(text: &str, cursor: usize, event: KeyInput) -> (String, usize) {
        match event {
            KeyInput::Char(ch) => {
                let mut out = text.to_owned();
                out.insert(cursor, ch);
                (out, cursor + ch.len_utf8())
            }
            KeyInput::Enter => {
                let mut out = text.to_owned();
                out.insert(cursor, '\n');
                (out, cursor + 1)
            }
            KeyInput::Backspace => {
                if cursor == 0 {
                    (text.to_owned(), 0)
                } else {
                    let mut out = text.to_owned();
                    let at = out[..cursor]
                        .char_indices()
                        .next_back()
                        .map_or(0, |(index, _)| index);
                    out.remove(at);
                    (out, at)
                }
            }
            KeyInput::Tab => {
                let mut out = text.to_owned();
                out.insert_str(cursor, "  ");
                (out, cursor + 2)
            }
            KeyInput::ShiftTab => (text.to_owned(), cursor),
        }
    }

    fn run(marked: &str, event: KeyInput) -> String {
        let (text, cursor) = split_marked(marked);
        let ctx = context_for(&text, cursor, cursor, false);
        match evaluate(event, &ctx) {
            Some(patch) => {
                let mut out = String::new();
                out.push_str(&text[..patch.range.start]);
                out.push_str(&patch.insert);
                out.push_str(&text[patch.range.end..]);
                render(&out, patch.caret)
            }
            None => {
                let (out, caret) = default_edit(&text, cursor, event);
                render(&out, caret)
            }
        }
    }

    fn type_keys(marked: &str, events: &[KeyInput]) -> String {
        let (mut text, mut caret) = split_marked(marked);
        for &event in events {
            let ctx = context_for(&text, caret, caret, false);
            let (next_text, next_caret) = match evaluate(event, &ctx) {
                Some(patch) => {
                    let mut out = String::new();
                    out.push_str(&text[..patch.range.start]);
                    out.push_str(&patch.insert);
                    out.push_str(&text[patch.range.end..]);
                    (out, patch.caret)
                }
                None => default_edit(&text, caret, event),
            };
            text = next_text;
            caret = next_caret;
        }
        render(&text, caret)
    }

    fn assert_rule(marked: &str, event: KeyInput, expected: &str) {
        assert_eq!(
            run(marked, event),
            expected,
            "input {marked:?} with {event:?}"
        );
    }

    #[test]
    fn rules_are_priority_ordered() {
        for pair in RULES.windows(2) {
            assert!(
                pair[0].priority < pair[1].priority,
                "{} must run before {}",
                pair[0].name,
                pair[1].name
            );
        }
    }

    #[test]
    fn auto_pairs_brackets_and_markers() {
        assert_rule("|", KeyInput::Char('['), "[|]");
        assert_rule("[|]", KeyInput::Char('['), "[[|]]");
        assert_rule("|", KeyInput::Char('('), "(|)");
        assert_rule("|", KeyInput::Char('*'), "*|*");
        assert_rule("|", KeyInput::Char('_'), "_|_");
        assert_rule("|", KeyInput::Char('`'), "`|`");
        assert_rule("|", KeyInput::Char('~'), "~|~");
        assert_rule("a | b", KeyInput::Char('('), "a (|) b");
    }

    #[test]
    fn three_backticks_auto_close_an_empty_code_fence() {
        let ticks = [
            KeyInput::Char('`'),
            KeyInput::Char('`'),
            KeyInput::Char('`'),
        ];
        assert_eq!(type_keys("|", &ticks), "```|```");
        assert_eq!(type_keys("  |", &ticks), "  ```|```");
        assert_eq!(type_keys("  !|", &ticks), "  !```|```");
        // The first two presses keep the inline pair and jump-over behavior.
        assert_rule("|", KeyInput::Char('`'), "`|`");
        assert_rule("`|`", KeyInput::Char('`'), "``|");
    }

    #[test]
    fn enter_expands_an_auto_closed_code_fence() {
        assert_rule("```|```", KeyInput::Enter, "```\n|\n```");
        assert_rule("  ```|```", KeyInput::Enter, "  ```\n  |\n  ```");
        assert_rule("!```|```", KeyInput::Enter, "!```\n|\n```");
        assert_rule(
            "   ```rust|```",
            KeyInput::Enter,
            "   ```rust\n   |\n   ```",
        );
        assert_rule("```c++|```", KeyInput::Enter, "```c++\n|\n```");
        assert_rule("```rust|```  ", KeyInput::Enter, "```rust\n|\n```  ");
        // Mid-line fences and info strings with whitespace are not expanded.
        assert_rule("x```|```", KeyInput::Enter, "x```\n|```");
        assert_rule("```rust x|```", KeyInput::Enter, "```rust x\n|```");
    }

    #[test]
    fn backspace_undoes_an_auto_closed_code_fence() {
        assert_rule("```|```", KeyInput::Backspace, "``|");
        assert_rule("  ```|```", KeyInput::Backspace, "  ``|");
        assert_rule("  !```|```", KeyInput::Backspace, "  !``|");
        assert_rule("```|```  ", KeyInput::Backspace, "``|  ");
    }

    #[test]
    fn closing_fence_typed_inside_a_fence_does_not_auto_close() {
        let ticks = [
            KeyInput::Char('`'),
            KeyInput::Char('`'),
            KeyInput::Char('`'),
        ];
        assert_eq!(type_keys("```\n|", &ticks), "```\n```|");
        assert_eq!(type_keys("```\n  |", &ticks), "```\n  ```|");
    }

    #[test]
    fn mid_line_backticks_keep_inline_code_behavior() {
        assert_rule("text | text", KeyInput::Char('`'), "text `|` text");
        assert_rule("x``|", KeyInput::Char('`'), "x```|`");
    }

    #[test]
    fn closing_symbol_skips_over_an_existing_one() {
        assert_rule("[[foo|]]", KeyInput::Char(']'), "[[foo]|]");
        assert_rule("[|]", KeyInput::Char(']'), "[]|");
        assert_rule("(foo|)", KeyInput::Char(')'), "(foo)|");
        assert_rule("**bold|**", KeyInput::Char('*'), "**bold*|*");
        assert_rule("*foo|*", KeyInput::Char('*'), "*foo*|");
        assert_rule("`code|`", KeyInput::Char('`'), "`code`|");
    }

    #[test]
    fn backspace_deletes_an_empty_pair_together() {
        assert_rule("[|]", KeyInput::Backspace, "|");
        assert_rule("[[|]]", KeyInput::Backspace, "|");
        assert_rule("(|)", KeyInput::Backspace, "|");
        assert_rule("*|*", KeyInput::Backspace, "|");
        assert_rule("_|_", KeyInput::Backspace, "|");
        assert_rule("`|`", KeyInput::Backspace, "|");
        assert_rule("~|~", KeyInput::Backspace, "|");
    }

    #[test]
    fn snake_case_never_doubles_an_underscore() {
        // Typing `attachment_put` one character at a time must stay single.
        assert_rule("attachment|", KeyInput::Char('_'), "attachment_|");
        assert_rule("foo_|", KeyInput::Char('_'), "foo__|");
        assert_rule("attachment|put", KeyInput::Char('_'), "attachment_|put");
        assert_rule("foo|", KeyInput::Char('*'), "foo*|");
        assert_rule("foo|bar", KeyInput::Char('_'), "foo_|bar");
        assert_rule("foo|bar", KeyInput::Char('~'), "foo~|bar");
        assert_rule("foo|bar", KeyInput::Char('`'), "foo`|bar");
        // Identifiers also guard a symbol preceding the caret.
        assert_rule("x|9", KeyInput::Char('*'), "x*|9");
    }

    #[test]
    fn japanese_text_is_not_an_identifier_guard() {
        assert_rule("日本語|", KeyInput::Char('*'), "日本語*|*");
        assert_rule("日本語|", KeyInput::Char('_'), "日本語_|_");
        assert_rule("日本語|", KeyInput::Char('~'), "日本語~|~");
        assert_rule("|日本語", KeyInput::Char('*'), "*|*日本語");
        assert_rule("|日本語", KeyInput::Char('_'), "_|_日本語");
        assert_rule("|日本語", KeyInput::Char('~'), "~|~日本語");
        assert_rule("日|本", KeyInput::Char('*'), "日*|*本");
        assert_rule("日|本", KeyInput::Char('_'), "日_|_本");
        // ASCII identifiers still suppress the markers.
        assert_rule("x|9", KeyInput::Char('_'), "x_|9");
        assert_rule("attachment|", KeyInput::Char('_'), "attachment_|");
        assert_rule("attachment|put", KeyInput::Char('_'), "attachment_|put");
        assert_rule("x9|y", KeyInput::Char('*'), "x9*|y");
    }

    #[test]
    fn rule_key_prefilter_matches_rule_inputs() {
        for event in [
            KeyInput::Enter,
            KeyInput::Backspace,
            KeyInput::Tab,
            KeyInput::ShiftTab,
        ] {
            assert!(is_rule_key(event), "{event:?}");
        }
        for ch in ['[', ']', '(', ')', '*', '_', '`', '~'] {
            assert!(is_rule_key(KeyInput::Char(ch)), "{ch:?}");
        }
        for ch in ['a', 'Z', '0', ' ', '\n', 'あ', '「', '!', '-', '#'] {
            assert!(!is_rule_key(KeyInput::Char(ch)), "{ch:?}");
        }
        // A filtered key never fires a rule, even in a rule-friendly context.
        let ctx = context_for("[|]", 1, 1, false);
        assert_eq!(evaluate(KeyInput::Char('a'), &ctx), None);
        assert_eq!(
            evaluate(KeyInput::Char('['), &ctx),
            Some(EditPatch {
                range: 1..1,
                insert: "[]".to_owned(),
                caret: 2,
            })
        );
    }

    #[test]
    fn ime_preedit_never_runs_a_rule() {
        let text = "[|]";
        let (clean, cursor) = split_marked(text);
        let ctx = context_for(&clean, cursor, cursor, true);
        assert_eq!(evaluate(KeyInput::Char('['), &ctx), None);
        assert_eq!(evaluate(KeyInput::Backspace, &ctx), None);
        assert_eq!(evaluate(KeyInput::Enter, &ctx), None);
        assert_eq!(evaluate(KeyInput::Tab, &ctx), None);
    }

    #[test]
    fn code_fences_suppress_markdown_and_list_rules() {
        // `*`, `_`, `~` do not auto-pair inside a fence.
        assert_rule("```\n*|\n```", KeyInput::Char('*'), "```\n**|\n```");
        assert_rule("```\n_|\n```", KeyInput::Char('_'), "```\n__|\n```");
        assert_rule("```\n~|\n```", KeyInput::Char('~'), "```\n~~|\n```");
        assert_rule("```\n- foo|\n```", KeyInput::Enter, "```\n- foo\n|\n```");
        assert_rule("```\n  - foo|\n```", KeyInput::Tab, "```\n  - foo  |\n```");
    }

    #[test]
    fn inline_code_suppresses_markdown_rules() {
        assert_rule("`a|b`", KeyInput::Char('*'), "`a*|b`");
        assert_rule("`foo|`", KeyInput::Char('_'), "`foo_|`");
        assert_rule("- `foo|`", KeyInput::Enter, "- `foo\n|`");
    }

    #[test]
    fn code_suppresses_brackets_and_parens() {
        // `[` between `[|]` does not expand inside a fence or inline code.
        assert_rule("```\n[|]\n```", KeyInput::Char('['), "```\n[[|]\n```");
        assert_rule("`[|]`", KeyInput::Char('['), "`[[|]`");
        // `[` and `(` do not auto-pair inside a fence or inline code.
        assert_rule("```\n|\n```", KeyInput::Char('['), "```\n[|\n```");
        assert_rule("```\n|\n```", KeyInput::Char('('), "```\n(|\n```");
        assert_rule("`a|b`", KeyInput::Char('['), "`a[|b`");
        assert_rule("`a|`", KeyInput::Char('('), "`a(|`");
    }

    #[test]
    fn bullet_enter_continues_with_the_same_indent_and_marker() {
        assert_rule("  - foo|", KeyInput::Enter, "  - foo\n  - |");
        assert_rule("  - [ ] bar|", KeyInput::Enter, "  - [ ] bar\n  - [ ] |");
        assert_rule("- foo|", KeyInput::Enter, "- foo\n- |");
        assert_rule("  * foo|", KeyInput::Enter, "  * foo\n  * |");
    }

    #[test]
    fn task_enter_continues_with_an_unchecked_box() {
        assert_rule("  - [x] done|", KeyInput::Enter, "  - [x] done\n  - [ ] |");
        assert_rule("  - foo|bar", KeyInput::Enter, "  - foo\n  - |bar");
    }

    #[test]
    fn enter_on_an_empty_item_outdents_or_leaves_the_list() {
        assert_rule("  - |", KeyInput::Enter, "- |");
        assert_rule("    - |", KeyInput::Enter, "  - |");
        assert_rule("  - [ ] |", KeyInput::Enter, "- [ ] |");
        assert_rule("- |", KeyInput::Enter, "|");
        assert_rule("- [ ] |", KeyInput::Enter, "|");
    }

    #[test]
    fn tab_and_shift_tab_move_the_whole_list_line() {
        assert_rule("  - fo|o", KeyInput::Tab, "    - fo|o");
        assert_rule("|  - foo", KeyInput::Tab, "  |  - foo");
        assert_rule("    - fo|o", KeyInput::ShiftTab, "  - fo|o");
        assert_rule("- fo|o", KeyInput::ShiftTab, "- fo|o");
        assert_rule("  - fo|o", KeyInput::ShiftTab, "- fo|o");
        assert_rule("  - [ ] fo|o", KeyInput::ShiftTab, "- [ ] fo|o");
        // Non-list lines are left to the editor's normal key handling.
        assert_rule("fo|o", KeyInput::Tab, "fo  |o");
    }

    #[test]
    fn backspace_at_the_marker_outdents_or_removes_it() {
        assert_rule("  - |foo", KeyInput::Backspace, "- |foo");
        assert_rule("|  - foo", KeyInput::Backspace, "|- foo");
        assert_rule("- |foo", KeyInput::Backspace, "|foo");
        assert_rule("- [ ] |foo", KeyInput::Backspace, "|foo");
        assert_rule("  - f|oo", KeyInput::Backspace, "  - |oo");
    }

    #[test]
    fn selection_skips_all_rules() {
        let ctx = context_for("foo", 0, 3, false);
        assert_eq!(evaluate(KeyInput::Char('*'), &ctx), None);
        assert_eq!(evaluate(KeyInput::Enter, &ctx), None);
    }
}
