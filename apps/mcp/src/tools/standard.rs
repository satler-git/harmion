//! The six built-in `harmion_*` tools.
//!
//! Read tools wrap `search` / `get` / `query`; write tools wrap `save` with the
//! caller-supplied edit token. The server applies no kind restrictions of its
//! own: `kinds` is passed through unchanged and authorization is enforced by
//! the node's `Write<Filter>`. In read-only mode the write tools are neither
//! listed nor executable.

use std::collections::{BTreeMap, BTreeSet};

use harmion_client::protocol::domain::{
    AttributeKey, AttributeValue, ContentId, Field, Number, Value as DomainValue,
};
use harmion_client::protocol::query::{
    AttributePredicate, Condition, MAX_QUERY_PAGE_ITEMS, OrderOperator, OrderedValue, QueryCursor,
};
use harmion_client::protocol::search::{
    MAX_SEARCH_PAGE_ITEMS, SearchCursor, SearchField, page_json,
};
use harmion_client::protocol::{
    Command, EditToken, MAX_EDIT_TOKEN_BYTES, RequestId, SaveRequest, hex, unhex, unhex_bytes,
};
use harmion_client::{QueryPage, random_id};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{ErrorContext, ToolResult, map_client_error_in};
use crate::tools::HarmionDataApi;

/// Default page size for `harmion_search` and `harmion_query`.
pub const DEFAULT_PAGE_LIMIT: u32 = 10;

macro_rules! try_tool {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(result) => return result,
        }
    };
}

const SEARCH_DESCRIPTION: &str = "Search Harmion content through the standard Search API. \
Returns items (content id, matching fields with excerpts), next (opaque cursor or null), \
source, coverage and semantic. Use cursor from a previous result to fetch the next page; \
when cursor is set, text, fields and condition are ignored.";

const GET_DESCRIPTION: &str = "Fetch one Harmion Content by content_id. Returns the Content view \
(id, body, attributes, kinds, created_at, updated_at, body_update_id, conflicts, \
deletion_conflict). When the connection can write and include_edit_token is not false, the view \
includes an edit_token for harmion_edit and harmion_delete. Read-only connections never mint an \
edit token.";

const QUERY_DESCRIPTION: &str = "List Harmion Content matching a typed condition (and, or, not, \
kind, last_edited_at, attribute, conflicted). Returns items (Content views) and next (opaque \
cursor or null). Use cursor to fetch the next page; when cursor is set, condition is ignored.";

const CREATE_DESCRIPTION: &str = "Create Harmion Content. `kinds` is required and is passed to \
the node unchanged (the server never adds kinds). The node enforces the connection's write grant: \
the default MCP connection grants write only for kinds containing \"agent\", so include \"agent\" \
in kinds or the save fails with 403 forbidden. For a Folio page use kinds: [\"wiki\", \"agent\"] \
with attributes wiki.title, wiki.type=\"page\" and wiki.schema=1. Returns the save receipt.";

const EDIT_DESCRIPTION: &str = "Edit an existing Harmion Content. Requires content_id and \
edit_token (from harmion_get) to prevent lost updates. Only supplied changes are applied: body \
replaces the body; attributes set a value or unset with absent:true; kinds adds or removes kind \
memberships. The node enforces the connection's write grant (default: existing and resulting \
kinds must stay within the granted kinds, normally \"agent\"). Returns the save receipt.";

const DELETE_DESCRIPTION: &str = "Delete an existing Harmion Content. Requires content_id and \
edit_token (from harmion_get). The node enforces the connection's write grant (default: only \
content whose kinds include \"agent\"). Deletion can be restored from history. Returns the save \
receipt.";

const CONDITION_DESCRIPTION: &str = "Typed query condition. Forms: {\"type\":\"and\"|\"or\",\
\"conditions\":[...]}, {\"type\":\"not\",\"condition\":...}, {\"type\":\"kind\",\"kind\":\"...\"}, \
{\"type\":\"last_edited_at\",\"operator\":\"less\"|\"less_or_equal\"|\"greater\"|\
\"greater_or_equal\",\"utc_micros\":<int>}, {\"type\":\"attribute\",\"namespace\":\"...\",\
\"key\":\"...\",\"predicate\":{\"type\":\"exists\"} | {\"type\":\"eq\",\"value\":...} | \
{\"type\":\"compare\",\"operator\":...,\"value\":<string|number>} | {\"type\":\"contains\",\
\"value\":...} | {\"type\":\"contains_any\"|\"contains_all\",\"values\":[...]}}, or \
{\"type\":\"conflicted\"}. Omit to match every readable Content.";

/// Standard tools exposed to the client. Write tools are hidden in read-only
/// mode.
pub fn list_tools(read_only: bool) -> Vec<Value> {
    let mut tools = vec![search_tool(), get_tool(), query_tool()];
    if !read_only {
        tools.extend([create_tool(), edit_tool(), delete_tool()]);
    }
    tools
}

fn search_tool() -> Value {
    json!({
        "name": "harmion_search",
        "title": "Search Harmion content",
        "description": SEARCH_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": {"type": "string", "description": "Search text (normalized 1-1024 bytes). Required unless cursor is set."},
                "fields": {
                    "type": "array",
                    "description": "Fields to search, in priority order; defaults to body only.",
                    "items": {
                        "oneOf": [
                            {
                                "type": "object",
                                "properties": {"type": {"const": "body"}},
                                "required": ["type"],
                                "additionalProperties": false
                            },
                            {
                                "type": "object",
                                "properties": {
                                    "type": {"const": "attribute"},
                                    "namespace": {"type": "string"},
                                    "key": {"type": "string"}
                                },
                                "required": ["type", "namespace", "key"],
                                "additionalProperties": false
                            }
                        ]
                    }
                },
                "condition": {"type": "object", "description": CONDITION_DESCRIPTION},
                "limit": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Page size (default 10)."},
                "cursor": {"type": "string", "description": "Opaque 64-hex cursor from a previous result's `next`; fetches the next page."}
            },
            "anyOf": [{"required": ["text"]}, {"required": ["cursor"]}],
            "additionalProperties": false
        }
    })
}

