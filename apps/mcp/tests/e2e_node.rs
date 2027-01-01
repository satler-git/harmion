mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{HttpResponse, http_request, open_sse};
use harmion_client::protocol::domain::{
    AttributeValue, ClusterId, ContentId, Field, NodeId, Number, Value as DomainValue,
};
use harmion_client::protocol::interpreter::{
    CallId, DisplayItem, ProviderManifest, ProviderStatus,
};
use harmion_client::protocol::{
    Command as SaveCommand, ConnectionInfo, LogEpoch, PeerBinding, PeerRegistration, RequestId,
    SaveRequest, hex,
};
use harmion_client::{Client, ProviderClient, ProviderEvent};
use harmion_net_native::tls::TlsIdentity;
use harmion_net_native::{SharedStore, SystemHost, app};
use harmion_node::access::{Actor, Filter, Grants};
use harmion_node::application;
use harmion_node::storage::Identity;
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

struct NodeHarness {
    _dir: tempfile::TempDir,
    node_dir: PathBuf,
    socket: PathBuf,
    info: ConnectionInfo,
    admin_credential: [u8; 32],
    provider_credential: [u8; 32],
    stop: watch::Sender<bool>,
    server: JoinHandle<()>,
}

impl NodeHarness {
    async fn start() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("hmcp")
            .tempdir_in("/tmp")
            .expect("temp dir");
        let node_dir = dir.path().to_path_buf();
        std::fs::set_permissions(&node_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = node_dir.join("node.sock");

        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([2; 32]),
            epoch: LogEpoch([3; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).expect("open store");
        application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).expect("seed test app");

        let mcp_grants = Grants {
            read: Some(Filter::All),
            write: Some(Filter::Kinds(["agent".to_owned()].into())),
            provide_patterns: Vec::new(),
            call_patterns: vec!["*".to_owned()],
        };
        let (_, mcp_credential) =
            application::issue_app(&mut db, &mut SystemHost, Actor::Owner, mcp_grants, i64::MAX)
                .expect("issue mcp app");
        let admin_grants = Grants {
            read: Some(Filter::All),
            write: Some(Filter::All),
            provide_patterns: Vec::new(),
            call_patterns: Vec::new(),
        };
        let (_, admin_credential) = application::issue_app(
            &mut db,
            &mut SystemHost,
            Actor::Owner,
            admin_grants,
            i64::MAX,
        )
        .expect("issue admin app");
        let provider_grants = Grants {
            read: Some(Filter::All),
            write: None,
            provide_patterns: vec!["wiki/*".to_owned()],
            call_patterns: Vec::new(),
        };
        let (_, provider_credential) = application::issue_app(
            &mut db,
            &mut SystemHost,
            Actor::Owner,
            provider_grants,
            i64::MAX,
        )
        .expect("issue provider app");

        let store = SharedStore::new(db);
        let tls = Arc::new(TlsIdentity::generate().expect("tls identity"));
        let listener = tokio::net::UnixListener::bind(&socket).expect("bind node socket");
        let registration = PeerRegistration {
            signing_key: None,
            cluster_root: None,
            version: 2,
            cluster_id: hex(&[1; 32]),
            node_id: hex(&[2; 32]),
            binding: PeerBinding::Https {
                certificate: hex(tls.certificate()),
                endpoint: "127.0.0.1:0".into(),
            },
        };
        let (stop, receiver) = watch::channel(false);
        let server_store = store.clone();
        let server = tokio::spawn(async move {
            let _ = app::serve(listener, server_store, registration, receiver).await;
        });

        let info = ConnectionInfo {
            version: harmion_client::protocol::CONNECTION_INFO_VERSION,
            cluster_id: hex(&[1; 32]),
            node_id: hex(&[2; 32]),
            socket: Some(socket.to_string_lossy().into_owned()),
            endpoint: None,
            certificate: None,
        };
        write_private(
            &node_dir.join("connection.json"),
            &serde_json::to_vec(&json!({
                "version": 2,
                "cluster_id": hex(&[1; 32]),
                "node_id": hex(&[2; 32]),
                "socket": socket.to_string_lossy(),
            }))
            .unwrap(),
        );
        write_private(
            &node_dir.join("mcp-credentials.json"),
            &serde_json::to_vec(&json!({
                "version": 1,
                "client_id": "11".repeat(32),
                "access_token": hex(mcp_credential.expose_bytes()),
                "refresh_token": "33".repeat(32),
                "expires_at": i64::MAX / 2,
                "scope": "read:all write:kind:YWdlbnQ call:Kg",
            }))
            .unwrap(),
        );

        Self {
            _dir: dir,
            node_dir,
            socket,
            info,
            admin_credential: *admin_credential.expose_bytes(),
            provider_credential: *provider_credential.expose_bytes(),
            stop,
            server,
        }
    }

