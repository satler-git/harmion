use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuAction {
    Open,
    Reply,
    Archive,
    Unarchive,
    Pin,
    Snooze,
    Copy,
    CopyImage,
    Delete,
    Close,
}

impl MenuAction {
    pub(super) fn label(self, pinned: bool) -> &'static str {
        match self {
            MenuAction::Open => "開く",
            MenuAction::Reply => "返信",
            MenuAction::Archive => "アーカイブ",
            MenuAction::Unarchive => "戻す",
            MenuAction::Pin => {
                if pinned {
                    "ピン解除"
                } else {
                    "ピン"
                }
            }
            MenuAction::Snooze => "スヌーズ",
            MenuAction::Copy => "コピー",
            MenuAction::CopyImage => "画像をコピー",
            MenuAction::Delete => "削除",
            MenuAction::Close => "閉じる",
        }
    }
}

pub(super) fn current_capture(session: &Session, ui: UiState) -> Option<Capture> {
    let id = current_capture_id(session, ui)?;
    capture_by_id(session, &id)
}

pub(super) fn capture_by_id(session: &Session, id: &str) -> Option<Capture> {
    session
        .model()
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .cloned()
}

pub(super) fn open_snooze(session: &Session, ui: UiState) {
    let Some(capture) = current_capture(session, ui) else {
        return;
    };
    if capture.archived {
        return;
    }
    open_snooze_for(ui, capture.id);
}

pub(super) fn open_snooze_for(ui: UiState, id: String) {
    ui.snooze_input.set(String::new());
    ui.snooze_error.set(None);
    ui.snooze_focused.set(false);
    ui.snooze.set(Some(id));
}

pub(super) fn apply_snooze(session: &Session, ui: UiState, until: Option<i64>) {
    if let Some(id) = ui.snooze.get() {
        session.snooze(&id, until);
        ui.snooze.set(None);
        ui.snooze_focused.set(false);
        ui.snooze_error.set(None);
        ui.root.focus();
    }
}

pub(super) fn apply_snooze_preset(session: &Session, ui: UiState, index: u8) {
    if let Some(preset) = snooze_presets(now()).get(usize::from(index)) {
        apply_snooze(session, ui, Some(preset.at));
    }
}

pub(super) fn submit_snooze_input(session: &Session, ui: UiState) {
    match parse_snooze_until(&ui.snooze_input.get(), now()) {
        Ok(until) => apply_snooze(session, ui, Some(until)),
        Err(message) => ui.snooze_error.set(Some(message.to_owned())),
    }
}

pub(super) struct SnoozePreset {
    pub(super) label: &'static str,
    pub(super) at: i64,
}

pub(super) fn snooze_presets(now: i64) -> Vec<SnoozePreset> {
    let today = local_at(now).date();
    let morning = |days: i64| {
        local_naive(
            (today + time::Duration::days(days))
                .with_hms(9, 0, 0)
                .expect("09:00 is a valid time"),
        )
        .unix_timestamp()
            * 1_000_000
    };
    vec![
        SnoozePreset {
            label: "明日の朝",
            at: morning(1),
        },
        SnoozePreset {
            label: "3日後の朝",
            at: morning(3),
        },
        SnoozePreset {
            label: "1週間後の朝",
            at: morning(7),
        },
        SnoozePreset {
            label: "2週間後の朝",
            at: morning(14),
        },
    ]
}

pub(super) fn parse_snooze_until(value: &str, now: i64) -> Result<i64, &'static str> {
    let parsed = time::PrimitiveDateTime::parse(
        value.trim(),
        time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]"),
    )
    .map_err(|_| "日時は 2026-12-02 09:00 の形式")?;
    let until = local_naive(parsed).unix_timestamp() * 1_000_000;
    if until <= now {
        return Err("未来の日時を指定");
    }
    Ok(until)
}

pub(super) fn snooze_when(at: i64, now: i64) -> String {
    let when = local_at(at);
    let today = local_at(now).date();
    if when.date() == today {
        format!("今日 {}", hhmm(at))
    } else if when.date() == today + time::Duration::days(1) {
        format!("明日 {}", hhmm(at))
    } else {
        format!("{}月{}日 {}", when.month() as u8, when.day(), hhmm(at))
    }
}

