use super::*;

pub(super) fn page_row(state: &AppState, summary: &Summary, active: bool) -> Div {
    let click_state = state.clone();
    let summary = summary.clone();
    let click_summary = summary.clone();
    let mut row = div()
        .h(29.0_f32)
        .px(9.0_f32)
        .rounded(6.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .hover(|style| style.bg(theme().surface_muted))
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| click_state.open_summary(&click_summary))
        .child(icon(icons::DESCRIPTION, 16.0).text_color(if active {
            theme().accent
        } else {
            theme().text_disabled
        }))
        .child(ui_text(
            truncate_chars(&summary.title, 20),
            13.0,
            theme().text,
        ));
    if active {
        row = row
            .bg(theme().accent_muted)
            .border_l(2.0_f32)
            .border_color(theme().accent)
            .pl(7.0_f32);
    }
    let menu = summary_menu_entries(state, &summary);
    context_menu(tooltip(row, summary.title.clone()), menu)
}

pub(super) fn snippet_row(state: &AppState, summary: &Summary) -> Div {
    let click_state = state.clone();
    let summary = summary.clone();
    let click_summary = summary.clone();
    let title = summary.title.clone();
    let row = div()
        .h(29.0_f32)
        .px(9.0_f32)
        .rounded(6.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .hover(|style| style.bg(theme().surface_muted))
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| click_state.open_summary(&click_summary))
        .child(icon(icons::CODE, 15.0).text_color(theme().text_disabled))
        .child(ui_text(
            truncate_chars(&summary.title, 20),
            13.0,
            theme().text,
        ));
    let menu = summary_menu_entries(state, &summary);
    context_menu(tooltip(row, title), menu)
}

// ---------------------------------------------------------------------------
// Tabs and article column
// ---------------------------------------------------------------------------

pub(super) fn editor_column(state: &AppState) -> Div {
    div()
        .flex_1()
        .min_w(0.0_f32)
        .min_h(0.0_f32)
        .flex()
        .flex_col()
        .bg(theme().page)
        .child(tab_bar(state))
        .child(
            div()
                .flex_1()
                .min_h(0.0_f32)
                .overflow_y_scroll()
                .node_ref(state.article_ref)
                .on_scrolled({
                    let state = state.clone();
                    move |_| {
                        let state = state.clone();
                        request_frame(move |_| sync_active_heading(&state));
                    }
                })
                .child(article_scroll(state)),
        )
}

pub(super) fn tab_bar(state: &AppState) -> Div {
    let tabs = state.tabs.get();
    let active = state.active_index();
    let keyboard_focus = state.tab_focus.get();
    let mut row = div()
        .h(38.0_f32)
        .px(12.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .bg(theme().page)
        .border_b(1.0_f32)
        .border_color(theme().border);
    if tabs.is_empty() {
        row = row
            .child(ui_text("ページがありません", 11.0, theme().text_disabled))
            .child(div().flex_1());
    }
    for (index, tab) in tabs.iter().enumerate() {
        let is_active = index == active;
        let mut tab_view = div()
            .h(28.0_f32)
            .px(10.0_f32)
            .rounded(7.0_f32)
            .border(1.0_f32)
            .border_color(if is_active && keyboard_focus {
                theme().accent
            } else {
                Color::TRANSPARENT
            })
            .flex()
            .flex_row()
            .items_center()
            .gap(7.0_f32)
            .hover(|style| style.bg(theme().surface_muted))
            .cursor(CursorIcon::Pointer)
            .on_click({
                let state = state.clone();
                move |_| state.switch_tab(index)
            })
            .child(
                icon(
                    if tab.kind == "snippet" {
                        icons::CODE
                    } else {
                        icons::DESCRIPTION
                    },
                    14.0,
                )
                .text_color(if is_active {
                    theme().accent_text
                } else {
                    theme().text_disabled
                }),
            )
            .child(ui_text(
                truncate_chars(&tab.title, 22),
                12.0,
                if is_active {
                    theme().text
                } else {
                    theme().text_muted
                },
            ))
            .child(
                div()
                    .w(17.0_f32)
                    .h(17.0_f32)
                    .rounded(4.0_f32)
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(theme().pressed))
                    .cursor(CursorIcon::Pointer)
                    .on_click({
                        let state = state.clone();
                        move |event| {
                            event.stop_propagation();
                            state.close_tab(index);
                        }
                    })
                    .child(icon(icons::CLOSE, 14.0).text_color(theme().text_disabled)),
            );
        if is_active {
            tab_view = tab_view.bg(theme().surface_muted);
        }
        row = row.child(context_menu(tab_view, tab_menu_entries(state, index, tab)));
    }
    row.child({
        let open = state.clone();
        let button = div()
            .w(28.0_f32)
            .h(28.0_f32)
            .ml(2.0_f32)
            .rounded(7.0_f32)
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(theme().surface_muted))
            .cursor(CursorIcon::Pointer)
            .on_click(move |_| open.open_palette(PaletteMode::QuickOpen))
            .child(icon(icons::MANAGE_SEARCH, 17.0).text_color(theme().text_disabled));
        tooltip(button, "クイックオープン Ctrl+P")
    })
}

