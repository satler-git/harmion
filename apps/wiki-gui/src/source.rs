//! The data boundary between the GUI and the local wiki server.
//!
//! The shell talks to [`WikiSource`]; the production implementation reads the
//! Unix-socket JSON-RPC server, its cached snapshot, or the built-in fixtures.
//! Wire types live here so the views do not own the RPC details.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::save_worker::SaveTransport;
use crate::subscribe_worker::{
    SubscribeStart, SubscriptionCallError, SubscriptionCheckpoint, SubscriptionEvent,
    SubscriptionTransport,
};

use crate::write::{WritePlan, WriteReceipt, WriteStatus};
use harmion_wiki_core::normalize_body;

/// One Content attribute in the wire shape shared with the node App API.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct Attribute {
    #[serde(default)]
    pub(crate) namespace: String,
    #[serde(default)]
    pub(crate) key: String,
    #[serde(default)]
    pub(crate) value: Value,
    /// Unknown fields from a newer writer are kept on round trip.
    #[serde(default, flatten)]
    pub(crate) extra: BTreeMap<String, Value>,
}

/// Reads one attribute value from an attribute list.
pub(crate) fn attribute<'a>(
    attributes: &'a [Attribute],
    namespace: &str,
    key: &str,
) -> Option<&'a Value> {
    attributes
        .iter()
        .find(|attribute| attribute.namespace == namespace && attribute.key == key)
        .map(|attribute| &attribute.value)
}

/// Reads a string-valued attribute (numbers are rendered as their text).
pub(crate) fn attribute_string(
    attributes: &[Attribute],
    namespace: &str,
    key: &str,
) -> Option<String> {
    match attribute(attributes, namespace, key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) attributes: Vec<Attribute>,
    #[serde(default)]
    pub(crate) rev: u64,
    /// Copied from `Content`. The same-title chooser orders by
    /// `(created, id)` (design.md §9 / D-58); older payloads omit it.
    #[serde(default)]
    pub(crate) created: String,
    /// Creation time in Unix epoch microseconds, copied from `Content`. The
    /// chooser uses the shared `(created_at, id)` order; older payloads omit it.
    #[serde(default)]
    pub(crate) created_at: i64,
    /// Last write time in Unix epoch microseconds. The home's updated sort
    /// orders by this; older servers omit it and read as zero.
    #[serde(default)]
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) updated_label: String,
    #[serde(default)]
    pub(crate) excerpt: String,
    /// The first attachment embedded by this page, when `list` reports one.
    /// The home cards show the existing image placeholder slot for it.
    #[serde(default)]
    pub(crate) thumbnail: Option<String>,
    /// Distinct outgoing links resolved to existing Content, as reported by
    /// the server's `list`. Older servers and search results omit it, so the
    /// GUI treats `None` as "unknown" rather than as zero.
    #[serde(default)]
    pub(crate) outgoing_count: Option<usize>,
    /// Incoming links, as reported by the server's `list`.
    #[serde(default)]
    pub(crate) backlinks_count: Option<usize>,
    /// Not on the wire; the fixture uses it for the shelf's reference count.
    #[serde(default)]
    pub(crate) refs: usize,
}

/// Distinct link counts from one page's workspace links. The server already
/// deduplicates `list` counts; the workspace link lists can repeat a page, so
/// the same definition is applied here before updating a summary.
pub(crate) fn link_counts(links: &Links) -> (usize, usize) {
    let outgoing = links
        .outgoing
        .iter()
        .map(|summary| summary.id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let backlinks = links
        .backlinks
        .iter()
        .map(|summary| summary.id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    (outgoing, backlinks)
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

    /// The total link count used by the home's "most linked" sort. A payload
    /// without the wire counts falls back to the fixture-only `refs`.
    pub(crate) fn link_count(&self) -> usize {
        if self.outgoing_count.is_none() && self.backlinks_count.is_none() {
            return self.refs;
        }
        self.outgoing_count.unwrap_or(0) + self.backlinks_count.unwrap_or(0)
    }

    /// Whether the page is isolated: nothing links to it. A payload without
    /// the wire count is not treated as an orphan, so old caches and search
    /// results do not fill the orphan view with false positives.
    pub(crate) fn is_orphan(&self) -> bool {
        self.backlinks_count == Some(0)
    }
}

impl harmion_wiki_core::CollectionCandidate for Summary {
    fn content_id(&self) -> &str {
        &self.id
    }

    fn has_kind(&self, kind: &str) -> bool {
        self.kinds.iter().any(|candidate| candidate == kind)
    }

    fn attribute_matches(&self, namespace: &str, key: &str, value: &str) -> bool {
        if let Some(actual) = attribute(&self.attributes, namespace, key) {
            return match actual {
                Value::String(text) => text == value,
                Value::Number(number) => number.to_string() == value,
                Value::Bool(flag) => flag.to_string() == value,
                // List-valued attributes match by membership (for example
                // `wiki.tags=読書中`). Other JSON shapes have no string value.
                Value::Array(items) => items.iter().any(|item| item.as_str() == Some(value)),
                _ => false,
            };
        }
        namespace == "wiki" && key == "tags" && self.tags.iter().any(|tag| tag == value)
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) attributes: Vec<Attribute>,
    #[serde(default)]
    pub(crate) rev: u64,
    #[serde(default)]
    pub(crate) created: String,
    #[serde(default)]
    pub(crate) created_at: i64,
    #[serde(default)]
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) updated_label: String,
    /// Opaque save basis issued by the server. Older payloads omit it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) edit_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) update_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) body_update_id: Option<String>,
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
            attributes: content.attributes.clone(),
            rev: content.rev,
            created: content.created.clone(),
            created_at: content.created_at,
            updated_at: content.updated_at,
            updated_label: content.updated_label.clone(),
            excerpt: excerpt_of(&content.body),
            outgoing_count: None,
            backlinks_count: None,
            thumbnail: None,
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
    /// Minute-precision timestamps (UTC microseconds). Zero means an older
    /// server that only sent the display strings above.
    #[serde(default)]
    pub(crate) created_at: i64,
    #[serde(default)]
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) word_count: usize,
    #[serde(default)]
    pub(crate) tags: String,
    #[serde(default)]
    pub(crate) attributes: Vec<Attribute>,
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
    /// Palette frecency per `ContentId` (D-54). It lives beside the session so
    /// one cache write carries both.
    #[serde(default)]
    pub(crate) frecency: Vec<FrecencyEntry>,
    /// Subscription checkpoints keyed by `identity|condition`. They are kept
    /// beside, but with a separate lifetime from, the offline body cache:
    /// clearing a cursor never discards readable workspaces.
    #[serde(default)]
    pub(crate) subscriptions: BTreeMap<String, SubscriptionCheckpoint>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SessionFile {
    pub(crate) tabs: Vec<SessionTab>,
    pub(crate) active: usize,
    /// Every open window's tabs (design §3, text-buffer §8). Older cache files
    /// omit it; `tabs`/`active` then describe the one window.
    #[serde(default)]
    pub(crate) windows: Vec<SessionWindow>,
    /// Tabs closed in any window, oldest first, for `Ctrl+Shift+T`.
    #[serde(default)]
    pub(crate) closed_tabs: Vec<SessionClosedTab>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SessionWindow {
    /// Stable id of this window inside the session; closed tabs remember it so
    /// Ctrl+Shift+T can reopen them in the window they came from. Older cache
    /// files omit it (0 means "allocate a fresh id").
    #[serde(default)]
    pub(crate) id: u64,
    pub(crate) tabs: Vec<SessionTab>,
    pub(crate) active: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionClosedTab {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    /// The window the tab was closed in. `None` in older cache files.
    #[serde(default)]
    pub(crate) window_id: Option<u64>,
    /// The tab's back/forward history and current position, so restoring the
    /// closed tab keeps Alt+Left/Right navigation. Older cache files omit it.
    #[serde(default)]
    pub(crate) history: Vec<String>,
    #[serde(default)]
    pub(crate) history_scroll: Vec<f32>,
    #[serde(default)]
    pub(crate) history_index: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionTab {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    pub(crate) scroll: f32,
    pub(crate) outline: usize,
}

/// How often one page was opened from the palette and when it was last opened.
///
/// The empty palette orders pages by frequency × recency (design.md §7 / D-54).
/// The `list` wire carries no timestamp for a `Summary` — only the
/// human-readable `updated_label` — so this is the only ordering source there
/// is; a page with no entry keeps the server's newest-first list order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FrecencyEntry {
    pub(crate) id: String,
    pub(crate) count: u32,
    /// Unix seconds of the last open.
    pub(crate) last_open: i64,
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
    harmion_wiki_core::socket_path_from_env()
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Domain-separated proof that a Content references these attachment bytes
/// (mirrors the wiki server's `attachments::binding`).
pub(crate) fn attachment_binding(content_id: &str, bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"harmion/original-reference/v1\0");
    let raw_id =
        if content_id.len() == 64 && content_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            content_id
                .as_bytes()
                .chunks(2)
                .map(|pair| {
                    let hi = (pair[0] as char).to_digit(16).unwrap_or(0) as u8;
                    let lo = (pair[1] as char).to_digit(16).unwrap_or(0) as u8;
                    (hi << 4) | lo
                })
                .collect::<Vec<u8>>()
        } else {
            content_id.as_bytes().to_vec()
        };
    digest.update(&raw_id);
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// How many verified attachment originals the GUI keeps in memory. Each is at
/// most `MAX_ATTACHMENT_BYTES`, so the cache stays bounded.
const MAX_ATTACHMENT_CACHE_ENTRIES: usize = 8;

/// One verified original keyed by `(ContentId, SHA-256)` with its LRU stamp.
type AttachmentCache = BTreeMap<(String, String), (u64, Vec<u8>)>;

/// Why an attachment original could not be fetched.
///
/// The distinction is what lets callers stop treating a permanently missing
/// or unsupported attachment as "still loading": a missing original is settled
/// until it is fetched successfully again, while a transport failure can clear
/// on the next successful request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttachmentFailure {
    /// The Content or its `attachment.hash`/original does not exist (400/404).
    Missing(String),
    /// The connected server has no attachment read (501).
    Unsupported(String),
    /// The node could not provide the original right now (transport, 503,
    /// 429 or a server response marked `data.transient: true`).
    Unavailable(String),
    /// The server answered with another error or malformed data.
    Rejected(String),
}

impl AttachmentFailure {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Missing(message)
            | Self::Unsupported(message)
            | Self::Unavailable(message)
            | Self::Rejected(message) => message,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, Self::Missing(_))
    }

    pub(crate) fn is_transient(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

/// One field a revision conflict covers, in the server's vocabulary
/// (`body` | `title` | `tags` | `aliases`). A field this build does not know is
/// dropped here so a raw payload never reaches the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ConflictField {
    Body,
    Title,
    Tags,
    Aliases,
}

impl ConflictField {
    fn from_wire(name: &str) -> Option<Self> {
        match name {
            "body" => Some(Self::Body),
            "title" => Some(Self::Title),
            "tags" => Some(Self::Tags),
            "aliases" => Some(Self::Aliases),
            _ => None,
        }
    }

    /// The short Japanese label shown in the conflict notice (FR-25).
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Body => "本文",
            Self::Title => "タイトル",
            Self::Tags => "タグ",
            Self::Aliases => "別名",
        }
    }
}

