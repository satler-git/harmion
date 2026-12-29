use super::super::*;

/// A resolved page embed in Variant 1 revised form: no background, no
/// per-depth indent, and a left `[` bracket for every expanded level. Snippets,
/// query embeds, Interpreter, unresolved embeds and depth 4+ links keep their
/// existing presentation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn page_embed_block_view(
    embed: &EmbedRef,
    content: &EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    let collapsed = signal(false);
    let menu = signal(false);
    let focused = signal(false);
    let direct_focus = signal(false);
    let read_only = depth >= 3 || embed_has_fragment(embed);
    let cap = page_embed_cap(
        content,
        collapsed,
        menu,
        resolver.clone(),
        unlink,
        read_only,
    );
    let body_embed = embed.clone();
    let body_content = content.clone();
    let body_resolver = resolver.clone();
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            page_embed_body_view(
                &body_embed,
                body_content.clone(),
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                bracket_margin,
                focused,
                direct_focus,
                scroll,
            )
        }
    });
    let bracket = div()
        .absolute()
        .top(0.0_f32)
        .bottom(0.0_f32)
        .w(EMBED_BRACKET_RETURN)
        .border_l(EMBED_BRACKET_WIDTH)
        .border_t(EMBED_BRACKET_WIDTH)
        .border_b(EMBED_BRACKET_WIDTH)
        .border_color(EMBED_BRACKET)
        .pointer_events_none()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            let offset = if narrow && depth == 1 {
                0.0
            } else {
                -(EMBED_BRACKET_GUTTER - EMBED_BRACKET_PITCH * depth.saturating_sub(1) as f32)
            };
            style.inset_left = Some(Length::Px(offset));
            style.display = Some(if collapsed.get() {
                Display::None
            } else {
                Display::Flex
            });
            style.border_color = Some(if direct_focus.get() {
                EMBED_BRACKET_FOCUS
            } else {
                EMBED_BRACKET
            });
            style
        });
    let wrapper = div()
        .w_full()
        .flex()
        .flex_col()
        .relative()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            if narrow && depth == 1 {
                style.padding_left = Some(EMBED_BRACKET_GUTTER);
            }
            style
        });
    wrapper.child(bracket).child(cap).child(body).into_view()
}

