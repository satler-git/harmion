//! Local transclusion: expand `![[...]]` references and canonical embedded
//! snippet fences for previews, the `transclude` RPC and Markdown export.
//!
//! Rules:
//! - recursion is limited to depth 3 (the RPC rejects larger values),
//! - a reference back into the current expansion path becomes a visible
//!   `<!-- transclude cycle: ... -->` placeholder and never recurses,
//! - a missing reference becomes `<!-- transclude missing: ... -->`,
//! - canonical snippet fences are rendered as fenced code with `language`,
//! - when the depth budget runs out, the remaining source syntax is left
//!   untouched instead of being invented or dropped.

use std::collections::BTreeMap;

use harmion_wiki_core::{
    LinkGraph, LinkQueryResult, LinkQuerySection, LinkResolver as CoreLinkResolver, OutlineItem,
    PageRef, TwoHopGraph, TwoHopLink, WikiLink, link_target_base as core_link_target_base,
    missing_node_key as core_missing_node_key, outline, parse_links, scan_embedded_blocks,
};
use serde::Serialize;

use crate::error::{RpcError, RpcResult};
use crate::model::{Content, OutlineView};

pub const MAX_DEPTH: u32 = 3;

#[derive(Debug, Clone, Serialize)]
pub struct ChildView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub target: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub depth: u32,
    pub resolved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscludeResponse {
    pub content: Content,
    /// Root body with references expanded according to `depth`.
    pub body: String,
    pub outline: Vec<OutlineView>,
    /// Every reference encountered, in document order, with its nesting depth.
    pub children: Vec<ChildView>,
    pub depth: u32,
}

fn comment_safe(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("--", "-&dash;")
}

/// Normalize one authored link target for resolution: trim, strip a canonical
/// `id:` prefix, then drop a `#fragment` section. This is the single rule used
/// by list counts, workspace links, providers and transclusion.
#[allow(dead_code)]
pub fn link_target_base(target: &str) -> &str {
    core_link_target_base(target)
}

/// One title/alias -> Content ID index, built once in O(N) so link resolution
/// never scans the whole store per link. A title or alias shared by more than
/// one Content is ambiguous and does not resolve.
pub struct LinkResolver<'a> {
    inner: CoreLinkResolver,
    contents: &'a BTreeMap<String, Content>,
}

impl<'a> LinkResolver<'a> {
    pub fn new(contents: &'a BTreeMap<String, Content>) -> Self {
        let pages: Vec<PageRef> = contents.values().map(content_page_ref).collect();
        Self {
            inner: CoreLinkResolver::new(pages),
            contents,
        }
    }

    /// Resolve `id:<hex>`, a Content ID, a title, or an alias. `#fragment` is
    /// ignored for resolution; an ambiguous title or alias resolves to nothing.
    pub fn resolve(&self, target: &str) -> Option<&'a Content> {
        self.inner
            .resolve(target)
            .and_then(|id| self.contents.get(&id))
    }

    /// The title of an authored link that names no existing page and is not
    /// ambiguous, so it can stand in the link graph as a shared uncreated
    /// reference. Canonical `id:` links name Content and never become a
    /// creatable title node.
    #[allow(dead_code)]
    pub fn missing_title(&self, target: &str) -> Option<String> {
        self.inner.missing_title(target)
    }

    /// Ordinary pages carrying exactly `title` in shared D-58 order.
    #[allow(dead_code)]
    pub fn title_candidates(&self, title: &str) -> Vec<String> {
        self.inner.title_candidates(title)
    }
}

/// The graph node for a missing page title. Shared across core and GUI so a
/// missing reference has one stable identity.
#[allow(dead_code)]
pub fn missing_node_key(title: &str) -> String {
    core_missing_node_key(title)
}

/// Settings Content still resolves by ID but its title/alias must not shadow
/// ordinary page links.
fn content_page_ref(content: &Content) -> PageRef {
    let content_type = if content.kinds.iter().any(|kind| kind == "folio-settings") {
        "folio-settings".to_owned()
    } else {
        content.content_type.clone()
    };
    PageRef {
        id: content.id.clone(),
        title: content.title.clone(),
        updated_at: content.updated_at,
        aliases: content.aliases.clone(),
        content_type,
        created_at: content.created_at,
    }
}

