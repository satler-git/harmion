//! End-to-end Interpreter v2 tests for `wiki-server`: dynamic Provider
//! registration, one multiplexed Provider WebSocket, the local RPC bridge,
//! cancellation, the shared refresh gate, watch reset propagation, and error
//! code mapping.

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{rpc, start_server, temp_root};
use harmion_client::protocol::interpreter::{
    AttachResult, CONTRACT_VERSION, CallId, CallRequest, CallResponse, CancelNotification,
    DetachReason, DetachResult, DetachedParams, InvokeParams, ListResponse, ProviderDescription,
    ProviderId, ProviderManifest, ProviderStatus, ProviderSummary, RPC_CANCEL, RPC_DETACHED,
    RPC_INVOKE, RPC_NOT_APPROVED, RegisterResponse, WatchRequest, WatchResponse,
    decode_attach_params, decode_call_request, decode_cancel_request, decode_describe_request,
    decode_detach_params, decode_manifest, decode_provider_result, decode_watch_request,
    rpc_error as rpc_error_json, rpc_notification, rpc_request, rpc_result,
};
use harmion_client::protocol::websocket::{Frame, Opcode, accept_key, encode_frame, parse_frame};
use serde_json::{Value, json};

const ACCESS: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const REFRESH: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const CLIENT: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const NEW_ACCESS: &str = "4444444444444444444444444444444444444444444444444444444444444444";
const NEW_REFRESH: &str = "5555555555555555555555555555555555555555555555555555555555555555";
const PAGE_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OWNER_APP_ID: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn b64(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(text)
}

fn full_scope() -> String {
    format!(
        "read:all write:all provide:{} call:{}",
        b64("wiki/*"),
        b64("*")
    )
}

#[derive(Clone)]
struct Registration {
    provider_id: String,
    name: String,
    manifest: ProviderManifest,
    digest: String,
    status: ProviderStatus,
    connected: bool,
}

struct WsConnection {
    id: u64,
    writer: Mutex<UnixStream>,
    attached: Mutex<BTreeMap<String, String>>,
}

enum CallEvent {
    Result(Value),
    Cancelled,
}

struct PendingCall {
    call_id: String,
    provider_id: String,
    tx: Mutex<Sender<CallEvent>>,
}

struct NodeState {
    contents: BTreeMap<String, Value>,
    registrations: BTreeMap<String, Registration>,
    next_provider: u8,
    watch_epoch: String,
    sequence: u64,
    ws_connect_count: usize,
    describe_calls: usize,
    next_ws_id: u64,
    ws_connections: BTreeMap<u64, Arc<WsConnection>>,
    ws_attachments: Vec<(u64, String, String)>,
    required_access: Option<String>,
    token_requests: usize,
    token_delay: Duration,
    next_access: String,
    next_refresh: String,
    token_scope: String,
    hold_calls: bool,
    active_calls: BTreeMap<String, Arc<PendingCall>>,
    active_by_call_id: BTreeMap<String, Arc<PendingCall>>,
    forced_call_error: Option<(u16, String)>,
    cancel_notifications: usize,
    next_id: u64,
    pending_names: std::collections::BTreeSet<String>,
}

impl NodeState {
    fn new() -> Self {
        Self {
            contents: BTreeMap::new(),
            registrations: BTreeMap::new(),
            next_provider: 0,
            watch_epoch: "ab".repeat(32),
            sequence: 1,
            ws_connect_count: 0,
            describe_calls: 0,
            next_ws_id: 0,
            ws_connections: BTreeMap::new(),
            ws_attachments: Vec::new(),
            required_access: None,
            token_requests: 0,
            token_delay: Duration::ZERO,
            next_access: NEW_ACCESS.to_owned(),
            next_refresh: NEW_REFRESH.to_owned(),
            token_scope: full_scope(),
            hold_calls: false,
            active_calls: BTreeMap::new(),
            active_by_call_id: BTreeMap::new(),
            forced_call_error: None,
            cancel_notifications: 0,
            next_id: 0,
            pending_names: std::collections::BTreeSet::new(),
        }
    }

    fn next_hex(&mut self) -> String {
        self.next_id = self.next_id.wrapping_add(1);
        format!("{:064x}", self.next_id)
    }
}

