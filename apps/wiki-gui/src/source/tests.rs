use super::*;
use serde_json::json;

#[test]
fn excerpt_of_keeps_the_first_prose_line_without_a_hard_cut() {
    let line = "長い行をカードのフェードで自然に処理するために、ハードカットと省略記号を付けない。";
    let excerpt = excerpt_of(&format!("# 見出し\n\n{line}\n\n次の段落"));
    assert!(excerpt.starts_with(line), "{excerpt}");
    assert!(excerpt.contains("次の段落"), "{excerpt}");
    assert!(!excerpt.contains("見出し"), "{excerpt}");
}

#[test]
fn excerpt_of_joins_bullet_items_without_stopping_at_the_first_line() {
    let body = "- 一つ目の項目\n- 二つ目の項目\n- 三つ目の項目\n";
    let excerpt = excerpt_of(body);
    assert!(excerpt.contains("一つ目の項目"), "{excerpt}");
    assert!(excerpt.contains("二つ目の項目"), "{excerpt}");
    assert!(excerpt.contains("三つ目の項目"), "{excerpt}");
}

#[test]
fn a_409_revision_conflict_parses_the_fields_and_current_revision() {
    // The exact shape `store::save` / `store::update_meta` return.
    let error = json!({
        "code": 409,
        "message": "revision conflict",
        "data": {
            "type": "revision_conflict",
            "id": "p1",
            "provided_rev": 1,
            "current_rev": 7,
            "current_updated_label": "たった今",
            "fields": [
                {"field": {"type": "body"}, "current": "a", "provided": "b"},
                {"field": {"type": "title"}, "current": "x", "provided": "y"},
                {"field": {"type": "unknown"}, "current": 1, "provided": 2},
            ],
            "resolution": "review each field",
            "ancestor_available": false,
        }
    });
    let parsed = SourceError::from_rpc_error(&error);
    assert_eq!(parsed.message(), "revision conflict");
    let conflict = parsed.conflict().expect("a revision conflict");
    assert_eq!(
        conflict.fields,
        vec![ConflictField::Body, ConflictField::Title],
        "known fields in payload order, unknown ones dropped"
    );
    assert_eq!(conflict.current_rev, 7);
    assert_eq!(conflict.updated_label, "たった今");
}

#[test]
fn a_node_save_409_parses_the_singular_field_without_a_current_revision() {
    // The exact shape the node backend's `save_body` returns.
    let error = json!({
        "code": 409,
        "message": "the node Content changed since this snapshot; reload before saving",
        "data": {
            "type": "revision_conflict",
            "id": "p1",
            "field": {"type": "body"},
            "reason": "node body differs from the local snapshot",
            "resolution": "re-open the Content from the node snapshot and merge manually",
        }
    });
    let parsed = SourceError::from_rpc_error(&error);
    let conflict = parsed.conflict().expect("a revision conflict");
    assert_eq!(
        conflict.fields,
        vec![ConflictField::Body],
        "the singular field is read"
    );
    assert_eq!(
        conflict.current_rev, 0,
        "the payload has no current revision"
    );
    assert_eq!(conflict.updated_label, "");
}

#[test]
fn a_409_without_data_is_still_a_conflict() {
    // The node backend's `update_meta` conflict: `RpcError::conflict` with
    // no `data`. It must not read as a generic error, or autosave loops.
    let error = json!({
        "code": 409,
        "message": "the node Content changed since this snapshot",
    });
    let parsed = SourceError::from_rpc_error(&error);
    let conflict = parsed.conflict().expect("a revision conflict");
    assert!(conflict.fields.is_empty());
    assert_eq!(conflict.current_rev, 0);
}

#[test]
fn any_409_is_a_conflict_even_with_an_unexpected_type() {
    // Every `RpcError::conflict` site is a revision/node-change conflict,
    // so an unfamiliar `data.type` must not downgrade it to a plain error.
    let error = json!({
        "code": 409,
        "message": "the node rejected the save",
        "data": {"type": "something_else", "field": {"type": "unknown"}}
    });
    let parsed = SourceError::from_rpc_error(&error);
    let conflict = parsed.conflict().expect("a revision conflict");
    assert!(
        conflict.fields.is_empty(),
        "unknown field types are dropped"
    );
    assert_eq!(parsed.message(), "the node rejected the save");
}

#[test]
fn other_errors_carry_no_conflict() {
    let error = json!({"code": 404, "message": "no such content"});
    let parsed = SourceError::from_rpc_error(&error);
    assert!(parsed.conflict().is_none());
    assert_eq!(parsed.message(), "no such content");
}

#[test]
fn conflict_field_labels_are_the_short_japanese_names() {
    assert_eq!(ConflictField::Body.label(), "本文");
    assert_eq!(ConflictField::Title.label(), "タイトル");
    assert_eq!(ConflictField::Tags.label(), "タグ");
    assert_eq!(ConflictField::Aliases.label(), "別名");
}

#[test]
fn content_attributes_parse_and_expose_attachment_metadata() {
    let content: Content = serde_json::from_value(json!({
        "id": "att-1",
        "type": "attachment",
        "title": "receipt.png",
        "body": "",
        "kinds": ["wiki", "attachment"],
        "attributes": [
            {"namespace": "attachment", "key": "hash", "value": "ab".repeat(32), "future": 1},
            {"namespace": "attachment", "key": "name", "value": "receipt.png"},
            {"namespace": "attachment", "key": "media_type", "value": "image/png"},
            {"namespace": "attachment", "key": "size", "value": 1234},
            {"namespace": "attachment", "key": "width", "value": 320}
        ],
        "rev": 1
    }))
    .expect("content with attributes parses");
    assert_eq!(content.attributes.len(), 5);
    assert_eq!(
        attribute_string(&content.attributes, "attachment", "name").as_deref(),
        Some("receipt.png")
    );
    assert_eq!(
        attribute_string(&content.attributes, "attachment", "size").as_deref(),
        Some("1234")
    );
    assert_eq!(
        attribute(&content.attributes, "attachment", "width"),
        Some(&json!(320))
    );
    let summary = Summary::from(&content);
    assert_eq!(summary.attributes, content.attributes);
    let encoded = serde_json::to_value(&summary).expect("summary serializes");
    assert_eq!(encoded["attributes"][0]["key"], "hash");
    assert_eq!(
        encoded["attributes"][0]["future"],
        json!(1),
        "unknown attribute fields survive a round trip"
    );
}

fn mock_attachment_server(name: &str, data: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = std::env::temp_dir().join(format!(
        "wiki-gui-attachment-{}-{name}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind mock socket");
    let socket = path.to_string_lossy().into_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut line = String::new();
        BufReader::new(stream.try_clone().expect("clone stream"))
            .read_line(&mut line)
            .expect("read request");
        use base64::Engine as _;
        let response = json!({
            "id": 1,
            "result": {
                "id": "att-1",
                "data": base64::engine::general_purpose::STANDARD.encode(data),
            }
        });
        let mut bytes = serde_json::to_vec(&response).expect("response serializes");
        bytes.push(b'\n');
        stream.write_all(&bytes).expect("write response");
    });
    (socket, handle)
}

