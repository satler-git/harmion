use super::*;

pub(super) fn detail_panel(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let Some(id) = ui.detail.get() else {
        return div();
    };
    let model = session.model().get();
    let Some(capture) = model.captures.iter().find(|capture| capture.id == id) else {
        return div()
            .w(DETAIL_W)
            .h(DETAIL_H)
            .rounded(18.0_f32)
            .bg(rgb(PANEL))
            .border(1.0_f32)
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .justify_center()
            .child(ui_text("見つかりません", 11.5, TEXT_MUTED));
    };
    let at = local_at(capture.created_at());
    let first_link = first_url(&capture.body);
    if let Some(url) = first_link.as_deref() {
        request_link_preview(url);
    }
    let mut body = div()
        .flex_1()
        .min_h(0.0_f32)
        .node_ref(ui.detail_scroll)
        .overflow_y_scroll()
        .scrollbar_color(Color::from_rgba(0x8f84a166))
        .px(24.0_f32)
        .py(24.0_f32)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(ui_text(date_label(at), 10.5, TEXT_MUTED))
        .child(mono_text(hhmm(capture.created_at()), 20.0, TEXT).font_weight(FontWeight::SEMIBOLD))
        .child(ui_text(
            format!(
                "{}字{}",
                grouped(capture.body.chars().count()),
                if capture.long { "・長文" } else { "" }
            ),
            10.5,
            TEXT_MUTED,
        ));
    body = body.child(dyn_view({
        let session = session.clone();
        let id = capture.id.clone();
        move || {
            let model = session.model().get();
            let Some(current) = model.captures.iter().find(|candidate| candidate.id == id) else {
                return div();
            };
            match current.snoozed_until_micros {
                Some(until) if until > now() => div().child(ui_text(
                    format!("スヌーズ {}", snooze_when(until, now())),
                    10.5,
                    TEXT_MUTED,
                )),
                _ => div(),
            }
        }
    }));
    if let Some(parent_id) = capture.reply_to.as_ref() {
        let parent = model
            .captures
            .iter()
            .find(|candidate| candidate.id == *parent_id);
        body = body.child(
            div()
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(12.0_f32)
                .py(8.0_f32)
                .flex()
                .flex_col()
                .gap(4.0_f32)
                .child(mono_text(
                    match parent {
                        Some(parent) => format!("返信 · {}", hhmm(parent.created_at())),
                        None => "返信".to_owned(),
                    },
                    9.5,
                    TEXT_MUTED,
                ))
                .child(match parent {
                    Some(parent) => ui_text(preview(&parent.body, 48, 2).0, 11.5, TEXT_SECONDARY),
                    None => ui_text("返信先は見つかりません", 11.5, TEXT_MUTED),
                }),
        );
    }
    if capture.session_open {
        body = body.child(
            div()
                .h(32.0_f32)
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .px(12.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(6.0_f32)
                .child(div().w(5.0_f32).h(5.0_f32).rounded(3.0_f32).bg(rgb(ACCENT)))
                .child(ui_text("進行中", 10.5, TEXT_SECONDARY)),
        );
    }
    for paragraph in capture.body.split("\n\n") {
        let paragraph = paragraph.trim().replace('\n', " ");
        if paragraph.is_empty() {
            continue;
        }
        body = body.child(rich_text_body(&paragraph, 15.0, TEXT, 26.0, false).w_full());
    }
    if let Some(url) = first_link {
        body = body.child(dyn_view(move || {
            let preview = link_previews()
                .get(&url)
                .and_then(|preview| preview.clone())?;
            Some(link_preview_card(&preview, true))
        }));
    }
    if let Some(id) = capture.photo_id.clone() {
        body = body.child(dyn_view({
            let session = session.clone();
            move || photo_view(&session.model().get(), &id, 384.0)
        }));
    }
    let meta = format!(
        "capture · {} · 作成 {}",
        capture.short_id(),
        hhmm(capture.created_at())
    );

    div()
        .w(DETAIL_W)
        .h(DETAIL_H)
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
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.detail.set(None);
                        })
                        .child(icon(icons::ARROW_BACK, 16.0_f32).text_color(rgb(TEXT_SECONDARY))),
                )
                .child(
                    text(move || ui.filter.get().label().to_owned())
                        .font_family(SANS)
                        .text_size(12.0_f32)
                        .text_color(rgb(TEXT_SECONDARY)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.command.set(true);
                            ui.command_query.set(String::new());
                            ui.command_selected.set(0);
                            let search = ui.command_search;
                            request_frame(move |_| search.focus());
                        })
                        .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(body)
        .child(div().h(1.0_f32).w_full().flex_none().bg(rgb(BORDER)))
        .child(
            div()
                .h(28.0_f32)
                .w_full()
                .flex_none()
                .px(24.0_f32)
                .flex()
                .items_center()
                .child(mono_text(meta, 10.5, TEXT_MUTED)),
        )
        .child(dyn_view({
            let session = session.clone();
            let id = capture.id.clone();
            move || detail_footer(&session, ui, &id)
        }))
        .child(toast_overlay(ui, 76.0_f32))
        .child(hud_overlays(session, ui, layer.clone()))
}