pub(super) fn article_scroll(state: &AppState) -> Div {
    let tab = state.active_tab();
    let index = state.active_index();
    let show_empty = state.summaries.get().is_empty()
        && tab.as_ref().and_then(|tab| tab.id.as_deref()).is_none();
    let (body, menu) = if show_empty {
        (empty_state(state), None)
    } else {
        match tab {
            Some(tab) => match tab.workspace.clone() {
                Some(workspace) => {
                    let menu = article_menu_entries(state, &workspace);
                    (article(state, &workspace), Some(menu))
                }
                None => (placeholder(state, index, &tab), None),
            },
            None => (
                div()
                    .p(40.0_f32)
                    .child(ui_text("タブがありません。", 13.0, theme().text_muted)),
                None,
            ),
        }
    };
    let page = div()
        .w_full()
        .max_w(800.0_f32)
        .px(56.0_f32)
        .pt(52.0_f32)
        .pb(96.0_f32)
        .child(body);
    let page = match menu {
        Some(menu) => context_menu(page, menu),
        None => page,
    };
    div().w_full().flex().justify_center().child(page)
}

pub(super) fn empty_state(state: &AppState) -> Div {
    let online = matches!(state.source.get(), Source::Server);
    let create = state.clone();
    let retry = state.clone();
    let mut action = div().mt(18.0_f32).flex().flex_row().gap(8.0_f32);
    if online {
        action = action.child(
            icon_text_button(
                icons::NOTE_ADD,
                "最初のページを作成",
                11.5,
                theme().accent_text,
            )
            .on_click(move |_| create.new_page()),
        );
    } else {
        action = action
            .child(
                icon_text_button(icons::REFRESH, "再試行", 11.5, theme().accent_text)
                    .on_click(move |_| retry.refresh()),
            )
            .child(ui_text(
                "wiki-server を起動してから再試行してください。",
                10.5,
                theme().text_disabled,
            ));
    }
    div()
        .pt(72.0_f32)
        .max_w(520.0_f32)
        .child(ui_text("ノート", 11.0, theme().text_disabled))
        .child(
            ui_text("Wiki へようこそ", 30.0, theme().text)
                .mt(8.0_f32)
                .font_weight(FontWeight::BOLD),
        )
        .child(
            ui_text(
                if online {
                    "ページはまだありません。最初の1枚を作りましょう。"
                } else {
                    "ローカルサーバーに接続できません。表示できるページもまだありません。"
                },
                13.5,
                theme().text_muted,
            )
            .mt(12.0_f32)
            .line_height(LineHeight::Relative(1.7_f32)),
        )
        .child(action)
        .child(
            ui_text(
                if online {
                    "Ctrl+N で新規ページ、Ctrl+K で検索できます。"
                } else {
                    "Ctrl+K で検索できます。接続後に Ctrl+N で新規ページ。"
                },
                10.5,
                theme().text_disabled,
            )
            .mt(14.0_f32),
        )
}

pub(super) fn placeholder(state: &AppState, index: usize, tab: &Tab) -> Div {
    let error = tab
        .error
        .clone()
        .unwrap_or_else(|| "このページはまだ読み込まれていません。".to_owned());
    div()
        .flex()
        .flex_col()
        .child(ui_text("ノート", 11.0, theme().text_disabled))
        .child(
            ui_text(&tab.title, 29.0, theme().text)
                .mt(9.0_f32)
                .font_weight(FontWeight::BOLD),
        )
        .child(
            div()
                .mt(20.0_f32)
                .p(18.0_f32)
                .rounded(8.0_f32)
                .bg(theme().surface_muted)
                .border(1.0_f32)
                .border_color(theme().border)
                .child(ui_text("プレースホルダ", 11.0, theme().accent_text))
                .child(ui_text(error, 12.5, theme().text_muted).mt(6.0_f32))
                .child(
                    div()
                        .mt(12.0_f32)
                        .h(26.0_f32)
                        .px(9.0_f32)
                        .rounded(5.0_f32)
                        .bg(theme().surface)
                        .flex()
                        .items_center()
                        .hover(|style| style.bg(theme().hover))
                        .on_click({
                            let state = state.clone();
                            move |_| {
                                state.tabs.update(|tabs| {
                                    if let Some(tab) = tabs.get_mut(index) {
                                        tab.error = None;
                                    }
                                });
                                state.ensure_workspace(index);
                            }
                        })
                        .child(ui_text("再読み込み", 11.5, theme().text)),
                ),
        )
}

