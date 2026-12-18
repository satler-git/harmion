use super::*;

// ---------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------

pub(super) fn capture_panel(session: &Session, ui: UiState) -> Div {
    let drafts = ui.drafts;
    let initial = drafts.capture_body();
    compose_sheet(
        "新しいCapture",
        None,
        None,
        session,
        drafts,
        initial,
        move || {
            drafts.set_resume(None);
            close_window();
        },
    )
}

pub(super) fn compose_sheet(
    title: &'static str,
    quote: Option<String>,
    reply_to: Option<String>,
    session: &Session,
    drafts: DraftStore,
    initial: String,
    on_close: impl Fn() + 'static,
) -> Div {
    let area = node_ref();
    let text = signal(initial);
    let error = signal(Option::<String>::None);
    request_frame(move |_| area.focus());
    let on_close: Rc<dyn Fn()> = Rc::new(on_close);

    let save: Rc<dyn Fn()> = Rc::new({
        let session = session.clone();
        let reply_to = reply_to.clone();
        let on_close = on_close.clone();
        move || {
            let body = text.get();
            match spool_capture(&body, reply_to.as_deref()) {
                Ok(()) => {
                    drafts.clear(reply_to.as_deref());
                    session.retry();
                    on_close();
                }
                Err(message) => error.set(Some(message)),
            }
        }
    });
    let submit = save.clone();
    let click = save.clone();
    let close = on_close.clone();
    let input_reply_to = reply_to.clone();

    let mut panel = div()
        .w(CAPTURE_W)
        .h(CAPTURE_H)
        .rounded(16.0_f32)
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
        .child(
            div()
                .h(56.0_f32)
                .flex_none()
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .child(ui_text(title, 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click({
                            let close = close.clone();
                            move |_| close()
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        );
    if let Some(quote) = quote {
        panel = panel.child(
            div()
                .mx(24.0_f32)
                .mb(8.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(12.0_f32)
                .py(8.0_f32)
                .child(
                    ui_text(quote, 11.0, TEXT_MUTED)
                        .line_height(LineHeight::Px(17.0_f32))
                        .w_full(),
                ),
        );
    }
    panel
        .child(
            div()
                .flex_1()
                .min_h(0.0_f32)
                .px(24.0_f32)
                .py(12.0_f32)
                .child(
                    text_area()
                        .node_ref(area)
                        .value(text)
                        .rows(8)
                        .on_input(move |body| drafts.record(input_reply_to.as_deref(), body))
                        .on_submit(move |_| submit())
                        .font_family(SANS)
                        .text_size(15.0_f32)
                        .line_height(LineHeight::Px(26.0))
                        .text_color(rgb(TEXT))
                        .w_full()
                        .h_full(),
                ),
        )
        .child(
            div()
                .h(64.0_f32)
                .flex_none()
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .child(dyn_view(move || match error.get() {
                    Some(message) => ui_text(message, 10.5, WARNING),
                    None => ui_text("", 10.5, WARNING),
                }))
                .child(div().flex_1())
                .child(mono_text("Ctrl+Enter", 10.5, TEXT_MUTED))
                .child(
                    div()
                        .h(32.0_f32)
                        .px(20.0_f32)
                        .rounded(8.0_f32)
                        .bg(rgb(ACCENT))
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| click())
                        .child(ui_text("保存", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD)),
                ),
        )
}

pub(super) fn spool_capture(body: &str, reply_to: Option<&str>) -> Result<(), String> {
    let body = body.trim().to_owned();
    if body.is_empty() {
        return Err("本文が空です".into());
    }
    if body.len() > mote::MAX_CAPTURE_BYTES {
        return Err("長すぎます".into());
    }
    let spool = Spool::open().map_err(|error| error.to_string())?;
    let pending = PendingCapture::new(body, reply_to.map(str::to_owned))
        .map_err(|error| error.to_string())?;
    spool.save(&pending).map_err(|error| error.to_string())?;
    Ok(())
}
