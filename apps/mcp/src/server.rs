//! MCP Streamable HTTP server (single `/mcp` endpoint).
//!
//! The transport is deliberately thin: JSON-RPC framing, bearer/Origin
//! authentication, bounded POST bodies, session lifecycle and SSE delivery of
//! `notifications/tools/list_changed`. Tool dispatch stays in [`McpService`].

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use harmion_client::protocol::hex;
use harmion_client::random_id;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{Instant, interval_at};

use crate::catalog::Catalog;
use crate::service::{McpService, ToolCallOutcome};

/// Maximum accepted `POST /mcp` body size (4 MiB).
pub const MAX_POST_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of live sessions kept in memory.
pub const MAX_SESSIONS: usize = 64;
/// Idle sessions older than this are discarded on the next initialize.
pub const SESSION_IDLE_TTL: Duration = Duration::from_secs(30 * 60);
/// Interval of SSE keep-alive comments.
pub const SSE_KEEPALIVE: Duration = Duration::from_secs(15);
/// Environment variable consulted when `--token` is omitted.
pub const TOKEN_ENV: &str = "HARMION_MCP_TOKEN";
/// How long shutdown waits for an in-progress OAuth refresh (send through
/// save) before giving up.
const SHUTDOWN_REFRESH_WAIT: Duration = Duration::from_secs(10);

const SESSION_HEADER: &str = "mcp-session-id";
const SSE_CHANNEL_CAPACITY: usize = 64;
/// Protocol revisions this server can negotiate, newest first.
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

type Body = UnsyncBoxBody<Bytes, Infallible>;

/// Validate the bind address against the authentication mode (fail-closed).
///
/// An unauthenticated listener is only allowed on loopback addresses.
pub fn validate_bind_security(addr: SocketAddr, allow_unauthenticated: bool) -> Result<(), String> {
    if allow_unauthenticated && !addr.ip().is_loopback() {
        return Err(format!(
            "refusing to bind an unauthenticated MCP server to non-loopback address {addr}; \
             use a loopback --bind address or provide a bearer token (--token / {TOKEN_ENV})"
        ));
    }
    Ok(())
}

/// Resolve the bearer token with the documented precedence: explicit flag,
/// then `HARMION_MCP_TOKEN`, then `None` (caller generates one).
pub fn resolve_token(explicit: Option<String>) -> Result<Option<String>, String> {
    if let Some(token) = explicit {
        if token.is_empty() {
            return Err("--token must not be empty".to_owned());
        }
        return Ok(Some(token));
    }
    match std::env::var(TOKEN_ENV) {
        Ok(token) if !token.is_empty() => Ok(Some(token)),
        Ok(_) => Ok(None),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{TOKEN_ENV} is not valid Unicode")),
    }
}

/// Generate a fresh 32-byte (64 lowercase hex) bearer token.
pub fn generate_token() -> Result<String, String> {
    random_id()
        .map(|bytes| hex(&bytes))
        .map_err(|error| format!("cannot generate bearer token: {error}"))
}

/// Whether an `Origin` header value is an allowed local browser origin.
pub fn is_allowed_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("http://") else {
        return false;
    };
    if rest.is_empty() || rest.contains(['/', '?', '#', '@', '\\']) {
        return false;
    }
    if let Some(bracketed) = rest.strip_prefix('[') {
        let Some(end) = bracketed.find(']') else {
            return false;
        };
        let host = &bracketed[..end];
        if host != "::1" {
            return false;
        }
        let after = &bracketed[end + 1..];
        if after.is_empty() {
            true
        } else {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            is_valid_port(port)
        }
    } else if let Some((host, port)) = rest.split_once(':') {
        is_valid_port(port) && matches!(host, "localhost" | "127.0.0.1")
    } else {
        matches!(rest, "localhost" | "127.0.0.1")
    }
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|value| value != 0)
}

#[derive(Clone)]
struct BearerToken {
    digest: [u8; 32],
}

impl BearerToken {
    fn new(token: &str) -> Self {
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        Self { digest }
    }