pub(super) fn article(state: &AppState, workspace: &Workspace) -> Div {
    let page = &workspace.page;
    let info = &workspace.info;
    let backlinks_state = state.clone();

    let mut body = div()
        .flex()
        .flex_col()
        .child(
            ui_text(&page.title, 33.0, theme().text)
                .font_family(display())
                .mt(0.0_f32)
                .font_weight(FontWeight::BOLD)
                .letter_spacing(-0.3_f32)
                .line_height(LineHeight::Relative(1.32)),
        )
        .child(
            div()
                .mt(12.0_f32)
                .pb(18.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(8.0_f32)
                .border_b(1.0_f32)
                .border_color(rgba(0xffffff0a))
                .child(ui_text(
                    format!("更新 {}", info.updated),
                    12.0,
                    theme().text_muted,
                ))
                .child(meta_sep())
                .child(ui_text(
                    format!("作成 {}", short_date(&info.created)),
                    12.0,
                    theme().text_muted,
                ))
                .child(meta_sep())
                .child(
                    div()
                        .px(4.0_f32)
                        .rounded(4.0_f32)
                        .hover(|style| style.bg(theme().surface_muted))
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            backlinks_state.inspector.set(Inspector::Links);
                            backlinks_state.inspector_visible.set(true);
                            backlinks_state.outline_open.set(false);
                        })
                        .child(ui_text(
                            format!("{} バックリンク", workspace.links.backlinks.len()),
                            12.0,
                            theme().text_muted,
                        )),
                ),
        );

    state.heading_refs.borrow_mut().clear();
    body = body.child(render_markdown_body(
        state,
        workspace,
        Some(&state.heading_refs),
    ));

    // Backlinks belong at the end of the reading flow, not only behind Ctrl+I. This is the
    // feature that makes a wiki feel connected, so it stays visible by default.
    let backlinks = &workspace.links.backlinks;
    if !backlinks.is_empty() {
        let mut rows = div().mt(8.0_f32).flex().flex_col();
        for summary in backlinks.iter().take(4) {
            let state = state.clone();
            let summary = summary.clone();
            let target = summary.clone();
            let excerpt = if summary.excerpt.is_empty() {
                summary.kind_label()
            } else {
                summary.excerpt.clone()
            };
            rows = rows.child(
                div()
                    .py(9.0_f32)
                    .border_b(1.0_f32)
                    .border_color(rgba(0xffffff0a))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(10.0_f32)
                    .hover(|style| style.bg(theme().surface_muted))
                    .rounded(6.0_f32)
                    .px(6.0_f32)
                    .cursor(CursorIcon::Pointer)
                    .on_click(move |_| state.open_summary(&target))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(3.0_f32)
                            .flex_1()
                            .min_w(0.0_f32)
                            .child(ui_text(
                                truncate_chars(&summary.title, 40),
                                12.5,
                                theme().text,
                            ))
                            .child(ui_text(
                                truncate_chars(&excerpt, 64),
                                10.5,
                                theme().text_disabled,
                            )),
                    )
                    .child(icon(icons::CHEVRON_RIGHT, 16.0).text_color(theme().text_disabled)),
            );
        }
        let mut section = div()
            .mt(46.0_f32)
            .pt(18.0_f32)
            .border_t(1.0_f32)
            .border_color(theme().border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(section_label("このページを参照"))
                    .child(ui_text(
                        format!("{} 件", backlinks.len()),
                        10.0,
                        theme().text_disabled,
                    )),
            )
            .child(rows);
        if backlinks.len() > 4 {
            let state = state.clone();
            section = section.child(
                icon_text_button(
                    icons::LINK,
                    "すべてのリンクを表示",
                    11.0,
                    theme().accent_text,
                )
                .mt(10.0_f32)
                .on_click(move |_| {
                    state.inspector.set(Inspector::Links);
                    state.inspector_visible.set(true);
                }),
            );
        }
        body = body.child(section);
    }

    body
}
