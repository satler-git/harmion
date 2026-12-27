//! Color tokens from docs/apps/folio/design.md §10.1.
//!
//! AntiWebUI has no global theme tokens, so the reworked shell imports these
//! constants directly. The values are the sRGB equivalents of the OKLCH tokens.

use anti_webui::prelude::{Color, Theme, rgba};

pub(crate) const BG: Color = Color::from_rgb(0x0c0c0f);
pub(crate) const CODE_BG: Color = Color::from_rgb(0x141419);
/// Inline code sits a touch lighter than a code block so it separates from
/// body text without becoming a loud chip.
pub(crate) const INLINE_CODE_BG: Color = Color::from_rgb(0x22232c);
pub(crate) const INLINE_CODE_TEXT: Color = Color::from_rgb(0xd0d2de);
pub(crate) const SURFACE: Color = Color::from_rgb(0x18191f);
pub(crate) const SURFACE_RAISED: Color = Color::from_rgb(0x1f2027);
/// Palettes, dialogs and popovers. One lightness step above `SURFACE_RAISED`
/// so a raised control or hover row never disappears into its panel.
pub(crate) const ELEVATED: Color = Color::from_rgb(0x23232c);
pub(crate) const SURFACE_HOVER: Color = Color::from_rgb(0x282934);
pub(crate) const SELECTION: Color = Color::from_rgb(0x34354c);
pub(crate) const HAIRLINE: Color = Color::from_rgb(0x25262b);
pub(crate) const HAIRLINE_STRONG: Color = Color::from_rgb(0x323239);
/// Finder control edges (button outlines, segment dividers and unfocused
/// fields). One step brighter than `HAIRLINE_STRONG` so they stay visible on
/// the `ELEVATED` bar and `BG` fields instead of sinking into them.
pub(crate) const CONTROL_BORDER: Color = Color::from_rgb(0x62636a);
/// Horizontal rule (`---`) stroke: 1.5px, between a hairline and the 2px
/// indent guides, so a divider reads clearly without matching the guides.
pub(crate) const HORIZONTAL_RULE_WIDTH: f32 = 1.5;
pub(crate) const TEXT: Color = Color::from_rgb(0xdddde2);
pub(crate) const TEXT_MUTED: Color = Color::from_rgb(0x9d9ea5);
pub(crate) const TEXT_FAINT: Color = Color::from_rgb(0x707177);
pub(crate) const ACCENT: Color = Color::from_rgb(0xa3a6da);
pub(crate) const ACCENT_QUIET: Color = Color::from_rgb(0x1e1f2f);
/// Caret color: a bright accent tint that separates the caret from body text
/// while keeping it quieter than pure white.
pub(crate) const CARET: Color = Color::from_rgb(0xd6d8ff);
pub(crate) const MISSING: Color = Color::from_rgb(0x878892);
/// Unresolved body links sit closer to the body color than the link-panel
/// grey so they read as quiet text rather than an error.
pub(crate) const MISSING_BODY: Color = Color::from_rgb(0x9d9ba4);
pub(crate) const DANGER: Color = Color::from_rgb(0xd88383);
/// Success and warning accents used by the shared widget theme. They are UI
/// status colors, not the code syntax palette (which lives in `syntax.rs`).
pub(crate) const SUCCESS: Color = Color::from_rgb(0x94cf9f);
pub(crate) const WARNING: Color = Color::from_rgb(0xe7bc81);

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
/// The theme-level scrim used by shared widgets. Kept separate from the
/// view-specific `SCRIM_*` constants so the widget theme does not shift.
pub(crate) const SCRIM_THEME: Color = rgba(0x08080aa6);
pub(crate) const FOCUS_RING: Color = rgba(0xa3a6dab3);
pub(crate) const FIELD_FOCUS_RING: Color = rgba(0xa3a6da59);
pub(crate) const TEXT_SELECTION_SOFT: Color = rgba(0x34354ccc);
/// In-page find: quiet marks for every match and a stronger tint for the
/// active one, both over body text.
pub(crate) const FIND_MATCH: Color = rgba(0xa3a6da38);
pub(crate) const FIND_ACTIVE: Color = rgba(0xa3a6daa0);
pub(crate) const SCROLLBAR: Color = rgba(0x70717766);
/// Nested page-embed bracket (`[`) at rest and while its own editor is focused.
pub(crate) const EMBED_BRACKET: Color = rgba(0x707177b3);
pub(crate) const EMBED_BRACKET_FOCUS: Color = rgba(0xa3a6dae6);

// Shape scale. `RADIUS_TILE` is the 7px tile for tabs, sort buttons and
// calendar cells: 6px looks too tight and 8px too round at their small size.
pub(crate) const RADIUS_PANEL: f32 = 12.0;
pub(crate) const BLOCK_RADIUS: f32 = 10.0;
pub(crate) const RADIUS_CONTROL: f32 = 8.0;
pub(crate) const RADIUS_TILE: f32 = 7.0;
pub(crate) const RADIUS_ICON: f32 = 6.0;
pub(crate) const RADIUS_ACTION: f32 = 5.0;
pub(crate) const RADIUS_TINY: f32 = 4.0;
pub(crate) const RADIUS_ROUND: f32 = 3.0;
pub(crate) const RADIUS_DOT: f32 = 2.0;

// Hit targets and control heights (design.md §10.3: hit area at least 28px).
pub(crate) const HIT_TARGET: f32 = 28.0;
pub(crate) const ICON_BUTTON: f32 = 36.0;
pub(crate) const LIGHTBOX_CLOSE: f32 = 32.0;