/// A revision conflict (JSON-RPC 409): the revision the client wrote against is
/// no longer current. Folio does not resolve it (D-42/C-11); it stops autosave
/// for the Content and points at the node app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conflict {
    /// The conflicting fields, in payload order and deduplicated. Empty when
    /// the server sent no field detail (the node `update_meta` conflict).
    pub(crate) fields: Vec<ConflictField>,
    /// The revision the server holds now; `0` when the payload omitted it.
    pub(crate) current_rev: u64,
    /// The server's label for the current revision, when it sent one.
    pub(crate) updated_label: String,
}

/// Why a save or title update failed.
///
/// A transport or protocol failure leaves [`SourceError::conflict`] `None` and
/// the connection unhealthy; a revision conflict carries the server's
/// structured fields and proves the connection is healthy.
#[derive(Clone, Debug)]
pub(crate) struct SourceError {
    message: String,
    conflict: Option<Conflict>,
    kind: WriteFailureKind,
}

/// How a failed write should be treated by the coordinator. Only a response
/// that proves the server did not accept the write may be rebuilt with a new
/// request id; a transport failure or an ambiguous server error must replay the
/// same plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteFailureKind {
    Unknown,
    Rejected,
    TokenExpired,
    Conflict,
    /// The Content no longer exists. The save was not accepted and the local
    /// draft must stop autosaving as a deletion conflict.
    DeletionConflict,
}

impl SourceError {
    /// A transport or logical failure with no structured detail.
    pub(crate) fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: None,
            kind: WriteFailureKind::Unknown,
        }
    }

    #[cfg(test)]
    pub(crate) fn rejected(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: None,
            kind: WriteFailureKind::Rejected,
        }
    }

    #[cfg(test)]
    pub(crate) fn token_expired(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: None,
            kind: WriteFailureKind::TokenExpired,
        }
    }

    pub(crate) fn is_unknown(&self) -> bool {
        self.kind == WriteFailureKind::Unknown
    }

    pub(crate) fn is_token_expired(&self) -> bool {
        self.kind == WriteFailureKind::TokenExpired
    }

    pub(crate) fn is_deletion_conflict(&self) -> bool {
        self.kind == WriteFailureKind::DeletionConflict
    }

    /// The error a JSON-RPC error response carries. Parsing `code` and `data`
    /// here keeps the raw payload away from the UI.
    #[cfg(test)]
    pub(crate) fn from_rpc_error(error: &Value) -> Self {
        let conflict = conflict_from_error(error);
        Self {
            message: error_message(error),
            kind: if is_deletion_conflict_error(error) {
                WriteFailureKind::DeletionConflict
            } else if conflict.is_some() {
                WriteFailureKind::Conflict
            } else if error.get("code").and_then(Value::as_i64) == Some(410) {
                WriteFailureKind::TokenExpired
            } else {
                WriteFailureKind::Rejected
            },
            conflict,
        }
    }

    #[cfg(test)]
    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    /// The revision conflict, when the server answered 409.
    pub(crate) fn conflict(&self) -> Option<&Conflict> {
        self.conflict.as_ref()
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Why a fresh workspace read (basis verification) failed. A JSON-RPC error
/// from a healthy server must not flip the connection to offline; a transport
/// failure must.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BasisFailure {
    pub(crate) message: String,
    pub(crate) affects_status: bool,
}

impl BasisFailure {
    pub(crate) fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            affects_status: true,
        }
    }
}

impl std::fmt::Display for BasisFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for SourceError {
    fn from(message: String) -> Self {
        Self::plain(message)
    }
}

/// The human message of a JSON-RPC error object.
fn error_message(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("server error")
        .to_owned()
}

/// Reads a revision conflict out of a JSON-RPC error object.
///
/// Every 409 the wiki server can answer is a revision or node-change conflict
/// (`store::save` / `store::update_meta` and the node backend's `save_body` /
/// `update_meta` all go through `RpcError::conflict`), so the code alone decides
/// it — a conflict with no `data` is still a conflict. The payload detail is
/// best effort:
///
/// - `store` sends `data.fields[]`, each with `field.type`;
/// - the node backend's `save_body` sends a singular `data.field`;
/// - the node backend's `update_meta` sends no `data` at all.
///
/// `current_rev` and `current_updated_label` are optional, and a field type
/// this build does not know is dropped.
fn conflict_from_error(error: &Value) -> Option<Conflict> {
    if error.get("code").and_then(Value::as_u64) != Some(409) {
        return None;
    }
    let data = error.get("data");
    let mut fields: Vec<ConflictField> = Vec::new();
    if let Some(data) = data {
        if let Some(items) = data.get("fields").and_then(Value::as_array) {
            for item in items {
                let name = item
                    .get("field")
                    .and_then(|field| field.get("type"))
                    .and_then(Value::as_str);
                push_conflict_field(&mut fields, name);
            }
        }
        // The node backend's `save_body`: one field, not an array.
        let singular = data
            .get("field")
            .and_then(|field| field.get("type"))
            .and_then(Value::as_str);
        push_conflict_field(&mut fields, singular);
    }
    Some(Conflict {
        fields,
        current_rev: data
            .and_then(|data| data.get("current_rev"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        updated_label: data
            .and_then(|data| data.get("current_updated_label"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

/// A save whose Content is gone. The local store answers a deletion conflict
/// (`409` with `data.type = "deletion_conflict"`), while a node or an older
/// server answers `404`; both mean the same thing for the draft.
fn is_deletion_conflict_error(error: &Value) -> bool {
    let code = error.get("code").and_then(Value::as_u64);
    if code == Some(404) {
        return true;
    }
    if code != Some(409) {
        return false;
    }
    error.get("data").is_some_and(|data| {
        data.get("deletion_conflict").and_then(Value::as_bool) == Some(true)
            || data.get("type").and_then(Value::as_str) == Some("deletion_conflict")
    })
}

/// Appends one known field name, dropping unknown ones and duplicates.
fn push_conflict_field(fields: &mut Vec<ConflictField>, name: Option<&str>) {
    if let Some(field) = name.and_then(ConflictField::from_wire)
        && !fields.contains(&field)
    {
        fields.push(field);
    }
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
    conflict: Option<Conflict>,
    /// The server answered that the Content to save no longer exists.
    deletion_conflict: bool,
    /// The JSON-RPC error code, when the server answered with an error.
    code: Option<i64>,
    /// The Interpreter v2 contract code carried in `error.data.code`
    /// (for example `interpreter_mismatch` or `interpreter_cancelled`).
    contract_code: Option<Box<str>>,
    /// The server's `data.transient` flag, when it described the failure as
    /// temporary or permanent. Transports are transient without it.
    transient: Option<bool>,
}

impl RpcFailure {
    fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            affects_status: true,
            message: message.into(),
            conflict: None,
            deletion_conflict: false,
            code: None,
            contract_code: None,
            transient: None,
        }
    }

    fn server(error: &Value) -> Self {
        Self {
            affects_status: false,
            message: error_message(error),
            conflict: conflict_from_error(error),
            deletion_conflict: is_deletion_conflict_error(error),
            code: error.get("code").and_then(Value::as_i64),
            contract_code: error
                .get("data")
                .and_then(|data| data.get("code"))
                .and_then(Value::as_str)
                .map(Box::from),
            transient: error
                .get("data")
                .and_then(|data| data.get("transient"))
                .and_then(Value::as_bool),
        }
    }

    /// Whether the server described this failure as temporary. Transports and
    /// unhealthy connections are always transient. A JSON-RPC error honours
    /// `data.transient`; older servers without it keep the HTTP-code fallback
    /// (429 and 5xx are retried, other responses are permanent).
    fn is_transient(&self) -> bool {
        if self.affects_status {
            return true;
        }
        self.transient
            .unwrap_or(self.code == Some(429) || self.code.is_some_and(|code| code >= 500))
    }
}

fn rpc_detailed(method: &str, params: Value) -> Result<Value, RpcFailure> {
    rpc_detailed_at(&socket_path(), method, params)
}

fn rpc_detailed_at(path: &str, method: &str, params: Value) -> Result<Value, RpcFailure> {
    rpc_detailed_at_timeout(path, method, params, Duration::from_secs(5))
}

fn rpc_detailed_at_timeout(
    path: &str,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, RpcFailure> {
    let mut stream = UnixStream::connect(path)
        .map_err(|error| RpcFailure::unhealthy(format!("connect {path}: {error}")))?;
    stream
        .set_read_timeout(Some(timeout))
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
        return Err(RpcFailure::server(error));
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

pub(crate) fn rpc(method: &str, params: Value) -> Result<Value, String> {
    rpc_detailed(method, params).map_err(|failure| failure.message)
}

/// The minimal argument interpretation the local providers support:
/// `depth: N` for `wiki/transclude`. Full query/argument parsing is not
/// implemented yet.
pub(crate) fn interpreter_depth(args: &str) -> Option<u64> {
    args.split(',')
        .find_map(|part| {
            let (key, value) = part.split_once(':')?;
            if key.trim() != "depth" {
                return None;
            }
            value.trim().parse::<u64>().ok()
        })
        .map(|depth| depth.min(3))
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
// Interpreter v2 (contracts/interpreter-v2.md)
// ---------------------------------------------------------------------------

/// The largest decoded image a display may carry. Images are held in memory
/// with the embed cache, so an oversized payload falls back to a quiet row
/// instead of pinning memory.
const MAX_INTERPRETER_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// The largest total decoded image payload accepted for one call.
const MAX_INTERPRETER_TOTAL_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// Longest base64 string whose length-based decoded-size estimate stays within
/// [`MAX_INTERPRETER_IMAGE_BYTES`]. A longer string is rejected before
/// `base64::decode` allocates anything.
const MAX_INTERPRETER_BASE64_CHARS: usize = (MAX_INTERPRETER_IMAGE_BYTES / 3) * 4 + 3;
/// The number of `displays[]` entries processed for one call. Entries past
/// this cap become an explicit fallback row instead of being dropped quietly.
pub(crate) const MAX_DISPLAYS: usize = 16;
/// Per-display prose limits.
const MAX_INTERPRETER_DISPLAY_TEXT_BYTES: usize = 256 * 1024;
const MAX_INTERPRETER_DISPLAY_TEXT_LINES: usize = 1_000;
/// Total prose retained across all displays of one call.
const MAX_INTERPRETER_TOTAL_TEXT_BYTES: usize = 1024 * 1024;

/// One provider entry from `interpreter-list` or `interpreter-describe`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub(crate) struct InterpreterProvider {
    #[serde(default)]
    pub(crate) provider_id: String,
    #[serde(default)]
    pub(crate) owner_app_id: String,
    #[serde(default)]
    pub(crate) owner_app_name: Option<String>,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) contract_version: u32,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) reads: Vec<String>,
    #[serde(default)]
    pub(crate) manifest_digest: String,
    #[serde(default)]
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) connected: bool,
    #[serde(default)]
    pub(crate) max_concurrency: Option<u32>,
    #[serde(default)]
    pub(crate) input_schema: Option<Value>,
    #[serde(default)]
    pub(crate) output_schema: Option<Value>,
    #[serde(default)]
    pub(crate) examples: Option<Value>,
    #[serde(default)]
    pub(crate) runtime: Option<Value>,
    #[serde(default)]
    pub(crate) approved_at: Option<String>,
}

/// The snapshot returned by `interpreter-list`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub(crate) struct InterpreterList {
    #[serde(default)]
    pub(crate) watch_epoch: String,
    #[serde(default)]
    pub(crate) sequence: String,
    #[serde(default)]
    pub(crate) providers: Vec<InterpreterProvider>,
}

/// The parameters of `interpreter-watch`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InterpreterWatchRequest {
    pub(crate) watch_epoch: String,
    pub(crate) since_sequence: String,
    pub(crate) wait_ms: Option<u64>,
}

/// The response of `interpreter-watch`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct InterpreterWatch {
    #[serde(default)]
    pub(crate) reset_required: bool,
    #[serde(default)]
    pub(crate) watch_epoch: String,
    #[serde(default)]
    pub(crate) sequence: String,
    #[serde(default)]
    pub(crate) changed: bool,
}

/// One decoded `displays[]` entry. Unknown media types and malformed images
/// become a safe [`InterpreterDisplay::Fallback`] instead of failing the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InterpreterDisplay {
    Text {
        media_type: String,
        text: String,
    },
    Image {
        media_type: String,
        bytes: Arc<[u8]>,
        alt: Option<String>,
    },
    Fallback {
        media_type: String,
        text: String,
    },
}