struct NodeServer {
    root: PathBuf,
    socket: PathBuf,
    state: Arc<Mutex<NodeState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl NodeServer {
    fn start(name: &str) -> Self {
        let root = temp_root(name);
        let socket = root.join("node.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(NodeState::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = Arc::clone(&thread_state);
                        thread::spawn(move || handle_connection(stream, state));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            root,
            socket,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn add_page(&self, id: &str, title: &str, body: &str) {
        self.state.lock().unwrap().contents.insert(
            id.to_owned(),
            json!({
                "id": id,
                "body": body,
                "kinds": ["wiki"],
                "attributes": [
                    {"namespace": "wiki", "key": "title", "value": title},
                    {"namespace": "wiki", "key": "type", "value": "page"}
                ]
            }),
        );
    }

    fn require_access(&self, token: Option<&str>) {
        self.state.lock().unwrap().required_access = token.map(str::to_owned);
    }

    fn set_token_delay(&self, delay: Duration) {
        self.state.lock().unwrap().token_delay = delay;
    }

    fn rotate_access(&self, new_access: &str) {
        let connections = {
            let mut guard = self.state.lock().unwrap();
            guard.required_access = Some(new_access.to_owned());
            guard.ws_connections.values().cloned().collect::<Vec<_>>()
        };
        for connection in connections {
            let _ = connection.writer.lock().unwrap().shutdown(Shutdown::Both);
        }
    }

    fn wait_for(&self, timeout: Duration, condition: impl Fn(&NodeState) -> bool) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition(&self.state.lock().unwrap()) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for fake node state");
    }

    fn set_pending(&self, names: &[&str]) {
        self.state.lock().unwrap().pending_names =
            names.iter().map(|name| (*name).to_owned()).collect();
    }

    fn set_digest(&self, name: &str, digest: &str) {
        let mut state = self.state.lock().unwrap();
        let registration = state
            .registrations
            .values_mut()
            .find(|registration| registration.name == name)
            .unwrap_or_else(|| panic!("provider {name} is not registered"));
        registration.digest = digest.to_owned();
    }

    fn send_detached(&self, name: &str, digest: &str, reason: DetachReason, draining: bool) {
        let (provider_id, connection) = {
            let state = self.state.lock().unwrap();
            let registration = state
                .registrations
                .values()
                .find(|registration| registration.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("provider {name} is not registered"));
            let connection = state
                .ws_connections
                .values()
                .find(|connection| {
                    connection
                        .attached
                        .lock()
                        .unwrap()
                        .contains_key(&registration.provider_id)
                })
                .cloned()
                .unwrap_or_else(|| panic!("provider {name} is not attached"));
            (ProviderId(unhex32(&registration.provider_id)), connection)
        };
        let notification = rpc_notification(
            RPC_DETACHED,
            serde_json::to_value(DetachedParams {
                provider_id,
                manifest_digest: digest.to_owned(),
                reason,
                draining,
            })
            .unwrap(),
        );
        assert!(
            send_ws_json(&connection, &notification),
            "could not send the detached notification for {name}"
        );
    }
}

impl Drop for NodeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write_credentials(node: &Path, socket: &Path, scope: &str) {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(node)
        .unwrap();
    std::fs::set_permissions(node, std::fs::Permissions::from_mode(0o700)).unwrap();
    let connection = json!({
        "version": 2,
        "cluster_id": "aa".repeat(32),
        "node_id": "bb".repeat(32),
        "socket": socket,
    });
    let credentials = json!({
        "version": 1,
        "client_id": CLIENT,
        "access_token": ACCESS,
        "refresh_token": REFRESH,
        "expires_at": i64::MAX / 2,
        "scope": scope,
    });
    for (name, value) in [
        ("connection.json", connection),
        ("credentials.json", credentials),
    ] {
        let path = node.join(name);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn setup(name: &str) -> (PathBuf, PathBuf, NodeServer) {
    let root = temp_root(name);
    let node = root.join("node");
    let server = NodeServer::start(name);
    server.require_access(Some(ACCESS));
    server.add_page(PAGE_ID, "Home", "# Home\n\n## Section\n\nsome text\n");
    write_credentials(&node, &server.socket, &full_scope());
    (root, node, server)
}

fn wait_provider_connected(node: &NodeServer, count: usize) {
    node.wait_for(Duration::from_secs(10), |state| {
        state
            .registrations
            .values()
            .filter(|registration| registration.connected)
            .count()
            == count
    });
}

struct HttpRequest {
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut UnixStream) -> Result<HttpRequest, String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|error| error.to_string())?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let count = stream.read(&mut byte).map_err(|error| error.to_string())?;
        if count == 0 {
            return Err("connection closed before headers".to_owned());
        }
        head.push(byte[0]);
        if head.len() > 32 * 1024 {
            return Err("request headers too large".to_owned());
        }
    }
    let text = String::from_utf8(head).map_err(|error| error.to_string())?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("invalid request line: {request_line:?}"))?
        .to_owned();
    let mut headers = BTreeMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.insert(name, value);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream
            .read_exact(&mut body)
            .map_err(|error| error.to_string())?;
    }
    Ok(HttpRequest {
        path,
        headers,
        body,
    })
}

