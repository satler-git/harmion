//! Thin tool dispatcher used by the Step 2b Streamable HTTP layer.
//!
//! [`McpService`] owns the read-only flag and the in-flight `invocation_id`
//! table. It performs no HTTP or JSON-RPC framing: the transport calls
//! [`McpService::list_tools`], [`McpService::call_tool`] and
//! [`McpService::cancel_request`], and encodes [`ToolCallOutcome`] as an MCP
//! tool result or a JSON-RPC error.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use harmion_client::protocol::interpreter::{CancelResponse, InvocationId};
use harmion_client::{Error as ClientError, random_id};
use serde_json::Value;

use crate::catalog::{Catalog, InterpreterApi};
use crate::error::{ProtocolError, ToolResult};
use crate::naming::STANDARD_TOOL_NAMES;
use crate::tools::{HarmionDataApi, interpreter, standard};

/// Result of one `tools/call` dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolCallOutcome {
    /// An MCP tool result; check [`ToolResult::is_error`] for `isError`.
    Result(ToolResult),
    /// A JSON-RPC protocol error; the transport must not emit a tool result.
    ProtocolError(ProtocolError),
}

impl ToolCallOutcome {
    pub fn into_result(self) -> Result<ToolResult, ProtocolError> {
        match self {
            Self::Result(result) => Ok(result),
            Self::ProtocolError(error) => Err(error),
        }
    }
}

/// Dispatcher shared by the HTTP layer and tests.
pub struct McpService {
    catalog: Arc<Catalog>,
    data: Arc<dyn HarmionDataApi>,
    interpreters: Arc<dyn InterpreterApi>,
    read_only: bool,
    invocations: Mutex<HashMap<String, InvocationId>>,
}

impl McpService {
    pub fn new(
        catalog: Arc<Catalog>,
        data: Arc<dyn HarmionDataApi>,
        interpreters: Arc<dyn InterpreterApi>,
        read_only: bool,
    ) -> Self {
        Self {
            catalog,
            data,
            interpreters,
            read_only,
            invocations: Mutex::new(HashMap::new()),
        }
    }

    /// Standard tools (write tools hidden when read-only) followed by the
    /// dynamic Interpreter tools in catalog order.
    pub fn list_tools(&self) -> Vec<Value> {
        let mut tools = standard::list_tools(self.read_only);
        let snapshot = self.catalog.snapshot();
        tools.extend(interpreter::list_tools(&snapshot));
        tools
    }

    /// Dispatch one tool call. `request_key` identifies the MCP request for
    /// [`Self::cancel_request`]. Failures are logged with the tool name and
    /// error code only; arguments and result content are never logged.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: &Value,
        request_key: &str,
    ) -> ToolCallOutcome {
        let outcome = self.dispatch_tool(name, arguments, request_key).await;
        match &outcome {
            ToolCallOutcome::ProtocolError(error) => {
                tracing::warn!(tool = %name, code = error.code(), "tool call failed");
            }
            ToolCallOutcome::Result(result) if result.is_error => {
                let code = tool_result_error_code(result);
                tracing::warn!(tool = %name, code = %code, "tool call failed");
            }
            ToolCallOutcome::Result(_) => {}
        }
        outcome
    }

    async fn dispatch_tool(
        &self,
        name: &str,
        arguments: &Value,
        request_key: &str,
    ) -> ToolCallOutcome {
        let arguments = match normalize_arguments(arguments) {
            Ok(arguments) => arguments,
            Err(error) => return ToolCallOutcome::ProtocolError(error),
        };
        if STANDARD_TOOL_NAMES.contains(&name) {
            let result = standard::call(name, &arguments, self.read_only, self.data.as_ref()).await;
            return ToolCallOutcome::Result(result);
        }
        let snapshot = self.catalog.snapshot();
        let Some(entry) = snapshot.tools.get(name) else {
            return ToolCallOutcome::ProtocolError(ProtocolError::UnknownTool(name.to_owned()));
        };
        let invocation_id = match random_id() {
            Ok(bytes) => InvocationId(bytes),
            Err(error) => {
                return ToolCallOutcome::ProtocolError(ProtocolError::Internal(format!(
                    "cannot generate invocation_id: {error}"
                )));
            }
        };
        {
            let mut invocations = self.lock_invocations();
            invocations.insert(request_key.to_owned(), invocation_id);
        }
        let result = interpreter::call_interpreter(
            name,
            &arguments,
            entry,
            self.catalog.as_ref(),
            self.interpreters.as_ref(),
            invocation_id,
        )
        .await;
        {
            let mut invocations = self.lock_invocations();
            if invocations.get(request_key) == Some(&invocation_id) {
                invocations.remove(request_key);
            }
        }
        ToolCallOutcome::Result(result)
    }

    /// Send `interpreter-cancel` for the in-flight interpreter invocation of
    /// `request_key`, if any. Returns `Ok(None)` when no call is in flight.
    pub async fn cancel_request(
        &self,
        request_key: &str,
    ) -> Result<Option<CancelResponse>, ClientError> {
        let invocation_id = {
            let mut invocations = self.lock_invocations();
            // Remove before the network round trip: a canceled invocation is
            // no longer something another cancel/cleanup should target, and a
            // dropped caller future must not leave a stale entry behind.
            invocations.remove(request_key)
        };
        let Some(invocation_id) = invocation_id else {
            return Ok(None);
        };
        self.interpreters.cancel(invocation_id).await.map(Some)
    }

    fn lock_invocations(&self) -> MutexGuard<'_, HashMap<String, InvocationId>> {
        self.invocations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Extract the tool error code from a `ToolResult`'s JSON text content without
