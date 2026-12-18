use super::*;

pub(super) struct HudRow {
    pub(super) time: String,
    pub(super) body: String,
    pub(super) body_width: f32,
    pub(super) height: f32,
    pub(super) cursor: bool,
    pub(super) trailer: Option<String>,
    pub(super) pin: bool,
    pub(super) pending: bool,
    pub(super) archived: bool,
    pub(super) reply_parent: Option<String>,
    pub(super) wiki_eligible: bool,
    pub(super) mark: Option<bool>,
    pub(super) preview: Option<Arc<LinkPreview>>,
}

pub(super) struct Entry<'a> {
    pub(super) micros: i64,
    pub(super) body: &'a str,
    pub(super) kind: EntryKind<'a>,
}

#[derive(Clone, Copy)]
pub(super) enum EntryKind<'a> {
    Capture(&'a Capture),
    Pending,
}

pub(super) fn entry_key(entry: &Entry<'_>) -> String {
    match entry.kind {
        EntryKind::Capture(capture) => capture.id.clone(),
        EntryKind::Pending => format!("pending:{}:{}", entry.micros, entry.body),
    }
}

/// Current time in UTC microseconds. Snooze deadlines are compared against it,
/// so a missing clock falls back to the epoch instead of panicking.
pub(super) fn now() -> i64 {
    now_micros().unwrap_or(0)
}

pub(super) fn entries<'a>(model: &'a Model, filter: ListFilter, now: i64) -> Vec<Entry<'a>> {
    let mut entries: Vec<Entry<'a>> = Vec::new();
    if filter.keeps_pending() {
        entries.extend(model.pending.iter().map(|pending| Entry {
            micros: pending.created_at_micros,
            body: &pending.body,
            kind: EntryKind::Pending,
        }));
    }
    entries.extend(
        model
            .captures
            .iter()
            .filter(|capture| filter.matches(capture, now))
            .map(|capture| Entry {
                micros: filter.time_of(capture, now),
                body: &capture.body,
                kind: EntryKind::Capture(capture),
            }),
    );
    entries.sort_by_key(|left| std::cmp::Reverse(left.micros));
    entries
}

pub(super) fn filtered_entries<'a>(
    model: &'a Model,
    query: &str,
    filter: ListFilter,
    now: i64,
) -> Vec<Entry<'a>> {
    let query = query.trim();
    if query.is_empty() {
        return entries(model, filter, now);
    }
    let search = &model.search;
    if search.query != query || search.loading || search.failed {
        return Vec::new();
    }
    let by_id: HashMap<&str, &Capture> = model
        .captures
        .iter()
        .map(|capture| (capture.id.as_str(), capture))
        .collect();
    search
        .ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|capture| filter.matches(capture, now))
        .map(|capture| Entry {
            micros: filter.time_of(capture, now),
            body: &capture.body,
            kind: EntryKind::Capture(capture),
        })
        .collect()
}

#[allow(clippy::large_enum_variant)]
pub(super) enum ListItem {
    Node(Div, f32),
    Entry(usize, f32),
}

