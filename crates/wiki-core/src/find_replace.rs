//! In-page find and replace matching for the Folio search bar.
//!
//! Literal queries are escaped before compiling, while regex mode compiles
//! the author's pattern directly. Invalid patterns come back as an error
//! string instead of panicking so the UI can show them safely.

use regex::{NoExpand, Regex, RegexBuilder};
use std::ops::Range;

/// How a query is matched against the page body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    /// Match letter case exactly. The default is case-insensitive.
    pub case_sensitive: bool,
    /// Treat the query as a regular expression instead of literal text.
    pub regex: bool,
}

fn compile(query: &str, options: SearchOptions) -> Result<Regex, String> {
    let pattern = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|error| error.to_string())
}

/// Finds every non-empty match of `query` in `text`, in source order.
/// An empty query matches nothing. An invalid regex returns its error text.
pub fn find_matches(
    text: &str,
    query: &str,
    options: SearchOptions,
) -> Result<Vec<Range<usize>>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let regex = compile(query, options)?;
    Ok(regex
        .find_iter(text)
        .filter(|found| found.start() < found.end())
        .map(|found| found.start()..found.end())
        .collect())
}

/// Replaces every match of `query` in `text`. Returns `None` when the text
/// would not change. In regex mode `$1`-style capture references expand; in
/// literal mode the replacement is used verbatim.
pub fn replace_all(
    text: &str,
    query: &str,
    options: SearchOptions,
    replacement: &str,
) -> Result<Option<String>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let regex = compile(query, options)?;
    if !options.regex {
        let next = regex.replace_all(text, NoExpand(replacement)).into_owned();
        return Ok((next != text).then_some(next));
    }
    // Only replace non-empty matches, matching `find_matches`; zero-width
    // matches would otherwise insert the replacement where nothing matched.
    let mut out = String::with_capacity(text.len());
    let mut last_end = 0usize;
    for captures in regex.captures_iter(text) {
        let Some(matched) = captures.get(0) else {
            continue;
        };
        if matched.is_empty() {
            continue;
        }
        out.push_str(&text[last_end..matched.start()]);
        captures.expand(replacement, &mut out);
        last_end = matched.end();
    }
    out.push_str(&text[last_end..]);
    Ok((out != text).then_some(out))
}

/// The text one match at `range` is replaced with. Regex mode expands
/// capture references from the matched slice; literal mode keeps the
/// replacement verbatim.
pub fn replacement_for(
    text: &str,
    range: Range<usize>,
    query: &str,
    options: SearchOptions,
    replacement: &str,
) -> Result<String, String> {
    if range.start > range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return Err(format!(
            "invalid match range {}..{} for text of {} bytes",
            range.start,
            range.end,
            text.len()
        ));
    }
    if !options.regex || query.is_empty() {
        return Ok(replacement.to_owned());
    }
    let regex = compile(query, options)?;
    let slice = &text[range];
    Ok(match regex.captures(slice) {
        Some(captures) => {
            let mut out = String::new();
            captures.expand(replacement, &mut out);
            out
        }
        None => replacement.to_owned(),
    })
}

