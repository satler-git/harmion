//! In-memory Content store, optional atomic JSON persistence, CRUD, fence
//! conversion and the `Workspace` composition.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use harmion_wiki_core::{
    EmbeddedBlock, LinkIndex, canonical_block, outline, parse_links, scan_embedded_blocks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::attachments::{self, Cas, MAX_ATTACHMENT_BYTES};
use crate::backend::NodeAdapter;
use crate::error::{RpcError, RpcResult};
use crate::export;
use crate::model::{
    Attribute, Content, EmbedView, LinksView, OutlineView, PageInfo, Summary, TwoHopView,
    Workspace, clean_lines, excerpt, with_wiki_kind,
};
use crate::transclude;
use harmion_wiki_core::normalize_body;

const SAVE_LIMIT: usize = 1024 * 1024;
const STORE_VERSION: u32 = 1;

pub const JOURNAL_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000001";
const BUDGET_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000002";
const MONTHLY_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000003";
const CREDIT_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000004";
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

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    contents: Vec<Content>,
}

#[allow(clippy::large_enum_variant)]
enum Backend {
    Memory,
    Json { path: PathBuf },
    Node(NodeAdapter),
}

pub struct State {
    contents: BTreeMap<String, Content>,
    backend: Backend,
    /// Original bytes keyed by SHA-256 (attachments.md §3).
    cas: Cas,
    watch: Arc<(Mutex<u64>, Condvar)>,
    conflicts: RefCell<BTreeMap<String, Value>>,
}

impl State {
    /// Construct a server state from an optional `--data` path. The fallback is
    /// an in-memory fixture store; an existing file is loaded, and a new file is
    /// seeded atomically. (The per-Content `open` method below is the RPC read.)
    pub fn load(data: Option<PathBuf>) -> Result<Self, String> {
        let Some(path) = data else {
            return Ok(Self {
                contents: fixtures(),
                backend: Backend::Memory,
                cas: Cas::memory(),
                watch: Arc::new((Mutex::new(0), Condvar::new())),
                conflicts: RefCell::new(BTreeMap::new()),
            });
        };
        if path.exists() {
            let contents = load_store(&path)?;
            restrict_file(&path)
                .map_err(|error| format!("cannot set mode 0600 on {}: {error}", path.display()))?;
            let cas = Cas::files(attachments_dir(&path));
            return Ok(Self {
                contents,
                backend: Backend::Json { path },
                cas,
                watch: Arc::new((Mutex::new(0), Condvar::new())),
                conflicts: RefCell::new(BTreeMap::new()),
            });
        }
        let contents = fixtures();
        write_store(&path, &contents)
            .map_err(|error| format!("cannot seed {}: {error}", path.display()))?;
        let cas = Cas::files(attachments_dir(&path));
        Ok(Self {
            contents,
            backend: Backend::Json { path },
            cas,
            watch: Arc::new((Mutex::new(0), Condvar::new())),
            conflicts: RefCell::new(BTreeMap::new()),
        })
    }

    /// Node-backed store. Reads are a startup snapshot of `kind=wiki`; writes
    /// go through the App API with OAuth credentials from `connect`.
    pub fn open_node(dir: PathBuf) -> Result<Self, String> {
        let mut node = NodeAdapter::connect(&dir)?;
        let contents = node.load_contents()?;
        Ok(Self {
            contents,
            backend: Backend::Node(node),
            cas: Cas::memory(),
            watch: Arc::new((Mutex::new(0), Condvar::new())),
            conflicts: RefCell::new(BTreeMap::new()),
        })
    }

