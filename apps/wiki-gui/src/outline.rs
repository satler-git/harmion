use super::*;

/// The outline rows, shared by the margin rail and the standalone panel.
pub(super) fn outline_key_items(state: &AppState) -> Vec<OutlineItem> {
    let outline = state
        .active_workspace()
        .map(|workspace| workspace.outline)
        .unwrap_or_default();
    let mut items = outline
        .iter()
        .filter(|item| item.level >= 2)
        .cloned()
        .collect::<Vec<_>>();
    if items.is_empty() {
        items = outline;
    }
    items
}

pub(super) fn outline_nav(state: &AppState) -> (Div, bool) {
    let outline = state
        .active_workspace()
        .map(|workspace| workspace.outline)
        .unwrap_or_default();
    let mut items = outline
        .iter()
        .filter(|item| item.level >= 2)
        .collect::<Vec<_>>();
    if items.is_empty() {
        items = outline.iter().collect();
    }
    let mut nav = div().flex().flex_col().gap(1.0_f32);
    let active_outline = state.outline_active.get();
    let keyboard_focus = state.outline_keyboard.get() || state.outline_open.get();
    for (index, item) in items.iter().enumerate() {
        let active = index == active_outline;
        let row = div()
            .py(5.0_f32)
            .pl(9.0_f32 + (item.level.saturating_sub(2) as f32) * 8.0)
            .pr(6.0_f32)
            .border_l(2.0_f32)
            .border_color(if active {
                theme().accent
            } else {
                Color::TRANSPARENT
            })
            .rounded(4.0_f32)
            .bg(if active && keyboard_focus {
                theme().accent_muted
            } else {
                Color::TRANSPARENT
            })
            .hover(|style| style.bg(theme().surface_muted))
            .cursor(CursorIcon::Pointer)
            .on_click({
                let state = state.clone();
                let line = item.line;
                move |_| {
                    state.outline_active.set(index);
                    state.scroll_to_outline(index, line);
                    state.outline_open.set(false);
                }
            })
            .child(ui_text(
                truncate_chars(&item.title, 26),
                if item.level >= 3 { 11.5 } else { 12.0 },
                if active {
                    theme().text
                } else {
                    theme().text_muted
                },
            ));
        nav = nav.child(tooltip(row, item.title.clone()));
    }
    if items.is_empty() {
        nav = nav.child(
            ui_text("本文に目次はありません。", 11.0, theme().text_disabled)
                .px(9.0_f32)
                .py(5.0_f32),
        );
    }
    (nav, items.is_empty())
}

pub(super) fn outline_rail_fits(state: &AppState) -> bool {
    let sidebar = if state.sidebar_open.get() { 264.0 } else { 0.0 };
    let inspector = if state.inspector_visible.get() {
        360.0
    } else {
        0.0
    };
    state.viewport.get() - sidebar - inspector >= 900.0
}

pub(super) fn toggle_outline(state: &AppState) {
    if outline_rail_fits(state) {
        state.outline_open.set(false);
        state
            .outline_keyboard
            .update(|focused| *focused = !*focused);
    } else {
        state.outline_keyboard.set(false);
        state.outline_collapsed.set(false);
        state.outline_open.update(|open| *open = !*open);
    }
}

pub(super) fn outline_column(state: &AppState) -> Div {
    let (nav, empty) = outline_nav(state);
    // A borderless rail inside the reading block, not an overlay and not an inspector tab.
    // It only disappears when the block would leave the article too narrow; `Ctrl+3` then
    // opens the standalone outline panel.
    let mut rail = div()
        .w(176.0_f32)
        .flex_shrink(0.0_f32)
        .h_full()
        .px(8.0_f32)
        .pt(54.0_f32)
        .pb(22.0_f32)
        .flex()
        .flex_col()
        .child(
            div()
                .mb(10.0_f32)
                .px(9.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(6.0_f32)
                .child(icon(icons::TOC, 14.0).text_color(theme().text_muted))
                .child(section_label("目次")),
        )
        .child(div().flex_1().min_h(0.0_f32).overflow_y_scroll().child(nav));
    if !outline_rail_fits(state)
        || empty
        || state.outline_open.get()
        || state.outline_collapsed.get()
    {
        rail = rail.hidden();
    }
    rail
}

/// The outline as its own floating surface. It is separate from the inspector so reading
/// structure and page properties never compete for the same segmented control.
pub(super) fn outline_panel(state: &AppState) -> Show {
    let state = state.clone();
    show(
        move || state.outline_open.get(),
        move || {
            let close = state.clone();
            let (nav, _) = outline_nav(&state);
            div()
                .absolute()
                .right(16.0_f32)
                .top(56.0_f32)
                .bottom(28.0_f32)
                .w(280.0_f32)
                .z_index(30)
                .rounded(12.0_f32)
                .bg(theme().overlay)
                .border(1.0_f32)
                .border_color(theme().border_strong)
                .shadow_lg()
                .px(14.0_f32)
                .py(14.0_f32)
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(7.0_f32)
                        .child(icon(icons::TOC, 15.0).text_color(theme().accent_text))
                        .child(
                            ui_text("目次", 13.0, theme().text).font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .w(26.0_f32)
                                .h(26.0_f32)
                                .rounded(6.0_f32)
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|style| style.bg(theme().surface_muted))
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| close.outline_open.set(false))
                                .child(icon(icons::CLOSE, 15.0).text_color(theme().text_disabled)),
                        ),
                )
                .child(
                    div()
                        .mt(10.0_f32)
                        .flex_1()
                        .min_h(0.0_f32)
                        .overflow_y_scroll()
                        .child(nav),
                )
        },
    )
}
