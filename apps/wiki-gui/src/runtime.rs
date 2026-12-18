use super::*;

/// Keeps the outline rail in step with what is actually at the top of the reading pane.
pub(super) fn sync_active_heading(state: &AppState) {
    let Some(top) = state.article_ref.logical_rect().map(|rect| rect.y) else {
        return;
    };
    let refs = state.heading_refs.borrow();
    let mut active = 0usize;
    for (index, heading) in refs.iter().enumerate() {
        let Some(rect) = heading.logical_rect() else {
            continue;
        };
        if rect.y <= top + 140.0 {
            active = index;
        } else {
            break;
        }
    }
    if state.outline_active.get_untracked() != active {
        state.outline_active.set(active);
    }
}

pub(super) fn highlighted_text(
    text: &str,
    query: &str,
    size: f32,
    base: Color,
    accent: Color,
) -> RichText {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return rich_text(vec![span(text).text_color(base).text_size(size)]);
    }
    let lower = text.to_lowercase();
    let mut runs = Vec::new();
    let mut cursor = 0;
    for (start, _) in lower.match_indices(&needle) {
        if start > cursor {
            runs.push(span(&text[cursor..start]).text_color(base).text_size(size));
        }
        let end = (start + needle.len()).min(text.len());
        runs.push(
            span(&text[start..end])
                .text_color(accent)
                .text_size(size)
                .font_weight(FontWeight::SEMIBOLD),
        );
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(span(&text[cursor..]).text_color(base).text_size(size));
    }
    rich_text(runs)
}

pub(super) fn source_label(source: Source) -> &'static str {
    match source {
        Source::Server => "サーバー",
        Source::Offline => "オフラインキャッシュ",
        Source::Fallback => "内蔵 fixture",
        Source::Empty => "未接続",
    }
}

pub(super) fn summary_kind(summary: &Summary) -> String {
    if let Some(kind) = summary.kinds.iter().find(|kind| kind.as_str() != "wiki") {
        return kind.clone();
    }
    if let Some(format) = &summary.format {
        return format.clone();
    }
    if let Some(language) = &summary.language {
        return language.clone();
    }
    summary.content_type.clone()
}

// ---------------------------------------------------------------------------
// JSON-RPC
// ---------------------------------------------------------------------------