fn get_tool() -> Value {
    json!({
        "name": "harmion_get",
        "title": "Get Harmion content",
        "description": GET_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "content_id": {"type": "string", "description": "Content ID (64 lowercase hex characters)."},
                "include_edit_token": {
                    "type": "boolean",
                    "description": "When the connection can write, request an edit token (default true). false forces the display-only read. On a read-only connection true is rejected."
                }
            },
            "required": ["content_id"],
            "additionalProperties": false
        }
    })
}

fn query_tool() -> Value {
    json!({
        "name": "harmion_query",
        "title": "Query Harmion content",
        "description": QUERY_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "condition": {"type": "object", "description": CONDITION_DESCRIPTION},
                "limit": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Page size (default 10)."},
                "cursor": {"type": "string", "description": "Opaque 64-hex cursor from a previous result's `next`; fetches the next page."}
            },
            "additionalProperties": false
        }
    })
}

fn create_tool() -> Value {
    json!({
        "name": "harmion_create",
        "title": "Create Harmion content",
        "description": CREATE_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "content_id": {"type": "string", "description": "Optional Content ID (64 lowercase hex characters); generated when omitted."},
                "request_id": {"type": "string", "description": "Optional idempotency request id (64 lowercase hex characters); generated when omitted."},
                "kinds": {
                    "type": "array",
                    "description": "Kind memberships. Passed to the node unchanged and never augmented with \"agent\". The default write grant requires \"agent\" in kinds; content outside the granted kinds fails with 403 forbidden.",
                    "items": {"type": "string", "minLength": 1},
                    "minItems": 1,
                    "uniqueItems": true
                },
                "body": {"type": "string", "description": "Content body; omitted means no body change is sent."},
                "attributes": {
                    "type": "array",
                    "description": "Attribute values to set. Each item sets namespace/key to value.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "namespace": {"type": "string", "minLength": 1},
                            "key": {"type": "string", "minLength": 1},
                            "value": {}
                        },
                        "required": ["namespace", "key", "value"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["kinds"],
            "additionalProperties": false
        }
    })
}

fn edit_tool() -> Value {
    json!({
        "name": "harmion_edit",
        "title": "Edit Harmion content",
        "description": EDIT_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "content_id": {"type": "string", "description": "Content ID (64 lowercase hex characters)."},
                "edit_token": {"type": "string", "description": "Edit token from harmion_get (lowercase hex). Required to prevent lost updates."},
                "request_id": {"type": "string", "description": "Optional idempotency request id (64 lowercase hex characters); generated when omitted."},
                "body": {"type": "string", "description": "New body; omit to leave the body unchanged."},
                "attributes": {
                    "type": "array",
                    "description": "Attribute changes: set with value, or unset with absent:true. Omit to leave attributes unchanged.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "namespace": {"type": "string", "minLength": 1},
                            "key": {"type": "string", "minLength": 1},
                            "value": {},
                            "absent": {"const": true}
                        },
                        "required": ["namespace", "key"],
                        "oneOf": [
                            {"required": ["value"]},
                            {"required": ["absent"]}
                        ],
                        "additionalProperties": false
                    }
                },
                "kinds": {
                    "type": "object",
                    "description": "Kind membership changes. Omit to leave kinds unchanged.",
                    "properties": {
                        "add": {"type": "array", "items": {"type": "string", "minLength": 1}},
                        "remove": {"type": "array", "items": {"type": "string", "minLength": 1}}
                    },
                    "additionalProperties": false
                }
            },
            "required": ["content_id", "edit_token"],
            "additionalProperties": false
        }
    })
}

fn delete_tool() -> Value {
    json!({
        "name": "harmion_delete",
        "title": "Delete Harmion content",
        "description": DELETE_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "content_id": {"type": "string", "description": "Content ID (64 lowercase hex characters)."},
                "edit_token": {"type": "string", "description": "Edit token from harmion_get (lowercase hex)."},
                "request_id": {"type": "string", "description": "Optional idempotency request id (64 lowercase hex characters); generated when omitted."}
            },
            "required": ["content_id", "edit_token"],
            "additionalProperties": false
        }
    })
}

fn is_write_tool(name: &str) -> bool {
    matches!(name, "harmion_create" | "harmion_edit" | "harmion_delete")
}

/// Execute one standard tool. Unknown names are a tool error here; the service
/// dispatcher normally filters them as a JSON-RPC protocol error first.
pub async fn call(
    name: &str,
    arguments: &Value,
    read_only: bool,
    api: &dyn HarmionDataApi,
) -> ToolResult {
    let Some(args) = arguments.as_object() else {
        return ToolResult::invalid_arguments("arguments must be a JSON object");
    };
    if read_only && is_write_tool(name) {
        return ToolResult::read_only(name);
    }
    match name {
        "harmion_search" => call_search(args, api).await,
        "harmion_get" => call_get(args, read_only, api).await,
        "harmion_query" => call_query(args, read_only, api).await,
        "harmion_create" => call_create(args, api).await,
        "harmion_edit" => call_edit(args, api).await,
        "harmion_delete" => call_delete(args, api).await,
        other => ToolResult::error("unknown_tool", format!("unknown tool: {other}"), None),
    }
}

async fn call_search(args: &Map<String, Value>, api: &dyn HarmionDataApi) -> ToolResult {
    if let Err(result) =
        ensure_known_args(args, &["text", "fields", "condition", "limit", "cursor"])
    {
        return result;
    }
    let limit = try_tool!(parse_limit(args, MAX_SEARCH_PAGE_ITEMS, "limit"));
    if let Some(cursor) = try_tool!(optional_str(args, "cursor")) {
        let cursor = try_tool!(parse_hex32(cursor, "cursor"));
        return match api.search_next(SearchCursor(cursor), limit).await {
            Ok(page) => ToolResult::json(page_json(&page)),
            Err(error) => map_client_error_in(ErrorContext::Read, &error),
        };
    }
    let text = try_tool!(required_str(args, "text"));
    let condition = try_tool!(parse_condition_arg(args));
    let fields = try_tool!(parse_search_fields_arg(args));
    match api.search(text.to_owned(), fields, condition, limit).await {
        Ok(page) => ToolResult::json(page_json(&page)),
        Err(error) => map_client_error_in(ErrorContext::Read, &error),
    }
}

