use super::*;

pub(super) fn icon(symbol: &'static icons::Symbol, size: f32) -> Div {
    use std::collections::HashMap;
    thread_local! {
        static FONTS: RefCell<HashMap<*const u8, bool>> = RefCell::new(HashMap::new());
    }
    let available = FONTS.with(|fonts| {
        if let Some(available) = fonts.borrow().get(&symbol.font.as_ptr()) {
            return *available;
        }
        let available = register_font_as(symbol.font, symbol.family).is_ok();
        fonts.borrow_mut().insert(symbol.font.as_ptr(), available);
        available
    });
    if !available {
        // Without the icon font the character would draw as a missing-glyph
        // box; leave the space empty instead of taking the HUD down.
        return div().size(size).flex_none();
    }
    div()
        .size(size)
        .flex_none()
        .font_family(symbol.family)
        .text_size(size)
        .line_height(LineHeight::Relative(1.0))
        .text_align(TextAlign::Center)
        .select_none()
        .child(text(symbol.ch.to_string()))
}

pub(super) fn ui_text(label: impl Into<String>, size: f32, color: u32) -> Text {
    text(label.into())
        .font_family(SANS)
        .text_size(size)
        .text_color(rgb(color))
}

pub(super) fn mono_text(label: impl Into<String>, size: f32, color: u32) -> Text {
    text(label.into())
        .font_family(MONO)
        .text_size(size)
        .text_color(rgb(color))
}
