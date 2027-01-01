//! Split out of folio.rs for the Batch 1-2 mechanical module separation.

use super::*;

pub(super) fn error_view(title: &str, error: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(10.0_f32)
        .child(
            text(title.to_owned())
                .font_family(sans())
                .text_size(TYPE_H1)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        )
        .child(
            text(error.to_owned())
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        )
}

pub(super) fn empty_view() -> Div {
    div().pt(64.0_f32).child(
        text("ページがありません")
            .font_family(sans())
            .text_size(TYPE_BODY)
            .text_color(TEXT_MUTED),
    )
}

/// The same-title chooser (design.md §9). Candidates are told apart by their
/// excerpt, not by repeating the page name, and a row opens the page directly.
/// The overlay takes focus while it is open, so the editor behind it receives
/// no keys; Up/Down move the highlight, Space toggles the checkbox, Enter opens
/// the highlighted row and Esc dismisses. The checkbox normalizes the clicked
/// host-body link to `[[id:<hex>|<label>]]` as one undoable edit.
pub(super) fn chooser_view(state: &FolioState) -> View {
    let Some(chooser) = state.chooser.get() else {
        return div().into_view();
    };
    let (sans_family, mono_family) = super::super::fonts();
    let selected = state.chooser_selected.get();
    let always = state.chooser_always.get();
    let titles = state.current_display_titles();
    let mut rows = div().flex().flex_col().w_full().gap(8.0_f32);
    for (index, summary) in chooser.candidates.iter().enumerate() {
        let open_state = state.clone();
        let is_selected = index == selected;
        let excerpt = chooser_excerpt(&summary.excerpt, &titles, 3);
        let excerpt = if excerpt.trim().is_empty() {
            "（空のページ）".to_owned()
        } else {
            excerpt
        };
        // Snippet/code candidates use the mono face with tight line boxes;
        // prose pages use the body face with the mockup's taller line boxes.
        let is_code = summary.is_snippet()
            || summary.content_type == "code"
            || summary
                .kinds
                .iter()
                .any(|kind| kind == "snippet" || kind == "code")
            || summary
                .format
                .as_deref()
                .is_some_and(|format| !format.trim().is_empty())
            || summary
                .language
                .as_deref()
                .is_some_and(|language| !language.trim().is_empty());
        let (family, line_height) = if is_code {
            (mono_family.as_str(), LineHeight::Px(CHOOSER_LINE_CODE))
        } else {
            (sans_family.as_str(), LineHeight::Px(CHOOSER_LINE_PROSE))
        };
        let mut preview = div().flex().flex_col().w_full().gap(3.0_f32);
        for (line_index, line) in excerpt.lines().take(3).enumerate() {
            preview = preview.child(
                text(line.to_owned())
                    .font_family(family)
                    .text_size(TYPE_CAPTION)
                    .line_height(line_height)
                    .text_color(if line_index == 0 { TEXT } else { TEXT_MUTED }),
            );
        }
        rows = rows.child(
            div()
                .w_full()
                .px(12.0_f32)
                .py(12.0_f32)
                .rounded(RADIUS_CONTROL)
                .bg(if is_selected { SURFACE_HOVER } else { SURFACE })
                .cursor(CursorIcon::Pointer)
                .hover(move |style| {
                    if is_selected {
                        style.bg(SURFACE_HOVER)
                    } else {
                        style.bg(SURFACE_RAISED)
                    }
                })
                .on_click(move |event| {
                    event.stop_propagation();
                    open_state.choose_candidate(index);
                })
                .child(preview),
        );
    }
    let dismiss_close = state.clone();
    let close = div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            dismiss_close.chooser.set(None);
            dismiss_close.chooser_always.set(false);
            dismiss_close.focus_active_editor();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let head = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(6.0_f32)
        .child(
            div()
                .w_full()
                .h(28.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("同名のページがあります")
                        .font_family(sans_family.as_str())
                        .text_size(TYPE_CAPTION)
                        .text_color(TEXT_MUTED),
                )
                .child(close),
        )
        .child(
            text(chooser.title.clone())
                .font_family(sans_family.as_str())
                .text_size(TYPE_H2)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        );
    let toggle_state = state.clone();
    let checkbox = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .h(28.0_f32)
        .px(6.0_f32)
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| {
            access
                .role(Role::Checkbox)
                .label("今後もこのページを開く")
                .checked(always)
        })
        .on_click(move |event| {
            event.stop_propagation();
            let next = !toggle_state.chooser_always.get_untracked();
            toggle_state.chooser_always.set(next);
        })
        .child(
            icon(
                if always {
                    icons::CHECK_BOX
                } else {
                    icons::CHECK_BOX_OUTLINE_BLANK
                },
                16.0_f32,
            )
            .text_color(if always { ACCENT } else { TEXT_MUTED }),
        )
        .child(
            text("今後もこのページを開く")
                .font_family(sans_family.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    let footer = div().w_full().flex().flex_row().child(checkbox);
    let dismiss = state.clone();
    let key_state = state.clone();
    let overlay = state.chooser_overlay;
    let count = chooser.candidates.len();
    let view = div()
        .absolute()
        .left(0.0_f32)
        .top(0.0_f32)
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(SCRIM_FAINT)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.chooser.set(None);
            dismiss.chooser_always.set(false);
            dismiss.focus_active_editor();
        })
        .on_key_down(move |event| {
            // A modal chooser owns the keyboard: stopping the event here keeps
            // every key away from the editor and the shell behind it.
            event.stop_propagation();
            event.prevent_default();
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    key_state.chooser.set(None);
                    key_state.chooser_always.set(false);
                    key_state.focus_active_editor();
                }
                Key::Named(NamedKey::Enter) => {
                    let index = key_state
                        .chooser_selected
                        .get_untracked()
                        .min(count.saturating_sub(1));
                    key_state.choose_candidate(index);
                }
                Key::Named(NamedKey::Space) => {
                    let next = !key_state.chooser_always.get_untracked();
                    key_state.chooser_always.set(next);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let index = (key_state.chooser_selected.get_untracked() + 1)
                        .min(count.saturating_sub(1));
                    key_state.chooser_selected.set(index);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    let index = key_state.chooser_selected.get_untracked().saturating_sub(1);
                    key_state.chooser_selected.set(index);
                }
                _ => {}
            }
        })
        .child(
            div()
                .w(PANEL_WIDTH_CHOOSER)
                .bg(ELEVATED)
                .rounded(RADIUS_PANEL)
                .p(PANEL_PADDING)
                .flex()
                .flex_col()
                .gap(16.0_f32)
                .on_click(|event| event.stop_propagation())
                .child(head)
                .child(rows)
                .child(footer),
        )
        .into_view();
    // `into_view` has bound the ref; focus now so the overlay is the key target
    // from the next update on.
    overlay.focus();
    view
}

