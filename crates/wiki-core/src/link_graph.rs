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

#[derive(Debug, Default)]
pub struct LinkGraph {
    by_id: BTreeMap<String, PageRef>,
    by_title: BTreeMap<String, Vec<String>>,
    outgoing: BTreeMap<String, Vec<String>>,
    incoming: BTreeMap<String, BTreeSet<String>>,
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
            let links = parse_links(body);
            let raw: Vec<String> = links.iter().map(|link| link.raw.clone()).collect();
            graph.outgoing.insert(id.clone(), raw);
            for link in links {
                let Some(target) = graph.resolve_node(&link.raw) else {
                    continue;
                };
                if &target == id {
                    continue;
                }
                graph.incoming.entry(target).or_default().insert(id.clone());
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
        let mut direct = BTreeSet::new();
        for raw in self.links_of(id) {
            if let Some(target) = self.resolve_node(&raw) {
                direct.insert(target);
            }
        }
        if let Some(incoming) = self.incoming.get(id) {
            direct.extend(incoming.iter().cloned());
        }
        let mut weight: BTreeMap<String, usize> = BTreeMap::new();
        let mut via: BTreeMap<String, String> = BTreeMap::new();
        for first in &direct {
            let mut second = BTreeSet::new();
            for raw in self.links_of(first) {
                if let Some(target) = self.resolve_node(&raw) {
                    second.insert(target);
                }
            }
            if let Some(incoming) = self.incoming.get(first) {
                second.extend(incoming.iter().cloned());
            }
            for target in second {
                if target.as_str() == id || direct.contains(&target) {
                    continue;
                }
                *weight.entry(target.clone()).or_default() += 1;
                via.entry(target).or_insert_with(|| first.clone());
            }
        }
        let mut related: Vec<Related> = weight
            .into_iter()
            .filter_map(|(page, weight)| {
                let known = self.by_id.contains_key(&page) || page.starts_with("missing:");
                if !known {
                    return None;
                }
                Some(Related {
                    via: via.get(&page).cloned().unwrap_or_default(),
                    page,
                    weight,
                })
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
}
