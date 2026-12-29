use super::*;
use anti_webui::core::Ui;
use anti_webui::core::event::{Modifiers, PointerButton, WindowEvent};
use anti_webui::core::geometry::{PointF, Scale, SizeI};
use anti_webui::core::tree::{NodeId, NodeKind, with_doc};

fn page(id: &str, title: &str) -> PageCard {
    PageCard {
        id: id.to_owned(),
        title: title.to_owned(),
        excerpt: format!("{title} の抜粋"),
        image: None,
        missing: false,
    }
}

fn card(title: &str, excerpt: &str) -> Card {
    Card {
        title: title.to_owned(),
        excerpt: excerpt.to_owned(),
        image: None,
        anchor: false,
        missing: false,
    }
}

fn mount(cards: Vec<Card>) -> Ui {
    let mut ui = Ui::new(move || card_grid(cards.clone(), |_| {}));
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1440, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();
    ui
}

fn mount_region(rows: LinkRows, on_open: impl Fn(&str, LinkGesture) + 'static) -> Ui {
    let on_open = Rc::new(on_open);
    let mut ui = Ui::new(move || {
        let rows = rows.clone();
        let on_open = on_open.clone();
        link_region(
            move || rows.clone(),
            move |id, gesture| on_open(id, gesture),
        )
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1440, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();
    ui
}

/// Every text node under the root, in tree order.
fn texts() -> Vec<String> {
    with_doc(|d| {
        let mut out = Vec::new();
        let Some(root) = d.root else {
            return out;
        };
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if let NodeKind::Text(text) = &node.kind {
                out.push(text.text.trim_end().to_owned());
            }
            stack.extend(node.children.iter().rev().copied());
        }
        out
    })
}

fn find_text(wanted: &str) -> NodeId {
    with_doc(|d| {
        let root = d.root.expect("root");
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if let NodeKind::Text(text) = &node.kind
                && text.text.trim_end() == wanted
            {
                return id;
            }
            stack.extend(node.children.iter().copied());
        }
        panic!("no text node {wanted:?}");
    })
}

/// The fixed-size card that holds `title`.
fn card_root(title: &str) -> NodeId {
    let mut id = find_text(title);
    with_doc(|d| {
        loop {
            let node = &d.nodes[id];
            if node.rect.width == CARD_WIDTH as i32 && node.rect.height == CARD_HEIGHT as i32 {
                return id;
            }
            id = node.parent.expect("a card around the title");
        }
    })
}

fn children(id: NodeId) -> Vec<NodeId> {
    with_doc(|d| d.nodes[id].children.clone())
}

fn height(id: NodeId) -> i32 {
    with_doc(|d| d.nodes[id].rect.height)
}

fn top(id: NodeId) -> i32 {
    with_doc(|d| d.nodes[id].abs.y)
}

fn left(id: NodeId) -> i32 {
    with_doc(|d| d.nodes[id].abs.x)
}

fn click_with(ui: &mut Ui, id: NodeId, modifiers: Modifiers) {
    click_button(ui, id, PointerButton::Primary, modifiers);
}

fn click_button(ui: &mut Ui, id: NodeId, button: PointerButton, modifiers: Modifiers) {
    let point = with_doc(|document| {
        let rect = document.window_rect(id).expect("node laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button,
            pressed,
            modifiers,
            time: if pressed { 0 } else { 5 },
        });
    }
    ui.update();
}

#[test]
fn a_grid_renders_every_card_and_title() {
    let _ui = mount(vec![
        card("Alpha", "one"),
        card("Beta", "two"),
        card("Gamma", "three"),
    ]);
    let texts = texts();
    let titles: Vec<&String> = texts
        .iter()
        .filter(|text| matches!(text.as_str(), "Alpha" | "Beta" | "Gamma"))
        .collect();
    assert_eq!(titles, vec!["Alpha", "Beta", "Gamma"]);
    assert_eq!(
        texts.iter().filter(|text| **text == "one").count(),
        1,
        "{texts:?}"
    );
}