    async fn add_wiki_page(&self, id: [u8; 32], title: &str, body: &str) {
        let client = Client::new(self.info.clone(), self.admin_credential).expect("admin client");
        let fields = BTreeMap::from([
            (Field::Body, DomainValue::Body(body.to_owned())),
            (Field::Kind("wiki".to_owned()), DomainValue::Kind(true)),
            (
                Field::Attribute {
                    namespace: "wiki".to_owned(),
                    key: "title".to_owned(),
                },
                DomainValue::Attribute(AttributeValue::String(title.to_owned())),
            ),
            (
                Field::Attribute {
                    namespace: "wiki".to_owned(),
                    key: "type".to_owned(),
                },
                DomainValue::Attribute(AttributeValue::String("page".to_owned())),
            ),
            (
                Field::Attribute {
                    namespace: "wiki".to_owned(),
                    key: "schema".to_owned(),
                },
                DomainValue::Attribute(AttributeValue::Number("1".parse::<Number>().unwrap())),
            ),
        ]);
        let request = SaveRequest {
            request_id: RequestId([0x99; 32]),
            content_id: ContentId(id),
            command: SaveCommand::Create { fields },
        };
        let result = client.save(&request).await.expect("create wiki page");
        assert_eq!(result["saved"], true, "{result}");
    }

    async fn start_provider(&self) -> ProviderDriver {
        let manifest = ProviderManifest {
            contract_version: 2,
            name: "wiki/links".to_owned(),
            title: "Wiki links".to_owned(),
            description: "Test links provider".to_owned(),
            reads: vec!["wiki".to_owned()],
            input_schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"],
                "additionalProperties": false,
            }),
            output_schema: json!({ "type": "object" }),
            examples: None,
            max_concurrency: Some(4),
            runtime: None,
        };
        let client =
            Client::new(self.info.clone(), self.provider_credential).expect("provider client");
        let registered = client
            .interpreter_register(&manifest)
            .await
            .expect("register provider");
        assert_eq!(registered.status, ProviderStatus::Approved);
        let provider_id = registered.provider_id;
        let digest = registered.manifest_digest.clone();
        let provider = ProviderClient::connect_provider(
            self.info.clone(),
            self.provider_credential,
            provider_id,
            &digest,
        )
        .await
        .expect("attach provider");
        let hold = Arc::new(AtomicBool::new(false));
        let hold_task = Arc::clone(&hold);
        let (signals_tx, signals_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut provider = provider;
            loop {
                match provider.next().await {
                    Ok(ProviderEvent::Invocation { call_id, params }) => {
                        let _ = signals_tx.send(ProviderSignal::Invocation {
                            call_id,
                            input: params.input.clone(),
                        });
                        if !hold_task.load(Ordering::SeqCst) {
                            let displays = vec![
                                DisplayItem {
                                    media_type: "text/plain".to_owned(),
                                    text: Some("Links for page".to_owned()),
                                    encoding: None,
                                    data: None,
                                    alt: None,
                                },
                                DisplayItem {
                                    media_type: "image/png".to_owned(),
                                    text: None,
                                    encoding: Some("base64".to_owned()),
                                    data: Some("QUJD".to_owned()),
                                    alt: None,
                                },
                            ];
                            if provider
                                .succeed_with(
                                    call_id,
                                    json!({"links": [{"title": "Home"}]}),
                                    displays,
                                    true,
                                    Some("cursor-1".to_owned()),
                                )
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Ok(ProviderEvent::Cancel { call_id }) => {
                        let _ = signals_tx.send(ProviderSignal::Cancel(call_id));
                    }
                    Ok(ProviderEvent::Detached { .. }) | Ok(ProviderEvent::Closed) => break,
                    Err(_) => break,
                }
            }
        });
        ProviderDriver {
            hold,
            signals: signals_rx,
            task,
            provider_id: provider_id.to_string(),
            digest,
        }
    }
}

