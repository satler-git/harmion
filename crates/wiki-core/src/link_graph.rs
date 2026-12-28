//! Link resolution over a page set: ids, titles, ambiguity, backlinks, 2-hop.

use crate::parse_links;
use std::collections::{BTreeMap, BTreeSet};

/// A canonical Content ID can be opened even if it is outside the local link index.
pub fn canonical_content_id(authored: &str) -> Option<String> {
    let target = authored.split('|').next()?.trim().strip_prefix("id:")?;
    let id = target.split('#').next()?.trim();
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| id.to_ascii_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRef {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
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

#[derive(Debug, Default)]
pub struct LinkGraph {
    by_id: BTreeMap<String, PageRef>,
    by_title: BTreeMap<String, Vec<String>>,
    outgoing: BTreeMap<String, Vec<String>>,
    resolved_outgoing: BTreeMap<String, Vec<String>>,
    incoming: BTreeMap<String, Vec<String>>,
}

impl LinkGraph {
    pub fn new(pages: Vec<PageRef>, bodies: &BTreeMap<String, String>) -> Self {
        let mut graph = Self::default();
        for page in pages {
            if !page.title.is_empty() {
                graph
                    .by_title
                    .entry(page.title.clone())
                    .or_default()
                    .push(page.id.clone());
            }
            graph.by_id.insert(page.id.clone(), page);
        }
        for (id, body) in bodies {
            // Embeds are rendered as embedded content, not as outgoing links
            // and never contribute backlinks or 2-hop edges.
            let links: Vec<_> = parse_links(body)
                .into_iter()
                .filter(|link| !link.embed)
                .collect();
            let raw: Vec<String> = links.iter().map(|link| link.raw.clone()).collect();
            let mut resolved = Vec::new();
            let mut seen_outgoing = BTreeSet::new();
            let mut seen_incoming = BTreeSet::new();
            let mut senders = Vec::new();
            for link in &links {
                let Some(target) = graph.resolve_node(&link.raw) else {
                    continue;
                };
                if seen_outgoing.insert(target.clone()) {
                    resolved.push(target.clone());
                }
                if &target != id && seen_incoming.insert(target.clone()) {
                    senders.push(target);
                }
            }
            graph.outgoing.insert(id.clone(), raw);
            graph.resolved_outgoing.insert(id.clone(), resolved);
            for target in senders {
                graph.incoming.entry(target).or_default().push(id.clone());
            }
        }
        graph
    }

    /// Resolves a link to an existing page id or to the stable key of an
    /// uncreated non-ambiguous title (`missing:<title>`).
    pub fn resolve_node(&self, authored: &str) -> Option<String> {
        if let Some(id) = self.resolve(authored) {
            return Some(id);
        }
        let raw = authored.trim();
        let target = raw.split('|').next().unwrap_or(raw).trim();
        if target.starts_with("id:") {
            return None;
        }
        let title = target.split('#').next().unwrap_or(target).trim();
        if title.is_empty() || self.by_title.contains_key(title) {
            // Present but ambiguous titles never become a create target.
            return None;
        }
        Some(format!("missing:{title}"))
    }

    fn node_title(&self, node: &str) -> String {
        self.by_id
            .get(node)
            .map(|page| page.title.clone())
            .or_else(|| node.strip_prefix("missing:").map(str::to_owned))
            .unwrap_or_else(|| node.to_owned())
    }

    fn node_updated_at(&self, node: &str) -> i64 {
        self.by_id.get(node).map_or(0, |page| page.updated_at)
    }

    pub fn resolve(&self, authored: &str) -> Option<String> {
        let raw = authored.trim();
        // Prefer the whole string so a title containing `|` still resolves.
        if let Some(ids) = self.by_title.get(raw)
            && ids.len() == 1
        {
            return Some(ids[0].clone());
        }
        let target = raw.split('|').next().unwrap_or(raw).trim();
        if let Some(id) = target.strip_prefix("id:") {
            let id = id.split('#').next().unwrap_or(id).trim();
            return self.by_id.contains_key(id).then(|| id.to_owned());
        }
        let title = target.split('#').next().unwrap_or(target).trim();
        if title.is_empty() {
            return None;
        }
        self.by_title
            .get(title)
            .and_then(|ids| (ids.len() == 1).then(|| ids[0].clone()))
    }

    pub fn title_count(&self, title: &str) -> usize {
        self.by_title.get(title.trim()).map_or(0, |ids| ids.len())
    }

    pub fn links_of(&self, id: &str) -> Vec<String> {
        self.outgoing.get(id).cloned().unwrap_or_default()
    }

    pub fn backlinks(&self, id: &str) -> Vec<String> {
        let mut ids: Vec<String> = self
            .incoming
            .get(id)
            .map(|ids| ids.iter().filter(|from| *from != id).cloned().collect())
            .unwrap_or_default();
        ids.sort_by(|a, b| {
            let left = self.by_id.get(a);
            let right = self.by_id.get(b);
            right
                .map_or(0, |page| page.updated_at)
                .cmp(&left.map_or(0, |page| page.updated_at))
                .then_with(|| a.cmp(b))
        });
        ids
    }

    pub fn related(&self, id: &str, limit: usize) -> Vec<Related> {
        let mut related: Vec<Related> = undirected_two_hop(self, id)
            .into_iter()
            .filter(|entry| {
                self.by_id.contains_key(&entry.page) || entry.page.starts_with("missing:")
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
        self.resolved_outgoing
            .get(node)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn incoming_nodes(&self, node: &str) -> &[String] {
        self.incoming.get(node).map(Vec::as_slice).unwrap_or(&[])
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
