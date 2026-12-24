//! Tree-sitter syntax highlighting for Folio's read-only code previews.
//!
//! The anti-webui `CodeHighlighter` owns the grammar compilation, the
//! off-thread parse warm-up, and the `(language, code hash)` cache for the
//! built-in languages. Ledger/hledger uses the `tree-sitter-ledger` grammar
//! directly through tree-sitter's query cursor because anti-webui-code has no
//! external language registration hook; its result is cached here with the same
//! `(language, body hash)` key.
//!
//! This module deliberately owns its colour palette instead of deriving it
//! from the UI tokens in `folio_theme`. The palette is a low-saturation dark
//! scheme for the `#141419` code background; every token clears WCAG AA.

use super::*;
use anti_webui::code::{Colors, MONO, SNIPPET_LIMIT};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use tree_sitter::{
    Language as TreeSitterLanguage, Parser, Query, QueryCursor, StreamingIterator, Tree,
};

/// The code palette, independent of the Folio UI tokens. Values are sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SyntaxPalette {
    pub(crate) background: Color,
    pub(crate) foreground: Color,
    pub(crate) keyword: Color,
    pub(crate) kind: Color,
    pub(crate) function: Color,
    pub(crate) string: Color,
    pub(crate) escape: Color,
    pub(crate) number: Color,
    pub(crate) constant: Color,
    pub(crate) comment: Color,
    pub(crate) variable: Color,
    pub(crate) property: Color,
    pub(crate) operator: Color,
    pub(crate) punctuation: Color,
    pub(crate) attribute: Color,
    pub(crate) macro_: Color,
    pub(crate) tag: Color,
    pub(crate) heading: Color,
    pub(crate) link: Color,
}

impl Default for SyntaxPalette {
    fn default() -> Self {
        Self {
            background: Color::from_rgb(0x141419),
            foreground: Color::from_rgb(0xd0d2dc),
            keyword: Color::from_rgb(0xb5a7db),
            kind: Color::from_rgb(0x8cb8c4),
            function: Color::from_rgb(0x93a9da),
            string: Color::from_rgb(0x9ec9a7),
            escape: Color::from_rgb(0x8cc3c3),
            number: Color::from_rgb(0xdfbf90),
            constant: Color::from_rgb(0xd7a692),
            comment: Color::from_rgb(0x878a96),
            variable: Color::from_rgb(0xc7cad3),
            property: Color::from_rgb(0xc8bba6),
            operator: Color::from_rgb(0xa6aab5),
            punctuation: Color::from_rgb(0x999da7),
            attribute: Color::from_rgb(0xcda9b5),
            macro_: Color::from_rgb(0xc7a6d2),
            tag: Color::from_rgb(0xcc959f),
            heading: Color::from_rgb(0xcdb38f),
            link: Color::from_rgb(0x9aafe0),
        }
    }
}

