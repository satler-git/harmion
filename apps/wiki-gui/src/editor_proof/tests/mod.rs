use super::interpreter::MAX_INTERPRETER_RENDERED_LINES;
use super::*;
use crate::source::InterpreterDisplay;
use anti_webui::core::Ui;
use anti_webui::core::event::*;
use anti_webui::core::geometry::{PointF, RectI, Scale, SizeI};
use anti_webui::core::tree::{NodeId, NodeKind, with_doc};

fn mount(proof: Proof) -> Ui {
    mount_at_scale(proof, Scale(100))
}

fn mount_at_scale(proof: Proof, scale: Scale) -> Ui {
    let mut ui = Ui::new(move || proof_layout(proof.clone()));
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale,
    });
    ui.handle_event(WindowEvent::Focused(true));
    ui.update();
    ui
}

#[test]
fn table_horizontal_scroll_returns_to_left_at_every_scale() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
    );
    // A long page makes the table a nested scroller, whose children are
    // positioned by the scroll offset instead of a layer origin.
    let filler = (0..60)
        .map(|i| format!("段落{i}の本文"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let source = format!("{source}\n{filler}\n");
    for scale in [Scale(120), Scale(100), Scale(150), Scale(144), Scale(96)] {
        let proof = Proof::new();
        proof.source.set(source.clone());
        let mut ui = mount_at_scale(proof.clone(), scale);
        ui.update();
        let (scroll_node, track, max_scroll) = with_doc(|d| {
            let (id, node) = d
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.computed.overflow_x == Overflow::Scroll
                        && !matches!(node.kind, NodeKind::Edit(_))
                        && node.content_size.width > node.padding_abs().width
                })
                .expect("horizontal table scroller");
            let (track, _) = table_scrollbar_nodes(d).expect("custom scrollbar");
            (
                id,
                track,
                node.content_size.width - node.padding_abs().width,
            )
        });
        assert!(max_scroll > 0, "scale {scale:?} overflows");
        let pad_rect = with_doc(|d| {
            let node = &d.nodes[scroll_node];
            d.rect_to_window(node, node.padding_abs())
        });
        let table_center = PointF::new(
            pad_rect.x as f32 + pad_rect.width as f32 * 0.5,
            pad_rect.y as f32 + pad_rect.height as f32 * 0.5,
        );
        let track_rect = with_doc(|d| d.window_rect(track).expect("track"));
        let bar_point = PointF::new(
            track_rect.x as f32 + track_rect.width as f32 * 0.5,
            track_rect.y as f32 + track_rect.height as f32 * 0.5,
        );

        let assert_geometry = |ui: &mut Ui, label: &str| {
            ui.update();
            with_doc(|d| {
                let node = &d.nodes[scroll_node];
                let pad = d.rect_to_window(node, node.padding_abs());
                let field = proof.cells.borrow()[0].get().expect("first cell");
                let rect = d.window_rect(field).expect("cell laid out");
                assert_eq!(
                    rect.x,
                    pad.x - node.scroll.x,
                    "{label} at scale {scale:?}: painted cell follows the native scroll"
                );
                let padding = d.nodes[field].resolved.padding.left;
                assert_eq!(
                    padding,
                    d.scale.px(12.0),
                    "{label} at scale {scale:?}: cell padding is converted once"
                );
                let content = d.rect_to_window(&d.nodes[field], d.nodes[field].content_abs());
                if node.scroll.x == 0 {
                    assert_eq!(
                        content.x,
                        pad.x + padding,
                        "{label} at scale {scale:?}: the first cell's text starts at the viewport edge plus its padding"
                    );
                }
            });
        };
        let assert_left = |ui: &mut Ui, label: &str| {
            // Let `on_scrolled` mirror the native offset into the thumb.
            ui.update();
            assert_geometry(ui, label);
            with_doc(|d| {
                let node = &d.nodes[scroll_node];
                assert_eq!(
                    node.scroll.x, 0,
                    "{label} at scale {scale:?}: native scroll is zero"
                );
                let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
                let thumb_left = d.nodes[thumb].computed.translate_x;
                assert!(
                    thumb_left.abs() < 0.01,
                    "{label} at scale {scale:?}: the thumb is at the left edge, got {thumb_left}"
                );
            });
        };
        let scroll_event =
            |ui: &mut Ui, position: PointF, dx: f32, source: ScrollSource, time: u32| {
                ui.handle_event(WindowEvent::Scroll {
                    position,
                    delta_x: dx,
                    delta_y: 0.0,
                    modifiers: Modifiers::default(),
                    source,
                    phase: ScrollPhase::Single,
                    time,
                });
                ui.update();
            };

        // Wheel over the table content, right then left.
        scroll_event(&mut ui, table_center, 100_000.0, ScrollSource::Wheel, 0);
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "wheel right at scale {scale:?}"
        );
        assert_geometry(&mut ui, "wheel right");
        scroll_event(&mut ui, table_center, -100_000.0, ScrollSource::Wheel, 1);
        assert_left(&mut ui, "wheel left");

        // Wheel over the custom bar, right then left.
        scroll_event(&mut ui, bar_point, 100_000.0, ScrollSource::Wheel, 2);
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "bar wheel right at scale {scale:?}"
        );
        assert_geometry(&mut ui, "bar wheel right");
        scroll_event(&mut ui, bar_point, -100_000.0, ScrollSource::Wheel, 3);
        assert_left(&mut ui, "bar wheel left");

        // Small fractional touchpad deltas over the bar accumulate and
        // still reach the left edge instead of rounding each event away.
        for step in 0..10 {
            scroll_event(&mut ui, bar_point, 0.4, ScrollSource::Touchpad, 10 + step);
        }
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "fractional bar scroll right accumulates at scale {scale:?}"
        );
        assert_geometry(&mut ui, "fractional bar right");
        for step in 0..200 {
            scroll_event(&mut ui, bar_point, -0.4, ScrollSource::Touchpad, 100 + step);
        }
        assert_left(&mut ui, "fractional bar left");

        // Drag the thumb to the right, then back to the left edge.
        let drag = |ui: &mut Ui, from: PointF, to: PointF, time: u32| {
            press(ui, from, time);
            ui.handle_event(WindowEvent::PointerMoved {
                position: to,
                modifiers: Modifiers::default(),
            });
            release(ui, to, time + 5);
            ui.update();
        };
        let (track_rect, thumb_rect) = with_doc(|d| {
            let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
            (
                d.window_rect(track).expect("track"),
                d.window_rect(thumb).expect("thumb"),
            )
        });
        let y = track_rect.y as f32 + track_rect.height as f32 * 0.5;
        let thumb_center = PointF::new(thumb_rect.x as f32 + thumb_rect.width as f32 * 0.5, y);
        drag(
            &mut ui,
            thumb_center,
            PointF::new(track_rect.right() as f32 - 1.0, y),
            400,
        );
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "thumb drag right at scale {scale:?}"
        );
        assert_geometry(&mut ui, "thumb drag right");
        let thumb_rect = with_doc(|d| {
            let (_, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar");
            d.window_rect(thumb).expect("thumb")
        });
        let thumb_center = PointF::new(thumb_rect.x as f32 + thumb_rect.width as f32 * 0.5, y);
        drag(
            &mut ui,
            thumb_center,
            PointF::new(track_rect.x as f32, y),
            410,
        );
        assert_left(&mut ui, "thumb drag left");

        // Focusing a far cell scrolls the table right; moving focus back
        // to the first cell must restore the exact left edge.
        let start = cell_center(&proof, 5);
        click(&mut ui, start, 500);
        assert_eq!(
            focused_cell(&proof),
            Some(5),
            "clicking a visible cell focuses it at scale {scale:?}"
        );
        for column in 0..4 {
            let index = 5 + column;
            let end = cell_text(&proof, index).len();
            set_cell_caret(&proof, index, end, end);
            ui.update();
            named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
            assert_eq!(
                focused_cell(&proof),
                Some(index + 1),
                "right moves between cells at scale {scale:?}"
            );
        }
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "focus right cell scrolls at scale {scale:?}"
        );
        assert_geometry(&mut ui, "focus right cell");
        for index in (1..=9).rev() {
            set_cell_caret(&proof, index, 0, 0);
            ui.update();
            named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
        }
        assert_left(&mut ui, "focus back to the first cell");

        // Scrolling left by wheel while a cell stays focused also
        // returns the table to the exact left edge.
        scroll_event(&mut ui, table_center, 100_000.0, ScrollSource::Wheel, 600);
        assert!(
            with_doc(|d| d.nodes[scroll_node].scroll.x) > 0,
            "wheel right with a focused cell at scale {scale:?}"
        );
        scroll_event(&mut ui, table_center, -100_000.0, ScrollSource::Wheel, 601);
        assert_left(&mut ui, "wheel left with a focused cell");
    }
}

fn table_scrollbar_nodes(document: &anti_webui::core::tree::Document) -> Option<(NodeId, NodeId)> {
    let track_height = document.scale.px_min1(TABLE_SCROLLBAR_HIT_HEIGHT);
    let thumb_height = document.scale.px_min1(TABLE_SCROLLBAR_HEIGHT);
    document.nodes.iter().find_map(|(track, node)| {
        if !node.visible || node.rect.width <= 100 || node.rect.height != track_height {
            return None;
        }
        let thumb = node.children.iter().copied().find(|&child| {
            let thumb = &document.nodes[child];
            thumb.rect.height == thumb_height
                && matches!(thumb.computed.background, HAIRLINE_STRONG | CONTROL_BORDER)
        })?;
        Some((track, thumb))
    })
}

/// Mounts only the body editor with the in-place page-embed geometry, so
/// the shared editor path is exercised without the proof's side panel.
fn mount_embed_editor(proof: Proof) -> Ui {
    let Proof {
        source,
        editor,
        host,
        cells,
        resolver,
        folded: _,
        links: _,
    } = proof;
    let (sans, _) = crate::fonts();
    let sans = sans.clone();
    let titles = title_set(KNOWN_TITLES.iter().map(|title| (*title).to_owned()));
    let embeds: Rc<dyn EmbedResolver> = resolver;
    let opener: LinkOpener = Rc::new(|_: &LinkActivation| {});
    let mut ui = Ui::new(move || {
        let options = EditorOptions {
            base_depth: 2,
            path: "embed-test".to_owned(),
            caret_source_needs_focus: true,
            body_size: Some(TYPE_EMBED_BODY),
            body_line_height: Some(LINE_EMBED_BODY),
            ..Default::default()
        };
        div()
            .w_full()
            .h_full()
            .p(16.0_f32)
            .overflow_y_scroll()
            .child(editor_view(
                source,
                editor,
                host,
                cells.clone(),
                titles.clone(),
                embeds.clone(),
                opener.clone(),
                "embed-test",
                sans.as_str(),
                options,
            ))
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(100),
    });
    ui.handle_event(WindowEvent::Focused(true));
    ui.update();
    ui
}

fn press(ui: &mut Ui, p: PointF, time: u32) {
    ui.handle_event(WindowEvent::PointerButton {
        position: p,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
        time,
    });
}

fn release(ui: &mut Ui, p: PointF, time: u32) {
    ui.handle_event(WindowEvent::PointerButton {
        position: p,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::default(),
        time,
    });
}

fn click(ui: &mut Ui, p: PointF, time: u32) {
    press(ui, p, time);
    release(ui, p, time + 5);
    ui.update();
}

fn click_with(ui: &mut Ui, p: PointF, button: PointerButton, modifiers: Modifiers, time: u32) {
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: p,
            button,
            pressed,
            modifiers,
            time: if pressed { time } else { time + 5 },
        });
    }
    ui.update();
}

fn at(r: RectI, fx: f32, fy: f32) -> PointF {
    PointF::new(
        r.x as f32 + r.width as f32 * fx,
        r.y as f32 + r.height as f32 * fy,
    )
}

fn key(ui: &mut Ui, key: Key, text: Option<&str>, modifiers: Modifiers) {
    ui.handle_event(WindowEvent::Key(KeyEvent {
        key: key.clone(),
        text: text.map(Into::into),
        modifiers,
        pressed: true,
        repeat: false,
    }));
    ui.handle_event(WindowEvent::Key(KeyEvent {
        key,
        text: None,
        modifiers,
        pressed: false,
        repeat: false,
    }));
    ui.update();
}

fn typ(ui: &mut Ui, s: &str) {
    for c in s.chars() {
        let text = c.to_string();
        key(
            ui,
            Key::Character(text.clone()),
            Some(&text),
            Modifiers::default(),
        );
    }
}

fn named(ui: &mut Ui, named_key: NamedKey, modifiers: Modifiers) {
    key(ui, Key::Named(named_key), None, modifiers);
}

fn displayed_rows(proof: &Proof) -> Vec<String> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        d.nodes[host]
            .children
            .iter()
            .map(|&div| {
                let text = d.nodes[div]
                    .children
                    .first()
                    .copied()
                    .filter(|&child| d.nodes[child].is_text());
                match text.map(|child| &d.nodes[child].kind) {
                    Some(NodeKind::Text(t)) => t.text.trim_end_matches(' ').to_owned(),
                    _ => "<block>".to_owned(),
                }
            })
            .collect()
    })
}

fn cell_center(proof: &Proof, index: usize) -> PointF {
    let cell = proof.cells.borrow()[index];
    at(cell.rect().expect("table cell laid out"), 0.5, 0.5)
}

fn selection(proof: &Proof) -> (usize, usize) {
    proof.editor.with(|e| (e.anchor, e.focus)).expect("editor")
}

fn cell_selection(proof: &Proof, index: usize) -> (usize, usize) {
    let id = proof.cells.borrow()[index].get().expect("cell node");
    with_doc(|document| {
        let NodeKind::Edit(edit) = &document.nodes[id].kind else {
            panic!("cell is an edit");
        };
        (edit.anchor, edit.focus)
    })
}

fn cell_text(proof: &Proof, index: usize) -> String {
    let id = proof.cells.borrow()[index].get().expect("cell node");
    with_doc(|document| {
        let NodeKind::Edit(edit) = &document.nodes[id].kind else {
            panic!("cell is an edit");
        };
        edit.text.clone()
    })
}

fn set_cell_caret(proof: &Proof, index: usize, anchor: usize, focus: usize) {
    let id = proof.cells.borrow()[index].get().expect("cell node");
    with_doc(|document| {
        let Some(edit) = document.get_mut(id).and_then(|node| match &mut node.kind {
            NodeKind::Edit(edit) => Some(edit),
            _ => None,
        }) else {
            panic!("cell is an edit");
        };
        edit.select_range(anchor, focus);
        document.mark_paint();
    });
}

fn focused_cell(proof: &Proof) -> Option<usize> {
    let focused = with_doc(|document| document.state.focused);
    proof
        .cells
        .borrow()
        .iter()
        .position(|reference| reference.get() == focused)
}

fn focused_body(proof: &Proof) -> bool {
    with_doc(|document| document.state.focused) == proof.host.get()
}

fn middle_cell_offset(proof: &Proof, index: usize) -> usize {
    let id = proof.cells.borrow()[index].get().expect("cell node");
    with_doc(|document| {
        let NodeKind::Edit(edit) = &document.nodes[id].kind else {
            panic!("cell is an edit");
        };
        let mut ys: Vec<i32> = Vec::new();
        let mut offsets = Vec::new();
        for offset in 0..=edit.text.len() {
            if !edit.text.is_char_boundary(offset) {
                continue;
            }
            let y = edit
                .layout
                .caret_rect(
                    edit.to_display(offset),
                    anti_webui::core::text::Affinity::Downstream,
                    1,
                )
                .y;
            if ys.last() != Some(&y) {
                ys.push(y);
                offsets.push(offset);
            }
        }
        assert!(
            ys.len() >= 3,
            "the cell wraps into at least three visual lines: {ys:?}"
        );
        offsets[ys.len() / 2]
    })
}

fn caret_marked(marked: &str) -> (String, usize) {
    let caret = marked.find('|').expect("caret marker");
    let mut source = marked.to_owned();
    source.remove(caret);
    (source, caret)
}

fn press_undo(ui: &mut Ui) {
    key(ui, Key::Character("z".into()), None, Modifiers::PRIMARY);
}

fn start_preedit(ui: &mut Ui) {
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: Some(("にほ".into(), None)),
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
}

fn row_rect(proof: &Proof, index: usize) -> RectI {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row = d.nodes[host].children[index];
        d.window_rect(row).expect("row laid out")
    })
}

/// The rect of a plain line's text, which hugs the glyphs rather than the row.
fn line_text_rect(proof: &Proof, index: usize) -> RectI {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row = d.nodes[host].children[index];
        let text = d.nodes[row].children.first().copied().unwrap_or(row);
        d.window_rect(text).expect("line text laid out")
    })
}

/// The window x of a source byte's glyph on a row, accounting for the
/// raw-prefix line padding and the replaced marker boxes.
fn glyph_x(proof: &Proof, row: usize, source_byte: usize) -> i32 {
    use anti_webui::core::text::editor::RowLink;
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let text = d.nodes[row_id]
            .children
            .first()
            .copied()
            .expect("the row's text node");
        let node = &d.nodes[text];
        let NodeKind::Text(t) = &node.kind else {
            panic!("row text node");
        };
        let link: &RowLink = t.row.as_deref().expect("row link");
        let shown = link.to_display(source_byte);
        let rect = t
            .layout
            .caret_rect(shown, anti_webui::core::text::Affinity::Downstream, 1);
        let window_rect = d.window_rect(text).expect("text laid out");
        window_rect.x + rect.x
    })
}

/// Where the body text starts after the row's inline indentation/marker
/// boxes: the right edge of its last positive-width inline box.
#[allow(dead_code)]
fn body_start_x(proof: &Proof, row: usize) -> i32 {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let text = d.nodes[row_id]
            .children
            .first()
            .copied()
            .expect("the row's text node");
        d.nodes[text]
            .children
            .iter()
            .filter_map(|id| d.window_rect(*id))
            .filter(|rect| rect.width > 0)
            .map(|rect| rect.right())
            .max()
            .unwrap_or(d.window_rect(text).expect("text laid out").x)
    })
}

/// A point whose `offset_at` lands inside `range`, found by scanning the line.
fn point_in_line_range(proof: &Proof, index: usize, range: std::ops::Range<usize>) -> PointF {
    let rect = line_text_rect(proof, index);
    let mut fallback = at(rect, 0.0, 0.5);
    for step in 0..=200 {
        let point = PointF::new(
            rect.x as f32 + rect.width as f32 * (step as f32 / 200.0),
            rect.y as f32 + rect.height as f32 * 0.5,
        );
        if let Some(at) = proof.editor.offset_at(point) {
            if range.contains(&at) {
                return point;
            }
            fallback = point;
        }
    }
    fallback
}

fn text_nodes(proof: &Proof) -> Vec<String> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut texts = Vec::new();
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind {
                texts.push(t.text.clone());
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        texts
    })
}

fn hairline_bottom_lines(proof: &Proof) -> usize {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut count = 0;
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            let computed = &d.nodes[id].computed;
            let bar = computed.background == HAIRLINE_STRONG;
            let border =
                computed.border_bottom_width >= 1.0 && computed.border_color == HAIRLINE_STRONG;
            if bar || border {
                count += 1;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        count
    })
}

fn find_text_node(proof: &Proof, wanted: &str) -> Option<anti_webui::core::tree::NodeId> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text == wanted
            {
                return Some(id);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

fn row_text_node(proof: &Proof, row: usize) -> anti_webui::core::tree::NodeId {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        d.nodes[row_id]
            .children
            .iter()
            .copied()
            .find(|&child| d.nodes[child].is_text())
            .expect("row text node")
    })
}

/// The window y of a text node's first baseline.
fn text_first_baseline_y(node: anti_webui::core::tree::NodeId) -> f32 {
    with_doc(|d| {
        let rect = d.window_rect(node).expect("text laid out");
        let NodeKind::Text(t) = &d.nodes[node].kind else {
            panic!("text node");
        };
        let baseline = t
            .layout
            .layout
            .lines()
            .next()
            .expect("text has a line")
            .metrics()
            .baseline;
        rect.y as f32 + baseline
    })
}

fn text_font_family(proof: &Proof, wanted: &str) -> Option<String> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text.trim_end_matches(' ') == wanted
            {
                return Some(d.nodes[id].computed.font_family.0.to_string());
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

fn hover_at(ui: &mut Ui, point: PointF) {
    ui.handle_event(WindowEvent::PointerMoved {
        position: point,
        modifiers: Modifiers::default(),
    });
    ui.update();
}

fn leave(ui: &mut Ui) {
    ui.handle_event(WindowEvent::PointerLeft);
    ui.update();
}

fn advance_ui(ui: &mut Ui, millis: u64) {
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(millis));
    ui.update();
}

#[test]
fn typing_a_marker_wraps_ascii_and_japanese_selections() {
    for (label, source, selected) in [
        ("ascii", "before word after", "word"),
        ("japanese", "前 日本語 後", "日本語"),
    ] {
        for (typed, open, close) in [
            ("*", "*", "*"),
            ("`", "`", "`"),
            ("~", "~", "~"),
            ("[", "[", "]"),
            ("(", "(", ")"),
        ] {
            let proof = Proof::new();
            proof.source.set(source.to_owned());
            let mut ui = mount(proof.clone());
            let start = source.find(selected).unwrap();
            let end = start + selected.len();
            proof.host.focus();
            proof.editor.select(start, end);
            ui.update();

            typ(&mut ui, typed);

            let expected = format!(
                "{}{open}{selected}{close}{}",
                &source[..start],
                &source[end..]
            );
            assert_eq!(
                proof.source.get_untracked(),
                expected,
                "{label}: typing {typed:?} wraps the selection"
            );
            let caret = start + open.len() + selected.len();
            assert_eq!(
                selection(&proof),
                (start + open.len(), start + open.len() + selected.len()),
                "{label}: typing {typed:?} keeps the right inner range"
            );
            let text = proof.source.get_untracked();
            assert!(text[..caret].ends_with(selected), "{label}: {text}");
            assert!(text[caret..].starts_with(close), "{label}: {text}");
        }
    }
}

#[test]
fn pressing_bracket_twice_nests_a_link_around_the_selection() {
    let proof = Proof::new();
    let source = "前 選択 後";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("選択").unwrap();
    let end = start + "選択".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    typ(&mut ui, "[");
    assert_eq!(proof.source.get_untracked(), "前 [選択] 後");
    assert_eq!(
        selection(&proof),
        (start + 1, end + 1),
        "the inner text stays selected after the first bracket"
    );

    typ(&mut ui, "[");
    assert_eq!(proof.source.get_untracked(), "前 [[選択]] 後");
    assert_eq!(
        selection(&proof),
        (start + 2, end + 2),
        "the inner text stays selected after the second bracket"
    );
}

#[test]
fn typing_parenthesis_wraps_the_selection_and_undoes() {
    let proof = Proof::new();
    let source = "前 選択 後";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("選択").unwrap();
    let end = start + "選択".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    typ(&mut ui, "(");
    assert_eq!(proof.source.get_untracked(), "前 (選択) 後");
    assert_eq!(
        selection(&proof),
        (start + 1, end + 1),
        "the inner text stays selected inside the parentheses"
    );

    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(
        proof.source.get_untracked(),
        source,
        "one undo restores the selected source"
    );
}

#[test]
fn wrapped_selection_is_one_undo_step() {
    let proof = Proof::new();
    let source = "before word after";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("word").unwrap();
    let end = start + "word".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    typ(&mut ui, "*");
    assert_eq!(proof.source.get_untracked(), "before *word* after");

    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(
        proof.source.get_untracked(),
        source,
        "one undo restores what was selected"
    );
}

#[test]
fn ctrl_b_wraps_the_selection_like_star() {
    let proof = Proof::new();
    let source = "before word after";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("word").unwrap();
    let end = start + "word".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    key(
        &mut ui,
        Key::Character("b".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "before *word* after");
    assert_eq!(selection(&proof), (start + 1, start + 1 + "word".len()));
}

#[test]
fn typing_tilde_twice_wraps_a_selected_link_and_undoes() {
    let proof = Proof::new();
    let source = "前 [[honyahonya]] 後";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("[[honyahonya]]").unwrap();
    let end = start + "[[honyahonya]]".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    typ(&mut ui, "~");
    assert_eq!(
        proof.source.get_untracked(),
        "前 ~[[honyahonya]]~ 後",
        "the first tilde wraps the selection instead of replacing it"
    );
    assert_eq!(
        selection(&proof),
        (start + 1, end + 1),
        "the inner link stays selected for the second tilde"
    );

    typ(&mut ui, "~");
    assert_eq!(proof.source.get_untracked(), "前 ~~[[honyahonya]]~~ 後");
    assert_eq!(selection(&proof), (start + 2, end + 2));

    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "前 ~[[honyahonya]]~ 後");
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn pressing_star_twice_nests_bold_around_the_selection() {
    let proof = Proof::new();
    let source = "before word after";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("word").unwrap();
    let end = start + "word".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    typ(&mut ui, "*");
    assert_eq!(proof.source.get_untracked(), "before *word* after");
    assert_eq!(selection(&proof), (start + 1, end + 1));
    typ(&mut ui, "*");
    assert_eq!(proof.source.get_untracked(), "before **word** after");
    assert_eq!(selection(&proof), (start + 2, end + 2));
}

#[test]
fn markers_without_a_selection_auto_pair_around_the_caret() {
    for (typed, pair, source, caret) in [
        ("[", "[]", "ab", 1usize),
        ("(", "()", "ab", 1),
        ("*", "**", "", 0),
        ("`", "``", "", 0),
    ] {
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        typ(&mut ui, typed);
        let expected = format!("{}{pair}{}", &source[..caret], &source[caret..]);
        assert_eq!(
            proof.source.get_untracked(),
            expected,
            "typing {typed:?} inserts its pair"
        );
        assert_eq!(
            selection(&proof),
            (caret + 1, caret + 1),
            "the caret sits inside the pair"
        );
    }

    let proof = Proof::new();
    proof.source.set("ab".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();
    key(
        &mut ui,
        Key::Character("b".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "ab");
    assert_eq!(selection(&proof), (1, 1));
}

#[test]
fn modifier_combinations_do_not_wrap_the_selection() {
    let combos = [
        ("ctrl+[", Key::Character("[".into()), Modifiers::PRIMARY),
        (
            "alt+[",
            Key::Character("[".into()),
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
        ),
        (
            "ctrl+shift+b",
            Key::Character("b".into()),
            Modifiers {
                shift: true,
                ..Modifiers::PRIMARY
            },
        ),
    ];
    for (label, pressed, modifiers) in combos {
        let proof = Proof::new();
        let source = "before word after";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("word").unwrap();
        let end = start + "word".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        key(&mut ui, pressed, None, modifiers);
        assert_eq!(proof.source.get_untracked(), source, "{label}");
        assert_eq!(
            selection(&proof),
            (start, end),
            "{label}: the selection is preserved"
        );
    }
}

#[test]
fn marker_keys_that_type_other_text_insert_it_without_wrapping() {
    for (pressed, typed) in [("*", "x"), ("`", "y"), ("[", "“")] {
        let proof = Proof::new();
        let source = "before word after";
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        let start = source.find("word").unwrap();
        let end = start + "word".len();
        proof.host.focus();
        proof.editor.select(start, end);
        ui.update();

        key(
            &mut ui,
            Key::Character(pressed.into()),
            Some(typed),
            Modifiers::default(),
        );
        assert_eq!(
            proof.source.get_untracked(),
            format!("before {typed} after"),
            "a {pressed:?} key that types {typed:?} inserts its text"
        );
        let caret = start + typed.len();
        assert_eq!(selection(&proof), (caret, caret), "{pressed:?}");
    }
}

#[test]
fn table_cell_keys_do_not_wrap_the_main_editor_selection() {
    let proof = Proof::new();
    let source = "word\n\n| 名前 | 本文 |\n| :--- | :--- |\n| c | d |\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let start = source.find("word").unwrap();
    let end = start + "word".len();
    proof.host.focus();
    proof.editor.select(start, end);
    ui.update();

    let center = cell_center(&proof, 2);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (start, end));

    typ(&mut ui, "*");
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (start, end));

    typ(&mut ui, "[");
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (start, end));

    typ(&mut ui, "(");
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (start, end));

    named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let after = proof.source.get_untracked();
    assert!(after.contains("| *[( | d |"), "{after}");
    assert!(after.contains("word"), "{after}");
    assert!(!after.contains("*word*"), "{after}");
    assert_eq!(selection(&proof), (start, end));
}

#[test]
fn wiki_markers_hide_away_from_the_caret_and_expand_only_the_touched_element() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[2], "強調 と 斜体 と code、Folio と 未作成。",
        "markers are hidden on lines the caret is not on"
    );
    assert_eq!(
        rows[4], "箇条書き",
        "the source marker is replaced by a widget"
    );

    let source = proof.source.get_untracked();
    let bold = source.find("強調").unwrap();
    proof.editor.select(bold, bold);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[2], "**強調** と 斜体 と code、Folio と 未作成。",
        "only the element under the caret reveals its source"
    );

    let italic = source.find("斜体").unwrap();
    proof.editor.select(italic, italic);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[2], "強調 と *斜体* と code、Folio と 未作成。",
        "the previous element collapses again and the new one expands"
    );

    let code = source.find("code").unwrap();
    proof.editor.select(code, code);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[2], "強調 と 斜体 と `code`、Folio と 未作成。",
        "inline code reveals its backticks only while touched"
    );

    let folio = source.find("[[Folio]]").unwrap() + 2;
    proof.editor.select(folio, folio + "Folio".len());
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[2], "強調 と 斜体 と code、[[Folio]] と 未作成。",
        "a selection expands the selected link and leaves its neighbours rich"
    );
    assert_eq!(rows[7], "<block>", "the table is one block row");
}

