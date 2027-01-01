use super::{
    ACCENT, ArchiveView, BORDER, Capture, ON_ACCENT, PANEL, RAISED, Session, Status, TEXT,
    TEXT_MUTED, TEXT_SECONDARY, UiState, div, icon, icons, keycap, local_at, mono_text, now, rgb,
    selected_capture, ui_text, wiki_copy,
};
use anti_webui::prelude::*;
use mote_core::harmion_settings::{ResolvedSettings, logical_date};
use time::{Date, Duration, Month};

pub(super) fn toggle_current(session: &Session, ui: UiState) {
    if let Some(id) = selected_capture(session, ui) {
        let eligible = session
            .model()
            .get()
            .captures
            .iter()
            .any(|capture| capture.id == id && wiki_copy::eligible(capture, now()));
        toggle(ui, &id, eligible);
    }
}

pub(super) fn toggle(ui: UiState, id: &str, eligible: bool) {
    if ui.filter.get().view != ArchiveView::Inbox {
        return;
    }
    let mut ids = ui.wiki_selection.get();
    if let Some(index) = ids.iter().position(|selected| selected == id) {
        ids.remove(index);
    } else if eligible {
        ids.push(id.to_owned());
    }
    ui.wiki_selection.set(ids);
}

pub(super) fn open(session: &Session, ui: UiState) {
    let model = session.model().get();
    if model.status != Status::Connected {
        return;
    }
    if model.wiki_pending {
        session.resume_wiki();
    } else if model.wiki_granted {
        let ids = ui.wiki_selection.get();
        let captures: Vec<Capture> = model
            .captures
            .iter()
            .filter(|item| ids.contains(&item.id))
            .cloned()
            .collect();
        if !captures.is_empty() && captures.len() == ids.len() {
            session.refresh_settings();
            ui.wiki_sources.set(captures);
            ui.wiki_month.set(None);
            ui.wiki_date.set(None);
            ui.wiki_open.set(true);
            ui.root.focus();
        }
    }
}

fn close(ui: UiState) {
    ui.wiki_open.set(false);
    ui.wiki_sources.set(Vec::new());
    ui.root.focus();
}

fn send(session: &Session, ui: UiState, date: Date) {
    let captures = ui.wiki_sources.get();
    if session.model().get().status != Status::Connected || captures.is_empty() {
        return;
    }
    session.copy_to_wiki(captures, date);
    ui.wiki_selection.set(Vec::new());
    close(ui);
}