/// The resolved link graph shared by `list`, `workspace` and the providers.
///
/// Rules:
/// - `![[...]]` embeds are not links and never contribute to links/backlinks.
/// - targets resolve through [`LinkResolver`] (`id:`, `#fragment`, title,
///   unique alias).
/// - a self-link counts in the sender's outgoing links but never as its own
///   backlink.
pub struct LinkView<'a> {
    graph: LinkGraph,
    _contents: &'a BTreeMap<String, Content>,
}

impl<'a> LinkView<'a> {
    pub fn new(contents: &'a BTreeMap<String, Content>) -> Self {
        let pages: Vec<PageRef> = contents.values().map(content_page_ref).collect();
        let bodies: BTreeMap<String, String> = contents
            .iter()
            .map(|(id, content)| (id.clone(), content.body.clone()))
            .collect();
        Self {
            graph: LinkGraph::new(pages, &bodies),
            _contents: contents,
        }
    }

    /// Distinct resolved outgoing targets, in first-link order. A self-link is
    /// included.
    pub fn outgoing(&self, id: &str) -> &[String] {
        self.graph.outgoing(id)
    }

    /// Distinct senders that link to `id`. A page is never its own backlink.
    pub fn backlinks(&self, id: &str) -> &[String] {
        self.graph.backlinks(id)
    }

    /// The first attachment this page embeds, if any.
    pub fn thumbnail(&self, id: &str) -> Option<&str> {
        self.graph.thumbnail(id)
    }

    /// Ordinary pages carrying exactly `title` in shared D-58 order.
    #[allow(dead_code)]
    pub fn title_candidates(&self, title: &str) -> Vec<String> {
        self.graph.title_candidates(title)
    }

    /// Undirected 2-hop nodes: follow `out ∪ in` from every direct neighbor
    /// (`out ∪ in` of the page), excluding the page itself and its direct
    /// neighbors. Uncreated titles are graph nodes too, so a shared missing
    /// reference is shown as a 2-hop anchor with the other pages that refer to
    /// it as children, and a missing target from any direction stays visible as
    /// an uncreated card. One entry per target, ordered deterministically by
    /// `via` then `target`.
    pub fn two_hop(&self, id: &str) -> Vec<TwoHopLink> {
        self.graph.two_hop(id)
    }

    /// Unified deterministic query used by `wiki/links`.
    pub fn query_links(
        &self,
        id: &str,
        include: &[LinkQuerySection],
        limit: usize,
    ) -> LinkQueryResult {
        self.graph.query_links(id, include, limit)
    }
}

impl TwoHopGraph for LinkView<'_> {
    fn outgoing_nodes(&self, node: &str) -> &[String] {
        <LinkGraph as TwoHopGraph>::outgoing_nodes(&self.graph, node)
    }

    fn incoming_nodes(&self, node: &str) -> &[String] {
        <LinkGraph as TwoHopGraph>::incoming_nodes(&self.graph, node)
    }
}

pub fn transclude(
    contents: &BTreeMap<String, Content>,
    id: &str,
    depth: u32,
) -> RpcResult<TranscludeResponse> {
    if depth > MAX_DEPTH {
        return Err(RpcError::bad_request(format!(
            "transclusion depth must be between 0 and {MAX_DEPTH}"
        )));
    }
    let resolver = LinkResolver::new(contents);
    let content = contents
        .get(id)
        .cloned()
        .or_else(|| resolver.resolve(id).cloned())
        .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))?;

    let mut children = Vec::new();
    let body = if depth == 0 {
        content.body.clone()
    } else {
        let mut path = vec![content.id.clone()];
        expand_body(&resolver, &content.body, depth, &mut path, 1, &mut children)?
    };
    let outline = outline(&body).into_iter().map(OutlineView::from).collect();
    Ok(TranscludeResponse {
        content,
        body,
        outline,
        children,
        depth,
    })
}

/// Expand one content body with a depth budget, used by export as well as the
/// RPC. `path` starts with the root content id.
pub fn expanded_body(
    contents: &BTreeMap<String, Content>,
    content: &Content,
    depth: u32,
) -> RpcResult<(String, Vec<ChildView>)> {
    if depth == 0 {
        return Ok((content.body.clone(), Vec::new()));
    }
    let resolver = LinkResolver::new(contents);
    let mut children = Vec::new();
    let mut path = vec![content.id.clone()];
    let body = expand_body(&resolver, &content.body, depth, &mut path, 1, &mut children)?;
    Ok((body, children))
}

