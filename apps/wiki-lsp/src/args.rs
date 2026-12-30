//! Parsing and schema validation for `![provider(args)]` arguments.
//!
//! Arguments are a comma-separated list of `key: value` pairs (with a legacy
//! `query(...)` entry tolerated) or a JSON object. Values may be strings,
//! numbers, booleans, `null`, arrays or objects; bare tokens such as dates and
//! ids are treated as strings.

use serde_json::{Number, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum ArgValue {
    Json(Value),
    Bare(String),
}

impl ArgValue {
    pub fn json_type(&self) -> &'static str {
        match self {
            Self::Bare(_) => "string",
            Self::Json(Value::Null) => "null",
            Self::Json(Value::Bool(_)) => "boolean",
            Self::Json(Value::Number(number)) => {
                if number.is_i64() || number.is_u64() {
                    "integer"
                } else {
                    "number"
                }
            }
            Self::Json(Value::String(_)) => "string",
            Self::Json(Value::Array(_)) => "array",
            Self::Json(Value::Object(_)) => "object",
        }
    }

    pub fn matches_type(&self, expected: &str) -> bool {
        match expected {
            "string" => {
                matches!(self, Self::Bare(_)) || matches!(self, Self::Json(Value::String(_)))
            }
            "integer" => matches!(
                self,
                Self::Json(Value::Number(number)) if number.is_i64() || number.is_u64()
            ),
            "number" => matches!(self, Self::Json(Value::Number(_))),
            "boolean" => matches!(self, Self::Json(Value::Bool(_))),
            "array" => matches!(self, Self::Json(Value::Array(_))),
            "object" => matches!(self, Self::Json(Value::Object(_))),
            "null" => matches!(self, Self::Json(Value::Null)),
            _ => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArgEntry {
    pub key: String,
    pub key_start: usize,
    pub key_end: usize,
    pub value: ArgValue,
    pub value_start: usize,
    pub value_end: usize,
    pub legacy_query: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgError {
    pub message: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedArgs {
    pub entries: Vec<ArgEntry>,
    pub json_object: bool,
}

impl ParsedArgs {
    pub fn has_key(&self, key: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| !entry.legacy_query && entry.key == key)
    }
}

pub fn parse_args(args: &str) -> Result<ParsedArgs, ArgError> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Ok(ParsedArgs {
            entries: Vec::new(),
            json_object: false,
        });
    }
    let base = args.len() - args.trim_start().len();
    if trimmed.starts_with('{') {
        return parse_json_object(trimmed, base);
    }

    let segments = split_top_level(args)?;
    let mut entries = Vec::new();
    for (start, end) in segments {
        let segment = &args[start..end];
        let leading = segment.len() - segment.trim_start().len();
        let trimmed_segment = segment.trim();
        if trimmed_segment.is_empty() {
            continue;
        }
        let segment_start = start + leading;
        let segment_end = segment_start + trimmed_segment.len();

        if is_legacy_query(trimmed_segment) {
            entries.push(ArgEntry {
                key: "query".to_owned(),
                key_start: segment_start,
                key_end: segment_start + "query".len(),
                value: ArgValue::Bare(trimmed_segment.to_owned()),
                value_start: segment_start,
                value_end: segment_end,
                legacy_query: true,
            });
            continue;
        }

        let Some(colon) = find_top_level_colon(trimmed_segment) else {
            return Err(ArgError {
                message: "expected `key: value`".to_owned(),
                start: segment_start,
                end: segment_end,
            });
        };
        let key_raw = &trimmed_segment[..colon];
        let key = key_raw.trim();
        if key.is_empty() {
            return Err(ArgError {
                message: "missing argument name".to_owned(),
                start: segment_start,
                end: segment_start + colon,
            });
        }
        if !valid_key(key) {
            return Err(ArgError {
                message: format!("invalid argument name `{key}`"),
                start: segment_start,
                end: segment_start + colon,
            });
        }
        let key_leading = key_raw.len() - key_raw.trim_start().len();
        let key_start = segment_start + key_leading;
        let key_end = key_start + key.len();

        let value_raw = &trimmed_segment[colon + 1..];
        let value_trimmed = value_raw.trim();
        if value_trimmed.is_empty() {
            return Err(ArgError {
                message: format!("missing value for `{key}`"),
                start: segment_start + colon,
                end: segment_end,
            });
        }
        let value_leading = value_raw.len() - value_raw.trim_start().len();
        let value_start = segment_start + colon + 1 + value_leading;
        let value_end = value_start + value_trimmed.len();
        let value = parse_value(value_trimmed, key, value_start)?;
        entries.push(ArgEntry {
            key: key.to_owned(),
            key_start,
            key_end,
            value,
            value_start,
            value_end,
            legacy_query: false,
        });
    }
    Ok(ParsedArgs {
        entries,
        json_object: false,
    })
}

fn parse_json_object(trimmed: &str, base: usize) -> Result<ParsedArgs, ArgError> {
    let value: Value = serde_json::from_str(trimmed).map_err(|error| ArgError {
        message: format!("invalid JSON arguments: {error}"),
        start: base,
        end: base + trimmed.len(),
    })?;
    let object = value.as_object().ok_or_else(|| ArgError {
        message: "JSON arguments must be an object".to_owned(),
        start: base,
        end: base + trimmed.len(),
    })?;
    let mut entries = Vec::with_capacity(object.len());
    for (key, value) in object {
        let needle = format!("\"{key}\"");
        let (key_start, key_end) = match trimmed.find(&needle) {
            Some(offset) => {
                let start = base + offset + 1;
                (start, start + key.len())
            }
            None => (base, base),
        };
        entries.push(ArgEntry {
            key: key.clone(),
            key_start,
            key_end,
            value: ArgValue::Json(value.clone()),
            value_start: base,
            value_end: base + trimmed.len(),
            legacy_query: false,
        });
    }
    Ok(ParsedArgs {
        entries,
        json_object: true,
    })
}

fn parse_value(value: &str, key: &str, offset: usize) -> Result<ArgValue, ArgError> {
    let end = offset + value.len();
    if value.starts_with('{') || value.starts_with('[') {
        let parsed: Value = serde_json::from_str(value).map_err(|error| ArgError {
            message: format!("invalid JSON value for `{key}`: {error}"),
            start: offset,
            end,
        })?;
        return Ok(ArgValue::Json(parsed));
    }
    if value.starts_with('"') {
        let parsed: Value = serde_json::from_str(value).map_err(|error| ArgError {
            message: format!("invalid string value for `{key}`: {error}"),
            start: offset,
            end,
        })?;
        return Ok(ArgValue::Json(parsed));
    }
    if value.starts_with('\'') {
        let inner = value
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
            .ok_or_else(|| ArgError {
                message: format!("unterminated string value for `{key}`"),
                start: offset,
                end,
            })?;
        if inner.contains('\'') {
            return Err(ArgError {
                message: format!("unterminated string value for `{key}`"),
                start: offset,
                end,
            });
        }
        return Ok(ArgValue::Json(Value::String(inner.to_owned())));
    }
    match value {
        "true" => return Ok(ArgValue::Json(Value::Bool(true))),
        "false" => return Ok(ArgValue::Json(Value::Bool(false))),
        "null" => return Ok(ArgValue::Json(Value::Null)),
        _ => {}
    }
    if let Ok(integer) = value.parse::<i64>() {
        return Ok(ArgValue::Json(Value::Number(Number::from(integer))));
    }
    if let Ok(number) = value.parse::<f64>()
        && let Some(number) = Number::from_f64(number)
    {
        return Ok(ArgValue::Json(Value::Number(number)));
    }
    Ok(ArgValue::Bare(value.to_owned()))
}

fn is_legacy_query(segment: &str) -> bool {
    segment.starts_with("query(") && segment.ends_with(')')
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

/// Split on top-level commas, respecting quotes and nested brackets.
fn split_top_level(input: &str) -> Result<Vec<(usize, usize)>, ArgError> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    let mut stack = Vec::new();
    let mut quote: Option<(char, usize)> = None;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some((active, _)) = quote {
            if ch == '\\' {
                chars.next();
                continue;
            }
            if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some((ch, index)),
            '(' | '[' | '{' => stack.push((ch, index)),
            ')' | ']' | '}' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                match stack.pop() {
                    Some((open, _)) if open == expected => {}
                    _ => {
                        return Err(ArgError {
                            message: format!("unexpected `{ch}`"),
                            start: index,
                            end: index + ch.len_utf8(),
                        });
                    }
                }
            }
            ',' if stack.is_empty() => {
                segments.push((start, index));
                start = index + 1;
            }
            _ => {}
        }
    }
    if let Some((_, quote_start)) = quote {
        return Err(ArgError {
            message: "unterminated string".to_owned(),
            start: quote_start,
            end: input.len(),
        });
    }
    if let Some((open, open_start)) = stack.last() {
        return Err(ArgError {
            message: format!("unclosed `{open}`"),
            start: *open_start,
            end: input.len(),
        });
    }
    segments.push((start, input.len()));
    Ok(segments)
}