fn mock_sequence_server(
    name: &str,
    responses: Vec<Value>,
) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = std::env::temp_dir().join(format!(
        "wiki-gui-sequence-{}-{name}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind mock socket");
    let socket = path.to_string_lossy().into_owned();
    let handle = std::thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut line = String::new();
            BufReader::new(stream.try_clone().expect("clone stream"))
                .read_line(&mut line)
                .expect("read request");
            let mut bytes = serde_json::to_vec(&response).expect("response serializes");
            bytes.push(b'\n');
            stream.write_all(&bytes).expect("write response");
        }
    });
    (socket, handle)
}

fn attachment_workspace_value(id: &str, hash: Option<&str>) -> Value {
    let attributes = hash
        .map(|hash| {
            vec![json!({
                "namespace": "attachment",
                "key": "hash",
                "value": hash,
            })]
        })
        .unwrap_or_default();
    json!({
        "page": {
            "id": id,
            "type": "attachment",
            "title": "receipt.png",
            "body": "",
            "kinds": ["wiki", "attachment"],
            "attributes": attributes,
            "rev": 1
        }
    })
}

#[test]
fn workspace_of_a_missing_attachment_keeps_metadata_and_records_missing() {
    let hash = "ab".repeat(32);
    let (socket, handle) = mock_sequence_server(
        "attachment-workspace-missing",
        vec![
            json!({"id": 1, "result": attachment_workspace_value("att-1", Some(&hash))}),
            json!({"id": 1, "error": {"code": 404, "message": "not found"}}),
        ],
    );
    let source = test_local_source(&socket);
    let workspace = source
        .workspace("att-1")
        .expect("a missing original keeps the metadata");
    assert_eq!(workspace.page.id, "att-1");
    let failure = source
        .attachment_failure("att-1", &hash)
        .expect("missing state recorded");
    assert!(failure.is_missing(), "{failure:?}");
    assert_eq!(source.status.get(), Source::Server);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn workspace_keeps_a_transient_attachment_failure_retryable() {
    let hash = "cd".repeat(32);
    let (socket, handle) = mock_sequence_server(
        "attachment-workspace-transient",
        vec![
            json!({"id": 1, "result": attachment_workspace_value("att-1", Some(&hash))}),
            json!({"id": 1, "error": {"code": 503, "message": "node unreachable"}}),
        ],
    );
    let source = test_local_source(&socket);
    let workspace = source
        .workspace("att-1")
        .expect("transient failure retries");
    assert_eq!(workspace.page.id, "att-1");
    let failure = source
        .attachment_failure("att-1", &hash)
        .expect("transient state recorded");
    assert!(failure.is_transient(), "{failure:?}");
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn workspace_prefetches_a_present_attachment_and_uses_the_cache() {
    use base64::Engine as _;

    let data = b"present attachment".to_vec();
    let hash = sha256_hex(&data);
    let (socket, handle) = mock_sequence_server(
        "attachment-workspace-present",
        vec![
            json!({"id": 1, "result": attachment_workspace_value("att-1", Some(&hash))}),
            json!({"id": 1, "result": {
                "id": "att-1",
                "data": base64::engine::general_purpose::STANDARD.encode(&data),
            }}),
        ],
    );
    let source = test_local_source(&socket);
    let workspace = source.workspace("att-1").expect("workspace loads");
    assert_eq!(workspace.page.id, "att-1");
    assert_eq!(source.attachment_get("att-1", &hash).unwrap(), data);
    assert!(source.attachment_failure("att-1", &hash).is_none());
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn workspace_attachment_without_a_reference_is_missing() {
    let (socket, handle) = mock_sequence_server(
        "attachment-workspace-no-hash",
        vec![json!({"id": 1, "result": attachment_workspace_value("att-1", None)})],
    );
    let source = test_local_source(&socket);
    let workspace = source
        .workspace("att-1")
        .expect("no attachment.hash still loads metadata");
    assert_eq!(workspace.page.id, "att-1");
    let failure = source
        .attachment_failure("att-1", "")
        .expect("missing reference recorded");
    assert!(failure.is_missing(), "{failure:?}");
    assert!(failure.message().contains("attachment.hash"), "{failure:?}");
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

fn test_local_source(socket: &str) -> LocalSource {
    LocalSource {
        snapshot: false,
        cache: RefCell::new(CacheFile::default()),
        attachment_cache: RefCell::new(BTreeMap::new()),
        attachment_clock: Cell::new(0),
        attachment_failures: RefCell::new(BTreeMap::new()),
        interpreter: Arc::new(RpcInterpreterTransport::new(socket.to_owned())),
        socket: socket.to_owned(),
        status: Cell::new(Source::Server),
    }
}

fn mock_save_server(name: &str, response: Value) -> (String, std::thread::JoinHandle<Value>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path =
        std::env::temp_dir().join(format!("wiki-gui-save-{}-{name}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind mock socket");
    let socket = path.to_string_lossy().into_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut line = String::new();
        BufReader::new(stream.try_clone().expect("clone stream"))
            .read_line(&mut line)
            .expect("read request");
        let request: Value = serde_json::from_str(&line).expect("request json");
        let response = json!({"id": 1, "result": response});
        let mut bytes = serde_json::to_vec(&response).expect("response serializes");
        bytes.push(b'\n');
        stream.write_all(&bytes).expect("write response");
        request
    });
    (socket, handle)
}

fn mock_error_server(
    name: &str,
    code: i64,
    message: &str,
) -> (String, std::thread::JoinHandle<Value>) {
    mock_error_server_with_data(name, code, message, None)
}

fn mock_error_server_with_data(
    name: &str,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> (String, std::thread::JoinHandle<Value>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path =
        std::env::temp_dir().join(format!("wiki-gui-error-{}-{name}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind mock socket");
    let socket = path.to_string_lossy().into_owned();
    let message = message.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut line = String::new();
        BufReader::new(stream.try_clone().expect("clone stream"))
            .read_line(&mut line)
            .expect("read request");
        let request: Value = serde_json::from_str(&line).expect("request json");
        let mut error = json!({"code": code, "message": message});
        if let Some(data) = data {
            error["data"] = data;
        }
        let response = json!({"id": 1, "error": error});
        let mut bytes = serde_json::to_vec(&response).expect("response serializes");
        bytes.push(b'\n');
        stream.write_all(&bytes).expect("write response");
        request
    });
    (socket, handle)
}

#[test]
fn a_workspace_server_error_does_not_mark_the_source_offline() {
    let (socket, handle) = mock_error_server("missing-workspace", 404, "not found");
    let source = test_local_source(&socket);
    let error = source
        .fresh_workspace("missing")
        .expect_err("404 workspace");
    assert_eq!(error.message, "not found");
    assert!(
        !error.affects_status,
        "a JSON-RPC error from a healthy server is not a connection failure"
    );
    assert_eq!(
        source.status.get(),
        Source::Server,
        "a server error keeps the connection healthy"
    );
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);

    let source = test_local_source("/nonexistent/wiki-audit-basis.sock");
    let error = source
        .fresh_workspace("p1")
        .expect_err("a missing socket is a transport failure");
    assert!(error.affects_status);
    assert_ne!(source.status.get(), Source::Server);
}

#[test]
fn save_plan_uses_the_new_contract_and_parses_the_receipt() {
    let request_id = "11".repeat(32);
    let token = "22".repeat(32);
    let update_id = "33".repeat(32);
    let response = json!({
        "request_id": request_id,
        "sequence": 9,
        "operations": [{
            "id": "p1",
            "status": "saved",
            "rev": 2,
            "update_id": update_id,
            "body_update_id": update_id,
            "edit_token": token,
            "updated_at": 7,
            "conflicts": [],
            "conflicts_omitted": false,
            "deletion_conflict": false,
        }]
    });
    let (socket, handle) = mock_save_server("contract", response);
    let source = test_local_source(&socket);
    let plan = WritePlan {
        request_id: request_id.clone(),
        operations: vec![crate::write::WriteOperation {
            id: "p1".to_owned(),
            basis: crate::write::WriteBasis {
                edit_token: "old".to_owned(),
                update_id: String::new(),
                body_update_id: None,
            },
            body: "next body".to_owned(),
            revision: 1,
        }],
    };
    let receipt = source.save_plan(&plan).expect("receipt");
    assert_eq!(receipt.sequence, 9);
    assert_eq!(receipt.operations[0].edit_token, token);
    assert_eq!(
        receipt.operations[0].body_update_id.as_deref(),
        Some(update_id.as_str())
    );
    assert_eq!(
        receipt.operations[0].stored_body.as_deref(),
        Some("next body\n")
    );
    let request = handle.join().expect("mock server");
    assert_eq!(request["method"], "save");
    assert_eq!(request["params"]["request_id"], request_id);
    assert_eq!(request["params"]["edit_token"], "old");
    assert_eq!(request["params"]["body"], "next body");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn save_receipt_keeps_the_servers_actual_stored_body() {
    let request_id = "44".repeat(32);
    let token = "55".repeat(32);
    let update_id = "66".repeat(32);
    let response = json!({
        "request_id": request_id,
        "sequence": 10,
        "operations": [{
            "id": "p1",
            "status": "saved",
            "rev": 2,
            "update_id": update_id,
            "body_update_id": update_id,
            "edit_token": token,
            "updated_at": 8,
            "conflicts": [],
            "conflicts_omitted": false,
            "deletion_conflict": false,
            "stored_body": "server stored body\n",
        }]
    });
    let (socket, handle) = mock_save_server("stored-body", response);
    let source = test_local_source(&socket);
    let plan = WritePlan {
        request_id,
        operations: vec![crate::write::WriteOperation {
            id: "p1".to_owned(),
            basis: crate::write::WriteBasis {
                edit_token: "old".to_owned(),
                update_id: String::new(),
                body_update_id: None,
            },
            body: "next body".to_owned(),
            revision: 1,
        }],
    };
    let receipt = source.save_plan(&plan).expect("receipt");
    assert_eq!(
        receipt.operations[0].stored_body.as_deref(),
        Some("server stored body\n"),
        "the server's stored body wins over the client's normalize_body result"
    );
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn attachment_get_rejects_bytes_that_do_not_match_the_content_hash() {
    let (socket, handle) = mock_attachment_server("mismatch", b"actual".to_vec());
    let source = test_local_source(&socket);
    let error = source
        .attachment_get("att-1", &"00".repeat(32))
        .expect_err("mismatched bytes are rejected");
    assert!(error.contains("hash"), "{error}");
    assert!(
        source.attachment_cache.borrow().is_empty(),
        "mismatched bytes are not cached"
    );
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn attachment_get_caches_only_bytes_that_match_the_content_hash() {
    let data = b"verified bytes".to_vec();
    let hash = sha256_hex(&data);
    let (socket, handle) = mock_attachment_server("verified", data.clone());
    let source = test_local_source(&socket);
    // The mock accepts one connection; the second read must come from cache.
    assert_eq!(source.attachment_get("att-1", &hash).unwrap(), data);
    assert_eq!(source.attachment_get("att-1", &hash).unwrap(), data);
    assert_eq!(source.attachment_cache.borrow().len(), 1);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn attachment_get_records_missing_and_unsupported_failures_without_going_offline() {
    let hash = "11".repeat(32);
    let (socket, handle) = mock_error_server("attachment-missing", 404, "not found");
    let source = test_local_source(&socket);
    let error = source
        .attachment_get("att-1", &hash)
        .expect_err("404 original");
    assert!(error.contains("見つかりません"), "{error}");
    let failure = source
        .attachment_failure("att-1", &hash)
        .expect("missing state recorded");
    assert!(failure.is_missing(), "{failure:?}");
    assert!(!failure.is_transient(), "{failure:?}");
    assert_eq!(source.status.get(), Source::Server);
    assert!(source.attachment_cache.borrow().is_empty());
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);

    let (socket, handle) = mock_error_server("attachment-unsupported", 501, "not implemented");
    let source = test_local_source(&socket);
    let error = source
        .attachment_get("att-1", &hash)
        .expect_err("501 attachment");
    assert!(error.contains("対応していません"), "{error}");
    assert!(matches!(
        source.attachment_failure("att-1", &hash),
        Some(AttachmentFailure::Unsupported(_))
    ));
    assert_eq!(source.status.get(), Source::Server);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn attachment_transport_failure_is_distinct_from_a_missing_original() {
    let source = test_local_source("/nonexistent/wiki-attachment-source.sock");
    let error = source
        .attachment_get("att-1", &"22".repeat(32))
        .expect_err("transport failure");
    assert!(error.contains("添付を取得できません"), "{error}");
    let failure = source
        .attachment_failure("att-1", &"22".repeat(32))
        .expect("transport state recorded");
    assert!(failure.is_transient(), "{failure:?}");
    assert!(!failure.is_missing(), "{failure:?}");
    assert_ne!(source.status.get(), Source::Server);
}

#[test]
fn attachment_failures_respect_the_servers_transient_flag() {
    for (code, transient, expect_transient) in
        [(502, false, false), (503, true, true), (429, true, true)]
    {
        let hash = format!("{code:032x}");
        let (socket, handle) = mock_error_server_with_data(
            &format!("attachment-flag-{code}"),
            code,
            "node failure",
            Some(json!({"transient": transient})),
        );
        let source = test_local_source(&socket);
        let _ = source.attachment_get("att-1", &hash);
        let failure = source
            .attachment_failure("att-1", &hash)
            .expect("failure recorded");
        assert_eq!(
            failure.is_transient(),
            expect_transient,
            "{code}: {failure:?}"
        );
        if expect_transient {
            assert!(
                matches!(failure, AttachmentFailure::Unavailable(_)),
                "{code}: {failure:?}"
            );
        } else {
            assert!(
                matches!(failure, AttachmentFailure::Rejected(_)),
                "{code}: {failure:?}"
            );
        }
        assert_eq!(source.status.get(), Source::Server);
        handle.join().expect("mock server");
        let _ = std::fs::remove_file(socket);
    }
}

fn mock_interpreter_server(
    name: &str,
    connections: usize,
    handler: impl Fn(usize, &Value) -> Value + Send + 'static,
) -> (String, Arc<Mutex<Vec<Value>>>, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = std::env::temp_dir().join(format!(
        "wiki-gui-interpreter-{}-{name}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind mock socket");
    let socket = path.to_string_lossy().into_owned();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let handle = std::thread::spawn(move || {
        for index in 0..connections {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut line = String::new();
            BufReader::new(stream.try_clone().expect("clone stream"))
                .read_line(&mut line)
                .expect("read request");
            let request: Value = serde_json::from_str(&line).expect("request json");
            recorded.lock().unwrap().push(request.clone());
            let response = handler(index, &request);
            let mut bytes = serde_json::to_vec(&response).expect("response serializes");
            bytes.push(b'\n');
            stream.write_all(&bytes).expect("write response");
        }
    });
    (socket, requests, handle)
}

fn provider_description(name: &str, digest: &str) -> Value {
    json!({
        "provider_id": "ab".repeat(32),
        "owner_app_id": "00".repeat(32),
        "owner_app_name": "wiki-server",
        "name": name,
        "contract_version": 2,
        "title": "Wiki Backlinks",
        "description": "Return backlinks",
        "reads": ["wiki"],
        "manifest_digest": digest,
        "status": "approved",
        "connected": true,
        "max_concurrency": 8,
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"},
        "examples": [],
        "runtime": {"kind": "external_process"},
        "approved_at": "2026-12-30T00:00:00Z"
    })
}

fn ok_call_response(invocation_id: &str, digest: &str, displays: Value) -> Value {
    json!({
        "invocation_id": invocation_id,
        "provider_id": "ab".repeat(32),
        "manifest_digest": digest,
        "status": "ok",
        "data": {"pages": []},
        "displays": displays,
        "partial": true,
        "watermark": "w1"
    })
}

fn rpc_error(code: i64, contract_code: &str, transient: bool) -> Value {
    json!({
        "id": 1,
        "error": {
            "code": code,
            "message": format!("{contract_code} message"),
            "data": {
                "code": contract_code,
                "status": code,
                "retryable": transient,
                "transient": transient
            }
        }
    })
}

#[test]
fn interpreter_call_pins_provider_and_sends_displays() {
    use base64::Engine as _;

    let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAEElEQVR4nGP4z8AARww4OQD1MQv1NXv7ggAAAABJRU5ErkJggg==";
    let digest = "cd".repeat(32);
    let invocation_id = "ef".repeat(32);
    let digest_for_handler = digest.clone();
    let invocation_for_handler = invocation_id.clone();
    let response_displays = json!([
        {"media_type": "text/plain", "text": "plain"},
        {"media_type": "text/markdown", "text": "- [[Page A]]"},
        {
            "media_type": "image/png",
            "encoding": "base64",
            "data": png,
            "alt": "graph"
        }
    ]);
    let (socket, requests, handle) =
        mock_interpreter_server("call-pins", 2, move |index, request| match index {
            0 => {
                assert_eq!(request["method"], "interpreter-describe");
                assert_eq!(request["params"]["name"], "wiki/links");
                json!({"id": 1, "result": provider_description("wiki/links", &digest_for_handler)})
            }
            _ => {
                assert_eq!(request["method"], "interpreter-call");
                assert_eq!(request["params"]["provider"], "wiki/links");
                assert_eq!(request["params"]["provider_id"], "ab".repeat(32));
                assert_eq!(request["params"]["manifest_digest"], digest_for_handler);
                assert_eq!(request["params"]["invocation_id"], invocation_for_handler);
                assert_eq!(request["params"]["input"], json!({"id": "p1"}));
                assert_eq!(request["params"]["no_cache"], true);
                json!({
                    "id": 1,
                    "result": ok_call_response(
                        &invocation_for_handler,
                        &digest_for_handler,
                        response_displays.clone()
                    )
                })
            }
        });
    let source = test_local_source(&socket);
    let result = source
        .interpreter_call(&InterpreterCallRequest {
            invocation_id: invocation_id.clone(),
            provider: "wiki/links".to_owned(),
            input: json!({"id": "p1"}),
            no_cache: true,
        })
        .expect("call succeeds");
    assert_eq!(result.invocation_id, invocation_id);
    assert_eq!(result.provider_id, "ab".repeat(32));
    assert_eq!(result.manifest_digest, digest);
    assert!(result.partial);
    assert_eq!(result.watermark.as_deref(), Some("w1"));
    assert_eq!(result.data, json!({"pages": []}));
    assert_eq!(result.displays.len(), 3, "{:?}", result.displays);
    assert!(matches!(
        &result.displays[0],
        InterpreterDisplay::Text { media_type, text }
            if media_type == "text/plain" && text == "plain"
    ));
    assert!(matches!(
        &result.displays[1],
        InterpreterDisplay::Text { media_type, text }
            if media_type == "text/markdown" && text == "- [[Page A]]"
    ));
    match &result.displays[2] {
        InterpreterDisplay::Image {
            media_type,
            bytes,
            alt,
        } => {
            assert_eq!(media_type, "image/png");
            assert_eq!(
                bytes.as_ref(),
                base64::engine::general_purpose::STANDARD
                    .decode(png)
                    .unwrap()
                    .as_slice()
            );
            assert_eq!(alt.as_deref(), Some("graph"));
        }
        other => panic!("expected decoded image, got {other:?}"),
    }
    assert_eq!(requests.lock().unwrap().len(), 2);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_call_with_empty_displays_keeps_data_for_the_fallback() {
    let digest = "cd".repeat(32);
    let (socket, _requests, handle) = mock_interpreter_server(
        "call-empty-displays",
        2,
        move |index, _request| match index {
            0 => json!({"id": 1, "result": provider_description("wiki/links", &digest)}),
            _ => json!({
                "id": 1,
                "result": {
                    "invocation_id": "ef".repeat(32),
                    "provider_id": "ab".repeat(32),
                    "manifest_digest": digest,
                    "status": "ok",
                    "data": {"pages": [{"id": "p2"}]},
                    "displays": []
                }
            }),
        },
    );
    let source = test_local_source(&socket);
    let result = source
        .interpreter_call(&InterpreterCallRequest {
            invocation_id: "ef".repeat(32),
            provider: "wiki/links".to_owned(),
            input: json!({"id": "p1"}),
            no_cache: false,
        })
        .expect("call succeeds");
    assert!(result.displays.is_empty());
    assert_eq!(result.data, json!({"pages": [{"id": "p2"}]}));
    assert!(!result.partial);
    assert!(result.watermark.is_none());
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_mismatch_refreshes_describe_and_uses_the_new_digest() {
    let old_digest = "11".repeat(32);
    let new_digest = "22".repeat(32);
    let old_digest_for_handler = old_digest.clone();
    let new_digest_for_handler = new_digest.clone();
    let (socket, requests, handle) = mock_interpreter_server(
        "mismatch",
        4,
        move |index, request| match index {
            0 => {
                assert_eq!(request["method"], "interpreter-describe");
                json!({"id": 1, "result": provider_description("wiki/links", &old_digest_for_handler)})
            }
            1 => {
                assert_eq!(request["method"], "interpreter-call");
                assert_eq!(request["params"]["manifest_digest"], old_digest_for_handler);
                rpc_error(409, "interpreter_mismatch", false)
            }
            2 => {
                assert_eq!(request["method"], "interpreter-describe");
                json!({"id": 1, "result": provider_description("wiki/links", &new_digest_for_handler)})
            }
            _ => {
                assert_eq!(request["method"], "interpreter-call");
                assert_eq!(request["params"]["manifest_digest"], new_digest_for_handler);
                json!({
                    "id": 1,
                    "result": ok_call_response(
                        &"ef".repeat(32),
                        &new_digest_for_handler,
                        json!([{"media_type": "text/plain", "text": "fresh"}])
                    )
                })
            }
        },
    );
    let source = test_local_source(&socket);
    let request = InterpreterCallRequest {
        invocation_id: "ef".repeat(32),
        provider: "wiki/links".to_owned(),
        input: json!({"id": "p1"}),
        no_cache: false,
    };
    let error = source
        .interpreter_call(&request)
        .expect_err("the first call is a mismatch");
    assert!(
        matches!(
            error,
            InterpreterCallError::Mismatch {
                code: Some(409),
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        3,
        "describe is fetched again after the mismatch"
    );
    let result = source
        .interpreter_call(&request)
        .expect("the next call uses the refreshed digest");
    assert_eq!(result.manifest_digest, new_digest);
    assert_eq!(requests.lock().unwrap().len(), 4);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_cancelled_is_natural_and_cancel_uses_another_connection() {
    let digest = "cd".repeat(32);
    let invocation_id = "ef".repeat(32);
    let invocation_for_handler = invocation_id.clone();
    let (socket, requests, handle) =
        mock_interpreter_server("cancelled", 3, move |index, request| match index {
            0 => json!({"id": 1, "result": provider_description("wiki/links", &digest)}),
            1 => {
                assert_eq!(request["method"], "interpreter-call");
                rpc_error(409, "interpreter_cancelled", false)
            }
            _ => {
                assert_eq!(request["method"], "interpreter-cancel");
                assert_eq!(request["params"]["invocation_id"], invocation_for_handler);
                json!({"id": 1, "result": {"cancelled": true}})
            }
        });
    let source = test_local_source(&socket);
    let error = source
        .interpreter_call(&InterpreterCallRequest {
            invocation_id: invocation_id.clone(),
            provider: "wiki/links".to_owned(),
            input: json!({"id": "p1"}),
            no_cache: false,
        })
        .expect_err("cancelled call");
    assert_eq!(error, InterpreterCallError::Cancelled);
    source
        .interpreter_cancel(&invocation_id)
        .expect("cancel succeeds");
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["method"], "interpreter-cancel");
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_call_falls_back_to_local_provider_call_when_unsupported() {
    let (socket, requests, handle) =
        mock_interpreter_server("fallback", 2, move |index, request| match index {
            0 => {
                assert_eq!(request["method"], "interpreter-describe");
                json!({
                    "id": 1,
                    "error": {
                        "code": 501,
                        "message": "Interpreter RPC requires a node-backed wiki-server"
                    }
                })
            }
            _ => {
                assert_eq!(request["method"], "provider_call");
                assert_eq!(request["params"]["name"], "wiki/transclude");
                assert_eq!(request["params"]["id"], "p1");
                assert_eq!(request["params"]["depth"], 3);
                assert!(
                    request["params"].get("args").is_none(),
                    "the legacy field is not invented"
                );
                json!({
                    "id": 1,
                    "result": {
                        "status": "ok",
                        "display": "expanded",
                        "media_type": "text/markdown",
                        "displays": [
                            {"media_type": "text/markdown", "text": "expanded"}
                        ],
                        "data": {"body": "expanded"},
                        "partial": false
                    }
                })
            }
        });
    let source = test_local_source(&socket);
    let result = source
        .interpreter_call(&InterpreterCallRequest {
            invocation_id: "ef".repeat(32),
            provider: "wiki/transclude".to_owned(),
            input: json!({"id": "p1", "depth": 3}),
            no_cache: false,
        })
        .expect("legacy fallback succeeds");
    assert_eq!(result.displays.len(), 1);
    assert!(matches!(
        &result.displays[0],
        InterpreterDisplay::Text { media_type, text }
            if media_type == "text/markdown" && text == "expanded"
    ));
    assert_eq!(result.data, json!({"body": "expanded"}));
    assert_eq!(requests.lock().unwrap().len(), 2);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_call_legacy_fallback_forwards_the_whole_parsed_input() {
    let (socket, requests, handle) = mock_interpreter_server(
        "fallback-full-input",
        2,
        move |index, request| match index {
            0 => {
                assert_eq!(request["method"], "interpreter-describe");
                json!({
                    "id": 1,
                    "error": {
                        "code": 501,
                        "message": "Interpreter RPC requires a node-backed wiki-server"
                    }
                })
            }
            _ => {
                assert_eq!(request["method"], "provider_call");
                assert_eq!(request["params"]["name"], "wiki/links");
                assert_eq!(request["params"]["id"], "p1");
                assert_eq!(
                    request["params"]["include"],
                    json!(["backlinks", "two_hop"])
                );
                assert_eq!(request["params"]["limit"], 5);
                json!({
                    "id": 1,
                    "result": {
                        "status": "ok",
                        "display": "links",
                        "media_type": "text/markdown",
                        "displays": [
                            {"media_type": "text/markdown", "text": "links"}
                        ],
                        "data": {"id": "p1"},
                        "partial": true
                    }
                })
            }
        },
    );
    let source = test_local_source(&socket);
    let result = source
        .interpreter_call(&InterpreterCallRequest {
            invocation_id: "ef".repeat(32),
            provider: "wiki/links".to_owned(),
            input: json!({
                "id": "p1",
                "include": ["backlinks", "two_hop"],
                "limit": 5
            }),
            no_cache: false,
        })
        .expect("legacy fallback succeeds");
    assert_eq!(result.displays.len(), 1);
    assert!(result.partial);
    assert_eq!(requests.lock().unwrap().len(), 2);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn interpreter_list_and_watch_round_trip() {
    let epoch = "aa".repeat(32);
    let epoch_for_handler = epoch.clone();
    let (socket, requests, handle) =
        mock_interpreter_server("list-watch", 2, move |index, request| match index {
            0 => {
                assert_eq!(request["method"], "interpreter-list");
                json!({
                    "id": 1,
                    "result": {
                        "watch_epoch": epoch_for_handler,
                        "sequence": "4",
                        "providers": [provider_description("wiki/links", &"cd".repeat(32))]
                    }
                })
            }
            _ => {
                assert_eq!(request["method"], "interpreter-watch");
                assert_eq!(request["params"]["watch_epoch"], epoch_for_handler);
                assert_eq!(request["params"]["since_sequence"], "4");
                assert_eq!(request["params"]["wait_ms"], 20000);
                json!({
                    "id": 1,
                    "result": {
                        "reset_required": false,
                        "watch_epoch": epoch_for_handler,
                        "sequence": "5",
                        "changed": true
                    }
                })
            }
        });
    let source = test_local_source(&socket);
    let list = source.interpreter_list().expect("list succeeds");
    assert_eq!(list.watch_epoch, epoch);
    assert_eq!(list.sequence, "4");
    assert_eq!(list.providers.len(), 1);
    assert_eq!(list.providers[0].name, "wiki/links");
    assert_eq!(list.providers[0].manifest_digest, "cd".repeat(32));
    assert!(list.providers[0].connected);
    assert_eq!(
        list.providers[0].input_schema,
        Some(json!({"type": "object"}))
    );
    let watch = source
        .interpreter_watch(&InterpreterWatchRequest {
            watch_epoch: epoch.clone(),
            since_sequence: "4".to_owned(),
            wait_ms: Some(20_000),
        })
        .expect("watch succeeds");
    assert!(!watch.reset_required);
    assert!(watch.changed);
    assert_eq!(watch.sequence, "5");
    assert_eq!(requests.lock().unwrap().len(), 2);
    handle.join().expect("mock server");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn malformed_displays_fall_back_without_panicking() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAEElEQVR4nGP4z8AARww4OQD1MQv1NXv7ggAAAABJRU5ErkJggg==";
    let displays = parse_interpreter_displays(Some(&json!([
        {"media_type": "text/plain", "text": "plain"},
        {"media_type": "text/markdown", "text": "# md"},
        {"media_type": "image/png", "encoding": "base64", "data": png, "alt": "ok"},
        {"media_type": "image/png", "encoding": "base64", "data": "!!!not base64!!!"},
        {"media_type": "text/html", "text": "<script>alert(1)</script>"},
        {"media_type": "text/plain"},
        {"media_type": "image/webp", "encoding": "raw", "data": "abc"},
        {"media_type": "image/jpeg", "encoding": "base64", "data": ""}
    ])));
    assert_eq!(displays.len(), 8);
    assert!(matches!(displays[0], InterpreterDisplay::Text { .. }));
    assert!(matches!(displays[1], InterpreterDisplay::Text { .. }));
    assert!(matches!(displays[2], InterpreterDisplay::Image { .. }));
    assert!(matches!(displays[3], InterpreterDisplay::Fallback { .. }));
    assert!(matches!(
        &displays[4],
        InterpreterDisplay::Fallback { media_type, text }
            if media_type == "text/html" && text == "<script>alert(1)</script>"
    ));
    assert!(matches!(displays[5], InterpreterDisplay::Fallback { .. }));
    assert!(matches!(displays[6], InterpreterDisplay::Fallback { .. }));
    assert!(matches!(displays[7], InterpreterDisplay::Fallback { .. }));
}

#[test]
fn displays_are_capped_at_max_displays_with_an_explicit_fallback() {
    let items: Vec<Value> = (0..(MAX_DISPLAYS + 4))
        .map(|index| json!({"media_type": "text/plain", "text": format!("row {index}")}))
        .collect();
    let displays = parse_interpreter_displays(Some(&Value::Array(items)));
    assert_eq!(MAX_DISPLAYS, 16);
    assert_eq!(displays.len(), MAX_DISPLAYS + 1);
    assert!(
        displays[..MAX_DISPLAYS]
            .iter()
            .all(|display| matches!(display, InterpreterDisplay::Text { .. }))
    );
    assert!(matches!(
        &displays[MAX_DISPLAYS],
        InterpreterDisplay::Fallback { media_type, text }
            if media_type.is_empty() && text.contains("16")
    ));
}

#[test]
fn oversized_display_prose_falls_back_instead_of_truncating() {
    let too_long = "a".repeat(MAX_INTERPRETER_DISPLAY_TEXT_BYTES + 1);
    let too_many_lines = vec!["line"; MAX_INTERPRETER_DISPLAY_TEXT_LINES + 1].join("\n");
    let displays = parse_interpreter_displays(Some(&json!([
        {"media_type": "text/plain", "text": too_long},
        {"media_type": "text/markdown", "text": too_many_lines},
        {"media_type": "text/plain", "text": "fine"}
    ])));
    assert!(matches!(
        &displays[0],
        InterpreterDisplay::Fallback { text, .. } if text == "本文が大きすぎます"
    ));
    assert!(matches!(
        &displays[1],
        InterpreterDisplay::Fallback { text, .. } if text == "本文の行数が多すぎます"
    ));
    assert!(matches!(&displays[2], InterpreterDisplay::Text { text, .. } if text == "fine"));
}

#[test]
fn total_display_prose_budget_is_enforced() {
    let chunk = "b".repeat(MAX_INTERPRETER_DISPLAY_TEXT_BYTES);
    let items: Vec<Value> = (0..5)
        .map(|_| json!({"media_type": "text/plain", "text": chunk}))
        .collect();
    let displays = parse_interpreter_displays(Some(&Value::Array(items)));
    assert_eq!(displays.len(), 5);
    assert!(
        displays[..4]
            .iter()
            .all(|display| matches!(display, InterpreterDisplay::Text { .. }))
    );
    assert!(matches!(
        &displays[4],
        InterpreterDisplay::Fallback { text, .. } if text == "表示の合計が大きすぎます"
    ));
}

#[test]
fn oversized_base64_image_is_rejected_before_decode() {
    // Invalid base64, but far past the pre-decode size cap: the fallback
    // proves the decoder was not asked to interpret the huge string.
    let huge = "!".repeat(MAX_INTERPRETER_BASE64_CHARS + 1);
    let displays = parse_interpreter_displays(Some(&json!([
        {"media_type": "image/png", "encoding": "base64", "data": huge}
    ])));
    assert!(matches!(
        &displays[0],
        InterpreterDisplay::Fallback { text, .. } if text == "画像が大きすぎます"
    ));
}

#[test]
fn total_decoded_image_budget_rejects_further_images() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAEElEQVR4nGP4z8AARww4OQD1MQv1NXv7ggAAAABJRU5ErkJggg==";
    use base64::Engine as _;
    let decoded_len = base64::engine::general_purpose::STANDARD
        .decode(png)
        .expect("fixture png")
        .len();
    let value = json!([
        {"media_type": "image/png", "encoding": "base64", "data": png},
        {"media_type": "image/png", "encoding": "base64", "data": png}
    ]);
    let displays = parse_interpreter_displays_with_limits(Some(&value), 1024, decoded_len + 2);
    assert!(matches!(&displays[0], InterpreterDisplay::Image { .. }));
    assert!(matches!(
        &displays[1],
        InterpreterDisplay::Fallback { text, .. } if text == "画像が大きすぎます"
    ));
}

#[test]
fn contract_error_codes_map_to_distinct_states() {
    let rpc = |code: i64, contract_code: &str, affects_status: bool| InterpreterRpcError {
        code: Some(code),
        contract_code: contract_code.to_owned(),
        message: "message".to_owned(),
        affects_status,
    };
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(503, "interpreter_unavailable", false)),
        InterpreterCallError::Unavailable {
            transport: false,
            ..
        }
    ));
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(503, "interpreter_buffer_exhausted", false)),
        InterpreterCallError::Failed { code: Some(503), contract_code, .. }
            if contract_code == "interpreter_buffer_exhausted"
    ));
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(502, "interpreter_invalid_response", false)),
        InterpreterCallError::Failed { code: Some(502), contract_code, .. }
            if contract_code == "interpreter_invalid_response"
    ));
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(429, "interpreter_capacity", false)),
        InterpreterCallError::Failed { code: Some(429), contract_code, .. }
            if contract_code == "interpreter_capacity"
    ));
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(504, "interpreter_timeout", false)),
        InterpreterCallError::Failed { code: Some(504), contract_code, .. }
            if contract_code == "interpreter_timeout"
    ));
    assert!(matches!(
        InterpreterCallError::from_rpc(rpc(0, "interpreter_error", true)),
        InterpreterCallError::Unavailable {
            transport: true,
            ..
        }
    ));
}

