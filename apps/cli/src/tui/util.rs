use crate::tui::state::{Row, RowAction, Screen};
use harmion_client::protocol::{
    self, ConflictView, ReadView,
    domain::{AttributeKey, AttributeValue, Field, Number, Value},
    hex,
    search::SearchField,
};
use serde_json::Value as Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

static EDIT_SEQ: AtomicU64 = AtomicU64::new(0);

fn char_width(ch: char) -> usize {
    if ch.is_control() {
        return 0;
    }
    let code = ch as u32;
    let wide = matches!(
        code,
        0x1100..=0x115f
            | 0x2329..=0x232a
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd
    );
    if wide { 2 } else { 1 }
}

#[cfg(test)]
pub(crate) fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Wrap text to `width` display cells while preserving explicit newlines.
pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let raw = crate::display::sanitize_terminal_text(raw);
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut used = 0;
        for ch in raw.chars() {
            let w = char_width(ch);
            if used + w > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                used = 0;
            }
            current.push(ch);
            used += w;
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub(crate) fn popup_inner_width(viewport: u16) -> u16 {
    let width = (viewport.saturating_mul(90) / 100).max(1).min(viewport);
    width.saturating_sub(2).max(1)
}

pub(crate) fn popup_inner_height(viewport: u16) -> u16 {
    let height = (viewport.saturating_mul(70) / 100).max(1).min(viewport);
    height.saturating_sub(2).max(1)
}

pub(crate) fn parse_screen(name: Option<&str>) -> Screen {
    name.and_then(Screen::parse).unwrap_or(Screen::Approvals)
}

pub(crate) struct TempFile(pub(crate) std::path::PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn temp_file_path(extension: &str) -> crate::Result<std::path::PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("harmion-tui");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!(
        "edit-{}-{}.{}",
        std::process::id(),
        EDIT_SEQ.fetch_add(1, Ordering::Relaxed),
        extension
    )))
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> crate::Result<()> {
    use std::io::Write as _;
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Split `$EDITOR` into a program and arguments using shell-like quoting.
pub(crate) fn parse_editor_command(input: &str) -> std::result::Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            ch if ch.is_whitespace() => {
                if token {
                    args.push(std::mem::take(&mut current));
                    token = false;
                }
            }
            '\'' => {
                token = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => current.push(ch),
                        None => return Err("単一引用符が閉じていません".into()),
                    }
                }
            }
            '"' => {
                token = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(ch @ ('"' | '\\' | '$' | '`' | '\n')) => current.push(ch),
                            Some(ch) => {
                                current.push('\\');
                                current.push(ch);
                            }
                            None => return Err("二重引用符が閉じていません".into()),
                        },
                        Some(ch) => current.push(ch),
                        None => return Err("二重引用符が閉じていません".into()),
                    }
                }
            }
            '\\' => {
                token = true;
                match chars.next() {
                    Some(ch) => current.push(ch),
                    None => return Err("末尾にバックスラッシュがあります".into()),
                }
            }
            ch => {
                token = true;
                current.push(ch);
            }
        }
    }
    if token {
        args.push(current);
    }
    Ok(args)
}