#[test]
fn id_links_and_all_inline_kinds_stay_rich_away_from_the_caret() {
    let proof = Proof::new();
    let source = "前  **強調** と *斜体* と `code` と [[id:abc|表示名]] と ~~古い~~ 末尾\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();

    let tail = source.find("末尾").unwrap();
    proof.editor.select(tail, tail);
    ui.update();
    let rich = displayed_rows(&proof)[0].clone();
    assert_eq!(
        rich, "前  強調 と 斜体 と code と 表示名 と 古い 末尾",
        "editing another position keeps every inline element rich"
    );
    let row_struck = || {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let row = d.nodes[host].children[0];
            let text = d.nodes[row].children[0];
            let NodeKind::Text(t) = &d.nodes[text].kind else {
                panic!("row text node");
            };
            t.rich.as_ref().is_some_and(|rich| {
                rich.spans
                    .iter()
                    .any(|span| span.style.strikethrough == Some(true))
            })
        })
    };
    assert!(row_struck(), "strike stays styled");

    let link_start = source.find("[[id:abc|表示名]]").unwrap();
    let link_end = link_start + "[[id:abc|表示名]]".len();
    let label = source.find("表示名").unwrap();
    proof.editor.select(label, label);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "前  強調 と 斜体 と code と [[id:abc|表示名]] と 古い 末尾",
        "entering the id link reveals its raw source with no omission"
    );

    // While the link is expanded all of its source bytes map 1:1 onto the
    // display string, so the caret and selection stay on source offsets.
    proof.editor.select(link_start, link_end);
    ui.update();
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row = d.nodes[host].children[0];
        let text = d.nodes[row].children[0];
        let NodeKind::Text(t) = &d.nodes[text].kind else {
            panic!("row text node");
        };
        let link = t.row.as_ref().expect("row link");
        let base = link.to_display(link_start);
        for offset in link_start..=link_end {
            assert_eq!(
                link.to_display(offset) - base,
                offset - link_start,
                "byte {offset} maps 1:1 to the displayed source"
            );
        }
        let selected = link.selected.clone().expect("selection laid out");
        assert_eq!(link.to_source(selected.start), link_start);
        assert_eq!(link.to_source(selected.end), link_end);
    });
    assert!(
        row_struck(),
        "the untouched strikethrough keeps its style on its content"
    );

    let strike = source.find("古い").unwrap();
    proof.editor.select(strike, strike);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "前  強調 と 斜体 と code と 表示名 と ~~古い~~ 末尾",
        "the strikethrough element expands only itself"
    );

    let bold = source.find("強調").unwrap();
    proof.editor.select(bold, bold);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "前  **強調** と 斜体 と code と 表示名 と 古い 末尾",
        "the id link collapses back to its resolved title"
    );

    let italic = source.find("斜体").unwrap();
    proof.editor.select(italic, italic);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "前  強調 と *斜体* と code と 表示名 と 古い 末尾",
        "emphasis reveals its own markers"
    );

    let code = source.find("code").unwrap();
    proof.editor.select(code, code);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "前  強調 と 斜体 と `code` と 表示名 と 古い 末尾",
        "inline code reveals its backticks"
    );
}

#[test]
fn a_single_click_navigates_an_untouched_id_link_on_the_edited_line() {
    let proof = Proof::new();
    let source = "前  **太字** と [[id:abc|表示名]] 末尾\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let tail = source.find("末尾").unwrap();
    proof.editor.select(tail, tail);
    ui.update();
    assert!(
        displayed_rows(&proof)[0].contains("表示名")
            && !displayed_rows(&proof)[0].contains("id:abc"),
        "the link is rich before the click"
    );

    let label_start = source.find("表示名").unwrap();
    let point = point_in_line_range(&proof, 0, label_start..label_start + "表示名".len());
    click(&mut ui, point, 0);

    let opened = proof.links.borrow();
    assert_eq!(opened.len(), 1, "the first click opens the link");
    assert_eq!(opened[0].target, "id:abc");
    assert_eq!(opened[0].gesture, LinkGesture::Current);
}

#[test]
fn table_cell_edits_replace_only_the_cell_span() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let before = proof.source.get_untracked();
    assert!(before.contains("| [[Folio|表示名]] | 値 |"));

    let center = cell_center(&proof, 3);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "新しい値");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 新しい値 |"), "{after}");
    assert!(after.contains("| a \\| b | 空 |"), "{after}");

    // Editing a cell that contains a pipe escapes it when committing.
    let center = cell_center(&proof, 4);
    click(&mut ui, center, 100);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "x|y");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let after = proof.source.get_untracked();
    assert!(after.contains("| x\\|y | 空 |"), "{after}");
    assert!(after.contains("| 名前 | 本文 |"), "{after}");
}

#[test]
fn showing_the_table_toolbar_does_not_move_the_table_or_caret() {
    let proof = Proof::new();
    proof
        .source
        .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
    let mut ui = mount(proof.clone());
    ui.update();
    let before = proof.cells.borrow()[2].rect().expect("body cell laid out");

    click(&mut ui, cell_center(&proof, 2), 0);
    ui.update();

    let after = proof.cells.borrow()[2].rect().expect("body cell laid out");
    assert_eq!(
        after.y, before.y,
        "the floating toolbar must not shift the table or its caret"
    );
    assert_eq!(after.height, before.height);
    let toolbar_visible = with_doc(|d| {
        d.nodes
            .values()
            .any(|node| node.visible && matches!(node.kind, NodeKind::Svg(_)))
    });
    assert!(
        toolbar_visible,
        "focusing a cell shows the floating toolbar"
    );
}

#[test]
fn wide_tables_scroll_to_the_far_end_by_wheel_and_drag() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    let center = cell_center(&proof, 0);
    let (scroll_node, max_scroll) = with_doc(|d| {
        let (id, node) = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
                    && node.content_size.width > node.padding_abs().width
            })
            .expect("horizontal table scroller");
        (id, node.content_size.width - node.padding_abs().width)
    });
    assert!(max_scroll > 0, "the table is wider than its viewport");

    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: 100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    with_doc(|d| {
        assert_eq!(
            d.nodes[scroll_node].scroll.x, max_scroll,
            "a horizontal wheel reaches the far right edge"
        );
    });
    let rightmost = proof.cells.borrow()[9].rect().expect("rightmost cell");
    with_doc(|d| {
        let node = &d.nodes[scroll_node];
        let pad = d.rect_to_window(node, node.padding_abs());
        assert!(
            rightmost.right() <= pad.right() + 1,
            "the far-right cell is fully reachable: {rightmost:?} in {pad:?}"
        );
    });

    // Reset to the left, then drag the custom scrollbar thumb to the end.
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: -100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 10,
    });
    ui.update();
    with_doc(|d| {
        assert_eq!(d.nodes[scroll_node].scroll.x, 0, "the wheel resets left");
    });

    // Shift turns a vertical wheel into horizontal scrolling over the table.
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: 0.0,
        delta_y: 100_000.0,
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 15,
    });
    ui.update();
    with_doc(|d| {
        assert_eq!(
            d.nodes[scroll_node].scroll.x, max_scroll,
            "Shift+wheel scrolls the table horizontally"
        );
    });
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: -100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 18,
    });
    ui.update();
    let track = with_doc(|d| {
        table_scrollbar_nodes(d)
            .map(|(track, _)| d.window_rect(track).expect("scrollbar track laid out"))
            .expect("custom table scrollbar")
    });
    let y = track.y as f32 + track.height as f32 * 0.5;

    // Clicking the track past the thumb jumps to the end and updates the
    // native scroll offset the table paints and hit-tests with.
    let click_x = track.right() as f32 - 1.0;
    click(&mut ui, PointF::new(click_x, y), 20);
    ui.update();
    with_doc(|d| {
        assert_eq!(
            d.nodes[scroll_node].scroll.x, max_scroll,
            "a scrollbar track click past the thumb reaches the end"
        );
    });
    let thumb = with_doc(|d| {
        table_scrollbar_nodes(d)
            .and_then(|(_, thumb)| d.window_rect(thumb))
            .expect("scrollbar thumb laid out")
    });
    assert!(
        (thumb.right() as f32 - track.right() as f32).abs() <= 2.0,
        "the thumb reaches the right end after the track click: {thumb:?} in {track:?}"
    );

    // Reset left, then drag the thumb to the far right.
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: -100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 25,
    });
    ui.update();
    let thumb = with_doc(|d| {
        table_scrollbar_nodes(d)
            .and_then(|(_, thumb)| d.window_rect(thumb))
            .expect("scrollbar thumb laid out")
    });
    let thumb_center = thumb.x as f32 + thumb.width as f32 * 0.5;
    let start = PointF::new(thumb_center, y);
    let end = PointF::new(track.right() as f32 - 1.0, y);
    press(&mut ui, start, 30);
    ui.handle_event(WindowEvent::PointerMoved {
        position: end,
        modifiers: Modifiers::default(),
    });
    release(&mut ui, end, 35);
    ui.update();
    with_doc(|d| {
        assert_eq!(
            d.nodes[scroll_node].scroll.x, max_scroll,
            "dragging the thumb reaches the far right edge"
        );
    });
}

#[test]
fn bar_visible_table_scroll_does_not_layout_or_rebuild() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    let (scroll_node, track, thumb, root) = with_doc(|d| {
        let scroll_node = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
                    && node.content_size.width > node.padding_abs().width
            })
            .map(|(id, _)| id)
            .expect("horizontal table scroller");
        let (track, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar track and thumb");
        (scroll_node, track, thumb, d.root.expect("root"))
    });
    let cells_before: Vec<_> = proof
        .cells
        .borrow()
        .iter()
        .filter_map(|reference| reference.get())
        .collect();
    let center = cell_center(&proof, 0);

    // A layout pass would lay the track out again and replace this
    // deliberately impossible content size with the real one. The root is
    // included so a page-wide invalidation cannot slip past the check.
    let sentinel = SizeI::new(12345, 12345);
    with_doc(|d| {
        d.nodes[track].content_size = sentinel;
        d.nodes[root].content_size = sentinel;
    });

    let mut previous_x = with_doc(|d| d.nodes[scroll_node].scroll.x);
    let mut time = 0;
    for i in 0..8 {
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: 40.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Touchpad,
            phase: if i == 0 {
                ScrollPhase::Began
            } else {
                ScrollPhase::Moved
            },
            time,
        });
        time += 8;
        ui.update();
        let (x, measured) = with_doc(|d| {
            (
                d.nodes[scroll_node].scroll.x,
                (d.nodes[track].content_size, d.nodes[root].content_size),
            )
        });
        assert!(
            x > previous_x,
            "the horizontal scroll advances the table: {previous_x} -> {x}"
        );
        assert_eq!(
            measured,
            (sentinel, sentinel),
            "scrolling the bar-visible table must not run a layout pass"
        );
        previous_x = x;
    }
    let cells_after: Vec<_> = proof
        .cells
        .borrow()
        .iter()
        .filter_map(|reference| reference.get())
        .collect();
    assert_eq!(
        cells_after, cells_before,
        "scrolling must not rebuild the table nodes"
    );

    with_doc(|d| {
        let inner = d
            .scale
            .to_logical(d.nodes[scroll_node].padding_abs().width as f32);
        let content = d
            .scale
            .to_logical(d.nodes[scroll_node].content_size.width as f32);
        let max_scroll = table_max_scroll(inner, content);
        let scroll = d.scale.to_logical(d.nodes[scroll_node].scroll.x as f32);
        let track_width = d.scale.to_logical(d.nodes[track].rect.width as f32);
        let thumb_width = table_thumb_width(track_width, inner, content);
        let expected = if max_scroll > 0.0 {
            (track_width - thumb_width).max(0.0) * (scroll / max_scroll)
        } else {
            0.0
        };
        let actual = d.nodes[thumb].computed.translate_x;
        assert!(
            (actual - expected).abs() < 0.1,
            "the thumb's translate_x is the logical scrollbar position: {actual} vs {expected}"
        );
        let thumb_rect = d.window_rect(thumb).expect("thumb laid out");
        let track_rect = d.window_rect(track).expect("track laid out");
        let painted_left = d.scale.to_logical((thumb_rect.x - track_rect.x) as f32);
        assert!(
            (painted_left - expected).abs() <= 1.0,
            "the translated thumb paints at the expected logical position: {painted_left} vs {expected}"
        );
    });

    // Repeat with a focused cell: the scroll must still be layout-free.
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: -100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time,
    });
    ui.update();
    click(&mut ui, center, time + 10);
    assert_eq!(focused_cell(&proof), Some(0));
    with_doc(|d| {
        d.nodes[track].content_size = sentinel;
        d.nodes[root].content_size = sentinel;
    });
    previous_x = with_doc(|d| d.nodes[scroll_node].scroll.x);
    time += 20;
    for i in 0..6 {
        ui.handle_event(WindowEvent::Scroll {
            position: center,
            delta_x: 40.0,
            delta_y: 0.0,
            modifiers: Modifiers::default(),
            source: ScrollSource::Touchpad,
            phase: if i == 0 {
                ScrollPhase::Began
            } else {
                ScrollPhase::Moved
            },
            time,
        });
        time += 8;
        ui.update();
        let (x, measured) = with_doc(|d| {
            (
                d.nodes[scroll_node].scroll.x,
                (d.nodes[track].content_size, d.nodes[root].content_size),
            )
        });
        assert!(
            x > previous_x,
            "a focused cell still scrolls horizontally: {previous_x} -> {x}"
        );
        assert_eq!(
            measured,
            (sentinel, sentinel),
            "a focused cell must not make horizontal scrolling layout"
        );
        previous_x = x;
    }
}

#[test]
fn table_scrollbar_visual_thumb_and_color_states_are_paint_only() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();

    let (track, thumb, root, track_rect, thumb_rect) = with_doc(|d| {
        let (track, thumb) = table_scrollbar_nodes(d).expect("custom scrollbar track and thumb");
        (
            track,
            thumb,
            d.root.expect("root"),
            d.window_rect(track).expect("track laid out"),
            d.window_rect(thumb).expect("thumb laid out"),
        )
    });
    let (track_height, thumb_height) = with_doc(|d| {
        (
            d.scale.to_logical(track_rect.height as f32),
            d.scale.to_logical(thumb_rect.height as f32),
        )
    });
    assert!(
        (track_height - TABLE_SCROLLBAR_HIT_HEIGHT).abs() < 0.8,
        "the hit area is about 12px tall: {track_height}"
    );
    assert!(
        (thumb_height - TABLE_SCROLLBAR_HEIGHT).abs() < 0.8,
        "the visible thumb is 4px tall: {thumb_height}"
    );
    with_doc(|d| {
        assert_eq!(d.nodes[track].computed.background, Color::TRANSPARENT);
        assert_eq!(d.nodes[thumb].computed.background, HAIRLINE_STRONG);
    });

    let sentinel = SizeI::new(23456, 23456);
    let arm = |track: NodeId, root: NodeId| {
        with_doc(|d| {
            d.nodes[track].content_size = sentinel;
            d.nodes[root].content_size = sentinel;
        });
    };
    let measured = |track: NodeId, root: NodeId| {
        with_doc(|d| (d.nodes[track].content_size, d.nodes[root].content_size))
    };
    let thumb_color = || with_doc(|d| d.nodes[thumb].computed.background);

    arm(track, root);
    hover_at(
        &mut ui,
        PointF::new(
            track_rect.x as f32 + track_rect.width as f32 / 2.0,
            track_rect.y as f32 + track_rect.height as f32 / 2.0,
        ),
    );
    assert_eq!(thumb_color(), CONTROL_BORDER);
    assert_eq!(measured(track, root), (sentinel, sentinel));
    hover_at(&mut ui, PointF::new(2.0, 2.0));
    assert_eq!(thumb_color(), HAIRLINE_STRONG);
    assert_eq!(measured(track, root), (sentinel, sentinel));

    arm(track, root);
    press(
        &mut ui,
        PointF::new(
            thumb_rect.x as f32 + thumb_rect.width as f32 / 2.0,
            thumb_rect.y as f32 + thumb_rect.height as f32 / 2.0,
        ),
        100,
    );
    ui.update();
    assert_eq!(thumb_color(), CONTROL_BORDER);
    assert_eq!(measured(track, root), (sentinel, sentinel));
    release(
        &mut ui,
        PointF::new(
            thumb_rect.x as f32 + thumb_rect.width as f32 / 2.0,
            thumb_rect.y as f32 + thumb_rect.height as f32 / 2.0,
        ),
        110,
    );
    ui.update();
    hover_at(&mut ui, PointF::new(2.0, 2.0));
    assert_eq!(thumb_color(), HAIRLINE_STRONG);
    assert_eq!(measured(track, root), (sentinel, sentinel));

    click(&mut ui, cell_center(&proof, 0), 200);
    hover_at(&mut ui, PointF::new(2.0, 2.0));
    assert_eq!(
        thumb_color(),
        CONTROL_BORDER,
        "a focused table cell keeps the thumb on control-border"
    );
    proof.host.focus();
    ui.update();
    assert_eq!(
        thumb_color(),
        HAIRLINE_STRONG,
        "leaving the table restores the resting thumb color"
    );
}

#[test]
fn scrollbar_wheel_scrolls_horizontally_and_passes_vertical_scroll_through() {
    let long = "長い列のテキスト".repeat(30);
    let filler = (0..80)
        .map(|i| format!("段落{i}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n\n{filler}"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    let (scroll_node, track, page_scroll) = with_doc(|d| {
        let scroll_node = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
                    && node.content_size.width > node.padding_abs().width
            })
            .map(|(id, _)| id)
            .expect("horizontal table scroller");
        let (track, _) = table_scrollbar_nodes(d).expect("custom scrollbar track");
        let page_scroll = {
            let mut current = d.nodes[scroll_node].parent;
            loop {
                let id = current.expect("page vertical scroller");
                if d.nodes[id].computed.overflow_y == Overflow::Scroll {
                    break id;
                }
                current = d.nodes[id].parent;
            }
        };
        (scroll_node, track, page_scroll)
    });
    let (track_rect, page_can_scroll) = with_doc(|d| {
        let track = d.window_rect(track).expect("track laid out");
        let page = &d.nodes[page_scroll];
        (track, page.content_size.height > page.padding_abs().height)
    });
    assert!(page_can_scroll, "the long page can scroll vertically");
    let track_center = PointF::new(
        track_rect.x as f32 + track_rect.width as f32 * 0.5,
        track_rect.y as f32 + track_rect.height as f32 * 0.5,
    );

    let before = with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
    ui.handle_event(WindowEvent::Scroll {
        position: track_center,
        delta_x: 30.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Touchpad,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    let after_horizontal =
        with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
    assert_eq!(
        after_horizontal.0 - before.0,
        with_doc(|d| d.scale.px(d.scale.to_logical(30.0))),
        "a horizontal scroll over the bar is converted from physical to logical pixels and advances the table once"
    );
    assert_eq!(
        after_horizontal.1, before.1,
        "a horizontal scroll over the bar does not scroll the page vertically"
    );

    ui.handle_event(WindowEvent::Scroll {
        position: track_center,
        delta_x: 0.0,
        delta_y: 1.0,
        modifiers: Modifiers::default().with_shift(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 10,
    });
    ui.update();
    let after_shift = with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
    let expected_shift = with_doc(|d| {
        let physical =
            anti_webui::core::settings::settings().scroll.wheel_step * d.scale.as_f64() as f32;
        d.scale.px(d.scale.to_logical(physical))
    });
    assert_eq!(
        after_shift.0 - after_horizontal.0,
        expected_shift,
        "Shift+vertical wheel over the bar reaches the table once"
    );
    assert_eq!(
        after_shift.1, before.1,
        "Shift+vertical wheel is consumed as horizontal scrolling"
    );

    ui.handle_event(WindowEvent::Scroll {
        position: track_center,
        delta_x: 0.0,
        delta_y: 30.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Touchpad,
        phase: ScrollPhase::Single,
        time: 20,
    });
    ui.update();
    let after_vertical =
        with_doc(|d| (d.nodes[scroll_node].scroll.x, d.nodes[page_scroll].scroll.y));
    assert_eq!(
        after_vertical.0, after_shift.0,
        "a plain vertical scroll over the bar does not move the table horizontally"
    );
    assert!(
        after_vertical.1 > after_shift.1,
        "a plain vertical scroll over the bar passes through to the page"
    );
}

#[test]
fn scrolled_table_cells_hit_test_where_they_are_painted_and_hide_the_bar_when_narrow() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | 末尾 |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    let (scroll_node, max_scroll) = with_doc(|d| {
        let (id, node) = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
                    && node.content_size.width > node.padding_abs().width
            })
            .expect("horizontal table scroller");
        (id, node.content_size.width - node.padding_abs().width)
    });
    ui.handle_event(WindowEvent::Scroll {
        position: cell_center(&proof, 0),
        delta_x: 100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    with_doc(|d| {
        assert_eq!(d.nodes[scroll_node].scroll.x, max_scroll);
    });

    // Click the bottom-right corner of the last cell, inside the hidden
    // native scrollbar's grab zone: the click still places the caret at
    // the end of that cell's text.
    let cell = proof.cells.borrow()[9].rect().expect("last cell");
    let point = PointF::new(cell.right() as f32 - 4.0, cell.bottom() as f32 - 3.0);
    click(&mut ui, point, 10);
    let field = proof.cells.borrow()[9].get().expect("last cell field");
    with_doc(|d| {
        assert_eq!(d.state.focused, Some(field), "the clicked cell has focus");
        let caret = d.nodes[field].edit().expect("cell edit").selection_range();
        assert_eq!(caret.0, caret.1, "the click collapses the selection");
        assert!(
            caret.0 > 0,
            "the caret lands at the clicked end of the cell text"
        );
    });
    typ(&mut ui, "Z");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let after = proof.source.get_untracked();
    assert!(
        after.contains("末尾Z |"),
        "the edited cell commits: {after}"
    );

    let narrow = Proof::new();
    narrow
        .source
        .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
    let _ui = mount(narrow.clone());
    with_doc(|d| {
        let scroller = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
            })
            .map(|(_, node)| node)
            .expect("table viewport");
        assert!(
            scroller.content_size.width <= scroller.padding_abs().width,
            "the narrow table fits its viewport"
        );
        assert!(
            table_scrollbar_nodes(d).is_none(),
            "no scrollbar is shown when the columns fit"
        );
    });
}

#[test]
fn table_cells_clip_and_wrap_long_unbreakable_inline_code() {
    let token = "harmion_node_0123456789abcdef_long_unbreakable_token_v2".repeat(3);
    let source = format!(
        "| 左 | コード | 右 | 末尾 |\n| :--- | :--- | :--- | :--- |\n| a | `{token}` | b | c |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    let token_node = find_text_node(&proof, &token).expect("the inline code text is rendered");
    let field = proof.cells.borrow()[5].get().expect("body code cell");
    with_doc(|d| {
        let overlay = d.nodes[token_node].parent.expect("cell overlay");
        let wrapper = d.nodes[overlay].parent.expect("cell wrapper");
        assert_eq!(
            wrapper,
            d.nodes[field].parent.expect("field wrapper"),
            "the token belongs to the expected code cell"
        );
        let wrapper_rect = d.window_rect(wrapper).expect("cell wrapper laid out");
        let text_rect = d.window_rect(token_node).expect("token text laid out");
        assert_eq!(
            d.nodes[wrapper].computed.overflow_x,
            Overflow::Hidden,
            "the cell clips horizontal overflow"
        );
        assert_eq!(
            d.nodes[wrapper].computed.overflow_y,
            Overflow::Hidden,
            "the cell clips vertical overflow"
        );
        assert!(
            text_rect.right() <= wrapper_rect.right(),
            "a long token stays inside its own cell and never paints over the next column: {text_rect:?} in {wrapper_rect:?}"
        );
        assert!(
            text_rect.x >= wrapper_rect.x,
            "the wrapped text starts at the cell's left edge: {text_rect:?} in {wrapper_rect:?}"
        );
        assert!(
            text_rect.height > TYPE_SMALL.ceil() as i32 + 2,
            "the unbreakable token wraps onto more than one line: {text_rect:?}"
        );
        let NodeKind::Text(data) = &d.nodes[token_node].kind else {
            panic!("the token node is text");
        };
        assert!(
            data.layout.size().width <= text_rect.width,
            "the shaped line box is no wider than the laid-out text box"
        );
    });

    // The editing cell wraps and clips the same token instead of letting
    // it escape the cell while focused.
    click(&mut ui, cell_center(&proof, 5), 0);
    ui.update();
    with_doc(|d| {
        let wrapper = d.nodes[field].parent.expect("cell wrapper");
        let wrapper_rect = d.window_rect(wrapper).expect("cell wrapper laid out");
        let field_rect = d.window_rect(field).expect("editing field laid out");
        assert!(field_rect.x >= wrapper_rect.x && field_rect.right() <= wrapper_rect.right());
        assert_eq!(d.nodes[field].computed.overflow_x, Overflow::Hidden);
        let edit = d.nodes[field].edit().expect("cell edit");
        assert!(
            edit.content_size.width <= d.nodes[field].padding_abs().width + 1,
            "the editing text wraps within the cell"
        );
    });
}

#[test]
fn fitting_tables_have_no_scrollbar_and_wide_eight_column_tables_scroll_far() {
    let fitting = Proof::new();
    fitting
        .source
        .set("| A | B | C | D |\n| :--- | :--- | :--- | :--- |\n| 1 | 2 | 3 | 4 |\n".to_owned());
    let mut fit_ui = mount(fitting.clone());
    fit_ui.update();
    with_doc(|d| {
        let (id, scroller) = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
            })
            .expect("table viewport");
        let _ = id;
        let pad = scroller.padding_abs();
        assert_eq!(
            scroller.content_size.width, pad.width,
            "a fitting table fills the viewport exactly with no rounded sliver"
        );
        assert!(scroller.content_size.width <= pad.width + 1);
        assert!(
            table_scrollbar_nodes(d).is_none(),
            "a fitting table shows no scrollbar"
        );
    });

    let cells: Vec<String> = (0..8)
        .map(|column| format!("列{column} {}", "長いセルの内容".repeat(8)))
        .collect();
    let header = (0..8)
        .map(|column| format!("見出し{column}"))
        .collect::<Vec<_>>()
        .join(" | ");
    let body = cells.join(" | ");
    let separators = (0..8).map(|_| "---").collect::<Vec<_>>().join(" | ");
    let source = format!("| {header} |\n| {separators} |\n| {body} |\n");
    let wide = Proof::new();
    wide.source.set(source);
    let mut ui = mount(wide.clone());
    ui.update();
    let (scroll_node, max_scroll, track, thumb) = with_doc(|d| {
        let (scroll_id, node) = d
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
            })
            .expect("horizontal table scroller");
        let max_scroll = node.content_size.width - node.padding_abs().width;
        let (track, thumb) = table_scrollbar_nodes(d).expect("scrollbar track and thumb");
        (scroll_id, max_scroll, track, thumb)
    });
    assert!(
        max_scroll >= 800,
        "an eight-column table keeps its readable column widths and scrolls far: {max_scroll}"
    );
    let widths: Vec<i32> = with_doc(|d| {
        (0..8)
            .map(|column| {
                let field = wide.cells.borrow()[4 + column].get().expect("body cell");
                let wrapper = d.nodes[field].parent.expect("cell wrapper");
                d.nodes[wrapper].rect.width
            })
            .collect()
    });
    assert!(
        widths.iter().all(|&width| width >= 120),
        "each column keeps a readable minimum width: {widths:?}"
    );
    with_doc(|d| {
        let track_rect = d.window_rect(track).expect("track laid out");
        let thumb_rect = d.window_rect(thumb).expect("thumb laid out");
        assert!(
            thumb_rect.width < track_rect.width - 24,
            "a far-scrolling table shows a proportionally shorter thumb: {thumb_rect:?} in {track_rect:?}"
        );
    });
    ui.handle_event(WindowEvent::Scroll {
        position: cell_center(&wide, 0),
        delta_x: 100_000.0,
        delta_y: 0.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    with_doc(|d| {
        assert_eq!(d.nodes[scroll_node].scroll.x, max_scroll);
    });
    let rightmost = wide.cells.borrow()[15].rect().expect("rightmost cell");
    with_doc(|d| {
        let node = &d.nodes[scroll_node];
        let pad = d.rect_to_window(node, node.padding_abs());
        assert!(
            rightmost.right() <= pad.right() + 1,
            "scrolling reaches the far-right column: {rightmost:?} in {pad:?}"
        );
        assert!(
            rightmost.right() >= pad.right() - 4,
            "the far-right column is fully visible at the end: {rightmost:?} in {pad:?}"
        );
    });
}

#[test]
fn dragging_the_table_scrollbar_never_selects_table_or_editor_text() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | 末尾 |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    ui.update();
    proof.host.focus();
    ui.update();
    proof.editor.select(1, 3);
    ui.update();
    let host = proof.host.get().expect("editor host");
    let before_selection = selection(&proof);
    let before_doc_selection = with_doc(|d| d.state.selection);
    let (track, thumb) = with_doc(|d| {
        let (bar, thumb) = table_scrollbar_nodes(d).expect("scrollbar track and thumb");
        (
            d.window_rect(bar).expect("track laid out"),
            d.window_rect(thumb).expect("thumb laid out"),
        )
    });
    let y = track.y as f32 + track.height as f32 * 0.5;
    let start = PointF::new(thumb.x as f32 + thumb.width as f32 * 0.5, y);
    let end = PointF::new(track.right() as f32 - 1.0, y);
    press(&mut ui, start, 30);
    ui.handle_event(WindowEvent::PointerMoved {
        position: PointF::new((start.x + end.x) * 0.5, y),
        modifiers: Modifiers::default(),
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: end,
        modifiers: Modifiers::default(),
    });
    release(&mut ui, end, 35);
    ui.update();

    assert_eq!(
        selection(&proof),
        before_selection,
        "dragging the scrollbar leaves the editor selection untouched"
    );
    with_doc(|d| {
        assert_eq!(d.state.focused, Some(host), "the scrollbar takes no focus");
        assert_eq!(
            d.state.selection, before_doc_selection,
            "no document text selection starts from the scrollbar drag"
        );
        for reference in proof.cells.borrow().iter() {
            let Some(id) = reference.get() else {
                continue;
            };
            assert_ne!(d.state.focused, Some(id), "no table cell gains focus");
            if let Some(edit) = d.nodes[id].edit() {
                assert!(
                    !edit.has_selection(),
                    "no table cell text is selected by the drag"
                );
            }
        }
    });
}

