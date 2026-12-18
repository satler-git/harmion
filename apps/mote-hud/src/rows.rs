use super::*;

thread_local! {
    static ROW_TEXT_CACHE: RefCell<HashMap<(u64, usize, u32, u32), RowText>> =
        RefCell::new(HashMap::new());
}

pub(super) fn trailer_width(flags: TrailerFlags, count: Option<&str>) -> f32 {
    let mut parts: Vec<f32> = Vec::new();
    if let Some(count) = count {
        parts.push(text_width(count, &mono_text_style(10.5)));
    }
    if flags.pin {
        parts.push(14.0);
    }
    if flags.archived {
        parts.push(13.0);
    }
    if flags.pending {
        parts.push(text_width("未送信", &mono_text_style(9.5)));
    }
    parts.iter().sum::<f32>() + ROW_TRAILER_GAP * parts.len().saturating_sub(1) as f32
}

pub(super) fn row_text_width(trailer_width: f32, extra_width: f32) -> f32 {
    (ROW_TEXT_BASE_WIDTH - trailer_width - extra_width.max(0.0)).max(1.0)
}

/// The body preview, its wrapped line count and the character-count label.
/// Capture bodies never change, so the measurement can be cached by capture ID
/// and physical width; a pending capture has no ID yet and is keyed by its body.
pub(super) fn row_text(entry: &Entry<'_>, extra_width: f32) -> RowText {
    let flags = trailer_flags(entry);
    let key = row_text_key(entry);
    let width = row_text_width(trailer_width(flags, None), extra_width);
    let scale = window_scale();
    let cache_key = (key.0, key.1, width.to_bits(), scale.0);
    if let Some(cached) = ROW_TEXT_CACHE.with(|cache| cache.borrow().get(&cache_key).cloned()) {
        return cached;
    }
    let (text, clipped) = flatten_body(entry.body, PREVIEW_PROBE_CHARS);
    let (mut preview, mut lines, truncated) = fit_preview(&text, width, clipped);
    let mut text_width = width;
    let mut count = truncated.then(|| format!("{}字", grouped(entry.body.chars().count())));
    if let Some(label) = count.as_deref() {
        // The character count takes room from the body, which can add a line.
        let narrow_width = row_text_width(trailer_width(flags, Some(label)), extra_width);
        let (narrow_preview, narrow_lines, narrow_truncated) =
            fit_preview(&text, narrow_width, clipped);
        preview = narrow_preview;
        lines = narrow_lines;
        text_width = narrow_width;
        if !narrow_truncated {
            // Narrower text can't need fewer lines, but keep the fitting
            // preview if word breaking ever surprises us.
            count = None;
        }
    }
    let row = RowText {
        preview,
        lines,
        count,
        width: text_width,
    };
    ROW_TEXT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= ROW_TEXT_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(cache_key, row.clone());
    });
    row
}

pub(super) fn row_of(
    entry: &Entry<'_>,
    reply_parent: Option<String>,
    extra_width: f32,
    preview: Option<Arc<LinkPreview>>,
) -> HudRow {
    let text = row_text(entry, extra_width);
    let capture = match entry.kind {
        EntryKind::Capture(capture) => Some(capture),
        EntryKind::Pending => None,
    };
    let parent_height = if reply_parent.is_some() { 16.0 } else { 0.0 };
    let preview_height = if preview.is_some() {
        LINK_PREVIEW_CARD_HEIGHT + LINK_PREVIEW_CARD_GAP
    } else {
        0.0
    };
    HudRow {
        time: hhmm(entry.micros),
        height: (21.0_f32
            + BODY_LINE_HEIGHT * text.lines as f32
            + parent_height
            + preview_height
            + if capture.is_some_and(|c| c.photo_id.is_some()) {
                128.0
            } else {
                0.0
            })
        .max(44.0_f32),
        cursor: false,
        trailer: text.count,
        pin: capture.is_some_and(|capture| capture.pinned),
        pending: matches!(entry.kind, EntryKind::Pending),
        archived: capture.is_some_and(|capture| capture.archived),
        reply_parent,
        wiki_eligible: false,
        mark: None,
        body: text.preview,
        body_width: text.width,
        preview,
    }
}

