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
    let graph = LinkGraphHandle::new(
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
    assert_eq!(graph.resolve("B".to_owned()).as_deref(), Some("b"));
    assert_eq!(graph.backlinks("b".to_owned()), vec!["a"]);
}

/// UniFFI objects own their graph until the last reference is dropped. Creating
/// more objects than the old registry bound must never invalidate a live one.
#[test]
fn many_live_link_graphs_stay_usable() {
    let mut graphs = Vec::new();
    for index in 0..10 {
        let id = format!("p{index}");
        let title = format!("T{index}");
        let graph = LinkGraphHandle::new(
            vec![PageRef {
                id: id.clone(),
                title: title.clone(),
                updated_at: 0,
            }],
            HashMap::from([(id.clone(), String::new())]),
        );
        graphs.push((graph, title, id));
    }
    for (graph, title, id) in graphs {
        assert_eq!(graph.resolve(title), Some(id));
    }
}

#[test]
fn rewrite_title_links_keeps_ids_and_code() {
    let rewritten = rewrite_title_links(
        "[[Old]] [[Old|alias]] ![[Old]] [[id:abc|Old]] `[[Old]]`".into(),
        "Old".into(),
        "New".into(),
    )
    .unwrap();
    assert!(rewritten.contains("[[New]] [[New|alias]] ![[New]]"));
    assert!(rewritten.contains("[[id:abc|Old]]"));
    assert!(rewritten.contains("`[[Old]]`"));
}

#[test]
fn link_completion_preserves_alias_and_skips_code() {
    let completion = link_completion("see [[Target|alias]]".into(), 10).unwrap();
    assert_eq!(completion.query, "Targ");
    assert!(matches!(completion.part, LinkCompletionPart::Target));
    let edit = apply_link_completion(
        "see [[Target|alias]]".into(),
        completion.start,
        completion.end,
        completion.part,
        completion.embed,
        completion.closed,
        "New".into(),
    );
    assert_eq!(edit.text, "see [[New|alias]]");

    assert!(link_completion("`[[foo`".into(), 6).is_none());
    assert!(link_completion("```\n[[foo\n```".into(), 9).is_none());
}

#[test]
fn completion_rank_uses_core_tie_breaks() {
    let candidates = vec![
        LinkCompletionCandidate {
            id: "a".into(),
            title: "Alpha".into(),
            updated_at: 1,
            link_count: 0,
        },
        LinkCompletionCandidate {
            id: "b".into(),
            title: "Alpine".into(),
            updated_at: 2,
            link_count: 0,
        },
    ];
    let ranked = rank_link_candidates(candidates, "Al".into(), 2);
    assert_eq!(ranked[0].id, "b", "more recently updated wins the tie");
}

#[test]
fn daily_helpers_match_the_core_boundary() {
    assert_eq!(daily_start_hour(Some(" 6 ".into())), 6);
    assert_eq!(daily_start_hour(Some("7".into())), 0);
    assert_eq!(daily_date_for_time("2026-12-22".into(), 4, 5), "2026-12-21");
    assert_eq!(
        daily_priority_match(
            Some("daily".into()),
            Some("2026-12-01".into()),
            None,
            "x".into(),
            "2026-12-01".into(),
        ),
        3
    );
    assert_eq!(
        daily_priority_match(
            Some("weekly".into()),
            Some("2026-12-02".into()),
            None,
            "2026-12-01".into(),
            "2026-12-01".into(),
        ),
        0
    );
}

#[test]
fn template_now_is_explicit() {
    let rendered = render_template(
        "{now|%H:%M}".into(),
        "T".into(),
        "2026-12-01".into(),
        "2026-11-30".into(),
        Some("2026-12-01 04:30:00".into()),
    );
    assert_eq!(rendered, "04:30");
}

#[test]
fn select_collection_applies_the_core_limit_hidden_and_ancestors() {
    let candidates = vec![
        CollectionCandidate {
            id: "a".into(),
            kinds: vec!["wiki".into()],
            attributes: vec![],
        },
        CollectionCandidate {
            id: "b".into(),
            kinds: vec!["wiki".into()],
            attributes: vec![],
        },
        CollectionCandidate {
            id: "c".into(),
            kinds: vec!["wiki".into()],
            attributes: vec![],
        },
    ];
    let selection = select_collection(
        vec![CollectionTerm::Kind {
            name: "wiki".into(),
        }],
        candidates,
        vec!["a".into()],
        1,
    );
    assert_eq!(selection.ids, vec!["b"]);
    assert_eq!(selection.hidden, 1);
}

#[test]
fn templates_and_tables_round_trip() {
    assert_eq!(
        render_template(
            "{title} {today|%Y/%m/%d}".into(),
            "T".into(),
            "2026-12-01".into(),
            "2026-11-30".into(),
            None,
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
