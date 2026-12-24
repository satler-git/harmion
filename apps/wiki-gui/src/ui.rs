//! Shared view primitives, iconography and typography helpers.
use super::*;

use crate::icons::Symbol;
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static ICON_FONTS: RefCell<HashSet<*const u8>> = RefCell::new(HashSet::new());
}

/// Lucide is one shared font. Each thread registers it once, however many
/// icons it draws.
pub(super) fn icon(symbol: &'static Symbol, size: f32) -> Div {
    if ICON_FONTS.with(|fonts| fonts.borrow_mut().insert(symbol.font.as_ptr())) {
        register_font_as(symbol.font, symbol.family).expect("the font of an icon");
    }
    div()
        .size(size)
        .flex_none()
        .font_family(symbol.family)
        .text_size(size)
        .line_height(LineHeight::Relative(1.0))
        .font_weight(FontWeight::NORMAL)
        .letter_spacing(0.0_f32)
        .text_align(TextAlign::Center)
        .select_none()
        .child(text(symbol.ch.to_string()))
}

pub(super) fn ui_text(label: impl Into<String>, size: f32, color: Color) -> Text {
    text(label.into())
        .font_family(sans())
        .text_size(size)
        .text_color(color)
}

pub(super) fn mono_text(label: impl Into<String>, size: f32, color: Color) -> Text {
    text(label.into())
        .font_family(mono())
        .text_size(size)
        .text_color(color)
}
