//! In-process fake `wiki-server` for unit tests.
//!
//! It speaks the same newline-delimited JSON-RPC as `apps/wiki-server` and
//! serves a small fixture set plus an Interpreter v2 provider catalog. Tests
//! get a real Unix socket without spawning a separate process.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use harmion_wiki_core::parse_links;
use serde_json::{Value, json};

pub const PAGE_ID: &str = "p-home";
pub const PAGE_TITLE: &str = "家計の記録";
pub const GOALS_ID: &str = "p-goals";
pub const GOALS_TITLE: &str = "2026年の目標";
pub const RECEIPTS_ID: &str = "p-receipts";
pub const RECEIPTS_TITLE: &str = "レシート処理";
pub const SNIPPET_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000001";
pub const SNIPPET_TITLE: &str = "買い物ジャーナル";
pub const BUDGET_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000002";
pub const DUP_A_ID: &str = "p-dup-a";
pub const DUP_B_ID: &str = "p-dup-b";
pub const DUP_TITLE: &str = "重複ページ";
pub const MISSING_ID: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct FakeState {
    contents: Vec<Value>,
    providers: Vec<Value>,
    watch_epoch: String,
    sequence: u64,
    unsupported_interpreter: bool,
}

pub struct FakeServer {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<FakeState>>,
    describe_calls: Arc<AtomicU64>,
    watch_requests: Arc<AtomicU64>,
    watch_delay: Arc<Mutex<Duration>>,
    handle: Option<JoinHandle<()>>,
}

impl FakeServer {
    pub fn start() -> Self {
        Self::start_parts(contents(), providers(), false)
    }

    pub fn start_with_providers(providers: Vec<Value>) -> Self {
        Self::start_parts(contents(), providers, false)
    }

    pub fn start_unsupported() -> Self {
        Self::start_parts(contents(), Vec::new(), true)
    }