fn expand_body(
    resolver: &LinkResolver<'_>,
    body: &str,
    remaining: u32,
    path: &mut Vec<String>,
    depth: u32,
    children: &mut Vec<ChildView>,
) -> RpcResult<String> {
    if remaining == 0 {
        return Ok(body.to_owned());
    }

    let blocks = scan_embedded_blocks(body).map_err(|error| {
        RpcError::bad_request(format!(
            "invalid embedded fence during transclusion: {error}"
        ))
    })?;
    let links = parse_links(body)
        .into_iter()
        .filter(|link| link.embed)
        .collect::<Vec<_>>();

    enum Event {
        Block(harmion_wiki_core::EmbeddedBlock),
        Link(WikiLink),
    }
    let mut events = Vec::with_capacity(blocks.len() + links.len());
    events.extend(blocks.into_iter().map(Event::Block));
    events.extend(links.into_iter().map(Event::Link));
    events.sort_by_key(|event| match event {
        Event::Block(block) => block.start,
        Event::Link(link) => link.start,
    });

    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    for event in events {
        let (start, end) = match &event {
            Event::Block(block) => (block.start, block.end),
            Event::Link(link) => (link.start, link.end),
        };
        if start < cursor || end > body.len() || start >= end {
            continue;
        }
        out.push_str(&body[cursor..start]);
        cursor = end;
        match event {
            Event::Block(block) => {
                let Some(id) = block.spec.id.clone() else {
                    // A loose `!` fence has not been converted yet. Leave the
                    // authored text exactly as it is.
                    continue;
                };
                let target = format!("id:{id}");
                let Some(snippet) = resolver.contents.get(&id) else {
                    children.push(ChildView {
                        id: Some(id.clone()),
                        target,
                        content_type: None,
                        title: None,
                        depth,
                        resolved: false,
                        reason: Some("missing snippet".to_owned()),
                    });
                    out.push_str(&format!("<!-- transclude missing snippet: {id} -->"));
                    continue;
                };
                children.push(ChildView {
                    id: Some(snippet.id.clone()),
                    target,
                    content_type: Some(snippet.content_type.clone()),
                    title: Some(snippet.title.clone()),
                    depth,
                    resolved: true,
                    reason: None,
                });
                out.push_str(&render_code(&snippet.body, block.spec.language.as_str()));
            }
            Event::Link(link) => {
                let (target, section) = match link.target.split_once('#') {
                    Some((target, section)) => (target.trim(), Some(section.trim())),
                    None => (link.target.trim(), None),
                };
                let Some(found) = resolver.resolve(target) else {
                    children.push(ChildView {
                        id: None,
                        target: link.target.clone(),
                        content_type: None,
                        title: None,
                        depth,
                        resolved: false,
                        reason: Some("missing content".to_owned()),
                    });
                    out.push_str(&format!(
                        "<!-- transclude missing: {} -->",
                        comment_safe(&link.target)
                    ));
                    continue;
                };
                if path.iter().any(|id| id == &found.id) {
                    children.push(ChildView {
                        id: Some(found.id.clone()),
                        target: link.target.clone(),
                        content_type: Some(found.content_type.clone()),
                        title: Some(found.title.clone()),
                        depth,
                        resolved: false,
                        reason: Some("cycle".to_owned()),
                    });
                    out.push_str(&format!("<!-- transclude cycle: {} -->", found.id));
                    continue;
                }
                let selected = match section {
                    None => Some(found.body.clone()),
                    Some(section) if section.starts_with('^') => None,
                    Some(section) => section_body(&found.body, section),
                };
                let Some(selected) = selected else {
                    children.push(ChildView {
                        id: Some(found.id.clone()),
                        target: link.target.clone(),
                        content_type: Some(found.content_type.clone()),
                        title: Some(found.title.clone()),
                        depth,
                        resolved: false,
                        reason: Some(if section.is_some_and(|s| s.starts_with('^')) {
                            "block references are not implemented".to_owned()
                        } else {
                            "section not found".to_owned()
                        }),
                    });
                    out.push_str(&format!(
                        "<!-- transclude missing section: {} -->",
                        comment_safe(&link.target)
                    ));
                    continue;
                };
                children.push(ChildView {
                    id: Some(found.id.clone()),
                    target: link.target.clone(),
                    content_type: Some(found.content_type.clone()),
                    title: Some(found.title.clone()),
                    depth,
                    resolved: true,
                    reason: None,
                });
                let found_id = found.id.clone();
                path.push(found_id.clone());
                let expanded = expand_body(
                    resolver,
                    &selected,
                    remaining.saturating_sub(1),
                    path,
                    depth + 1,
                    children,
                )?;
                path.pop();
                out.push_str(&expanded);
            }
        }
    }
    out.push_str(&body[cursor..]);
    Ok(out)
}

