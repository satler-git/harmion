//! In-memory Content snapshot, node-backed writes, CRUD, fence conversion and
//! the `Workspace` composition.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use harmion_wiki_core::harmion_settings::{
    FOLIO_DAILY_TEMPLATE, FOLIO_HOME_SORT, FOLIO_NEW_PAGE_TEMPLATE, HARMION_DAY_START,
    HARMION_SETTINGS_KIND, HARMION_TIMEZONE, ResolvedSettings, SettingsAttribute, SettingsContent,
    parse_day_start, resolve_settings, validate_timezone,
};
use harmion_wiki_core::{EmbeddedBlock, canonical_block, outline, scan_embedded_blocks};
use serde::Serialize;
use serde_json::{Value, json};

use crate::attachments::{self, Cas, MAX_ATTACHMENT_BYTES};
use crate::backend::{MetaBasis, MetaUpdate, NodeAdapter, NodeBackend, NodeSavedOperation};
use crate::error::{RpcError, RpcResult};
use crate::model::{
    Attribute, Content, EmbedView, LinksView, OutlineView, PageInfo, Summary, TwoHopView,
    Workspace, clean_lines, excerpt, with_wiki_kind,
};
use crate::subscription::{SnapshotData, SubscriptionHub, SubscriptionScope, diff_changes};
use crate::transclude;
use crate::transclude::LinkView;
use crate::write::{
    BatchSaveReceipt, BatchSaveRequest, OperationReceipt, SaveStatus, StoredWriteReceipt,
    prune_receipts, request_id_reuse,
};
use harmion_wiki_core::normalize_body;

const SAVE_LIMIT: usize = 1024 * 1024;