/// Retain and account for one server-provided text payload. Oversized text is
/// rejected before it is copied into the UI model.
fn reserve_interpreter_text(text: &str, remaining_total: &mut usize) -> Result<(), &'static str> {
    if text.len() > MAX_INTERPRETER_DISPLAY_TEXT_BYTES {
        return Err("本文が大きすぎます");
    }
    if text.split('\n').count() > MAX_INTERPRETER_DISPLAY_TEXT_LINES {
        return Err("本文の行数が多すぎます");
    }
    if text.len() > *remaining_total {
        return Err("表示の合計が大きすぎます");
    }
    *remaining_total -= text.len();
    Ok(())
}

/// Decode a `displays` array. Missing or non-array values mean an empty array
/// (the caller falls back to `data`). No input can panic or fail the call.
///
/// The returned array is bounded: at most [`MAX_DISPLAYS`] server entries are
/// decoded (plus one explicit fallback row when the server sent more), prose
/// is limited per entry and in total, and image base64 is size-checked before
/// decoding. Every rejection becomes a visible fallback instead of a silent
/// truncation.
pub(crate) fn parse_interpreter_displays(value: Option<&Value>) -> Vec<InterpreterDisplay> {
    parse_interpreter_displays_with_limits(
        value,
        MAX_INTERPRETER_TOTAL_TEXT_BYTES,
        MAX_INTERPRETER_TOTAL_IMAGE_BYTES,
    )
}

fn parse_interpreter_displays_with_limits(
    value: Option<&Value>,
    max_total_text: usize,
    max_total_image: usize,
) -> Vec<InterpreterDisplay> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut remaining_text = max_total_text;
    let mut remaining_image = max_total_image;
    let mut displays: Vec<InterpreterDisplay> =
        Vec::with_capacity(items.len().min(MAX_DISPLAYS + 1));
    for item in items.iter().take(MAX_DISPLAYS) {
        let media_type = item
            .get("media_type")
            .and_then(Value::as_str)
            .map(|media_type| media_type.chars().take(128).collect::<String>())
            .unwrap_or_default();
        let alt = item
            .get("alt")
            .and_then(Value::as_str)
            .map(|alt| alt.chars().take(256).collect::<String>());
        let display = match media_type.as_str() {
            "text/plain" | "text/markdown" => match item.get("text").and_then(Value::as_str) {
                Some(text) => match reserve_interpreter_text(text, &mut remaining_text) {
                    Ok(()) => InterpreterDisplay::Text {
                        media_type,
                        text: text.to_owned(),
                    },
                    Err(reason) => InterpreterDisplay::Fallback {
                        media_type,
                        text: reason.to_owned(),
                    },
                },
                None => InterpreterDisplay::Fallback {
                    media_type,
                    text: "本文がありません".to_owned(),
                },
            },
            "image/png" | "image/jpeg" | "image/webp" => {
                if item.get("encoding").and_then(Value::as_str) != Some("base64") {
                    InterpreterDisplay::Fallback {
                        media_type,
                        text: "画像の形式を解釈できません".to_owned(),
                    }
                } else if let Some(data) = item.get("data").and_then(Value::as_str) {
                    // Estimate the decoded size from the encoded length
                    // before calling the decoder. The encoded payload is
                    // untrusted and may be arbitrarily large.
                    let estimated_decoded = (data.len() / 4).saturating_mul(3);
                    // Base64 padding removes at most two bytes, so this is
                    // a lower bound on the decoded length.
                    let minimum_decoded = estimated_decoded.saturating_sub(2);
                    if data.len() > MAX_INTERPRETER_BASE64_CHARS
                        || minimum_decoded > remaining_image
                    {
                        InterpreterDisplay::Fallback {
                            media_type,
                            text: "画像が大きすぎます".to_owned(),
                        }
                    } else {
                        use base64::Engine as _;
                        match base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) {
                            Ok(bytes)
                                if !bytes.is_empty()
                                    && bytes.len() <= MAX_INTERPRETER_IMAGE_BYTES
                                    && bytes.len() <= remaining_image =>
                            {
                                remaining_image -= bytes.len();
                                InterpreterDisplay::Image {
                                    media_type,
                                    bytes: Arc::from(bytes),
                                    alt,
                                }
                            }
                            Ok(bytes) if bytes.is_empty() => InterpreterDisplay::Fallback {
                                media_type,
                                text: "画像がありません".to_owned(),
                            },
                            Ok(_) => InterpreterDisplay::Fallback {
                                media_type,
                                text: "画像が大きすぎます".to_owned(),
                            },
                            Err(_) => InterpreterDisplay::Fallback {
                                media_type,
                                text: "画像を表示できません".to_owned(),
                            },
                        }
                    }
                } else {
                    InterpreterDisplay::Fallback {
                        media_type,
                        text: "画像がありません".to_owned(),
                    }
                }
            }
            _ => {
                // HTML, SVG and any other non-allowlisted type are never
                // interpreted as markup: keep the type label and plain text.
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("表示できない形式です");
                match reserve_interpreter_text(text, &mut remaining_text) {
                    Ok(()) => InterpreterDisplay::Fallback {
                        media_type,
                        text: text.to_owned(),
                    },
                    Err(reason) => InterpreterDisplay::Fallback {
                        media_type,
                        text: reason.to_owned(),
                    },
                }
            }
        };
        displays.push(display);
    }
    if items.len() > MAX_DISPLAYS {
        displays.push(InterpreterDisplay::Fallback {
            media_type: String::new(),
            text: format!("表示が多すぎます（先頭 {MAX_DISPLAYS} 件のみ表示）"),
        });
    }
    displays
}

/// One `interpreter-call` request. `invocation_id` is generated by the client
/// so a running call can be cancelled from another connection.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InterpreterCallRequest {
    pub(crate) invocation_id: String,
    pub(crate) provider: String,
    pub(crate) input: Value,
    pub(crate) no_cache: bool,
}

/// A successful `interpreter-call` result (status `ok`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InterpreterCallResult {
    pub(crate) invocation_id: String,
    pub(crate) provider_id: String,
    pub(crate) manifest_digest: String,
    pub(crate) data: Value,
    pub(crate) displays: Vec<InterpreterDisplay>,
    pub(crate) partial: bool,
    pub(crate) watermark: Option<String>,
}

/// Why an Interpreter call did not produce a result. The provider being
/// unreachable is distinct from a provider error and from a contract-level
/// rejection; the UI maps each variant to a quiet state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InterpreterCallError {
    /// The provider could not be reached (transport failure or 503
    /// `interpreter_unavailable`). `transport` distinguishes a broken
    /// connection from a healthy server answering an outage.
    Unavailable {
        code: Option<i64>,
        contract_code: String,
        message: String,
        transport: bool,
    },
    /// 409 `interpreter_mismatch`: the cached description was refreshed.
    Mismatch { code: Option<i64>, message: String },
    /// 409 `interpreter_cancelled`: a natural cancellation, not an error.
    Cancelled,
    /// The provider answered `status: "error"`.
    Provider { code: String, message: String },
    /// Another contract failure (429 capacity, 503 buffer exhausted, 502
    /// invalid response, 504 timeout, 403, 404, 413, 400, ...).
    Failed {
        code: Option<i64>,
        contract_code: String,
        message: String,
    },
}

impl InterpreterCallError {
    /// Whether this failure says the connection itself is unhealthy.
    pub(crate) fn affects_status(&self) -> bool {
        matches!(
            self,
            Self::Unavailable {
                transport: true,
                ..
            }
        )
    }