fn render_code(body: &str, language: &str) -> String {
    let longest = body
        .lines()
        .map(|line| {
            line.trim_start()
                .bytes()
                .take_while(|byte| *byte == b'`')
                .count()
        })
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let mut out = format!("{fence}{language}\n");
    out.push_str(body);
    if !body.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push('\n');
    out
}

/// Extract a Markdown section by heading title, including the heading line.
pub fn section_body(body: &str, heading: &str) -> Option<String> {
    let items: Vec<OutlineItem> = outline(body);
    let position = items.iter().position(|item| item.title == heading)?;
    let level = items[position].level;
    let start_line = items[position].line;
    let end_line = items[position + 1..]
        .iter()
        .find(|item| item.level <= level)
        .map(|item| item.line)
        .unwrap_or(usize::MAX);
    let lines = body.split_inclusive('\n').collect::<Vec<_>>();
    let start = start_line.saturating_sub(1).min(lines.len());
    let end = end_line.saturating_sub(1).min(lines.len()).max(start);
    Some(lines[start..end].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(id: &str, kind: &str, title: &str, body: &str) -> Content {
        Content::fixture(id, kind, title, body.to_owned())
    }

    fn contents(items: Vec<Content>) -> BTreeMap<String, Content> {
        items
            .into_iter()
            .map(|content| (content.id.clone(), content))
            .collect()
    }

    #[test]
    fn expands_canonical_snippet_fence_as_code() {
        let snippet_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut snippet = content(snippet_id, "snippet", "Journal", "2026-11-16 * x\n");
        snippet.format = Some("hledger".to_owned());
        snippet.language = Some("ledger".to_owned());
        let page = content(
            "page",
            "page",
            "Page",
            &format!("# Page\n\n!```hledger|ledger||{snippet_id}\n```\n"),
        );
        let map = contents(vec![page, snippet]);
        let response = transclude(&map, "page", 3).unwrap();
        assert!(response.body.contains("```ledger\n2026-11-16 * x\n```"));
        assert_eq!(response.children.len(), 1);
        assert_eq!(
            response.children[0].content_type.as_deref(),
            Some("snippet")
        );
    }

    #[test]
    fn cycle_is_cut_with_a_placeholder() {
        let a = content("a", "page", "A", "A start\n![[b]]\nA end\n");
        let b = content("b", "page", "B", "B start\n![[a]]\nB end\n");
        let map = contents(vec![a, b]);
        let response = transclude(&map, "a", 3).unwrap();
        assert!(response.body.contains("B start"));
        assert!(response.body.contains("transclude cycle: a"));
        assert!(response.children.iter().any(|child| {
            child.id.as_deref() == Some("a") && child.reason.as_deref() == Some("cycle")
        }));
    }

    #[test]
    fn depth_one_leaves_nested_reference_source() {
        let a = content("a", "page", "A", "![[b]]\n");
        let b = content("b", "page", "B", "B body\n![[c]]\n");
        let c = content("c", "page", "C", "C body\n");
        let map = contents(vec![a, b, c]);
        let response = transclude(&map, "a", 1).unwrap();
        assert!(response.body.contains("B body"));
        assert!(response.body.contains("![[c]]"));
        assert_eq!(response.children.len(), 1);
    }

    #[test]
    fn depth_three_reaches_third_level() {
        let a = content("a", "page", "A", "![[b]]\n");
        let b = content("b", "page", "B", "B\n![[c]]\n");
        let c = content("c", "page", "C", "C\n![[d]]\n");
        let d = content("d", "page", "D", "D body\n");
        let map = contents(vec![a, b, c, d]);
        let response = transclude(&map, "a", 3).unwrap();
        assert!(response.body.contains("D body"));
        assert_eq!(response.children.len(), 3);
        assert!(response.depth == 3);
    }

    #[test]
    fn depth_zero_and_missing_references_are_safe() {
        let a = content("a", "page", "A", "![[missing]]\n");
        let map = contents(vec![a]);
        assert_eq!(transclude(&map, "a", 0).unwrap().body, "![[missing]]\n");
        let response = transclude(&map, "a", 1).unwrap();
        assert!(response.body.contains("transclude missing: missing"));
    }

    #[test]
    fn heading_transclusion_extracts_only_that_section() {
        let source = content(
            "source",
            "page",
            "Source",
            "# Top\n\n## One\n\none body\n\n## Two\n\ntwo body\n",
        );
        let page = content("page", "page", "Page", "![[source#One]]\n");
        let map = contents(vec![source, page]);
        let response = transclude(&map, "page", 1).unwrap();
        assert!(response.body.contains("one body"));
        assert!(!response.body.contains("two body"));
    }

    #[test]
    fn rejects_depth_above_three() {
        let map = contents(vec![content("a", "page", "A", "")]);
        assert_eq!(transclude(&map, "a", 4).unwrap_err().code, 400);
    }

    #[test]
    fn resolver_uses_content_ids_for_all_types_but_titles_only_for_pages() {
        let mut page = content("p", "page", "Shared", "");
        page.aliases = vec!["PageAlias".to_owned()];
        let mut snippet = content("s", "snippet", "Shared", "");
        snippet.aliases = vec!["SnippetAlias".to_owned()];
        let attachment = content("att", "attachment", "Image", "");
        let mut settings = content("settings", "page", "Folio 設定", "");
        settings.kinds = vec!["wiki".to_owned(), "folio-settings".to_owned()];
        settings.aliases = vec!["SettingsAlias".to_owned()];
        let map = contents(vec![page, snippet, attachment, settings]);
        let resolver = LinkResolver::new(&map);

        assert_eq!(resolver.resolve("Shared").unwrap().id, "p");
        assert_eq!(resolver.resolve("PageAlias").unwrap().id, "p");
        assert!(resolver.resolve("SnippetAlias").is_none());
        assert!(resolver.resolve("Image").is_none());
        assert!(resolver.resolve("Folio 設定").is_none());
        assert!(resolver.resolve("SettingsAlias").is_none());
        assert_eq!(resolver.resolve("s").unwrap().id, "s");
        assert_eq!(resolver.resolve("id:att").unwrap().id, "att");
        assert_eq!(resolver.resolve("settings").unwrap().id, "settings");
    }

    #[test]
    fn two_hop_is_undirected_and_excludes_self_and_direct_neighbors() {
        let map = contents(vec![
            content("p", "page", "P", "[[A]] [[D]] [[P]]"),
            content("a", "page", "A", "[[C1]] [[D]] [[P]]"),
            content("b", "page", "B", "[[P]] [[C3]]"),
            content("c1", "page", "C1", ""),
            content("c2", "page", "C2", "[[A]]"),
            content("c3", "page", "C3", ""),
            content("c4", "page", "C4", "[[B]]"),
            content("d", "page", "D", "[[P]]"),
        ]);
        let links = LinkView::new(&map);
        let hops = links.two_hop("p");
        let pairs: Vec<(&str, &str)> = hops
            .iter()
            .map(|hop| (hop.via.as_str(), hop.target.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![("a", "c1"), ("a", "c2"), ("b", "c3"), ("b", "c4"),],
            "out -> out, out -> in, in -> out and in -> in are all 2-hop"
        );
        for excluded in ["p", "a", "b", "d"] {
            assert!(
                hops.iter().all(|hop| hop.target != excluded),
                "self and direct neighbors are not 2-hop targets: {hops:?}"
            );
        }
        assert!(hops.iter().all(|hop| hop.via != "p"));
    }

    #[test]
    fn two_hop_traverses_an_uncreated_title_as_via() {
        let map = contents(vec![
            content("a", "page", "A", "[[X]]"),
            content("b", "page", "B", "[[X]]"),
        ]);
        let links = LinkView::new(&map);
        assert_eq!(
            links.two_hop("a"),
            vec![TwoHopLink {
                via: "missing:X".to_owned(),
                target: "b".to_owned(),
            }]
        );
        assert_eq!(
            links.two_hop("b"),
            vec![TwoHopLink {
                via: "missing:X".to_owned(),
                target: "a".to_owned(),
            }]
        );
    }
}