fn find_top_level_colon(input: &str) -> Option<usize> {
    let mut stack = Vec::new();
    let mut quote: Option<char> = None;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
                continue;
            }
            if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' | '[' | '{' => stack.push(ch),
            ')' | ']' | '}' => {
                stack.pop();
            }
            ':' if stack.is_empty() => return Some(index),
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrentArgument {
    pub used_keys: Vec<String>,
    pub key_prefix: String,
    pub value_prefix: Option<String>,
    pub value_start: Option<usize>,
    pub segment_index: usize,
}

/// Describe the argument being edited at the end of `args` (text before the
/// cursor). Tolerates incomplete quotes/brackets while the user is typing.
pub fn current_argument(args: &str) -> CurrentArgument {
    let mut stack = Vec::new();
    let mut quote: Option<char> = None;
    let mut last_comma = None;
    let mut segment_index = 0usize;
    let mut chars = args.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
                continue;
            }
            if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' | '[' | '{' => stack.push(ch),
            ')' | ']' | '}' => {
                stack.pop();
            }
            ',' if stack.is_empty() => {
                last_comma = Some(index);
                segment_index += 1;
            }
            _ => {}
        }
    }
    let segment_start = last_comma.map_or(0, |index| index + 1);
    let segment = &args[segment_start..];
    let used_keys = match last_comma {
        Some(index) => parse_args(&args[..index])
            .map(|parsed| {
                parsed
                    .entries
                    .into_iter()
                    .filter(|entry| !entry.legacy_query)
                    .map(|entry| entry.key)
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    };

    let leading = segment.len() - segment.trim_start().len();
    let trimmed = segment.trim_start();
    if let Some(colon) = find_top_level_colon(trimmed) {
        let key_prefix = trimmed[..colon].trim().to_owned();
        let value_raw = &trimmed[colon + 1..];
        let value_trimmed = value_raw.trim_start();
        let value_leading = value_raw.len() - value_raw.trim_start().len();
        let value_start = segment_start + leading + colon + 1 + value_leading;
        CurrentArgument {
            used_keys,
            key_prefix,
            value_prefix: Some(value_trimmed.to_owned()),
            value_start: Some(value_start),
            segment_index,
        }
    } else {
        CurrentArgument {
            used_keys,
            key_prefix: trimmed.trim().to_owned(),
            value_prefix: None,
            value_start: None,
            segment_index,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_value_arguments_and_values() {
        let parsed = parse_args("id: p-home, depth: 2, flag: true, mode: \"detail\"").unwrap();
        assert_eq!(parsed.entries.len(), 4);
        assert_eq!(parsed.entries[0].key, "id");
        assert!(parsed.entries[0].value.matches_type("string"));
        assert_eq!(parsed.entries[1].key, "depth");
        assert!(parsed.entries[1].value.matches_type("integer"));
        assert!(parsed.entries[2].value.matches_type("boolean"));
        assert!(parsed.entries[3].value.matches_type("string"));
    }

    #[test]
    fn parses_json_object_and_legacy_query() {
        let parsed = parse_args("{\"id\": \"p-home\", \"depth\": 2}").unwrap();
        assert!(parsed.json_object);
        assert!(parsed.has_key("id"));
        assert!(parsed.has_key("depth"));

        let parsed = parse_args("query(before: 2026-11-16), id: p-home").unwrap();
        assert!(parsed.entries[0].legacy_query);
        assert!(parsed.has_key("id"));
    }

    #[test]
    fn reports_syntax_errors() {
        assert!(parse_args("id").is_err());
        assert!(parse_args("id: ").is_err());
        assert!(parse_args("{\"id\": }").is_err());
        assert!(parse_args("id: \"unterminated").is_err());
        assert!(parse_args("id: [1, 2").is_err());
    }

    #[test]
    fn finds_the_current_argument_while_typing() {
        let current = current_argument("id: p-home, lim");
        assert_eq!(current.used_keys, vec!["id".to_owned()]);
        assert_eq!(current.key_prefix, "lim");
        assert!(current.value_prefix.is_none());
        assert_eq!(current.segment_index, 1);

        let current = current_argument("id: p-home, mode: sum");
        assert_eq!(current.key_prefix, "mode");
        assert_eq!(current.value_prefix.as_deref(), Some("sum"));
        assert_eq!(current.segment_index, 1);
    }
}
