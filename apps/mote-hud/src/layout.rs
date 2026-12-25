use super::*;

pub(super) fn options(mode: Mode) -> LayerOptions {
    let (w, h) = mode.size();
    LayerOptions::new()
        .layer(Layer::Overlay)
        .anchor(Anchor::NONE)
        .size(w, h)
        .keyboard(Keyboard::Exclusive)
        .exclusive(Exclusive::Ignore)
        .input_region(InputRegion::Rects(mode.input()))
        .namespace("mote-hud")
}

pub(super) fn layer_view(
    mode: Mode,
    session: Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let root = ui.root;
    request_frame(move |_| root.focus());
    surface(match mode {
        Mode::List => live_surface(&session, ui, layer.clone()),
        Mode::Capture => capture_panel(&session, ui),
    })
    .node_ref(root)
    .focusable()
    .on_key_down(move |event| {
        if matches!(mode, Mode::Capture) {
            if event.key == Key::Named(NamedKey::Escape) {
                close_window();
            }
            return;
        }
        if ui.confirm.get().is_some() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.confirm.set(None);
                    ui.confirm_delete.set(false);
                }
                Key::Named(NamedKey::Tab)
                | Key::Named(NamedKey::ArrowLeft)
                | Key::Named(NamedKey::ArrowRight) => {
                    ui.confirm_delete.set(!ui.confirm_delete.get());
                }
                Key::Named(NamedKey::Enter) => {
                    if ui.confirm_delete.get()
                        && let Some(id) = ui.confirm.get()
                    {
                        session.delete(&id);
                        ui.detail.set(None);
                    }
                    ui.confirm.set(None);
                    ui.confirm_delete.set(false);
                }
                _ => {}
            }
            return;
        }
        if let Some(id) = ui.process.get() {
            let capture = capture_by_id(&session, &id);
            let actions = process_actions(&session, ui, capture.as_ref());
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.process.set(None);
                    ui.root.focus();
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let next = (ui.process_selected.get() + 1).min(actions.len() - 1);
                    ui.process_selected.set(next);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    let next = ui.process_selected.get().saturating_sub(1);
                    ui.process_selected.set(next);
                }
                Key::Named(NamedKey::Enter) => {
                    let action = actions[ui.process_selected.get().min(actions.len() - 1)];
                    activate_process(action, &session, ui, &layer);
                }
                Key::Character(text) => {
                    if let Some(action) = actions.into_iter().find(|action| action.shortcut() == text) {
                        activate_process(action, &session, ui, &layer);
                    }
                }
                _ => {}
            }
            return;
        }
        if ui.help.get() {
            if event.key == Key::Named(NamedKey::Escape)
                || matches!(&event.key, Key::Character(text) if text == "?")
            {
                ui.help.set(false);
                root.focus();
            }
            return;
        }
        if ui.capture_open.get() {
            if event.key == Key::Named(NamedKey::Escape) {
                close_capture(ui);
            }
            return;
        }
        if ui.reply.get().is_some() {
            if event.key == Key::Named(NamedKey::Escape) {
                close_reply(ui);
            }
            return;
        }
        if ui.snooze.get().is_some() {
            if ui.snooze_focused.get() {
                if event.key == Key::Named(NamedKey::Escape) {
                    ui.snooze.set(None);
                    ui.snooze_focused.set(false);
                    root.focus();
                }
                return;
            }
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.snooze.set(None);
                    root.focus();
                }
                Key::Named(NamedKey::Tab) => {
                    let input = ui.snooze_input_ref;
                    request_frame(move |_| input.focus());
                }
                Key::Character(text) => match text.as_str() {
                    "1" | "2" | "3" | "4" => {
                        apply_snooze_preset(&session, ui, text.as_bytes()[0] - b'1');
                    }
                    "0" => apply_snooze(&session, ui, None),
                    _ => {}
                },
                _ => {}
            }
            return;
        }
        if ui.wiki_open.get() {
            wiki_picker::key(&session, ui, &event.key);
            return;
        }
        if ui.action_bar_mode() == ActionBarMode::Selection
            && (event.modifiers.ctrl
                || !matches!(
                    &event.key,
                    Key::Named(NamedKey::Escape | NamedKey::ArrowDown | NamedKey::ArrowUp)
                ) && !matches!(
                    &event.key,
                    Key::Character(text) if matches!(text.as_str(), "j" | "k" | "J" | "K" | "x" | "w")
                ))
        {
            return;
        }
        if event.modifiers.ctrl
            && matches!(&event.key, Key::Character(text) if text.eq_ignore_ascii_case("k"))
        {
            let opening = !ui.command.get();
            ui.command.set(opening);
            if opening {
                ui.command_query.set(String::new());
                ui.command_selected.set(0);
                let search = ui.command_search;
                request_frame(move |_| search.focus());
            } else {
                root.focus();
            }
            return;
        }
        if ui.command.get() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.command.set(false);
                    root.focus();
                }
                Key::Named(NamedKey::ArrowDown) => move_command(session.clone(), ui, 1),
                Key::Named(NamedKey::ArrowUp) => move_command(session.clone(), ui, -1),
                Key::Named(NamedKey::Enter) => {
                    if let Some(action) = command_at(&session, ui) {
                        ui.command.set(false);
                        run_command(action, &session, ui, &layer);
                        ui.root.focus();
                    }
                }
                _ => {}
            }
            return;
        }
        if ui.search_focused.get() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.query.set(String::new());
                    session.search("");
                    ui.search_focused.set(false);
                    reset_scroll(ui);
                    root.focus();
                }
                Key::Named(NamedKey::Tab) | Key::Named(NamedKey::ArrowDown) => {
                    ui.search_focused.set(false);
                    root.focus();
                }
                Key::Named(NamedKey::Enter) => {
                    ui.search_focused.set(false);
                    root.focus();
                    if ui.detail.get().is_none()
                        && let Some(id) = selected_capture(&session, ui)
                    {
                        ui.detail.set(Some(id));
                    }
                }
                _ => {}
            }
            return;
        }
        if ui.status_open.get() && event.key == Key::Named(NamedKey::Escape) {
            ui.status_open.set(false);
            ui.status_hovered.set(false);
            ui.status_detail_open.set(false);
            ui.status_copied.set(false);
            return;
        }
        match &event.key {
            Key::Named(NamedKey::Escape) => {
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                    set_surface(&layer, false);
                } else if !ui.wiki_selection.get().is_empty() {
                    ui.wiki_selection.set(Vec::new());
                } else if !ui.query.get().is_empty() {
                    ui.query.set(String::new());
                    session.search("");
                    reset_scroll(ui);
                } else {
                    close_window();
                }
            }
            Key::Named(NamedKey::Enter) => {
                if ui.detail.get().is_none()
                    && let Some(id) = selected_capture(&session, ui)
                {
                    ui.detail.set(Some(id));
                    set_surface(&layer, true);
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 60.0);
                } else {
                    move_selection(&session, ui, 1);
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -60.0);
                } else {
                    move_selection(&session, ui, -1);
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 400.0);
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -400.0);
                }
            }
            Key::Named(NamedKey::Space) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 400.0);
                }
            }
            Key::Character(text)
                if (text == "J" || (text.eq_ignore_ascii_case("j") && event.modifiers.shift)) =>
            {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 300.0);
                } else {
                    move_selection(&session, ui, 5);
                }
            }
            Key::Character(text)
                if (text == "K" || (text.eq_ignore_ascii_case("k") && event.modifiers.shift)) =>
            {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -300.0);
                } else {
                    move_selection(&session, ui, -5);
                }
            }
            Key::Character(text) if text == "j" => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 60.0);
                } else {
                    move_selection(&session, ui, 1);
                }
            }
            Key::Character(text) if text == "x" && ui.detail.get().is_none() => {
                wiki_picker::toggle_current(&session, ui);
            }
            Key::Character(text) if text == "w" && ui.detail.get().is_none() => {
                wiki_picker::open(&session, ui);
            }
            Key::Character(text) if text == "k" => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -60.0);
                } else {
                    move_selection(&session, ui, -1);
                }
            }
            Key::Character(text)
                if (text == "L" || (text.eq_ignore_ascii_case("l") && event.modifiers.shift))
                    && ui.detail.get().is_none() =>
            {
                step_view(ui, true);
            }
            Key::Character(text)
                if (text == "H" || (text.eq_ignore_ascii_case("h") && event.modifiers.shift))
                    && ui.detail.get().is_none() =>
            {
                step_view(ui, false);
            }
            Key::Character(text) if text == "l" && !event.modifiers.shift => {
                if ui.detail.get().is_none()
                    && let Some(id) = selected_capture(&session, ui)
                {
                    ui.detail.set(Some(id));
                }
            }
            Key::Character(text) if text == "h" && !event.modifiers.shift => {
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                }
            }
            Key::Character(text) if text == "u" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                        .is_some_and(|capture| capture.archived)
                {
                    session.unarchive(&id);
                }
            }
            Key::Character(text) if text == "a" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    let archived = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                        .is_some_and(|capture| capture.archived);
                    if archived {
                        session.unarchive(&id);
                    } else {
                        session.archive(&id);
                    }
                    if ui.detail.get().is_some() {
                        ui.detail.set(None);
                        set_surface(&layer, false);
                    }
                }
            }
            Key::Character(text) if text == "p" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && let Some(capture) = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                {
                    session.pin(&id, !capture.pinned);
                }
            }
            Key::Character(text) if text == "P" && ui.detail.get().is_none() => {
                toggle_pin_filter(ui);
            }
            Key::Character(text) if text == "R" => {
                session.retry();
            }
            Key::Character(text) if text == "r" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    open_reply(ui, id);
                }
            }
            Key::Character(text) if text == "s" => {
                open_snooze(&session, ui);
            }
            Key::Character(text) if text == "d" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    ui.confirm_delete.set(false);
                    ui.confirm.set(Some(id));
                }
            }
            Key::Character(text)
                if text == "C" || (text.eq_ignore_ascii_case("c") && event.modifiers.shift) =>
            {
                if let Some(capture) = current_capture(&session, ui) {
                    copy_after_clipboard(copy_body(&capture));
                }
            }
            Key::Character(text) if text == "c" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && let Some(capture) = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                {
                    copy_text(copy_body(capture));
                }
            }
            Key::Character(text) if text == "y" => {
                if let Some(capture) = current_capture(&session, ui)
                    && let Some(photo_id) = capture.photo_id
                {
                    session.copy_photo(&photo_id);
                }
            }
            Key::Character(text) if text == "f" && ui.detail.get().is_none() => {
                step_view(ui, true);
            }
            Key::Character(text) if text == "1" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Snoozed);
            }
            Key::Character(text) if text == "2" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Inbox);
            }
            Key::Character(text) if text == "3" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Archived);
            }
            Key::Character(text) if text == "i" => {
                open_capture(ui);
            }
            Key::Character(text) if text == "?" => {
                ui.help.set(true);
            }
            Key::Character(text) if text == "m" => {
                open_process(&session, ui);
            }
            Key::Character(text) if text == "/" => {
                let search = ui.search;
                request_frame(move |_| search.focus());
            }
            _ => {}
        }
    })
}

