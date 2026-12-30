//! Built-in Wiki providers. These are the local implementations behind the
//! `wiki/links`, `wiki/outline` and `wiki/transclude` interpreter names.
//!
//! The platform-side registration/attach and the Interpreter v2 WebSocket
//! contract live in `provider_loop`; this module is the single implementation
//! shared by the local RPC bridge and the attached Provider WebSocket loop.
//!
//! Callers pass the Wiki Content ID (and, for transclusion, the depth, or for
//! links the requested sections and limit) in the explicit invocation `input`.
//! Every input is validated against the Provider's own manifest schema; unknown
//! keys and out-of-range values are rejected instead of clamped or ignored.
//! The node's selected Content snapshots are not needed: the Wiki server
//! already holds the startup snapshot of its own store, and a Provider must
//! never be handed read or write permission implicitly.

use harmion_client::protocol::interpreter::{
    CONTRACT_VERSION, DisplayItem, ManifestExample, ProviderManifest, validate_manifest,
};
use harmion_wiki_core::{LinkQueryHop, LinkQueryNode, LinkQuerySection};
use serde_json::{Map, Value, json};

use crate::error::{RpcError, RpcResult};
use crate::model::excerpt;
use crate::store::State;

/// The three provider names this app can serve locally.
pub const NAMES: [&str; 3] = ["wiki/links", "wiki/outline", "wiki/transclude"];

/// Default and maximum `limit` for `wiki/links`.
pub const DEFAULT_LINKS_LIMIT: u64 = 50;
pub const MAX_LINKS_LIMIT: u64 = 200;

/// The display contract for one provider call. The local RPC wraps this in its
/// JSON shape while the Provider WebSocket sends `data` + `displays` directly.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOutput {
    pub data: Value,
    pub display: String,
    pub media_type: &'static str,
    pub partial: bool,
    pub watermark: Option<String>,
}

impl ProviderOutput {
    /// The Interpreter v2 `displays` array for this output.
    pub fn displays(&self) -> Vec<DisplayItem> {
        vec![DisplayItem {
            media_type: self.media_type.to_owned(),
            text: Some(self.display.clone()),
            encoding: None,
            data: None,
            alt: None,
        }]
    }
}

fn existing_node_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": "string"},
            "title": {"type": "string"},
            "content_type": {"type": "string"},
            "excerpt": {"type": "string"}
        },
        "required": ["id", "title", "content_type", "excerpt"],
        "additionalProperties": false
    })
}

fn two_hop_via_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": ["string", "null"]},
            "title": {"type": "string"},
            "missing": {"type": "boolean"}
        },
        "required": ["id", "title", "missing"],
        "additionalProperties": false
    })
}

fn two_hop_target_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": ["string", "null"]},
            "title": {"type": "string"},
            "content_type": {"type": ["string", "null"]},
            "excerpt": {"type": "string"},
            "missing": {"type": "boolean"}
        },
        "required": ["id", "title", "content_type", "excerpt", "missing"],
        "additionalProperties": false
    })
}

fn links_section_schema(item_schema: Value) -> Value {
    json!({
        "type": "object",
        "properties": {
            "items": {"type": "array", "items": item_schema},
            "total": {"type": "integer", "minimum": 0},
            "truncated": {"type": "boolean"}
        },
        "required": ["items", "total", "truncated"],
        "additionalProperties": false
    })
}

fn links_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": "string"},
            "outgoing": links_section_schema(existing_node_schema()),
            "backlinks": links_section_schema(existing_node_schema()),
            "two_hop": links_section_schema(json!({
                "type": "object",
                "properties": {
                    "via": two_hop_via_schema(),
                    "target": two_hop_target_schema(),
                    "weight": {"type": "integer", "minimum": 1}
                },
                "required": ["via", "target", "weight"],
                "additionalProperties": false
            }))
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

