use super::*;

/// A scrim and one sheet, clipped to the rounded panel so the transparent
/// shadow margin stays transparent.
pub(super) fn hud_overlays(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> impl IntoView {
    let session = session.clone();
    show(
        move || ui.has_overlay(),
        move || {
            div()
                .absolute()
                .inset(0.0_f32)
                .z_index(20)
                .child(show(move || ui.wiki_open.get(), {
                    let session = session.clone();
                    move || wiki_picker::overlay(&session, ui)
                }))
                .child(show(move || ui.process.get().is_some(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(process_sheet(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.command.get(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(command_menu(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.capture_open.get(), {
                    let session = session.clone();
                    move || {
                        let drafts = ui.drafts;
                        let initial = drafts.capture_body();
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(compose_sheet(
                                "新しいCapture",
                                None,
                                None,
                                &session,
                                drafts,
                                initial,
                                {
                                    let ui = ui;
                                    move || close_capture(ui)
                                },
                            ))
                    }
                }))
                .child(show(move || ui.reply.get().is_some(), {
                    let session = session.clone();
                    move || {
                        let id = ui.reply.get();
                        let quote = id.as_ref().and_then(|id| {
                            session
                                .model()
                                .get()
                                .captures
                                .iter()
                                .find(|capture| capture.id == *id)
                                .map(|capture| preview(&capture.body, 46, 1).0)
                        });
                        let drafts = ui.drafts;
                        let initial = id
                            .as_deref()
                            .map(|id| drafts.reply_body(id))
                            .unwrap_or_default();
                        let reply_to = id.clone();
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(compose_sheet(
                                "返信",
                                quote,
                                reply_to,
                                &session,
                                drafts,
                                initial,
                                {
                                    let ui = ui;
                                    move || close_reply(ui)
                                },
                            ))
                    }
                }))
                .child(show(move || ui.snooze.get().is_some(), {
                    let session = session.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(snooze_sheet(&session, ui))
                    }
                }))
                .child(show(move || ui.confirm.get().is_some(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000099))
                            .child(confirm_sheet(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.help.get(), {
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(help_sheet(ui))
                    }
                }))
        },
    )
}

/// Everything between the status bar and the action bar. Data changes rebuild
/// only the list and the status line, so the search field keeps its text.
pub(super) fn live_panel(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let model = session.model();
    panel_frame(
        header(ui, Some(session.clone())),
        scroll_list(
            ui,
            dyn_view({
                let model = model.clone();
                move || list(&model.get(), ui)
            }),
        ),
        action_bar_live(session, ui, layer.clone()),
        dyn_view({
            let model = model.clone();
            move || status_bar(&model.get(), ui.action_bar_mode())
        }),
        hud_overlays(session, ui, layer),
    )
}

pub(super) fn panel_frame(
    header: Div,
    list: impl IntoView,
    actions: Div,
    status: impl IntoView,
    overlay: impl IntoView,
) -> Div {
    div()
        .w(PANEL_W)
        .h(PANEL_H)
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
        .child(header)
        .child(list)
        .child(actions)
        .child(status)
        .child(overlay)
}

pub(super) fn static_panel(model: &Model, ui: UiState) -> Div {
    panel_frame(
        header(ui, None),
        scroll_list(ui, list(model, ui)),
        action_bar(),
        status_bar(model, ActionBarMode::Capture),
        div(),
    )
}

pub(super) fn header(ui: UiState, session: Option<Session>) -> Div {
    div()
        .h(64.0_f32)
        .w_full()
        .flex_none()
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child(mark())
        .child(
            div()
                .flex_1()
                .h(40.0_f32)
                .min_w(0.0_f32)
                .rounded(9.0_f32)
                .bg(rgb(RAISED))
                .border(1.0_f32)
                .border_color(rgb(BORDER))
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .px(12.0_f32)
                .child(icon(icons::SEARCH, 15.0_f32).text_color(rgb(TEXT_MUTED)))
                .child(
                    text_input()
                        .placeholder("検索")
                        .value(ui.query)
                        .on_input(move |text| {
                            ui.query.set(text.to_owned());
                            ui.selected.set(0);
                            ui.selected_id.set(None);
                            if let Some(session) = &session {
                                session.search(text);
                            }
                        })
                        .on_focus_change(move |focused| ui.search_focused.set(focused))
                        .node_ref(ui.search)
                        .font_family(SANS)
                        .text_size(13.5_f32)
                        .flex_1()
                        .min_w(0.0_f32)
                        .text_color(rgb(TEXT)),
                )
                .child(
                    div()
                        .w(20.0_f32)
                        .h(20.0_f32)
                        .rounded(4.0_f32)
                        .bg(rgb(BORDER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            text(move || {
                                if ui.search_focused.get() {
                                    "Tab".to_owned()
                                } else {
                                    "/".to_owned()
                                }
                            })
                            .font_family(MONO)
                            .text_size(9.0_f32)
                            .text_color(rgb(TEXT_SECONDARY)),
                        ),
                ),
        )
        .child(dyn_view(move || filter_controls(ui)))
        .child(
            div()
                .w(40.0_f32)
                .h(40.0_f32)
                .rounded(9.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_capture(ui))
                .child(icon(icons::ADD, 16.0_f32).text_color(rgb(ACCENT))),
        )
}

/// The three archive views and the pin toggle sit side by side, as on Android:
/// the pin filter narrows whichever view is selected.
pub(super) fn filter_controls(ui: UiState) -> Div {
    let filter = ui.filter.get();
    let mut views = div()
        .h(40.0_f32)
        .flex()
        .flex_row()
        .rounded(9.0_f32)
        .bg(rgb(RAISED))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .overflow_hidden();
    for (index, view) in ArchiveView::ORDER.into_iter().enumerate() {
        if index > 0 {
            views = views.child(div().w(1.0_f32).h(22.0_f32).flex_none().bg(rgb(BORDER)));
        }
        let active = filter.view == view;
        views = views.child(
            filter_button(view_icon(view), active)
                .bg(if active {
                    rgb(ACCENT)
                } else {
                    Color::TRANSPARENT
                })
                .on_click(move |_| set_view(ui, view)),
        );
    }
    div()
        .h(40.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(views)
        .child(
            filter_button(icons::BOOKMARK, filter.pinned)
                .rounded(9.0_f32)
                .bg(rgb(if filter.pinned { ACCENT } else { RAISED }))
                .border(1.0_f32)
                .border_color(rgb(if filter.pinned { ACCENT } else { BORDER }))
                .on_click(move |_| toggle_pin_filter(ui)),
        )
}

pub(super) fn view_icon(view: ArchiveView) -> &'static icons::Symbol {
    match view {
        ArchiveView::Snoozed => icons::SNOOZE,
        ArchiveView::Inbox => icons::INBOX,
        ArchiveView::Archived => icons::ARCHIVE,
    }
}

pub(super) fn filter_button(symbol: &'static icons::Symbol, active: bool) -> Div {
    div()
        .w(40.0_f32)
        .h(40.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .child(icon(symbol, 15.0_f32).text_color(rgb(if active { ON_ACCENT } else { TEXT_MUTED })))
}

pub(super) fn keycap(label: &str) -> Div {
    div()
        .h(16.0_f32)
        .px(4.0_f32)
        .rounded(4.0_f32)
        .bg(rgb(BORDER))
        .flex()
        .items_center()
        .justify_center()
        .child(mono_text(label.to_owned(), 8.5, TEXT_SECONDARY))
}

pub(super) fn mark() -> Div {
    div()
        .w(18.0_f32)
        .h(18.0_f32)
        .relative()
        .flex_none()
        .child(
            div()
                .absolute()
                .left(2.0_f32)
                .top(9.0_f32)
                .w(4.0_f32)
                .h(4.0_f32)
                .rounded(2.0_f32)
                .bg(rgb(ACCENT)),
        )
        .child(
            div()
                .absolute()
                .left(7.0_f32)
                .top(3.0_f32)
                .w(6.0_f32)
                .h(6.0_f32)
                .rounded(3.0_f32)
                .bg(Color::from_rgba(0xd9c0ffe6)),
        )
        .child(
            div()
                .absolute()
                .left(13.0_f32)
                .top(12.0_f32)
                .w(3.0_f32)
                .h(3.0_f32)
                .rounded(2.0_f32)
                .bg(Color::from_rgba(0xd9c0ffa6)),
        )
}