#[test]
fn an_empty_grid_renders_nothing() {
    let _ui = mount(Vec::new());
    assert!(texts().is_empty(), "{:?}", texts());
}

#[test]
fn an_image_card_puts_the_slot_between_title_and_excerpt() {
    let _ui = mount(vec![Card {
        title: "写真".to_owned(),
        excerpt: "短い抜粋".to_owned(),
        image: Some(CardImage {
            id: Some("a-1".to_owned()),
            bytes: None,
        }),
        anchor: false,
        missing: false,
    }]);
    let root = card_root("写真");
    let kids = children(root);
    assert_eq!(kids.len(), 3, "title, image slot, excerpt");
    let slot = kids[1];
    assert_eq!(height(slot), IMAGE_HEIGHT as i32);
    assert!(top(slot) > top(find_text("写真")));
    assert!(top(slot) < top(find_text("短い抜粋")));
}

fn backend_fade_nodes(root: NodeId) -> Vec<anti_webui::core::geometry::RectI> {
    with_doc(|d| {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if node.computed.background_image.is_some()
                && let Some(rect) = d.window_rect(id)
            {
                out.push(rect);
            }
            stack.extend(node.children.iter().copied());
        }
        out
    })
}

#[test]
fn the_fade_sits_at_the_bottom_of_the_content_only_when_the_excerpt_overflows() {
    let _short = mount(vec![card("短い", "短い抜粋")]);
    let short_root = card_root("短い");
    assert!(backend_fade_nodes(short_root).is_empty());

    let long_text = "長い抜粋の文章を何度も繰り返してカードの高さを超えるようにする。".repeat(8);
    let _long = mount(vec![card("長い", &long_text)]);
    let long_root = card_root("長い");
    let fades = backend_fade_nodes(long_root);
    assert_eq!(fades.len(), 1, "one fade for a clipped excerpt");
    let root_rect = with_doc(|d| d.window_rect(long_root).expect("card rect"));
    assert_eq!(
        fades[0].bottom(),
        root_rect.bottom() - CARD_PADDING as i32,
        "the fade ends at the content area's bottom edge, above the card padding"
    );
}

#[test]
fn an_empty_excerpt_card_renders_only_the_title() {
    let _ui = mount(vec![card("空ページ", "")]);
    let root = card_root("空ページ");
    assert_eq!(children(root), vec![find_text("空ページ")]);
}

#[test]
fn a_long_title_is_clamped_above_the_excerpt_without_overlap() {
    let long = "とても長いタイトルのカードでサムネイルと抜粋を押し下げないラベル".repeat(4);
    let _ui = mount(vec![card(&long, "抜粋テキスト")]);
    let shown = fit_title(&long);
    assert!(
        shown.ends_with('…'),
        "the long title is ellipsized: {shown:?}"
    );
    let title = find_text(&shown);
    let excerpt = find_text("抜粋テキスト");
    let card = card_root(&shown);
    let (title_rect, excerpt_rect, card_rect) = with_doc(|d| {
        (
            d.window_rect(title).expect("title laid out"),
            d.window_rect(excerpt).expect("excerpt laid out"),
            d.window_rect(card).expect("card laid out"),
        )
    });
    assert!(
        title_rect.height <= (TITLE_LINE * 2.0).ceil() as i32 + 2,
        "the title takes at most two lines: {title_rect:?}"
    );
    assert!(
        title_rect.bottom() <= excerpt_rect.y,
        "the excerpt starts below the title: {title_rect:?} vs {excerpt_rect:?}"
    );
    assert!(
        title_rect.bottom() <= card_rect.bottom(),
        "the title stays inside the card"
    );
}