// Panel widths and padding of the Folio overlays.
pub(crate) const PANEL_WIDTH_CHOOSER: f32 = 560.0;
pub(crate) const PANEL_WIDTH_INFO: f32 = 520.0;
pub(crate) const PANEL_WIDTH_DELETE: f32 = 420.0;
pub(crate) const PANEL_WIDTH_PALETTE: f32 = 680.0;
pub(crate) const PANEL_PADDING: f32 = 20.0;

// Calendar geometry. The panel height is derived from these steps rather than
// carrying a magic `94px` base.
pub(crate) const CALENDAR_WIDTH: f32 = 340.0;
pub(crate) const CALENDAR_PADDING: f32 = 14.0;
pub(crate) const CALENDAR_HEADER_HEIGHT: f32 = 32.0;
pub(crate) const CALENDAR_WEEKDAY_WIDTH: f32 = 44.0;
pub(crate) const CALENDAR_WEEKDAY_HEIGHT: f32 = 18.0;
pub(crate) const CALENDAR_CELL_WIDTH: f32 = 44.0;
pub(crate) const CALENDAR_CELL_HEIGHT: f32 = 38.0;
pub(crate) const CALENDAR_WEEK_GAP: f32 = 8.0;
pub(crate) const CALENDAR_PANEL_GAP: f32 = 8.0;
pub(crate) const CALENDAR_HEADER_GAP: f32 = 2.0;
pub(crate) const CALENDAR_CELL_GAP: f32 = 3.0;
pub(crate) const CALENDAR_DOT_SIZE: f32 = 4.0;
pub(crate) const CALENDAR_MONTH_MIN_WIDTH: f32 = 112.0;

// Page-embed geometry (design.md §5.3, Variant 1 revised).
pub(crate) const EMBED_CAP_HEIGHT: f32 = 40.0;
/// Depth 3 is read-only and uses the compact 36px cap.
pub(crate) const EMBED_CAP_HEIGHT_READ_ONLY: f32 = 36.0;
pub(crate) const EMBED_BODY_PAD_TOP: f32 = 8.0;
pub(crate) const EMBED_BODY_PAD_BOTTOM: f32 = 12.0;
pub(crate) const EMBED_BODY_LINE_GAP: f32 = 3.0;
pub(crate) const EMBED_TITLE_GAP: f32 = 6.0;
/// Width reserved at the column's left edge when the window has no free
/// margin for the three bracket columns.
pub(crate) const EMBED_BRACKET_GUTTER: f32 = 24.0;
pub(crate) const EMBED_BRACKET_PITCH: f32 = 8.0;
pub(crate) const EMBED_BRACKET_RETURN: f32 = 8.0;
pub(crate) const EMBED_BRACKET_WIDTH: f32 = 2.0;

// Type scale shared by the reworked shell (tokens/type.elyx mirrors the
// common steps; the extra detail/embed steps are recorded in design.md).
pub(crate) const TYPE_DISPLAY: f32 = 30.0;
pub(crate) const TYPE_H1: f32 = 24.0;
pub(crate) const TYPE_H2: f32 = 19.0;
pub(crate) const TYPE_H3: f32 = 16.0;
pub(crate) const TYPE_BODY: f32 = 15.0;
pub(crate) const TYPE_SMALL: f32 = 13.0;
pub(crate) const TYPE_LABEL: f32 = 11.0;
pub(crate) const TYPE_CAPTION: f32 = 12.0;
pub(crate) const TYPE_DETAIL: f32 = 12.5;
pub(crate) const TYPE_MICRO: f32 = 10.0;
pub(crate) const TYPE_CARD_TITLE: f32 = 16.0;
pub(crate) const TYPE_CARD_EXCERPT: f32 = 11.5;
pub(crate) const TYPE_EMBED_TITLE: f32 = 14.0;
pub(crate) const TYPE_CODE_EDITOR: f32 = 13.5;
pub(crate) const TYPE_EMBED_BODY: f32 = 14.0;
pub(crate) const TYPE_INLINE_CODE: f32 = 14.0;

pub(crate) const LINE_BODY: f32 = 1.75;
pub(crate) const LINE_CODE: f32 = 1.45;
pub(crate) const LINE_CODE_EDITOR: f32 = 1.55;
pub(crate) const LINE_EMBED: f32 = 1.6;
pub(crate) const LINE_EMBED_BODY: f32 = 1.65;
pub(crate) const LINE_TITLE: f32 = 1.4;
pub(crate) const LINE_EXCERPT: f32 = 1.45;
pub(crate) const LINE_CALENDAR: f32 = 1.0;
pub(crate) const CHOOSER_LINE_CODE: f32 = 17.0;
pub(crate) const CHOOSER_LINE_PROSE: f32 = 24.0;

/// The AntiWebUI widget theme for the Folio shell, built from the same tokens.
///
/// `main` applies this at startup. The legacy shell and its separate theme were
/// removed on 2026-12-24.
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
        success: SUCCESS,
        success_muted: SURFACE_RAISED,
        success_text: SUCCESS,
        warning: WARNING,
        warning_muted: SURFACE_RAISED,
        warning_text: WARNING,
        danger: DANGER,
        danger_hover: DANGER,
        danger_pressed: DANGER,
        danger_muted: SURFACE_RAISED,
        danger_text: DANGER,
        focus_ring: FOCUS_RING,
        field_focus_ring: FIELD_FOCUS_RING,
        tooltip: ELEVATED,
        on_tooltip: TEXT,
        scrim: SCRIM_THEME,
        text_selection: TEXT_SELECTION_SOFT,
        scrollbar: SCROLLBAR,
    }
}