#[test]
fn the_editor_and_table_cells_use_the_accent_caret() {
    let proof = Proof::new();
    proof
        .source
        .set("| 左 | 右 |\n| :--- | :--- |\n| a | b |\n".to_owned());
    let mut ui = mount(proof.clone());
    ui.update();
    proof.host.focus();
    ui.update();
    with_doc(|d| {
        let host = proof.host.get().expect("editor host");
        assert_eq!(d.nodes[host].computed.caret_color, Some(CARET));
        let field = proof.cells.borrow()[2].get().expect("cell field");
        assert_eq!(d.nodes[field].computed.caret_color, Some(CARET));
        assert_eq!(
            anti_webui::core::paint::caret_width(d),
            1,
            "the caret is one physical pixel wide at this scale"
        );
    });
}

#[test]
fn an_editing_cell_stretches_to_a_wrapped_row_height() {
    let long = "折り返すセルの長いテキストを何度も繰り返す。".repeat(12);
    let proof = Proof::new();
    proof
        .source
        .set(format!("| 左 | 右 |\n| :--- | :--- |\n| 短い | {long} |\n"));
    let mut ui = mount(proof.clone());
    ui.update();
    click(&mut ui, cell_center(&proof, 2), 0);
    ui.update();
    let field = proof.cells.borrow()[2].get().expect("editing cell");
    with_doc(|d| {
        let wrapper = d.nodes[field].parent.expect("cell wrapper");
        let row = d.nodes[wrapper].parent.expect("table row");
        let field_rect = d.window_rect(field).expect("field laid out");
        let wrapper_rect = d.window_rect(wrapper).expect("wrapper laid out");
        let row_rect = d.window_rect(row).expect("row laid out");
        assert!(
            row_rect.height > (TYPE_SMALL * TABLE_CELL_LINE).ceil() as i32 + 4,
            "the neighboring cell wrapped: {row_rect:?}"
        );
        assert_eq!(
            field_rect.height, wrapper_rect.height,
            "the edit field fills its cell wrapper"
        );
        assert!(
            (field_rect.height - row_rect.height).abs() <= 1,
            "the edit field matches the wrapped row height: {field_rect:?} in {row_rect:?}"
        );
    });
}

#[test]
fn table_cells_use_muted_text_and_semibold_headers() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    ui.update();
    let cells: Vec<NodeId> = proof
        .cells
        .borrow()
        .iter()
        .filter_map(|reference| reference.get())
        .collect();
    assert_eq!(cells.len(), 6, "SAMPLE has a 2-column, 3-row table");
    with_doc(|document| {
        for &cell in &cells[..2] {
            assert_eq!(
                document.nodes[cell].computed.color, TEXT_MUTED,
                "header text is muted like the mockup"
            );
            assert_eq!(
                document.nodes[cell].computed.font_weight,
                FontWeight::SEMIBOLD,
                "the header row is semibold"
            );
            assert_eq!(document.nodes[cell].computed.font_size, 13.0);
        }
        for &cell in &cells[2..] {
            assert_eq!(
                document.nodes[cell].computed.color, TEXT_MUTED,
                "body cell text is muted like the mockup"
            );
            assert_eq!(
                document.nodes[cell].computed.font_weight,
                FontWeight::NORMAL
            );
            assert_eq!(document.nodes[cell].computed.font_size, 13.0);
        }
    });

    click(&mut ui, cell_center(&proof, 3), 0);
    ui.update();
    let focused_cell = proof.cells.borrow()[3].get().expect("body cell");
    with_doc(|document| {
        assert_eq!(document.state.focused, Some(focused_cell));
        assert_eq!(
            document.nodes[focused_cell].computed.color, TEXT,
            "the focused cell keeps readable text"
        );
    });
}

#[test]
fn japanese_ime_in_a_cell_commits_to_the_buffer() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let center = cell_center(&proof, 3);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: Some(("にほ".into(), None)),
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
    assert!(!proof.source.get_untracked().contains("にほ"));
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: None,
        commit: Some("日本".into()),
        delete_surrounding: None,
    }));
    ui.update();
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 日本 |"), "{after}");
}

#[test]
fn leaving_a_cell_commits_its_draft() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let center = cell_center(&proof, 3);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "離脱");
    let next = cell_center(&proof, 4);
    click(&mut ui, next, 100);
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 離脱 |"), "{after}");
}

const TRAILING_TABLE: &str = "| A | B |\n| :--- | :--- |\n| c | d |";

/// Clicks the blank strip inside the trailing table row, just above the
/// row's 6px bottom padding.
fn click_trailing_table_margin(ui: &mut Ui, proof: &Proof) {
    let rows = displayed_rows(proof);
    let last = rows.len() - 1;
    assert_eq!(rows[last], "<block>", "the document ends in the table");
    let rect = row_rect(proof, last);
    click(
        ui,
        PointF::new(rect.x as f32 + 80.0, rect.bottom() as f32 - 14.0),
        50,
    );
}

/// Clicks the blank strip inside a document-start table row, just above
/// the table's body.
fn click_leading_table_margin(ui: &mut Ui, proof: &Proof) {
    let rows = displayed_rows(proof);
    assert_eq!(rows[0], "<block>", "the document starts with the table");
    let rect = row_rect(proof, 0);
    click(
        ui,
        PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
        50,
    );
}

#[test]
fn clicking_below_a_trailing_table_inserts_and_focuses_an_empty_line() {
    let proof = Proof::new();
    proof.source.set(TRAILING_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    assert_eq!(
        proof.source.get_untracked(),
        TRAILING_TABLE,
        "showing a trailing table does not dirty the document"
    );
    assert_eq!(
        displayed_rows(&proof).len(),
        1,
        "the table is still the last row before the click"
    );

    click_trailing_table_margin(&mut ui, &proof);

    let expected = format!("{TRAILING_TABLE}\n");
    assert_eq!(proof.source.get_untracked(), expected);
    assert_eq!(
        selection(&proof),
        (expected.len(), expected.len()),
        "the caret lands on the inserted trailing line"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "the editor takes focus on the trailing line"
    );
    assert_eq!(
        displayed_rows(&proof).len(),
        2,
        "the table row is followed by the inserted empty-line row"
    );

    press_undo(&mut ui);
    assert_eq!(
        proof.source.get_untracked(),
        TRAILING_TABLE,
        "one undo removes the inserted empty line"
    );
}

#[test]
fn down_from_the_last_table_row_commits_the_draft_and_appends_a_line() {
    let proof = Proof::new();
    proof.source.set(TRAILING_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 3), 0);
    typ(&mut ui, "!");
    assert_eq!(
        proof.source.get_untracked(),
        TRAILING_TABLE,
        "the draft stays in the cell until it is committed"
    );

    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

    let expected = "| A | B |\n| :--- | :--- |\n| c | d! |\n";
    assert_eq!(proof.source.get_untracked(), expected);
    assert_eq!(selection(&proof), (expected.len(), expected.len()));
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "focus moves to the body editor"
    );

    press_undo(&mut ui);
    assert_eq!(
        proof.source.get_untracked(),
        "| A | B |\n| :--- | :--- |\n| c | d! |",
        "one undo removes only the inserted line, keeping the committed cell"
    );
}

#[test]
fn clicking_below_a_trailing_table_commits_the_cell_draft_first() {
    let proof = Proof::new();
    proof.source.set(TRAILING_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 3), 0);
    typ(&mut ui, "!");

    click_trailing_table_margin(&mut ui, &proof);

    assert_eq!(
        proof.source.get_untracked(),
        "| A | B |\n| :--- | :--- |\n| c | d! |\n"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
}

#[test]
fn a_table_followed_by_a_body_line_keeps_its_normal_down_movement() {
    for source in [
        "| A | B |\n| :--- | :--- |\n| c | d |\nafter\n",
        "| A | B |\n| :--- | :--- |\n| c | d |\n",
    ] {
        let destination = source.find("after").unwrap_or(source.len());
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        click(&mut ui, cell_center(&proof, 3), 0);

        named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

        assert_eq!(
            proof.source.get_untracked(),
            source,
            "down does not insert a line when one follows the table"
        );
        assert_eq!(
            selection(&proof),
            (destination, destination),
            "down moves the caret to the existing following line"
        );
        assert_eq!(
            with_doc(|document| document.state.focused),
            proof.host.get()
        );
    }
}

#[test]
fn a_saved_trailing_table_with_one_newline_exposes_a_clickable_empty_line() {
    let source = "| A | B |\n| :--- | :--- |\n| c | d |\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    let rows = displayed_rows(&proof);
    assert_eq!(
        rows,
        vec!["<block>".to_owned(), String::new()],
        "the saved trailing newline is still a body line below the table"
    );

    let empty_line = row_rect(&proof, 1);
    click(&mut ui, at(empty_line, 0.5, 0.5), 10);

    assert_eq!(
        proof.source.get_untracked(),
        source,
        "clicking the existing empty line does not edit"
    );
    assert_eq!(
        selection(&proof),
        (source.len(), source.len()),
        "the caret lands on the empty line after the table"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
}

#[test]
fn down_from_the_last_table_row_moves_to_the_saved_empty_line_after_it() {
    let source = "| A | B |\n| :--- | :--- |\n| c | d |\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 3), 0);
    typ(&mut ui, "!");

    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

    let expected = "| A | B |\n| :--- | :--- |\n| c | d! |\n";
    assert_eq!(
        proof.source.get_untracked(),
        expected,
        "the draft is committed without adding another line"
    );
    assert_eq!(
        selection(&proof),
        (expected.len(), expected.len()),
        "the caret moves to the existing empty line"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
    assert_eq!(
        displayed_rows(&proof),
        vec!["<block>".to_owned(), String::new()],
        "no second empty line is inserted"
    );
}

#[test]
fn down_does_not_escape_a_trailing_table_during_ime_preedit() {
    let proof = Proof::new();
    proof.source.set(TRAILING_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 3), 0);
    start_preedit(&mut ui);

    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

    assert_eq!(proof.source.get_untracked(), TRAILING_TABLE);
    let cell = proof.cells.borrow()[3].get().expect("body cell");
    assert_eq!(
        with_doc(|document| document.state.focused),
        Some(cell),
        "preedit keeps the caret in the cell"
    );
}

#[test]
fn a_trailing_table_escapes_inside_an_embedded_editor() {
    let proof = Proof::new();
    proof.source.set(TRAILING_TABLE.to_owned());
    let mut ui = mount_embed_editor(proof.clone());

    click_trailing_table_margin(&mut ui, &proof);
    assert_eq!(proof.source.get_untracked(), format!("{TRAILING_TABLE}\n"));
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );

    // The same escape is available from the last row's cell.
    press_undo(&mut ui);
    click(&mut ui, cell_center(&proof, 3), 100);
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), format!("{TRAILING_TABLE}\n"));
}

const ARROW_TABLE: &str = "| A | B |\n| :--- | :--- |\n| a | b |\n| c | d |\n";

#[test]
fn up_from_a_document_start_header_commits_the_draft_and_inserts_a_leading_line() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 0), 0);
    set_cell_caret(&proof, 0, 1, 1);
    typ(&mut ui, "X");
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

    let committed = ARROW_TABLE.replacen("| A | B |", "| AX | B |", 1);
    let expected = format!("\n{committed}");
    assert_eq!(proof.source.get_untracked(), expected);
    assert_eq!(
        selection(&proof),
        (0, 0),
        "the caret lands on the inserted leading line"
    );
    assert!(focused_body(&proof));

    press_undo(&mut ui);
    assert_eq!(
        proof.source.get_untracked(),
        committed,
        "one undo removes only the inserted leading line, keeping the committed cell"
    );
}

#[test]
fn clicking_above_a_document_start_table_inserts_and_focuses_a_leading_line() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    assert_eq!(
        proof.source.get_untracked(),
        ARROW_TABLE,
        "showing a document-start table does not insert a line"
    );
    assert_eq!(
        displayed_rows(&proof),
        vec!["<block>".to_owned(), String::new()]
    );

    click_leading_table_margin(&mut ui, &proof);

    assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
    assert_eq!(selection(&proof), (0, 0));
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
    assert_eq!(
        displayed_rows(&proof),
        vec![String::new(), "<block>".to_owned(), String::new()]
    );

    press_undo(&mut ui);
    assert_eq!(
        proof.source.get_untracked(),
        ARROW_TABLE,
        "one undo removes the inserted leading line"
    );
}

#[test]
fn clicking_above_a_document_start_table_commits_the_cell_draft_first() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 3), 0);
    typ(&mut ui, "!");
    assert!(
        with_doc(|d| d
            .nodes
            .values()
            .any(|n| n.visible && matches!(n.kind, NodeKind::Svg(_)))),
        "the table toolbar is visible while the cell is active"
    );

    click_leading_table_margin(&mut ui, &proof);

    assert_eq!(
        proof.source.get_untracked(),
        "\n| A | B |\n| :--- | :--- |\n| a | b! |\n| c | d |\n"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
    assert!(
        !with_doc(|d| {
            d.nodes
                .values()
                .any(|n| n.visible && matches!(n.kind, NodeKind::Svg(_)))
        }),
        "leaving the cell hides the table toolbar"
    );
}

#[test]
fn leading_table_margin_ignores_modifiers_selection_and_ime_preedit() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    let rect = row_rect(&proof, 0);
    let point = PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0);

    click_with(
        &mut ui,
        point,
        PointerButton::Primary,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        0,
    );
    assert_eq!(proof.source.get_untracked(), ARROW_TABLE);

    proof.editor.select(1, 4);
    ui.update();
    click(&mut ui, point, 20);
    assert_eq!(
        proof.source.get_untracked(),
        ARROW_TABLE,
        "a text selection suppresses the leading margin click"
    );

    proof.editor.select(0, 0);
    ui.update();
    click(&mut ui, cell_center(&proof, 3), 40);
    start_preedit(&mut ui);
    click(&mut ui, point, 60);
    assert_eq!(
        proof.source.get_untracked(),
        ARROW_TABLE,
        "IME preedit suppresses the leading margin click"
    );
}

#[test]
fn up_does_not_escape_a_document_start_table_during_ime_preedit() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 0), 0);
    start_preedit(&mut ui);

    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

    assert_eq!(proof.source.get_untracked(), ARROW_TABLE);
    let cell = proof.cells.borrow()[0].get().expect("header cell");
    assert_eq!(
        with_doc(|document| document.state.focused),
        Some(cell),
        "preedit keeps the caret in the header cell"
    );
}

#[test]
fn a_leading_margin_is_absent_when_a_line_precedes_the_table() {
    let source = format!("before\n{ARROW_TABLE}");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    let table_row = displayed_rows(&proof)
        .iter()
        .position(|row| row == "<block>")
        .expect("table row");
    let rect = row_rect(&proof, table_row);
    click(
        &mut ui,
        PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
        0,
    );
    assert_eq!(
        proof.source.get_untracked(),
        source,
        "a table with a preceding line has no leading insertion margin"
    );
    assert!(!proof.source.get_untracked().starts_with('\n'));
}

#[test]
fn a_document_start_table_escapes_inside_an_embedded_editor() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount_embed_editor(proof.clone());

    click_leading_table_margin(&mut ui, &proof);
    assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );

    press_undo(&mut ui);
    click(&mut ui, cell_center(&proof, 0), 100);
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), format!("\n{ARROW_TABLE}"));
}

#[test]
fn arrow_up_and_down_move_between_cells_and_commit_drafts() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 2), 0);
    set_cell_caret(&proof, 2, 1, 1);
    typ(&mut ui, "!");
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

    let after_up = source.replacen("| a | b |", "| a! | b |", 1);
    assert_eq!(proof.source.get_untracked(), after_up);
    assert_eq!(
        focused_cell(&proof),
        Some(0),
        "Up commits the draft and moves to the header row's same column"
    );

    click(&mut ui, cell_center(&proof, 3), 100);
    set_cell_caret(&proof, 3, 1, 1);
    typ(&mut ui, "?");
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());

    let after_down = after_up.replacen("| b |", "| b? |", 1);
    assert_eq!(proof.source.get_untracked(), after_down);
    assert_eq!(
        focused_cell(&proof),
        Some(5),
        "Down commits the draft and moves to the next row's same column"
    );
}

#[test]
fn up_from_the_header_escapes_to_the_line_before_the_table() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 0), 0);
    set_cell_caret(&proof, 0, 1, 1);
    typ(&mut ui, "X");
    set_cell_caret(&proof, 0, 0, 0);
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());

    let expected = source.replacen("| A | B |", "| AX | B |", 1);
    assert_eq!(proof.source.get_untracked(), expected);
    assert_eq!(
        selection(&proof),
        ("before".len(), "before".len()),
        "Up leaves the caret at the end of the previous body line"
    );
    assert!(focused_body(&proof));
}

#[test]
fn wrapped_cell_arrows_keep_moving_inside_until_the_visual_edge() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!("| H |\n| :--- |\n| {long} |\n| z |\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 1), 0);
    let middle = middle_cell_offset(&proof, 1);
    set_cell_caret(&proof, 1, middle, middle);
    ui.update();
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(1),
        "Up on a middle visual line stays in the cell"
    );
    assert_eq!(proof.source.get_untracked(), source);

    set_cell_caret(&proof, 1, middle, middle);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(1),
        "Down on a middle visual line stays in the cell"
    );
    assert_eq!(proof.source.get_untracked(), source);

    set_cell_caret(&proof, 1, 0, 0);
    ui.update();
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(0),
        "Up from the first visual line enters the header row"
    );

    click(&mut ui, cell_center(&proof, 1), 100);
    let end = cell_text(&proof, 1).len();
    set_cell_caret(&proof, 1, end, end);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(2),
        "Down from the last visual line enters the next row"
    );
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn left_and_right_move_between_cells_wrap_rows_and_commit_drafts() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 2), 0);
    set_cell_caret(&proof, 2, 1, 1);
    typ(&mut ui, "!");
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());

    let after_right = source.replacen("| a | b |", "| a! | b |", 1);
    assert_eq!(proof.source.get_untracked(), after_right);
    assert_eq!(focused_cell(&proof), Some(3));
    assert_eq!(
        cell_selection(&proof, 3),
        (0, 0),
        "Right commits and lands at the next cell's start"
    );

    typ(&mut ui, "?");
    set_cell_caret(&proof, 3, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    let after_left = after_right.replacen("| b |", "| ?b |", 1);
    assert_eq!(proof.source.get_untracked(), after_left);
    assert_eq!(focused_cell(&proof), Some(2));
    assert_eq!(
        cell_selection(&proof, 2),
        (2, 2),
        "Left commits and lands at the previous cell's end"
    );

    set_cell_caret(&proof, 2, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(1),
        "Left at column 0 wraps to the previous row's rightmost cell"
    );
    assert_eq!(
        cell_selection(&proof, 1),
        (1, 1),
        "the wrapped-to cell is entered at its end"
    );
    assert_eq!(proof.source.get_untracked(), after_left);

    set_cell_caret(&proof, 1, 1, 1);
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(2),
        "Right at the rightmost column wraps to the next row's first cell"
    );
    assert_eq!(
        cell_selection(&proof, 2),
        (0, 0),
        "the wrapped-to cell is entered at its start"
    );
    assert_eq!(proof.source.get_untracked(), after_left);
}

#[test]
fn horizontal_edges_escape_to_body_lines_or_stay_without_inserting() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 0), 0);
    set_cell_caret(&proof, 0, 0, 0);
    typ(&mut ui, "Z");
    set_cell_caret(&proof, 0, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    let after_top = source.replacen("| A | B |", "| ZA | B |", 1);
    assert_eq!(proof.source.get_untracked(), after_top);
    assert!(focused_body(&proof));
    assert_eq!(
        selection(&proof),
        ("before".len(), "before".len()),
        "Left from the top-left cell escapes to the previous line's end"
    );

    click(&mut ui, cell_center(&proof, 5), 100);
    set_cell_caret(&proof, 5, 1, 1);
    typ(&mut ui, "W");
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    let after_bottom = after_top.replacen("| c | d |", "| c | dW |", 1);
    assert_eq!(proof.source.get_untracked(), after_bottom);
    assert!(focused_body(&proof));
    let after_start = after_bottom.find("after").expect("body line after table");
    assert_eq!(
        selection(&proof),
        (after_start, after_start),
        "Right from the bottom-right cell escapes to the next line's start"
    );

    let trailing = format!("before\n{}", ARROW_TABLE.trim_end_matches('\n'));
    let proof = Proof::new();
    proof.source.set(trailing.clone());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 5), 200);
    set_cell_caret(&proof, 5, 1, 1);
    typ(&mut ui, "!");
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        trailing,
        "Right at a document-end table does not insert an empty line"
    );
    assert_eq!(focused_cell(&proof), Some(5));
    assert_eq!(cell_text(&proof, 5), "d!");
    assert_eq!(
        cell_selection(&proof, 5),
        (2, 2),
        "the caret and draft stay at the cell end"
    );
    assert!(
        !proof.editor.undo(),
        "staying at the trailing cell adds no undo step"
    );

    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 0), 300);
    set_cell_caret(&proof, 0, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), ARROW_TABLE);
    assert_eq!(focused_cell(&proof), Some(0));
    assert!(
        !proof.editor.undo(),
        "Left at the document-start cell adds no undo step"
    );
}

#[test]
fn table_entry_target_line_is_the_entered_row() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let document = parse_document(&source).expect("document");
    let block = document
        .blocks
        .iter()
        .find(|block| matches!(block.kind, BlockKind::Table(_)))
        .expect("table block");
    assert_eq!(
        table_entry_target_line(block.start_line, block.end_line, true),
        block.end_line - 1,
        "up enters and reveals the last row"
    );
    assert_eq!(
        table_entry_target_line(block.start_line, block.end_line, false),
        block.start_line - 1,
        "down enters and reveals the header row"
    );
}

#[test]
fn live_cell_focus_clears_a_stale_restore_before_rebuild() {
    let proof = Proof::new();
    proof.source.set(ARROW_TABLE.to_owned());
    let mut ui = mount(proof.clone());
    let references = proof.cells.borrow().clone();
    assert!(references.len() >= 2, "table cells built");
    let focus = CellFocus::new();
    let stale = CellKey { table: 0, index: 0 };
    let live = CellKey { table: 0, index: 1 };
    focus.register(stale, references[0]);
    focus.register(live, references[1]);
    references[1].focus();
    ui.update();
    assert_eq!(
        with_doc(|document| document.state.focused),
        references[1].get(),
        "the live cell owns focus"
    );

    focus.set_restore(Some(stale), Some(CellCaret::Start));
    focus.focus_key_with_caret(live, Some(CellCaret::Start));
    assert_eq!(
        focus.restore.get(),
        None,
        "a successful live focus clears the old restore"
    );
    assert_eq!(focus.restore_caret.get(), None);

    // A later rebuild may still register the old cell; the cleared restore
    // must not pull focus back to it.
    focus.restore_after_rebuild(stale, references[0]);
    ui.update();
    assert_eq!(
        with_doc(|document| document.state.focused),
        references[1].get(),
        "the stale cell does not steal focus on rebuild"
    );
}

#[test]
fn body_arrows_enter_the_adjacent_table_on_the_visual_edge() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    proof.host.focus();
    let before_end = source.find('\n').expect("line before the table");
    proof.editor.select(before_end, before_end);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(0),
        "Down from the line above enters the header row's first cell"
    );
    assert_eq!(cell_selection(&proof, 0), (0, 0));
    assert_eq!(proof.source.get_untracked(), source);

    proof.host.focus();
    let after_start = source.find("after").expect("line after the table");
    proof.editor.select(after_start, after_start);
    ui.update();
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(4),
        "Up from the line below enters the last row's first cell"
    );
    assert_eq!(cell_selection(&proof, 4), (0, 0));
    assert_eq!(proof.source.get_untracked(), source);

    let long = "長い本文行のテキスト".repeat(30);
    let wrapped = format!("{long}\n{ARROW_TABLE}{long}\n");
    let proof = Proof::new();
    proof.source.set(wrapped.clone());
    let mut ui = mount(proof.clone());

    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert!(
        focused_body(&proof),
        "Down on the first visual line of a wrapped line does not enter the table"
    );
    assert_eq!(focused_cell(&proof), None);

    proof.host.focus();
    let before_end = long.len();
    proof.editor.select(before_end, before_end);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(0),
        "Down on the last visual line of the line above enters the header"
    );

    proof.host.focus();
    let below_start = wrapped.find(ARROW_TABLE).expect("table start") + ARROW_TABLE.len();
    proof.editor.select(below_start, below_start);
    ui.update();
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(4),
        "Up on the first visual line of the line below enters the last row"
    );

    proof.host.focus();
    proof.editor.select(wrapped.len(), wrapped.len());
    ui.update();
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert!(
        focused_body(&proof),
        "Up on a later visual line of the wrapped line below does not enter the table"
    );
    assert_eq!(focused_cell(&proof), None);
    assert_eq!(proof.source.get_untracked(), wrapped);
}

#[test]
fn arrow_cell_moves_do_not_dirty_the_buffer_or_add_undo() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());

    click(&mut ui, cell_center(&proof, 2), 0);
    set_cell_caret(&proof, 2, 1, 1);
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(3));
    set_cell_caret(&proof, 3, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(2));
    set_cell_caret(&proof, 2, 0, 0);
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(0));
    set_cell_caret(&proof, 0, 1, 1);
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(1));
    set_cell_caret(&proof, 1, 1, 1);
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(3));
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(1));

    proof.host.focus();
    let before_end = source.find('\n').expect("line before table");
    proof.editor.select(before_end, before_end);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(0));
    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert!(focused_body(&proof));

    assert_eq!(proof.source.get_untracked(), source);
    assert!(
        !proof.editor.undo(),
        "moving between cells and body lines records no undo step"
    );
}

#[test]
fn arrows_do_not_move_cells_during_ime_selection_editing_or_shift() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 2), 0);
    set_cell_caret(&proof, 2, 1, 1);
    start_preedit(&mut ui);
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(2),
        "IME preedit keeps every arrow in the composing cell"
    );
    assert_eq!(proof.source.get_untracked(), source);

    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 2), 100);
    for key in [
        NamedKey::ArrowUp,
        NamedKey::ArrowDown,
        NamedKey::ArrowLeft,
        NamedKey::ArrowRight,
    ] {
        set_cell_caret(&proof, 2, 0, 2);
        named(&mut ui, key, Modifiers::default());
        assert_eq!(
            focused_cell(&proof),
            Some(2),
            "a non-collapsed selection does not move between cells"
        );
    }
    assert_eq!(proof.source.get_untracked(), source);

    set_cell_caret(&proof, 2, 1, 1);
    typ(&mut ui, "x");
    let draft = cell_text(&proof, 2);
    assert!(draft.len() > 1, "typing created an uncommitted draft");
    set_cell_caret(&proof, 2, 1, 1);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_cell(&proof),
        Some(2),
        "Left and Right inside the draft text keep editing the same cell"
    );
    assert_eq!(proof.source.get_untracked(), source);

    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 2), 200);
    set_cell_caret(&proof, 2, 0, 0);
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowDown),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        focused_cell(&proof),
        Some(2),
        "Shift+ArrowDown extends a cell selection instead of moving rows"
    );
    assert_eq!(proof.source.get_untracked(), source);

    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let before_end = source.find('\n').expect("line before table");
    proof.editor.select(before_end, before_end);
    ui.update();
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowDown),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(
        focused_body(&proof),
        "Shift+ArrowDown in body text does not enter the table"
    );
    assert_eq!(focused_cell(&proof), None);

    proof.host.focus();
    proof.editor.select(before_end, before_end);
    ui.update();
    start_preedit(&mut ui);
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert!(
        focused_body(&proof),
        "body IME preedit keeps the arrow out of an adjacent table"
    );
    assert_eq!(focused_cell(&proof), None);
}

