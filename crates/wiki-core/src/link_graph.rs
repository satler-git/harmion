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

/// Resolution indexes over Content metadata.
///
/// Titles and aliases are indexed for ordinary pages only. IDs (including bare
/// 64-hex IDs) may point at any Content type so canonical references still
/// open attachments and snippets. Ambiguous names resolve to nothing.
#[derive(Debug, Clone, Default)]
pub struct LinkResolver {
    contents: BTreeMap<String, PageRef>,
    by_title: BTreeMap<String, Vec<String>>,
    by_alias: BTreeMap<String, Vec<String>>,
}

impl LinkResolver {
    pub fn new<I>(pages: I) -> Self
    where
        I: IntoIterator<Item = PageRef>,
    {
        let mut resolver = Self::default();
        for page in pages {
            if page.is_page() {
                let title = page.title.trim();
                if !title.is_empty() {
                    let ids = resolver.by_title.entry(title.to_owned()).or_default();
                    if !ids.contains(&page.id) {
                        ids.push(page.id.clone());
                    }
                }
                for alias in &page.aliases {
                    let alias = alias.trim();
                    if alias.is_empty() {
                        continue;
                    }
                    let ids = resolver.by_alias.entry(alias.to_owned()).or_default();
                    if !ids.contains(&page.id) {
                        ids.push(page.id.clone());
                    }
                }
            }
            resolver.contents.insert(page.id.clone(), page);
        }
        resolver
    }

    pub fn page(&self, id: &str) -> Option<&PageRef> {
        self.contents.get(id)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    pub page: String,
    pub via: String,
    pub weight: usize,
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

#[derive(Debug, Clone, Default)]
pub struct LinkGraph {
    resolver: LinkResolver,
    /// Authored link bodies in source order (non-embed), used by the editors to
    /// show unresolved and ambiguous links.
    outgoing_raw: BTreeMap<String, Vec<String>>,
    /// Distinct outgoing links that resolve to existing Content, in first-link
    /// order. Self-links are included, matching the server's `links.outgoing`.
    outgoing: BTreeMap<String, Vec<String>>,
    /// Every resolved outgoing target including uncreated `missing:` nodes,
    /// used by undirected 2-hop routes.
    edges: BTreeMap<String, Vec<String>>,
    /// Distinct existing senders; self-links are never backlinks.
    incoming: BTreeMap<String, Vec<String>>,
    /// Every sender including links to uncreated nodes.
    incoming_all: BTreeMap<String, Vec<String>>,
    /// First embedded attachment per page.
    thumbnails: BTreeMap<String, String>,
}

impl LinkGraph {
    pub fn new(pages: Vec<PageRef>, bodies: &BTreeMap<String, String>) -> Self {
        let resolver = LinkResolver::new(pages);
        let mut graph = Self {
            resolver,
            ..Self::default()
        };
        for (id, body) in bodies {
            let mut raw_links = Vec::new();
            let mut outgoing = Vec::new();
            let mut edges = Vec::new();
            for link in parse_links(body) {
                if link.embed {
                    if !graph.thumbnails.contains_key(id)
                        && let Some(target) = graph.resolver.resolve(&link.raw)
                        && graph
                            .resolver
                            .page(&target)
                            .is_some_and(|page| page.content_type == "attachment")
                    {
                        graph.thumbnails.insert(id.clone(), target);
                    }
                    continue;
                }
                raw_links.push(link.raw.clone());
                let Some(target) = graph.resolver.resolve_node(&link.raw) else {
                    continue;
                };
                if !edges.contains(&target) {
                    edges.push(target.clone());
                }
                if !target.starts_with("missing:") && !outgoing.contains(&target) {
                    outgoing.push(target.clone());
                }
                if &target != id {
                    if !target.starts_with("missing:") {
                        let senders = graph.incoming.entry(target.clone()).or_default();
                        if !senders.iter().any(|sender| sender == id) {
                            senders.push(id.clone());
                        }
                    }
                    let senders = graph.incoming_all.entry(target).or_default();
                    if !senders.iter().any(|sender| sender == id) {
                        senders.push(id.clone());
                    }
                }
            }
            graph.outgoing_raw.insert(id.clone(), raw_links);
            graph.outgoing.insert(id.clone(), outgoing);
            graph.edges.insert(id.clone(), edges);
        }
        for senders in graph.incoming.values_mut() {
            senders.sort_by(|left, right| {
                let left_updated = graph.resolver.page(left).map_or(0, |page| page.updated_at);
                let right_updated = graph.resolver.page(right).map_or(0, |page| page.updated_at);
                right_updated
                    .cmp(&left_updated)
                    .then_with(|| left.cmp(right))
            });
        }
        for senders in graph.incoming_all.values_mut() {
            senders.sort();
        }
        graph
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
}