async fn call_get(
    args: &Map<String, Value>,
    read_only: bool,
    api: &dyn HarmionDataApi,
) -> ToolResult {
    if let Err(result) = ensure_known_args(args, &["content_id", "include_edit_token"]) {
        return result;
    }
    let content_id = try_tool!(required_str(args, "content_id"));
    let content_id = ContentId(try_tool!(parse_hex32(content_id, "content_id")));
    let include_edit_token = match args.get("include_edit_token") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => {
            return ToolResult::invalid_arguments("`include_edit_token` must be a boolean");
        }
    };
    if read_only && include_edit_token == Some(true) {
        return ToolResult::error(
            "read_only",
            "edit tokens are unavailable because this MCP connection is read-only",
            None,
        );
    }
    let display_only = read_only || include_edit_token == Some(false);
    match api.get(content_id, display_only).await {
        Ok(value) => ToolResult::json(value),
        Err(error) => map_client_error_in(ErrorContext::Read, &error),
    }
}

async fn call_query(
    args: &Map<String, Value>,
    read_only: bool,
    api: &dyn HarmionDataApi,
) -> ToolResult {
    if let Err(result) = ensure_known_args(args, &["condition", "limit", "cursor"]) {
        return result;
    }
    let limit = try_tool!(parse_limit(args, MAX_QUERY_PAGE_ITEMS, "limit"));
    let page = if let Some(cursor) = try_tool!(optional_str(args, "cursor")) {
        let cursor = try_tool!(parse_hex32(cursor, "cursor"));
        api.query_next(QueryCursor(cursor), limit, read_only).await
    } else {
        let condition = try_tool!(parse_condition_arg(args));
        api.query(condition, limit, read_only).await
    };
    match page {
        Ok(page) => ToolResult::json(query_page_json(page)),
        Err(error) => map_client_error_in(ErrorContext::Read, &error),
    }
}

async fn call_create(args: &Map<String, Value>, api: &dyn HarmionDataApi) -> ToolResult {
    if let Err(result) = ensure_known_args(
        args,
        &["content_id", "request_id", "kinds", "body", "attributes"],
    ) {
        return result;
    }
    let content_id = match try_tool!(optional_str(args, "content_id")) {
        Some(text) => ContentId(try_tool!(parse_hex32(text, "content_id"))),
        None => ContentId(try_tool!(random_id().map_err(|error| {
            ToolResult::internal(format!("cannot generate content_id: {error}"))
        }))),
    };
    let request_id = try_tool!(parse_request_id(args));
    let fields = try_tool!(build_create_fields(args));
    let request = SaveRequest {
        request_id,
        content_id,
        command: Command::Create { fields },
    };
    match api.save(request).await {
        Ok(value) => ToolResult::json(value),
        Err(error) => map_client_error_in(ErrorContext::Write, &error),
    }
}

async fn call_edit(args: &Map<String, Value>, api: &dyn HarmionDataApi) -> ToolResult {
    if let Err(result) = ensure_known_args(
        args,
        &[
            "content_id",
            "edit_token",
            "request_id",
            "body",
            "attributes",
            "kinds",
        ],
    ) {
        return result;
    }
    let content_id = try_tool!(required_str(args, "content_id"));
    let content_id = ContentId(try_tool!(parse_hex32(content_id, "content_id")));
    let token = try_tool!(parse_edit_token(args));
    let request_id = try_tool!(parse_request_id(args));
    let fields = try_tool!(build_edit_fields(args));
    let request = SaveRequest {
        request_id,
        content_id,
        command: Command::Edit { token, fields },
    };
    match api.save(request).await {
        Ok(value) => ToolResult::json(value),
        Err(error) => map_client_error_in(ErrorContext::Write, &error),
    }
}

async fn call_delete(args: &Map<String, Value>, api: &dyn HarmionDataApi) -> ToolResult {
    if let Err(result) = ensure_known_args(args, &["content_id", "edit_token", "request_id"]) {
        return result;
    }
    let content_id = try_tool!(required_str(args, "content_id"));
    let content_id = ContentId(try_tool!(parse_hex32(content_id, "content_id")));
    let token = try_tool!(parse_edit_token(args));
    let request_id = try_tool!(parse_request_id(args));
    let request = SaveRequest {
        request_id,
        content_id,
        command: Command::Delete { token },
    };
    match api.save(request).await {
        Ok(value) => ToolResult::json(value),
        Err(error) => map_client_error_in(ErrorContext::Write, &error),
    }
}

fn query_page_json(page: QueryPage) -> Value {
    let QueryPage { items, next } = page;
    json!({
        "items": items,
        "next": next.map(|cursor| hex(&cursor.0)),
    })
}

fn ensure_known_args(args: &Map<String, Value>, allowed: &[&str]) -> Result<(), ToolResult> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolResult::invalid_arguments(format!(
                "unknown argument `{key}`"
            )));
        }
    }
    Ok(())
}

fn required_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, ToolResult> {
    match args.get(key) {
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(ToolResult::invalid_arguments(format!(
            "`{key}` must be a string"
        ))),
        None => Err(ToolResult::invalid_arguments(format!(
            "missing required argument `{key}`"
        ))),
    }
}

fn optional_str<'a>(
    args: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, ToolResult> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(ToolResult::invalid_arguments(format!(
            "`{key}` must be a string"
        ))),
    }
}