impl Drop for NodeHarness {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

#[derive(Debug)]
enum ProviderSignal {
    Invocation { call_id: CallId, input: Value },
    Cancel(CallId),
}

struct ProviderDriver {
    hold: Arc<AtomicBool>,
    signals: mpsc::UnboundedReceiver<ProviderSignal>,
    task: JoinHandle<()>,
    provider_id: String,
    digest: String,
}

impl ProviderDriver {
    fn set_hold(&self, hold: bool) {
        self.hold.store(hold, Ordering::SeqCst);
    }

    async fn next_signal(&mut self, wait: Duration) -> Option<ProviderSignal> {
        tokio::time::timeout(wait, self.signals.recv())
            .await
            .ok()
            .flatten()
    }

    async fn wait_invocation(&mut self, expected_input: Value, wait: Duration) -> CallId {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let remaining = deadline
                .checked_duration_since(tokio::time::Instant::now())
                .unwrap_or(Duration::ZERO);
            match self.next_signal(remaining).await {
                Some(ProviderSignal::Invocation { call_id, input }) if input == expected_input => {
                    return call_id;
                }
                Some(ProviderSignal::Invocation { .. }) => continue,
                Some(ProviderSignal::Cancel(_)) => continue,
                None => panic!("timed out waiting for invocation {expected_input}"),
            }
        }
    }
}