    fn from_rpc(error: InterpreterRpcError) -> Self {
        if error.affects_status {
            return Self::Unavailable {
                code: error.code,
                contract_code: "interpreter_unavailable".to_owned(),
                message: error.message,
                transport: true,
            };
        }
        match error.contract_code.as_str() {
            "interpreter_cancelled" => Self::Cancelled,
            "interpreter_mismatch" => Self::Mismatch {
                code: error.code,
                message: error.message,
            },
            "interpreter_unavailable" => Self::Unavailable {
                code: error.code,
                contract_code: error.contract_code,
                message: error.message,
                transport: false,
            },
            _ => Self::Failed {
                code: error.code,
                contract_code: error.contract_code,
                message: error.message,
            },
        }
    }
}

/// A JSON-RPC failure of the Interpreter control RPCs (`list`, `describe`,
/// `watch`, `cancel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InterpreterRpcError {
    pub(crate) code: Option<i64>,
    pub(crate) contract_code: String,
    pub(crate) message: String,
    pub(crate) affects_status: bool,
}

impl InterpreterRpcError {
    #[allow(dead_code)]
    fn unsupported() -> Self {
        Self {
            code: Some(501),
            contract_code: "unsupported".to_owned(),
            message: "Interpreter RPC is not supported by this server".to_owned(),
            affects_status: false,
        }
    }

    pub(crate) fn is_unsupported(&self) -> bool {
        self.code == Some(501) || self.contract_code == "unsupported"
    }
}

fn default_contract_code(code: Option<i64>) -> String {
    match code {
        Some(400) => "invalid_request",
        Some(401) => "unauthenticated",
        Some(403) => "forbidden",
        Some(404) => "not_found",
        Some(409) => "conflict",
        Some(413) => "interpreter_input_too_large",
        Some(429) => "interpreter_capacity",
        Some(501) => "unsupported",
        Some(502) => "interpreter_invalid_response",
        Some(503) => "interpreter_unavailable",
        Some(504) => "interpreter_timeout",
        _ => "interpreter_error",
    }
    .to_owned()
}

fn interpreter_rpc_error(failure: RpcFailure) -> InterpreterRpcError {
    let contract_code = failure
        .contract_code
        .as_deref()
        .map(str::to_owned)
        .unwrap_or_else(|| default_contract_code(failure.code));
    InterpreterRpcError {
        code: failure.code,
        contract_code,
        message: failure.message,
        affects_status: failure.affects_status,
    }
}

fn interpreter_invalid_response(message: impl Into<String>) -> InterpreterRpcError {
    InterpreterRpcError {
        code: Some(502),
        contract_code: "interpreter_invalid_response".to_owned(),
        message: message.into(),
        affects_status: false,
    }
}

/// Blocking Interpreter v2 client over the local UDS bridge. It is `Send +
/// Sync` so a background worker can call and cancel without blocking the UI
/// thread, and it remembers the latest `describe`/`list` entries so every call
/// pins `provider_id` + `manifest_digest` (contract §4.3).
pub(crate) struct RpcInterpreterTransport {
    socket: String,
    providers: Mutex<BTreeMap<String, InterpreterProvider>>,
    legacy: AtomicBool,
}

const INTERPRETER_CALL_TIMEOUT: Duration = Duration::from_secs(130);
const INTERPRETER_CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