fn write_http_response(stream: &mut UnixStream, status: u16, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_json(stream: &mut UnixStream, status: u16, body: &Value) {
    write_http_response(stream, status, &serde_json::to_vec(body).unwrap());
}

fn error_body(code: &str, message: &str) -> Value {
    json!({ "error": code, "message": message })
}

fn view(content: &Value) -> Value {
    json!({
        "content": content,
        "edit_token": "55".repeat(32),
        "body_update_id": "55".repeat(32),
        "conflicts": [],
        "deletion_conflict": false,
    })
}

fn handle_connection(mut stream: UnixStream, state: Arc<Mutex<NodeState>>) {
    let Ok(request) = read_http_request(&mut stream) else {
        return;
    };
    if request.path == "/provider/v2/connect" {
        handle_websocket(stream, request, state);
        return;
    }
    let operation = request
        .path
        .strip_prefix("/app/v1/")
        .unwrap_or(&request.path)
        .to_owned();
    if operation == "oauth-token" {
        handle_token(&mut stream, &state);
        return;
    }
    let authorized = {
        let guard = state.lock().unwrap();
        match &guard.required_access {
            None => true,
            Some(expected) => request
                .headers
                .get("authorization")
                .is_some_and(|value| value == &format!("Bearer {expected}")),
        }
    };
    if !authorized {
        write_json(
            &mut stream,
            401,
            &error_body("unauthenticated", "access token rejected"),
        );
        return;
    }
    let (status, body) = match operation.as_str() {
        "query" => {
            let guard = state.lock().unwrap();
            let items = guard.contents.values().map(view).collect::<Vec<_>>();
            (200, json!({ "items": items, "next": null }))
        }
        "interpreter-register" => handle_register(&request.body, &state),
        "interpreter-list" => (200, handle_list(&state)),
        "interpreter-describe" => handle_describe(&request.body, &state),
        "interpreter-watch" => handle_watch(&request.body, &state),
        "interpreter-call" => handle_call(&request.body, &state),
        "interpreter-cancel" => handle_cancel(&request.body, &state),
        other => (
            400,
            error_body("invalid_request", &format!("unsupported operation {other}")),
        ),
    };
    write_json(&mut stream, status, &body);
}

fn handle_token(stream: &mut UnixStream, state: &Arc<Mutex<NodeState>>) {
    let (delay, response) = {
        let mut guard = state.lock().unwrap();
        guard.token_requests += 1;
        let delay = guard.token_delay;
        let response = json!({
            "token_type": "Bearer",
            "access_token": guard.next_access,
            "refresh_token": guard.next_refresh,
            "expires_in": 600,
            "scope": guard.token_scope,
            "client_id": CLIENT,
        });
        (delay, response)
    };
    if !delay.is_zero() {
        thread::sleep(delay);
    }
    {
        let mut guard = state.lock().unwrap();
        guard.required_access = Some(guard.next_access.clone());
    }
    write_json(stream, 200, &response);
}

fn handle_register(body: &[u8], state: &Arc<Mutex<NodeState>>) -> (u16, Value) {
    let (manifest, digest) = match decode_manifest(body) {
        Ok(value) => value,
        Err(error) => {
            return (
                400,
                error_body("invalid_request", &format!("invalid manifest: {error:?}")),
            );
        }
    };
    let mut guard = state.lock().unwrap();
    let provider_id = match guard
        .registrations
        .values()
        .find(|registration| registration.name == manifest.name)
        .map(|registration| registration.provider_id.clone())
    {
        Some(id) => id,
        None => {
            guard.next_provider = guard.next_provider.wrapping_add(1).max(1);
            format!("{:02x}", guard.next_provider).repeat(32)
        }
    };
    let connected = guard
        .registrations
        .get(&provider_id)
        .is_some_and(|registration| registration.connected);
    let status = if guard.pending_names.contains(&manifest.name) {
        ProviderStatus::Pending
    } else {
        ProviderStatus::Approved
    };
    guard.registrations.insert(
        provider_id.clone(),
        Registration {
            provider_id: provider_id.clone(),
            name: manifest.name.clone(),
            manifest: manifest.clone(),
            digest: digest.clone(),
            status,
            connected: connected && status == ProviderStatus::Approved,
        },
    );
    let response = RegisterResponse {
        provider_id: ProviderId(unhex32(&provider_id)),
        name: manifest.name,
        contract_version: CONTRACT_VERSION,
        manifest_digest: digest,
        status,
    };
    (200, serde_json::to_value(response).unwrap())
}

fn handle_list(state: &Arc<Mutex<NodeState>>) -> Value {
    let guard = state.lock().unwrap();
    let providers = guard
        .registrations
        .values()
        .map(|registration| ProviderSummary {
            provider_id: ProviderId(unhex32(&registration.provider_id)),
            owner_app_id: OWNER_APP_ID.to_owned(),
            owner_app_name: Some("wiki-server".to_owned()),
            name: registration.name.clone(),
            contract_version: registration.manifest.contract_version,
            title: registration.manifest.title.clone(),
            description: registration.manifest.description.clone(),
            reads: registration.manifest.reads.clone(),
            manifest_digest: registration.digest.clone(),
            status: registration.status,
            connected: registration.connected,
            max_concurrency: registration.manifest.effective_max_concurrency(),
        })
        .collect();
    let response = ListResponse {
        watch_epoch: guard.watch_epoch.clone(),
        sequence: guard.sequence.to_string(),
        providers,
    };
    serde_json::to_value(response).unwrap()
}

fn handle_describe(body: &[u8], state: &Arc<Mutex<NodeState>>) -> (u16, Value) {
    let request = match decode_describe_request(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                400,
                error_body("invalid_request", &format!("invalid describe: {error:?}")),
            );
        }
    };
    let mut guard = state.lock().unwrap();
    guard.describe_calls += 1;
    let registration = match (&request.provider_id, &request.name) {
        (Some(provider_id), None) => guard.registrations.get(&hex32(&provider_id.0)),
        (None, Some(name)) => guard
            .registrations
            .values()
            .find(|registration| &registration.name == name),
        _ => None,
    };
    let Some(registration) = registration else {
        return (404, error_body("not_found", "provider not found"));
    };
    let description = ProviderDescription {
        provider_id: ProviderId(unhex32(&registration.provider_id)),
        owner_app_id: OWNER_APP_ID.to_owned(),
        owner_app_name: Some("wiki-server".to_owned()),
        name: registration.name.clone(),
        contract_version: registration.manifest.contract_version,
        title: registration.manifest.title.clone(),
        description: registration.manifest.description.clone(),
        reads: registration.manifest.reads.clone(),
        manifest_digest: registration.digest.clone(),
        status: registration.status,
        connected: registration.connected,
        max_concurrency: registration.manifest.effective_max_concurrency(),
        input_schema: registration.manifest.input_schema.clone(),
        output_schema: registration.manifest.output_schema.clone(),
        examples: registration.manifest.examples.clone(),
        runtime: registration.manifest.runtime.clone(),
        approved_at: Some("1".to_owned()),
    };
    (200, serde_json::to_value(description).unwrap())
}

fn handle_watch(body: &[u8], state: &Arc<Mutex<NodeState>>) -> (u16, Value) {
    let request: WatchRequest = match decode_watch_request(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                400,
                error_body("invalid_request", &format!("invalid watch: {error:?}")),
            );
        }
    };
    let guard = state.lock().unwrap();
    let response = if request.watch_epoch != guard.watch_epoch {
        WatchResponse {
            reset_required: true,
            watch_epoch: guard.watch_epoch.clone(),
            sequence: "0".to_owned(),
            changed: true,
        }
    } else {
        let since = request.since_sequence.parse::<u64>().unwrap_or(0);
        WatchResponse {
            reset_required: false,
            watch_epoch: guard.watch_epoch.clone(),
            sequence: guard.sequence.to_string(),
            changed: since < guard.sequence,
        }
    };
    (200, serde_json::to_value(response).unwrap())
}