fn parse_hex32(text: &str, field: &str) -> Result<[u8; 32], ToolResult> {
    unhex::<32>(text).map_err(|_| {
        ToolResult::invalid_arguments(format!(
            "`{field}` must be 64 lowercase hexadecimal characters"
        ))
    })
}

fn parse_request_id(args: &Map<String, Value>) -> Result<RequestId, ToolResult> {
    match optional_str(args, "request_id") {
        Ok(Some(text)) => parse_hex32(text, "request_id").map(RequestId),
        Ok(None) => random_id()
            .map(RequestId)
            .map_err(|error| ToolResult::internal(format!("cannot generate request_id: {error}"))),
        Err(result) => Err(result),
    }
}

fn parse_edit_token(args: &Map<String, Value>) -> Result<EditToken, ToolResult> {
    let text = required_str(args, "edit_token")?;
    let bytes = unhex_bytes(text, MAX_EDIT_TOKEN_BYTES).map_err(|_| {
        ToolResult::invalid_arguments(
            "`edit_token` must be an even-length lowercase hexadecimal string",
        )
    })?;
    if bytes.is_empty() {
        return Err(ToolResult::invalid_arguments(
            "`edit_token` must not be empty",
        ));
    }
    Ok(EditToken(bytes))
}

fn parse_limit(args: &Map<String, Value>, maximum: u32, field: &str) -> Result<u32, ToolResult> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(DEFAULT_PAGE_LIMIT),
        Some(Value::Number(number)) => {
            let invalid = || {
                ToolResult::invalid_arguments(format!(
                    "`{field}` must be an integer between 1 and {maximum}"
                ))
            };
            let value = number.as_u64().ok_or_else(invalid)?;
            if !(1..=u64::from(maximum)).contains(&value) {
                return Err(invalid());
            }
            Ok(value as u32)
        }
        Some(_) => Err(ToolResult::invalid_arguments(format!(
            "`{field}` must be an integer between 1 and {maximum}"
        ))),
    }
}

fn parse_condition_arg(args: &Map<String, Value>) -> Result<Condition, ToolResult> {
    match args.get("condition") {
        None | Some(Value::Null) => Ok(Condition::And(Vec::new())),
        Some(value) => parse_condition(value).map_err(ToolResult::invalid_arguments),
    }
}

