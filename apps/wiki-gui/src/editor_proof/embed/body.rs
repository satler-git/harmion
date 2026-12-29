use super::super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) fn embed_body_inline_view(line: &str, titles: &TitleSet) -> View {
    let sans = crate::fonts().0.clone();
    let title_guard = titles.borrow();
    let mut runs: Vec<Run> = Vec::new();
    for piece in inline_spans(line) {
        if matches!(piece.kind, InlineKind::Marker | InlineKind::Hidden) {
            continue;
        }
        let slice = &line[piece.start..piece.end];
        if slice.is_empty() {
            continue;
        }
        let mut style = Style::default();
        match piece.kind {
            InlineKind::Code => {
                style = style
                    .bg(INLINE_CODE_BG)
                    .text_color(INLINE_CODE_TEXT)
                    .text_size(TYPE_INLINE_CODE)
                    .px(1.5_f32);
            }
            InlineKind::Link => {
                let missing = piece
                    .target
                    .as_deref()
                    .is_some_and(|target| link_is_missing(target, &title_guard));
                style = if missing {
                    style.text_color(MISSING_BODY).underline()
                } else {
                    style.text_color(ACCENT)
                };
            }
            InlineKind::WebLink => {
                style = style.text_color(ACCENT);
            }
            _ => {}
        }
        if piece.bold {
            style = style.font_weight(FontWeight::BOLD);
        }
        if piece.italic {
            style = style.italic();
        }
        if piece.strike {
            style.strikethrough = Some(true);
        }
        runs.push(span(slice.to_owned()).shared_style(Rc::new(style)).into());
    }
    if runs.is_empty() {
        return text(line.to_owned())
            .font_family(sans.as_str())
            .text_size(TYPE_EMBED_BODY)
            .line_height(LineHeight::Relative(LINE_EMBED_BODY))
            .text_color(TEXT_MUTED)
            .select_text()
            .into_view();
    }
    rich_text(runs)
        .font_family(sans.as_str())
        .text_size(TYPE_EMBED_BODY)
        .line_height(LineHeight::Relative(LINE_EMBED_BODY))
        .text_color(TEXT_MUTED)
        .select_text()
        .into_view()
}

pub(crate) fn embed_editor_bottom_padding_handler(
    editor: EditorRef,
    height: f32,
) -> impl Fn(&PointerEvent) + 'static {
    move |event| {
        if event.button != Some(PointerButton::Primary) {
            return;
        }
        let bottom = window_scale().px(height);
        if event.local.y < (event.rect.height - bottom) as f32 {
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        event.prevent_drag();
        let end = editor.with(|data| data.text.len()).unwrap_or(0);
        editor.select(end, end);
        editor.focus();
    }
}

pub(crate) fn claim_pointer(_: &PointerEvent) {}

