use super::*;
use crate::source::InterpreterDisplay;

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
            let has_body = !content.body.trim().is_empty()
                || !content.displays.is_empty()
                || !content.data_text.trim().is_empty();
            let collapsed = signal(false);
            let fold = has_body.then_some(collapsed);
            let cap = interpreter_cap(
                embed,
                provider,
                source_text,
                resolver.clone(),
                content.partial,
                content.watermark.as_deref(),
                fold,
                breakout,
                unlink,
            );
            let mut column = div().flex().flex_col().child(cap);
            if has_body {
                let body_content = content.clone();
                let titles = resolver.titles();
                column = column.child(dyn_view(move || {
                    if collapsed.get() {
                        div().into_view()
                    } else {
                        interpreter_body_view(&body_content, &titles, breakout)
                    }
                }));
            }
            breakout_root(column, breakout).into_view()
        }
        EmbedState::InterpreterUnavailable => {
            interpreter_line_view(embed, provider, icons::LINK_OFF, "未接続", None, resolver)
        }
        EmbedState::InterpreterMismatch { .. } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            "定義が更新されました",
            Some("再実行してください".to_owned()),
            resolver,
        ),
        EmbedState::InterpreterCancelled => interpreter_line_view(
            embed,
            provider,
            icons::CLOSE,
            "キャンセルしました",
            None,
            resolver,
        ),
        EmbedState::InterpreterRunning { invocation_id } => {
            interpreter_running_view(embed, provider, invocation_id, resolver)
        }
        EmbedState::InterpreterError {
            code,
            contract_code,
            message,
        } => interpreter_line_view(
            embed,
            provider,
            icons::WARNING,
            interpreter_error_heading(*code, contract_code),
            Some(interpreter_error_detail(*code, contract_code, message)),
            resolver,
        ),
        EmbedState::Unresolved => interpreter_unresolved_view(provider),
        EmbedState::Collection(_) | EmbedState::QueryInvalid => {
            unresolved_embed_view(embed, source_text, resolver, unlink)
        }
    }
}

/// Splits a registered provider name into its provider part and kind for the
/// cap (for example `wiki/links` shows `wiki` and `links`, matching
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
fn interpreter_error_heading(code: Option<i64>, contract_code: &str) -> &'static str {
    match contract_code {
        "interpreter_mismatch" => "定義が更新されました",
        "interpreter_buffer_exhausted" => "応答を処理できません",
        "interpreter_invalid_response" => "応答を解釈できません",
        "interpreter_capacity" => "混雑しています",
        "interpreter_timeout" => "時間切れ",
        "interpreter_input_too_large" => "入力が大きすぎます",
        "interpreter_unavailable" => "未接続",
        "invalid_input" => "引数が不正です",
        "forbidden" => "権限がありません",
        "not_found" => "見つかりません",
        _ => match code {
            Some(403) => "権限がありません",
            Some(404) => "見つかりません",
            Some(413) => "入力が大きすぎます",
            Some(429) => "混雑しています",
            Some(503) => "未接続",
            Some(504) => "時間切れ",
            _ => "実行できませんでした",
        },
    }
}

