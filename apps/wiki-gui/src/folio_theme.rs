//! Color tokens from docs/apps/folio/design.md §10.1.
//!
//! AntiWebUI has no global theme tokens, so the reworked shell imports these
//! constants directly. The values are the sRGB equivalents of the OKLCH tokens.

use anti_webui::prelude::{Color, Theme, rgba};

pub(crate) const CANVAS: Color = Color::from_rgb(0x08080a);
pub(crate) const BG: Color = Color::from_rgb(0x0c0c0f);
pub(crate) const CODE_BG: Color = Color::from_rgb(0x141419);
pub(crate) const SURFACE: Color = Color::from_rgb(0x18191f);
pub(crate) const SURFACE_RAISED: Color = Color::from_rgb(0x1f2027);
pub(crate) const ELEVATED: Color = Color::from_rgb(0x1f2027);
pub(crate) const SURFACE_HOVER: Color = Color::from_rgb(0x282934);
pub(crate) const SELECTION: Color = Color::from_rgb(0x34354c);
pub(crate) const HAIRLINE: Color = Color::from_rgb(0x25262b);
pub(crate) const HAIRLINE_STRONG: Color = Color::from_rgb(0x323239);
pub(crate) const TEXT: Color = Color::from_rgb(0xdddde2);
pub(crate) const TEXT_MUTED: Color = Color::from_rgb(0x9d9ea5);
pub(crate) const TEXT_FAINT: Color = Color::from_rgb(0x707177);
pub(crate) const ACCENT: Color = Color::from_rgb(0xa3a6da);
pub(crate) const ACCENT_QUIET: Color = Color::from_rgb(0x1e1f2f);
pub(crate) const MISSING: Color = Color::from_rgb(0x878892);
pub(crate) const DANGER: Color = Color::from_rgb(0xd88383);
pub(crate) const SYNTAX_KEY: Color = Color::from_rgb(0xc0abe9);
pub(crate) const SYNTAX_STRING: Color = Color::from_rgb(0x94cf9f);
pub(crate) const SYNTAX_NUMBER: Color = Color::from_rgb(0xe7bc81);
pub(crate) const SYNTAX_COMMENT: Color = Color::from_rgb(0x6f707d);

// Modal scrims. Elyx draws the calendar/palette scrim at rgb(5.098%, 5.098%,
// 6.2745%) with opacity 0.74 and the inspector scrim as the bg at 0.5. The
// existing shell used slightly different values per surface; keep those looks
// as named tokens instead of hardcoding RGBA in the views.
pub(crate) const SCRIM: Color = rgba(0x0d0d10bd);
pub(crate) const SCRIM_SOFT: Color = rgba(0x0c0c0f80);
pub(crate) const SCRIM_FAINT: Color = rgba(0x08080acc);
pub(crate) const SCRIM_POPOVER: Color = rgba(0x0c0c0fbf);
/// Lightbox scrim: nearly opaque so the page behind does not read as
/// part of the enlarged picture.
pub(crate) const SCRIM_LIGHTBOX: Color = rgba(0x08080afc);

/// The AntiWebUI widget theme for the reworked shell, built from the same tokens.
///
/// Legacy widgets read this through [`set_theme`] in the `--folio-shell` branch; the
/// legacy shell keeps its own theme.
pub(crate) fn theme() -> Theme {
    Theme {
        page: BG,
        surface: SURFACE,
        surface_muted: SURFACE_RAISED,
        overlay: ELEVATED,
        hover: SURFACE_HOVER,
        pressed: SELECTION,
        selected: ACCENT_QUIET,
        text: TEXT,
        text_muted: TEXT_MUTED,
        text_disabled: TEXT_FAINT,
        on_accent: BG,
        border: HAIRLINE,
        border_strong: HAIRLINE_STRONG,
        accent: ACCENT,
        accent_hover: ACCENT,
        accent_pressed: ACCENT,
        accent_text: ACCENT,
        accent_muted: ACCENT_QUIET,
        success: SYNTAX_STRING,
        success_muted: SURFACE_RAISED,
        success_text: SYNTAX_STRING,
        warning: SYNTAX_NUMBER,
        warning_muted: SURFACE_RAISED,
        warning_text: SYNTAX_NUMBER,
        danger: DANGER,
        danger_hover: DANGER,
        danger_pressed: DANGER,
        danger_muted: SURFACE_RAISED,
        danger_text: DANGER,
        focus_ring: rgba(0xa3a6dab3),
        field_focus_ring: rgba(0xa3a6da59),
        tooltip: ELEVATED,
        on_tooltip: TEXT,
        scrim: rgba(0x08080aa6),
        text_selection: rgba(0x34354ccc),
        scrollbar: rgba(0x70717766),
    }
}