#[test]
fn moving_between_wide_table_cells_scrolls_the_target_into_view() {
    let long = "長い列のテキスト".repeat(30);
    let source = format!(
        "| A | B | C | D | E |\n| :--- | :--- | :--- | :--- | :--- |\n| {long} | {long} | {long} | {long} | {long} |\n"
    );
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    click(&mut ui, cell_center(&proof, 5), 0);

    for column in 0..4 {
        let index = 5 + column;
        assert_eq!(focused_cell(&proof), Some(index));
        let end = cell_text(&proof, index).len();
        set_cell_caret(&proof, index, end, end);
        ui.update();
        named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    }
    assert_eq!(focused_cell(&proof), Some(9));
    ui.update();
    ui.update();

    let (scroll_node, target) = with_doc(|document| {
        let (id, _) = document
            .nodes
            .iter()
            .find(|(_, node)| {
                node.computed.overflow_x == Overflow::Scroll
                    && !matches!(node.kind, NodeKind::Edit(_))
                    && node.content_size.width > node.padding_abs().width
            })
            .expect("horizontal table scroller");
        let target = proof.cells.borrow()[9].get().expect("rightmost cell");
        (id, target)
    });
    with_doc(|document| {
        let scroller = &document.nodes[scroll_node];
        assert!(
            scroller.scroll.x > 0,
            "moving right in a wide table scrolls it horizontally"
        );
        let pad = document.rect_to_window(scroller, scroller.padding_abs());
        let cell = document
            .window_rect(target)
            .expect("rightmost cell laid out");
        assert!(
            cell.x >= pad.x - 1 && cell.right() <= pad.right() + 1,
            "the destination cell is visible in the viewport: {cell:?} in {pad:?}"
        );
    });
}

#[test]
fn arrows_move_between_table_cells_inside_an_embedded_editor() {
    let source = format!("before\n{ARROW_TABLE}after\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount_embed_editor(proof.clone());

    click(&mut ui, cell_center(&proof, 2), 0);
    set_cell_caret(&proof, 2, 1, 1);
    named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(focused_cell(&proof), Some(3));
    assert_eq!(cell_selection(&proof, 3), (0, 0));
    assert_eq!(proof.source.get_untracked(), source);

    click(&mut ui, cell_center(&proof, 0), 100);
    set_cell_caret(&proof, 0, 0, 0);
    named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert!(
        focused_body(&proof),
        "the embedded editor's own body takes focus at the previous line"
    );
    assert_eq!(selection(&proof), ("before".len(), "before".len()));
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn enter_with_unchanged_text_does_not_drop_later_edits() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let center = cell_center(&proof, 3);
    click(&mut ui, center, 0);
    // Submitting without a change must not latch the cell as done.
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "後");
    let next = cell_center(&proof, 4);
    click(&mut ui, next, 100);
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 後 |"), "{after}");
}

#[test]
fn double_enter_commits_once_and_keeps_the_cell_editable() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let center = cell_center(&proof, 3);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "改訂");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 改訂 |"), "{after}");
    assert_eq!(after.matches("改訂").count(), 1, "{after}");

    // The rebuilt cell still has focus, so a later edit and blur commit too.
    typ(&mut ui, "追");
    let next = cell_center(&proof, 4);
    click(&mut ui, next, 100);
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 追改訂 |"), "{after}");
}

#[test]
fn clicking_another_cell_keeps_focus_on_it_after_the_row_rebuilds() {
    let proof = Proof::new();
    let mut ui = mount(proof.clone());
    let first = cell_center(&proof, 3);
    click(&mut ui, first, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "移動");
    let second = cell_center(&proof, 4);
    click(&mut ui, second, 100);
    typ(&mut ui, "次");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    let after = proof.source.get_untracked();
    assert!(after.contains("| [[Folio|表示名]] | 移動 |"), "{after}");
    assert!(after.contains("| 次a \\| b | 空 |"), "{after}");
}

#[test]
fn compact_table_trailing_backslash_does_not_escape_the_next_pipe() {
    let proof = Proof::new();
    proof.source.set("|a|b|\n|:-|:-|\n|c|d|\n".to_owned());
    let mut ui = mount(proof.clone());
    let center = cell_center(&proof, 0);
    click(&mut ui, center, 0);
    key(
        &mut ui,
        Key::Character("a".into()),
        None,
        Modifiers::PRIMARY,
    );
    typ(&mut ui, "x\\");
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    let after = proof.source.get_untracked();
    assert!(after.contains("| x\\ | b |"), "{after}");
}

#[test]
fn cell_commit_rejects_stale_offsets_and_non_char_boundaries() {
    let proof = Proof::new();
    proof
        .source
        .set("| 日本 | 目標 |\n| :--- | :--- |\n| a | b |\n".to_owned());
    let mut ui = mount(proof.clone());
    ui.update();
    let body = proof.editor.text();
    let jp_start = body.find("日本").unwrap();
    let jp_end = jp_start + "日本".len();
    let target_start = body.find("目標").unwrap();
    let target_end = target_start + "目標".len();

    // Offsets inside a multi-byte character, past the end and reversed are rejected
    // without panicking or touching the buffer.
    assert!(!replace_table_cell(
        &proof.editor,
        jp_start + 1,
        jp_end,
        "日本",
        "新"
    ));
    assert!(!replace_table_cell(
        &proof.editor,
        jp_start,
        body.len() + 5,
        "日本",
        "新"
    ));
    assert!(!replace_table_cell(
        &proof.editor,
        jp_end,
        jp_start,
        "日本",
        "新"
    ));
    // The span no longer holds the captured cell text.
    assert!(!replace_table_cell(
        &proof.editor,
        jp_start,
        jp_end,
        "別",
        "新"
    ));
    assert_eq!(proof.editor.text(), body);

    // Applying a valid edit earlier shifts later spans; their captured offsets are stale.
    assert!(replace_table_cell(
        &proof.editor,
        jp_start,
        jp_end,
        "日本",
        "新しい日本"
    ));
    assert!(!replace_table_cell(
        &proof.editor,
        target_start,
        target_end,
        "目標",
        "変更"
    ));
    let after = proof.editor.text();
    assert!(after.contains("| 新しい日本 | 目標 |"), "{after}");
    ui.update();
    assert!(
        proof
            .source
            .get_untracked()
            .contains("| 新しい日本 | 目標 |")
    );
}

#[test]
fn body_and_headings_follow_the_mockups_type_scale() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n# H1\n\n## H2\n\n### H3\n\n#### H4\n\nbody".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let size = |wanted: &str| {
        let host = proof.host.get().expect("editor node");
        with_doc(|d| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(t) = &d.nodes[id].kind
                    && t.text.trim_end() == wanted
                {
                    return d.nodes[id].computed.font_size;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            panic!("{wanted} drawn");
        })
    };
    assert_eq!(size("intro"), 15.0, "body is 15px");
    assert_eq!(size("body"), 15.0, "body is 15px");
    assert_eq!(size("H1"), 24.0, "h1 is 24px");
    assert_eq!(size("H2"), 19.0, "h2 is 19px");
    assert_eq!(size("H3"), 16.0, "h3 is 16px");
    assert_eq!(size("H4"), 16.0, "level 4 shares h3");
}

fn find_text_containing(proof: &Proof, needle: &str) -> Option<anti_webui::core::tree::NodeId> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text.contains(needle)
            {
                return Some(id);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

fn rich_span_colors(proof: &Proof, needle: &str) -> Vec<Color> {
    let node = find_text_containing(proof, needle)
        .unwrap_or_else(|| panic!("no text node containing {needle:?}"));
    with_doc(|d| {
        let NodeKind::Text(t) = &d.nodes[node].kind else {
            panic!("the node is text");
        };
        t.rich
            .as_ref()
            .unwrap_or_else(|| panic!("{needle:?} is rich text"))
            .spans
            .iter()
            .filter_map(|span| span.style.color)
            .collect()
    })
}

fn wait_for_grammar(ui: &mut Ui, language: &str, code: &str) {
    let initially_ready = !crate::syntax::highlight(language, code).is_empty();
    let before = crate::syntax::ready_count();
    let _ = crate::syntax::highlight(language, code);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        anti_webui::core::channel::pump();
        ui.update();
        if !crate::syntax::highlight(language, code).is_empty()
            && (initially_ready || crate::syntax::ready_count() > before)
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {language} grammar did not compile"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Drain the ready notification into the editor's redecorate effect too.
    anti_webui::core::channel::pump();
    ui.update();
}

#[test]
fn a_closed_rust_block_uses_the_tree_sitter_palette_after_its_grammar_arrives() {
    let rust = "/* first line\n   second line */\n// comment\nfn main() {\n    let value: usize = 42;\n    let text = \"hello\";\n}\n";
    let proof = Proof::new();
    proof
        .source
        .set(format!("intro\n\n```rust\n{rust}```\n\nafter\n"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    wait_for_grammar(&mut ui, "rust", rust);
    let p = crate::syntax::palette();
    let main = rich_span_colors(&proof, "fn main() {");
    assert!(main.contains(&p.keyword), "{main:?}");
    assert!(main.contains(&p.function), "{main:?}");
    let comment_line = rich_span_colors(&proof, "second line */");
    assert!(
        comment_line.contains(&p.comment),
        "multi-line comments keep their colour on later lines: {comment_line:?}"
    );
    let number_line = rich_span_colors(&proof, "let value: usize = 42;");
    assert!(number_line.contains(&p.kind), "{number_line:?}");
    assert!(number_line.contains(&p.number), "{number_line:?}");
    let string_line = rich_span_colors(&proof, "let text = \"hello\";");
    assert!(string_line.contains(&p.string), "{string_line:?}");
}

#[test]
fn an_editing_rust_code_block_colours_its_lines_through_line_look() {
    let rust = "fn main() {\n    let value: usize = 42;\n}\n";
    let source = format!("intro\n\n```rust\n{rust}```\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let at = source.find("let value").unwrap();
    proof.editor.select(at, at);
    ui.update();

    wait_for_grammar(&mut ui, "rust", rust);
    let p = crate::syntax::palette();
    let main = rich_span_colors(&proof, "fn main() {");
    assert!(main.contains(&p.keyword), "{main:?}");
    let value_line = rich_span_colors(&proof, "let value: usize = 42;");
    assert!(value_line.contains(&p.kind), "{value_line:?}");
    assert!(value_line.contains(&p.number), "{value_line:?}");
}

#[test]
fn a_ledger_snippet_fence_preview_uses_the_syntax_palette() {
    let ledger = "; comment\n2026-12-16 * 買い物\n    Expenses:Food   $10.00\n    Assets:Cash\n";
    let source = format!("intro\n\n!```hledger|ledger\n{ledger}```\n");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    wait_for_grammar(&mut ui, "ledger", ledger);

    let p = crate::syntax::palette();
    let comment = rich_span_colors(&proof, "; comment");
    assert!(comment.contains(&p.comment), "{comment:?}");
    let expense = rich_span_colors(&proof, "Expenses:Food");
    assert!(expense.contains(&p.property), "account: {expense:?}");
    assert!(expense.contains(&p.number), "amount: {expense:?}");
    let cash = rich_span_colors(&proof, "Assets:Cash");
    assert!(cash.contains(&p.property), "account: {cash:?}");
}

#[test]
fn a_closed_nix_block_uses_the_tree_sitter_palette_after_its_grammar_arrives() {
    let nix = "{ pkgs ? import <nixpkgs> {} }:\nlet\n  # greeting comment\n  name = \"folio\";\n  path = ./flake.nix;\n  built = builtins.toString 42;\nin {\n  inherit name;\n  message = \"Hello ${name}!\";\n  value = built;\n}\n";
    let proof = Proof::new();
    proof.source.set(format!("intro\n\n```nix\n{nix}```\n"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    wait_for_grammar(&mut ui, "nix", nix);

    let p = crate::syntax::palette();
    let keyword = rich_span_colors(&proof, "let");
    assert!(keyword.contains(&p.keyword), "let: {keyword:?}");
    let comment = rich_span_colors(&proof, "# greeting comment");
    assert!(comment.contains(&p.comment), "comment: {comment:?}");
    let string = rich_span_colors(&proof, "name = \"folio\";");
    assert!(string.contains(&p.string), "string: {string:?}");
    let path = rich_span_colors(&proof, "path = ./flake.nix;");
    assert!(path.contains(&p.escape), "path: {path:?}");
    let builtins = rich_span_colors(&proof, "builtins.toString 42;");
    assert!(builtins.contains(&p.constant), "builtins: {builtins:?}");
    assert!(
        builtins.contains(&p.function),
        "builtin function: {builtins:?}"
    );
    assert!(builtins.contains(&p.number), "number: {builtins:?}");
    let property = rich_span_colors(&proof, "inherit name;");
    assert!(property.contains(&p.property), "property: {property:?}");
    let interpolation = rich_span_colors(&proof, "message = \"Hello ${name}!\";");
    assert!(
        interpolation.contains(&p.string),
        "interpolation string: {interpolation:?}"
    );
    assert!(
        interpolation.contains(&p.punctuation),
        "interpolation delimiter: {interpolation:?}"
    );
    assert!(
        interpolation
            .iter()
            .any(|&color| { color == p.variable || color == p.property || color == p.operator }),
        "interpolation value: {interpolation:?}"
    );
}

#[test]
fn closed_code_block_away_from_caret_keeps_its_chrome_and_line_numbers() {
    let proof = Proof::new();
    let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(rows[2], "<block>", "the opening fence is the header row");
    assert_eq!(rows[3], "fn main() {}");
    assert_eq!(rows[4], "let x = 1;");
    assert_eq!(rows[5], "<block>", "the closing fence is the footer row");

    let texts = text_nodes(&proof);
    let trimmed: Vec<&str> = texts.iter().map(|text| text.trim_end()).collect();
    assert!(trimmed.contains(&"rust"), "{texts:?}");
    assert!(trimmed.contains(&"1"), "{texts:?}");
    assert!(trimmed.contains(&"2"), "{texts:?}");
    assert!(trimmed.contains(&"fn main() {}"), "{texts:?}");
    assert!(trimmed.contains(&"let x = 1;"), "{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("```")), "{texts:?}");
    assert_eq!(
        text_font_family(&proof, "fn main() {}"),
        Some(crate::fonts().1.clone()),
        "the rendered code uses the mono font"
    );
}

#[test]
fn clicking_the_code_fence_header_and_footer_reveals_their_source_lines() {
    let proof = Proof::new();
    let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert_eq!(displayed_rows(&proof)[2], "<block>");

    let block = row_rect(&proof, 2);
    click(&mut ui, at(block, 0.5, 0.5), 0);
    let start = source.find("```rust").unwrap();
    assert_eq!(
        selection(&proof),
        (start, start),
        "clicking the header places the caret on the opening fence"
    );

    let rows = displayed_rows(&proof);
    assert_eq!(rows[2], "```rust");
    assert_eq!(rows[3], "fn main() {}");
    assert_eq!(rows[4], "let x = 1;");
    assert_eq!(
        rows[5], "<block>",
        "the closing fence stays the footer until it is clicked"
    );
    assert_eq!(
        text_font_family(&proof, "let x = 1;"),
        Some(crate::fonts().1.clone()),
        "editable code lines use the mono font"
    );

    let footer = row_rect(&proof, 5);
    click(&mut ui, at(footer, 0.5, 0.5), 10);
    let close = source.rfind("```").unwrap();
    assert_eq!(
        selection(&proof),
        (close, close),
        "clicking the footer places the caret on the closing fence"
    );
    let rows = displayed_rows(&proof);
    assert_eq!(rows[2], "<block>");
    assert_eq!(rows[5], "```");

    let end = source.find("let x = 1;").unwrap() + "let x = 1;".len();
    proof.editor.select(end, end);
    ui.update();
    typ(&mut ui, "x");
    assert!(
        proof.source.get_untracked().contains("let x = 1;x\n```"),
        "{}",
        proof.source.get_untracked()
    );

    proof.editor.select(0, 0);
    ui.update();
    assert_eq!(
        displayed_rows(&proof)[2],
        "<block>",
        "leaving the opening fence turns it back into the header"
    );
    assert_eq!(displayed_rows(&proof)[5], "<block>");
}

#[test]
fn code_fence_caret_motion_keeps_frame_line_numbers_and_geometry() {
    let proof = Proof::new();
    let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows_before = displayed_rows(&proof);
    let rects_before = (
        row_rect(&proof, 2),
        row_rect(&proof, 3),
        row_rect(&proof, 4),
        row_rect(&proof, 5),
    );
    let text_before = (line_text_rect(&proof, 3), line_text_rect(&proof, 4));
    let after_block_before = row_rect(&proof, 6);
    let number_before = find_text_node(&proof, "1").expect("line number 1");
    let number_rect_before = with_doc(|d| d.window_rect(number_before).expect("laid out"));
    assert!(
        find_text_node(&proof, "rust").is_some(),
        "the header keeps its language label"
    );
    assert!(
        find_text_node(&proof, &icons::CONTENT_COPY.ch.to_string()).is_some(),
        "the header keeps its copy control"
    );

    let body = source.find("let x = 1;").unwrap() + 3;
    proof.editor.select(body, body);
    ui.update();
    assert_eq!(
        displayed_rows(&proof),
        rows_before,
        "the caret inside the body keeps every row"
    );
    assert_eq!(
        rects_before,
        (
            row_rect(&proof, 2),
            row_rect(&proof, 3),
            row_rect(&proof, 4),
            row_rect(&proof, 5),
        ),
        "entering the code body does not move or resize the block"
    );
    assert_eq!(
        text_before,
        (line_text_rect(&proof, 3), line_text_rect(&proof, 4),),
        "the code text stays at the same x and y"
    );
    let number_after = find_text_node(&proof, "1").expect("line number 1");
    assert_eq!(
        number_rect_before,
        with_doc(|d| d.window_rect(number_after).expect("laid out")),
        "line numbers stay aligned while editing"
    );
    assert!(
        find_text_node(&proof, "rust").is_some(),
        "the header survives while editing the body"
    );
    assert!(find_text_node(&proof, "2").is_some());

    // The raw opening and closing fence lines remain editable, at the same
    // header/footer heights as the frames they replace.
    let open = source.find("```rust").unwrap();
    proof.editor.select(open + 1, open + 1);
    ui.update();
    assert_eq!(displayed_rows(&proof)[2], "```rust");
    assert_eq!(
        row_rect(&proof, 3),
        rects_before.1,
        "editing the opening fence does not move the code below it"
    );
    assert_eq!(
        row_rect(&proof, 5),
        rects_before.3,
        "the footer keeps its place while the opening fence is edited"
    );

    let close = source.rfind("```").unwrap();
    proof.editor.select(close + 1, close + 1);
    ui.update();
    assert_eq!(displayed_rows(&proof)[5], "```");
    assert_eq!(
        row_rect(&proof, 6),
        after_block_before,
        "editing the closing fence keeps the following line in place"
    );
    assert_eq!(row_rect(&proof, 3), rects_before.1);

    proof.editor.select(0, 0);
    ui.update();
    assert_eq!(displayed_rows(&proof), rows_before);
    assert_eq!(
        row_rect(&proof, 5),
        rects_before.3,
        "leaving the fence restores the same geometry"
    );
}

#[test]
fn code_block_label_falls_back_to_text_and_unclosed_fences_stay_source() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n```\nlet x = 1;\n```\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert!(
        text_nodes(&proof).iter().any(|text| text == "text"),
        "an empty info string renders the text label"
    );

    let proof = Proof::new();
    let source = "intro\n\n```rust\nlet x = 1;\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let rows = displayed_rows(&proof);
    assert!(rows.iter().any(|row| row == "```rust"), "{rows:?}");
    assert!(rows.iter().any(|row| row == "let x = 1;"), "{rows:?}");
    assert!(
        !rows.iter().any(|row| row == "<block>"),
        "an unclosed fence stays editable source: {rows:?}"
    );
}

#[test]
fn code_block_copy_button_is_always_visible_and_copies_the_body() {
    let proof = Proof::new();
    let source = "intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let copy_icon = icons::CONTENT_COPY.ch.to_string();
    let icon_node = find_text_node(&proof, &copy_icon).expect("copy icon is visible without hover");
    let button_rect = with_doc(|d| {
        let mut id = icon_node;
        while d.nodes[id].listeners.click.is_none() {
            id = d.nodes[id].parent.expect("copy button listens for clicks");
        }
        d.window_rect(id).expect("copy button laid out")
    });
    let point = at(button_rect, 0.5, 0.5);
    ui.take_requests();
    click(&mut ui, point, 10);

    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: ClipboardKind::Clipboard,
                text,
            } if text == "fn main() {}\nlet x = 1;"
        )),
        "{requests:?}"
    );
    assert_eq!(
        selection(&proof),
        (0, 0),
        "clicking copy does not move the editor caret"
    );

    leave(&mut ui);
    assert!(
        find_text_node(&proof, &copy_icon).is_some(),
        "the copy button stays visible when the pointer leaves"
    );
}

fn page_embed(id: &str) -> EmbedRef {
    EmbedRef::Page(LinkTarget {
        raw: format!("id:{id}"),
        id: Some(id.to_owned()),
        title: None,
        fragment: None,
        label: None,
    })
}

fn resolved(id: &str, title: &str, body: &str) -> EmbedState {
    EmbedState::Resolved(EmbedContent {
        id: id.to_owned(),
        title: title.to_owned(),
        kind: "page".to_owned(),
        language: String::new(),
        body: body.to_owned(),
        partial: false,
        attachment: None,
        ..EmbedContent::default()
    })
}

fn attachment_embed(id: &str, name: &str, bytes: Option<Vec<u8>>) -> EmbedState {
    EmbedState::Resolved(EmbedContent {
        id: id.to_owned(),
        title: name.to_owned(),
        kind: "attachment".to_owned(),
        language: String::new(),
        body: String::new(),
        partial: false,
        attachment: Some(AttachmentContent {
            name: name.to_owned(),
            media_type: "image/png".to_owned(),
            hash: format!("{:064x}", 1),
            binding: String::new(),
            width: Some(4),
            height: Some(3),
            bytes: bytes.map(|bytes| Arc::from(bytes.into_boxed_slice())),
            failure: None,
        }),
        ..EmbedContent::default()
    })
}

fn tiny_png() -> Vec<u8> {
    let mut png = vec![0u8; 33];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[12..16].copy_from_slice(b"IHDR");
    png[16..20].copy_from_slice(&4u32.to_be_bytes());
    png[20..24].copy_from_slice(&3u32.to_be_bytes());
    png
}

fn image_node(proof: &Proof) -> Option<anti_webui::core::tree::NodeId> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if matches!(d.nodes[id].kind, NodeKind::Image(_)) {
                return Some(id);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

fn click_text_node(ui: &mut Ui, proof: &Proof, glyph: &str) -> RectI {
    let icon_node = find_text_node(proof, glyph).expect("the icon is drawn");
    let rect = with_doc(|d| {
        let mut id = icon_node;
        while d.nodes[id].listeners.click.is_none() {
            id = d.nodes[id].parent.expect("the icon sits in a button");
        }
        d.window_rect(id).expect("the button is laid out")
    });
    click(ui, at(rect, 0.5, 0.5), 0);
    rect
}

fn more_button_rect(proof: &Proof) -> RectI {
    let icon_node =
        find_text_node(proof, &icons::MORE_HORIZ.ch.to_string()).expect("the more icon is drawn");
    with_doc(|d| {
        let mut id = icon_node;
        while d.nodes[id].listeners.click.is_none() {
            id = d.nodes[id].parent.expect("the icon sits in a button");
        }
        d.window_rect(id).expect("the more button is laid out")
    })
}

fn assert_more_button_does_not_move(proof: Proof, menu_label: &str) {
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let before = more_button_rect(&proof);
    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
    let after = more_button_rect(&proof);
    assert_eq!(
        before, after,
        "opening the embed menu must not move or resize the more button"
    );
    assert!(
        text_nodes(&proof).iter().any(|text| text == menu_label),
        "the menu did not open: {:?}",
        text_nodes(&proof)
    );
}

fn drag_select_and_copy(ui: &mut Ui, proof: &Proof, needle: &str) -> String {
    let node = find_text_containing(proof, needle).expect("the selectable text");
    let rect = with_doc(|d| d.window_rect(node).expect("the text is laid out"));
    let from = PointF::new(
        rect.x as f32 + 1.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    );
    let to = PointF::new(rect.x as f32 + rect.width as f32 - 1.0, from.y);
    press(ui, from, 100);
    ui.handle_event(WindowEvent::PointerMoved {
        position: to,
        modifiers: Modifiers::default(),
    });
    release(ui, to, 105);
    ui.update();
    assert_ne!(
        with_doc(|d| d.state.focused),
        proof.host.get(),
        "the host editor must not take the selection"
    );
    let selected = with_doc(|d| {
        d.state
            .selection
            .map(|selection| anti_webui::core::text::selection::selected_text(d, &selection))
            .unwrap_or_default()
    });
    assert!(
        selected.contains(needle),
        "the drag selected {selected:?}, expected {needle:?}"
    );
    ui.take_requests();
    key(ui, Key::Character("c".into()), None, Modifiers::PRIMARY);
    ui.take_requests()
        .into_iter()
        .find_map(|request| match request {
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: ClipboardKind::Clipboard,
                text,
            } if text.contains(needle) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Ctrl+C did not copy the selected {selected:?}"))
}

#[test]
fn an_embed_away_from_the_caret_is_one_block_and_the_caret_shows_its_source() {
    let proof = Proof::new();
    let source = "intro\n\n![[id:p2]]\n\nafter\n";
    proof.source.set(source.to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "referenced body"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(rows[2], "<block>", "the embed is one block row: {rows:?}");
    assert!(
        !rows.iter().any(|row| row.contains("![[")),
        "the source line is not a row: {rows:?}"
    );
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "Two"), "{texts:?}");
    assert!(
        texts.iter().any(|text| text == "referenced body"),
        "{texts:?}"
    );

    let caret = source.find("![[id:p2]]").unwrap();
    proof.editor.select(caret, caret);
    ui.update();
    assert_eq!(
        displayed_rows(&proof)[2],
        "![[id:p2]]",
        "the caret's line shows the source"
    );
}

#[test]
fn a_canonical_fence_embed_shows_its_label_and_body_and_a_page_embed_shows_no_label() {
    let id = "a".repeat(64);
    let proof = Proof::new();
    proof
        .source
        .set(format!("intro\n\n!```hledger|ledger||{id}\n```\n"));
    proof.resolver.insert(
        &EmbedRef::Fence {
            spec: FenceSpec {
                preset: "hledger".to_owned(),
                language: "ledger".to_owned(),
                kinds: vec!["ledger".to_owned()],
                id: Some(id.clone()),
            },
            body: String::new(),
        },
        EmbedState::Resolved(EmbedContent {
            id: id.clone(),
            title: "買い物ジャーナル".to_owned(),
            kind: "snippet".to_owned(),
            language: "ledger".to_owned(),
            body: "2026-11-16 買い物".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "ledger"), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text == "買い物ジャーナル"),
        "a snippet fence has no title in its cap: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "2026-11-16 買い物"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::CONTENT_COPY.ch.to_string()),
        "a snippet cap offers copy: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| *text == icons::OPEN_IN_NEW.ch.to_string()),
        "a snippet cap has no open button: {texts:?}"
    );

    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&proof);
    assert!(
        !texts.iter().any(|text| text == "ledger"),
        "a page embed carries no label: {texts:?}"
    );
}

#[test]
fn an_unclosed_fence_embed_stays_editable_source() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n!```hledger|ledger\n2026-11-16 買い物\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let rows = displayed_rows(&proof);
    assert!(
        rows.iter().any(|row| row == "!```hledger|ledger"),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row == "<block>"),
        "an unclosed embed fence stays editable source: {rows:?}"
    );
}

#[test]
fn an_unresolved_embed_shows_the_quiet_placeholder_without_panicking() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:missing]]\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert_eq!(displayed_rows(&proof)[2], "<block>");
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "id:missing"), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::LINK_OFF.ch.to_string()),
        "the quiet row carries the unlink icon: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
        "the quiet row keeps the menu: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| *text == icons::WARNING.ch.to_string()),
        "the placeholder has no warning icon: {texts:?}"
    );
}

#[test]
fn depth_four_falls_back_to_a_link_instead_of_a_block() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:a]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
    proof
        .resolver
        .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
    proof
        .resolver
        .insert(&page_embed("c"), resolved("c", "C", "![[id:d]]"));
    proof
        .resolver
        .insert(&page_embed("d"), resolved("d", "D", "deep"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    for title in ["A", "B", "C", "D"] {
        assert!(texts.iter().any(|text| text == title), "{title}: {texts:?}");
    }
    let expand = icons::EXPAND_MORE.ch.to_string();
    let blocks = texts.iter().filter(|text| *text == &expand).count();
    assert_eq!(
        blocks, 3,
        "a, b and the read-only depth-3 block c fold; d is a link: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| *text == icons::LINK.ch.to_string()),
        "the depth-4 fallback keeps a quiet embed icon: {texts:?}"
    );
}

#[test]
fn a_depth_three_embed_offers_open_only() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:a]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
    proof
        .resolver
        .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
    proof
        .resolver
        .insert(&page_embed("c"), resolved("c", "C", "read only"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "C"), "{texts:?}");
    let count = |glyph: &str| texts.iter().filter(|text| *text == glyph).count();
    assert_eq!(
        count(&icons::EXPAND_MORE.ch.to_string()),
        3,
        "depth 3 still folds: {texts:?}"
    );
    assert_eq!(
        count(&icons::MORE_HORIZ.ch.to_string()),
        2,
        "depth 3 has no menu: {texts:?}"
    );
    assert_eq!(
        count(&icons::OPEN_IN_NEW.ch.to_string()),
        3,
        "every resolved embed still opens: {texts:?}"
    );
}