impl RpcInterpreterTransport {
    pub(crate) fn new(socket: String) -> Self {
        Self {
            socket,
            providers: Mutex::new(BTreeMap::new()),
            legacy: AtomicBool::new(false),
        }
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, InterpreterRpcError> {
        rpc_detailed_at_timeout(&self.socket, method, params, timeout)
            .map_err(interpreter_rpc_error)
    }

    fn remember_provider(&self, provider: &InterpreterProvider) {
        if provider.name.is_empty() {
            return;
        }
        self.providers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(provider.name.clone(), provider.clone());
    }

    fn cached_provider(&self, name: &str) -> Option<InterpreterProvider> {
        self.providers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .cloned()
    }

    fn describe_remote(&self, name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
        let value = self.request(
            "interpreter-describe",
            json!({ "name": name }),
            INTERPRETER_CONTROL_TIMEOUT,
        )?;
        let provider: InterpreterProvider = serde_json::from_value(value).map_err(|error| {
            interpreter_invalid_response(format!("interpreter-describe の解釈に失敗: {error}"))
        })?;
        self.remember_provider(&provider);
        Ok(provider)
    }

    fn resolve_provider(&self, name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
        if let Some(provider) = self.cached_provider(name) {
            return Ok(provider);
        }
        self.describe_remote(name)
    }

    fn parse_call_response(
        &self,
        value: Value,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError> {
        match value.get("status").and_then(Value::as_str) {
            Some("error") => {
                let error = value.get("error").cloned().unwrap_or(Value::Null);
                let code = error
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("interpreter_error")
                    .to_owned();
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("実行できませんでした")
                    .to_owned();
                Err(InterpreterCallError::Provider { code, message })
            }
            Some("ok") => {
                let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
                Ok(InterpreterCallResult {
                    invocation_id: text("invocation_id")
                        .unwrap_or_else(|| request.invocation_id.clone()),
                    provider_id: text("provider_id").unwrap_or_default(),
                    manifest_digest: text("manifest_digest").unwrap_or_default(),
                    data: value.get("data").cloned().unwrap_or(Value::Null),
                    displays: parse_interpreter_displays(value.get("displays")),
                    partial: value
                        .get("partial")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    watermark: text("watermark"),
                })
            }
            _ => Err(InterpreterCallError::Failed {
                code: Some(502),
                contract_code: "interpreter_invalid_response".to_owned(),
                message: "interpreter-call の status を解釈できません".to_owned(),
            }),
        }
    }

    /// Local non-node `wiki-server` has no node-backed Interpreter v2 bridge
    /// (it answers 501 `unsupported`). Fall back to its local `provider_call`
    /// shape so the built-in Wiki providers keep working.
    fn legacy_call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError> {
        let mut params = json!({
            "name": request.provider,
            "id": request
                .input
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "args": "",
        });
        if let Some(depth) = request.input.get("depth").and_then(Value::as_u64) {
            params["depth"] = json!(depth);
        }
        let value = match rpc_detailed_at_timeout(
            &self.socket,
            "provider_call",
            params,
            INTERPRETER_CONTROL_TIMEOUT,
        ) {
            Ok(value) => value,
            Err(failure) => {
                return Err(InterpreterCallError::from_rpc(interpreter_rpc_error(
                    failure,
                )));
            }
        };
        if value.get("status").and_then(Value::as_str) == Some("error") {
            let error = value.get("error").cloned().unwrap_or(Value::Null);
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("interpreter_error")
                .to_owned();
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("実行できませんでした")
                .to_owned();
            return Err(InterpreterCallError::Provider { code, message });
        }
        let mut displays = parse_interpreter_displays(value.get("displays"));
        if displays.is_empty()
            && let Some(display) = value.get("display").and_then(Value::as_str)
        {
            let media_type = value
                .get("media_type")
                .and_then(Value::as_str)
                .unwrap_or("text/plain")
                .to_owned();
            displays.push(match media_type.as_str() {
                "text/plain" | "text/markdown" => InterpreterDisplay::Text {
                    media_type,
                    text: display.to_owned(),
                },
                _ => InterpreterDisplay::Fallback {
                    media_type,
                    text: display.to_owned(),
                },
            });
        }
        Ok(InterpreterCallResult {
            invocation_id: request.invocation_id.clone(),
            provider_id: String::new(),
            manifest_digest: String::new(),
            data: value.get("data").cloned().unwrap_or(Value::Null),
            displays,
            partial: value
                .get("partial")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            watermark: None,
        })
    }
}

impl InterpreterTransport for RpcInterpreterTransport {
    fn list(&self) -> Result<InterpreterList, InterpreterRpcError> {
        let value = self.request("interpreter-list", json!({}), INTERPRETER_CONTROL_TIMEOUT)?;
        let list: InterpreterList = serde_json::from_value(value).map_err(|error| {
            interpreter_invalid_response(format!("interpreter-list の解釈に失敗: {error}"))
        })?;
        for provider in &list.providers {
            self.remember_provider(provider);
        }
        Ok(list)
    }

    fn describe(&self, name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
        self.describe_remote(name)
    }

    fn call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError> {
        if self.legacy.load(Ordering::Relaxed) {
            return self.legacy_call(request);
        }
        let provider = match self.resolve_provider(&request.provider) {
            Ok(provider) => provider,
            Err(error) if error.is_unsupported() => {
                self.legacy.store(true, Ordering::Relaxed);
                return self.legacy_call(request);
            }
            Err(error) => return Err(InterpreterCallError::from_rpc(error)),
        };
        let params = json!({
            "invocation_id": request.invocation_id,
            "provider": request.provider,
            "provider_id": provider.provider_id,
            "manifest_digest": provider.manifest_digest,
            "input": request.input,
            "no_cache": request.no_cache,
        });
        match rpc_detailed_at_timeout(
            &self.socket,
            "interpreter-call",
            params,
            INTERPRETER_CALL_TIMEOUT,
        ) {
            Ok(value) => self.parse_call_response(value, request),
            Err(failure) if failure.code == Some(501) => {
                self.legacy.store(true, Ordering::Relaxed);
                self.legacy_call(request)
            }
            Err(failure) => {
                let contract_code = failure
                    .contract_code
                    .as_deref()
                    .map(str::to_owned)
                    .unwrap_or_else(|| default_contract_code(failure.code));
                if contract_code == "interpreter_mismatch" {
                    // The pinned registration moved. Refresh the cached
                    // description so the next run uses the new digest.
                    let _ = self.describe_remote(&request.provider);
                    return Err(InterpreterCallError::Mismatch {
                        code: failure.code,
                        message: failure.message,
                    });
                }
                if contract_code == "interpreter_cancelled" {
                    return Err(InterpreterCallError::Cancelled);
                }
                Err(InterpreterCallError::from_rpc(interpreter_rpc_error(
                    failure,
                )))
            }
        }
    }

    fn cancel(&self, invocation_id: &str) -> Result<(), InterpreterRpcError> {
        let value = self.request(
            "interpreter-cancel",
            json!({ "invocation_id": invocation_id }),
            INTERPRETER_CONTROL_TIMEOUT,
        )?;
        if value.get("cancelled").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(InterpreterRpcError {
                code: None,
                contract_code: "interpreter_error".to_owned(),
                message: "キャンセルできませんでした".to_owned(),
                affects_status: false,
            })
        }
    }

    fn watch(
        &self,
        request: &InterpreterWatchRequest,
    ) -> Result<InterpreterWatch, InterpreterRpcError> {
        let wait_ms = request.wait_ms.unwrap_or(20_000).min(20_000);
        let value = self.request(
            "interpreter-watch",
            json!({
                "watch_epoch": request.watch_epoch,
                "since_sequence": request.since_sequence,
                "wait_ms": wait_ms,
            }),
            Duration::from_millis(wait_ms.saturating_add(5_000)),
        )?;
        serde_json::from_value(value).map_err(|error| {
            interpreter_invalid_response(format!("interpreter-watch の解釈に失敗: {error}"))
        })
    }
}

/// Blocking Interpreter v2 transport used by the background call/watch workers.
pub(crate) trait InterpreterTransport: Send + Sync {
    fn list(&self) -> Result<InterpreterList, InterpreterRpcError>;
    #[allow(dead_code)]
    fn describe(&self, name: &str) -> Result<InterpreterProvider, InterpreterRpcError>;
    fn call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError>;
    fn cancel(&self, invocation_id: &str) -> Result<(), InterpreterRpcError>;
    fn watch(
        &self,
        request: &InterpreterWatchRequest,
    ) -> Result<InterpreterWatch, InterpreterRpcError>;
}

// ---------------------------------------------------------------------------
// WikiSource
// ---------------------------------------------------------------------------

pub(crate) trait WikiSource {
    /// Stable identity of the connected store. Cached bases and the write log
    /// are scoped to it so switching between a node and a local server cannot
    /// mix write histories.
    fn identity(&self) -> String;
    fn status(&self) -> Source;
    fn summaries(&self) -> Vec<Summary>;
    fn refresh(&self) -> Result<Vec<Summary>, String>;
    fn workspace(&self, id: &str) -> Result<Workspace, String>;
    /// Reads the current view even when the source still considers itself
    /// offline. Basis verification must not accept the offline cache as proof
    /// that a write token is current.
    fn fresh_workspace(&self, id: &str) -> Result<Workspace, BasisFailure>;
    fn search(&self, query: &str) -> Result<Vec<Summary>, String>;
    /// Sends one logical write under the new save contract. A failed write
    /// whose outcome is unknown is not retried by the source; the coordinator
    /// must resend the same plan.
    fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError>;
    /// A Send transport used by the production save worker. Sources without one
    /// (the in-process test fake) run through the immediate test runner.
    fn save_transport(&self) -> Option<Arc<dyn SaveTransport>> {
        None
    }
    /// A Send transport for the background subscribe/resume worker. Sources
    /// without one use the explicit-refresh fallback.
    fn subscription_transport(&self) -> Option<Arc<dyn SubscriptionTransport>> {
        None
    }
    fn subscription_condition(&self) -> String {
        "wiki".to_owned()
    }
    fn subscription_checkpoint(&self, _condition: &str) -> Option<SubscriptionCheckpoint> {
        None
    }
    fn store_subscription_checkpoint(
        &self,
        _condition: &str,
        _checkpoint: Option<SubscriptionCheckpoint>,
    ) {
    }
    /// Poll interval for servers without subscribe/resume. `None` means the
    /// explicit refresh action is the fallback.
    fn subscription_fallback_interval(&self) -> Option<Duration> {
        None
    }
    /// Records a completed worker result on the source's cache/connection
    /// state. The result itself is applied to the buffers on the UI thread.
    fn record_save_outcome(&self, _plan: &WritePlan, _result: &Result<WriteReceipt, SourceError>) {}
    fn record_basis_result(&self, _id: &str, _result: &Result<Workspace, BasisFailure>) {}
    /// Writes subscription-applied server state into the source's offline
    /// cache. Called before the subscription cursor is persisted so an
    /// offline restart cannot show older content than the cursor promises.
    fn record_subscription_state(
        &self,
        _contents: &[Content],
        _summaries: &[Summary],
        _removed: &[String],
    ) {
    }
    /// Replaces the offline cache's list with one fixed subscription snapshot
    /// and keeps only the cached bodies the snapshot still contains.
    fn replace_subscription_snapshot(&self, _contents: &[Content], _summaries: &[Summary]) {}
    fn create_page(&self, title: &str, body: &str) -> Result<Content, String>;
    /// Creates a page with explicit attributes (`wiki.*`, `user.*`, ...) and
    /// kinds. Sources that predate the extension fall back to a plain create.
    fn create_page_with(
        &self,
        title: &str,
        body: &str,
        _attributes: &[Attribute],
        _kinds: &[String],
    ) -> Result<Content, String> {
        self.create_page(title, body)
    }
    /// Stores an attachment original and returns its `kind=attachment` Content.
    fn attachment_put(&self, name: &str, media_type: &str, bytes: &[u8])
    -> Result<Content, String>;
    /// Reads the original bytes for an attachment Content and verifies them
    /// against the Content's `attachment.hash`.
    fn attachment_get(&self, id: &str, hash: &str) -> Result<Vec<u8>, String>;
    /// The latest failure for this attachment, when the source has attempted
    /// to fetch it. A missing/unsupported/rejected state is not "loading"; it
    /// is cleared by a later successful fetch.
    fn attachment_failure(&self, _id: &str, _hash: &str) -> Option<AttachmentFailure> {
        None
    }
    /// Renames a page through `update_meta`, checked against `rev`. The body is
    /// untouched; the returned `Content` carries the new revision.
    fn update_title(&self, id: &str, rev: u64, title: &str) -> Result<Content, SourceError>;
    /// Replaces a page's attributes through `update_meta`, checked against
    /// `rev`. The body is untouched; the returned `Content` carries the new
    /// revision. Used by settings and the inspector's `user.*` editor.
    fn update_attributes(
        &self,
        _id: &str,
        _rev: u64,
        _attributes: &[Attribute],
    ) -> Result<Content, SourceError> {
        Err(SourceError::plain("属性を更新できません"))
    }
    /// Deletes the page through the `delete` RPC, checked against `rev`. A
    /// 409 carries the structured conflict so the caller can tell it apart
    /// from a transport failure.
    fn delete(&self, id: &str, rev: u64) -> Result<(), SourceError>;
    /// Fetches the visible Interpreter providers (`interpreter-list`).
    #[allow(dead_code)]
    fn interpreter_list(&self) -> Result<InterpreterList, InterpreterRpcError> {
        Err(InterpreterRpcError::unsupported())
    }
    /// Fetches one provider description by name (`interpreter-describe`).
    #[allow(dead_code)]
    fn interpreter_describe(
        &self,
        _name: &str,
    ) -> Result<InterpreterProvider, InterpreterRpcError> {
        Err(InterpreterRpcError::unsupported())
    }
    /// Calls one Interpreter provider with a pinned provider identity.
    fn interpreter_call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError>;
    /// Cancels a running invocation from another connection.
    #[allow(dead_code)]
    fn interpreter_cancel(&self, _invocation_id: &str) -> Result<(), InterpreterRpcError> {
        Err(InterpreterRpcError::unsupported())
    }
    /// Long-polls for provider list changes (`interpreter-watch`).
    #[allow(dead_code)]
    fn interpreter_watch(
        &self,
        _request: &InterpreterWatchRequest,
    ) -> Result<InterpreterWatch, InterpreterRpcError> {
        Err(InterpreterRpcError::unsupported())
    }
    /// A `Send + Sync` transport for the background Interpreter workers.
    fn interpreter_transport(&self) -> Option<Arc<dyn InterpreterTransport>> {
        None
    }
    fn session(&self) -> Option<SessionFile>;
    fn store_session(&self, session: SessionFile);
    /// The palette frecency recorded in the cache (D-54).
    fn frecency(&self) -> Vec<FrecencyEntry>;
    /// Replaces the cached palette frecency.
    fn store_frecency(&self, entries: Vec<FrecencyEntry>);
}

/// Pure subscribe/resume RPC used by the background subscription worker. It
/// never touches the source's RefCell cache or status.
pub(crate) struct RpcSubscriptionTransport {
    socket: String,
}

impl RpcSubscriptionTransport {
    pub(crate) fn new(socket: String) -> Self {
        Self { socket }
    }
}

impl SubscriptionTransport for RpcSubscriptionTransport {
    fn subscribe(&self, condition: &str) -> Result<SubscribeStart, SubscriptionCallError> {
        match rpc_detailed_at(
            &self.socket,
            "subscribe",
            json!({"condition": {"kind": condition}, "snapshot": true}),
        ) {
            Ok(value) => serde_json::from_value(value)
                .map_err(|error| SubscriptionCallError::Other(error.to_string())),
            Err(failure) if failure.code == Some(404) => Err(SubscriptionCallError::Unsupported),
            Err(failure) => Err(SubscriptionCallError::Other(failure.message)),
        }
    }

