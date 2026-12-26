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
    OutlineItem, TwoHopLink, WikiLink, outline, parse_links, scan_embedded_blocks,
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
pub fn link_target_base(target: &str) -> &str {
    let target = target.trim();
    let target = target.strip_prefix("id:").unwrap_or(target);
    target.split('#').next().unwrap_or(target).trim()
}

/// One title/alias -> Content ID index, built once in O(N) so link resolution
/// never scans the whole store per link. A title or alias shared by more than
/// one Content is ambiguous and does not resolve.
pub struct LinkResolver<'a> {
    contents: &'a BTreeMap<String, Content>,
    by_title: BTreeMap<String, Vec<String>>,
    by_alias: BTreeMap<String, Vec<String>>,
}

impl<'a> LinkResolver<'a> {
    pub fn new(contents: &'a BTreeMap<String, Content>) -> Self {
        let mut by_title: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut by_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, content) in contents {
            let title = content.title.trim();
            if !title.is_empty() {
                by_title
                    .entry(title.to_owned())
                    .or_default()
                    .push(id.clone());
            }
            for alias in &content.aliases {
                let alias = alias.trim();
                if !alias.is_empty() {
                    by_alias
                        .entry(alias.to_owned())
                        .or_default()
                        .push(id.clone());
                }
            }
        }
        Self {
            contents,
            by_title,
            by_alias,
        }
    }

    /// Resolve `id:<hex>`, a Content ID, a title, or an alias. `#fragment` is
    /// ignored for resolution; an ambiguous title or alias resolves to nothing.
    pub fn resolve(&self, target: &str) -> Option<&'a Content> {
        let base = link_target_base(target);
        if base.is_empty() {
            return None;
        }
        if let Some(content) = self.contents.get(base) {
            return Some(content);
        }
        if base.len() == 64 && base.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let lower = base.to_ascii_lowercase();
            if let Some(content) = self.contents.get(&lower) {
                return Some(content);
            }
        }
        if let Some(ids) = self.by_title.get(base) {
            if ids.len() == 1 {
                return self.contents.get(&ids[0]);
            }
            if ids.len() > 1 {
                return None;
            }
        }
        if let Some(ids) = self.by_alias.get(base)
            && ids.len() == 1
        {
            return self.contents.get(&ids[0]);
        }
        None
    }

    /// The title of an authored link that names no existing page and is not
    /// ambiguous, so it can stand in the link graph as a shared uncreated
    /// reference. Canonical `id:` links name Content and never become a
    /// creatable title node.
    pub fn missing_title(&self, target: &str) -> Option<String> {
        let raw = target.trim();
        if raw.starts_with("id:") {
            return None;
        }
        let base = link_target_base(raw);
        if base.is_empty()
            || self.contents.contains_key(base)
            || self.by_title.contains_key(base)
            || self.by_alias.contains_key(base)
        {
            return None;
        }
        if base.len() == 64 && base.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(base.to_owned())
    }
}

/// The graph node for a missing page title. Shared across core and GUI so a
/// missing reference has one stable identity.
pub fn missing_node_key(title: &str) -> String {
    format!("missing:{title}")
}

fn is_missing_node(id: &str) -> bool {
    id.starts_with("missing:")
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
    _resolver: LinkResolver<'a>,
    outgoing: BTreeMap<String, Vec<String>>,
    incoming: BTreeMap<String, Vec<String>>,
    /// Every outgoing target including uncreated titles (`missing:<title>`),
    /// used by the 2-hop routes while the public link lists keep existing
    /// Content only.
    edges: BTreeMap<String, Vec<String>>,
    incoming_all: BTreeMap<String, Vec<String>>,
    thumbnails: BTreeMap<String, String>,
}

impl<'a> LinkView<'a> {
    pub fn new(contents: &'a BTreeMap<String, Content>) -> Self {
        let resolver = LinkResolver::new(contents);
        let mut outgoing: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut incoming: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut incoming_all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut thumbnails: BTreeMap<String, String> = BTreeMap::new();
        for (id, content) in contents {
            let mut targets = Vec::new();
            let mut all = Vec::new();
            for link in parse_links(&content.body) {
                if link.embed {
                    if !thumbnails.contains_key(id)
                        && let Some(target) = resolver.resolve(&link.target)
                        && target.kinds.iter().any(|kind| kind == "attachment")
                    {
                        thumbnails.insert(id.clone(), target.id.clone());
                    }
                    continue;
                }
                let target = if let Some(target) = resolver.resolve(&link.target) {
                    target.id.clone()
                } else if let Some(title) = resolver.missing_title(&link.target) {
                    missing_node_key(&title)
                } else {
                    continue;
                };
                if !all.iter().any(|existing| existing == &target) {
                    all.push(target.clone());
                }
                if !is_missing_node(&target) && !targets.iter().any(|existing| existing == &target)
                {
                    targets.push(target);
                }
            }
            for target in &all {
                if target == id {
                    continue;
                }
                let senders = incoming_all.entry(target.clone()).or_default();
                if !senders.iter().any(|sender| sender == id) {
                    senders.push(id.clone());
                }
                if !is_missing_node(target) {
                    let senders = incoming.entry(target.clone()).or_default();
                    if !senders.iter().any(|sender| sender == id) {
                        senders.push(id.clone());
                    }
                }
            }
            outgoing.insert(id.clone(), targets);
            edges.insert(id.clone(), all);
        }
        Self {
            _resolver: resolver,
            outgoing,
            incoming,
            edges,
            incoming_all,
            thumbnails,
        }
    }

    /// Distinct resolved outgoing targets, in first-link order. A self-link is
    /// included.
    pub fn outgoing(&self, id: &str) -> &[String] {
        self.outgoing.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Distinct senders that link to `id`. A page is never its own backlink.
    pub fn backlinks(&self, id: &str) -> &[String] {
        self.incoming.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The first attachment this page embeds, if any.
    pub fn thumbnail(&self, id: &str) -> Option<&str> {
        self.thumbnails.get(id).map(String::as_str)
    }

    /// Pages reachable from a backlink, excluding the page itself and its
    /// direct outgoing links. Uncreated titles are graph nodes too: a shared
    /// missing reference is shown as a 2-hop anchor with the other pages that
    /// refer to it as children, and a missing target through a backlink stays
    /// visible as an uncreated card.
    pub fn two_hop(&self, id: &str) -> Vec<TwoHopLink> {
        let direct: std::collections::BTreeSet<&str> = self
            .edges
            .get(id)
            .map(|targets| targets.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for via in self.backlinks(id) {
            let targets = self.edges.get(via).map(Vec::as_slice).unwrap_or(&[]);
            for target in targets {
                if target == id || direct.contains(target.as_str()) {
                    continue;
                }
                if seen.insert(target.clone()) {
                    out.push(TwoHopLink {
                        via: via.clone(),
                        target: target.clone(),
                    });
                }
            }
        }
        // Shared uncreated reference: pages that point at the same missing
        // title are grouped under that missing title as their via.
        if let Some(targets) = self.edges.get(id) {
            for missing in targets.iter().filter(|target| is_missing_node(target)) {
                let referrers = self
                    .incoming_all
                    .get(missing)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for other in referrers {
                    if other == id || direct.contains(other.as_str()) {
                        continue;
                    }
                    if seen.insert(other.clone()) {
                        out.push(TwoHopLink {
                            via: missing.clone(),
                            target: other.clone(),
                        });
                    }
                }
            }
        }
        out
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
}
