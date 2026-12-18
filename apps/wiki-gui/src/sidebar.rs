use super::*;

pub(super) fn sidebar(state: &AppState) -> Div {
    let summaries = state.summaries.get();
    let active_tab = state.active_tab();
    let active_id = active_tab
        .as_ref()
        .and_then(|tab| tab.id.as_deref())
        .unwrap_or_default()
        .to_owned();
    let workspace = state.active_workspace();
    let tag_filter = state.tag_filter.get();
    let mode = state.sidebar_mode.get();
    let matches_tag = |summary: &Summary| {
        tag_filter.as_ref().is_none_or(|tag| {
            summary.tags.iter().any(|candidate| candidate == tag)
                || summary.kinds.iter().any(|candidate| candidate == tag)
        })
    };
    let mut pages = summaries
        .iter()
        .filter(|summary| summary.is_page() && matches_tag(summary))
        .collect::<Vec<_>>();
    let snippets = summaries
        .iter()
        .filter(|summary| summary.is_snippet() && matches_tag(summary))
        .collect::<Vec<_>>();
    let tags = summaries
        .iter()
        .flat_map(|summary| summary.tags.iter().cloned())
        .collect::<BTreeSet<_>>();
    let mut recent = workspace
        .as_ref()
        .map(|workspace| workspace.recent.clone())
        .filter(|recent| !recent.is_empty())
        .unwrap_or_else(|| summaries.iter().take(4).cloned().collect());
    recent.sort_by_key(|summary| !summary.is_page());
    if mode == SidebarMode::Recent {
        let ids = recent
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<BTreeSet<_>>();
        pages.retain(|summary| ids.contains(summary.id.as_str()));
    }

    let mut list = div().flex().flex_col().px(10.0_f32).pb(8.0_f32);
    list = list
        .child(side_section("ライブラリ"))
        .child(nav_row(
            icons::DESCRIPTION,
            "すべてのページ",
            Some(summaries.iter().filter(|summary| summary.is_page()).count()),
            mode == SidebarMode::All,
            {
                let state = state.clone();
                move || {
                    state.sidebar_mode.set(SidebarMode::All);
                    state.tag_filter.set(None);
                }
            },
        ))
        .child(nav_row(
            icons::HISTORY,
            "最近",
            Some(recent.len()),
            mode == SidebarMode::Recent,
            {
                let state = state.clone();
                move || {
                    state.sidebar_mode.set(SidebarMode::Recent);
                    state.tag_filter.set(None);
                }
            },
        ))
        .child(side_section("タグ"));

    if tags.is_empty() {
        list = list.child(
            ui_text(
                "タグ付きページはまだありません。",
                10.5,
                theme().text_disabled,
            )
            .py(3.0_f32),
        );
    } else {
        let mut tag_row = div().pb(3.0_f32).flex().flex_row().flex_wrap().gap(4.0_f32);
        for tag in tags.iter().take(6) {
            let active = tag_filter.as_deref() == Some(tag.as_str());
            tag_row = tag_row.child(
                div()
                    .px(7.0_f32)
                    .py(3.0_f32)
                    .rounded(5.0_f32)
                    .bg(if active {
                        theme().accent_muted
                    } else {
                        theme().surface_muted
                    })
                    .border(1.0_f32)
                    .border_color(if active {
                        theme().accent
                    } else {
                        theme().border
                    })
                    .hover(|style| style.bg(theme().hover))
                    .cursor(CursorIcon::Pointer)
                    .on_click({
                        let state = state.clone();
                        let tag = tag.clone();
                        move |_| {
                            let next = if state.tag_filter.get_untracked().as_deref()
                                == Some(tag.as_str())
                            {
                                None
                            } else {
                                Some(tag.clone())
                            };
                            state.tag_filter.set(next);
                        }
                    })
                    .child(ui_text(
                        format!("#{tag}"),
                        10.0,
                        if active {
                            theme().accent_text
                        } else {
                            theme().text_muted
                        },
                    )),
            );
        }
        list = list.child(tag_row);
    }

    list = list.child(side_section(if mode == SidebarMode::Recent {
        "最近のページ"
    } else {
        "ページ"
    }));
    if pages.is_empty() {
        list = list.child(ui_text(
            "該当するページはありません。",
            10.5,
            theme().text_disabled,
        ));
    }
    for summary in &pages {
        let is_active = summary.id == active_id;
        list = list.child(page_row(state, summary, is_active));
    }

    if !snippets.is_empty() {
        list = list.child(side_section("スニペット"));
        for summary in &snippets {
            list = list.child(snippet_row(state, summary));
        }
    }

    div()
        .w(264.0_f32)
        .h_full()
        .min_h(0.0_f32)
        .bg(theme().surface)
        .border_r(1.0_f32)
        .border_color(theme().border)
        .flex()
        .flex_col()
        .child(
            div()
                .px(10.0_f32)
                .pt(10.0_f32)
                .pb(8.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(2.0_f32)
                        .child(
                            ui_text("Wiki", 15.0, theme().text).font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(ui_text(
                            format!(
                                "{} ページ · {} スニペット",
                                summaries.iter().filter(|summary| summary.is_page()).count(),
                                summaries
                                    .iter()
                                    .filter(|summary| summary.is_snippet())
                                    .count()
                            ),
                            10.0,
                            theme().text_disabled,
                        )),
                )
                .child({
                    let open = state.clone();
                    let button = div()
                        .w(28.0_f32)
                        .h(28.0_f32)
                        .rounded(7.0_f32)
                        .bg(theme().surface_muted)
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|style| style.bg(theme().hover))
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| open.new_page())
                        .child(icon(icons::NOTE_ADD, 18.0).text_color(theme().accent));
                    tooltip(button, "新規ページ Ctrl+N")
                }),
        )
        .child(
            div()
                .flex_1()
                .min_h(0.0_f32)
                .overflow_y_scroll()
                .child(list),
        )
}