fn parse_condition(value: &Value) -> Result<Condition, String> {
    let spec: ConditionSpec =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    convert_condition(&spec)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ConditionSpec {
    And {
        conditions: Vec<ConditionSpec>,
    },
    Or {
        conditions: Vec<ConditionSpec>,
    },
    Not {
        condition: Box<ConditionSpec>,
    },
    Kind {
        kind: String,
    },
    LastEditedAt {
        operator: OperatorSpec,
        utc_micros: i64,
    },
    Attribute {
        namespace: String,
        key: String,
        predicate: PredicateSpec,
    },
    Conflicted,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OperatorSpec {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl From<OperatorSpec> for OrderOperator {
    fn from(value: OperatorSpec) -> Self {
        match value {
            OperatorSpec::Less => Self::Less,
            OperatorSpec::LessOrEqual => Self::LessOrEqual,
            OperatorSpec::Greater => Self::Greater,
            OperatorSpec::GreaterOrEqual => Self::GreaterOrEqual,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum PredicateSpec {
    Exists,
    Eq {
        value: Value,
    },
    Compare {
        operator: OperatorSpec,
        value: Value,
    },
    Contains {
        value: Value,
    },
    ContainsAny {
        values: Vec<Value>,
    },
    ContainsAll {
        values: Vec<Value>,
    },
}

fn convert_condition(spec: &ConditionSpec) -> Result<Condition, String> {
    Ok(match spec {
        ConditionSpec::And { conditions } => Condition::And(
            conditions
                .iter()
                .map(convert_condition)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ConditionSpec::Or { conditions } => Condition::Or(
            conditions
                .iter()
                .map(convert_condition)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ConditionSpec::Not { condition } => Condition::Not(Box::new(convert_condition(condition)?)),
        ConditionSpec::Kind { kind } => Condition::Kind(kind.clone()),
        ConditionSpec::LastEditedAt {
            operator,
            utc_micros,
        } => Condition::LastEditedAt {
            operator: (*operator).into(),
            utc_micros: *utc_micros,
        },
        ConditionSpec::Conflicted => Condition::Conflicted,
        ConditionSpec::Attribute {
            namespace,
            key,
            predicate,
        } => Condition::Attribute {
            key: AttributeKey {
                namespace: namespace.clone(),
                key: key.clone(),
            },
            predicate: convert_predicate(predicate)?,
        },
    })
}

fn convert_predicate(predicate: &PredicateSpec) -> Result<AttributePredicate, String> {
    Ok(match predicate {
        PredicateSpec::Exists => AttributePredicate::Exists,
        PredicateSpec::Eq { value } => AttributePredicate::Eq(attribute_value(value)?),
        PredicateSpec::Contains { value } => AttributePredicate::Contains(attribute_value(value)?),
        PredicateSpec::ContainsAny { values } => AttributePredicate::ContainsAny(
            values
                .iter()
                .map(attribute_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        PredicateSpec::ContainsAll { values } => AttributePredicate::ContainsAll(
            values
                .iter()
                .map(attribute_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        PredicateSpec::Compare { operator, value } => AttributePredicate::Compare {
            operator: (*operator).into(),
            value: ordered_value(value)?,
        },
    })
}

fn attribute_value(value: &Value) -> Result<AttributeValue, String> {
    Ok(match value {
        Value::Null => AttributeValue::Null,
        Value::Bool(flag) => AttributeValue::Bool(*flag),
        Value::Number(number) => AttributeValue::Number(
            number
                .to_string()
                .parse::<Number>()
                .map_err(|_| "invalid decimal number".to_owned())?,
        ),
        Value::String(text) => AttributeValue::String(text.clone()),
        Value::Array(items) => AttributeValue::Array(
            items
                .iter()
                .map(attribute_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(entries) => AttributeValue::Object(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), attribute_value(value)?)))
                .collect::<Result<BTreeMap<_, _>, String>>()?,
        ),
    })
}

fn ordered_value(value: &Value) -> Result<OrderedValue, String> {
    match value {
        Value::String(text) => Ok(OrderedValue::String(text.clone())),
        Value::Number(number) => Ok(OrderedValue::Number(
            number
                .to_string()
                .parse::<Number>()
                .map_err(|_| "invalid decimal number".to_owned())?,
        )),
        _ => Err("compare value must be a string or a number".to_owned()),
    }
}

fn parse_search_fields_arg(
    args: &Map<String, Value>,
) -> Result<Option<Vec<SearchField>>, ToolResult> {
    match args.get("fields") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Ok(None);
            }
            let mut fields = Vec::with_capacity(items.len());
            for item in items {
                fields.push(parse_search_field(item).map_err(ToolResult::invalid_arguments)?);
            }
            Ok(Some(fields))
        }
        Some(_) => Err(ToolResult::invalid_arguments(
            "`fields` must be an array of search fields",
        )),
    }
}

fn parse_search_field(value: &Value) -> Result<SearchField, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "each search field must be an object".to_owned())?;
    match object.get("type").and_then(Value::as_str) {
        Some("body") => {
            if object.len() != 1 {
                return Err("body search field has unexpected keys".to_owned());
            }
            Ok(SearchField::Body)
        }
        Some("attribute") => {
            if object.len() != 3 {
                return Err(
                    "attribute search field requires only type, namespace and key".to_owned(),
                );
            }
            let namespace = object
                .get("namespace")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "attribute search field is missing namespace".to_owned())?;
            let key = object
                .get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "attribute search field is missing key".to_owned())?;
            Ok(SearchField::Attribute {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
            })
        }
        _ => Err("search field type must be \"body\" or \"attribute\"".to_owned()),
    }
}

fn build_create_fields(
    args: &Map<String, Value>,
) -> Result<BTreeMap<Field, DomainValue>, ToolResult> {
    let kinds = parse_create_kinds(args)?;
    let mut fields = BTreeMap::new();
    for kind in kinds {
        fields.insert(Field::Kind(kind), DomainValue::Kind(true));
    }
    if let Some(body) = optional_str(args, "body")? {
        fields.insert(Field::Body, DomainValue::Body(body.to_owned()));
    }
    for (key, value) in parse_attributes_arg(args, false)? {
        let value = match value {
            Some(value) => DomainValue::Attribute(value),
            None => DomainValue::Absent,
        };
        fields.insert(
            Field::Attribute {
                namespace: key.namespace,
                key: key.key,
            },
            value,
        );
    }
    Ok(fields)
}

fn build_edit_fields(
    args: &Map<String, Value>,
) -> Result<BTreeMap<Field, DomainValue>, ToolResult> {
    let mut fields = BTreeMap::new();
    if let Some(body) = optional_str(args, "body")? {
        fields.insert(Field::Body, DomainValue::Body(body.to_owned()));
    }
    for (key, value) in parse_attributes_arg(args, true)? {
        let value = match value {
            Some(value) => DomainValue::Attribute(value),
            None => DomainValue::Absent,
        };
        fields.insert(
            Field::Attribute {
                namespace: key.namespace,
                key: key.key,
            },
            value,
        );
    }
    if let Some(kinds_value) = args.get("kinds")
        && !kinds_value.is_null()
    {
        let object = kinds_value.as_object().ok_or_else(|| {
            ToolResult::invalid_arguments(
                "`kinds` must be an object with `add` and/or `remove` arrays",
            )
        })?;
        ensure_known_args(object, &["add", "remove"])?;
        let add = parse_kind_list(object.get("add"), "kinds.add")?;
        let remove = parse_kind_list(object.get("remove"), "kinds.remove")?;
        if add.is_empty() && remove.is_empty() {
            return Err(ToolResult::invalid_arguments(
                "`kinds` must add or remove at least one kind",
            ));
        }
        for kind in &add {
            if remove.contains(kind) {
                return Err(ToolResult::invalid_arguments(format!(
                    "kind `{kind}` cannot be both added and removed"
                )));
            }
        }
        for kind in add {
            fields.insert(Field::Kind(kind), DomainValue::Kind(true));
        }
        for kind in remove {
            fields.insert(Field::Kind(kind), DomainValue::Kind(false));
        }
    }
    if fields.is_empty() {
        return Err(ToolResult::invalid_arguments(
            "no changes specified; provide `body`, `attributes` or `kinds`",
        ));
    }
    Ok(fields)
}

fn parse_create_kinds(args: &Map<String, Value>) -> Result<Vec<String>, ToolResult> {
    let value = args.get("kinds").ok_or_else(|| {
        ToolResult::invalid_arguments(
            "missing required argument `kinds` (include \"agent\" for the default write grant)",
        )
    })?;
    let kinds = parse_kind_list(Some(value), "kinds")?;
    if kinds.is_empty() {
        return Err(ToolResult::invalid_arguments(
            "`kinds` must contain at least one kind (the default write grant requires \"agent\")",
        ));
    }
    Ok(kinds)
}

fn parse_kind_list(value: Option<&Value>, field: &str) -> Result<Vec<String>, ToolResult> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        ToolResult::invalid_arguments(format!("`{field}` must be an array of strings"))
    })?;
    let mut kinds = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let kind = item.as_str().ok_or_else(|| {
            ToolResult::invalid_arguments(format!("`{field}` must contain strings"))
        })?;
        if kind.is_empty() {
            return Err(ToolResult::invalid_arguments(format!(
                "`{field}` kind names must not be empty"
            )));
        }
        if !seen.insert(kind.to_owned()) {
            return Err(ToolResult::invalid_arguments(format!(
                "duplicate kind `{kind}` in `{field}`"
            )));
        }
        kinds.push(kind.to_owned());
    }
    Ok(kinds)
}

