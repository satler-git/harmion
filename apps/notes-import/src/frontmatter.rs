//! Minimal frontmatter reader for Obsidian notes.
//!
//! This deliberately supports only the YAML shapes used by the existing
//! vaults: top-level `key: scalar`, inline lists, and block lists. Nested
//! mappings are preserved as strings instead of being interpreted.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FmValue {
    Scalar(String),
    List(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    pub body: String,
    pub values: Vec<(String, FmValue)>,
}

pub fn parse(raw: &str) -> Frontmatter {
    let Some((frontmatter, body)) = split(raw) else {
        return Frontmatter {
            body: raw.to_owned(),
            values: Vec::new(),
        };
    };
    Frontmatter {
        body: body.to_owned(),
        values: parse_values(frontmatter),
    }
}

fn split(raw: &str) -> Option<(&str, &str)> {
    let offset = if raw.starts_with("---\r\n") {
        5
    } else if raw.starts_with("---\n") {
        4
    } else {
        return None;
    };
    let rest = &raw[offset..];
    let mut cursor = 0usize;
    for line in rest.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        if text == "---" {
            return Some((&rest[..cursor], &rest[cursor + line.len()..]));
        }
        cursor += line.len();
    }
    None
}

fn parse_values(frontmatter: &str) -> Vec<(String, FmValue)> {
    let lines: Vec<&str> = frontmatter
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut values = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            index += 1;
            continue;
        }
        // Stray indented prose belongs to a previous key; a top-level key has
        // no leading whitespace.
        if line.starts_with(' ') || line.starts_with('\t') {
            index += 1;
            continue;
        }
        let Some((key, raw_value)) = line.split_once(':') else {
            index += 1;
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            index += 1;
            continue;
        }
        let raw_value = raw_value.trim();
        if raw_value.is_empty() {
            let mut items = Vec::new();
            let mut continuation = Vec::new();
            let mut next = index + 1;
            while next < lines.len() {
                let candidate = lines[next];
                let candidate_trimmed = candidate.trim();
                if candidate_trimmed.is_empty() {
                    next += 1;
                    continue;
                }
                if let Some(item) = candidate_trimmed.strip_prefix('-')
                    && (item.is_empty() || item.starts_with(char::is_whitespace))
                {
                    items.push(unquote(unquote(item.trim())).to_owned());
                    next += 1;
                    continue;
                }
                if candidate.starts_with(' ') || candidate.starts_with('\t') {
                    continuation.push(candidate_trimmed.to_owned());
                    next += 1;
                    continue;
                }
                break;
            }
            let value = if !items.is_empty() {
                FmValue::List(items)
            } else if !continuation.is_empty() {
                FmValue::Scalar(continuation.join("\n"))
            } else {
                FmValue::Scalar(String::new())
            };
            values.push((key.to_owned(), value));
            index = next;
            continue;
        }
        if raw_value == "|" || raw_value == ">" {
            let folded = raw_value == ">";
            let mut parts = Vec::new();
            let mut next = index + 1;
            while next < lines.len()
                && (lines[next].starts_with(' ') || lines[next].starts_with('\t'))
            {
                parts.push(lines[next].trim().to_owned());
                next += 1;
            }
            let value = if folded {
                parts.join(" ")
            } else {
                parts.join("\n")
            };
            values.push((key.to_owned(), FmValue::Scalar(value)));
            index = next;
            continue;
        }
        values.push((key.to_owned(), parse_value(raw_value)));
        index += 1;
    }
    values
}

fn parse_value(raw: &str) -> FmValue {
    let raw = raw.trim();
    if let Some(unquoted) = quoted(raw) {
        return FmValue::Scalar(unquote(unquoted).to_owned());
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = &raw[1..raw.len() - 1];
        let items = split_inline(inner)
            .into_iter()
            .map(|item| unquote(item.trim()))
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect();
        return FmValue::List(items);
    }
    FmValue::Scalar(raw.to_owned())
}

fn split_inline(inner: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut start = 0usize;
    let mut quote = None::<char>;
    for (index, ch) in inner.char_indices() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == ',' => {
                items.push(&inner[start..index]);
                start = index + 1;
            }
            None => {}
        }
    }
    items.push(&inner[start..]);
    items
}

fn quoted(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        Some(&raw[1..raw.len() - 1])
    } else {
        None
    }
}

fn unquote(raw: &str) -> &str {
    quoted(raw).unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scalars_lists_and_quoted_arrays() {
        let raw = "---\ntitle: '\"Book\"'\nauthor: \"[A, B]\"\naliases:\n  - Daw\n  - DTM\ntags:\n  - \"#blog/post\"\nurl:\n- https://example.com\n---\nbody\n";
        let parsed = parse(raw);
        assert_eq!(parsed.body, "body\n");
        assert_eq!(
            parsed.values,
            vec![
                ("title".into(), FmValue::Scalar("Book".into())),
                ("author".into(), FmValue::Scalar("[A, B]".into())),
                (
                    "aliases".into(),
                    FmValue::List(vec!["Daw".into(), "DTM".into()])
                ),
                ("tags".into(), FmValue::List(vec!["#blog/post".into()])),
                (
                    "url".into(),
                    FmValue::List(vec!["https://example.com".into()])
                ),
            ]
        );
    }

    #[test]
    fn supports_crlf_and_missing_closer() {
        let parsed = parse("---\r\nkey: value\r\n---\r\nbody\r\n");
        assert_eq!(parsed.body, "body\r\n");
        assert_eq!(
            parsed.values,
            vec![("key".into(), FmValue::Scalar("value".into()))]
        );
        let parsed = parse("---\nkey: value\nbody\n");
        assert_eq!(parsed.body, "---\nkey: value\nbody\n");
        assert!(parsed.values.is_empty());
    }

    #[test]
    fn parses_inline_list_without_quotes() {
        let parsed = parse("---\ntags: [a, \"b, c\"]\n---\n");
        assert_eq!(
            parsed.values,
            vec![(
                "tags".into(),
                FmValue::List(vec!["a".into(), "b, c".into()])
            )]
        );
    }
}