#[test]
fn attachment_failures_evict_the_least_recently_used_entry() {
    let source = test_local_source("unused");
    for index in 0..(MAX_ATTACHMENT_CACHE_ENTRIES + 2) {
        source.record_attachment_failure(
            &format!("att-{index:02}"),
            "hash",
            AttachmentFailure::Missing(format!("missing {index}")),
        );
    }
    assert_eq!(
        source.attachment_failures.borrow().len(),
        MAX_ATTACHMENT_CACHE_ENTRIES
    );
    let newest = format!("att-{:02}", MAX_ATTACHMENT_CACHE_ENTRIES + 1);
    assert!(
        source.attachment_failure(&newest, "hash").is_some(),
        "the entry just recorded survives eviction"
    );
    assert!(
        source.attachment_failure("att-00", "hash").is_none(),
        "the oldest entry is evicted"
    );
    // Touching an entry refreshes it before the next insert evicts.
    assert!(source.attachment_failure("att-02", "hash").is_some());
    source.record_attachment_failure(
        "att-new",
        "hash",
        AttachmentFailure::Missing("missing new".to_owned()),
    );
    assert!(
        source.attachment_failure("att-02", "hash").is_some(),
        "a recently used failure is kept"
    );
    assert!(source.attachment_failure("att-03", "hash").is_none());
}

