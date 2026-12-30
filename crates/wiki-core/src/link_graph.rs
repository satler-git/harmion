//! Link resolution over a page set: ids, titles, aliases, ambiguity, backlinks,
//! and 2-hop routes.
//!
//! This module is the single source of truth for the rules shared by Android,
//! `wiki-server` and the desktop:
//! - a link resolves by canonical Content ID (`id:...`), bare 64-hex Content
//!   ID, unique page title, then unique page alias;
//! - page title and alias indexes only contain ordinary pages (`type=page`);
//!   snippets, attachments and other Content types resolve through their ID;
//! - an ambiguous title or alias resolves to nothing;
//! - same-title candidates are ordered by `created_at` ascending, then Content
//!   ID ascending;
//! - embeds are not link edges, and uncreated titles stay as `missing:<title>`
//!   nodes for undirected 2-hop routes.

use crate::parse_links;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A canonical Content ID can be opened even if it is outside the local link index.
pub fn canonical_content_id(authored: &str) -> Option<String> {
    let target = authored.split('|').next()?.trim().strip_prefix("id:")?;
    let id = target.split('#').next()?.trim();
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| id.to_ascii_lowercase())
}

/// Normalize one authored link target: trim, strip a canonical `id:` prefix,
/// then drop a `#fragment` section. The whole link body (including a label) is
/// not passed here; callers split the label first.
pub fn link_target_base(target: &str) -> &str {
    let target = target.trim();
    let target = target.strip_prefix("id:").unwrap_or(target);
    target.split('#').next().unwrap_or(target).trim()
}

/// The stable graph key for an uncreated page title.
pub fn missing_node_key(title: &str) -> String {
    format!("missing:{title}")
}

/// Order two same-title candidates: oldest creation first, then Content ID.
///
/// Missing creation timestamps are treated as zero, so they sort as the oldest
/// and fall back to Content ID order on ties.
pub fn compare_same_title_candidates(
    left_created_at: i64,
    left_id: &str,
    right_created_at: i64,
    right_id: &str,
) -> Ordering {
    left_created_at
        .cmp(&right_created_at)
        .then_with(|| left_id.cmp(right_id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRef {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub aliases: Vec<String>,
    /// `wiki.type` value: `page`, `snippet`, `attachment`, ...
    pub content_type: String,
    /// Creation time in Unix epoch microseconds; zero when unavailable.
    pub created_at: i64,
}

impl PageRef {
    pub fn is_page(&self) -> bool {
        self.content_type == "page"
    }
}

/// One page and its body supplied to [`LinkGraph::apply_delta`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageUpdate {
    pub page: PageRef,
    pub body: String,
}

/// Resolution indexes over Content metadata.
///
/// Titles and aliases are indexed for ordinary pages only. IDs (including bare
/// 64-hex IDs) may point at any Content type so canonical references still
/// open attachments and snippets. Ambiguous names resolve to nothing.
#[derive(Debug, Clone, Default)]
pub struct LinkResolver {
    contents: Arc<BTreeMap<String, Arc<PageRef>>>,
    by_title: Arc<BTreeMap<String, Vec<String>>>,
    by_alias: Arc<BTreeMap<String, Vec<String>>>,
}

impl LinkResolver {
    pub fn new<I>(pages: I) -> Self
    where
        I: IntoIterator<Item = PageRef>,
    {
        let mut resolver = Self::default();
        for page in pages {
            resolver.upsert(page);
        }
        resolver
    }

    fn index_page(&mut self, page: &PageRef) {
        if !page.is_page() {
            return;
        }
        let title = page.title.trim();
        if !title.is_empty() {
            let ids = Arc::make_mut(&mut self.by_title)
                .entry(title.to_owned())
                .or_default();
            if !ids.contains(&page.id) {
                ids.push(page.id.clone());
            }
        }
        for alias in &page.aliases {
            let alias = alias.trim();
            if alias.is_empty() {
                continue;
            }
            let ids = Arc::make_mut(&mut self.by_alias)
                .entry(alias.to_owned())
                .or_default();
            if !ids.contains(&page.id) {
                ids.push(page.id.clone());
            }
        }
    }

    fn unindex_page(&mut self, page: &PageRef) {
        if !page.is_page() {
            return;
        }
        let title = page.title.trim();
        if !title.is_empty() && self.by_title.contains_key(title) {
            remove_index_entry(Arc::make_mut(&mut self.by_title), title, &page.id);
        }
        for alias in &page.aliases {
            let alias = alias.trim();
            if alias.is_empty() {
                continue;
            }
            if self.by_alias.contains_key(alias) {
                remove_index_entry(Arc::make_mut(&mut self.by_alias), alias, &page.id);
            }
        }
    }

    fn upsert(&mut self, page: PageRef) {
        if let Some(old) = self.contents.get(&page.id).cloned() {
            if *old == page {
                return;
            }
            if old.is_page() == page.is_page()
                && old.title == page.title
                && old.aliases == page.aliases
            {
                Arc::make_mut(&mut self.contents).insert(page.id.clone(), Arc::new(page));
                return;
            }
            self.unindex_page(&old);
        }
        self.index_page(&page);
        Arc::make_mut(&mut self.contents).insert(page.id.clone(), Arc::new(page));
    }

    fn remove(&mut self, id: &str) -> Option<Arc<PageRef>> {
        if !self.contents.contains_key(id) {
            return None;
        }
        let old = Arc::make_mut(&mut self.contents).remove(id)?;
        self.unindex_page(&old);
        Some(old)
    }

    pub fn page(&self, id: &str) -> Option<&PageRef> {
        self.contents.get(id).map(|page| page.as_ref())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.contents.contains_key(id)
    }

    /// The unique existing target for an authored link, or `None` when it is
    /// missing or ambiguous.
    pub fn resolve(&self, authored: &str) -> Option<String> {
        let raw = authored.trim();
        if raw.is_empty() {
            return None;
        }
        // Preserve a literal title containing `|` or `#` before interpreting
        // them as a label/fragment separator.
        if (raw.contains('|') || raw.contains('#'))
            && let Some(ids) = self.by_title.get(raw)
        {
            return (ids.len() == 1).then(|| ids[0].clone());
        }
        let target = raw.split('|').next().unwrap_or(raw).trim();
        if let Some(id) = target.strip_prefix("id:") {
            let id = id.split('#').next().unwrap_or(id).trim();
            return self.lookup_id(id);
        }
        let base = target.split('#').next().unwrap_or(target).trim();
        if base.is_empty() {
            return None;
        }
        if let Some(id) = self.lookup_id(base) {
            return Some(id);
        }
        if let Some(ids) = self.by_title.get(base) {
            return (ids.len() == 1).then(|| ids[0].clone());
        }
        if let Some(ids) = self.by_alias.get(base) {
            return (ids.len() == 1).then(|| ids[0].clone());
        }
        None
    }

    /// All pages matching the resolution's name branch, ordered by creation
    /// time then Content ID. Empty when the target is missing.
    pub fn candidates(&self, authored: &str) -> Vec<String> {
        let raw = authored.trim();
        if raw.is_empty() {
            return Vec::new();
        }
        if (raw.contains('|') || raw.contains('#'))
            && let Some(ids) = self.by_title.get(raw)
        {
            return self.sorted_candidates(ids);
        }
        let target = raw.split('|').next().unwrap_or(raw).trim();
        if let Some(id) = target.strip_prefix("id:") {
            let id = id.split('#').next().unwrap_or(id).trim();
            return self.lookup_id(id).into_iter().collect();
        }
        let base = target.split('#').next().unwrap_or(target).trim();
        if base.is_empty() {
            return Vec::new();
        }
        if let Some(id) = self.lookup_id(base) {
            return vec![id];
        }
        if let Some(ids) = self.by_title.get(base) {
            return self.sorted_candidates(ids);
        }
        if let Some(ids) = self.by_alias.get(base) {
            return self.sorted_candidates(ids);
        }
        Vec::new()
    }

    /// The title of an authored link that names no existing page and is not
    /// ambiguous, so it can stand in the link graph as a shared uncreated
    /// reference. Canonical `id:` links never become a creatable title node.
    pub fn missing_title(&self, authored: &str) -> Option<String> {
        let raw = authored.trim();
        if raw.is_empty() {
            return None;
        }
        let target = raw.split('|').next().unwrap_or(raw).trim();
        if target.starts_with("id:") {
            return None;
        }
        let base = target.split('#').next().unwrap_or(target).trim();
        if base.is_empty() || self.lookup_id(base).is_some() {
            return None;
        }
        if is_content_id(base) {
            return None;
        }
        if (raw.contains('|') || raw.contains('#')) && self.by_title.contains_key(raw) {
            return None;
        }
        if self.by_title.contains_key(base) || self.by_alias.contains_key(base) {
            return None;
        }
        Some(base.to_owned())
    }

    /// Resolve to an existing Content ID or a `missing:<title>` node key.
    pub fn resolve_node(&self, authored: &str) -> Option<String> {
        if let Some(id) = self.resolve(authored) {
            return Some(id);
        }
        self.missing_title(authored)
            .map(|title| missing_node_key(&title))
    }

    /// Number of ordinary pages carrying exactly `title`.
    pub fn title_count(&self, title: &str) -> usize {
        self.by_title.get(title.trim()).map_or(0, Vec::len)
    }

    /// Ordinary pages carrying exactly `title`, ordered by creation time then
    /// Content ID (D-58).
    pub fn title_candidates(&self, title: &str) -> Vec<String> {
        self.by_title
            .get(title.trim())
            .map(|ids| self.sorted_candidates(ids))
            .unwrap_or_default()
    }

    /// Pages carrying exactly `alias`, in D-58 order.
    pub fn alias_candidates(&self, alias: &str) -> Vec<String> {
        self.by_alias
            .get(alias.trim())
            .map(|ids| self.sorted_candidates(ids))
            .unwrap_or_default()
    }

    fn sorted_candidates(&self, ids: &[String]) -> Vec<String> {
        let mut ids = ids.to_vec();
        ids.sort_by(|left, right| {
            let left_created = self.contents.get(left).map_or(0, |page| page.created_at);
            let right_created = self.contents.get(right).map_or(0, |page| page.created_at);
            compare_same_title_candidates(left_created, left, right_created, right)
        });
        ids
    }

    fn lookup_id(&self, id: &str) -> Option<String> {
        if self.contents.contains_key(id) {
            return Some(id.to_owned());
        }
        if is_content_id(id) {
            let lower = id.to_ascii_lowercase();
            if self.contents.contains_key(&lower) {
                return Some(lower);
            }
        }
        None
    }
}

fn is_content_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn remove_index_entry(index: &mut BTreeMap<String, Vec<String>>, key: &str, id: &str) {
    let empty = if let Some(ids) = index.get_mut(key) {
        ids.retain(|candidate| candidate != id);
        ids.is_empty()
    } else {
        false
    };
    if empty {
        index.remove(key);
    }
}

fn set_map_value<K, V>(map: &mut Arc<BTreeMap<K, V>>, key: K, value: V)
where
    K: Ord + Clone,
    V: PartialEq + Clone,
{
    if map.get(&key) == Some(&value) {
        return;
    }
    Arc::make_mut(map).insert(key, value);
}

fn add_sender(map: &mut Arc<BTreeMap<String, Vec<String>>>, target: String, id: &str) {
    let present = map
        .get(&target)
        .is_some_and(|senders| senders.iter().any(|sender| sender == id));
    if present {
        return;
    }
    Arc::make_mut(map)
        .entry(target)
        .or_default()
        .push(id.to_owned());
}

fn remove_sender_from(map: &mut Arc<BTreeMap<String, Vec<String>>>, target: &str, id: &str) {
    let present = map
        .get(target)
        .is_some_and(|senders| senders.iter().any(|sender| sender == id));
    if !present {
        return;
    }
    let map = Arc::make_mut(map);
    let empty = if let Some(senders) = map.get_mut(target) {
        senders.retain(|sender| sender != id);
        senders.is_empty()
    } else {
        false
    };
    if empty {
        map.remove(target);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    pub page: String,
    pub via: String,
    pub weight: usize,
}

/// Sections selectable by the unified `wiki/links` query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkQuerySection {
    Outgoing,
    Backlinks,
    TwoHop,
}

/// One resolved node returned by [`LinkGraph::query_links`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkQueryNode {
    /// Content ID for an existing Content, or `missing:<title>`.
    pub key: String,
    /// Existing Content ID, or `None` for an uncreated title node.
    pub id: Option<String>,
    pub title: String,
    pub content_type: Option<String>,
    pub missing: bool,
}

/// One deduplicated 2-hop route with its representative `via`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkQueryHop {
    pub via: LinkQueryNode,
    pub target: LinkQueryNode,
    /// Number of distinct `via` nodes reaching `target`.
    pub weight: usize,
}

