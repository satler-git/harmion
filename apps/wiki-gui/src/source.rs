//! The data boundary between the GUI and the local wiki server.
//!
//! The shell talks to [`WikiSource`]; the production implementation reads the
//! Unix-socket JSON-RPC server, its cached snapshot, or the built-in fixtures.
//! Wire types live here so neither the legacy shell nor the reworked shell owns
//! the RPC details.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub(crate) const DEFAULT_SOCKET: &str = "/tmp/harmion-wiki-m0.sock";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Summary {
    pub(crate) id: String,
    #[serde(rename = "type")]
    pub(crate) content_type: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) format: Option<String>,
    #[serde(default)]
    pub(crate) language: Option<String>,
    #[serde(default)]
    pub(crate) kinds: Vec<String>,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) aliases: Vec<String>,
    #[serde(default)]
    pub(crate) rev: u64,
    /// Copied from `Content`. The same-title chooser orders by
    /// `(created, id)` (design.md §9 / D-58); older payloads omit it.
    #[serde(default)]
    pub(crate) created: String,
    #[serde(default)]
    pub(crate) updated_label: String,
    #[serde(default)]
    pub(crate) excerpt: String,
    /// Not on the wire; the fixture uses it for the shelf's reference count.
    #[serde(default)]
    pub(crate) refs: usize,
}

impl Summary {
    pub(crate) fn is_page(&self) -> bool {
        self.content_type == "page"
    }

    pub(crate) fn is_snippet(&self) -> bool {
        self.content_type == "snippet"
    }

    pub(crate) fn kind_label(&self) -> String {
        summary_kind(self)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Content {
    pub(crate) id: String,
    #[serde(rename = "type")]
    pub(crate) content_type: String,
    pub(crate) title: String,
    pub(crate) body: String,
    #[serde(default)]
    pub(crate) format: Option<String>,
    #[serde(default)]
    pub(crate) language: Option<String>,
    #[serde(default)]
    pub(crate) kinds: Vec<String>,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) aliases: Vec<String>,
    #[serde(default)]
    pub(crate) rev: u64,
    #[serde(default)]
    pub(crate) created: String,
    #[serde(default)]
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) updated_label: String,
}