#[test]
fn a_successful_attachment_read_clears_the_missing_state() {
    let data = b"arrived bytes".to_vec();
    let hash = sha256_hex(&data);
    let source = test_local_source("/nonexistent/wiki-attachment-retry.sock");
    source.record_attachment_failure(
        "att-1",
        &hash,
        AttachmentFailure::Missing("添付の原本が見つかりません".to_owned()),
    );
    assert!(source.attachment_failure("att-1", &hash).is_some());
    source.cache_attachment("att-1", &hash, &data);
    assert_eq!(source.attachment_get("att-1", &hash).unwrap(), data);
    assert!(source.attachment_failure("att-1", &hash).is_none());
}

fn parsed_args(args: &str) -> Value {
    Value::Object(parse_interpreter_args(args).expect("args parse"))
}

#[test]
fn interpreter_args_parse_empty_whitespace_and_json_objects() {
    assert_eq!(parsed_args(""), json!({}));
    assert_eq!(parsed_args(" \t\n "), json!({}));
    assert_eq!(parsed_args("{}"), json!({}));
    assert_eq!(parsed_args("{\"limit\": 10}"), json!({"limit": 10}));
    assert_eq!(
        parsed_args("{\"include\": [\"backlinks\", \"two_hop\"], \"limit\": 5}"),
        json!({"include": ["backlinks", "two_hop"], "limit": 5})
    );
}