    fn resume(
        &self,
        subscription: &str,
        cursor: &str,
        timeout_ms: u64,
        condition: &str,
    ) -> Result<SubscriptionEvent, SubscriptionCallError> {
        match rpc_detailed_at(
            &self.socket,
            "resume",
            json!({
                "subscription": subscription,
                "cursor": cursor,
                "timeout_ms": timeout_ms,
                "condition": {"kind": condition},
            }),
        ) {
            Ok(value) => serde_json::from_value(value)
                .map_err(|error| SubscriptionCallError::Other(error.to_string())),
            Err(failure) if failure.code == Some(404) => Err(SubscriptionCallError::Unsupported),
            Err(failure) => Err(SubscriptionCallError::Other(failure.message)),
        }
    }
}

pub(crate) struct LocalSource {
    snapshot: bool,
    cache: RefCell<CacheFile>,
    /// Attachment originals already fetched in this process, keyed by
    /// `(ContentId, verified SHA-256)` and used as an LRU so a hit never serves
    /// another Content's bytes and the cache stays bounded. The server owns the
    /// durable CAS; the GUI verifies the bytes against the Content's hash
    /// before caching them.
    attachment_cache: RefCell<AttachmentCache>,
    attachment_clock: Cell<u64>,
    /// Latest failed fetch per `(ContentId, hash)` with its LRU stamp. Bounded
    /// like the success cache so a missing attachment does not remain in
    /// loading forever and the entry just recorded is never the one evicted.
    attachment_failures: RefCell<BTreeMap<(String, String), (u64, AttachmentFailure)>>,
    socket: String,
    interpreter: Arc<RpcInterpreterTransport>,
    status: Cell<Source>,
}

/// Pure save RPC used by both the in-process source and the worker transport.
/// It never touches the source's RefCell cache or status.
pub(crate) fn send_save_plan_at(
    socket: &str,
    plan: &WritePlan,
) -> Result<WriteReceipt, SourceError> {
    let value = if plan.operations.len() == 1 {
        let operation = &plan.operations[0];
        rpc_detailed_at(
            socket,
            "save",
            json!({
                "request_id": plan.request_id,
                "id": operation.id,
                "edit_token": operation.basis.edit_token,
                "body": operation.body,
            }),
        )
    } else {
        rpc_detailed_at(
            socket,
            "save_batch",
            json!({
                "request_id": plan.request_id,
                "operations": plan.operations.iter().map(|operation| json!({
                    "id": operation.id,
                    "edit_token": operation.basis.edit_token,
                    "body": operation.body,
                })).collect::<Vec<_>>(),
            }),
        )
    };
    let value = match value {
        Ok(value) => value,
        Err(failure) => {
            let has_conflict = failure.conflict.is_some();
            let kind = if failure.is_transient() {
                WriteFailureKind::Unknown
            } else if failure.deletion_conflict {
                WriteFailureKind::DeletionConflict
            } else if has_conflict {
                WriteFailureKind::Conflict
            } else if failure.code == Some(410) {
                WriteFailureKind::TokenExpired
            } else {
                WriteFailureKind::Rejected
            };
            return Err(SourceError {
                message: failure.message,
                conflict: failure.conflict,
                kind,
            });
        }
    };
    let mut receipt: WriteReceipt = serde_json::from_value(value).map_err(|error| SourceError {
        message: format!("save の受領結果を解釈できません: {error}"),
        conflict: None,
        kind: WriteFailureKind::Unknown,
    })?;
    for operation in &plan.operations {
        if let Some(result) = receipt.operation_mut(&operation.id)
            && result.status == WriteStatus::Saved
        {
            result.stored_body = Some(normalize_body(&operation.body));
        }
    }
    Ok(receipt)
}

fn fetch_workspace_at(socket: &str, id: &str) -> Result<Workspace, BasisFailure> {
    let value = rpc_detailed_at(socket, "workspace", json!({ "id": id })).map_err(|failure| {
        BasisFailure {
            message: failure.message,
            affects_status: failure.affects_status,
        }
    })?;
    serde_json::from_value(value)
        .map_err(|error| BasisFailure::unhealthy(format!("workspace の解釈に失敗: {error}")))
}

/// Send-capable transport for the production save worker.
pub(crate) struct RpcSaveTransport {
    socket: String,
}

impl RpcSaveTransport {
    pub(crate) fn new(socket: String) -> Self {
        Self { socket }
    }
}

impl SaveTransport for RpcSaveTransport {
    fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError> {
        send_save_plan_at(&self.socket, plan)
    }

    fn fresh_workspace(&self, id: &str) -> Result<Workspace, BasisFailure> {
        fetch_workspace_at(&self.socket, id)
    }
}

impl LocalSource {
    pub(crate) fn connect(snapshot: bool) -> Self {
        let socket = socket_path();
        let mut cached = load_cache().unwrap_or_default();
        let status = match load_summaries() {
            Ok(summaries) => {
                eprintln!("wiki-gui: loaded list from {socket}");
                cached.summaries = summaries;
                let _ = write_cache(&cached);
                Source::Server
            }
            Err(error) => {
                if !cached.summaries.is_empty() {
                    eprintln!("wiki-gui: server unavailable ({error}); using offline cache");
                    Source::Offline
                } else if snapshot {
                    eprintln!("wiki-gui: server unavailable ({error}); using built-in fixture");
                    Source::Fallback
                } else {
                    eprintln!("wiki-gui: server unavailable ({error}); starting empty");
                    Source::Empty
                }
            }
        };
        Self {
            snapshot,
            cache: RefCell::new(cached),
            attachment_cache: RefCell::new(BTreeMap::new()),
            attachment_clock: Cell::new(0),
            attachment_failures: RefCell::new(BTreeMap::new()),
            interpreter: Arc::new(RpcInterpreterTransport::new(socket.clone())),
            socket,
            status: Cell::new(status),
        }
    }

    fn attachment_clock_tick(&self) -> u64 {
        let next = self.attachment_clock.get().wrapping_add(1);
        self.attachment_clock.set(next);
        next
    }

