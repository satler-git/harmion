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
                aliases: vec![],
                content_type: "page".into(),
                created_at: 0,
            },
            PageRef {
                id: "b".into(),
                title: "B".into(),
                updated_at: 0,
                aliases: vec![],
                content_type: "page".into(),
                created_at: 0,
            },
        ],
        HashMap::from([("a".to_owned(), "[[B]]".to_owned())]),
    );
    assert_eq!(graph.resolve("B".to_owned()).as_deref(), Some("b"));
    assert_eq!(graph.backlinks("b".to_owned()), vec!["a"]);
}

#[test]
fn link_graph_shares_alias_bare_id_and_missing_rules() {
    let target = "a".repeat(64);
    let pages = vec![
        PageRef {
            id: target.clone(),
            title: "Target".into(),
            updated_at: 0,
            aliases: vec!["別名".into(), "Unique".into()],
            content_type: "page".into(),
            created_at: 10,
        },
        PageRef {
            id: "other".into(),
            title: "Other".into(),
            updated_at: 0,
            aliases: vec!["別名".into()],
            content_type: "page".into(),
            created_at: 20,
        },
        PageRef {
            id: "source".into(),
            title: "Source".into(),
            updated_at: 0,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 30,
        },
        PageRef {
            id: "third".into(),
            title: "Third".into(),
            updated_at: 0,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 40,
        },
    ];
    let bodies = HashMap::from([
        (
            "source".to_owned(),
            format!("[[別名]] [[id:{target}]] [[{target}]] [[Unique]] [[Shared]]"),
        ),
        ("other".to_owned(), "[[Unique]]".to_owned()),
        ("third".to_owned(), "[[Shared]]".to_owned()),
    ]);
    let graph = LinkGraphHandle::new(pages, bodies);
    assert_eq!(graph.resolve("別名".into()), None);
    assert_eq!(
        graph.candidates("別名".into()),
        vec!["a".repeat(64), "other".into()]
    );
    assert_eq!(graph.resolve(format!("id:{target}")), Some(target.clone()));
    assert_eq!(graph.resolve(target.clone()), Some(target.clone()));
    assert_eq!(graph.resolve("Unique".into()), Some(target.clone()));
    assert_eq!(
        graph.resolve_node("Shared".into()),
        Some("missing:Shared".to_owned())
    );
    assert_eq!(graph.backlinks(target.clone()), vec!["other", "source"]);
    assert_eq!(graph.resolve("unknown".into()), None);
    let related = graph.related("source".into(), 10);
    assert!(
        related
            .iter()
            .any(|entry| entry.page == "third" && entry.via == "missing:Shared"),
        "{related:?}"
    );
}

#[test]
fn link_graph_title_and_alias_indexes_exclude_non_pages() {
    let pages = vec![
        PageRef {
            id: "p".into(),
            title: "Shared".into(),
            updated_at: 0,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 0,
        },
        PageRef {
            id: "s".into(),
            title: "Shared".into(),
            updated_at: 0,
            aliases: vec!["SnippetAlias".into()],
            content_type: "snippet".into(),
            created_at: 0,
        },
        PageRef {
            id: "att".into(),
            title: "Image".into(),
            updated_at: 0,
            aliases: vec![],
            content_type: "attachment".into(),
            created_at: 0,
        },
    ];
    let graph = LinkGraphHandle::new(
        pages,
        HashMap::from([(
            "source".to_owned(),
            "[[Shared]] [[Image]] [[s]] [[id:att]] [[SnippetAlias]]".to_owned(),
        )]),
    );
    assert_eq!(graph.resolve("Shared".into()), Some("p".to_owned()));
    assert_eq!(graph.title_candidates("Shared".into()), vec!["p"]);
    assert_eq!(graph.resolve("Image".into()), None);
    assert_eq!(graph.resolve("SnippetAlias".into()), None);
    assert_eq!(
        graph.resolve_node("Image".into()),
        Some("missing:Image".into())
    );
    assert_eq!(graph.resolve("s".into()), Some("s".to_owned()));
    assert_eq!(graph.resolve("id:att".into()), Some("att".to_owned()));
    assert_eq!(graph.resolve("att".into()), Some("att".to_owned()));
}