fn handle_call(body: &[u8], state: &Arc<Mutex<NodeState>>) -> (u16, Value) {
    let request: CallRequest = match decode_call_request(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                400,
                error_body("invalid_request", &format!("invalid call: {error:?}")),
            );
        }
    };
    let (connection, provider_id, digest, invocation_id, call_id, hold, rx) = {
        let mut guard = state.lock().unwrap();
        if let Some((status, code)) = guard.forced_call_error.clone() {
            return (status, error_body(&code, "forced fake node error"));
        }
        let Some(registration) = guard
            .registrations
            .values()
            .find(|registration| registration.name == request.provider)
            .cloned()
        else {
            return (404, error_body("not_found", "provider not found"));
        };
        if request
            .provider_id
            .as_deref()
            .is_some_and(|id| id != registration.provider_id)
            || request
                .manifest_digest
                .as_deref()
                .is_some_and(|digest| digest != registration.digest)
        {
            return (
                409,
                error_body("interpreter_mismatch", "provider pin does not match"),
            );
        }
        let Some(connection) = guard
            .ws_connections
            .values()
            .find(|connection| {
                connection
                    .attached
                    .lock()
                    .unwrap()
                    .contains_key(&registration.provider_id)
            })
            .cloned()
        else {
            return (
                503,
                error_body("interpreter_unavailable", "provider is not attached"),
            );
        };
        let invocation_id = request
            .invocation_id
            .clone()
            .unwrap_or_else(|| guard.next_hex());
        let call_id = guard.next_hex();
        let hold = guard.hold_calls;
        let provider_id = registration.provider_id.clone();
        let digest = registration.digest.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(PendingCall {
            call_id: call_id.clone(),
            provider_id: provider_id.clone(),
            tx: Mutex::new(tx),
        });
        guard
            .active_calls
            .insert(invocation_id.clone(), Arc::clone(&pending));
        guard.active_by_call_id.insert(call_id.clone(), pending);
        (
            connection,
            provider_id,
            digest,
            invocation_id,
            call_id,
            hold,
            rx,
        )
    };
    let invoke = rpc_request(
        &json!(call_id),
        RPC_INVOKE,
        serde_json::to_value(InvokeParams {
            call_id: CallId(unhex32(&call_id)),
            provider_id: ProviderId(unhex32(&provider_id)),
            manifest_digest: digest.clone(),
            name: request.provider.clone(),
            contract_version: CONTRACT_VERSION,
            input: request.input.clone(),
            no_cache: request.no_cache,
            deadline_ms: request.timeout_ms,
        })
        .unwrap(),
    );
    if !send_ws_json(&connection, &invoke) {
        let mut guard = state.lock().unwrap();
        guard.active_calls.remove(&invocation_id);
        guard.active_by_call_id.remove(&call_id);
        return (
            503,
            error_body("interpreter_unavailable", "provider connection closed"),
        );
    }
    let event = if hold {
        loop {
            match rx.recv_timeout(Duration::from_secs(15)) {
                Ok(CallEvent::Cancelled) => break CallEvent::Cancelled,
                Ok(CallEvent::Result(_)) => continue,
                Err(_) => break CallEvent::Result(json!(null)),
            }
        }
    } else {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(event) => event,
            Err(_) => CallEvent::Result(json!(null)),
        }
    };
    {
        let mut guard = state.lock().unwrap();
        guard.active_calls.remove(&invocation_id);
        guard.active_by_call_id.remove(&call_id);
    }
    match event {
        CallEvent::Cancelled => (
            409,
            error_body("interpreter_cancelled", "call was cancelled by the caller"),
        ),
        CallEvent::Result(result) if result.is_null() => (
            504,
            error_body("interpreter_timeout", "provider did not answer in time"),
        ),
        CallEvent::Result(result) => {
            let outcome = match decode_provider_result(result) {
                Ok(outcome) => outcome,
                Err(error) => {
                    return (
                        502,
                        error_body(
                            "interpreter_invalid_response",
                            &format!("invalid provider result: {error:?}"),
                        ),
                    );
                }
            };
            let response = CallResponse {
                invocation_id,
                provider_id,
                manifest_digest: digest,
                outcome,
            };
            (200, serde_json::to_value(response).unwrap())
        }
    }
}

fn handle_cancel(body: &[u8], state: &Arc<Mutex<NodeState>>) -> (u16, Value) {
    let request = match decode_cancel_request(body) {
        Ok(request) => request,
        Err(error) => {
            return (
                400,
                error_body("invalid_request", &format!("invalid cancel: {error:?}")),
            );
        }
    };
    let (pending, connection) = {
        let mut guard = state.lock().unwrap();
        let Some(pending) = guard.active_calls.remove(&request.invocation_id) else {
            return (404, error_body("not_found", "invocation not found"));
        };
        guard.active_by_call_id.remove(&pending.call_id);
        let connection = guard
            .ws_connections
            .values()
            .find(|connection| {
                connection
                    .attached
                    .lock()
                    .unwrap()
                    .contains_key(&pending.provider_id)
            })
            .cloned();
        guard.cancel_notifications += 1;
        (pending, connection)
    };
    let _ = pending.tx.lock().unwrap().send(CallEvent::Cancelled);
    if let Some(connection) = connection {
        let notification = rpc_notification(
            RPC_CANCEL,
            serde_json::to_value(CancelNotification {
                call_id: CallId(unhex32(&pending.call_id)),
            })
            .unwrap(),
        );
        send_ws_json(&connection, &notification);
    }
    (200, json!({ "cancelled": true }))
}

fn send_ws_json(connection: &WsConnection, value: &Value) -> bool {
    let text = serde_json::to_string(value).unwrap();
    send_ws_frame(connection, Frame::text(&text))
}

fn send_ws_frame(connection: &WsConnection, frame: Frame) -> bool {
    let Ok(bytes) = encode_frame(&frame, None) else {
        return false;
    };
    let Ok(mut writer) = connection.writer.lock() else {
        return false;
    };
    writer.write_all(&bytes).is_ok() && writer.flush().is_ok()
}