impl SyntaxPalette {
    /// Builds the `CodeTheme` that anti-webui-code's highlighter expects.
    pub(crate) fn code_theme(&self) -> CodeTheme {
        let color = |c: Color| Rc::new(Style::default().text_color(c));
        let italic = |c: Color| Rc::new(Style::default().text_color(c).italic());
        let bold = |c: Color| Rc::new(Style::default().text_color(c).bold());
        let captures: Vec<(&'static str, Rc<Style>)> = vec![
            ("comment", italic(self.comment)),
            ("keyword", color(self.keyword)),
            ("conditional", color(self.keyword)),
            ("repeat", color(self.keyword)),
            ("include", color(self.keyword)),
            ("exception", color(self.keyword)),
            ("storageclass", color(self.keyword)),
            ("keyword.import", color(self.keyword)),
            ("string", color(self.string)),
            ("character", color(self.string)),
            ("string.special", color(self.escape)),
            ("string.escape", color(self.escape)),
            ("escape", color(self.escape)),
            ("number", color(self.number)),
            ("float", color(self.number)),
            ("boolean", color(self.number)),
            ("constant", color(self.constant)),
            ("constant.builtin", color(self.number)),
            ("function", color(self.function)),
            ("function.builtin", color(self.function)),
            ("function.macro", color(self.macro_)),
            ("function.method", color(self.function)),
            ("method", color(self.function)),
            ("constructor", color(self.kind)),
            ("type", color(self.kind)),
            ("type.builtin", color(self.kind)),
            ("type.definition", color(self.kind)),
            ("namespace", color(self.kind)),
            ("module", color(self.kind)),
            ("property", color(self.property)),
            ("field", color(self.property)),
            ("variable", color(self.variable)),
            ("variable.member", color(self.property)),
            ("variable.parameter", color(self.property)),
            ("variable.builtin", color(self.constant)),
            ("label", color(self.attribute)),
            ("attribute", color(self.attribute)),
            ("tag", color(self.tag)),
            ("tag.attribute", color(self.attribute)),
            ("operator", color(self.operator)),
            ("punctuation", color(self.punctuation)),
            ("punctuation.special", color(self.punctuation)),
            ("embedded", color(self.operator)),
            ("text.title", bold(self.heading)),
            ("markup.heading", bold(self.heading)),
            ("text.literal", color(self.string)),
            ("markup.raw", color(self.string)),
            ("text.uri", color(self.link)),
            ("markup.link.url", color(self.link)),
            ("text.reference", color(self.link)),
            ("markup.link.label", color(self.link)),
            ("text.emphasis", italic(self.foreground)),
            ("markup.italic", italic(self.foreground)),
            ("text.strong", bold(self.foreground)),
            ("markup.strong", bold(self.foreground)),
            ("markup.list", color(self.keyword)),
            ("markup.quote", italic(self.comment)),
        ];
        CodeTheme {
            background: self.background,
            foreground: self.foreground,
            line_numbers: self.comment,
            current_line_number: self.variable,
            current_line: Color::from_rgba(0xffffff0d),
            selection: Color::from_rgba(0x4f5f8f66),
            match_background: Color::from_rgba(0xffd47933),
            current_match_background: Color::from_rgba(0xffd47955),
            bracket_background: Color::from_rgba(0xffffff14),
            fold_marker: self.comment,
            font_family: MONO.to_owned(),
            font_size: 13.0,
            captures,
        }
    }
}

/// The default code palette. Kept as a function so the UI can later swap in
/// another palette without touching the highlighter callers.
pub(crate) fn palette() -> SyntaxPalette {
    SyntaxPalette::default()
}

struct Syntax {
    highlighter: CodeHighlighter,
    /// Keeps the highlighter's `ready` signal and channel owned for the whole
    /// thread. Its first access can happen inside a view root that later goes
    /// away (tests remount UIs); without this detached root the persistent
    /// thread-local signal would be disposed with the first root.
    _root: Owner,
    ledger: RefCell<Option<LedgerState>>,
}

impl Syntax {
    fn new() -> Self {
        let palette = SyntaxPalette::default();
        let (highlighter, root) = create_root(|| CodeHighlighter::new(palette.code_theme()));
        Self {
            highlighter,
            _root: root,
            ledger: RefCell::new(None),
        }
    }
}

thread_local! {
    static SYNTAX: Syntax = Syntax::new();
}

/// Bumps when an off-thread grammar has been compiled. Views that call
/// [`highlight`] while a grammar is still compiling read this signal through
/// the highlighter and re-render when the grammar becomes available.
pub(crate) fn ready() -> Signal<u64> {
    SYNTAX.with(|syntax| syntax.highlighter.ready())
}