pub(super) fn current_capture_id(session: &Session, ui: UiState) -> Option<String> {
    ui.detail.get().or_else(|| selected_capture(session, ui))
}

pub(super) fn selected_capture(session: &Session, ui: UiState) -> Option<String> {
    let model = session.model().get();
    let entries = filtered_entries(&model, &ui.query.get(), ui.filter.get(), now());
    let cursor = selected_index(&entries, ui.selected.get(), ui.selected_id.get().as_deref());
    match entries.get(cursor).map(|entry| entry.kind) {
        Some(EntryKind::Capture(capture)) => Some(capture.id.clone()),
        _ => None,
    }
}

pub(super) fn set_surface(_layer: &Rc<RefCell<Option<LayerHandle>>>, _detail: bool) {
    // The list and detail share one panel size. Resizing the layer mid-view
    // flickers on niri, so the surface never changes size.
}
pub(super) fn scroll_detail(ui: UiState, delta: f32) {
    let at = ui.detail_scroll.scroll_offset().y;
    ui.detail_scroll.scroll_to(0.0, (at + delta).max(0.0));
}

pub(super) fn reset_scroll(ui: UiState) {
    ui.scroll_y.set(0.0);
    ui.list.scroll_to(0.0, 0.0);
}

pub(super) fn move_selection(session: &Session, ui: UiState, delta: isize) {
    let model = session.model().get();
    let query = ui.query.get();
    let entries = filtered_entries(&model, &query, ui.filter.get(), now());
    let count = entries.len();
    if count == 0 {
        ui.selected.set(0);
        ui.selected_id.set(None);
        return;
    }
    let current = ui.selected.get().min(count - 1);
    let next = (current as isize + delta).clamp(0, count as isize - 1) as usize;
    ui.selected.set(next);
    ui.selected_id.set(entries.get(next).map(entry_key));
}

pub(super) fn surface(child: Div) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(child)
}

// ---------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------

pub(super) fn live_surface(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    install_status_notices(session, ui);
    let list_session = session.clone();
    let detail_session = session.clone();
    let list_layer = layer.clone();
    let detail_layer = layer.clone();
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(show(
            move || ui.detail.get().is_none(),
            move || live_panel(&list_session, ui, list_layer.clone()),
        ))
        .child(show(
            move || ui.detail.get().is_some(),
            move || detail_panel(&detail_session, ui, detail_layer.clone()),
        ))
}
