//! `[[...]]` link completion rules shared by the editors.
//!
//! The module is pure. A trigger is detected from the current line, a byte
//! caret and a precomputed code state; candidates are ranked separately and a
//! commit produces an [`EditPatch`] relative to that line. UTF-8 input never
//! panics: offsets are clamped to character boundaries before slicing.

use std::ops::Range;

use crate::{EditPatch, InlineKind, inline_spans, normalize_search};

/// Whether a caret is inside a fenced code block or an inline code span.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompletionCodeState {
    pub in_code_fence: bool,
    pub in_inline_code: bool,
}

/// Which part of `[[target|label]]` the caret is editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionPart {
    /// The page name before `|`.
    Target,
    /// The display label after `|`.
    Label,
}

/// A place where a link completion popup should open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionTrigger {
    /// The text typed so far in the active part, before the caret.
    pub query: String,
    /// Byte range in the line that a commit replaces.
    pub replace_range: Range<usize>,
    /// Whether the caret edits the target or the alias label.
    pub part: CompletionPart,
    /// Whether the link is an embed (`![[...]]`) rather than a link (`[[...]]`).
    pub embed: bool,
    /// Whether a closing `]]` already follows the active part.
    pub closed: bool,
}

/// A page candidate for link completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCompletionCandidate {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub link_count: usize,
}

/// Code state around `cursor` in `text`, for [`completion_trigger`].
pub fn completion_code_state_at(text: &str, cursor: usize) -> CompletionCodeState {
    let cursor = boundary(text, cursor);
    let line_start = text[..cursor].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[cursor..]
        .find('\n')
        .map_or(text.len(), |at| cursor + at);
    let line = &text[line_start..line_end];
    let in_inline_code = inline_spans(line).iter().any(|span| {
        span.kind == InlineKind::Code
            && span.start <= cursor - line_start
            && cursor - line_start <= span.end
    });
    CompletionCodeState {
        in_code_fence: in_code_fence_at(text, cursor),
        in_inline_code,
    }
}

/// Detect a completion trigger on the current line.
///
/// Inside a code fence, inline code, a closed link or any non-link text this
/// returns `None`. `![[` is reported as an embed trigger so image candidates
/// and page candidates stay distinguishable; `[[` after `!` is never treated
/// as a plain page link.
pub fn completion_trigger(
    line: &str,
    cursor: usize,
    code: CompletionCodeState,
) -> Option<CompletionTrigger> {
    if code.in_code_fence || code.in_inline_code {
        return None;
    }
    let cursor = boundary(line, cursor);
    let line_end = line[cursor..]
        .find(['\n', '\r'])
        .map_or(line.len(), |at| cursor + at);
    let open = line[..cursor].rfind("[[")?;
    let content_start = open + 2;
    if line[content_start..cursor].contains("]]") {
        return None;
    }
    let close = line[content_start..line_end]
        .find("]]")
        .map(|at| content_start + at);
    if close.is_some_and(|close| cursor > close) {
        return None;
    }
    let content_end = close.unwrap_or(line_end);
    let content = &line[content_start..content_end];
    let pipe = content.find('|').map(|at| content_start + at);
    let (part, replace_start, replace_end) = match pipe {
        Some(pipe) if cursor > pipe => (CompletionPart::Label, pipe + 1, content_end),
        Some(pipe) => (CompletionPart::Target, content_start, pipe),
        None => (CompletionPart::Target, content_start, content_end),
    };
    let query_end = cursor.min(replace_end);
    let query = line[replace_start..query_end.max(replace_start)].to_owned();
    let embed = open > 0 && line.as_bytes().get(open - 1) == Some(&b'!');
    Some(CompletionTrigger {
        query,
        replace_range: replace_start..replace_end,
        part,
        embed,
        closed: close.is_some(),
    })
}

/// Detect a completion trigger from a full document and a byte caret.
pub fn completion_trigger_at(text: &str, cursor: usize) -> Option<CompletionTrigger> {
    let cursor = boundary(text, cursor);
    let line_start = text[..cursor].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[cursor..]
        .find('\n')
        .map_or(text.len(), |at| cursor + at);
    let line = &text[line_start..line_end];
    let code = completion_code_state_at(text, cursor);
    completion_trigger(line, cursor - line_start, code)
}