/// One requested section after applying `limit`, keeping the pre-truncation
/// count in `total`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkQueryPage<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub truncated: bool,
}

impl<T> LinkQueryPage<T> {
    fn new(mut items: Vec<T>, limit: usize) -> Self {
        let total = items.len();
        let truncated = total > limit;
        if truncated {
            items.truncate(limit);
        }
        Self {
            items,
            total,
            truncated,
        }
    }
}

/// The deterministic result of one unified link query. Unrequested sections
/// are `None`; requested sections are always present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkQueryResult {
    pub outgoing: Option<LinkQueryPage<LinkQueryNode>>,
    pub backlinks: Option<LinkQueryPage<LinkQueryNode>>,
    pub two_hop: Option<LinkQueryPage<LinkQueryHop>>,
}

/// Resolved node adjacency used by the shared undirected 2-hop rule.
///
/// Nodes are page ids or uncreated-title keys (`missing:<title>`); every
/// returned neighbor is already resolved. Callers that index raw titles can
/// implement the same trait over their own node keys.
pub trait TwoHopGraph {
    /// Nodes reached by outgoing links from `node`.
    fn outgoing_nodes(&self, node: &str) -> &[String];
    /// Nodes whose links point at `node`.
    fn incoming_nodes(&self, node: &str) -> &[String];
}