fn handle_websocket(mut stream: UnixStream, request: HttpRequest, state: Arc<Mutex<NodeState>>) {
    let authorized = {
        let guard = state.lock().unwrap();
        match &guard.required_access {
            None => true,
            Some(expected) => request
                .headers
                .get("authorization")
                .is_some_and(|value| value == &format!("Bearer {expected}")),
        }
    };
    if !authorized {
        write_json(
            &mut stream,
            401,
            &error_body("unauthenticated", "access token rejected"),
        );
        return;
    }
    let Some(key) = request.headers.get("sec-websocket-key") else {
        write_json(
            &mut stream,
            400,
            &error_body("invalid_request", "missing websocket key"),
        );
        return;
    };
    let Ok(accept) = accept_key(key) else {
        write_json(
            &mut stream,
            400,
            &error_body("invalid_request", "invalid websocket key"),
        );
        return;
    };
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(response.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let connection = {
        let mut guard = state.lock().unwrap();
        guard.ws_connect_count += 1;
        guard.next_ws_id += 1;
        let id = guard.next_ws_id;
        let connection = Arc::new(WsConnection {
            id,
            writer: Mutex::new(writer),
            attached: Mutex::new(BTreeMap::new()),
        });
        guard.ws_connections.insert(id, Arc::clone(&connection));
        connection
    };
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match parse_frame(&buffer, true) {
            Ok(Some((frame, used))) => {
                buffer.drain(..used);
                match frame.opcode {
                    Opcode::Text => {
                        if let Ok(text) = String::from_utf8(frame.payload)
                            && let Ok(value) = serde_json::from_str::<Value>(&text)
                        {
                            handle_ws_message(&value, &connection, &state);
                        }
                    }
                    Opcode::Ping => {
                        send_ws_frame(&connection, Frame::new(true, Opcode::Pong, frame.payload));
                    }
                    Opcode::Close => {
                        send_ws_frame(&connection, Frame::close(1000, ""));
                        break;
                    }
                    _ => {}
                }
            }
            Ok(None) => match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                Err(_) => break,
            },
            Err(_) => break,
        }
    }
    let attached = connection
        .attached
        .lock()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let mut guard = state.lock().unwrap();
    for provider_id in attached {
        if let Some(registration) = guard.registrations.get_mut(&provider_id) {
            registration.connected = false;
        }
    }
    guard.ws_connections.remove(&connection.id);
}

fn handle_ws_message(value: &Value, connection: &Arc<WsConnection>, state: &Arc<Mutex<NodeState>>) {
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    if let Some(method) = value.get("method").and_then(Value::as_str) {
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "interpreter.attach" => {
                let Ok(attach) = decode_attach_params(params) else {
                    send_ws_json(
                        connection,
                        &rpc_error_json(&id, -32602, "invalid attach params"),
                    );
                    return;
                };
                let provider_id = hex32(&attach.provider_id.0);
                let result = {
                    let mut guard = state.lock().unwrap();
                    match guard.registrations.get_mut(&provider_id) {
                        Some(registration)
                            if registration.digest == attach.manifest_digest
                                && registration.status == ProviderStatus::Approved =>
                        {
                            registration.connected = true;
                            let name = registration.name.clone();
                            guard.ws_attachments.push((
                                connection.id,
                                provider_id.clone(),
                                attach.manifest_digest.clone(),
                            ));
                            Ok(AttachResult {
                                attached: true,
                                provider_id: attach.provider_id,
                                manifest_digest: attach.manifest_digest.clone(),
                                name,
                            })
                        }
                        _ => Err(()),
                    }
                };
                match result {
                    Ok(result) => {
                        connection
                            .attached
                            .lock()
                            .unwrap()
                            .insert(provider_id, attach.manifest_digest.clone());
                        send_ws_json(
                            connection,
                            &rpc_result(&id, serde_json::to_value(result).unwrap()),
                        );
                    }
                    Err(()) => {
                        send_ws_json(
                            connection,
                            &rpc_error_json(&id, RPC_NOT_APPROVED, "not approved"),
                        );
                    }
                }
            }
            "interpreter.detach" => {
                let Ok(detach) = decode_detach_params(params) else {
                    send_ws_json(
                        connection,
                        &rpc_error_json(&id, -32602, "invalid detach params"),
                    );
                    return;
                };
                let provider_id = hex32(&detach.provider_id.0);
                connection.attached.lock().unwrap().remove(&provider_id);
                if let Some(registration) =
                    state.lock().unwrap().registrations.get_mut(&provider_id)
                {
                    registration.connected = false;
                }
                let result = DetachResult {
                    detached: true,
                    provider_id: detach.provider_id,
                };
                send_ws_json(
                    connection,
                    &rpc_result(&id, serde_json::to_value(result).unwrap()),
                );
            }
            _ => {}
        }
        return;
    }
    if let Some(id) = id.as_str()
        && let Some(result) = value.get("result").cloned()
    {
        let pending = state.lock().unwrap().active_by_call_id.get(id).cloned();
        if let Some(pending) = pending {
            let _ = pending.tx.lock().unwrap().send(CallEvent::Result(result));
        }
    }
}

fn hex32(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex32(text: &str) -> [u8; 32] {
    let bytes = (0..32)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap())
        .collect::<Vec<u8>>();
    bytes.try_into().unwrap()
}

