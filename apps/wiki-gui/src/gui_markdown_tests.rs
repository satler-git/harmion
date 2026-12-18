use super::*;

#[test]
fn parses_headings_lists_tables_and_embeds() {
    let body = "# Title\n\n## Section\n\n- one\n- two\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n!```rust|code||abc\n```\n";
    let blocks = parse_markdown(body, "Title");
    assert!(
        blocks
            .iter()
            .any(|block| matches!(block, MdBlock::Heading(2, title) if title == "Section"))
    );
    assert!(
        blocks
            .iter()
            .any(|block| matches!(block, MdBlock::List(false, items) if items == &["one", "two"]))
    );
    assert!(
        blocks
            .iter()
            .any(|block| matches!(block, MdBlock::Table(rows) if rows.len() == 2))
    );
    assert!(
        blocks
            .iter()
            .any(|block| matches!(block, MdBlock::Embed(id) if id == "abc"))
    );
}

#[test]
fn strips_wiki_links_without_trailing_brackets() {
    assert_eq!(strip_inline("see [[p-goals|目標]] now"), "see 目標 now");
    assert_eq!(strip_inline("[[p-home]]"), "p-home");
    assert_eq!(strip_inline("**bold** and `code`"), "bold and code");
}

#[test]
fn splits_wiki_blocks_out_of_markdown() {
    let body = "# Title\n\nintro\n\n## Section\n\ntext\n\n```rust\nfn main() {}\n```\n\n!```ledger||abc\n```\n\n![[p-home]]\n";
    let segments = split_segments(body, "Title");
    assert!(
        segments
            .iter()
            .any(|segment| matches!(segment, BodySegment::Heading(2, title) if title == "Section"))
    );
    assert!(
        segments.iter().any(
            |segment| matches!(segment, BodySegment::Markdown(text) if text.contains("intro"))
        )
    );
    assert!(
        segments
            .iter()
            .any(|segment| matches!(segment, BodySegment::Code(language, _) if language == "rust"))
    );
    assert!(
        segments
            .iter()
            .any(|segment| matches!(segment, BodySegment::Embed(id) if id == "abc"))
    );
    assert!(
        segments
            .iter()
            .any(|segment| matches!(segment, BodySegment::Transclude(id) if id == "p-home"))
    );
}

#[test]
fn rewrites_wiki_links_for_markdown_view() {
    assert_eq!(
        wiki_links_to_markdown("[[p-goals|目標]] and [[p-home]]"),
        "[目標](wiki:p-goals) and [p-home](wiki:p-home)"
    );
}