/// The row to select on the next render. A remembered capture wins while it is
/// still in the filtered list; otherwise the current row stays, and a list
/// that contains neither opens at the top. At summon time the current row is
/// the top, so a capture that was archived or snoozed selects the newest Inbox
/// row.
pub(super) fn selected_index(entries: &[Entry<'_>], current: usize, id: Option<&str>) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let selected = id
        .and_then(|id| entries.iter().position(|entry| entry_key(entry) == id))
        .unwrap_or(current);
    selected.min(entries.len() - 1)
}

pub(super) fn list(model: &Model, ui: UiState) -> Div {
    let filter = ui.filter.get();
    let now = now();
    let query = ui.query.get();
    let searching = !query.trim().is_empty();
    let previews = link_previews();
    let entries = filtered_entries(model, &query, filter, now);
    let selected = selected_index(&entries, ui.selected.get(), ui.selected_id.get().as_deref());
    let wiki_selection = ui.wiki_selection.get();
    // An empty list keeps `selected_id`: the model is still loading, and the id
    // it holds is where the list should open once the captures arrive.
    if !entries.is_empty() {
        let id = entry_key(&entries[selected]);
        if ui.selected_id.get().as_deref() != Some(id.as_str()) {
            ui.selected_id.set(Some(id.clone()));
        }
        if ui
            .last_cursor
            .get_untracked()
            .as_ref()
            .map(|cursor| cursor.id.as_str())
            != Some(id.as_str())
        {
            remember_cursor(ui, &id);
        }
    }
    ui.selected.set(selected);
    let scroll = ui.scroll_y.get();

    if entries.is_empty() {
        return empty_state(model, filter, &query);
    }

    let mut items: Vec<ListItem> = Vec::new();
    let mut rows: Vec<HudRow> = Vec::with_capacity(entries.len());
    let mut current_day: Option<(i32, u8, u8)> = None;
    let mut offset = 0.0_f32;
    let mut selected_offset = 0.0_f32;
    for (index, entry) in entries.iter().enumerate() {
        let time = local_at(entry.micros);
        let day = (time.year(), time.month() as u8, time.day());
        if !searching && current_day != Some(day) {
            items.push(ListItem::Node(date_header(&date_label(time)), 32.0));
            offset += 32.0;
            current_day = Some(day);
        }
        let (wiki_eligible, mark) = if wiki_selection.is_empty() {
            (false, None)
        } else {
            let wiki_eligible = match entry.kind {
                EntryKind::Capture(capture) => wiki_copy::eligible(capture, now),
                EntryKind::Pending => false,
            };
            let marked = match entry.kind {
                EntryKind::Capture(capture) => wiki_selection.contains(&capture.id),
                EntryKind::Pending => false,
            };
            (wiki_eligible, (wiki_eligible || marked).then_some(marked))
        };
        let first_link = first_url(entry.body);
        if let Some(url) = first_link.as_deref() {
            request_link_preview(url);
        }
        let link_preview = first_link
            .as_ref()
            .and_then(|url| previews.get(url))
            .and_then(|preview| preview.clone());
        let mut item = row_of(
            entry,
            reply_parent_preview(model, entry),
            if mark.is_some() { ROW_MARK_WIDTH } else { 0.0 },
            link_preview,
        );
        item.cursor = index == selected;
        item.wiki_eligible = wiki_eligible;
        item.mark = mark;
        if index == selected {
            selected_offset = offset;
        }
        let height = item.height;
        rows.push(item);
        items.push(ListItem::Entry(index, height));
        offset += height;
    }
    let total_height = offset;

    let view_start = (scroll - 200.0).max(0.0);
    let view_end = scroll + 520.0 + 200.0;
    let mut children: Vec<Div> = Vec::new();
    let mut at = 0.0_f32;
    let mut last_end = 0.0_f32;
    let mut top_added = false;
    for item in items {
        let height = match &item {
            ListItem::Node(_, h) | ListItem::Entry(_, h) => *h,
        };
        if at + height < view_start {
            at += height;
            continue;
        }
        if at > view_end {
            break;
        }
        let (child, height) = match item {
            ListItem::Node(child, height) => (child, height),
            ListItem::Entry(index, height) => {
                let item = &rows[index];
                let id = match entries[index].kind {
                    EntryKind::Capture(capture) => Some(capture.id.clone()),
                    EntryKind::Pending => None,
                };
                let wiki_eligible = item.wiki_eligible;
                let was_selected = index == selected;
                let key = entry_key(&entries[index]);
                let photo_id = match entries[index].kind {
                    EntryKind::Capture(c) => c.photo_id.as_deref(),
                    _ => None,
                };
                let row = row(
                    item,
                    photo_id.map(|id| photo_view(model, id, 128.0)),
                    item.mark,
                )
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if consume_link_click() {
                        return;
                    }
                    ui.selected.set(index);
                    ui.selected_id.set(Some(key.clone()));
                    if !ui.wiki_selection.get().is_empty() {
                        if let Some(id) = id.as_deref() {
                            wiki_picker::toggle(ui, id, wiki_eligible);
                        }
                    } else if was_selected && let Some(id) = id.clone() {
                        ui.detail.set(Some(id));
                    }
                });
                (row, height)
            }
        };
        let start = at;
        at += height;
        if !top_added {
            if start > 0.0 {
                children.push(div().h(start).flex_none());
            }
            top_added = true;
        }
        last_end = at;
        children.push(child);
    }
    if last_end < total_height {
        children.push(div().h(total_height - last_end).flex_none());
    }

    let list_ref = ui.list;
    let selected_height = rows.get(selected).map(|row| row.height).unwrap_or(44.0);
    request_frame(move |_| {
        let at = list_ref.scroll_offset().y;
        let shown = 520.0;
        if let Some(target) = scroll_target(selected_offset, selected_height, at, shown) {
            // The layout of this render is still ahead of the callback. Scrolling
            // after it keeps the restored row from being clamped by the old
            // content height, which used to leave the list at the top.
            let y = window_scale().px(target);
            list_ref.scroll_to_after_layout(0, y);
        }
    });
    div().w_full().flex().flex_col().children(children)
}