    fn matches(&self, presented: &str) -> bool {
        let digest: [u8; 32] = Sha256::digest(presented.as_bytes()).into();
        bool::from(self.digest.ct_eq(&digest))
    }
}

#[derive(Clone)]
enum AuthConfig {
    Bearer(BearerToken),
    Unauthenticated,
}

impl AuthConfig {
    fn bearer(token: &str) -> Self {
        Self::Bearer(BearerToken::new(token))
    }

    fn unauthenticated() -> Self {
        Self::Unauthenticated
    }

    fn authorize(&self, headers: &HeaderMap) -> bool {
        let Self::Bearer(expected) = self else {
            return true;
        };
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let Some(value) = values.next() else {
            return false;
        };
        if values.next().is_some() {
            return false;
        }
        let Ok(text) = value.to_str() else {
            return false;
        };
        let Some((scheme, token)) = text.split_once(' ') else {
            return false;
        };
        scheme.eq_ignore_ascii_case("bearer") && expected.matches(token)
    }
}

fn origin_allowed(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    let Some(value) = values.next() else {
        return true;
    };
    if values.next().is_some() {
        return false;
    }
    value.to_str().map(is_allowed_origin).unwrap_or(false)
}

/// Shared server state: catalog, tool dispatcher, authentication and sessions.
pub struct ServerContext {
    catalog: Arc<Catalog>,
    service: Arc<McpService>,
    auth: AuthConfig,
    sessions: SessionManager,
}

impl ServerContext {
    /// Authenticated endpoint (Bearer token required).
    pub fn with_token(catalog: Arc<Catalog>, service: Arc<McpService>, token: &str) -> Self {
        Self {
            catalog,
            service,
            auth: AuthConfig::bearer(token),
            sessions: SessionManager::new(MAX_SESSIONS),
        }
    }

    /// Explicitly unauthenticated endpoint; callers must also pass
    /// [`validate_bind_security`] for a loopback bind address.
    pub fn unauthenticated(catalog: Arc<Catalog>, service: Arc<McpService>) -> Self {
        Self {
            catalog,
            service,
            auth: AuthConfig::unauthenticated(),
            sessions: SessionManager::new(MAX_SESSIONS),
        }
    }

    async fn handle(self: Arc<Self>, request: Request<Incoming>) -> Response<Body> {
        if request.uri().path() != "/mcp" {
            return http_error(StatusCode::NOT_FOUND, "not found");
        }
        if !origin_allowed(request.headers()) {
            tracing::warn!(
                method = %request.method(),
                path = %request.uri().path(),
                reason = "origin not allowed",
                "mcp request rejected"
            );
            return http_error(StatusCode::FORBIDDEN, "origin not allowed");
        }
        if !self.auth.authorize(request.headers()) {
            tracing::warn!(
                method = %request.method(),
                path = %request.uri().path(),
                reason = "unauthorized",
                "mcp request rejected"
            );
            let mut response = http_error(StatusCode::UNAUTHORIZED, "unauthorized");
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            return response;
        }
        match *request.method() {
            Method::POST => self.handle_post(request).await,
            Method::GET => self.handle_get(request).await,
            Method::DELETE => self.handle_delete(request).await,
            _ => {
                let mut response = http_error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
                response
                    .headers_mut()
                    .insert(header::ALLOW, HeaderValue::from_static("GET, POST, DELETE"));
                response
            }
        }
    }

