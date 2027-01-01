//! Inline Markdown spans shared by the editor preview and the read view.
//!
//! Spans cover a line completely and never cross a newline. Syntax markers are
//! separate spans so an editor can hide them on inactive lines while the read
//! view always drops them. The parser is deliberately small: bold, italic,
//! inline code and `[[links]]`; block syntax stays in `document.rs`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    Text,
    Code,
    Link,
    Marker,
    Hidden,
    WebLink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub start: usize,
    pub end: usize,
    pub kind: InlineKind,
    pub bold: bool,
    pub italic: bool,
    /// Strikethrough (`~~...~~`).
    pub strike: bool,
    /// Link target for `Link` spans (the part before `|`).
    pub target: Option<String>,
    /// Authored label for `Link` spans, when present.
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Ch {
    byte: usize,
    ch: char,
}

fn chars(line: &str) -> Vec<Ch> {
    line.char_indices()
        .map(|(byte, ch)| Ch { byte, ch })
        .collect()
}

/// Parse every line independently; offsets are bytes into [text].
pub fn inline_spans(text: &str) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    let mut line_start = 0usize;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let chars = chars(content);
        parse_range(
            content,
            &chars,
            line_start,
            0,
            chars.len(),
            false,
            false,
            false,
            &mut out,
        );
        if line.ends_with('\n') {
            out.push(InlineSpan {
                start: line_start + content.len(),
                end: line_start + content.len() + 1,
                kind: InlineKind::Text,
                bold: false,
                italic: false,
                strike: false,
                target: None,
                label: None,
            });
        }
        line_start += line.len();
    }
    out
}

/// One complete inline construct (emphasis, code, link, web link or
/// strikethrough) as the outermost source range it covers. Nested constructs
/// stay inside the outer range, so an editor can reveal a whole element when
/// the caret touches any part of it while leaving its neighbours rich.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineElement {
    pub start: usize,
    pub end: usize,
}

fn emphasis_marker(marker: &str) -> bool {
    matches!(marker, "**" | "*" | "__" | "_" | "~~")
}

fn is_backtick_marker(marker: &str) -> bool {
    !marker.is_empty() && marker.bytes().all(|byte| byte == b'`')
}

fn marker_expected_close(marker: &str) -> Option<&str> {
    match marker {
        "[[" | "![[" => Some("]]"),
        _ if emphasis_marker(marker) || is_backtick_marker(marker) => Some(marker),
        _ => None,
    }
}