fn interpreter_error_detail(code: Option<i64>, contract_code: &str, message: &str) -> String {
    let message = short_interpreter_error(message);
    let label = if !contract_code.is_empty() && contract_code != "interpreter_error" {
        Some(contract_code.to_owned())
    } else {
        code.map(|code| code.to_string())
    };
    match label {
        Some(label) => format!("{label} {message}"),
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
    watermark: Option<&str>,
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
    if let Some(watermark) = watermark.filter(|watermark| !watermark.is_empty()) {
        let shown: String = watermark.chars().take(120).collect();
        left = left.child(
            text(shown)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(TEXT_FAINT)
                .max_w(240.0_f32)
                .select_text(),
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

/// The quiet row shown while an Interpreter call is still running. The cancel
/// control sends `interpreter-cancel` from another connection; the result then
/// arrives as a normal cancellation state.
fn interpreter_running_view(
    _embed: &EmbedRef,
    provider: &str,
    invocation_id: &str,
    resolver: Rc<dyn EmbedResolver>,
) -> View {
    let (sans, mono) = super::super::fonts();
    let (title, kind) = interpreter_labels(provider);
    let cancel_id = invocation_id.to_owned();
    let cancel = interpreter_icon_action(icons::CLOSE, "キャンセル", TEXT_FAINT, move || {
        resolver.cancel(&cancel_id);
    });
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .flex_1()
        .child(icon(icons::SCHEDULE, 15.0_f32).text_color(TEXT_FAINT))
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
        text("実行中")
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
        .child(cancel)
        .into_view()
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

/// Above this line count, interpreter prose is drawn as one block text node
/// instead of one child widget per line.
pub(super) const MAX_INTERPRETER_RENDERED_LINES: usize = 200;

fn interpreter_line_count(body: &str) -> usize {
    body.split('\n').count()
}

fn push_interpreter_plain_text(mut column: Div, body: &str, font: &str, size: f32) -> Div {
    if interpreter_line_count(body) > MAX_INTERPRETER_RENDERED_LINES {
        return column.child(
            text(body.to_owned())
                .font_family(font)
                .text_size(size)
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
    }
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        let shown = if line.is_empty() { " " } else { line };
        column = column.child(
            text(shown.to_owned())
                .font_family(font)
                .text_size(size)
                .line_height(LineHeight::Relative(LINE_EMBED))
                .text_color(TEXT_MUTED)
                .select_text(),
        );
    }
    column
}

fn push_interpreter_markdown(mut column: Div, body: &str, titles: &TitleSet) -> Div {
    if interpreter_line_count(body) > MAX_INTERPRETER_RENDERED_LINES {
        let (sans, _) = super::super::fonts();
        return push_interpreter_plain_text(column, body, sans.as_str(), 14.0_f32);
    }
    let (sans, _) = super::super::fonts();
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            column = column.child(div().h(6.0_f32));
        } else if let Some(heading) = markdown_heading(line) {
            column = column.child(
                text(heading.to_owned())
                    .font_family(sans.as_str())
                    .text_size(TYPE_SMALL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT_MUTED)
                    .select_text(),
            );
        } else {
            column = column.child(embed_body_inline_view(line, titles));
        }
    }
    column
}

/// The text of an ATX Markdown heading line (`## Title`), if the line is one.
fn markdown_heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some(rest.trim_end())
}

/// Render the Interpreter result in `displays[]` order. `text/plain` stays
/// monospace, `text/markdown` uses the safe inline preview renderer, raster
/// images become inline pictures with their `alt` label, and anything invalid
/// falls back to a quiet row. An empty `displays` falls back to the pretty
/// `data` JSON (or the legacy `body` + `language` pair).
fn interpreter_body_view(
    content: &EmbedContent,
    titles: &TitleSet,
    breakout: Option<Signal<f32>>,
) -> View {
    let (sans, mono) = super::super::fonts();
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
    if content.displays.is_empty() && !content.body.is_empty() {
        let media_type = content.language.trim();
        match media_type {
            "text/markdown" => {
                column = push_interpreter_markdown(column, &content.body, titles);
            }
            "" | "text/plain" | "application/json" => {
                column =
                    push_interpreter_plain_text(column, &content.body, mono.as_str(), 12.5_f32);
            }
            other => {
                column = column.child(
                    text(other.to_owned())
                        .font_family(mono.as_str())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_FAINT),
                );
                column =
                    push_interpreter_plain_text(column, &content.body, sans.as_str(), 14.0_f32);
            }
        }
    } else if content.displays.is_empty() {
        let data = if content.data_text.trim().is_empty() {
            "null".to_owned()
        } else {
            content.data_text.clone()
        };
        column = push_interpreter_plain_text(column, &data, mono.as_str(), 12.5_f32);
    } else {
        for display in &content.displays {
            match display {
                InterpreterDisplay::Text { media_type, text } => {
                    if media_type == "text/markdown" {
                        column = push_interpreter_markdown(column, text, titles);
                    } else {
                        column = push_interpreter_plain_text(column, text, mono.as_str(), 12.5_f32);
                    }
                }
                InterpreterDisplay::Image { bytes, alt, .. } => {
                    let max_height = inline_image_max_height().min(360.0_f32);
                    let label = alt
                        .clone()
                        .filter(|alt| !alt.trim().is_empty())
                        .unwrap_or_else(|| "画像".to_owned());
                    column = column.child(
                        img(ImageSource::Bytes(bytes.clone()))
                            .max_w(Length::Percent(100.0))
                            .max_h(max_height)
                            .object_fit(ObjectFit::Contain)
                            .access(move |access| access.label(label.clone())),
                    );
                }
                InterpreterDisplay::Fallback {
                    media_type,
                    text: body,
                } => {
                    if !media_type.is_empty() {
                        column = column.child(
                            text(media_type.clone())
                                .font_family(mono.as_str())
                                .text_size(TYPE_LABEL)
                                .text_color(TEXT_FAINT),
                        );
                    }
                    column = push_interpreter_plain_text(column, body, sans.as_str(), 14.0_f32);
                }
            }
        }
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}