fn logical_today(settings: &ResolvedSettings, now: i64) -> Date {
    let date = logical_date(
        now,
        &settings.resolve_timezone(),
        settings.day_start_or_midnight(),
    );
    Date::parse(
        &date,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .unwrap_or_else(|_| local_at(now).date())
}

fn today(session: &Session) -> Date {
    logical_today(&session.model().get().settings, now())
}

fn calendar(session: &Session, ui: UiState) {
    select_date(ui, today(session));
}

fn select_date(ui: UiState, date: Date) {
    ui.wiki_date.set(Some(date));
    ui.wiki_month.set(date.replace_day(1).ok());
}

fn month_step(month: Date, step: i32) -> Option<Date> {
    let month_index = i32::from(month.month() as u8) - 1 + step;
    let year = month.year() + month_index.div_euclid(12);
    let month = Month::try_from((month_index.rem_euclid(12) + 1) as u8).ok()?;
    Date::from_calendar_date(year, month, 1).ok()
}

pub(super) fn key(session: &Session, ui: UiState, key: &Key) {
    if *key == Key::Named(NamedKey::Escape) {
        if ui.wiki_month.get().is_some() {
            ui.wiki_month.set(None);
        } else {
            close(ui);
        }
        return;
    }
    if let Some(month) = ui.wiki_month.get() {
        let date = ui.wiki_date.get().unwrap_or(month);
        let next = match key {
            Key::Named(NamedKey::ArrowLeft) => date.previous_day(),
            Key::Named(NamedKey::ArrowRight) => date.next_day(),
            Key::Named(NamedKey::ArrowUp) => date.checked_sub(Duration::days(7)),
            Key::Named(NamedKey::ArrowDown) => date.checked_add(Duration::days(7)),
            Key::Named(NamedKey::PageUp) => month_step(month, -1),
            Key::Named(NamedKey::PageDown) => month_step(month, 1),
            Key::Named(NamedKey::Enter) => {
                send(session, ui, date);
                return;
            }
            _ => return,
        };
        if let Some(next) = next {
            select_date(ui, next);
        }
    } else if let Key::Character(key) = key {
        match key.as_str() {
            "1" => send(session, ui, today(session)),
            "2" => {
                if let Some(date) = today(session).previous_day() {
                    send(session, ui, date);
                }
            }
            "3" => calendar(session, ui),
            _ => {}
        }
    }
}

pub(super) fn entry_action(session: &Session, ui: UiState) -> Div {
    let model = session.model().get();
    let session = session.clone();
    if model.status != Status::Connected {
        div()
    } else if model.wiki_pending {
        button("Wiki 送信を再開", Some("w"), false, move || {
            open(&session, ui)
        })
    } else if ui.filter.get().view == ArchiveView::Inbox {
        button("選択", Some("x"), false, move || {
            toggle_current(&session, ui)
        })
    } else {
        div()
    }
}

pub(super) fn selection_actions(session: &Session, ui: UiState) -> Div {
    let model = session.model().get();
    let count = ui.wiki_selection.get().len();
    let session = session.clone();
    let actions = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child(button("解除", None, false, move || {
            ui.wiki_selection.set(Vec::new())
        }))
        .child(ui_text(format!("{count}件"), 11.5, TEXT_SECONDARY))
        .child(div().flex_1());
    if model.status != Status::Connected {
        actions
    } else if model.wiki_pending {
        actions.child(button("Wiki 送信を再開", Some("w"), true, move || {
            open(&session, ui)
        }))
    } else if model.wiki_granted {
        actions.child(button("Wiki へ", Some("w"), true, move || {
            open(&session, ui)
        }))
    } else {
        actions.child(ui_text("mote connect で再承認", 10.5, TEXT_MUTED))
    }
}

fn button(
    label: impl Into<String>,
    shortcut: Option<&str>,
    accent: bool,
    action: impl Fn() + 'static,
) -> Div {
    let mut button = div()
        .h(32.0_f32)
        .px(10.0_f32)
        .rounded(7.0_f32)
        .bg(rgb(if accent { ACCENT } else { RAISED }))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| action())
        .child(ui_text(label, 11.5, if accent { ON_ACCENT } else { TEXT }));
    if let Some(shortcut) = shortcut {
        button = button.child(keycap(shortcut));
    }
    button
}

pub(super) fn overlay(session: &Session, ui: UiState) -> Div {
    let session = session.clone();
    div()
        .absolute()
        .inset(0.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .bg(Color::from_rgba(0x00000080))
        .on_click(|_| {})
        .child(
            div()
                .w(340.0_f32)
                .p(18.0_f32)
                .rounded(14.0_f32)
                .bg(rgb(PANEL))
                .border(1.0_f32)
                .border_color(rgb(BORDER))
                .flex()
                .flex_col()
                .gap(10.0_f32)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(ui_text("掲載日", 15.0, TEXT))
                        .child(div().flex_1())
                        .child(
                            div()
                                .p(6.0_f32)
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| close(ui))
                                .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                        ),
                )
                .child(dyn_view(move || {
                    if let Some(month) = ui.wiki_month.get() {
                        return calendar_view(&session, ui, month);
                    }
                    let for_today = session.clone();
                    let for_yesterday = session.clone();
                    let for_calendar = session.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(6.0_f32)
                        .child(button("今日", Some("1"), false, move || {
                            send(&for_today, ui, today(&for_today))
                        }))
                        .child(button("昨日", Some("2"), false, move || {
                            if let Some(date) = today(&for_yesterday).previous_day() {
                                send(&for_yesterday, ui, date);
                            }
                        }))
                        .child(button("日付を選ぶ", Some("3"), false, move || {
                            calendar(&for_calendar, ui)
                        }))
                })),
        )
}