pub(super) fn detail_footer(session: &Session, ui: UiState, id: &str) -> Div {
    let model = session.model().get();
    let Some(capture) = model.captures.iter().find(|capture| capture.id == id) else {
        return div();
    };
    let archived = capture.archived;
    let mut footer = div()
        .h(64.0_f32)
        .w_full()
        .flex_none()
        .px(24.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child({
            let id = capture.id.clone();
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .gap(6.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_reply(ui, id.clone()))
                .child(ui_text("返信", 11.5, TEXT_SECONDARY))
                .child(keycap("r"))
        })
        .child({
            let session = session.clone();
            let id = capture.id.clone();
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .gap(6.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if archived {
                        session.unarchive(&id);
                    } else {
                        session.archive(&id);
                        ui.detail.set(None);
                    }
                })
                .child(ui_text(
                    if archived {
                        "戻す"
                    } else {
                        "アーカイブ"
                    },
                    11.5,
                    TEXT_SECONDARY,
                ))
                .child(keycap(if archived { "u" } else { "a" }))
        })
        .child({
            let session = session.clone();
            let id = capture.id.clone();
            let pinned = capture.pinned;
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| session.pin(&id, !pinned))
                .gap(6.0_f32)
                .child(ui_text(
                    if pinned { "ピン解除" } else { "ピン" },
                    11.5,
                    TEXT_SECONDARY,
                ))
                .child(keycap("p"))
        });
    if !archived {
        let session = session.clone();
        footer = footer.child(
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_snooze(&session, ui))
                .gap(6.0_f32)
                .child(ui_text("スヌーズ", 11.5, TEXT_SECONDARY))
                .child(keycap("s")),
        );
    }
    let body_copy = copy_body(capture);
    footer = footer.child(
        div()
            .h(30.0_f32)
            .flex_none()
            .px(11.0_f32)
            .rounded(7.0_f32)
            .flex()
            .items_center()
            .cursor(CursorIcon::Pointer)
            .on_click(move |_| copy_text(body_copy.clone()))
            .gap(6.0_f32)
            .child(ui_text("コピー", 11.5, TEXT_SECONDARY))
            .child(keycap("c")),
    );
    if let Some(photo_id) = capture.photo_id.clone() {
        let session = session.clone();
        footer = footer.child(
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| session.copy_photo(&photo_id))
                .gap(6.0_f32)
                .child(ui_text("画像をコピー", 11.5, TEXT_SECONDARY))
                .child(keycap("y")),
        );
    }
    footer
        .child(div().flex_1())
        .child(ui_text("h / Esc", 10.5, TEXT_MUTED).flex_none())
}

/// Copy through `wl-copy` so the selection outlives the HUD layer. The
/// in-process data source dies when the surface closes, which made a copy
/// disappear unless the clipboard manager had already recorded it.
pub(super) fn copy_text(text: String) {
    let copied = match Command::new("wl-copy")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            super::photos::wait_bounded(&mut child, super::photos::COPY_WAIT)
        }
        Err(_) => false,
    };
    if !copied {
        set_clipboard(ClipboardKind::Clipboard, text);
    }
}

pub(super) fn copy_body(capture: &Capture) -> String {
    capture.body.clone()
}

/// Shift+C: when the clipboard already holds text, the capture is copied after
/// it so several captures can be gathered into one block. A clipboard without
/// text just becomes the capture, like `c`.
pub(super) fn copy_after_clipboard(body: String) {
    let clipboard = clipboard_text();
    copy_text(join_clipboard(clipboard.as_deref(), &body));
}

pub(super) fn join_clipboard(clipboard: Option<&str>, body: &str) -> String {
    match clipboard {
        Some(clipboard) if !clipboard.is_empty() => {
            if clipboard.ends_with('\n') {
                format!("{clipboard}{body}")
            } else {
                format!("{clipboard}\n{body}")
            }
        }
        _ => body.to_owned(),
    }
}

/// The clipboard's text, if it offers one. Both calls are bounded so a
/// clipboard owner that stops answering cannot freeze the HUD.
pub(super) fn clipboard_text() -> Option<String> {
    let types = wl_paste(&["--list-types"], 250)?;
    let mime = types
        .lines()
        .map(str::trim)
        .filter(|mime| mime.starts_with("text/") || matches!(*mime, "UTF8_STRING" | "STRING"))
        .min_by_key(|mime| match *mime {
            "text/plain;charset=utf-8" => 0,
            mime if mime.starts_with("text/") => 1,
            "UTF8_STRING" => 2,
            _ => 3,
        })?;
    wl_paste(&["--no-newline", "--type", mime], 500)
}

pub(super) fn wl_paste(args: &[&str], timeout_ms: u64) -> Option<String> {
    let mut child = Command::new("wl-paste")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok()?;
    match status {
        Some(status) if status.success() => String::from_utf8(bytes).ok(),
        _ => None,
    }
}
