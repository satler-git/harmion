use super::*;

pub(super) fn inspector_column(state: &AppState) -> Option<Div> {
    if !state.inspector_visible.get() {
        return None;
    }
    let mode = state.inspector.get();
    let close_state = state.clone();
    let mut column = div()
        .w(360.0_f32)
        .h_full()
        .min_h(0.0_f32)
        .px(20.0_f32)
        .py(18.0_f32)
        .bg(theme().surface)
        .border_l(1.0_f32)
        .border_color(theme().border)
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(6.0_f32)
                .child(
                    div()
                        .flex_1()
                        .p(2.0_f32)
                        .rounded(7.0_f32)
                        .bg(theme().surface_muted)
                        .flex()
                        .flex_row()
                        .gap(2.0_f32)
                        .child(segment_button(
                            state,
                            icons::LINK,
                            "リンク",
                            "Ctrl+1",
                            Inspector::Links,
                            mode,
                        ))
                        .child(segment_button(
                            state,
                            icons::INFO,
                            "ページ情報",
                            "Ctrl+2",
                            Inspector::Info,
                            mode,
                        )),
                )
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
                        .on_click(move |_| close_state.inspector_visible.set(false))
                        .child(icon(icons::CLOSE, 16.0).text_color(theme().text_disabled)),
                ),
        )
        .child(div().h(18.0_f32));

    let content = match mode {
        Inspector::Links => inspector_links(state),
        Inspector::Info => inspector_info(state),
    };
    column = column.child(content);
    Some(column)
}

pub(super) fn segment_button(
    state: &AppState,
    symbol: &'static anti_webui_symbols_outlined::Symbol,
    label: &str,
    shortcut: &str,
    value: Inspector,
    current: Inspector,
) -> Div {
    let active = value == current;
    let button = div()
        .flex_1()
        .h(28.0_f32)
        .rounded(6.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .gap(4.0_f32)
        .bg(if active {
            theme().pressed
        } else {
            Color::TRANSPARENT
        })
        .hover(|style| style.bg(theme().pressed))
        .cursor(CursorIcon::Pointer)
        .on_click({
            let state = state.clone();
            move |_| state.inspector.set(value)
        })
        .child(icon(symbol, 14.0).text_color(if active {
            theme().text
        } else {
            theme().text_muted
        }))
        .child(ui_text(
            label,
            11.0,
            if active {
                theme().text
            } else {
                theme().text_muted
            },
        ));
    tooltip(button, format!("{label} {shortcut}"))
}

pub(super) fn inspector_links(state: &AppState) -> Div {
    let workspace = state.active_workspace();
    let Some(workspace) = workspace else {
        return div().child(section_label("リンク")).child(
            ui_text(
                "ページを開くとリンクが表示されます。",
                11.5,
                theme().text_disabled,
            )
            .mt(8.0_f32),
        );
    };
    let two_hop = &workspace.links.two_hop;
    let total = two_hop.len();
    let groups = ordered_groups(&workspace);
    let mut preview = Vec::new();
    let mut seen_vias = BTreeSet::new();
    for (via, items) in &groups {
        if !seen_vias.insert(via.id.clone()) {
            continue;
        }
        if let Some(first) = items.first() {
            preview.push(first.clone());
        }
        if preview.len() == 3 {
            break;
        }
    }
    if preview.len() < 3 {
        for hop in two_hop {
            if preview
                .iter()
                .any(|existing| existing.target.id == hop.target.id)
            {
                continue;
            }
            preview.push(hop.clone());
            if preview.len() == 3 {
                break;
            }
        }
    }
    let shown = preview.len();
    let selected = state.next_selected.get().min(shown.saturating_sub(1));
    let mut content = div().flex().flex_col().child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(4.0_f32)
            .child(section_label("次に読む"))
            .child(ui_text(
                format!("{shown} / {total}"),
                10.0,
                theme().text_disabled,
            )),
    );

    if shown == 0 {
        content = content.child(
            ui_text(
                "2-hop のリンクはまだありません。",
                11.5,
                theme().text_disabled,
            )
            .mt(8.0_f32),
        );
    } else {
        let mut suggestions = div().mt(8.0_f32).flex().flex_col().gap(3.0_f32);
        for (index, hop) in preview.iter().enumerate() {
            suggestions = suggestions.child(suggestion(state, hop, index == selected, index));
        }
        content = content.child(suggestions);
    }

    content = content
        .child(
            div()
                .mt(4.0_f32)
                .flex()
                .items_center()
                .gap(6.0_f32)
                .hover(|style| style.bg(theme().surface_muted))
                .cursor(CursorIcon::Pointer)
                .on_click({
                    let state = state.clone();
                    move |_| state.shelf_pinned.set(true)
                })
                .child(ui_text("2-hop をすべて見る", 11.0, theme().accent_text))
                .child(kbd("Ctrl+Alt+L")),
        )
        .child(
            div()
                .mt(7.0_f32)
                .flex()
                .justify_between()
                .child(ui_text("↑ ↓ 選択", 9.0, theme().text_disabled))
                .child(ui_text("Enter 開く", 9.0, theme().text_disabled)),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(4.0_f32)
                .child(section_label("関連スニペット"))
                .child(ui_text(
                    workspace.related.len().to_string(),
                    10.0,
                    theme().text_disabled,
                )),
        );

    let mut related = div().mt(4.0_f32).flex().flex_col();
    for summary in workspace.related.iter().take(6) {
        related = related.child(link_row(state, summary, None));
    }
    if workspace.related.is_empty() {
        related = related.child(ui_text(
            "関連スニペットはありません。",
            11.0,
            theme().text_disabled,
        ));
    }
    content = content.child(related).child(divider()).child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(4.0_f32)
            .child(section_label("リンク"))
            .child(ui_text(
                (workspace.links.outgoing.len() + workspace.links.backlinks.len()).to_string(),
                10.0,
                theme().text_disabled,
            )),
    );

    let mut groups = div().mt(4.0_f32).flex().flex_col();
    groups = groups.child(div().mt(6.0_f32).mb(2.0_f32).child(ui_text(
        format!("発リンク {}", workspace.links.outgoing.len()),
        10.0,
        theme().text_disabled,
    )));
    for summary in workspace.links.outgoing.iter().take(8) {
        groups = groups.child(link_row(state, summary, Some(icons::CALL_MADE)));
    }
    if workspace.links.outgoing.is_empty() {
        groups = groups.child(ui_text(
            "発リンクはありません。",
            11.0,
            theme().text_disabled,
        ));
    }
    groups = groups.child(div().mt(8.0_f32).mb(2.0_f32).child(ui_text(
        format!("バックリンク {}", workspace.links.backlinks.len()),
        10.0,
        theme().text_disabled,
    )));
    for summary in workspace.links.backlinks.iter().take(8) {
        groups = groups.child(link_row(state, summary, Some(icons::LINK)));
    }
    if workspace.links.backlinks.is_empty() {
        groups = groups.child(ui_text(
            "バックリンクはありません。",
            11.0,
            theme().text_disabled,
        ));
    }
    content.child(groups)
}