#[test]
fn interpreter_args_parse_pairs_with_json_literals_and_bare_identifiers() {
    assert_eq!(parsed_args("limit: 10"), json!({"limit": 10}));
    assert_eq!(
        parsed_args("include: [\"backlinks\", \"two_hop\"], limit: 5"),
        json!({"include": ["backlinks", "two_hop"], "limit": 5})
    );
    assert_eq!(
        parsed_args("include: [backlinks]"),
        json!({"include": ["backlinks"]})
    );
    assert_eq!(
        parsed_args("include: [backlinks, two_hop], limit: 5"),
        json!({"include": ["backlinks", "two_hop"], "limit": 5})
    );
    assert_eq!(parsed_args("mode: strict"), json!({"mode": "strict"}));
    assert_eq!(
        parsed_args("depth: 2, flag: true, ratio: 1.5, nothing: null, label: \"a, b\""),
        json!({
            "depth": 2,
            "flag": true,
            "ratio": 1.5,
            "nothing": null,
            "label": "a, b"
        })
    );
    assert_eq!(
        parsed_args("meta: {\"k\": [1, 2]}"),
        json!({"meta": {"k": [1, 2]}})
    );
}

#[test]
fn interpreter_args_reject_malformed_syntax() {
    for malformed in [
        "foo",
        "limit:",
        "include: [backlinks",
        "include: [backlinks,]",
        "a: 1, a: 2",
        "bad key: 1",
        "a.b: 1",
        "limit: 10,",
        "label: \"unterminated",
        "items: [a, [b]",
        "[1, 2]",
        "{not json}",
        "{ \"a\": 1 } trailing",
        "value: 10abc",
        "value: foo bar",
    ] {
        assert!(
            parse_interpreter_args(malformed).is_err(),
            "{malformed:?} must be rejected"
        );
    }
}

