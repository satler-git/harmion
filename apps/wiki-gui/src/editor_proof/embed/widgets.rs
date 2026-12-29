use super::super::*;

/// Whether an embed names a fragment of a page (`![[id#heading]]`). Fragment
/// embeds stay read-only: editing them in place would silently edit the whole
/// page instead of the named section.
pub(crate) fn embed_has_fragment(embed: &EmbedRef) -> bool {
    matches!(embed, EmbedRef::Page(target) if target.fragment.is_some())
}

/// The cache key of an embed, shared by the decorator's resolver and the shell's prefetch.
pub(crate) fn embed_cache_key(embed: &EmbedRef) -> String {
    match embed {
        EmbedRef::Page(target) => match &target.id {
            Some(id) => format!("page:id:{id}"),
            None => format!(
                "page:title:{}",
                target.title.as_deref().unwrap_or(target.raw.as_str())
            ),
        },
        EmbedRef::Fence { spec, body } => match &spec.id {
            Some(id) => format!("snippet:{id}"),
            None => format!("snippet:{}:{:x}", spec.preset, hash_of(body)),
        },
        EmbedRef::Query { text } => format!("query:{text}"),
        EmbedRef::Interpreter { provider, args } => format!("interpreter:{provider}:{args}"),
    }
}

/// Identifies one embed occurrence inside an editor independently of its byte
/// offset: the ordinal among the editor's embed blocks plus the target key.
/// Editing above an embed keeps the occurrence, so its editor handles (focus,
/// selection, undo) survive the redecorate.
pub(crate) fn embed_occurrence(parent: &str, ordinal: usize, key: &str) -> String {
    format!("{parent}/{ordinal}:{key}")
}

/// The state a resolver can answer without a lookup: an authored `!` fence keeps
/// its body in the source. Query and interpreter embeds need evaluation or a
/// provider call, so the shell's prefetch cache resolves them instead.
pub(crate) fn intrinsic_embed_state(embed: &EmbedRef) -> Option<EmbedState> {
    match embed {
        EmbedRef::Fence { spec, body } if spec.id.is_none() => {
            let body = body.trim_end().to_owned();
            if body.trim().is_empty() {
                None
            } else {
                Some(EmbedState::Resolved(EmbedContent {
                    kind: "snippet".to_owned(),
                    language: spec.language.clone(),
                    body,
                    ..EmbedContent::default()
                }))
            }
        }
        _ => None,
    }
}

/// The embed blocks of a body, in source order. The shell's prefetch walks these
/// to find nested embeds without parsing the document itself.
pub(crate) fn embeds_in(body: &str) -> Vec<EmbedRef> {
    let Ok(document) = parse_document(body) else {
        return Vec::new();
    };
    document
        .blocks
        .iter()
        .filter_map(|block| match &block.kind {
            BlockKind::Embed(embed) => Some(embed_ref(embed)),
            _ => None,
        })
        .collect()
}

pub(crate) fn embed_ref(embed: &Embed) -> EmbedRef {
    match embed {
        Embed::Page(target) => EmbedRef::Page(target.clone()),
        Embed::Fence { spec, body, .. } => EmbedRef::Fence {
            spec: spec.clone(),
            body: body.clone(),
        },
        Embed::Query { text, .. } => EmbedRef::Query { text: text.clone() },
        Embed::Interpreter { provider, args } => EmbedRef::Interpreter {
            provider: provider.clone(),
            args: args.clone(),
        },
    }
}

