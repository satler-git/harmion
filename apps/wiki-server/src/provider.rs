//! Built-in Wiki providers. These are the local implementations behind the
//! `wiki/backlinks`, `wiki/outline` and `wiki/transclude` interpreter names.
//!
//! The platform-side registration/attach and the Interpreter v2 WebSocket
//! contract live in `provider_loop`; this module is the single implementation
//! shared by the local RPC bridge and the attached Provider WebSocket loop.
//!
//! Callers pass the Wiki Content ID (and, for transclusion, the depth) in the
//! explicit invocation `input`. The node's selected Content snapshots are not
//! needed: the Wiki server already holds the startup snapshot of its own store,
//! and a Provider must never be handed read or write permission implicitly.

use harmion_client::protocol::interpreter::{
    CONTRACT_VERSION, DisplayItem, ManifestExample, ProviderManifest, validate_manifest,
};
use serde_json::{Value, json};

use crate::error::{RpcError, RpcResult, optional_u64, required_str};
use crate::store::State;

/// The three provider names this app can serve locally.
pub const NAMES: [&str; 3] = ["wiki/backlinks", "wiki/outline", "wiki/transclude"];

/// The display contract for one provider call. The local RPC wraps this in its
/// JSON shape while the Provider WebSocket sends `data` + `displays` directly.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOutput {
    pub data: Value,
    pub display: String,
    pub media_type: &'static str,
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

/// Build the Interpreter v2 manifest for one built-in Provider.
pub fn manifest(name: &str) -> Result<ProviderManifest, String> {
    let (title, description, input_properties, output_schema, example_input) = match name {
        "wiki/backlinks" => (
            "Wiki Backlinks",
            "Return the pages and snippets that link to a Wiki Content.",
            json!({
                "id": {"type": "string", "description": "Wiki Content ID"}
            }),
            json!({
                "type": "array",
                "description": "Backlinking Wiki Content summaries"
            }),
            json!({"id": "p-home"}),
        ),
        "wiki/outline" => (
            "Wiki Outline",
            "Return the headings of a Wiki Content with line numbers.",
            json!({
                "id": {"type": "string", "description": "Wiki Content ID"}
            }),
            json!({
                "type": "array",
                "description": "Heading entries with level, title and line"
            }),
            json!({"id": "p-home"}),
        ),
        "wiki/transclude" => (
            "Wiki Transclusion",
            "Resolve a Wiki Content's transclusions up to depth 3.",
            json!({
                "id": {"type": "string", "description": "Wiki Content ID"},
                "depth": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 3,
                    "default": 1,
                    "description": "Transclusion depth (clamped to 1..=3)"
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
            json!({"id": "p-home", "depth": 2}),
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
        examples: Some(vec![ManifestExample {
            summary: format!("Run {name} for a Wiki Content"),
            input: example_input,
        }]),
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

/// Run one Wiki provider against the in-memory startup snapshot. Both the local
/// `provider_call` RPC and an attached Provider invocation use this function, so
/// their results cannot drift.
pub fn invoke(state: &State, name: &str, params: &Value) -> RpcResult<ProviderOutput> {
    let id = required_str(params, "id")?;
    match name {
        "wiki/backlinks" => {
            let workspace = state.workspace(&id)?;
            let items = workspace.links.backlinks;
            let mut display = format!(
                "### {} へのバックリンク\n\n",
                md_text(&workspace.page.title)
            );
            if items.is_empty() {
                display.push_str("(なし)\n");
            } else {
                for item in &items {
                    display.push_str(&format!(
                        "- [[{}|{}]] — {}\n",
                        item.id, item.title, item.excerpt
                    ));
                }
            }
            Ok(ProviderOutput {
                data: json!(items),
                display,
                media_type: "text/markdown",
            })
        }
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
            })
        }
        "wiki/transclude" => {
            let depth = optional_u64(params, "depth")?.unwrap_or(1).min(3) as u32;
            let response = state.transclude(&id, depth)?;
            let display = response.body.clone();
            Ok(ProviderOutput {
                data: json!(response),
                display,
                media_type: "text/markdown",
            })
        }
        other => Err(RpcError::not_found(format!(
            "unknown Wiki provider {other:?}"
        ))),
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
        "partial": false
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
        assert_eq!(names, ["wiki/backlinks", "wiki/outline", "wiki/transclude"]);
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
        assert!(manifest("wiki/nope").unwrap_err().contains("unsupported"));
        assert!(manifest("../escape").unwrap_err().contains("unsupported"));
    }

    #[test]
    fn unknown_provider_is_not_found() {
        let state = State::fixture_state();
        let error = call(&state, "wiki/nope", &json!({"id": "p-home"})).unwrap_err();
        assert_eq!(error.code, 404);
    }
}
