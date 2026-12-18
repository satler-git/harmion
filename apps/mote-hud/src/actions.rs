use super::*;

pub(super) fn action_bar_live(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let session = session.clone();
    div()
        .h(56.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(ACTION_BAR))
        .px(16.0_f32)
        .flex()
        .items_center()
        .child(dyn_view(move || match ui.action_bar_mode() {
            ActionBarMode::Capture => capture_actions(&session, ui, layer.clone()),
            ActionBarMode::Selection => wiki_picker::selection_actions(&session, ui),
            ActionBarMode::Overlay => div(),
        }))
}

pub(super) fn capture_actions(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let process_session = session.clone();
    let open_session = session.clone();
    let open_layer = layer.clone();
    let archive_session = session.clone();
    let archive_label_session = archive_session.clone();
    let menu_ui = ui;
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(
            div()
                .h(30.0_f32)
                .px(20.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_process(&process_session, ui))
                .gap(6.0_f32)
                .child(ui_text("処理", 11.5, TEXT_SECONDARY))
                .child(keycap("m")),
        )
        .child(
            div()
                .h(30.0_f32)
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if let Some(id) = current_capture_id(&archive_session, ui) {
                        session_archive_or_unarchive(&archive_session, &id);
                    }
                })
                .gap(6.0_f32)
                .child(
                    text({
                        let session = archive_label_session;
                        move || {
                            let archived = current_capture_id(&session, ui)
                                .and_then(|id| {
                                    session
                                        .model()
                                        .get()
                                        .captures
                                        .iter()
                                        .find(|capture| capture.id == id)
                                        .map(|capture| capture.archived)
                                })
                                .unwrap_or(false);
                            if archived {
                                "戻す"
                            } else {
                                "アーカイブ"
                            }
                            .to_owned()
                        }
                    })
                    .font_family(SANS)
                    .text_size(11.5_f32)
                    .text_color(rgb(TEXT_SECONDARY)),
                )
                .child(keycap("a")),
        )
        .child(
            div()
                .h(30.0_f32)
                .w(28.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    menu_ui.command.set(true);
                    menu_ui.command_query.set(String::new());
                    menu_ui.command_selected.set(0);
                    let search = menu_ui.command_search;
                    request_frame(move |_| search.focus());
                })
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
        )
        .child(div().flex_1())
        .child(dyn_view({
            let session = session.clone();
            move || wiki_picker::entry_action(&session, ui)
        }))
        .child(
            div()
                .h(32.0_f32)
                .px(24.0_f32)
                .rounded(8.0_f32)
                .bg(rgb(ACCENT))
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if let Some(id) = current_capture_id(&open_session, ui) {
                        ui.detail.set(Some(id));
                        set_surface(&open_layer, true);
                    }
                })
                .gap(6.0_f32)
                .child(ui_text("開く", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .h(16.0_f32)
                        .px(4.0_f32)
                        .rounded(4.0_f32)
                        .bg(Color::from_rgba(0x17141f44))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mono_text("l", 8.5, ON_ACCENT)),
                ),
        )
}

pub(super) fn session_archive_or_unarchive(session: &Session, id: &str) {
    let archived = session
        .model()
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .is_some_and(|capture| capture.archived);
    if archived {
        session.unarchive(id);
    } else {
        session.archive(id);
    }
}

pub(super) fn action_bar() -> Div {
    div()
        .h(56.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(ACTION_BAR))
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(
            div()
                .h(30.0_f32)
                .px(20.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .child(ui_text("処理", 11.5, TEXT_SECONDARY)),
        )
        .child(
            div()
                .h(30.0_f32)
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .child(ui_text("アーカイブ", 11.5, TEXT_SECONDARY)),
        )
        .child(
            div()
                .h(30.0_f32)
                .w(28.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
        )
        .child(div().flex_1())
        .child(
            div()
                .h(32.0_f32)
                .px(24.0_f32)
                .rounded(8.0_f32)
                .bg(rgb(ACCENT))
                .flex()
                .items_center()
                .gap(6.0_f32)
                .child(ui_text("開く", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .h(16.0_f32)
                        .px(4.0_f32)
                        .rounded(4.0_f32)
                        .bg(Color::from_rgba(0x17141f44))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mono_text("l", 8.5, ON_ACCENT)),
                ),
        )
}

pub(super) fn error_label(error: &str) -> &'static str {
    if error.contains("OAuth") || error.contains("authentication") || error.contains("認証") {
        "mote connect で再接続"
    } else if error.contains("Connection refused") || error.contains("Io(") {
        "ノードに接続できません"
    } else if error.contains("保存") || error.contains("削除") || error.contains("変更") {
        "操作を保存できませんでした"
    } else {
        "操作できませんでした"
    }
}

pub(super) fn status_bar(model: &Model, mode: ActionBarMode) -> Div {
    let healthy =
        model.status == Status::Connected && model.pending.is_empty() && model.error.is_none();
    let (color, label) = match model.status {
        Status::Connected => (SUCCESS, "接続済み"),
        Status::Connecting => (TEXT_MUTED, "接続中"),
        Status::Offline if model.from_cache => (WARNING, "前回の一覧"),
        Status::Offline => (WARNING, "オフライン"),
        Status::NoCredentials => (WARNING, "未接続"),
    };
    let color = if !model.pending.is_empty() || model.error.is_some() {
        WARNING
    } else {
        color
    };
    let mut bar = div()
        .h(40.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(STATUS_BAR))
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(7.0_f32)
        .child(div().w(6.0_f32).h(6.0_f32).rounded(3.0_f32).bg(rgb(color)));
    if !healthy {
        if let Some(error) = model.error.as_deref() {
            bar = bar.child(ui_text(error_label(error), 10.5, TEXT_MUTED));
        } else {
            bar = bar.child(ui_text(label, 10.5, TEXT_MUTED));
        }
    }
    if !model.pending.is_empty() {
        bar = bar.child(ui_text(
            format!("未送信 {}", model.pending.len()),
            10.5,
            WARNING,
        ));
    }
    if model.status == Status::NoCredentials {
        bar = bar.child(ui_text("mote connect", 10.5, WARNING));
    }
    if mode == ActionBarMode::Capture
        && let Some(message) = model.wiki_message.as_deref()
    {
        return bar.child(ui_text(message, 10.5, TEXT_SECONDARY));
    }
    let shortcuts = match mode {
        ActionBarMode::Capture => {
            "j/k 移動   J/K 5件   H/L フィルタ   r 返信   i Capture   Ctrl+K   ?"
        }
        ActionBarMode::Selection => "j/k 移動   x 選択切替   Esc 解除",
        ActionBarMode::Overlay => return bar,
    };
    bar.child(div().flex_1())
        .child(mono_text(shortcuts, 10.5, TEXT_MUTED))
}