    async fn handle_post(self: &Arc<Self>, request: Request<Incoming>) -> Response<Body> {
        let (parts, incoming) = request.into_parts();
        if let Some(length) = content_length(&parts.headers)
            && length > MAX_POST_BODY_BYTES as u64
        {
            return http_error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
        }
        let body = match read_limited_body(incoming, MAX_POST_BODY_BYTES).await {
            Ok(body) => body,
            Err(BodyReadError::TooLarge) => {
                return http_error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
            }
            Err(BodyReadError::Read) => {
                return http_error(StatusCode::BAD_REQUEST, "cannot read request body");
            }
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => {
                return json_rpc_error(StatusCode::BAD_REQUEST, Value::Null, -32700, "Parse error");
            }
        };
        let message = match parse_message(value) {
            Ok(message) => message,
            Err(response) => return response,
        };

        if message.method == "initialize" {
            let Some(id) = message.id.clone() else {
                return invalid_request("initialize must be a request with an id");
            };
            let session = match self.create_session().await {
                Ok(session) => session,
                Err(_) => {
                    return http_error(StatusCode::INTERNAL_SERVER_ERROR, "cannot create session");
                }
            };
            let requested = message
                .params
                .get("protocolVersion")
                .and_then(Value::as_str);
            let protocol_version = requested
                .filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(version))
                .unwrap_or(LATEST_PROTOCOL_VERSION);
            let result = json!({
                "protocolVersion": protocol_version,
                "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": {
                    "name": "harmion-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            });
            let mut response = json_rpc_result(&id, result);
            response.headers_mut().insert(
                HeaderName::from_static(SESSION_HEADER),
                HeaderValue::from_str(&session.id).expect("session id is hex"),
            );
            return response;
        }

        let Some(session) = self.lookup_session(&parts.headers) else {
            return self.session_error(&parts.headers);
        };
        session.touch();

        match message.method.as_str() {
            "notifications/initialized" => accepted_empty(),
            "notifications/cancelled" => {
                if let Some(request_id) = message.params.get("requestId") {
                    let key = request_key(&session.id, request_id);
                    if let Err(error) = self.service.cancel_request(&key).await {
                        tracing::warn!(%error, "interpreter cancel failed");
                    }
                }
                accepted_empty()
            }
            "ping" => match message.id {
                Some(id) => json_rpc_result(&id, json!({})),
                None => invalid_request("ping must be a request with an id"),
            },
            "tools/list" => match message.id {
                Some(id) => {
                    let tools = self.service.list_tools();
                    json_rpc_result(&id, json!({ "tools": tools }))
                }
                None => invalid_request("tools/list must be a request with an id"),
            },
            "tools/call" => {
                let Some(id) = message.id else {
                    return invalid_request("tools/call must be a request with an id");
                };
                let Some(params) = message.params.as_object() else {
                    return json_rpc_error(StatusCode::OK, id, -32602, "Invalid params");
                };
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return json_rpc_error(
                        StatusCode::OK,
                        id,
                        -32602,
                        "Invalid params: missing tool name",
                    );
                };
                let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
                let key = request_key(&session.id, &id);
                let mut guard =
                    CallGuard::new(Arc::clone(&session), Arc::clone(&self.service), key.clone());
                let outcome = self.service.call_tool(name, &arguments, &key).await;
                guard.disarm();
                match outcome {
                    ToolCallOutcome::Result(result) => json_rpc_result(&id, result.to_mcp_json()),
                    ToolCallOutcome::ProtocolError(error) => {
                        json_response(StatusCode::OK, error.to_json_rpc(&id))
                    }
                }
            }
            other => {
                if let Some(id) = message.id {
                    json_rpc_error(
                        StatusCode::OK,
                        id,
                        -32601,
                        &format!("Method not found: {other}"),
                    )
                } else {
                    // Unknown notifications have no response body.
                    accepted_empty()
                }
            }
        }
    }

    async fn handle_get(self: &Arc<Self>, request: Request<Incoming>) -> Response<Body> {
        let (parts, _incoming) = request.into_parts();
        let Some(session) = self.lookup_session(&parts.headers) else {
            return self.session_error(&parts.headers);
        };
        session.touch();
        if !accepts_event_stream(&parts.headers) {
            return http_error(
                StatusCode::NOT_ACCEPTABLE,
                "GET /mcp requires Accept: text/event-stream",
            );
        }
        self.open_sse(session)
    }

    async fn handle_delete(self: &Arc<Self>, request: Request<Incoming>) -> Response<Body> {
        let (parts, _incoming) = request.into_parts();
        let Some(session_id) = session_header(&parts.headers) else {
            return self.session_error(&parts.headers);
        };
        let Some(session) = self.sessions.remove(&session_id) else {
            return self.session_error(&parts.headers);
        };
        let keys = session.close();
        for key in keys {
            let _ = self.service.cancel_request(&key).await;
        }
        let mut response = response_with_status(StatusCode::NO_CONTENT, full_body(Bytes::new()));
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
        response
    }

    fn lookup_session(&self, headers: &HeaderMap) -> Option<Arc<Session>> {
        let id = session_header(headers)?;
        self.sessions.get(&id)
    }

    fn session_error(&self, headers: &HeaderMap) -> Response<Body> {
        match session_header(headers) {
            None => http_error(StatusCode::BAD_REQUEST, "missing Mcp-Session-Id header"),
            Some(_) => http_error(StatusCode::NOT_FOUND, "unknown session"),
        }
    }

    async fn create_session(self: &Arc<Self>) -> Result<Arc<Session>, ()> {
        self.sessions.create(self.service.as_ref()).await
    }

    fn open_sse(self: &Arc<Self>, session: Arc<Session>) -> Response<Body> {
        let (tx, rx) = mpsc::channel::<String>(SSE_CHANNEL_CAPACITY);
        if let Some(old) = lock(&session.sse).take() {
            old.abort.abort();
        }
        let mut catalog = self.catalog.subscribe();
        let mut closed = session.closed.subscribe();
        let task_tx = tx.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = catalog.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let notification = serde_json::to_string(&json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/tools/list_changed",
                        }))
                        .unwrap_or_else(|_| "{}".to_owned());
                        if task_tx.send(notification).await.is_err() {
                            break;
                        }
                    }
                    changed = closed.changed() => {
                        if changed.is_err() || *closed.borrow() {
                            break;
                        }
                    }
                }
            }
        });
        let abort = task.abort_handle();
        *lock(&session.sse) = Some(SseHandle {
            tx,
            abort: abort.clone(),
        });

        let closed_for_stream = session.closed.subscribe();
        let state = SseStream {
            rx,
            closed: closed_for_stream,
            interval: interval_at(Instant::now() + SSE_KEEPALIVE, SSE_KEEPALIVE),
            first: true,
            abort: Some(abort),
        };
        let stream = stream::unfold(state, |mut state| async move {
            if state.first {
                state.first = false;
                return Some((
                    Ok(Frame::data(Bytes::from_static(b": connected\n\n"))),
                    state,
                ));
            }
            loop {
                tokio::select! {
                    _ = state.interval.tick() => {
                        return Some((
                            Ok(Frame::data(Bytes::from_static(b": keep-alive\n\n"))),
                            state,
                        ));
                    }
                    message = state.rx.recv() => {
                        match message {
                            Some(notification) => {
                                let frame = format!(
                                    "event: message\ndata: {notification}\n\n"
                                );
                                return Some((
                                    Ok(Frame::data(Bytes::from(frame))),
                                    state,
                                ));
                            }
                            None => return None,
                        }
                    }
                    changed = state.closed.changed() => {
                        if changed.is_err() || *state.closed.borrow() {
                            return None;
                        }
                    }
                }
            }
        });
        let body = StreamBody::new(stream).boxed_unsync();
        let mut response = response_with_status(StatusCode::OK, body);
        {
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream"),
            );
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
        }
        response
    }

    async fn shutdown(&self) {
        let sessions = self.sessions.drain();
        for session in sessions {
            let keys = session.close();
            for key in keys {
                let _ = self.service.cancel_request(&key).await;
            }
        }
    }
}

