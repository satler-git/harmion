use super::*;

#[test]
fn inline_offsets_are_utf16() {
    let spans = inline_spans("a **あ**".to_owned());
    let bold = spans
        .iter()
        .find(|span| matches!(span.kind, InlineKind::Text) && span.bold)
        .unwrap();
    assert_eq!((bold.start, bold.end), (4, 5));
}

#[test]
fn links_keep_raw_target_and_label() {
    let links = parse_links("[[A|B]] and `[[x]]`".to_owned());
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].raw, "A|B");
    assert_eq!(links[0].target, "A");
    assert_eq!(links[0].label.as_deref(), Some("B"));
}