impl From<&Content> for Summary {
    fn from(content: &Content) -> Self {
        Self {
            id: content.id.clone(),
            content_type: content.content_type.clone(),
            title: content.title.clone(),
            format: content.format.clone(),
            language: content.language.clone(),
            kinds: content.kinds.clone(),
            tags: content.tags.clone(),
            aliases: content.aliases.clone(),
            rev: content.rev,
            created: content.created.clone(),
            updated_label: content.updated_label.clone(),
            excerpt: crate::fixtures::excerpt(&content.body),
            refs: 0,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct OutlineItem {
    #[serde(default)]
    pub(crate) level: u8,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) line: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TwoHop {
    pub(crate) via: Summary,
    pub(crate) target: Summary,
    #[serde(default)]
    pub(crate) reason: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct EmbedView {
    #[serde(default)]
    pub(crate) before: Vec<String>,
    pub(crate) snippet: Content,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Links {
    #[serde(default)]
    pub(crate) outgoing: Vec<Summary>,
    #[serde(default)]
    pub(crate) backlinks: Vec<Summary>,
    #[serde(default)]
    pub(crate) two_hop: Vec<TwoHop>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct PageInfo {
    #[serde(default)]
    pub(crate) created: String,
    #[serde(default)]
    pub(crate) updated: String,
    #[serde(default)]
    pub(crate) word_count: usize,
    #[serde(default)]
    pub(crate) tags: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Workspace {
    pub(crate) page: Content,
    #[serde(default)]
    pub(crate) before: Vec<String>,
    #[serde(default)]
    pub(crate) after: Vec<String>,
    #[serde(default)]
    pub(crate) snippet: Option<Content>,
    #[serde(default)]
    pub(crate) embeds: Vec<EmbedView>,
    #[serde(default)]
    pub(crate) outline: Vec<OutlineItem>,
    #[serde(default)]
    pub(crate) links: Links,
    #[serde(default)]
    pub(crate) related: Vec<Summary>,
    #[serde(default)]
    pub(crate) recent: Vec<Summary>,
    #[serde(default)]
    pub(crate) info: PageInfo,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CacheFile {
    pub(crate) summaries: Vec<Summary>,
    pub(crate) workspaces: BTreeMap<String, Workspace>,
    #[serde(default)]
    pub(crate) session: Option<SessionFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionFile {
    pub(crate) tabs: Vec<SessionTab>,
    pub(crate) active: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionTab {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    pub(crate) scroll: f32,
    pub(crate) outline: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Server,
    Offline,
    Fallback,
    Empty,
}

pub(crate) fn summary_kind(summary: &Summary) -> String {
    if let Some(kind) = summary.kinds.iter().find(|kind| kind.as_str() != "wiki") {
        return kind.clone();
    }
    if let Some(format) = &summary.format {
        return format.clone();
    }
    if let Some(language) = &summary.language {
        return language.clone();
    }
    summary.content_type.clone()
}

// ---------------------------------------------------------------------------
// JSON-RPC and cache
// ---------------------------------------------------------------------------

pub(crate) fn socket_path() -> String {
    std::env::var("WIKI_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.to_owned())
}

/// Why an RPC did not produce a result.
///
/// A transport or protocol failure means the connection is unhealthy and the source
/// should be shown as offline. A JSON-RPC error response is a healthy server answering
/// with an error (a missing page, a revision conflict, ...) and must not flip the
/// connection status or turn saving off for every open page.
struct RpcFailure {
    affects_status: bool,
    message: String,
}

impl RpcFailure {
    fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            affects_status: true,
            message: message.into(),
        }
    }

    fn server(message: impl Into<String>) -> Self {
        Self {
            affects_status: false,
            message: message.into(),
        }
    }
}

fn rpc_detailed(method: &str, params: Value) -> Result<Value, RpcFailure> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path)
        .map_err(|error| RpcFailure::unhealthy(format!("connect {path}: {error}")))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| RpcFailure::unhealthy(error.to_string()))?;
    let request = json!({ "id": 1, "method": method, "params": params });
    let mut bytes =
        serde_json::to_vec(&request).map_err(|error| RpcFailure::unhealthy(error.to_string()))?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .map_err(|error| RpcFailure::unhealthy(error.to_string()))?;
    stream
        .flush()
        .map_err(|error| RpcFailure::unhealthy(error.to_string()))?;

    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|error| RpcFailure::unhealthy(error.to_string()))?;
    if line.trim().is_empty() {
        return Err(RpcFailure::unhealthy(
            "server closed the connection without a response",
        ));
    }
    let response: Value =
        serde_json::from_str(&line).map_err(|error| RpcFailure::unhealthy(error.to_string()))?;
    if let Some(error) = response.get("error") {
        return Err(RpcFailure::server(error.to_string()));
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

pub(crate) fn rpc(method: &str, params: Value) -> Result<Value, String> {
    rpc_detailed(method, params).map_err(|failure| failure.message)
}

#[allow(dead_code)]
pub(crate) fn save_content(id: &str, rev: u64, body: &str) -> Result<Content, String> {
    let value = rpc("save", json!({ "id": id, "rev": rev, "body": body }))?;
    serde_json::from_value(value).map_err(|error| format!("save の解釈に失敗: {error}"))
}

pub(crate) fn load_providers() -> Vec<String> {
    match rpc("provider_list", json!({})) {
        Ok(value) => value
            .get("providers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub(crate) fn cache_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| !path.to_string_lossy().contains("/target/nix-"))
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("harmion-wiki").join("cache.json")
}

pub(crate) fn load_cache() -> Option<CacheFile> {
    let raw = fs::read_to_string(cache_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(crate) fn write_cache(cache: &CacheFile) -> std::io::Result<()> {
    let path = cache_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_vec_pretty(cache).map_err(std::io::Error::other)?;
    fs::write(&path, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(crate) fn load_summaries() -> Result<Vec<Summary>, String> {
    let value = rpc("list", json!({}))?;
    let items = value
        .get("items")
        .cloned()
        .ok_or_else(|| "list result has no items".to_owned())?;
    serde_json::from_value(items).map_err(|error| format!("list の解釈に失敗: {error}"))
}

// ---------------------------------------------------------------------------
// WikiSource
// ---------------------------------------------------------------------------

pub(crate) trait WikiSource {
    fn status(&self) -> Source;
    fn boot_error(&self) -> Option<String>;
    fn summaries(&self) -> Vec<Summary>;
    fn refresh(&self) -> Result<Vec<Summary>, String>;
    fn workspace(&self, id: &str) -> Result<Workspace, String>;
    fn search(&self, query: &str) -> Result<Vec<Summary>, String>;
    fn save(&self, id: &str, rev: u64, body: &str) -> Result<Content, String>;
    fn create_page(&self, title: &str, body: &str) -> Result<Content, String>;
    /// Renames a page through `update_meta`, checked against `rev`. The body is
    /// untouched; the returned `Content` carries the new revision.
    fn update_title(&self, id: &str, rev: u64, title: &str) -> Result<Content, String>;
    fn session(&self) -> Option<SessionFile>;
    fn store_session(&self, session: SessionFile);
}

pub(crate) struct LocalSource {
    snapshot: bool,
    cache: RefCell<CacheFile>,
    status: Cell<Source>,
    boot_error: RefCell<Option<String>>,
}

impl LocalSource {
    pub(crate) fn connect(snapshot: bool) -> Self {
        let socket = socket_path();
        let mut cached = load_cache().unwrap_or_default();
        let (status, boot_error) = match load_summaries() {
            Ok(summaries) => {
                eprintln!("wiki-gui: loaded list from {socket}");
                cached.summaries = summaries;
                let _ = write_cache(&cached);
                (Source::Server, None)
            }
            Err(error) => {
                if !cached.summaries.is_empty() {
                    eprintln!("wiki-gui: server unavailable ({error}); using offline cache");
                    (Source::Offline, Some(error))
                } else if snapshot {
                    eprintln!("wiki-gui: server unavailable ({error}); using built-in fixture");
                    (Source::Fallback, Some(error))
                } else {
                    eprintln!("wiki-gui: server unavailable ({error}); starting empty");
                    (Source::Empty, Some(error))
                }
            }
        };
        Self {
            snapshot,
            cache: RefCell::new(cached),
            status: Cell::new(status),
            boot_error: RefCell::new(boot_error),
        }
    }

    /// Records an unhealthy connection. A later successful RPC (save retry,
    /// load retry or refresh) marks it connected again.
    fn note_failure(&self, error: &str) {
        let has_cache = !self.cache.borrow().summaries.is_empty();
        let status = if has_cache {
            Source::Offline
        } else if self.snapshot {
            Source::Fallback
        } else {
            Source::Empty
        };
        self.status.set(status);
        *self.boot_error.borrow_mut() = Some(error.to_owned());
        eprintln!("wiki-gui: {error}");
    }

    /// The server answered, so the connection is healthy again.
    fn mark_connected(&self) {
        self.status.set(Source::Server);
        *self.boot_error.borrow_mut() = None;
    }

    fn note_rpc_failure(&self, failure: &RpcFailure, context: &str) -> String {
        let message = format!("{context}: {}", failure.message);
        if failure.affects_status {
            self.note_failure(&message);
        } else {
            // A JSON-RPC error response still proves the connection is alive.
            self.mark_connected();
            eprintln!("wiki-gui: {message}");
        }
        message
    }

    fn title_of(&self, id: &str) -> String {
        self.cache
            .borrow()
            .summaries
            .iter()
            .find(|summary| summary.id == id)
            .map(|summary| summary.title.clone())
            .unwrap_or_default()
    }

    fn remember(&self, content: &Content) {
        let summary = Summary::from(content);
        let mut cache = self.cache.borrow_mut();
        if let Some(workspace) = cache.workspaces.get_mut(&content.id) {
            workspace.page = content.clone();
        }
        if let Some(existing) = cache
            .summaries
            .iter_mut()
            .find(|item| item.id == summary.id)
        {
            *existing = summary;
        } else {
            cache.summaries.insert(0, summary);
        }
        if let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: cache write failed: {error}");
        }
    }

    fn workspace_rpc(&self, id: &str) -> Result<Workspace, String> {
        match rpc_detailed("workspace", json!({ "id": id })) {
            Ok(value) => match serde_json::from_value::<Workspace>(value) {
                Ok(workspace) => {
                    self.mark_connected();
                    let mut cache = self.cache.borrow_mut();
                    cache
                        .workspaces
                        .insert(workspace.page.id.clone(), workspace.clone());
                    if let Err(error) = write_cache(&cache) {
                        eprintln!("wiki-gui: cache write failed: {error}");
                    }
                    Ok(workspace)
                }
                Err(error) => {
                    let message = format!("workspace の解釈に失敗: {error}");
                    self.note_failure(&message);
                    Err(format!("workspace を取得できません: {error}"))
                }
            },
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "workspace を取得できません");
                Err(message)
            }
        }
    }
}

impl WikiSource for LocalSource {
    fn status(&self) -> Source {
        self.status.get()
    }

    fn boot_error(&self) -> Option<String> {
        self.boot_error.borrow().clone()
    }

    fn summaries(&self) -> Vec<Summary> {
        if self.status.get() == Source::Fallback {
            crate::fixtures::fixture_summaries()
        } else {
            self.cache.borrow().summaries.clone()
        }
    }

    fn refresh(&self) -> Result<Vec<Summary>, String> {
        match load_summaries() {
            Ok(summaries) => {
                let mut cache = self.cache.borrow_mut();
                cache.summaries = summaries.clone();
                let _ = write_cache(&cache);
                drop(cache);
                self.status.set(Source::Server);
                *self.boot_error.borrow_mut() = None;
                Ok(summaries)
            }
            Err(error) => {
                eprintln!("wiki-gui: refresh failed: {error}");
                let has_cache = !self.cache.borrow().summaries.is_empty();
                let status = if has_cache {
                    Source::Offline
                } else if self.snapshot {
                    Source::Fallback
                } else {
                    Source::Empty
                };
                self.status.set(status);
                *self.boot_error.borrow_mut() = Some(error.clone());
                Err(error)
            }
        }
    }

    fn workspace(&self, id: &str) -> Result<Workspace, String> {
        match self.status.get() {
            Source::Server => self.workspace_rpc(id),
            Source::Offline => {
                if let Some(workspace) = self.cache.borrow().workspaces.get(id).cloned() {
                    return Ok(workspace);
                }
                // Nothing cached: a load retry may reconnect to the server.
                self.workspace_rpc(id)
            }
            Source::Fallback => {
                let title = self.title_of(id);
                crate::fixtures::fixture_workspace(id, &title)
                    .ok_or_else(|| "フォールバックにこのページのデータがありません。".to_owned())
            }
            Source::Empty => Err("ページがありません。".to_owned()),
        }
    }

    fn search(&self, query: &str) -> Result<Vec<Summary>, String> {
        if self.status.get() != Source::Server {
            return Err("検索サーバーに接続できません".to_owned());
        }
        let value = match rpc_detailed("search", json!({ "query": query })) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "検索サーバーに接続できません");
                return Err(message);
            }
        };
        let items = value.get("items").cloned().ok_or_else(|| {
            let message = "検索結果に items がありません。".to_owned();
            self.note_failure(&message);
            message
        })?;
        serde_json::from_value(items).map_err(|error| {
            let message = format!("検索結果の解釈に失敗: {error}");
            self.note_failure(&message);
            message
        })
    }

    fn save(&self, id: &str, rev: u64, body: &str) -> Result<Content, String> {
        // Saving is the autosave retry path: always try the RPC, even when the
        // cached status is Offline. A successful save (or a JSON-RPC error
        // response) marks the connection as Server again; a transport failure
        // marks it Offline and the caller's retry backs off.
        let value = match rpc_detailed("save", json!({ "id": id, "rev": rev, "body": body })) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "save に失敗しました");
                return Err(message);
            }
        };
        self.mark_connected();
        let content = serde_json::from_value::<Content>(value).map_err(|error| {
            let message = format!("save の解釈に失敗: {error}");
            self.note_failure(&message);
            message
        })?;
        self.remember(&content);
        Ok(content)
    }

    fn create_page(&self, title: &str, body: &str) -> Result<Content, String> {
        // Like save, creating a page may reconnect after an offline spell.
        let value = match rpc_detailed(
            "create_page",
            json!({
                "title": title,
                "body": body,
                "tags": [],
                "aliases": [],
            }),
        ) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "新規ページの作成に失敗しました");
                return Err(message);
            }
        };
        self.mark_connected();
        let content = serde_json::from_value::<Content>(value).map_err(|error| {
            let message = format!("新規ページの解釈に失敗: {error}");
            self.note_failure(&message);
            message
        })?;
        self.remember(&content);
        Ok(content)
    }

    fn update_title(&self, id: &str, rev: u64, title: &str) -> Result<Content, String> {
        // Like save, a rename may reconnect after an offline spell.
        let value = match rpc_detailed(
            "update_meta",
            json!({ "id": id, "rev": rev, "title": title }),
        ) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "タイトルを変更できません");
                return Err(message);
            }
        };
        self.mark_connected();
        let content = serde_json::from_value::<Content>(value).map_err(|error| {
            let message = format!("update_meta の解釈に失敗: {error}");
            self.note_failure(&message);
            message
        })?;
        self.remember(&content);
        Ok(content)
    }

    fn session(&self) -> Option<SessionFile> {
        self.cache.borrow().session.clone()
    }

    fn store_session(&self, session: SessionFile) {
        let mut cache = self.cache.borrow_mut();
        cache.session = Some(session);
        if let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: session write failed: {error}");
        }
    }
}
