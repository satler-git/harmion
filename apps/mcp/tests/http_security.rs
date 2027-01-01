mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::{http_request, open_sse};
use harmion_client::Error as ClientError;
use harmion_client::QueryPage;
use harmion_client::protocol::SaveRequest;
use harmion_client::protocol::domain::ContentId;
use harmion_client::protocol::interpreter::{
    CallRequest, CallResponse, CancelResponse, InvocationId, ListResponse, ProviderDescription,
    ProviderId, WatchRequest, WatchResponse,
};
use harmion_client::protocol::query::{Condition, QueryCursor};
use harmion_client::protocol::search::{SearchCursor, SearchField, SearchPage};
use harmion_mcp::catalog::{ApiFuture, Catalog, InterpreterApi};
use harmion_mcp::server::{self, MAX_POST_BODY_BYTES, ServerContext, validate_bind_security};
use harmion_mcp::service::McpService;
use harmion_mcp::tools::{DataFuture, HarmionDataApi};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinHandle;

struct NoopData;

impl HarmionDataApi for NoopData {
    fn search(
        &self,
        _text: String,
        _fields: Option<Vec<SearchField>>,
        _condition: Condition,
        _limit: u32,
    ) -> DataFuture<'_, SearchPage> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn search_next(&self, _cursor: SearchCursor, _limit: u32) -> DataFuture<'_, SearchPage> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn get(&self, _content_id: ContentId, _read_only: bool) -> DataFuture<'_, Value> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn query(
        &self,
        _condition: Condition,
        _limit: u32,
        _read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn query_next(
        &self,
        _cursor: QueryCursor,
        _limit: u32,
        _read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn save(&self, _request: SaveRequest) -> DataFuture<'_, Value> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }
}

struct NoopInterpreter;

impl InterpreterApi for NoopInterpreter {
    fn list(&self) -> ApiFuture<'_, ListResponse> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn describe(&self, _provider_id: ProviderId) -> ApiFuture<'_, ProviderDescription> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn watch(&self, _request: WatchRequest) -> ApiFuture<'_, WatchResponse> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn call(&self, _request: CallRequest) -> ApiFuture<'_, CallResponse> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }

    fn cancel(&self, _invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse> {
        Box::pin(async { Err(ClientError::InvalidRequest) })
    }
}

struct TestServer {
    addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    task: Option<JoinHandle<std::io::Result<()>>>,
}

impl TestServer {
    async fn start(token: Option<&str>) -> Self {
        let catalog = Arc::new(Catalog::new());
        let data: Arc<dyn HarmionDataApi> = Arc::new(NoopData);
        let interpreter: Arc<dyn InterpreterApi> = Arc::new(NoopInterpreter);
        let service = Arc::new(McpService::new(
            Arc::clone(&catalog),
            data,
            interpreter,
            false,
        ));
        let context = match token {
            Some(token) => ServerContext::with_token(catalog, service, token),
            None => ServerContext::unauthenticated(catalog, service),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("listener addr");
        let (shutdown, receiver) = watch::channel(false);
        let task = tokio::spawn(server::serve(listener, Arc::new(context), receiver));
        Self {
            addr,
            shutdown,
            task: Some(task),
        }
    }

    async fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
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

async fn post(
    server: &TestServer,
    token: Option<&str>,
    session: Option<&str>,
    origin: Option<&str>,
    body: &[u8],
) -> common::HttpResponse {
    let auth = token.map(|token| format!("Bearer {token}"));
    let mut headers: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    if let Some(auth) = &auth {
        headers.push(("Authorization", auth.as_str()));
    }
    if let Some(session) = session {
        headers.push(("Mcp-Session-Id", session));
    }
    if let Some(origin) = origin {
        headers.push(("Origin", origin));
    }
    http_request(server.addr, "POST", "/mcp", &headers, Some(body)).await
}

async fn initialize(
    server: &TestServer,
    token: Option<&str>,
    origin: Option<&str>,
    version: &str,
) -> common::HttpResponse {
    post(
        server,
        token,
        None,
        origin,
        &rpc_body(
            "initialize",
            Some(json!(1)),
            Some(json!({
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            })),
        ),
    )
    .await
}

fn session_from(response: &common::HttpResponse) -> String {
    response
        .headers
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .expect("Mcp-Session-Id response header")
        .to_owned()
}

#[tokio::test]
async fn bearer_token_is_required_and_initialize_negotiates_protocol() {
    let server = TestServer::start(Some("secret-token")).await;

    let missing = post(
        &server,
        None,
        None,
        None,
        &rpc_body("initialize", Some(json!(1)), None),
    )
    .await;
    assert_eq!(missing.status, 401, "{}", missing.text());
    assert_eq!(
        missing
            .headers
            .get("www-authenticate")
            .and_then(|value| value.to_str().ok()),
        Some("Bearer")
    );

    let wrong = initialize(&server, Some("wrong-token"), None, "2025-03-26").await;
    assert_eq!(wrong.status, 401, "{}", wrong.text());

    let ok = initialize(&server, Some("secret-token"), None, "2025-03-26").await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    let body = ok.json();
    assert_eq!(body["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(body["result"]["capabilities"]["tools"]["listChanged"], true);
    assert_eq!(body["result"]["serverInfo"]["name"], "harmion-mcp");
    assert_eq!(
        body["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let session = session_from(&ok);
    assert_eq!(session.len(), 64);
    assert!(session.chars().all(|ch| ch.is_ascii_hexdigit()));

    let latest = initialize(&server, Some("secret-token"), None, "2025-11-25").await;
    assert_eq!(latest.json()["result"]["protocolVersion"], "2025-11-25");

    let fallback = initialize(&server, Some("secret-token"), None, "1999-01-01").await;
    assert_eq!(fallback.status, 200);
    assert_eq!(fallback.json()["result"]["protocolVersion"], "2025-11-25");

    server.stop().await;
}

#[tokio::test]
async fn unauthenticated_mode_accepts_missing_token() {
    let server = TestServer::start(None).await;
    let ok = initialize(&server, None, None, "2025-11-25").await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    server.stop().await;
}

#[test]
fn unauthenticated_non_loopback_bind_is_rejected() {
    assert!(validate_bind_security("127.0.0.1:8787".parse().unwrap(), true).is_ok());
    assert!(validate_bind_security("[::1]:8787".parse().unwrap(), true).is_ok());
    assert!(validate_bind_security("0.0.0.0:8787".parse().unwrap(), true).is_err());
    assert!(validate_bind_security("[::]:8787".parse().unwrap(), true).is_err());
    assert!(validate_bind_security("0.0.0.0:8787".parse().unwrap(), false).is_ok());

    let missing_node =
        std::env::temp_dir().join(format!("harmion-mcp-missing-{}", std::process::id()));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_harmion-mcp"))
        .args([
            "serve",
            "--node",
            missing_node.to_str().unwrap(),
            "--bind",
            "0.0.0.0:0",
            "--allow-unauthenticated",
        ])
        .env_remove("HARMION_MCP_TOKEN")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run harmion-mcp");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("non-loopback"), "{stderr}");
    assert!(stderr.contains("loopback --bind"), "{stderr}");
}

#[tokio::test]
async fn origin_policy_allows_local_browsers_and_rejects_others() {
    let server = TestServer::start(Some("secret-token")).await;
    let token = Some("secret-token");

    for origin in [
        "https://evil.example",
        "http://localhost.evil.example",
        "https://localhost:3000",
        "http://127.0.0.1.example",
        "http://localhost:",
        "null",
    ] {
        let response = initialize(&server, token, Some(origin), "2025-11-25").await;
        assert_eq!(response.status, 403, "origin {origin}: {}", response.text());
    }

    for origin in [
        None,
        Some("http://127.0.0.1:8787"),
        Some("http://localhost"),
        Some("http://localhost:3000"),
        Some("http://[::1]:3000"),
    ] {
        let response = initialize(&server, token, origin, "2025-11-25").await;
        assert_eq!(
            response.status,
            200,
            "origin {origin:?}: {}",
            response.text()
        );
    }

    server.stop().await;
}

#[tokio::test]
async fn sessions_end_on_delete_and_reject_missing_or_unknown_ids() {
    let server = TestServer::start(Some("secret-token")).await;
    let token = Some("secret-token");
    let init = initialize(&server, token, None, "2025-11-25").await;
    assert_eq!(init.status, 200);
    let session = session_from(&init);

    let ping = rpc_body("ping", Some(json!(2)), None);
    let missing = post(&server, token, None, None, &ping).await;
    assert_eq!(missing.status, 400);
    let unknown = post(&server, token, Some("00".repeat(32).as_str()), None, &ping).await;
    assert_eq!(unknown.status, 404);
    let ok = post(&server, token, Some(&session), None, &ping).await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.json()["result"], json!({}));

    let initialized = post(
        &server,
        token,
        Some(&session),
        None,
        &rpc_body("notifications/initialized", None, None),
    )
    .await;
    assert_eq!(initialized.status, 202);
    assert!(initialized.body.is_empty());

    let get_missing = http_request(
        server.addr,
        "GET",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Accept", "text/event-stream"),
        ],
        None,
    )
    .await;
    assert_eq!(get_missing.status, 400);
    let get_unknown = http_request(
        server.addr,
        "GET",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Accept", "text/event-stream"),
            ("Mcp-Session-Id", &"11".repeat(32)),
        ],
        None,
    )
    .await;
    assert_eq!(get_unknown.status, 404);
    let get_no_accept = http_request(
        server.addr,
        "GET",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Mcp-Session-Id", &session),
        ],
        None,
    )
    .await;
    assert_eq!(get_no_accept.status, 406);

    let mut sse = open_sse(
        server.addr,
        &[
            ("Authorization", "Bearer secret-token"),
            ("Mcp-Session-Id", &session),
        ],
    )
    .await
    .expect("SSE stream opens");

    let delete_missing = http_request(
        server.addr,
        "DELETE",
        "/mcp",
        &[("Authorization", "Bearer secret-token")],
        None,
    )
    .await;
    assert_eq!(delete_missing.status, 400);
    let delete_unknown = http_request(
        server.addr,
        "DELETE",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Mcp-Session-Id", &"22".repeat(32)),
        ],
        None,
    )
    .await;
    assert_eq!(delete_unknown.status, 404);
    let deleted = http_request(
        server.addr,
        "DELETE",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Mcp-Session-Id", &session),
        ],
        None,
    )
    .await;
    assert_eq!(deleted.status, 204);

