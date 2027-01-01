#![allow(dead_code)]
//! Shared integration-test helpers: a minimal fake node App API over a Unix
//! socket with credentials, and helpers to start and talk to `wiki-server --node`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harmion_client::protocol::domain::{AttributeValue, ContentId, Field, Value};
use harmion_client::protocol::{
    Command as SaveCommand, EditToken, RequestId, SaveRequest, decode_save_request,
    encode_save_request, hex,
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

pub fn temp_root(name: &str) -> PathBuf {
    let name = format!(
        "hn-{}-{}-{name}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    // The fake node and wiki-server sockets live inside the root, and Unix
    // socket paths are limited to SUN_LEN (108 bytes on Linux). CI's TMPDIR is
    // a long nix-shell directory, so use /tmp when the path would not fit.
    const SUN_PATH_LIMIT: usize = 108;
    let suffix = "/wiki.sock";
    let base = if std::env::temp_dir().as_os_str().as_bytes().len() + 1 + name.len() + suffix.len()
        >= SUN_PATH_LIMIT
    {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    let root = base.join(name);
    std::fs::create_dir_all(&root).unwrap();
    root
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn binding(id: &str, bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"harmion/original-reference/v1\0");
    let raw = (0..32)
        .map(|index| u8::from_str_radix(&id[index * 2..index * 2 + 2], 16).unwrap())
        .collect::<Vec<u8>>();
    digest.update(raw);
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn tiny_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = vec![0u8; 33];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[12..16].copy_from_slice(b"IHDR");
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    png
}

fn attribute_json(value: &AttributeValue) -> Json {
    match value {
        AttributeValue::Null => Json::Null,
        AttributeValue::Bool(flag) => json!(flag),
        AttributeValue::Number(number) => {
            serde_json::from_str(&number.to_string()).unwrap_or(Json::Null)
        }
        AttributeValue::String(text) => json!(text),
        AttributeValue::Array(items) => Json::Array(items.iter().map(attribute_json).collect()),
        AttributeValue::Object(map) => Json::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), attribute_json(value)))
                .collect(),
        ),
    }
}

