use super::*;

pub(super) fn icon(symbol: &'static icons::Symbol, size: f32) -> Div {
    use std::collections::HashSet;
    thread_local! {
        static FONTS: RefCell<HashSet<*const u8>> = RefCell::new(HashSet::new());
    }
    if FONTS.with(|fonts| fonts.borrow_mut().insert(symbol.font.as_ptr())) {
        register_font_as(symbol.font, symbol.family).expect("the font of an icon");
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

