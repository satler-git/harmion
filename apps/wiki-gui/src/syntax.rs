//! Reference boundary for the planned Tree-sitter syntax highlighting.
//!
//! The Folio editor still colours fenced blocks with the small token table in
//! [`crate::highlight`]. The `anti-webui` `code` feature and this
//! `CodeHighlighter` boundary are kept so the later replacement can reuse the
//! off-thread Tree-sitter highlighter without re-adding the dependency.

use super::*;

thread_local! {
    static CODE_HIGHLIGHTER: CodeHighlighter = CodeHighlighter::new(CodeTheme::dark());
}

#[allow(dead_code)]
fn highlighter() -> CodeHighlighter {
    CODE_HIGHLIGHTER.with(Clone::clone)
}