#[test]
fn a_page_transclusion_of_a_snippet_shows_its_language_label_and_line_numbers() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:s1]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("s1"),
        EmbedState::Resolved(EmbedContent {
            id: "s1".to_owned(),
            title: "買い物ジャーナル".to_owned(),
            kind: "snippet".to_owned(),
            language: "ledger".to_owned(),
            body: "2026-11-16 買い物".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "ledger"), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text == "買い物ジャーナル"),
        "a snippet has no title in its cap: {texts:?}"
    );
    assert!(texts.iter().any(|text| text == "1"), "{texts:?}");
}

#[test]
fn a_multi_digit_snippet_preview_keeps_line_numbers_aligned() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:s1]]\n".to_owned());
    let body = (1..=12)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    proof.resolver.insert(
        &page_embed("s1"),
        EmbedState::Resolved(EmbedContent {
            id: "s1".to_owned(),
            title: "Journal".to_owned(),
            kind: "snippet".to_owned(),
            language: "ledger".to_owned(),
            body,
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    for wanted in ["1", "9", "10", "11", "12"] {
        assert!(
            texts.iter().any(|text| text == wanted),
            "missing line number {wanted}: {texts:?}"
        );
    }
    let one = find_text_node(&proof, "1").expect("line 1");
    let ten = find_text_node(&proof, "10").expect("line 10");
    with_doc(|document| {
        assert_eq!(
            document.nodes[one].computed.text_align,
            TextAlign::Right,
            "line numbers are right aligned"
        );
        assert_eq!(
            document.nodes[ten].computed.text_align,
            TextAlign::Right,
            "multi-digit line numbers are right aligned"
        );
        let one_width = document.window_rect(one).expect("line 1 laid out").width;
        let ten_width = document.window_rect(ten).expect("line 10 laid out").width;
        assert!(
            one_width > 12,
            "two-digit snippets widen the line-number box past the old 12px: {one_width}"
        );
        assert_eq!(
            ten_width, one_width,
            "every line number shares the same box width"
        );
    });
}

#[test]
fn collapsing_an_embed_keeps_the_title_row_and_drops_the_body() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert!(
        text_nodes(&proof).iter().any(|text| text == "body text"),
        "the body is shown when expanded"
    );

    click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text == "Two"),
        "the title stays: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "body text"),
        "the body is gone: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::CHEVRON_RIGHT.ch.to_string()),
        "the toggle turns to the collapsed chevron: {texts:?}"
    );
}

#[test]
fn collapsing_a_page_embed_hides_its_bracket() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let bracket_visible = || {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                let computed = &document.nodes[id].computed;
                if computed.border_left_width == EMBED_BRACKET_WIDTH
                    && computed.border_top_width == EMBED_BRACKET_WIDTH
                    && computed.border_bottom_width == EMBED_BRACKET_WIDTH
                {
                    return Some(computed.display != Display::None);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        })
    };
    assert_eq!(bracket_visible(), Some(true), "expanded shows the bracket");

    click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

    assert_eq!(
        bracket_visible(),
        Some(false),
        "a collapsed page embed keeps only its title row and hides the bracket"
    );
}

#[test]
fn the_embed_fold_button_background_is_hover_only_in_both_states() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let glyph = icons::EXPAND_MORE.ch.to_string();
    let icon = find_text_node(&proof, &glyph).expect("fold icon");
    let button = with_doc(|document| {
        let mut id = icon;
        while document.nodes[id].listeners.click.is_none() {
            id = document.nodes[id].parent.expect("fold button");
        }
        id
    });
    let rect = with_doc(|document| document.window_rect(button).expect("laid out"));
    let background = || with_doc(|document| document.nodes[button].computed.background);
    assert_eq!(background(), Color::TRANSPARENT, "expanded rest has no box");
    hover_at(&mut ui, at(rect, 0.5, 0.5));
    assert_eq!(background(), SURFACE_HOVER, "expanded hover shows the box");
    click(&mut ui, at(rect, 0.5, 0.5), 0);
    assert_eq!(
        background(),
        SURFACE_HOVER,
        "the collapsed button keeps the same hover box while hovered"
    );
    hover_at(&mut ui, PointF::new(2.0, 898.0));
    assert_eq!(
        background(),
        Color::TRANSPARENT,
        "collapsed rest has no box either"
    );
}

#[test]
fn the_open_button_asks_the_resolver_to_open_the_target() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    click_text_node(&mut ui, &proof, &icons::OPEN_IN_NEW.ch.to_string());
    assert_eq!(
        proof.resolver.opened(),
        vec![("p2".to_owned(), "Two".to_owned(), "page".to_owned())]
    );
    assert_eq!(
        selection(&proof),
        (0, 0),
        "clicking open does not move the editor caret"
    );
}

#[test]
fn the_embed_menu_offers_open_and_no_reference_copy() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert!(
        !text_nodes(&proof).iter().any(|text| text == "参照をコピー"),
        "the menu starts closed"
    );

    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());

    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "ページで開く"), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text == "参照をコピー"),
        "the embed menu follows the mockup and drops the copy item: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "リンク解除"),
        "the embed menu offers unlink: {texts:?}"
    );
}

#[test]
fn opening_embed_menus_does_not_move_the_more_button() {
    let page = Proof::new();
    page.source.set("intro\n\n![[id:p2]]\n".to_owned());
    page.resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
    assert_more_button_does_not_move(page, "ページで開く");

    let snippet = Proof::new();
    snippet.source.set("intro\n\n![[id:s1]]\n".to_owned());
    snippet.resolver.insert(
        &page_embed("s1"),
        EmbedState::Resolved(EmbedContent {
            id: "s1".to_owned(),
            title: "Journal".to_owned(),
            kind: "snippet".to_owned(),
            language: "rust".to_owned(),
            body: "let x = 1;".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    assert_more_button_does_not_move(snippet, "ページで開く");

    let interpreter = Proof::new();
    interpreter
        .source
        .set("intro\n\n![wiki/links()]\n".to_owned());
    interpreter.resolver.insert(
        &interpreter_embed("wiki/links", ""),
        EmbedState::Resolved(EmbedContent {
            id: String::new(),
            title: "wiki/links".to_owned(),
            kind: "interpreter".to_owned(),
            language: "text/plain".to_owned(),
            body: "linked pages".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    assert_more_button_does_not_move(interpreter, "参照をコピー");
}

#[test]
fn unlinking_a_page_embed_keeps_a_normal_link_and_one_undo_restores_it() {
    let proof = Proof::new();
    let source = "intro\n\n  ![[id:p2|Two#sec]]\n";
    proof.source.set(source.to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
    click_text_node(&mut ui, &proof, "リンク解除");
    let unlinked = "intro\n\n  [[id:p2|Two#sec]]\n";
    assert_eq!(
        proof.source.get_untracked(),
        unlinked,
        "only the leading `!` is removed; indentation, label and fragment stay"
    );
    assert!(
        displayed_rows(&proof)[2] != "<block>",
        "the unlinked line is prose again: {:?}",
        displayed_rows(&proof)
    );

    let label_start = unlinked.find("Two#sec").unwrap();
    let body_now = proof.editor.text();
    assert_eq!(
        link_at(&body_now, label_start + 1).as_deref(),
        Some("id:p2"),
        "the unlinked line is a normal link in the body {:?}",
        body_now
    );
    assert!(
        !link_is_in_code_or_embed(&body_now, label_start + 1),
        "the unlinked line is not in an embed"
    );
    proof.host.focus();
    proof.editor.select(label_start, label_start);
    ui.update();
    let link = point_in_line_range(&proof, 2, label_start..label_start + "Two#sec".len());
    click(&mut ui, link, 10);
    let opened = proof.links.borrow();
    assert_eq!(opened.len(), 1, "the unlinked embed opens as a normal link");
    assert_eq!(opened[0].target, "id:p2");
    drop(opened);

    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(
        proof.source.get_untracked(),
        source,
        "one undo restores the embed"
    );
}

#[test]
fn unlinking_a_snippet_fence_deletes_its_whole_block_and_one_undo_restores_it() {
    let proof = Proof::new();
    let source = "intro\n!```hledger|ledger\n2026-11-16 買い物\n```\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
    click_text_node(&mut ui, &proof, "リンク解除");
    assert_eq!(
        proof.source.get_untracked(),
        "intro\nafter\n",
        "the fence block's lines and newline are removed without leaving a blank line"
    );
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn a_query_collection_renders_matches_in_order_and_quiet_states() {
    let item = |id: &str, title: &str, body: &str| CollectionItem {
        id: id.to_owned(),
        title: title.to_owned(),
        kind: "page".to_owned(),
        body: body.to_owned(),
        unreadable: false,
    };
    let query = EmbedRef::Query {
        text: "kind=wiki".to_owned(),
    };
    let proof = Proof::new();
    proof.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
    proof.resolver.insert(
        &query,
        EmbedState::Collection(CollectionContent {
            query: "kind=wiki".to_owned(),
            items: vec![item("a", "Alpha", "body A"), item("b", "Beta", "body B")],
            hidden: 2,
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&proof);
    for expected in ["Alpha", "body A", "Beta", "body B", "他 2 件"] {
        assert!(
            texts.iter().any(|text| text == expected),
            "missing {expected}: {texts:?}"
        );
    }
    let empty = Proof::new();
    empty.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
    empty.resolver.insert(
        &query,
        EmbedState::Collection(CollectionContent {
            query: "kind=wiki".to_owned(),
            items: Vec::new(),
            hidden: 0,
        }),
    );
    let mut ui = mount(empty.clone());
    empty.host.focus();
    empty.editor.select(0, 0);
    ui.update();
    assert!(
        text_nodes(&empty).iter().any(|text| text == "該当なし"),
        "{:?}",
        text_nodes(&empty)
    );

    let invalid = Proof::new();
    invalid
        .source
        .set("intro\n\n!{{ kind=wiki, user.score > 5 }}\n".to_owned());
    invalid.resolver.insert(
        &EmbedRef::Query {
            text: "kind=wiki, user.score > 5".to_owned(),
        },
        EmbedState::QueryInvalid,
    );
    let mut ui = mount(invalid.clone());
    invalid.host.focus();
    invalid.editor.select(0, 0);
    ui.update();
    assert!(
        text_nodes(&invalid)
            .iter()
            .any(|text| text == "条件が不正です"),
        "{:?}",
        text_nodes(&invalid)
    );

    let unreadable = Proof::new();
    unreadable
        .source
        .set("intro\n\n!{{ kind=wiki }}\n".to_owned());
    unreadable.resolver.insert(
        &query,
        EmbedState::Collection(CollectionContent {
            query: "kind=wiki".to_owned(),
            items: vec![CollectionItem {
                id: "gone".to_owned(),
                title: "Gone".to_owned(),
                kind: "page".to_owned(),
                body: String::new(),
                unreadable: true,
            }],
            hidden: 0,
        }),
    );
    let mut ui = mount(unreadable.clone());
    unreadable.host.focus();
    unreadable.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&unreadable);
    assert!(texts.iter().any(|text| text == "Gone"), "{texts:?}");
    assert!(
        texts.iter().any(|text| text == "読み込めません"),
        "{texts:?}"
    );
}

#[test]
fn query_collection_renders_inline_markdown_without_the_source_markers() {
    let item = CollectionItem {
        id: "a".to_owned(),
        title: "Alpha".to_owned(),
        kind: "page".to_owned(),
        body: "[[id:abc|02:43]] **bold** `code`".to_owned(),
        unreadable: false,
    };
    let query = EmbedRef::Query {
        text: "kind=wiki".to_owned(),
    };
    let proof = Proof::new();
    proof.source.set("intro\n\n!{{ kind=wiki }}\n".to_owned());
    proof.resolver.insert(
        &query,
        EmbedState::Collection(CollectionContent {
            query: "kind=wiki".to_owned(),
            items: vec![item],
            hidden: 0,
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text == "02:43 bold code"),
        "the item body is rendered as inline rich text: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .all(|text| { !text.contains("[[") && !text.contains("**") && !text.contains('`') }),
        "the inline source markers are hidden: {texts:?}"
    );
    let node = find_text_containing(&proof, "02:43").expect("the link label");
    let (selectable, has_code_background) = with_doc(|document| {
        let node = &document.nodes[node];
        let NodeKind::Text(text) = &node.kind else {
            panic!("the rendered link is text");
        };
        let spans = text.rich.as_ref().expect("rich text spans");
        (
            node.computed.user_select,
            spans
                .spans
                .iter()
                .any(|span| span.style.background == Some(INLINE_CODE_BG)),
        )
    });
    assert_eq!(
        selectable,
        UserSelect::Text,
        "the rich preview keeps document text selection opt-in"
    );
    assert!(has_code_background, "inline code has its own background");
    assert!(
        rich_span_colors(&proof, "02:43").contains(&ACCENT),
        "the resolved link label keeps the accent colour"
    );
}

#[test]
fn read_only_embed_body_and_cap_title_can_be_selected_and_copied() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("p2"),
        resolved("p2", "Copy Me", "[[id:abc|02:43]] **bold** `code`"),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let title = drag_select_and_copy(&mut ui, &proof, "Copy Me");
    assert!(title.contains("Copy Me"), "the cap title copied: {title:?}");

    let body = drag_select_and_copy(&mut ui, &proof, "02:43");
    assert!(body.contains("02:43"), "the body copied: {body:?}");
    assert!(
        !body.contains("[["),
        "the copied body is the rendered text: {body:?}"
    );
}

#[test]
fn tapping_read_only_embed_bottom_padding_keeps_the_host_caret() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("p2"), resolved("p2", "Two", "body text"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let body = find_text_containing(&proof, "body text").expect("the read-only body");
    let point = with_doc(|document| {
        let column = document.nodes[body]
            .parent
            .expect("the body line sits in its column");
        let rect = document
            .window_rect(column)
            .expect("the body column is laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 - 4.0,
        )
    });
    click(&mut ui, point, 0);

    assert_eq!(
        selection(&proof),
        (0, 0),
        "the host caret does not jump to the embed source line"
    );
    assert_ne!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "the read-only body takes focus instead of the host editor"
    );
}

#[test]
fn a_query_collection_is_source_while_the_caret_is_inside() {
    let proof = Proof::new();
    let source = "!{{ kind=wiki }}\n\nafter\n";
    proof.source.set(source.to_owned());
    let query = EmbedRef::Query {
        text: "kind=wiki".to_owned(),
    };
    proof.resolver.insert(
        &query,
        EmbedState::Collection(CollectionContent {
            query: "kind=wiki".to_owned(),
            items: vec![CollectionItem {
                id: "a".to_owned(),
                title: "Alpha".to_owned(),
                kind: "page".to_owned(),
                body: "body A".to_owned(),
                unreadable: false,
            }],
            hidden: 0,
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert_eq!(
        displayed_rows(&proof)[0],
        "!{{ kind=wiki }}",
        "the caret line keeps the editable source"
    );
    assert!(!text_nodes(&proof).iter().any(|text| text == "Alpha"));

    let after = source.find("after").expect("after line");
    proof.editor.select(after, after);
    ui.update();
    assert_eq!(displayed_rows(&proof)[0], "<block>");
    assert!(text_nodes(&proof).iter().any(|text| text == "Alpha"));
}

#[test]
fn a_query_at_the_depth_limit_shows_a_quiet_state() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:a]]\n".to_owned());
    proof
        .resolver
        .insert(&page_embed("a"), resolved("a", "A", "![[id:b]]"));
    proof
        .resolver
        .insert(&page_embed("b"), resolved("b", "B", "![[id:c]]"));
    proof
        .resolver
        .insert(&page_embed("c"), resolved("c", "C", "!{{ kind=wiki }}"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "深すぎる"), "{texts:?}");
}

#[test]
fn unlinking_a_query_deletes_its_line_and_one_undo_restores_it() {
    let proof = Proof::new();
    let source = "intro\n!{{ tag:foo }}\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
    click_text_node(&mut ui, &proof, "リンク解除");
    assert_eq!(proof.source.get_untracked(), "intro\nafter\n");
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn unlinking_an_interpreter_deletes_its_line_and_one_undo_restores_it() {
    let proof = Proof::new();
    let source = "intro\n![wiki/links()]\nafter\n";
    proof.source.set(source.to_owned());
    proof.resolver.insert(
        &interpreter_embed("wiki/links", ""),
        EmbedState::Resolved(EmbedContent {
            id: String::new(),
            title: "wiki/links".to_owned(),
            kind: "interpreter".to_owned(),
            language: "text/plain".to_owned(),
            body: "linked pages".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    click_text_node(&mut ui, &proof, &icons::MORE_HORIZ.ch.to_string());
    click_text_node(&mut ui, &proof, "リンク解除");
    assert_eq!(proof.source.get_untracked(), "intro\nafter\n");
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), source);
}

#[test]
fn unlink_embed_range_rejects_a_stale_block() {
    let body = "intro\n![[id:p2]]\n";
    let start = body.find("![[id:p2]]").unwrap();
    let source = "![[id:p2]]";
    assert_eq!(
        unlink_embed_range(body, start, source, true),
        Some(start..start + 1)
    );
    assert_eq!(
        unlink_embed_range("intro\n![[id:p3]]\n", start, source, true),
        None,
        "a changed block leaves the body alone"
    );
    assert_eq!(
        unlink_embed_range("intro\n  ![[id:p2]]\n", start, source, true),
        None,
        "a shifted block leaves the body alone"
    );
    assert_eq!(
        unlink_embed_range("intro\n![[id:p2]]\nafter\n", start, source, false),
        Some(start..start + source.len() + 1),
        "a non-page embed deletes its line including the newline"
    );
    let last = "intro\n![[id:p2]]";
    assert_eq!(
        unlink_embed_range(last, start, source, false),
        Some(start..last.len()),
        "a final line without a newline is deleted whole"
    );
}

#[test]
fn link_at_reads_the_target_of_a_wiki_link_only() {
    let text = "a [[Folio]] b";
    assert_eq!(link_at(text, 5).as_deref(), Some("Folio"));
    assert_eq!(link_at(text, 0), None, "a plain byte is not a link");
    assert_eq!(link_at(text, 13), None, "past the link");
    let labelled = "a [[Folio|表示名]] b";
    let label = labelled.find("表示名").unwrap();
    assert_eq!(
        link_at(labelled, label + 1).as_deref(),
        Some("Folio"),
        "a labelled link resolves through its target"
    );
    assert_eq!(
        link_at("see https://example.org/x", 6),
        None,
        "a web link is not a wiki link"
    );
    assert_eq!(link_at("[[  ]]", 2), None, "an empty target");

    let editor = editor_ref();
    let hit = link_hit_at(text, 5, editor).expect("a wiki link");
    assert_eq!(hit.kind, LinkKind::Wiki);
    let click = hit.click.as_ref().expect("a wiki link location");
    assert_eq!(click.range, 2..11);
    assert_eq!(hit.target, "Folio");
    assert_eq!(click.label, "Folio");
    assert_eq!(click.source, "[[Folio]]");
    assert_eq!(click.editor, editor, "the click keeps its source editor");

    let labelled = "a [[Folio|表示名]] b";
    let label = labelled.find("表示名").unwrap();
    let hit = link_hit_at(labelled, label + 1, editor).expect("a labelled wiki link");
    let click = hit.click.as_ref().expect("a labelled wiki link location");
    assert_eq!(hit.kind, LinkKind::Wiki);
    assert_eq!(click.range, 2..labelled.find("]]").unwrap() + 2);
    assert_eq!(hit.target, "Folio");
    assert_eq!(click.label, "表示名");
    assert_eq!(click.source, "[[Folio|表示名]]");

    let bold = "**[[Folio]]**";
    let hit = link_hit_at(bold, 5, editor).expect("a link inside bold text");
    let click = hit.click.as_ref().expect("a link location");
    assert_eq!(click.range, 2..11);
    assert_eq!(click.source, "[[Folio]]");

    let empty_label = "a [[Folio|]] b";
    let hit = link_hit_at(empty_label, 5, editor).expect("an empty-label link");
    let click = hit.click.as_ref().expect("an empty-label link location");
    assert_eq!(
        click.range,
        2..empty_label.find("]]").unwrap() + 2,
        "the empty-label pipe is part of the link range"
    );
    assert_eq!(click.label, "Folio");
    assert_eq!(click.source, "[[Folio|]]");

    let fragment = "a [[Dup#節]] b";
    let hit = link_hit_at(fragment, 5, editor).expect("a fragment link");
    let click = hit.click.as_ref().expect("a fragment link location");
    assert_eq!(hit.target, "Dup#節");
    assert_eq!(click.source, "[[Dup#節]]");
}

#[test]
fn link_hit_at_reads_markdown_and_bare_web_links_without_a_normalization_click() {
    let editor = editor_ref();
    let markdown = "see [仕様](https://example.net/a) now";
    let label = markdown.find("仕様").unwrap();
    let hit = link_hit_at(markdown, label + 1, editor).expect("a markdown web link");
    assert_eq!(hit.kind, LinkKind::Web);
    assert_eq!(hit.target, "https://example.net/a");
    assert!(hit.click.is_none(), "web links never normalize a wiki link");

    let bare = "see https://example.org/x now";
    let at = bare.find("https://").unwrap();
    let hit = link_hit_at(bare, at + 1, editor).expect("a bare web link");
    assert_eq!(hit.kind, LinkKind::Web);
    assert_eq!(hit.target, "https://example.org/x");
    assert!(hit.click.is_none());
}

#[test]
fn urls_in_code_blocks_and_inline_code_are_not_activatable() {
    let code = "intro\n\n```\nhttps://example.org/x\n```\n";
    let at = code.find("https://").unwrap() + 1;
    assert!(
        link_is_in_code_or_embed(code, at),
        "a URL inside a code block is not a body link"
    );
    assert!(
        link_hit_at("`https://example.org/x`", 5, editor_ref()).is_none(),
        "a URL inside inline code is not a web link span"
    );
}

#[test]
fn links_in_code_and_embed_blocks_are_not_activatable() {
    let code = "intro\n\n```rust\nlet link = \"[[Dup]]\";\n```\n";
    let at = code.find("[[Dup]]").unwrap() + 2;
    assert!(link_is_in_code_or_embed(code, at));
    assert!(!link_is_in_code_or_embed(code, code.find("intro").unwrap()));

    let embed = "![[Dup]]\n";
    let at = embed.find("[[Dup]]").unwrap() + 2;
    assert!(link_is_in_code_or_embed(embed, at));
}

#[test]
fn link_decoration_resolves_aliases_and_heading_fragments() {
    let titles = title_set(["Folio".to_owned(), "別名".to_owned()]);
    let titles = titles.borrow();
    assert!(!link_is_missing("Folio", &titles));
    assert!(!link_is_missing("Folio#節", &titles));
    assert!(!link_is_missing("別名#節", &titles));
    assert!(!link_is_missing("id:abc#節", &titles));
    assert!(link_is_missing("未作成", &titles));
}

#[test]
fn missing_links_use_a_quiet_dashed_underline_and_both_link_kinds_point() {
    let proof = Proof::new();
    proof.source.set("[[Missing]] and [[Folio]]\n".to_owned());
    let _ui = mount(proof.clone());
    let node = find_text_containing(&proof, "Missing").expect("the link text");
    let spans = with_doc(|d| {
        let NodeKind::Text(t) = &d.nodes[node].kind else {
            panic!("a text node");
        };
        let rich = t.rich.as_deref().expect("the styled link spans");
        let missing = t.text.find("Missing").expect("missing label");
        let resolved = t.text.find("Folio").expect("resolved label");
        let style_of = |at: usize| {
            rich.spans
                .iter()
                .find(|span| span.range.contains(&at))
                .map(|span| {
                    (
                        span.style.color,
                        span.style.underline,
                        span.style.cursor,
                        span.dashed_underline,
                    )
                })
                .expect("a span at the glyph")
        };
        (style_of(missing), style_of(resolved))
    });
    assert_eq!(spans.0.0, Some(MISSING_BODY), "missing links are quieter");
    assert_eq!(spans.0.1, Some(true), "missing links are underlined");
    assert!(spans.0.3, "the missing underline is dashed");
    assert_eq!(
        spans.0.2,
        Some(Some(CursorIcon::Pointer)),
        "missing links point"
    );
    assert_eq!(spans.1.0, Some(ACCENT), "resolved links stay accent");
    assert_eq!(
        spans.1.2,
        Some(Some(CursorIcon::Pointer)),
        "resolved links point"
    );
    assert!(!spans.1.3, "resolved links have no dash mark");
}

#[test]
fn a_single_click_navigates_a_link_even_when_its_markers_reveal_under_the_pointer() {
    let proof = Proof::new();
    proof.source.set("intro\n[[Folio|Label]]".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    // Inactive line hides `[[` and `|Folio`; press on the visible label.
    let label_start = proof.source.get_untracked().find("Label").unwrap();
    let link = point_in_line_range(&proof, 1, label_start..label_start + 5);
    click(&mut ui, link, 0);

    let opened = proof.links.borrow();
    assert_eq!(opened.len(), 1, "the first click opens the link");
    assert_eq!(opened[0].target, "Folio");
    assert_eq!(opened[0].gesture, LinkGesture::Current);
}

#[test]
fn clicking_a_link_opens_it_with_the_click_gesture_and_a_plain_byte_does_not() {
    let proof = Proof::new();
    proof.source.set("[[Folio]]\nplain".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let link = point_in_line_range(&proof, 0, 2..7);
    click(&mut ui, link, 0);
    let opened = proof.links.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].target, "Folio");
    assert_eq!(opened[0].gesture, LinkGesture::Current);
    let clicked = opened[0].click.as_ref().expect("host body link location");
    assert_eq!(clicked.range, 0..9);
    assert_eq!(clicked.label, "Folio");
    assert_eq!(clicked.source, "[[Folio]]");
    drop(opened);

    proof.links.borrow_mut().clear();
    click_with(
        &mut ui,
        link,
        PointerButton::Primary,
        Modifiers::PRIMARY,
        100,
    );
    assert_eq!(proof.links.borrow().len(), 1);
    assert_eq!(proof.links.borrow()[0].target, "Folio");
    assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::Background);

    // Ctrl+Shift opens a foreground tab.
    proof.links.borrow_mut().clear();
    click_with(
        &mut ui,
        link,
        PointerButton::Primary,
        Modifiers::PRIMARY.with_shift(),
        200,
    );
    assert_eq!(proof.links.borrow().len(), 1);
    assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::NewTab);

    // Shift alone sends the page to another window (smart MRU send).
    proof.links.borrow_mut().clear();
    click_with(
        &mut ui,
        link,
        PointerButton::Primary,
        Modifiers::default().with_shift(),
        220,
    );
    assert_eq!(proof.links.borrow().len(), 1);
    assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::SendToWindow);

    proof.links.borrow_mut().clear();
    click(&mut ui, point_in_line_range(&proof, 1, 10..15), 300);
    assert!(
        proof.links.borrow().is_empty(),
        "a non-link byte must not navigate: {:?}",
        proof.links.borrow()
    );
}

/// A middle click (Linux/Wayland three-finger tap) opens the link in a
/// background tab, the same as Ctrl/Cmd+click.
#[test]
fn a_middle_click_opens_a_background_tab() {
    let proof = Proof::new();
    proof.source.set("[[Folio]]\nplain".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let link = point_in_line_range(&proof, 0, 2..7);
    click_with(
        &mut ui,
        link,
        PointerButton::Middle,
        Modifiers::default(),
        0,
    );

    assert_eq!(proof.links.borrow().len(), 1);
    assert_eq!(proof.links.borrow()[0].target, "Folio");
    assert_eq!(proof.links.borrow()[0].gesture, LinkGesture::Background);
}

fn interpreter_embed(provider: &str, args: &str) -> EmbedRef {
    EmbedRef::Interpreter {
        provider: provider.to_owned(),
        args: args.to_owned(),
    }
}

#[test]
fn an_unresolved_interpreter_has_a_quiet_placeholder_without_a_menu() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![wiki/links()]\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "参照不可"), "{texts:?}");
    assert!(texts.iter().any(|text| text == "wiki"), "{texts:?}");
    assert!(texts.iter().any(|text| text == "links"), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
        "an unresolved interpreter offers no menu: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| *text == icons::REFRESH.ch.to_string()),
        "an unresolved interpreter offers no rerun: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| {
            *text == icons::EXPAND_MORE.ch.to_string()
                || *text == icons::CHEVRON_RIGHT.ch.to_string()
        }),
        "an unresolved interpreter has no fold chevron: {texts:?}"
    );
}

#[test]
fn an_interpreter_depth_four_fallback_is_plain_text_not_a_link() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:p2#sec]]\n".to_owned());
    proof.resolver.insert(
        &EmbedRef::Page(LinkTarget {
            raw: "id:p2#sec".to_owned(),
            id: Some("p2".to_owned()),
            title: None,
            fragment: Some("sec".to_owned()),
            label: None,
        }),
        resolved("p2", "Two", "body\n\n![wiki/foo()]\n"),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let node = find_text_node(&proof, "wiki/foo").expect("the fallback text is drawn");
    with_doc(|document| {
        let color = document.nodes[node].computed.color;
        assert_eq!(
            color, TEXT_MUTED,
            "the fallback is quiet text, not an accent link"
        );
        let parent = document.nodes[node]
            .parent
            .expect("the fallback text has a wrapper");
        assert!(
            document.nodes[parent].listeners.click.is_none(),
            "the fallback wrapper does not open anything"
        );
        let mut stack = vec![parent];
        let mut fold = false;
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && (text.text == icons::EXPAND_MORE.ch.to_string()
                    || text.text == icons::CHEVRON_RIGHT.ch.to_string())
            {
                fold = true;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        assert!(
            !fold,
            "the depth-4 interpreter fallback row has no fold chevron"
        );
    });
}

#[test]
fn an_interpreter_block_has_a_rounded_bottom_body() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![wiki/links()]\n".to_owned());
    proof.resolver.insert(
        &interpreter_embed("wiki/links", ""),
        EmbedState::Resolved(EmbedContent {
            id: String::new(),
            title: "wiki/links".to_owned(),
            kind: "interpreter".to_owned(),
            language: "text/plain".to_owned(),
            body: "linked pages".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let node = find_text_node(&proof, "linked pages").expect("the display is drawn");
    with_doc(|document| {
        let parent = document.nodes[node].parent.expect("body text has a parent");
        assert_eq!(
            document.nodes[parent].computed.radius_bottom_right, 10.0,
            "the interpreter body's bottom corners are rounded"
        );
    });
}

#[test]
fn an_interpreter_result_folds_from_the_cap_and_keeps_rerun_and_menu() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![hledger()]\n".to_owned());
    proof.resolver.insert(
        &interpreter_embed("hledger", ""),
        EmbedState::Resolved(EmbedContent {
            id: String::new(),
            title: "hledger".to_owned(),
            kind: "interpreter".to_owned(),
            language: "text/plain".to_owned(),
            body: "linked pages".to_owned(),
            partial: false,
            attachment: None,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let cap_radii = |proof: &Proof| -> (f32, f32) {
        let provider = find_text_node(proof, "hledger")
            .unwrap_or_else(|| panic!("provider label in {:?}", text_nodes(proof)));
        with_doc(|document| {
            let mut id = provider;
            loop {
                let computed = &document.nodes[id].computed;
                if computed.background == SURFACE_RAISED {
                    return (computed.radius_bottom_left, computed.radius_bottom_right);
                }
                id = document.nodes[id]
                    .parent
                    .expect("the interpreter cap is an ancestor");
            }
        })
    };
    assert!(find_text_node(&proof, "linked pages").is_some());
    let before = cap_radii(&proof);
    assert_ne!(before.0, BLOCK_RADIUS, "expanded cap bottom stays square");

    click_text_node(&mut ui, &proof, &icons::EXPAND_MORE.ch.to_string());

    assert!(
        find_text_node(&proof, "linked pages").is_none(),
        "folding hides the display immediately"
    );
    assert!(
        find_text_node(&proof, &icons::CHEVRON_RIGHT.ch.to_string()).is_some(),
        "the folded cap shows the collapsed chevron"
    );
    let texts = text_nodes(&proof);
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::REFRESH.ch.to_string()),
        "folding keeps the rerun control: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::MORE_HORIZ.ch.to_string()),
        "folding keeps the menu control: {texts:?}"
    );
    assert_eq!(
        cap_radii(&proof),
        (BLOCK_RADIUS, BLOCK_RADIUS),
        "a folded cap has all four corners rounded"
    );

    click_text_node(&mut ui, &proof, &icons::CHEVRON_RIGHT.ch.to_string());

    assert!(
        find_text_node(&proof, "linked pages").is_some(),
        "expanding brings the display back"
    );
    let after = cap_radii(&proof);
    assert_ne!(after.0, BLOCK_RADIUS, "expanded cap bottom returns square");
}

#[test]
fn interpreter_error_and_unavailable_lines_have_no_fold_chevron() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n![wiki/error()]\n\n![wiki/unavailable()]\n".to_owned());
    proof.resolver.insert(
        &interpreter_embed("wiki/error", ""),
        EmbedState::InterpreterError {
            code: Some(500),
            contract_code: "interpreter_error".to_owned(),
            message: "provider failed".to_owned(),
        },
    );
    proof.resolver.insert(
        &interpreter_embed("wiki/unavailable", ""),
        EmbedState::InterpreterUnavailable,
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text == "実行できませんでした"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == "未接続"), "{texts:?}");
    assert!(
        !texts.iter().any(|text| {
            *text == icons::EXPAND_MORE.ch.to_string()
                || *text == icons::CHEVRON_RIGHT.ch.to_string()
        }),
        "one-line error and unavailable rows have no fold chevron: {texts:?}"
    );
}

#[test]
fn interpreter_displays_render_text_markdown_and_images_in_order() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![demo/mixed()]\n".to_owned());
    proof.resolver.insert(
        &interpreter_embed("demo/mixed", ""),
        EmbedState::Resolved(EmbedContent {
            kind: "interpreter".to_owned(),
            displays: vec![
                InterpreterDisplay::Text {
                    media_type: "text/plain".to_owned(),
                    text: "plain line".to_owned(),
                },
                InterpreterDisplay::Text {
                    media_type: "text/markdown".to_owned(),
                    text: "## heading\n\n**bold** item".to_owned(),
                },
                InterpreterDisplay::Image {
                    media_type: "image/png".to_owned(),
                    bytes: Arc::from(tiny_png().into_boxed_slice()),
                    alt: Some("graph".to_owned()),
                },
                InterpreterDisplay::Fallback {
                    media_type: "text/html".to_owned(),
                    text: "<b>raw</b>".to_owned(),
                },
            ],
            data_text: "{}".to_owned(),
            partial: true,
            watermark: Some("w1".to_owned()),
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "plain line"), "{texts:?}");
    assert!(
        texts.iter().any(|text| text.contains("heading")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text.contains("bold")), "{texts:?}");
    assert!(
        texts.iter().any(|text| text == "text/html"),
        "the unknown media type keeps its label: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "<b>raw</b>"),
        "unknown media type text is never interpreted as markup: {texts:?}"
    );
    assert!(texts.iter().any(|text| text == "一部"), "{texts:?}");
    assert!(texts.iter().any(|text| text == "w1"), "{texts:?}");
    assert!(image_node(&proof).is_some(), "the base64 image is drawn");
}

#[test]
fn interpreter_empty_displays_render_the_data_json_fallback() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![demo/data()]\n".to_owned());
    let data = serde_json::to_string_pretty(&serde_json::json!({
        "pages": [{"id": "p2"}]
    }))
    .expect("json");
    proof.resolver.insert(
        &interpreter_embed("demo/data", ""),
        EmbedState::Resolved(EmbedContent {
            kind: "interpreter".to_owned(),
            data_text: data,
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text.contains("\"id\": \"p2\"")),
        "empty displays fall back to pretty data JSON: {texts:?}"
    );
}

#[test]
fn interpreter_many_lines_render_as_a_single_block_text_node() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![demo/long()]\n".to_owned());
    let last = MAX_INTERPRETER_RENDERED_LINES + 50;
    let body = (0..=last)
        .map(|index| format!("row {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    proof.resolver.insert(
        &interpreter_embed("demo/long", ""),
        EmbedState::Resolved(EmbedContent {
            kind: "interpreter".to_owned(),
            displays: vec![InterpreterDisplay::Text {
                media_type: "text/plain".to_owned(),
                text: body,
            }],
            ..EmbedContent::default()
        }),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    let row_nodes: Vec<&String> = texts
        .iter()
        .filter(|text| text.starts_with("row "))
        .collect();
    assert_eq!(
        row_nodes.len(),
        1,
        "many lines must not become one child widget per line: {}",
        row_nodes.len()
    );
    assert!(row_nodes[0].contains("row 0"), "{:?}", row_nodes[0]);
    assert!(
        row_nodes[0].contains(&format!("row {last}")),
        "the block keeps all lines: {:?}",
        row_nodes[0]
    );
}

#[test]
fn interpreter_running_block_offers_cancel_and_reports_it() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![wiki/links()]\n".to_owned());
    let invocation_id = "ef".repeat(32);
    proof.resolver.insert(
        &interpreter_embed("wiki/links", ""),
        EmbedState::InterpreterRunning {
            invocation_id: invocation_id.clone(),
        },
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "実行中"), "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::CLOSE.ch.to_string()),
        "the running block offers cancel: {texts:?}"
    );
    click_text_node(&mut ui, &proof, &icons::CLOSE.ch.to_string());
    assert_eq!(proof.resolver.cancels(), vec![invocation_id]);
}

#[test]
fn interpreter_mismatch_and_cancelled_states_are_quiet_and_rerunnable() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n![wiki/mismatch()]\n\n![wiki/cancelled()]\n".to_owned());
    proof.resolver.insert(
        &interpreter_embed("wiki/mismatch", ""),
        EmbedState::InterpreterMismatch {
            message: "manifest changed".to_owned(),
        },
    );
    proof.resolver.insert(
        &interpreter_embed("wiki/cancelled", ""),
        EmbedState::InterpreterCancelled,
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text == "定義が更新されました"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "再実行してください"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "キャンセルしました"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| *text == icons::REFRESH.ch.to_string()),
        "both states keep the rerun control: {texts:?}"
    );
    click_text_node(&mut ui, &proof, &icons::REFRESH.ch.to_string());
    assert_eq!(
        proof.resolver.reruns().len(),
        1,
        "the rerun control asks the resolver to re-run the embed"
    );
}

#[test]
fn an_attachment_embed_is_an_inline_image_without_a_cap_or_filename() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("att"),
        attachment_embed("att", "receipt.png", Some(tiny_png())),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    assert!(image_node(&proof).is_some(), "the image is drawn");
    let texts = text_nodes(&proof);
    assert!(
        !texts.iter().any(|text| text == "receipt.png"),
        "the filename is hidden without hover: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| *text == icons::OPEN_IN_NEW.ch.to_string()),
        "an attachment has no cap or open button: {texts:?}"
    );
    assert_eq!(
        hairline_bottom_lines(&proof),
        0,
        "an attachment has no closing line"
    );
}

#[test]
fn an_attachment_filename_appears_only_while_hovered() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("att"),
        attachment_embed("att", "receipt.png", Some(tiny_png())),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let image = image_node(&proof).expect("the image is drawn");
    let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));

    hover_at(&mut ui, at(rect, 0.5, 0.5));
    let texts = text_nodes(&proof);
    assert!(
        texts.iter().any(|text| text == "receipt.png"),
        "hover shows the filename: {texts:?}"
    );

    leave(&mut ui);
    let texts = text_nodes(&proof);
    assert!(
        !texts.iter().any(|text| text == "receipt.png"),
        "the filename hides again: {texts:?}"
    );
}

