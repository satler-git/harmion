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

#[test]
fn outline_offsets_inside_a_character_do_not_panic() {
    // UTF-16 offset 1 is `é`, whose second byte is not a character boundary.
    // The line-end clamp must keep the outline walk off that boundary.
    let text = "aé\n".to_owned();
    let item = OutlineItem {
        start: 0,
        end: 1,
        indent: -1,
        marker_start: 0,
        content_start: 0,
        ordered: false,
    };
    assert!(!outline_has_children(text.clone(), item.clone()));
    assert_eq!(outline_subtree_end(text.clone(), item.clone()), 2);
    assert!(fold_range(text, item).is_none());
}