struct SessionManager {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    max: usize,
}

impl SessionManager {
    fn new(max: usize) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            max: max.max(1),
        }
    }

    fn get(&self, id: &str) -> Option<Arc<Session>> {
        lock(&self.sessions).get(id).cloned()
    }

    fn remove(&self, id: &str) -> Option<Arc<Session>> {
        lock(&self.sessions).remove(id)
    }

    fn drain(&self) -> Vec<Arc<Session>> {
        let mut sessions = lock(&self.sessions);
        sessions.drain().map(|(_, session)| session).collect()
    }

    async fn create(&self, service: &McpService) -> Result<Arc<Session>, ()> {
        let (session, cancelled_keys) = {
            let mut cancelled_keys = Vec::new();
            let mut sessions = lock(&self.sessions);
            let now = Instant::now();
            let expired: Vec<String> = sessions
                .iter()
                .filter(|(_, session)| {
                    now.duration_since(session.last_used()) > SESSION_IDLE_TTL
                        && lock(&session.inflight).is_empty()
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in expired {
                if let Some(session) = sessions.remove(&id) {
                    cancelled_keys.extend(session.close());
                }
            }
            while sessions.len() >= self.max {
                let Some((victim_id, victim)) = sessions
                    .iter()
                    .min_by_key(|(_, session)| session.last_used())
                    .map(|(id, session)| (id.clone(), Arc::clone(session)))
                else {
                    break;
                };
                sessions.remove(&victim_id);
                cancelled_keys.extend(victim.close());
            }
            let id = loop {
                let candidate = random_id().map_err(|_| ())?;
                let candidate = hex(&candidate);
                if !sessions.contains_key(&candidate) {
                    break candidate;
                }
            };
            let (closed, _) = watch::channel(false);
            let session = Arc::new(Session {
                id,
                last_used: Mutex::new(now),
                inflight: Mutex::new(HashSet::new()),
                sse: Mutex::new(None),
                closed,
            });
            sessions.insert(session.id.clone(), Arc::clone(&session));
            (session, cancelled_keys)
        };
        for key in cancelled_keys {
            let _ = service.cancel_request(&key).await;
        }
        Ok(session)
    }
}

struct Session {
    id: String,
    last_used: Mutex<Instant>,
    inflight: Mutex<HashSet<String>>,
    sse: Mutex<Option<SseHandle>>,
    closed: watch::Sender<bool>,
}

impl Session {
    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    fn last_used(&self) -> Instant {
        *lock(&self.last_used)
    }

    fn close(&self) -> Vec<String> {
        let _ = self.closed.send(true);
        if let Some(handle) = lock(&self.sse).take() {
            handle.abort.abort();
            drop(handle.tx);
        }
        lock(&self.inflight).iter().cloned().collect()
    }
}

struct SseHandle {
    tx: mpsc::Sender<String>,
    abort: AbortHandle,
}

struct SseStream {
    rx: mpsc::Receiver<String>,
    closed: watch::Receiver<bool>,
    interval: tokio::time::Interval,
    first: bool,
    abort: Option<AbortHandle>,
}

impl Drop for SseStream {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

struct CallGuard {
    session: Arc<Session>,
    service: Arc<McpService>,
    key: String,
    cancel_on_drop: bool,
}

impl CallGuard {
    fn new(session: Arc<Session>, service: Arc<McpService>, key: String) -> Self {
        lock(&session.inflight).insert(key.clone());
        Self {
            session,
            service,
            key,
            cancel_on_drop: true,
        }
    }

    fn disarm(&mut self) {
        self.cancel_on_drop = false;
    }
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        lock(&self.session.inflight).remove(&self.key);
        if self.cancel_on_drop {
            let service = Arc::clone(&self.service);
            let key = std::mem::take(&mut self.key);
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = service.cancel_request(&key).await;
                });
            }
        }
    }
}