#[test]
fn a_missing_attachment_shows_its_filename_and_a_quiet_retry() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("att"),
        attachment_embed("att", "receipt.png", None),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    assert!(image_node(&proof).is_none(), "no image before bytes arrive");
    let texts = text_nodes(&proof);
    assert!(texts.iter().any(|text| text == "receipt.png"), "{texts:?}");
    let refresh = icons::REFRESH.ch.to_string();
    assert!(texts.contains(&refresh), "{texts:?}");
    click_text_node(&mut ui, &proof, &refresh);
    assert_eq!(
        proof.resolver.retried_attachments(),
        vec!["page:id:att".to_owned()]
    );
}

#[test]
fn clicking_an_attachment_image_asks_to_open_it() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("att"),
        attachment_embed("att", "receipt.png", Some(tiny_png())),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let image = image_node(&proof).expect("the image is drawn");
    let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
    click(&mut ui, at(rect, 0.5, 0.5), 0);
    assert_eq!(
        proof.resolver.opened_attachments(),
        vec!["receipt.png".to_owned()]
    );
}

#[test]
fn an_attachment_context_menu_offers_copy_save_and_external_open() {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    proof.resolver.insert(
        &page_embed("att"),
        attachment_embed("att", "receipt.png", Some(tiny_png())),
    );
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let image = image_node(&proof).expect("the image is drawn");
    let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
    let right_click = at(rect, 0.5, 0.5);
    for (label, check) in [
        (
            "画像をコピー",
            Box::new(|resolver: &StaticEmbedResolver| resolver.copied_attachments())
                as Box<dyn Fn(&StaticEmbedResolver) -> Vec<String>>,
        ),
        (
            "名前を付けて保存",
            Box::new(|resolver: &StaticEmbedResolver| resolver.saved_attachments()),
        ),
        (
            "外部アプリで開く",
            Box::new(|resolver: &StaticEmbedResolver| resolver.externally_opened_attachments()),
        ),
    ] {
        click_with(
            &mut ui,
            right_click,
            PointerButton::Secondary,
            Modifiers::default(),
            0,
        );
        let texts = text_nodes(&proof);
        assert!(texts.iter().any(|text| text == label), "{texts:?}");
        click_text_node(&mut ui, &proof, label);
        assert_eq!(check(&proof.resolver), vec!["receipt.png".to_owned()]);
    }
}

fn attachment_action_proof() -> Proof {
    let proof = Proof::new();
    proof.source.set("intro\n\n![[id:att]]\n".to_owned());
    let mut state = attachment_embed("att", "receipt.png", Some(tiny_png()));
    if let EmbedState::Resolved(content) = &mut state
        && let Some(attachment) = content.attachment.as_mut()
    {
        // The action row is anchored to the image's right edge; a 4x3
        // placeholder puts it off the window and makes it unclickable.
        attachment.width = Some(400);
        attachment.height = Some(300);
    }
    proof.resolver.insert(&page_embed("att"), state);
    proof
}

fn mount_attachment_actions(proof: &Proof) -> Ui {
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let image = image_node(proof).expect("the image is drawn");
    let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
    hover_at(&mut ui, at(rect, 0.5, 0.5));
    ui
}

#[test]
fn copy_attachment_button_shows_check_then_restores() {
    let proof = attachment_action_proof();
    let mut ui = mount_attachment_actions(&proof);
    let copy_glyph = icons::CONTENT_COPY.ch.to_string();
    let check_glyph = icons::CHECK.ch.to_string();

    click_text_node(&mut ui, &proof, &copy_glyph);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&check_glyph), "{texts:?}");
    assert!(
        !texts.contains(&copy_glyph),
        "the copy icon is replaced by the check: {texts:?}"
    );
    assert_eq!(
        proof.resolver.copied_attachments(),
        vec!["receipt.png".to_owned()]
    );
    assert!(proof.resolver.notifications().is_empty());

    advance_ui(&mut ui, 1_600);
    let texts = text_nodes(&proof);
    assert!(!texts.contains(&check_glyph), "{texts:?}");
    assert!(texts.contains(&copy_glyph), "{texts:?}");
}

#[test]
fn copy_attachment_failure_shows_a_warning_and_notification() {
    let proof = attachment_action_proof();
    proof
        .resolver
        .set_copy_result(Err("wl-copy exited with 1".to_owned()));
    let mut ui = mount_attachment_actions(&proof);
    let copy_glyph = icons::CONTENT_COPY.ch.to_string();
    let warning_glyph = icons::WARNING.ch.to_string();

    click_text_node(&mut ui, &proof, &copy_glyph);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&warning_glyph), "{texts:?}");
    assert_eq!(
        proof.resolver.notifications(),
        vec!["コピーできませんでした".to_owned()]
    );

    advance_ui(&mut ui, 1_600);
    let texts = text_nodes(&proof);
    assert!(!texts.contains(&warning_glyph), "{texts:?}");
    assert!(texts.contains(&copy_glyph), "{texts:?}");
}

#[test]
fn save_attachment_success_shows_check_and_saved_path() {
    let proof = attachment_action_proof();
    proof
        .resolver
        .set_save_result(Ok(Some(std::path::PathBuf::from("Downloads/receipt.png"))));
    let mut ui = mount_attachment_actions(&proof);
    let download_glyph = icons::DOWNLOAD.ch.to_string();
    let check_glyph = icons::CHECK.ch.to_string();

    click_text_node(&mut ui, &proof, &download_glyph);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&check_glyph), "{texts:?}");
    assert!(
        !texts.contains(&download_glyph),
        "the download icon is replaced by the check: {texts:?}"
    );
    assert_eq!(
        proof.resolver.notifications(),
        vec!["保存しました: Downloads/receipt.png".to_owned()]
    );

    advance_ui(&mut ui, 1_600);
    let texts = text_nodes(&proof);
    assert!(!texts.contains(&check_glyph), "{texts:?}");
    assert!(texts.contains(&download_glyph), "{texts:?}");
}

#[test]
fn save_attachment_cancel_keeps_the_button_and_shows_nothing() {
    let proof = attachment_action_proof();
    proof.resolver.set_save_result(Ok(None));
    let mut ui = mount_attachment_actions(&proof);
    let download_glyph = icons::DOWNLOAD.ch.to_string();
    let check_glyph = icons::CHECK.ch.to_string();

    click_text_node(&mut ui, &proof, &download_glyph);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&download_glyph), "{texts:?}");
    assert!(!texts.contains(&check_glyph), "{texts:?}");
    assert!(proof.resolver.notifications().is_empty());

    advance_ui(&mut ui, 1_600);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&download_glyph), "{texts:?}");
    assert!(proof.resolver.notifications().is_empty());
}

#[test]
fn save_attachment_failure_shows_a_warning_and_notification() {
    let proof = attachment_action_proof();
    proof
        .resolver
        .set_save_result(Err("画像を保存できません: disk full".to_owned()));
    let mut ui = mount_attachment_actions(&proof);
    let download_glyph = icons::DOWNLOAD.ch.to_string();
    let warning_glyph = icons::WARNING.ch.to_string();

    click_text_node(&mut ui, &proof, &download_glyph);
    let texts = text_nodes(&proof);
    assert!(texts.contains(&warning_glyph), "{texts:?}");
    assert_eq!(
        proof.resolver.notifications(),
        vec!["保存できませんでした".to_owned()]
    );

    advance_ui(&mut ui, 1_600);
    let texts = text_nodes(&proof);
    assert!(!texts.contains(&warning_glyph), "{texts:?}");
    assert!(texts.contains(&download_glyph), "{texts:?}");
}

#[test]
fn attachment_context_menu_copy_and_save_show_notifications() {
    let proof = attachment_action_proof();
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let image = image_node(&proof).expect("the image is drawn");
    let rect = with_doc(|d| d.window_rect(image).expect("image laid out"));
    let right_click = at(rect, 0.5, 0.5);
    let open_menu = |ui: &mut Ui| {
        click_with(
            ui,
            right_click,
            PointerButton::Secondary,
            Modifiers::default(),
            0,
        );
    };

    open_menu(&mut ui);
    click_text_node(&mut ui, &proof, "画像をコピー");
    assert_eq!(
        proof.resolver.notifications(),
        vec!["コピーしました".to_owned()]
    );

    proof
        .resolver
        .set_save_result(Ok(Some(std::path::PathBuf::from("Downloads/receipt.png"))));
    open_menu(&mut ui);
    click_text_node(&mut ui, &proof, "名前を付けて保存");
    assert_eq!(
        proof.resolver.notifications(),
        vec![
            "コピーしました".to_owned(),
            "保存しました: Downloads/receipt.png".to_owned()
        ]
    );

    proof
        .resolver
        .set_copy_result(Err("wl-copy exited with 1".to_owned()));
    open_menu(&mut ui);
    click_text_node(&mut ui, &proof, "画像をコピー");
    assert_eq!(
        proof.resolver.notifications().last().map(String::as_str),
        Some("コピーできませんでした")
    );

    proof.resolver.set_save_result(Ok(None));
    let before_cancel = proof.resolver.notifications().len();
    open_menu(&mut ui);
    click_text_node(&mut ui, &proof, "名前を付けて保存");
    assert_eq!(
        proof.resolver.notifications().len(),
        before_cancel,
        "a cancelled save dialog stays quiet"
    );

    proof
        .resolver
        .set_save_result(Err("画像を保存できません: disk full".to_owned()));
    open_menu(&mut ui);
    click_text_node(&mut ui, &proof, "名前を付けて保存");
    assert_eq!(
        proof.resolver.notifications().last().map(String::as_str),
        Some("保存できませんでした")
    );
}

#[test]
fn contain_size_keeps_the_aspect_ratio_and_never_upscales_inline() {
    assert_eq!(
        contain_size(120.0, 80.0, 800.0, 630.0, false),
        (120.0, 80.0)
    );
    assert_eq!(
        contain_size(2000.0, 4000.0, 960.0, 630.0, false),
        (315.0, 630.0)
    );
    let (width, height) = contain_size(4.0, 3.0, 1000.0, 580.0, true);
    assert!(
        (width / height - 4.0 / 3.0).abs() < 0.001,
        "{width}x{height}"
    );
    assert!(height <= 580.0);
}

#[test]
fn attachment_widget_key_tracks_metadata_changes() {
    fn widget_key(state: EmbedState) -> u64 {
        let resolver: Rc<dyn EmbedResolver> = Rc::new(StaticEmbedResolver::default());
        embed_block_widget(
            0,
            page_embed("att"),
            state,
            3,
            "![[id:att]]".to_owned(),
            resolver,
            "doc".to_owned(),
            node_ref(),
            None,
            None,
            None,
            None,
        )
        .key
    }
    let base = attachment_embed("att", "receipt.png", Some(tiny_png()));
    let base_key = widget_key(base.clone());
    assert_eq!(widget_key(base.clone()), base_key);
    let changed = |mutate: fn(&mut AttachmentContent)| {
        let mut state = base.clone();
        let EmbedState::Resolved(content) = &mut state else {
            panic!("resolved attachment");
        };
        mutate(content.attachment.as_mut().expect("attachment"));
        widget_key(state)
    };
    assert_ne!(
        changed(|attachment| attachment.name = "other.png".to_owned()),
        base_key
    );
    assert_ne!(
        changed(|attachment| attachment.media_type = "image/jpeg".to_owned()),
        base_key
    );
    assert_ne!(changed(|attachment| attachment.width = Some(99)), base_key);
    assert_ne!(changed(|attachment| attachment.height = Some(99)), base_key);
}

/// The first click-listening node inside a row, laid out in window space.
fn row_clickable_rect(proof: &Proof, row: usize) -> Option<RectI> {
    let host = proof.host.get()?;
    with_doc(|d| {
        let row_id = *d.nodes[host].children.get(row)?;
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            if d.nodes[id].listeners.click.is_some()
                && let Some(rect) = d.window_rect(id)
            {
                return Some(rect);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

/// The scroll container around the proof's editor column.
fn scroll_container(proof: &Proof) -> NodeId {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut current = Some(host);
        while let Some(id) = current {
            if d.nodes[id].computed.overflow_y == Overflow::Scroll {
                return id;
            }
            current = d.nodes[id].parent;
        }
        panic!("the editor has a vertical scroll container");
    })
}

fn scroll_offset_y(scroll: NodeId) -> i32 {
    with_doc(|d| d.nodes[scroll].scroll.y)
}

fn scroll_to_y(ui: &mut Ui, scroll: NodeId, y: i32) {
    with_doc(|d| {
        d.nodes[scroll].scroll.y = y;
        d.mark_scrolled(scroll);
    });
    ui.update();
}

/// The task checkbox clickable box anywhere in the editor, including rows
/// that only get nodes after scrolling away from the caret.
fn checkbox_rect(proof: &Proof) -> Option<RectI> {
    let host = proof.host.get()?;
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if d.nodes[id].listeners.click.is_some()
                && let Some(rect) = d.window_rect(id)
                && rect.height < 40
            {
                return Some(rect);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
}

fn long_task_document() -> String {
    let mut source = String::new();
    for index in 0..80 {
        source.push_str(&format!("line {index}\n"));
    }
    source.push_str("- [ ] todo\n");
    source
}

fn row_has_background(proof: &Proof, row: usize, color: Color) -> bool {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            if d.nodes[id].computed.background == color {
                return true;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        false
    })
}

fn row_background_height(proof: &Proof, row: usize, color: Color) -> Option<f32> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if node.computed.background == color
                && let Some(Length::Px(height)) = node.style.base.height
            {
                return Some(height);
            }
            stack.extend(node.children.iter().copied());
        }
        None
    })
}

fn row_has_border(proof: &Proof, row: usize, color: Color) -> bool {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if node.computed.border_color == color && node.computed.border_left_width > 0.0 {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
        false
    })
}

/// Guide strokes painted by a row's background tile, expanded to window
/// rectangles. A solid guide covers the whole line container; a dashed
/// guide is cut into its on-runs.
fn row_guide_rects(proof: &Proof, row: usize) -> Vec<RectI> {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let Some(row_rect) = d.window_rect(row_id) else {
            return Vec::new();
        };
        let Some(ImageSource::Pixels(pixels)) = &d.nodes[row_id].computed.background_image else {
            return Vec::new();
        };
        let width = pixels.width as usize;
        let height = pixels.height as usize;
        let colored = |x: usize, y: usize| -> bool {
            let at = (y * width + x) * 4;
            pixels.data.get(at + 3).copied().unwrap_or(0) > 0
        };
        let rows: Vec<bool> = (0..height)
            .map(|y| (0..width).any(|x| colored(x, y)))
            .collect();
        let _ = rows;
        let mut columns = Vec::new();
        let mut x = 0;
        while x < width {
            if !(0..height).any(|y| colored(x, y)) {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && (0..height).any(|y| colored(x, y)) {
                x += 1;
            }
            let pattern: Vec<bool> = (0..height).map(|y| colored(start, y)).collect();
            columns.push((start, x - start, pattern));
        }
        let mut out = Vec::new();
        for (col, col_width, pattern) in columns {
            if pattern.iter().all(|on| *on) {
                out.push(RectI::new(
                    row_rect.x + col as i32,
                    row_rect.y,
                    col_width as i32,
                    row_rect.height,
                ));
                continue;
            }
            let phase = match &d.nodes[row_id].computed.background_position {
                (_, Length::Px(value)) => (-*value).round() as i32,
                _ => 0,
            };
            let mut y = 0;
            while y < row_rect.height {
                let sample = ((y + phase).rem_euclid(height as i32)) as usize;
                if !pattern[sample] {
                    y += 1;
                    continue;
                }
                let start = y;
                while y < row_rect.height {
                    let sample = ((y + phase).rem_euclid(height as i32)) as usize;
                    if !pattern[sample] {
                        break;
                    }
                    y += 1;
                }
                out.push(RectI::new(
                    row_rect.x + col as i32,
                    row_rect.y + start,
                    col_width as i32,
                    y - start,
                ));
            }
        }
        out
    })
}

fn row_has_dot(proof: &Proof, row: usize) -> bool {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            let node = &d.nodes[id];
            if node.computed.background == TEXT_MUTED
                && let Some(rect) = d.window_rect(id)
                && rect.width <= 5
                && rect.height <= 5
            {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
        false
    })
}

fn row_has_text(proof: &Proof, row: usize, wanted: &str) -> bool {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row_id = d.nodes[host].children[row];
        let mut stack = vec![row_id];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text == wanted
            {
                return true;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        false
    })
}

fn has_strikethrough(proof: &Proof, wanted: &str) -> bool {
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let mut stack = vec![host];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text.trim_end_matches(' ') == wanted
                && let Some(rich) = &t.rich
                && rich
                    .spans
                    .iter()
                    .any(|span| span.style.strikethrough == Some(true))
            {
                return true;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        false
    })
}

#[test]
fn list_bullets_draw_a_dot_and_tasks_draw_checkboxes_on_inactive_lines() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- item\n- [ ] todo\n- [x] done\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(rows[1], "item", "the bullet marker is replaced by a dot");
    assert!(row_has_dot(&proof, 1), "the bullet draws a 5px dot");
    assert_eq!(rows[2], "todo", "the task marker is replaced by a checkbox");
    assert!(
        row_has_border(&proof, 2, HAIRLINE_STRONG),
        "an open checkbox has a border"
    );
    assert_eq!(rows[3], "done");
    assert!(
        row_has_background(&proof, 3, ACCENT),
        "a checked checkbox has an accent face"
    );
    assert!(
        has_strikethrough(&proof, "done"),
        "a checked task body is struck through"
    );
    assert!(!has_strikethrough(&proof, "todo"));
}

#[test]
fn a_bullet_marker_expands_near_the_marker_only_and_collapses_on_blur() {
    let proof = Proof::new();
    proof.source.set("intro\n- item\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    // Caret inside the body: the marker stays the rich dot.
    proof.editor.select(9, 9);
    ui.update();
    assert_eq!(displayed_rows(&proof)[1], "item");
    assert!(
        row_has_dot(&proof, 1),
        "the body caret shows the bullet dot"
    );

    // Right next to `- ` the raw source expands and keeps its space.
    proof.editor.select(8, 8);
    ui.update();
    assert_eq!(
        displayed_rows(&proof)[1],
        "- item",
        "the near marker keeps the hyphen's space"
    );
    assert!(!row_has_dot(&proof, 1));

    // Leaving the editor restores the rich preview for the last line.
    proof.editor.select(9, 9);
    ui.update();
    proof.host.blur();
    ui.update();
    assert_eq!(
        displayed_rows(&proof)[1],
        "item",
        "blur returns the last caret line to the rich preview"
    );
    assert!(row_has_dot(&proof, 1));
}

#[test]
fn clicking_a_task_checkbox_toggles_one_undoable_edit_and_keeps_the_caret() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- [ ] todo\n- [x] done\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let caret = selection(&proof);

    let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox is clickable");
    click(&mut ui, at(checkbox, 0.5, 0.5), 10);
    assert_eq!(
        proof.source.get_untracked(),
        "intro\n- [x] todo\n- [x] done\n"
    );
    assert_eq!(selection(&proof), caret, "the click keeps the caret");
    assert!(row_has_background(&proof, 1, ACCENT));
    assert!(has_strikethrough(&proof, "todo"));

    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(
        proof.source.get_untracked(),
        "intro\n- [ ] todo\n- [x] done\n",
        "one undo restores the checkbox"
    );
    assert_eq!(selection(&proof), caret);
}

