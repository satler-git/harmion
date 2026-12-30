//! Dynamic Interpreter tools: manifest to MCP tool conversion and execution.
//!
//! Each approved catalog entry becomes one `interp_*` tool. `outputSchema` is
//! intentionally not exposed. Calls pin both `provider_id` and
//! `manifest_digest`; a 409 `interpreter_mismatch` refreshes only that
//! provider in the catalog, never retries the call automatically, and returns
//! an `isError` result with the refreshed information.

use harmion_client::protocol::hex;
use harmion_client::protocol::interpreter::{
    CallRequest, CallResponse, DEFAULT_TIMEOUT_MS, InvocationId, ProviderOutcome,
};
use harmion_client::{ApiErrorCode, Error as ClientError};
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, CatalogEntry, CatalogSnapshot, InterpreterApi};
use crate::error::{ErrorContext, ToolResult, map_client_error_in, map_provider_error};

/// Convert the catalog snapshot's entries into MCP tool definitions.
pub fn list_tools(snapshot: &CatalogSnapshot) -> Vec<Value> {
    snapshot
        .tools
        .iter()
        .map(|(tool_name, entry)| tool_definition(tool_name, entry))
        .collect()
}

/// One MCP tool definition derived from a manifest. `outputSchema` is never
/// included.
pub fn tool_definition(tool_name: &str, entry: &CatalogEntry) -> Value {
    json!({
        "name": tool_name,
        "title": entry.title,
        "description": tool_description(entry),
        "inputSchema": entry.input_schema,
    })
}

fn tool_description(entry: &CatalogEntry) -> String {
    let base = entry.description.trim();
    let mut description = if base.is_empty() {
        entry.title.trim().to_owned()
    } else {
        base.to_owned()
    };
    description.push_str(&format!("\n\nInterpreter: {}", entry.name));
    if !entry.reads.is_empty() {
        description.push_str(&format!("\nReads: {}", entry.reads.join(", ")));
    }
    if !entry.connected {
        description.push_str("\nThe provider is currently not connected.");
    }
    description
}

/// Execute one cataloged Interpreter tool.
pub async fn call_interpreter(
    tool_name: &str,
    arguments: &Value,
    entry: &CatalogEntry,
    catalog: &Catalog,
    api: &dyn InterpreterApi,
    invocation_id: InvocationId,
) -> ToolResult {
    let request = CallRequest {
        invocation_id: Some(hex(&invocation_id.0)),
        provider: entry.name.clone(),
        provider_id: Some(hex(&entry.provider_id.0)),
        manifest_digest: Some(entry.manifest_digest.clone()),
        input: arguments.clone(),
        timeout_ms: DEFAULT_TIMEOUT_MS,
        no_cache: false,
    };
    let meta = invocation_meta(entry, invocation_id);
    match api.call(request).await {
        Ok(response) => map_call_response(&response).with_meta(meta),
        Err(error) if is_interpreter_mismatch(&error) => {
            let refreshed = catalog.refresh_provider(api, entry.provider_id).await;
            let snapshot = catalog.snapshot();
            let current = snapshot.tools.get(tool_name);
            let mut details = Map::new();
            details.insert("provider_id".to_owned(), json!(hex(&entry.provider_id.0)));
            details.insert("tool".to_owned(), json!(tool_name));
            details.insert(
                "requested_manifest_digest".to_owned(),
                json!(entry.manifest_digest),
            );
            details.insert("refreshed".to_owned(), json!(refreshed.is_ok()));
            details.insert("tool_available".to_owned(), json!(current.is_some()));
            if let Some(current) = current {
                details.insert(
                    "current_manifest_digest".to_owned(),
                    json!(current.manifest_digest),
                );
                details.insert("current_title".to_owned(), json!(current.title));
                details.insert("current_description".to_owned(), json!(current.description));
            }
            if let Err(error) = &refreshed {
                details.insert("refresh_error".to_owned(), json!(error.to_string()));
            }
            let message = "the Interpreter manifest changed since it was cataloged; \
                the catalog was refreshed and the call was NOT automatically retried. \
                Re-read the refreshed tool definition and call again if the tool is still available.";
            ToolResult::error(
                "interpreter_mismatch",
                message,
                Some(Value::Object(details)),
            )
            .with_meta(meta)
        }
        Err(error) => map_client_error_in(ErrorContext::InterpreterCall, &error).with_meta(meta),
    }
}

fn is_interpreter_mismatch(error: &ClientError) -> bool {
    matches!(error.api_code(), Some(ApiErrorCode::InterpreterMismatch))
}

fn invocation_meta(entry: &CatalogEntry, invocation_id: InvocationId) -> Value {
    json!({
        "invocation_id": hex(&invocation_id.0),
        "provider_id": hex(&entry.provider_id.0),
        "manifest_digest": entry.manifest_digest,
        "interpreter": entry.name,
    })
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
}