struct RpcMessage {
    id: Option<Value>,
    method: String,
    params: Value,
}

fn parse_message(value: Value) -> Result<RpcMessage, Response<Body>> {
    let Some(object) = value.as_object() else {
        return Err(json_rpc_error(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request",
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(json_rpc_error(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Err(json_rpc_error(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: method must be a string",
        ));
    };
    if method.is_empty() {
        return Err(json_rpc_error(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: method must not be empty",
        ));
    }
    let id = match object.get("id") {
        None => None,
        Some(Value::String(_)) | Some(Value::Number(_)) | Some(Value::Null) => {
            object.get("id").cloned()
        }
        Some(_) => {
            return Err(json_rpc_error(
                StatusCode::BAD_REQUEST,
                Value::Null,
                -32600,
                "Invalid Request: id must be a string, number or null",
            ));
        }
    };
    let params = match object.get("params") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Object(_)) | Some(Value::Array(_)) => {
            object.get("params").cloned().unwrap_or(Value::Null)
        }
        Some(_) => {
            return Err(json_rpc_error(
                StatusCode::BAD_REQUEST,
                Value::Null,
                -32600,
                "Invalid Request: params must be an object or array",
            ));
        }
    };
    Ok(RpcMessage {
        id,
        method: method.to_owned(),
        params,
    })
}

fn request_key(session_id: &str, id: &Value) -> String {
    let id = match id {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    };
    format!("{session_id}:{id}")
}

fn session_header(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(SESSION_HEADER).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let text = value.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn accepts_event_stream(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ACCEPT).iter();
    let Some(value) = values.next() else {
        return false;
    };
    let Ok(text) = value.to_str() else {
        return false;
    };
    text.split(',').any(|item| {
        let media = item.split(';').next().unwrap_or_default().trim();
        media.eq_ignore_ascii_case("text/event-stream")
    })
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
}

enum BodyReadError {
    TooLarge,
    Read,
}

async fn read_limited_body(mut body: Incoming, limit: usize) -> Result<Vec<u8>, BodyReadError> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| BodyReadError::Read)?;
        if let Ok(data) = frame.into_data() {
            if bytes.len().saturating_add(data.len()) > limit {
                return Err(BodyReadError::TooLarge);
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(bytes)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn full_body(bytes: Bytes) -> Body {
    Full::new(bytes).boxed_unsync()
}

fn response_with_status(status: StatusCode, body: Body) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(body)
        .expect("static response parts are valid")
}

fn json_response(status: StatusCode, value: Value) -> Response<Body> {
    let bytes = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = response_with_status(status, full_body(Bytes::from(bytes)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn json_rpc_result(id: &Value, result: Value) -> Response<Body> {
    json_response(
        StatusCode::OK,
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn json_rpc_error(status: StatusCode, id: Value, code: i64, message: &str) -> Response<Body> {
    json_response(
        status,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    )
}

fn invalid_request(message: &str) -> Response<Body> {
    json_rpc_error(StatusCode::BAD_REQUEST, Value::Null, -32600, message)
}

fn http_error(status: StatusCode, message: &str) -> Response<Body> {
    json_response(status, json!({ "error": message }))
}

fn accepted_empty() -> Response<Body> {
    response_with_status(StatusCode::ACCEPTED, full_body(Bytes::new()))
}

/// Serve the `/mcp` endpoint until `shutdown` becomes true.
///
/// On shutdown, live sessions are closed (ending SSE streams and cancelling
/// in-flight interpreter calls) and existing connections are drained with a
/// short bounded timeout.
pub async fn serve(
    listener: TcpListener,
    context: Arc<ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let context = Arc::clone(&context);
                connections.spawn(async move {
                    serve_connection(stream, context).await;
                });
            }
        }
    }
    // Let an in-progress OAuth refresh finish its send-through-save window
    // before sessions and connections are torn down. The wait is bounded so a
    // stuck node request cannot hold the process open indefinitely.
    let refresh_deadline = Instant::now() + SHUTDOWN_REFRESH_WAIT;
    wait_for_refresh_idle(refresh_deadline).await;
    context.shutdown().await;
    wait_for_refresh_idle(refresh_deadline).await;
    let drain = async { while connections.join_next().await.is_some() {} };
    if tokio::time::timeout(Duration::from_secs(1), drain)
        .await
        .is_err()
    {
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }
    Ok(())
}

async fn wait_for_refresh_idle(deadline: Instant) {
    let gate = harmion_client::RefreshGate::shared();
    while gate.in_flight() > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn serve_connection(stream: TcpStream, context: Arc<ServerContext>) {
    let service = service_fn(move |request| {
        let context = Arc::clone(&context);
        async move { Ok::<_, Infallible>(context.handle(request).await) }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .max_headers(64)
        .max_buf_size(32 * 1024)
        .serve_connection(TokioIo::new(stream), service);
    let _ = connection.await;
}