#[test]
fn clicking_a_task_checkbox_without_editor_focus_does_not_restore_focus_or_caret() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- [ ] todo\n- [ ] second\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let caret = selection(&proof);
    proof.host.blur();
    ui.update();
    assert_ne!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "the editor starts unfocused"
    );

    let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox is clickable");
    click(&mut ui, at(checkbox, 0.5, 0.5), 10);

    assert_eq!(
        proof.source.get_untracked(),
        "intro\n- [x] todo\n- [ ] second\n"
    );
    assert_eq!(
        selection(&proof),
        caret,
        "the previous caret is neither restored nor moved"
    );
    assert_ne!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "toggling a task must not focus the editor"
    );
    assert_eq!(
        displayed_rows(&proof)[1],
        "todo",
        "the row stays in its rich state instead of revealing source syntax"
    );
    assert!(row_has_background(&proof, 1, ACCENT));
}

#[test]
fn clicking_a_task_checkbox_without_focus_does_not_scroll_to_the_old_caret() {
    let source = long_task_document();
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let scroll = scroll_container(&proof);
    scroll_to_y(&mut ui, scroll, 950);
    let before = scroll_offset_y(scroll);
    assert!(before > 0, "the view starts scrolled away from the caret");

    proof.host.blur();
    ui.update();
    let checkbox = checkbox_rect(&proof).expect("task checkbox is visible");
    assert!(checkbox.y >= 0 && checkbox.y < 900, "{checkbox:?}");

    click(&mut ui, at(checkbox, 0.5, 0.5), 10);

    assert_eq!(
        proof.source.get_untracked(),
        source.replace("- [ ] todo", "- [x] todo")
    );
    assert_eq!(
        scroll_offset_y(scroll),
        before,
        "toggling must not scroll the old caret line back into view"
    );
    assert_ne!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "toggling must not focus the editor"
    );
}

#[test]
fn clicking_a_task_checkbox_while_focused_keeps_scroll_and_selection() {
    let source = long_task_document();
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let scroll = scroll_container(&proof);
    scroll_to_y(&mut ui, scroll, 950);
    let before = scroll_offset_y(scroll);
    assert!(before > 0, "the caret line is off-screen");
    let caret = selection(&proof);
    let checkbox = checkbox_rect(&proof).expect("task checkbox is visible");
    assert!(checkbox.y >= 0 && checkbox.y < 900, "{checkbox:?}");

    click(&mut ui, at(checkbox, 0.5, 0.5), 10);

    assert_eq!(
        proof.source.get_untracked(),
        source.replace("- [ ] todo", "- [x] todo")
    );
    assert_eq!(
        scroll_offset_y(scroll),
        before,
        "toggling keeps the viewport where the user clicked"
    );
    assert_eq!(
        selection(&proof),
        caret,
        "the previous caret selection is preserved"
    );
    assert_eq!(
        with_doc(|document| document.state.focused),
        proof.host.get(),
        "the editor keeps its focus"
    );
}

#[test]
fn programmatic_select_still_scrolls_an_unfocused_editor() {
    let source = long_task_document();
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let scroll = scroll_container(&proof);
    scroll_to_y(&mut ui, scroll, 0);
    assert_eq!(scroll_offset_y(scroll), 0);

    proof.host.blur();
    ui.update();
    let target = source.find("todo").expect("task text");
    proof.editor.select(target, target);
    ui.update();

    assert!(
        scroll_offset_y(scroll) > 0,
        "programmatic selection still follows an off-screen match (Ctrl+F)"
    );
    assert_ne!(
        with_doc(|document| document.state.focused),
        proof.host.get()
    );
}

#[test]
fn ctrl_enter_toggles_the_task_on_the_caret_line() {
    let proof = Proof::new();
    proof.source.set("intro\n- [ ] todo\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let at = proof.source.get_untracked().find("todo").unwrap();
    proof.editor.select(at, at);
    ui.update();

    key(
        &mut ui,
        Key::Named(NamedKey::Enter),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "intro\n- [x] todo\n");
    assert_eq!(selection(&proof), (at, at), "the caret stays put");
}

#[test]
fn the_caret_line_keeps_the_task_source_markers() {
    let proof = Proof::new();
    proof.source.set("intro\n- [ ] todo\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let at = proof.source.get_untracked().find("todo").unwrap();
    proof.editor.select(at, at);
    ui.update();
    let row = displayed_rows(&proof)[1].clone();
    assert!(
        row.starts_with("- [ ]") && row.ends_with("todo"),
        "the caret's line shows the raw task marker: {row:?}"
    );
    assert!(!row_has_border(&proof, 1, HAIRLINE_STRONG));
}

#[test]
fn fold_chevron_hides_children_and_is_view_state_outside_undo() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- parent\n  - child1\n  - child2\n- sibling\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(rows[1], "parent");
    assert_eq!(rows[2], "child1");
    assert_eq!(rows[3], "child2");
    assert_eq!(rows[4], "sibling");

    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    assert_eq!(
        proof.folded.get_untracked(),
        vec![proof.source.get_untracked().find("- parent").unwrap()]
    );
    let rows = displayed_rows(&proof);
    assert_eq!(rows[1], "parent");
    assert_eq!(rows[2], "<block>", "the folded subtree collapses");
    assert!(
        !rows
            .iter()
            .any(|row| row == "  child1" || row == "  child2")
    );
    assert_eq!(rows[3], "sibling");

    // Undo is about the body; the fold is view state and stays folded.
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert!(!proof.folded.get_untracked().is_empty());

    // Moving the caret into a hidden line opens the fold.
    let child = proof.source.get_untracked().find("child2").unwrap();
    proof.editor.select(child, child);
    ui.update();
    assert!(
        proof.folded.get_untracked().is_empty(),
        "a hidden line reveals itself when the caret enters"
    );
    assert_eq!(displayed_rows(&proof)[3], "  - child2");

    // Clicking the chevron again folds and unfolds.
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
    click(&mut ui, at(chevron, 0.5, 0.5), 20);
    assert!(!proof.folded.get_untracked().is_empty());
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
    click(&mut ui, at(chevron, 0.5, 0.5), 30);
    assert!(proof.folded.get_untracked().is_empty());
}

#[test]
fn fold_chevron_on_a_link_leading_item_does_not_open_the_link() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- [[Page]]\n  - child\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron is clickable");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);

    let parent = proof.source.get_untracked().find("- [[Page]]").unwrap();
    assert_eq!(proof.folded.get_untracked(), vec![parent]);
    assert!(
        proof.links.borrow().is_empty(),
        "folding a line that begins with a link must not activate the link"
    );
}

#[test]
fn editing_a_folded_subtree_keeps_valid_folds_and_drops_empty_ones() {
    let proof = Proof::new();
    proof.source.set("intro\n- parent\n  - child\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let parent = proof.source.get_untracked().find("- parent").unwrap();
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    assert_eq!(proof.folded.get_untracked(), vec![parent]);

    // Editing the child text keeps the fold: the parent still has children.
    let child = proof.source.get_untracked().find("child").unwrap();
    proof
        .editor
        .replace(child..child + "child".len(), "renamed");
    ui.update();
    assert_eq!(proof.folded.get_untracked(), vec![parent]);

    // Removing the child line drops the now-childless fold.
    let line = proof.source.get_untracked().find("  - renamed").unwrap();
    let end = proof.source.get_untracked()[line..]
        .find('\n')
        .map(|at| line + at)
        .unwrap();
    proof.editor.replace(line..end + 1, "");
    ui.update();
    assert!(
        proof.folded.get_untracked().is_empty(),
        "a fold with no children is dropped"
    );
}

#[test]
fn indent_guides_draw_solid_siblings_and_a_dashed_parent_connection() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- a\n  - b\n  - c\n- d\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let row_b = row_guide_rects(&proof, 2);
    let row_c = row_guide_rects(&proof, 3);
    let solid = |rects: &[RectI]| -> Vec<RectI> {
        rects.iter().copied().filter(|r| r.height > 10).collect()
    };
    let dashed = |rects: &[RectI]| -> Vec<RectI> {
        rects.iter().copied().filter(|r| r.height <= 4).collect()
    };
    let solid_b = solid(&row_b);
    let solid_c = solid(&row_c);
    assert_eq!(solid_b.len(), 1, "one solid guide at the item's depth");
    assert_eq!(solid_c.len(), 1);
    assert_eq!(solid_b[0].x, solid_c[0].x, "same depth uses the same x");
    assert_eq!(
        solid_b[0].x,
        dashed(&row_b).first().map_or(solid_b[0].x, |r| r.x),
        "the parent connection sits on the parent marker's column"
    );
    assert!(
        row_guide_rects(&proof, 1).is_empty(),
        "depth 0 has no solid guide"
    );
    assert!(
        dashed(&row_b).is_empty() || solid_b[0].x == dashed(&row_b)[0].x,
        "a coincident dashed connection is covered by the solid guide"
    );
}
#[test]
fn adjacent_indent_guides_touch_without_a_gap() {
    let proof = Proof::new();
    proof.source.set("intro\n- a\n  - b\n  - c\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let b_rect = row_rect(&proof, 2);
    let c_rect = row_rect(&proof, 3);
    let solid_b = row_guide_rects(&proof, 2)
        .into_iter()
        .find(|r| r.height > 10)
        .expect("b has a solid guide");
    let solid_c = row_guide_rects(&proof, 3)
        .into_iter()
        .find(|r| r.height > 10)
        .expect("c has a solid guide");
    assert_eq!(solid_b.y, b_rect.y, "the guide starts at the row top");
    assert_eq!(
        solid_b.height, b_rect.height,
        "the guide covers the body line height"
    );
    assert_eq!(solid_b.bottom(), c_rect.y, "adjacent guides meet");
    assert_eq!(solid_c.y, c_rect.y);
    assert_eq!(solid_b.x, solid_c.x);
}

#[test]
fn nested_dashed_guides_and_blank_lines_share_the_parent_x() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- a\n  - b\n    - c\n\n    - d\n  - e\n- f\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let solid_b = row_guide_rects(&proof, 2)
        .into_iter()
        .find(|r| r.height > 10)
        .expect("b has a solid guide");
    let child = row_guide_rects(&proof, 3);
    let dashed_xs: Vec<i32> = child
        .iter()
        .filter(|r| r.height <= 4)
        .map(|r| r.x)
        .collect();
    assert!(
        dashed_xs.contains(&solid_b.x),
        "the nested dashed guide uses the parent's x, not 0: {dashed_xs:?} vs {}",
        solid_b.x
    );
    assert!(
        child.iter().any(|r| r.height > 10 && r.x > solid_b.x),
        "the child depth sits further right"
    );
    let blank = row_guide_rects(&proof, 4);
    assert!(
        blank.iter().any(|r| r.height <= 4 && r.x == solid_b.x),
        "a blank line keeps the parent guide x: {blank:?}"
    );
}

#[test]
fn active_list_lines_keep_the_body_indent_and_stay_clear_of_guides() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- a\n  - b\n  - c\n- d\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let b = proof.source.get_untracked().find("- b").unwrap() + 2;
    proof.editor.select(b, b);
    ui.update();

    let active_b = glyph_x(&proof, 2, 4);
    let sibling_c = glyph_x(&proof, 3, 4);
    assert_eq!(
        active_b, sibling_c,
        "the caret line's body stays at the preview indent"
    );
    for guide in row_guide_rects(&proof, 2) {
        assert!(
            guide.right() <= active_b,
            "a guide never crosses the caret line's text: {guide:?} vs {active_b}"
        );
    }

    let a = proof.source.get_untracked().find("- a").unwrap() + 2;
    proof.editor.select(a, a);
    ui.update();
    let active_a = glyph_x(&proof, 1, 2);
    let sibling_d = glyph_x(&proof, 4, 2);
    assert_eq!(
        active_a, sibling_d,
        "a top-level caret line keeps the same body start"
    );
}

#[test]
fn left_walks_through_a_raw_bullet_prefix_without_zero_width_sticking() {
    let proof = Proof::new();
    proof.source.set("  - item".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(4, 4);
    ui.update();

    // The caret line keeps the leading spaces and marker as raw text with
    // no zero-width pad widget in the prefix.
    let host = proof.host.get().expect("editor node");
    with_doc(|d| {
        let row = d.nodes[host].children[0];
        assert_eq!(
            d.nodes[row].children.len(),
            1,
            "the raw bullet row holds only its text node"
        );
    });

    let mut xs = Vec::new();
    for _ in 0..4 {
        xs.push(proof.editor.caret_logical_rect().expect("caret laid out").x);
        named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    }
    xs.push(proof.editor.caret_logical_rect().expect("caret laid out").x);
    assert_eq!(selection(&proof), (0, 0));
    for pair in xs.windows(2) {
        assert!(
            pair[0] > pair[1] + 0.5,
            "each Left step through the raw prefix moves the caret: {xs:?}"
        );
    }
}

#[test]
fn selecting_link_text_in_a_bullet_uses_only_the_text_width() {
    let proof = Proof::new();
    proof.source.set("- メール".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let end = proof.source.get_untracked().len();
    proof.editor.select(end, end);
    ui.update();
    named(
        &mut ui,
        NamedKey::ArrowLeft,
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    let (anchor, focus) = selection(&proof);
    let (start, end) = (anchor.min(focus), anchor.max(focus));
    assert_eq!(
        proof.source.get_untracked()[start..end].to_owned(),
        "メール",
        "Ctrl+Shift+Left selects the word after the raw marker"
    );
    let host = proof.host.get().expect("editor node");
    let rect = with_doc(|d| {
        let row = d.nodes[host].children[0];
        let text = d.nodes[row].children[0];
        let NodeKind::Text(t) = &d.nodes[text].kind else {
            panic!("row text node");
        };
        let selected = t.row.as_ref().and_then(|link| link.selected.clone());
        assert_eq!(selected, Some(start..end));
        let rects = t.layout.range_rects(start, end, 0, 0);
        assert_eq!(rects.len(), 1);
        rects[0]
    });
    // The same word laid out as plain text gives the reference width; the
    // raw bullet selection must not include its marker or a pad box.
    let plain = Proof::new();
    plain.source.set("メール".to_owned());
    let mut plain_ui = mount(plain.clone());
    plain.host.focus();
    plain.editor.select(0, "メール".len());
    plain_ui.update();
    let plain_host = plain.host.get().expect("plain editor node");
    let word = with_doc(|d| {
        let row = d.nodes[plain_host].children[0];
        let text = d.nodes[row].children[0];
        let NodeKind::Text(t) = &d.nodes[text].kind else {
            panic!("plain text node");
        };
        t.layout.range_rects(0, "メール".len(), 0, 0)[0].width as f32
    });
    assert!(
        (rect.width as f32 - word).abs() <= 1.0,
        "selection width {} matches the plain word width {word}",
        rect.width
    );
}

#[test]
fn wrapped_list_rows_keep_the_indent_guide_over_their_whole_height() {
    let proof = Proof::new();
    let long = "とても長い項目の文章を何度も繰り返して折り返しを発生させる。".repeat(8);
    proof.source.set(format!("- a\n  - {long}\n  - c\n"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let row = row_rect(&proof, 1);
    let line = ListMetrics::body(crate::fonts().0.as_str(), TYPE_BODY, LINE_BODY).line_height;
    assert!(
        row.height as f32 > line * 1.8,
        "the list item wraps onto another visual line: {row:?}"
    );
    let guides = row_guide_rects(&proof, 1);
    assert!(!guides.is_empty());
    for guide in guides {
        assert_eq!(guide.y, row.y);
        assert_eq!(
            guide.height, row.height,
            "a solid guide covers the whole wrapped row container"
        );
    }
}

#[test]
fn tab_inserts_two_spaces_on_plain_lines_and_selections() {
    let proof = Proof::new();
    proof.source.set("a".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();
    named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "a  ");
    assert_eq!(selection(&proof), (3, 3));

    proof.source.set("a\nb".to_owned());
    proof.editor.select(0, 3);
    ui.update();
    named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        "  a\n  b",
        "a multi-line Tab indents each line by the same two spaces"
    );
}

#[test]
fn tab_characters_render_as_space_boxes_without_tofu() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\t- item\nplain\ttext\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows = displayed_rows(&proof);
    assert!(!rows.iter().any(|row| row.contains('\t')), "{rows:?}");
    assert_eq!(
        rows[1], "item",
        "the leading tab is indentation, not a glyph"
    );
    assert!(
        rows[2].contains("plain") && rows[2].contains("text"),
        "{rows:?}"
    );
    let host = proof.host.get().expect("editor node");
    let row2 = with_doc(|d| d.nodes[host].children[2]);
    let has_space_box = with_doc(|d| {
        let mut stack = vec![row2];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text == "  "
            {
                return true;
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        false
    });
    assert!(has_space_box, "the tab is drawn as two spaces");
}

#[test]
fn long_list_lines_wrap_with_a_hanging_indent() {
    let proof = Proof::new();
    let text = format!(
        "- {}\n",
        "長い箇条書きの行を折り返しても本文の開始位置に揃える。".repeat(12)
    );
    proof.source.set(text);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();

    let host = proof.host.get().expect("editor node");
    let offsets = with_doc(|d| {
        let row = d.nodes[host].children[0];
        let mut stack = vec![row];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(t) = &d.nodes[id].kind
                && t.text.contains("長い")
            {
                let lines: Vec<f32> = t
                    .layout
                    .layout
                    .lines()
                    .map(|line| line.metrics().offset)
                    .collect();
                return Some(lines);
            }
            stack.extend(d.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("the wrapped bullet text");
    assert!(offsets.len() >= 2, "the line wraps: {offsets:?}");
    assert!(
        offsets[1] > offsets[0] + 1.0,
        "continuation lines use the hanging indent: {offsets:?}"
    );
}

#[test]
fn ordered_markers_sit_on_the_body_baseline_without_growing_the_row() {
    let proof = Proof::new();
    proof.source.set("intro\n1. item\n- bullet\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let marker = find_text_node(&proof, "1. ").expect("numbered marker text");
    let ordered_body = row_text_node(&proof, 1);
    let marker_baseline = text_first_baseline_y(marker);
    let body_baseline = text_first_baseline_y(ordered_body);
    assert!(
        (marker_baseline - body_baseline).abs() <= 1.0,
        "the number sits on the body baseline: marker {marker_baseline}, body {body_baseline}"
    );
    let ordered_row = row_rect(&proof, 1);
    let bullet_row = row_rect(&proof, 2);
    assert!(
        (ordered_row.height - bullet_row.height).abs() <= 1,
        "the numbered row stays as tall as a bullet row: {ordered_row:?} vs {bullet_row:?}"
    );
}

#[test]
fn multi_digit_ordered_markers_keep_the_body_column_and_wrap_indent() {
    let proof = Proof::new();
    let long = "長い番号付きリストの行を折り返しても本文の開始位置に揃える。".repeat(12);
    proof
        .source
        .set(format!("intro\n9. nine\n10. {long}\n100. hundred\n"));
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let marker_right =
        |node| with_doc(|d| d.window_rect(node).expect("marker rect laid out").right());
    let nine = find_text_node(&proof, "9. ").expect("9 marker");
    let ten = find_text_node(&proof, "10. ").expect("10 marker");
    let hundred = find_text_node(&proof, "100. ").expect("100 marker");
    let nine_start = body_start_x(&proof, 1);
    let ten_start = body_start_x(&proof, 2);
    let hundred_start = body_start_x(&proof, 3);
    assert!(
        ten_start > nine_start,
        "a two-digit number widens its column: 9 starts at {nine_start}, 10 at {ten_start}"
    );
    assert!(
        hundred_start > ten_start,
        "a three-digit number widens its column: 10 starts at {ten_start}, 100 at {hundred_start}"
    );
    assert!(
        ten_start >= marker_right(ten) && hundred_start >= marker_right(hundred),
        "the body never overlaps the marker: 9 ends at {}, 10 starts at {ten_start}, 10 ends at {}, 100 starts at {hundred_start}, 100 ends at {}",
        marker_right(nine),
        marker_right(ten),
        marker_right(hundred)
    );

    let wrapped = row_text_node(&proof, 2);
    let (text_x, offsets) = with_doc(|d| {
        let rect = d.window_rect(wrapped).expect("wrapped body laid out");
        let NodeKind::Text(t) = &d.nodes[wrapped].kind else {
            panic!("row text node");
        };
        let offsets: Vec<f32> = t
            .layout
            .layout
            .lines()
            .map(|line| line.metrics().offset)
            .collect();
        (rect.x as f32, offsets)
    });
    assert!(offsets.len() >= 2, "the two-digit item wraps: {offsets:?}");
    let continuation = text_x + offsets[1];
    assert!(
        (continuation - ten_start as f32).abs() <= 1.0,
        "the wrapped line starts at the body column: {continuation} vs {ten_start}"
    );
}

#[test]
fn active_ordered_line_keeps_the_raw_marker_and_aligns_with_the_inactive_line() {
    let proof = Proof::new();
    proof.source.set("intro\n1. item\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let body_byte = proof.source.get_untracked().find("item").expect("body");
    let inactive_body_x = glyph_x(&proof, 1, body_byte);
    let inactive_baseline = text_first_baseline_y(row_text_node(&proof, 1));

    proof.editor.select(body_byte, body_byte);
    ui.update();

    let rows = displayed_rows(&proof);
    assert!(
        rows[1].starts_with("1. "),
        "the active line shows the raw marker: {:?}",
        rows[1]
    );
    let active_body_x = glyph_x(&proof, 1, body_byte);
    let active_baseline = text_first_baseline_y(row_text_node(&proof, 1));
    assert!(
        (active_body_x - inactive_body_x).abs() <= 1,
        "the body column is stable across the active/inactive line: {active_body_x} vs {inactive_body_x}"
    );
    assert!(
        (active_baseline - inactive_baseline).abs() <= 1.0,
        "the body baseline is stable across the active/inactive line: {active_baseline} vs {inactive_baseline}"
    );
}

#[test]
fn task_checkbox_and_fold_chevron_center_on_the_line() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- [ ] todo\n- parent\n  - child\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let checkbox = row_clickable_rect(&proof, 1).expect("task checkbox");
    let checkbox_row = row_rect(&proof, 1);
    assert!(
        (2 * checkbox.y + checkbox.height - (2 * checkbox_row.y + checkbox_row.height)).abs() <= 2,
        "checkbox is centered on its line: {checkbox:?} in {checkbox_row:?}"
    );
    let chevron = row_clickable_rect(&proof, 2).expect("fold chevron");
    let chevron_row = row_rect(&proof, 2);
    assert_eq!(chevron.y, chevron_row.y);
    assert_eq!(chevron.height, chevron_row.height);
}

#[test]
fn code_block_lines_have_no_list_guides_or_fold_chevrons() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n```md\n- fake\n  - fake child\n```\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let fake = proof.source.get_untracked().find("- fake").unwrap();
    proof.editor.select(fake, fake);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(rows[2], "- fake", "the caret shows the code source");
    assert_eq!(rows[3], "  - fake child");
    assert!(
        row_guide_rects(&proof, 2).is_empty(),
        "code lines draw no indent guides"
    );
    assert!(
        row_guide_rects(&proof, 3).is_empty(),
        "code child lines draw no indent guides"
    );
    assert!(
        row_clickable_rect(&proof, 2).is_none(),
        "code lines draw no fold chevron"
    );
    assert!(row_clickable_rect(&proof, 3).is_none());
}

#[test]
fn arrow_keys_skip_a_folded_subtree_without_unfolding_it() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- parent\n  - child\n- sibling\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    let parent = proof.source.get_untracked().find("- parent").unwrap();
    assert_eq!(proof.folded.get_untracked(), vec![parent]);

    proof.editor.select(parent, parent);
    ui.update();
    named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    let text = proof.source.get_untracked();
    let sibling = text.find("- sibling").unwrap();
    assert_eq!(
        selection(&proof),
        (sibling, sibling),
        "down skips the hidden child to the next visible line"
    );
    assert_eq!(
        proof.folded.get_untracked(),
        vec![parent],
        "moving down keeps the fold"
    );

    named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        selection(&proof),
        (parent, parent),
        "up skips the hidden child back to the parent"
    );
    assert_eq!(
        proof.folded.get_untracked(),
        vec![parent],
        "moving up keeps the fold"
    );
}

#[test]
fn folding_moves_a_hidden_caret_to_the_parent_line() {
    let proof = Proof::new();
    proof.source.set("intro\n- parent\n  - child\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let child = proof.source.get_untracked().find("child").unwrap();
    proof.editor.select(child, child);
    ui.update();
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);

    let parent = proof.source.get_untracked().find("- parent").unwrap();
    assert_eq!(proof.folded.get_untracked(), vec![parent]);
    assert_eq!(
        selection(&proof),
        (parent, parent),
        "the caret moves to the folded parent instead of hiding"
    );
    assert_eq!(displayed_rows(&proof)[2], "<block>");
}

#[test]
fn a_folded_line_shows_the_quiet_ellipsis() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- parent\n  - child\n- sibling\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    assert!(!row_has_text(&proof, 1, " … 1"));
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    assert!(
        row_has_text(&proof, 1, " … 1"),
        "a folded item ends with a quiet ellipsis and its hidden item count"
    );
    assert!(!row_has_text(&proof, 3, " … 1"));
}

#[test]
fn ctrl_enter_keeps_the_selection_on_the_checkbox() {
    let proof = Proof::new();
    proof.source.set("intro\n- [ ] todo\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let box_at = proof.source.get_untracked().find('[').unwrap() + 1;
    proof.editor.select(box_at, box_at);
    ui.update();
    key(
        &mut ui,
        Key::Named(NamedKey::Enter),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "intro\n- [x] todo\n");
    assert_eq!(selection(&proof), (box_at, box_at));
}

#[test]
fn the_active_line_folds_and_unfolds_with_its_chevron() {
    let proof = Proof::new();
    proof.source.set("intro\n- parent\n  - child\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let parent = proof.source.get_untracked().find("- parent").unwrap();
    proof.editor.select(parent, parent);
    ui.update();
    let chevron = row_clickable_rect(&proof, 1).expect("active line chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    assert_eq!(proof.folded.get_untracked(), vec![parent]);
    assert_eq!(displayed_rows(&proof)[2], "<block>");
    assert_eq!(selection(&proof), (parent, parent));
    let chevron = row_clickable_rect(&proof, 1).expect("active line chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 20);
    assert!(proof.folded.get_untracked().is_empty());
}

#[test]
fn fold_offsets_follow_edits_above_them() {
    let insert_above = TextEdit {
        start: 0,
        old_end: 0,
        new_end: 3,
        start_point: (0, 0),
        old_end_point: (0, 0),
        new_end_point: (0, 3),
    };
    assert_eq!(
        map_folds_after_edit(&[0, 6, 10], &insert_above),
        vec![3, 9, 13]
    );
    let delete_above = TextEdit {
        start: 0,
        old_end: 2,
        new_end: 0,
        start_point: (0, 0),
        old_end_point: (0, 2),
        new_end_point: (0, 0),
    };
    assert_eq!(map_folds_after_edit(&[6, 10], &delete_above), vec![4, 8]);
}
#[test]
fn auto_paired_edit_is_one_undo_step() {
    let proof = Proof::new();
    proof.source.set("ab".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();

    typ(&mut ui, "[");
    assert_eq!(proof.source.get_untracked(), "a[]b");
    assert_eq!(selection(&proof), (2, 2));
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(
        proof.source.get_untracked(),
        "ab",
        "one undo removes the whole automatic pair"
    );
    assert_eq!(selection(&proof), (1, 1));
}

#[test]
fn double_bracket_and_closing_skip_work_in_the_editor() {
    let proof = Proof::new();
    proof.source.set("ab".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();

    typ(&mut ui, "[");
    typ(&mut ui, "[");
    assert_eq!(proof.source.get_untracked(), "a[[]]b");
    assert_eq!(selection(&proof), (3, 3), "the caret is inside [[|]]");
    typ(&mut ui, "]");
    assert_eq!(
        proof.source.get_untracked(),
        "a[[]]b",
        "typing the closing bracket steps over it"
    );
    assert_eq!(selection(&proof), (4, 4));
    typ(&mut ui, "]");
    assert_eq!(proof.source.get_untracked(), "a[[]]b");
    assert_eq!(selection(&proof), (5, 5));
}

#[test]
fn backspace_removes_an_empty_pair_as_one_undo_step() {
    let proof = Proof::new();
    proof.source.set("ab".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(1, 1);
    ui.update();

    typ(&mut ui, "(");
    assert_eq!(proof.source.get_untracked(), "a()b");
    named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "ab");
    assert_eq!(selection(&proof), (1, 1));
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "a()b");
}

#[test]
fn snake_case_typing_is_not_doubled() {
    let proof = Proof::new();
    proof.source.set("attachment".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(10, 10);
    ui.update();

    typ(&mut ui, "_");
    assert_eq!(proof.source.get_untracked(), "attachment_");
    assert_eq!(selection(&proof), (11, 11));
}

#[test]
fn japanese_text_does_not_suppress_symmetric_marker_auto_pairs() {
    for marker in ["*", "_", "~"] {
        let proof = Proof::new();
        proof.source.set("日本語".to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(9, 9);
        ui.update();

        typ(&mut ui, marker);
        assert_eq!(
            proof.source.get_untracked(),
            format!("日本語{marker}{marker}"),
            "typing {marker:?} beside Japanese auto-pairs"
        );
        assert_eq!(selection(&proof), (10, 10));
    }
}

#[test]
fn list_enter_continues_and_one_undo_restores_the_line() {
    let proof = Proof::new();
    proof.source.set("  - foo".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(7, 7);
    ui.update();

    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "  - foo\n  - ");
    assert_eq!(selection(&proof), (12, 12));
    key(
        &mut ui,
        Key::Character("z".into()),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(proof.source.get_untracked(), "  - foo");
    assert_eq!(selection(&proof), (7, 7));
}

#[test]
fn task_enter_continues_with_an_unchecked_box() {
    let proof = Proof::new();
    proof.source.set("  - [ ] bar".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(11, 11);
    ui.update();

    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "  - [ ] bar\n  - [ ] ");
    assert_eq!(selection(&proof), (20, 20));
}

#[test]
fn enter_on_an_empty_task_leaves_the_marker_and_outdents() {
    let proof = Proof::new();
    proof.source.set("  - [ ] ".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(8, 8);
    ui.update();

    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "- [ ] ");
    assert_eq!(selection(&proof), (6, 6));
}

#[test]
fn code_fence_enter_does_not_continue_a_list() {
    let proof = Proof::new();
    proof.source.set("```\n- foo".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(9, 9);
    ui.update();

    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "```\n- foo\n");
    assert_eq!(selection(&proof), (10, 10));
}

#[test]
fn three_backticks_auto_close_a_code_fence_in_the_editor() {
    for (marked, expected) in [
        ("|", "```|```"),
        ("  |", "  ```|```"),
        ("  !|", "  !```|```"),
    ] {
        let (source, caret) = caret_marked(marked);
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        typ(&mut ui, "```");
        let (expected_source, expected_caret) = caret_marked(expected);
        assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
        assert_eq!(
            selection(&proof),
            (expected_caret, expected_caret),
            "{marked}"
        );
    }
}

#[test]
fn enter_expands_an_auto_closed_code_fence_in_the_editor() {
    for (marked, expected) in [
        ("```|```", "```\n|\n```"),
        ("  ```|```", "  ```\n  |\n  ```"),
        ("  !```|```", "  !```\n  |\n  ```"),
        ("```rust|```", "```rust\n|\n```"),
        ("  ```rust|```", "  ```rust\n  |\n  ```"),
        ("```c++|```", "```c++\n|\n```"),
    ] {
        let (source, caret) = caret_marked(marked);
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        named(&mut ui, NamedKey::Enter, Modifiers::default());
        let (expected_source, expected_caret) = caret_marked(expected);
        assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
        assert_eq!(
            selection(&proof),
            (expected_caret, expected_caret),
            "{marked}"
        );
    }

    // A language typed after auto-closing the fence stays on the opening line.
    let (source, caret) = caret_marked("|");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();

    typ(&mut ui, "```");
    typ(&mut ui, "rust");
    assert_eq!(proof.source.get_untracked(), "```rust```");
    assert_eq!(selection(&proof), (7, 7));
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "```rust\n\n```");
    assert_eq!(selection(&proof), (8, 8));
}

#[test]
fn backspace_deletes_an_auto_closed_code_fence_pair_in_the_editor() {
    for (marked, expected) in [
        ("```|```", "``|"),
        ("  ```|```", "  ``|"),
        ("  !```|```", "  !``|"),
        ("```|```  ", "``|  "),
    ] {
        let (source, caret) = caret_marked(marked);
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        named(&mut ui, NamedKey::Backspace, Modifiers::default());
        let (expected_source, expected_caret) = caret_marked(expected);
        assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
        assert_eq!(
            selection(&proof),
            (expected_caret, expected_caret),
            "{marked}"
        );
    }
}

#[test]
fn closing_fence_typed_inside_a_fence_does_not_auto_close_in_the_editor() {
    for (marked, expected) in [("```\n|", "```\n```|"), ("```\n  |", "```\n  ```|")] {
        let (source, caret) = caret_marked(marked);
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        typ(&mut ui, "```");
        let (expected_source, expected_caret) = caret_marked(expected);
        assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
        assert_eq!(
            selection(&proof),
            (expected_caret, expected_caret),
            "{marked}"
        );
    }
}

#[test]
fn mid_line_backticks_keep_inline_code_behavior_in_the_editor() {
    for (marked, expected) in [("text | text", "text `|` text"), ("x``|", "x```|`")] {
        let (source, caret) = caret_marked(marked);
        let proof = Proof::new();
        proof.source.set(source);
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(caret, caret);
        ui.update();

        typ(&mut ui, "`");
        let (expected_source, expected_caret) = caret_marked(expected);
        assert_eq!(proof.source.get_untracked(), expected_source, "{marked}");
        assert_eq!(
            selection(&proof),
            (expected_caret, expected_caret),
            "{marked}"
        );
    }
}

#[test]
fn ime_preedit_never_runs_code_fence_rules_in_the_editor() {
    let (source, caret) = caret_marked("``|");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    start_preedit(&mut ui);
    typ(&mut ui, "`");
    assert_eq!(
        proof.source.get_untracked(),
        "```",
        "the third backtick does not auto-close during preedit"
    );
    assert_eq!(selection(&proof), (3, 3));

    let (source, caret) = caret_marked("```|```");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    start_preedit(&mut ui);
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        "```\n```",
        "Enter does not expand a closed fence during preedit"
    );
    assert_eq!(selection(&proof), (4, 4));

    let (source, caret) = caret_marked("```|```");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    start_preedit(&mut ui);
    named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        "`````",
        "Backspace does not pair-delete a fence during preedit"
    );
    assert_eq!(selection(&proof), (2, 2));
}

#[test]
fn code_fence_edits_are_single_undo_steps_in_the_editor() {
    let (source, caret) = caret_marked("``|");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    typ(&mut ui, "`");
    assert_eq!(proof.source.get_untracked(), "``````");
    assert_eq!(selection(&proof), (3, 3));
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), "``");
    assert_eq!(selection(&proof), (2, 2));

    let (source, caret) = caret_marked("```rust|```");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "```rust\n\n```");
    assert_eq!(selection(&proof), (8, 8));
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), "```rust```");
    assert_eq!(selection(&proof), (7, 7));

    let (source, caret) = caret_marked("```|```");
    let proof = Proof::new();
    proof.source.set(source);
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(caret, caret);
    ui.update();
    named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "``");
    assert_eq!(selection(&proof), (2, 2));
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), "``````");
    assert_eq!(selection(&proof), (3, 3));
}

#[test]
fn tab_indents_a_list_line_and_keeps_editor_focus() {
    let proof = Proof::new();
    proof.source.set("  - foo".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(5, 5);
    ui.update();

    named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "    - foo");
    assert_eq!(selection(&proof), (7, 7), "the caret follows the line");
    assert_eq!(
        with_doc(|d| d.state.focused),
        proof.host.get(),
        "Tab stays in the editor instead of moving focus"
    );

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    named(&mut ui, NamedKey::Tab, shift);
    assert_eq!(proof.source.get_untracked(), "  - foo");
    assert_eq!(selection(&proof), (5, 5));
    assert_eq!(with_doc(|d| d.state.focused), proof.host.get());
}

#[test]
fn backspace_at_the_list_marker_outdents_or_removes_it() {
    let proof = Proof::new();
    proof.source.set("  - foo".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(4, 4);
    ui.update();

    named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "- foo");
    assert_eq!(selection(&proof), (2, 2));

    named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(proof.source.get_untracked(), "foo");
    assert_eq!(selection(&proof), (0, 0));
}

#[test]
fn ctrl_word_motion_and_ctrl_t_are_not_consumed_by_the_rules() {
    let proof = Proof::new();
    proof.source.set("one two".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(7, 7);
    ui.update();

    key(
        &mut ui,
        Key::Named(NamedKey::ArrowLeft),
        None,
        Modifiers::PRIMARY,
    );
    let (_, focus) = selection(&proof);
    assert!(focus < 7, "Ctrl+Left still moves by word");
    assert_eq!(proof.source.get_untracked(), "one two");
}

#[test]
fn japanese_mixed_text_uses_character_class_word_motion_and_deletion() {
    let source = "漢字とひらがな、カタカナ、カーソル、人々、abc_123、[[リンク]] 終わり";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let selected_range = || {
        let (anchor, focus) = selection(&proof);
        (anchor.min(focus), anchor.max(focus))
    };
    let cursor_start = source.find("カーソル").unwrap();
    let cursor_end = cursor_start + "カーソル".len();

    proof.editor.select(cursor_end, cursor_end);
    ui.update();
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowLeft),
        None,
        Modifiers::PRIMARY,
    );
    assert_eq!(selection(&proof), (cursor_start, cursor_start));

    proof.editor.select(cursor_start, cursor_start);
    ui.update();
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowLeft),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    let punct_start = cursor_start - "、".len();
    assert_eq!(
        selected_range(),
        (punct_start, cursor_start),
        "Ctrl+Shift+Left stops after the punctuation run"
    );
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowLeft),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(
        selected_range(),
        (source.find("カタカナ").unwrap(), cursor_start),
        "the next stop is the katakana word before the punctuation"
    );

    let link_start = source.find("[[リンク]]").unwrap();
    proof.editor.select(link_start, link_start);
    ui.update();
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowRight),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(selected_range(), (link_start, link_start + 2));
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowRight),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(
        selected_range(),
        (link_start, link_start + "[[リンク".len())
    );
    key(
        &mut ui,
        Key::Named(NamedKey::ArrowRight),
        None,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(
        selected_range(),
        (link_start, link_start + "[[リンク]]".len()),
        "the closing brackets are their own punctuation run"
    );

    let people_start = source.find("人々").unwrap();
    let people_end = people_start + "人々".len();
    proof.editor.select(people_end, people_end);
    ui.update();
    named(&mut ui, NamedKey::Backspace, Modifiers::PRIMARY);
    assert_eq!(
        proof.source.get_untracked(),
        source.replace("人々", ""),
        "Ctrl+Backspace deletes the whole kanji word with 々"
    );

    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let abc_start = source.find("abc_123").unwrap();
    proof.editor.select(abc_start, abc_start);
    ui.update();
    named(&mut ui, NamedKey::Delete, Modifiers::PRIMARY);
    assert_eq!(
        proof.source.get_untracked(),
        source.replace("abc_123", ""),
        "Ctrl+Delete removes the ASCII alphanumeric word"
    );
}

