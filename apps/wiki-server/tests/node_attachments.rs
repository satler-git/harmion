//! Local integration test: run the real `wiki-server --node` binary against a
//! minimal fake node App API over a Unix socket, and exercise attachment put,
//! get, gc and error transitions end to end.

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

use base64::Engine as _;
use harmion_client::protocol::domain::{AttributeValue, ContentId, Field, Value};
use harmion_client::protocol::{
    Command as SaveCommand, EditToken, RequestId, SaveRequest, decode_save_request,
    encode_save_request, hex,
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

fn temp_root(name: &str) -> PathBuf {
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

fn sha256_hex(bytes: &[u8]) -> String {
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

fn tiny_png(width: u32, height: u32) -> Vec<u8> {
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

struct FakeNode {
    root: PathBuf,
    socket: PathBuf,
    state: Arc<Mutex<FakeNodeState>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct FakeNodeState {
    contents: BTreeMap<String, Json>,
    originals: BTreeMap<String, Vec<u8>>,
    prepare_calls: usize,
    save_calls: usize,
    open_calls: usize,
    prepare_behavior: PrepareBehavior,
    save_behavior: SaveBehavior,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PrepareBehavior {
    #[default]
    Normal,
    WrongContentId,
    WrongBinding,
    EditCommand,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SaveBehavior {
    #[default]
    Normal,
    LoseResponseAfterCommit,
    FailBeforeCommit,
    ViewMissing,
    ViewWrongId,
}

impl FakeNode {
    fn start(name: &str) -> Self {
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

    fn add_imported_attachment(&self, id: &str, name: &str, bytes: &[u8]) {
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

    fn add_attachment_without_original(&self, id: &str, name: &str, bytes: &[u8]) {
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
            let items = state
                .lock()
                .unwrap()
                .contents
                .values()
                .map(|content| view(content, &hex(&[0x55; 32])))
                .collect::<Vec<_>>();
            write_json(&mut stream, 200, &json!({ "items": items, "next": null }));
        }
        "get" => {
            let id = hex(&body);
            let content = state.lock().unwrap().contents.get(&id).cloned();
            match content {
                Some(content) => {
                    write_json(&mut stream, 200, &view(&content, &hex(&[0x55; 32])));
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

fn write_node_credentials(node: &Path, socket: &Path) {
    write_node_credentials_with_scope(node, socket, "read:all write:all");
}

fn write_node_credentials_with_scope(node: &Path, socket: &Path, scope: &str) {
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

struct Server {
    child: Child,
    socket: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_server(root: &Path, node: &Path) -> Server {
    let socket = root.join("wiki.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_wiki-server"))
        .arg("serve")
        .arg("--socket")
        .arg(&socket)
        .arg("--node")
        .arg(node)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wiki-server");
    let server = Server { child, socket };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if UnixStream::connect(&server.socket).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("wiki-server did not start listening");
}

fn rpc(socket: &Path, method: &str, params: Json) -> Json {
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

fn ok(socket: &Path, method: &str, params: Json) -> Json {
    let response = rpc(socket, method, params);
    assert!(
        response.get("error").is_none(),
        "{method} failed: {response}"
    );
    response["result"].clone()
}

fn error_code(socket: &Path, method: &str, params: Json) -> (u16, String) {
    let error = rpc_error(socket, method, params);
    (
        error["code"].as_u64().unwrap() as u16,
        error["message"].as_str().unwrap_or_default().to_owned(),
    )
}

fn rpc_error(socket: &Path, method: &str, params: Json) -> Json {
    let response = rpc(socket, method, params);
    response
        .get("error")
        .cloned()
        .unwrap_or_else(|| panic!("{method} unexpectedly succeeded: {response}"))
}

#[test]
fn node_backend_round_trips_imported_and_new_attachments_and_reports_errors() {
    let root = temp_root("main");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node");
    write_node_credentials(&node_dir, &fake.socket);

    let imported_id = "aa".repeat(32);
    let imported_png = tiny_png(4, 3);
    fake.add_imported_attachment(&imported_id, "Pasted image.png", &imported_png);
    let missing_id = "bb".repeat(32);
    let absent_original = tiny_png(2, 2);
    fake.add_attachment_without_original(&missing_id, "missing.png", &absent_original);

    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();

    // The imported attachment is read from the node with its MIME metadata.
    let got = ok(&socket, "attachment_get", json!({ "id": imported_id }));
    assert_eq!(got["media_type"], "image/png");
    assert_eq!(got["name"], "Pasted image.png");
    assert_eq!(
        got["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&imported_png)
    );

    // The workspace maps the imported Content to an attachment title.
    let workspace = ok(&socket, "workspace", json!({ "id": imported_id }));
    assert_eq!(workspace["page"]["type"], "attachment");
    assert_eq!(workspace["page"]["title"], "Pasted image.png");

    // New uploads use original-prepare + save and return local-contract metadata.
    let new_png = tiny_png(6, 4);
    let created = ok(
        &socket,
        "attachment_put",
        json!({
            "name": "new.png",
            "media_type": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(&new_png),
        }),
    );
    let created_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["type"], "attachment");
    assert_eq!(created["title"], "new.png");
    let attribute = |key: &str| {
        created["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attribute| attribute["namespace"] == "attachment" && attribute["key"] == key)
            .map(|attribute| attribute["value"].clone())
            .unwrap_or_else(|| panic!("missing attachment.{key}"))
    };
    assert_eq!(attribute("media_type"), json!("image/png"));
    assert_eq!(attribute("width"), json!(6));
    assert_eq!(attribute("height"), json!(4));
    assert_eq!(attribute("hash"), json!(sha256_hex(&new_png)));

    let fetched = ok(&socket, "attachment_get", json!({ "id": created_id }));
    assert_eq!(
        fetched["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&new_png)
    );
    assert_eq!(fetched["media_type"], "image/png");

    let gc = ok(&socket, "attachment_gc", json!({}));
    assert_eq!(gc["removed"], json!([]));
    assert_eq!(gc["backend"], "node");
    let referenced = gc["referenced"].as_array().unwrap();
    assert!(referenced.contains(&json!(sha256_hex(&imported_png))));
    assert!(referenced.contains(&json!(sha256_hex(&new_png))));

    // Missing original → 404, not an endless pending state.
    let (code, message) = error_code(&socket, "attachment_get", json!({ "id": missing_id }));
    assert_eq!(code, 404);
    assert!(message.contains("not available"), "{message}");
    let (code, _) = error_code(&socket, "attachment_get", json!({ "id": "cc".repeat(32) }));
    assert_eq!(code, 404);

    // Node backend accepts image originals only; a non-image fails clearly.
    let (code, message) = error_code(
        &socket,
        "attachment_put",
        json!({
            "name": "notes.pdf",
            "media_type": "application/pdf",
            "data": base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7"),
        }),
    );
    assert_eq!(code, 415);
    assert!(message.contains("image attachments only"), "{message}");

    {
        let state = fake.state.lock().unwrap();
        assert!(state.prepare_calls >= 1);
        assert!(state.save_calls >= 1);
        assert!(state.open_calls >= 2);
    }
    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn node_settings_create_and_update_match_the_android_format_under_wiki_write_grant() {
    let root = temp_root("settings");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node-settings");
    let wiki = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("wiki");
    write_node_credentials_with_scope(
        &node_dir,
        &fake.socket,
        &format!("read:all write:kind:{wiki}"),
    );
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();
    let template_id = "aa".repeat(32);

    // Android creates the settings Content with `wiki` + `folio-settings`
    // kinds, `wiki.schema = 1`, and `user.daily-template`. The default node
    // grant allows only `wiki`, which must still permit the create because the
    // node Write filter matches any of a Content's kinds.
    let created = ok(
        &socket,
        "create_page",
        json!({
            "title": "Folio 設定",
            "body": "",
            "tags": [],
            "aliases": [],
            "kinds": ["wiki", "folio-settings"],
            "attributes": [
                {"namespace": "wiki", "key": "schema", "value": 1},
                {"namespace": "user", "key": "daily-template", "value": template_id},
            ],
        }),
    );
    assert_eq!(created["title"], "Folio 設定");
    let kinds = created["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Json::as_str)
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"wiki"), "{created}");
    assert!(kinds.contains(&"folio-settings"), "{created}");
    let setting = |result: &Json, namespace: &str, key: &str| {
        result["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| {
                entry["namespace"].as_str() == Some(namespace) && entry["key"].as_str() == Some(key)
            })
            .map(|entry| entry["value"].clone())
    };
    assert_eq!(
        setting(&created, "user", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(setting(&created, "wiki", "schema"), Some(json!(1)));
    let id = created["id"].as_str().unwrap().to_owned();

    // Desktop saves the complete attribute list through update_meta. The
    // Android attributes stay and the new settings key is added.
    let mut desired = created["attributes"].as_array().unwrap().clone();
    desired.push(json!({
        "namespace": "user",
        "key": "new-page-template",
        "value": template_id,
    }));
    let updated = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": created["rev"],
            "attributes": desired,
        }),
    );
    assert_eq!(
        setting(&updated, "user", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(
        setting(&updated, "user", "new-page-template"),
        Some(json!(template_id))
    );
    assert_eq!(setting(&updated, "wiki", "schema"), Some(json!(1)));
    assert_eq!(
        updated["rev"].as_u64(),
        created["rev"].as_u64().map(|rev| rev + 1)
    );

    // A second settings save uses the revision the first update returned.
    let mut desired = updated["attributes"].as_array().unwrap().clone();
    desired.push(json!({
        "namespace": "user",
        "key": "home-sort",
        "value": "linked",
    }));
    let updated = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": updated["rev"],
            "attributes": desired,
        }),
    );
    assert_eq!(
        setting(&updated, "user", "home-sort"),
        Some(json!("linked"))
    );
    assert_eq!(
        setting(&updated, "user", "daily-template"),
        Some(json!(template_id))
    );

    // Consecutive title renames use the revision each earlier write returned.
    let renamed = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": updated["rev"],
            "title": "設定 2",
        }),
    );
    assert_eq!(renamed["title"], "設定 2");
    let renamed = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": renamed["rev"],
            "title": "設定 3",
        }),
    );
    assert_eq!(renamed["title"], "設定 3");
    assert_eq!(
        setting(&renamed, "user", "daily-template"),
        Some(json!(template_id)),
        "a title rename keeps the settings attributes"
    );

    // A body save_batch followed by a title update uses the revision the
    // receipt returned, the same sequence the Desktop save worker runs.
    let body = "# 設定 3\n\nbody";
    let receipt = ok(
        &socket,
        "save_batch",
        json!({
            "request_id": "99".repeat(32),
            "operations": [{
                "id": id,
                "edit_token": renamed["edit_token"],
                "body": body,
            }],
        }),
    );
    let operation = &receipt["operations"][0];
    assert_eq!(operation["status"], "saved");
    let titled = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": operation["rev"],
            "title": "設定 4",
        }),
    );
    assert_eq!(titled["title"], "設定 4");
    assert_eq!(titled["body"], body);
    assert_eq!(
        setting(&titled, "user", "daily-template"),
        Some(json!(template_id))
    );

    let listed = ok(&socket, "list", json!({}));
    let item = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id.as_str())
        .expect("the settings Content is listed");
    assert_eq!(item["title"], "設定 4");
    assert!(
        item["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind == "folio-settings")
    );
    assert_eq!(setting(item, "user", "home-sort"), Some(json!("linked")));

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn node_attachment_put_rejects_bad_descriptors_and_views_and_recovers_committed_saves() {
    let root = temp_root("recovery");
    let node_dir = root.join("node");
    let fake = FakeNode::start("recovery-node");
    write_node_credentials(&node_dir, &fake.socket);
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();

    let png = tiny_png(8, 5);
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    let upload = |name: &str| {
        json!({
            "name": name,
            "media_type": "image/png",
            "data": data,
        })
    };
    let attribute = |content: &Json, key: &str| {
        content["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attribute| attribute["namespace"] == "attachment" && attribute["key"] == key)
            .map(|attribute| attribute["value"].clone())
            .unwrap_or_else(|| panic!("missing attachment.{key}"))
    };

    // A descriptor that names a different Content, alters the metadata, or is
    // not a Create is rejected and never saved.
    for (behavior, check) in [
        (PrepareBehavior::WrongContentId, "descriptor_content_id"),
        (PrepareBehavior::WrongBinding, "descriptor_binding"),
        (PrepareBehavior::EditCommand, "descriptor_command"),
    ] {
        fake.state.lock().unwrap().prepare_behavior = behavior;
        let error = rpc_error(&socket, "attachment_put", upload("bad-descriptor.png"));
        assert_eq!(error["code"], 502, "{error}");
        assert_eq!(error["data"]["type"], "node_validation_failed", "{error}");
        assert_eq!(error["data"]["check"], check, "{error}");
        assert_eq!(error["data"]["retryable"], false, "{error}");
    }
    {
        let state = fake.state.lock().unwrap();
        assert_eq!(state.save_calls, 0, "no descriptor mismatch may reach save");
    }

    // A rejected save leaves only the node's preparation placeholder; the
    // recovery lookup must not adopt it as a committed attachment.
    {
        let mut state = fake.state.lock().unwrap();
        state.prepare_behavior = PrepareBehavior::Normal;
        state.save_behavior = SaveBehavior::FailBeforeCommit;
    }
    let before = ok(&socket, "list", json!({}))["items"]
        .as_array()
        .unwrap()
        .len();
    let error = rpc_error(&socket, "attachment_put", upload("rejected.png"));
    assert_eq!(error["code"], 400, "{error}");
    assert_eq!(error["data"]["type"], "node_request_invalid", "{error}");
    assert_eq!(error["data"]["retryable"], false, "{error}");
    assert_eq!(
        ok(&socket, "list", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        before,
        "a rejected save must not enter the snapshot"
    );

    // A lost save response is recovered through get_view when the node stored
    // the attachment matching the upload.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::LoseResponseAfterCommit;
    let recovered = ok(&socket, "attachment_put", upload("recovered.png"));
    assert_eq!(recovered["type"], "attachment");
    assert_eq!(recovered["title"], "recovered.png");
    assert_eq!(attribute(&recovered, "hash"), json!(sha256_hex(&png)));
    assert_eq!(attribute(&recovered, "width"), json!(8));
    assert_eq!(attribute(&recovered, "height"), json!(5));
    let fetched = ok(&socket, "attachment_get", json!({ "id": recovered["id"] }));
    assert_eq!(
        fetched["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&png)
    );

    // A receipt without a view rebuilds the same Content from the descriptor.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::ViewMissing;
    let rebuilt = ok(&socket, "attachment_put", upload("rebuilt.png"));
    assert_eq!(rebuilt["type"], "attachment");
    assert_eq!(rebuilt["title"], "rebuilt.png");
    assert_eq!(attribute(&rebuilt, "hash"), json!(sha256_hex(&png)));
    assert_eq!(attribute(&rebuilt, "name"), json!("rebuilt.png"));
    assert_eq!(attribute(&rebuilt, "width"), json!(8));
    assert_eq!(attribute(&rebuilt, "height"), json!(5));

    // A view for another Content is rejected and not installed.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::ViewWrongId;
    let before = ok(&socket, "list", json!({}))["items"]
        .as_array()
        .unwrap()
        .len();
    let error = rpc_error(&socket, "attachment_put", upload("wrong-view.png"));
    assert_eq!(error["code"], 502, "{error}");
    assert_eq!(error["data"]["type"], "node_validation_failed", "{error}");
    assert_eq!(error["data"]["check"], "view_content_id", "{error}");
    assert_eq!(error["data"]["retryable"], false, "{error}");
    assert_eq!(
        ok(&socket, "list", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        before,
        "a mismatched view must not enter the snapshot"
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}