#[allow(clippy::too_many_arguments)]
pub(crate) fn embed_body_view(
    embed: &EmbedRef,
    content: EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    focused: Signal<bool>,
    scroll: Option<NodeRef>,
) -> View {
    let (sans, mono) = crate::fonts();
    let is_snippet = content.kind == "snippet";
    let code = is_snippet || !content.language.trim().is_empty();
    if depth <= 2
        && !content.id.is_empty()
        && !embed_has_fragment(embed)
        && let Some(edit) = resolver.edit(embed, &content.id, depth, &path)
    {
        let EmbedEdit {
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            on_change,
            save_error,
            conflict,
            reload,
            resume,
            on_focus,
        } = edit;
        let error_sans = sans.clone();
        let mut editor_widget = editor_view(
            source,
            editor,
            host,
            cells,
            titles,
            embeds,
            links,
            content.id.as_str(),
            sans.as_str(),
            EditorOptions {
                base_depth: depth + 1,
                path,
                code,
                code_language: is_snippet.then(|| content.language.clone()),
                return_focus: Some(parent_host),
                caret_source_needs_focus: true,
                breakout: None,
                bracket_margin,
                focus: Some(focused),
                direct_focus: None,
                body_size: None,
                body_line_height: None,
                folded: None,
                on_focus,
                scroll,
                find_highlights: None,
                completion: None,
                link_context: None,
            },
        )
        .read_only(false)
        .on_change(move |text| on_change(text));
        if code {
            editor_widget = editor_widget.gutter(Gutter {
                style: Rc::new(
                    Style::default()
                        .font_family(mono.as_str())
                        .text_size(TYPE_CAPTION)
                        .line_height(LineHeight::Relative(LINE_CODE))
                        .text_color(TEXT_FAINT),
                ),
                current: None,
                digits: 1,
                padding: (0.0, 14.0),
            });
        }
        let error_view = dyn_view(move || match save_error.get() {
            Some(message) => text(message)
                .font_family(error_sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER)
                .mt(6.0_f32)
                .into_view(),
            None => div().into_view(),
        });
        let conflict_view = dyn_view(move || match conflict.get() {
            Some(conflict) => embed_conflict_notice(&conflict, reload.clone(), resume.clone()),
            None => div().into_view(),
        });
        let mut frame = div()
            .w_full()
            .bg(CODE_BG)
            .rounded_b(BLOCK_RADIUS)
            .pt(8.0_f32)
            .pb(12.0_f32)
            .on_pointer_down(embed_editor_bottom_padding_handler(editor, 12.0_f32));
        if !is_snippet {
            frame = frame.border_b(1.0_f32).border_color(HAIRLINE_STRONG);
        }
        return breakout_padding(frame, breakout, 16.0_f32, 16.0_f32)
            .child(editor_widget)
            .child(conflict_view)
            .child(error_view)
            .into_view();
    }
    if content.body.trim().is_empty() {
        return div().into_view();
    }
    let body = content.body.clone();
    let document = parse_document(&body).ok();
    let line_layout = code_lines_with_offsets(&body);
    let lines: Vec<String> = line_layout.iter().map(|(_, line)| line.clone()).collect();
    let line_offsets: Vec<usize> = line_layout.iter().map(|(offset, _)| *offset).collect();
    let digits = lines.len().max(1).to_string().len();
    let number_width = (digits as f32 * 7.5_f32).max(12.0_f32);
    let mut block_at: Vec<Option<usize>> = vec![None; lines.len()];
    if let Some(document) = &document {
        for (index, block) in document.blocks.iter().enumerate() {
            let first = block.start_line.saturating_sub(1);
            if first < lines.len() {
                block_at[first] = Some(index);
            }
        }
    }
    let mut frame = div()
        .flex()
        .flex_col()
        .w_full()
        .bg(CODE_BG)
        .rounded_b(BLOCK_RADIUS)
        .pt(8.0_f32)
        .pb(12.0_f32)
        .gap(3.0_f32);
    if !is_snippet {
        frame = frame.border_b(1.0_f32).border_color(HAIRLINE_STRONG);
    }
    let mut column = breakout_padding(frame, breakout, 16.0_f32, 16.0_f32);
    let mut line = 0usize;
    let mut embed_ordinal = 0usize;
    while line < lines.len() {
        if let Some(index) = block_at[line] {
            let block = &document.as_ref().expect("embed requires a document").blocks[index];
            if let BlockKind::Embed(embed) = &block.kind {
                let covered = (block.end_line - block.start_line + 1).min(lines.len() - line);
                let request = embed_ref(embed);
                let source_text = body[block.start..block.end]
                    .trim_end_matches('\n')
                    .to_owned();
                let nested_depth = depth + 1;
                let state = resolver.resolve(&request, nested_depth);
                let occurrence = embed_occurrence(&path, embed_ordinal, &embed_cache_key(&request));
                embed_ordinal += 1;
                let nested = if nested_depth >= 4 {
                    embed_link_view(&request, &state, resolver.clone())
                } else {
                    div()
                        .w_full()
                        .pl(10.0_f32)
                        .border_l(2.0_f32)
                        .border_color(HAIRLINE_STRONG)
                        .child(embed_block_view(
                            &request,
                            &state,
                            nested_depth,
                            &source_text,
                            resolver.clone(),
                            occurrence,
                            parent_host,
                            None,
                            bracket_margin,
                            None,
                            scroll,
                        ))
                        .into_view()
                };
                column = column.child(nested);
                line += covered;
                continue;
            }
        }
        if code {
            let line_view: View = if is_snippet {
                let language = content.language.clone();
                let code_body = body.clone();
                let mono_for_line = mono.clone();
                let line_text = lines[line].clone();
                let line_offset = line_offsets.get(line).copied().unwrap_or(0);
                dyn_view(move || {
                    let colors = syntax::highlight(&language, &code_body);
                    code_line_view(&line_text, line_offset, &colors, &mono_for_line)
                })
                .into_view()
            } else {
                text(lines[line].clone())
                    .font_family(mono.as_str())
                    .text_size(TYPE_DETAIL)
                    .line_height(LineHeight::Relative(LINE_CODE))
                    .text_color(TEXT_MUTED)
                    .select_text()
                    .into_view()
            };
            column = column.child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .gap(14.0_f32)
                    .child(
                        text((line + 1).to_string())
                            .font_family(mono.as_str())
                            .text_size(TYPE_CAPTION)
                            .line_height(LineHeight::Relative(LINE_CODE))
                            .text_color(TEXT_FAINT)
                            .text_align(TextAlign::Right)
                            .w(number_width),
                    )
                    .child(line_view),
            );
        } else {
            column = column.child(
                text(lines[line].clone())
                    .font_family(sans.as_str())
                    .text_size(TYPE_EMBED_BODY)
                    .line_height(LineHeight::Relative(LINE_EMBED))
                    .text_color(TEXT_MUTED)
                    .select_text(),
            );
        }
        line += 1;
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

/// The embed-local revision-conflict notice. It reuses the page notice's copy
/// and the same two explicit actions, without a danger color: the server
/// answered, so this is a conflict, not a failure.
pub(crate) fn embed_conflict_notice(
    conflict: &Conflict,
    reload: Rc<dyn Fn()>,
    resume: Rc<dyn Fn()>,
) -> View {
    let sans = crate::fonts().0.clone();
    let fields = conflict
        .fields
        .iter()
        .map(|field| field.label())
        .collect::<Vec<_>>()
        .join("・");
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(8.0_f32)
        .mt(6.0_f32)
        .px(8.0_f32)
        .py(4.0_f32)
        .rounded(RADIUS_ICON)
        .bg(SURFACE)
        .child(
            text("別の端末で更新されました（解決はノードアプリ）")
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    if !fields.is_empty() {
        row = row.child(
            text(format!("競合: {fields}"))
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    }
    row.child(embed_conflict_action("読み直す", move || reload()))
        .child(embed_conflict_action(
            "この端末の下書きで上書き",
            move || resume(),
        ))
        .into_view()
}

pub(crate) fn embed_conflict_action(label: &str, click: impl Fn() + 'static) -> Div {
    let sans = crate::fonts().0.clone();
    div()
        .h(28.0_f32)
        .px(8.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |_| click())
        .child(
            text(label.to_owned())
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        )
}

/// The depth fallback: a normal link, with a quiet icon showing it came from an embed.
pub(crate) fn embed_link_view(
    embed: &EmbedRef,
    state: &EmbedState,
    resolver: Rc<dyn EmbedResolver>,
) -> View {
    if let EmbedRef::Query { .. } = embed {
        // A query has no single target page to open: at the depth limit it
        // shows a quiet non-clickable state instead of a link.
        let sans = crate::fonts().0.as_str();
        return div()
            .flex()
            .flex_row()
            .items_center()
            .gap(6.0_f32)
            .py(2.0_f32)
            .child(icon(icons::LINK_OFF, 12.0_f32).text_color(TEXT_FAINT))
            .child(
                text("深すぎる")
                    .font_family(sans)
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    if let EmbedRef::Interpreter { provider, args } = embed {
        // An Interpreter has no target page to open, so its depth-4 fallback is
        // plain non-clickable text instead of a link.
        let sans = crate::fonts().0.as_str();
        let args = args.trim();
        let label = if args.is_empty() {
            provider.clone()
        } else {
            format!("{provider}({args})")
        };
        return div()
            .flex()
            .flex_row()
            .items_center()
            .gap(6.0_f32)
            .py(2.0_f32)
            .child(icon(icons::LINK_OFF, 12.0_f32).text_color(TEXT_FAINT))
            .child(
                text(label)
                    .font_family(sans)
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    let sans = crate::fonts().0.as_str();
    let (title, id, kind) = match state {
        EmbedState::Resolved(content) => {
            let title = if content.title.is_empty() {
                embed_fallback_title(embed)
            } else {
                content.title.clone()
            };
            (title, content.id.clone(), content.kind.clone())
        }
        EmbedState::Collection(collection) => {
            (collection.query.clone(), String::new(), "query".to_owned())
        }
        EmbedState::QueryInvalid => (embed_fallback_title(embed), String::new(), String::new()),
        _ => (embed_fallback_title(embed), String::new(), String::new()),
    };
    let open_title = title.clone();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .py(2.0_f32)
        .cursor(if id.is_empty() {
            CursorIcon::Default
        } else {
            CursorIcon::Pointer
        })
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            if !id.is_empty() {
                resolver.open(&id, &open_title, &kind);
            }
        })
        .child(icon(icons::LINK, 12.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(ACCENT)
                .underline(),
        )
        .into_view()
}

/// An unresolved target: one quiet 36px row, without a cap or a warning color.
/// Only the muted unlink icon, the target name and the menu are shown.
pub(crate) fn unresolved_embed_view(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
) -> View {
    quiet_embed_row(embed, source_text, resolver, None, unlink)
}

/// A `!{{ query }}` whose condition cannot be parsed. The source stays
/// editable (put the caret on its line); the row only says why nothing is
/// expanded.
pub(crate) fn query_invalid_view(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
) -> View {
    quiet_embed_row(embed, source_text, resolver, Some("条件が不正です"), unlink)
}

pub(crate) fn quiet_embed_row(
    embed: &EmbedRef,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    message: Option<&str>,
    unlink: Option<EmbedUnlink>,
) -> View {
    let sans = crate::fonts().0.as_str();
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver);
    let title = embed_fallback_title(embed);
    let copy_text = source_text.to_owned();
    let menu_unlink = unlink.clone();
    let popup_menu = menu_handle.clone();
    let popup = div()
        .absolute()
        .right(4.0_f32)
        .top(36.0_f32)
        .z_index(30)
        .child(dyn_view(move || {
            if !popup_menu.is_open() {
                return div().into_view();
            }
            let copy = copy_text.clone();
            let copy_menu = popup_menu.clone();
            let mut items = div()
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL)
                .child(embed_menu_item("参照をコピー", sans, move || {
                    copy_menu.close();
                    set_clipboard(ClipboardKind::Clipboard, copy.clone());
                }));
            if let Some(unlink) = menu_unlink.clone() {
                let unlink_menu = popup_menu.clone();
                items = items.child(embed_menu_item("リンク解除", sans, move || {
                    unlink_menu.close();
                    unlink.run();
                }));
            }
            items.into_view()
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer)
        .child(icon(icons::LINK_OFF, 14.0_f32).text_color(TEXT_FAINT));
    if !title.is_empty() {
        left = left.child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED)
                .max_w(560.0_f32)
                .select_text(),
        );
    }
    if let Some(message) = message {
        left = left.child(
            text(message.to_owned())
                .font_family(sans)
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        );
    }
    let more_menu = menu_handle.clone();
    div()
        .w_full()
        .h(36.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .pl(12.0_f32)
        .pr(8.0_f32)
        .bg(SURFACE)
        .rounded(RADIUS_CONTROL)
        .relative()
        .child(left)
        .child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("メニュー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    more_menu.toggle();
                })
                .child(icon(icons::MORE_HORIZ, 14.0_f32).text_color(TEXT_FAINT)),
        )
        .child(popup)
        .into_view()
}