#[test]
fn an_anchor_card_has_no_excerpt_and_no_colored_guide() {
    let _ui = mount(vec![Card {
        title: "固定費の見直し".to_owned(),
        excerpt: "これは出てはいけない".to_owned(),
        image: Some(CardImage {
            id: None,
            bytes: None,
        }),
        anchor: true,
        missing: false,
    }]);
    let title = find_text("固定費の見直し");
    let root = with_doc(|d| {
        let inner = d.nodes[title].parent.expect("the centered title box");
        d.nodes[inner].parent.expect("the anchor card")
    });
    let kids = children(root);
    assert_eq!(kids.len(), 1, "centered title only");
    with_doc(|d| {
        let node = &d.nodes[root];
        assert_eq!(node.computed.border_left_width, 0.0);
        assert_eq!(node.computed.radius_top_left, CARD_RADIUS);
        assert_eq!(node.computed.background, ACCENT_QUIET);
    });
    assert!(
        !texts().iter().any(|text| text == "これは出てはいけない"),
        "the anchor must not show an excerpt"
    );
}

#[test]
fn a_grid_wraps_after_the_six_columns_of_a_full_width_window() {
    let cards = (0..7)
        .map(|index| card(&format!("Card {index}"), ""))
        .collect();
    let _ui = mount(cards);
    let first = card_root("Card 0");
    let seventh = card_root("Card 6");
    assert_eq!(
        top(seventh),
        top(first) + CARD_HEIGHT as i32 + ROW_GAP as i32,
        "the seventh card starts a second row"
    );
}

#[test]
fn a_grid_centers_its_columns_and_keeps_partial_rows_left_aligned() {
    let cards: Vec<Card> = (0..2)
        .map(|index| card(&format!("Card {index}"), ""))
        .collect();
    let mut ui = Ui::new(move || card_grid(cards.clone(), |_| {}));
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1600, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();

    let first = card_root("Card 0");
    let second = card_root("Card 1");
    assert_eq!(grid_width(6), 1400.0);
    assert_eq!(left(first), 100, "the 1400px grid is centered in 1600px");
    assert_eq!(
        left(second),
        100 + CARD_WIDTH as i32 + COLUMN_GAP as i32,
        "a partial row stays left-aligned inside the centered grid"
    );
}

#[test]
fn a_link_region_centers_its_grid_like_the_home() {
    let rows = LinkRows {
        top: vec![page("t", "Top")],
        rows: vec![TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("c", "Child")],
        }],
    };
    let mut ui = Ui::new(move || {
        let rows = rows.clone();
        link_region(move || rows.clone(), |_, _| {})
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1600, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();
    let top = card_root("Top");
    let anchor = card_root("Via");
    let child = card_root("Child");
    assert_eq!(left(top), 100, "the link grid centers in the window");
    assert_eq!(left(anchor), left(top));
    assert!(left(child) > left(anchor));
}

#[test]
fn column_count_caps_at_six_and_drops_when_narrow() {
    assert_eq!(column_count(1440.0), 6);
    assert_eq!(column_count(4000.0), 6);
    assert_eq!(column_count(1200.0), 4);
    assert_eq!(column_count(700.0), 2);
    assert_eq!(column_count(200.0), 1);
    assert_eq!(column_count(0.0), 1);
}

#[test]
fn dedup_merges_mutual_links() {
    let direct = vec![page("a", "A"), page("b", "B")];
    let backlinks = vec![page("b", "B"), page("c", "C")];
    let rows = dedupe_links(&direct, &backlinks, &[]);
    let ids: Vec<&str> = rows.top.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
    assert!(rows.rows.is_empty());
}

#[test]
fn dedup_keeps_an_anchor_that_is_also_a_direct_link_in_the_top_row() {
    let direct = vec![page("a", "A"), page("via", "Via")];
    let two_hop = vec![TwoHopRow {
        anchor: page("via", "Via"),
        children: vec![page("child", "Child")],
    }];
    let rows = dedupe_links(&direct, &[], &two_hop);
    let ids: Vec<&str> = rows.top.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "via"]);
    assert_eq!(rows.rows[0].anchor.id, "via");
}

#[test]
fn dedup_keeps_top_row_pages_out_of_the_children() {
    let direct = vec![page("a", "A")];
    let two_hop = vec![TwoHopRow {
        anchor: page("via", "Via"),
        children: vec![page("a", "A"), page("b", "B")],
    }];
    let rows = dedupe_links(&direct, &[], &two_hop);
    let ids: Vec<&str> = rows.rows[0]
        .children
        .iter()
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(ids, vec!["b"]);
}

