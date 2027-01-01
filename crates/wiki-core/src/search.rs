//! Search normalization and excerpts. The query and body are NFKC-normalized
//! and case-folded; excerpts are plain text with syntax markers removed.

use unicode_normalization::UnicodeNormalization;

/// How many displayed characters a label-less `[[id:...]]` contributes to a
/// rendered excerpt when the caller has no title resolver. The real title is
/// usually short, but a label-less Content reference must still budget enough
/// raw text for the client to resolve it without leaking the `id:` syntax.
const UNRESOLVED_ID_DISPLAY_CHARS: usize = 20;

/// Safety bound for the raw source inspected while cutting a rendered excerpt.
/// The rendered budget is tiny, but long hidden targets must not make the scan
/// unbounded.
const RENDERED_EXCERPT_RAW_LIMIT: usize = 4096;

pub fn normalize_search(text: &str) -> String {
    text.nfkc().collect::<String>().to_lowercase()
}

fn wiki_target_text(target: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let target = target.split('#').next().unwrap_or(target);
    if let Some(id) = target.strip_prefix("id:") {
        resolve(id).unwrap_or_default()
    } else {
        target.to_owned()
    }
}

/// The label and byte length of a Markdown link starting with `[`.
fn markdown_link(text: &str) -> Option<(&str, usize)> {
    let close = text.find("](")?;
    let label = &text[1..close];
    let after = &text[close + 2..];
    let end = after.find(')')?;
    Some((label, close + 2 + end + 1))
}

fn strip_links(text: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("![[") || rest.starts_with("[[") {
            let open = if rest.starts_with("![[") { i + 1 } else { i };
            let content_start = open + 2;
            let Some(close_rel) = text[content_start..].find("]]") else {
                // A caller that truncated the source (or malformed input) may
                // leave an unclosed wiki link at the tail. Never expose its
                // raw `[[id:...` syntax in a rendered excerpt.
                break;
            };
            let close = content_start + close_rel;
            let content = &text[content_start..close];
            let (target, label) = content
                .split_once('|')
                .map_or((content, None), |(target, label)| (target, Some(label)));
            match label {
                Some(label) => out.push_str(label),
                None => out.push_str(&wiki_target_text(target, resolve)),
            }
            i = close + 2;
            continue;
        }
        if rest.starts_with("![")
            && let Some((alt, len)) = markdown_link(&rest[1..])
        {
            out.push_str(alt);
            i += 1 + len;
            continue;
        }
        if rest.starts_with('[')
            && let Some((label, len)) = markdown_link(rest)
        {
            out.push_str(label);
            i += len;
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_inline_code(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            out.push_str(&rest[start..]);
            return out;
        };
        out.push_str(&after[..end]);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn strip_emphasis(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let mut found = None;
        for marker in ["**", "__", "~~", "*", "_"] {
            if let Some(at) = rest.find(marker)
                && found.is_none_or(|(best, _)| at < best)
            {
                found = Some((at, marker));
            }
        }
        let Some((at, marker)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..at]);
        rest = &rest[at + marker.len()..];
    }
    out
}

fn strip_block_markers(line: &str) -> &str {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let rest = if let Some(after) = trimmed.strip_prefix('#') {
        let hashes = after.bytes().take_while(|byte| *byte == b'#').count();
        if hashes <= 5 {
            after[hashes..].strip_prefix(' ').unwrap_or(after)
        } else {
            trimmed
        }
    } else if trimmed.starts_with(['-', '*', '+'])
        && trimmed
            .as_bytes()
            .get(1)
            .is_some_and(u8::is_ascii_whitespace)
    {
        &trimmed[2..]
    } else if let Some(rest) = trimmed.strip_prefix('>') {
        rest.strip_prefix(' ').unwrap_or(rest)
    } else {
        trimmed
    };
    let _ = indent;
    rest
}

