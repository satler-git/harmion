//! Split out of folio.rs for the Batch 1-2 mechanical module separation.

use super::*;

/// The `Ctrl+I` page info popup (design.md §4.2 / inspector.elyx): title,
/// editable `user.*` properties, add form, metadata footer and delete entry.
pub(super) fn info_view(state: &FolioState) -> View {
    if !state.info_open.get() {
        return div().into_view();
    }
    let dismiss = state.clone();
    let key_state = state.clone();
    let close_state = state.clone();
    let overlay = state.info_overlay;
    let content_state = state.clone();
    let id_copied = signal(false);
    let id_view = dyn_view(move || {
        let Some(id) = content_state.active_id() else {
            return div().into_view();
        };
        let Some(_buffer) = content_state.buffer(&id) else {
            return div().into_view();
        };
        let id_copy_label = short_content_id(&id);
        let copy_button = id_copy_button(id.clone(), id_copied, 28.0_f32);
        div()
            .w_full()
            .min_h(28.0_f32)
            .flex()
            .flex_row()
            .items_center()
            .gap(12.0_f32)
            .child(
                text("ID")
                    .font_family(mono())
                    .text_size(TYPE_DETAIL)
                    .text_color(TEXT_MUTED)
                    .w(120.0_f32),
            )
            .child(
                text(id_copy_label)
                    .font_family(mono())
                    .text_size(TYPE_DETAIL)
                    .text_color(TEXT)
                    .select_text()
                    .overflow_clip()
                    .flex_1()
                    .min_w(0.0_f32),
            )
            .child(copy_button)
            .into_view()
    });

    let props_state = state.clone();
    let props_list = dyn_view(move || {
        let Some(id) = props_state.active_id() else {
            return div().into_view();
        };
        let Some(buffer) = props_state.buffer(&id) else {
            return div().into_view();
        };
        let info = buffer.info.get();
        let editing = props_state.property_edit_key.get();
        let attributes: Vec<Attribute> = info
            .attributes
            .iter()
            .filter(|attribute| is_visible_property(&attribute.namespace, &attribute.key))
            .cloned()
            .collect();
        let mut list = div().w_full().flex().flex_col().gap(2.0_f32);
        for attribute in attributes {
            let key = attribute.key.clone();
            let display_value = info_attribute_value(&attribute.value);
            let editing_this = editing.as_deref() == Some(key.as_str());
            let row_state = props_state.clone();
            let row_key = key.clone();
            let value_view = if editing_this {
                let input_state = props_state.clone();
                let input_key = key.clone();
                let focus_state = props_state.clone();
                let focus_key = key.clone();
                let key_input = text_input()
                    .value(props_state.property_edit_draft)
                    .node_ref(props_state.property_edit_input)
                    .select_text()
                    .w_full()
                    .h(28.0_f32)
                    .px(8.0_f32)
                    .bg(BG)
                    .border(1.0_f32)
                    .border_color(ACCENT)
                    .rounded(6.0_f32)
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT)
                    .caret_color(CARET)
                    .on_key_down(move |event| {
                        if focused_editor_in_preedit() {
                            return;
                        }
                        match event.key {
                            Key::Named(NamedKey::Enter) => {
                                event.prevent_default();
                                event.stop_propagation();
                                input_state.commit_property_edit(&input_key);
                            }
                            Key::Named(NamedKey::Escape) => {
                                event.prevent_default();
                                event.stop_propagation();
                                input_state.cancel_property_edit();
                            }
                            _ => {}
                        }
                    })
                    .on_input({
                        let error = props_state.property_error;
                        move |_| {
                            if error.get_untracked().is_some() {
                                error.set(None);
                            }
                        }
                    })
                    .on_focus_change(move |focused| {
                        if !focused {
                            focus_state.blur_property_edit(&focus_key);
                        }
                    });
                let input_ref = props_state.property_edit_input;
                let caret_state = props_state.clone();
                after_layout(move || {
                    if let Some(id) = input_ref.get() {
                        let key = caret_state.property_edit_key.get_untracked();
                        if key.is_some() {
                            anti_webui::core::tree::with_doc(|document| {
                                if let Some(edit) = document
                                    .get_mut(id)
                                    .and_then(anti_webui::core::tree::Node::edit_mut)
                                {
                                    let end = edit.text.len();
                                    edit.anchor = end;
                                    edit.focus = end;
                                    edit.scroll_to_caret = true;
                                }
                            });
                            input_ref.focus();
                        }
                    }
                });
                div()
                    .flex_1()
                    .min_w(0.0_f32)
                    .h(32.0_f32)
                    .p(2.0_f32)
                    .rounded(8.0_f32)
                    .bg(ACCENT.with_alpha(0.30_f32))
                    .child(key_input)
                    .into_view()
            } else {
                let click_state = props_state.clone();
                let click_key = key.clone();
                div()
                    .flex_1()
                    .min_w(0.0_f32)
                    .h(32.0_f32)
                    .flex()
                    .items_center()
                    .cursor(CursorIcon::Text)
                    .on_click(move |event| {
                        event.stop_propagation();
                        click_state.start_property_edit(&click_key);
                    })
                    .child(
                        text(display_value)
                            .font_family(sans())
                            .text_size(TYPE_SMALL)
                            .text_color(TEXT)
                            .select_text()
                            .w_full()
                            .overflow_clip(),
                    )
                    .into_view()
            };
            let delete_button = property_delete_button(&props_state, &key);
            let row = div()
                .w_full()
                .h(32.0_f32)
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .rounded(6.0_f32)
                .focusable()
                .hover(|style| style.bg(SURFACE_HOVER))
                .on_key_down(move |event| {
                    if focused_editor_in_preedit() {
                        return;
                    }
                    if event.key == Key::Named(NamedKey::Enter) {
                        event.prevent_default();
                        event.stop_propagation();
                        row_state.start_property_edit(&row_key);
                    }
                })
                .child(
                    text(key)
                        .font_family(mono())
                        .text_size(TYPE_DETAIL)
                        .text_color(TEXT_MUTED)
                        .w(112.0_f32)
                        .flex_none()
                        .overflow_clip(),
                )
                .child(value_view)
                .child(delete_button);
            list = list.child(row);
        }
        list.into_view()
    });

    let key_input_state = state.clone();
    let key_input_error = state.property_error;
    let key_input = text_input()
        .value(state.property_new_key)
        .node_ref(state.property_new_key_input)
        .select_text()
        .w(132.0_f32)
        .flex_none()
        .h(28.0_f32)
        .px(8.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .font_family(sans())
        .text_size(TYPE_DETAIL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("名前")
        .on_input(move |_| {
            if key_input_error.get_untracked().is_some() {
                key_input_error.set(None);
            }
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) {
                event.prevent_default();
                event.stop_propagation();
                key_input_state.property_new_value_input.focus();
            }
        });
    let value_input_state = state.clone();
    let value_input_error = state.property_error;
    let value_input = text_input()
        .value(state.property_new_value)
        .node_ref(state.property_new_value_input)
        .select_text()
        .flex_1()
        .min_w(0.0_f32)
        .h(28.0_f32)
        .px(8.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .font_family(sans())
        .text_size(TYPE_DETAIL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("値")
        .on_input(move |_| {
            if value_input_error.get_untracked().is_some() {
                value_input_error.set(None);
            }
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) {
                event.prevent_default();
                event.stop_propagation();
                value_input_state.add_user_property();
            }
        });
    let add_state = state.clone();
    let add_enabled = state.property_new_key;
    let add_button = div()
        .w(64.0_f32)
        .h(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .bg(SURFACE_HOVER)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .cursor(CursorIcon::Pointer)
        .access(|access| access.role(Role::Button).label("追加"))
        .dyn_style(move |style| {
            let enabled = normalize_user_property_key(&add_enabled.get()).is_some();
            style.opacity(if enabled { 1.0_f32 } else { 0.45_f32 })
        })
        .on_click(move |event| {
            event.stop_propagation();
            add_state.add_user_property();
        })
        .child(
            text("追加")
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT),
        );
    let add_form = div()
        .w_full()
        .h(32.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .child(key_input)
        .child(value_input)
        .child(add_button);
    let error_state = state.clone();
    let error = dyn_view(move || match error_state.property_error.get() {
        Some(message) => text(message)
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(DANGER)
            .w_full()
            .into_view(),
        None => div().into_view(),
    });
    let props_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(8.0_f32)
        .child(
            text("プロパティ")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        )
        .child(props_list)
        .child(div().w_full().h(1.0_f32).flex_none().bg(HAIRLINE))
        .child(add_form)
        .child(error);
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(id_view)
        .child(props_section);

    let close_button = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_info();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let title_state = state.clone();
    let title = dyn_view(move || {
        let title = title_state
            .active_id()
            .and_then(|id| {
                title_state
                    .tabs
                    .get()
                    .into_iter()
                    .find(|tab| tab.id == id)
                    .map(|tab| tab.title)
            })
            .unwrap_or_default();
        text(title)
            .font_family(sans())
            .text_size(TYPE_H1)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .into_view()
    });
    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(title)
        .child(close_button);
    let delete_state = state.clone();
    let delete_action = div()
        .h(28.0_f32)
        .px(8.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("ページを削除"))
        .on_click(move |event| {
            event.stop_propagation();
            delete_state.open_delete();
        })
        .child(icon(icons::DELETE, 15.0_f32).text_color(DANGER))
        .child(
            text("ページを削除")
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER),
        );
    let meta_state = state.clone();
    let meta = dyn_view(move || {
        let Some(id) = meta_state.active_id() else {
            return div().into_view();
        };
        let Some(buffer) = meta_state.buffer(&id) else {
            return div().into_view();
        };
        let info = buffer.info.get();
        let settings = meta_state.resolved_settings.get_untracked();
        let updated = minute_label(info.updated_at, &settings).unwrap_or_else(|| {
            if info.updated.trim().is_empty() {
                "—".to_owned()
            } else {
                info.updated.clone()
            }
        });
        let created = minute_label(info.created_at, &settings).unwrap_or_else(|| {
            if info.created.trim().is_empty() {
                "—".to_owned()
            } else {
                info.created.clone()
            }
        });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(14.0_f32)
            .child(info_meta_item("更新", &updated))
            .child(info_meta_item("作成", &created))
            .into_view()
    });
    let footer = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(meta)
        .child(delete_action);
    let panel = div()
        .w(PANEL_WIDTH_INFO)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow(BoxShadow {
            offset_x: 0.0_f32,
            offset_y: 18.0_f32,
            blur: 44.0_f32,
            spread: 0.0_f32,
            color: Color::from_rgba(0x000000aa),
            inset: false,
        })
        .p(PANEL_PADDING)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(content)
        .child(footer);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_start()
        .justify_center()
        .pt(180.0_f32)
        .bg(SCRIM)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_info();
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if focused_text_input() {
                if event.key == Key::Named(NamedKey::Tab) {
                    // Keep Tab inside the modal input instead of letting the
                    // shell's focus traversal move behind the popup.
                    event.prevent_default();
                    event.stop_propagation();
                    return;
                }
                if !event.repeat
                    && (event.key == Key::Named(NamedKey::Escape) || is_info_toggle_key(event))
                {
                    event.stop_propagation();
                    event.prevent_default();
                    key_state.close_info();
                }
                return;
            }
            // A modal popup owns the keyboard: stop and prevent every key so
            // nothing leaks to the editor, the shell or the host defaults.
            event.stop_propagation();
            event.prevent_default();
            if !event.repeat
                && (event.key == Key::Named(NamedKey::Escape) || is_info_toggle_key(event))
            {
                key_state.close_info();
            }
        })
        .child(panel)
        .into_view();
    overlay.focus();
    view
}

