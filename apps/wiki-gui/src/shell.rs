use super::*;

pub(super) fn layout(state: &AppState) -> Div {
    drain_updates(state);
    let root = state.root;
    let key_state = state.clone();
    div()
        .w_full()
        .h_full()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(theme().page)
        .text_color(theme().text)
        .node_ref(root)
        .focusable()
        .on_resized({
            let state = state.clone();
            move |width, _| state.viewport.set(width)
        })
        .on_key_down(move |event| handle_key(&key_state, event))
        .child(dyn_view({
            let state = state.clone();
            move || toolbar(&state)
        }))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(0.0_f32)
                .child(
                    div()
                        .h_full()
                        .overflow_hidden()
                        .transition(Transition::ms(180))
                        .dyn_style({
                            let state = state.clone();
                            move |style| style.w(if state.sidebar_open.get() { 264.0 } else { 0.0 })
                        })
                        .child(dyn_view({
                            let state = state.clone();
                            move || sidebar(&state)
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(0.0_f32)
                        .h_full()
                        .flex()
                        .flex_row()
                        .justify_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w(0.0_f32)
                                .max_w(976.0_f32)
                                .h_full()
                                .flex()
                                .flex_row()
                                .child(dyn_view({
                                    let state = state.clone();
                                    move || editor_column(&state)
                                }))
                                .child(dyn_view({
                                    let state = state.clone();
                                    move || outline_column(&state)
                                })),
                        ),
                )
                .child(dyn_view({
                    let state = state.clone();
                    move || inspector_column(&state)
                })),
        )
        .child(outline_panel(state))
        .child(shelf(state))
        .child(dyn_view({
            let state = state.clone();
            move || status_bar(&state)
        }))
        .child(palette(state))
        .child(shortcuts_overlay(state))
        .child(toast_view(state))
}

pub(super) fn scroll_article(state: &AppState, delta: f32) {
    let article = state.article_ref;
    let current = article.scroll_offset().y;
    article.scroll_to(0.0, (current + delta).max(0.0));
}

pub(super) fn handle_key(state: &AppState, event: &KeyboardEvent) {
    let ctrl = event.modifiers.ctrl;
    let alt = event.modifiers.alt;
    if event.key == Key::Named(NamedKey::Escape) {
        if state.shortcuts.get_untracked() {
            event.prevent_default();
            state.shortcuts.set(false);
            return;
        }
        if state.outline_open.get_untracked() {
            event.prevent_default();
            state.outline_open.set(false);
            return;
        }
        if state.outline_keyboard.get_untracked() {
            event.prevent_default();
            state.outline_keyboard.set(false);
            return;
        }
        if state.palette.get_untracked().is_some() {
            event.prevent_default();
            state.close_palette();
            return;
        }
        if state.delete_armed.get_untracked() {
            event.prevent_default();
            state.delete_armed.set(false);
            return;
        }
        if state.inspector_visible.get_untracked() {
            event.prevent_default();
            state.inspector_visible.set(false);
            return;
        }
        if state.shelf_pinned.get_untracked() {
            event.prevent_default();
            state.shelf_pinned.set(false);
            return;
        }
        if state.tab_focus.get_untracked() {
            event.prevent_default();
            state.tab_focus.set(false);
            return;
        }
    }
    if state.shortcuts.get_untracked() {
        event.prevent_default();
        return;
    }
    if state.palette.get_untracked().is_some() {
        let length = state.results.get_untracked().len();
        if length > 0 && event.key == Key::Named(NamedKey::ArrowDown) {
            event.prevent_default();
            let index = (state.palette_selected.get_untracked() + 1).min(length - 1);
            state.palette_selected.set(index);
            return;
        }
        if length > 0 && event.key == Key::Named(NamedKey::ArrowUp) {
            event.prevent_default();
            let index = state.palette_selected.get_untracked().saturating_sub(1);
            state.palette_selected.set(index);
            return;
        }
        if event.key == Key::Named(NamedKey::Enter) {
            event.prevent_default();
            let index = state
                .palette_selected
                .get_untracked()
                .min(length.saturating_sub(1));
            if let Some(summary) = state.results.get_untracked().get(index) {
                state.open_summary(summary);
            }
            return;
        }
        // While the palette is open it owns the keyboard. Otherwise Ctrl+W et al. would
        // close a tab behind the search field the user is typing into.
        return;
    }
    if state.shortcuts.get_untracked() {
        if event.key.is_char('?') {
            event.prevent_default();
            state.shortcuts.set(false);
        }
        return;
    }
    if !ctrl && event.key.is_char('?') {
        event.prevent_default();
        state.shortcuts.set(true);
        return;
    }
    if ctrl && alt && (event.key.is_char('l') || event.key.is_char('L')) {
        event.prevent_default();
        if state.shelf_pinned.get_untracked() {
            state.shelf_pinned.set(false);
            state.shelf_dismissed.set(true);
        } else {
            state.shelf_dismissed.set(false);
            state.shelf_pinned.set(true);
        }
        return;
    }
    if ctrl && event.key == Key::Named(NamedKey::Tab) {
        event.prevent_default();
        let length = state.tabs.get_untracked().len();
        if length > 1 {
            let current = state.active_index();
            let next = if event.modifiers.shift {
                (current + length - 1) % length
            } else {
                (current + 1) % length
            };
            state.switch_tab(next);
            state.tab_focus.set(true);
        }
        return;
    }
    if !ctrl {
        if state.outline_open.get_untracked() || state.outline_keyboard.get_untracked() {
            let items = outline_key_items(state);
            if !items.is_empty() {
                match event.key {
                    Key::Named(NamedKey::ArrowDown) => {
                        event.prevent_default();
                        let next = (state.outline_active.get_untracked() + 1).min(items.len() - 1);
                        state.outline_active.set(next);
                        return;
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        event.prevent_default();
                        let next = state.outline_active.get_untracked().saturating_sub(1);
                        state.outline_active.set(next);
                        return;
                    }
                    Key::Named(NamedKey::Enter) => {
                        event.prevent_default();
                        let index = state.outline_active.get_untracked().min(items.len() - 1);
                        if let Some(item) = items.get(index) {
                            state.outline_active.set(index);
                            state.scroll_to_outline(index, item.line);
                            state.outline_open.set(false);
                            state.outline_keyboard.set(false);
                        }
                        return;
                    }
                    _ => {}
                }
            } else {
                state.outline_keyboard.set(false);
            }
        }
        // Arrow keys only navigate the 2-hop shelf while it is actually visible; otherwise
        // they scroll the article, so the page is readable without a pointer.
        let shelf_open =
            state.shelf_pinned.get_untracked() && !state.shelf_dismissed.get_untracked();
        if !shelf_open {
            let page = state
                .article_ref
                .logical_rect()
                .map(|rect| rect.height)
                .unwrap_or(0.0_f32);
            let step = (page * 0.82).max(120.0_f32);
            let delta = match event.key {
                Key::Named(NamedKey::Space) | Key::Named(NamedKey::PageDown) => Some(step),
                Key::Named(NamedKey::PageUp) => Some(-step),
                Key::Named(NamedKey::ArrowDown) => Some(56.0_f32),
                Key::Named(NamedKey::ArrowUp) => Some(-56.0_f32),
                Key::Named(NamedKey::Home) => Some(-f32::MAX),
                _ => None,
            };
            if let Some(delta) = delta {
                event.prevent_default();
                scroll_article(state, delta);
            }
            return;
        }
        let hops = state
            .active_workspace()
            .map(|workspace| workspace.links.two_hop)
            .unwrap_or_default();
        if !hops.is_empty() && event.key == Key::Named(NamedKey::ArrowDown) {
            event.prevent_default();
            let index = (state.next_selected.get_untracked() + 1).min(hops.len() - 1);
            state.next_selected.set(index);
            return;
        }
        if !hops.is_empty() && event.key == Key::Named(NamedKey::ArrowUp) {
            event.prevent_default();
            let index = state.next_selected.get_untracked().saturating_sub(1);
            state.next_selected.set(index);
            return;
        }
        if event.key == Key::Named(NamedKey::Enter) {
            let index = state
                .next_selected
                .get_untracked()
                .min(hops.len().saturating_sub(1));
            if let Some(hop) = hops.get(index) {
                event.prevent_default();
                state.open_summary(&hop.target);
            }
            return;
        }
        return;
    }
    if event.key.is_char('k') {
        event.prevent_default();
        state.open_palette(PaletteMode::Search);
    } else if event.key.is_char('p') {
        event.prevent_default();
        state.open_palette(PaletteMode::QuickOpen);
    } else if event.key.is_char('e') {
        event.prevent_default();
        state.open_editor();
    } else if event.key.is_char('n') {
        event.prevent_default();
        state.new_page();
    } else if event.key.is_char('i') {
        event.prevent_default();
        state.outline_open.set(false);
        state
            .inspector_visible
            .update(|visible| *visible = !*visible);
    } else if event.key.is_char('1') {
        event.prevent_default();
        state.outline_open.set(false);
        state.inspector.set(Inspector::Links);
        state.inspector_visible.set(true);
    } else if event.key.is_char('2') {
        event.prevent_default();
        state.outline_open.set(false);
        state.inspector.set(Inspector::Info);
        state.inspector_visible.set(true);
    } else if event.key.is_char('3') {
        event.prevent_default();
        state.inspector_visible.set(false);
        toggle_outline(state);
    } else if event.key.is_char('\\') {
        event.prevent_default();
        state.sidebar_open.update(|open| *open = !*open);
    } else if event.key.is_char('r') {
        event.prevent_default();
        state.refresh();
    } else if event.key.is_char('w') {
        event.prevent_default();
        let index = state.active_index();
        state.close_tab(index);
    } else if event.key.is_char('[') {
        event.prevent_default();
        state.back();
    } else if event.key.is_char(']') {
        event.prevent_default();
        state.forward();
    }
}