#[test]
fn interpreter_input_fills_owner_id_only_when_absent() {
    assert_eq!(
        interpreter_input("owner", "").unwrap(),
        json!({"id": "owner"})
    );
    assert_eq!(
        interpreter_input("owner", "limit: 10").unwrap(),
        json!({"id": "owner", "limit": 10})
    );
    assert_eq!(
        interpreter_input("owner", "id: explicit, limit: 2").unwrap(),
        json!({"id": "explicit", "limit": 2})
    );
    assert_eq!(
        interpreter_input("owner", "{\"id\": \"explicit\", \"limit\": 2}").unwrap(),
        json!({"id": "explicit", "limit": 2})
    );
    assert_eq!(
        interpreter_input("owner", "depth: 9").unwrap(),
        json!({"id": "owner", "depth": 9}),
        "args are not clamped or rewritten by the parser"
    );
    assert!(interpreter_input("owner", "limit:").is_err());
}

#[test]
fn attachment_cache_is_keyed_by_id_and_hash_and_bounded() {
    let source = test_local_source("unused");
    let data = b"attachment bytes";
    let hash = sha256_hex(data);
    source.cache_attachment("att-1", &hash, data);
    assert!(
        source
            .attachment_cache
            .borrow()
            .contains_key(&("att-1".to_owned(), hash.clone())),
        "the cache key includes the ContentId"
    );
    assert!(
        !source
            .attachment_cache
            .borrow()
            .contains_key(&("att-2".to_owned(), hash.clone())),
        "the same hash under another ContentId is a different entry"
    );
    for index in 0..(MAX_ATTACHMENT_CACHE_ENTRIES + 3) {
        source.cache_attachment(&format!("att-{index}"), &hash, data);
    }
    let cache = source.attachment_cache.borrow();
    assert_eq!(cache.len(), MAX_ATTACHMENT_CACHE_ENTRIES);
    assert!(
        !cache.contains_key(&("att-1".to_owned(), hash.clone())),
        "the least recently used entry is evicted"
    );
    assert!(cache.contains_key(&(
        format!("att-{}", MAX_ATTACHMENT_CACHE_ENTRIES + 2),
        hash.clone()
    )));
}

