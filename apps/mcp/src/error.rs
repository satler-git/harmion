//! MCP protocol errors and tool execution results.
//!
//! Two failure classes are kept strictly apart:
//!
//! * [`ProtocolError`] is a JSON-RPC error (unknown tool, arguments that are
//!   not a JSON object, internal failures). The transport maps it to a
//!   JSON-RPC `error` object.
//! * [`ToolResult`] with `is_error = true` is an MCP tool execution failure
//!   (`isError: true`). Its `content` carries a JSON text block with `code`,
//!   `message` and optional `details` so an LLM can read and act on it.
//!
//! Node failures ([`harmion_client::Error`]) and Interpreter `status: "error"`
//! outcomes are mapped into the second form, preserving HTTP status, the App
//! API error code and the node message.

use harmion_client::protocol::interpreter::ProviderFailure;
use harmion_client::{ApiError, ApiErrorCode, Error as ClientError};
use serde_json::{Map, Value, json};

/// Maximum server-provided text kept in tool error details.
const MAX_ERROR_TEXT_CHARS: usize = 2048;

/// JSON-RPC protocol errors. These never carry `isError`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// `tools/call` named a tool that is not exposed.
    UnknownTool(String),
    /// `tools/call` arguments were not a JSON object.
    InvalidArguments(String),
    /// A server-side failure before the tool could run.
    Internal(String),
}

impl ProtocolError {
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;

    pub fn code(&self) -> i64 {
        match self {
            Self::UnknownTool(_) | Self::InvalidArguments(_) => Self::INVALID_PARAMS,
            Self::Internal(_) => Self::INTERNAL_ERROR,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::UnknownTool(name) => format!("unknown tool: {name}"),
            Self::InvalidArguments(message) => format!("invalid arguments: {message}"),
            Self::Internal(message) => format!("internal error: {message}"),
        }
    }

    /// Build the JSON-RPC error response for request `id`.
    pub fn to_json_rpc(&self, id: &Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": self.code(),
                "message": self.message(),
            },
        })
    }
}

/// An MCP `tools/call` result.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    /// MCP content items: `{"type":"text",...}` or `{"type":"image",...}`.
    pub content: Vec<Value>,
    /// `structuredContent` when the result is a JSON object.
    pub structured_content: Option<Value>,
    /// MCP `isError`; true for tool execution failures.
    pub is_error: bool,
    /// MCP `_meta` (invocation identity, partial/watermark, ...).
    pub meta: Option<Value>,
}

fn text_block(text: impl Into<String>) -> Value {
    json!({"type": "text", "text": text.into()})
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
}

impl ToolResult {
    /// A successful result for an App API JSON value. Object values are also
    /// exposed as `structuredContent`.
    pub fn json(value: Value) -> Self {
        let text = pretty_json(&value);
        let structured_content = value.is_object().then(|| value.clone());
        Self {
            content: vec![text_block(text)],
            structured_content,
            is_error: false,
            meta: None,
        }
    }

    /// A tool execution error (`isError: true`) whose content is a JSON text
    /// block `{"code": ..., "message": ..., "details": ...}`.
    pub fn error(code: &str, message: impl Into<String>, details: Option<Value>) -> Self {
        let value = error_object(code, message, details);
        Self {
            content: vec![text_block(pretty_json(&value))],
            structured_content: None,
            is_error: true,
            meta: None,
        }
    }

    pub fn invalid_arguments(message: impl Into<String>) -> Self {
        Self::error("invalid_arguments", message, None)
    }

    /// A tool invocation error for a write tool hidden by a read-only service.
    pub fn read_only(tool: &str) -> Self {
        Self::error(
            "read_only",
            format!(
                "tool {tool} is unavailable because this MCP connection is read-only (the connection has no write grant)"
            ),
            None,
        )
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::error("internal_error", message, None)
    }

    /// Attach or merge `_meta` without disturbing an existing object.
    pub fn with_meta(mut self, meta: Value) -> Self {
        self.meta = Some(match (self.meta.take(), meta) {
            (Some(Value::Object(mut existing)), Value::Object(extra)) => {
                for (key, value) in extra {
                    existing.insert(key, value);
                }
                Value::Object(existing)
            }
            (_, meta) => meta,
        });
        self
    }