#[cfg(test)]
pub const JOURNAL_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000001";
#[cfg(test)]
const BUDGET_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000002";
#[cfg(test)]
const MONTHLY_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000003";
#[cfg(test)]
const CREDIT_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000004";
#[cfg(test)]
const POWER_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000005";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceSelection {
    Span { start: usize, end: usize },
    Index(usize),
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveReport {
    pub page: Content,
    pub converted: Vec<String>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConvertReport {
    pub snippet: Content,
    pub page: Content,
    pub before_body: String,
    pub after_body: String,
}

#[allow(clippy::large_enum_variant)]
pub(crate) type NodeHandle = Arc<Mutex<Box<dyn NodeBackend>>>;

/// Where an attachment original lives, plus the Content metadata that verifies
/// its hash and binding.
#[allow(clippy::large_enum_variant)]
pub(crate) enum AttachmentSource {
    #[cfg(test)]
    Local {
        cas: Cas,
        content: Content,
    },
    Node {
        node: NodeHandle,
        content: Content,
    },
    /// The Content is absent from the startup snapshot. The caller must fetch
    /// it from the node outside the store lock (and verify it) before reading
    /// the original bytes.
    NodeMissing {
        node: NodeHandle,
    },
}

/// Where `attachment_gc` should collect unreferenced originals.
pub(crate) enum AttachmentGcSource {
    #[cfg(test)]
    Local {
        cas: Cas,
        referenced: BTreeSet<String>,
    },
    Node {
        node: NodeHandle,
        referenced: BTreeSet<String>,
    },
}

enum Backend {
    #[cfg(test)]
    Memory,
    /// Shared so a save can be prepared under the store mutex and then run
    /// against the node without holding that mutex.
    Node(NodeHandle),
}

pub(crate) enum BatchSaveStart {
    Cached(BatchSaveReceipt),
    Ready {
        key: String,
        fingerprint: String,
        node: Option<NodeHandle>,
        gate: Option<Arc<Mutex<()>>>,
    },
}

pub struct State {
    contents: BTreeMap<String, Content>,
    /// `harmion-settings` Contents are kept out of the wiki snapshot so they
    /// never appear in `list`, subscriptions, links or transclusion.
    settings: BTreeMap<String, Content>,
    backend: Backend,
    /// Original bytes keyed by SHA-256 (attachments.md §3).
    cas: Cas,
    watch: Arc<(Mutex<u64>, Condvar)>,
    conflicts: RefCell<BTreeMap<String, Value>>,
    write_receipts: BTreeMap<String, StoredWriteReceipt>,
    /// Bounded change history and pull subscriptions. A server restart creates
    /// a new epoch, so old cursors become reset_required.
    hub: Arc<SubscriptionHub>,
    /// Serializes a node save (through its commit) with applying a node
    /// subscription event. It is never held together with the store mutex
    /// while a node call is in flight.
    node_gate: Arc<Mutex<()>>,
}

impl State {
    /// Node-backed store. Reads are a startup snapshot of `kind=wiki`; writes
    /// go through the App API with OAuth credentials from `connect`.
    pub fn open_node(dir: PathBuf) -> Result<Self, String> {
        let mut adapter = NodeAdapter::connect(&dir)?;
        let contents = adapter.load_contents()?;
        let settings = match adapter.load_settings() {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "could not load settings; continuing with empty settings");
                Vec::new()
            }
        };
        let node = Arc::new(Mutex::new(Box::new(adapter) as Box<dyn NodeBackend>));
        Ok(Self {
            contents,
            settings: settings
                .into_iter()
                .filter(|content| {
                    content.kinds.len() == 1 && content.kinds[0] == HARMION_SETTINGS_KIND
                })
                .map(|content| (content.id.clone(), content))
                .collect(),
            backend: Backend::Node(node),
            cas: Cas::memory(),
            watch: Arc::new((Mutex::new(0), Condvar::new())),
            conflicts: RefCell::new(BTreeMap::new()),
            write_receipts: BTreeMap::new(),
            hub: SubscriptionHub::new(0),
            node_gate: Arc::new(Mutex::new(())),
        })
    }

    #[cfg(test)]
    fn from_contents(mut contents: BTreeMap<String, Content>) -> Self {
        let setting_ids: Vec<String> = contents
            .iter()
            .filter(|(_, content)| {
                content.kinds.len() == 1 && content.kinds[0] == HARMION_SETTINGS_KIND
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut settings = BTreeMap::new();
        for id in setting_ids {
            if let Some(mut content) = contents.remove(&id) {
                init_local_identity(&mut content, false);
                settings.insert(id, content);
            }
        }
        for content in contents.values_mut() {
            init_local_identity(content, false);
        }
        Self {
            contents,
            settings,
            backend: Backend::Memory,
            cas: Cas::memory(),
            watch: Arc::new((Mutex::new(0), Condvar::new())),
            conflicts: RefCell::new(BTreeMap::new()),
            write_receipts: BTreeMap::new(),
            hub: SubscriptionHub::new(0),
            node_gate: Arc::new(Mutex::new(())),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_state() -> Self {
        Self::from_contents(fixtures())
    }

    #[cfg(test)]
    pub(crate) fn with_node_for_test(
        contents: BTreeMap<String, Content>,
        node: Box<dyn NodeBackend>,
    ) -> Self {
        let mut state = Self::from_contents(contents);
        state.backend = Backend::Node(Arc::new(Mutex::new(node)));
        state
    }

    pub fn node_dir(&self) -> Option<PathBuf> {
        match &self.backend {
            Backend::Node(node) => Some(node.lock().expect("node lock").dir().to_path_buf()),
            #[cfg(test)]
            Backend::Memory => None,
        }
    }

    pub(crate) fn node_handle(&self) -> Option<NodeHandle> {
        match &self.backend {
            Backend::Node(node) => Some(Arc::clone(node)),
            #[cfg(test)]
            Backend::Memory => None,
        }
    }

    pub(crate) fn node_gate(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.node_gate)
    }

    pub fn status(&self) -> Value {
        let total = self.contents.len();
        let pages = self.contents.values().filter(|c| c.is_page()).count();
        let snippets = self.contents.values().filter(|c| c.is_snippet()).count();
        let snapshots = self
            .contents
            .values()
            .filter(|c| c.content_type == "snapshot")
            .count();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "node_dir": self.node_dir().map(|path| path.display().to_string()),
            "contents": {
                "total": total,
                "pages": pages,
                "snippets": snippets,
                "snapshots": snapshots,
            }
        })
    }

    pub fn list(&self) -> Vec<Summary> {
        // `list`, `workspace` and the providers all read the same resolved
        // link view, so their counts cannot disagree.
        let links = LinkView::new(&self.contents);
        let mut items = self
            .contents
            .values()
            .map(|content| {
                let mut summary = Summary::from(content);
                summary.outgoing_count = Some(links.outgoing(&content.id).len());
                summary.backlinks_count = Some(links.backlinks(&content.id).len());
                summary.thumbnail = links.thumbnail(&content.id).map(str::to_owned);
                summary
            })
            .collect::<Vec<_>>();
        items.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn open(&self, id: &str) -> RpcResult<Content> {
        self.contents
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))
    }

    pub(crate) fn content(&self, id: &str) -> Option<&Content> {
        self.contents.get(id)
    }

    /// Resolves every visible `harmion-settings` Content with the shared
    /// deterministic key-wise merge rule.
    pub fn resolved_settings(&mut self) -> RpcResult<ResolvedSettings> {
        let contents = self.load_settings_contents()?;
        Ok(resolved_settings_from_contents(&contents))
    }

    /// Reads all settings Contents from the active backend. Node reads are a
    /// fresh query so another device's settings and the latest revisions are
    /// visible; memory stores answer from their isolated settings map.
    fn load_settings_contents(&mut self) -> RpcResult<Vec<Content>> {
        if let Some(node) = self.node_handle() {
            let loaded = node.lock().expect("node lock").load_settings()?;
            self.replace_settings_contents(loaded);
        }
        Ok(self.settings.values().cloned().collect())
    }

    fn replace_settings_contents(&mut self, loaded: Vec<Content>) {
        self.settings = loaded
            .into_iter()
            .filter(|content| content.kinds.len() == 1 && content.kinds[0] == HARMION_SETTINGS_KIND)
            .map(|content| (content.id.clone(), content))
            .collect();
    }

    /// Installs settings Contents that the caller already read from the node
    /// outside the store mutex and resolves them against the current map.
    pub(crate) fn install_node_settings(&mut self, loaded: Vec<Content>) -> ResolvedSettings {
        self.replace_settings_contents(loaded);
        let contents: Vec<Content> = self.settings.values().cloned().collect();
        resolved_settings_from_contents(&contents)
    }

    /// Applies only the requested keys to the first settings candidate, creating
    /// a `harmion-settings` Content when none exists. A 409 reloads the latest
    /// candidates and reapplies the same keys; the structured conflict is kept
    /// if every retry loses.
    pub fn update_settings(
        &mut self,
        changes: &[(String, Option<String>)],
    ) -> RpcResult<(Content, ResolvedSettings)> {
        self.ensure_writable("settings_update")?;
        let changes = normalize_settings_changes(changes)?;
        let keys: Vec<&str> = changes.iter().map(|(key, _)| key.as_str()).collect();
        let mut attempt = 0;
        loop {
            let mut candidates = self.load_settings_contents()?;
            candidates.sort_by(|left, right| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then_with(|| left.id.cmp(&right.id))
            });
            let result = match candidates.first() {
                Some(head) => self.save_settings_candidate(head, &changes),
                None => self.create_settings_candidate(&changes),
            };
            match result {
                Ok(content) => {
                    self.settings.insert(content.id.clone(), content.clone());
                    let current: Vec<Content> = self.settings.values().cloned().collect();
                    let resolved = resolved_settings_from_contents(&current);
                    tracing::info!(keys = ?keys, "settings updated");
                    return Ok((content, resolved));
                }
                Err(error) if error.code == 409 && attempt < SETTINGS_CONFLICT_RETRIES => {
                    attempt += 1;
                    tracing::warn!(
                        attempt,
                        keys = ?keys,
                        "settings update conflicted; retrying"
                    );
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn save_settings_candidate(
        &mut self,
        head: &Content,
        changes: &[(String, Option<String>)],
    ) -> RpcResult<Content> {
        let mut attributes = head.attributes.clone();
        if !apply_settings_changes(&mut attributes, changes) {
            return Ok(head.clone());
        }
        match &self.backend {
            Backend::Node(node) => {
                let basis = MetaBasis {
                    title: head.title.clone(),
                    tags: head.tags.clone(),
                    aliases: head.aliases.clone(),
                    attributes: head.attributes.clone(),
                };
                let update = MetaUpdate {
                    title: None,
                    tags: None,
                    aliases: None,
                    attributes: Some(&attributes),
                };
                let saved = node
                    .lock()
                    .expect("node lock")
                    .update_meta(&head.id, &head.body, &basis, &update)?;
                let mut content = match saved.view {
                    Some(view) => view,
                    None => {
                        let mut content = head.clone();
                        content.attributes = attributes;
                        content
                    }
                };
                content.rev = head.rev.saturating_add(1);
                content.updated_at = if saved.updated_at > 0 {
                    saved.updated_at
                } else {
                    now_micros()
                };
                content.updated_label = "たった今".to_owned();
                if !saved.update_id.is_empty() {
                    content.update_id = saved.update_id;
                }
                if !saved.edit_token.is_empty() {
                    content.edit_token = saved.edit_token;
                }
                content.body_update_id = saved.body_update_id;
                check_size(&content)?;
                self.settings.insert(content.id.clone(), content.clone());
                Ok(content)
            }
            #[cfg(test)]
            Backend::Memory => {
                let mut content = head.clone();
                content.attributes = attributes;
                check_size(&content)?;
                content.rev = head.rev.saturating_add(1);
                content.updated_at = now_micros();
                content.updated_label = "たった今".to_owned();
                rotate_local_identity(&mut content, false);
                self.settings.insert(content.id.clone(), content.clone());
                Ok(content)
            }
        }
    }

    fn create_settings_candidate(
        &mut self,
        changes: &[(String, Option<String>)],
    ) -> RpcResult<Content> {
        let mut attributes = Vec::new();
        apply_settings_changes(&mut attributes, changes);
        let mut content = Content {
            id: self.fresh_id(),
            content_type: "page".to_owned(),
            title: "Harmion Settings".to_owned(),
            body: normalize_body(""),
            format: None,
            language: None,
            kinds: vec![HARMION_SETTINGS_KIND.to_owned()],
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes,
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            created_at: now_micros(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        init_local_identity(&mut content, true);
        check_size(&content)?;
        let saved = if let Some(node) = self.node_handle() {
            node.lock().expect("node lock").create_content(&content)?
        } else {
            content
        };
        self.settings.insert(saved.id.clone(), saved.clone());
        Ok(saved)
    }

    /// Run the unified `wiki/links` query against one snapshot. `LinkView` is
    /// built exactly once per call and serves every requested section.
    pub(crate) fn links_query(
        &self,
        id: &str,
        include: &[harmion_wiki_core::LinkQuerySection],
        limit: usize,
    ) -> RpcResult<(Content, harmion_wiki_core::LinkQueryResult)> {
        let page = self.open(id)?;
        let links = LinkView::new(&self.contents);
        let result = links.query_links(id, include, limit);
        Ok((page, result))
    }

    /// Store an attachment original and create its `kind=attachment` Content.
    /// The bytes are written to the hash-addressed CAS first; the Content is a
    /// separate record, so the same original can back several Contents. A
    /// Content write failure leaves an orphan that a retry reuses by hash.
    ///
    /// Dimensions come from the encoded bytes; client-provided values are
    /// ignored so metadata cannot disagree with the original.
    #[cfg(test)]
    pub fn attachment_put(
        &mut self,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        _width: Option<u64>,
        _height: Option<u64>,
    ) -> RpcResult<Content> {
        self.ensure_writable("attachment_put")?;
        let prepared = prepare_attachment(name, media_type, bytes)?;
        self.attachment_put_prepared(prepared, bytes)
    }

    /// Store a validated attachment on the active backend. Local stores write
    /// the CAS first; the node backend uploads the original and creates the
    /// Content through the App API, then mirrors the Content into the snapshot.
    #[cfg(test)]
    pub(crate) fn attachment_put_prepared(
        &mut self,
        prepared: PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        self.ensure_writable("attachment_put")?;
        let node = match &self.backend {
            Backend::Node(node) => Some(Arc::clone(node)),
            _ => None,
        };
        if let Some(node) = node {
            let id = self.fresh_id();
            let content = node
                .lock()
                .expect("node lock")
                .attachment_put(&id, &prepared, bytes)?;
            return self.remember_node_content(content);
        }
        self.cas
            .write(&prepared.hash, bytes)
            .map_err(RpcError::internal)?;
        self.attachment_create(prepared, bytes)
    }

    /// Mirror a node-created Content into the local snapshot and notify
    /// watchers/subscriptions as with any other local commit.
    pub(crate) fn remember_node_content(&mut self, content: Content) -> RpcResult<Content> {
        let id = content.id.clone();
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    /// Create an attachment Content for bytes already registered in the CAS.
    /// `prepared` must have been produced from the same bytes.
    #[cfg(test)]
    pub fn attachment_create(
        &mut self,
        prepared: PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        self.ensure_writable("attachment_put")?;
        let id = self.fresh_id();
        let PreparedAttachment {
            name,
            media_type,
            hash,
            size,
            dimensions,
        } = prepared;
        if size != bytes.len() || attachments::sha256_hex(bytes) != hash {
            return Err(RpcError::internal(
                "prepared attachment does not match the supplied bytes",
            ));
        }
        let mut attributes = vec![
            Attribute::new("attachment", "hash", json!(hash)),
            Attribute::new(
                "attachment",
                "binding",
                json!(attachments::binding(&id, bytes)),
            ),
            Attribute::new("attachment", "name", json!(name)),
            Attribute::new("attachment", "media_type", json!(media_type)),
            Attribute::new("attachment", "size", json!(size)),
        ];
        if let Some((width, height)) = dimensions {
            attributes.push(Attribute::new("attachment", "width", json!(width)));
            attributes.push(Attribute::new("attachment", "height", json!(height)));
        }
        let mut content = Content {
            id,
            content_type: "attachment".to_owned(),
            title: name,
            body: String::new(),
            format: None,
            language: None,
            kinds: with_wiki_kind(["attachment".to_owned()]),
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes,
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            created_at: now_micros(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        init_local_identity(&mut content, true);
        check_size(&content)?;
        let id = content.id.clone();
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    /// Locate the attachment source and Content metadata needed to read an
    /// original. The caller can drop the store lock before CAS/node I/O and
    /// verification. This only reads the snapshot: a Content created after the
    /// startup snapshot is reported as `NodeMissing` so the caller can perform
    /// the node lookup without holding the store lock.
    pub fn attachment_source(&self, id: &str) -> RpcResult<AttachmentSource> {
        match (self.contents.get(id), &self.backend) {
            (Some(content), Backend::Node(node)) => Ok(AttachmentSource::Node {
                node: Arc::clone(node),
                content: content.clone(),
            }),
            #[cfg(test)]
            (Some(content), Backend::Memory) => Ok(AttachmentSource::Local {
                cas: self.cas.clone(),
                content: content.clone(),
            }),
            (None, Backend::Node(node)) => Ok(AttachmentSource::NodeMissing {
                node: Arc::clone(node),
            }),
            #[cfg(test)]
            (None, Backend::Memory) => {
                Err(RpcError::not_found(format!("content {id:?} not found")))
            }
        }
    }

    /// Read and verify the original bytes for an attachment Content.
    #[cfg(test)]
    pub fn attachment_get(&self, id: &str) -> RpcResult<Vec<u8>> {
        match self.attachment_source(id)? {
            AttachmentSource::Local { cas, content } => attachment_bytes(&cas, &content),
            AttachmentSource::Node { node, content } => {
                let bytes = node.lock().expect("node lock").attachment_get(id)?;
                verify_attachment_bytes(&content, &bytes)?;
                Ok(bytes)
            }
            AttachmentSource::NodeMissing { node } => {
                let (content, bytes) = node_attachment(&node, id)?;
                verify_attachment_bytes(&content, &bytes)?;
                Ok(bytes)
            }
        }
    }

    /// GC target plus the referenced hash set, so GC I/O can run outside the
    /// store lock.
    pub fn attachment_gc_source(&self) -> RpcResult<AttachmentGcSource> {
        self.ensure_writable("attachment_gc")?;
        let referenced = referenced_hashes(&self.contents);
        match &self.backend {
            Backend::Node(node) => Ok(AttachmentGcSource::Node {
                node: Arc::clone(node),
                referenced,
            }),
            #[cfg(test)]
            Backend::Memory => Ok(AttachmentGcSource::Local {
                cas: self.cas.clone(),
                referenced,
            }),
        }
    }

    /// Delete CAS originals that no Content references. This is an explicit
    /// operation (attachments.md §5 Should); deletion never triggers it.
    #[cfg(test)]
    pub fn attachment_gc(&self) -> RpcResult<Value> {
        match self.attachment_gc_source()? {
            AttachmentGcSource::Local { cas, referenced } => gc_cas(&cas, &referenced),
            AttachmentGcSource::Node { node, referenced } => {
                node.lock().expect("node lock").attachment_gc(&referenced)
            }
        }
    }

    pub fn workspace(&self, id: &str) -> RpcResult<Workspace> {
        let page = self.open(id)?;
        let blocks = scan_embedded_blocks(&page.body)
            .map_err(|error| RpcError::internal(format!("invalid page body: {error}")))?;
        let mut embeds = Vec::new();
        let mut cursor = 0usize;
        for block in blocks.iter().filter(|block| block.spec.id.is_some()) {
            let Some(snippet) = block
                .spec
                .id
                .as_deref()
                .and_then(|id| self.contents.get(id))
                .cloned()
            else {
                continue;
            };
            embeds.push(EmbedView {
                before: clean_lines(&page.body[cursor..block.start]),
                snippet,
            });
            cursor = block.end;
        }
        let before = embeds
            .first()
            .map(|embed| embed.before.clone())
            .unwrap_or_else(|| clean_lines(&page.body));
        let after = clean_lines(&page.body[cursor..]);
        let snippet = embeds.first().map(|embed| embed.snippet.clone());

        let links = LinkView::new(&self.contents);
        let with_thumbnail = |content: &Content| {
            let mut summary = Summary::from(content);
            summary.thumbnail = links.thumbnail(&content.id).map(str::to_owned);
            summary
        };
        let outgoing = links
            .outgoing(id)
            .iter()
            .filter_map(|id| self.contents.get(id).map(with_thumbnail))
            .collect::<Vec<_>>();
        let backlinks = links
            .backlinks(id)
            .iter()
            .filter_map(|id| self.contents.get(id).map(with_thumbnail))
            .collect::<Vec<_>>();
        let summary_of_node = |node_id: &str| -> Option<Summary> {
            if let Some(content) = self.contents.get(node_id) {
                return Some(with_thumbnail(content));
            }
            let title = node_id.strip_prefix("missing:")?;
            Some(Summary {
                id: node_id.to_owned(),
                content_type: "page".to_owned(),
                title: title.to_owned(),
                format: None,
                language: None,
                kinds: vec!["wiki".to_owned(), "page".to_owned()],
                tags: Vec::new(),
                aliases: Vec::new(),
                attributes: Vec::new(),
                rev: 0,
                created: String::new(),
                created_at: 0,
                updated_at: 0,
                updated_label: String::new(),
                excerpt: String::new(),
                outgoing_count: None,
                backlinks_count: None,
                thumbnail: None,
            })
        };
        let two_hop = links
            .two_hop(id)
            .into_iter()
            .filter_map(|hop| {
                let via = summary_of_node(&hop.via)?;
                let target = summary_of_node(&hop.target)?;
                let reason = self
                    .contents
                    .get(&hop.target)
                    .map(|content| excerpt(&content.body))
                    .unwrap_or_default();
                Some(TwoHopView {
                    via,
                    target,
                    reason,
                })
            })
            .collect::<Vec<_>>();

        let outline = outline(&page.body)
            .into_iter()
            .map(OutlineView::from)
            .collect::<Vec<_>>();
        let page_kinds = page.kinds.iter().cloned().collect::<BTreeSet<_>>();
        let related = self
            .contents
            .values()
            .filter(|content| {
                content.content_type == "snippet"
                    && Some(&content.id) != snippet.as_ref().map(|snippet| &snippet.id)
                    && content
                        .kinds
                        .iter()
                        .any(|kind| kind != "wiki" && page_kinds.contains(kind))
            })
            .map(Summary::from)
            .collect::<Vec<_>>();
        let mut recent = self
            .contents
            .values()
            .map(Summary::from)
            .collect::<Vec<_>>();
        recent.sort_by(|a, b| {
            let a_updated = self.contents.get(&a.id).map(|c| c.updated_at).unwrap_or(0);
            let b_updated = self.contents.get(&b.id).map(|c| c.updated_at).unwrap_or(0);
            b_updated.cmp(&a_updated).then_with(|| a.id.cmp(&b.id))
        });
        recent.truncate(8);

        let tags = page.tags.join(", ");
        Ok(Workspace {
            before,
            after,
            snippet,
            embeds,
            outline,
            links: LinksView {
                outgoing,
                backlinks,
                two_hop,
            },
            related,
            recent,
            info: PageInfo {
                created: page.created.clone(),
                updated: page.updated_label.clone(),
                created_at: page.created_at,
                updated_at: page.updated_at,
                word_count: page.body.split_whitespace().count(),
                tags,
                attributes: page.attributes.clone(),
            },
            page,
        })
    }

    pub fn watch_handle(&self) -> Arc<(Mutex<u64>, Condvar)> {
        self.watch.clone()
    }

    #[cfg(test)]
    pub fn current_generation(&self) -> u64 {
        *self.watch.0.lock().expect("watch lock")
    }

    pub fn search(&mut self, query: &str) -> RpcResult<Vec<Summary>> {
        let Some(node) = self.node_handle() else {
            return Err(RpcError::new(503, "search requires a node connection"));
        };
        let mut node = node.lock().expect("node lock");
        let ids = node.search(query)?;
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            let content = match self.contents.get(&id) {
                Some(content) => Some(content.clone()),
                None => node.fetch_content(&id).ok(),
            };
            if let Some(content) = content {
                items.push(Summary::from(&content));
            }
        }
        Ok(items)
    }

    #[cfg(test)]
    pub fn create_page(
        &mut self,
        title: &str,
        body: String,
        tags: Vec<String>,
        aliases: Vec<String>,
    ) -> RpcResult<Content> {
        self.create_page_with(title, body, tags, aliases, Vec::new(), Vec::new())
    }

    /// Creates a page carrying the requested kinds and attributes. `wiki` is
    /// always included; unknown attributes (including `wiki.period`,
    /// `wiki.date`, `wiki.template` and `user.*`) are preserved verbatim.
    pub fn create_page_with(
        &mut self,
        title: &str,
        body: String,
        tags: Vec<String>,
        aliases: Vec<String>,
        kinds: Vec<String>,
        attributes: Vec<Attribute>,
    ) -> RpcResult<Content> {
        self.ensure_writable("create_page")?;
        let title = checked_title(title)?;
        for kind in &kinds {
            validate_kind(kind)?;
            if kind.trim() == HARMION_SETTINGS_KIND {
                return Err(RpcError::bad_request(
                    "harmion-settings Content must be created through settings_update",
                ));
            }
        }
        let attributes = normalized_attributes(attributes)?;
        let mut content = Content {
            id: self.fresh_id(),
            content_type: "page".to_owned(),
            title,
            body: normalize_body(&body),
            format: None,
            language: None,
            kinds: with_wiki_kind(kinds),
            tags: normalized_list(tags),
            aliases: normalized_list(aliases),
            attributes,
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            created_at: now_micros(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        init_local_identity(&mut content, true);
        check_size(&content)?;
        let id = content.id.clone();
        if let Some(node) = self.node_handle() {
            content = node.lock().expect("node lock").create_content(&content)?;
        }
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    pub fn create_snippet(
        &mut self,
        title: &str,
        body: String,
        format: Option<String>,
        language: Option<String>,
        kinds: Vec<String>,
    ) -> RpcResult<Content> {
        self.ensure_writable("create_snippet")?;
        let title = checked_title(title)?;
        let format = format.and_then(|value| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        });
        let mut requested_kinds = kinds;
        for kind in &requested_kinds {
            validate_kind(kind)?;
            if kind.trim() == HARMION_SETTINGS_KIND {
                return Err(RpcError::bad_request(
                    "harmion-settings Content must be created through settings_update",
                ));
            }
        }
        let (default_language, default_kinds) = match format.as_deref() {
            Some("hledger" | "ledger") => (Some("ledger".to_owned()), vec!["ledger".to_owned()]),
            Some(other) => (Some(other.to_owned()), Vec::new()),
            None => (None, Vec::new()),
        };
        if requested_kinds.is_empty() {
            requested_kinds = default_kinds;
        }
        let language = language
            .and_then(|value| {
                let value = value.trim();
                (!value.is_empty()).then(|| value.to_owned())
            })
            .or(default_language);
        let mut content = Content {
            id: self.fresh_id(),
            content_type: "snippet".to_owned(),
            title,
            body: normalize_body(&body),
            format,
            language,
            kinds: with_wiki_kind(requested_kinds),
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            created_at: now_micros(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        init_local_identity(&mut content, true);
        check_size(&content)?;
        let id = content.id.clone();
        if let Some(node) = self.node_handle() {
            content = node.lock().expect("node lock").create_content(&content)?;
        }
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    /// Convert exactly one loose `!` fenced block into a snippet + canonical
    /// host body. The in-memory test backend commits the page and snippet
    /// together. On a node backend they are two real App API writes; if the
    /// snippet succeeds and the page edit fails, the snippet is kept and the
    /// error reports the partial result instead of silently rolling back a
    /// successful node write (§11, S24).
    pub fn convert_fence(
        &mut self,
        page_id: &str,
        selection: FenceSelection,
        title: Option<String>,
    ) -> RpcResult<ConvertReport> {
        self.ensure_writable("convert_fence")?;
        let before_page = self.open(page_id)?;
        if !before_page.is_page() {
            return Err(RpcError::bad_request(format!("{page_id:?} is not a page")));
        }
        let blocks = scan_embedded_blocks(&before_page.body).map_err(|error| {
            RpcError::bad_request(format!("invalid `!` fence in {page_id:?}: {error}"))
        })?;
        let block = match selection {
            FenceSelection::Span { start, end } => {
                let block = blocks
                    .iter()
                    .find(|block| block.start == start && block.end == end);
                match block {
                    Some(block) if block.spec.id.is_some() => {
                        return Err(RpcError::bad_request(
                            "selected fence is already canonical and cannot be converted again",
                        ));
                    }
                    Some(block) => block.clone(),
                    None => {
                        return Err(RpcError::not_found(format!(
                            "no `!` fenced block at bytes {start}..{end} in {page_id:?}"
                        )));
                    }
                }
            }
            FenceSelection::Index(index) => {
                let loose = blocks
                    .iter()
                    .filter(|block| block.spec.id.is_none())
                    .collect::<Vec<_>>();
                loose
                    .get(index)
                    .map(|block| (*block).clone())
                    .ok_or_else(|| {
                        RpcError::not_found(format!(
                            "no loose `!` fenced block at index {index} in {page_id:?}"
                        ))
                    })?
            }
        };

        let requested_kinds = with_wiki_kind(block.spec.kinds.clone());
        let existing = self
            .contents
            .values()
            .find(|content| {
                content.is_snippet()
                    && content.body == block.body
                    && content.format.as_deref() == Some(block.spec.preset.as_str())
                    && content.kinds == requested_kinds
            })
            .cloned();
        let snippet_title = title
            .and_then(|title| {
                let title = title.trim();
                (!title.is_empty()).then(|| title.to_owned())
            })
            .unwrap_or_else(|| derived_snippet_title(&block));
        let snippet_was_existing = existing.is_some();
        let snippet = existing.unwrap_or_else(|| Content {
            id: self.fresh_id(),
            content_type: "snippet".to_owned(),
            title: snippet_title,
            body: normalize_body(&block.body),
            format: Some(block.spec.preset.clone()),
            language: Some(block.spec.language.clone()),
            // Every kind parsed from the fence is carried. The in-memory test
            // backend has no grant model, so it does not drop kinds; node mode rejects
            // the whole operation before reaching here.
            kinds: requested_kinds,
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            created_at: now_micros(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        });
        let mut snippet = snippet;
        init_local_identity(&mut snippet, true);
        let canonical = canonical_block(&block.spec, &snippet.id);
        let after_body = format!(
            "{}{}{}",
            &before_page.body[..block.start],
            canonical,
            &before_page.body[block.end..]
        );
        let mut page = before_page.clone();
        page.body = after_body.clone();
        page.rev += 1;
        page.updated_at = now_micros();
        page.updated_label = "たった今".to_owned();
        rotate_local_identity(&mut page, true);
        check_size(&page)?;
        check_size(&snippet)?;

        let mut node_page_saved = None;
        let mut node_page_error = None;
        if let Some(node) = self.node_handle() {
            let mut node = node.lock().expect("node lock");
            if !snippet_was_existing {
                snippet = node.create_content(&snippet)?;
            }
            match node.save_body(page_id, &page.body, &before_page.body) {
                Ok(saved) if saved.status() == SaveStatus::Conflicted => {
                    node_page_error = Some(saved.conflict_error(page_id));
                }
                Ok(saved) => node_page_saved = Some(saved),
                Err(error) => node_page_error = Some(error),
            }
        }
        if let Some(error) = node_page_error {
            if !snippet_was_existing {
                let snippet_id = snippet.id.clone();
                let kept = snippet.clone();
                // Keep the successful side visible; the host still holds the
                // loose fence so a later retry can reuse this snippet.
                self.mutate(|contents| {
                    contents.insert(snippet_id, kept);
                    Ok(())
                })?;
            }
            let mut data = error.data.clone().unwrap_or_else(|| json!({}));
            data["type"] = json!("partial_conversion");
            data["partial"] = json!(true);
            data["snippet_created"] = json!(!snippet_was_existing);
            data["snippet_id"] = json!(snippet.id);
            data["page_id"] = json!(page_id);
            data["node_error"] = json!(error.message);
            data["resolution"] =
                json!("the snippet was created; retry convert_fence to update the host page");
            return Err(RpcError::new(
                error.code,
                format!(
                    "snippet was saved but the host page update failed: {}",
                    error.message
                ),
            )
            .with_data(data));
        }

        if let Some(saved) = node_page_saved {
            if let Some(view) = saved.view {
                let rev = page.rev;
                page = view;
                page.rev = rev;
            }
            page.update_id = saved.update_id;
            page.edit_token = saved.edit_token;
            page.body_update_id = saved.body_update_id;
            if saved.updated_at > 0 {
                page.updated_at = saved.updated_at;
            }
        }
        let snippet_id = snippet.id.clone();
        self.mutate(|contents| {
            contents.insert(snippet_id, snippet.clone());
            contents.insert(page_id.to_owned(), page.clone());
            Ok(())
        })?;
        Ok(ConvertReport {
            snippet,
            page,
            before_body: before_page.body,
            after_body,
        })
    }

    fn set_conflict(&self, id: &str, value: Value) {
        self.conflicts.borrow_mut().insert(id.to_owned(), value);
    }

    fn clear_conflict(&self, id: &str) {
        self.conflicts.borrow_mut().remove(id);
    }

    pub fn save(&mut self, id: &str, rev: u64, body: String) -> RpcResult<Content> {
        self.ensure_writable("save")?;
        let current = match self.open(id) {
            Ok(current) => current,
            Err(error) if error.code == 404 => {
                return Err(RpcError::conflict("deletion conflict").with_data(json!({
                    "type": "deletion_conflict",
                    "deletion_conflict": true,
                    "id": id,
                    "provided_rev": rev,
                    "resolution": "reload or discard the local draft; the Content was deleted",
                })));
            }
            Err(error) => return Err(error),
        };
        let body = normalize_body(&body);
        if current.rev != rev {
            let conflict = json!({
                "type": "revision_conflict",
                "supported": true,
                "id": id,
                "provided_rev": rev,
                "current_rev": current.rev,
                "current_updated_label": current.updated_label,
                "fields": [{
                    "field": {"type": "body"},
                    "current": current.body,
                    "provided": body,
                }],
                "resolution": "review each field, merge manually, then save with current_rev",
                "ancestor_available": false,
            });
            self.set_conflict(id, conflict.clone());
            return Err(RpcError::conflict("revision conflict").with_data(conflict));
        }
        let mut content = current;
        let previous_body = content.body.clone();
        content.body = body;
        check_size(&content)?;
        let previous_rev = content.rev;
        let node_saved = if let Some(node) = self.node_handle() {
            Some(
                node.lock()
                    .expect("node lock")
                    .save_body(id, &content.body, &previous_body)?,
            )
        } else {
            None
        };
        if let Some(saved) = &node_saved
            && saved.status() == SaveStatus::Conflicted
        {
            let error = saved.conflict_error(id);
            self.set_conflict(id, error.data.clone().unwrap_or_else(|| json!({})));
            return Err(error);
        }
        content.rev += 1;
        content.updated_at = now_micros();
        content.updated_label = "たった今".to_owned();
        if let Some(saved) = node_saved {
            if let Some(view) = saved.view {
                content = view;
                content.rev = previous_rev + 1;
            }
            content.update_id = saved.update_id;
            content.edit_token = saved.edit_token;
            content.body_update_id = saved.body_update_id;
            if saved.updated_at > 0 {
                content.updated_at = saved.updated_at;
            }
        } else {
            rotate_local_identity(&mut content, true);
        }
        let saved = content.clone();
        self.mutate(|contents| {
            contents.insert(id.to_owned(), content.clone());
            Ok(())
        })?;
        self.clear_conflict(id);
        Ok(saved)
    }

    /// Prepares a batch save without making a node call. The caller releases
    /// the store mutex before calling the node and comes back to
    /// `commit_node_batch`.
    pub(crate) fn save_batch_start(&self, request: &BatchSaveRequest) -> RpcResult<BatchSaveStart> {
        self.ensure_writable("save")?;
        let key = request.key()?;
        let fingerprint = request.fingerprint();
        if let Some(record) = self.write_receipts.get(&key) {
            if record.fingerprint != fingerprint {
                return Err(request_id_reuse(&key));
            }
            return Ok(BatchSaveStart::Cached(record.receipt.clone()));
        }
        Ok(BatchSaveStart::Ready {
            key,
            fingerprint,
            node: self.node_handle(),
            gate: Some(Arc::clone(&self.node_gate)),
        })
    }

    /// Commits a batch of body edits as one logical write. Local stores keep
    /// the receipt in the same transaction as the contents; the node store
    /// delegates durability of the receipt to the node and keeps a process-local
    /// copy so a retry returns the same server sequence without calling twice.
    pub fn save_batch(&mut self, request: BatchSaveRequest) -> RpcResult<BatchSaveReceipt> {
        self.ensure_writable("save")?;
        let key = request.key()?;
        let fingerprint = request.fingerprint();
        if let Some(record) = self.write_receipts.get(&key) {
            if record.fingerprint != fingerprint {
                return Err(request_id_reuse(&key));
            }
            return Ok(record.receipt.clone());
        }
        let is_node = self.node_handle().is_some();
        if is_node {
            self.save_batch_node(key, fingerprint, request)
        } else {
            self.save_batch_local(key, fingerprint, request)
        }
    }

    fn save_batch_local(
        &mut self,
        key: String,
        fingerprint: String,
        request: BatchSaveRequest,
    ) -> RpcResult<BatchSaveReceipt> {
        let mut replacements = Vec::with_capacity(request.operations.len());
        let mut operations = Vec::with_capacity(request.operations.len());
        for operation in &request.operations {
            let current = match self.open(&operation.id) {
                Ok(current) => current,
                Err(error) if error.code == 404 => {
                    return Err(RpcError::conflict("deletion conflict").with_data(json!({
                        "type": "deletion_conflict",
                        "deletion_conflict": true,
                        "id": operation.id,
                        "provided_edit_token": operation.edit_token,
                        "resolution": "reload or discard the local draft; the Content was deleted",
                    })));
                }
                Err(error) => return Err(error),
            };
            if current.edit_token != operation.edit_token {
                let conflict = json!({
                    "type": "revision_conflict",
                    "supported": true,
                    "id": operation.id,
                    "field": {"type": "body"},
                    "current_rev": current.rev,
                    "current_updated_label": current.updated_label,
                    "provided_edit_token": operation.edit_token,
                    "current_edit_token": current.edit_token,
                    "resolution": "reload the current basis before saving this Content again",
                    "ancestor_available": false,
                });
                return Err(RpcError::conflict("revision conflict").with_data(conflict));
            }
            let mut content = current;
            content.body = normalize_body(&operation.body);
            check_size(&content)?;
            content.rev += 1;
            content.updated_at = now_micros();
            content.updated_label = "たった今".to_owned();
            rotate_local_identity(&mut content, true);
            operations.push(OperationReceipt {
                id: operation.id.clone(),
                status: SaveStatus::Saved,
                rev: content.rev,
                update_id: content.update_id.clone(),
                body_update_id: content.body_update_id.clone(),
                edit_token: content.edit_token.clone(),
                updated_at: content.updated_at,
                conflicts: Vec::new(),
                conflicts_omitted: false,
                deletion_conflict: false,
                stored_body: Some(content.body.clone()),
            });
            replacements.push((operation.id.clone(), content));
        }
        let ids: Vec<String> = request
            .operations
            .iter()
            .map(|operation| operation.id.clone())
            .collect();
        let receipt = self.transact(move |contents, receipts, sequence| {
            for (id, content) in replacements {
                contents.insert(id, content);
            }
            let receipt = BatchSaveReceipt {
                request_id: key.clone(),
                sequence,
                operations,
            };
            receipts.insert(
                key,
                StoredWriteReceipt {
                    fingerprint,
                    receipt: receipt.clone(),
                },
            );
            prune_receipts(receipts);
            Ok(receipt)
        })?;
        for id in ids {
            self.clear_conflict(&id);
        }
        Ok(receipt)
    }

    fn save_batch_node(
        &mut self,
        key: String,
        fingerprint: String,
        request: BatchSaveRequest,
    ) -> RpcResult<BatchSaveReceipt> {
        let node = self
            .node_handle()
            .ok_or_else(|| RpcError::internal("node save reached a non-node backend"))?;
        let saved = node
            .lock()
            .expect("node lock")
            .save_edits(&key, &request.operations)?;
        if saved.len() != request.operations.len() {
            return Err(RpcError::new(
                502,
                "node accepted a different number of operations than requested",
            ));
        }
        self.commit_node_batch(key, fingerprint, request, saved)
    }

    /// Commits a node batch result after the node call has completed outside
    /// the store mutex. The receipt and the subscription batch share the same
    /// new sequence.
    pub(crate) fn commit_node_batch(
        &mut self,
        key: String,
        fingerprint: String,
        request: BatchSaveRequest,
        saved: Vec<NodeSavedOperation>,
    ) -> RpcResult<BatchSaveReceipt> {
        if let Some(record) = self.write_receipts.get(&key) {
            if record.fingerprint != fingerprint {
                return Err(request_id_reuse(&key));
            }
            return Ok(record.receipt.clone());
        }
        if saved.len() != request.operations.len() {
            return Err(RpcError::new(
                502,
                "node accepted a different number of operations than requested",
            ));
        }
        let mut updates = Vec::with_capacity(saved.len());
        let mut operations = Vec::with_capacity(saved.len());
        let mut cleared = Vec::new();
        let mut conflicted = Vec::new();
        for (operation, saved) in request.operations.iter().zip(saved) {
            let existing = self.contents.get(&operation.id).cloned();
            let rev = existing.as_ref().map_or(1, |content| content.rev + 1);
            let updated_at = if saved.updated_at > 0 {
                saved.updated_at
            } else {
                existing
                    .as_ref()
                    .map_or_else(now_micros, |content| content.updated_at)
            };
            let status = saved.status();
            let conflict_data =
                (status == SaveStatus::Conflicted).then(|| saved.conflict_data(&operation.id));
            let mut content = if let Some(view) = saved.view {
                Some(view)
            } else if let Some(mut content) = existing.clone() {
                if status == SaveStatus::Saved {
                    content.body = normalize_body(&operation.body);
                }
                Some(content)
            } else {
                // The node accepted the write but the local snapshot has neither
                // the Content nor a view. Keep the receipt complete; the next
                // read/subscription will install the Content itself.
                None
            };
            let stored_body = (status == SaveStatus::Saved).then(|| {
                content.as_ref().map_or_else(
                    || normalize_body(&operation.body),
                    |content| content.body.clone(),
                )
            });
            if let Some(content) = &mut content {
                content.rev = rev;
                content.updated_at = updated_at;
                content.updated_label = "たった今".to_owned();
                content.update_id = saved.update_id.clone();
                content.edit_token = saved.edit_token.clone();
                content.body_update_id = saved.body_update_id.clone();
                updates.push((operation.id.clone(), content.clone()));
            }
            operations.push(OperationReceipt {
                id: operation.id.clone(),
                status,
                rev,
                update_id: saved.update_id,
                body_update_id: saved.body_update_id,
                edit_token: saved.edit_token,
                updated_at,
                conflicts: saved.conflicts,
                conflicts_omitted: saved.conflicts_omitted,
                deletion_conflict: saved.deletion_conflict,
                stored_body,
            });
            match conflict_data {
                Some(data) => conflicted.push((operation.id.clone(), data)),
                None => cleared.push(operation.id.clone()),
            }
        }
        let receipt = self.transact(move |contents, receipts, sequence| {
            for (id, content) in updates {
                contents.insert(id, content);
            }
            let receipt = BatchSaveReceipt {
                request_id: key.clone(),
                sequence,
                operations,
            };
            receipts.insert(
                key,
                StoredWriteReceipt {
                    fingerprint,
                    receipt: receipt.clone(),
                },
            );
            prune_receipts(receipts);
            Ok(receipt)
        })?;
        for id in cleared {
            self.clear_conflict(&id);
        }
        for (id, data) in conflicted {
            self.set_conflict(&id, data);
        }
        Ok(receipt)
    }

    pub fn update_meta(
        &mut self,
        id: &str,
        rev: Option<u64>,
        title: Option<String>,
        tags: Option<Vec<String>>,
        aliases: Option<Vec<String>>,
    ) -> RpcResult<Content> {
        self.update_meta_with_attributes(id, rev, title, tags, aliases, None)
    }

    /// Update metadata and optionally replace the Content's attributes in one
    /// revision-checked mutation. `attributes: None` leaves them untouched;
    /// `Some(empty)` clears every attribute.
    pub fn update_meta_with_attributes(
        &mut self,
        id: &str,
        rev: Option<u64>,
        title: Option<String>,
        tags: Option<Vec<String>>,
        aliases: Option<Vec<String>>,
        attributes: Option<Vec<Attribute>>,
    ) -> RpcResult<Content> {
        self.ensure_writable("update_meta")?;
        let mut content = self.open(id)?;
        if let Some(rev) = rev
            && content.rev != rev
        {
            let fields = [
                title.as_ref().map(|provided| {
                    json!({
                        "field": {"type": "title"},
                        "current": content.title,
                        "provided": provided,
                    })
                }),
                tags.as_ref().map(|provided| {
                    json!({
                        "field": {"type": "tags"},
                        "current": content.tags,
                        "provided": provided,
                    })
                }),
                aliases.as_ref().map(|provided| {
                    json!({
                        "field": {"type": "aliases"},
                        "current": content.aliases,
                        "provided": provided,
                    })
                }),
                attributes.as_ref().map(|provided| {
                    json!({
                        "field": {"type": "attributes"},
                        "current": content.attributes,
                        "provided": provided,
                    })
                }),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            let conflict = json!({
                "type": "revision_conflict",
                "id": id,
                "provided_rev": rev,
                "current_rev": content.rev,
                "current_updated_label": content.updated_label,
                "fields": fields,
                "resolution": "review the changed fields, merge manually, then retry with current_rev",
                "ancestor_available": false,
            });
            self.set_conflict(id, conflict.clone());
            return Err(RpcError::conflict("revision conflict").with_data(conflict));
        }
        let title = match title {
            Some(title) => Some(checked_title(&title)?),
            None => None,
        };
        let tags = tags.map(normalized_list);
        let aliases = aliases.map(normalized_list);
        let attributes = match attributes {
            Some(attributes) => Some(normalized_attributes(attributes)?),
            None => None,
        };
        let basis = MetaBasis {
            title: content.title.clone(),
            tags: content.tags.clone(),
            aliases: content.aliases.clone(),
            attributes: content.attributes.clone(),
        };
        // Build and validate the local result before the node call so an
        // invalid request cannot change the node and a failed node edit cannot
        // leave partial local state.
        if let Some(title) = &title {
            content.title = title.clone();
        }
        if let Some(tags) = &tags {
            content.tags = tags.clone();
        }
        if let Some(aliases) = &aliases {
            content.aliases = aliases.clone();
        }
        if let Some(attributes) = &attributes {
            content.attributes = attributes.clone();
        }
        check_size(&content)?;
        let node_saved = if let Some(node) = self.node_handle() {
            Some(node.lock().expect("node lock").update_meta(
                id,
                &content.body,
                &basis,
                &MetaUpdate {
                    title: title.as_deref(),
                    tags: tags.as_deref(),
                    aliases: aliases.as_deref(),
                    attributes: attributes.as_deref(),
                },
            )?)
        } else {
            None
        };
        content.rev += 1;
        content.updated_at = now_micros();
        content.updated_label = "たった今".to_owned();
        if let Some(saved) = node_saved {
            if let Some(view) = saved.view {
                let rev = content.rev;
                content = view;
                content.rev = rev;
            }
            if !saved.update_id.is_empty() {
                content.update_id = saved.update_id;
            }
            content.edit_token = saved.edit_token;
            content.body_update_id = saved.body_update_id;
            if saved.updated_at > 0 {
                content.updated_at = saved.updated_at;
            }
        } else {
            rotate_local_identity(&mut content, false);
        }
        let saved = content.clone();
        self.mutate(|contents| {
            contents.insert(id.to_owned(), content.clone());
            Ok(())
        })?;
        self.clear_conflict(id);
        Ok(saved)
    }

    pub fn save_with_conversion(
        &mut self,
        id: &str,
        rev: u64,
        body: String,
    ) -> RpcResult<SaveReport> {
        let saved = self.save(id, rev, body)?;
        if !saved.is_page() {
            return Ok(SaveReport {
                page: saved,
                converted: Vec::new(),
                failed: Vec::new(),
            });
        }

        let mut converted = Vec::new();
        let mut failed = Vec::new();
        // Convert one loose fence at a time. Each conversion rewrites the host,
        // so re-scan instead of holding stale byte spans.
        loop {
            let page = self.open(id)?;
            let loose = match scan_embedded_blocks(&page.body) {
                Ok(blocks) => blocks
                    .into_iter()
                    .any(|block| block.spec.id.is_none() && !block.body.is_empty()),
                Err(error) => {
                    failed.push(format!("invalid `!` fence: {error}"));
                    break;
                }
            };
            if !loose {
                break;
            }
            match self.convert_fence(id, FenceSelection::Index(0), None) {
                Ok(report) => converted.push(report.snippet.id),
                Err(error) => {
                    failed.push(error.message);
                    break;
                }
            }
        }
        Ok(SaveReport {
            page: self.open(id)?,
            converted,
            failed,
        })
    }

    /// Snapshot contents and the CAS handle so an export can read originals
    /// without holding the store lock.
    pub fn export_inputs(&self) -> (BTreeMap<String, Content>, Cas) {
        (self.contents.clone(), self.cas.clone())
    }

    pub fn delete(&mut self, id: &str) -> RpcResult<Content> {
        self.ensure_writable("delete")?;
        let content = self.open(id)?;
        if let Some(node) = self.node_handle() {
            node.lock()
                .expect("node lock")
                .delete_content(id, &content.body)?;
        }
        self.mutate(|contents| {
            contents.remove(id);
            Ok(())
        })?;
        self.clear_conflict(id);
        Ok(content)
    }

    pub fn delete_with_rev(&mut self, id: &str, rev: Option<u64>) -> RpcResult<Content> {
        if let Some(rev) = rev {
            let content = self.open(id)?;
            if content.rev != rev {
                return Err(RpcError::conflict("revision conflict").with_data(json!({
                    "type": "revision_conflict",
                    "id": id,
                    "field": {"type": "deletion"},
                    "provided_rev": rev,
                    "current_rev": content.rev,
                    "current_updated_label": content.updated_label,
                    "resolution": "reload the Content before deleting",
                })));
            }
        }
        self.delete(id)
    }

    pub fn conflicts(&self, id: &str) -> RpcResult<Value> {
        if let Some(conflict) = self.conflicts.borrow().get(id) {
            return Ok(conflict.clone());
        }
        let content = self
            .contents
            .get(id)
            .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))?;
        Ok(json!({
            "id": id,
            "type": "content_snapshot",
            "rev": content.rev,
            "current_updated_label": content.updated_label,
            "supported": true,
            "deletion_conflict": false,
            "fields": [
                {"field": {"type": "body"}, "current": content.body},
                {"field": {"type": "title"}, "current": content.title},
                {"field": {"type": "tags"}, "current": content.tags},
                {"field": {"type": "aliases"}, "current": content.aliases},
            ],
            "note": "no conflict is pending; these are the current field values",
        }))
    }

    pub fn transclude(&self, id: &str, depth: u32) -> RpcResult<transclude::TranscludeResponse> {
        transclude::transclude(&self.contents, id, depth)
    }

    pub(crate) fn hub(&self) -> Arc<SubscriptionHub> {
        self.hub.clone()
    }

    pub(crate) fn subscribe(
        &self,
        scope: SubscriptionScope,
        snapshot: bool,
    ) -> crate::subscription::SubscribeReply {
        let sequence = {
            let (generation, _) = &*self.watch;
            *generation.lock().expect("watch lock")
        };
        let snapshot = snapshot.then(|| {
            let links = LinkView::new(&self.contents);
            let mut items = Vec::new();
            let mut summaries = Vec::new();
            for content in self
                .contents
                .values()
                .filter(|content| scope.matches_kinds(&content.kinds))
            {
                let mut summary = Summary::from(content);
                summary.outgoing_count = Some(links.outgoing(&content.id).len());
                summary.backlinks_count = Some(links.backlinks(&content.id).len());
                summary.thumbnail = links.thumbnail(&content.id).map(str::to_owned);
                items.push(content.clone());
                summaries.push(summary);
            }
            SnapshotData { items, summaries }
        });
        self.hub.subscribe(scope, snapshot, sequence)
    }

    /// Applies node-originated upserts and removes as one transaction. A node
    /// echo of a write already committed through this server has the same
    /// semantic Content even though the subscription read mints a fresh
    /// `edit_token`; it is skipped so it neither advances `rev` nor publishes
    /// another change.
    pub(crate) fn apply_node_changes(
        &mut self,
        upserts: Vec<Content>,
        removes: Vec<String>,
    ) -> RpcResult<()> {
        let upserts: Vec<Content> = upserts
            .into_iter()
            .filter(|content| {
                self.contents
                    .get(&content.id)
                    .is_none_or(|existing| !same_node_content(existing, content))
            })
            .collect();
        let removes: Vec<String> = removes
            .into_iter()
            .filter(|id| self.contents.contains_key(id))
            .collect();
        if upserts.is_empty() && removes.is_empty() {
            return Ok(());
        }
        self.transact(|contents, _, _| {
            for mut content in upserts {
                if let Some(existing) = contents.get(&content.id) {
                    content.rev = existing.rev.saturating_add(1);
                } else {
                    content.rev = 1;
                }
                // A node subscription view carries only `body_update_id`.
                // Never present that body version as the whole-change
                // `update_id`: a remote title-only edit keeps our old body
                // version, and copying it here would make the GUI mistake the
                // foreign change for its own echo.
                content.update_id.clear();
                contents.insert(content.id.clone(), content);
            }
            for id in removes {
                contents.remove(&id);
            }
            Ok(())
        })
    }

    /// Applies a node subscription's fixed initial snapshot for one scope as
    /// one transaction. Contents of that scope absent from the snapshot were
    /// deleted while the pump was not running, so they are removed together
    /// with the upserts. Changes made on the node after the snapshot was
    /// captured arrive as later `Changes` events.
    pub(crate) fn apply_node_snapshot(
        &mut self,
        scope: &SubscriptionScope,
        upserts: Vec<Content>,
    ) -> RpcResult<()> {
        let snapshot_ids: BTreeSet<&str> =
            upserts.iter().map(|content| content.id.as_str()).collect();
        let removes: Vec<String> = self
            .contents
            .iter()
            .filter(|(id, content)| {
                scope.matches_kinds(&content.kinds) && !snapshot_ids.contains(id.as_str())
            })
            .map(|(id, _)| id.clone())
            .collect();
        self.apply_node_changes(upserts, removes)
    }

    pub(crate) fn ensure_writable(&self, method: &str) -> RpcResult<()> {
        match &self.backend {
            Backend::Node(node)
                if matches!(
                    method,
                    "save"
                        | "create_page"
                        | "create_snippet"
                        | "convert_fence"
                        | "delete"
                        | "update_meta"
                        | "attachment_put"
                        | "attachment_gc"
                        | "settings_update"
                ) =>
            {
                Ok(())
            }
            Backend::Node(node) => Err(node.lock().expect("node lock").write_unsupported(method)),
            #[cfg(test)]
            Backend::Memory => Ok(()),
        }
    }

    /// Runs one mutation over cloned state and publishes it atomically to the
    /// snapshot and subscribers.
    fn transact<T>(
        &mut self,
        operation: impl FnOnce(
            &mut BTreeMap<String, Content>,
            &mut BTreeMap<String, StoredWriteReceipt>,
            u64,
        ) -> RpcResult<T>,
    ) -> RpcResult<T> {
        let mut candidate = self.contents.clone();
        let mut receipts = self.write_receipts.clone();
        let sequence = {
            let (generation, _) = &*self.watch;
            *generation.lock().expect("watch lock") + 1
        };
        let value = operation(&mut candidate, &mut receipts, sequence)?;
        let mut changes = diff_changes(&self.contents, &candidate);
        let summaries = changed_summaries(&self.contents, &candidate);
        let links = LinkView::new(&candidate);
        for change in &mut changes {
            if let Some(content) = &change.content {
                let mut summary = Summary::from(content);
                summary.outgoing_count = Some(links.outgoing(&content.id).len());
                summary.backlinks_count = Some(links.backlinks(&content.id).len());
                summary.thumbnail = links.thumbnail(&content.id).map(str::to_owned);
                change.summary = Some(summary);
            }
        }
        self.contents = candidate;
        self.write_receipts = receipts;
        let (generation, changed) = &*self.watch;
        *generation.lock().expect("watch lock") = sequence;
        changed.notify_all();
        self.hub.record(sequence, changes, summaries);
        Ok(value)
    }

    fn mutate<T>(
        &mut self,
        operation: impl FnOnce(&mut BTreeMap<String, Content>) -> RpcResult<T>,
    ) -> RpcResult<T> {
        self.transact(|contents, _, _| operation(contents))
    }

    pub(crate) fn fresh_id(&self) -> String {
        loop {
            let id = new_content_id();
            if !self.contents.contains_key(&id) {
                return id;
            }
        }
    }
}

/// Fetch a Content that is absent from the snapshot together with its original
/// bytes. The caller must not hold the global store lock while this runs.
pub(crate) fn node_attachment(node: &NodeHandle, id: &str) -> RpcResult<(Content, Vec<u8>)> {
    let mut node = node.lock().expect("node lock");
    let content = node.fetch_content(id)?;
    let bytes = node.attachment_get(id)?;
    Ok((content, bytes))
}

/// Validated attachment metadata derived before touching the CAS or the store.
pub struct PreparedAttachment {
    pub name: String,
    pub media_type: String,
    pub hash: String,
    pub size: usize,
    pub dimensions: Option<(u64, u64)>,
}

/// Validate an attachment request and derive its hash and dimensions from the
/// actual bytes. Client-supplied dimensions are deliberately not accepted.
pub fn prepare_attachment(
    name: &str,
    media_type: &str,
    bytes: &[u8],
) -> RpcResult<PreparedAttachment> {
    let name = name.trim();
    if name.is_empty() || name.len() > 1024 {
        return Err(RpcError::bad_request(
            "attachment name must be 1 to 1024 bytes",
        ));
    }
    let media_type = media_type.trim();
    if media_type.is_empty() || media_type.len() > 128 {
        return Err(RpcError::bad_request(
            "attachment media_type must be 1 to 128 bytes",
        ));
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(RpcError::new(
            413,
            format!(
                "attachment exceeds the 10 MiB limit ({} bytes)",
                bytes.len()
            ),
        ));
    }
    let hash = attachments::sha256_hex(bytes);
    let dimensions = attachments::image_dimensions(bytes, media_type);
    Ok(PreparedAttachment {
        name: name.to_owned(),
        media_type: media_type.to_owned(),
        hash,
        size: bytes.len(),
        dimensions,
    })
}

/// Read and verify one Content's original from the CAS. The caller must hold
/// the Content metadata (or a snapshot of it) but need not hold the store lock.
#[cfg(test)]
pub fn attachment_bytes(cas: &Cas, content: &Content) -> RpcResult<Vec<u8>> {
    let hash = attachment_hash(content)?;
    let bytes = cas
        .read(&hash)
        .map_err(RpcError::internal)?
        .ok_or_else(|| {
            RpcError::not_found(format!(
                "attachment original {hash} is not available on this server"
            ))
        })?;
    verify_attachment_bytes(content, &bytes)?;
    Ok(bytes)
}

/// Verify bytes fetched from any backend against the Content's
/// `attachment.hash` and `attachment.binding`.
pub fn verify_attachment_bytes(content: &Content, bytes: &[u8]) -> RpcResult<()> {
    let hash = attachment_hash(content)?;
    if attachments::sha256_hex(bytes) != hash {
        return Err(RpcError::internal(format!(
            "attachment original {hash} failed hash verification"
        )));
    }
    let binding = content
        .attributes
        .iter()
        .find(|attribute| attribute.namespace == "attachment" && attribute.key == "binding")
        .and_then(|attribute| attribute.value.as_str());
    let expected = attachments::binding(&content.id, bytes);
    if binding != Some(expected.as_str()) {
        return Err(RpcError::internal(format!(
            "attachment {:?} failed binding verification",
            content.id
        )));
    }
    Ok(())
}

fn attachment_hash(content: &Content) -> RpcResult<String> {
    let hash = content
        .attributes
        .iter()
        .find(|attribute| attribute.namespace == "attachment" && attribute.key == "hash")
        .and_then(|attribute| attribute.value.as_str())
        .ok_or_else(|| {
            RpcError::bad_request(format!(
                "attachment {:?} has no attachment.hash attribute",
                content.id
            ))
        })?;
    if !attachments::valid_hash(hash) {
        return Err(RpcError::internal(format!(
            "attachment {:?} has an invalid hash",
            content.id
        )));
    }
    Ok(hash.to_ascii_lowercase())
}

/// Every hash referenced by an `attachment.hash` attribute, lowercased.
pub fn referenced_hashes(contents: &BTreeMap<String, Content>) -> BTreeSet<String> {
    let mut hashes = BTreeSet::new();
    for content in contents.values() {
        for attribute in &content.attributes {
            if attribute.namespace == "attachment"
                && attribute.key == "hash"
                && let Some(hash) = attribute.value.as_str()
                && attachments::valid_hash(hash)
            {
                hashes.insert(hash.to_ascii_lowercase());
            }
        }
    }
    hashes
}

/// Delete unreferenced CAS entries and report what was removed.
#[cfg(test)]
pub fn gc_cas(cas: &Cas, referenced: &BTreeSet<String>) -> RpcResult<Value> {
    let stored = cas.list().map_err(RpcError::internal)?;
    let mut removed = Vec::new();
    let mut kept = 0usize;
    for hash in stored {
        if referenced.contains(&hash) {
            kept += 1;
            continue;
        }
        if cas.remove(&hash).map_err(RpcError::internal)? {
            removed.push(hash);
        }
    }
    removed.sort();
    Ok(json!({
        "removed": removed,
        "kept": kept,
        "referenced": referenced.iter().cloned().collect::<Vec<_>>(),
    }))
}

fn checked_title(title: &str) -> RpcResult<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(RpcError::bad_request("title must not be empty"));
    }
    Ok(title.to_owned())
}

fn check_size(content: &Content) -> RpcResult<()> {
    if content.size_hint() > SAVE_LIMIT {
        return Err(RpcError::new(
            413,
            format!(
                "Content exceeds the 1 MiB save limit ({} bytes)",
                content.size_hint()
            ),
        ));
    }
    Ok(())
}

fn normalized_attributes(attributes: Vec<Attribute>) -> RpcResult<Vec<Attribute>> {
    let mut out = Vec::new();
    for mut attribute in attributes {
        attribute.namespace = attribute.namespace.trim().to_owned();
        attribute.key = attribute.key.trim().to_owned();
        if attribute.namespace.is_empty() || attribute.key.is_empty() {
            return Err(RpcError::bad_request(
                "an attribute needs a namespace and a key",
            ));
        }
        if attribute
            .namespace
            .chars()
            .chain(attribute.key.chars())
            .any(char::is_control)
        {
            return Err(RpcError::bad_request(
                "an attribute namespace/key must not contain control characters",
            ));
        }
        // Replacing an earlier entry for the same key keeps one value per
        // attribute key, matching the Content conflict unit.
        if let Some(existing) = out.iter_mut().find(|existing: &&mut Attribute| {
            existing.namespace == attribute.namespace && existing.key == attribute.key
        }) {
            *existing = attribute;
        } else {
            out.push(attribute);
        }
    }
    Ok(out)
}

fn normalized_list(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if !value.is_empty() && !out.iter().any(|existing| existing == value) {
            out.push(value.to_owned());
        }
    }
    out
}

fn validate_kind(kind: &str) -> RpcResult<()> {
    let kind = kind.trim();
    if kind.is_empty()
        || !kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
    {
        return Err(RpcError::bad_request(format!(
            "invalid kind {kind:?}; expected ASCII letters, digits, '_', '-', '.' or '/'"
        )));
    }
    Ok(())
}

fn derived_snippet_title(block: &EmbeddedBlock) -> String {
    let line = block
        .body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        format!("{} snippet", block.spec.preset)
    } else {
        let mut chars = line.chars();
        let title = chars.by_ref().take(60).collect::<String>();
        if chars.next().is_some() {
            format!("{title}…")
        } else {
            title
        }
    }
}

/// Bounded retries after a 409 when updating settings. Each retry reloads the
/// latest candidates and reapplies only the requested keys.
const SETTINGS_CONFLICT_RETRIES: usize = 3;

fn resolved_settings_from_contents(contents: &[Content]) -> ResolvedSettings {
    let entries: Vec<Vec<(String, String)>> = contents
        .iter()
        .map(|content| {
            content
                .attributes
                .iter()
                .filter_map(|attribute| {
                    let value = match &attribute.value {
                        Value::String(text) => text.clone(),
                        Value::Number(number) => number.to_string(),
                        _ => return None,
                    };
                    Some((format!("{}.{}", attribute.namespace, attribute.key), value))
                })
                .collect()
        })
        .collect();
    let attributes: Vec<Vec<SettingsAttribute<'_>>> = entries
        .iter()
        .map(|entries| {
            entries
                .iter()
                .map(|(key, value)| SettingsAttribute::new(key, value))
                .collect()
        })
        .collect();
    let candidates: Vec<SettingsContent<'_>> = contents
        .iter()
        .zip(&attributes)
        .map(|(content, attributes)| {
            SettingsContent::new(&content.id, content.updated_at, attributes)
        })
        .collect();
    resolve_settings(&candidates)
}

fn normalize_settings_changes(
    changes: &[(String, Option<String>)],
) -> RpcResult<Vec<(String, Option<String>)>> {
    let mut normalized = Vec::with_capacity(changes.len());
    for (key, value) in changes {
        let key = key.trim();
        let value = value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let canonical = match key {
            HARMION_TIMEZONE => match value {
                Some(value) if validate_timezone(value) => Some(value.to_owned()),
                Some(value) => {
                    return Err(RpcError::bad_request(format!(
                        "harmion.timezone must be a valid IANA time-zone identifier, got {value:?}"
                    )));
                }
                None => None,
            },
            HARMION_DAY_START => match value {
                Some(value) => match parse_day_start(value) {
                    Some(day_start) => Some(day_start.format()),
                    None => {
                        return Err(RpcError::bad_request(format!(
                            "harmion.day-start must be zero-padded HH:MM in 00:00..=11:59, got {value:?}"
                        )));
                    }
                },
                None => None,
            },
            FOLIO_DAILY_TEMPLATE | FOLIO_NEW_PAGE_TEMPLATE | FOLIO_HOME_SORT => {
                value.map(str::to_owned)
            }
            other => {
                return Err(RpcError::bad_request(format!(
                    "unknown settings key {other:?}; expected harmion.timezone, harmion.day-start, folio.daily-template, folio.new-page-template or folio.home-sort"
                )));
            }
        };
        normalized.push((key.to_owned(), canonical));
    }
    Ok(normalized)
}

/// Applies the requested keys only, preserving every other attribute. Returns
/// whether anything changed.
fn apply_settings_changes(
    attributes: &mut Vec<Attribute>,
    changes: &[(String, Option<String>)],
) -> bool {
    let mut modified = false;
    for (full_key, value) in changes {
        let Some((namespace, key)) = full_key.split_once('.') else {
            continue;
        };
        let desired = value.as_ref().map(|value| json!(value));
        let current = attributes
            .iter()
            .find(|attribute| attribute.namespace == namespace && attribute.key == key)
            .map(|attribute| attribute.value.clone());
        if current == desired {
            continue;
        }
        attributes.retain(|attribute| !(attribute.namespace == namespace && attribute.key == key));
        if let Some(desired) = desired {
            attributes.push(Attribute {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
                value: desired,
                extra: BTreeMap::new(),
            });
        }
        modified = true;
    }
    modified
}

pub(crate) fn now_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub(crate) fn today_utc() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`, avoiding a date dependency.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month as u32, day as u32)
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn init_local_identity(content: &mut Content, body_changed: bool) {
    if content.edit_token.is_empty() {
        content.edit_token = new_content_id();
    }
    if content.update_id.is_empty() {
        content.update_id = new_content_id();
    }
    if body_changed || content.body_update_id.is_none() {
        content.body_update_id = Some(content.update_id.clone());
    }
}

fn rotate_local_identity(content: &mut Content, body_changed: bool) {
    content.update_id = new_content_id();
    content.edit_token = new_content_id();
    if body_changed {
        content.body_update_id = Some(content.update_id.clone());
    }
}

/// Whether two Contents carry the same substantive state for echo detection.
/// Version identities (`rev`, `update_id`, `edit_token`) and time labels are
/// deliberately excluded: every node subscription read mints a new
/// `edit_token`, and node views do not preserve the local timestamp labels.
fn same_node_content(existing: &Content, incoming: &Content) -> bool {
    existing.id == incoming.id
        && existing.content_type == incoming.content_type
        && existing.title == incoming.title
        && existing.body == incoming.body
        && existing.format == incoming.format
        && existing.language == incoming.language
        && existing.kinds == incoming.kinds
        && existing.tags == incoming.tags
        && existing.aliases == incoming.aliases
        && existing.attributes == incoming.attributes
        && existing.extra == incoming.extra
        && existing.body_update_id == incoming.body_update_id
}

pub(crate) fn new_content_id() -> String {
    let mut bytes = [0u8; 32];
    if let Ok(mut file) = fs::File::open("/dev/urandom")
        && file.read_exact(&mut bytes).is_ok()
    {
        return to_hex(&bytes);
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut seed = now_micros() as u64
        ^ u64::from(std::process::id())
        ^ COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for chunk in bytes.chunks_mut(8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        chunk.copy_from_slice(&seed.to_le_bytes()[..chunk.len()]);
    }
    to_hex(&bytes)
}

#[cfg(test)]
mod fixtures;
/// Every Summary whose public list view changed, including Contents whose
/// body did not change but whose link counts/title did. This is what keeps a
/// subscriber's list and link index consistent with the store.
fn changed_summaries(
    before: &BTreeMap<String, Content>,
    after: &BTreeMap<String, Content>,
) -> Vec<Summary> {
    let before_links = LinkView::new(before);
    let after_links = LinkView::new(after);
    let ids: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let summarize = |content: &Content, links: &LinkView| {
        let mut summary = Summary::from(content);
        summary.outgoing_count = Some(links.outgoing(&content.id).len());
        summary.backlinks_count = Some(links.backlinks(&content.id).len());
        summary.thumbnail = links.thumbnail(&content.id).map(str::to_owned);
        summary
    };
    let mut summaries = Vec::new();
    for id in ids {
        let old = before
            .get(id)
            .map(|content| summarize(content, &before_links));
        let new = after
            .get(id)
            .map(|content| summarize(content, &after_links));
        if let Some(new) = new
            && old.as_ref() != Some(&new)
        {
            summaries.push(new);
        }
    }
    summaries
}

#[cfg(test)]
mod tests;
#[cfg(test)]
use fixtures::fixtures;