fn calendar_view(session: &Session, ui: UiState, month: Date) -> Div {
    let session = session.clone();
    let selected = ui.wiki_date.get();
    let mut days = div().flex().flex_col().gap(3.0_f32);
    let mut headings = div().flex().flex_row().justify_between();
    for weekday in ["月", "火", "水", "木", "金", "土", "日"] {
        headings = headings.child(
            div()
                .w(35.0_f32)
                .flex()
                .justify_center()
                .child(ui_text(weekday, 10.5, TEXT_MUTED)),
        );
    }
    days = days.child(headings);
    let offset = i64::from(month.weekday().number_days_from_monday());
    for week in 0..6 {
        let mut row = div().flex().flex_row().justify_between();
        for weekday in 0..7 {
            let date = month.checked_add(Duration::days(week * 7 + weekday - offset));
            row = row.child(match date.filter(|date| date.month() == month.month()) {
                Some(date) => div()
                    .w(35.0_f32)
                    .h(30.0_f32)
                    .rounded(6.0_f32)
                    .bg(rgb(if selected == Some(date) {
                        ACCENT
                    } else {
                        RAISED
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorIcon::Pointer)
                    .on_click(move |_| ui.wiki_date.set(Some(date)))
                    .child(mono_text(
                        date.day().to_string(),
                        11.5,
                        if selected == Some(date) {
                            ON_ACCENT
                        } else {
                            TEXT
                        },
                    )),
                None => div().w(35.0_f32).h(30.0_f32),
            });
        }
        days = days.child(row);
    }
    div()
        .flex()
        .flex_col()
        .gap(8.0_f32)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(button("‹", None, false, move || {
                    if let Some(prev) = month_step(month, -1) {
                        select_date(ui, prev);
                    }
                }))
                .child(ui_text(
                    format!("{}年{}月", month.year(), month.month() as u8),
                    12.5,
                    TEXT_SECONDARY,
                ))
                .child(button("›", None, false, move || {
                    if let Some(next) = month_step(month, 1) {
                        select_date(ui, next);
                    }
                })),
        )
        .child(days)
        .child(button(
            selected.map_or_else(
                || "送る".into(),
                |date| format!("{}月{}日へ送る", date.month() as u8, date.day()),
            ),
            Some("Enter"),
            true,
            move || {
                if let Some(date) = selected {
                    send(&session, ui, date);
                }
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mote_core::harmion_settings;
    use time::macros::format_description;

    fn utc_micros(value: &str) -> i64 {
        time::PrimitiveDateTime::parse(
            value,
            format_description!("[year]-[month]-[day] [hour]:[minute]"),
        )
        .expect("the test instant")
        .assume_utc()
        .unix_timestamp()
            * 1_000_000
    }

    fn date(value: &str) -> Date {
        Date::parse(value, format_description!("[year]-[month]-[day]")).expect("the test date")
    }

    fn configured(timezone: &str, day_start: &str) -> ResolvedSettings {
        ResolvedSettings {
            timezone: Some(timezone.to_owned()),
            day_start: Some(harmion_settings::parse_day_start(day_start).unwrap()),
            ..ResolvedSettings::default()
        }
    }

    #[test]
    fn today_uses_the_configured_timezone_and_day_start() {
        let tokyo = configured("Asia/Tokyo", "04:00");
        assert_eq!(
            logical_today(&tokyo, utc_micros("2027-01-01 18:30")),
            date("2027-01-01")
        );
        assert_eq!(
            logical_today(&tokyo, utc_micros("2027-01-01 19:00")),
            date("2027-01-02")
        );

        let los_angeles = configured("America/Los_Angeles", "04:00");
        assert_eq!(
            logical_today(&los_angeles, utc_micros("2024-01-02 11:30")),
            date("2024-01-01")
        );
        assert_eq!(
            logical_today(&los_angeles, utc_micros("2024-01-02 12:00")),
            date("2024-01-02")
        );

        let utc = configured("UTC", "04:00");
        assert_eq!(
            logical_today(&utc, utc_micros("2024-01-02 03:30")),
            date("2024-01-01")
        );
        assert_eq!(
            logical_today(&utc, utc_micros("2024-01-02 04:00")),
            date("2024-01-02")
        );
    }

    #[test]
    fn missing_settings_keep_the_device_local_midnight_date() {
        let instant = utc_micros("2027-01-01 18:30");
        assert_eq!(
            logical_today(&ResolvedSettings::default(), instant),
            local_at(instant).date()
        );
    }
}