pub(crate) fn embed_fallback_title(embed: &EmbedRef) -> String {
    match embed {
        EmbedRef::Page(target) => target
            .label
            .clone()
            .or_else(|| target.title.clone())
            .unwrap_or_else(|| target.raw.clone()),
        EmbedRef::Fence { spec, .. } => {
            if spec.preset.is_empty() {
                spec.language.clone()
            } else {
                spec.preset.clone()
            }
        }
        EmbedRef::Query { text } => text.clone(),
        EmbedRef::Interpreter { provider, .. } => provider.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn embed_block_widget(
    start: usize,
    embed: EmbedRef,
    state: EmbedState,
    depth: usize,
    source_text: String,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    editor: Option<EditorRef>,
    scroll: Option<NodeRef>,
) -> Widget {
    // An editable target keeps its widget across saves: its body comes from
    // the shared buffer, not from the resolved copy, so rebuilding would only
    // drop the editor's focus and selection. The cap's identity still takes
    // part in the key so a rename or a deletion rebuilds it.
    let editable = matches!(
        &state,
        EmbedState::Resolved(content)
            if !content.id.is_empty() && resolver.is_editable(&embed, &content.id, depth)
    );
    let state_key = match (&state, editable) {
        (EmbedState::Resolved(content), true) => format!(
            "{:?}:{:?}:{:?}:{:?}",
            content.id, content.title, content.kind, content.language
        ),
        (EmbedState::Resolved(content), false) if content.kind == "attachment" => {
            // Never format the original bytes into the widget key.
            let attachment = content.attachment.as_ref();
            format!(
                "attachment:{:?}:{:?}:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}",
                content.id,
                content.title,
                attachment.map_or("", |a| a.hash.as_str()),
                attachment.is_some_and(|a| a.bytes.is_some()),
                attachment.map_or("", |a| a.name.as_str()),
                attachment.map_or("", |a| a.media_type.as_str()),
                attachment.and_then(|a| a.width),
                attachment.and_then(|a| a.height),
                attachment.and_then(|a| a.failure.as_ref()),
            )
        }
        _ => format!("{state:?}"),
    };
    let key = hash_of(&format!("embed {start} {depth} {state_key} {source_text}"));
    let unlink = editor.map(|editor| EmbedUnlink {
        editor,
        start,
        source: source_text.clone(),
        page: matches!(embed, EmbedRef::Page(_)),
    });
    Widget::new(key, move || {
        embed_block_view(
            &embed,
            &state,
            depth,
            &source_text,
            resolver.clone(),
            path.clone(),
            parent_host,
            breakout,
            bracket_margin,
            unlink.clone(),
            scroll,
        )
    })
}

/// The single undoable edit that unlinks an embed block, matching the Android
/// rule: a page embed drops the leading `!` and keeps its link (target, label,
/// fragment and leading indentation stay); every other embed deletes its whole
/// line, including the line's newline. `None` when the block moved or no longer
/// matches the source, so a stale click changes nothing.
pub(crate) fn unlink_embed_range(
    body: &str,
    start: usize,
    source: &str,
    page: bool,
) -> Option<Range<usize>> {
    let end = start.checked_add(source.len())?;
    if end > body.len() || !body.is_char_boundary(start) || !body.is_char_boundary(end) {
        return None;
    }
    if body.get(start..end) != Some(source) {
        return None;
    }
    if page {
        let line_end = body[start..]
            .find('\n')
            .map_or(body.len(), |index| start + index);
        let line = &body[start..line_end];
        let bang = line.find('!')?;
        if !line[..bang].chars().all(|c| c == ' ' || c == '\t') {
            return None;
        }
        if !line[bang..].starts_with("![[") {
            return None;
        }
        Some(start + bang..start + bang + 1)
    } else {
        let (from, to) = embed_removal_range(body, start, source.len())?;
        Some(from..to)
    }
}

/// A captured embed occurrence that can be unlinked from its host editor.
#[derive(Clone)]
pub(crate) struct EmbedUnlink {
    editor: EditorRef,
    start: usize,
    source: String,
    page: bool,
}

impl EmbedUnlink {
    pub(crate) fn run(&self) {
        let Some(body) = self.editor.with(|editor| editor.text.clone()) else {
            return;
        };
        let Some(range) = unlink_embed_range(&body, self.start, &self.source, self.page) else {
            return;
        };
        self.editor.replace(range, "");
    }
}

/// One embed block: the cap, the body preview and the bottom closing line. The
/// cap holds every operation; collapsing leaves the cap alone.
#[allow(clippy::too_many_arguments)]
pub(crate) fn embed_block_view(
    embed: &EmbedRef,
    state: &EmbedState,
    depth: usize,
    source_text: &str,
    resolver: Rc<dyn EmbedResolver>,
    path: String,
    parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    bracket_margin: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
    scroll: Option<NodeRef>,
) -> View {
    if matches!(embed, EmbedRef::Interpreter { .. }) {
        return interpreter_block_view(embed, state, source_text, resolver, None, unlink);
    }
    match state {
        EmbedState::QueryInvalid => {
            return query_invalid_view(embed, source_text, resolver, unlink);
        }
        EmbedState::Collection(collection) => {
            return collection_block_view(
                embed,
                collection,
                depth,
                resolver,
                path,
                parent_host,
                bracket_margin,
                unlink,
                scroll,
            );
        }
        _ => {}
    }
    let EmbedState::Resolved(content) = state else {
        return unresolved_embed_view(embed, source_text, resolver, unlink);
    };
    let content = content.clone();
    if content.kind == "attachment" {
        return attachment_block_view(embed, &content, resolver, breakout, &path, scroll);
    }
    // A fragment embed is read-only like depth 3: the preview shows the page
    // but offers no in-place editor, and its nested embeds fall back to links.
    let depth = if embed_has_fragment(embed) {
        depth.max(3)
    } else {
        depth
    };
    // Resolved page embeds (including their nested occurrences) use the flat
    // Variant 1 layout: no background, no per-depth indent, left brackets.
    // Snippets, query embeds and Interpreter keep their boxed presentation.
    if matches!(embed, EmbedRef::Page(_)) && content.kind != "snippet" {
        return page_embed_block_view(
            embed,
            &content,
            depth,
            resolver,
            path,
            parent_host,
            bracket_margin,
            unlink,
            scroll,
        );
    }
    // Only wide attachments break out of the 800px column; tables, code,
    // embeds and Interpreter stay inside it like Elyx's editor column.
    let breakout = None;
    let collapsed = signal(false);
    let menu = signal(false);
    let focused = signal(false);
    let cap = embed_cap(
        embed,
        &content,
        depth,
        collapsed,
        menu,
        focused,
        resolver.clone(),
        path.clone(),
        parent_host,
        breakout,
        unlink,
    );
    let body_embed = embed.clone();
    let body_content = content.clone();
    let body_resolver = resolver.clone();
    let body_path = path;
    let body = dyn_view(move || {
        if collapsed.get() {
            div().into_view()
        } else {
            embed_body_view(
                &body_embed,
                body_content.clone(),
                depth,
                body_resolver.clone(),
                body_path.clone(),
                parent_host,
                breakout,
                bracket_margin,
                focused,
                scroll,
            )
        }
    });
    breakout_root(div().flex().flex_col(), breakout)
        .child(cap)
        .child(body)
        .into_view()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn embed_cap(
    embed: &EmbedRef,
    content: &EmbedContent,
    depth: usize,
    collapsed: Signal<bool>,
    menu: Signal<bool>,
    focused: Signal<bool>,
    resolver: Rc<dyn EmbedResolver>,
    _path: String,
    _parent_host: NodeRef,
    breakout: Option<Signal<f32>>,
    unlink: Option<EmbedUnlink>,
) -> Div {
    let (sans, mono) = crate::fonts();
    let title = content.title.clone();
    let is_snippet = content.kind == "snippet";
    // A snippet shows its language/format whether it is transcluded with
    // `![[id]]` or authored as a `!` fence; a page shows none.
    let label = if is_snippet || matches!(embed, EmbedRef::Fence { .. }) {
        content.language.clone()
    } else {
        String::new()
    };
    // Depth 3 is read-only by design (D-34/D-56): only in-place editing at
    // depth 1–2 exists, so depth 3 keeps the quiet open-only cap. It still
    // folds like the shallower caps.
    let read_only = depth >= 3;
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    let title_color = if read_only { TEXT_MUTED } else { TEXT };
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
            collapsed.update(|value| *value = !*value);
        })
        .child(dyn_view(move || {
            let symbol = if collapsed.get() {
                icons::CHEVRON_RIGHT
            } else {
                icons::EXPAND_MORE
            };
            icon(symbol, 15.0_f32).text_color(TEXT_FAINT)
        }));
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0_f32)
        .focusable()
        .on_pointer_down(claim_pointer);
    if !title.is_empty() && !is_snippet {
        left = left.child(
            text(title.clone())
                .font_family(sans.as_str())
                .text_size(TYPE_EMBED_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(title_color)
                .max_w(480.0_f32)
                .select_text(),
        );
    }
    if !label.is_empty() {
        left = left.child(
            text(label)
                .font_family(mono.as_str())
                .text_size(TYPE_LABEL)
                .text_color(if is_snippet { TEXT_MUTED } else { TEXT_FAINT }),
        );
    }
    let mut actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .flex_none();
    let id = content.id.clone();
    if !id.is_empty() && !is_snippet {
        let open_resolver = resolver.clone();
        let open_id = id.clone();
        let open_title = title.clone();
        let open_kind = content.kind.clone();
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
                    open_resolver.open(&open_id, &open_title, &open_kind);
                })
                .child(icon(icons::OPEN_IN_NEW, 15.0_f32).text_color(TEXT_FAINT)),
        );
    }
    if is_snippet {
        let copy_body = content.body.clone();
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
                .access(|access| access.label("コードをコピー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    set_clipboard(ClipboardKind::Clipboard, copy_body.clone());
                })
                .child(icon(icons::CONTENT_COPY, 14.0_f32).text_color(TEXT_MUTED)),
        );
    }
    // Depth 3 is read-only: it offers open only, no menu.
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
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(TEXT_FAINT)),
        );
    }
    let popup = {
        let menu_resolver = resolver.clone();
        let menu_handle = menu_handle.clone();
        let menu_id = id.clone();
        let menu_title = title.clone();
        let menu_kind = content.kind.clone();
        let menu_sans = sans.clone();
        let menu_unlink = unlink.clone();
        dyn_view(move || {
            if !menu_handle.is_open() {
                return div().absolute().into_view();
            }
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
            );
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
    let horizontal = if is_snippet { 8.0_f32 } else { 6.0_f32 };
    let cap = div()
        .flex()
        .flex_row()
        .w_full()
        .h(if is_snippet { 30.0_f32 } else { 40.0_f32 })
        .items_center()
        .gap(6.0_f32)
        .bg(if is_snippet { CODE_BG } else { SURFACE_RAISED })
        .rounded_t(BLOCK_RADIUS)
        .relative()
        .dyn_style(move |mut style| {
            if focused.get() {
                style.background = Some(ACCENT_QUIET);
            }
            if collapsed.get() {
                style.radius_bottom_left = Some(BLOCK_RADIUS);
                style.radius_bottom_right = Some(BLOCK_RADIUS);
            }
            style
        });
    breakout_padding(cap, breakout, horizontal, horizontal)
        .child(toggle)
        .child(left)
        .child(div().flex_1())
        .child(actions)
        .child(popup)
}

pub(crate) fn embed_menu_item(label: &str, sans: &str, action: impl Fn() + 'static) -> Div {
    div()
        .min_h(HIT_TARGET)
        .px(10.0_f32)
        .py(6.0_f32)
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            action();
        })
        .child(
            text(label.to_owned())
                .font_family(sans)
                .text_size(TYPE_DETAIL)
                .text_color(TEXT),
        )
}