/// Where the list should scroll so the selected row shows, if it isn't already
/// in the viewport.
pub(super) fn scroll_target(
    selected_offset: f32,
    selected_height: f32,
    view_top: f32,
    view_height: f32,
) -> Option<f32> {
    if selected_offset < view_top {
        Some(selected_offset.max(0.0))
    } else if selected_offset + selected_height > view_top + view_height {
        Some((selected_offset + selected_height - view_height).max(0.0))
    } else {
        None
    }
}

pub(super) fn scroll_list(ui: UiState, content: impl IntoView) -> Div {
    div()
        .h(520.0_f32)
        .w_full()
        .flex_none()
        .px(16.0_f32)
        .node_ref(ui.list)
        .overflow_y_scroll()
        .on_scrolled(move |point| ui.scroll_y.set(point.y))
        .flex()
        .flex_col()
        .child(content)
}

pub(super) fn empty_state(model: &Model, filter: ListFilter, query: &str) -> Div {
    let filter_message = if filter.pinned {
        "ピンはありません"
    } else {
        match filter.view {
            ArchiveView::Snoozed => "スヌーズはありません",
            ArchiveView::Inbox => "Inbox は空",
            ArchiveView::Archived => "アーカイブは空",
        }
    };
    let query = query.trim();
    let message = if !query.is_empty() {
        if model.search.failed {
            "検索できません".to_owned()
        } else if model.search.loading || model.search.query != query {
            "検索中".to_owned()
        } else {
            let mut short: String = query.chars().take(16).collect();
            if query.chars().count() > 16 {
                short.push('…');
            }
            format!("「{short}」に一致なし")
        }
    } else {
        match model.status {
            Status::Connecting if model.captures.is_empty() && model.pending.is_empty() => {
                "読み込み中"
            }
            Status::Connecting => filter_message,
            Status::NoCredentials if model.captures.is_empty() => "mote connect で接続",
            Status::NoCredentials => filter_message,
            Status::Offline if model.captures.is_empty() && model.pending.is_empty() => {
                if model.from_cache {
                    "前回の一覧（接続なし）"
                } else {
                    "接続なし"
                }
            }
            Status::Offline | Status::Connected => filter_message,
        }
        .to_owned()
    };
    let mut state = div()
        .h(520.0_f32)
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(6.0_f32)
        .child(ui_text(message, 11.5, TEXT_MUTED));
    if !query.is_empty() {
        state = state.child(mono_text("Esc で検索解除", 9.5, TEXT_MUTED));
    }
    state
}

pub(super) fn reply_parent_preview(model: &Model, entry: &Entry<'_>) -> Option<String> {
    let capture = match entry.kind {
        EntryKind::Capture(capture) => capture,
        EntryKind::Pending => return None,
    };
    let parent_id = capture.reply_to.as_ref()?;
    Some(
        match model
            .captures
            .iter()
            .find(|candidate| candidate.id == *parent_id)
        {
            Some(parent) => preview(&parent.body, 36, 1).0,
            None => "返信先は見つかりません".to_owned(),
        },
    )
}