/// Build the patch that replaces the trigger's active part with `title`.
///
/// A target completion becomes `[[title]]` (or `![[title]]` for embeds) and
/// keeps an existing `|label` or closing `]]`. A label completion replaces
/// only the label, keeping the target before `|`. The returned ranges are
/// relative to the line passed to [`completion_trigger`].
pub fn completion_patch(line: &str, trigger: &CompletionTrigger, title: &str) -> EditPatch {
    let range = trigger.replace_range.clone();
    let suffix = line.get(range.end..).unwrap_or("");
    let has_closing = suffix.starts_with("]]");
    let has_alias = suffix.starts_with('|');
    let (insert, caret) = match trigger.part {
        CompletionPart::Label => {
            if has_closing {
                (title.to_owned(), range.start + title.len() + 2)
            } else {
                (format!("{title}]]"), range.start + title.len() + 2)
            }
        }
        CompletionPart::Target => {
            if has_alias {
                (title.to_owned(), range.start + title.len())
            } else if has_closing {
                (title.to_owned(), range.start + title.len() + 2)
            } else {
                (format!("{title}]]"), range.start + title.len() + 2)
            }
        }
    };
    EditPatch {
        range,
        insert,
        caret,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchTier {
    Exact,
    Prefix,
    Substring,
    NormalizedExact,
    NormalizedPrefix,
    NormalizedSubstring,
}

/// Rank page candidates for `query` and return at most `limit` of them.
///
/// Exact and case-sensitive prefix matches come before substring matches,
/// followed by NFKC/case-insensitive matches in the same order. Ties use the
/// most recently updated page, then the most linked page, then title and id.
/// An empty (or whitespace-only) query returns recent pages.
pub fn rank_link_candidates(
    candidates: &[LinkCompletionCandidate],
    query: &str,
    limit: usize,
) -> Vec<LinkCompletionCandidate> {
    if limit == 0 {
        return Vec::new();
    }
    let mut matched: Vec<(Option<MatchTier>, &LinkCompletionCandidate)> = candidates
        .iter()
        .filter_map(|candidate| {
            let tier = if query.trim().is_empty() {
                Some(None)
            } else {
                match_tier(&candidate.title, query).map(Some)
            };
            tier.map(|tier| (tier, candidate))
        })
        .collect();
    matched.sort_by(|(left_tier, left), (right_tier, right)| {
        left_tier
            .cmp(right_tier)
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| right.link_count.cmp(&left.link_count))
            .then_with(|| left.title.cmp(&right.title))
            .then_with(|| left.id.cmp(&right.id))
    });
    matched.truncate(limit);
    matched
        .into_iter()
        .map(|(_, candidate)| candidate.clone())
        .collect()
}

fn match_tier(title: &str, query: &str) -> Option<MatchTier> {
    if title == query {
        return Some(MatchTier::Exact);
    }
    if title.starts_with(query) {
        return Some(MatchTier::Prefix);
    }
    if title.contains(query) {
        return Some(MatchTier::Substring);
    }
    let title = normalize_search(title);
    let query = normalize_search(query);
    if title == query {
        Some(MatchTier::NormalizedExact)
    } else if title.starts_with(&query) {
        Some(MatchTier::NormalizedPrefix)
    } else if title.contains(&query) {
        Some(MatchTier::NormalizedSubstring)
    } else {
        None
    }
}

fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Whether the line containing `offset` is a fenced code line or inside one.
fn in_code_fence_at(text: &str, offset: usize) -> bool {
    let target = text[..offset.min(text.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count();
    let mut fence: Option<(u8, usize)> = None;
    for (line_index, line) in text.split('\n').enumerate() {
        let content = line.trim_end_matches('\r');
        let trimmed = content.trim_start_matches([' ', '\t']);
        let fence_text = trimmed.strip_prefix('!').unwrap_or(trimmed);
        let opening = fence_text
            .as_bytes()
            .first()
            .copied()
            .filter(|byte| *byte == b'`' || *byte == b'~')
            .and_then(|ch| {
                let len = fence_text.bytes().take_while(|byte| *byte == ch).count();
                (len >= 3).then_some((ch, len))
            });
        if let Some((ch, len)) = fence {
            if line_index == target {
                return true;
            }
            let trimmed = content.trim_start_matches([' ', '\t']);
            let run = trimmed.bytes().take_while(|byte| *byte == ch).count();
            if run >= len && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if let Some((ch, len)) = opening {
            if line_index == target {
                return true;
            }
            fence = Some((ch, len));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(line: &str, patch: &EditPatch) -> String {
        let mut out = String::with_capacity(line.len());
        out.push_str(&line[..patch.range.start]);
        out.push_str(&patch.insert);
        out.push_str(&line[patch.range.end..]);
        out
    }

    fn candidate(
        id: &str,
        title: &str,
        updated_at: i64,
        link_count: usize,
    ) -> LinkCompletionCandidate {
        LinkCompletionCandidate {
            id: id.to_owned(),
            title: title.to_owned(),
            updated_at,
            link_count,
        }
    }

    #[test]
    fn detects_a_target_trigger_and_commits_a_closed_link() {
        let line = "see [[Ti";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.query, "Ti");
        assert_eq!(trigger.replace_range, 6..8);
        assert_eq!(trigger.part, CompletionPart::Target);
        assert!(!trigger.embed);
        assert!(!trigger.closed);
        let patch = completion_patch(line, &trigger, "Title");
        assert_eq!(apply(line, &patch), "see [[Title]]");
        assert_eq!(patch.caret, 13);
    }

    #[test]
    fn does_not_duplicate_existing_closing_brackets() {
        let line = "[[foo]]";
        let trigger = completion_trigger(line, 5, CompletionCodeState::default()).unwrap();
        assert!(trigger.closed);
        let patch = completion_patch(line, &trigger, "Title");
        assert_eq!(apply(line, &patch), "[[Title]]");

        let line = "[[]]";
        let trigger = completion_trigger(line, 2, CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.query, "");
        assert_eq!(trigger.replace_range, 2..2);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Empty")),
            "[[Empty]]"
        );
    }

    #[test]
    fn detects_alias_target_and_label_parts() {
        // Inside the target, before `|`: the alias is preserved.
        let line = "[[foo|bar]]";
        let trigger = completion_trigger(line, 4, CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Target);
        assert_eq!(trigger.query, "fo");
        assert_eq!(trigger.replace_range, 2..5);
        let patch = completion_patch(line, &trigger, "Foo");
        assert_eq!(apply(line, &patch), "[[Foo|bar]]");
        assert_eq!(patch.caret, 5);

        // Caret just before `|` is still the target part.
        let trigger = completion_trigger(line, 5, CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Target);
        assert_eq!(trigger.query, "foo");
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Foo")),
            "[[Foo|bar]]"
        );

        // Inside the label, only the label is replaced.
        let trigger = completion_trigger(line, 9, CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Label);
        assert_eq!(trigger.query, "bar");
        assert_eq!(trigger.replace_range, 6..9);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Bar")),
            "[[foo|Bar]]"
        );
    }

    #[test]
    fn alias_label_handles_open_and_auto_closed_forms() {
        let line = "[[foo|";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Label);
        assert_eq!(trigger.query, "");
        assert_eq!(trigger.replace_range, 6..6);
        assert!(!trigger.closed);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Title")),
            "[[foo|Title]]"
        );

        let line = "[[foo|]]";
        let trigger = completion_trigger(line, 6, CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Label);
        assert_eq!(trigger.query, "");
        assert_eq!(trigger.replace_range, 6..6);
        assert!(trigger.closed);
        let patch = completion_patch(line, &trigger, "Title");
        assert_eq!(apply(line, &patch), "[[foo|Title]]");
        assert_eq!(patch.caret, 13);

        let line = "[[foo|bar";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.part, CompletionPart::Label);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Bar")),
            "[[foo|Bar]]"
        );
    }

    #[test]
    fn code_fences_and_inline_code_suppress_completion() {
        let line = "[[foo";
        assert!(
            completion_trigger(
                line,
                line.len(),
                CompletionCodeState {
                    in_code_fence: true,
                    in_inline_code: false,
                }
            )
            .is_none()
        );
        assert!(
            completion_trigger(
                line,
                line.len(),
                CompletionCodeState {
                    in_code_fence: false,
                    in_inline_code: true,
                }
            )
            .is_none()
        );

        let doc = "```rust\n[[in fence]]\n```\n[[after";
        let fence_cursor = doc.find("[[in fence]]").unwrap();
        assert!(completion_code_state_at(doc, fence_cursor).in_code_fence);
        assert!(completion_trigger_at(doc, fence_cursor).is_none());
        let after = doc.find("[[after").unwrap();
        assert!(!completion_code_state_at(doc, after).in_code_fence);
        assert_eq!(
            completion_trigger_at(doc, doc.len()).unwrap().query,
            "after"
        );

        let doc = "text `<code>` [[visible";
        let inline = doc.find("[[visible").unwrap();
        let state = completion_code_state_at(doc, inline);
        assert!(!state.in_inline_code);
        assert_eq!(
            completion_trigger_at(doc, doc.len()).unwrap().query,
            "visible"
        );
        let inside = doc.find("<code>").unwrap();
        assert!(completion_code_state_at(doc, inside).in_inline_code);
        assert!(completion_trigger_at(doc, inside).is_none());
    }

    #[test]
    fn embed_triggers_are_distinct_from_page_links() {
        let line = "![[foo";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert!(trigger.embed);
        assert_eq!(trigger.query, "foo");
        assert_eq!(trigger.replace_range, 3..6);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "image.png")),
            "![[image.png]]"
        );

        let line = "![[foo|label]]";
        let trigger = completion_trigger(line, 8, CompletionCodeState::default()).unwrap();
        assert!(trigger.embed);
        assert_eq!(trigger.part, CompletionPart::Label);
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "Label")),
            "![[foo|Label]]"
        );

        let line = "[[foo";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert!(!trigger.embed);
    }

    #[test]
    fn utf8_cursors_and_queries_stay_on_character_boundaries() {
        let line = "[[日本語";
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.query, "日本語");
        assert_eq!(trigger.replace_range, 2..line.len());
        let patch = completion_patch(line, &trigger, "日本語ページ");
        assert_eq!(apply(line, &patch), "[[日本語ページ]]");
        assert_eq!(patch.caret, "[[日本語ページ]]".len());

        // A caret in the middle of a character is clamped, never sliced.
        let line = "[[日本語";
        let trigger = completion_trigger(line, 3, CompletionCodeState::default()).unwrap();
        assert!(line.is_char_boundary(trigger.replace_range.start));
        assert!(line.is_char_boundary(trigger.replace_range.end));
        assert_eq!(trigger.query, "");
        assert!(apply(line, &completion_patch(line, &trigger, "本")).starts_with("[[本"));

        let line = "[[📘メモ";
        let trigger = completion_trigger(line, 5, CompletionCodeState::default()).unwrap();
        assert!(line.is_char_boundary(trigger.replace_range.start));
        assert!(line.is_char_boundary(trigger.replace_range.end));
        let trigger = completion_trigger(line, line.len(), CompletionCodeState::default()).unwrap();
        assert_eq!(trigger.query, "📘メモ");
        assert_eq!(
            apply(line, &completion_patch(line, &trigger, "メモ")),
            "[[メモ]]"
        );
    }

    #[test]
    fn closed_links_and_plain_text_do_not_trigger() {
        let state = CompletionCodeState::default();
        assert!(completion_trigger("plain text", 10, state).is_none());
        assert!(completion_trigger("[[foo]]", 7, state).is_none());
        assert!(completion_trigger("[[foo]]", 6, state).is_none());
        assert!(completion_trigger("[[foo]]", 5, state).is_some());
        assert!(completion_trigger("[", 1, state).is_none());
        assert!(completion_trigger("", 0, state).is_none());
    }

    #[test]
    fn ranks_exact_prefix_substring_then_normalized_matches() {
        let candidates = vec![
            candidate("sub", "x foo", 100, 0),
            candidate("exact", "foo", 1, 0),
            candidate("prefix", "foo bar", 1, 0),
            candidate("norm-exact", "FOO", 999, 0),
            candidate("norm-prefix", "Foo bar", 999, 0),
            candidate("norm-sub", "x FOO", 999, 0),
            candidate("none", "bar", 9999, 100),
        ];
        let ranked = rank_link_candidates(&candidates, "foo", 10);
        let titles: Vec<&str> = ranked.iter().map(|page| page.title.as_str()).collect();
        assert_eq!(
            titles,
            ["foo", "foo bar", "x foo", "FOO", "Foo bar", "x FOO"]
        );
    }

    #[test]
    fn empty_query_returns_recent_pages_and_honors_limit() {
        let candidates = vec![
            candidate("a", "A", 10, 1),
            candidate("b", "B", 30, 1),
            candidate("c", "C", 20, 5),
            candidate("d", "D", 20, 9),
        ];
        let ranked = rank_link_candidates(&candidates, "", 10);
        let ids: Vec<&str> = ranked.iter().map(|page| page.id.as_str()).collect();
        assert_eq!(ids, ["b", "d", "c", "a"]);
        assert_eq!(rank_link_candidates(&candidates, "   ", 10).len(), 4);
        assert_eq!(rank_link_candidates(&candidates, "", 2).len(), 2);
        assert!(rank_link_candidates(&candidates, "", 0).is_empty());
    }

    #[test]
    fn ranking_uses_link_count_and_title_as_deterministic_tie_breakers() {
        let candidates = vec![
            candidate("z", "Beta", 5, 1),
            candidate("a", "Alpha", 5, 2),
            candidate("c", "Gamma", 5, 2),
        ];
        let ranked = rank_link_candidates(&candidates, "", 10);
        let ids: Vec<&str> = ranked.iter().map(|page| page.id.as_str()).collect();
        assert_eq!(ids, ["a", "c", "z"]);
    }

    #[test]
    fn ranking_normalizes_width_and_case() {
        let candidates = vec![
            candidate("full", "foo", 1, 0),
            candidate("kana", "カタカナ", 1, 0),
        ];
        let ranked = rank_link_candidates(&candidates, "ＦＯＯ", 10);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].id, "full");
        let ranked = rank_link_candidates(&candidates, "ｶﾀｶﾅ", 10);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].id, "kana");
    }
}