fn property_delete_button(state: &FolioState, key: &str) -> Div {
    let hovered = signal(false);
    let focused = signal(false);
    let click_state = state.clone();
    let click_key = key.to_owned();
    let hover_state = hovered;
    let focus_state = focused;
    div()
        .size(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .focusable()
        .access({
            let label = format!("{key} を削除");
            move |access| access.role(Role::Button).label(label.clone())
        })
        .on_hover(move |inside| hover_state.set(inside))
        .on_focus_change(move |is_focused| focus_state.set(is_focused))
        .dyn_style(move |style| {
            if hovered.get() || focused.get() {
                style.bg(SURFACE_HOVER)
            } else {
                style
            }
        })
        .on_click(move |event| {
            event.stop_propagation();
            click_state.delete_user_property(&click_key);
        })
        .child(
            icon(icons::DELETE, 13.0_f32)
                .dyn_style(move |style| {
                    style.text_color(if hovered.get() || focused.get() {
                        DANGER
                    } else {
                        TEXT_FAINT
                    })
                })
                .text_color(TEXT_FAINT),
        )
}

fn info_meta_item(label: &str, value: &str) -> Div {
    div().flex().flex_row().items_center().child(
        text(format!("{label} {value}"))
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(TEXT_MUTED),
    )
}

pub(super) fn info_attribute_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) if text.is_empty() => "—".to_owned(),
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => "—".to_owned(),
        other => other.to_string(),
    }
}

/// The editable text form of a `user.*` value. Strings stay verbatim (an
/// empty string opens an empty field), Null is empty, other JSON is rendered.
pub(super) fn user_attribute_edit_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Normalize the add form's name: trim, drop one leading `user.`, trim again.
/// Returns `None` for an empty or control-character name.
pub(super) fn normalize_user_property_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("user.").unwrap_or(trimmed).trim();
    if stripped.is_empty() || stripped.chars().any(char::is_control) {
        None
    } else {
        Some(stripped.to_owned())
    }
}
