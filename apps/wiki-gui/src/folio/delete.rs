//! Split out of folio.rs for the Batch 1-2 mechanical module separation.

use super::*;

/// The delete confirmation (design.md §9): one warning icon, the target as a
/// plain title (never an input), and a modal that owns the keyboard.
pub(super) fn delete_view(state: &FolioState) -> View {
    if !state.delete_open.get() {
        return div().into_view();
    }
    let Some(target) = state.delete_target.get() else {
        return div().into_view();
    };
    let dismiss = state.clone();
    let scrim_dismiss = state.clone();
    let key_state = state.clone();
    let close_state = state.clone();
    let confirm_state = state.clone();
    let overlay = state.delete_overlay;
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
            close_state.close_delete();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(icon(icons::WARNING, 16.0_f32).text_color(DANGER))
                .child(
                    text("ページを削除")
                        .font_family(sans())
                        .text_size(TYPE_H3)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(TEXT),
                ),
        )
        .child(close_button);
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(header)
        .child(
            text(target.title)
                .font_family(sans())
                .text_size(TYPE_BODY)
                .text_color(TEXT),
        )
        .child(
            text("アプリ内では復元できません")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(DANGER),
        );
    if let Some(error) = state.delete_error.get() {
        content = content.child(
            text(error)
                .font_family(sans())
                .text_size(TYPE_DETAIL)
                .text_color(DANGER),
        );
    }
    let cancel = div()
        .h(30.0_f32)
        .px(14.0_f32)
        .rounded(RADIUS_ICON)
        .bg(SURFACE)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("キャンセル"))
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_delete();
        })
        .child(
            text("キャンセル")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        );
    let confirm = div()
        .h(30.0_f32)
        .px(14.0_f32)
        .rounded(RADIUS_ICON)
        .bg(DANGER)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .access(|access| access.role(Role::Button).label("削除"))
        .on_click(move |event| {
            event.stop_propagation();
            confirm_state.confirm_delete();
        })
        .child(
            text("削除")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(BG),
        );
    let buttons = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(8.0_f32)
        .child(cancel)
        .child(confirm);
    let panel = div()
        .w(PANEL_WIDTH_DELETE)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .p(PANEL_PADDING)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(content)
        .child(buttons);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .bg(SCRIM_SOFT)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            scrim_dismiss.close_delete();
        })
        .on_key_down(move |event| {
            event.stop_propagation();
            event.prevent_default();
            if event.key == Key::Named(NamedKey::Escape) {
                key_state.close_delete();
            }
        })
        .child(panel)
        .into_view();
    overlay.focus();
    view
}
