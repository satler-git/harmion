use super::*;

#[test]
fn parses_blocks_with_utf16_offsets() {
    let document = parse_document("# あ\n\n> a\n> b\n".to_owned()).unwrap();
    assert_eq!(document.blocks.len(), 2);
    assert!(matches!(
        document.blocks[0].kind,
        BlockKind::Heading { level: 1, .. }
    ));
    assert!(matches!(
        document.blocks[1].kind,
        BlockKind::Quote { ref text } if text == "a\nb"
    ));
    assert_eq!(document.blocks[1].start, 5);
}

#[test]
fn normalizes_bodies() {
    assert_eq!(normalize_body("text".to_owned()), "text\n");
    assert_eq!(normalize_body("".to_owned()), "\n");
}