#[derive(Clone)]
pub(super) struct RowText {
    pub(super) preview: String,
    pub(super) lines: usize,
    pub(super) count: Option<String>,
    /// The width the preview was wrapped at. The row draws the text at this
    /// exact width so the painted wrapping matches the one used for the height.
    pub(super) width: f32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct TrailerFlags {
    pub(super) pin: bool,
    pub(super) archived: bool,
    pub(super) pending: bool,
}

pub(super) const ROW_TEXT_CACHE_LIMIT: usize = 4096;

pub(super) fn body_text_style() -> Style {
    Style::default()
        .font_family(SANS)
        .text_size(BODY_SIZE)
        .line_height(LineHeight::Px(BODY_LINE_HEIGHT))
}

pub(super) fn mono_text_style(size: f32) -> Style {
    Style::default().font_family(MONO).text_size(size)
}

pub(super) fn text_width(text: &str, style: &Style) -> f32 {
    shape_glyphs(text, style).width
}

/// Wrapped line count for `text` at `width` logical pixels, measured with the
/// same text stack the row draws with. A character count can't stand in for
/// this: `あ` and `a` take very different widths and mixed text is the norm.
pub(super) fn wrapped_lines(text: &str, width: f32) -> usize {
    if text.is_empty() {
        return 1;
    }
    let scale = window_scale();
    let physical = scale.px(width.max(1.0));
    let mut computed = ComputedStyle::default();
    body_text_style().apply_to(&mut computed);
    let shape = ShapeStyle::from_computed(&computed, scale);
    with_text(|ts| {
        let mut layout = TextLayout::default();
        layout.shape(ts, text, 1, &shape);
        layout.break_lines(Some(physical));
        layout.layout.lines().count().max(1)
    })
}

pub(super) fn flatten_body(body: &str, max_chars: usize) -> (String, bool) {
    let mut flattened = String::with_capacity(max_chars.min(body.len()));
    let mut written = 0usize;
    let mut pending_space = false;
    let mut clipped = false;
    for character in body.chars() {
        if character.is_whitespace() {
            pending_space = written > 0;
            continue;
        }
        if pending_space {
            if written >= max_chars {
                clipped = true;
                break;
            }
            flattened.push(' ');
            written += 1;
            pending_space = false;
        }
        if written >= max_chars {
            clipped = true;
            break;
        }
        flattened.push(character);
        written += 1;
    }
    (flattened, clipped)
}

pub(super) fn preview_candidate(characters: &[char], take: usize) -> String {
    let prefix: String = characters[..take.min(characters.len())].iter().collect();
    format!("{}…", prefix.trim_end())
}

/// The longest prefix of `text` that still fits in `max_lines` with an ellipsis.
/// `measure` is injected so the fitting can be tested without fonts, and the
/// text is probed with a bounded prefix so a very long capture never has to be
/// shaped whole.
pub(super) fn fit_preview_with(
    text: &str,
    max_lines: usize,
    clipped: bool,
    measure: &dyn Fn(&str) -> usize,
) -> (String, usize, bool) {
    let total_chars = text.chars().count();
    if total_chars == 0 {
        return (String::new(), 1, false);
    }
    let probe_len = PREVIEW_PROBE_CHARS.min(total_chars);
    let characters: Vec<char> = text.chars().take(probe_len).collect();
    let probe: String = characters.iter().collect();
    let probe_lines = measure(&probe).max(1);
    let truncated = clipped || probe_lines > max_lines || probe_len < total_chars;
    if !truncated {
        return (text.to_owned(), probe_lines, false);
    }
    let mut low = 0usize;
    let mut upper = (max_lines * 256).min(probe_len).max(1);
    if measure(&preview_candidate(&characters, upper)) > max_lines {
        while low < upper {
            let mid = low + (upper - low).div_ceil(2);
            if measure(&preview_candidate(&characters, mid)) <= max_lines {
                low = mid;
            } else {
                upper = mid - 1;
            }
        }
    } else {
        // Even the bounded probe fits. Keep as much of it as the height allows.
        low = upper;
    }
    let preview = preview_candidate(&characters, low);
    let lines = measure(&preview).clamp(1, max_lines);
    (preview, lines, true)
}

pub(super) fn fit_preview(text: &str, width: f32, clipped: bool) -> (String, usize, bool) {
    fit_preview_with(text, ROW_MAX_LINES, clipped, &|candidate| {
        wrapped_lines(candidate, width)
    })
}

pub(super) fn row_text_key(entry: &Entry<'_>) -> (u64, usize) {
    let mut hasher = DefaultHasher::new();
    match entry.kind {
        EntryKind::Capture(capture) => capture.id.hash(&mut hasher),
        EntryKind::Pending => {
            entry.micros.hash(&mut hasher);
            entry.body.hash(&mut hasher);
        }
    }
    (hasher.finish(), entry.body.len())
}

pub(super) fn trailer_flags(entry: &Entry<'_>) -> TrailerFlags {
    match entry.kind {
        EntryKind::Capture(capture) => TrailerFlags {
            pin: capture.pinned,
            archived: capture.archived,
            pending: false,
        },
        EntryKind::Pending => TrailerFlags {
            pin: false,
            archived: false,
            pending: true,
        },
    }
}
