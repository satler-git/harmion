use harmion_client::protocol::domain::{AttributeKey, AttributeValue, Number};
use serde_json::Value as Json;

/// Convert one attribute value to JSON without lossy numeric formatting.
pub(crate) fn attribute_json(value: &AttributeValue) -> std::result::Result<Json, String> {
    Ok(match value {
        AttributeValue::Null => Json::Null,
        AttributeValue::Bool(value) => Json::Bool(*value),
        AttributeValue::Number(number) => Json::Number(
            number
                .to_string()
                .parse()
                .map_err(|_| "属性の数値を表現できません".to_owned())?,
        ),
        AttributeValue::String(text) => Json::String(text.clone()),
        AttributeValue::Array(values) => Json::Array(
            values
                .iter()
                .map(attribute_json)
                .collect::<std::result::Result<_, _>>()?,
        ),
        AttributeValue::Object(entries) => Json::Object(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), attribute_json(value)?)))
                .collect::<std::result::Result<_, String>>()?,
        ),
    })
}

/// Convert JSON into the node's exact attribute value domain.
pub(crate) fn attribute_from_json(value: &Json) -> std::result::Result<AttributeValue, String> {
    Ok(match value {
        Json::Null => AttributeValue::Null,
        Json::Bool(value) => AttributeValue::Bool(*value),
        Json::Number(number) => AttributeValue::Number(
            number
                .to_string()
                .parse::<Number>()
                .map_err(|_| "属性の数値が不正です".to_owned())?,
        ),
        Json::String(text) => AttributeValue::String(text.clone()),
        Json::Array(values) => AttributeValue::Array(
            values
                .iter()
                .map(attribute_from_json)
                .collect::<std::result::Result<_, _>>()?,
        ),
        Json::Object(entries) => AttributeValue::Object(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), attribute_from_json(value)?)))
                .collect::<std::result::Result<_, String>>()?,
        ),
    })
}

/// Parse `<namespace>.<key>` using the attribute key schema: the namespace
/// must be non-empty without whitespace or control characters, and the key
/// must match `[A-Za-z][A-Za-z0-9_.-]{0,63}`.
pub(crate) fn parse_attribute_key(input: &str) -> std::result::Result<AttributeKey, String> {
    let Some((namespace, key)) = input.split_once('.') else {
        return Err(format!(
            "属性キー `{input}` は NAMESPACE.KEY 形式で指定してください"
        ));
    };
    if namespace.is_empty() || key.is_empty() {
        return Err(format!(
            "属性キー `{input}` は空の namespace または key にできません"
        ));
    }
    if namespace
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(format!(
            "属性 key `{namespace}.{key}` の namespace に空白または制御文字は使えません"
        ));
    }
    let bytes = key.as_bytes();
    let valid_key = bytes.len() <= 64
        && bytes.first().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid_key {
        return Err(format!(
            "属性 key `{key}` が不正です。[A-Za-z][A-Za-z0-9_.-]{{0,63}} に一致させてください"
        ));
    }
    Ok(AttributeKey {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
    })
}

/// A plain value is stored as a string. `--json` opts into the same JSON
/// value conversion the TUI attribute editor uses.
pub(crate) fn parse_attribute_value(
    text: &str,
    json: bool,
) -> std::result::Result<AttributeValue, String> {
    if !json {
        return Ok(AttributeValue::String(text.to_owned()));
    }
    let value: Json = serde_json::from_str(text)
        .map_err(|error| format!("属性値の JSON を解析できません: {error}"))?;
    attribute_from_json(&value)
}

/// Parse repeatable `NAMESPACE.KEY=VALUE` create options.
pub(crate) fn parse_attribute_assignment(
    input: &str,
    json: bool,
) -> std::result::Result<(AttributeKey, AttributeValue), String> {
    let Some((field, value)) = input.split_once('=') else {
        return Err(format!(
            "属性指定 `{input}` は NAMESPACE.KEY=VALUE 形式で指定してください"
        ));
    };
    Ok((
        parse_attribute_key(field)?,
        parse_attribute_value(value, json)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_keys_support_the_documented_namespace_and_key_rules() {
        let key = parse_attribute_key("wiki.daily-ext-date").unwrap();
        assert_eq!(key.namespace, "wiki");
        assert_eq!(key.key, "daily-ext-date");

        let key = parse_attribute_key("app/a.settings.theme").unwrap();
        assert_eq!(key.namespace, "app/a");
        assert_eq!(key.key, "settings.theme");

        let max = format!("wiki.{}", "a".repeat(64));
        assert_eq!(parse_attribute_key(&max).unwrap().key.len(), 64);

        for bad in [
            "wiki",
            ".key",
            "wiki.",
            "wiki.1st",
            "wiki.bad key",
            "wiki.bad\nkey",
            "wiki.bad/key",
            "wiki.é",
            "w i ki.key",
            "wi\tki.key",
            &format!("wiki.{}", "a".repeat(65)),
        ] {
            assert!(parse_attribute_key(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn attribute_values_default_to_string_and_json_is_typed() {
        assert_eq!(
            parse_attribute_value("true", false).unwrap(),
            AttributeValue::String("true".into())
        );
        assert_eq!(
            parse_attribute_value("123", false).unwrap(),
            AttributeValue::String("123".into())
        );
        assert_eq!(
            parse_attribute_value("true", true).unwrap(),
            AttributeValue::Bool(true)
        );
        assert_eq!(
            parse_attribute_value("123", true).unwrap(),
            AttributeValue::Number("123".parse::<Number>().unwrap())
        );
        assert_eq!(
            parse_attribute_value("null", true).unwrap(),
            AttributeValue::Null
        );
        assert_eq!(
            parse_attribute_value(r#"["a",1]"#, true).unwrap(),
            AttributeValue::Array(vec![
                AttributeValue::String("a".into()),
                AttributeValue::Number("1".parse::<Number>().unwrap()),
            ])
        );
        assert_eq!(
            parse_attribute_value(r#"{"x":false}"#, true).unwrap(),
            AttributeValue::Object(std::collections::BTreeMap::from([(
                "x".to_owned(),
                AttributeValue::Bool(false),
            )]))
        );
        assert!(parse_attribute_value("not-json", true).is_err());
    }

    #[test]
    fn attribute_assignments_split_only_the_first_equals_and_dot() {
        let (key, value) =
            parse_attribute_assignment("wiki.daily-ext-date=2026-12-03", false).unwrap();
        assert_eq!(key.namespace, "wiki");
        assert_eq!(key.key, "daily-ext-date");
        assert_eq!(value, AttributeValue::String("2026-12-03".into()));

        let (key, value) = parse_attribute_assignment("user.note=a=b", false).unwrap();
        assert_eq!(key.namespace, "user");
        assert_eq!(key.key, "note");
        assert_eq!(value, AttributeValue::String("a=b".into()));

        assert!(parse_attribute_assignment("wiki.title", false).is_err());
        assert!(parse_attribute_assignment("wiki.1bad=value", false).is_err());
    }

    #[test]
    fn attribute_json_round_trips_typed_values() {
        let value = AttributeValue::Object(std::collections::BTreeMap::from([
            (
                "array".to_owned(),
                AttributeValue::Array(vec![
                    AttributeValue::Null,
                    AttributeValue::Number("2.5".parse::<Number>().unwrap()),
                ]),
            ),
            ("text".to_owned(), AttributeValue::String("ok".into())),
        ]));
        let json = attribute_json(&value).unwrap();
        assert_eq!(attribute_from_json(&json).unwrap(), value);
    }
}