pub(super) fn preview(body: &str, columns: usize, max_lines: usize) -> (String, usize, bool) {
    let flattened = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let characters: Vec<char> = flattened.chars().collect();
    let limit = columns * max_lines;
    let truncated = characters.len() > limit;
    let mut preview: String = characters.into_iter().take(limit).collect();
    if truncated {
        preview.push('…');
    }
    let lines = preview
        .chars()
        .count()
        .div_ceil(columns)
        .clamp(1, max_lines);
    (preview, lines, truncated)
}

pub(super) fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(character);
    }
    grouped
}

pub(super) fn date_header(date: &str) -> Div {
    div()
        .h(32.0_f32)
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .child(ui_text(date.to_owned(), 12.5, 0xece7f3).font_weight(FontWeight::SEMIBOLD))
}

pub(super) fn photo_view(model: &Model, id: &str, size: f32) -> Div {
    let frame = div().h(size).flex_none().flex().justify_center();
    if let Some(photo) = model
        .gallery
        .as_ref()
        .and_then(|gallery| gallery.preview(id))
    {
        let scale = size / photo.width.max(photo.height) as f32;
        frame.child(
            img(photo.pixels)
                .w(photo.width as f32 * scale)
                .h(photo.height as f32 * scale)
                .flex_none(),
        )
    } else {
        frame.child(ui_text("写真", 12.0, TEXT_MUTED))
    }
}

pub(super) fn row(item: &HudRow, photo: Option<Div>, mark: Option<bool>) -> Div {
    let mut content = div()
        .flex_1()
        .min_w(0.0_f32)
        .self_start()
        .pt(11.0_f32)
        .opacity(if item.archived { 0.62_f32 } else { 1.0_f32 })
        .flex()
        .flex_col()
        .overflow_hidden();
    if let Some(parent) = &item.reply_parent {
        content = content.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(5.0_f32)
                .child(icon(icons::REPLY, 11.0_f32).text_color(rgb(TEXT_MUTED)))
                .child(
                    ui_text(parent.clone(), 10.0, TEXT_MUTED).line_height(LineHeight::Px(16.0_f32)),
                ),
        );
    }
    // Draw at the measured width so the painted wrap matches `row_text`.
    content = content.child(
        rich_text_body(&item.body, BODY_SIZE, TEXT, BODY_LINE_HEIGHT, true).w(item.body_width),
    );
    if let Some(preview) = item.preview.as_deref() {
        content = content.child(link_preview_card(preview, false));
    }
    if let Some(photo) = photo {
        content = content.child(photo);
    }

    let mut trailer = div()
        .flex_none()
        .self_start()
        .pt(11.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32);
    if let Some(words) = &item.trailer {
        trailer = trailer.child(mono_text(words.clone(), 10.5, TEXT_MUTED));
    }
    if item.pin {
        trailer = trailer.child(icon(icons::BOOKMARK, 14.0_f32).text_color(rgb(TEXT_SECONDARY)));
    }
    if item.archived {
        trailer = trailer.child(icon(icons::ARCHIVE, 13.0_f32).text_color(rgb(TEXT_MUTED)));
    }
    if item.pending {
        trailer = trailer.child(mono_text("未送信", 9.5, WARNING));
    }

    let row = div()
        .h(item.height)
        .w_full()
        .flex_none()
        .overflow_hidden()
        .rounded(8.0_f32)
        .bg(if item.cursor {
            rgb(SELECTED)
        } else {
            Color::TRANSPARENT
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child(
            div()
                .w(2.0_f32)
                .h(item.height - 20.0_f32)
                .flex_none()
                .rounded(1.0_f32)
                .bg(if item.cursor {
                    rgb(ACCENT)
                } else {
                    Color::TRANSPARENT
                }),
        )
        .child(
            div()
                .w(44.0_f32)
                .h(item.height)
                .flex_none()
                .flex()
                .items_center()
                .child(mono_text(item.time.clone(), 10.5, TEXT_SECONDARY)),
        )
        .child(content)
        .child(trailer);
    if let Some(marked) = mark {
        row.child(
            div()
                .w(26.0_f32)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icon(
                        if marked {
                            icons::CHECK_BOX
                        } else {
                            icons::CHECK_BOX_OUTLINE_BLANK
                        },
                        17.0_f32,
                    )
                    .text_color(rgb(if marked { ACCENT } else { TEXT_MUTED })),
                ),
        )
    } else {
        row
    }
}