#[test]
fn link_graph_orders_same_title_candidates_by_created_at_then_id() {
    let pages = vec![
        PageRef {
            id: "z".into(),
            title: "Same".into(),
            updated_at: 999,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 1,
        },
        PageRef {
            id: "y".into(),
            title: "Same".into(),
            updated_at: 0,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 2,
        },
        PageRef {
            id: "a".into(),
            title: "Same".into(),
            updated_at: 500,
            aliases: vec![],
            content_type: "page".into(),
            created_at: 2,
        },
    ];
    let graph = LinkGraphHandle::new(pages, HashMap::new());
    assert_eq!(
        graph.title_candidates("Same".into()),
        vec!["z", "a", "y"],
        "oldest creation first even when the update times are reversed, then Content ID"
    );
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
                aliases: vec![],
                content_type: "page".into(),
                created_at: 0,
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
fn link_graph_apply_delta_returns_a_new_snapshot_without_breaking_the_old_one() {
    let page = |id: &str, title: &str, content_type: &str| PageRef {
        id: id.into(),
        title: title.into(),
        updated_at: 0,
        aliases: Vec::new(),
        content_type: content_type.into(),
        created_at: 0,
    };
    let old = LinkGraphHandle::new(
        vec![page("a", "A", "page"), page("b", "B", "page")],
        HashMap::from([
            ("a".to_owned(), "[[B]]".to_owned()),
            ("b".to_owned(), "".to_owned()),
        ]),
    );
    let updated = old.apply_delta(
        vec![
            PageUpdate {
                id: "b".into(),
                title: "Renamed".into(),
                updated_at: 2,
                aliases: vec!["別名".into()],
                content_type: "page".into(),
                created_at: 0,
                body: "[[c]]".to_owned(),
            },
            PageUpdate {
                id: "c".into(),
                title: "C".into(),
                updated_at: 1,
                aliases: Vec::new(),
                content_type: "page".into(),
                created_at: 0,
                body: String::new(),
            },
        ],
        vec!["a".into()],
    );

    assert_eq!(old.resolve("B".into()), Some("b".into()));
    assert_eq!(old.backlinks("b".into()), vec!["a"]);
    assert_eq!(updated.resolve("Renamed".into()), Some("b".into()));
    assert_eq!(updated.resolve("別名".into()), Some("b".into()));
    assert_eq!(updated.resolve("A".into()), None);
    assert_eq!(updated.backlinks("c".into()), vec!["b"]);
    assert_eq!(updated.links_of("a".into()), Vec::<String>::new());

    let rebuilt = LinkGraphHandle::new(
        vec![page("b", "Renamed", "page"), page("c", "C", "page")],
        HashMap::from([
            ("b".to_owned(), "[[c]]".to_owned()),
            ("c".to_owned(), String::new()),
        ]),
    );
    assert_eq!(
        updated.resolve("Renamed".into()),
        rebuilt.resolve("Renamed".into())
    );
    assert_eq!(updated.backlinks("c".into()), rebuilt.backlinks("c".into()));
    let left: Vec<_> = updated
        .related("b".into(), 10)
        .into_iter()
        .map(|entry| (entry.page, entry.via, entry.weight))
        .collect();
    let right: Vec<_> = rebuilt
        .related("b".into(), 10)
        .into_iter()
        .map(|entry| (entry.page, entry.via, entry.weight))
        .collect();
    assert_eq!(left, right);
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

#[test]
fn table_structure_edits_round_trip_through_ffi_with_japanese_cells() {
    let table = "| 項目 | 値 |\n| --- | --- |\n| りんご | 100 |\n";
    let inserted = insert_table_row(
        table.into(),
        TableCellPos { row: 1, col: 1 },
        RowPosition::Below,
    )
    .unwrap();
    assert_eq!(inserted.focus, TableCellPos { row: 2, col: 1 });
    assert!(inserted.text.contains("| りんご | 100 |\n|  |  |"));
    let deleted = delete_table_row(inserted.text, TableCellPos { row: 2, col: 1 }).unwrap();
    assert_eq!(deleted.text, table);
    assert_eq!(deleted.focus, TableCellPos { row: 1, col: 1 });

    let added = insert_table_column(
        table.into(),
        TableCellPos { row: 1, col: 1 },
        ColumnPosition::Right,
    )
    .unwrap();
    assert_eq!(added.focus, TableCellPos { row: 1, col: 2 });
    assert!(added.text.contains("| 項目 | 値 |  |"));
    let removed = delete_table_column(added.text, TableCellPos { row: 1, col: 2 }).unwrap();
    assert_eq!(removed.text, table);

    let updated = update_table_cell(
        table.into(),
        TableCellPos { row: 1, col: 0 },
        "赤|青".into(),
    )
    .unwrap();
    assert!(updated.text.contains("| 赤\\|青 | 100 |"));
    let via_operation = edit_table(
        table.into(),
        TableCellPos { row: 1, col: 1 },
        TableOperation::SetCell {
            text: "みかん".into(),
        },
    )
    .unwrap();
    assert!(via_operation.text.contains("| りんご | みかん |"));

    assert!(
        edit_table(
            table.into(),
            TableCellPos { row: 0, col: 0 },
            TableOperation::InsertRowAbove,
        )
        .is_none()
    );
    assert!(
        insert_table_row(
            "| a |\n| --- |\n| 1 |".into(),
            TableCellPos { row: 0, col: 0 },
            RowPosition::Above,
        )
        .is_none()
    );
    assert!(
        delete_table_column(
            "| a |\n| --- |\n| 1 |".into(),
            TableCellPos { row: 1, col: 0 },
        )
        .is_none()
    );
    assert!(
        edit_table(
            table.into(),
            TableCellPos { row: -1, col: 0 },
            TableOperation::DeleteRow,
        )
        .is_none()
    );
}

#[test]
fn task_toggle_uses_utf16_offsets_and_shared_protected_blocks() {
    let text = "説明\n  - [ ] 買い物 🛒\n- plain\n```\n- [ ] fake\n```\n";
    let line_start = "説明\n".encode_utf16().count() as i32;
    let task = task_item_at(text.to_owned(), line_start).unwrap();
    assert_eq!(task.indent, 2);
    assert_eq!(task.start, line_start);
    assert_eq!(task.marker_start, line_start + 2);
    assert_eq!(task.checkbox_start, line_start + 5);
    assert_eq!(task.marker_end, line_start + 8);
    assert!(!task.checked);

    let toggle = toggle_task_at(text.to_owned(), line_start).unwrap();
    assert_eq!(toggle.start, line_start + 5);
    assert_eq!(toggle.end, line_start + 6);
    assert!(toggle.checked);

    let edit = toggle_task(text.to_owned(), line_start).unwrap();
    assert!(edit.text.starts_with("説明\n  - [x] 買い物 🛒\n"));
    assert_eq!(edit.start, line_start + 8);
    assert_eq!(edit.end, edit.start);

    let plain = text.find("- plain").unwrap();
    let plain_offset = text[..plain].encode_utf16().count() as i32;
    assert!(task_item_at(text.to_owned(), plain_offset).is_none());
    assert!(toggle_task(text.to_owned(), plain_offset).is_none());
    let fake = text.find("- [ ] fake").unwrap();
    let fake_offset = text[..fake].encode_utf16().count() as i32;
    assert!(task_item_at(text.to_owned(), fake_offset).is_none());
    assert!(toggle_task_at(text.to_owned(), fake_offset).is_none());

    let emoji = "🛒\n  - [ ] 日本語\n";
    let offset = "🛒\n".encode_utf16().count() as i32;
    let toggled = toggle_task(emoji.to_owned(), offset).unwrap();
    assert_eq!(toggled.text, "🛒\n  - [x] 日本語\n");
    assert_eq!(toggled.start, offset + 8);
}