    fn start_parts(contents: Vec<Value>, providers: Vec<Value>, unsupported: bool) -> Self {
        let path = std::env::temp_dir().join(format!(
            "harmion-wiki-lsp-test-{}-{}.sock",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);

        let listener = UnixListener::bind(&path).expect("bind fake wiki-server");
        listener
            .set_nonblocking(true)
            .expect("set fake listener nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let describe_calls = Arc::new(AtomicU64::new(0));
        let watch_requests = Arc::new(AtomicU64::new(0));
        let watch_delay = Arc::new(Mutex::new(Duration::ZERO));
        let state = Arc::new(Mutex::new(FakeState {
            contents,
            providers,
            watch_epoch: "11".repeat(32),
            sequence: 1,
            unsupported_interpreter: unsupported,
        }));
        let thread_state = Arc::clone(&state);
        let thread_describe_calls = Arc::clone(&describe_calls);
        let thread_watch_requests = Arc::clone(&watch_requests);
        let thread_watch_delay = Arc::clone(&watch_delay);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = Arc::clone(&thread_state);
                        let describe_calls = Arc::clone(&thread_describe_calls);
                        let watch_requests = Arc::clone(&thread_watch_requests);
                        let watch_delay = Arc::clone(&thread_watch_delay);
                        thread::spawn(move || {
                            handle_connection(
                                stream,
                                state,
                                describe_calls,
                                watch_requests,
                                watch_delay,
                            )
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            path,
            stop,
            state,
            describe_calls,
            watch_requests,
            watch_delay,
            handle: Some(handle),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_providers(&self, providers: Vec<Value>) {
        let mut state = self.state.lock().expect("fake state lock");
        state.providers = providers;
        state.sequence += 1;
    }

    pub fn set_watch_epoch(&self, epoch: &str) {
        self.state.lock().expect("fake state lock").watch_epoch = epoch.to_owned();
    }

    pub fn describe_calls(&self) -> u64 {
        self.describe_calls.load(Ordering::Relaxed)
    }

    pub fn watch_requests(&self) -> u64 {
        self.watch_requests.load(Ordering::Relaxed)
    }

    pub fn set_watch_delay(&self, delay: Duration) {
        *self.watch_delay.lock().expect("fake watch delay lock") = delay;
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn contents() -> Vec<Value> {
    vec![
        content(
            PAGE_ID,
            "page",
            PAGE_TITLE,
            &format!(
                "# {PAGE_TITLE}\n\n毎月の支出を hledger のジャーナルで管理している。\n\n関連: [[{GOALS_ID}|2026年の目標]] [[{RECEIPTS_ID}|レシート処理]]\n\n!```hledger|ledger,free||{SNIPPET_ID}\n```\n"
            ),
            None,
            None,
            &["wiki", "ledger"],
        ),
        content(
            GOALS_ID,
            "page",
            GOALS_TITLE,
            &format!(
                "# {GOALS_TITLE}\n\n家計の記録を毎週見直す。\n\n- [[{PAGE_ID}|家計の記録]]\n- [[{RECEIPTS_ID}|レシート処理]]\n"
            ),
            None,
            None,
            &["wiki", "ledger"],
        ),
        content(
            RECEIPTS_ID,
            "page",
            RECEIPTS_TITLE,
            &format!(
                "# {RECEIPTS_TITLE}\n\nレシートは週末にまとめて処理する。\n\n- [[{PAGE_ID}|家計の記録]]\n"
            ),
            None,
            None,
            &["wiki", "ledger"],
        ),
        content(
            SNIPPET_ID,
            "snippet",
            SNIPPET_TITLE,
            "2026-11-16 * 買い物\n    支出:食費   1,200 JPY\n    資産:現金  -1,200 JPY\n",
            Some("hledger"),
            Some("ledger"),
            &["wiki", "ledger", "free"],
        ),
        content(
            BUDGET_ID,
            "snippet",
            "予算クエリ",
            "2026-11-01 * 予算\n    支出:食費   30,000 JPY\n",
            Some("hledger"),
            Some("ledger"),
            &["wiki", "ledger"],
        ),
        content(
            DUP_A_ID,
            "page",
            DUP_TITLE,
            "# 重複ページ\n\n1つめ。\n",
            None,
            None,
            &["wiki"],
        ),
        content(
            DUP_B_ID,
            "page",
            DUP_TITLE,
            "# 重複ページ\n\n2つめ。\n",
            None,
            None,
            &["wiki"],
        ),
    ]
}

/// Interpreter v2 provider entries served by `interpreter-list`.
pub fn providers() -> Vec<Value> {
    vec![
        provider_entry(
            "wiki/links",
            "Wiki Links",
            "Return the outgoing links, backlinks and 2-hop routes of a Wiki Content.",
            &["wiki"],
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Wiki Content ID"},
                    "include": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["outgoing", "backlinks", "two_hop"]
                        },
                        "minItems": 1,
                        "uniqueItems": true,
                        "default": ["outgoing", "backlinks", "two_hop"],
                        "description": "Sections to return (default: all)"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "default": 50,
                        "description": "Maximum items per requested section (1..=200)"
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            json!({
                "type": "object",
                "description": "Outgoing links, backlinks and 2-hop routes"
            }),
            json!([{"summary": "Links of a page", "input": {"id": "p-home"}}]),
        ),
        provider_entry(
            "wiki/outline",
            "Wiki Outline",
            "Return the headings of a Wiki Content with line numbers.",
            &["wiki"],
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Wiki Content ID"}
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            json!({
                "type": "array",
                "description": "Heading entries with level, title and line"
            }),
            json!([{"summary": "Outline of a page", "input": {"id": "p-home"}}]),
        ),
        provider_entry(
            "wiki/transclude",
            "Wiki Transclusion",
            "Resolve a Wiki Content's transclusions up to depth 3.",
            &["wiki"],
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Wiki Content ID"},
                    "depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 3,
                        "default": 1,
                        "description": "Transclusion depth (clamped to 1..=3)"
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            json!({
                "type": "object",
                "description": "Resolved transclusion result",
                "properties": {"body": {"type": "string"}},
                "required": ["body"]
            }),
            json!([{"summary": "Expand a page", "input": {"id": "p-home", "depth": 2}}]),
        ),
    ]
}

/// Build a v2 provider entry with a custom name and input schema.
pub fn provider_entry(
    name: &str,
    title: &str,
    description: &str,
    reads: &[&str],
    input_schema: Value,
    output_schema: Value,
    examples: Value,
) -> Value {
    json!({
        "provider_id": hex_id(name),
        "owner_app_id": hex_id("owner"),
        "owner_app_name": "wiki-server",
        "name": name,
        "contract_version": 2,
        "title": title,
        "description": description,
        "reads": reads,
        "manifest_digest": hex_id(&format!("digest:{name}")),
        "status": "approved",
        "connected": true,
        "max_concurrency": 8,
        "input_schema": input_schema,
        "output_schema": output_schema,
        "examples": examples,
        "runtime": null,
        "approved_at": "2026-12-29T00:00:00Z"
    })
}

/// Minimal custom provider for catalog/watch tests.
pub fn named_provider(name: &str) -> Value {
    provider_entry(
        name,
        name,
        "Custom provider.",
        &["wiki"],
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Content ID"}
            },
            "required": ["id"]
        }),
        json!({"type": "object"}),
        json!([]),
    )
}

fn hex_id(label: &str) -> String {
    let mut bytes = label.bytes().take(32).collect::<Vec<_>>();
    bytes.resize(32, 0);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn content(
    id: &str,
    content_type: &str,
    title: &str,
    body: &str,
    format: Option<&str>,
    language: Option<&str>,
    kinds: &[&str],
) -> Value {
    json!({
        "id": id,
        "type": content_type,
        "title": title,
        "body": body,
        "format": format,
        "language": language,
        "kinds": kinds,
        "rev": 1,
        "created": "2026-10-02",
        "updated_at": 202611221431u64,
        "updated_label": "14:31"
    })
}

fn handle_connection(
    stream: UnixStream,
    state: Arc<Mutex<FakeState>>,
    describe_calls: Arc<AtomicU64>,
    watch_requests: Arc<AtomicU64>,
    watch_delay: Arc<Mutex<Duration>>,
) {
    let reader = match stream.try_clone() {
        Ok(stream) => BufReader::new(stream),
        Err(_) => return,
    };
    let mut writer = stream;

    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(request) => {
                let method = request.get("method").and_then(Value::as_str);
                if method == Some("interpreter-describe") {
                    describe_calls.fetch_add(1, Ordering::Relaxed);
                }
                if method == Some("interpreter-watch") {
                    watch_requests.fetch_add(1, Ordering::Relaxed);
                    let delay = *watch_delay.lock().expect("fake watch delay lock");
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                }
                let state = state.lock().expect("fake state lock");
                dispatch(&request, &state)
            }
            Err(error) => json!({
                "id": null,
                "error": { "code": 400, "message": format!("invalid request: {error}") }
            }),
        };
        let mut bytes = serde_json::to_vec(&response).expect("fake response serializes");
        bytes.push(b'\n');
        if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
            break;
        }
    }
}

fn dispatch(request: &Value, state: &FakeState) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if state.unsupported_interpreter
        && matches!(
            method,
            "interpreter-list" | "interpreter-describe" | "interpreter-watch"
        )
    {
        return json!({
            "id": id,
            "error": {
                "code": 501,
                "message": "Interpreter RPC requires a node-backed wiki-server"
            }
        });
    }