impl Drop for ProviderDriver {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn write_private(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write private file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .expect("private permissions");
}

struct McpProcess {
    child: Option<Child>,
    addr: SocketAddr,
    generated_token: Option<String>,
    _line_rx: mpsc::UnboundedReceiver<String>,
}

impl McpProcess {
    async fn spawn(node_dir: &Path, extra_args: &[&str], envs: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_harmion-mcp"));
        command
            .arg("serve")
            .arg("--node")
            .arg(node_dir)
            .arg("--bind")
            .arg("127.0.0.1:0");
        for arg in extra_args {
            command.arg(arg);
        }
        command.env_remove("HARMION_MCP_TOKEN");
        for (key, value) in envs {
            command.env(key, value);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn harmion-mcp");
        let stderr = child.stderr.take().expect("stderr pipe");
        let (line_tx, mut line_rx) = mpsc::unbounded_channel::<String>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut seen = Vec::new();
        let mut generated_token = None;
        let addr = loop {
            match tokio::time::timeout(Duration::from_secs(15), line_rx.recv()).await {
                Ok(Some(line)) => {
                    if let Some(token) = line.strip_prefix("harmion-mcp: generated bearer token: ")
                    {
                        generated_token = Some(token.trim().to_owned());
                    }
                    if let Some(rest) = line.strip_prefix("harmion-mcp listening on http://") {
                        let rest = rest.strip_suffix("/mcp").unwrap_or(rest);
                        match rest.parse::<SocketAddr>() {
                            Ok(addr) => break addr,
                            Err(error) => {
                                let _ = child.kill();
                                panic!("invalid listen address {rest:?}: {error}");
                            }
                        }
                    }
                    seen.push(line);
                }
                Ok(None) => {
                    panic!(
                        "harmion-mcp exited before listening; stderr: {}",
                        seen.join("\n")
                    );
                }
                Err(_) => {
                    let _ = child.kill();
                    panic!(
                        "timed out waiting for harmion-mcp; stderr: {}",
                        seen.join("\n")
                    );
                }
            }
        };
        Self {
            child: Some(child),
            addr,
            generated_token,
            _line_rx: line_rx,
        }
    }

    async fn terminate(mut self) -> std::process::ExitStatus {
        let mut child = self.child.take().expect("child process");
        let sent = Command::new("kill")
            .arg("-TERM")
            .arg(child.id().to_string())
            .status()
            .expect("send SIGTERM");
        assert!(sent.success(), "kill failed: {sent:?}");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("wait for harmion-mcp") {
                return status;
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("harmion-mcp did not stop after SIGTERM");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for McpProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn rpc_body(method: &str, id: Option<Value>, params: Option<Value>) -> Vec<u8> {
    let mut object = serde_json::Map::new();
    object.insert("jsonrpc".to_owned(), json!("2.0"));
    if let Some(id) = id {
        object.insert("id".to_owned(), id);
    }
    object.insert("method".to_owned(), json!(method));
    if let Some(params) = params {
        object.insert("params".to_owned(), params);
    }
    serde_json::to_vec(&Value::Object(object)).unwrap()
}

async fn post_rpc(
    addr: SocketAddr,
    token: Option<&str>,
    session: Option<&str>,
    body: &[u8],
) -> HttpResponse {
    let auth = token.map(|token| format!("Bearer {token}"));
    let mut headers: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    if let Some(auth) = &auth {
        headers.push(("Authorization", auth.as_str()));
    }
    if let Some(session) = session {
        headers.push(("Mcp-Session-Id", session));
    }
    http_request(addr, "POST", "/mcp", &headers, Some(body)).await
}

async fn initialize_session(addr: SocketAddr, token: Option<&str>) -> String {
    let init = post_rpc(
        addr,
        token,
        None,
        &rpc_body(
            "initialize",
            Some(json!(1)),
            Some(json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "e2e", "version": "1" },
            })),
        ),
    )
    .await;
    assert_eq!(init.status, 200, "{}", init.text());
    let body = init.json();
    assert_eq!(body["result"]["protocolVersion"], "2025-11-25");
    let session = init
        .headers
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .expect("session header")
        .to_owned();
    let initialized = post_rpc(
        addr,
        token,
        Some(&session),
        &rpc_body("notifications/initialized", None, None),
    )
    .await;
    assert_eq!(initialized.status, 202);
    assert!(initialized.body.is_empty());
    session
}

fn spawn_rpc(
    addr: SocketAddr,
    token: &str,
    session: &str,
    body: Vec<u8>,
) -> tokio::task::JoinHandle<HttpResponse> {
    let token = token.to_owned();
    let session = session.to_owned();
    tokio::spawn(async move {
        let auth = format!("Bearer {token}");
        let headers = [
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
            ("Mcp-Session-Id", session.as_str()),
        ];
        http_request(addr, "POST", "/mcp", &headers, Some(&body)).await
    })
}

async fn tool_call(
    addr: SocketAddr,
    token: Option<&str>,
    session: &str,
    id: Value,
    name: &str,
    arguments: Value,
) -> Value {
    let response = post_rpc(
        addr,
        token,
        Some(session),
        &rpc_body(
            "tools/call",
            Some(id),
            Some(json!({ "name": name, "arguments": arguments })),
        ),
    )
    .await;
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()
}

fn tool_result(response: &Value) -> &Value {
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error: {response}"
    );
    &response["result"]
}

fn tool_json(response: &Value) -> Value {
    let result = tool_result(response);
    assert_eq!(result["isError"], false, "expected tool success: {result}");
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    let text = result["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

fn tool_error(response: &Value) -> Value {
    let result = tool_result(response);
    assert_eq!(result["isError"], true, "expected tool error: {result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

async fn tools_list(addr: SocketAddr, token: Option<&str>, session: &str, id: Value) -> Vec<Value> {
    let response = post_rpc(
        addr,
        token,
        Some(session),
        &rpc_body("tools/list", Some(id), None),
    )
    .await;
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .clone()
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

const STANDARD_TOOLS: [&str; 7] = [
    "harmion_search",
    "harmion_get",
    "harmion_get_many",
    "harmion_query",
    "harmion_create",
    "harmion_edit",
    "harmion_delete",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_agent_boundary_and_standard_tools() {
    let node = NodeHarness::start().await;
    let existing_id = [0xa1; 32];
    node.add_wiki_page(existing_id, "Existing Page", "existing body")
        .await;
    let mcp = McpProcess::spawn(&node.node_dir, &["--token", "e2e-token"], &[]).await;
    let addr = mcp.addr;
    let token = Some("e2e-token");
    let session = initialize_session(addr, token).await;

    assert_eq!(
        tool_names(&tools_list(addr, token, &session, json!(2)).await),
        STANDARD_TOOLS
    );

    let own_id = "10".repeat(32);
    let created = tool_call(
        addr,
        token,
        &session,
        json!(10),
        "harmion_create",
        json!({
            "content_id": own_id,
            "kinds": ["wiki", "agent"],
            "body": "first body",
            "attributes": [
                {"namespace": "wiki", "key": "title", "value": "Own Page"},
                {"namespace": "wiki", "key": "type", "value": "page"},
                {"namespace": "wiki", "key": "schema", "value": 1},
            ],
        }),
    )
    .await;
    assert_eq!(tool_json(&created)["saved"], true);

    let get = tool_call(
        addr,
        token,
        &session,
        json!(11),
        "harmion_get",
        json!({ "content_id": own_id }),
    )
    .await;
    let view = tool_json(&get);
    let edit_token = view["edit_token"]
        .as_str()
        .expect("edit token from harmion_get")
        .to_owned();
    assert_eq!(view["content"]["id"], own_id);
    assert_eq!(view["content"]["body"], "first body");

    let search = tool_call(
        addr,
        token,
        &session,
        json!(12),
        "harmion_search",
        json!({ "text": "first" }),
    )
    .await;
    let search_page = tool_json(&search);
    assert!(
        search_page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == own_id),
        "search must find the created page: {search_page}"
    );

    let query = tool_call(
        addr,
        token,
        &session,
        json!(13),
        "harmion_query",
        json!({ "condition": { "type": "kind", "kind": "wiki" } }),
    )
    .await;
    let query_page = tool_json(&query);
    assert!(
        query_page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["content"]["id"] == own_id),
        "query must find the created page: {query_page}"
    );

    let edited = tool_call(
        addr,
        token,
        &session,
        json!(14),
        "harmion_edit",
        json!({
            "content_id": own_id,
            "edit_token": edit_token,
            "body": "updated body",
            "attributes": [
                {"namespace": "wiki", "key": "title", "value": "Own Page Updated"},
            ],
        }),
    )
    .await;
    assert_eq!(tool_json(&edited)["saved"], true);

    let get_after_edit = tool_call(
        addr,
        token,
        &session,
        json!(15),
        "harmion_get",
        json!({ "content_id": own_id }),
    )
    .await;
    let edited_view = tool_json(&get_after_edit);
    let delete_token = edited_view["edit_token"]
        .as_str()
        .expect("edit token after edit")
        .to_owned();
    assert_eq!(edited_view["content"]["body"], "updated body");

    let deleted = tool_call(
        addr,
        token,
        &session,
        json!(16),
        "harmion_delete",
        json!({ "content_id": own_id, "edit_token": delete_token }),
    )
    .await;
    assert_eq!(tool_json(&deleted)["saved"], true);
    let get_deleted = tool_call(
        addr,
        token,
        &session,
        json!(17),
        "harmion_get",
        json!({ "content_id": own_id }),
    )
    .await;
    assert_eq!(tool_error(&get_deleted)["code"], "not_found");

    // Existing wiki-only content created by another app is readable, but the
    // node's Write<Filter> rejects edit, delete and adding the agent kind.
    let existing_id_hex = hex(&existing_id);
    let existing_get = tool_call(
        addr,
        token,
        &session,
        json!(20),
        "harmion_get",
        json!({ "content_id": existing_id_hex }),
    )
    .await;
    let existing_view = tool_json(&existing_get);
    assert_eq!(existing_view["content"]["id"], existing_id_hex);
    let existing_token = existing_view["edit_token"]
        .as_str()
        .expect("minted edit token for readable page")
        .to_owned();

    let many = tool_call(
        addr,
        token,
        &session,
        json!(18),
        "harmion_get_many",
        json!({
            "ids": [own_id, existing_id_hex],
            "include_edit_token": false
        }),
    )
    .await;
    let many_view = tool_json(&many);
    assert_eq!(many_view["truncated"], false);
    assert_eq!(many_view["omitted_ids"], json!([]));
    let many_items = many_view["items"].as_array().unwrap();
    assert_eq!(many_items.len(), 2);
    assert_eq!(many_items[0]["content_id"], own_id);
    assert_eq!(many_items[0]["error"]["code"], "not_found");
    assert_eq!(many_items[1]["content_id"], existing_id_hex);
    assert_eq!(many_items[1]["view"]["content"]["id"], existing_id_hex);
    assert!(many_items[1]["view"].get("edit_token").is_none());

    for (id, name, arguments) in [
        (
            21,
            "harmion_edit",
            json!({
                "content_id": existing_id_hex,
                "edit_token": existing_token,
                "body": "must be denied",
            }),
        ),
        (
            22,
            "harmion_delete",
            json!({
                "content_id": existing_id_hex,
                "edit_token": existing_token,
            }),
        ),
        (
            23,
            "harmion_edit",
            json!({
                "content_id": existing_id_hex,
                "edit_token": existing_token,
                "kinds": { "add": ["agent"] },
            }),
        ),
    ] {
        let response = tool_call(addr, token, &session, json!(id), name, arguments).await;
        let error = tool_error(&response);
        assert_eq!(error["code"], "forbidden", "{name}: {error}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("write denied"), "{message}");
        assert!(message.contains("agent"), "{message}");
    }

    let denied_create = tool_call(
        addr,
        token,
        &session,
        json!(24),
        "harmion_create",
        json!({ "kinds": ["wiki"], "body": "no agent kind" }),
    )
    .await;
    let error = tool_error(&denied_create);
    assert_eq!(error["code"], "forbidden");
    assert!(error["message"].as_str().unwrap().contains("write denied"));

    mcp.terminate().await;
    drop(node);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_dynamic_interpreter_sse_and_cancellation() {
    let node = NodeHarness::start().await;
    let mcp = McpProcess::spawn(&node.node_dir, &["--token", "e2e-token"], &[]).await;
    let addr = mcp.addr;
    let token = Some("e2e-token");
    let session = initialize_session(addr, token).await;

    let sse_headers = [
        ("Authorization", "Bearer e2e-token"),
        ("Mcp-Session-Id", session.as_str()),
    ];
    let mut sse = open_sse(addr, &sse_headers).await.expect("open SSE stream");

    let mut provider = node.start_provider().await;

    let notification = sse
        .next_event(Duration::from_secs(10))
        .await
        .expect("tools/list_changed notification");
    assert_eq!(notification["jsonrpc"], "2.0");
    assert_eq!(notification["method"], "notifications/tools/list_changed");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let tools = loop {
        let tools = tools_list(addr, token, &session, json!(2)).await;
        if let Some(tool) = tools
            .iter()
            .find(|tool| tool["name"] == "interp_wiki__links")
            && tool["description"]
                .as_str()
                .is_some_and(|description| !description.contains("not connected"))
        {
            break tools;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "interpreter tool did not appear: {tools:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let interp = tools
        .iter()
        .find(|tool| tool["name"] == "interp_wiki__links")
        .unwrap();
    assert_eq!(interp["title"], "Wiki links");
    assert!(interp.get("outputSchema").is_none());
    assert!(
        interp["description"]
            .as_str()
            .unwrap()
            .contains("Interpreter: wiki/links")
    );
    assert_eq!(interp["inputSchema"]["required"][0], "id");

    let call = tool_call(
        addr,
        token,
        &session,
        json!(3),
        "interp_wiki__links",
        json!({ "id": "page-a" }),
    )
    .await;
    let result = tool_result(&call);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        result["content"],
        json!([
            { "type": "text", "text": "Links for page" },
            {
                "type": "image",
                "data": "QUJD",
                "mimeType": "image/png",
            },
        ])
    );
    assert_eq!(
        result["structuredContent"],
        json!({"links": [{"title": "Home"}]})
    );
    let meta = &result["_meta"];
    assert_eq!(meta["provider_id"], provider.provider_id);
    assert_eq!(meta["manifest_digest"], provider.digest);
    assert_eq!(meta["partial"], true);
    assert_eq!(meta["watermark"], "cursor-1");
    assert_eq!(meta["invocation_id"].as_str().unwrap().len(), 64);

    // notifications/cancelled must be scoped to the session and reach the node.
    provider.set_hold(true);
    let call_id_value = json!("cancel-me");
    let call_body = rpc_body(
        "tools/call",
        Some(call_id_value.clone()),
        Some(json!({
            "name": "interp_wiki__links",
            "arguments": { "id": "slow" },
        })),
    );
    let call_task = spawn_rpc(addr, "e2e-token", &session, call_body);
    let invocation_call_id = provider
        .wait_invocation(json!({ "id": "slow" }), Duration::from_secs(5))
        .await;
    let cancelled = post_rpc(
        addr,
        token,
        Some(&session),
        &rpc_body(
            "notifications/cancelled",
            None,
            Some(json!({ "requestId": call_id_value, "reason": "test cancel" })),
        ),
    )
    .await;
    assert_eq!(cancelled.status, 202);
    assert!(cancelled.body.is_empty());
    let cancel = provider
        .next_signal(Duration::from_secs(5))
        .await
        .expect("provider cancel notification");
    match cancel {
        ProviderSignal::Cancel(call_id) => assert_eq!(call_id, invocation_call_id),
        other => panic!("unexpected provider signal: {other:?}"),
    }
    let call_response = call_task.await.expect("join call task");
    assert_eq!(call_response.status, 200);
    let error = tool_error(&call_response.json());
    assert_eq!(error["code"], "interpreter_cancelled", "{error}");

    // Dropping the HTTP connection before the response completes cancels the
    // interpreter call through the same path.
    let call_id_value = json!("disconnect-me");
    let call_body = rpc_body(
        "tools/call",
        Some(call_id_value),
        Some(json!({
            "name": "interp_wiki__links",
            "arguments": { "id": "disconnect" },
        })),
    );
    let doomed = spawn_rpc(addr, "e2e-token", &session, call_body);
    provider
        .wait_invocation(json!({ "id": "disconnect" }), Duration::from_secs(5))
        .await;
    doomed.abort();
    let cancel = provider
        .next_signal(Duration::from_secs(5))
        .await
        .expect("disconnect must cancel the invocation");
    assert!(matches!(cancel, ProviderSignal::Cancel(_)));

    // DELETE closes the session, ends SSE and cancels its in-flight call.
    let call_id_value = json!("delete-session");
    let call_body = rpc_body(
        "tools/call",
        Some(call_id_value),
        Some(json!({
            "name": "interp_wiki__links",
            "arguments": { "id": "delete" },
        })),
    );
    let delete_call = spawn_rpc(addr, "e2e-token", &session, call_body);
    provider
        .wait_invocation(json!({ "id": "delete" }), Duration::from_secs(5))
        .await;
    let deleted = http_request(
        addr,
        "DELETE",
        "/mcp",
        &[
            ("Authorization", "Bearer e2e-token"),
            ("Mcp-Session-Id", &session),
        ],
        None,
    )
    .await;
    assert_eq!(deleted.status, 204);
    let cancel = provider
        .next_signal(Duration::from_secs(5))
        .await
        .expect("DELETE must cancel the in-flight call");
    assert!(matches!(cancel, ProviderSignal::Cancel(_)));
    let delete_call_response = delete_call.await.expect("join delete call");
    assert_eq!(delete_call_response.status, 200);
    assert_eq!(
        tool_error(&delete_call_response.json())["code"],
        "interpreter_cancelled"
    );
    assert!(
        sse.wait_closed(Duration::from_secs(3)).await,
        "DELETE must close the SSE stream"
    );
    provider.set_hold(false);
    mcp.terminate().await;
    drop(node);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_read_only_hides_write_tools_and_rejects_direct_calls() {
    let node = NodeHarness::start().await;
    let page_id = [0xb2; 32];
    node.add_wiki_page(page_id, "Read Only Page", "read only body")
        .await;
    let mcp = McpProcess::spawn(
        &node.node_dir,
        &["--token", "e2e-token", "--read-only"],
        &[],
    )
    .await;
    let addr = mcp.addr;
    let token = Some("e2e-token");
    let session = initialize_session(addr, token).await;
    let tools = tools_list(addr, token, &session, json!(2)).await;
    assert_eq!(
        tool_names(&tools),
        vec![
            "harmion_search",
            "harmion_get",
            "harmion_get_many",
            "harmion_query"
        ]
    );
    for name in ["harmion_create", "harmion_edit", "harmion_delete"] {
        let response = tool_call(addr, token, &session, json!(3), name, json!({})).await;
        let error = tool_error(&response);
        assert_eq!(error["code"], "read_only", "{name}: {error}");
    }
    let query = tool_call(
        addr,
        token,
        &session,
        json!(4),
        "harmion_query",
        json!({ "condition": { "type": "kind", "kind": "wiki" } }),
    )
    .await;
    let page = tool_json(&query);
    assert_eq!(page["items"][0]["content"]["id"], hex(&page_id));
    assert!(page["items"][0].get("edit_token").is_none());

    let status = mcp.terminate().await;
    assert!(status.success(), "SIGTERM must exit cleanly: {status:?}");
    drop(node);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_token_sources_generated_token_and_loopback_unauthenticated() {
    let node = NodeHarness::start().await;

    let env_server =
        McpProcess::spawn(&node.node_dir, &[], &[("HARMION_MCP_TOKEN", "env-token")]).await;
    let env_addr = env_server.addr;
    assert_eq!(
        post_rpc(
            env_addr,
            Some("env-token"),
            None,
            &rpc_body(
                "initialize",
                Some(json!(1)),
                Some(json!({ "protocolVersion": "2025-11-25" })),
            ),
        )
        .await
        .status,
        200
    );
    assert_eq!(
        post_rpc(
            env_addr,
            Some("wrong"),
            None,
            &rpc_body(
                "initialize",
                Some(json!(1)),
                Some(json!({ "protocolVersion": "2025-11-25" })),
            ),
        )
        .await
        .status,
        401
    );
    env_server.terminate().await;

    let generated_server = McpProcess::spawn(&node.node_dir, &[], &[]).await;
    let generated = generated_server
        .generated_token
        .clone()
        .expect("generated token printed to stderr");
    assert_eq!(generated.len(), 64);
    assert!(generated.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(
        post_rpc(
            generated_server.addr,
            Some(&generated),
            None,
            &rpc_body(
                "initialize",
                Some(json!(1)),
                Some(json!({ "protocolVersion": "2025-11-25" })),
            ),
        )
        .await
        .status,
        200
    );
    assert_eq!(
        post_rpc(
            generated_server.addr,
            None,
            None,
            &rpc_body(
                "initialize",
                Some(json!(1)),
                Some(json!({ "protocolVersion": "2025-11-25" })),
            ),
        )
        .await
        .status,
        401
    );
    generated_server.terminate().await;

    let open_server = McpProcess::spawn(&node.node_dir, &["--allow-unauthenticated"], &[]).await;
    assert_eq!(
        post_rpc(
            open_server.addr,
            None,
            None,
            &rpc_body(
                "initialize",
                Some(json!(1)),
                Some(json!({ "protocolVersion": "2025-11-25" })),
            ),
        )
        .await
        .status,
        200
    );
    open_server.terminate().await;
    drop(node);
}