fn wait_for_provider_callable(socket: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let response = rpc(socket, "interpreter-list", json!({}));
        if response.get("error").is_none() {
            let result = response["result"].clone();
            let providers = result["providers"].as_array().cloned().unwrap_or_default();
            if providers.len() == 3
                && providers
                    .iter()
                    .all(|provider| provider["connected"] == true)
            {
                return result;
            }
        }
        if Instant::now() >= deadline {
            panic!("interpreter-list did not report connected providers: {response}");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn call_provider(
    socket: &Path,
    list: &Value,
    name: &str,
    invocation_id: &str,
    input: Value,
) -> Value {
    let provider = list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["name"] == name)
        .unwrap_or_else(|| panic!("provider {name} missing from {list}"));
    rpc(
        socket,
        "interpreter-call",
        json!({
            "invocation_id": invocation_id,
            "provider": name,
            "provider_id": provider["provider_id"],
            "manifest_digest": provider["manifest_digest"],
            "input": input,
            "timeout_ms": 5000,
            "no_cache": true,
        }),
    )
}

#[test]
fn built_in_providers_register_v2_attach_on_one_ws_and_call_returns_data_and_displays() {
    let (root, node, fake) = setup("interp-v2-register");
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let list = wait_for_provider_callable(&socket);

    {
        let state = fake.state.lock().unwrap();
        assert_eq!(
            state.ws_connect_count, 1,
            "all providers share one WS connection"
        );
        assert_eq!(state.ws_attachments.len(), 3);
        let connection_ids = state
            .ws_attachments
            .iter()
            .map(|(connection, _, _)| *connection)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(connection_ids.len(), 1);
        let names = state
            .registrations
            .values()
            .map(|registration| registration.name.clone())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            names,
            ["wiki/links", "wiki/outline", "wiki/transclude"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
        for registration in state.registrations.values() {
            assert_eq!(registration.manifest.contract_version, CONTRACT_VERSION);
            assert_eq!(registration.manifest.reads, ["wiki"]);
            assert!(registration.manifest.title.len() <= 128);
            assert!(registration.manifest.examples.is_some());
        }
    }

    let providers = list["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 3);
    let outline = providers
        .iter()
        .find(|provider| provider["name"] == "wiki/outline")
        .unwrap();
    for key in [
        "manifest_digest",
        "input_schema",
        "output_schema",
        "examples",
        "reads",
        "connected",
        "provider_id",
    ] {
        assert!(
            !outline[key].is_null(),
            "interpreter-list provider missing {key}"
        );
    }
    assert_eq!(outline["connected"], true);
    assert_eq!(outline["reads"], json!(["wiki"]));

    let described = rpc(
        &socket,
        "interpreter-describe",
        json!({ "name": "wiki/outline" }),
    );
    assert!(
        described.get("error").is_none(),
        "describe failed: {described}"
    );
    assert_eq!(described["result"]["provider_id"], outline["provider_id"]);
    assert_eq!(
        described["result"]["manifest_digest"],
        outline["manifest_digest"]
    );
    assert!(described["result"]["input_schema"].is_object());
    assert!(described["result"]["output_schema"].is_object());
    let described_by_id = rpc(
        &socket,
        "interpreter-describe",
        json!({ "provider_id": outline["provider_id"] }),
    );
    assert!(described_by_id.get("error").is_none(), "{described_by_id}");
    assert_eq!(
        described_by_id["result"]["name"],
        described["result"]["name"]
    );

    let invocation_id = "77".repeat(32);
    let called = rpc(
        &socket,
        "interpreter-call",
        json!({
            "invocation_id": invocation_id,
            "provider": "wiki/outline",
            "provider_id": outline["provider_id"],
            "manifest_digest": outline["manifest_digest"],
            "input": {"id": PAGE_ID},
            "timeout_ms": 5000,
            "no_cache": true,
        }),
    );
    assert!(called.get("error").is_none(), "call failed: {called}");
    let result = called["result"].clone();
    assert_eq!(result["status"], "ok");
    assert_eq!(result["invocation_id"], invocation_id);
    assert_eq!(result["provider_id"], outline["provider_id"]);
    assert_eq!(result["manifest_digest"], outline["manifest_digest"]);
    assert_eq!(result["partial"], false);
    assert!(result["watermark"].is_null());
    assert!(result["data"].is_array(), "outline data: {result}");
    let displays = result["displays"].as_array().unwrap();
    assert_eq!(displays.len(), 1);
    assert_eq!(displays[0]["media_type"], "text/markdown");
    assert!(
        displays[0]["text"].as_str().unwrap().contains("Home"),
        "display: {displays:?}"
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn wiki_links_returns_data_displays_and_partial_over_interpreter_v2() {
    let (root, node, fake) = setup("interp-v2-links");
    let alpha = "bb".repeat(32);
    let beta = "dd".repeat(32);
    let gamma = "ee".repeat(32);
    fake.add_page(&alpha, "Alpha", "# Alpha\n\n[[Home]]\n");
    fake.add_page(&beta, "Beta", "# Beta\n\n[[Home]]\n");
    fake.add_page(&gamma, "Gamma", "# Gamma\n\n[[Home]] [[Ghost]]\n");
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let list = wait_for_provider_callable(&socket);

    let limited = call_provider(
        &socket,
        &list,
        "wiki/links",
        &"11".repeat(32),
        json!({"id": PAGE_ID, "include": ["backlinks"], "limit": 2}),
    );
    assert!(limited.get("error").is_none(), "call failed: {limited}");
    let result = limited["result"].clone();
    assert_eq!(result["status"], "ok");
    assert_eq!(result["partial"], true);
    assert!(result["watermark"].is_null());
    assert!(result["data"].get("outgoing").is_none());
    assert!(result["data"].get("two_hop").is_none());
    let backlinks = &result["data"]["backlinks"];
    assert_eq!(backlinks["total"], 3);
    assert_eq!(backlinks["truncated"], true);
    let items = backlinks["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], alpha);
    assert_eq!(items[0]["title"], "Alpha");
    assert_eq!(items[0]["content_type"], "page");
    assert_eq!(items[1]["id"], beta);
    let displays = result["displays"].as_array().unwrap();
    assert_eq!(displays.len(), 1);
    assert_eq!(displays[0]["media_type"], "text/markdown");
    let text = displays[0]["text"].as_str().unwrap();
    assert!(text.contains("…他 1 件"), "{text}");
    assert!(text.contains(&format!("[[{alpha}|Alpha]]")), "{text}");
    assert!(!text.contains("発リンク"), "{text}");
    assert!(!text.contains("2-hop"), "{text}");

    let full = call_provider(
        &socket,
        &list,
        "wiki/links",
        &"22".repeat(32),
        json!({"id": PAGE_ID, "include": ["backlinks"], "limit": 3}),
    );
    assert!(full.get("error").is_none(), "call failed: {full}");
    let result = full["result"].clone();
    assert_eq!(result["partial"], false);
    let backlinks = &result["data"]["backlinks"];
    assert_eq!(backlinks["truncated"], false);
    assert_eq!(backlinks["items"].as_array().unwrap().len(), 3);
    let text = result["displays"][0]["text"].as_str().unwrap();
    assert!(!text.contains("…他"), "{text}");

    let all = call_provider(
        &socket,
        &list,
        "wiki/links",
        &"33".repeat(32),
        json!({"id": PAGE_ID}),
    );
    assert!(all.get("error").is_none(), "call failed: {all}");
    let result = all["result"].clone();
    assert_eq!(result["partial"], false);
    assert_eq!(result["watermark"], Value::Null);
    assert!(
        result["data"]["outgoing"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(result["data"]["backlinks"]["total"], 3);
    let two_hop = result["data"]["two_hop"]["items"].as_array().unwrap();
    assert_eq!(two_hop.len(), 1);
    assert_eq!(two_hop[0]["via"]["id"], gamma);
    assert_eq!(two_hop[0]["via"]["missing"], false);
    assert_eq!(two_hop[0]["target"]["missing"], true);
    assert_eq!(two_hop[0]["target"]["id"], Value::Null);
    assert_eq!(two_hop[0]["target"]["content_type"], Value::Null);
    assert_eq!(two_hop[0]["target"]["excerpt"], "");
    assert_eq!(two_hop[0]["target"]["title"], "Ghost");
    assert_eq!(two_hop[0]["weight"], 1);
    let text = result["displays"][0]["text"].as_str().unwrap();
    assert!(text.contains("発リンク"), "{text}");
    assert!(text.contains("バックリンク"), "{text}");
    assert!(text.contains("2-hop"), "{text}");
    assert!(text.contains("(なし)"), "{text}");
    assert!(text.contains("[[Ghost]]"), "{text}");
    assert!(text.contains(&format!("[[{gamma}|Gamma]]")), "{text}");

    // The retired provider name is not found locally or through the node.
    let retired = rpc(
        &socket,
        "provider_call",
        json!({"name": "wiki/backlinks", "id": PAGE_ID}),
    );
    assert_eq!(retired["error"]["code"], 404, "{retired}");

    // The local RPC wrapper routes `name` and leaves the Provider input intact.
    let local = rpc(
        &socket,
        "provider_call",
        json!({
            "name": "wiki/links",
            "id": PAGE_ID,
            "include": ["backlinks"],
            "limit": 2,
        }),
    );
    assert!(local.get("error").is_none(), "local call failed: {local}");
    assert_eq!(local["result"]["partial"], true);
    assert_eq!(local["result"]["data"]["backlinks"]["total"], 3);
    assert_eq!(local["result"]["displays"].as_array().unwrap().len(), 1);

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn pending_registration_waits_for_owner_approval_then_attaches_on_the_same_connection() {
    let (root, node, fake) = setup("interp-v2-pending");
    fake.set_pending(&["wiki/outline"]);
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 2);
    {
        let state = fake.state.lock().unwrap();
        let outline = state
            .registrations
            .values()
            .find(|registration| registration.name == "wiki/outline")
            .unwrap();
        assert_eq!(outline.status, ProviderStatus::Pending);
        assert!(!outline.connected);
        assert_eq!(state.ws_connect_count, 1);
    }
    let list = rpc(&socket, "interpreter-list", json!({}));
    assert!(list.get("error").is_none(), "{list}");
    let outline = list["result"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["name"] == "wiki/outline")
        .unwrap();
    assert_eq!(outline["status"], "pending");
    assert_eq!(outline["connected"], false);

    // The owner approves the pending registration. The loop's bounded backoff
    // recheck observes `approved` and attaches on the existing WS connection.
    fake.set_pending(&[]);
    wait_provider_connected(&fake, 3);
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.state.lock().unwrap().ws_attachments.len() < 3 {
        assert!(
            Instant::now() < deadline,
            "approved provider was not attached on the existing connection"
        );
        thread::sleep(Duration::from_millis(10));
    }
    {
        let state = fake.state.lock().unwrap();
        assert_eq!(state.ws_connect_count, 1);
        assert_eq!(
            state
                .ws_attachments
                .iter()
                .map(|(connection, _, _)| *connection)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            1
        );
    }
    let list = wait_for_provider_callable(&socket);
    assert_eq!(
        list["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["name"] == "wiki/outline")
            .unwrap()["connected"],
        true
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn interpreter_cancel_interrupts_an_in_flight_call_and_reports_cancelled() {
    let (root, node, fake) = setup("interp-v2-cancel");
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let list = wait_for_provider_callable(&socket);
    let outline = list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["name"] == "wiki/outline")
        .unwrap()
        .clone();
    fake.state.lock().unwrap().hold_calls = true;

    let invocation_id = "88".repeat(32);
    let call_socket = socket.clone();
    let call_provider = outline["provider_id"].clone();
    let call_digest = outline["manifest_digest"].clone();
    let call_invocation = invocation_id.clone();
    let call_thread = thread::spawn(move || {
        rpc(
            &call_socket,
            "interpreter-call",
            json!({
                "invocation_id": call_invocation,
                "provider": "wiki/outline",
                "provider_id": call_provider,
                "manifest_digest": call_digest,
                "input": {"id": PAGE_ID},
                "timeout_ms": 5000,
            }),
        )
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while !fake
        .state
        .lock()
        .unwrap()
        .active_calls
        .contains_key(&invocation_id)
    {
        assert!(
            Instant::now() < deadline,
            "the in-flight call never reached the fake node"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let cancelled = rpc(
        &socket,
        "interpreter-cancel",
        json!({ "invocation_id": invocation_id }),
    );
    assert!(
        cancelled.get("error").is_none(),
        "cancel failed: {cancelled}"
    );
    assert_eq!(cancelled["result"], json!({ "cancelled": true }));
    assert!(fake.state.lock().unwrap().cancel_notifications >= 1);

    let call_response = call_thread.join().unwrap();
    let error = call_response
        .get("error")
        .unwrap_or_else(|| panic!("cancelled call unexpectedly succeeded: {call_response}"));
    assert_eq!(error["code"], 409);
    assert_eq!(error["data"]["code"], "interpreter_cancelled");

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn shared_refresh_gate_recovers_normal_rpc_and_provider_reconnect_with_one_refresh() {
    let (root, node, fake) = setup("interp-v2-refresh");
    fake.set_token_delay(Duration::from_millis(300));
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let _ = wait_for_provider_callable(&socket);

    // Expire the current access token and drop the established Provider WS.
    fake.rotate_access(NEW_ACCESS);

    // The local RPC and the Provider WebSocket reconnect both see 401 and
    // must resolve through the one shared refresh gate.
    let response = rpc(&socket, "interpreter-list", json!({}));
    assert!(
        response.get("error").is_none(),
        "interpreter-list did not recover: {response}"
    );
    assert_eq!(response["result"]["providers"].as_array().unwrap().len(), 3);

    wait_provider_connected(&fake, 3);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = fake.state.lock().unwrap();
        if state.ws_connect_count >= 2 && state.token_requests == 1 {
            break;
        }
        drop(state);
        assert!(
            Instant::now() < deadline,
            "provider did not reconnect through the shared gate: token_requests={} ws_connect_count={}",
            fake.state.lock().unwrap().token_requests,
            fake.state.lock().unwrap().ws_connect_count
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fake.state.lock().unwrap().token_requests, 1);

    let credentials: Value =
        serde_json::from_slice(&std::fs::read(node.join("credentials.json")).unwrap()).unwrap();
    assert_eq!(credentials["access_token"], NEW_ACCESS);
    assert_eq!(credentials["refresh_token"], NEW_REFRESH);

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn interpreter_watch_passes_through_reset_required_and_maps_contract_error_codes() {
    let (root, node, fake) = setup("interp-v2-watch-errors");
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let list = wait_for_provider_callable(&socket);
    let outline = list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["name"] == "wiki/outline")
        .unwrap()
        .clone();

    let watched = rpc(
        &socket,
        "interpreter-watch",
        json!({
            "watch_epoch": "00".repeat(32),
            "since_sequence": "0",
            "wait_ms": 0,
        }),
    );
    assert!(watched.get("error").is_none(), "watch failed: {watched}");
    assert_eq!(watched["result"]["reset_required"], true);
    assert_eq!(watched["result"]["changed"], true);
    assert_eq!(
        watched["result"]["watch_epoch"],
        fake.state.lock().unwrap().watch_epoch
    );
    assert_eq!(watched["result"]["sequence"], "0");

    let current = rpc(
        &socket,
        "interpreter-watch",
        json!({
            "watch_epoch": fake.state.lock().unwrap().watch_epoch,
            "since_sequence": list["sequence"],
            "wait_ms": 0,
        }),
    );
    assert!(current.get("error").is_none(), "watch failed: {current}");
    assert_eq!(current["result"]["reset_required"], false);
    assert_eq!(current["result"]["changed"], false);

    // Natural pin mismatch from the fake node.
    let mismatch = rpc(
        &socket,
        "interpreter-call",
        json!({
            "provider": "wiki/outline",
            "provider_id": outline["provider_id"],
            "manifest_digest": "00".repeat(32),
            "input": {"id": PAGE_ID},
        }),
    );
    let error = mismatch
        .get("error")
        .unwrap_or_else(|| panic!("mismatched pin unexpectedly succeeded: {mismatch}"));
    assert_eq!(error["code"], 409);
    assert_eq!(error["data"]["code"], "interpreter_mismatch");

    for (status, code) in [
        (409, "invocation_id_conflict"),
        (409, "interpreter_cancelled"),
        (503, "interpreter_buffer_exhausted"),
        (502, "interpreter_invalid_response"),
    ] {
        fake.state.lock().unwrap().forced_call_error = Some((status, code.to_owned()));
        let response = rpc(
            &socket,
            "interpreter-call",
            json!({
                "provider": "wiki/outline",
                "provider_id": outline["provider_id"],
                "manifest_digest": outline["manifest_digest"],
                "input": {"id": PAGE_ID},
            }),
        );
        let error = response
            .get("error")
            .unwrap_or_else(|| panic!("{code} unexpectedly succeeded: {response}"));
        assert_eq!(error["code"], status, "{code}: {response}");
        assert_eq!(error["data"]["code"], code, "{response}");
        assert_eq!(
            error["data"]["transient"],
            matches!(status, 429 | 503 | 504),
            "{response}"
        );
    }
    fake.state.lock().unwrap().forced_call_error = None;

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn manifest_updated_with_a_foreign_digest_is_never_attached() {
    let (root, node, fake) = setup("interp-v2-manifest-mismatch");
    let server = start_server(&root, &node);
    let socket = server.socket.clone();
    wait_provider_connected(&fake, 3);
    let _ = wait_for_provider_callable(&socket);
    let (provider_id, old_digest) = {
        let state = fake.state.lock().unwrap();
        let registration = state
            .registrations
            .values()
            .find(|registration| registration.name == "wiki/outline")
            .unwrap();
        (
            registration.provider_id.clone(),
            registration.digest.clone(),
        )
    };
    let new_digest = "ff".repeat(32);
    fake.set_digest("wiki/outline", &new_digest);
    fake.send_detached(
        "wiki/outline",
        &old_digest,
        DetachReason::ManifestUpdated,
        true,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.state.lock().unwrap().describe_calls == 0 {
        assert!(
            Instant::now() < deadline,
            "the provider did not describe the promoted manifest digest"
        );
        thread::sleep(Duration::from_millis(10));
    }
    // Give the loop time to attach if it were going to trust the node digest.
    thread::sleep(Duration::from_millis(300));
    let state = fake.state.lock().unwrap();
    assert!(
        !state
            .ws_attachments
            .iter()
            .any(|(_, id, digest)| id == &provider_id && digest == &new_digest),
        "an outdated implementation must not attach the node's new digest"
    );
    let registration = state
        .registrations
        .values()
        .find(|registration| registration.name == "wiki/outline")
        .unwrap();
    assert_eq!(
        registration.digest, new_digest,
        "the stopped provider must not overwrite the node's promoted digest"
    );
    drop(state);
    drop(server);
    let _ = std::fs::remove_dir_all(root);
}