    /// Stores one verified original under `(id, hash)` and evicts the least
    /// recently used entry when the cache exceeds its bound.
    fn cache_attachment(&self, id: &str, hash: &str, bytes: &[u8]) {
        let tick = self.attachment_clock_tick();
        let mut cache = self.attachment_cache.borrow_mut();
        cache.insert((id.to_owned(), hash.to_owned()), (tick, bytes.to_vec()));
        while cache.len() > MAX_ATTACHMENT_CACHE_ENTRIES {
            let oldest = cache
                .iter()
                .min_by_key(|(_, (stamp, _))| *stamp)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    cache.remove(&key);
                }
                None => break,
            }
        }
    }

    /// Records the latest attachment fetch failure so callers can render a
    /// missing/error state instead of an indefinite loading row.
    fn record_attachment_failure(&self, id: &str, hash: &str, failure: AttachmentFailure) {
        let tick = self.attachment_clock_tick();
        let mut failures = self.attachment_failures.borrow_mut();
        failures.insert((id.to_owned(), hash.to_owned()), (tick, failure));
        while failures.len() > MAX_ATTACHMENT_CACHE_ENTRIES {
            let oldest = failures
                .iter()
                .min_by_key(|(_, (stamp, _))| *stamp)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else {
                break;
            };
            failures.remove(&key);
        }
    }

    fn clear_attachment_failure(&self, id: &str, hash: &str) {
        self.attachment_failures
            .borrow_mut()
            .remove(&(id.to_owned(), hash.to_owned()));
    }

    /// Turn one failed attachment RPC into a user-facing message and a stable
    /// state. A server-declared missing original and an unsupported endpoint
    /// do not flip the whole connection offline.
    fn note_attachment_failure(&self, failure: &RpcFailure) -> AttachmentFailure {
        let detail = &failure.message;
        if failure.affects_status {
            let message = format!("添付を取得できません: {detail}");
            self.note_failure(&message);
            return AttachmentFailure::Unavailable(message);
        }
        self.mark_connected();
        let transient = failure.is_transient();
        let failure = match failure.code {
            Some(404) => AttachmentFailure::Missing(format!(
                "添付の原本が見つかりません（欠損または未同期）: {detail}"
            )),
            Some(400) => AttachmentFailure::Missing(format!("添付の参照がありません: {detail}")),
            Some(501) => AttachmentFailure::Unsupported(format!(
                "このサーバーは添付取得に対応していません: {detail}"
            )),
            Some(429) if transient => AttachmentFailure::Unavailable(format!(
                "添付を取得できません（要求が多すぎます）: {detail}"
            )),
            _ if transient => AttachmentFailure::Unavailable(format!(
                "添付を取得できません（ノードが一時的に利用できません）: {detail}"
            )),
            _ => AttachmentFailure::Rejected(format!("添付を取得できません: {detail}")),
        };
        eprintln!("wiki-gui: {}", failure.message());
        failure
    }

    /// A workspace read for an attachment is followed by the renderer's
    /// attachment fetch. Preflight the original here so a missing or
    /// unsupported original records its failure state while the workspace
    /// metadata still loads. A permanent failure is not fetched again here; a
    /// successful preflight fills the attachment cache for the renderer's next
    /// call.
    fn verify_attachment_workspace(&self, workspace: &Workspace) {
        let page = &workspace.page;
        let is_attachment =
            page.kinds.iter().any(|kind| kind == "attachment") || page.content_type == "attachment";
        if !is_attachment {
            return;
        }
        let Some(hash) = attribute_string(&page.attributes, "attachment", "hash") else {
            self.record_attachment_failure(
                &page.id,
                "",
                AttachmentFailure::Missing(
                    "添付の参照がありません（attachment.hash がありません）".to_owned(),
                ),
            );
            return;
        };
        if self
            .attachment_failure(&page.id, &hash)
            .is_some_and(|failure| !failure.is_transient())
        {
            return;
        }
        let _ = self.attachment_get(&page.id, &hash);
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
        eprintln!("wiki-gui: {error}");
    }

    /// The server answered, so the connection is healthy again.
    fn mark_connected(&self) {
        self.status.set(Source::Server);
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

    /// Keeps the offline cache in step with a successful save receipt. A
    /// conflicted acceptance is deliberately not installed: its body may not be
    /// the normal value the node selected.
    fn remember_receipt(&self, plan: &WritePlan, receipt: &WriteReceipt) {
        let mut cache = self.cache.borrow_mut();
        let mut changed = false;
        for operation in &plan.operations {
            let Some(result) = receipt.operation(&operation.id) else {
                continue;
            };
            if result.status != WriteStatus::Saved {
                continue;
            }
            let body = result
                .stored_body
                .clone()
                .unwrap_or_else(|| normalize_body(&operation.body));
            if let Some(workspace) = cache.workspaces.get_mut(&operation.id) {
                workspace.page.body = body;
                workspace.page.rev = result.rev;
                workspace.page.updated_at = result.updated_at;
                workspace.page.updated_label = "たった今".to_owned();
                workspace.page.edit_token = result.edit_token.clone();
                workspace.page.update_id = result.update_id.clone();
                workspace.page.body_update_id = result.body_update_id.clone();
                let mut summary = Summary::from(&workspace.page);
                if let Some(existing) = cache
                    .summaries
                    .iter_mut()
                    .find(|item| item.id == operation.id)
                {
                    summary.outgoing_count = existing.outgoing_count;
                    summary.backlinks_count = existing.backlinks_count;
                    *existing = summary;
                }
                changed = true;
            } else if let Some(existing) = cache
                .summaries
                .iter_mut()
                .find(|item| item.id == operation.id)
            {
                existing.rev = result.rev;
                existing.excerpt = excerpt_of(&body);
                changed = true;
            }
        }
        if changed && let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: cache write failed: {error}");
        }
    }

    fn remember(&self, content: &Content) {
        let mut summary = Summary::from(content);
        let mut cache = self.cache.borrow_mut();
        if let Some(workspace) = cache.workspaces.get_mut(&content.id) {
            workspace.page = content.clone();
        }
        if let Some(existing) = cache
            .summaries
            .iter_mut()
            .find(|item| item.id == summary.id)
        {
            // A save/title response has no link counts. Keep the last known
            // counts until the next workspace metadata read replaces them.
            summary.outgoing_count = existing.outgoing_count;
            summary.backlinks_count = existing.backlinks_count;
            *existing = summary;
        } else {
            cache.summaries.insert(0, summary);
        }
        if let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: cache write failed: {error}");
        }
    }

    fn workspace_rpc(&self, id: &str) -> Result<Workspace, String> {
        match rpc_detailed_at(&self.socket, "workspace", json!({ "id": id })) {
            Ok(value) => match serde_json::from_value::<Workspace>(value) {
                Ok(workspace) => {
                    self.mark_connected();
                    let (outgoing, backlinks) = link_counts(&workspace.links);
                    let mut cache = self.cache.borrow_mut();
                    if let Some(summary) = cache
                        .summaries
                        .iter_mut()
                        .find(|summary| summary.id == workspace.page.id)
                    {
                        summary.outgoing_count = Some(outgoing);
                        summary.backlinks_count = Some(backlinks);
                    }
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

/// Upserts one Summary into the cached list, keeping link counts the incoming
/// value omitted. Returns whether the list changed.
fn upsert_cached_summary(summaries: &mut Vec<Summary>, incoming: &Summary) -> bool {
    if let Some(existing) = summaries
        .iter_mut()
        .find(|summary| summary.id == incoming.id)
    {
        let mut next = incoming.clone();
        if next.outgoing_count.is_none() {
            next.outgoing_count = existing.outgoing_count;
        }
        if next.backlinks_count.is_none() {
            next.backlinks_count = existing.backlinks_count;
        }
        if next.thumbnail.is_none() {
            next.thumbnail = existing.thumbnail.clone();
        }
        if *existing == next {
            return false;
        }
        *existing = next;
        true
    } else {
        summaries.insert(0, incoming.clone());
        true
    }
}

/// Applies one subscription batch to the offline cache. Cached bodies are
/// updated for Contents that already have a workspace; a Content never read
/// keeps no body cache. Returns whether the cache changed.
fn apply_subscription_cache(
    cache: &mut CacheFile,
    contents: &[Content],
    summaries: &[Summary],
    removed: &[String],
) -> bool {
    let mut changed = false;
    for content in contents {
        if let Some(workspace) = cache.workspaces.get_mut(&content.id)
            && content.rev >= workspace.page.rev
        {
            workspace.page = content.clone();
            changed = true;
        }
    }
    for summary in summaries {
        changed |= upsert_cached_summary(&mut cache.summaries, summary);
    }
    for id in removed {
        changed |= cache.workspaces.remove(id).is_some();
        let before = cache.summaries.len();
        cache.summaries.retain(|summary| summary.id != *id);
        changed |= before != cache.summaries.len();
    }
    changed
}

/// Replaces the cached list with a fixed subscription snapshot. Cached bodies
/// outside the snapshot (deleted or no longer in the scope) are dropped.
fn replace_subscription_snapshot_cache(
    cache: &mut CacheFile,
    contents: &[Content],
    summaries: &[Summary],
) -> bool {
    let by_id: BTreeMap<&str, &Content> = contents
        .iter()
        .map(|content| (content.id.as_str(), content))
        .collect();
    cache.workspaces.retain(|id, workspace| {
        if let Some(content) = by_id.get(id.as_str()) {
            if content.rev >= workspace.page.rev {
                workspace.page = (*content).clone();
            }
            true
        } else {
            false
        }
    });
    let old = std::mem::take(&mut cache.summaries);
    let mut next = Vec::with_capacity(summaries.len());
    for summary in summaries {
        let mut item = summary.clone();
        if let Some(previous) = old.iter().find(|previous| previous.id == item.id) {
            if item.rev > 0 && previous.rev > item.rev {
                item = previous.clone();
            }
            if item.outgoing_count.is_none() {
                item.outgoing_count = previous.outgoing_count;
            }
            if item.backlinks_count.is_none() {
                item.backlinks_count = previous.backlinks_count;
            }
            if item.thumbnail.is_none() {
                item.thumbnail = previous.thumbnail.clone();
            }
        }
        next.push(item);
    }
    cache.summaries = next;
    true
}

impl WikiSource for LocalSource {
    fn status(&self) -> Source {
        self.status.get()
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
                Err(error)
            }
        }
    }

    fn fresh_workspace(&self, id: &str) -> Result<Workspace, BasisFailure> {
        let result = fetch_workspace_at(&self.socket, id);
        self.record_basis_result(id, &result);
        result
    }

    fn workspace(&self, id: &str) -> Result<Workspace, String> {
        let workspace = match self.status.get() {
            Source::Server => self.workspace_rpc(id),
            Source::Offline => {
                if let Some(workspace) = self.cache.borrow().workspaces.get(id).cloned() {
                    Ok(workspace)
                } else {
                    // Nothing cached: a load retry may reconnect to the server.
                    self.workspace_rpc(id)
                }
            }
            Source::Fallback => {
                let title = self.title_of(id);
                crate::fixtures::fixture_workspace(id, &title)
                    .ok_or_else(|| "フォールバックにこのページのデータがありません。".to_owned())
            }
            Source::Empty => Err("ページがありません。".to_owned()),
        }?;
        self.verify_attachment_workspace(&workspace);
        Ok(workspace)
    }

    fn search(&self, query: &str) -> Result<Vec<Summary>, String> {
        if self.status.get() != Source::Server {
            return Err("検索サーバーに接続できません".to_owned());
        }
        let value = match rpc_detailed_at(&self.socket, "search", json!({ "query": query })) {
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

    fn identity(&self) -> String {
        self.socket.clone()
    }

    fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError> {
        let result = send_save_plan_at(&self.socket, plan);
        self.record_save_outcome(plan, &result);
        result
    }

    fn save_transport(&self) -> Option<Arc<dyn SaveTransport>> {
        Some(Arc::new(RpcSaveTransport::new(self.socket.clone())))
    }

    fn subscription_transport(&self) -> Option<Arc<dyn SubscriptionTransport>> {
        Some(Arc::new(RpcSubscriptionTransport::new(self.socket.clone())))
    }

    fn subscription_checkpoint(&self, condition: &str) -> Option<SubscriptionCheckpoint> {
        let key = format!("{}|{condition}", self.socket);
        self.cache.borrow().subscriptions.get(&key).cloned()
    }

    fn store_subscription_checkpoint(
        &self,
        condition: &str,
        checkpoint: Option<SubscriptionCheckpoint>,
    ) {
        let key = format!("{}|{condition}", self.socket);
        let mut cache = self.cache.borrow_mut();
        let changed = match checkpoint {
            Some(checkpoint) => {
                cache.subscriptions.insert(key, checkpoint);
                true
            }
            None => cache.subscriptions.remove(&key).is_some(),
        };
        if changed && let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: subscription checkpoint write failed: {error}");
        }
    }

    fn subscription_fallback_interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(2000))
    }

    fn record_save_outcome(&self, plan: &WritePlan, result: &Result<WriteReceipt, SourceError>) {
        match result {
            Ok(receipt) => {
                self.mark_connected();
                self.remember_receipt(plan, receipt);
            }
            Err(error) if error.is_unknown() => self.note_failure(&error.to_string()),
            Err(_) => self.mark_connected(),
        }
    }

    fn record_basis_result(&self, id: &str, result: &Result<Workspace, BasisFailure>) {
        match result {
            Ok(workspace) => {
                self.mark_connected();
                let (outgoing, backlinks) = link_counts(&workspace.links);
                let mut cache = self.cache.borrow_mut();
                if let Some(summary) = cache.summaries.iter_mut().find(|summary| summary.id == id) {
                    summary.outgoing_count = Some(outgoing);
                    summary.backlinks_count = Some(backlinks);
                }
                cache.workspaces.insert(id.to_owned(), workspace.clone());
                if let Err(error) = write_cache(&cache) {
                    eprintln!("wiki-gui: cache write failed: {error}");
                }
            }
            Err(error) if error.affects_status => self.note_failure(&error.message),
            Err(error) => {
                // The server answered with an error (for example 404 for a
                // Content that was deleted). The connection is healthy.
                self.mark_connected();
                eprintln!("wiki-gui: basis read failed: {}", error.message);
            }
        }
    }

    fn record_subscription_state(
        &self,
        contents: &[Content],
        summaries: &[Summary],
        removed: &[String],
    ) {
        let mut cache = self.cache.borrow_mut();
        let changed = apply_subscription_cache(&mut cache, contents, summaries, removed);
        if changed && let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: subscription cache write failed: {error}");
        }
    }

    fn replace_subscription_snapshot(&self, contents: &[Content], summaries: &[Summary]) {
        let mut cache = self.cache.borrow_mut();
        if replace_subscription_snapshot_cache(&mut cache, contents, summaries)
            && let Err(error) = write_cache(&cache)
        {
            eprintln!("wiki-gui: subscription cache write failed: {error}");
        }
    }

    fn create_page(&self, title: &str, body: &str) -> Result<Content, String> {
        self.create_page_with(title, body, &[], &[])
    }

    fn create_page_with(
        &self,
        title: &str,
        body: &str,
        attributes: &[Attribute],
        kinds: &[String],
    ) -> Result<Content, String> {
        // Like save, creating a page may reconnect after an offline spell.
        let mut params = json!({
            "title": title,
            "body": body,
            "tags": [],
            "aliases": [],
        });
        if !attributes.is_empty() {
            params["attributes"] = serde_json::to_value(attributes)
                .map_err(|error| format!("属性を送れません: {error}"))?;
        }
        if !kinds.is_empty() {
            params["kinds"] = json!(kinds);
        }
        let value = match rpc_detailed_at(&self.socket, "create_page", params) {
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

    fn attachment_put(
        &self,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<Content, String> {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let value = match rpc_detailed_at(
            &self.socket,
            "attachment_put",
            json!({
                "name": name,
                "media_type": media_type,
                "data": data,
            }),
        ) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "添付を保存できません");
                return Err(message);
            }
        };
        self.mark_connected();
        let content = serde_json::from_value::<Content>(value).map_err(|error| {
            let message = format!("attachment_put の解釈に失敗: {error}");
            self.note_failure(&message);
            message
        })?;
        if let Some(hash) = attribute_string(&content.attributes, "attachment", "hash")
            && sha256_hex(bytes) == hash
        {
            self.cache_attachment(&content.id, &hash, bytes);
        }
        self.remember(&content);
        Ok(content)
    }

    fn attachment_get(&self, id: &str, hash: &str) -> Result<Vec<u8>, String> {
        let key = (id.to_owned(), hash.to_owned());
        let hit = {
            let tick = self.attachment_clock_tick();
            self.attachment_cache
                .borrow_mut()
                .get_mut(&key)
                .map(|(stamp, bytes)| {
                    *stamp = tick;
                    bytes.clone()
                })
        };
        if let Some(bytes) = hit {
            self.clear_attachment_failure(id, hash);
            return Ok(bytes);
        }
        let value = match rpc_detailed_at(&self.socket, "attachment_get", json!({ "id": id })) {
            Ok(value) => value,
            Err(failure) => {
                let classified = self.note_attachment_failure(&failure);
                let message = classified.message().to_owned();
                self.record_attachment_failure(id, hash, classified);
                return Err(message);
            }
        };
        self.mark_connected();
        let rejected = |message: String| {
            self.record_attachment_failure(id, hash, AttachmentFailure::Rejected(message.clone()));
            Err(message)
        };
        use base64::Engine as _;
        let Some(data) = value.get("data").and_then(Value::as_str) else {
            return rejected("添付の応答に data がありません。".to_owned());
        };
        let bytes = match base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) {
            Ok(bytes) => bytes,
            Err(error) => {
                return rejected(format!("添付の base64 を解釈できません: {error}"));
            }
        };
        if sha256_hex(&bytes) != hash {
            return rejected("添付の hash が一致しません".to_owned());
        }
        self.clear_attachment_failure(id, hash);
        self.cache_attachment(id, hash, &bytes);
        Ok(bytes)
    }

    fn attachment_failure(&self, id: &str, hash: &str) -> Option<AttachmentFailure> {
        let tick = self.attachment_clock_tick();
        self.attachment_failures
            .borrow_mut()
            .get_mut(&(id.to_owned(), hash.to_owned()))
            .map(|(stamp, failure)| {
                *stamp = tick;
                failure.clone()
            })
    }

    fn update_title(&self, id: &str, rev: u64, title: &str) -> Result<Content, SourceError> {
        // Like save, a rename may reconnect after an offline spell; a 409 is a
        // structured conflict and never an offline transition.
        let value = match rpc_detailed_at(
            &self.socket,
            "update_meta",
            json!({ "id": id, "rev": rev, "title": title }),
        ) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "タイトルを変更できません");
                return Err(SourceError {
                    message,
                    conflict: failure.conflict,
                    kind: if failure.affects_status {
                        WriteFailureKind::Unknown
                    } else {
                        WriteFailureKind::Rejected
                    },
                });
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

    fn update_attributes(
        &self,
        id: &str,
        rev: u64,
        attributes: &[Attribute],
    ) -> Result<Content, SourceError> {
        let value = match rpc_detailed_at(
            &self.socket,
            "update_meta",
            json!({ "id": id, "rev": rev, "attributes": attributes }),
        ) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "保存できません");
                return Err(SourceError {
                    message,
                    conflict: failure.conflict,
                    kind: if failure.affects_status {
                        WriteFailureKind::Unknown
                    } else {
                        WriteFailureKind::Rejected
                    },
                });
            }
        };
        self.mark_connected();
        let content = serde_json::from_value::<Content>(value).map_err(|error| {
            let message = format!("update_meta の解釈に失敗: {error}");
            self.note_failure(&message);
            SourceError::plain(message)
        })?;
        self.remember(&content);
        Ok(content)
    }

    fn delete(&self, id: &str, rev: u64) -> Result<(), SourceError> {
        let value = match rpc_detailed_at(&self.socket, "delete", json!({ "id": id, "rev": rev })) {
            Ok(value) => value,
            Err(failure) => {
                let message = self.note_rpc_failure(&failure, "削除できませんでした");
                return Err(SourceError {
                    message,
                    conflict: failure.conflict,
                    kind: if failure.affects_status {
                        WriteFailureKind::Unknown
                    } else {
                        WriteFailureKind::Rejected
                    },
                });
            }
        };
        self.mark_connected();
        let deleted = value
            .get("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !deleted {
            // The server answered, so the connection is healthy; a `delete`
            // result without `deleted: true` is a protocol error, not an
            // offline condition.
            let message = "削除できませんでした".to_owned();
            self.mark_connected();
            eprintln!("wiki-gui: delete for {id} returned without deleted:true");
            return Err(SourceError::plain(message));
        }
        let mut cache = self.cache.borrow_mut();
        cache.summaries.retain(|summary| summary.id != id);
        cache.workspaces.remove(id);
        if let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: cache write failed: {error}");
        }
        Ok(())
    }

    fn interpreter_list(&self) -> Result<InterpreterList, InterpreterRpcError> {
        match self.interpreter.list() {
            Ok(list) => {
                self.mark_connected();
                Ok(list)
            }
            Err(error) => {
                if !error.affects_status {
                    self.mark_connected();
                }
                Err(error)
            }
        }
    }

    fn interpreter_describe(&self, name: &str) -> Result<InterpreterProvider, InterpreterRpcError> {
        match self.interpreter.describe(name) {
            Ok(provider) => {
                self.mark_connected();
                Ok(provider)
            }
            Err(error) => {
                if !error.affects_status {
                    self.mark_connected();
                }
                Err(error)
            }
        }
    }

    fn interpreter_call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError> {
        match self.interpreter.call(request) {
            Ok(result) => {
                self.mark_connected();
                Ok(result)
            }
            Err(error) => {
                // A transport failure is scoped to this provider call: leave
                // the source status alone rather than marking the whole wiki
                // offline. A healthy server answering (including an app error)
                // keeps the connection marked connected.
                if !error.affects_status() {
                    self.mark_connected();
                }
                Err(error)
            }
        }
    }

    fn interpreter_cancel(&self, invocation_id: &str) -> Result<(), InterpreterRpcError> {
        match self.interpreter.cancel(invocation_id) {
            Ok(()) => {
                self.mark_connected();
                Ok(())
            }
            Err(error) => {
                if !error.affects_status {
                    self.mark_connected();
                }
                Err(error)
            }
        }
    }

    fn interpreter_watch(
        &self,
        request: &InterpreterWatchRequest,
    ) -> Result<InterpreterWatch, InterpreterRpcError> {
        match self.interpreter.watch(request) {
            Ok(watch) => {
                self.mark_connected();
                Ok(watch)
            }
            Err(error) => {
                if !error.affects_status {
                    self.mark_connected();
                }
                Err(error)
            }
        }
    }

    fn interpreter_transport(&self) -> Option<Arc<dyn InterpreterTransport>> {
        (!self.snapshot).then(|| self.interpreter.clone() as Arc<dyn InterpreterTransport>)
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

    fn frecency(&self) -> Vec<FrecencyEntry> {
        self.cache.borrow().frecency.clone()
    }

    fn store_frecency(&self, entries: Vec<FrecencyEntry>) {
        let mut cache = self.cache.borrow_mut();
        cache.frecency = entries;
        if let Err(error) = write_cache(&cache) {
            eprintln!("wiki-gui: frecency write failed: {error}");
        }
    }
}