/// Colours `code` for `language`, returning byte ranges in order.
///
/// Built-in languages use anti-webui-code's `CodeHighlighter`, which caches
/// parsed colours by `(Language, code hash)` and compiles grammars off-thread.
/// Ledger and hledger are handled by [`LedgerState`] with the same cache key.
pub(crate) fn highlight(language: &str, code: &str) -> Colors {
    if code.is_empty() || code.len() > SNIPPET_LIMIT {
        return Vec::new();
    }
    if is_ledger(language) {
        return SYNTAX.with(|syntax| {
            let mut ledger = syntax.ledger.borrow_mut();
            if ledger.is_none() {
                *ledger = LedgerState::new(&palette().code_theme());
            }
            ledger
                .as_mut()
                .map(|state| state.highlight(code))
                .unwrap_or_default()
        });
    }
    SYNTAX.with(|syntax| syntax.highlighter.highlight(language, code))
}

fn is_ledger(language: &str) -> bool {
    matches!(
        language.trim().to_ascii_lowercase().as_str(),
        "ledger" | "hledger"
    )
}

const LEDGER_HIGHLIGHTS: &str = r#"
[
  (comment)
  (block_comment)
  (note)
  (test)
] @comment

[
  (quantity)
  (negative_quantity)
] @number

[
  (date)
  (effective_date)
  (time)
  (interval)
] @constant

(status) @keyword
(code) @attribute
(account) @variable.member
(payee) @string
(commodity) @type
[
  (option)
  (option_value)
] @property

"include" @keyword

[
  "account"
  "alias"
  "assert"
  "check"
  "commodity"
  "comment"
  "def"
  "default"
  "end"
  "eval"
  "format"
  "nomarket"
  "note"
  "payee"
  "test"
  "A"
  "Y"
  "N"
  "D"
  "C"
  "P"
] @keyword
"#;

/// Ledger/hledger highlighting, using the grammar directly because
/// anti-webui-code does not expose external language registration.
struct LedgerState {
    parser: Parser,
    query: Query,
    styles: Vec<Option<Rc<Style>>>,
    ranks: Vec<u32>,
    cursor: QueryCursor,
    cache: HashMap<(String, u64), Rc<Colors>>,
    order: VecDeque<(String, u64)>,
}

const LEDGER_KEPT: usize = 256;

impl LedgerState {
    fn new(theme: &CodeTheme) -> Option<Self> {
        let language: TreeSitterLanguage = tree_sitter_ledger::LANGUAGE.into();
        let query = Query::new(&language, LEDGER_HIGHLIGHTS).ok()?;
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        let styles = query
            .capture_names()
            .iter()
            .map(|name| theme.style_of(name))
            .collect();
        let ranks = (0..query.pattern_count())
            .map(|index| {
                let text = &LEDGER_HIGHLIGHTS
                    [query.start_byte_for_pattern(index)..query.end_byte_for_pattern(index)];
                text.lines()
                    .map(|line| line.split(';').next().unwrap_or("").trim().len())
                    .sum::<usize>() as u32
            })
            .collect();
        Some(Self {
            parser,
            query,
            styles,
            ranks,
            cursor: QueryCursor::new(),
            cache: HashMap::new(),
            order: VecDeque::new(),
        })
    }

    fn highlight(&mut self, code: &str) -> Colors {
        let key = ("ledger".to_owned(), hash_of(code));
        if let Some(colors) = self.cache.get(&key) {
            return (**colors).clone();
        }
        let colors = self.compute(code);
        self.cache.insert(key.clone(), Rc::new(colors.clone()));
        self.order.push_back(key);
        if self.order.len() > LEDGER_KEPT
            && let Some(old) = self.order.pop_front()
        {
            self.cache.remove(&old);
        }
        colors
    }

    fn compute(&mut self, code: &str) -> Colors {
        let Some(tree) = self.parser.parse(code, None) else {
            return Vec::new();
        };
        self.query_runs(&tree, code)
    }

