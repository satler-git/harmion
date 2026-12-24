//! Tree-sitter syntax highlighting for Folio's code previews and editors.
//!
//! Every supported language goes through one direct tree-sitter pipeline:
//! grammar crates are compiled lazily on a worker thread, a single
//! `(language, body hash)` cache keeps the resulting token runs, and all
//! capture names map into one independent [`SyntaxPalette`].
//!
//! Only the outermost calls convert token runs into AntiWebUI `Style`s; the
//! parser, query, cache and palette logic has no UI types so it can later move
//! to `wiki-core` unchanged.

use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use tree_sitter::{
    Language as TreeSitterLanguage, Node, Parser, Query, QueryCursor, StreamingIterator, Tree,
};

/// Code longer than this is shown plain instead of being parsed on the UI
/// thread.
pub(crate) const SNIPPET_LIMIT: usize = 64 * 1024;
/// Number of highlighted bodies kept in the single `(language, hash)` cache.
const KEPT: usize = 512;
/// A part in another language (injections) is only followed this deep.
const MAX_INJECTION_DEPTH: u32 = 2;

/// Highlighted byte ranges, in order, with the AntiWebUI style to draw them.
pub(crate) type Colors = Vec<(Range<usize>, Rc<Style>)>;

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

/// The default code palette. Kept as a function so the UI can later swap in
/// another palette without touching the highlighter callers.
pub(crate) fn palette() -> SyntaxPalette {
    SyntaxPalette::default()
}

/// A capture's colour role. Token runs are cached as these small values and
/// converted to `Style` only when handed to a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum TokenKind {
    Foreground = 0,
    Keyword,
    Kind,
    Function,
    String,
    Escape,
    Number,
    Constant,
    Comment,
    Variable,
    Property,
    Operator,
    Punctuation,
    Attribute,
    Macro,
    Tag,
    Heading,
    Link,
    Emphasis,
    Strong,
}

const TOKEN_KINDS: [TokenKind; 20] = [
    TokenKind::Foreground,
    TokenKind::Keyword,
    TokenKind::Kind,
    TokenKind::Function,
    TokenKind::String,
    TokenKind::Escape,
    TokenKind::Number,
    TokenKind::Constant,
    TokenKind::Comment,
    TokenKind::Variable,
    TokenKind::Property,
    TokenKind::Operator,
    TokenKind::Punctuation,
    TokenKind::Attribute,
    TokenKind::Macro,
    TokenKind::Tag,
    TokenKind::Heading,
    TokenKind::Link,
    TokenKind::Emphasis,
    TokenKind::Strong,
];

const NONE: u16 = u16::MAX;

impl TokenKind {
    fn id(self) -> u16 {
        self as u16
    }

    fn from_id(id: u16) -> Option<Self> {
        TOKEN_KINDS.get(id as usize).copied()
    }

    fn style(self, palette: &SyntaxPalette) -> Rc<Style> {
        let base = |color: Color| Style::default().text_color(color);
        let style = match self {
            TokenKind::Foreground => base(palette.foreground),
            TokenKind::Keyword => base(palette.keyword),
            TokenKind::Kind => base(palette.kind),
            TokenKind::Function => base(palette.function),
            TokenKind::String => base(palette.string),
            TokenKind::Escape => base(palette.escape),
            TokenKind::Number => base(palette.number),
            TokenKind::Constant => base(palette.constant),
            TokenKind::Comment => base(palette.comment).italic(),
            TokenKind::Variable => base(palette.variable),
            TokenKind::Property => base(palette.property),
            TokenKind::Operator => base(palette.operator),
            TokenKind::Punctuation => base(palette.punctuation),
            TokenKind::Attribute => base(palette.attribute),
            TokenKind::Macro => base(palette.macro_),
            TokenKind::Tag => base(palette.tag),
            TokenKind::Heading => base(palette.heading).bold(),
            TokenKind::Link => base(palette.link),
            TokenKind::Emphasis => base(palette.foreground).italic(),
            TokenKind::Strong => base(palette.foreground).bold(),
        };
        Rc::new(style)
    }
}