#[test]
fn attachment_binding_depends_on_both_id_and_bytes() {
    assert_ne!(
        attachment_binding("att-1", b"bytes"),
        attachment_binding("att-2", b"bytes")
    );
    assert_ne!(
        attachment_binding("att-1", b"bytes"),
        attachment_binding("att-1", b"other")
    );
    assert_eq!(
        attachment_binding("att-1", b"bytes"),
        attachment_binding("att-1", b"bytes")
    );
}

fn cached_workspace(content: &Content) -> Workspace {
    serde_json::from_value(json!({"page": content})).expect("workspace")
}

#[test]
fn subscription_state_is_written_to_the_offline_cache() {
    let old: Content = serde_json::from_value(json!({
        "id": "p1",
        "type": "page",
        "title": "Old",
        "body": "old\n",
        "rev": 1,
        "edit_token": "t1",
    }))
    .expect("content");
    let mut cache = CacheFile::default();
    cache.summaries.push(Summary::from(&old));
    cache
        .workspaces
        .insert("p1".to_owned(), cached_workspace(&old));

    let fresh: Content = serde_json::from_value(json!({
        "id": "p1",
        "type": "page",
        "title": "Fresh",
        "body": "fresh\n",
        "rev": 2,
        "edit_token": "t2",
    }))
    .expect("content");
    assert!(apply_subscription_cache(
        &mut cache,
        std::slice::from_ref(&fresh),
        &[Summary::from(&fresh)],
        &[],
    ));
    assert_eq!(cache.workspaces["p1"].page.body, "fresh\n");
    let summary = cache
        .summaries
        .iter()
        .find(|summary| summary.id == "p1")
        .expect("summary");
    assert_eq!(summary.title, "Fresh");
    assert_eq!(summary.rev, 2);

    assert!(apply_subscription_cache(
        &mut cache,
        &[],
        &[],
        &["p1".to_owned()],
    ));
    assert!(!cache.workspaces.contains_key("p1"));
    assert!(cache.summaries.iter().all(|summary| summary.id != "p1"));

    let second: Content = serde_json::from_value(json!({
        "id": "p2",
        "type": "page",
        "title": "Second",
        "body": "second\n",
        "rev": 1,
        "edit_token": "t3",
    }))
    .expect("content");
    cache
        .workspaces
        .insert("p2".to_owned(), cached_workspace(&second));
    cache.summaries.push(Summary::from(&second));
    cache
        .workspaces
        .insert("p1".to_owned(), cached_workspace(&fresh));
    cache.summaries.push(Summary::from(&fresh));
    let snapshot: Content = serde_json::from_value(json!({
        "id": "p1",
        "type": "page",
        "title": "Snapshot",
        "body": "snapshot\n",
        "rev": 3,
        "edit_token": "t4",
    }))
    .expect("content");
    assert!(replace_subscription_snapshot_cache(
        &mut cache,
        std::slice::from_ref(&snapshot),
        &[Summary::from(&snapshot)],
    ));
    assert_eq!(cache.workspaces.len(), 1);
    assert_eq!(cache.workspaces["p1"].page.body, "snapshot\n");
    assert_eq!(cache.summaries.len(), 1);
    assert_eq!(cache.summaries[0].title, "Snapshot");
}

#[test]
fn excerpt_of_preserves_nested_bullet_indentation_and_line_breaks() {
    let excerpt = excerpt_of("- 親\n  - 子\n\t- 孫\n通常の段落\n");
    assert_eq!(excerpt, "- 親\n  - 子\n\t- 孫\n通常の段落");
    let long = "あ".repeat(300);
    assert_eq!(excerpt_of(&long).chars().count(), 160);
}

#[test]
fn excerpt_of_keeps_long_id_links_whole_until_the_rendered_budget() {
    let id = "a".repeat(64);
    let body = format!("[[id:{id}|短い表示名]] と [[id:{id}|別名]] と [[id:{id}|三つ目]]");
    assert!(body.chars().count() > 200);
    assert_eq!(excerpt_of(&body), body);
    assert!(!harmion_wiki_core::plain_excerpt(&excerpt_of(&body)).contains("id:"));
}