    let result: Result<Value, (i64, String)> = match method {
        "list" => Ok(json!({
            "items": state.contents.iter().map(summary).collect::<Vec<_>>()
        })),
        "search" => {
            let query = request
                .pointer("/params/query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let items = state
                .contents
                .iter()
                .filter(|content| {
                    content["title"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query)
                        || content["body"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&query)
                })
                .map(summary)
                .collect::<Vec<_>>();
            Ok(json!({ "items": items }))
        }
        "open" => {
            let requested = request
                .pointer("/params/id")
                .and_then(Value::as_str)
                .unwrap_or("");
            match state
                .contents
                .iter()
                .find(|content| content["id"].as_str() == Some(requested))
            {
                Some(content) => Ok(content.clone()),
                None => Err((404, "content not found".to_owned())),
            }
        }
        "workspace" => {
            let requested = request
                .pointer("/params/id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let Some(page) = state
                .contents
                .iter()
                .find(|content| content["id"].as_str() == Some(requested))
            else {
                return json!({
                    "id": id,
                    "error": { "code": 404, "message": "content not found" }
                });
            };
            let title = page["title"].as_str().unwrap_or("");
            let backlinks = state
                .contents
                .iter()
                .filter(|candidate| {
                    candidate["body"].as_str().is_some_and(|body| {
                        parse_links(body)
                            .iter()
                            .any(|link| link.target == requested || link.target == title)
                    })
                })
                .map(summary)
                .collect::<Vec<_>>();
            Ok(json!({
                "page": page,
                "links": { "outgoing": [], "backlinks": backlinks, "two_hop": [] }
            }))
        }
        "interpreter-list" => Ok(json!({
            "watch_epoch": state.watch_epoch,
            "sequence": state.sequence.to_string(),
            "providers": state.providers
        })),
        "interpreter-describe" => {
            let requested_name = request.pointer("/params/name").and_then(Value::as_str);
            let requested_id = request
                .pointer("/params/provider_id")
                .and_then(Value::as_str);
            let found = state.providers.iter().find(|provider| {
                requested_name.is_some_and(|name| provider["name"] == name)
                    || requested_id.is_some_and(|id| provider["provider_id"] == id)
            });
            match found {
                Some(provider) => Ok(provider.clone()),
                None => Err((404, "provider not found".to_owned())),
            }
        }
        "interpreter-watch" => {
            let watch_epoch = request
                .pointer("/params/watch_epoch")
                .and_then(Value::as_str)
                .unwrap_or("");
            let since_sequence = request
                .pointer("/params/since_sequence")
                .and_then(Value::as_str)
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            if watch_epoch != state.watch_epoch {
                Ok(json!({
                    "reset_required": true,
                    "watch_epoch": state.watch_epoch,
                    "sequence": "0",
                    "changed": true
                }))
            } else {
                Ok(json!({
                    "reset_required": false,
                    "watch_epoch": state.watch_epoch,
                    "sequence": state.sequence.to_string(),
                    "changed": since_sequence < state.sequence
                }))
            }
        }
        other => Err((404, format!("unknown method {other}"))),
    };

    match result {
        Ok(result) => json!({ "id": id, "result": result }),
        Err((code, message)) => json!({
            "id": id,
            "error": { "code": code, "message": message }
        }),
    }
}

fn summary(content: &Value) -> Value {
    json!({
        "id": content["id"],
        "type": content["type"],
        "title": content["title"],
        "format": content["format"],
        "language": content["language"],
        "kinds": content["kinds"],
        "rev": content["rev"],
        "updated_label": content["updated_label"],
        "excerpt": excerpt(content["body"].as_str().unwrap_or(""))
    })
}

fn excerpt(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}