fn response_meta(response: &CallResponse) -> Value {
    json!({
        "invocation_id": response.invocation_id,
        "provider_id": response.provider_id,
        "manifest_digest": response.manifest_digest,
    })
}

/// Map an `interpreter-call` response to an MCP tool result.
///
/// `displays` map to text/image content items. JSON object `data` is also
/// exposed as `structuredContent`. When `displays` yields no content, or when
/// `data` is not a JSON object, `data` is also emitted as a JSON text item.
/// `partial` and `watermark` are recorded in `_meta`.
pub fn map_call_response(response: &CallResponse) -> ToolResult {
    match &response.outcome {
        ProviderOutcome::Error(failure) => {
            map_provider_error(failure).with_meta(response_meta(response))
        }
        ProviderOutcome::Success {
            data,
            displays,
            partial,
            watermark,
        } => {
            let mut content = Vec::new();
            for display in displays {
                match display.media_type.as_str() {
                    "text/plain" | "text/markdown" => {
                        if let Some(text) = &display.text {
                            content.push(json!({"type": "text", "text": text}));
                        }
                    }
                    "image/png" | "image/jpeg" | "image/webp" => {
                        if let Some(alt) = &display.alt {
                            content.push(json!({"type": "text", "text": alt}));
                        }
                        if let Some(data) = &display.data {
                            content.push(json!({
                                "type": "image",
                                "data": data,
                                "mimeType": display.media_type,
                            }));
                        }
                    }
                    _ => {}
                }
            }
            let structured_content = data.is_object().then(|| data.clone());
            if content.is_empty() || !data.is_object() {
                content.push(json!({"type": "text", "text": pretty_json(data)}));
            }
            let mut meta = Map::new();
            meta.insert("invocation_id".to_owned(), json!(response.invocation_id));
            meta.insert("provider_id".to_owned(), json!(response.provider_id));
            meta.insert(
                "manifest_digest".to_owned(),
                json!(response.manifest_digest),
            );
            if *partial {
                meta.insert("partial".to_owned(), json!(true));
            }
            if let Some(watermark) = watermark {
                meta.insert("watermark".to_owned(), json!(watermark));
            }
            ToolResult {
                content,
                structured_content,
                is_error: false,
                meta: Some(Value::Object(meta)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::test_support::{
        MockInterpreterApi, call_response, description, hex32, list, summary,
    };
    use harmion_client::protocol::interpreter::{
        DisplayItem, ProviderDescription, ProviderFailure, ProviderId, ProviderStatus,
        ProviderSummary,
    };
    use harmion_client::{ApiError, Error as ClientError};
    use serde_json::json;

    fn entry() -> CatalogEntry {
        CatalogEntry {
            provider_id: ProviderId([1; 32]),
            name: "wiki/links".to_owned(),
            title: "Wiki links".to_owned(),
            description: "Find links in a page".to_owned(),
            reads: vec!["wiki".to_owned()],
            input_schema: json!({
                "type": "object",
                "properties": {"id": {"type": "string"}}
            }),
            examples: Vec::new(),
            manifest_digest: hex32(2),
            connected: true,
            max_concurrency: 8,
        }
    }

    fn text_display(media_type: &str, text: &str) -> DisplayItem {
        DisplayItem {
            media_type: media_type.to_owned(),
            text: Some(text.to_owned()),
            encoding: None,
            data: None,
            alt: None,
        }
    }

    fn image_display(media_type: &str, data: &str, alt: Option<&str>) -> DisplayItem {
        DisplayItem {
            media_type: media_type.to_owned(),
            text: None,
            encoding: Some("base64".to_owned()),
            data: Some(data.to_owned()),
            alt: alt.map(str::to_owned),
        }
    }

    fn error_payload(result: &ToolResult) -> Value {
        assert!(result.is_error, "expected a tool error: {result:?}");
        let text = result.content[0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    async fn synced_catalog(
        api: &MockInterpreterApi,
        provider: &ProviderSummary,
        marker: &str,
    ) -> Catalog {
        api.push_describe(description(provider, marker));
        api.push_list(list(0xaa, "1", vec![provider.clone()]));
        let catalog = Catalog::new();
        assert!(catalog.sync(api).await.unwrap());
        catalog
    }

    fn mismatch_error() -> ClientError {
        ClientError::Api(ApiError {
            status: 409,
            code: Some(ApiErrorCode::InterpreterMismatch),
            index: None,
            body: br#"{"error":"interpreter_mismatch"}"#.to_vec(),
        })
    }

    #[test]
    fn manifest_becomes_tool_definition_without_output_schema() {
        let entry = entry();
        let tool = tool_definition("interp_wiki__links", &entry);
        assert_eq!(tool["name"], "interp_wiki__links");
        assert_eq!(tool["title"], "Wiki links");
        let description = tool["description"].as_str().unwrap();
        assert!(
            description.contains("Find links in a page"),
            "{description}"
        );
        assert!(
            description.contains("Interpreter: wiki/links"),
            "{description}"
        );
        assert!(description.contains("Reads: wiki"), "{description}");
        assert_eq!(tool["inputSchema"], entry.input_schema);
        assert!(tool.get("outputSchema").is_none());
        assert_eq!(tool.as_object().unwrap().len(), 4);
    }

    #[test]
    fn list_tools_converts_every_catalog_entry_in_name_order() {
        let mut snapshot = CatalogSnapshot::default();
        let mut second = entry();
        second.name = "wiki/outline".to_owned();
        snapshot
            .tools
            .insert("interp_wiki__links".to_owned(), entry());
        snapshot
            .tools
            .insert("interp_wiki__outline".to_owned(), second);
        let tools = list_tools(&snapshot);
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["interp_wiki__links", "interp_wiki__outline"]);
        for tool in tools {
            assert!(tool.get("outputSchema").is_none());
        }
    }

    #[tokio::test]
    async fn call_pins_provider_id_manifest_digest_and_invocation_id() {
        let api = MockInterpreterApi::new();
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let catalog = synced_catalog(&api, &provider, "v1").await;
        let entry = catalog.snapshot().tools["interp_wiki__links"].clone();
        api.push_call_ok(call_response(
            &provider,
            0x33,
            ProviderOutcome::Success {
                data: json!({"links": []}),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            },
        ));
        let invocation = InvocationId([0x21; 32]);
        let result = call_interpreter(
            "interp_wiki__links",
            &json!({"id": "page-a"}),
            &entry,
            &catalog,
            &api,
            invocation,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        let requests = api.call_requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        let provider_hex = hex32(1);
        assert_eq!(request.provider, "wiki/links");
        assert_eq!(request.provider_id.as_deref(), Some(provider_hex.as_str()));
        assert_eq!(
            request.manifest_digest.as_deref(),
            Some(provider_hex.as_str())
        );
        let invocation_hex = hex32(0x21);
        assert_eq!(
            request.invocation_id.as_deref(),
            Some(invocation_hex.as_str())
        );
        assert_eq!(request.input, json!({"id": "page-a"}));
        assert_eq!(request.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert!(!request.no_cache);
        assert!(result.meta.as_ref().unwrap()["partial"].is_null());
    }

    #[tokio::test]
    async fn mismatch_refreshes_once_and_never_retries_the_call() {
        let api = MockInterpreterApi::new();
        let v1 = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let v2 = summary(1, "wiki/links", ProviderStatus::Approved, 2, true);
        let catalog = synced_catalog(&api, &v1, "v1").await;
        let entry = catalog.snapshot().tools["interp_wiki__links"].clone();
        api.push_describe(description(&v2, "v2"));
        api.push_call_err(mismatch_error());
        let invocation = InvocationId([0x22; 32]);
        let result = call_interpreter(
            "interp_wiki__links",
            &json!({}),
            &entry,
            &catalog,
            &api,
            invocation,
        )
        .await;
        assert!(result.is_error);
        assert_eq!(api.call_requests().len(), 1, "the call must not be retried");
        assert_eq!(
            api.describe_calls().len(),
            2,
            "initial sync plus exactly one refresh describe"
        );
        assert_eq!(api.list_calls(), 1, "refresh_provider must not list");
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "interpreter_mismatch");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("NOT automatically retried"), "{message}");
        assert_eq!(payload["details"]["requested_manifest_digest"], hex32(1));
        assert_eq!(payload["details"]["current_manifest_digest"], hex32(2));
        assert_eq!(payload["details"]["refreshed"], true);
        assert_eq!(payload["details"]["tool_available"], true);
        assert_eq!(
            catalog.snapshot().tools["interp_wiki__links"].manifest_digest,
            hex32(2)
        );
        assert_eq!(result.meta.as_ref().unwrap()["invocation_id"], hex32(0x22));
    }

    #[tokio::test]
    async fn non_mismatch_client_failure_is_mapped_with_metadata() {
        let api = MockInterpreterApi::new();
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let catalog = synced_catalog(&api, &provider, "v1").await;
        let entry = catalog.snapshot().tools["interp_wiki__links"].clone();
        api.push_call_err(ClientError::Transport);
        let result = call_interpreter(
            "interp_wiki__links",
            &json!({}),
            &entry,
            &catalog,
            &api,
            InvocationId([0x23; 32]),
        )
        .await;
        assert!(result.is_error);
        assert_eq!(error_payload(&result)["code"], "transport_unavailable");
        assert_eq!(api.call_requests().len(), 1);
        assert_eq!(api.describe_calls().len(), 1);
        assert_eq!(result.meta.as_ref().unwrap()["invocation_id"], hex32(0x23));
    }

    #[test]
    fn displays_map_to_text_and_image_content() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let response = call_response(
            &provider,
            0x44,
            ProviderOutcome::Success {
                data: json!({"count": 1}),
                displays: vec![
                    text_display("text/plain", "plain"),
                    text_display("text/markdown", "**md**"),
                    image_display("image/png", "QUJD", Some("diagram")),
                ],
                partial: false,
                watermark: None,
            },
        );
        let result = map_call_response(&response);
        assert!(!result.is_error);
        assert_eq!(
            result.content,
            vec![
                json!({"type": "text", "text": "plain"}),
                json!({"type": "text", "text": "**md**"}),
                json!({"type": "text", "text": "diagram"}),
                json!({"type": "image", "data": "QUJD", "mimeType": "image/png"}),
            ]
        );
        assert_eq!(result.structured_content, Some(json!({"count": 1})));
        // Object data with visible content is not duplicated as a text item.
        assert_eq!(result.content.len(), 4);
        assert_eq!(result.meta.as_ref().unwrap()["invocation_id"], hex32(0x44));
    }

    #[test]
    fn empty_displays_fall_back_to_data_text_for_object_and_array() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let object = json!({"a": 1});
        let response = call_response(
            &provider,
            1,
            ProviderOutcome::Success {
                data: object.clone(),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            },
        );
        let result = map_call_response(&response);
        assert_eq!(result.structured_content, Some(object.clone()));
        assert_eq!(result.content.len(), 1);
        assert_eq!(result.content[0]["type"], "text");
        let text = result.content[0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), object);

        let array = json!([1, 2, 3]);
        let response = call_response(
            &provider,
            2,
            ProviderOutcome::Success {
                data: array.clone(),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            },
        );
        let result = map_call_response(&response);
        assert!(result.structured_content.is_none());
        assert_eq!(result.content.len(), 1);
        let text = result.content[0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), array);
    }

    #[test]
    fn non_object_data_is_text_even_when_displays_exist() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let array = json!([{"id": "a"}]);
        let response = call_response(
            &provider,
            3,
            ProviderOutcome::Success {
                data: array.clone(),
                displays: vec![text_display("text/plain", "shown")],
                partial: false,
                watermark: None,
            },
        );
        let result = map_call_response(&response);
        assert!(result.structured_content.is_none());
        assert_eq!(result.content.len(), 2);
        assert_eq!(result.content[0], json!({"type": "text", "text": "shown"}));
        let text = result.content[1]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), array);
    }

    #[test]
    fn provider_error_status_maps_to_is_error_result() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let response = call_response(
            &provider,
            4,
            ProviderOutcome::Error(ProviderFailure {
                code: "bad_input".to_owned(),
                message: "missing id".to_owned(),
                details: Some(json!({"field": "id"})),
            }),
        );
        let result = map_call_response(&response);
        assert!(result.is_error);
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "bad_input");
        assert_eq!(payload["message"], "missing id");
        assert_eq!(payload["details"]["field"], "id");
        assert_eq!(result.meta.as_ref().unwrap()["provider_id"], hex32(1));
    }

    #[test]
    fn partial_and_watermark_are_recorded_in_meta() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let response = call_response(
            &provider,
            5,
            ProviderOutcome::Success {
                data: json!({}),
                displays: Vec::new(),
                partial: true,
                watermark: Some("cursor-1".to_owned()),
            },
        );
        let result = map_call_response(&response);
        let meta = result.meta.as_ref().unwrap();
        assert_eq!(meta["partial"], true);
        assert_eq!(meta["watermark"], "cursor-1");

        let response = call_response(
            &provider,
            6,
            ProviderOutcome::Success {
                data: json!({}),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            },
        );
        let result = map_call_response(&response);
        let meta = result.meta.as_ref().unwrap();
        assert!(meta.get("partial").is_none());
        assert!(meta.get("watermark").is_none());
    }

    #[test]
    fn manifest_description_notes_disconnected_provider() {
        let mut entry = entry();
        entry.connected = false;
        let description = tool_description(&entry);
        assert!(description.contains("not connected"), "{description}");
    }

    #[test]
    fn tool_description_falls_back_to_title_when_description_is_empty() {
        let mut entry = entry();
        entry.description.clear();
        let description = tool_description(&entry);
        assert!(description.starts_with("Wiki links"), "{description}");
    }

    // Keep ProviderDescription and ProviderStatus referenced for fixture parity.
    #[test]
    fn fixture_description_matches_provider_id() {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        let description: ProviderDescription = description(&provider, "v1");
        assert_eq!(description.provider_id, ProviderId([1; 32]));
    }
}