#[test]
fn dedup_drops_a_repeated_child() {
    let two_hop = vec![TwoHopRow {
        anchor: page("via", "Via"),
        children: vec![page("b", "B"), page("b", "B")],
    }];
    let rows = dedupe_links(&[], &[], &two_hop);
    assert_eq!(rows.rows[0].children.len(), 1);
}

#[test]
fn dedup_keeps_anchors_out_of_other_rows_children() {
    let two_hop = vec![
        TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("other-via", "Other Via"), page("b", "B")],
        },
        TwoHopRow {
            anchor: page("other-via", "Other Via"),
            children: vec![page("c", "C")],
        },
    ];
    let rows = dedupe_links(&[], &[], &two_hop);
    assert_eq!(
        rows.rows[0]
            .children
            .iter()
            .map(|page| page.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b"],
        "another row's anchor is not repeated as a child"
    );
    assert_eq!(rows.rows[1].children[0].id, "c");
    assert_eq!(rows.rows.len(), 2);
}

#[test]
fn dedup_drops_a_row_with_no_children_and_keeps_its_anchor_in_top() {
    let direct = vec![page("a", "A"), page("via", "Via")];
    let two_hop = vec![TwoHopRow {
        anchor: page("via", "Via"),
        children: vec![page("a", "A"), page("via", "Via")],
    }];
    let rows = dedupe_links(&direct, &[], &two_hop);
    assert!(rows.rows.is_empty(), "a row with no children is dropped");
    assert_eq!(
        rows.top
            .iter()
            .map(|page| page.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "via"],
        "the via is a direct link, so it stays in the top row"
    );
}