/// Maps a tree-sitter capture name to its token role. Mirrors the previous
/// `CodeTheme` exact map and its parent-prefix fallback.
fn capture_token(name: &str) -> Option<TokenKind> {
    let mut name = name;
    loop {
        if let Some(token) = exact_capture(name) {
            return Some(token);
        }
        let dot = name.rfind('.')?;
        name = &name[..dot];
    }
}

fn exact_capture(name: &str) -> Option<TokenKind> {
    Some(match name {
        "comment" => TokenKind::Comment,
        "keyword" | "conditional" | "repeat" | "include" | "exception" | "storageclass"
        | "keyword.import" | "markup.list" => TokenKind::Keyword,
        "string" | "character" | "text.literal" | "markup.raw" => TokenKind::String,
        "string.special" | "string.escape" | "escape" => TokenKind::Escape,
        "number" | "float" | "boolean" | "constant.builtin" => TokenKind::Number,
        "constant" => TokenKind::Constant,
        "function" | "function.builtin" | "function.method" | "method" => TokenKind::Function,
        "function.macro" => TokenKind::Macro,
        "constructor" | "type" | "type.builtin" | "type.definition" | "namespace" | "module" => {
            TokenKind::Kind
        }
        "property" | "field" | "variable.member" | "variable.parameter" => TokenKind::Property,
        "variable" => TokenKind::Variable,
        "variable.builtin" => TokenKind::Constant,
        "label" | "attribute" | "tag.attribute" => TokenKind::Attribute,
        "tag" => TokenKind::Tag,
        "operator" | "embedded" => TokenKind::Operator,
        "punctuation" | "punctuation.special" => TokenKind::Punctuation,
        "text.title" | "markup.heading" => TokenKind::Heading,
        "text.uri" | "markup.link.url" | "text.reference" | "markup.link.label" => TokenKind::Link,
        "text.emphasis" | "markup.italic" => TokenKind::Emphasis,
        "text.strong" | "markup.strong" => TokenKind::Strong,
        "markup.quote" => TokenKind::Comment,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Language {
    Rust,
    C,
    Cpp,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Json,
    Toml,
    Yaml,
    Markdown,
    MarkdownInline,
    Html,
    Css,
    Bash,
    Go,
    Nix,
    Ledger,
}

struct Grammar {
    language: TreeSitterLanguage,
    highlights: String,
    injections: &'static str,
}

impl Language {
    fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        Some(match name.as_str() {
            "rust" | "rs" => Language::Rust,
            "c" | "h" => Language::C,
            "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "h++" => Language::Cpp,
            "python" | "py" | "pyi" | "pyw" => Language::Python,
            "javascript" | "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "typescript" | "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            "json" | "jsonc" | "json5" => Language::Json,
            "toml" => Language::Toml,
            "yaml" | "yml" => Language::Yaml,
            "markdown" | "md" | "mkd" | "mdx" => Language::Markdown,
            "markdown_inline" => Language::MarkdownInline,
            "html" | "htm" | "xhtml" => Language::Html,
            "css" => Language::Css,
            "bash" | "sh" | "zsh" | "shell" | "console" => Language::Bash,
            "go" | "golang" => Language::Go,
            "nix" => Language::Nix,
            "ledger" | "hledger" => Language::Ledger,
            "text" | "txt" | "plain" | "plaintext" => return None,
            _ => return None,
        })
    }

    fn grammar(self) -> Grammar {
        let g =
            |language: TreeSitterLanguage, highlights: String, injections: &'static str| Grammar {
                language,
                highlights,
                injections,
            };
        match self {
            Language::Rust => g(
                tree_sitter_rust::LANGUAGE.into(),
                tree_sitter_rust::HIGHLIGHTS_QUERY.to_owned(),
                tree_sitter_rust::INJECTIONS_QUERY,
            ),
            Language::C => g(
                tree_sitter_c::LANGUAGE.into(),
                tree_sitter_c::HIGHLIGHT_QUERY.to_owned(),
                "",
            ),
            Language::Cpp => g(
                tree_sitter_cpp::LANGUAGE.into(),
                [
                    tree_sitter_c::HIGHLIGHT_QUERY,
                    tree_sitter_cpp::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                "",
            ),
            Language::Python => g(
                tree_sitter_python::LANGUAGE.into(),
                tree_sitter_python::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::JavaScript => g(
                tree_sitter_javascript::LANGUAGE.into(),
                [
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
            ),
            Language::TypeScript => g(
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                [
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
            ),
            Language::Tsx => g(
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                [
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
            ),
            Language::Json => g(
                tree_sitter_json::LANGUAGE.into(),
                tree_sitter_json::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::Toml => g(
                tree_sitter_toml_ng::LANGUAGE.into(),
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::Yaml => g(
                tree_sitter_yaml::LANGUAGE.into(),
                tree_sitter_yaml::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::Markdown => g(
                tree_sitter_md::LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.to_owned(),
                tree_sitter_md::INJECTION_QUERY_BLOCK,
            ),
            Language::MarkdownInline => g(
                tree_sitter_md::INLINE_LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_INLINE.to_owned(),
                tree_sitter_md::INJECTION_QUERY_INLINE,
            ),
            Language::Html => g(
                tree_sitter_html::LANGUAGE.into(),
                tree_sitter_html::HIGHLIGHTS_QUERY.to_owned(),
                tree_sitter_html::INJECTIONS_QUERY,
            ),
            Language::Css => g(
                tree_sitter_css::LANGUAGE.into(),
                tree_sitter_css::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::Bash => g(
                tree_sitter_bash::LANGUAGE.into(),
                tree_sitter_bash::HIGHLIGHT_QUERY.to_owned(),
                "",
            ),
            Language::Go => g(
                tree_sitter_go::LANGUAGE.into(),
                tree_sitter_go::HIGHLIGHTS_QUERY.to_owned(),
                "",
            ),
            Language::Nix => g(
                tree_sitter_nix::LANGUAGE.into(),
                tree_sitter_nix::HIGHLIGHTS_QUERY.to_owned(),
                tree_sitter_nix::INJECTIONS_QUERY,
            ),
            Language::Ledger => g(
                tree_sitter_ledger::LANGUAGE.into(),
                LEDGER_HIGHLIGHTS.to_owned(),
                "",
            ),
        }
    }
}

/// A language's grammar with its highlight and injection queries, compiled
/// once for the whole process by the worker thread.
struct Compiled {
    grammar: TreeSitterLanguage,
    highlights: Query,
    /// For each capture index of `highlights`, its token id or `NONE`.
    capture_ids: Vec<u16>,
    /// How specific each highlight pattern is (how long it is written).
    ranks: Vec<u32>,
    injections: Option<Query>,
}

type Table = Mutex<HashMap<Language, Option<Arc<Compiled>>>>;

fn compiled_table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(Table::default)
}

fn compile_language(language: Language) -> Option<Arc<Compiled>> {
    if let Some(cached) = compiled_table()
        .lock()
        .expect("syntax table lock")
        .get(&language)
    {
        return cached.clone();
    }
    let grammar = language.grammar();
    let compiled = (|| {
        let highlights = Query::new(&grammar.language, &grammar.highlights)
            .map_err(|error| {
                eprintln!("wiki-gui: {language:?} highlight query failed: {error}");
            })
            .ok()?;
        let capture_ids = highlights
            .capture_names()
            .iter()
            .map(|name| capture_token(name).map_or(NONE, TokenKind::id))
            .collect();
        let ranks = (0..highlights.pattern_count())
            .map(|index| {
                let text = &grammar.highlights[highlights.start_byte_for_pattern(index)
                    ..highlights.end_byte_for_pattern(index)];
                text.lines()
                    .map(|line| line.split(';').next().unwrap_or("").trim().len())
                    .sum::<usize>() as u32
            })
            .collect();
        let injections = (!grammar.injections.is_empty())
            .then(|| Query::new(&grammar.language, grammar.injections).ok())
            .flatten();
        Some(Arc::new(Compiled {
            grammar: grammar.language,
            highlights,
            capture_ids,
            ranks,
            injections,
        }))
    })();
    compiled_table()
        .lock()
        .expect("syntax table lock")
        .insert(language, compiled.clone());
    compiled
}

fn compiled_language(language: Language) -> Option<Option<Arc<Compiled>>> {
    compiled_table()
        .lock()
        .expect("syntax table lock")
        .get(&language)
        .cloned()
}

type Job = Box<dyn FnOnce() + Send>;

fn spawn(job: impl FnOnce() + Send + 'static) {
    static WORKER: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("folio-syntax".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .expect("a thread for syntax grammar compilation");
        Mutex::new(tx)
    });
    let _ = sender
        .lock()
        .expect("syntax worker lock")
        .send(Box::new(job));
}

type TokenRuns = Vec<(Range<usize>, TokenKind)>;

#[derive(Default)]
struct Cache {
    map: HashMap<(Language, u64), Rc<TokenRuns>>,
    order: VecDeque<(Language, u64)>,
}

impl Cache {
    fn insert(&mut self, key: (Language, u64), runs: Rc<TokenRuns>) {
        if self.map.contains_key(&key) {
            return;
        }
        self.map.insert(key, runs);
        self.order.push_back(key);
        if self.order.len() > KEPT
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
        }
    }
}

struct Runtime {
    ready: Signal<u64>,
    send: Arc<dyn Fn(Language) + Send + Sync>,
    asked: RefCell<HashSet<Language>>,
    cache: RefCell<Cache>,
    parsers: RefCell<HashMap<Language, Parser>>,
    styles: Vec<Rc<Style>>,
    /// Keeps the ready signal and UI channel alive for the thread even when
    /// the first view root that happened to call us is later dropped.
    _root: Owner,
}

impl Runtime {
    fn new() -> Self {
        let palette = SyntaxPalette::default();
        let ((ready, send, styles), root) = create_root(move || {
            let ready = signal(0u64);
            let sender = ui_channel(move |_language: Language| {
                ready.update(|count| *count += 1);
            });
            let send: Arc<dyn Fn(Language) + Send + Sync> = Arc::new(move |language| {
                sender.send(language);
            });
            let styles: Vec<Rc<Style>> = TOKEN_KINDS
                .iter()
                .map(|token| token.style(&palette))
                .collect();
            (ready, send, styles)
        });
        Self {
            ready,
            send,
            asked: RefCell::new(HashSet::new()),
            cache: RefCell::new(Cache::default()),
            parsers: RefCell::new(HashMap::new()),
            styles,
            _root: root,
        }
    }

    fn ask(&self, language: Language) {
        if !self.asked.borrow_mut().insert(language) {
            return;
        }
        let send = self.send.clone();
        spawn(move || {
            compile_language(language);
            send(language);
        });
    }

    fn parse_here(&self, language: Language, compiled: &Compiled, code: &str) -> Option<Tree> {
        let mut parsers = self.parsers.borrow_mut();
        let parser = parsers.entry(language).or_insert_with(|| {
            let mut parser = Parser::new();
            let _ = parser.set_language(&compiled.grammar);
            parser
        });
        parser.parse(code, None)
    }

    fn styles_for(&self, runs: &[(Range<usize>, TokenKind)]) -> Colors {
        runs.iter()
            .map(|(range, token)| (range.clone(), self.styles[token.id() as usize].clone()))
            .collect()
    }
}

thread_local! {
    static RUNTIME: Runtime = Runtime::new();
}

/// Bumps when an off-thread grammar has been compiled. Views that call
/// [`highlight`] while a grammar is still compiling read this signal through
/// the highlighter and re-render when the grammar becomes available.
pub(crate) fn ready() -> Signal<u64> {
    RUNTIME.with(|runtime| runtime.ready)
}

/// Test helper: how many grammar-ready notifications the UI has drained.
#[cfg(test)]
pub(crate) fn ready_count() -> u64 {
    RUNTIME.with(|runtime| runtime.ready.get_untracked())
}

/// Colours `code` for `language`, returning byte ranges in order.
pub(crate) fn highlight(language: &str, code: &str) -> Colors {
    if code.is_empty() || code.len() > SNIPPET_LIMIT {
        return Vec::new();
    }
    let name = language
        .trim_matches(|c| matches!(c, '{' | '}' | '.'))
        .split([',', ' '])
        .next()
        .unwrap_or("");
    let Some(language) = Language::from_name(name) else {
        return Vec::new();
    };
    let key = (language, hash_of(code));
    RUNTIME.with(|runtime| {
        let cached = runtime.cache.borrow().map.get(&key).cloned();
        if let Some(runs) = cached {
            return runtime.styles_for(&runs);
        }
        let compiled = match compiled_language(language) {
            Some(Some(compiled)) => compiled,
            Some(None) => return Vec::new(),
            None => {
                runtime.ask(language);
                let _ = runtime.ready.get();
                return Vec::new();
            }
        };
        let Some(tree) = runtime.parse_here(language, &compiled, code) else {
            return Vec::new();
        };
        let mut out = vec![NONE; code.len()];
        let mut cursor = QueryCursor::new();
        let range = 0..code.len();
        paint_tree(
            &mut cursor,
            &compiled,
            tree.root_node(),
            code,
            range.clone(),
            &mut out,
        );
        let mut waiting = false;
        paint_injections(
            &mut cursor,
            runtime,
            &compiled,
            &tree,
            code,
            range,
            &mut out,
            0,
            &mut waiting,
        );
        if waiting {
            let _ = runtime.ready.get();
        }
        let mut runs = Vec::new();
        let mut index = 0;
        while index < out.len() {
            let id = out[index];
            if id == NONE {
                index += 1;
                continue;
            }
            let mut end = index + 1;
            while end < out.len() && out[end] == id {
                end += 1;
            }
            if let Some(token) = TokenKind::from_id(id) {
                runs.push((index..end, token));
            }
            index = end;
        }
        let runs = Rc::new(runs);
        if !waiting {
            runtime.cache.borrow_mut().insert(key, runs.clone());
        }
        runtime.styles_for(&runs)
    })
}

fn hash_of(code: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    code.hash(&mut hasher);
    hasher.finish()
}

/// Paints the captures of a tree in `range`: from the outside in, and of the
/// captures of the same node the most specific pattern wins (the longest),
/// then the first.
#[allow(clippy::too_many_arguments)]
fn paint_tree(
    cursor: &mut QueryCursor,
    compiled: &Compiled,
    root: Node,
    text: &str,
    range: Range<usize>,
    out: &mut [u16],
) {
    let query = &compiled.highlights;
    let mut found: Vec<(usize, usize, usize, u16)> = Vec::new();
    cursor.set_byte_range(range.clone());
    let mut captures = cursor.captures(query, root, text.as_bytes());
    while let Some((matched, index)) = captures.next() {
        let capture = matched.captures()[*index];
        let id = compiled
            .capture_ids
            .get(capture.index as usize)
            .copied()
            .unwrap_or(NONE);
        if id == NONE {
            continue;
        }
        let (start, end) = (capture.node.start_byte(), capture.node.end_byte());
        if end <= range.start || start >= range.end || start == end {
            continue;
        }
        found.push((start, end, matched.pattern_index, id));
    }
    found.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then(b.1.cmp(&a.1))
            .then(rank(compiled, a.2).cmp(&rank(compiled, b.2)))
    });
    for (start, end, _, id) in found {
        let a = start.max(range.start) - range.start;
        let b = (end.min(range.end) - range.start).min(out.len());
        if a < b && a < out.len() {
            out[a..b].fill(id);
        }
    }
}

fn rank(compiled: &Compiled, pattern: usize) -> (u32, std::cmp::Reverse<usize>) {
    (
        compiled.ranks.get(pattern).copied().unwrap_or(0),
        std::cmp::Reverse(pattern),
    )
}

/// Follows tree-sitter injection queries for parts written in another
/// language, such as HTML script/style blocks or Nix indented-string shells.
#[allow(clippy::too_many_arguments)]
fn paint_injections(
    cursor: &mut QueryCursor,
    runtime: &Runtime,
    compiled: &Compiled,
    tree: &Tree,
    text: &str,
    range: Range<usize>,
    out: &mut [u16],
    depth: u32,
    waiting: &mut bool,
) {
    let Some(query) = &compiled.injections else {
        return;
    };
    if depth > MAX_INJECTION_DEPTH {
        return;
    }
    let found = injections(query, tree.root_node(), text, range.clone());
    for (name, content) in found {
        let name = name
            .trim_matches(|c| matches!(c, '{' | '}' | '.'))
            .split([',', ' '])
            .next()
            .unwrap_or("");
        let Some(language) = Language::from_name(name) else {
            continue;
        };
        let sub = match compiled_language(language) {
            Some(Some(compiled)) => compiled,
            Some(None) => continue,
            None => {
                *waiting = true;
                runtime.ask(language);
                continue;
            }
        };
        let start = range.start.max(content.start_byte);
        let end = range.end.min(content.end_byte);
        if start >= end {
            continue;
        }
        let mut parser = Parser::new();
        if parser.set_language(&sub.grammar).is_err()
            || parser.set_included_ranges(&[content]).is_err()
        {
            continue;
        }
        let Some(child_tree) = parser.parse(text, None) else {
            continue;
        };
        let child_range = start..end;
        let child_out = &mut out[start - range.start..end - range.start];
        paint_tree(
            cursor,
            &sub,
            child_tree.root_node(),
            text,
            child_range.clone(),
            child_out,
        );
        paint_injections(
            cursor,
            runtime,
            &sub,
            &child_tree,
            text,
            child_range,
            child_out,
            depth + 1,
            waiting,
        );
    }
}

/// The parts in other languages in `range`: the language's name and where it
/// is.
fn injections(
    query: &Query,
    root: Node,
    text: &str,
    range: Range<usize>,
) -> Vec<(String, tree_sitter::Range)> {
    let content = query.capture_index_for_name("injection.content");
    let language = query.capture_index_for_name("injection.language");
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range);
    let mut out = Vec::new();
    let mut matches = cursor.matches(query, root, text.as_bytes());
    while let Some(matched) = matches.next() {
        let mut name = query
            .property_settings(matched.pattern_index)
            .iter()
            .find(|property| &*property.key == "injection.language")
            .and_then(|property| property.value.as_deref().map(str::to_owned));
        let mut node = None;
        for capture in matched.captures() {
            if Some(capture.index) == language {
                name = Some(text[capture.node.byte_range()].to_owned());
            } else if Some(capture.index) == content {
                node = Some(capture.node);
            }
        }
        if let (Some(name), Some(node)) = (name, node)
            && node.start_byte() < node.end_byte()
        {
            out.push((name, node.range()));
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for_highlight(language: &str, code: &str) -> Colors {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            anti_webui::core::channel::pump();
            let colors = highlight(language, code);
            if !colors.is_empty() {
                return colors;
            }
            assert!(
                Instant::now() < deadline,
                "the {language} grammar did not produce colours in time"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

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
    fn every_builtin_language_compiles_and_colours_a_sample() {
        let samples = [
            ("rust", "fn main() { let value = 1; }"),
            ("c", "int main(void) { return 0; }"),
            ("cpp", "int main() { return 0; }"),
            ("python", "def total(items):\n    return len(items)"),
            ("javascript", "function greet(name) { return name; }"),
            (
                "typescript",
                "function greet(name: string): string { return name; }",
            ),
            ("tsx", "export const App = () => <div>Hello</div>;"),
            ("json", r#"{"title": "Folio", "tabs": 3}"#),
            ("toml", "title = \"Folio\"\n[tabs]\ncount = 3\n"),
            ("yaml", "title: Folio\ntabs: 3\n"),
            ("markdown", "# Title\n\n**bold**\n"),
            ("html", "<div class=\"card\">Hello</div>"),
            ("css", "body { color: red; }"),
            ("bash", "if true; then echo \"hello\"; fi"),
            ("go", "package main\nfunc main() {}"),
            (
                "nix",
                "{ pkgs ? import <nixpkgs> {} }:\nlet name = \"folio\"; in name",
            ),
            (
                "ledger",
                "; journal\n2026-12-24 * Coffee\n    Expenses:Food  $4.50\n    Assets:Cash\n",
            ),
        ];
        for (language, code) in samples {
            let colors = wait_for_highlight(language, code);
            assert!(
                colors.iter().any(|(range, style)| {
                    range.start < range.end
                        && style
                            .color
                            .is_some_and(|color| color != palette().background)
                }),
                "{language} produced no coloured tokens"
            );
        }
    }

    #[test]
    fn ledger_highlights_comments_amounts_accounts_and_multiline_blocks() {
        let code = "; a comment\n2026-01-01 * Payee  ; inline\n    Assets:Cash            $10.00\n    Expenses:Food\n\ncomment\n  a block comment\n  spanning lines\nend comment\n";
        let colors = wait_for_highlight("ledger", code);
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
    fn nix_highlights_let_attrs_interpolation_paths_and_comments() {
        let code = r#"{ pkgs ? import <nixpkgs> {} }:
let
  # greeting comment
  name = "folio";
  path = ./flake.nix;
  built = builtins.toString 42;
in {
  inherit name;
  message = "Hello ${name}!";
  value = built;
}
"#;
        let colors = wait_for_highlight("nix", code);
        let p = palette();
        let has = |color: Color| colors.iter().any(|(_, style)| style.color == Some(color));
        assert!(has(p.comment), "comment: {colors:?}");
        assert!(has(p.keyword), "let/in keyword: {colors:?}");
        assert!(has(p.string), "string: {colors:?}");
        assert!(has(p.number), "number: {colors:?}");
        assert!(has(p.constant), "builtins: {colors:?}");
        assert!(has(p.function), "builtin function: {colors:?}");
        assert!(has(p.property), "attrset property: {colors:?}");
        assert!(has(p.escape), "path: {colors:?}");
        assert!(has(p.variable), "variable: {colors:?}");
        assert!(has(p.punctuation), "punctuation/interpolation: {colors:?}");
        let start = code.find("${name}").expect("interpolation");
        let end = start + "${name}".len();
        let inside: Vec<Color> = colors
            .iter()
            .filter(|(range, _)| range.start >= start && range.end <= end)
            .filter_map(|(_, style)| style.color)
            .collect();
        assert!(
            inside.contains(&p.punctuation),
            "interpolation delimiter: {inside:?}"
        );
        assert!(
            inside.iter().any(|&color| {
                color == p.variable || color == p.property || color == p.operator
            }),
            "interpolation value: {inside:?}"
        );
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
        let colors = wait_for_highlight("rust", code);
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