pub(super) fn snooze_sheet(session: &Session, ui: UiState) -> Div {
    let session = session.clone();
    let Some(capture) = ui.snooze.get().and_then(|id| {
        session
            .model()
            .get()
            .captures
            .iter()
            .find(|capture| capture.id == id)
            .cloned()
    }) else {
        return div();
    };
    let now = now();
    let presets = snooze_presets(now);
    let current = capture.snoozed_until_micros;

    let mut rows = div().flex().flex_col().gap(2.0_f32);
    for (index, preset) in presets.iter().enumerate() {
        let row_session = session.clone();
        let at = preset.at;
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .rounded(7.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .px(10.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| apply_snooze(&row_session, ui, Some(at)))
                .child(keycap(&(index + 1).to_string()))
                .child(ui_text(preset.label, 12.0, TEXT))
                .child(div().flex_1())
                .child(mono_text(snooze_when(preset.at, now), 10.5, TEXT_MUTED)),
        );
    }
    if let Some(until) = current {
        let row_session = session.clone();
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .rounded(7.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .px(10.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| apply_snooze(&row_session, ui, None))
                .child(keycap("0"))
                .child(ui_text("スヌーズ解除", 12.0, TEXT))
                .child(div().flex_1())
                .child(mono_text(snooze_when(until, now), 10.5, TEXT_MUTED)),
        );
    }

    let input_session = session.clone();
    let button_session = session.clone();
    div()
        .w(480.0_f32)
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
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .child(ui_text("スヌーズ", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.snooze.set(None);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(
            div()
                .px(20.0_f32)
                .pb(12.0_f32)
                .flex()
                .flex_col()
                .gap(10.0_f32)
                .child(
                    ui_text(preview(&capture.body, 44, 1).0, 11.5, TEXT_MUTED)
                        .line_height(LineHeight::Px(17.0_f32))
                        .w_full(),
                )
                .child(rows)
                .child(div().h(1.0_f32).w_full().bg(rgb(BORDER)))
                .child(
                    div()
                        .h(40.0_f32)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(8.0_f32)
                        .child(
                            div()
                                .flex_1()
                                .h(40.0_f32)
                                .rounded(9.0_f32)
                                .bg(rgb(RAISED))
                                .border(1.0_f32)
                                .border_color(rgb(BORDER))
                                .flex()
                                .items_center()
                                .px(12.0_f32)
                                .child(
                                    text_input()
                                        .node_ref(ui.snooze_input_ref)
                                        .value(ui.snooze_input)
                                        .placeholder("2026-12-02 09:00")
                                        .on_input(move |text| {
                                            ui.snooze_input.set(text.to_owned());
                                            ui.snooze_error.set(None);
                                        })
                                        .on_focus_change(move |focused| {
                                            ui.snooze_focused.set(focused)
                                        })
                                        .on_submit(move |_| submit_snooze_input(&input_session, ui))
                                        .font_family(MONO)
                                        .text_size(12.0_f32)
                                        .flex_1()
                                        .min_w(0.0_f32)
                                        .text_color(rgb(TEXT)),
                                ),
                        )
                        .child(
                            div()
                                .h(40.0_f32)
                                .px(16.0_f32)
                                .rounded(9.0_f32)
                                .bg(rgb(ACCENT))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| submit_snooze_input(&button_session, ui))
                                .child(
                                    ui_text("設定", 11.5, ON_ACCENT)
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        ),
                )
                .child(dyn_view(move || match ui.snooze_error.get() {
                    Some(message) => ui_text(message, 10.5, WARNING),
                    None => ui_text("", 10.5, WARNING),
                })),
        )
}

pub(super) fn command_actions(session: &Session, ui: UiState) -> Vec<MenuAction> {
    let mut actions = Vec::new();
    if current_capture_id(session, ui).is_some() {
        let archived = current_capture(session, ui).is_some_and(|capture| capture.archived);
        actions.extend([
            MenuAction::Open,
            MenuAction::Reply,
            if archived {
                MenuAction::Unarchive
            } else {
                MenuAction::Archive
            },
            MenuAction::Pin,
        ]);
        if !archived {
            actions.push(MenuAction::Snooze);
        }
        actions.push(MenuAction::Copy);
        if current_capture(session, ui).is_some_and(|capture| capture.photo_id.is_some()) {
            actions.push(MenuAction::CopyImage);
        }
        actions.push(MenuAction::Delete);
    }
    actions.push(MenuAction::Close);
    actions
}

pub(super) fn filtered_actions(session: &Session, ui: UiState) -> Vec<MenuAction> {
    let query = ui.command_query.get().to_lowercase();
    let pinned = current_capture(session, ui).is_some_and(|capture| capture.pinned);
    command_actions(session, ui)
        .into_iter()
        .filter(|action| query.is_empty() || action.label(pinned).to_lowercase().contains(&query))
        .collect()
}

pub(super) fn command_at(session: &Session, ui: UiState) -> Option<MenuAction> {
    let actions = filtered_actions(session, ui);
    actions
        .get(
            ui.command_selected
                .get()
                .min(actions.len().saturating_sub(1)),
        )
        .copied()
}

pub(super) fn move_command(session: Session, ui: UiState, delta: isize) {
    let count = filtered_actions(&session, ui).len();
    if count == 0 {
        ui.command_selected.set(0);
        return;
    }
    let current = ui.command_selected.get().min(count - 1);
    let next = (current as isize + delta).clamp(0, count as isize - 1) as usize;
    ui.command_selected.set(next);
}

pub(super) fn run_command(
    action: MenuAction,
    session: &Session,
    ui: UiState,
    layer: &Rc<RefCell<Option<LayerHandle>>>,
) {
    match action {
        MenuAction::Open => {
            if let Some(id) = current_capture_id(session, ui) {
                ui.detail.set(Some(id));
                set_surface(layer, true);
            }
        }
        MenuAction::Reply => {
            if let Some(id) = current_capture_id(session, ui) {
                open_reply(ui, id);
            }
        }
        MenuAction::Archive => {
            if let Some(id) = current_capture_id(session, ui) {
                session.archive(&id);
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                }
            }
        }
        MenuAction::Unarchive => {
            if let Some(id) = current_capture_id(session, ui) {
                session.unarchive(&id);
            }
        }
        MenuAction::Pin => {
            if let Some(capture) = current_capture(session, ui) {
                session.pin(&capture.id, !capture.pinned);
            }
        }
        MenuAction::Snooze => open_snooze(session, ui),
        MenuAction::Copy => {
            if let Some(capture) = current_capture(session, ui) {
                copy_text(copy_body(&capture));
            }
        }
        MenuAction::CopyImage => {
            if let Some(photo_id) =
                current_capture(session, ui).and_then(|capture| capture.photo_id)
            {
                session.copy_photo(&photo_id);
            }
        }
        MenuAction::Delete => {
            if let Some(id) = current_capture_id(session, ui) {
                ui.confirm_delete.set(false);
                ui.confirm.set(Some(id));
            }
        }
        MenuAction::Close => {
            ui.command.set(false);
            ui.root.focus();
        }
    }
}