/// Undirected 2-hop neighbors shared by Android, the server and the desktop.
///
/// For the target node `id`, `N1 = out(id) ∪ in(id)`. Every node reachable
/// from a member of `N1` through `out(v) ∪ in(v)` is a candidate, except `id`
/// itself and the direct neighbors in `N1`. An uncreated-title node is an
/// ordinary node, so it can be either a `via` or a result.
///
/// The result has one entry per reached node. `via` is the smallest `via` node
/// in key order, `weight` is the number of distinct `via` nodes reaching it,
/// and entries are ordered by `via` then `page` so the order is deterministic.
pub fn undirected_two_hop<G: TwoHopGraph + ?Sized>(graph: &G, id: &str) -> Vec<Related> {
    let mut direct: BTreeSet<&str> = BTreeSet::new();
    for node in graph
        .outgoing_nodes(id)
        .iter()
        .chain(graph.incoming_nodes(id))
    {
        if node != id {
            direct.insert(node.as_str());
        }
    }
    let mut weight: BTreeMap<String, usize> = BTreeMap::new();
    let mut via: BTreeMap<String, String> = BTreeMap::new();
    for first in &direct {
        let mut second: BTreeSet<&str> = BTreeSet::new();
        for node in graph
            .outgoing_nodes(first)
            .iter()
            .chain(graph.incoming_nodes(first))
        {
            second.insert(node.as_str());
        }
        for target in second {
            if target == id || direct.contains(target) {
                continue;
            }
            *weight.entry(target.to_owned()).or_default() += 1;
            via.entry(target.to_owned())
                .or_insert_with(|| (*first).to_owned());
        }
    }
    let mut related: Vec<Related> = weight
        .into_iter()
        .map(|(page, weight)| Related {
            via: via.get(&page).cloned().unwrap_or_default(),
            page,
            weight,
        })
        .collect();
    related.sort_by(|a, b| a.via.cmp(&b.via).then_with(|| a.page.cmp(&b.page)));
    related
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkAtom {
    raw: String,
    embed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ParsedPage {
    links: Vec<LinkAtom>,
    /// Resolution keys this page's links query. A change to the resolver index
    /// for one of these keys requires resolving this page again, without
    /// parsing its body again.
    keys: BTreeSet<String>,
}

impl ParsedPage {
    fn new(body: &str) -> Self {
        let mut links = Vec::new();
        let mut keys = BTreeSet::new();
        for link in parse_links(body) {
            let raw = link.raw;
            add_query_keys(&raw, &mut keys);
            links.push(LinkAtom {
                raw,
                embed: link.embed,
            });
        }
        Self { links, keys }
    }
}

fn add_query_keys(raw: &str, keys: &mut BTreeSet<String>) {
    let raw = raw.trim();
    if raw.is_empty() {
        return;
    }
    // `resolve` and `missing_title` may check the unsplit authored body first
    // when it contains a label or fragment separator.
    keys.insert(raw.to_owned());
    let target = raw.split('|').next().unwrap_or(raw).trim();
    if let Some(id) = target.strip_prefix("id:") {
        let id = id.split('#').next().unwrap_or(id).trim();
        add_id_keys(id, keys);
        return;
    }
    let base = target.split('#').next().unwrap_or(target).trim();
    if base.is_empty() {
        return;
    }
    keys.insert(base.to_owned());
    add_id_keys(base, keys);
}

fn add_id_keys(id: &str, keys: &mut BTreeSet<String>) {
    if id.is_empty() {
        return;
    }
    keys.insert(id.to_owned());
    if is_content_id(id) {
        keys.insert(id.to_ascii_lowercase());
    }
}

fn membership_keys(page: &PageRef) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    keys.insert(page.id.clone());
    if page.is_page() {
        let title = page.title.trim();
        if !title.is_empty() {
            keys.insert(title.to_owned());
        }
        for alias in &page.aliases {
            let alias = alias.trim();
            if !alias.is_empty() {
                keys.insert(alias.to_owned());
            }
        }
    }
    keys
}

#[derive(Debug, Clone, Default)]
pub struct LinkGraph {
    resolver: LinkResolver,
    /// Authored link bodies in source order (non-embed), used by the editors to
    /// show unresolved and ambiguous links.
    outgoing_raw: Arc<BTreeMap<String, Vec<String>>>,
    /// Distinct outgoing links that resolve to existing Content, in first-link
    /// order. Self-links are included, matching the server's `links.outgoing`.
    outgoing: Arc<BTreeMap<String, Vec<String>>>,
    /// Every resolved outgoing target including uncreated `missing:` nodes,
    /// used by undirected 2-hop routes.
    edges: Arc<BTreeMap<String, Vec<String>>>,
    /// Distinct existing senders; self-links are never backlinks.
    incoming: Arc<BTreeMap<String, Vec<String>>>,
    /// Every sender including links to uncreated nodes.
    incoming_all: Arc<BTreeMap<String, Vec<String>>>,
    /// First embedded attachment per page.
    thumbnails: Arc<BTreeMap<String, String>>,
    /// Parsed link source for each page body. Shared between snapshots so an
    /// incremental update never re-parses an unchanged body.
    parsed: Arc<BTreeMap<String, Arc<ParsedPage>>>,
    /// Authored resolution key -> source pages that query it.
    dependents: Arc<BTreeMap<String, BTreeSet<String>>>,
}

impl LinkGraph {
    pub fn new(pages: Vec<PageRef>, bodies: &BTreeMap<String, String>) -> Self {
        let resolver = LinkResolver::new(pages);
        let mut dependents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut parsed: BTreeMap<String, Arc<ParsedPage>> = BTreeMap::new();
        for (id, body) in bodies {
            let parsed_page = Arc::new(ParsedPage::new(body));
            for key in &parsed_page.keys {
                dependents
                    .entry(key.clone())
                    .or_default()
                    .insert(id.clone());
            }
            parsed.insert(id.clone(), parsed_page);
        }
        let mut graph = Self {
            resolver,
            parsed: Arc::new(parsed),
            dependents: Arc::new(dependents),
            ..Self::default()
        };
        let ids: Vec<String> = bodies.keys().cloned().collect();
        for id in ids {
            graph.resolve_and_store_source(&id);
        }
        graph.sort_all_incoming();
        graph
    }

    /// Apply page upserts and removals to an immutable snapshot and return the
    /// new snapshot. Only updated page bodies are parsed again; unchanged
    /// parsed links are shared with `self`.
    pub fn apply_delta(&self, upserted: Vec<PageUpdate>, removed: Vec<String>) -> Self {
        let mut next = self.clone();
        next.apply_delta_in_place(upserted, removed);
        next
    }

    fn apply_delta_in_place(&mut self, upserted: Vec<PageUpdate>, removed: Vec<String>) {
        let mut updates = BTreeMap::new();
        for update in upserted {
            updates.insert(update.page.id.clone(), update);
        }
        let removed: BTreeSet<String> = removed
            .into_iter()
            .filter(|id| !updates.contains_key(id))
            .collect();
        if updates.is_empty() && removed.is_empty() {
            return;
        }

        let mut dirty_keys = BTreeSet::new();
        let mut dirty_sources = BTreeSet::new();
        dirty_sources.extend(removed.iter().cloned());

        for id in &removed {
            if let Some(old) = self.resolver.page(id) {
                dirty_keys.extend(membership_keys(old));
            }
        }
        for (id, update) in &updates {
            let new_page = &update.page;
            if let Some(old) = self.resolver.page(id) {
                for key in membership_keys(old).symmetric_difference(&membership_keys(new_page)) {
                    dirty_keys.insert(key.clone());
                }
                // The target's content type decides whether an embed resolves
                // to an attachment thumbnail, even when the ID lookup itself
                // still resolves to the same page.
                if old.content_type != new_page.content_type {
                    dirty_keys.insert(id.clone());
                }
            } else {
                dirty_keys.extend(membership_keys(new_page));
            }
        }
        for key in &dirty_keys {
            if let Some(sources) = self.dependents.get(key) {
                dirty_sources.extend(sources.iter().cloned());
            }
        }

        for id in &removed {
            if let Some(old) = self.parsed.get(id).cloned() {
                Arc::make_mut(&mut self.parsed).remove(id);
                self.detach_dependencies(id, &old.keys);
            }
        }
        let mut metadata_sources = BTreeSet::new();
        for (id, update) in &updates {
            let parsed = Arc::new(ParsedPage::new(&update.body));
            let old = self.parsed.get(id).cloned();
            let links_changed = old.as_ref().is_none_or(|old| old.links != parsed.links);
            let keys_changed = old.as_ref().is_none_or(|old| old.keys != parsed.keys);
            if keys_changed {
                if let Some(old) = &old {
                    self.detach_dependencies(id, &old.keys);
                }
                self.attach_dependencies(id, &parsed.keys);
            }
            Arc::make_mut(&mut self.parsed).insert(id.clone(), parsed.clone());
            if old.is_none()
                || links_changed
                || parsed.keys.iter().any(|key| dirty_keys.contains(key))
            {
                dirty_sources.insert(id.clone());
            } else {
                metadata_sources.insert(id.clone());
            }
        }

        for id in &removed {
            self.resolver.remove(id);
        }
        for update in updates.values() {
            self.resolver.upsert(update.page.clone());
        }

        let mut touched_targets = BTreeSet::new();
        // A metadata-only update keeps the same outgoing links, but its
        // `updated_at` still orders incoming lists where it is a sender.
        for id in &metadata_sources {
            if let Some(edges) = self.edges.get(id) {
                touched_targets.extend(edges.iter().cloned());
            }
        }
        for id in &dirty_sources {
            touched_targets.extend(self.remove_source_contributions(id));
        }
        for id in &dirty_sources {
            if self.parsed.contains_key(id) {
                self.resolve_and_store_source(id);
                if let Some(edges) = self.edges.get(id) {
                    touched_targets.extend(edges.iter().cloned());
                }
            }
        }
        self.sort_incoming_targets(&touched_targets);
    }

    fn attach_dependencies(&mut self, id: &str, keys: &BTreeSet<String>) {
        if keys.is_empty() {
            return;
        }
        let dependents = Arc::make_mut(&mut self.dependents);
        for key in keys {
            dependents
                .entry(key.clone())
                .or_default()
                .insert(id.to_owned());
        }
    }

    fn detach_dependencies(&mut self, id: &str, keys: &BTreeSet<String>) {
        if keys.is_empty() {
            return;
        }
        let dependents = Arc::make_mut(&mut self.dependents);
        for key in keys {
            let empty = if let Some(sources) = dependents.get_mut(key) {
                sources.remove(id);
                sources.is_empty()
            } else {
                false
            };
            if empty {
                dependents.remove(key);
            }
        }
    }

    fn remove_source_contributions(&mut self, id: &str) -> BTreeSet<String> {
        let mut touched = BTreeSet::new();
        if let Some(edges) = self.edges.get(id).cloned() {
            Arc::make_mut(&mut self.edges).remove(id);
            for target in edges {
                touched.insert(target.clone());
                remove_sender_from(&mut self.incoming, &target, id);
                remove_sender_from(&mut self.incoming_all, &target, id);
            }
        }
        if self.outgoing_raw.contains_key(id) {
            Arc::make_mut(&mut self.outgoing_raw).remove(id);
        }
        if self.outgoing.contains_key(id) {
            Arc::make_mut(&mut self.outgoing).remove(id);
        }
        if self.thumbnails.contains_key(id) {
            Arc::make_mut(&mut self.thumbnails).remove(id);
        }
        touched
    }

    fn resolve_and_store_source(&mut self, id: &str) {
        let Some(parsed) = self.parsed.get(id).cloned() else {
            return;
        };
        let mut raw_links = Vec::new();
        let mut outgoing = Vec::new();
        let mut edges = Vec::new();
        let mut thumbnail = None;
        for link in &parsed.links {
            if link.embed {
                if thumbnail.is_none()
                    && let Some(target) = self.resolver.resolve(&link.raw)
                    && self
                        .resolver
                        .page(&target)
                        .is_some_and(|page| page.content_type == "attachment")
                {
                    thumbnail = Some(target);
                }
                continue;
            }
            raw_links.push(link.raw.clone());
            let Some(target) = self.resolver.resolve_node(&link.raw) else {
                continue;
            };
            if !edges.contains(&target) {
                edges.push(target.clone());
            }
            if !target.starts_with("missing:") && !outgoing.contains(&target) {
                outgoing.push(target.clone());
            }
        }
        set_map_value(&mut self.outgoing_raw, id.to_owned(), raw_links);
        set_map_value(&mut self.outgoing, id.to_owned(), outgoing);
        set_map_value(&mut self.edges, id.to_owned(), edges.clone());
        if let Some(target) = thumbnail {
            set_map_value(&mut self.thumbnails, id.to_owned(), target);
        } else if self.thumbnails.contains_key(id) {
            Arc::make_mut(&mut self.thumbnails).remove(id);
        }
        for target in edges {
            if target == id {
                continue;
            }
            if !target.starts_with("missing:") {
                add_sender(&mut self.incoming, target.clone(), id);
            }
            add_sender(&mut self.incoming_all, target, id);
        }
    }

    fn sort_all_incoming(&mut self) {
        let targets: BTreeSet<String> = self
            .incoming
            .keys()
            .chain(self.incoming_all.keys())
            .cloned()
            .collect();
        self.sort_incoming_targets(&targets);
    }

    fn sort_incoming_targets(&mut self, targets: &BTreeSet<String>) {
        for target in targets {
            let sorted = self.incoming.get(target).map(|senders| {
                let mut sorted = senders.clone();
                sorted.sort_by(|left, right| {
                    let left_updated = self.resolver.page(left).map_or(0, |page| page.updated_at);
                    let right_updated = self.resolver.page(right).map_or(0, |page| page.updated_at);
                    right_updated
                        .cmp(&left_updated)
                        .then_with(|| left.cmp(right))
                });
                sorted
            });
            if let Some(sorted) = sorted
                && self.incoming.get(target) != Some(&sorted)
            {
                Arc::make_mut(&mut self.incoming).insert(target.clone(), sorted);
            }
            let sorted = self.incoming_all.get(target).map(|senders| {
                let mut sorted = senders.clone();
                sorted.sort();
                sorted
            });
            if let Some(sorted) = sorted
                && self.incoming_all.get(target) != Some(&sorted)
            {
                Arc::make_mut(&mut self.incoming_all).insert(target.clone(), sorted);
            }
        }
    }

    pub fn resolver(&self) -> &LinkResolver {
        &self.resolver
    }

    pub fn page(&self, id: &str) -> Option<&PageRef> {
        self.resolver.page(id)
    }

    /// Resolve an authored link to an existing Content ID.
    pub fn resolve(&self, authored: &str) -> Option<String> {
        self.resolver.resolve(authored)
    }

    /// Matching pages for the resolution's name branch in D-58 order.
    pub fn candidates(&self, authored: &str) -> Vec<String> {
        self.resolver.candidates(authored)
    }

    /// Resolve a link to an existing page id or to the stable key of an
    /// uncreated non-ambiguous title (`missing:<title>`).
    pub fn resolve_node(&self, authored: &str) -> Option<String> {
        self.resolver.resolve_node(authored)
    }

    pub fn missing_title(&self, authored: &str) -> Option<String> {
        self.resolver.missing_title(authored)
    }

    pub fn title_count(&self, title: &str) -> usize {
        self.resolver.title_count(title)
    }

    /// Ordinary pages carrying exactly `title`, oldest creation first then
    /// Content ID (D-58).
    pub fn title_candidates(&self, title: &str) -> Vec<String> {
        self.resolver.title_candidates(title)
    }

    /// Backwards-readable alias for [`LinkGraph::title_candidates`].
    pub fn pages_with_title(&self, title: &str) -> Vec<String> {
        self.title_candidates(title)
    }

    pub fn alias_candidates(&self, alias: &str) -> Vec<String> {
        self.resolver.alias_candidates(alias)
    }

    /// Authored, non-embed link bodies from the page, in source order.
    pub fn links_of(&self, id: &str) -> Vec<String> {
        self.outgoing_raw.get(id).cloned().unwrap_or_default()
    }

    /// Distinct outgoing links that resolve to existing Content, in first-link
    /// order. A self-link is included.
    pub fn outgoing(&self, id: &str) -> &[String] {
        self.outgoing.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Resolved targets including uncreated `missing:` nodes, in first-link
    /// order. This is the edge list used by undirected 2-hop routes.
    pub fn targets_of(&self, id: &str) -> &[String] {
        self.edges.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Distinct senders that link to `id`, ordered by most recently updated
    /// sender then Content ID. A page is never its own backlink.
    pub fn backlinks(&self, id: &str) -> &[String] {
        self.incoming.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The first attachment this page embeds, if any.
    pub fn thumbnail(&self, id: &str) -> Option<&str> {
        self.thumbnails.get(id).map(String::as_str)
    }

    pub fn two_hop(&self, id: &str) -> Vec<crate::TwoHopLink> {
        undirected_two_hop(self, id)
            .into_iter()
            .map(|entry| crate::TwoHopLink {
                via: entry.via,
                target: entry.page,
            })
            .collect()
    }

    fn node_title(&self, node: &str) -> String {
        self.resolver
            .page(node)
            .map(|page| page.title.clone())
            .or_else(|| node.strip_prefix("missing:").map(str::to_owned))
            .unwrap_or_else(|| node.to_owned())
    }

    fn node_updated_at(&self, node: &str) -> i64 {
        self.resolver.page(node).map_or(0, |page| page.updated_at)
    }

    pub fn related(&self, id: &str, limit: usize) -> Vec<Related> {
        let mut related: Vec<Related> = undirected_two_hop(self, id)
            .into_iter()
            .filter(|entry| {
                self.resolver.contains(&entry.page) || entry.page.starts_with("missing:")
            })
            .collect();
        related.sort_by(|a, b| {
            b.weight
                .cmp(&a.weight)
                .then_with(|| {
                    self.node_updated_at(&b.page)
                        .cmp(&self.node_updated_at(&a.page))
                })
                .then_with(|| self.node_title(&a.page).cmp(&self.node_title(&b.page)))
                .then_with(|| a.page.cmp(&b.page))
        });
        related.truncate(limit);
        related
    }

    /// Unified deterministic link query shared by `wiki/links`.
    ///
    /// - `outgoing` keeps resolved existing targets in first-link order,
    ///   including a self-link.
    /// - `backlinks` keeps resolved existing senders, excluding a self-link,
    ///   ordered by title then Content ID.
    /// - `two_hop` excludes the root and its direct `out ∪ in` neighbors and
    ///   includes uncreated `missing:<title>` nodes as either `via` or target.
    ///   Entries are deduplicated per target with the distinct-`via` count in
    ///   `weight` and the smallest `via` key as representative, ordered by
    ///   weight descending, `via` key, target title, then target key.
    ///
    /// The result never depends on `updated_at`, so reordering metadata cannot
    /// reorder the output.
    pub fn query_links(
        &self,
        id: &str,
        include: &[LinkQuerySection],
        limit: usize,
    ) -> LinkQueryResult {
        let wants = |section| include.contains(&section);
        let node = |key: &str| self.query_node(key);
        let outgoing = wants(LinkQuerySection::Outgoing).then(|| {
            let items = self
                .outgoing(id)
                .iter()
                .map(|target| node(target))
                .collect::<Vec<_>>();
            LinkQueryPage::new(items, limit)
        });
        let backlinks = wants(LinkQuerySection::Backlinks).then(|| {
            let mut items = self
                .incoming
                .get(id)
                .map(|senders| {
                    senders
                        .iter()
                        .filter(|sender| sender.as_str() != id)
                        .filter(|sender| self.resolver.contains(sender))
                        .map(|sender| node(sender))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            items.sort_by(|left, right| {
                left.title
                    .cmp(&right.title)
                    .then_with(|| left.key.cmp(&right.key))
            });
            LinkQueryPage::new(items, limit)
        });
        let two_hop = wants(LinkQuerySection::TwoHop).then(|| {
            let mut items = undirected_two_hop(self, id)
                .into_iter()
                .filter(|entry| {
                    self.resolver.contains(&entry.page) || entry.page.starts_with("missing:")
                })
                .map(|entry| LinkQueryHop {
                    via: node(&entry.via),
                    target: node(&entry.page),
                    weight: entry.weight,
                })
                .collect::<Vec<_>>();
            items.sort_by(|left, right| {
                right
                    .weight
                    .cmp(&left.weight)
                    .then_with(|| left.via.key.cmp(&right.via.key))
                    .then_with(|| left.target.title.cmp(&right.target.title))
                    .then_with(|| left.target.key.cmp(&right.target.key))
            });
            LinkQueryPage::new(items, limit)
        });
        LinkQueryResult {
            outgoing,
            backlinks,
            two_hop,
        }
    }

    fn query_node(&self, key: &str) -> LinkQueryNode {
        match self.resolver.page(key) {
            Some(page) => LinkQueryNode {
                key: key.to_owned(),
                id: Some(page.id.clone()),
                title: page.title.clone(),
                content_type: Some(page.content_type.clone()),
                missing: false,
            },
            None => LinkQueryNode {
                key: key.to_owned(),
                id: None,
                title: key.strip_prefix("missing:").unwrap_or(key).to_owned(),
                content_type: None,
                missing: key.starts_with("missing:"),
            },
        }
    }
}

impl TwoHopGraph for LinkGraph {
    fn outgoing_nodes(&self, node: &str) -> &[String] {
        self.targets_of(node)
    }

    fn incoming_nodes(&self, node: &str) -> &[String] {
        self.incoming_all
            .get(node)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, title: &str) -> PageRef {
        PageRef {
            id: id.to_owned(),
            title: title.to_owned(),
            updated_at: 0,
            aliases: Vec::new(),
            content_type: "page".to_owned(),
            created_at: 0,
        }
    }

    fn aliased(id: &str, title: &str, aliases: &[&str]) -> PageRef {
        PageRef {
            aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
            ..page(id, title)
        }
    }

    fn typed(id: &str, title: &str, content_type: &str) -> PageRef {
        PageRef {
            content_type: content_type.to_owned(),
            ..page(id, title)
        }
    }

    fn graph(pages: &[(&str, &str)], bodies: &[(&str, &str)]) -> LinkGraph {
        let pages = pages.iter().map(|(id, title)| page(id, title)).collect();
        let bodies = bodies
            .iter()
            .map(|(id, body)| ((*id).to_owned(), (*body).to_owned()))
            .collect();
        LinkGraph::new(pages, &bodies)
    }

    #[test]
    fn resolves_titles_ids_and_ambiguity() {
        let pages = vec![
            page("a", "A"),
            page("b", "B"),
            page("c", "Same"),
            page("d", "Same"),
        ];
        let bodies = BTreeMap::from([
            ("a".to_owned(), "[[B]] [[id:b|bee]] [[Same]]".to_owned()),
            ("b".to_owned(), "[[A]]".to_owned()),
        ]);
        let graph = LinkGraph::new(pages, &bodies);
        assert_eq!(graph.resolve("B").as_deref(), Some("b"));
        assert_eq!(graph.resolve("id:b|bee").as_deref(), Some("b"));
        assert_eq!(graph.resolve("Same"), None);
        assert_eq!(graph.title_count("Same"), 2);
        assert_eq!(graph.links_of("a"), vec!["B", "id:b|bee", "Same"]);
        assert_eq!(graph.backlinks("a"), vec!["b"]);
    }

    #[test]
    fn resolves_aliases_and_bare_content_ids_with_ambiguity() {
        let mut target = aliased("t", "Target", &["別名", "共有"]);
        target.updated_at = 10;
        target.created_at = 1;
        let mut other = aliased("o", "Other", &["共有"]);
        other.created_at = 2;
        let pages = vec![target, other];
        let bodies = BTreeMap::from([
            (
                "a".to_owned(),
                "[[別名]] [[t]] [[id:t]] [[共有]]".to_owned(),
            ),
            ("b".to_owned(), "[[別名]]".to_owned()),
        ]);
        let graph = LinkGraph::new(pages, &bodies);
        assert_eq!(graph.resolve("別名").as_deref(), Some("t"));
        assert_eq!(graph.resolve("t").as_deref(), Some("t"));
        assert_eq!(graph.resolve("id:t").as_deref(), Some("t"));
        assert_eq!(graph.resolve("共有"), None);
        assert_eq!(graph.candidates("共有"), vec!["t", "o"]);
        assert_eq!(graph.backlinks("t"), vec!["a", "b"]);
        assert_eq!(graph.outgoing("a"), vec!["t"]);
        assert_eq!(graph.resolve_node("別名").as_deref(), Some("t"));
        assert_eq!(graph.resolve_node("共有"), None);
    }

    #[test]
    fn title_and_alias_indexes_only_include_ordinary_pages() {
        let snippet_with_alias = PageRef {
            content_type: "snippet".to_owned(),
            ..aliased("s-alias", "Snippet alias", &["Shared"])
        };
        let snippet_only = PageRef {
            content_type: "snippet".to_owned(),
            ..page("snippet-only", "Snippet only")
        };
        let pages = vec![
            page("p", "Ninja"),
            typed("s", "Ninja", "snippet"),
            typed("i", "Image", "attachment"),
            page("p3", "Snippet alias"),
            typed("s2", "Snippet alias", "snippet"),
            aliased("p2", "Page alias", &["Shared"]),
            snippet_with_alias,
            snippet_only,
        ];
        let bodies = BTreeMap::from([
            (
                "source".to_owned(),
                "[[Ninja]] [[Snippet alias]] [[Image]] [[Shared]] [[Snippet only]]".to_owned(),
            ),
            ("target".to_owned(), "".to_owned()),
        ]);
        let graph = LinkGraph::new(pages, &bodies);
        assert_eq!(graph.resolve("Ninja").as_deref(), Some("p"));
        assert_eq!(graph.resolve("Snippet alias").as_deref(), Some("p3"));
        assert_eq!(graph.resolve("Image"), None);
        assert_eq!(
            graph.resolve_node("Image").as_deref(),
            Some("missing:Image")
        );
        assert_eq!(graph.resolve("s").as_deref(), Some("s"));
        assert_eq!(graph.resolve("Shared").as_deref(), Some("p2"));
        assert_eq!(graph.resolve("Snippet only"), None);
        assert_eq!(
            graph.resolve_node("Snippet only"),
            Some("missing:Snippet only".to_owned())
        );
        assert_eq!(graph.resolve_node("Snippet alias"), Some("p3".to_owned()));
        assert_eq!(
            graph.resolve("snippet-only").as_deref(),
            Some("snippet-only")
        );
        assert_eq!(graph.outgoing("source"), vec!["p", "p3", "p2"]);
    }

    #[test]
    fn same_title_candidates_are_oldest_first_then_content_id() {
        let mut first = page("b", "Same");
        first.created_at = 100;
        let mut second = page("a", "Same");
        second.created_at = 100;
        let mut third = page("c", "Same");
        third.created_at = 50;
        let pages = vec![first, second, third];
        let graph = LinkGraph::new(pages, &BTreeMap::new());
        assert_eq!(graph.title_count("Same"), 3);
        assert_eq!(graph.title_candidates("Same"), vec!["c", "a", "b"]);
        assert_eq!(graph.resolve("Same"), None);
    }

    #[test]
    fn related_includes_shared_missing_titles_and_missing_targets() {
        let pages = vec![page("a", "A"), page("b", "B"), page("c", "C")];
        let bodies = BTreeMap::from([
            ("a".to_owned(), "[[Ghost]]".to_owned()),
            ("b".to_owned(), "[[Ghost]]".to_owned()),
            ("c".to_owned(), "[[A]] [[Fresh]]".to_owned()),
        ]);
        let graph = LinkGraph::new(pages, &bodies);
        let related = graph.related("a", 10);
        let shared = related
            .iter()
            .find(|entry| entry.page == "b")
            .expect("the other page referencing the missing title");
        assert_eq!(shared.via, "missing:Ghost");
        let fresh = related
            .iter()
            .find(|entry| entry.page == "missing:Fresh")
            .expect("a missing target through a backlink");
        assert_eq!(fresh.via, "c");
    }

    #[test]
    fn related_is_two_hops() {
        let pages = vec![page("a", "A"), page("b", "B"), page("c", "C")];
        let bodies = BTreeMap::from([
            ("a".to_owned(), "[[B]]".to_owned()),
            ("b".to_owned(), "[[C]]".to_owned()),
        ]);
        let graph = LinkGraph::new(pages, &bodies);
        let related = graph.related("a", 10);
        assert_eq!(related.len(), 1);
        assert_eq!(related[0].page, "c");
        assert_eq!(related[0].via, "b");
        assert_eq!(
            graph.two_hop("a"),
            vec![crate::TwoHopLink {
                via: "b".to_owned(),
                target: "c".to_owned(),
            }]
        );
    }

    #[test]
    fn related_matches_the_survey_example() {
        let graph = graph(
            &[
                ("example", "例1"),
                ("merge", "Merge"),
                ("p1", "P1"),
                ("p2", "P2"),
                ("p3", "P3"),
                ("obs1", "Obsidian"),
                ("obs2", "Obsidian"),
            ],
            &[
                ("example", "[[Obsidian]]から[[Merge]]してきた[[Content]]"),
                ("merge", "[[P1]] [[P2]] [[P3]]"),
            ],
        );

        let example = graph.related("example", 10);
        let reached: Vec<(&str, &str)> = example
            .iter()
            .map(|entry| (entry.via.as_str(), entry.page.as_str()))
            .collect();
        assert_eq!(
            reached,
            vec![("merge", "p1"), ("merge", "p2"), ("merge", "p3")],
            "all three pages linked from Merge are 2-hop from 例1 via Merge"
        );
        assert!(example.iter().all(|entry| entry.weight == 1));
        assert!(
            example
                .iter()
                .all(|entry| !entry.page.starts_with("obs") && entry.page != "missing:Obsidian"),
            "the two same-title Obsidian pages never resolve: {example:?}"
        );
        assert_eq!(graph.resolve("Obsidian"), None);
        assert_eq!(graph.title_count("Obsidian"), 2);
        assert!(graph.related("obs1", 10).is_empty());
        assert!(graph.related("obs2", 10).is_empty());

        let merge = graph.related("merge", 10);
        assert_eq!(merge.len(), 1);
        assert_eq!(merge[0].page, "missing:Content");
        assert_eq!(merge[0].via, "example");
        assert_eq!(merge[0].weight, 1);
    }

    #[test]
    fn related_is_undirected_for_all_four_directions_and_excludes_self_and_direct_neighbors() {
        let graph = graph(
            &[
                ("p", "P"),
                ("a", "A"),
                ("b", "B"),
                ("c1", "C1"),
                ("c2", "C2"),
                ("c3", "C3"),
                ("c4", "C4"),
                ("d", "D"),
            ],
            &[
                ("p", "[[A]] [[D]] [[P]]"),
                // out -> out (P -> A -> C1) and A is a direct neighbor.
                ("a", "[[C1]] [[D]] [[P]]"),
                // in -> out (B -> P, B -> C3).
                ("b", "[[P]] [[C3]]"),
                // out -> in (P -> A <- C2).
                ("c2", "[[A]]"),
                // in -> in (C4 -> B -> P).
                ("c4", "[[B]]"),
                ("d", "[[P]]"),
            ],
        );
        let related = graph.related("p", 20);
        let pairs: Vec<(&str, &str)> = related
            .iter()
            .map(|entry| (entry.via.as_str(), entry.page.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![("a", "c1"), ("a", "c2"), ("b", "c3"), ("b", "c4"),],
            "out -> out, out -> in, in -> out and in -> in are all 2-hop"
        );
        for excluded in ["p", "a", "b", "d"] {
            assert!(
                related.iter().all(|entry| entry.page != excluded),
                "self and direct neighbors are not 2-hop targets: {related:?}"
            );
        }
        assert!(related.iter().all(|entry| entry.via != "p"));
    }

    #[test]
    fn related_traverses_an_uncreated_title_as_via() {
        let graph = graph(&[("a", "A"), ("b", "B")], &[("a", "[[X]]"), ("b", "[[X]]")]);
        let related = graph.related("a", 10);
        assert_eq!(related.len(), 1);
        assert_eq!(related[0].page, "b");
        assert_eq!(related[0].via, "missing:X");
        assert_eq!(related[0].weight, 1);

        let reverse = graph.related("b", 10);
        assert_eq!(reverse.len(), 1);
        assert_eq!(reverse[0].page, "a");
        assert_eq!(reverse[0].via, "missing:X");
    }

    #[test]
    fn embeds_are_not_outgoing_links_backlinks_or_two_hop_edges() {
        let graph = graph(
            &[("a", "A"), ("b", "B"), ("c", "C"), ("d", "D")],
            &[("a", "[[B]] ![[C]]"), ("b", "[[A]]"), ("c", "[[D]]")],
        );

        assert_eq!(graph.links_of("a"), vec!["B"]);
        assert_eq!(graph.backlinks("b"), vec!["a"]);
        assert!(graph.backlinks("c").is_empty());
        assert!(
            graph
                .related("a", 10)
                .iter()
                .all(|entry| entry.page != "d" && entry.via != "c"),
            "the embedded page must not become a 2-hop route"
        );
    }

    fn assert_graphs_match(
        left: &LinkGraph,
        right: &LinkGraph,
        pages: &BTreeMap<String, PageRef>,
        bodies: &BTreeMap<String, String>,
    ) {
        assert_eq!(left.outgoing_raw, right.outgoing_raw);
        assert_eq!(left.outgoing, right.outgoing);
        assert_eq!(left.edges, right.edges);
        assert_eq!(left.incoming, right.incoming);
        assert_eq!(left.incoming_all, right.incoming_all);
        assert_eq!(left.thumbnails, right.thumbnails);

        let mut targets = BTreeSet::new();
        for page in pages.values() {
            targets.insert(page.id.clone());
            targets.insert(format!("id:{}", page.id));
            targets.insert(page.title.clone());
            targets.insert(format!("{}#fragment", page.title));
            targets.insert(format!("{}|label", page.title));
            for alias in &page.aliases {
                targets.insert(alias.clone());
                targets.insert(format!("{alias}|label"));
            }
            if is_content_id(&page.id) {
                targets.insert(page.id.to_ascii_uppercase());
                targets.insert(format!("id:{}", page.id.to_ascii_uppercase()));
            }
        }
        for body in bodies.values() {
            for link in parse_links(body) {
                targets.insert(link.raw.clone());
                targets.insert(link.target.clone());
            }
        }
        for fixed in [
            "",
            "Ghost",
            "Missing Title",
            "Same",
            "Shared",
            "Alias",
            "A|B",
            "A#fragment",
        ] {
            targets.insert(fixed.to_owned());
        }
        for target in &targets {
            assert_eq!(
                left.resolve(target),
                right.resolve(target),
                "resolve {target:?}"
            );
            assert_eq!(
                left.candidates(target),
                right.candidates(target),
                "candidates {target:?}"
            );
            assert_eq!(
                left.resolve_node(target),
                right.resolve_node(target),
                "resolve_node {target:?}"
            );
            assert_eq!(
                left.missing_title(target),
                right.missing_title(target),
                "missing_title {target:?}"
            );
        }
        for page in pages.values() {
            assert_eq!(
                left.title_count(&page.title),
                right.title_count(&page.title),
                "title_count {:?}",
                page.title
            );
            assert_eq!(
                left.title_candidates(&page.title),
                right.title_candidates(&page.title),
                "title_candidates {:?}",
                page.title
            );
            for alias in &page.aliases {
                assert_eq!(
                    left.alias_candidates(alias),
                    right.alias_candidates(alias),
                    "alias_candidates {alias:?}"
                );
            }
        }

        let mut nodes: BTreeSet<String> = pages.keys().cloned().collect();
        nodes.extend(bodies.keys().cloned());
        for edges in left.edges.values() {
            nodes.extend(edges.iter().cloned());
        }
        for target in left.incoming.keys() {
            nodes.insert(target.clone());
        }
        for target in left.incoming_all.keys() {
            nodes.insert(target.clone());
        }
        for node in &nodes {
            assert_eq!(
                left.links_of(node),
                right.links_of(node),
                "links_of {node:?}"
            );
            assert_eq!(
                left.outgoing(node),
                right.outgoing(node),
                "outgoing {node:?}"
            );
            assert_eq!(
                left.targets_of(node),
                right.targets_of(node),
                "targets_of {node:?}"
            );
            assert_eq!(
                left.backlinks(node),
                right.backlinks(node),
                "backlinks {node:?}"
            );
            assert_eq!(
                left.thumbnail(node),
                right.thumbnail(node),
                "thumbnail {node:?}"
            );
            assert_eq!(left.two_hop(node), right.two_hop(node), "two_hop {node:?}");
            assert_eq!(
                left.related(node, 1000),
                right.related(node, 1000),
                "related {node:?}"
            );
        }
    }

    fn random_body(state: &mut u64, tokens: &[String]) -> String {
        fn next(state: &mut u64) -> u64 {
            *state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *state >> 32
        }
        let count = (next(state) % 5) as usize;
        let mut parts = Vec::new();
        for _ in 0..count {
            parts.push(tokens[(next(state) as usize) % tokens.len()].as_str());
        }
        parts.join(" ")
    }

    #[test]
    fn delta_matches_full_rebuild_for_composite_sequence() {
        let hex_id = "a".repeat(64);
        let attachment_id = "b".repeat(64);
        let tokens = vec![
            "[[Alpha]]".to_owned(),
            "[[Alpha|label]]".to_owned(),
            "[[Alpha#section]]".to_owned(),
            "[[Beta]]".to_owned(),
            "[[Same]]".to_owned(),
            "[[Alias]]".to_owned(),
            "[[Shared]]".to_owned(),
            "[[id:p1]]".to_owned(),
            "[[p1]]".to_owned(),
            "[[id:attachment]]".to_owned(),
            "![[Image]]".to_owned(),
            "[[Ghost]]".to_owned(),
            "[[Missing Title]]".to_owned(),
            format!("[[{hex_id}]]"),
            format!("[[id:{hex_id}]]"),
            "`[[Code]]`".to_owned(),
        ];
        let mut state = 0x5eed_1234_u64;
        let mut pages: BTreeMap<String, PageRef> = BTreeMap::new();
        let mut bodies: BTreeMap<String, String> = BTreeMap::new();
        let mut delta_graph = LinkGraph::new(Vec::new(), &BTreeMap::new());
        let titles = ["Alpha", "Beta", "Same", "A|B", "Empty"];
        let aliases = ["Alias", "Shared", "別名"];
        let content_types = ["page", "page", "snippet", "attachment"];
        let ids = ["p1", "p2", "p3", hex_id.as_str(), attachment_id.as_str()];

        for step in 0..120_usize {
            let mut updates = Vec::new();
            let mut removed = Vec::new();
            let operations = if step % 7 == 0 { 2 } else { 1 };
            for _ in 0..operations {
                let id = ids[(state as usize) % ids.len()].to_owned();
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let remove = (state >> 32).is_multiple_of(4) && pages.contains_key(&id);
                if remove {
                    removed.push(id);
                    continue;
                }
                let title = titles[(state as usize) % titles.len()].to_owned();
                let mut page_aliases = Vec::new();
                if (state >> 8).is_multiple_of(2) {
                    page_aliases.push(aliases[(state as usize) % aliases.len()].to_owned());
                }
                if (state >> 12).is_multiple_of(3) {
                    page_aliases.push(aliases[(state as usize) % aliases.len()].to_owned());
                }
                let page = PageRef {
                    id: id.clone(),
                    title,
                    updated_at: ((state >> 16) % 50) as i64,
                    aliases: page_aliases,
                    content_type: content_types[((state >> 20) as usize) % content_types.len()]
                        .to_owned(),
                    created_at: ((state >> 24) % 100) as i64,
                };
                let body = random_body(&mut state, &tokens);
                pages.insert(id.clone(), page.clone());
                bodies.insert(id.clone(), body.clone());
                updates.push(PageUpdate { page, body });
            }
            for id in &removed {
                pages.remove(id);
                bodies.remove(id);
            }
            delta_graph = delta_graph.apply_delta(updates, removed);
            let full = LinkGraph::new(pages.values().cloned().collect(), &bodies);
            assert_graphs_match(&delta_graph, &full, &pages, &bodies);
        }
    }

    #[test]
    fn delta_updates_affected_sources_without_reparsing_unchanged_bodies() {
        let pages = BTreeMap::from([
            ("source".to_owned(), page("source", "Source")),
            ("target".to_owned(), page("target", "Target")),
        ]);
        let bodies = BTreeMap::from([
            ("source".to_owned(), "[[Target]] ![[Image]]".to_owned()),
            ("target".to_owned(), "[[Source]]".to_owned()),
        ]);
        let initial = LinkGraph::new(pages.values().cloned().collect(), &bodies);
        let parsed_source = initial.parsed.get("source").cloned().unwrap();
        let parsed_target = initial.parsed.get("target").cloned().unwrap();

        let updated = initial.apply_delta(
            vec![PageUpdate {
                page: typed("target", "Renamed", "page"),
                body: "[[Source]]".to_owned(),
            }],
            Vec::new(),
        );
        assert!(
            Arc::ptr_eq(&parsed_source, updated.parsed.get("source").unwrap()),
            "an unchanged source body must keep its parsed links"
        );
        assert!(
            !Arc::ptr_eq(&parsed_target, updated.parsed.get("target").unwrap()),
            "the updated target body is parsed again"
        );
        assert_eq!(updated.links_of("source"), vec!["Target"]);
        assert_eq!(updated.targets_of("source"), vec!["missing:Target"]);
        assert!(updated.backlinks("target").is_empty());
    }

    #[test]
    fn empty_delta_shares_every_internal_map() {
        let graph = graph(
            &[("source", "Source"), ("target", "Target")],
            &[("source", "[[Target]]"), ("target", "[[Source]]")],
        );
        let next = graph.apply_delta(Vec::new(), Vec::new());
        assert!(Arc::ptr_eq(
            &graph.resolver.contents,
            &next.resolver.contents
        ));
        assert!(Arc::ptr_eq(
            &graph.resolver.by_title,
            &next.resolver.by_title
        ));
        assert!(Arc::ptr_eq(
            &graph.resolver.by_alias,
            &next.resolver.by_alias
        ));
        assert!(Arc::ptr_eq(&graph.outgoing_raw, &next.outgoing_raw));
        assert!(Arc::ptr_eq(&graph.outgoing, &next.outgoing));
        assert!(Arc::ptr_eq(&graph.edges, &next.edges));
        assert!(Arc::ptr_eq(&graph.incoming, &next.incoming));
        assert!(Arc::ptr_eq(&graph.incoming_all, &next.incoming_all));
        assert!(Arc::ptr_eq(&graph.thumbnails, &next.thumbnails));
        assert!(Arc::ptr_eq(&graph.parsed, &next.parsed));
        assert!(Arc::ptr_eq(&graph.dependents, &next.dependents));
        assert!(Arc::ptr_eq(
            graph.parsed.get("source").unwrap(),
            next.parsed.get("source").unwrap()
        ));
    }

    #[test]
    fn metadata_only_delta_shares_unchanged_maps_and_page_refs() {
        let mut target = page("target", "Target");
        target.updated_at = 10;
        let pages = BTreeMap::from([
            ("source".to_owned(), page("source", "Source")),
            ("target".to_owned(), target.clone()),
        ]);
        let bodies = BTreeMap::from([
            ("source".to_owned(), "[[Target]]".to_owned()),
            ("target".to_owned(), "[[Source]]".to_owned()),
        ]);
        let initial = LinkGraph::new(pages.values().cloned().collect(), &bodies);
        let source_parsed = initial.parsed.get("source").cloned().unwrap();
        let source_page_ref = initial.resolver.contents.get("source").cloned().unwrap();

        target.updated_at = 99;
        let updated = initial.apply_delta(
            vec![PageUpdate {
                page: target,
                body: "[[Source]]".to_owned(),
            }],
            Vec::new(),
        );

        // The metadata change updates only the resolver contents map, and even
        // there unchanged pages keep their shared PageRef allocation.
        assert!(!Arc::ptr_eq(
            &initial.resolver.contents,
            &updated.resolver.contents
        ));
        assert!(Arc::ptr_eq(
            &source_page_ref,
            updated.resolver.contents.get("source").unwrap()
        ));
        assert!(Arc::ptr_eq(
            &initial.resolver.by_title,
            &updated.resolver.by_title
        ));
        assert!(Arc::ptr_eq(
            &initial.resolver.by_alias,
            &updated.resolver.by_alias
        ));
        // Link topology did not change, so every derived map is shared.
        assert!(Arc::ptr_eq(&initial.outgoing_raw, &updated.outgoing_raw));
        assert!(Arc::ptr_eq(&initial.outgoing, &updated.outgoing));
        assert!(Arc::ptr_eq(&initial.edges, &updated.edges));
        assert!(Arc::ptr_eq(&initial.incoming, &updated.incoming));
        assert!(Arc::ptr_eq(&initial.incoming_all, &updated.incoming_all));
        assert!(Arc::ptr_eq(&initial.thumbnails, &updated.thumbnails));
        assert!(Arc::ptr_eq(&initial.dependents, &updated.dependents));
        // Unchanged bodies keep their parsed links; the updated body is parsed
        // again as before.
        assert!(Arc::ptr_eq(
            &source_parsed,
            updated.parsed.get("source").unwrap()
        ));
        assert!(!Arc::ptr_eq(
            initial.parsed.get("target").unwrap(),
            updated.parsed.get("target").unwrap()
        ));
        assert_eq!(updated.backlinks("source"), vec!["target"]);
        assert_eq!(updated.backlinks("target"), vec!["source"]);
        assert_eq!(updated.page("target").unwrap().updated_at, 99);
    }

    #[test]
    fn delta_matches_full_rebuild_for_aliases_embeds_and_bare_ids() {
        let hex_id = "c".repeat(64);
        let attachment_id = "d".repeat(64);
        let mut pages = BTreeMap::new();
        let mut bodies = BTreeMap::new();
        let mut graph = LinkGraph::new(Vec::new(), &BTreeMap::new());
        let apply = |graph: &mut LinkGraph,
                     pages: &mut BTreeMap<String, PageRef>,
                     bodies: &mut BTreeMap<String, String>,
                     upserted: Vec<PageUpdate>,
                     removed: Vec<String>| {
            for update in &upserted {
                pages.insert(update.page.id.clone(), update.page.clone());
                bodies.insert(update.page.id.clone(), update.body.clone());
            }
            for id in &removed {
                pages.remove(id);
                bodies.remove(id);
            }
            *graph = graph.apply_delta(upserted, removed);
            let full = LinkGraph::new(pages.values().cloned().collect(), bodies);
            assert_graphs_match(graph, &full, pages, bodies);
        };
        let target = PageRef {
            id: hex_id.clone(),
            title: "Target".to_owned(),
            updated_at: 5,
            aliases: vec!["別名".to_owned(), "Shared".to_owned()],
            content_type: "page".to_owned(),
            created_at: 20,
        };
        let attachment = PageRef {
            id: attachment_id.clone(),
            title: "Image".to_owned(),
            updated_at: 1,
            aliases: Vec::new(),
            content_type: "attachment".to_owned(),
            created_at: 1,
        };
        apply(
            &mut graph,
            &mut pages,
            &mut bodies,
            vec![
                PageUpdate {
                    page: target,
                    body: text_body("[[Shared]]"),
                },
                PageUpdate {
                    page: attachment,
                    body: text_body(""),
                },
                PageUpdate {
                    page: PageRef {
                        id: "other".to_owned(),
                        title: "Other".to_owned(),
                        updated_at: 2,
                        aliases: vec!["Shared".to_owned()],
                        content_type: "page".to_owned(),
                        created_at: 10,
                    },
                    body: text_body("[[Target]]"),
                },
                PageUpdate {
                    page: page("source", "Source"),
                    body: format!(
                        "[[Target]] [[別名]] [[Shared]] ![[id:{attachment_id}]] [[{hex_id}]] [[id:{hex_id}]] [[Ghost]]"
                    ),
                },
            ],
            Vec::new(),
        );
        assert_eq!(graph.thumbnail("source"), Some(attachment_id.as_str()));
        assert_eq!(graph.resolve(&hex_id), Some(hex_id.clone()));
        assert_eq!(graph.resolve("Shared"), None);
        assert_eq!(
            graph.candidates("Shared"),
            vec!["other".to_owned(), hex_id.clone()]
        );
        assert_eq!(graph.backlinks(&hex_id), vec!["other", "source"]);
        assert_eq!(
            graph.targets_of("source"),
            vec![hex_id.clone(), "missing:Ghost".to_owned()]
        );

        // 別名を外し、別名追加、同名ページの作成順変化（D-58）、埋め込み先の
        // content_type 変更、削除を一括ではなく順に適用する。
        let mut renamed = pages.get(&hex_id).unwrap().clone();
        renamed.title = "Renamed".to_owned();
        renamed.aliases = vec!["別名".to_owned()];
        let target_body = bodies[&hex_id].clone();
        apply(
            &mut graph,
            &mut pages,
            &mut bodies,
            vec![PageUpdate {
                body: target_body,
                page: renamed,
            }],
            Vec::new(),
        );
        assert_eq!(graph.resolve("Target"), None);
        assert_eq!(graph.resolve("Renamed"), Some(hex_id.clone()));
        assert_eq!(graph.resolve("別名"), Some(hex_id.clone()));
        assert_eq!(graph.resolve("Shared"), Some("other".into()));

        let older_duplicate = PageRef {
            id: "older".to_owned(),
            title: "Renamed".to_owned(),
            updated_at: 0,
            aliases: Vec::new(),
            content_type: "page".to_owned(),
            created_at: 1,
        };
        let mut attachment_snippet = pages[&attachment_id].clone();
        attachment_snippet.content_type = "snippet".to_owned();
        attachment_snippet.aliases = vec!["ImageAlias".to_owned()];
        let attachment_body = bodies[&attachment_id].clone();
        apply(
            &mut graph,
            &mut pages,
            &mut bodies,
            vec![
                PageUpdate {
                    page: older_duplicate,
                    body: text_body("[[Source]]"),
                },
                PageUpdate {
                    page: attachment_snippet,
                    body: attachment_body,
                },
            ],
            Vec::new(),
        );
        assert_eq!(graph.thumbnail("source"), None);
        assert_eq!(graph.resolve("Renamed"), None);
        assert_eq!(
            graph.title_candidates("Renamed"),
            vec!["older".to_owned(), hex_id.clone()]
        );
        assert_eq!(graph.resolve("ImageAlias"), None);

        // 別名の再追加と削除、ページ削除をバッチで適用する。
        let mut target_again = pages[&hex_id].clone();
        target_again.aliases = vec!["別名".to_owned(), "Unique".to_owned()];
        let mut attachment_again = pages[&attachment_id].clone();
        attachment_again.content_type = "attachment".to_owned();
        let target_body = bodies[&hex_id].clone();
        let attachment_body = bodies[&attachment_id].clone();
        apply(
            &mut graph,
            &mut pages,
            &mut bodies,
            vec![
                PageUpdate {
                    body: target_body,
                    page: target_again,
                },
                PageUpdate {
                    body: attachment_body,
                    page: attachment_again,
                },
            ],
            vec!["other".to_owned()],
        );
        assert_eq!(graph.resolve("Unique"), Some(hex_id.clone()));
        assert_eq!(graph.thumbnail("source"), Some(attachment_id.as_str()));
        assert_eq!(graph.resolve("Shared"), None);
        apply(
            &mut graph,
            &mut pages,
            &mut bodies,
            Vec::new(),
            vec![hex_id.clone(), attachment_id.clone()],
        );
        assert_eq!(graph.resolve(&hex_id), None);
        assert_eq!(graph.thumbnail("source"), None);
        assert_eq!(
            graph.targets_of("source"),
            vec![
                "missing:Target".to_owned(),
                "missing:別名".to_owned(),
                "missing:Shared".to_owned(),
                "missing:Ghost".to_owned()
            ]
        );
    }

    fn text_body(text: &str) -> String {
        text.to_owned()
    }

    #[test]
    fn query_links_orders_backlinks_and_outgoing_deterministically_without_updated_at() {
        let build = |updated_at: (i64, i64, i64, i64)| {
            let mut root = page("r", "Root");
            root.updated_at = updated_at.3;
            let mut same_a = page("sa", "Same");
            same_a.updated_at = updated_at.0;
            let mut same_b = page("sb", "Same");
            same_b.updated_at = updated_at.1;
            let mut alpha = page("sc", "Alpha");
            alpha.updated_at = updated_at.2;
            let pages = vec![
                root,
                same_a,
                same_b,
                alpha,
                page("o2", "Beta"),
                page("o1", "Alpha Out"),
                typed("embed", "Embed", "attachment"),
            ];
            let bodies = BTreeMap::from([
                (
                    "r".to_owned(),
                    "[[Beta]] [[Alpha Out]] [[Root]] ![[Embed]]".to_owned(),
                ),
                ("sa".to_owned(), "[[Root]]".to_owned()),
                ("sb".to_owned(), "[[Root]]".to_owned()),
                ("sc".to_owned(), "[[Root]]".to_owned()),
            ]);
            LinkGraph::new(pages, &bodies)
        };
        let first = build((100, 1, 50, 10));
        let second = build((1, 100, 50, 1000));
        let include = [LinkQuerySection::Outgoing, LinkQuerySection::Backlinks];
        let first_result = first.query_links("r", &include, 50);
        let second_result = second.query_links("r", &include, 50);
        assert_eq!(first_result, second_result);

        let outgoing = first_result.outgoing.unwrap();
        assert_eq!(
            outgoing
                .items
                .iter()
                .map(|node| node.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            vec!["o2", "o1", "r"],
            "first-link order, self included, embed excluded"
        );
        let backlinks = first_result.backlinks.unwrap();
        assert_eq!(
            backlinks
                .items
                .iter()
                .map(|node| node.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            vec!["sc", "sa", "sb"],
            "title ascending then Content ID ascending"
        );
        assert!(first_result.two_hop.is_none());
    }

    #[test]
    fn query_links_two_hop_aggregates_vias_and_includes_missing_nodes() {
        let graph = graph(
            &[
                ("r", "Root"),
                ("v1", "Via1"),
                ("v2", "Via2"),
                ("s", "Shared"),
                ("z", "Zed"),
                ("e", "Embed"),
            ],
            &[
                ("r", "[[Via1]] [[Via2]] [[Root]] ![[Embed]]"),
                ("v1", "[[Shared]] [[Ghost]] [[Zed]] [[Root]]"),
                ("v2", "[[Shared]] [[Ghost]] [[Zed]] [[Solo]]"),
            ],
        );
        let result = graph.query_links("r", &[LinkQuerySection::TwoHop], 50);
        let two_hop = result.two_hop.unwrap();
        let summary = two_hop
            .items
            .iter()
            .map(|hop| {
                (
                    hop.via.key.as_str(),
                    hop.target.key.as_str(),
                    hop.target.title.as_str(),
                    hop.target.missing,
                    hop.weight,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                ("v1", "missing:Ghost", "Ghost", true, 2),
                ("v1", "s", "Shared", false, 2),
                ("v1", "z", "Zed", false, 2),
                ("v2", "missing:Solo", "Solo", true, 1),
            ],
            "weight descending, then representative via key, target title and key"
        );
        let ghost = &two_hop.items[0];
        assert_eq!(ghost.target.id, None);
        assert_eq!(ghost.target.content_type, None);
        assert_eq!(ghost.via.id.as_deref(), Some("v1"));
        assert_eq!(ghost.via.content_type.as_deref(), Some("page"));
        assert!(!ghost.via.missing);
        assert!(
            two_hop.items.iter().all(|hop| hop.target.key != "r"
                && hop.target.key != "v1"
                && hop.target.key != "v2"
                && hop.via.key != "r"),
            "the root and direct neighbors are excluded"
        );
    }

    #[test]
    fn query_links_excludes_embeds_from_every_section() {
        let graph = graph(
            &[("r", "Root"), ("e", "Embed"), ("t", "Target")],
            &[("r", "![[Embed]]"), ("e", "[[Target]]")],
        );
        let result = graph.query_links(
            "r",
            &[
                LinkQuerySection::Outgoing,
                LinkQuerySection::Backlinks,
                LinkQuerySection::TwoHop,
            ],
            50,
        );
        assert!(result.outgoing.unwrap().items.is_empty());
        assert!(result.backlinks.unwrap().items.is_empty());
        assert!(result.two_hop.unwrap().items.is_empty());
        let embed = graph.query_links("e", &[LinkQuerySection::Backlinks], 50);
        assert!(embed.backlinks.unwrap().items.is_empty());
    }

    #[test]
    fn query_links_reports_total_and_truncates_each_section_independently() {
        let graph = graph(
            &[
                ("r", "Root"),
                ("o1", "Out 1"),
                ("o2", "Out 2"),
                ("o3", "Out 3"),
                ("b1", "Back 1"),
                ("b2", "Back 2"),
            ],
            &[
                ("r", "[[Out 1]] [[Out 2]] [[Out 3]]"),
                ("b1", "[[Root]]"),
                ("b2", "[[Root]]"),
            ],
        );
        let include = [LinkQuerySection::Outgoing, LinkQuerySection::Backlinks];
        let result = graph.query_links("r", &include, 2);
        let outgoing = result.outgoing.unwrap();
        assert_eq!(outgoing.items.len(), 2);
        assert_eq!(outgoing.total, 3);
        assert!(outgoing.truncated);
        let backlinks = result.backlinks.unwrap();
        assert_eq!(backlinks.items.len(), 2);
        assert_eq!(backlinks.total, 2);
        assert!(!backlinks.truncated);

        let exact = graph.query_links("r", &include, 3);
        let outgoing = exact.outgoing.unwrap();
        assert_eq!(outgoing.items.len(), 3);
        assert!(!outgoing.truncated);

        let zero = graph.query_links("r", &include, 0);
        assert!(zero.outgoing.unwrap().items.is_empty());
        assert!(zero.backlinks.unwrap().items.is_empty());
    }
}