    let after_delete = post(&server, token, Some(&session), None, &ping).await;
    assert_eq!(after_delete.status, 404);
    let get_after_delete = http_request(
        server.addr,
        "GET",
        "/mcp",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Accept", "text/event-stream"),
            ("Mcp-Session-Id", &session),
        ],
        None,
    )
    .await;
    assert_eq!(get_after_delete.status, 404);
    assert!(
        sse.wait_closed(Duration::from_secs(3)).await,
        "DELETE must close the session SSE stream"
    );

    server.stop().await;
}

#[tokio::test]
async fn json_rpc_errors_tools_and_body_limit() {
    let server = TestServer::start(Some("secret-token")).await;
    let token = Some("secret-token");
    let init = initialize(&server, token, None, "2025-11-25").await;
    let session = session_from(&init);

    let parse = post(&server, token, Some(&session), None, b"{").await;
    assert_eq!(parse.status, 400);
    let parse_body = parse.json();
    assert_eq!(parse_body["error"]["code"], -32700);
    assert_eq!(parse_body["id"], Value::Null);

    let batch = post(
        &server,
        token,
        Some(&session),
        None,
        br#"[{"jsonrpc":"2.0","method":"ping","id":1}]"#,
    )
    .await;
    assert_eq!(batch.status, 400);
    assert_eq!(batch.json()["error"]["code"], -32600);

    let malformed = post(
        &server,
        token,
        Some(&session),
        None,
        br#"{"method":"ping","id":1}"#,
    )
    .await;
    assert_eq!(malformed.status, 400);
    assert_eq!(malformed.json()["error"]["code"], -32600);

    let unknown = post(
        &server,
        token,
        Some(&session),
        None,
        &rpc_body("no/such/method", Some(json!(7)), None),
    )
    .await;
    assert_eq!(unknown.status, 200);
    let unknown_body = unknown.json();
    assert_eq!(unknown_body["id"], 7);
    assert_eq!(unknown_body["error"]["code"], -32601);

    let list = post(
        &server,
        token,
        Some(&session),
        None,
        &rpc_body("tools/list", Some(json!(8)), None),
    )
    .await;
    assert_eq!(list.status, 200);
    let names: Vec<String> = list.json()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        vec![
            "harmion_search",
            "harmion_get",
            "harmion_get_many",
            "harmion_query",
            "harmion_create",
            "harmion_edit",
            "harmion_delete",
        ]
    );

    let invalid_args = post(
        &server,
        token,
        Some(&session),
        None,
        &rpc_body(
            "tools/call",
            Some(json!(9)),
            Some(json!({ "name": "harmion_get", "arguments": [1] })),
        ),
    )
    .await;
    assert_eq!(invalid_args.status, 200);
    assert_eq!(invalid_args.json()["error"]["code"], -32602);

    let oversized_headers = format!(
        "POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer secret-token\r\nContent-Length: {}\r\nContent-Type: application/json\r\n\r\n",
        server.addr,
        MAX_POST_BODY_BYTES + 1
    );
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut stream, oversized_headers.as_bytes())
        .await
        .unwrap();
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::io::AsyncReadExt::read(&mut stream, &mut chunk),
        )
        .await
        .expect("413 response before timeout")
        .unwrap();
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buffer);
    assert!(head.starts_with("HTTP/1.1 413"), "{head}");

    server.stop().await;
}