#[test]
fn headings_have_vertical_room_before_and_after() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n\n# H1\n\n## H2\n\n### H3\n\nbody\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let padding = |row: usize| {
        let host = proof.host.get().expect("editor node");
        with_doc(|document| {
            let row = document.nodes[host].children[row];
            (
                document.nodes[row].computed.padding_top,
                document.nodes[row].computed.padding_bottom,
            )
        })
    };
    assert_eq!(padding(0), (0.0, 0.0), "body lines keep no heading padding");
    for (row, label) in [(2, "H1"), (4, "H2"), (6, "H3")] {
        let (top, bottom) = padding(row);
        assert!(top > 0.0, "{label} has room above: {top}");
        assert!(bottom > 0.0, "{label} has room below: {bottom}");
    }
}

#[test]
fn a_standalone_rule_line_draws_a_quiet_line_until_the_caret_reaches_it() {
    let proof = Proof::new();
    let source = "intro\n---\n  ---  \n----\nafter\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(rows[1], "<block>", "a lone --- line becomes a rule");
    assert_eq!(
        rows[2], "<block>",
        "surrounding whitespace is allowed around a rule"
    );
    assert_eq!(rows[3], "----", "four dashes are not a rule");
    assert!(
        row_has_background(&proof, 1, CONTROL_BORDER),
        "the rule is drawn in the stronger control border colour"
    );
    assert_eq!(
        row_background_height(&proof, 1, CONTROL_BORDER),
        Some(HORIZONTAL_RULE_WIDTH),
        "the rule is 1.5px thick"
    );
    let before = row_rect(&proof, 1);

    // The caret line shows the source instead of the rule.
    let rule_start = source.find("---\n").expect("first rule");
    proof.editor.select(rule_start + 1, rule_start + 1);
    ui.update();
    assert_eq!(displayed_rows(&proof)[1], "---");
    assert_eq!(
        row_rect(&proof, 1),
        before,
        "revealing the source keeps the rule row's height"
    );

    // A selection overlapping the line also reveals the raw source.
    let second = source.find("  ---  ").expect("second rule");
    proof.editor.select(0, second + 2);
    ui.update();
    let rows = displayed_rows(&proof);
    assert_eq!(rows[1], "---");
    assert_eq!(rows[2].trim(), "---");
}

#[test]
fn rule_lines_skip_code_fences_and_frontmatter_delimiters() {
    let proof = Proof::new();
    let source = "---\nuser.status: active\n---\n\nintro\n\n---\n\n```\n---\n```\n\n---\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let intro = source.find("intro").expect("intro");
    proof.editor.select(intro, intro);
    ui.update();

    let rows = displayed_rows(&proof);
    assert_eq!(
        rows[0], "---",
        "the opening frontmatter delimiter stays source"
    );
    assert_eq!(rows[1], "user.status: active");
    assert_eq!(
        rows[2], "---",
        "the closing frontmatter delimiter stays source"
    );
    assert_eq!(rows[6], "<block>", "a rule after frontmatter renders");
    assert!(
        row_has_background(&proof, 6, CONTROL_BORDER),
        "the rendered rule has the control border colour"
    );
    assert_eq!(
        row_background_height(&proof, 6, CONTROL_BORDER),
        Some(HORIZONTAL_RULE_WIDTH),
        "the rendered rule is 1.5px thick"
    );
    assert_eq!(rows[8], "<block>", "the opening fence is code chrome");
    assert_eq!(rows[9], "---", "--- inside a code fence stays code");
    assert_eq!(rows[10], "<block>", "the closing fence is code chrome");
    assert_eq!(rows[12], "<block>", "a later rule still renders");
}

#[test]
fn inline_code_has_a_distinct_background_text_colour_and_padding() {
    let proof = Proof::new();
    proof.source.set("a `code` b\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let node = find_text_containing(&proof, "code").expect("code text drawn");
    let (color, padding) = with_doc(|document| {
        let NodeKind::Text(text) = &document.nodes[node].kind else {
            panic!("inline code is text");
        };
        let span = text
            .rich
            .as_ref()
            .expect("rich text")
            .spans
            .iter()
            .find(|span| span.style.background == Some(INLINE_CODE_BG))
            .expect("a span carries the inline-code background");
        (span.style.color, span.style.padding_left.unwrap_or(0.0))
    });
    assert_eq!(color, Some(INLINE_CODE_TEXT));
    assert!(padding > 0.0, "inline code gets a little horizontal room");
}

#[test]
fn checked_checkbox_checkmark_is_stroked_and_centred_in_its_box() {
    let proof = Proof::new();
    proof.source.set("intro\n- [x] done\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();

    let glyph = find_text_containing(&proof, &icons::CHECK.ch.to_string())
        .expect("the checked box draws its check glyph");
    with_doc(|document| {
        assert!(
            !document.nodes[glyph].computed.text_strokes.is_empty(),
            "the check mark gets a slightly heavier stroke"
        );
        let icon = document.nodes[glyph]
            .parent
            .expect("glyph sits in its icon box");
        assert!(
            matches!(
                document.nodes[icon].computed.margin_left,
                Length::Px(value) if value > 0.0
            ),
            "the mark is nudged for optical centring"
        );
    });
}

/// The centre of each distinct guide column drawn on a row, left to right.
fn guide_click_points(proof: &Proof, row: usize) -> Vec<PointF> {
    let mut columns: Vec<(i32, i32)> = Vec::new();
    for rect in row_guide_rects(proof, row) {
        if !columns.iter().any(|(x, _)| *x == rect.x) {
            columns.push((rect.x, rect.y + rect.height / 2));
        }
    }
    columns.sort_by_key(|(x, _)| *x);
    columns
        .into_iter()
        .map(|(x, y)| PointF::new(x as f32 + GUIDE_WIDTH / 2.0, y as f32))
        .collect()
}

#[test]
fn guide_clicks_fold_the_outer_and_inner_parents_on_a_nested_line() {
    let source = "- a\n  - b\n    - c\n      - d\n      - e\n    - f\n  - g\n";
    for (column, parent_marker) in [(0, "  - b"), (2, "    - c")] {
        let proof = Proof::new();
        proof.source.set(source.to_owned());
        let mut ui = mount(proof.clone());
        proof.host.focus();
        proof.editor.select(0, 0);
        ui.update();
        let columns = guide_click_points(&proof, 3);
        assert_eq!(
            columns.len(),
            3,
            "the nested line has outer and inner guides"
        );
        click(&mut ui, columns[column], 10);
        let parent = source.find(parent_marker).unwrap();
        assert_eq!(proof.folded.get_untracked(), vec![parent]);
    }
}

#[test]
fn guide_click_avoids_the_chevron_box_and_chevron_still_folds_its_item() {
    let source = "- a\n  - b\n    - c\n      - d\n      - e\n    - f\n  - g\n";
    let b = source.find("  - b").unwrap();
    let c = source.find("    - c").unwrap();
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let columns = guide_click_points(&proof, 2);
    assert_eq!(
        columns.len(),
        2,
        "line c has a solid and an outer dashed guide"
    );
    click(&mut ui, columns[0], 10);
    assert_eq!(
        proof.folded.get_untracked(),
        vec![b],
        "the outer guide outside the chevron box folds the parent"
    );

    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let chevron = row_clickable_rect(&proof, 2).expect("nested fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 20);
    assert_eq!(
        proof.folded.get_untracked(),
        vec![c],
        "the chevron icon still folds its own item"
    );
}

#[test]
fn guide_click_on_a_link_line_folds_without_opening_the_link() {
    let proof = Proof::new();
    proof
        .source
        .set("- parent\n  - [[Target]]\n  - [[Other]]\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let columns = guide_click_points(&proof, 1);
    assert!(!columns.is_empty(), "the child line has a guide");
    click(&mut ui, columns[0], 10);
    assert_eq!(proof.folded.get_untracked(), vec![0]);
    assert!(
        proof.links.borrow().is_empty(),
        "the link was not activated"
    );
}

#[test]
fn guide_click_on_a_text_line_does_not_select_text_and_folds_the_parent() {
    let source = "- a\n  - b\n    - c\n    - paragraph\n    - d\n  - e\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let columns = guide_click_points(&proof, 3);
    assert!(
        !columns.is_empty(),
        "the text line carries a dashed parent guide"
    );
    click(&mut ui, columns[0], 10);
    let b = source.find("  - b").unwrap();
    assert_eq!(proof.folded.get_untracked(), vec![b]);
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (0, 0), "the press did not select text");
}

#[test]
fn guide_click_moves_a_hidden_caret_to_the_parent_line() {
    let source = "- parent\n  - child\n  - other\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let child = source.find("- child").unwrap() + 2;
    proof.editor.select(child, child);
    ui.update();
    let columns = guide_click_points(&proof, 1);
    assert!(!columns.is_empty());
    click(&mut ui, columns[0], 10);
    assert_eq!(proof.folded.get_untracked(), vec![0]);
    assert_eq!(selection(&proof), (0, 0));
}

#[test]
fn guide_click_on_a_block_crossing_parent_is_a_noop() {
    let source = "- root\n  - parent\n    - child\n      ```\n      code\n      ```\n  - sibling\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let columns = guide_click_points(&proof, 1);
    assert!(!columns.is_empty(), "the guide is still drawn");
    click(&mut ui, columns[0], 10);
    assert!(proof.folded.get_untracked().is_empty());
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (0, 0));
}

#[test]
fn guide_click_works_on_wrapped_lines_and_active_raw_prefix() {
    let long = "とても長い項目の文章を何度も繰り返して折り返しを発生させる。".repeat(8);
    let source = format!("- parent\n  - {long}\n  - sibling\n");
    let proof = Proof::new();
    proof.source.set(source.clone());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let row = row_rect(&proof, 1);
    let line = ListMetrics::body(crate::fonts().0.as_str(), TYPE_BODY, LINE_BODY).line_height;
    assert!(row.height as f32 > line * 1.8, "the child wraps");
    let columns = guide_click_points(&proof, 1);
    assert!(!columns.is_empty());
    let second_line = PointF::new(columns[0].x, row.y as f32 + row.height as f32 * 0.8);
    click(&mut ui, second_line, 10);
    assert_eq!(proof.folded.get_untracked(), vec![0]);
    assert_eq!(proof.source.get_untracked(), source);

    let source = "- parent\n  - child\n  - sibling\n";
    let proof = Proof::new();
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let child_line = source.find("  - child").unwrap();
    proof.editor.select(child_line, child_line);
    ui.update();
    let columns = guide_click_points(&proof, 1);
    assert!(!columns.is_empty());
    click(&mut ui, columns[0], 20);
    assert_eq!(proof.folded.get_untracked(), vec![0]);
    assert_eq!(selection(&proof), (0, 0));
}

#[test]
fn folded_indicator_shows_the_hidden_item_count_and_unfolding_clears_it() {
    let proof = Proof::new();
    proof
        .source
        .set("intro\n- parent\n  - child\n  - second\n    - grand\n- sibling\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(0, 0);
    ui.update();
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 10);
    assert!(
        row_has_text(&proof, 1, " … 3"),
        "the folded indicator counts child, second and grand"
    );
    let chevron = row_clickable_rect(&proof, 1).expect("fold chevron");
    click(&mut ui, at(chevron, 0.5, 0.5), 20);
    assert!(!row_has_text(&proof, 1, " … 3"));
    assert!(!row_has_text(&proof, 1, " … 1"));
}

#[test]
fn tab_on_a_parent_moves_its_subtree_and_undoes_once() {
    let proof = Proof::new();
    let source = "- parent\n  - child\n    - grand\n- sibling\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let caret = source.find("- parent").unwrap() + 2;
    proof.editor.select(caret, caret);
    ui.update();

    named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        "  - parent\n    - child\n      - grand\n- sibling\n"
    );
    assert_eq!((caret + 2, caret + 2), selection(&proof));
    assert_eq!(with_doc(|d| d.state.focused), proof.host.get());
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (caret, caret));
}

#[test]
fn shift_tab_on_an_indented_parent_outdents_its_subtree_and_root_is_a_consumed_no_op() {
    let proof = Proof::new();
    let source = "  - parent\n    - child\n- sibling\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let caret = source.find("- parent").unwrap() + 2;
    proof.editor.select(caret, caret);
    ui.update();

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    named(&mut ui, NamedKey::Tab, shift);
    assert_eq!(
        proof.source.get_untracked(),
        "- parent\n  - child\n- sibling\n"
    );

    proof.source.set("- root".to_owned());
    proof.editor.select(2, 2);
    ui.update();
    named(&mut ui, NamedKey::Tab, shift);
    assert_eq!(proof.source.get_untracked(), "- root");
    assert_eq!(selection(&proof), (2, 2));
    assert_eq!(with_doc(|d| d.state.focused), proof.host.get());
}

#[test]
fn multi_line_tab_indents_selected_lines_and_descendants_and_undoes_once() {
    let proof = Proof::new();
    let source = "- a\n- b\n  - b1\n- c\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let end = source.find("- c").unwrap();
    proof.editor.select(0, end);
    ui.update();

    named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(
        proof.source.get_untracked(),
        "  - a\n  - b\n    - b1\n- c\n"
    );
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (0, end));
}

#[test]
fn alt_arrows_move_the_subtree_with_folds_and_undoes_once() {
    let proof = Proof::new();
    let source = "- a\n  - a1\n    - a2\n- b\n- c";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let a = source.find("- a").unwrap();
    let a1 = source.find("  - a1").unwrap();
    proof.folded.set(vec![a, a1]);
    proof.editor.select(2, 2);
    ui.update();

    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    key(&mut ui, Key::Named(NamedKey::ArrowDown), None, alt);
    let moved = "- b\n- a\n  - a1\n    - a2\n- c";
    assert_eq!(proof.source.get_untracked(), moved);
    let new_a = moved.find("- a").unwrap();
    let new_a1 = moved.find("  - a1").unwrap();
    assert_eq!(proof.folded.get_untracked(), vec![new_a, new_a1]);
    assert_eq!(selection(&proof), (6, 6));
    assert_eq!(displayed_rows(&proof)[2], "<block>");

    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), source);
    assert_eq!(selection(&proof), (2, 2));
    assert_eq!(proof.folded.get_untracked(), vec![a, a1]);

    // The opposite direction moves a subtree above its previous sibling.
    let upward = "- a\n- b\n  - b1\n- c\n";
    proof.source.set(upward.to_owned());
    let b_content = upward.find("- b").unwrap() + 2;
    proof.editor.select(b_content, b_content);
    proof.folded.set(Vec::new());
    ui.update();
    key(&mut ui, Key::Named(NamedKey::ArrowUp), None, alt);
    assert_eq!(proof.source.get_untracked(), "- b\n  - b1\n- a\n- c\n");
    assert_eq!(selection(&proof), (2, 2));
}

#[test]
fn ctrl_period_toggles_the_current_or_parent_fold_and_moves_a_hidden_caret() {
    let proof = Proof::new();
    let source = "- parent\n  - child\n- other\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let parent = source.find("- parent").unwrap();
    let child = source.find("  - child").unwrap();
    proof.editor.select(child + 2, child + 2);
    ui.update();

    let period = Key::Character(".".into());
    key(&mut ui, period.clone(), None, Modifiers::PRIMARY);
    assert_eq!(proof.folded.get_untracked(), vec![parent]);
    assert_eq!(selection(&proof), (parent, parent));
    assert_eq!(displayed_rows(&proof)[1], "<block>");

    key(&mut ui, period.clone(), None, Modifiers::PRIMARY);
    assert!(proof.folded.get_untracked().is_empty());
    key(&mut ui, period.clone(), None, Modifiers::PRIMARY);
    assert_eq!(proof.folded.get_untracked(), vec![parent]);

    // Key repeat must not flip the fold while the key is held.
    ui.handle_event(WindowEvent::Key(KeyEvent {
        key: period,
        text: None,
        modifiers: Modifiers::PRIMARY,
        pressed: true,
        repeat: true,
    }));
    ui.update();
    assert_eq!(proof.folded.get_untracked(), vec![parent]);
}

#[test]
fn ctrl_shift_period_folds_all_and_unfolds_all_with_dot_or_gt() {
    let proof = Proof::new();
    let source = "- a\n  - a1\n    - a2\n- b\n  - b1\n- c\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let b = source.find("- b").unwrap();
    let b1 = source.find("  - b1").unwrap();
    proof.editor.select(b1 + 2, b1 + 2);
    ui.update();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::PRIMARY
    };

    key(&mut ui, Key::Character(".".into()), None, shift);
    assert_eq!(
        proof.folded.get_untracked(),
        foldable_outline_starts(source)
    );
    assert_eq!(selection(&proof), (b, b));

    key(&mut ui, Key::Character(">".into()), None, shift);
    assert!(proof.folded.get_untracked().is_empty());
    key(&mut ui, Key::Character(">".into()), None, shift);
    assert_eq!(
        proof.folded.get_untracked(),
        foldable_outline_starts(source)
    );
    key(&mut ui, Key::Character(".".into()), None, shift);
    assert!(proof.folded.get_untracked().is_empty());
}

#[test]
fn ctrl_shift_l_cycles_bullet_task_states_and_undoes_once() {
    let proof = Proof::new();
    proof.source.set("- item\n".to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    proof.editor.select(4, 4);
    ui.update();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::PRIMARY
    };
    let l = Key::Character("l".into());

    key(&mut ui, l.clone(), None, shift);
    assert_eq!(proof.source.get_untracked(), "- [ ] item\n");
    assert_eq!(selection(&proof), (8, 8));
    key(&mut ui, l.clone(), None, shift);
    assert_eq!(proof.source.get_untracked(), "- [x] item\n");
    assert_eq!(selection(&proof), (8, 8));
    key(&mut ui, l.clone(), None, shift);
    assert_eq!(proof.source.get_untracked(), "- item\n");
    assert_eq!(selection(&proof), (4, 4));
    press_undo(&mut ui);
    assert_eq!(proof.source.get_untracked(), "- [x] item\n");
    assert_eq!(selection(&proof), (8, 8));
}

#[test]
fn ctrl_shift_enter_does_not_toggle_the_task() {
    let proof = Proof::new();
    let source = "intro\n- [ ] todo\n";
    proof.source.set(source.to_owned());
    let mut ui = mount(proof.clone());
    proof.host.focus();
    let at = source.find("todo").unwrap();
    proof.editor.select(at, at);
    ui.update();

    named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(proof.source.get_untracked(), source);
    named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            alt: true,
            ..Modifiers::PRIMARY
        },
    );
    assert_eq!(proof.source.get_untracked(), source);
}