/// The prose of a page body for a card excerpt: headings, fences and the
/// legacy backlink suffix are skipped, then multiple lines are joined up to
/// the card's visible length so a bulleted page keeps its items.
pub(crate) fn excerpt_of(body: &str) -> String {
    const CARD_EXCERPT_CHARS: usize = 160;
    let text = body
        .lines()
        .map(|line| line.trim_end())
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && !trimmed.starts_with("!```")
                && !trimmed.starts_with("```")
                && !trimmed.starts_with("関連:")
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.chars()
        .take(CARD_EXCERPT_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn excerpt_of_keeps_the_first_prose_line_without_a_hard_cut() {
        let line =
            "長い行をカードのフェードで自然に処理するために、ハードカットと省略記号を付けない。";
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
        let (socket, requests, handle) = mock_interpreter_server(
            "call-pins",
            2,
            move |index, request| match index {
                0 => {
                    assert_eq!(request["method"], "interpreter-describe");
                    assert_eq!(request["params"]["name"], "wiki/backlinks");
                    json!({"id": 1, "result": provider_description("wiki/backlinks", &digest_for_handler)})
                }
                _ => {
                    assert_eq!(request["method"], "interpreter-call");
                    assert_eq!(request["params"]["provider"], "wiki/backlinks");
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
            },
        );
        let source = test_local_source(&socket);
        let result = source
            .interpreter_call(&InterpreterCallRequest {
                invocation_id: invocation_id.clone(),
                provider: "wiki/backlinks".to_owned(),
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
                0 => json!({"id": 1, "result": provider_description("wiki/backlinks", &digest)}),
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
                provider: "wiki/backlinks".to_owned(),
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
                    json!({"id": 1, "result": provider_description("wiki/backlinks", &old_digest_for_handler)})
                }
                1 => {
                    assert_eq!(request["method"], "interpreter-call");
                    assert_eq!(request["params"]["manifest_digest"], old_digest_for_handler);
                    rpc_error(409, "interpreter_mismatch", false)
                }
                2 => {
                    assert_eq!(request["method"], "interpreter-describe");
                    json!({"id": 1, "result": provider_description("wiki/backlinks", &new_digest_for_handler)})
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
            provider: "wiki/backlinks".to_owned(),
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
                0 => json!({"id": 1, "result": provider_description("wiki/backlinks", &digest)}),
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
                provider: "wiki/backlinks".to_owned(),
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
                            "providers": [provider_description("wiki/backlinks", &"cd".repeat(32))]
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
        assert_eq!(list.providers[0].name, "wiki/backlinks");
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

    #[test]
    fn interpreter_depth_accepts_spaces_around_the_colon_and_ignores_other_args() {
        assert_eq!(interpreter_depth("depth: 2"), Some(2));
        assert_eq!(interpreter_depth("a: 1, depth: 2"), Some(2));
        assert_eq!(
            interpreter_depth("depth:9"),
            Some(3),
            "depth is clamped to 3"
        );
        assert_eq!(interpreter_depth("depth: 2, b: 3"), Some(2));
        assert_eq!(interpreter_depth(""), None);
        assert_eq!(interpreter_depth("a: depth"), None);
        assert_eq!(interpreter_depth("depth: x"), None);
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
}