    fn query_runs(&mut self, tree: &Tree, code: &str) -> Colors {
        let mut found: Vec<(usize, usize, usize, u32)> = Vec::new();
        let mut captures = self
            .cursor
            .captures(&self.query, tree.root_node(), code.as_bytes());
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures()[*index];
            let style_index = capture.index;
            if self
                .styles
                .get(style_index as usize)
                .is_none_or(Option::is_none)
            {
                continue;
            }
            let (start, end) = (capture.node.start_byte(), capture.node.end_byte());
            if start == end || end > code.len() {
                continue;
            }
            found.push((start, end, matched.pattern_index, style_index));
        }
        found.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(
                (self.ranks[a.2], std::cmp::Reverse(a.2))
                    .cmp(&(self.ranks[b.2], std::cmp::Reverse(b.2))),
            )
        });
        let mut ids = vec![u32::MAX; code.len()];
        for (start, end, _, style_index) in found {
            ids[start..end].fill(style_index);
        }
        let mut colors = Colors::new();
        let mut i = 0;
        while i < ids.len() {
            let id = ids[i];
            if id == u32::MAX {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < ids.len() && ids[j] == id {
                j += 1;
            }
            if let Some(Some(style)) = self.styles.get(id as usize) {
                colors.push((i..j, style.clone()));
            }
            i = j;
        }
        colors
    }
}

fn hash_of(code: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    code.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color) -> f32 {
        let linear = |value: f32| {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn contrast(foreground: Color, background: Color) -> f32 {
        let a = luminance(foreground);
        let b = luminance(background);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_syntax_token_clears_aa_against_code_bg() {
        let p = palette();
        let tokens = [
            ("foreground", p.foreground),
            ("keyword", p.keyword),
            ("kind", p.kind),
            ("function", p.function),
            ("string", p.string),
            ("escape", p.escape),
            ("number", p.number),
            ("constant", p.constant),
            ("comment", p.comment),
            ("variable", p.variable),
            ("property", p.property),
            ("operator", p.operator),
            ("punctuation", p.punctuation),
            ("attribute", p.attribute),
            ("macro", p.macro_),
            ("tag", p.tag),
            ("heading", p.heading),
            ("link", p.link),
        ];
        for (name, color) in tokens {
            let ratio = contrast(color, p.background);
            assert!(
                ratio >= 4.5,
                "{name} #{:02x}{:02x}{:02x} has contrast {ratio:.2}",
                (color.r * 255.0).round() as u8,
                (color.g * 255.0).round() as u8,
                (color.b * 255.0).round() as u8
            );
        }
    }

    #[test]
    fn ledger_highlights_comments_amounts_accounts_and_multiline_blocks() {
        let code = "; a comment\n2026-01-01 * Payee  ; inline\n    Assets:Cash            $10.00\n    Expenses:Food\n\ncomment\n  a block comment\n  spanning lines\nend comment\n";
        let colors = highlight("ledger", code);
        let p = palette();
        assert!(!colors.is_empty());
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.comment))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.number))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.property))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.keyword))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.string))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.constant))
        );
        assert!(colors.iter().any(|(_, style)| style.color == Some(p.kind)));
    }

    #[test]
    fn unknown_and_plain_languages_have_no_colors() {
        assert!(highlight("not-a-language", "fn main() {}").is_empty());
        assert!(highlight("text", "fn main() {}").is_empty());
    }

    #[test]
    fn tree_sitter_rust_highlights_a_whole_block() {
        let code =
            "// comment\nfn main() {\n    let value: usize = 42;\n    let text = \"hello\";\n}\n";
        let _ = highlight("rust", code);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let colors = loop {
            anti_webui::core::channel::pump();
            let colors = highlight("rust", code);
            if !colors.is_empty() {
                break colors;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the rust grammar did not compile in time"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let p = palette();
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.keyword))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.function))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.comment))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.string))
        );
        assert!(
            colors
                .iter()
                .any(|(_, style)| style.color == Some(p.number))
        );
    }
}