/// exposing any other field. Falls back to `"unknown"` when no code can be read.
fn tool_result_error_code(result: &ToolResult) -> String {
    const UNKNOWN: &str = "unknown";
    result
        .content
        .iter()
        .find_map(|item| {
            let text = item.get("text")?.as_str()?;
            let payload: Value = serde_json::from_str(text).ok()?;
            payload
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| UNKNOWN.to_owned())
}

fn normalize_arguments(arguments: &Value) -> Result<Value, ProtocolError> {
    match arguments {
        Value::Object(_) => Ok(arguments.clone()),
        Value::Null => Ok(Value::Object(serde_json::Map::new())),
        _ => Err(ProtocolError::InvalidArguments(
            "arguments must be a JSON object".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        MockDataApi, MockInterpreterApi, call_response, description, hex32, list, summary,
    };
    use harmion_client::protocol::interpreter::{ProviderOutcome, ProviderStatus};
    use harmion_client::protocol::unhex;
    use serde_json::json;
    use std::time::Duration;
    use tokio::sync::Semaphore;

    fn error_payload(result: &ToolResult) -> Value {
        assert!(result.is_error, "expected a tool error: {result:?}");
        let text = result.content[0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    async fn synced_catalog(api: &MockInterpreterApi) -> Arc<Catalog> {
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        api.push_describe(description(&provider, "v1"));
        api.push_list(list(0xaa, "1", vec![provider]));
        let catalog = Arc::new(Catalog::new());
        assert!(catalog.sync(api).await.unwrap());
        catalog
    }

    fn tool_names(tools: &[Value]) -> Vec<String> {
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn list_tools_combines_standard_and_dynamic_tools() {
        let interpreter = Arc::new(MockInterpreterApi::new());
        let catalog = synced_catalog(&interpreter).await;
        let data: Arc<dyn HarmionDataApi> = Arc::new(MockDataApi::new());
        let interpreters: Arc<dyn InterpreterApi> = interpreter;
        let service = McpService::new(catalog.clone(), data.clone(), interpreters.clone(), false);
        assert_eq!(
            tool_names(&service.list_tools()),
            vec![
                "harmion_search",
                "harmion_get",
                "harmion_get_many",
                "harmion_query",
                "harmion_create",
                "harmion_edit",
                "harmion_delete",
                "interp_wiki__links",
            ]
        );
        let read_only = McpService::new(catalog, data, interpreters, true);
        assert_eq!(
            tool_names(&read_only.list_tools()),
            vec![
                "harmion_search",
                "harmion_get",
                "harmion_get_many",
                "harmion_query",
                "interp_wiki__links",
            ]
        );
        for tool in read_only.list_tools() {
            assert!(tool.get("outputSchema").is_none());
        }
    }

    #[tokio::test]
    async fn call_tool_dispatches_and_separates_protocol_errors() {
        let interpreter = Arc::new(MockInterpreterApi::new());
        let catalog = synced_catalog(&interpreter).await;
        let data = Arc::new(MockDataApi::new());
        let data_trait: Arc<dyn HarmionDataApi> = data.clone();
        let interpreters: Arc<dyn InterpreterApi> = interpreter;
        let service = McpService::new(catalog, data_trait, interpreters, false);

        let unknown = service
            .call_tool("interp_missing", &json!({}), "req-1")
            .await;
        assert_eq!(
            unknown,
            ToolCallOutcome::ProtocolError(ProtocolError::UnknownTool("interp_missing".to_owned()))
        );

        let invalid = service.call_tool("harmion_get", &json!([1]), "req-2").await;
        assert!(matches!(
            invalid,
            ToolCallOutcome::ProtocolError(ProtocolError::InvalidArguments(_))
        ));

        let result = service
            .call_tool("harmion_get", &json!({"content_id": hex32(1)}), "req-3")
            .await
            .into_result()
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(data.calls().len(), 1);
        assert!(service.cancel_request("req-3").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn read_only_service_rejects_write_tools_without_calling_save() {
        let interpreter = Arc::new(MockInterpreterApi::new());
        let catalog = synced_catalog(&interpreter).await;
        let data = Arc::new(MockDataApi::new());
        let data_trait: Arc<dyn HarmionDataApi> = data.clone();
        let interpreters: Arc<dyn InterpreterApi> = interpreter;
        let service = McpService::new(catalog, data_trait, interpreters, true);
        let result = service
            .call_tool(
                "harmion_delete",
                &json!({"content_id": hex32(1), "edit_token": "aa".repeat(32)}),
                "req-write",
            )
            .await
            .into_result()
            .unwrap();
        assert_eq!(error_payload(&result)["code"], "read_only");
        assert!(data.calls().is_empty());
    }

    #[tokio::test]
    async fn cancel_request_uses_the_inflight_invocation_id() {
        let release = Arc::new(Semaphore::new(0));
        let interpreter = Arc::new(MockInterpreterApi::with_release(Arc::clone(&release)));
        let provider = summary(1, "wiki/links", ProviderStatus::Approved, 1, true);
        interpreter.push_describe(description(&provider, "v1"));
        interpreter.push_list(list(0xaa, "1", vec![provider.clone()]));
        let catalog = Arc::new(Catalog::new());
        assert!(catalog.sync(interpreter.as_ref()).await.unwrap());
        interpreter.push_call_ok(call_response(
            &provider,
            0x55,
            ProviderOutcome::Success {
                data: json!({}),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            },
        ));
        let data: Arc<dyn HarmionDataApi> = Arc::new(MockDataApi::new());
        let interpreters: Arc<dyn InterpreterApi> = interpreter.clone();
        let service = Arc::new(McpService::new(catalog, data, interpreters, false));
        let task = {
            let service = Arc::clone(&service);
            tokio::spawn(async move {
                service
                    .call_tool("interp_wiki__links", &json!({"id": "x"}), "req-cancel")
                    .await
            })
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            while interpreter.call_requests().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the interpreter call must start");

        assert!(service.cancel_request("missing").await.unwrap().is_none());
        assert!(interpreter.cancel_requests().is_empty());

        let call_request = interpreter.call_requests().pop().unwrap();
        let invocation_hex = call_request.invocation_id.expect("invocation_id");
        let invocation_bytes = unhex::<32>(&invocation_hex).unwrap();
        let cancelled = service.cancel_request("req-cancel").await.unwrap();
        assert_eq!(cancelled, Some(CancelResponse { cancelled: true }));
        assert_eq!(
            interpreter.cancel_requests(),
            vec![InvocationId(invocation_bytes)]
        );

        release.add_permits(1);
        let outcome = task.await.unwrap();
        match outcome {
            ToolCallOutcome::Result(result) => assert!(!result.is_error, "{result:?}"),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(
            service
                .cancel_request("req-cancel")
                .await
                .unwrap()
                .is_none(),
            "the invocation is removed after the call completes"
        );
    }
}
