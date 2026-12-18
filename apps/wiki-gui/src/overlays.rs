use super::*;

/// A short confirmation for actions that otherwise have no visible result, such as copying a
/// wiki link from a context menu.
pub(super) fn notify(state: &AppState, message: impl Into<String>) {
    let message = message.into();
    state.toast.set(Some(message.clone()));
    let toast = state.toast;
    set_timeout(Duration::from_millis(1900), move || {
        if toast.get_untracked().as_deref() == Some(message.as_str()) {
            toast.set(None);
        }
    });
}

pub(super) fn toast_view(state: &AppState) -> Show {
    let state = state.clone();
    show(
        move || state.toast.get().is_some(),
        move || {
            let message = state.toast.get().unwrap_or_default();
            div()
                .absolute()
                .left(0.0_f32)
                .right(0.0_f32)
                .bottom(80.0_f32)
                .z_index(60)
                .flex()
                .justify_center()
                .pointer_events_none()
                .child(
                    div()
                        .px(12.0_f32)
                        .h(32.0_f32)
                        .rounded(8.0_f32)
                        .bg(theme().overlay)
                        .border(1.0_f32)
                        .border_color(theme().border_strong)
                        .shadow_lg()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(7.0_f32)
                        .child(icon(icons::CHECK_CIRCLE, 15.0).text_color(theme().success))
                        .child(ui_text(message, 11.5, theme().text)),
                )
        },
    )
}

pub(super) fn shortcut_row(label: &str, keys: &str) -> Div {
    div()
        .h(27.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(18.0_f32)
        .border_b(1.0_f32)
        .border_color(rgba(0xffffff08))
        .child(ui_text(label, 12.0, theme().text_muted))
        .child(kbd(keys))
}

pub(super) fn shortcut_group(title: &str, rows: &[(&str, &str)]) -> Div {
    let mut group = div()
        .flex()
        .flex_col()
        .child(div().mb(6.0_f32).child(section_label(title)));
    for (label, keys) in rows {
        group = group.child(shortcut_row(label, keys));
    }
    group
}

pub(super) fn shortcuts_overlay(state: &AppState) -> Show {
    let state = state.clone();
    show(
        move || state.shortcuts.get(),
        move || {
            let close = state.clone();
            div()
                .absolute()
                .left(0.0_f32)
                .right(0.0_f32)
                .top(0.0_f32)
                .bottom(0.0_f32)
                .z_index(45)
                .bg(rgba(0x000000a6))
                .flex()
                .items_center()
                .justify_center()
                .on_click(move |_| close.shortcuts.set(false))
                .child(
                    div()
                        .w(620.0_f32)
                        .p(22.0_f32)
                        .rounded(16.0_f32)
                        .bg(theme().overlay)
                        .border(1.0_f32)
                        .border_color(theme().border_strong)
                        .shadow_lg()
                        .on_click(|event| event.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(9.0_f32)
                                .child(icon(icons::KEYBOARD, 20.0).text_color(theme().accent_text))
                                .child(
                                    ui_text("キーボードショートカット", 17.0, theme().text)
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .w(28.0_f32)
                                        .h(28.0_f32)
                                        .rounded(7.0_f32)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|style| style.bg(theme().surface_muted))
                                        .cursor(CursorIcon::Pointer)
                                        .on_click({
                                            let state = state.clone();
                                            move |_| state.shortcuts.set(false)
                                        })
                                        .child(
                                            icon(icons::CLOSE, 16.0)
                                                .text_color(theme().text_disabled),
                                        ),
                                ),
                        )
                        .child(div().h(18.0_f32))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(32.0_f32)
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(14.0_f32)
                                        .child(shortcut_group(
                                            "移動",
                                            &[
                                                ("検索", "Ctrl+K"),
                                                ("クイックオープン", "Ctrl+P"),
                                                ("戻る", "Ctrl+["),
                                                ("進む", "Ctrl+]"),
                                            ],
                                        ))
                                        .child(shortcut_group(
                                            "ページ",
                                            &[
                                                ("新規ページ", "Ctrl+N"),
                                                ("次のタブ", "Ctrl+Tab"),
                                                ("前のタブ", "Ctrl+Shift+Tab"),
                                                ("タブを閉じる", "Ctrl+W"),
                                                ("再読み込み", "Ctrl+R"),
                                            ],
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(14.0_f32)
                                        .child(shortcut_group(
                                            "表示",
                                            &[
                                                ("情報パネル", "Ctrl+I"),
                                                ("サイドバー", "Ctrl+\\"),
                                                ("リンク", "Ctrl+1"),
                                                ("情報タブ", "Ctrl+2"),
                                                ("目次", "Ctrl+3"),
                                                ("2-hop リンク", "Ctrl+Alt+L"),
                                            ],
                                        ))
                                        .child(shortcut_group(
                                            "編集",
                                            &[("Neovide で編集", "Ctrl+E")],
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .mt(18.0_f32)
                                .pt(12.0_f32)
                                .border_t(1.0_f32)
                                .border_color(theme().border)
                                .flex()
                                .justify_between()
                                .child(ui_text(
                                    "入力中は一部のショートカットを無効にします。",
                                    10.0,
                                    theme().text_disabled,
                                ))
                                .child(ui_text("? / Esc で閉じる", 10.0, theme().text_disabled)),
                        ),
                )
        },
    )
}

pub(super) fn status_bar(state: &AppState) -> Div {
    let editor = state.editor.get();
    let source = state.source.get();
    let error = editor.error.clone();
    let source_label = match source {
        Source::Server => "ローカルサーバー接続中",
        Source::Offline => "オフラインキャッシュ",
        Source::Fallback => "内蔵サンプル",
        Source::Empty => "未接続",
    };
    let open = state.clone();
    let editor_status = div()
        .h(22.0_f32)
        .px(7.0_f32)
        .rounded(5.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .hover(|style| style.bg(theme().surface_muted))
        .cursor(CursorIcon::Pointer)
        .on_click(move |_| open.open_editor())
        .access(|access| access.label("Neovide で編集 Ctrl+E"))
        .child(icon(icons::EDIT, 13.0).text_color(if editor.attached {
            theme().success
        } else {
            theme().text_disabled
        }))
        .child(ui_text(
            if editor.attached {
                "Neovide 接続済み"
            } else {
                "Neovide 未接続"
            },
            10.0,
            if editor.attached {
                theme().success_text
            } else {
                theme().text_disabled
            },
        ))
        .child(kbd("Ctrl+E"));
    div()
        .h(28.0_f32)
        .px(16.0_f32)
        .z_index(25)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(theme().page)
        .border_t(1.0_f32)
        .border_color(theme().border)
        .child(
            div()
                .flex_1()
                .min_w(0.0_f32)
                .flex()
                .flex_row()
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
                .child(ui_text(source_label, 10.0, theme().text_muted))
                .child(if let Some(error) = error {
                    ui_text(
                        format!("· {}", truncate_chars(&error, 52)),
                        10.0,
                        rgb(0xff6b62),
                    )
                } else {
                    ui_text("", 10.0, theme().text_disabled)
                }),
        )
        .child(tooltip(editor_status, "Neovide で編集 Ctrl+E"))
}