    /// Encode as the MCP `tools/call` result object.
    pub fn to_mcp_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("content".to_owned(), Value::Array(self.content.clone()));
        object.insert("isError".to_owned(), Value::Bool(self.is_error));
        if let Some(structured) = &self.structured_content {
            object.insert("structuredContent".to_owned(), structured.clone());
        }
        if let Some(meta) = &self.meta {
            object.insert("_meta".to_owned(), meta.clone());
        }
        Value::Object(object)
    }
}

fn error_object(code: &str, message: impl Into<String>, details: Option<Value>) -> Value {
    let mut error = Map::new();
    error.insert("code".to_owned(), json!(code));
    error.insert("message".to_owned(), json!(message.into()));
    if let Some(details) = details {
        error.insert("details".to_owned(), details);
    }
    Value::Object(error)
}

/// Internal structured form shared by tool-level errors and per-item errors in
/// batch results.
struct ErrorSpec {
    code: String,
    message: String,
    details: Option<Value>,
}

impl ErrorSpec {
    fn new(code: impl Into<String>, message: impl Into<String>, details: Option<Value>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    fn into_tool_result(self) -> ToolResult {
        ToolResult::error(&self.code, self.message, self.details)
    }

    fn into_value(self) -> Value {
        error_object(&self.code, self.message, self.details)
    }
}

/// Map any client failure into a structured tool execution error.
pub fn map_client_error(error: &ClientError) -> ToolResult {
    map_client_error_in(ErrorContext::Write, error)
}

/// The operation whose permission boundary produced a node error.
///
/// A 403 means different things depending on the call: a denied write is
/// governed by `Write<Filter>` (normally the `agent` kind), while a denied
/// read or Interpreter call is governed by `Read<Filter>` / `call_patterns`.
/// The context keeps the guidance from pointing a reader or caller at the
/// wrong grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorContext {
    Read,
    Write,
    InterpreterCall,
}

/// Map any client failure into a structured tool execution error, using the
/// permission context of the operation.
pub fn map_client_error_in(context: ErrorContext, error: &ClientError) -> ToolResult {
    client_error_spec(context, error).into_tool_result()
}

/// Map any client failure into the `{code, message, details}` object used for
/// per-item errors in a batch tool result.
pub fn map_client_error_json(context: ErrorContext, error: &ClientError) -> Value {
    client_error_spec(context, error).into_value()
}

fn client_error_spec(context: ErrorContext, error: &ClientError) -> ErrorSpec {
    match error {
        ClientError::Api(api) => api_error_spec(context, api),
        ClientError::OAuth(reason) => {
            let message = if reason == "invalid_grant" {
                "OAuth refresh failed: the saved connection is no longer valid; run `harmion-mcp connect` again".to_owned()
            } else {
                format!("OAuth token request failed: {reason}")
            };
            ErrorSpec::new("oauth_error", message, Some(json!({"reason": reason})))
        }
        ClientError::ReauthenticationRequired | ClientError::CredentialReplaced => ErrorSpec::new(
            "oauth_error",
            "the saved connection can no longer refresh automatically; run `harmion-mcp connect` again",
            None,
        ),
        ClientError::ResponseLost => ErrorSpec::new(
            "oauth_error",
            "the OAuth token request may have been processed; run `harmion-mcp connect` again",
            None,
        ),
        ClientError::Transport | ClientError::Unreachable => ErrorSpec::new(
            "transport_unavailable",
            "cannot reach the Harmion node; check that the node is running and the connection information is current",
            None,
        ),
        ClientError::Timeout => ErrorSpec::new(
            "timeout",
            "the Harmion node did not answer before the deadline",
            None,
        ),
        ClientError::Io(error) => {
            ErrorSpec::new("io_error", format!("node connection failed: {error}"), None)
        }
        ClientError::InvalidDiscovery => ErrorSpec::new(
            "invalid_connection",
            "the node connection information is invalid; reconnect with `harmion-mcp connect`",
            None,
        ),
        ClientError::InvalidRequest => ErrorSpec::new(
            "invalid_request",
            "the request could not be encoded for the Harmion App API",
            None,
        ),
        ClientError::InvalidResponse => ErrorSpec::new(
            "invalid_response",
            "the Harmion node returned an unexpected response",
            None,
        ),
        ClientError::ProviderAttachRejected { code } => ErrorSpec::new(
            "provider_attach_rejected",
            format!("the node rejected the interpreter provider attachment (code {code})"),
            Some(json!({"code": code})),
        ),
        ClientError::Signer(message) => ErrorSpec::new(
            "signer_error",
            format!("owner signer failed: {message}"),
            None,
        ),
    }
}