    #[cfg(test)]
    fn from_contents(contents: BTreeMap<String, Content>) -> Self {
        Self {
            contents,
            backend: Backend::Memory,
            cas: Cas::memory(),
            watch: Arc::new((Mutex::new(0), Condvar::new())),
            conflicts: RefCell::new(BTreeMap::new()),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self.backend {
            Backend::Memory => "memory",
            Backend::Json { .. } => "json",
            Backend::Node(_) => "node",
        }
    }

    pub fn persistence_path(&self) -> Option<&Path> {
        match &self.backend {
            Backend::Json { path } => Some(path),
            _ => None,
        }
    }

    pub fn node_dir(&self) -> Option<&Path> {
        match &self.backend {
            Backend::Node(node) => Some(node.dir()),
            _ => None,
        }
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
            "backend": self.backend_name(),
            "persistence": self.persistence_path().map(|path| path.display().to_string()),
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
        // One pass over the bodies: each sender's distinct resolved targets are
        // its outgoing links, and each resolved target records the distinct
        // senders linking to it. This replaces building a separate LinkIndex
        // and parsing every body a second time.
        let mut outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut incoming: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (id, content) in &self.contents {
            let mut targets = BTreeSet::new();
            for link in parse_links(&content.body) {
                if link.embed {
                    continue;
                }
                if let Some(target) = self.resolve(&link.target) {
                    targets.insert(target.id.clone());
                }
            }
            for target in &targets {
                if target != id {
                    incoming
                        .entry(target.clone())
                        .or_default()
                        .insert(id.clone());
                }
            }
            outgoing.insert(id.clone(), targets);
        }
        let mut items = self
            .contents
            .values()
            .map(|content| {
                let mut summary = Summary::from(content);
                summary.outgoing_count = Some(
                    outgoing
                        .get(&content.id)
                        .map_or(0, std::collections::BTreeSet::len),
                );
                summary.backlinks_count = Some(
                    incoming
                        .get(&content.id)
                        .map_or(0, std::collections::BTreeSet::len),
                );
                summary
            })
            .collect::<Vec<_>>();
        items.sort_by(|a, b| {
            let a_updated = self
                .contents
                .get(&a.id)
                .map(|content| content.updated_at)
                .unwrap_or(0);
            let b_updated = self
                .contents
                .get(&b.id)
                .map(|content| content.updated_at)
                .unwrap_or(0);
            b_updated.cmp(&a_updated).then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn open(&self, id: &str) -> RpcResult<Content> {
        self.contents
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))
    }

    pub fn resolve(&self, target: &str) -> Option<&Content> {
        transclude::resolve_target(&self.contents, target)
    }

    /// Store an attachment original and create (or reuse) its `kind=attachment`
    /// Content. The bytes are written to the CAS first; a Content write failure
    /// leaves an orphan that a retry reuses by hash.
    pub fn attachment_put(
        &mut self,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        width: Option<u64>,
        height: Option<u64>,
    ) -> RpcResult<Content> {
        self.ensure_writable("attachment_put")?;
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
        let dimensions = match (width, height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => (Some(width), Some(height)),
            _ => match attachments::image_dimensions(bytes, media_type) {
                Some((width, height)) => (Some(width), Some(height)),
                None => (None, None),
            },
        };
        // The same bytes reuse the existing attachment Content (and its CAS
        // entry) instead of creating a second reference to the same original.
        // Its display metadata (name/media_type/width/height) follows the
        // latest put, while id, kind, body and binding stay fixed.
        if let Some(existing) = self.contents.values().find(|content| {
            content.kinds.iter().any(|kind| kind == "attachment")
                && content
                    .attributes
                    .iter()
                    .find(|attribute| {
                        attribute.namespace == "attachment" && attribute.key == "hash"
                    })
                    .and_then(|attribute| attribute.value.as_str())
                    == Some(hash.as_str())
        }) {
            let mut existing = existing.clone();
            self.cas.write(&hash, bytes).map_err(RpcError::internal)?;
            let mut changed = false;
            if existing.title != name {
                existing.title = name.to_owned();
                changed = true;
            }
            changed |= set_attachment_attribute(&mut existing.attributes, "name", json!(name));
            changed |=
                set_attachment_attribute(&mut existing.attributes, "media_type", json!(media_type));
            changed |=
                set_attachment_attribute(&mut existing.attributes, "size", json!(bytes.len()));
            if let (Some(width), Some(height)) = dimensions {
                changed |=
                    set_attachment_attribute(&mut existing.attributes, "width", json!(width));
                changed |=
                    set_attachment_attribute(&mut existing.attributes, "height", json!(height));
            } else {
                changed |= remove_attachment_attribute(&mut existing.attributes, "width");
                changed |= remove_attachment_attribute(&mut existing.attributes, "height");
            }
            if changed {
                existing.rev = existing.rev.saturating_add(1);
                existing.updated_at = now_micros();
                existing.updated_label = "たった今".to_owned();
                check_size(&existing)?;
                let id = existing.id.clone();
                self.mutate(|contents| {
                    contents.insert(id, existing.clone());
                    Ok(())
                })?;
            }
            return Ok(existing);
        }
        self.cas.write(&hash, bytes).map_err(RpcError::internal)?;
        let id = self.fresh_id();
        let (width, height) = dimensions;
        let mut attributes = vec![
            Attribute::new("attachment", "hash", json!(hash)),
            Attribute::new(
                "attachment",
                "binding",
                json!(attachments::binding(&id, bytes)),
            ),
            Attribute::new("attachment", "name", json!(name)),
            Attribute::new("attachment", "media_type", json!(media_type)),
            Attribute::new("attachment", "size", json!(bytes.len())),
        ];
        if let (Some(width), Some(height)) = (width, height) {
            attributes.push(Attribute::new("attachment", "width", json!(width)));
            attributes.push(Attribute::new("attachment", "height", json!(height)));
        }
        let content = Content {
            id,
            content_type: "attachment".to_owned(),
            title: name.to_owned(),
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
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
        };
        check_size(&content)?;
        let id = content.id.clone();
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    /// Read and verify the original bytes for an attachment Content.
    pub fn attachment_get(&self, id: &str) -> RpcResult<Vec<u8>> {
        if let Backend::Node(node) = &self.backend {
            return Err(node.write_unsupported("attachment_get"));
        }
        let content = self.open(id)?;
        // Any kind may own an original (attachments.md §3); the marker is the
        // `attachment.hash` attribute, not `kind=attachment`.
        let hash = content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == "attachment" && attribute.key == "hash")
            .and_then(|attribute| attribute.value.as_str())
            .ok_or_else(|| {
                RpcError::bad_request(format!(
                    "attachment {id:?} has no attachment.hash attribute"
                ))
            })?;
        if !attachments::valid_hash(hash) {
            return Err(RpcError::internal(format!(
                "attachment {id:?} has an invalid hash"
            )));
        }
        let bytes = self
            .cas
            .read(hash)
            .map_err(RpcError::internal)?
            .ok_or_else(|| {
                RpcError::not_found(format!(
                    "attachment original {hash} is not available on this server"
                ))
            })?;
        if attachments::sha256_hex(&bytes) != hash {
            return Err(RpcError::internal(format!(
                "attachment original {hash} failed hash verification"
            )));
        }
        let binding = content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == "attachment" && attribute.key == "binding")
            .and_then(|attribute| attribute.value.as_str());
        let expected = attachments::binding(id, &bytes);
        if binding != Some(expected.as_str()) {
            return Err(RpcError::internal(format!(
                "attachment {id:?} failed binding verification"
            )));
        }
        Ok(bytes)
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

        let index = LinkIndex::from_documents(
            self.contents
                .iter()
                .map(|(id, content)| (id.clone(), content.body.clone())),
        );
        let outgoing = parse_links(&page.body)
            .into_iter()
            .filter(|link| !link.embed)
            .filter_map(|link| self.resolve(&link.target).map(Summary::from))
            .collect::<Vec<_>>();
        let backlinks = index
            .backlinks(id)
            .iter()
            .filter_map(|id| self.contents.get(id).map(Summary::from))
            .collect::<Vec<_>>();
        let two_hop = index
            .two_hop(id)
            .into_iter()
            .filter_map(|hop| {
                let via = self.contents.get(&hop.via)?;
                let target = self.contents.get(&hop.target)?;
                Some(TwoHopView {
                    via: Summary::from(via),
                    target: Summary::from(target),
                    reason: excerpt(&target.body),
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
                word_count: page.body.split_whitespace().count(),
                tags,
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
        let Backend::Node(node) = &mut self.backend else {
            return Err(RpcError::new(
                503,
                "search requires the node backend; start wiki-server with --node DIR",
            ));
        };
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

    pub fn create_page(
        &mut self,
        title: &str,
        body: String,
        tags: Vec<String>,
        aliases: Vec<String>,
    ) -> RpcResult<Content> {
        self.ensure_writable("create_page")?;
        let title = checked_title(title)?;
        let content = Content {
            id: self.fresh_id(),
            content_type: "page".to_owned(),
            title,
            body: normalize_body(&body),
            format: None,
            language: None,
            kinds: vec!["wiki".to_owned()],
            tags: normalized_list(tags),
            aliases: normalized_list(aliases),
            attributes: Vec::new(),
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
        };
        check_size(&content)?;
        let id = content.id.clone();
        if let Backend::Node(node) = &mut self.backend {
            node.create_content(&content)?;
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
        let content = Content {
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
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
        };
        check_size(&content)?;
        let id = content.id.clone();
        if let Backend::Node(node) = &mut self.backend {
            node.create_content(&content)?;
        }
        self.mutate(|contents| {
            contents.insert(id, content.clone());
            Ok(())
        })?;
        Ok(content)
    }

    /// Convert exactly one loose `!` fenced block into a snippet + canonical
    /// host body. For the local JSON backend the page and snippet are committed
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
            // Every kind parsed from the fence is carried. The local backend
            // has no grant model, so it does not drop kinds; node mode rejects
            // the whole operation before reaching here.
            kinds: requested_kinds,
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            extra: BTreeMap::new(),
            rev: 1,
            created: today_utc(),
            updated_at: now_micros(),
            updated_label: "たった今".to_owned(),
        });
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
        check_size(&page)?;
        check_size(&snippet)?;

        let node_page_result = if let Backend::Node(node) = &mut self.backend {
            if !snippet_was_existing {
                node.create_content(&snippet)?;
            }
            Some(node.save_body(page_id, &page.body, &before_page.body))
        } else {
            None
        };
        if let Some(Err(error)) = node_page_result {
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
        let current = self.open(id)?;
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
        if let Backend::Node(node) = &mut self.backend {
            node.save_body(id, &content.body, &previous_body)?;
        }
        content.rev += 1;
        content.updated_at = now_micros();
        content.updated_label = "たった今".to_owned();
        let saved = content.clone();
        self.mutate(|contents| {
            contents.insert(id.to_owned(), content.clone());
            Ok(())
        })?;
        self.clear_conflict(id);
        Ok(saved)
    }

    pub fn update_meta(
        &mut self,
        id: &str,
        rev: Option<u64>,
        title: Option<String>,
        tags: Option<Vec<String>>,
        aliases: Option<Vec<String>>,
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
        if let Backend::Node(node) = &mut self.backend {
            node.update_meta(
                id,
                &content.body,
                title.as_deref(),
                tags.as_deref(),
                aliases.as_deref(),
            )?;
        }
        if let Some(title) = title {
            content.title = checked_title(&title)?;
        }
        if let Some(tags) = tags {
            content.tags = normalized_list(tags);
        }
        if let Some(aliases) = aliases {
            content.aliases = normalized_list(aliases);
        }
        check_size(&content)?;
        content.rev += 1;
        content.updated_at = now_micros();
        content.updated_label = "たった今".to_owned();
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

    pub fn import_dir(&mut self, dir: &Path) -> RpcResult<crate::import::ImportReport> {
        self.ensure_writable("import")?;
        let mut candidate = self.contents.clone();
        let report = crate::import::import(&mut candidate, dir).map_err(RpcError::bad_request)?;
        self.mutate(|contents| {
            *contents = candidate;
            Ok(())
        })?;
        Ok(report)
    }

    pub fn delete(&mut self, id: &str) -> RpcResult<Content> {
        self.ensure_writable("delete")?;
        let content = self.open(id)?;
        if let Backend::Node(node) = &mut self.backend {
            node.delete_content(id, &content.body)?;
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

    pub fn export(&self, raw: bool, dir: Option<&Path>) -> RpcResult<Value> {
        export::export(&self.contents, raw, dir)
    }

    fn ensure_writable(&self, method: &str) -> RpcResult<()> {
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
                ) =>
            {
                Ok(())
            }
            Backend::Node(node) => Err(node.write_unsupported(method)),
            _ => Ok(()),
        }
    }

    fn mutate<T>(
        &mut self,
        operation: impl FnOnce(&mut BTreeMap<String, Content>) -> RpcResult<T>,
    ) -> RpcResult<T> {
        let mut candidate = self.contents.clone();
        let value = operation(&mut candidate)?;
        if let Backend::Json { path } = &self.backend {
            write_store(path, &candidate).map_err(|error| {
                RpcError::internal(format!(
                    "cannot persist {}: {error}; in-memory state was left unchanged",
                    path.display()
                ))
            })?;
        }
        self.contents = candidate;
        let (generation, changed) = &*self.watch;
        *generation.lock().expect("watch lock") += 1;
        changed.notify_all();
        Ok(value)
    }

    fn fresh_id(&self) -> String {
        loop {
            let id = new_content_id();
            if !self.contents.contains_key(&id) {
                return id;
            }
        }
    }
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

fn attachments_dir(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("attachments")
}

fn set_attachment_attribute(attributes: &mut Vec<Attribute>, key: &str, value: Value) -> bool {
    if let Some(attribute) = attributes
        .iter_mut()
        .find(|attribute| attribute.namespace == "attachment" && attribute.key == key)
    {
        if attribute.value == value {
            return false;
        }
        attribute.value = value;
        return true;
    }
    attributes.push(Attribute::new("attachment", key, value));
    true
}

fn remove_attachment_attribute(attributes: &mut Vec<Attribute>, key: &str) -> bool {
    let before = attributes.len();
    attributes.retain(|attribute| !(attribute.namespace == "attachment" && attribute.key == key));
    attributes.len() != before
}

fn load_store(path: &Path) -> Result<BTreeMap<String, Content>, String> {
    let bytes =
        fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let store: StoreFile = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid store {}: {error}", path.display()))?;
    if store.version != STORE_VERSION {
        return Err(format!(
            "unsupported store version {} in {} (expected {STORE_VERSION})",
            store.version,
            path.display()
        ));
    }
    let mut contents = BTreeMap::new();
    for content in store.contents {
        if contents.insert(content.id.clone(), content).is_some() {
            return Err(format!("duplicate Content id in {}", path.display()));
        }
    }
    Ok(contents)
}

fn restrict_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

fn write_store(path: &Path, contents: &BTreeMap<String, Content>) -> std::io::Result<()> {
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let store = StoreFile {
        version: STORE_VERSION,
        contents: contents.values().cloned().collect(),
    };
    let mut bytes = serde_json::to_vec_pretty(&store).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent)?;
    }
    let directory = parent.unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid data path")
        })?;
    let temp = directory.join(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

mod fixtures;
#[cfg(test)]
mod tests;
use fixtures::fixtures;