pub(super) fn socket_path() -> String {
    std::env::var("WIKI_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.to_owned())
}

pub(super) fn rpc(method: &str, params: Value) -> Result<Value, String> {
    let path = socket_path();
    let mut stream =
        UnixStream::connect(&path).map_err(|error| format!("connect {path}: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| error.to_string())?;
    let request = json!({ "id": 1, "method": method, "params": params });
    let mut bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())?;

    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if line.trim().is_empty() {
        return Err("server closed the connection without a response".to_owned());
    }
    let response: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
    if let Some(error) = response.get("error") {
        return Err(error.to_string());
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

#[allow(dead_code)]
pub(super) fn save_content(id: &str, rev: u64, body: &str) -> Result<Content, String> {
    let value = rpc("save", json!({ "id": id, "rev": rev, "body": body }))?;
    serde_json::from_value(value).map_err(|error| format!("save の解釈に失敗: {error}"))
}

pub(super) fn load_providers() -> Vec<String> {
    match rpc("provider_list", json!({})) {
        Ok(value) => value
            .get("providers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub(super) fn cache_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| !path.to_string_lossy().contains("/target/nix-"))
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("harmion-wiki").join("cache.json")
}

pub(super) fn load_cache() -> Option<CacheFile> {
    let raw = fs::read_to_string(cache_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(super) fn write_cache(cache: &CacheFile) -> std::io::Result<()> {
    let path = cache_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_vec_pretty(cache).map_err(std::io::Error::other)?;
    fs::write(&path, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(super) fn load_summaries() -> Result<Vec<Summary>, String> {
    let value = rpc("list", json!({}))?;
    let items = value
        .get("items")
        .cloned()
        .ok_or_else(|| "list result has no items".to_owned())?;
    serde_json::from_value(items).map_err(|error| format!("list の解釈に失敗: {error}"))
}

pub(super) fn start_polling(alive: Arc<AtomicBool>, updates: mpsc::Sender<PollUpdate>) {
    let mut since = 0u64;
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(250));
            if !alive.load(Ordering::SeqCst) {
                break;
            }
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let watch = rpc("watch", json!({ "since": since, "timeout_ms": 20_000 }));
                match watch {
                    Ok(value) => {
                        if let Some(generation) = value.get("generation").and_then(Value::as_u64) {
                            since = generation;
                        }
                        if let Ok(items) = serde_json::from_value::<Vec<Summary>>(
                            value.get("items").cloned().unwrap_or(Value::Null),
                        ) && updates.send(PollUpdate::Summaries(items)).is_ok()
                        {
                            request_frame(|_| {});
                        }
                    }
                    Err(_) => {
                        if let Ok(items) = load_summaries() {
                            since = 0;
                            if updates.send(PollUpdate::Reconnected(items)).is_ok() {
                                request_frame(|_| {});
                            }
                        } else if updates.send(PollUpdate::Disconnected).is_ok() {
                            request_frame(|_| {});
                        }
                    }
                }
            }));
            if outcome.is_err() || updates.send(PollUpdate::Ping).is_err() {
                break;
            }
        }
    });
}

pub(super) fn editor_watch_tick(state: &AppState) {
    if !state.editor_watch.get_untracked() {
        return;
    }
    let attached = state.manager.borrow().has_server() && state.editor.get_untracked().attached;
    if !attached {
        state.editor_watch.set(false);
        let mut editor = state.editor.get_untracked();
        editor.attached = false;
        editor.detail = state.manager.borrow().status_label();
        state.editor.set(editor);
        return;
    }
    state.sync_editor_page();
    let state = state.clone();
    set_timeout(Duration::from_secs(2), move || editor_watch_tick(&state));
}

pub(super) fn drain_updates(state: &AppState) {
    while let Ok(update) = state.updates.borrow().try_recv() {
        match update {
            PollUpdate::Summaries(items) => state.summaries.set(items),
            PollUpdate::Reconnected(items) => {
                state.source.set(Source::Server);
                state.summaries.set(items);
            }
            PollUpdate::Disconnected => {
                if matches!(state.source.get_untracked(), Source::Server) {
                    state.source.set(Source::Offline);
                }
            }
            PollUpdate::Ping => {}
        }
    }
}

pub(super) fn default_tabs(summaries: &[Summary]) -> Vec<Tab> {
    let mut chosen: Vec<&Summary> = Vec::new();
    for title in ["家計の記録", "読書ノート", "Rustのメモ"] {
        if let Some(summary) = summaries.iter().find(|summary| summary.title == title) {
            chosen.push(summary);
        }
    }
    for summary in summaries.iter().filter(|summary| summary.is_page()) {
        if chosen.len() >= 3 {
            break;
        }
        if !chosen.iter().any(|kept| kept.id == summary.id) {
            chosen.push(summary);
        }
    }
    chosen
        .into_iter()
        .map(|summary| Tab {
            id: Some(summary.id.clone()),
            title: summary.title.clone(),
            kind: summary.content_type.clone(),
            workspace: None,
            error: None,
            scroll: 0.0,
            outline: 0,
        })
        .collect()
}

pub(super) fn boot(snapshot: bool, shelf: bool) -> AppState {
    let socket = socket_path();
    let mut cached = load_cache().unwrap_or_default();
    let (summaries, source, boot_error) = match load_summaries() {
        Ok(summaries) => {
            eprintln!("wiki-gui: loaded list from {socket}");
            cached.summaries = summaries.clone();
            let _ = write_cache(&cached);
            (summaries, Source::Server, None)
        }
        Err(error) => {
            if !cached.summaries.is_empty() {
                eprintln!("wiki-gui: server unavailable ({error}); using offline cache");
                (cached.summaries.clone(), Source::Offline, Some(error))
            } else if snapshot {
                eprintln!("wiki-gui: server unavailable ({error}); using built-in fixture");
                (fixture_summaries(), Source::Fallback, Some(error))
            } else {
                eprintln!("wiki-gui: server unavailable ({error}); starting empty");
                (Vec::new(), Source::Empty, Some(error))
            }
        }
    };

    let restored = (!snapshot)
        .then_some(cached.session.as_ref())
        .flatten()
        .map(|session| {
            let tabs = session
                .tabs
                .iter()
                .filter_map(|saved| {
                    summaries
                        .iter()
                        .find(|summary| summary.id == saved.id)
                        .map(|summary| Tab {
                            id: Some(summary.id.clone()),
                            title: summary.title.clone(),
                            kind: summary.content_type.clone(),
                            workspace: None,
                            error: None,
                            scroll: saved.scroll.max(0.0),
                            outline: saved.outline,
                        })
                })
                .collect::<Vec<_>>();
            let active = session.active.min(tabs.len().saturating_sub(1));
            (tabs, active)
        })
        .filter(|(tabs, _)| !tabs.is_empty());
    let (tabs, active_index) = restored.unwrap_or_else(|| (default_tabs(&summaries), 0));
    let initial_outline = tabs.get(active_index).map(|tab| tab.outline).unwrap_or(0);

    let manager = Rc::new(RefCell::new(neovide::Manager::detect()));
    let poll_alive = Arc::new(AtomicBool::new(true));
    let poll_guard = Rc::new(PollGuard(poll_alive.clone()));
    let (poll_tx, poll_rx) = mpsc::channel();
    let attached = manager.borrow().has_server() && manager.borrow().has_window();
    let detail = manager.borrow().status_label();
    let root = node_ref();
    let state = AppState {
        snapshot,
        source: signal(source),
        boot_error,
        socket,
        summaries: signal(summaries),
        providers: signal(load_providers()),
        cache: Rc::new(RefCell::new(cached)),
        poll_guard,
        updates: Rc::new(RefCell::new(poll_rx)),
        tag_filter: signal(None),
        sidebar_mode: signal(SidebarMode::All),
        sidebar_open: signal(true),
        tabs: signal(tabs),
        active: signal(active_index),
        inspector: signal(Inspector::Links),
        // The inspector is a contextual drawer, not a permanent column: the reading surface
        // gets the whole width until the user asks for links or page info.
        inspector_visible: signal(false),
        shelf_pinned: signal(shelf),
        shelf_hover: signal(false),
        shelf_dismissed: signal(false),
        palette: signal(None),
        palette_selected: signal(0),
        palette_needs_focus: signal(false),
        query: signal(String::new()),
        results: signal(Vec::new()),
        palette_error: signal(None),
        next_selected: signal(0),
        editor_watch: signal(false),
        editor: signal(EditorState {
            attached,
            follow: attached,
            detail,
            warning: None,
            error: None,
        }),
        history: signal(Vec::new()),
        history_index: signal(0),
        outline_active: signal(initial_outline),
        viewport: signal(WINDOW_WIDTH as f32),
        delete_armed: signal(false),
        toast: signal(None),
        shortcuts: signal(false),
        outline_open: signal(false),
        outline_collapsed: signal(false),
        outline_keyboard: signal(false),
        tab_focus: signal(false),
        article_ref: node_ref(),
        heading_refs: Rc::new(RefCell::new(Vec::new())),
        root,
        manager,
    };
    for index in 0..state.tabs.get_untracked().len() {
        state.ensure_workspace(index);
    }
    if let Some(tab) = state.active_tab() {
        if tab.scroll > 0.0 {
            state.apply_reading_state(tab.scroll, tab.outline);
        }
        state.push_history(tab.id);
    }
    if !snapshot {
        start_polling(poll_alive, poll_tx);
    }
    state
}