pub(super) fn suggestion(state: &AppState, hop: &TwoHop, selected: bool, index: usize) -> Div {
    let mut row = div()
        .rounded(6.0_f32)
        .px(12.0_f32)
        .py(10.0_f32)
        .flex()
        .flex_col()
        .hover(|style| style.bg(theme().surface_muted))
        .cursor(CursorIcon::Pointer)
        .on_click({
            let state = state.clone();
            let target = hop.target.clone();
            move |_| {
                state.next_selected.set(index);
                state.open_summary(&target);
            }
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(5.0_f32)
                .child(ui_text(
                    format!("{} から", hop.via.title),
                    9.5,
                    theme().text_muted,
                ))
                .child(chip("2-hop", theme().text_disabled)),
        )
        .child(
            ui_text(&hop.target.title, 12.5, theme().text)
                .mt(3.0_f32)
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            ui_text(
                truncate_chars(&hop.target.excerpt, 64),
                10.5,
                theme().text_muted,
            )
            .mt(3.0_f32)
            .line_height(LineHeight::Relative(1.45_f32)),
        )
        .child(ui_text(next_reason(hop), 9.5, theme().text_disabled).mt(4.0_f32));
    if selected {
        row = row.bg(theme().surface_muted);
    }
    row
}

pub(super) fn next_reason(hop: &TwoHop) -> String {
    if hop.target.refs > 0 {
        format!("{} リンク", hop.target.refs)
    } else if !hop.reason.is_empty() && hop.reason != hop.target.excerpt {
        truncate_chars(&hop.reason, 72)
    } else {
        format!("共通タグ: {}", hop.target.kind_label())
    }
}

/// Group two-hop links by the page they were reached through. The outgoing order
/// is the reading order of the host page, so it decides the group order too.
pub(super) fn ordered_groups(workspace: &Workspace) -> Vec<(Summary, Vec<TwoHop>)> {
    let mut groups: Vec<(Summary, Vec<TwoHop>)> = Vec::new();
    for hop in &workspace.links.two_hop {
        if let Some((_, items)) = groups.iter_mut().find(|(via, _)| via.id == hop.via.id) {
            items.push(hop.clone());
        } else {
            groups.push((hop.via.clone(), vec![hop.clone()]));
        }
    }
    let mut ordered = Vec::new();
    for via in &workspace.links.outgoing {
        if let Some(position) = groups
            .iter()
            .position(|(candidate, _)| candidate.id == via.id)
        {
            ordered.push(groups.remove(position));
        }
    }
    ordered.extend(groups);
    ordered
}

pub(super) fn link_row(
    state: &AppState,
    summary: &Summary,
    arrow: Option<&'static anti_webui_symbols_outlined::Symbol>,
) -> Div {
    let click_state = state.clone();
    let summary = summary.clone();
    let click_summary = summary.clone();
    let updated = summary.updated_label.clone();
    let mut row = div()
        .py(4.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .border_b(1.0_f32)
        .border_color(rgb(0x2f2f31))
        .hover(|style| style.bg(theme().surface_muted))
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| click_state.open_summary(&click_summary))
        .child(ui_text(truncate_chars(&summary.title, 30), 11.5, theme().text_muted).flex_1());
    row = match arrow {
        Some(arrow) => row.child(icon(arrow, 15.0).text_color(theme().text_disabled)),
        None => row.child(ui_text(updated, 9.5, theme().text_disabled)),
    };
    context_menu(row, link_menu_entries(state, &summary))
}

pub(super) fn inspector_info(state: &AppState) -> Div {
    let workspace = state.active_workspace();
    let editor = state.editor.get();
    let source = state.source.get();
    let Some(workspace) = workspace else {
        return div().child(section_label("基本情報")).child(
            ui_text(
                "ページを開くと情報が表示されます。",
                11.5,
                theme().text_disabled,
            )
            .mt(8.0_f32),
        );
    };
    let info = &workspace.info;
    let tags = if info.tags.trim().is_empty() {
        workspace.page.tags.join(", ")
    } else {
        info.tags.clone()
    };
    let editor_status = if let Some(error) = &editor.error {
        format!("エラー: {error}")
    } else if editor.attached {
        format!("{} を編集中", workspace.page.title)
    } else {
        "未接続（Ctrl+E で起動）".to_owned()
    };

    let mut content = div()
        .flex()
        .flex_col()
        .child(section_label("基本情報"))
        .child(info_row("作成", &short_date(&info.created)))
        .child(info_row("更新", &info.updated))
        .child(info_row("語数", &info.word_count.to_string()))
        .child(info_row(
            "タグ",
            if tags.is_empty() { "なし" } else { &tags },
        ))
        .child(info_row(
            "種類",
            if workspace.page.content_type.is_empty() {
                "page"
            } else {
                &workspace.page.content_type
            },
        ));
    if !workspace.page.aliases.is_empty() {
        let aliases = workspace.page.aliases.join(", ");
        content = content.child(info_row("エイリアス", &aliases));
    }
    content = content
        .child(divider())
        .child(section_label("連携"))
        .child(
            div()
                .mt(6.0_f32)
                .flex()
                .items_center()
                .gap(7.0_f32)
                .child(dot(if state.providers.get().is_empty() {
                    theme().text_disabled
                } else {
                    theme().success
                }))
                .child(ui_text(
                    if state.providers.get().is_empty() {
                        "Interpreter は未登録"
                    } else {
                        "Interpreter を検出"
                    },
                    12.0,
                    theme().text_muted,
                )),
        )
        .child(
            ui_text(
                if state.providers.get().is_empty() {
                    "接続すると使えます。".to_owned()
                } else {
                    state.providers.get().join(" · ")
                },
                10.5,
                theme().text_disabled,
            )
            .mt(6.0_f32)
            .line_height(LineHeight::Relative(1.55_f32)),
        )
        .child(divider())
        .child(section_label("エディタ"))
        .child(info_row("Neovide", &editor_status))
        .child(
            ui_text(
                if let Some(warning) = &editor.warning {
                    format!("Ctrl+E で開きます。注意: {warning}")
                } else {
                    "Ctrl+E で現在のページを Neovide で開きます。".to_owned()
                },
                10.5,
                theme().text_disabled,
            )
            .mt(6.0_f32)
            .line_height(LineHeight::Relative(1.55_f32)),
        )
        .child(divider())
        .child(section_label("状態"))
        .child(
            div()
                .mt(6.0_f32)
                .flex()
                .items_center()
                .gap(7.0_f32)
                .child(
                    icon(
                        if source != Source::Server {
                            icons::CLOUD_OFF
                        } else {
                            icons::CHECK_CIRCLE
                        },
                        14.0,
                    )
                    .text_color(if source != Source::Server {
                        rgb(0xe0af68)
                    } else {
                        theme().success
                    }),
                )
                .child(ui_text(
                    if source != Source::Server {
                        source_label(source)
                    } else {
                        "閲覧ビュー · 保存は Neovim"
                    },
                    12.0,
                    theme().text_muted,
                )),
        )
        .child(
            ui_text(
                if source != Source::Server {
                    "ローカルサーバーに接続できません。"
                } else {
                    "競合情報はまだありません。"
                },
                10.5,
                theme().text_disabled,
            )
            .mt(4.0_f32)
            .line_height(LineHeight::Relative(1.45_f32)),
        )
        .child(if source != Source::Server {
            let retry = state.clone();
            icon_text_button(icons::REFRESH, "再試行", 10.5, theme().accent_text)
                .mt(6.0_f32)
                .on_click(move |_| retry.refresh())
        } else {
            div()
        });
    if let Some(error) = &editor.error {
        content = content.child(
            ui_text(error, 10.5, rgb(0xff453a))
                .mt(8.0_f32)
                .line_height(LineHeight::Relative(1.45_f32)),
        );
    }
    if let Some(workspace) = state.active_workspace() {
        let id = workspace.page.id.clone();
        let rev = workspace.page.rev;
        let armed = state.delete_armed.get();
        content = content.child(divider()).child(
            div()
                .flex()
                .flex_row()
                .gap(6.0_f32)
                .child(
                    div()
                        .flex_1()
                        .h(28.0_f32)
                        .rounded(5.0_f32)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme().surface_muted)
                        .hover(|style| style.bg(theme().hover))
                        .on_click({
                            let state = state.clone();
                            move |_| state.open_palette(PaletteMode::Rename)
                        })
                        .child(ui_text("名前", 11.5, theme().text_muted)),
                )
                .child(
                    div()
                        .flex_1()
                        .h(28.0_f32)
                        .rounded(5.0_f32)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme().surface_muted)
                        .hover(|style| style.bg(theme().hover))
                        .on_click({
                            let state = state.clone();
                            move |_| state.open_palette(PaletteMode::Tags)
                        })
                        .child(ui_text("タグ", 11.5, theme().text_muted)),
                ),
        );
        content = content.child(divider());
        if armed {
            let confirm = state.clone();
            let cancel = state.clone();
            content = content
                .child(ui_text("削除しますか？元に戻せません。", 11.0, rgb(0xff8f8a)).mb(8.0_f32))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(6.0_f32)
                        .child(
                            div()
                                .flex_1()
                                .h(28.0_f32)
                                .rounded(5.0_f32)
                                .bg(rgb(0x5a1d1d))
                                .border(1.0_f32)
                                .border_color(rgb(0xff453a))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|style| style.bg(rgb(0x7a2424)))
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| {
                                    confirm.delete_content(&id, rev);
                                    confirm.delete_armed.set(false);
                                })
                                .child(ui_text("削除", 11.5, rgb(0xffb4b4))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(28.0_f32)
                                .rounded(5.0_f32)
                                .bg(theme().surface_muted)
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|style| style.bg(theme().hover))
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| cancel.delete_armed.set(false))
                                .child(ui_text("キャンセル", 11.5, theme().text_muted)),
                        ),
                );
        } else {
            let arm = state.clone();
            content = content.child(
                icon_text_button(icons::DELETE, "削除", 11.5, rgb(0xe5484d))
                    .on_click(move |_| arm.delete_armed.set(true)),
            );
        }
    }
    content
}

pub(super) fn info_row(label: &str, value: &str) -> Div {
    div()
        .py(5.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(ui_text(label, 12.0, theme().text_muted))
        .child(ui_text(value, 12.0, theme().text))
}