pub(super) fn side_section(label: &str) -> Div {
    div()
        .mt(18.0_f32)
        .mb(5.0_f32)
        .px(2.0_f32)
        .child(section_label(label))
}

pub(super) fn copy_wiki_link(state: &AppState, summary: &Summary) {
    set_clipboard(ClipboardKind::Clipboard, format!("wiki://{}", summary.id));
    notify(
        state,
        format!("リンクをコピー · {}", truncate_chars(&summary.title, 24)),
    );
}

pub(super) fn summary_menu_entries(state: &AppState, summary: &Summary) -> Vec<MenuEntry> {
    let open = state.clone();
    let open_summary = summary.clone();
    let copy = state.clone();
    let copy_summary = summary.clone();
    let rename = state.clone();
    let rename_summary = summary.clone();
    let tags = state.clone();
    let tags_summary = summary.clone();
    let remove = state.clone();
    let remove_summary = summary.clone();
    vec![
        menu_item("開く")
            .on_click(move || open.open_summary(&open_summary))
            .into(),
        menu_item("リンクをコピー")
            .on_click(move || copy_wiki_link(&copy, &copy_summary))
            .into(),
        menu_separator(),
        menu_item("名前を変更…")
            .on_click(move || {
                rename.open_summary(&rename_summary);
                rename.open_palette(PaletteMode::Rename);
            })
            .into(),
        menu_item("タグを編集…")
            .on_click(move || {
                tags.open_summary(&tags_summary);
                tags.open_palette(PaletteMode::Tags);
            })
            .into(),
        menu_separator(),
        menu_item("削除を確認…")
            .on_click(move || {
                remove.open_summary(&remove_summary);
                remove.inspector.set(Inspector::Info);
                remove.inspector_visible.set(true);
                remove.delete_armed.set(true);
            })
            .into(),
    ]
}

pub(super) fn tab_menu_entries(state: &AppState, index: usize, tab: &Tab) -> Vec<MenuEntry> {
    let close = state.clone();
    let others = state.clone();
    let right = state.clone();
    let copy = state.clone();
    let mut entries = vec![
        menu_item("閉じる")
            .shortcut("Ctrl+W")
            .on_click(move || close.close_tab(index))
            .into(),
        menu_item("他のタブを閉じる")
            .on_click(move || others.close_other_tabs(index))
            .into(),
        menu_item("右側のタブを閉じる")
            .on_click(move || right.close_tabs_to_right(index))
            .into(),
        menu_separator(),
    ];
    if let Some(id) = tab.id.clone() {
        let title = tab.title.clone();
        entries.push(
            menu_item("リンクをコピー")
                .on_click(move || {
                    set_clipboard(ClipboardKind::Clipboard, format!("wiki://{id}"));
                    notify(&copy, format!("リンクをコピー · {title}"));
                })
                .into(),
        );
    }
    entries
}

pub(super) fn link_menu_entries(state: &AppState, summary: &Summary) -> Vec<MenuEntry> {
    let open = state.clone();
    let open_summary = summary.clone();
    let copy = state.clone();
    let copy_summary = summary.clone();
    vec![
        menu_item("開く")
            .on_click(move || open.open_summary(&open_summary))
            .into(),
        menu_item("リンクをコピー")
            .on_click(move || copy_wiki_link(&copy, &copy_summary))
            .into(),
    ]
}

pub(super) fn article_menu_entries(state: &AppState, workspace: &Workspace) -> Vec<MenuEntry> {
    let copy = state.clone();
    let copy_page = workspace.page.clone();
    let links = state.clone();
    let edit = state.clone();
    let reload = state.clone();
    vec![
        menu_item("ページのリンクをコピー")
            .on_click(move || {
                set_clipboard(ClipboardKind::Clipboard, format!("wiki://{}", copy_page.id));
                notify(&copy, "ページのリンクをコピー");
            })
            .into(),
        menu_item("ページ情報を表示")
            .shortcut("Ctrl+I")
            .on_click(move || {
                links.inspector.set(Inspector::Links);
                links.inspector_visible.set(true);
            })
            .into(),
        menu_separator(),
        menu_item("Neovide で編集")
            .shortcut("Ctrl+E")
            .on_click(move || edit.open_editor())
            .into(),
        menu_item("再読み込み")
            .shortcut("Ctrl+R")
            .on_click(move || reload.refresh())
            .into(),
    ]
}
