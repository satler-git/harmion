//! Local Lucide icon set for the GUI (one shared font, Unicode glyphs).
//!
//! Lucide is ISC licensed; see `assets/lucide-LICENSE.txt`. The font is
//! registered under one private family and drawn as text glyphs, the same
//! approach the app used with Material Symbols, so rendering and text layout
//! stay unchanged.

/// One glyph of the Lucide icon font.
#[derive(Clone, Copy)]
pub(crate) struct Symbol {
    pub font: &'static [u8],
    pub family: &'static str,
    pub ch: char,
}

pub(crate) const LUCIDE_FONT: &[u8] = include_bytes!("../assets/lucide.ttf");
const FAMILY: &str = "lucide-local";

/// Lucide `plus`.
pub(crate) const ADD: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e13d}',
};
/// Lucide `arrow-left`.
pub(crate) const ARROW_BACK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e048}',
};
/// Lucide `arrow-right`.
pub(crate) const ARROW_FORWARD: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e049}',
};
/// Lucide `ban`.
pub(crate) const BLOCK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e051}',
};
/// Lucide `calendar`.
pub(crate) const CALENDAR_MONTH: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e063}',
};
/// Lucide `calendar-check`.
pub(crate) const CALENDAR_TODAY: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e2b7}',
};
/// Lucide `arrow-up-right`.
pub(crate) const CALL_MADE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e04d}',
};
/// Lucide `check`.
pub(crate) const CHECK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e06c}',
};
/// Lucide `square-check`.
pub(crate) const CHECK_BOX: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e559}',
};
/// Lucide `square`.
pub(crate) const CHECK_BOX_OUTLINE_BLANK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e167}',
};
/// Lucide `circle-check`.
pub(crate) const CHECK_CIRCLE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e226}',
};
/// Lucide `chevron-left`.
pub(crate) const CHEVRON_LEFT: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e06e}',
};
/// Lucide `chevron-right`.
pub(crate) const CHEVRON_RIGHT: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e06f}',
};
/// Lucide `x`.
pub(crate) const CLOSE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e1b2}',
};
/// Lucide `cloud-off`.
pub(crate) const CLOUD_OFF: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e08d}',
};
/// Lucide `code`.
pub(crate) const CODE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e093}',
};
/// Lucide `copy`.
pub(crate) const CONTENT_COPY: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e09e}',
};
/// Lucide `trash-2`.
pub(crate) const DELETE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e18e}',
};
/// Lucide `file-text`.
pub(crate) const DESCRIPTION: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0cc}',
};
/// Lucide `pencil`.
pub(crate) const EDIT: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e1f9}',
};
/// Lucide `chevron-up`.
pub(crate) const EXPAND_LESS: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e070}',
};
/// Lucide `chevron-down`.
pub(crate) const EXPAND_MORE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e06d}',
};
/// Lucide `house`.
pub(crate) const HOME: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0f5}',
};
/// Lucide `history`.
pub(crate) const HISTORY: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e1f5}',
};
/// Lucide `network`.
pub(crate) const HUB: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e125}',
};
/// Lucide `info`.
pub(crate) const INFO: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0f9}',
};
/// Lucide `keyboard`.
pub(crate) const KEYBOARD: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e284}',
};
/// Lucide `command`.
pub(crate) const KEYBOARD_COMMAND_KEY: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e09a}',
};
/// Lucide `link`.
pub(crate) const LINK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e102}',
};
/// Lucide `unlink`.
pub(crate) const LINK_OFF: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e19c}',
};
/// Lucide `search`.
pub(crate) const MANAGE_SEARCH: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e151}',
};
/// Lucide `ellipsis`.
pub(crate) const MORE_HORIZ: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0b6}',
};
/// Lucide `file-plus-2`.
pub(crate) const NOTE_ADD: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0ca}',
};
/// Lucide `external-link`.
pub(crate) const OPEN_IN_NEW: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0b9}',
};
/// Lucide `image`.
pub(crate) const PHOTO: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e0f6}',
};
/// Lucide `circle-help`.
pub(crate) const QUESTION_MARK: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e082}',
};
/// Lucide `refresh-cw`.
pub(crate) const REFRESH: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e145}',
};
/// Lucide `clock`.
pub(crate) const SCHEDULE: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e087}',
};
/// Lucide `search`.
pub(crate) const SEARCH: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e151}',
};
/// Lucide `settings`.
pub(crate) const SETTINGS: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e154}',
};
/// Lucide `arrow-up-down`.
pub(crate) const SORT: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e37d}',
};
/// Lucide `tag`.
pub(crate) const TAG: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e17f}',
};
/// Lucide `list`.
pub(crate) const TOC: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e106}',
};
/// Lucide `panel-left`.
pub(crate) const VIEW_SIDEBAR: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e12a}',
};
/// Lucide `triangle-alert`.
pub(crate) const WARNING: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e193}',
};
/// Lucide `locate-fixed`.
pub(crate) const LOCATE_FIXED: &Symbol = &Symbol {
    font: LUCIDE_FONT,
    family: FAMILY,
    ch: '\u{e1db}',
};