fn apply_edit_fields(content: &mut Json, fields: &BTreeMap<Field, Value>) {
    for (field, value) in fields {
        match (field, value) {
            (Field::Body, Value::Body(text)) => {
                content["body"] = json!(text);
            }
            (Field::Kind(kind), Value::Kind(member)) => {
                let mut kinds = content["kinds"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect::<Vec<_>>();
                if *member {
                    if !kinds.iter().any(|existing| existing == kind) {
                        kinds.push(kind.clone());
                    }
                } else {
                    kinds.retain(|existing| existing != kind);
                }
                content["kinds"] = json!(kinds);
            }
            (Field::Attribute { namespace, key }, Value::Absent)
            | (Field::Attribute { namespace, key }, Value::Attribute(AttributeValue::Null)) => {
                let mut attributes = content["attributes"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                attributes.retain(|entry| {
                    !(entry["namespace"].as_str() == Some(namespace.as_str())
                        && entry["key"].as_str() == Some(key.as_str()))
                });
                content["attributes"] = Json::Array(attributes);
            }
            (Field::Attribute { namespace, key }, Value::Attribute(attribute)) => {
                let mut attributes = content["attributes"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if let Some(entry) = attributes.iter_mut().find(|entry| {
                    entry["namespace"].as_str() == Some(namespace.as_str())
                        && entry["key"].as_str() == Some(key.as_str())
                }) {
                    entry["value"] = attribute_json(attribute);
                } else {
                    attributes.push(json!({
                        "namespace": namespace,
                        "key": key,
                        "value": attribute_json(attribute),
                    }));
                }
                content["attributes"] = Json::Array(attributes);
            }
            _ => {}
        }
    }
}

fn view(content: &Json, edit_token: &str) -> Json {
    json!({
        "content": content,
        "edit_token": edit_token,
        "body_update_id": edit_token,
        "conflicts": [],
        "deletion_conflict": false,
    })
}

fn view_with_timestamps(
    content: &Json,
    edit_token: &str,
    timestamps: Option<&(String, String)>,
) -> Json {
    let mut view = view(content, edit_token);
    if let Some((created_at, updated_at)) = timestamps {
        view["created_at"] = json!(created_at);
        view["updated_at"] = json!(updated_at);
    }
    view
}

pub struct FakeNode {
    root: PathBuf,
    pub socket: PathBuf,
    pub state: Arc<Mutex<FakeNodeState>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
pub struct FakeNodeState {
    pub contents: BTreeMap<String, Json>,
    /// Top-level `created_at` / `updated_at` strings returned by query/get.
    pub timestamps: BTreeMap<String, (String, String)>,
    pub originals: BTreeMap<String, Vec<u8>>,
    pub prepare_calls: usize,
    pub save_calls: usize,
    pub open_calls: usize,
    pub prepare_behavior: PrepareBehavior,
    pub save_behavior: SaveBehavior,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PrepareBehavior {
    #[default]
    Normal,
    WrongContentId,
    WrongBinding,
    EditCommand,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SaveBehavior {
    #[default]
    Normal,
    LoseResponseAfterCommit,
    FailBeforeCommit,
    ViewMissing,
    ViewWrongId,
}

impl FakeNode {
    pub fn start(name: &str) -> Self {
        let root = temp_root(name);
        let socket = root.join("node.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(FakeNodeState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_request(stream, &thread_state);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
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

    pub fn add_imported_attachment(&self, id: &str, name: &str, bytes: &[u8]) {
        let hash = sha256_hex(bytes);
        let binding = binding(id, bytes);
        let content = json!({
            "id": id,
            "body": "",
            "kinds": ["wiki", "attachment"],
            "attributes": [
                {"namespace": "attachment", "key": "hash", "value": hash},
                {"namespace": "attachment", "key": "binding", "value": binding},
                {"namespace": "attachment", "key": "name", "value": name},
                {"namespace": "attachment", "key": "media_type", "value": "image/png"},
                {"namespace": "attachment", "key": "size", "value": bytes.len()}
            ]
        });
        let mut state = self.state.lock().unwrap();
        state.contents.insert(id.to_owned(), content);
        state.originals.insert(id.to_owned(), bytes.to_vec());
    }

    pub fn add_attachment_without_original(&self, id: &str, name: &str, bytes: &[u8]) {
        let hash = sha256_hex(bytes);
        let binding = binding(id, bytes);
        let content = json!({
            "id": id,
            "body": "",
            "kinds": ["wiki", "attachment"],
            "attributes": [
                {"namespace": "attachment", "key": "hash", "value": hash},
                {"namespace": "attachment", "key": "binding", "value": binding},
                {"namespace": "attachment", "key": "name", "value": name},
                {"namespace": "attachment", "key": "media_type", "value": "image/png"},
                {"namespace": "attachment", "key": "size", "value": bytes.len()}
            ]
        });
        self.state
            .lock()
            .unwrap()
            .contents
            .insert(id.to_owned(), content);
    }
}

impl Drop for FakeNode {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn read_http_request(stream: &mut UnixStream) -> Result<(String, Vec<u8>), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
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
    let operation = request_line
        .split_whitespace()
        .nth(1)
        .and_then(|path| path.strip_prefix("/app/v1/"))
        .ok_or_else(|| format!("invalid request line: {request_line:?}"))?
        .to_owned();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream
            .read_exact(&mut body)
            .map_err(|error| error.to_string())?;
    }
    Ok((operation, body))
}

fn write_http_response(stream: &mut UnixStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        400 => "Bad Request",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_json(stream: &mut UnixStream, status: u16, body: &Json) {
    write_http_response(
        stream,
        status,
        "application/json",
        serde_json::to_vec(body).unwrap().as_slice(),
    );
}

fn handle_request(mut stream: UnixStream, state: &Arc<Mutex<FakeNodeState>>) -> Result<(), String> {
    let (operation, body) = read_http_request(&mut stream)?;
    match operation.as_str() {
        "query" => {
            let items = {
                let state = state.lock().unwrap();
                state
                    .contents
                    .values()
                    .map(|content| {
                        let id = content.get("id").and_then(Json::as_str).unwrap_or_default();
                        view_with_timestamps(content, &hex(&[0x55; 32]), state.timestamps.get(id))
                    })
                    .collect::<Vec<_>>()
            };
            write_json(&mut stream, 200, &json!({ "items": items, "next": null }));
        }
        "get" => {
            let id = hex(&body);
            let (content, timestamps) = {
                let state = state.lock().unwrap();
                (
                    state.contents.get(&id).cloned(),
                    state.timestamps.get(&id).cloned(),
                )
            };
            match content {
                Some(content) => {
                    write_json(
                        &mut stream,
                        200,
                        &view_with_timestamps(&content, &hex(&[0x55; 32]), timestamps.as_ref()),
                    );
                }
                None => write_json(&mut stream, 404, &json!({ "error": "not_found" })),
            }
        }
        "original-prepare" => {
            if body.len() < 36 {
                write_json(&mut stream, 400, &json!({ "error": "invalid_request" }));
                return Ok(());
            }
            let id = &body[..32];
            let name_len = u16::from_be_bytes([body[32], body[33]]) as usize;
            let media_len = u16::from_be_bytes([body[34], body[35]]) as usize;
            let data = &body[36 + name_len + media_len..];
            let name = std::str::from_utf8(&body[36..36 + name_len]).unwrap_or_default();
            let media =
                std::str::from_utf8(&body[36 + name_len..36 + name_len + media_len]).unwrap_or("");
            if !media.starts_with("image/") {
                write_json(&mut stream, 400, &json!({ "error": "invalid_request" }));
                return Ok(());
            }
            let hash: [u8; 32] = Sha256::digest(data).into();
            let content_id = ContentId(id.try_into().map_err(|_| "bad id")?);
            let id_hex = hex(id);
            let attr = |key: &str, value: AttributeValue| {
                (
                    Field::Attribute {
                        namespace: "attachment".to_owned(),
                        key: key.to_owned(),
                    },
                    Value::Attribute(value),
                )
            };
            let fields = BTreeMap::from([
                (Field::Body, Value::Body(String::new())),
                (Field::Kind("attachment".to_owned()), Value::Kind(true)),
                (Field::Kind("wiki".to_owned()), Value::Kind(true)),
                attr("name", AttributeValue::String(name.to_owned())),
                attr("media_type", AttributeValue::String(media.to_owned())),
                attr("hash", AttributeValue::String(hex(&hash))),
                attr("size", AttributeValue::Number((data.len() as u64).into())),
                attr("binding", AttributeValue::String(binding(&id_hex, data))),
            ]);
            let (prepare_behavior, request_id) = {
                let state = state.lock().unwrap();
                (
                    state.prepare_behavior,
                    RequestId(id.try_into().map_err(|_| "bad id")?),
                )
            };
            let mut request = SaveRequest {
                request_id,
                content_id,
                command: SaveCommand::Create { fields },
            };
            match prepare_behavior {
                PrepareBehavior::Normal => {}
                PrepareBehavior::WrongContentId => {
                    request.content_id = ContentId([0xee; 32]);
                }
                PrepareBehavior::WrongBinding => {
                    if let SaveCommand::Create { fields } = &mut request.command {
                        let (field, value) =
                            attr("binding", AttributeValue::String("00".repeat(32)));
                        fields.insert(field, value);
                    }
                }
                PrepareBehavior::EditCommand => {
                    request.command = SaveCommand::Edit {
                        token: EditToken(vec![0x11; 32]),
                        fields: BTreeMap::new(),
                    };
                }
            }
            let descriptor = encode_save_request(&request).map_err(|error| error.to_string())?;
            {
                let mut state = state.lock().unwrap();
                state.prepare_calls += 1;
                state.originals.insert(id_hex.clone(), data.to_vec());
                state.contents.entry(id_hex).or_insert_with(|| {
                    json!({
                        "id": hex(id),
                        "body": "",
                        "kinds": ["wiki", "attachment"],
                        "attributes": []
                    })
                });
            }
            write_json(&mut stream, 200, &json!({ "descriptor": hex(&descriptor) }));
        }
        "save" => {
            let request = decode_save_request(&body).map_err(|error| error.to_string())?;
            let id = hex(&request.content_id.0);
            let edit_token = hex(&[0x55; 32]);
            let update_id = hex(&[0x66; 32]);
            if matches!(&request.command, SaveCommand::Delete { .. }) {
                state.lock().unwrap().save_calls += 1;
                state.lock().unwrap().contents.remove(&id);
                write_json(
                    &mut stream,
                    200,
                    &json!({
                        "saved": true,
                        "update_id": update_id,
                        "edit_token": edit_token,
                        "conflicts": [],
                        "conflicts_omitted": false,
                        "deletion_conflict": false,
                        "updated_at": 1,
                    }),
                );
                return Ok(());
            }
            let content = match &request.command {
                SaveCommand::Create { fields } => {
                    let mut body_text = String::new();
                    let mut kinds = Vec::new();
                    let mut attributes = Vec::new();
                    for (field, value) in fields {
                        match (field, value) {
                            (Field::Body, Value::Body(text)) => body_text = text.clone(),
                            (Field::Kind(kind), Value::Kind(true)) => kinds.push(kind.clone()),
                            (Field::Attribute { namespace, key }, Value::Attribute(value)) => {
                                attributes.push(json!({
                                    "namespace": namespace,
                                    "key": key,
                                    "value": attribute_json(value),
                                }))
                            }
                            _ => {}
                        }
                    }
                    json!({
                        "id": id,
                        "body": body_text,
                        "kinds": kinds,
                        "attributes": attributes,
                    })
                }
                SaveCommand::Edit { fields, .. } => {
                    let existing = state.lock().unwrap().contents.get(&id).cloned();
                    let Some(mut content) = existing else {
                        write_json(&mut stream, 404, &json!({ "error": "not_found" }));
                        return Ok(());
                    };
                    apply_edit_fields(&mut content, fields);
                    content
                }
                _ => {
                    write_json(&mut stream, 400, &json!({ "error": "invalid_request" }));
                    return Ok(());
                }
            };
            let behavior = state.lock().unwrap().save_behavior;
            if behavior == SaveBehavior::FailBeforeCommit {
                write_json(&mut stream, 400, &json!({ "error": "invalid_request" }));
                return Ok(());
            }
            {
                let mut state = state.lock().unwrap();
                state.save_calls += 1;
                state.contents.insert(id.clone(), content.clone());
            }
            if behavior == SaveBehavior::LoseResponseAfterCommit {
                write_json(&mut stream, 500, &json!({ "error": "temporary" }));
                return Ok(());
            }
            let mut reply = json!({
                "saved": true,
                "update_id": update_id,
                "edit_token": edit_token,
                "conflicts": [],
                "conflicts_omitted": false,
                "deletion_conflict": false,
                "updated_at": 1,
                "view": view(&content, &edit_token),
            });
            match behavior {
                SaveBehavior::ViewMissing => {
                    reply.as_object_mut().unwrap().remove("view");
                }
                SaveBehavior::ViewWrongId => {
                    reply["view"]["content"]["id"] = json!("dd".repeat(32));
                }
                _ => {}
            }
            write_json(&mut stream, 200, &reply);
        }
        "search" => {
            write_json(
                &mut stream,
                200,
                &json!({
                    "items": [],
                    "next": null,
                    "source": "node",
                    "coverage": "all",
                    "semantic": "unavailable",
                }),
            );
        }
        "original-open" => {
            let id = hex(&body);
            let guard = state.lock().unwrap();
            if !guard.contents.contains_key(&id) {
                write_json(&mut stream, 404, &json!({ "error": "not_found" }));
                return Ok(());
            }
            let bytes = guard.originals.get(&id).cloned();
            drop(guard);
            match bytes {
                Some(bytes) => {
                    state.lock().unwrap().open_calls += 1;
                    write_http_response(&mut stream, 200, "application/octet-stream", &bytes);
                }
                None => write_json(&mut stream, 404, &json!({ "error": "not_found" })),
            }
        }
        other => {
            write_json(
                &mut stream,
                400,
                &json!({ "error": format!("unsupported operation {other}") }),
            );
        }
    }
    Ok(())
}

pub fn write_node_credentials(node: &Path, socket: &Path) {
    write_node_credentials_with_scope(node, socket, "read:all write:all");
}

pub fn write_node_credentials_with_scope(node: &Path, socket: &Path, scope: &str) {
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
        "client_id": "11".repeat(32),
        "access_token": "22".repeat(32),
        "refresh_token": "33".repeat(32),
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

pub struct Server {
    pub child: Child,
    pub socket: PathBuf,
}

impl Server {
    /// Stop the server the way a session manager does, and wait for it.
    pub fn stop(mut self) -> std::process::ExitStatus {
        let sent = Command::new("kill")
            .arg("-TERM")
            .arg(self.child.id().to_string())
            .status()
            .expect("send SIGTERM");
        assert!(sent.success(), "kill failed: {sent:?}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("wait for wiki-server") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        panic!("wiki-server did not stop after SIGTERM");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn server_command(node: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wiki-server"));
    command
        .arg("serve")
        .arg("--node")
        .arg(node)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

pub fn wait_for_socket(socket: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if UnixStream::connect(socket).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "wiki-server did not start listening on {}",
        socket.display()
    );
}

pub fn start_server(root: &Path, node: &Path) -> Server {
    let socket = root.join("wiki.sock");
    let child = server_command(node)
        .arg("--socket")
        .arg(&socket)
        .spawn()
        .expect("spawn wiki-server");
    let server = Server { child, socket };
    wait_for_socket(&server.socket);
    server
}

pub fn rpc(socket: &Path, method: &str, params: Json) -> Json {
    let mut stream = UnixStream::connect(socket).expect("connect wiki-server");
    let request = json!({ "id": 1, "method": method, "params": params });
    let mut bytes = serde_json::to_vec(&request).unwrap();
    bytes.push(b'\n');
    stream.write_all(&bytes).unwrap();
    stream.flush().unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("valid JSON response")
}

pub fn ok(socket: &Path, method: &str, params: Json) -> Json {
    let response = rpc(socket, method, params);
    assert!(
        response.get("error").is_none(),
        "{method} failed: {response}"
    );
    response["result"].clone()
}

pub fn error_code(socket: &Path, method: &str, params: Json) -> (u16, String) {
    let error = rpc_error(socket, method, params);
    (
        error["code"].as_u64().unwrap() as u16,
        error["message"].as_str().unwrap_or_default().to_owned(),
    )
}

pub fn rpc_error(socket: &Path, method: &str, params: Json) -> Json {
    let response = rpc(socket, method, params);
    response
        .get("error")
        .cloned()
        .unwrap_or_else(|| panic!("{method} unexpectedly succeeded: {response}"))
}