/// Replaces one known match range. Returns `None` when the range is invalid
/// or the replacement leaves the text unchanged. Regex mode expands capture
/// references from the matched slice; literal mode keeps the replacement
/// verbatim.
pub fn replace_one(
    text: &str,
    range: Range<usize>,
    query: &str,
    options: SearchOptions,
    replacement: &str,
) -> Result<Option<String>, String> {
    if query.is_empty()
        || range.start > range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return Ok(None);
    }
    let inserted = replacement_for(text, range.clone(), query, options, replacement)?;
    if inserted == text[range.clone()] {
        return Ok(None);
    }
    let mut out = String::with_capacity(text.len() + inserted.len() - range.len());
    out.push_str(&text[..range.start]);
    out.push_str(&inserted);
    out.push_str(&text[range.end..]);
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(case_sensitive: bool) -> SearchOptions {
        SearchOptions {
            case_sensitive,
            regex: false,
        }
    }

    fn regex(case_sensitive: bool) -> SearchOptions {
        SearchOptions {
            case_sensitive,
            regex: true,
        }
    }

    #[test]
    fn finds_literal_matches_case_insensitively_by_default() {
        let text = "Alpha alpha ALPHA";
        let found = find_matches(text, "alpha", SearchOptions::default()).unwrap();
        assert_eq!(found, vec![0..5, 6..11, 12..17]);
    }

    #[test]
    fn case_sensitive_toggle_narrows_matches() {
        let text = "Alpha alpha ALPHA";
        let found = find_matches(text, "alpha", literal(true)).unwrap();
        assert_eq!(found, vec![6..11]);
    }

    #[test]
    fn regex_mode_finds_patterns_and_invalid_patterns_error_safely() {
        let text = "a1 b22 c333";
        let found = find_matches(text, r"\d+", regex(false)).unwrap();
        assert_eq!(found, vec![1..2, 4..6, 8..11]);
        let err = find_matches(text, "(", regex(false)).unwrap_err();
        assert!(!err.is_empty(), "an invalid regex reports an error");
    }

    #[test]
    fn regex_respects_case_sensitivity() {
        let text = "Foo foo FOO";
        assert_eq!(find_matches(text, "foo", regex(true)).unwrap(), vec![4..7]);
        assert_eq!(
            find_matches(text, "foo", regex(false)).unwrap(),
            vec![0..3, 4..7, 8..11]
        );
    }

    #[test]
    fn empty_query_matches_nothing() {
        assert!(
            find_matches("abc", "", SearchOptions::default())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            replace_all("abc", "", SearchOptions::default(), "x").unwrap(),
            None
        );
    }

    #[test]
    fn replace_one_replaces_the_given_match() {
        let text = "foo bar foo";
        let next = replace_one(text, 0..3, "foo", literal(false), "baz")
            .unwrap()
            .unwrap();
        assert_eq!(next, "baz bar foo");
        let next = replace_one(text, 8..11, "foo", literal(false), "baz")
            .unwrap()
            .unwrap();
        assert_eq!(next, "foo bar baz");
        assert_eq!(
            replace_one(text, 0..3, "missing", literal(false), "x").unwrap(),
            Some("x bar foo".to_owned())
        );
    }

    #[test]
    fn replace_all_handles_literal_and_regex_replacements() {
        let text = "a1 b22";
        assert_eq!(
            replace_all(text, r"\d+", regex(false), "#").unwrap(),
            Some("a# b#".to_owned())
        );
        assert_eq!(
            replace_all("Alpha alpha", "alpha", literal(false), "$0").unwrap(),
            Some("$0 $0".to_owned()),
            "literal mode keeps a dollar sign verbatim"
        );
        assert_eq!(
            replace_all("2026-11-16", r"(\d+)-(\d+)-(\d+)", regex(false), "$3/$2/$1").unwrap(),
            Some("16/11/2026".to_owned())
        );
        assert_eq!(
            replace_all("same", "same", literal(false), "same").unwrap(),
            None
        );
    }

    #[test]
    fn regex_replacement_expands_captures_for_one_match() {
        let text = "date 2026-11-16 end";
        let range = find_matches(text, r"(\d+)-(\d+)-(\d+)", regex(false)).unwrap()[0].clone();
        let next = replace_one(text, range, r"(\d+)-(\d+)-(\d+)", regex(false), "$3/$2/$1")
            .unwrap()
            .unwrap();
        assert_eq!(next, "date 16/11/2026 end");
    }

    #[test]
    fn replacement_rejects_out_of_bounds_or_non_boundary_ranges() {
        assert_eq!(
            replace_one("あ", 0..1, "あ", literal(false), "x").unwrap(),
            None
        );
        assert_eq!(
            replace_one("abc", 1..9, "bc", literal(false), "x").unwrap(),
            None
        );
    }

    #[test]
    fn replacement_for_rejects_invalid_ranges_instead_of_panicking() {
        let text = "あいう";
        for (start, end) in [(0, 1), (1, 0), (3, 4), (0, 4), (9, 2), (0, usize::MAX)] {
            let range = start..end;
            let error = replacement_for(text, range.clone(), "(.)", regex(false), "$1")
                .expect_err("invalid regex range must error");
            assert!(!error.is_empty());
            assert!(
                replacement_for(text, range.clone(), "x", literal(false), "y").is_err(),
                "{range:?}"
            );
        }
        assert_eq!(
            replacement_for(text, 0..3, "(.)", regex(false), "$1").unwrap(),
            "あ"
        );
        assert_eq!(
            replacement_for(text, 3..6, "x", literal(false), "y").unwrap(),
            "y"
        );
    }

    #[test]
    fn replace_all_skips_zero_width_matches() {
        assert_eq!(
            replace_all("bbb", "a*", regex(false), "X").unwrap(),
            None,
            "empty matches alone leave the text unchanged"
        );
        assert_eq!(
            replace_all("aab", "a*", regex(false), "X").unwrap(),
            Some("Xb".to_owned()),
            "only the non-empty `aa` match is replaced"
        );
        assert_eq!(
            replace_all("aab", "(a*)", regex(false), "[$1]").unwrap(),
            Some("[aa]b".to_owned()),
            "capture expansion still applies to non-empty matches"
        );
        assert_eq!(
            replace_all("b", "^", regex(false), "X").unwrap(),
            None,
            "an anchored empty match must not insert the replacement"
        );
        // The zero-width `^` branch is skipped; the non-empty `a` at 1..2 is
        // the only match, exactly like `find_matches`.
        assert_eq!(find_matches("ba", "^|a", regex(false)).unwrap(), vec![1..2]);
        assert_eq!(
            replace_all("ba", "^|a", regex(false), "X").unwrap(),
            Some("bX".to_owned())
        );
    }
}