/// Plain text for an excerpt: code fences, markers and link brackets removed.
pub fn plain_excerpt(body: &str) -> String {
    plain_excerpt_with(body, &|_| None)
}

/// Plain text for an excerpt, resolving `id:` wiki link targets to page titles.
pub fn plain_excerpt_with(body: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let text = body
        .lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .map(strip_block_markers)
        .collect::<Vec<_>>()
        .join("\n");
    let text = strip_links(&text, resolve);
    let text = strip_inline_code(&text);
    let text = strip_emphasis(&text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The raw prefix of `text` whose rendered form stays at or below `max_chars`.
///
/// Cuts happen only between inline elements, so a wiki link, Markdown link,
/// emphasis span or code span is either kept whole or left out entirely. The
/// budget counts what the user sees: labels for labelled links and `id:`
/// references, resolved titles when a resolver is available, and a short
/// estimate for label-less IDs without one. At most
/// [`RENDERED_EXCERPT_RAW_LIMIT`] raw bytes are returned.
pub fn rendered_excerpt_with<'a>(
    text: &'a str,
    max_chars: usize,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> &'a str {
    if max_chars == 0 {
        return "";
    }
    let mut cursor = 0usize;
    let mut used = 0usize;
    let elements = crate::inline_elements(text);
    for element in elements {
        let mut start = element.start;
        // `![alt](url)` is grouped from `[`; keep the bang with its image so
        // the image is not cut between `!` and `]`.
        if start > cursor
            && text.as_bytes().get(start - 1) == Some(&b'!')
            && text[start..].starts_with('[')
        {
            start -= 1;
        }
        if start > cursor {
            for ch in text[cursor..start].chars() {
                let bytes = ch.len_utf8();
                if cursor + bytes > RENDERED_EXCERPT_RAW_LIMIT || used.saturating_add(1) > max_chars
                {
                    return &text[..cursor];
                }
                cursor += bytes;
                used += 1;
            }
        }
        let raw_len = element.end.saturating_sub(start);
        if cursor + raw_len > RENDERED_EXCERPT_RAW_LIMIT {
            return &text[..cursor];
        }
        let chars = element_display_chars(&text[start..element.end], resolve);
        if used.saturating_add(chars) > max_chars {
            return &text[..cursor];
        }
        used += chars;
        cursor = element.end;
    }
    for ch in text[cursor..].chars() {
        let bytes = ch.len_utf8();
        if cursor + bytes > RENDERED_EXCERPT_RAW_LIMIT || used.saturating_add(1) > max_chars {
            return &text[..cursor];
        }
        cursor += bytes;
        used += 1;
    }
    &text[..cursor]
}

/// The rendered character count of one complete inline element.
fn element_display_chars(element: &str, resolve: &dyn Fn(&str) -> Option<String>) -> usize {
    if let Some(inner) = wiki_link_inner(element) {
        let (target, label) = inner
            .split_once('|')
            .map_or((inner, None), |(target, label)| (target, Some(label)));
        if let Some(label) = label {
            return label.chars().count();
        }
        let target = target.split('#').next().unwrap_or(target);
        if let Some(id) = target.strip_prefix("id:") {
            return resolve(id).map_or(UNRESOLVED_ID_DISPLAY_CHARS, |title| title.chars().count());
        }
        return target.chars().count();
    }
    let rendered = strip_links(element, resolve);
    let rendered = strip_inline_code(&rendered);
    let rendered = strip_emphasis(&rendered);
    rendered.chars().count()
}

/// The source inside a complete `[[...]]` or `![[...]]` inline element.
fn wiki_link_inner(element: &str) -> Option<&str> {
    let open = if element.starts_with("![[") {
        3
    } else if element.starts_with("[[") {
        2
    } else {
        return None;
    };
    element
        .strip_suffix("]]")
        .map(|without_close| &without_close[open..])
}

/// A short plain-text card excerpt: the same marker, link and inline code
/// stripping as [`plain_excerpt`], with lines joined by spaces and at most
/// `max_chars` characters (never splitting a character).
pub fn card_excerpt(body: &str, max_chars: usize) -> String {
    let mut out: String = plain_excerpt(body).chars().take(max_chars).collect();
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out
}

/// What a structured card line represents in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardMarker {
    None,
    Heading(u8),
    Bullet(char),
    /// A GFM task item (`- [ ]` / `- [x]` / `- [X]`), with the checkbox
    /// removed from the resolved text.
    Task {
        checked: bool,
    },
    Ordered {
        number: u32,
        delimiter: char,
    },
    Quote,
}

