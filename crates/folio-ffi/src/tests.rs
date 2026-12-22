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

#[test]
fn list_controls_share_protected_block_rules() {
    // A list item whose only children are inside a protected code block has no
    // fold control, matching `fold_range` returning None.
    let code = "- parent\n  ```\n  - fake\n  ```\n- after\n".to_owned();
    let controls = visible_list_controls(code.clone(), vec![], vec![]);
    assert!(controls.iter().all(|control| !control.has_children));
    assert!(!controls.iter().any(|control| control.line_start == 0));
    // Task lines inside code/table/embed blocks are not task controls.
    let task = "- parent\n  ```\n  - [ ] fake\n  ```\n".to_owned();
    let controls = visible_list_controls(task.clone(), vec![], vec![]);
    assert!(controls.iter().all(|control| control.checked.is_none()));
    assert!(
        list_control_for_line(task, 0, vec![]).is_none(),
        "the parent has only protected children"
    );
}

#[test]
fn list_controls_use_utf16_offsets() {
    let text = "- あ\n  - い\n".to_owned();
    let controls = visible_list_controls(text.clone(), vec![], vec![]);
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].line_start, 0);
    assert_eq!(controls[0].marker_start, 0);
    // `- あ\n` is 5 UTF-16 code units; the second line starts at 5.
    let child = list_control_for_line(text, 5, vec![]);
    assert!(child.is_none());
}