/// Map a node App API error response.
pub fn map_api_error(api: &ApiError) -> ToolResult {
    map_api_error_in(ErrorContext::Write, api)
}

/// Map a node App API error response using the operation's permission context.
pub fn map_api_error_in(context: ErrorContext, api: &ApiError) -> ToolResult {
    api_error_spec(context, api).into_tool_result()
}

fn api_error_spec(context: ErrorContext, api: &ApiError) -> ErrorSpec {
    let (code, code_was_missing) = match &api.code {
        Some(code) => (code.as_str().to_owned(), false),
        None => (status_fallback_code(api.status).to_owned(), true),
    };
    let server_message = api_server_message(api);
    let details = Some(api_details(api, server_message.as_deref()));
    match api.status {
        403 if code_was_missing || api.code == Some(ApiErrorCode::Forbidden) => {
            let mut message = String::from(match context {
                ErrorContext::Write => {
                    "write denied: this action is outside the connection's granted write filter. \
                     The connection can only write content whose kinds stay within the granted \
                     write kinds (the default MCP connection grants write only for \"agent\"). \
                     Existing content without \"agent\" cannot be edited or deleted; create \
                     content with kinds including \"agent\" (for a Folio page use kinds \
                     [\"wiki\", \"agent\"])."
                }
                ErrorContext::Read => {
                    "read denied: this content is outside the connection's granted read filter. \
                     The connection's Read<Filter> does not include the content's kinds; reconnect \
                     with a wider read grant if needed."
                }
                ErrorContext::InterpreterCall => {
                    "interpreter call denied: this connection is not allowed to call this \
                     Interpreter provider. Check the connection's call_patterns grant, the \
                     provider namespace and whether the provider is approved and connected."
                }
            });
            if let Some(server) = &server_message {
                message.push_str(&format!(" Node response: {server}"));
            }
            ErrorSpec::new("forbidden", message, details)
        }
        403 => {
            let message = match &server_message {
                Some(server) => format!("forbidden ({code}): {server}"),
                None => format!("forbidden ({code})"),
            };
            ErrorSpec::new(code, message, details)
        }
        409 => {
            let message = match code.as_str() {
                "revision_conflict" => {
                    let mut message = String::from(
                        "revision_conflict: the content changed since the edit token was issued; fetch the content again with harmion_get and retry with the new edit_token",
                    );
                    if let Some(server) = &server_message {
                        message.push_str(&format!(" ({server})"));
                    }
                    message
                }
                "interpreter_mismatch" => {
                    let mut message = String::from(
                        "interpreter_mismatch: the interpreter registration or manifest changed; re-read the tool definition and call again",
                    );
                    if let Some(server) = &server_message {
                        message.push_str(&format!(" ({server})"));
                    }
                    message
                }
                "interpreter_cancelled" => {
                    "interpreter_cancelled: the interpreter invocation was cancelled".to_owned()
                }
                other => match &server_message {
                    Some(server) => format!("{other}: {server}"),
                    None => format!("{other}: the node reported a conflict"),
                },
            };
            ErrorSpec::new(code, message, details)
        }
        401 => {
            let mut message = String::from(
                "authentication failed; the connection credentials are missing, expired or revoked",
            );
            if let Some(server) = &server_message {
                message.push_str(&format!(" ({server})"));
            }
            ErrorSpec::new(code, message, details)
        }
        _ => {
            let message = match &server_message {
                Some(server) => format!("HTTP {} {code}: {server}", api.status),
                None => format!("HTTP {} {code}", api.status),
            };
            ErrorSpec::new(code, message, details)
        }
    }
}

/// Map an Interpreter provider `status: "error"` outcome.
pub fn map_provider_error(failure: &ProviderFailure) -> ToolResult {
    ToolResult::error(&failure.code, &failure.message, failure.details.clone())
}

