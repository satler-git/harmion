use super::*;

/// The Interpreter frame: the same quiet cap and closing line as an embed,
/// with the provider name and kind on the left and rerun/menu on the right.
/// Its body is the provider's `display` text (no markdown formatting is
/// applied in this proof surface).
pub(super) fn interpreter_block_view(
    embed: &EmbedRef,
    state: &EmbedState,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> View {
    let EmbedRef::Interpreter { provider, .. } = embed else {
        return unresolved_embed_view(embed, source_text, resolver, unlink);
    };
    match state {
        EmbedState::Resolved(content) => {
            let has_body = !content.body.trim().is_empty();
            let collapsed = signal(false);
            let fold = has_body.then_some(collapsed);
            let cap = interpreter_cap(
                embed,
                provider,
                source_text,
                resolver.clone(),
                content.partial,
                fold,
                breakout,
                unlink,
            );
            let mut column = div().flex().flex_col().child(cap);
            if has_body {
                let body_content = content.clone();
                column = column.child(dyn_view(move || {
                    if collapsed.get() {
                        div().into_view()
                    } else {
                        interpreter_body_view(&body_content, breakout)
                    }
                }));
            }
            breakout_root(column, breakout).into_view()
        }
        EmbedState::InterpreterUnavailable => {
            interpreter_line_view(embed, provider, icons::LINK_OFF, "未接続", None, resolver)
        }
        EmbedState::InterpreterError { code, message } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            "実行できませんでした",
            Some(interpreter_error_detail(*code, message)),
            resolver,
        ),
        EmbedState::Unresolved => interpreter_unresolved_view(provider),
        EmbedState::Collection(_) | EmbedState::QueryInvalid => {
            unresolved_embed_view(embed, source_text, resolver, unlink)
        }
    }
}

/// Splits a registered provider name into its provider part and kind for the
/// cap (for example `wiki/backlinks` shows `wiki` and `backlinks`, matching
/// the mockup's two labels). A name without `/` shows only itself.
fn interpreter_labels(provider: &str) -> (String, String) {
    match provider.rsplit_once('/') {
        Some((name, kind)) if !name.is_empty() && !kind.is_empty() => {
            (name.to_owned(), kind.to_owned())
        }
        _ => (provider.to_owned(), String::new()),
    }
}

/// The quiet inline error detail: the server's code (when it sent one) and
/// its short message. The full error is already logged to stderr.
fn interpreter_error_detail(code: Option<i64>, message: &str) -> String {
    let message = short_interpreter_error(message);
    match code {
        Some(code) => format!("{code} {message}"),
        None => message,
    }
}

fn short_interpreter_error(message: &str) -> String {
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        return "実行できませんでした".to_owned();
    }
    let mut short: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        short.push('…');
    }
    short
}

fn interpreter_icon_action(
    symbol: &'static icons::Symbol,
    label: &'static str,
    color: Color,
    click: impl Fn() + 'static,
) -> Div {
    div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(icon(symbol, 15.0_f32).text_color(color))
}

#[allow(clippy::too_many_arguments)]
fn interpreter_cap(
    embed: &EmbedRef,
    provider: &str,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    partial: bool,
    collapsed: Option<Signal<bool>>,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> Div {
    let (sans, mono) = super::super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let collapse_menu = menu_handle.clone();
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer);
    if let Some(collapsed) = collapsed {
        left = left.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("折りたたみ"))
                .on_click(move |event| {
                    event.stop_propagation();
                    collapse_menu.close();
                    collapsed.update(|value| *value = !*value);
                })
                .child(dyn_view(move || {
                    let symbol = if collapsed.get() {
                        icons::CHEVRON_RIGHT
                    } else {
                        icons::EXPAND_MORE
                    };
                    icon(symbol, 15.0_f32).text_color(TEXT_FAINT)
                })),
        );
    }
    left = left.child(
        text(title)
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .max_w(480.0_f32)
            .select_text(),
    );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT),
        );
    }
    if partial {
        left = left.child(
            text("一部")
                .font_family(sans.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_MUTED),
        );
    }
    let rerun_embed = embed.clone();
    let rerun_resolver = resolver.clone();
    let rerun_menu = menu_handle.clone();
    let refresh = interpreter_icon_action(icons::REFRESH, "再実行", TEXT_MUTED, move || {
        rerun_menu.close();
        rerun_resolver.rerun(&rerun_embed);
    });
    let more_menu = menu_handle.clone();
    let more = interpreter_icon_action(icons::MORE_HORIZ, "メニュー", TEXT_MUTED, move || {
        more_menu.toggle();
    });
    let copy_text = source_text.to_owned();
    let menu_unlink = unlink.clone();
    let popup_menu = menu_handle.clone();
    let popup = dyn_view(move || {
        if !popup_menu.is_open() {
            return div().absolute().into_view();
        }
        let copy = copy_text.clone();
        let copy_menu = popup_menu.clone();
        let mut items = breakout_popup_right(
            div()
                .absolute()
                .top(38.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL),
            breakout,
        )
        .child(embed_menu_item(
            "参照をコピー",
            sans.as_str(),
            move || {
                copy_menu.close();
                set_clipboard(ClipboardKind::Clipboard, copy.clone());
            },
        ));
        if let Some(unlink) = menu_unlink.clone() {
            let unlink_menu = popup_menu.clone();
            items = items.child(embed_menu_item(
                "リンク解除",
                sans.as_str(),
                move || {
                    unlink_menu.close();
                    unlink.run();
                },
            ));
        }
        items.into_view()
    });
    breakout_padding(
        div()
            .flex()
            .flex_row()
            .w_full()
            .h(36.0_f32)
            .items_center()
            .gap(8.0_f32)
            .bg(SURFACE_RAISED)
            .rounded_t(BLOCK_RADIUS)
            .relative()
            .dyn_style(move |mut style| {
                if collapsed.is_some_and(|signal| signal.get()) {
                    style.radius_bottom_left = Some(BLOCK_RADIUS);
                    style.radius_bottom_right = Some(BLOCK_RADIUS);
                }
                style
            }),
        breakout,
        16.0_f32,
        6.0_f32,
    )
    .child(left)
    .child(div().flex_1())
    .child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(2.0_f32)
            .flex_none()
            .child(refresh)
            .child(more),
    )
    .child(popup)
}

