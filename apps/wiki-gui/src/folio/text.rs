//! Pure text-fitting helpers for the Folio shell.

/// Truncate to `max` characters and append an ellipsis only when something
/// was removed. Character-based so Japanese titles and excerpts are not cut
/// in the middle of a code point.
/// Conservative wide-glyph test for fitting UI text (CJK, kana, hangul,
/// full-width forms and emoji take a full em).
fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd
    )
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let out = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

/// Fits one line of UI text into `max_width` with an ellipsis. Wide (CJK)
/// glyphs are measured at a full em and narrow ones conservatively at 58%;
/// this keeps a long tab title from running under the close button.
pub(super) fn fit_chars(text: &str, max_width: f32, size: f32) -> String {
    let mut used = 0.0f32;
    let mut out = String::new();
    for ch in text.chars() {
        let width = if is_wide_char(ch) { size } else { size * 0.58 };
        if used + width > max_width {
            out.push('…');
            return out;
        }
        used += width;
        out.push(ch);
    }
    out
}