fn attribute_json(value: &AttributeValue) -> std::result::Result<Json, String> {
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

fn attribute_from_json(value: &Json) -> std::result::Result<AttributeValue, String> {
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

pub(crate) fn attribute_document(view: &ReadView) -> std::result::Result<String, String> {
    let attributes = view
        .content
        .attributes
        .iter()
        .map(|(key, value)| {
            Ok(serde_json::json!({
                "namespace": &key.namespace,
                "key": &key.key,
                "value": attribute_json(value)?,
            }))
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    let document = serde_json::json!({
        "attributes": attributes,
        "kinds": view.content.kinds.iter().collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
}

/// Converts an edited attributes/kinds document to the minimal `Command::Edit`
/// field set. Removing an attribute means `Value::Absent`; removing a kind
/// means `Value::Kind(false)`.
pub(crate) fn attribute_edit_fields(
    view: &ReadView,
    text: &str,
) -> std::result::Result<BTreeMap<Field, Value>, String> {
    let document: Json =
        serde_json::from_str(text).map_err(|error| format!("JSON を解析できません: {error}"))?;
    let object = document
        .as_object()
        .ok_or_else(|| "ルートはオブジェクトにしてください".to_owned())?;
    if let Some(key) = object
        .keys()
        .find(|key| key.as_str() != "attributes" && key.as_str() != "kinds")
    {
        return Err(format!("未知のキーです: {key}"));
    }
    let attributes = object
        .get("attributes")
        .and_then(Json::as_array)
        .ok_or_else(|| "attributes は配列で指定してください".to_owned())?;
    let kinds = object
        .get("kinds")
        .and_then(Json::as_array)
        .ok_or_else(|| "kinds は配列で指定してください".to_owned())?;
    let mut next_attributes = BTreeMap::new();
    for item in attributes {
        let entry = item
            .as_object()
            .ok_or_else(|| "attributes の要素はオブジェクトにしてください".to_owned())?;
        if entry.len() != 3
            || ["namespace", "key", "value"]
                .iter()
                .any(|key| !entry.contains_key(*key))
        {
            return Err("属性は namespace・key・value だけを指定してください".to_owned());
        }
        let namespace = entry
            .get("namespace")
            .and_then(Json::as_str)
            .ok_or_else(|| "namespace は文字列で指定してください".to_owned())?;
        let key = entry
            .get("key")
            .and_then(Json::as_str)
            .ok_or_else(|| "key は文字列で指定してください".to_owned())?;
        let value = attribute_from_json(
            entry
                .get("value")
                .ok_or_else(|| "属性の value を指定してください".to_owned())?,
        )?;
        let attribute = AttributeKey {
            namespace: namespace.to_owned(),
            key: key.to_owned(),
        };
        if next_attributes.insert(attribute, value).is_some() {
            return Err(format!("属性キーが重複しています: {namespace}.{key}"));
        }
    }
    let mut next_kinds = BTreeSet::new();
    for item in kinds {
        let kind = item
            .as_str()
            .ok_or_else(|| "kinds の要素は文字列で指定してください".to_owned())?;
        if !next_kinds.insert(kind.to_owned()) {
            return Err(format!("kind が重複しています: {kind}"));
        }
    }
    let mut fields = BTreeMap::new();
    for (key, value) in &next_attributes {
        if view.content.attributes.get(key) != Some(value) {
            fields.insert(
                Field::Attribute {
                    namespace: key.namespace.clone(),
                    key: key.key.clone(),
                },
                Value::Attribute(value.clone()),
            );
        }
    }
    for key in view.content.attributes.keys() {
        if !next_attributes.contains_key(key) {
            fields.insert(
                Field::Attribute {
                    namespace: key.namespace.clone(),
                    key: key.key.clone(),
                },
                Value::Absent,
            );
        }
    }
    for kind in &next_kinds {
        if !view.content.kinds.contains(kind) {
            fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
        }
    }
    for kind in &view.content.kinds {
        if !next_kinds.contains(kind) {
            fields.insert(Field::Kind(kind.clone()), Value::Kind(false));
        }
    }
    Ok(fields)
}

pub(crate) fn change_summary(fields: &BTreeMap<Field, Value>) -> String {
    fields
        .iter()
        .map(|(field, value)| match field {
            Field::Body => match value {
                Value::Body(_) => "= body".to_owned(),
                _ => "body".to_owned(),
            },
            Field::Attribute { namespace, key } => match value {
                Value::Absent => format!("- {namespace}.{key}"),
                _ => format!("= {namespace}.{key}"),
            },
            Field::Kind(kind) => match value {
                Value::Kind(true) => format!("+ kind {kind}"),
                Value::Kind(false) => format!("- kind {kind}"),
                _ => format!("kind {kind}"),
            },
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A restore must supply every head field of the deleted snapshot, not only
/// the visible values: fields whose current head is absent (`Value::Absent` for
/// an attribute, `Kind(false)` for a kind) still exist in the update graph and
/// are required by `Command::Restore`. `ConflictView.candidates` lists those
/// head fields; combine them with the current readable values.
pub(crate) fn restore_fields(conflict: &ConflictView) -> BTreeMap<Field, Value> {
    let view = &conflict.view;
    let mut fields = BTreeMap::new();
    fields.insert(Field::Body, Value::Body(view.content.body.clone()));
    for (key, value) in &view.content.attributes {
        fields.insert(
            Field::Attribute {
                namespace: key.namespace.clone(),
                key: key.key.clone(),
            },
            Value::Attribute(value.clone()),
        );
    }
    for kind in &view.content.kinds {
        fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
    }
    for field in conflict.candidates.keys() {
        match field {
            Field::Body => {}
            Field::Attribute { namespace, key } => {
                fields.entry(field.clone()).or_insert_with(|| {
                    let key = AttributeKey {
                        namespace: namespace.clone(),
                        key: key.clone(),
                    };
                    view.content
                        .attributes
                        .get(&key)
                        .cloned()
                        .map(Value::Attribute)
                        .unwrap_or(Value::Absent)
                });
            }
            Field::Kind(kind) => {
                fields
                    .entry(field.clone())
                    .or_insert_with(|| Value::Kind(view.content.kinds.contains(kind)));
            }
        }
    }
    fields
}

pub(crate) fn search_row(item: &protocol::search::SearchItem) -> Row {
    let snippets = item
        .fields
        .iter()
        .filter_map(|entry| {
            let label = match &entry.field {
                SearchField::Body => "本文".to_owned(),
                SearchField::Attribute { namespace, key } => {
                    crate::display::sanitize_untrusted(&format!("{namespace}.{key}"))
                }
            };
            let excerpt =
                crate::display::sanitize_untrusted(entry.excerpt.as_deref().unwrap_or(""));
            (!excerpt.is_empty()).then(|| format!("{label}: {excerpt}"))
        })
        .collect::<Vec<_>>()
        .join(" / ");
    Row {
        title: hex(&item.id.0).chars().take(16).collect(),
        subtitle: if snippets.is_empty() {
            "-".to_owned()
        } else {
            snippets
        },
        detail: String::new(),
        action: RowAction::Content { content: item.id },
    }
}

/// Detect unresolved two-way conflict markers from the merge tool. A plain
/// `=======` line can be legitimate Markdown/text, so only the left/right
/// conflict markers are rejected.
pub(crate) fn contains_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        line == "<<<<<<<"
            || line == ">>>>>>>"
            || line.starts_with("<<<<<<< ")
            || line.starts_with(">>>>>>> ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::protocol::{
        EditToken,
        domain::{Content, ContentId},
        search::SearchItem,
    };

    fn sample_view() -> ReadView {
        let mut attributes = BTreeMap::new();
        attributes.insert(
            AttributeKey {
                namespace: "wiki".into(),
                key: "title".into(),
            },
            AttributeValue::String("Page".into()),
        );
        attributes.insert(
            AttributeKey {
                namespace: "wiki".into(),
                key: "tags".into(),
            },
            AttributeValue::Array(vec![AttributeValue::String("a".into())]),
        );
        ReadView {
            content: Content {
                id: ContentId([1; 32]),
                body: "body".into(),
                attributes,
                kinds: BTreeSet::from(["wiki".to_owned(), "draft".to_owned()]),
            },
            edit_token: EditToken::from([2; 32]),
            created_at: 1,
            updated_at: 2,
            body_update_id: None,
            conflicts: BTreeSet::new(),
            deletion_conflict: false,
        }
    }

    #[test]
    fn editor_command_splits_shell_style_arguments() {
        assert_eq!(
            parse_editor_command("nvim -u 'none dir' \"quoted arg\"").unwrap(),
            vec!["nvim", "-u", "none dir", "quoted arg"]
        );
        assert_eq!(
            parse_editor_command("  code   --wait  ").unwrap(),
            vec!["code", "--wait"]
        );
        assert_eq!(parse_editor_command("").unwrap(), Vec::<String>::new());
        assert_eq!(
            parse_editor_command(r#"sh -c 'printf "%s" "$1"'"#).unwrap(),
            vec!["sh", "-c", r#"printf "%s" "$1""#]
        );
        assert_eq!(parse_editor_command(r"a\ b c").unwrap(), vec!["a b", "c"]);
        assert!(parse_editor_command("vi 'open").is_err());
        assert!(parse_editor_command("vi \"open").is_err());
        assert!(parse_editor_command("vi \\").is_err());
    }

    #[test]
    fn attribute_document_roundtrip_is_minimal() {
        let view = sample_view();
        let document = attribute_document(&view).unwrap();
        assert!(attribute_edit_fields(&view, &document).unwrap().is_empty());
        let parsed: Json = serde_json::from_str(&document).unwrap();
        assert_eq!(parsed["attributes"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["kinds"], serde_json::json!(["draft", "wiki"]));
    }

    #[test]
    fn attribute_document_edit_builds_minimal_edit_fields() {
        let view = sample_view();
        let edited = serde_json::json!({
            "attributes": [
                {"namespace": "wiki", "key": "title", "value": "New"},
                {"namespace": "wiki", "key": "tags", "value": ["a"]},
                {"namespace": "user", "key": "flag", "value": true},
            ],
            "kinds": ["wiki", "note"],
        })
        .to_string();
        let fields = attribute_edit_fields(&view, &edited).unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Attribute(AttributeValue::String("New".into()))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "flag".into()
            }],
            Value::Attribute(AttributeValue::Bool(true))
        );
        assert_eq!(fields[&Field::Kind("draft".into())], Value::Kind(false));
        assert_eq!(fields[&Field::Kind("note".into())], Value::Kind(true));

        let removed = serde_json::json!({"attributes": [], "kinds": []}).to_string();
        let fields = attribute_edit_fields(&view, &removed).unwrap();
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Absent
        );
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(false));
        assert_eq!(fields.len(), 4);
    }

    #[test]
    fn attribute_document_rejects_invalid_shapes() {
        let view = sample_view();
        for bad in [
            "[]",
            "{}",
            r#"{"attributes":[],"kinds":[],"extra":1}"#,
            r#"{"attributes":[{"namespace":"a","key":"b"}],"kinds":[]}"#,
            r#"{"attributes":[{"namespace":"a","key":"b","value":1,"x":2}],"kinds":[]}"#,
            r#"{"attributes":[{"namespace":"a","key":"b","value":1},{"namespace":"a","key":"b","value":2}],"kinds":[]}"#,
            r#"{"attributes":[],"kinds":["x","x"]}"#,
            r#"{"attributes":[],"kinds":[1]}"#,
            r#"{"attributes":[{"namespace":1,"key":"b","value":1}],"kinds":[]}"#,
        ] {
            assert!(attribute_edit_fields(&view, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn restore_fields_include_current_and_absent_head_fields() {
        let view = sample_view();
        let mut candidates = BTreeMap::new();
        candidates.insert(Field::Body, Vec::new());
        candidates.insert(
            Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into(),
            },
            Vec::new(),
        );
        candidates.insert(
            Field::Attribute {
                namespace: "old".into(),
                key: "removed".into(),
            },
            Vec::new(),
        );
        candidates.insert(Field::Kind("wiki".into()), Vec::new());
        candidates.insert(Field::Kind("retired".into()), Vec::new());
        let conflict = ConflictView {
            view,
            candidates,
            deleted: true,
        };
        let fields = restore_fields(&conflict);
        assert_eq!(fields.len(), 7);
        assert_eq!(fields[&Field::Body], Value::Body("body".into()));
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Attribute(AttributeValue::String("Page".into()))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "old".into(),
                key: "removed".into()
            }],
            Value::Absent
        );
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(true));
        assert_eq!(fields[&Field::Kind("retired".into())], Value::Kind(false));
    }

    #[test]
    fn search_row_shows_id_and_excerpt() {
        use harmion_client::protocol::search::SearchItemField;
        let item = SearchItem {
            id: ContentId([0xab; 32]),
            fields: vec![SearchItemField {
                field: SearchField::Body,
                matched: true,
                excerpt: Some("hello world".into()),
            }],
        };
        let row = search_row(&item);
        assert_eq!(row.title, "ab".repeat(8));
        assert!(row.subtitle.contains("hello world"));
        assert!(matches!(
            row.action,
            RowAction::Content { content } if content == item.id
        ));
    }

    #[test]
    fn conflict_markers_are_detected() {
        assert!(contains_conflict_markers("a\n<<<<<<< left\nb"));
        assert!(contains_conflict_markers(">>>>>>> right"));
        assert!(!contains_conflict_markers("normal ===== text"));
        assert!(!contains_conflict_markers("Heading\n=======\nbody"));
        assert!(!contains_conflict_markers("normal ===== text"));
    }
}