/// A resolved `!{{ query }}` collection in the same flat Variant 1 layout as
/// a page embed: no background, a left `[` bracket per depth, and one read-only
/// page preview per match in Content ID order. The query line itself stays
/// editable from the source when the caret enters it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collection_block_view(
    _embed: &EmbedRef,
    collection: &CollectionContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    let collapsed = signal(false);
    let menu = signal(false);
    let query_title = if collection.query.trim().is_empty() {
        "条件".to_owned()
    } else {
        collection.query.clone()
    };
    let cap_content = EmbedContent {
        title: query_title,
        kind: "query".to_owned(),
        ..EmbedContent::default()
    };
    let read_only = depth >= 3;
    let cap = page_embed_cap(
        &cap_content,
        collapsed,
        menu,
        resolver.clone(),
        unlink,
        read_only,
    );
    let body_collection = collection.clone();
    let body_resolver = resolver;
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            collection_body_view(
                &body_collection,
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                bracket_margin,
                scroll,
            )
        }
    });
    let bracket = div()
        .absolute()
        .top(0.0_f32)
        .bottom(0.0_f32)
        .w(EMBED_BRACKET_RETURN)
        .border_l(EMBED_BRACKET_WIDTH)
        .border_t(EMBED_BRACKET_WIDTH)
        .border_b(EMBED_BRACKET_WIDTH)
        .border_color(EMBED_BRACKET)
        .pointer_events_none()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            let offset = if narrow && depth == 1 {
                0.0
            } else {
                -(EMBED_BRACKET_GUTTER - EMBED_BRACKET_PITCH * depth.saturating_sub(1) as f32)
            };
            style.inset_left = Some(Length::Px(offset));
            style.display = Some(if collapsed.get() {
                Display::None
            } else {
                Display::Flex
            });
            style
        });
    let wrapper = div()
        .w_full()
        .flex()
        .flex_col()
        .relative()
        .dyn_style(move |mut style| {
            let narrow = bracket_margin
                .map(|signal| signal.get() < EMBED_BRACKET_GUTTER)
                .unwrap_or(true);
            if narrow && depth == 1 {
                style.padding_left = Some(EMBED_BRACKET_GUTTER);
            }
            style
        });
    wrapper.child(bracket).child(cap).child(body).into_view()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collection_body_view(
    collection: &CollectionContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    scroll: Option<NodeRef>,
) -> View {
    let sans = crate::fonts().0.clone();
    let mut column = div()
        .flex()
        .flex_col()
        .w_full()
        .pt(EMBED_BODY_PAD_TOP)
        .pb(EMBED_BODY_PAD_BOTTOM)
        .gap(EMBED_BODY_LINE_GAP);
    if collection.items.is_empty() {
        column = column.child(
            text("該当なし")
                .font_family(sans.as_str())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        );
    }
    let item_depth = depth + 1;
    for (index, item) in collection.items.iter().enumerate() {
        if item.unreadable {
            column = column.child(collection_unreadable_view(item, sans.as_str()));
            continue;
        }
        let item_path = format!("{path}/item-{index}:{}", item.id);
        let content = EmbedContent {
            id: item.id.clone(),
            title: item.title.clone(),
            kind: item.kind.clone(),
            body: item.body.clone(),
            ..EmbedContent::default()
        };
        let item_embed = EmbedRef::Page(LinkTarget {
            raw: item.id.clone(),
            id: Some(item.id.clone()),
            title: Some(item.title.clone()),
            fragment: None,
            label: None,
        });
        let item_resolver: Rc<dyn EmbedResolver> = Rc::new(SeenResolver {
            inner: resolver.clone(),
            seen: BTreeSet::from([item.id.clone()]),
        });
        if item_depth >= 4 {
            column = column.child(embed_link_view(
                &item_embed,
                &EmbedState::Resolved(content),
                item_resolver,
            ));
        } else {
            column = column.child(page_embed_block_view(
                &item_embed,
                &content,
                item_depth,
                item_resolver,
                item_path,
                parent_host,
                bracket_margin,
                None,
                scroll,
            ));
        }
    }
    if collection.hidden > 0 {
        column = column.child(
            text(format!("他 {} 件", collection.hidden))
                .font_family(sans.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        );
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}

pub(crate) fn collection_unreadable_view(item: &CollectionItem, sans: &str) -> View {
    let title = if item.title.is_empty() {
        item.id.clone()
    } else {
        item.title.clone()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .py(2.0_f32)
        .child(icon(icons::LINK_OFF, 14.0_f32).text_color(TEXT_FAINT))
        .child(
            text(title)
                .font_family(sans)
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED)
                .max_w(360.0_f32),
        )
        .child(
            text("読み込めません")
                .font_family(sans)
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_FAINT),
        )
        .into_view()
}

pub(crate) fn page_embed_cap_left(
    title: &str,
    sans: &str,
    read_only: bool,
    collapsed: Signal<bool>,
    menu_handle: MenuHandle,
) -> Div {
    let toggle_menu = menu_handle;
    let toggle = div()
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
            toggle_menu.close();
            collapsed.update(|value| *value = !*value);
        })
        .child(dyn_view(move || {
            let symbol = if collapsed.get() {
                icons::CHEVRON_RIGHT
            } else {
                icons::EXPAND_MORE
            };
            let color = if read_only || collapsed.get() {
                TEXT_FAINT
            } else {
                TEXT_MUTED
            };
            icon(symbol, 15.0_f32).text_color(color)
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(EMBED_TITLE_GAP)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer)
        .child(toggle);
    if !title.is_empty() {
        left = left.child(
            text(title.to_owned())
                .font_family(sans)
                .text_size(TYPE_EMBED_TITLE)
                .line_height(LineHeight::Relative(LINE_TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if read_only { TEXT_MUTED } else { TEXT })
                .max_w(480.0_f32)
                .select_text(),
        );
    }
    left
}

pub(crate) fn page_embed_cap(
    content: &EmbedContent,
    collapsed: Signal<bool>,
    menu: Signal<bool>,
    resolver: Rc<dyn EmbedResolver>,
    unlink: Option<EmbedUnlink>,
    read_only: bool,
) -> Div {
    let sans = crate::fonts().0.clone();
    let title = content.title.clone();
    let id = content.id.clone();
    let kind = content.kind.clone();
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let left = page_embed_cap_left(
        title.as_str(),
        sans.as_str(),
        read_only,
        collapsed,
        menu_handle.clone(),
    );
    let mut actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .flex_none();
    if !id.is_empty() {
        let open_resolver = resolver.clone();
        let open_menu = menu_handle.clone();
        let open_id = id.clone();
        let open_title = title.clone();
        let open_kind = kind.clone();
        actions = actions.child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.label("ページで開く"))
                .on_click(move |event| {
                    event.stop_propagation();
                    open_menu.close();
                    open_resolver.open(&open_id, &open_title, &open_kind);
                })
                .child(icon(icons::OPEN_IN_NEW, 15.0_f32).text_color(TEXT_MUTED)),
        );
    }
    if !read_only {
        let menu_toggle = menu_handle.clone();
        actions = actions.child(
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
                    menu_toggle.toggle();
                })
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(TEXT_MUTED)),
        );
    }
    let popup = {
        let menu_resolver = resolver.clone();
        let menu_handle = menu_handle.clone();
        let menu_id = id.clone();
        let menu_title = title.clone();
        let menu_kind = kind.clone();
        let menu_sans = sans.clone();
        let menu_unlink = unlink.clone();
        dyn_view(move || {
            if read_only || !menu_handle.is_open() {
                return div().absolute().into_view();
            }
            let mut items = div()
                .absolute()
                .top(38.0_f32)
                .right(6.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL);
            if !menu_id.is_empty() {
                let open_resolver = menu_resolver.clone();
                let open_menu = menu_handle.clone();
                let open_id = menu_id.clone();
                let open_title = menu_title.clone();
                let open_kind = menu_kind.clone();
                items = items.child(embed_menu_item(
                    "ページで開く",
                    &menu_sans,
                    move || {
                        open_menu.close();
                        open_resolver.open(&open_id, &open_title, &open_kind);
                    },
                ));
            }
            if let Some(unlink) = menu_unlink.clone() {
                let unlink_menu = menu_handle.clone();
                items = items.child(embed_menu_item("リンク解除", &menu_sans, move || {
                    unlink_menu.close();
                    unlink.run();
                }));
            }
            items.into_view()
        })
    };
    let height = if read_only {
        EMBED_CAP_HEIGHT_READ_ONLY
    } else {
        EMBED_CAP_HEIGHT
    };
    div()
        .w_full()
        .h(height)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(6.0_f32)
        .relative()
        .child(left)
        .child(div().flex_1())
        .child(actions)
        .child(popup)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn page_embed_body_view(
    embed: &EmbedRef,
    content: EmbedContent,
    depth: usize,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    bracket_margin: Option<Signal<f32>>,
    focused: Signal<bool>,
    direct_focus: Signal<bool>,
    scroll: Option<NodeRef>,
) -> View {
    let sans = crate::fonts().0.clone();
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
        let editor_widget = editor_view(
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
                code: false,
                code_language: None,
                return_focus: Some(parent_host),
                caret_source_needs_focus: true,
                breakout: None,
                focus: Some(focused),
                direct_focus: Some(direct_focus),
                bracket_margin,
                body_size: Some(TYPE_EMBED_BODY),
                body_line_height: Some(LINE_EMBED_BODY),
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
        return div()
            .w_full()
            .flex()
            .flex_col()
            .pt(EMBED_BODY_PAD_TOP)
            .pb(EMBED_BODY_PAD_BOTTOM)
            .on_pointer_down(embed_editor_bottom_padding_handler(
                editor,
                EMBED_BODY_PAD_BOTTOM,
            ))
            .child(editor_widget)
            .child(conflict_view)
            .child(error_view)
            .into_view();
    }
    if content.body.trim().is_empty() {
        return div().into_view();
    }
    let body = content.body.clone();
    let titles = resolver.titles();
    let document = parse_document(&body).ok();
    let lines: Vec<String> = body.lines().map(str::to_owned).collect();
    let mut block_at: Vec<Option<usize>> = vec![None; lines.len()];
    if let Some(document) = &document {
        for (index, block) in document.blocks.iter().enumerate() {
            let first = block.start_line.saturating_sub(1);
            if first < lines.len() {
                block_at[first] = Some(index);
            }
        }
    }
    let mut column = div()
        .flex()
        .flex_col()
        .w_full()
        .pt(EMBED_BODY_PAD_TOP)
        .pb(EMBED_BODY_PAD_BOTTOM)
        .gap(EMBED_BODY_LINE_GAP);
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
                    embed_block_view(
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
                    )
                };
                column = column.child(nested);
                line += covered;
                continue;
            }
        }
        column = column.child(embed_body_inline_view(&lines[line], &titles));
        line += 1;
    }
    column
        .focusable()
        .on_pointer_down(claim_pointer)
        .into_view()
}