/// Build the Interpreter v2 manifest for one built-in Provider.
pub fn manifest(name: &str) -> Result<ProviderManifest, String> {
    let (title, description, input_properties, output_schema, examples) = match name {
        "wiki/links" => (
            "Wiki Links",
            "Return the outgoing links, backlinks and 2-hop routes of a Wiki Content.",
            json!({
                "id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Wiki Content ID"
                },
                "include": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": ["outgoing", "backlinks", "two_hop"]
                    },
                    "minItems": 1,
                    "uniqueItems": true,
                    "default": ["outgoing", "backlinks", "two_hop"],
                    "description": "Sections to return (default: all)"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LINKS_LIMIT,
                    "default": DEFAULT_LINKS_LIMIT,
                    "description": "Maximum items per requested section (1..=200)"
                }
            }),
            links_output_schema(),
            vec![
                ManifestExample {
                    summary: "Return all link sections for a Wiki Content".to_owned(),
                    input: json!({"id": "p-home"}),
                },
                ManifestExample {
                    summary: "Return backlinks and 2-hop routes limited to ten items".to_owned(),
                    input: json!({
                        "id": "p-home",
                        "include": ["backlinks", "two_hop"],
                        "limit": 10
                    }),
                },
            ],
        ),
        "wiki/outline" => (
            "Wiki Outline",
            "Return the headings of a Wiki Content with line numbers.",
            json!({
                "id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Wiki Content ID"
                }
            }),
            json!({
                "type": "array",
                "description": "Heading entries with level, title and line"
            }),
            vec![ManifestExample {
                summary: "Run wiki/outline for a Wiki Content".to_owned(),
                input: json!({"id": "p-home"}),
            }],
        ),
        "wiki/transclude" => (
            "Wiki Transclusion",
            "Resolve a Wiki Content's transclusions up to depth 3.",
            json!({
                "id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Wiki Content ID"
                },
                "depth": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 3,
                    "default": 1,
                    "description": "Transclusion depth (1..=3)"
                }
            }),
            json!({
                "type": "object",
                "description": "Resolved transclusion result",
                "properties": {
                    "body": {"type": "string"}
                },
                "required": ["body"]
            }),
            vec![ManifestExample {
                summary: "Run wiki/transclude for a Wiki Content".to_owned(),
                input: json!({"id": "p-home", "depth": 2}),
            }],
        ),
        other => {
            return Err(format!(
                "unsupported Wiki provider {other:?}; choose one of {}",
                NAMES.join(", ")
            ));
        }
    };
    let manifest = ProviderManifest {
        contract_version: CONTRACT_VERSION,
        name: name.to_owned(),
        title: title.to_owned(),
        description: description.to_owned(),
        reads: vec!["wiki".to_owned()],
        input_schema: json!({
            "type": "object",
            "properties": input_properties,
            "required": ["id"],
            "additionalProperties": false
        }),
        output_schema,
        examples: Some(examples),
        max_concurrency: Some(8),
        runtime: None,
    };
    validate_manifest(&manifest)
        .map_err(|error| format!("invalid Wiki provider manifest for {name:?}: {error}"))?;
    Ok(manifest)
}

/// Every built-in manifest in `NAMES` order.
pub fn manifests() -> Result<Vec<ProviderManifest>, String> {
    NAMES.iter().map(|name| manifest(name)).collect()
}

fn md_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\n', '\r'], " ")
}

pub fn list() -> Value {
    match manifests() {
        Ok(manifests) => json!({ "providers": manifests }),
        Err(error) => json!({ "providers": [], "error": error }),
    }
}

fn invalid_input(message: impl Into<String>) -> RpcError {
    RpcError::bad_request(message)
}