/// One quiet line for an Interpreter error or unavailable provider. Only the
/// rerun icon is offered; no danger color and no menu.
fn interpreter_line_view(
    embed: &EmbedRef,
    provider: &str,
    symbol: &'static icons::Symbol,
    heading: &str,
    detail: Option<String>,
    resolver: Rc<dyn EmbedResolver>,
) -> View {
    let (sans, mono) = super::super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let rerun_embed = embed.clone();
    let refresh = interpreter_icon_action(icons::REFRESH, "再実行", TEXT_FAINT, move || {
        resolver.rerun(&rerun_embed);
    });
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(symbol, 15.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT_MUTED)
                .flex_none(),
        );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .flex_none(),
        );
    }
    left = left.child(
        text(heading.to_owned())
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .flex_none(),
    );
    if let Some(detail) = detail {
        left = left.child(
            text(detail)
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED)
                .max_w(420.0_f32),
        );
    }
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h(40.0_f32)
        .pl(16.0_f32)
        .pr(6.0_f32)
        .py(4.0_f32)
        .items_center()
        .gap(8.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(left)
        .child(refresh)
        .into_view()
}

/// The Interpreter target is not resolved yet (or is beyond the depth limit):
/// a quiet placeholder with no menu and no action.
fn interpreter_unresolved_view(provider: &str) -> View {
    let (sans, mono) = super::super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(icons::LINK_OFF, 15.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT_MUTED)
                .flex_none(),
        );
    if !kind.is_empty() {
        left = left.child(
            text(kind)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .flex_none(),
        );
    }
    left = left.child(
        text("参照不可")
            .font_family(sans.as_str())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .flex_none(),
    );
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h(40.0_f32)
        .pl(16.0_f32)
        .pr(6.0_f32)
        .py(4.0_f32)
        .items_center()
        .gap(8.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(left)
        .into_view()
}

/// The Interpreter display text. `text/markdown` is shown as plain text in
/// this proof surface rather than pulling in the markdown renderer; JSON is
/// monospace; any other media type is prefixed with its type name.
fn interpreter_body_view(content: &EmbedContent, breakout: Option<Signal<f32>>) -> View {
    let (sans, mono) = super::super::fonts();
    let media_type = content.language.trim();
    let is_json = media_type == "application/json";
    let known = matches!(
        media_type,
        "" | "text/markdown" | "text/plain" | "application/json"
    );
    let font = if is_json {
        mono.as_str()
    } else {
        sans.as_str()
    };
    let mut column = breakout_padding(
        div()
            .flex()
            .flex_col()
            .w_full()
            .bg(SURFACE)
            .rounded_b(BLOCK_RADIUS)
            .border_b(1.0_f32)
            .border_color(HAIRLINE_STRONG)
            .pt(10.0_f32)
            .pb(12.0_f32)
            .gap(3.0_f32),
        breakout,
        16.0_f32,
        16.0_f32,
    );
    if !known {
        column = column.child(
            text(media_type.to_owned())
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT),
        );
    }
    for line in content.body.split('\n') {
        let line = line.trim_end_matches('\r');
        let shown = if line.is_empty() { " " } else { line };
        column = column.child(
            text(shown.to_owned())
                .font_family(font)
                .text_size(if is_json { 12.5_f32 } else { 14.0_f32 })
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}