#[test]
fn card_clicks_report_the_modifier_gesture() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    let mut ui = Ui::new(move || {
        let sink = sink.clone();
        card_grid_with_gesture(
            || vec![card("Alpha", "")],
            move |index, gesture| sink.borrow_mut().push((index, gesture)),
        )
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1440, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();

    let card_node = card_root("Alpha");
    click_with(&mut ui, card_node, Modifiers::default());
    click_with(&mut ui, card_node, Modifiers::PRIMARY);
    click_with(&mut ui, card_node, Modifiers::PRIMARY.with_shift());
    click_with(&mut ui, card_node, Modifiers::default().with_shift());
    click_button(
        &mut ui,
        card_node,
        PointerButton::Middle,
        Modifiers::default(),
    );

    assert_eq!(
        *opened.borrow(),
        vec![
            (0, LinkGesture::Current),
            (0, LinkGesture::Background),
            (0, LinkGesture::NewTab),
            (0, LinkGesture::SendToWindow),
            (0, LinkGesture::Background),
        ]
    );
}

#[test]
fn a_middle_click_on_a_card_keeps_focus_and_opens_a_background_tab() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    let control_ref = node_ref();
    let mut ui = Ui::new(move || {
        let sink = sink.clone();
        div()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .child(div().size(40.0_f32).focusable().node_ref(control_ref))
            .child(card_grid_with_gesture(
                || vec![card("Alpha", "")],
                move |index, gesture| sink.borrow_mut().push((index, gesture)),
            ))
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1440, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();
    let control = control_ref.get().expect("focusable control");
    control_ref.focus();
    ui.update();
    assert_eq!(with_doc(|d| d.state.focused), Some(control));

    let card_node = card_root("Alpha");
    click_button(
        &mut ui,
        card_node,
        PointerButton::Middle,
        Modifiers::default(),
    );

    assert_eq!(
        with_doc(|d| d.state.focused),
        Some(control),
        "a middle click on a card must not move or clear focus"
    );
    assert_eq!(opened.borrow().as_slice(), &[(0, LinkGesture::Background)]);
}

#[test]
fn two_hop_anchor_and_children_wrap_as_one_grid_from_the_left_edge() {
    let children: Vec<PageCard> = (0..7)
        .map(|index| page(&format!("c{index}"), &format!("Child {index}")))
        .collect();
    let rows = LinkRows {
        top: vec![page("t", "Top")],
        rows: vec![TwoHopRow {
            anchor: page("via", "Via"),
            children,
        }],
    };
    let _ui = mount_region(rows, |_, _| {});

    let top_card = card_root("Top");
    let anchor = card_root("Via");
    let first_child = card_root("Child 0");
    let fifth_child = card_root("Child 4");
    let sixth_child = card_root("Child 5");
    let seventh_child = card_root("Child 6");

    assert_eq!(left(anchor), left(top_card));
    assert_eq!(
        top(anchor),
        top(top_card) + CARD_HEIGHT as i32 + GROUP_GAP as i32,
        "the 2-hop group is separated from the top links by the wider group gap"
    );
    assert!(left(first_child) > left(anchor));
    assert_eq!(
        top(fifth_child),
        top(anchor),
        "the anchor and five children fill line 1"
    );
    assert_eq!(
        top(sixth_child),
        top(anchor) + CARD_HEIGHT as i32 + ROW_GAP as i32,
        "the sixth child starts the wrapped line"
    );
    assert_eq!(
        left(sixth_child),
        left(anchor),
        "the wrapped line starts at the grid's left edge"
    );
    assert_eq!(
        left(seventh_child),
        left(anchor) + CARD_WIDTH as i32 + COLUMN_GAP as i32
    );
    assert_eq!(top(seventh_child), top(sixth_child));
}

#[test]
fn an_empty_link_region_renders_nothing() {
    let _ui = mount_region(
        LinkRows {
            top: Vec::new(),
            rows: Vec::new(),
        },
        |_, _| {},
    );
    assert!(texts().is_empty(), "{:?}", texts());
}

#[test]
fn link_region_clicks_report_the_page_id_and_gesture() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    let rows = LinkRows {
        top: vec![page("top-page", "Top Page")],
        rows: vec![TwoHopRow {
            anchor: page("via-page", "Via Page"),
            children: vec![page("child-page", "Child Page")],
        }],
    };
    let mut ui = mount_region(rows, move |id, gesture| {
        sink.borrow_mut().push((id.to_owned(), gesture));
    });

    click_with(&mut ui, card_root("Top Page"), Modifiers::default());
    click_with(&mut ui, card_root("Via Page"), Modifiers::PRIMARY);
    click_with(
        &mut ui,
        card_root("Child Page"),
        Modifiers::default().with_shift(),
    );

    assert_eq!(
        *opened.borrow(),
        vec![
            ("top-page".to_owned(), LinkGesture::Current),
            ("via-page".to_owned(), LinkGesture::Background),
            ("child-page".to_owned(), LinkGesture::SendToWindow),
        ]
    );
}

#[test]
fn an_image_card_uses_a_tall_contained_thumbnail_and_keeps_its_excerpt() {
    let bytes: Arc<[u8]> = Arc::from(vec![0u8; 1].into_boxed_slice());
    let _ui = mount(vec![Card {
        title: "写真".to_owned(),
        excerpt: "短い抜粋".to_owned(),
        image: Some(CardImage {
            id: Some("a-1".to_owned()),
            bytes: Some(bytes),
        }),
        anchor: false,
        missing: false,
    }]);
    let root = card_root("写真");
    let slot = children(root)[1];
    assert_eq!(height(slot), IMAGE_HEIGHT as i32);
    assert!(
        height(slot) >= 120,
        "the thumbnail band is tall enough to recognize the image"
    );
    let image = with_doc(|d| {
        let mut stack = vec![slot];
        while let Some(id) = stack.pop() {
            if matches!(d.nodes[id].kind, NodeKind::Image(_)) {
                return id;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        panic!("the thumbnail image is drawn");
    });
    with_doc(|d| {
        assert_eq!(
            d.nodes[image].computed.object_fit,
            ObjectFit::Contain,
            "the whole thumbnail is shown instead of a centered cover crop"
        );
    });
    assert!(
        texts().iter().any(|text| text == "短い抜粋"),
        "the excerpt stays visible"
    );
}

#[test]
fn a_missing_card_has_no_sub_label_and_keeps_only_its_title() {
    let _ui = mount(vec![Card {
        title: "新しい項目".to_owned(),
        excerpt: String::new(),
        image: None,
        anchor: false,
        missing: true,
    }]);
    let root = card_root("新しい項目");
    assert_eq!(children(root).len(), 1, "the title is the whole card");
    assert!(
        !texts().iter().any(|text| text == "未作成"),
        "missing cards are distinguished by title colour alone"
    );
    let title = find_text("新しい項目");
    with_doc(|d| {
        assert_eq!(d.nodes[title].computed.color, MISSING);
    });
}

#[test]
fn a_scrapbox_excerpt_keeps_bullets_indent_newlines_and_six_line_cap() {
    let _ui = mount(vec![card(
        "スクラップ",
        "- 親項目\n  - 子項目\n    - 孫項目\n通常段落\n- 二つ目\n- 三つ目\n- 六つ目\n- 七つ目",
    )]);
    let texts = texts();
    for expected in ["親項目", "子項目", "孫項目", "通常段落", "二つ目", "三つ目"]
    {
        assert!(
            texts.iter().any(|text| text == expected),
            "missing {expected}: {texts:?}"
        );
    }
    assert!(
        !texts
            .iter()
            .any(|text| text == "六つ目" || text == "七つ目"),
        "the card uses at most six source lines: {texts:?}"
    );
    assert_eq!(
        texts.iter().filter(|text| text.as_str() == "•").count(),
        5,
        "each bullet line gets one quiet marker"
    );
    let x_of = |label: &str| {
        let node = find_text(label);
        with_doc(|d| d.window_rect(node).expect("laid out").x)
    };
    assert_eq!(x_of("子項目") - x_of("親項目"), 9);
    assert_eq!(x_of("孫項目") - x_of("子項目"), 9);
    assert!(
        x_of("通常段落") < x_of("親項目"),
        "plain prose has no marker or indentation"
    );
    let label_node = find_text("親項目");
    let bullet = with_doc(|d| {
        let parent = d.nodes[label_node].parent.expect("row");
        d.nodes[parent]
            .children
            .first()
            .copied()
            .expect("bullet glyph")
    });
    with_doc(|d| {
        assert_eq!(
            d.nodes[bullet].computed.color, TEXT_FAINT,
            "the bullet uses the quiet text-faint tone"
        );
    });
}

#[test]
fn card_tasks_render_quiet_checkboxes_and_drop_the_source_markers() {
    let _ui = mount(vec![card("タスク", "- [ ] todo\n- [x] done\n- plain")]);
    let all = texts();
    for expected in ["todo", "done", "plain"] {
        assert!(all.iter().any(|text| text == expected), "{all:?}");
    }
    assert!(
        !all.iter()
            .any(|text| text.contains("[ ]") || text.contains("[x]")),
        "the checkbox marker is removed from the line text: {all:?}"
    );
    assert_eq!(
        all.iter().filter(|text| text.as_str() == "•").count(),
        1,
        "only the plain bullet keeps the bullet dot"
    );
    let task_box = |label: &str| {
        let text = find_text(label);
        let row = with_doc(|d| d.nodes[text].parent.expect("task row"));
        let slot = children(row)[0];
        children(slot)[0]
    };
    let unchecked = task_box("todo");
    let checked = task_box("done");
    let todo = find_text("todo");
    let done = find_text("done");
    let rect = |id| {
        with_doc(|d| {
            let r = d.window_rect(id).expect("laid out");
            (r.x, r.y, r.width, r.height)
        })
    };
    with_doc(|d| {
        let node = &d.nodes[unchecked];
        assert_eq!(
            node.computed.border_color, CONTROL_BORDER,
            "the open task draws a quiet outline"
        );
        assert_eq!(node.computed.border_left_width, 1.0);
        assert!(node.computed.background.is_transparent());
        assert_eq!(node.computed.radius_top_left, RADIUS_ROUND);
    });
    with_doc(|d| {
        let node = &d.nodes[checked];
        assert_eq!(
            node.computed.background, ACCENT,
            "the completed task uses the accent face"
        );
        assert_eq!(node.computed.radius_top_left, RADIUS_ROUND);
        let check = d
            .nodes
            .iter()
            .filter_map(|(_, node)| match &node.kind {
                NodeKind::Text(text) if text.text == icons::CHECK.ch.to_string() => {
                    Some(node.computed.color)
                }
                _ => None,
            })
            .next();
        assert_eq!(check, Some(BG), "the completed task draws its check");
    });
    let box_rect = rect(unchecked);
    let checked_rect = rect(checked);
    assert_eq!((box_rect.2, box_rect.3), (12, 12), "12px check box");
    assert_eq!(
        (checked_rect.2, checked_rect.3),
        (12, 12),
        "the completed box keeps the same size"
    );
    let todo_rect = rect(todo);
    let gap = todo_rect.0 - (box_rect.0 + box_rect.2);
    assert!(
        (gap - 6).abs() <= 1,
        "the checkbox sits 6px before the text: {gap}"
    );
    let box_center = box_rect.1 as f32 + box_rect.3 as f32 * 0.5;
    let text_center = todo_rect.1 as f32 + todo_rect.3 as f32 * 0.5;
    assert!(
        (box_center - text_center).abs() <= 1.5,
        "the box centers on the first text line: box {box_center}, text {text_center}"
    );
    with_doc(|d| {
        assert_eq!(
            d.nodes[todo].computed.color, TEXT_MUTED,
            "an open task keeps the normal excerpt tone"
        );
        assert_eq!(
            d.nodes[done].computed.color, TEXT_FAINT,
            "a completed task mutes its text"
        );
    });
}

#[test]
fn a_long_bullet_hangs_under_its_text_column_without_ellipsis() {
    let long = "長い箇条書きの本文を何度も繰り返して必ず複数行へ折り返させる。".repeat(6);
    let excerpt = format!("- {long}");
    let _ui = mount(vec![card("折り返し", &excerpt)]);
    let node = find_text(&long);
    let rect = with_doc(|d| d.window_rect(node).expect("laid out"));
    let root = card_root("折り返し");
    let card_rect = with_doc(|d| d.window_rect(root).expect("card"));
    assert!(
        rect.height > (LINE_EXCERPT * EXCERPT_SIZE).ceil() as i32 + 2,
        "the long bullet wraps onto several lines: {rect:?}"
    );
    assert!(
        rect.x >= card_rect.x + CARD_PADDING as i32 + 12,
        "wrapped lines align under the bullet's text column: {rect:?}"
    );
    assert!(
        !texts().iter().any(|text| text.contains('…')),
        "no ellipsis is appended to a clipped excerpt"
    );
}

#[test]
fn an_image_card_shrinks_the_band_for_long_excerpts_before_fading() {
    let bytes: Arc<[u8]> = Arc::from(vec![0u8; 1].into_boxed_slice());
    let excerpt = "- 一行目\n- 二行目\n- 三行目\n- 四行目\n- 五つ目";
    let _ui = mount(vec![Card {
        title: "画像付き".to_owned(),
        excerpt: excerpt.to_owned(),
        image: Some(CardImage {
            id: Some("a-1".to_owned()),
            bytes: Some(bytes),
        }),
        anchor: false,
        missing: false,
    }]);
    let root = card_root("画像付き");
    let slot = children(root)[1];
    let slot_height = height(slot);
    assert!(
        slot_height < IMAGE_HEIGHT as i32 && slot_height >= IMAGE_MIN_HEIGHT as i32,
        "the image band gives height back to the excerpt: {slot_height}"
    );
    for expected in ["一行目", "二行目", "三行目", "四行目", "五つ目"] {
        assert!(
            texts().iter().any(|text| text == expected),
            "missing {expected}"
        );
    }
    let fades = backend_fade_nodes(root);
    assert_eq!(
        fades.len(),
        1,
        "the remaining excerpt overflow fades at the bottom"
    );
}