/// Whether `value` is an absolute HTTP(S) URL with a host.
pub fn is_web_url(value: &str) -> bool {
    url::Url::parse(value)
        .map(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .unwrap_or(false)
}

/// The outermost inline constructs of [text], in source order.
pub fn inline_elements(text: &str) -> Vec<InlineElement> {
    let spans = inline_spans(text);
    let mut groups: Vec<InlineElement> = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (index, span) in spans.iter().enumerate() {
        if span.end <= span.start {
            continue;
        }
        let slice = &text[span.start..span.end];
        match span.kind {
            InlineKind::Marker => {
                if slice == "["
                    && spans.get(index + 1).is_some_and(|next| {
                        next.kind == InlineKind::WebLink && next.start == span.end
                    })
                {
                    let label = &spans[index + 1];
                    let mut end = label.end;
                    if let Some(hidden) = spans.get(index + 2)
                        && hidden.kind == InlineKind::Hidden
                        && hidden.start == label.end
                    {
                        end = hidden.end;
                    }
                    groups.push(InlineElement {
                        start: span.start,
                        end,
                    });
                    continue;
                }
                if let Some(expected) = marker_expected_close(slice)
                    && !stack.last().is_some_and(|(_, open)| open == expected)
                {
                    stack.push((span.start, expected.to_owned()));
                    continue;
                }
                if let Some((start, _)) = stack.last()
                    && stack
                        .last()
                        .is_some_and(|(_, expected)| expected.as_str() == slice)
                {
                    let start = *start;
                    stack.pop();
                    groups.push(InlineElement {
                        start,
                        end: span.end,
                    });
                }
            }
            InlineKind::WebLink => {
                let covered = groups
                    .iter()
                    .any(|group| group.start <= span.start && span.end <= group.end);
                if !covered {
                    groups.push(InlineElement {
                        start: span.start,
                        end: span.end,
                    });
                }
            }
            _ => {}
        }
    }
    groups.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut outer: Vec<InlineElement> = Vec::new();
    for group in groups {
        if outer.last().is_some_and(|last| group.end <= last.end) {
            continue;
        }
        outer.push(group);
    }
    outer
}

#[allow(clippy::too_many_arguments)]
fn parse_range(
    line: &str,
    chars: &[Ch],
    base: usize,
    start: usize,
    end: usize,
    bold: bool,
    italic: bool,
    strike: bool,
    out: &mut Vec<InlineSpan>,
) {
    let mut i = start;
    let mut plain = start;

    fn push(
        out: &mut Vec<InlineSpan>,
        line: &str,
        base: usize,
        chars: &[Ch],
        start: usize,
        end: usize,
        kind: InlineKind,
        bold: bool,
        italic: bool,
        strike: bool,
    ) {
        if end <= start {
            return;
        }
        let from = base + chars[start].byte;
        let to = if end < chars.len() {
            base + chars[end].byte
        } else {
            base + line.len()
        };
        out.push(InlineSpan {
            start: from,
            end: to,
            kind,
            bold,
            italic,
            strike,
            target: None,
            label: None,
        });
    }

    fn flush(
        out: &mut Vec<InlineSpan>,
        line: &str,
        base: usize,
        chars: &[Ch],
        from: usize,
        to: usize,
        bold: bool,
        italic: bool,
        strike: bool,
    ) {
        push(
            out,
            line,
            base,
            chars,
            from,
            to,
            InlineKind::Text,
            bold,
            italic,
            strike,
        );
    }

    while i < end {
        if chars[i].ch == '\\' && i + 1 < end {
            i += 2;
            continue;
        }
        if chars[i].ch == '*' && i + 1 < end && chars[i + 1].ch == '*' {
            let mut close = find_seq(chars, i + 2, end, &['*', '*']);
            while let Some(candidate) = close {
                if can_close_bold(chars, candidate) {
                    break;
                }
                close = find_seq(chars, candidate + 2, end, &['*', '*']);
            }
            if let Some(close) = close
                && can_open_bold(chars, i, end)
                && can_close_bold(chars, close)
            {
                flush(out, line, base, chars, plain, i, bold, italic, strike);
                push(
                    out,
                    line,
                    base,
                    chars,
                    i,
                    i + 2,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                parse_range(line, chars, base, i + 2, close, true, italic, strike, out);
                push(
                    out,
                    line,
                    base,
                    chars,
                    close,
                    close + 2,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                i = close + 2;
                plain = i;
                continue;
            }
        }
        if chars[i].ch == '`' {
            let inner = backticks_end(chars, i, end);
            let width = inner - i;
            let Some(close) = matching_backticks(chars, inner, end, width) else {
                i = inner;
                continue;
            };
            flush(out, line, base, chars, plain, i, bold, italic, strike);
            push(
                out,
                line,
                base,
                chars,
                i,
                inner,
                InlineKind::Marker,
                false,
                false,
                false,
            );
            push(
                out,
                line,
                base,
                chars,
                inner,
                close,
                InlineKind::Code,
                false,
                false,
                false,
            );
            push(
                out,
                line,
                base,
                chars,
                close,
                close + width,
                InlineKind::Marker,
                false,
                false,
                false,
            );
            i = close + width;
            plain = i;
            continue;
        }
        if let Some((marker_start, inner_start)) = link_open_at(chars, i, end)
            && let Some(close) = find_seq(chars, inner_start, end, &[']', ']'])
        {
            let pipe = find_char(chars, inner_start, close, '|');
            flush(
                out,
                line,
                base,
                chars,
                plain,
                marker_start,
                bold,
                italic,
                strike,
            );
            push(
                out,
                line,
                base,
                chars,
                marker_start,
                inner_start,
                InlineKind::Marker,
                false,
                false,
                false,
            );
            let target = slice(line, chars, inner_start, pipe.unwrap_or(close));
            if let Some(pipe) = pipe {
                let label = slice(line, chars, pipe + 1, close);
                if label.is_empty() {
                    push(
                        out,
                        line,
                        base,
                        chars,
                        inner_start,
                        pipe,
                        InlineKind::Link,
                        bold,
                        italic,
                        strike,
                    );
                    if let Some(span) = out.last_mut() {
                        span.target = Some(target.clone());
                    }
                    push(
                        out,
                        line,
                        base,
                        chars,
                        pipe,
                        pipe + 1,
                        InlineKind::Marker,
                        false,
                        false,
                        false,
                    );
                } else {
                    push(
                        out,
                        line,
                        base,
                        chars,
                        inner_start,
                        pipe + 1,
                        InlineKind::Hidden,
                        false,
                        false,
                        false,
                    );
                    push(
                        out,
                        line,
                        base,
                        chars,
                        pipe + 1,
                        close,
                        InlineKind::Link,
                        bold,
                        italic,
                        strike,
                    );
                    if let Some(span) = out.last_mut() {
                        span.target = Some(target.clone());
                        span.label = Some(label.clone());
                    }
                }
            } else {
                push(
                    out,
                    line,
                    base,
                    chars,
                    inner_start,
                    close,
                    InlineKind::Link,
                    bold,
                    italic,
                    strike,
                );
                if let Some(span) = out.last_mut() {
                    span.target = Some(target.clone());
                }
            }
            push(
                out,
                line,
                base,
                chars,
                close,
                close + 2,
                InlineKind::Marker,
                false,
                false,
                false,
            );
            i = close + 2;
            plain = i;
            continue;
        }
        if let Some((label_start, label_end, next, target)) = web_link(line, chars, i, end) {
            flush(out, line, base, chars, plain, i, bold, italic, strike);
            push(
                out,
                line,
                base,
                chars,
                i,
                label_start,
                InlineKind::Marker,
                false,
                false,
                false,
            );
            push(
                out,
                line,
                base,
                chars,
                label_start,
                label_end,
                InlineKind::WebLink,
                bold,
                italic,
                strike,
            );
            out.last_mut().unwrap().target = Some(target);
            push(
                out,
                line,
                base,
                chars,
                label_end,
                next,
                InlineKind::Hidden,
                false,
                false,
                false,
            );
            i = next;
            plain = i;
            continue;
        }
        if chars[i].ch == '~' && i + 1 < end && chars[i + 1].ch == '~' {
            let mut close = find_seq(chars, i + 2, end, &['~', '~']);
            while let Some(candidate) = close {
                if candidate > i + 2 {
                    break;
                }
                close = find_seq(chars, candidate + 2, end, &['~', '~']);
            }
            if let Some(close) = close {
                flush(out, line, base, chars, plain, i, bold, italic, strike);
                push(
                    out,
                    line,
                    base,
                    chars,
                    i,
                    i + 2,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                parse_range(line, chars, base, i + 2, close, bold, italic, true, out);
                push(
                    out,
                    line,
                    base,
                    chars,
                    close,
                    close + 2,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                i = close + 2;
                plain = i;
                continue;
            }
        }
        if (chars[i].ch == '*' || chars[i].ch == '_')
            && !(chars[i].ch == '*' && i + 1 < end && chars[i + 1].ch == '*')
        {
            let marker = chars[i].ch;
            let mut close = find_italic_close(chars, i + 1, end, marker);
            while let Some(candidate) = close {
                if can_close_italic(chars, candidate, end, marker) {
                    break;
                }
                close = find_italic_close(chars, candidate + 1, end, marker);
            }
            if let Some(close) = close
                && can_open_italic(chars, i, end, marker)
                && can_close_italic(chars, close, end, marker)
            {
                flush(out, line, base, chars, plain, i, bold, italic, strike);
                push(
                    out,
                    line,
                    base,
                    chars,
                    i,
                    i + 1,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                parse_range(line, chars, base, i + 1, close, bold, true, strike, out);
                push(
                    out,
                    line,
                    base,
                    chars,
                    close,
                    close + 1,
                    InlineKind::Marker,
                    false,
                    false,
                    false,
                );
                i = close + 1;
                plain = i;
                continue;
            }
        }
        i += 1;
    }
    flush(out, line, base, chars, plain, end, bold, italic, strike);
}

// Return the visible label, consumed source range and validated browser destination.
fn web_link(
    line: &str,
    chars: &[Ch],
    i: usize,
    end: usize,
) -> Option<(usize, usize, usize, String)> {
    let markdown = chars[i].ch == '[';
    let (label_end, start) = if markdown {
        let close = find_char(chars, i + 1, end, ']')?;
        if close == i + 1 || close + 2 >= end || chars[close + 1].ch != '(' {
            return None;
        }
        (close, close + 2)
    } else {
        if !matches!(chars[i].ch, 'h' | 'H') {
            return None;
        }
        // A bare URL starts at a word boundary: `foohttps://...` and
        // `x_https://...` stay plain text.
        if i > 0 && (chars[i - 1].ch.is_ascii_alphanumeric() || chars[i - 1].ch == '_') {
            return None;
        }
        (i, i)
    };
    let tail = &line.as_bytes()[chars[start].byte..];
    if ![b"https://".as_slice(), b"http://"].iter().any(|scheme| {
        tail.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    }) {
        return None;
    }
    let mut pos = start;
    let mut depth = 0;
    while pos < end {
        let c = chars[pos].ch;
        if c.is_whitespace()
            || c.is_control()
            || matches!(c, '<' | '>' | '"' | '`' | '。' | '、' | '」' | '）')
        {
            break;
        }
        if c == '(' {
            depth += 1;
        }
        if c == ')' {
            if depth == 0 {
                break;
            }
            depth -= 1;
        }
        pos += 1;
    }
    if markdown {
        if pos >= end || chars[pos].ch != ')' {
            return None;
        }
    } else {
        while pos > start && matches!(chars[pos - 1].ch, '.' | ',' | '!' | '?' | ':' | ';') {
            pos -= 1;
        }
    }
    let target = slice(line, chars, start, pos);
    if !is_web_url(&target) {
        return None;
    }
    Some(if markdown {
        (i + 1, label_end, pos + 1, target)
    } else {
        (i, pos, pos, target)
    })
}

fn link_open_at(chars: &[Ch], i: usize, end: usize) -> Option<(usize, usize)> {
    if chars[i].ch == '[' && i + 1 < end && chars[i + 1].ch == '[' {
        Some((i, i + 2))
    } else if chars[i].ch == '!' && i + 2 < end && chars[i + 1].ch == '[' && chars[i + 2].ch == '['
    {
        Some((i, i + 3))
    } else {
        None
    }
}

fn slice(line: &str, chars: &[Ch], start: usize, end: usize) -> String {
    let from = chars.get(start).map_or(line.len(), |c| c.byte);
    let to = chars.get(end).map_or(line.len(), |c| c.byte);
    line[from..to].to_owned()
}

fn backticks_end(chars: &[Ch], start: usize, end: usize) -> usize {
    (start..end).find(|&i| chars[i].ch != '`').unwrap_or(end)
}

fn matching_backticks(chars: &[Ch], mut pos: usize, end: usize, width: usize) -> Option<usize> {
    while let Some(start) = find_char(chars, pos, end, '`') {
        pos = backticks_end(chars, start, end);
        if pos - start == width {
            return Some(start);
        }
    }
    None
}

fn find_char(chars: &[Ch], from: usize, end: usize, needle: char) -> Option<usize> {
    (from..end).find(|&i| chars[i].ch == needle)
}

fn find_seq(chars: &[Ch], from: usize, end: usize, needle: &[char]) -> Option<usize> {
    if from >= end {
        return None;
    }
    (from..end.saturating_sub(needle.len() - 1)).find(|&i| {
        needle
            .iter()
            .enumerate()
            .all(|(offset, ch)| chars.get(i + offset).is_some_and(|c| c.ch == *ch))
    })
}

fn find_italic_close(chars: &[Ch], from: usize, end: usize, marker: char) -> Option<usize> {
    let mut i = from;
    while i < end {
        if chars[i].ch == '\\' {
            i += 2;
            continue;
        }
        if chars[i].ch == marker && !(i + 1 < end && chars[i + 1].ch == marker) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn can_open_bold(chars: &[Ch], i: usize, end: usize) -> bool {
    i + 2 < end && !chars[i + 2].ch.is_whitespace()
}

fn can_close_bold(chars: &[Ch], i: usize) -> bool {
    i > 0 && !chars[i - 1].ch.is_whitespace()
}

fn can_open_italic(chars: &[Ch], i: usize, end: usize, marker: char) -> bool {
    if i + 1 >= end || chars[i + 1].ch.is_whitespace() {
        return false;
    }
    !(marker == '_' && i > 0 && chars[i - 1].ch.is_alphanumeric())
}

fn can_close_italic(chars: &[Ch], i: usize, end: usize, marker: char) -> bool {
    if i == 0 || chars[i - 1].ch.is_whitespace() {
        return false;
    }
    !(marker == '_' && i + 1 < end && chars[i + 1].ch.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(InlineKind, &str)> {
        inline_spans(text)
            .into_iter()
            .map(|span| (span.kind, &text[span.start..span.end]))
            .collect()
    }

    #[test]
    fn bold_and_italic_are_markers_plus_text() {
        assert_eq!(
            kinds("a **bold** *it*"),
            vec![
                (InlineKind::Text, "a "),
                (InlineKind::Marker, "**"),
                (InlineKind::Text, "bold"),
                (InlineKind::Marker, "**"),
                (InlineKind::Text, " "),
                (InlineKind::Marker, "*"),
                (InlineKind::Text, "it"),
                (InlineKind::Marker, "*"),
            ]
        );
    }

    #[test]
    fn code_hides_its_backticks() {
        assert_eq!(
            kinds("a `x` b"),
            vec![
                (InlineKind::Text, "a "),
                (InlineKind::Marker, "`"),
                (InlineKind::Code, "x"),
                (InlineKind::Marker, "`"),
                (InlineKind::Text, " b"),
            ]
        );
    }

    #[test]
    fn code_runs_match_their_opening_width() {
        assert_eq!(
            kinds("``a ` https://example.org ``"),
            vec![
                (InlineKind::Marker, "``"),
                (InlineKind::Code, "a ` https://example.org "),
                (InlineKind::Marker, "``"),
            ]
        );
    }

    #[test]
    fn links_keep_the_target_and_label() {
        let spans = inline_spans("[[A|B]]");
        assert_eq!(spans[0].kind, InlineKind::Marker);
        assert_eq!(spans[1].kind, InlineKind::Hidden);
        let link = spans
            .iter()
            .find(|span| span.kind == InlineKind::Link)
            .unwrap();
        assert_eq!(link.target.as_deref(), Some("A"));
        assert_eq!(link.label.as_deref(), Some("B"));
    }

    #[test]
    fn a_link_inside_bold_is_still_a_link() {
        let spans = inline_spans("**[[A]]**");
        let link = spans
            .iter()
            .find(|span| span.kind == InlineKind::Link)
            .unwrap();
        assert!(link.bold);
        assert_eq!(link.target.as_deref(), Some("A"));
    }

    #[test]
    fn spaces_do_not_open_bold_or_italic() {
        assert_eq!(kinds("a * b * c"), vec![(InlineKind::Text, "a * b * c")]);
    }

    #[test]
    fn intraword_underscores_stay_literal() {
        assert_eq!(
            kinds("snake_case_name"),
            vec![(InlineKind::Text, "snake_case_name")]
        );
    }
}

#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn bold_with_inner_spaces_stays_literal() {
        assert_eq!(
            inline_spans("** spaced **"),
            vec![InlineSpan {
                start: 0,
                end: 12,
                kind: InlineKind::Text,
                bold: false,
                italic: false,
                strike: false,
                target: None,
                label: None,
            }]
        );
    }

    #[test]
    fn strikethrough_is_markers_plus_struck_text() {
        let text = "a ~~old~~ b";
        let spans: Vec<(InlineKind, &str)> = inline_spans(text)
            .into_iter()
            .map(|span| (span.kind, &text[span.start..span.end]))
            .collect();
        assert_eq!(
            spans,
            vec![
                (InlineKind::Text, "a "),
                (InlineKind::Marker, "~~"),
                (InlineKind::Text, "old"),
                (InlineKind::Marker, "~~"),
                (InlineKind::Text, " b"),
            ]
        );
        let spans = inline_spans("~~old~~");
        assert!(
            spans
                .iter()
                .any(|span| span.kind == InlineKind::Text && span.strike)
        );
        assert!(
            !spans
                .iter()
                .any(|span| span.strike && span.kind == InlineKind::Marker)
        );
    }

    #[test]
    fn elements_cover_whole_constructs_and_skip_bare_text() {
        let text = "a **bold *it* end** `code` [[id:abc|Label]] ~~old~~ [web](https://x.test)";
        let elements = inline_elements(text);
        let covered: Vec<&str> = elements
            .iter()
            .map(|element| &text[element.start..element.end])
            .collect();
        assert_eq!(
            covered,
            vec![
                "**bold *it* end**",
                "`code`",
                "[[id:abc|Label]]",
                "~~old~~",
                "[web](https://x.test)",
            ]
        );
        assert!(inline_elements("plain text").is_empty());
    }

    #[test]
    fn a_later_italic_close_wins() {
        let spans = inline_spans("*a * b*");
        let text: String = spans
            .iter()
            .filter(|span| span.kind == InlineKind::Text)
            .map(|span| &"*a * b*"[span.start..span.end])
            .collect();
        assert_eq!(text, "a * b");
    }
}

#[cfg(test)]
mod embed_link_tests {
    use super::*;

    #[test]
    fn inline_embed_marker_includes_the_bang() {
        let spans = inline_spans("![[A]]");
        assert_eq!(spans[0].kind, InlineKind::Marker);
        assert_eq!(&"![[A]]"[spans[0].start..spans[0].end], "![[");
        let link = spans
            .iter()
            .find(|span| span.kind == InlineKind::Link)
            .unwrap();
        assert_eq!(link.target.as_deref(), Some("A"));
    }
}

#[cfg(test)]
mod web_link_tests {
    use super::*;

    #[test]
    fn bare_urls_only_start_at_a_word_boundary() {
        let links = |text: &str| {
            inline_spans(text)
                .into_iter()
                .filter(|span| span.kind == InlineKind::WebLink)
                .map(|span| text[span.start..span.end].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            links("see https://example.org/x"),
            vec!["https://example.org/x"]
        );
        assert_eq!(
            links("(https://example.org/x)"),
            vec!["https://example.org/x"]
        );
        assert!(links("foohttps://example.org/x").is_empty());
        assert!(links("x_https://example.org/x").is_empty());
        assert!(links("1https://example.org/x").is_empty());
    }

    #[test]
    fn links_preserve_labels_unicode_offsets_and_code() {
        let text = "資料 [仕様](https://example.org/a_(b)) と https://example.org/道。 `https://example.org/code`";
        let links: Vec<_> = inline_spans(text)
            .into_iter()
            .filter(|span| span.kind == InlineKind::WebLink)
            .map(|span| (&text[span.start..span.end], span.target.unwrap()))
            .collect();
        assert_eq!(
            links,
            vec![
                ("仕様", "https://example.org/a_(b)".to_owned()),
                (
                    "https://example.org/道",
                    "https://example.org/道".to_owned()
                )
            ]
        );
    }

    #[test]
    fn web_urls_require_http_scheme_and_host() {
        assert!(is_web_url("https://example.org"));
        assert!(is_web_url("http://example.org/path"));
        assert!(!is_web_url("https://"));
        assert!(!is_web_url("file:///tmp/x"));
        assert!(!is_web_url("javascript:alert(1)"));
    }
}