fn parse_attributes_arg(
    args: &Map<String, Value>,
    allow_absent: bool,
) -> Result<Vec<(AttributeKey, Option<AttributeValue>)>, ToolResult> {
    let Some(value) = args.get("attributes") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        ToolResult::invalid_arguments("`attributes` must be an array of attribute entries")
    })?;
    let mut seen = BTreeSet::new();
    let mut attributes = Vec::with_capacity(items.len());
    for item in items {
        let object = item.as_object().ok_or_else(|| {
            ToolResult::invalid_arguments("each attribute entry must be an object")
        })?;
        ensure_known_args(object, &["namespace", "key", "value", "absent"])?;
        let namespace = required_str(object, "namespace")?;
        if namespace.is_empty() {
            return Err(ToolResult::invalid_arguments(
                "`namespace` must not be empty",
            ));
        }
        let key = required_str(object, "key")?;
        if key.is_empty() {
            return Err(ToolResult::invalid_arguments("`key` must not be empty"));
        }
        let absent = match object.get("absent") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(true)) => true,
            Some(_) => {
                return Err(ToolResult::invalid_arguments(
                    "`absent` must be true when present",
                ));
            }
        };
        if absent && object.contains_key("value") {
            return Err(ToolResult::invalid_arguments(
                "attribute entry cannot have both `value` and `absent`",
            ));
        }
        let parsed = if absent {
            if !allow_absent {
                return Err(ToolResult::invalid_arguments(
                    "`absent` is only valid for harmion_edit",
                ));
            }
            None
        } else {
            let raw = object.get("value").ok_or_else(|| {
                ToolResult::invalid_arguments("attribute entry requires `value` or `absent: true`")
            })?;
            Some(attribute_value(raw).map_err(ToolResult::invalid_arguments)?)
        };
        if !seen.insert((namespace.to_owned(), key.to_owned())) {
            return Err(ToolResult::invalid_arguments(format!(
                "duplicate attribute {namespace}.{key}"
            )));
        }
        attributes.push((
            AttributeKey {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
            },
            parsed,
        ));
    }
    Ok(attributes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{DataCall, MockDataApi, hex32};
    use crate::tools::standard;
    use harmion_client::protocol::search::{SearchCoverage, SearchSemanticState, SearchSource};
    use serde_json::json;

    fn tool_names(read_only: bool) -> Vec<String> {
        list_tools(read_only)
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn error_payload(result: &ToolResult) -> Value {
        assert!(result.is_error, "expected a tool error: {result:?}");
        let text = result.content[0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn read_only_hides_write_tools_and_lists_schemas() {
        assert_eq!(
            tool_names(true),
            vec!["harmion_search", "harmion_get", "harmion_query"]
        );
        assert_eq!(
            tool_names(false),
            crate::naming::STANDARD_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        );
        for tool in list_tools(false) {
            assert!(tool.get("outputSchema").is_none());
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        let create = create_tool();
        let description = create["description"].as_str().unwrap();
        assert!(description.contains("wiki.title"), "{description}");
        assert!(description.contains("wiki.type"), "{description}");
        assert!(description.contains("wiki.schema"), "{description}");
        assert!(description.contains("agent"), "{description}");
        assert_eq!(create["inputSchema"]["required"], json!(["kinds"]));
        let kinds_description = create["inputSchema"]["properties"]["kinds"]["description"]
            .as_str()
            .unwrap();
        assert!(kinds_description.contains("agent"));
        assert!(kinds_description.contains("unchanged"));
    }

    #[tokio::test]
    async fn read_only_rejects_write_tools_without_calling_the_node() {
        let api = MockDataApi::new();
        let content_id = hex32(2);
        let edit_token = "ab".repeat(32);
        let create_args = json!({"kinds": ["agent"]});
        let edit_args = json!({
            "content_id": content_id,
            "edit_token": edit_token,
            "body": "changed"
        });
        let delete_args = json!({
            "content_id": content_id,
            "edit_token": edit_token
        });
        for (name, arguments) in [
            ("harmion_create", create_args),
            ("harmion_edit", edit_args),
            ("harmion_delete", delete_args),
        ] {
            let result = standard::call(name, &arguments, true, &api).await;
            let payload = error_payload(&result);
            assert_eq!(payload["code"], "read_only", "{name}");
            assert!(
                payload["message"].as_str().unwrap().contains("read-only"),
                "{name}"
            );
        }
        assert!(api.calls().is_empty());
    }

    #[tokio::test]
    async fn get_uses_read_only_or_token_minting_read() {
        let api = MockDataApi::new();
        let content_id = hex32(3);

        let result = standard::call(
            "harmion_get",
            &json!({"content_id": content_id, "include_edit_token": true}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error);
        assert_eq!(
            result.structured_content.as_ref().unwrap()["view"],
            "writable"
        );
        assert_eq!(
            api.calls(),
            vec![DataCall::Get {
                content_id: [3; 32],
                read_only: false
            }]
        );

        let result = standard::call(
            "harmion_get",
            &json!({"content_id": content_id}),
            true,
            &api,
        )
        .await;
        assert!(!result.is_error);
        assert_eq!(
            result.structured_content.as_ref().unwrap()["view"],
            "read_only"
        );
        assert_eq!(
            api.calls().last(),
            Some(&DataCall::Get {
                content_id: [3; 32],
                read_only: true
            })
        );

        let result = standard::call(
            "harmion_get",
            &json!({"content_id": content_id, "include_edit_token": false}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error);
        assert_eq!(
            api.calls().last(),
            Some(&DataCall::Get {
                content_id: [3; 32],
                read_only: true
            })
        );

        let result = standard::call(
            "harmion_get",
            &json!({"content_id": content_id, "include_edit_token": true}),
            true,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "read_only");
        assert_eq!(api.calls().len(), 3);
    }

    #[tokio::test]
    async fn create_passes_kinds_request_id_and_fields_through() {
        let api = MockDataApi::new();
        let result = standard::call(
            "harmion_create",
            &json!({
                "content_id": hex32(4),
                "request_id": hex32(5),
                "kinds": ["wiki", "agent"],
                "body": "hello",
                "attributes": [
                    {"namespace": "wiki", "key": "title", "value": "Page"},
                    {"namespace": "wiki", "key": "type", "value": "page"},
                    {"namespace": "wiki", "key": "schema", "value": 1}
                ]
            }),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(result.structured_content.as_ref().unwrap()["saved"], true);

        let calls = api.calls();
        assert_eq!(calls.len(), 1);
        let DataCall::Save { request } = &calls[0] else {
            panic!("expected one save call");
        };
        assert_eq!(request.request_id.0, [5; 32]);
        assert_eq!(request.content_id.0, [4; 32]);
        let Command::Create { fields } = &request.command else {
            panic!("expected Create");
        };
        assert_eq!(
            fields.get(&Field::Kind("wiki".to_owned())),
            Some(&DomainValue::Kind(true))
        );
        assert_eq!(
            fields.get(&Field::Kind("agent".to_owned())),
            Some(&DomainValue::Kind(true))
        );
        assert_eq!(
            fields.get(&Field::Body),
            Some(&DomainValue::Body("hello".to_owned()))
        );
        assert_eq!(
            fields.get(&Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "title".to_owned()
            }),
            Some(&DomainValue::Attribute(AttributeValue::String(
                "Page".to_owned()
            )))
        );
        assert_eq!(
            fields.get(&Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "schema".to_owned()
            }),
            Some(&DomainValue::Attribute(AttributeValue::Number(
                "1".parse().unwrap()
            )))
        );
    }

    #[tokio::test]
    async fn create_never_adds_agent_implicitly() {
        let api = MockDataApi::new();
        let result = standard::call(
            "harmion_create",
            &json!({"kinds": ["wiki"], "request_id": hex32(6)}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        let calls = api.calls();
        let DataCall::Save { request } = &calls[0] else {
            panic!("expected one save call");
        };
        let Command::Create { fields } = &request.command else {
            panic!("expected Create");
        };
        assert_eq!(
            fields.get(&Field::Kind("wiki".to_owned())),
            Some(&DomainValue::Kind(true))
        );
        assert!(!fields.contains_key(&Field::Kind("agent".to_owned())));
    }

    #[tokio::test]
    async fn create_validates_arguments_and_generates_request_id() {
        let api = MockDataApi::new();
        let result = standard::call("harmion_create", &json!({}), false, &api).await;
        let payload = error_payload(&result);
        assert_eq!(payload["code"], "invalid_arguments");
        assert!(payload["message"].as_str().unwrap().contains("kinds"));

        let result = standard::call(
            "harmion_create",
            &json!({"kinds": ["agent"], "attributes": [{"namespace": "a", "key": "b", "absent": true}]}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");

        let result = standard::call(
            "harmion_create",
            &json!({"kinds": ["agent"], "body": "x"}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error);
        let calls = api.calls();
        let DataCall::Save { request } = &calls[0] else {
            panic!("expected save");
        };
        assert_ne!(request.request_id.0, [0; 32]);
        assert_ne!(request.content_id.0, [0; 32]);

        let result = standard::call(
            "harmion_create",
            &json!({"kinds": ["agent"], "request_id": "zz"}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");

        let result = standard::call(
            "harmion_create",
            &json!({"kinds": ["agent"], "extra": 1}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
        assert_eq!(api.calls().len(), 1);
    }

    #[tokio::test]
    async fn edit_requires_edit_token_and_passes_changes() {
        let api = MockDataApi::new();
        let content_id = hex32(7);
        let token_hex = "cd".repeat(40);

        let result = standard::call(
            "harmion_edit",
            &json!({"content_id": content_id, "body": "x"}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
        assert!(api.calls().is_empty());

        let result = standard::call(
            "harmion_edit",
            &json!({"content_id": content_id, "edit_token": token_hex}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
        assert!(api.calls().is_empty());

        let result = standard::call(
            "harmion_edit",
            &json!({
                "content_id": content_id,
                "edit_token": token_hex,
                "request_id": hex32(8),
                "body": "new body",
                "attributes": [
                    {"namespace": "wiki", "key": "title", "value": "New"},
                    {"namespace": "wiki", "key": "old", "absent": true}
                ],
                "kinds": {"add": ["agent"], "remove": ["draft"]}
            }),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        let calls = api.calls();
        assert_eq!(calls.len(), 1);
        let DataCall::Save { request } = &calls[0] else {
            panic!("expected save");
        };
        assert_eq!(request.request_id.0, [8; 32]);
        assert_eq!(request.content_id.0, [7; 32]);
        let Command::Edit { token, fields } = &request.command else {
            panic!("expected Edit");
        };
        assert_eq!(token.0, vec![0xcd; 40]);
        assert_eq!(
            fields.get(&Field::Body),
            Some(&DomainValue::Body("new body".to_owned()))
        );
        assert_eq!(
            fields.get(&Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "title".to_owned()
            }),
            Some(&DomainValue::Attribute(AttributeValue::String(
                "New".to_owned()
            )))
        );
        assert_eq!(
            fields.get(&Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "old".to_owned()
            }),
            Some(&DomainValue::Absent)
        );
        assert_eq!(
            fields.get(&Field::Kind("agent".to_owned())),
            Some(&DomainValue::Kind(true))
        );
        assert_eq!(
            fields.get(&Field::Kind("draft".to_owned())),
            Some(&DomainValue::Kind(false))
        );

        let result = standard::call(
            "harmion_edit",
            &json!({
                "content_id": content_id,
                "edit_token": token_hex,
                "kinds": {"add": ["x"], "remove": ["x"]}
            }),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
        assert_eq!(api.calls().len(), 1);
    }

    #[tokio::test]
    async fn delete_uses_edit_token_and_request_id() {
        let api = MockDataApi::new();
        let result = standard::call(
            "harmion_delete",
            &json!({"content_id": hex32(9), "edit_token": "ef".repeat(32)}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        let calls = api.calls();
        let DataCall::Save { request } = &calls[0] else {
            panic!("expected save");
        };
        assert_eq!(request.content_id.0, [9; 32]);
        assert_ne!(request.request_id.0, [0; 32]);
        let Command::Delete { token } = &request.command else {
            panic!("expected Delete");
        };
        assert_eq!(token.0, vec![0xef; 32]);

        let result = standard::call(
            "harmion_delete",
            &json!({"content_id": hex32(9), "edit_token": ""}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
    }

    #[tokio::test]
    async fn search_parses_conditions_fields_and_cursors() {
        let api = MockDataApi::new();
        let result = standard::call(
            "harmion_search",
            &json!({
                "text": "alpha beta",
                "fields": [
                    {"type": "attribute", "namespace": "wiki", "key": "title"},
                    {"type": "body"}
                ],
                "condition": {
                    "type": "and",
                    "conditions": [
                        {"type": "kind", "kind": "wiki"},
                        {"type": "attribute", "namespace": "wiki", "key": "title",
                         "predicate": {"type": "eq", "value": "Page"}},
                        {"type": "attribute", "namespace": "wiki", "key": "tags",
                         "predicate": {"type": "contains_all", "values": ["a", "b"]}},
                        {"type": "last_edited_at", "operator": "greater_or_equal", "utc_micros": 10},
                        {"type": "not", "condition": {"type": "conflicted"}}
                    ]
                },
                "limit": 5
            }),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        assert!(result.structured_content.as_ref().unwrap()["items"].is_array());
        let calls = api.calls();
        let DataCall::Search {
            text,
            fields,
            condition,
            limit,
        } = &calls[0]
        else {
            panic!("expected search");
        };
        assert_eq!(text, "alpha beta");
        assert_eq!(*limit, 5);
        assert_eq!(
            fields.as_ref().unwrap(),
            &vec![
                SearchField::Attribute {
                    namespace: "wiki".to_owned(),
                    key: "title".to_owned()
                },
                SearchField::Body
            ]
        );
        let Condition::And(terms) = condition else {
            panic!("expected and");
        };
        assert_eq!(terms.len(), 5);
        assert_eq!(terms[0], Condition::Kind("wiki".to_owned()));
        assert_eq!(
            terms[1],
            Condition::Attribute {
                key: AttributeKey {
                    namespace: "wiki".to_owned(),
                    key: "title".to_owned()
                },
                predicate: AttributePredicate::Eq(AttributeValue::String("Page".to_owned()))
            }
        );
        assert_eq!(
            terms[2],
            Condition::Attribute {
                key: AttributeKey {
                    namespace: "wiki".to_owned(),
                    key: "tags".to_owned()
                },
                predicate: AttributePredicate::ContainsAll(vec![
                    AttributeValue::String("a".to_owned()),
                    AttributeValue::String("b".to_owned())
                ])
            }
        );
        assert_eq!(
            terms[3],
            Condition::LastEditedAt {
                operator: OrderOperator::GreaterOrEqual,
                utc_micros: 10
            }
        );
        assert_eq!(terms[4], Condition::Not(Box::new(Condition::Conflicted)));

        let cursor = hex32(10);
        let result = standard::call(
            "harmion_search",
            &json!({"cursor": cursor, "limit": 2}),
            false,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            api.calls().last(),
            Some(&DataCall::SearchNext {
                cursor: [10; 32],
                limit: 2
            })
        );

        let result = standard::call(
            "harmion_search",
            &json!({"text": "x", "limit": 33}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
        let result = standard::call(
            "harmion_search",
            &json!({"condition": {"type": "kind", "kind": "wiki", "extra": 1}}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
    }

    #[tokio::test]
    async fn query_uses_read_only_variant_and_maps_pages() {
        let api = MockDataApi::new();
        api.set_query_result(
            vec![json!({"content": {"id": hex32(11)}})],
            Some(QueryCursor([12; 32])),
        );
        let result = standard::call(
            "harmion_query",
            &json!({
                "condition": {"type": "conflicted"},
                "limit": 4
            }),
            true,
            &api,
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        let structured = result.structured_content.as_ref().unwrap();
        assert_eq!(structured["next"], hex32(12));
        assert_eq!(structured["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            api.calls()[0],
            DataCall::Query {
                condition: Condition::Conflicted,
                limit: 4,
                read_only: true
            }
        );

        let result = standard::call("harmion_query", &json!({}), false, &api).await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            api.calls().last(),
            Some(&DataCall::Query {
                condition: Condition::And(Vec::new()),
                limit: DEFAULT_PAGE_LIMIT,
                read_only: false
            })
        );

        let cursor = hex32(13);
        let result = standard::call("harmion_query", &json!({"cursor": cursor}), true, &api).await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            api.calls().last(),
            Some(&DataCall::QueryNext {
                cursor: [13; 32],
                limit: DEFAULT_PAGE_LIMIT,
                read_only: true
            })
        );

        let result = standard::call(
            "harmion_query",
            &json!({"condition": {"type": "attribute", "namespace": "a", "key": "b",
                "predicate": {"type": "compare", "operator": "less", "value": true}}}),
            false,
            &api,
        )
        .await;
        assert_eq!(error_payload(&result)["code"], "invalid_arguments");
    }

    #[test]
    fn search_info_constants_match_the_protocol() {
        // Guards against the page JSON shape drifting from the protocol codec.
        let page = harmion_client::protocol::search::SearchPage {
            items: Vec::new(),
            next: None,
            source: SearchSource::Node,
            coverage: SearchCoverage::All,
            semantic: SearchSemanticState::Unavailable,
        };
        let value = page_json(&page);
        assert_eq!(value["items"], json!([]));
        assert_eq!(value["next"], Value::Null);
        assert_eq!(value["source"], "node");
    }
}