/// The full-screen attachment viewer (design.md §5.4): a scrim with the image
/// centered, the filename below it and a close button. Escape or a click on
/// the scrim closes it.
pub(super) fn lightbox_view(state: &FolioState) -> View {
    let Some(image) = state.lightbox.get() else {
        return div().into_view();
    };
    let (_sans, mono) = super::super::fonts();
    let close_state = state.clone();
    let click_state = state.clone();
    let key_state = state.clone();
    let overlay = node_ref();
    let close_button = div()
        .absolute()
        .right(24.0_f32)
        .top(40.0_f32)
        .size(LIGHTBOX_CLOSE)
        .rounded(RADIUS_CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .bg(SURFACE_RAISED)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_lightbox();
        })
        .child(icon(icons::CLOSE, 15.0_f32).text_color(TEXT_MUTED));
    let viewport = anti_webui::core::tree::with_doc(|document| {
        (
            document.scale.to_logical(document.viewport.width as f32),
            document.scale.to_logical(document.viewport.height as f32),
        )
    });
    let available = signal(viewport);
    let natural = image
        .width
        .zip(image.height)
        .filter(|(width, height)| *width > 0 && *height > 0);
    let mut picture = img(ImageSource::Bytes(image.bytes.clone()))
        .rounded(RADIUS_CONTROL)
        .on_click(|event| event.stop_propagation());
    match natural {
        Some((width, height)) => {
            let width = width as f32;
            let height = height as f32;
            picture = picture.dyn_style(move |mut style| {
                let (viewport_width, viewport_height) = available.get();
                let max_width = (viewport_width - 96.0).clamp(120.0, 1000.0);
                let max_height = (viewport_height - 140.0).clamp(120.0, 580.0);
                let (shown_width, shown_height) =
                    contain_size(width, height, max_width, max_height, true);
                if shown_width > 0.0 && shown_height > 0.0 {
                    style.width = Some(Length::Px(shown_width));
                    style.height = Some(Length::Px(shown_height));
                }
                style.max_width = Some(Length::Px(max_width));
                style.max_height = Some(Length::Px(max_height));
                style.object_fit = Some(ObjectFit::Contain);
                style
            });
        }
        None => {
            picture = picture
                .w_full()
                .max_w(1000.0_f32)
                .max_h(580.0_f32)
                .object_fit(ObjectFit::Contain);
        }
    }
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(16.0_f32)
        .bg(SCRIM_LIGHTBOX)
        .node_ref(overlay)
        .on_resized(move |width, height| {
            available.set_if_changed((width, height));
        })
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            click_state.close_lightbox();
        })
        .on_key_down(move |event| {
            event.stop_propagation();
            event.prevent_default();
            if event.key == Key::Named(NamedKey::Escape) {
                key_state.close_lightbox();
            }
        })
        .child(picture)
        .child(
            div()
                .h(30.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .px(12.0_f32)
                .rounded(RADIUS_CONTROL)
                .bg(SURFACE)
                .on_click(|event| event.stop_propagation())
                .child(
                    text(image.name)
                        .font_family(mono.as_str())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_FAINT),
                ),
        )
        .child(close_button)
        .into_view();
    overlay.focus();
    view
}