fn status_fallback_code(status: u16) -> &'static str {
    match status {
        400 => "invalid_request",
        401 => "unauthenticated",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        410 => "gone",
        413 => "request_too_large",
        429 => "capacity",
        _ => "http_error",
    }
}

fn sanitize_text(text: &str) -> String {
    let sanitized: String = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.chars().count() > MAX_ERROR_TEXT_CHARS {
        let truncated: String = trimmed.chars().take(MAX_ERROR_TEXT_CHARS).collect();
        format!("{truncated}…")
    } else {
        trimmed.to_owned()
    }
}

fn api_server_message(api: &ApiError) -> Option<String> {
    if let Some(json) = api.json() {
        for key in ["message", "detail", "error"] {
            if let Some(text) = json.get(key).and_then(Value::as_str) {
                let text = sanitize_text(text);
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        return None;
    }
    let text = sanitize_text(&String::from_utf8_lossy(&api.body));
    (!text.is_empty()).then_some(text)
}

fn api_body_value(api: &ApiError) -> Value {
    match api.json() {
        Some(json) => json,
        None => Value::String(sanitize_text(&String::from_utf8_lossy(&api.body))),
    }
}

fn api_details(api: &ApiError, server_message: Option<&str>) -> Value {
    let mut details = Map::new();
    details.insert("status".to_owned(), json!(api.status));
    if let Some(code) = &api.code {
        details.insert("api_code".to_owned(), json!(code.as_str()));
    }
    if let Some(index) = api.index {
        details.insert("index".to_owned(), json!(index));
    }
    if let Some(message) = server_message {
        details.insert("server_message".to_owned(), json!(message));
    }
    details.insert("body".to_owned(), api_body_value(api));
    Value::Object(details)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_error(status: u16, code: Option<ApiErrorCode>, body: &str) -> ClientError {
        ClientError::Api(ApiError {
            status,
            code,
            index: None,
            body: body.as_bytes().to_vec(),
        })
    }

    fn error_payload(result: &ToolResult) -> Value {
        assert!(result.is_error);
        let text = result.content[0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn forbidden_write_is_a_readable_tool_error() {
        let result = map_client_error(&api_error(
            403,
            Some(ApiErrorCode::Forbidden),
            r#"{"error":"forbidden"}"#,
        ));
        assert!(result.is_error);
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "forbidden");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("write denied"), "{message}");
        assert!(message.contains("agent"), "{message}");
        assert_eq!(payload["details"]["status"], 403);
        assert_eq!(payload["details"]["api_code"], "forbidden");
        assert_eq!(payload["details"]["body"]["error"], "forbidden");
        assert!(result.structured_content.is_none());
    }

    #[test]
    fn forbidden_without_code_is_still_forbidden() {
        let result = map_client_error(&api_error(403, None, "write outside grant"));
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "forbidden");
        assert!(
            payload["message"]
                .as_str()
                .unwrap()
                .contains("write outside grant")
        );
    }

    #[test]
    fn forbidden_read_and_interpreter_messages_do_not_point_at_agent() {
        let read = map_client_error_in(
            ErrorContext::Read,
            &api_error(
                403,
                Some(ApiErrorCode::Forbidden),
                r#"{"error":"forbidden"}"#,
            ),
        );
        let payload = error_payload(&read);
        assert_eq!(payload["code"], "forbidden");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("read denied"), "{message}");
        assert!(message.contains("Read<Filter>"), "{message}");
        assert!(!message.contains("agent"), "{message}");

        let call = map_client_error_in(
            ErrorContext::InterpreterCall,
            &api_error(403, None, "call pattern denied"),
        );
        let payload = error_payload(&call);
        assert_eq!(payload["code"], "forbidden");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("interpreter call denied"), "{message}");
        assert!(message.contains("call_patterns"), "{message}");
        assert!(!message.contains("agent"), "{message}");
    }

    #[test]
    fn revision_conflict_keeps_the_409_code_and_guidance() {
        let result = map_client_error(&api_error(
            409,
            Some(ApiErrorCode::Other("revision_conflict".to_owned())),
            r#"{"error":"revision_conflict","message":"body changed"}"#,
        ));
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "revision_conflict");
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("revision_conflict"), "{message}");
        assert!(message.contains("body changed"), "{message}");
        assert!(message.contains("edit_token"), "{message}");
        assert_eq!(payload["details"]["status"], 409);
        assert_eq!(payload["details"]["server_message"], "body changed");
    }

    #[test]
    fn interpreter_mismatch_and_cancelled_are_distinguishable() {
        let mismatch = map_client_error(&api_error(
            409,
            Some(ApiErrorCode::InterpreterMismatch),
            r#"{"error":"interpreter_mismatch"}"#,
        ));
        let payload = error_payload(&mismatch);
        assert_eq!(payload["code"], "interpreter_mismatch");
        assert!(
            payload["message"]
                .as_str()
                .unwrap()
                .contains("interpreter_mismatch")
        );

        let cancelled = map_client_error(&api_error(
            409,
            Some(ApiErrorCode::InterpreterCancelled),
            r#"{"error":"interpreter_cancelled"}"#,
        ));
        let payload = error_payload(&cancelled);
        assert_eq!(payload["code"], "interpreter_cancelled");
        assert!(payload["message"].as_str().unwrap().contains("cancelled"));
    }

    #[test]
    fn provider_error_status_maps_to_a_tool_error() {
        let failure = ProviderFailure {
            code: "not_found".to_owned(),
            message: "no such page".to_owned(),
            details: Some(json!({"page": "missing"})),
        };
        let result = map_provider_error(&failure);
        assert!(result.is_error);
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "not_found");
        assert_eq!(payload["message"], "no such page");
        assert_eq!(payload["details"]["page"], "missing");
    }

    #[test]
    fn oauth_and_transport_failures_are_actionable() {
        let oauth = map_client_error(&ClientError::OAuth("invalid_grant".to_owned()));
        let payload = error_payload(&oauth);
        assert_eq!(payload["code"], "oauth_error");
        assert!(
            payload["message"]
                .as_str()
                .unwrap()
                .contains("harmion-mcp connect")
        );

        let transport = map_client_error(&ClientError::Transport);
        let payload = error_payload(&transport);
        assert_eq!(payload["code"], "transport_unavailable");

        let timeout = map_client_error(&ClientError::Timeout);
        assert_eq!(error_payload(&timeout)["code"], "timeout");
    }

    #[test]
    fn protocol_errors_map_to_json_rpc_errors() {
        let unknown = ProtocolError::UnknownTool("nope".to_owned());
        assert_eq!(unknown.code(), -32602);
        assert!(unknown.message().contains("nope"));
        let response = unknown.to_json_rpc(&json!(7));
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], 7);
        assert_eq!(response["error"]["code"], -32602);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("unknown tool")
        );

        let arguments = ProtocolError::InvalidArguments("expected object".to_owned());
        assert_eq!(arguments.code(), -32602);
        assert!(arguments.message().contains("expected object"));
        assert_eq!(arguments.to_json_rpc(&Value::Null)["id"], Value::Null);

        let internal = ProtocolError::Internal("boom".to_owned());
        assert_eq!(internal.code(), -32603);
        assert!(
            internal.to_json_rpc(&json!("x"))["error"]["message"]
                .as_str()
                .unwrap()
                .contains("boom")
        );
        assert_eq!(internal.to_json_rpc(&json!("x"))["error"]["code"], -32603);
    }

    #[test]
    fn tool_result_encodes_mcp_json_and_merges_meta() {
        let result = ToolResult::json(json!({"ok": true}))
            .with_meta(json!({"invocation_id": "aa"}))
            .with_meta(json!({"partial": true}));
        assert!(!result.is_error);
        let mcp = result.to_mcp_json();
        assert_eq!(mcp["isError"], false);
        assert_eq!(mcp["structuredContent"]["ok"], true);
        assert_eq!(mcp["_meta"]["invocation_id"], "aa");
        assert_eq!(mcp["_meta"]["partial"], true);
        let text = mcp["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            json!({"ok": true})
        );

        let error = ToolResult::invalid_arguments("bad");
        let mcp = error.to_mcp_json();
        assert_eq!(mcp["isError"], true);
        assert!(mcp.get("structuredContent").is_none());
    }
}
