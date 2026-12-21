use super::*;

#[test]
fn editor_ops_use_utf16_selections() {
    let edit = toggle_bullet("あい".to_owned(), 2, 2);
    assert_eq!(edit.text, "- あい");
    assert_eq!(edit.start, 4);
    let edit = toggle_quote("".to_owned(), 0, 0);
    assert_eq!(edit.text, "> ");
}

#[test]
fn outline_moves_a_subtree() {
    let text = "- a\n  - a1\n- b".to_owned();
    let item = outline_item_at(text.clone(), 0).unwrap();
    assert!(outline_has_children(text.clone(), item.clone()));
    let edit = move_outline_item(text, 0, 0, false).unwrap();
    assert_eq!(edit.text, "- b\n- a\n  - a1");
}

#[test]
fn link_graph_resolves_and_frees() {
    let handle = link_graph_new(
        vec![
            PageRef {
                id: "a".into(),
                title: "A".into(),
                updated_at: 0,
            },
            PageRef {
                id: "b".into(),
                title: "B".into(),
                updated_at: 0,
            },
        ],
        HashMap::from([("a".to_owned(), "[[B]]".to_owned())]),
    );
    assert_eq!(
        link_graph_resolve(handle, "B".to_owned()).as_deref(),
        Some("b")
    );
    assert_eq!(link_graph_backlinks(handle, "b".to_owned()), vec!["a"]);
    link_graph_free(handle);
    assert!(link_graph_resolve(handle, "B".to_owned()).is_none());
}

/// CF-7 bounds the registry. A caller that holds more graphs than the bound
/// (the Kotlin side frees only when the finalizer runs) must still receive a
/// usable handle, so the registry evicts the least recently used entry instead
/// of refusing the new one.
#[test]
fn link_graph_registry_evicts_instead_of_refusing() {
    let mut handles = Vec::new();
    for index in 0..(MAX_GRAPHS + 2) {
        let id = format!("p{index}");
        let title = format!("T{index}");
        let handle = link_graph_new(
            vec![PageRef {
                id: id.clone(),
                title: title.clone(),
                updated_at: 0,
            }],
            HashMap::from([(id.clone(), String::new())]),
        );
        assert!(handle > 0, "the registry must not refuse a new graph");
        assert_eq!(link_graph_resolve(handle, title), Some(id));
        handles.push(handle);
    }
    for handle in handles {
        link_graph_free(handle);
    }
}

#[test]
fn templates_and_tables_round_trip() {
    assert_eq!(
        render_template(
            "{title} {today|%Y/%m/%d}".into(),
            "T".into(),
            "2026-12-01".into(),
            "2026-11-30".into(),
        ),
        "T 2026/12/01"
    );
    let out = replace_table_cells(
        "|a|b|".into(),
        vec![
            TableCellSpan { start: 1, end: 2 },
            TableCellSpan { start: 3, end: 4 },
        ],
        vec![vec!["A".into(), "B".into()]],
    )
    .unwrap();
    assert_eq!(out, "|A|B|");
}

#[test]
fn japanese_table_cells_use_utf16_spans() {
    let body = "| あ | い |\n|---|---|\n".to_owned();
    let document = parse_document(body.clone()).unwrap();
    let BlockKind::Table { rows, .. } = &document.blocks[0].kind else {
        panic!("expected table");
    };
    let spans = rows
        .iter()
        .flat_map(|row| {
            row.cells.iter().map(|cell| TableCellSpan {
                start: cell.start,
                end: cell.end,
            })
        })
        .collect();
    let out = replace_table_cells(body, spans, vec![vec!["A".into(), "I".into()]]).unwrap();
    assert_eq!(out, "| A | I |\n|---|---|\n");
}

#[test]
fn table_cell_spans_clamp_to_the_body() {
    let out = replace_table_cells(
        "| あ |".into(),
        vec![TableCellSpan {
            start: -5,
            end: 999,
        }],
        vec![vec!["x".into()]],
    );
    assert_eq!(out.as_deref(), Some("x"));
}

#[test]
fn japanese_fence_removal_uses_utf16_length() {
    let mut body = String::from("a\n");
    body.push_str("!```hledger\n");
    for line in 1..=10 {
        body.push_str(&format!("日本語の行{line}\n"));
    }
    body.push_str("```\n");
    let offsets = Utf16Offsets::new(&body);
    let document = parse_document(body.clone()).unwrap();
    let block = document
        .blocks
        .iter()
        .find(|block| {
            matches!(
                &block.kind,
                BlockKind::Embed {
                    embed: Embed::Fence { .. }
                }
            )
        })
        .expect("fence embed");
    // `Document` already reports UTF-16 offsets, as Kotlin passes them.
    let start = block.start;
    let end = block.end;
    let range = embed_removal_range(body.clone(), start, end - start).unwrap();
    assert_eq!((range.start, range.end), (start, end));
    let mut removed = body;
    removed.replace_range(offsets.byte_at(range.start)..offsets.byte_at(range.end), "");
    assert_eq!(removed, "a\n");
}

#[test]
fn highlight_ranges_are_utf16_and_land_on_characters() {
    assert_eq!(
        search_highlight("abc㈱".to_owned(), "株".to_owned()),
        vec![HighlightRange { start: 3, end: 4 }]
    );
    assert_eq!(
        search_highlight("ＡＢＣ".to_owned(), "abc".to_owned()),
        vec![HighlightRange { start: 0, end: 3 }]
    );
}
