use super::*;

pub(super) fn confirm_sheet(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let target = ui.confirm.get().and_then(|id| {
        session
            .model()
            .get()
            .captures
            .iter()
            .find(|capture| capture.id == id)
            .cloned()
    });
    let delete_selected = ui.confirm_delete.get();
    let mut body = div()
        .flex_1()
        .px(24.0_f32)
        .py(20.0_f32)
        .flex()
        .flex_col()
        .gap(8.0_f32)
        .child(ui_text("削除", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
        .child(ui_text("この Capture を削除しますか", 11.5, TEXT_MUTED));
    if let Some(capture) = &target {
        body = body.child(
            div()
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(10.0_f32)
                .py(7.0_f32)
                .flex()
                .flex_col()
                .gap(3.0_f32)
                .child(mono_text(hhmm(capture.created_at()), 9.5, TEXT_MUTED))
                .child(ui_text(
                    preview(&capture.body, 44, 1).0,
                    11.0,
                    TEXT_SECONDARY,
                )),
        );
    }
    body = body.child(mono_text("Tab 切り替え · Enter 決定", 9.5, TEXT_MUTED));

    div()
        .w(420.0_f32)
        .h(270.0_f32)
        .rounded(14.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 18.0,
            blur: 48.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(body)
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(div().flex_1())
                .child(
                    div()
                        .h(30.0_f32)
                        .px(14.0_f32)
                        .rounded(7.0_f32)
                        .bg(if delete_selected {
                            Color::TRANSPARENT
                        } else {
                            rgb(SELECTED)
                        })
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.confirm.set(None);
                            ui.confirm_delete.set(false);
                            ui.root.focus();
                        })
                        .child(ui_text("キャンセル", 11.5, TEXT_SECONDARY)),
                )
                .child({
                    let session = session.clone();
                    let layer = layer.clone();
                    div()
                        .h(30.0_f32)
                        .px(16.0_f32)
                        .rounded(7.0_f32)
                        .bg(if delete_selected {
                            rgb(WARNING)
                        } else {
                            rgb(0x241e31)
                        })
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            if let Some(id) = ui.confirm.get() {
                                session.delete(&id);
                                ui.confirm.set(None);
                                ui.confirm_delete.set(false);
                                ui.detail.set(None);
                                set_surface(&layer, false);
                                ui.root.focus();
                            }
                        })
                        .child(ui_text(
                            "削除",
                            11.5,
                            if delete_selected {
                                ON_ACCENT
                            } else {
                                TEXT_SECONDARY
                            },
                        ))
                }),
        )
}

pub(super) fn help_sheet(ui: UiState) -> Div {
    let keys = [
        ("j / k", "移動"),
        ("J / K", "5件移動"),
        ("l / Enter", "詳細"),
        ("h", "詳細から戻る"),
        ("/", "検索"),
        ("Tab", "検索から一覧へ"),
        ("i", "Capture"),
        ("r", "返信"),
        ("R", "未送信を再送"),
        ("a", "アーカイブ / 戻す"),
        ("u", "アーカイブから戻す"),
        ("H / L / f", "フィルタ移動"),
        ("1 / 2 / 3", "Snoozed / Inbox / Archived"),
        ("p / P", "ピン / 絞り込み"),
        ("s", "スヌーズ"),
        ("c", "コピー"),
        ("y", "画像をコピー"),
        ("Shift+C", "コピーに追記"),
        ("d", "削除"),
        ("m", "処理"),
        ("x", "Wiki へ送るメモを選択"),
        ("w", "Wiki へ / 送信を再開"),
        ("Ctrl+K", "アクション"),
        ("Esc", "戻る / 閉じる"),
        ("?", "ヘルプ"),
    ];
    let mut columns = div()
        .flex_1()
        .min_h(0.0_f32)
        .w_full()
        .flex()
        .flex_row()
        .gap(16.0_f32)
        .px(20.0_f32)
        .py(8.0_f32);
    for chunk in keys.chunks(keys.len().div_ceil(2)) {
        let mut column = div().flex_1().flex().flex_col();
        for &(key, label) in chunk {
            column = column.child(
                div()
                    .h(32.0_f32)
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(mono_text(key, 11.0, TEXT_SECONDARY))
                    .child(div().flex_1())
                    .child(ui_text(label, 11.0, TEXT_MUTED)),
            );
        }
        columns = columns.child(column);
    }
    let body = columns;

    div()
        .w(560.0_f32)
        .h(520.0_f32)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .child(ui_text("キー", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.help.set(false);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(body)
}

pub(super) fn command_menu(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let list_session = session.clone();
    div()
        .w(560.0_f32)
        .h(380.0_f32)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .relative()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .child(
                    div()
                        .h(36.0_f32)
                        .w_full()
                        .rounded(9.0_f32)
                        .bg(rgb(RAISED))
                        .border(1.0_f32)
                        .border_color(rgb(BORDER))
                        .flex()
                        .items_center()
                        .gap(8.0_f32)
                        .px(12.0_f32)
                        .child(icon(icons::SEARCH, 14.0_f32).text_color(rgb(TEXT_MUTED)))
                        .child(
                            text_input()
                                .placeholder("アクションを検索")
                                .value(ui.command_query)
                                .node_ref(ui.command_search)
                                .on_input(move |text| {
                                    ui.command_query.set(text.to_owned());
                                    ui.command_selected.set(0);
                                })
                                .font_family(SANS)
                                .text_size(13.0_f32)
                                .flex_1()
                                .min_w(0.0_f32)
                                .text_color(rgb(TEXT)),
                        ),
                ),
        )
        .child(dyn_view(move || {
            command_list(&list_session, ui, layer.clone())
        }))
}

pub(super) fn command_list(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let actions = filtered_actions(session, ui);
    let pinned = current_capture(session, ui).is_some_and(|capture| capture.pinned);
    if actions.is_empty() {
        return div()
            .flex_1()
            .w_full()
            .flex()
            .justify_center()
            .py(20.0_f32)
            .child(ui_text("該当なし", 11.0, TEXT_MUTED));
    }
    let selected = ui.command_selected.get().min(actions.len() - 1);
    let mut rows = div()
        .flex_1()
        .min_h(0.0_f32)
        .w_full()
        .overflow_y_scroll()
        .scrollbar_color(Color::from_rgba(0x8f84a166))
        .flex()
        .flex_col()
        .child(
            div()
                .h(28.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .child(ui_text("この項目", 10.5, TEXT_MUTED).font_weight(FontWeight::SEMIBOLD)),
        );
    for (index, action) in actions.iter().enumerate() {
        let session = session.clone();
        let layer = layer.clone();
        let action = *action;
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .bg(if index == selected {
                    rgb(SELECTED)
                } else {
                    Color::TRANSPARENT
                })
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    ui.command.set(false);
                    run_command(action, &session, ui, &layer);
                    ui.root.focus();
                })
                .child(ui_text(action.label(pinned), 12.0, TEXT)),
        );
    }
    rows
}
