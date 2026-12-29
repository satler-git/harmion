//! Split out of folio.rs for the Batch 1-2 mechanical module separation.

use super::*;

pub(super) fn date_overlay(state: &FolioState) -> View {
    let state = state.clone();
    dyn_view(move || {
        if state.palette_open.get()
            || state.chooser.get().is_some()
            || state.info_open.get()
            || state.delete_open.get()
            || state.lightbox.get().is_some()
        {
            return div().into_view();
        }
        date_overlay_view(&state).into_view()
    })
    .into_view()
}

fn date_overlay_view(state: &FolioState) -> Div {
    let click_state = state.clone();
    let label_state = state.clone();
    let bg_state = state.clone();
    let icon_state = state.clone();
    let text_state = state.clone();
    let hovered = signal(false);
    div()
        .absolute()
        .left(20.0_f32)
        .bottom(18.0_f32)
        .h(30.0_f32)
        .px(10.0_f32)
        .rounded(RADIUS_CONTROL)
        .dyn_style(move |style| {
            style.bg(if bg_state.calendar_open.get() {
                SURFACE_RAISED
            } else if hovered.get() {
                SURFACE_HOVER
            } else {
                SURFACE
            })
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .cursor(CursorIcon::Pointer)
        .on_hover(move |inside| hovered.set(inside))
        .on_click(move |_| click_state.toggle_calendar())
        .child(
            icon(icons::CALENDAR_MONTH, 14.0_f32).dyn_style(move |style| {
                style.text_color(if icon_state.calendar_open.get() {
                    ACCENT
                } else {
                    TEXT_FAINT
                })
            }),
        )
        .child(
            text(move || jp_date(label_state.today.get()))
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .dyn_style(move |style| {
                    style.text_color(if text_state.calendar_open.get() {
                        TEXT
                    } else {
                        TEXT_MUTED
                    })
                }),
        )
}

pub(super) fn calendar_view(state: &FolioState) -> View {
    if !state.calendar_open.get() {
        return div().into_view();
    }
    let dismiss = state.clone();
    let key_state = state.clone();
    let overlay = state.calendar_overlay;
    let label_state = state.clone();
    let month_label = text(move || jp_month(label_state.calendar_month.get()))
        .font_family(sans())
        .text_size(TYPE_H3)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TEXT);
    let prev_state = state.clone();
    let prev = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            prev_state.calendar_shift_month(-1);
        })
        .child(icon(icons::CHEVRON_LEFT, 14.0_f32).text_color(TEXT_MUTED));
    let next_state = state.clone();
    let next = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            next_state.calendar_shift_month(1);
        })
        .child(icon(icons::CHEVRON_RIGHT, 14.0_f32).text_color(TEXT_MUTED));
    let today_state = state.clone();
    let today_button = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .bg(SURFACE_RAISED)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("今日に戻る"))
        .on_click(move |event| {
            event.stop_propagation();
            today_state.refresh_today();
            let today = today_state.today.get_untracked();
            today_state.calendar_month.set(first_of_month(today));
            today_state.calendar_selected.set(today);
        })
        .child(icon(icons::LOCATE_FIXED, 15.0_f32).text_color(TEXT_MUTED));
    let month_now = state.calendar_month.get();
    let showing_current_month = month_now == first_of_month(state.today.get());
    let mut header = div()
        .w_full()
        .h(CALENDAR_HEADER_HEIGHT)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(CALENDAR_HEADER_GAP)
                .child(prev)
                .child(
                    month_label
                        .min_w(CALENDAR_MONTH_MIN_WIDTH)
                        .text_align(TextAlign::Center),
                )
                .child(next),
        );
    if !showing_current_month {
        header = header.child(today_button);
    }
    let mut weekdays = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between();
    for label in ["日", "月", "火", "水", "木", "金", "土"] {
        weekdays = weekdays.child(
            div()
                .w(CALENDAR_WEEKDAY_WIDTH)
                .h(CALENDAR_WEEKDAY_HEIGHT)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    text(label)
                        .font_family(sans())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_MUTED),
                ),
        );
    }
    let offset_now = month_now.weekday().number_from_sunday() as i32 - 1;
    let days_now = (shift_month(month_now, 1) - month_now).whole_days() as i32;
    let weeks = ((offset_now + days_now).max(1) as usize)
        .div_ceil(7)
        .clamp(5, 6);
    let grid_state = state.clone();
    let grid = dyn_view(move || {
        let month = grid_state.calendar_month.get();
        let selected = grid_state.calendar_selected.get();
        let today = grid_state.today.get();
        let summaries = grid_state.summaries.get();
        let offset = month.weekday().number_from_sunday() as i32 - 1;
        let days = (shift_month(month, 1) - month).whole_days() as i32;
        let weeks = ((offset + days).max(1) as usize).div_ceil(7).clamp(5, 6);
        let start = add_days(month, -offset).unwrap_or(month);
        let mut grid = div().w_full().flex().flex_col().gap(CALENDAR_WEEK_GAP);
        for week in 0..weeks {
            let mut row = div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between();
            for weekday in 0..7 {
                let Some(date) = add_days(start, (week * 7 + weekday) as i32) else {
                    continue;
                };
                let in_month = date.year() == month.year() && date.month() == month.month();
                let is_today = date == today;
                let is_selected = date == selected;
                let iso = iso_date(date);
                let has_daily = summaries
                    .iter()
                    .any(|summary| summary_daily_priority(summary, &iso) > 0);
                // Option D (design.md §4): today is accent text + SemiBold +
                // a 1px accent outline; selected is a neutral surface-hover
                // fill + text. When today is also selected both axes remain
                // (surface-hover + accent text + SemiBold + outline). The dot
                // is strictly the daily-note indicator, never the today or
                // selected marker.
                let num_color = if is_today {
                    ACCENT
                } else if is_selected {
                    TEXT
                } else if !in_month {
                    TEXT_FAINT
                } else {
                    TEXT_MUTED
                };
                let mark_color = if has_daily {
                    TEXT_FAINT
                } else {
                    Color::TRANSPARENT
                };
                let bg = if is_selected {
                    SURFACE_HOVER
                } else {
                    Color::TRANSPARENT
                };
                let click_state = grid_state.clone();
                let click_date = iso;
                let mut cell = div()
                    .w(CALENDAR_CELL_WIDTH)
                    .h(CALENDAR_CELL_HEIGHT)
                    .rounded(RADIUS_TILE)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(CALENDAR_CELL_GAP)
                    .bg(bg)
                    .cursor(CursorIcon::Pointer);
                if is_today {
                    cell = cell.border(1.0_f32).border_color(ACCENT);
                }
                // Hover only on non-selected days so hovering a selected day
                // does not replace its surface-hover selection with a
                // different background.
                if !is_selected {
                    cell = cell.hover(|style| style.bg(SURFACE_HOVER));
                }
                let cell = cell
                    .on_click(move |event| {
                        event.stop_propagation();
                        click_state.close_calendar();
                        click_state.open_daily_page(&click_date, LinkGesture::Current);
                    })
                    .child({
                        let mut number = text(date.day().to_string())
                            .font_family(sans())
                            .text_size(TYPE_SMALL)
                            .line_height(LineHeight::Relative(LINE_CALENDAR))
                            .text_color(num_color);
                        if is_today {
                            number = number.font_weight(FontWeight::SEMIBOLD);
                        }
                        number
                    })
                    .child(
                        div()
                            .size(CALENDAR_DOT_SIZE)
                            .rounded(RADIUS_DOT)
                            .bg(mark_color),
                    );
                row = row.child(cell);
            }
            grid = grid.child(row);
        }
        grid.into_view()
    });
    let panel_height = CALENDAR_PADDING * 2.0
        + CALENDAR_HEADER_HEIGHT
        + CALENDAR_WEEKDAY_HEIGHT
        + CALENDAR_PANEL_GAP * 2.0
        + weeks as f32 * CALENDAR_CELL_HEIGHT
        + weeks.saturating_sub(1) as f32 * CALENDAR_WEEK_GAP;
    let panel = div()
        .absolute()
        .left(20.0_f32)
        .bottom(62.0_f32)
        .w(CALENDAR_WIDTH)
        .h(panel_height)
        .flex()
        .flex_col()
        .gap(CALENDAR_PANEL_GAP)
        .p(CALENDAR_PADDING)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(weekdays)
        .child(grid);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .bg(SCRIM)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_calendar();
        })
        .on_key_down(move |event| calendar_handle_key(&key_state, event))
        .child(panel)
        .into_view();
    overlay.focus();
    view
}