/// One line of a Scrapbox-style structured card excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardExcerptLine {
    /// Bullet/indent depth in two-space levels.
    pub depth: usize,
    /// The list, heading or quote marker the source line had.
    pub marker: CardMarker,
    /// Resolved plain text with markers and link syntax removed.
    pub text: String,
}

/// A structured card excerpt without a wiki-link resolver.
pub fn structured_card_excerpt(
    body: &str,
    max_lines: usize,
    max_chars: usize,
) -> Vec<CardExcerptLine> {
    structured_card_excerpt_with(body, max_lines, max_chars, &|_| None)
}

/// A Scrapbox-style card excerpt that keeps newlines and bullet hierarchy.
///
/// Empty lines and fence frames are dropped; fence bodies become plain lines.
/// Heading, bullet, ordered-list and quote markers are recorded in
/// [`CardExcerptLine::marker`] and removed from the resolved plain text, which
/// also resolves `[[id:...]]` through `resolve`. At most `max_lines` non-empty
/// lines are returned and each line is cut at `max_chars` characters without
/// splitting a character.
pub fn structured_card_excerpt_with(
    body: &str,
    max_lines: usize,
    max_chars: usize,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Vec<CardExcerptLine> {
    let mut lines = Vec::new();
    if max_lines == 0 || max_chars == 0 {
        return lines;
    }
    let mut fence: Option<(char, usize)> = None;
    for raw in body.lines() {
        if lines.len() >= max_lines {
            break;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some((ch, len)) = fence {
            if is_card_fence_close(line, ch, len) {
                fence = None;
                continue;
            }
            if let Some(text) = finish_card_line(clean_card_text(line, resolve), max_chars) {
                lines.push(CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::None,
                    text,
                });
            }
            continue;
        }
        if let Some((ch, len)) = card_fence_open(line) {
            fence = Some((ch, len));
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let indent_bytes = line.len() - line.trim_start_matches([' ', '\t']).len();
        let indent = crate::document::indent_columns(&line[..indent_bytes]) / 2;
        let (marker, content, depth) =
            if let Some((level, heading)) = crate::document::heading(line) {
                (CardMarker::Heading(level), heading, 0)
            } else if let Some(item) = crate::parse_list_item(line) {
                let depth = crate::document::indent_columns(&item.indent) / 2;
                if let Some((checked, content)) = (!item.ordered)
                    .then(|| card_task_content(&item.content))
                    .flatten()
                {
                    (CardMarker::Task { checked }, content, depth)
                } else if item.ordered {
                    let marker = CardMarker::Ordered {
                        number: item.number.unwrap_or(1),
                        delimiter: item.delimiter,
                    };
                    (marker, item.content, depth)
                } else {
                    let marker = CardMarker::Bullet(item.marker.chars().next().unwrap_or('-'));
                    (marker, item.content, depth)
                }
            } else if let Some(rest) = line.trim_start().strip_prefix('>') {
                let content = rest.strip_prefix(' ').unwrap_or(rest).to_owned();
                (CardMarker::Quote, content, indent)
            } else {
                (CardMarker::None, line.to_owned(), indent)
            };
        if let Some(text) = finish_card_line(clean_card_text(&content, resolve), max_chars) {
            lines.push(CardExcerptLine {
                depth,
                marker,
                text,
            });
        }
    }
    lines
}

/// Splits a GFM task checkbox off a bullet's content, returning its checked
/// state and the remaining text with the marker's trailing whitespace removed.
fn card_task_content(content: &str) -> Option<(bool, String)> {
    let rest = content.trim_start_matches([' ', '\t']);
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'[')
        || bytes.get(2) != Some(&b']')
        || !matches!(bytes.get(1), Some(b' ' | b'x' | b'X'))
    {
        return None;
    }
    let checked = bytes[1] != b' ';
    let text = &rest[3..];
    if !text.is_empty() && !text.starts_with([' ', '\t']) {
        return None;
    }
    Some((checked, text.trim_start_matches([' ', '\t']).to_owned()))
}

fn clean_card_text(text: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let text = strip_links(text, resolve);
    let text = strip_inline_code(&text);
    let text = strip_emphasis(&text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn finish_card_line(text: String, max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let truncated: String = text.chars().take(max_chars).collect();
    let trimmed = truncated.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn card_fence_open(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let rest = trimmed.strip_prefix('!').unwrap_or(trimmed);
    let ch = rest.chars().next().filter(|ch| *ch == '`' || *ch == '~')?;
    let run = rest.chars().take_while(|c| *c == ch).count();
    (run >= 3).then_some((ch, run))
}

fn is_card_fence_close(line: &str, ch: char, len: usize) -> bool {
    let trimmed = line
        .trim_start_matches([' ', '\t'])
        .trim_end_matches(['\r', '\n']);
    let run = trimmed.chars().take_while(|c| *c == ch).count();
    run >= len && trimmed[run..].trim().is_empty()
}

/// One stretch of normalized text and the original characters it came from.
struct NormalizedSegment {
    normalized_start: usize,
    normalized_end: usize,
    original_start: usize,
    original_end: usize,
}

/// Map normalized byte offsets back to character boundaries in the original
/// text, so a match found after NFKC or case folding can be sliced safely.
struct NormalizedMap {
    segments: Vec<NormalizedSegment>,
}

impl NormalizedMap {
    /// `normalized` must be `normalize_search(original)`.
    fn new(original: &str, normalized: &str) -> Self {
        // NFKC and lowercasing can compose across a character boundary, so
        // grow a window until its normalized form matches the whole string.
        const MAX_WINDOW: usize = 8;
        let bounds: Vec<usize> = original
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(std::iter::once(original.len()))
            .collect();
        let mut segments = Vec::new();
        let mut out = 0;
        let mut index = 0;
        while index + 1 < bounds.len() && out < normalized.len() {
            let mut window = None;
            for take in 1..=MAX_WINDOW {
                if index + take >= bounds.len() {
                    break;
                }
                let piece = normalize_search(&original[bounds[index]..bounds[index + take]]);
                if normalized[out..].starts_with(&piece) {
                    window = Some((take, piece.len()));
                    break;
                }
            }
            let (take, length) = window.unwrap_or_else(|| {
                let piece = normalize_search(&original[bounds[index]..bounds[index + 1]]);
                let remaining = normalized.len() - out;
                let length = piece.len().min(remaining);
                // Keep `out` on a normalized character boundary even when a
                // window does not line up with the whole-string normalization.
                let length = if normalized.is_char_boundary(out + length) {
                    length
                } else {
                    remaining
                };
                (1, length)
            });
            if length > 0 {
                segments.push(NormalizedSegment {
                    normalized_start: out,
                    normalized_end: out + length,
                    original_start: bounds[index],
                    original_end: bounds[index + take],
                });
            }
            out += length;
            index += take;
        }
        Self { segments }
    }

    /// The original range covering normalized bytes `start..end`.
    fn original_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        if end <= start {
            return None;
        }
        let first = self.segment_at(start)?;
        let last = self.segment_at(end - 1)?;
        Some((first.original_start, last.original_end))
    }

    fn segment_at(&self, normalized: usize) -> Option<&NormalizedSegment> {
        let index = match self
            .segments
            .binary_search_by(|segment| segment.normalized_start.cmp(&normalized))
        {
            Ok(index) => index,
            Err(0) => return None,
            Err(index) => index - 1,
        };
        let segment = &self.segments[index];
        (normalized < segment.normalized_end).then_some(segment)
    }
}

/// A window around the first match in the plain body.
pub fn excerpt(body: &str, needle: &str, radius: usize) -> String {
    let plain = plain_excerpt(body);
    if plain.is_empty() {
        return String::new();
    }
    let needle = normalize_search(needle);
    if needle.is_empty() {
        return String::new();
    }
    let normalized = normalize_search(&plain);
    let Some(at) = normalized.find(&needle) else {
        return plain
            .chars()
            .take(radius.saturating_mul(2))
            .collect::<String>()
            .trim()
            .to_owned();
    };
    let map = NormalizedMap::new(&plain, &normalized);
    let Some((match_start, match_end)) = map.original_range(at, at + needle.len()) else {
        return plain
            .chars()
            .take(radius.saturating_mul(2))
            .collect::<String>()
            .trim()
            .to_owned();
    };
    let start = if radius == 0 {
        match_start
    } else {
        plain[..match_start]
            .char_indices()
            .rev()
            .nth(radius - 1)
            .map_or(0, |(byte, _)| byte)
    };
    let end = plain[match_end..]
        .char_indices()
        .nth(radius)
        .map_or(plain.len(), |(byte, _)| match_end + byte);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(plain[start..end].trim());
    if end < plain.len() {
        out.push('…');
    }
    out
}

/// Byte ranges of `query` in `text`, case-insensitively. Every range falls on
/// character boundaries of the original `text`, not of the normalized copy.
pub fn search_highlight(text: &str, query: &str) -> Vec<(usize, usize)> {
    let needle = normalize_search(query.trim());
    if needle.is_empty() {
        return Vec::new();
    }
    let haystack = normalize_search(text);
    let mut map = None;
    let mut ranges = Vec::new();
    let mut from = 0;
    while from + needle.len() <= haystack.len() {
        let Some(at) = haystack[from..].find(&needle) else {
            break;
        };
        let start = from + at;
        let end = start + needle.len();
        let map = map.get_or_insert_with(|| NormalizedMap::new(text, &haystack));
        if let Some((original_start, original_end)) = map.original_range(start, end) {
            ranges.push((original_start, original_end));
        }
        from = end;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markers_and_links() {
        assert_eq!(
            plain_excerpt("# Title\n\n> a [[B|bee]] and `code` **bold**"),
            "Title a bee and code bold"
        );
    }

    #[test]
    fn plain_excerpt_with_resolves_id_targets() {
        let body = "[[id:abc123|Label]] [[id:abc123]] ![[id:abc123]] ![[id:missing]]";
        let resolve = |id: &str| (id == "abc123").then(|| "Apple".to_owned());
        assert_eq!(plain_excerpt_with(body, &resolve), "Label Apple Apple");
        assert!(!plain_excerpt_with(body, &resolve).contains("id:"));
    }

    #[test]
    fn plain_excerpt_with_handles_embeds_links_and_images() {
        let body = "[[Page|Shown]] [[Page#Heading]] ![[media.png#Fragment]] \
                    ![alt text](img.png) [link text](https://example.com) \
                    ![](empty.png) [](https://example.com)";
        assert_eq!(
            plain_excerpt_with(body, &|_| None),
            "Shown Page media.png alt text link text"
        );
    }

    #[test]
    fn plain_excerpt_with_strips_bullets_headings_and_quotes() {
        let body = "- one\n```\n* two\n```\n+ three\n# Title\n> quote";
        assert_eq!(
            plain_excerpt_with(body, &|_| None),
            "one two three Title quote"
        );
    }

    #[test]
    fn excerpts_a_window() {
        let text = "alpha beta gamma delta";
        assert!(excerpt(text, "beta", 2).contains("beta"));
    }

    #[test]
    fn highlight_is_case_insensitive() {
        assert_eq!(search_highlight("Abc abc", "abc"), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn excerpt_keeps_characters_that_normalization_rewrites() {
        // NFKC maps ㈱ to 株 and changes the byte length; slicing the original
        // with the normalized offset used to panic here.
        assert_eq!(excerpt("abc㈱", "株", 0), "…㈱");
        assert_eq!(excerpt("ＡＢＣ ㈱ stock", "stock", 0), "…stock");
        // NFKC composes across the character boundary here.
        assert_eq!(excerpt("e\u{301} stock", "stock", 0), "…stock");
    }

    #[test]
    fn excerpt_keeps_original_characters_in_a_long_mixed_body() {
        let body = format!("{}needle{}", "Ａ".repeat(120), "㈱".repeat(120));
        let out = excerpt(&body, "needle", 3);
        assert!(out.contains("needle"));
        assert!(out.contains('Ａ'));
        assert!(out.contains('㈱'));
    }

    #[test]
    fn card_excerpt_handles_empty_bodies_and_zero_limits() {
        assert_eq!(card_excerpt("", 80), "");
        assert_eq!(card_excerpt("\n\n  \n", 80), "");
        assert_eq!(card_excerpt("text", 0), "");
    }

    #[test]
    fn card_excerpt_joins_headings_blank_lines_and_paragraphs() {
        let body = "# Title\n\nFirst paragraph.\n\n> Second paragraph with \
                    `code`, **bold**, ~~old~~ and [[Page|label]].\n\n```\nignored fence\n```";
        assert_eq!(
            card_excerpt(body, 200),
            "Title First paragraph. Second paragraph with code, bold, old and label. ignored fence"
        );
    }

    #[test]
    fn card_excerpt_keeps_many_bullet_items_up_to_the_limit() {
        let body = "- one\n- two\n- three";
        assert_eq!(card_excerpt(body, 100), "one two three");
        assert_eq!(card_excerpt(body, 11), "one two thr");
        assert_eq!(card_excerpt(body, 7), "one two");
    }

    #[test]
    fn card_excerpt_truncates_on_character_boundaries() {
        let body = "日本語のテキスト";
        assert_eq!(card_excerpt(body, 3), "日本語");
        assert_eq!(card_excerpt(body, 2), "日本");
        let out = card_excerpt(body, 4);
        assert_eq!(out, "日本語の");
        assert_eq!(out.chars().count(), 4);
    }

    #[test]
    fn highlight_ranges_stay_on_original_character_boundaries() {
        assert_eq!(search_highlight("abc㈱", "株"), vec![(3, 6)]);
        assert_eq!(search_highlight("ＡＢＣ", "abc"), vec![(0, 9)]);
        assert_eq!(search_highlight("ＡＢＣ stock", "stock"), vec![(10, 15)]);
    }

    #[test]
    fn structured_excerpt_keeps_nested_bullets_and_marker_kinds() {
        let body = "# 見出し\n\n- 親\n  - 子\n    - 孫\n      1. 順序付き\n      2) 二番目\n> 引用\n通常の行";
        let lines = structured_card_excerpt(body, 20, 80);
        let expected = vec![
            CardExcerptLine {
                depth: 0,
                marker: CardMarker::Heading(1),
                text: "見出し".to_owned(),
            },
            CardExcerptLine {
                depth: 0,
                marker: CardMarker::Bullet('-'),
                text: "親".to_owned(),
            },
            CardExcerptLine {
                depth: 1,
                marker: CardMarker::Bullet('-'),
                text: "子".to_owned(),
            },
            CardExcerptLine {
                depth: 2,
                marker: CardMarker::Bullet('-'),
                text: "孫".to_owned(),
            },
            CardExcerptLine {
                depth: 3,
                marker: CardMarker::Ordered {
                    number: 1,
                    delimiter: '.',
                },
                text: "順序付き".to_owned(),
            },
            CardExcerptLine {
                depth: 3,
                marker: CardMarker::Ordered {
                    number: 2,
                    delimiter: ')',
                },
                text: "二番目".to_owned(),
            },
            CardExcerptLine {
                depth: 0,
                marker: CardMarker::Quote,
                text: "引用".to_owned(),
            },
            CardExcerptLine {
                depth: 0,
                marker: CardMarker::None,
                text: "通常の行".to_owned(),
            },
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn structured_excerpt_cleans_fences_headings_and_links() {
        let body = "# [[id:a]] 見出し\n\n```rust\n# code heading\n- code bullet\n[[id:a]]\n```\n\
                    ~~~\nignored\n~~~\n- [[id:a|表示]] と [[Page|ラベル]]";
        let resolve = |id: &str| (id == "a").then(|| "タイトル".to_owned());
        let lines = structured_card_excerpt_with(body, 20, 80, &resolve);
        assert_eq!(
            lines,
            vec![
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Heading(1),
                    text: "タイトル 見出し".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::None,
                    text: "# code heading".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::None,
                    text: "- code bullet".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::None,
                    text: "タイトル".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::None,
                    text: "ignored".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Bullet('-'),
                    text: "表示 と ラベル".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn structured_excerpt_skips_tilde_and_embedded_fence_frames() {
        let body = "!```rust\nfn x() {}\n```\nafter";
        let lines = structured_card_excerpt(body, 10, 80);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["fn x() {}", "after"]);
        assert!(lines.iter().all(|line| line.marker == CardMarker::None));
    }

    #[test]
    fn structured_excerpt_parses_task_items_and_removes_the_checkbox() {
        let body = "- [ ] todo\n  - [x] done\n- [X] DONE\n- plain\n- [ ]not a task";
        let lines = structured_card_excerpt(body, 10, 80);
        assert_eq!(
            lines,
            vec![
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Task { checked: false },
                    text: "todo".to_owned(),
                },
                CardExcerptLine {
                    depth: 1,
                    marker: CardMarker::Task { checked: true },
                    text: "done".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Task { checked: true },
                    text: "DONE".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Bullet('-'),
                    text: "plain".to_owned(),
                },
                CardExcerptLine {
                    depth: 0,
                    marker: CardMarker::Bullet('-'),
                    text: "[ ]not a task".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn structured_excerpt_resolves_ids_and_drops_unresolved_raw_ids() {
        let body = "[[id:abc|表示名]] [[id:abc]] ![[id:abc]]\n[[id:missing]] 残り";
        let resolve = |id: &str| (id == "abc").then(|| "ページ".to_owned());
        let lines = structured_card_excerpt_with(body, 10, 80, &resolve);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "表示名 ページ ページ");
        assert_eq!(lines[1].text, "残り");
        assert!(lines.iter().all(|line| !line.text.contains("id:")));
    }

    #[test]
    fn structured_excerpt_truncates_lines_and_characters() {
        let body = "- 一行目\n- 二行目はとても長い日本語の文章\n- 三行目";
        let lines = structured_card_excerpt(body, 2, 5);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "一行目");
        assert_eq!(lines[1].text, "二行目はと");

        let lines = structured_card_excerpt(body, 10, 3);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "一行目");
        assert_eq!(lines[1].text, "二行目");

        let emoji = structured_card_excerpt("📘メモ", 1, 1);
        assert_eq!(emoji.len(), 1);
        assert_eq!(emoji[0].text, "📘");
        assert_eq!(emoji[0].text.chars().count(), 1);

        assert!(structured_card_excerpt(body, 0, 10).is_empty());
        assert!(structured_card_excerpt(body, 10, 0).is_empty());
        assert!(structured_card_excerpt("\n\n  \n", 10, 10).is_empty());
    }

    #[test]
    fn rendered_excerpt_keeps_many_long_id_links() {
        let id = "a".repeat(64);
        let body = format!("[[id:{id}|短い表示名]] と [[id:{id}|別名]] と [[id:{id}|三つ目]]");
        assert!(
            body.chars().count() > 200,
            "the raw body is longer than the 160-char view budget"
        );
        let cut = rendered_excerpt_with(&body, 160, &|_| None);
        assert_eq!(cut, body, "the displayed text is only a few characters");
        let rendered = plain_excerpt_with(cut, &|_| None);
        assert!(rendered.contains("短い表示名"));
        assert!(!rendered.contains("[["), "{rendered}");
        assert!(!rendered.contains("id:"), "{rendered}");
    }

    #[test]
    fn rendered_excerpt_never_cuts_inside_a_link_or_markdown_link() {
        let id = "b".repeat(64);
        let prefix = "x".repeat(158);

        let wiki = format!("{prefix}[[id:{id}|長い表示名]]");
        let cut = rendered_excerpt_with(&wiki, 160, &|_| Some("長い表示名".to_owned()));
        assert_eq!(cut, prefix, "158 + 5 displayed characters does not fit");
        let rendered = plain_excerpt_with(cut, &|_| Some("長い表示名".to_owned()));
        assert!(!rendered.contains("[["), "{rendered}");
        assert!(!rendered.contains("id:"), "{rendered}");

        let markdown = format!(
            "{prefix}[長い表示名](https://example.org/{})",
            "y".repeat(100)
        );
        let cut = rendered_excerpt_with(&markdown, 160, &|_| None);
        assert_eq!(cut, prefix, "158 + 5 displayed characters does not fit");
        let rendered = plain_excerpt_with(cut, &|_| None);
        assert!(!rendered.contains("]("), "{rendered}");

        let exact = format!("{prefix}[短い](https://example.org/x)");
        let cut = rendered_excerpt_with(&exact, 160, &|_| None);
        assert_eq!(cut, exact, "158 + 2 displayed characters exactly fits");
        let rendered = plain_excerpt_with(cut, &|_| None);
        assert!(rendered.ends_with("短い"));
        assert!(!rendered.contains("]("), "{rendered}");
    }

    #[test]
    fn rendered_excerpt_budgets_label_less_ids_by_title_or_estimate() {
        let id = "c".repeat(64);
        let body = format!("{}[[id:{id}]]", "a".repeat(150));
        let cut = rendered_excerpt_with(&body, 170, &|_| None);
        assert_eq!(cut, body, "the 20-character estimate fits");
        let cut = rendered_excerpt_with(&body, 169, &|_| None);
        assert_eq!(cut, "a".repeat(150));

        let title = "abcdefghij".to_owned();
        let resolve = |_id: &str| Some(title.clone());
        let cut = rendered_excerpt_with(&body, 160, &resolve);
        assert_eq!(cut, body, "150 + the resolved 10-character title");
        let cut = rendered_excerpt_with(&body, 159, &resolve);
        assert_eq!(cut, "a".repeat(150));
    }

    #[test]
    fn rendered_excerpt_has_a_raw_byte_safety_limit() {
        let text = "x".repeat(RENDERED_EXCERPT_RAW_LIMIT + 1000);
        let cut = rendered_excerpt_with(&text, usize::MAX, &|_| None);
        assert_eq!(cut.len(), RENDERED_EXCERPT_RAW_LIMIT);
        assert_eq!(cut.chars().count(), RENDERED_EXCERPT_RAW_LIMIT);
    }

    #[test]
    fn unclosed_wiki_link_never_leaks_raw_id_syntax() {
        let text = format!("before [[id:{}", "d".repeat(64));
        let rendered = plain_excerpt_with(&text, &|_| None);
        assert_eq!(rendered, "before");
        assert!(!rendered.contains("id:"));
    }
}