fn value_matches_type(value: &Value, kind: &str) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_number() && (value.as_i64().is_some() || value.as_u64().is_some()),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn validate_schema_value(schema: &Value, value: &Value, path: &str) -> RpcResult<()> {
    if let Some(expected) = schema.get("type") {
        let types = match expected {
            Value::String(kind) => vec![kind.as_str()],
            Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        if !types.is_empty() && !types.iter().any(|kind| value_matches_type(value, kind)) {
            return Err(invalid_input(format!(
                "{path} must be of type {}",
                types.join(" or ")
            )));
        }
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        return Err(invalid_input(format!(
            "{path} must be one of the allowed values"
        )));
    }
    match value {
        Value::String(text) => {
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
                && (text.chars().count() as u64) < min
            {
                return Err(invalid_input(format!("{path} must not be empty")));
            }
        }
        Value::Number(number) => {
            if let Some(min) = schema.get("minimum").and_then(Value::as_i64) {
                let actual = number
                    .as_i64()
                    .ok_or_else(|| invalid_input(format!("{path} must be an integer")))?;
                if actual < min {
                    return Err(invalid_input(format!("{path} must be at least {min}")));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(Value::as_i64) {
                let actual = number
                    .as_i64()
                    .ok_or_else(|| invalid_input(format!("{path} must be an integer")))?;
                if actual > max {
                    return Err(invalid_input(format!("{path} must be at most {max}")));
                }
            }
        }
        Value::Array(items) => {
            if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
                && (items.len() as u64) < min
            {
                return Err(invalid_input(format!(
                    "{path} must contain at least {min} item(s)"
                )));
            }
            if schema.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
                for (index, item) in items.iter().enumerate() {
                    if items[index + 1..].contains(item) {
                        return Err(invalid_input(format!(
                            "{path} must not contain duplicate items"
                        )));
                    }
                }
            }
            if let Some(item_schema) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    validate_schema_value(item_schema, item, &format!("{path}[{index}]"))?;
                }
            }
        }
        Value::Object(map) => {
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                if let Some(required) = schema.get("required").and_then(Value::as_array) {
                    for key in required.iter().filter_map(Value::as_str) {
                        if !map.contains_key(key) {
                            return Err(invalid_input(format!(
                                "missing required parameter {key:?}"
                            )));
                        }
                    }
                }
                if schema.get("additionalProperties").and_then(Value::as_bool) == Some(false) {
                    for key in map.keys() {
                        if !properties.contains_key(key) {
                            return Err(invalid_input(format!("unknown parameter {key:?}")));
                        }
                    }
                }
                for (key, property_schema) in properties {
                    if let Some(field) = map.get(key) {
                        validate_schema_value(property_schema, field, &format!("{path}.{key}"))?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_input(manifest: &ProviderManifest, params: &Value) -> RpcResult<()> {
    if !params.is_object() {
        return Err(invalid_input("input must be a JSON object"));
    }
    validate_schema_value(&manifest.input_schema, params, "input")
}

fn requested_sections(params: &Value) -> Vec<LinkQuerySection> {
    let Some(include) = params.get("include").and_then(Value::as_array) else {
        return vec![
            LinkQuerySection::Outgoing,
            LinkQuerySection::Backlinks,
            LinkQuerySection::TwoHop,
        ];
    };
    let mut sections = Vec::new();
    for name in include.iter().filter_map(Value::as_str) {
        let section = match name {
            "outgoing" => LinkQuerySection::Outgoing,
            "backlinks" => LinkQuerySection::Backlinks,
            "two_hop" => LinkQuerySection::TwoHop,
            _ => continue,
        };
        if !sections.contains(&section) {
            sections.push(section);
        }
    }
    sections.sort();
    sections
}

fn node_content_type(state: &State, node: &LinkQueryNode) -> String {
    if node.missing {
        return String::new();
    }
    node.id
        .as_deref()
        .and_then(|id| state.content(id))
        .map(|content| content.content_type.clone())
        .or_else(|| node.content_type.clone())
        .unwrap_or_default()
}

fn node_excerpt(state: &State, node: &LinkQueryNode) -> String {
    if node.missing {
        return String::new();
    }
    node.id
        .as_deref()
        .and_then(|id| state.content(id))
        .map(|content| excerpt(&content.body))
        .unwrap_or_default()
}

fn existing_node_json(state: &State, node: &LinkQueryNode) -> Value {
    json!({
        "id": node.id.clone().unwrap_or_default(),
        "title": node.title.clone(),
        "content_type": node_content_type(state, node),
        "excerpt": node_excerpt(state, node),
    })
}

fn node_link_text(node: &LinkQueryNode) -> String {
    if node.missing {
        format!("[[{}]]", md_text(&node.title))
    } else {
        format!(
            "[[{}|{}]]",
            node.id.as_deref().unwrap_or_default(),
            md_text(&node.title)
        )
    }
}

fn two_hop_json(state: &State, hop: &LinkQueryHop) -> Value {
    let via = json!({
        "id": hop.via.id.clone(),
        "title": hop.via.title.clone(),
        "missing": hop.via.missing,
    });
    let target = if hop.target.missing {
        json!({
            "id": Value::Null,
            "title": hop.target.title.clone(),
            "content_type": Value::Null,
            "excerpt": "",
            "missing": true,
        })
    } else {
        json!({
            "id": hop.target.id.clone(),
            "title": hop.target.title.clone(),
            "content_type": node_content_type(state, &hop.target),
            "excerpt": node_excerpt(state, &hop.target),
            "missing": false,
        })
    };
    json!({"via": via, "target": target, "weight": hop.weight})
}

fn links_section_json(items: Vec<Value>, total: usize, truncated: bool) -> Value {
    json!({"items": items, "total": total, "truncated": truncated})
}

fn append_truncation(display: &mut String, total: usize, shown: usize) {
    if total > shown {
        display.push_str(&format!("…他 {} 件\n", total - shown));
    }
}

fn display_existing_section(
    state: &State,
    display: &mut String,
    heading: &str,
    items: &[LinkQueryNode],
    total: usize,
) {
    display.push_str(&format!("#### {heading}\n\n"));
    if items.is_empty() {
        display.push_str("(なし)\n\n");
        return;
    }
    for node in items {
        let line = format!("- {}", node_link_text(node));
        let excerpt = node_excerpt(state, node);
        if excerpt.is_empty() {
            display.push_str(&line);
        } else {
            display.push_str(&format!("{line} — {excerpt}"));
        }
        display.push('\n');
    }
    append_truncation(display, total, items.len());
    display.push('\n');
}

fn display_two_hop_section(
    state: &State,
    display: &mut String,
    items: &[LinkQueryHop],
    total: usize,
) {
    display.push_str("#### 2-hop\n\n");
    if items.is_empty() {
        display.push_str("(なし)\n\n");
        return;
    }
    for hop in items {
        let mut line = format!(
            "- {} → {}",
            node_link_text(&hop.via),
            node_link_text(&hop.target)
        );
        let excerpt = node_excerpt(state, &hop.target);
        if !excerpt.is_empty() {
            line.push_str(&format!(" — {excerpt}"));
        }
        display.push_str(&format!("{line} (weight {})\n", hop.weight));
    }
    append_truncation(display, total, items.len());
    display.push('\n');
}

fn invoke_links(state: &State, id: &str, params: &Value) -> RpcResult<ProviderOutput> {
    let include = requested_sections(params);
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_LINKS_LIMIT) as usize;
    let (page, result) = state.links_query(id, &include, limit)?;
    let mut data = Map::new();
    data.insert("id".to_owned(), json!(page.id));
    let mut display = format!("### {} のリンク\n\n", md_text(&page.title));
    let mut partial = false;

    if let Some(section) = &result.outgoing {
        partial |= section.truncated;
        let items = section
            .items
            .iter()
            .map(|node| existing_node_json(state, node))
            .collect::<Vec<_>>();
        data.insert(
            "outgoing".to_owned(),
            links_section_json(items, section.total, section.truncated),
        );
        display_existing_section(
            state,
            &mut display,
            "発リンク",
            &section.items,
            section.total,
        );
    }
    if let Some(section) = &result.backlinks {
        partial |= section.truncated;
        let items = section
            .items
            .iter()
            .map(|node| existing_node_json(state, node))
            .collect::<Vec<_>>();
        data.insert(
            "backlinks".to_owned(),
            links_section_json(items, section.total, section.truncated),
        );
        display_existing_section(
            state,
            &mut display,
            "バックリンク",
            &section.items,
            section.total,
        );
    }
    if let Some(section) = &result.two_hop {
        partial |= section.truncated;
        let items = section
            .items
            .iter()
            .map(|hop| two_hop_json(state, hop))
            .collect::<Vec<_>>();
        data.insert(
            "two_hop".to_owned(),
            links_section_json(items, section.total, section.truncated),
        );
        display_two_hop_section(state, &mut display, &section.items, section.total);
    }

    Ok(ProviderOutput {
        data: Value::Object(data),
        display,
        media_type: "text/markdown",
        partial,
        watermark: None,
    })
}

/// Run one Wiki provider against the in-memory startup snapshot. Both the local
/// `provider_call` RPC and an attached Provider invocation use this function, so
/// their results cannot drift.
pub fn invoke(state: &State, name: &str, params: &Value) -> RpcResult<ProviderOutput> {
    if !NAMES.contains(&name) {
        return Err(RpcError::not_found(format!(
            "unknown Wiki provider {name:?}"
        )));
    }
    let manifest = manifest(name).map_err(RpcError::internal)?;
    validate_input(&manifest, params)?;
    let id = params
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match name {
        "wiki/links" => invoke_links(state, &id, params),
        "wiki/outline" => {
            let workspace = state.workspace(&id)?;
            let items = workspace.outline;
            let mut display = format!("### {} のアウトライン\n\n", md_text(&workspace.page.title));
            for item in &items {
                display.push_str(&format!(
                    "{}- {} (line {})\n",
                    "  ".repeat(item.level.saturating_sub(1) as usize),
                    md_text(&item.title),
                    item.line
                ));
            }
            Ok(ProviderOutput {
                data: json!(items),
                display,
                media_type: "text/markdown",
                partial: false,
                watermark: None,
            })
        }
        "wiki/transclude" => {
            let depth = params.get("depth").and_then(Value::as_u64).unwrap_or(1) as u32;
            let response = state.transclude(&id, depth)?;
            let display = response.body.clone();
            Ok(ProviderOutput {
                data: json!(response),
                display,
                media_type: "text/markdown",
                partial: false,
                watermark: None,
            })
        }
        _ => unreachable!("name was checked against NAMES"),
    }
}

/// Local `provider_call` result shape, kept for the existing Unix-socket API.
pub fn call(state: &State, name: &str, params: &Value) -> RpcResult<Value> {
    let output = invoke(state, name, params)?;
    Ok(json!({
        "status": "ok",
        "display": output.display,
        "media_type": output.media_type,
        "displays": output.displays(),
        "data": output.data,
        "partial": output.partial,
        "watermark": output.watermark
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_three_wiki_providers() {
        let value = list();
        let names = value["providers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|provider| provider["name"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["wiki/links", "wiki/outline", "wiki/transclude"]);
        assert!(
            value["providers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|provider| provider["contract_version"] == 2
                    && provider["reads"] == json!(["wiki"]))
        );
    }

    #[test]
    fn outlines_a_fixture_page() {
        let state = State::fixture_state();
        let value = call(&state, "wiki/outline", &json!({"id": "p-home"})).unwrap();
        assert!(
            value["display"]
                .as_str()
                .unwrap()
                .contains("買い物ジャーナル")
        );
        assert!(
            value["data"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        );
        assert_eq!(value["displays"][0]["media_type"], "text/markdown");
        assert!(value["displays"][0]["text"].is_string());
        assert_eq!(value["partial"], false);
        assert!(value["watermark"].is_null());
    }

    #[test]
    fn manifests_are_valid_v2_and_reject_unknown_names() {
        let manifests = manifests().unwrap();
        assert_eq!(manifests.len(), NAMES.len());
        for manifest in manifests {
            assert_eq!(manifest.contract_version, CONTRACT_VERSION);
            assert!(manifest.title.len() <= 128);
            assert!(manifest.description.len() <= 2048);
            assert_eq!(manifest.reads, ["wiki"]);
            assert!(manifest.input_schema.is_object());
            assert!(manifest.output_schema.is_object());
            assert_eq!(manifest.max_concurrency, Some(8));
        }
        let links = manifest("wiki/links").unwrap();
        assert_eq!(links.contract_version, 2);
        assert_eq!(links.name, "wiki/links");
        assert_eq!(links.reads, ["wiki"]);
        assert_eq!(links.max_concurrency, Some(8));
        assert_eq!(
            links.input_schema["properties"]["include"]["items"]["enum"],
            json!(["outgoing", "backlinks", "two_hop"])
        );
        assert_eq!(links.input_schema["properties"]["limit"]["maximum"], 200);
        assert_eq!(links.input_schema["additionalProperties"], false);
        assert!(manifest("wiki/nope").unwrap_err().contains("unsupported"));
        assert!(manifest("../escape").unwrap_err().contains("unsupported"));
    }

    #[test]
    fn unknown_provider_is_not_found() {
        let state = State::fixture_state();
        let error = call(&state, "wiki/nope", &json!({"id": "p-home"})).unwrap_err();
        assert_eq!(error.code, 404);
    }

    #[test]
    fn retired_backlinks_provider_is_not_found() {
        let state = State::fixture_state();
        let error = call(&state, "wiki/backlinks", &json!({"id": "p-home"})).unwrap_err();
        assert_eq!(error.code, 404);
        assert!(error.message.contains("unknown Wiki provider"));
    }

    #[test]
    fn links_returns_all_sections_with_markdown_display() {
        let state = State::fixture_state();
        let value = call(&state, "wiki/links", &json!({"id": "p-home"})).unwrap();
        assert_eq!(value["data"]["id"], "p-home");
        assert!(value["data"]["outgoing"]["items"].is_array());
        assert!(value["data"]["backlinks"]["items"].is_array());
        assert!(value["data"]["two_hop"]["items"].is_array());
        assert_eq!(value["data"]["outgoing"]["truncated"], false);
        assert_eq!(value["partial"], false);
        let display = value["display"].as_str().unwrap();
        assert!(display.contains("発リンク"), "{display}");
        assert!(display.contains("バックリンク"), "{display}");
        assert!(display.contains("2-hop"), "{display}");
        assert!(display.contains("[[p-goals|2026年の目標]]"), "{display}");
        let outgoing = value["data"]["outgoing"]["items"].as_array().unwrap();
        assert_eq!(outgoing.len(), 3);
        assert_eq!(outgoing[0]["id"], "p-goals");
        assert_eq!(outgoing[0]["title"], "2026年の目標");
        assert_eq!(outgoing[0]["content_type"], "page");
        assert!(outgoing[0]["excerpt"].is_string());
    }

    #[test]
    fn links_omits_unrequested_sections_and_limits_each_section() {
        let state = State::fixture_state();
        let value = call(
            &state,
            "wiki/links",
            &json!({"id": "p-home", "include": ["backlinks"], "limit": 1}),
        )
        .unwrap();
        assert!(value["data"].get("outgoing").is_none());
        assert!(value["data"].get("two_hop").is_none());
        let backlinks = &value["data"]["backlinks"];
        assert_eq!(backlinks["items"].as_array().unwrap().len(), 1);
        assert_eq!(backlinks["truncated"], true);
        assert!(backlinks["total"].as_u64().unwrap() > 1);
        assert_eq!(value["partial"], true);
        let display = value["display"].as_str().unwrap();
        assert!(!display.contains("発リンク"), "{display}");
        assert!(!display.contains("2-hop"), "{display}");
        assert!(display.contains("…他 "), "{display}");
        assert!(display.contains(" 件"), "{display}");
    }

    #[test]
    fn links_rejects_bad_input_strictly() {
        let state = State::fixture_state();
        for params in [
            json!([1, 2]),
            json!("p-home"),
            json!(null),
            json!({}),
            json!({"id": ""}),
            json!({"id": 5}),
            json!({"id": "p-home", "extra": true}),
            json!({"id": "p-home", "include": []}),
            json!({"id": "p-home", "include": ["outgoing", "outgoing"]}),
            json!({"id": "p-home", "include": ["nope"]}),
            json!({"id": "p-home", "include": ["outgoing", "nope"]}),
            json!({"id": "p-home", "include": "outgoing"}),
            json!({"id": "p-home", "include": null}),
            json!({"id": "p-home", "include": [1]}),
            json!({"id": "p-home", "include": [null]}),
            json!({"id": "p-home", "limit": 0}),
            json!({"id": "p-home", "limit": 201}),
            json!({"id": "p-home", "limit": -1}),
            json!({"id": "p-home", "limit": 1.5}),
            json!({"id": "p-home", "limit": true}),
            json!({"id": "p-home", "limit": "10"}),
            json!({"id": "p-home", "limit": null}),
            json!({"id": "p-home", "bogus": true}),
        ] {
            let error = call(&state, "wiki/links", &params).unwrap_err();
            assert_eq!(error.code, 400, "params={params}: {error:?}");
            assert!(
                error.message.contains("input") || error.message.contains("parameter"),
                "params={params}: {}",
                error.message
            );
        }
        let missing = call(&state, "wiki/links", &json!({"id": "nope"})).unwrap_err();
        assert_eq!(missing.code, 404);
    }

    #[test]
    fn all_builtin_providers_reject_unknown_keys_and_bad_ids() {
        let state = State::fixture_state();
        for name in NAMES {
            let base = json!({"id": "p-home"});
            let value = call(&state, name, &base).unwrap();
            if name == "wiki/transclude" {
                assert!(!value["data"]["body"].as_str().unwrap().is_empty());
            }
            let unknown = call(&state, name, &json!({"id": "p-home", "bogus": 1})).unwrap_err();
            assert_eq!(unknown.code, 400, "{name}: {unknown:?}");
            assert!(unknown.message.contains("unknown parameter"), "{name}");
            for bad in [
                json!([1, 2]),
                json!("p-home"),
                json!(null),
                json!({}),
                json!({"id": ""}),
                json!({"id": 7}),
            ] {
                let error = call(&state, name, &bad).unwrap_err();
                assert_eq!(error.code, 400, "{name} {bad}: {error:?}");
            }
            let missing = call(&state, name, &json!({"id": "missing-content"})).unwrap_err();
            assert_eq!(missing.code, 404, "{name}: {missing:?}");
        }
    }

    #[test]
    fn transclude_rejects_out_of_range_depth_instead_of_clamping() {
        let state = State::fixture_state();
        for params in [
            json!({"id": "p-home", "depth": 0}),
            json!({"id": "p-home", "depth": 4}),
            json!({"id": "p-home", "depth": -1}),
            json!({"id": "p-home", "depth": 1.5}),
            json!({"id": "p-home", "depth": "2"}),
            json!({"id": "p-home", "depth": null}),
        ] {
            let error = call(&state, "wiki/transclude", &params).unwrap_err();
            assert_eq!(error.code, 400, "params={params}: {error:?}");
        }
        for depth in [1, 2, 3] {
            let value = call(
                &state,
                "wiki/transclude",
                &json!({"id": "p-home", "depth": depth}),
            )
            .unwrap();
            assert_eq!(value["data"]["depth"], depth);
            assert_eq!(value["partial"], false);
        }
    }
}
