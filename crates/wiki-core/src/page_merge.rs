//! Page duplicate detection, content-id reference rewriting, and page merge planning.
//!
//! The functions here are pure: they never read or write a node. The CLI
//! supplies node values after stripping the dedicated `wiki.title`,
//! `wiki.tags`, and `wiki.aliases` attributes, then turns the resulting plan
//! into management-plane `save-batch` operations.

use std::collections::{BTreeMap, BTreeSet};

use crate::{normalize_search, parse_interpreter_calls, parse_links, scan_embedded_blocks};

/// One `(namespace, key)` attribute name.
pub type AttrKey = (String, String);

/// JSON-shaped attribute value used by the pure merge planner.
///
/// Numbers are kept as their exact decimal spelling so the CLI can convert
/// back to the node's normalized `Number` type without a JSON round trip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<MergeValue>),
    Object(BTreeMap<String, MergeValue>),
}

impl MergeValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }
}

/// A page as the merge planner sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiPage {
    pub id: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    pub kinds: BTreeSet<String>,
    /// All attributes except `wiki.title`, `wiki.tags`, and `wiki.aliases`
    /// (those are represented by the dedicated fields above).
    pub attributes: BTreeMap<AttrKey, MergeValue>,
    pub body: String,
    pub created: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub updated_label: String,
    pub is_page: bool,
    pub conflicted: bool,
}

impl WikiPage {
    pub fn summary(&self, references: usize) -> PageSummary {
        PageSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            aliases: self.aliases.clone(),
            tags: self.tags.clone(),
            kinds: self.kinds.clone(),
            created: self.created.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            updated_label: self.updated_label.clone(),
            body_bytes: self.body.len(),
            references,
        }
    }
}

/// Material used to choose the surviving page of an exact duplicate group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageSummary {
    pub id: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    pub kinds: BTreeSet<String>,
    pub created: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub updated_label: String,
    pub body_bytes: usize,
    pub references: usize,
}

/// A single `[[...]]` replacement in a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRewrite {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
}

/// Result of rewriting source-id links in one body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRewriteResult {
    pub body: String,
    pub rewrites: Vec<LinkRewrite>,
}

impl LinkRewriteResult {
    pub fn changed(&self) -> bool {
        !self.rewrites.is_empty()
    }
}

/// A known reference-valued attribute that changed to the surviving id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeRewrite {
    pub key: AttrKey,
    pub before: MergeValue,
    pub after: MergeValue,
}

/// Why a `save-batch` plan cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeBlocker {
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MergePreference {
    Target,
    Source,
}

/// A value difference between target and source attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeConflict {
    pub key: AttrKey,
    pub target: MergeValue,
    pub source: MergeValue,
    /// `None` means the default policy rejected the merge.
    pub decision: Option<MergePreference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReferenceWarningKind {
    Query,
    CanonicalFence,
    Interpreter,
    OtherAttributeShape,
    UnknownAttribute,
}

impl ReferenceWarningKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::CanonicalFence => "canonical_fence",
            Self::Interpreter => "interpreter",
            Self::OtherAttributeShape => "known_attribute_shape",
            Self::UnknownAttribute => "unknown_attribute",
        }
    }
}

/// A reference warning that is not tied to a page id yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyReferenceWarning {
    pub line: usize,
    pub kind: ReferenceWarningKind,
    pub message: String,
    pub excerpt: String,
}

/// A warning exposed by the merge planner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeWarning {
    pub page_id: String,
    pub line: Option<usize>,
    pub attribute: Option<AttrKey>,
    pub kind: ReferenceWarningKind,
    pub message: String,
    pub excerpt: String,
}

/// An edit to a page other than the target; the source is deleted, not edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageEdit {
    pub id: String,
    pub body: String,
    pub body_changed: bool,
    pub body_replacements: Vec<LinkRewrite>,
    /// Attributes that must be set to these values by the edit.
    pub attribute_changes: BTreeMap<AttrKey, MergeValue>,
    pub attribute_rewrites: Vec<AttributeRewrite>,
}

/// Result of planning one page merge. The node-specific batch encoding and
/// request-id handling stay in the CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergePlan {
    pub target_original: WikiPage,
    pub source: WikiPage,
    /// Target after body rewrite, source-body append, tag/alias union, and
    /// attribute merge. `wiki.title` is deliberately not part of this value;
    /// the CLI sets it explicitly as an optimistic title pin.
    pub target: WikiPage,
    pub append_source_body: bool,
    pub target_body_replacements: Vec<LinkRewrite>,
    pub source_body_replacements: Vec<LinkRewrite>,
    pub target_attribute_rewrites: Vec<AttributeRewrite>,
    pub source_attribute_rewrites: Vec<AttributeRewrite>,
    pub edits: Vec<PageEdit>,
    pub attribute_conflicts: Vec<AttributeConflict>,
    pub warnings: Vec<MergeWarning>,
    pub blockers: Vec<MergeBlocker>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DuplicateKind {
    TitleTitle,
    AliasAlias,
    TitleAlias,
    Near,
}

impl DuplicateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TitleTitle => "title-title",
            Self::AliasAlias => "alias-alias",
            Self::TitleAlias => "title-alias",
            Self::Near => "near",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub kind: DuplicateKind,
    pub name: String,
    pub pages: Vec<PageSummary>,
}

fn is_256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn lower_id(value: &str) -> Option<String> {
    is_256_hex(value).then(|| value.to_ascii_lowercase())
}

fn contains_id_case_insensitive(text: &str, id_lower: &str) -> bool {
    !id_lower.is_empty() && text.to_ascii_lowercase().contains(id_lower)
}

fn excerpt(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\r' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Rewrite direct content-id references to `from` into `to`.
///
/// Both `id:<64hex>` and bare 64-hex targets are recognized. The `!` embed
/// marker, `#fragment`, `|label`, and surrounding whitespace are preserved.
/// Title references, code fences, and inline code are not changed.
pub fn rewrite_content_id_links(body: &str, from: &str, to: &str) -> LinkRewriteResult {
    let (Some(from_lower), Some(to_lower)) = (lower_id(from), lower_id(to)) else {
        return LinkRewriteResult {
            body: body.to_owned(),
            rewrites: Vec::new(),
        };
    };

    let mut rewrites = Vec::new();
    for link in parse_links(body) {
        let open = if link.embed { 3 } else { 2 };
        let Some(inner_start) = link.start.checked_add(open) else {
            continue;
        };
        let Some(inner_end) = link.end.checked_sub(2) else {
            continue;
        };
        if inner_start > inner_end || inner_end > body.len() {
            continue;
        }
        let inner = &body[inner_start..inner_end];
        let (target_part, label) = match inner.split_once('|') {
            Some((target, label)) => (target, Some(label)),
            None => (inner, None),
        };
        let (head, fragment) = match target_part.split_once('#') {
            Some((head, fragment)) => (head, Some(fragment)),
            None => (target_part, None),
        };
        let trimmed = head.trim();
        let id_text = trimmed.strip_prefix("id:").unwrap_or(trimmed);
        if !is_256_hex(id_text) || id_text.to_ascii_lowercase() != from_lower {
            continue;
        }

        let leading_len = head.len() - head.trim_start().len();
        let trailing_start = head.trim_end().len();
        let leading = &head[..leading_len];
        let trailing = &head[trailing_start..];

        let mut new_target = format!("{leading}id:{to_lower}{trailing}");
        if let Some(fragment) = fragment {
            new_target.push('#');
            new_target.push_str(fragment);
        }
        let after = match label {
            Some(label) => format!("{new_target}|{label}"),
            None => new_target,
        };
        if after != inner {
            rewrites.push(LinkRewrite {
                line: link.line,
                start: inner_start,
                end: inner_end,
                before: inner.to_owned(),
                after,
            });
        }
    }

    if rewrites.is_empty() {
        return LinkRewriteResult {
            body: body.to_owned(),
            rewrites,
        };
    }

    let mut out = body.to_owned();
    rewrites.sort_by_key(|rewrite| rewrite.start);
    for rewrite in rewrites.iter().rev() {
        if rewrite.start <= rewrite.end && rewrite.end <= out.len() {
            out.replace_range(rewrite.start..rewrite.end, &rewrite.after);
        }
    }
    LinkRewriteResult {
        body: out,
        rewrites,
    }
}

fn fence_open(line: &str) -> Option<(char, usize)> {
    let mut text = line.trim_start();
    if let Some(rest) = text.strip_prefix('!') {
        text = rest;
    }
    let ch = text.chars().next()?;
    if !matches!(ch, '`' | '~') {
        return None;
    }
    let len = text
        .chars()
        .take_while(|candidate| *candidate == ch)
        .count();
    (len >= 3).then_some((ch, len))
}

fn fence_closes(line: &str, ch: char, len: usize) -> bool {
    let text = line.trim();
    let run = text
        .chars()
        .take_while(|candidate| *candidate == ch)
        .count();
    run >= len && text[run..].trim().is_empty()
}

/// Scan query conditions, canonical `!` fences, and Interpreter arguments for
/// a source content id. These are not rewritten automatically.
pub fn scan_body_id_warnings(body: &str, source_id: &str) -> Vec<BodyReferenceWarning> {
    let Some(source_lower) = lower_id(source_id) else {
        return Vec::new();
    };
    let mut warnings = Vec::new();

    // `!{{ ... }}` is a whole-line block. Skip both plain code fences and
    // `!`-prefixed fenced blocks while looking for it.
    let mut fence = None::<(char, usize)>;
    for (index, line) in body.split_inclusive('\n').enumerate() {
        let text = line.trim_end_matches(['\r', '\n']);
        if let Some((ch, len)) = fence {
            if fence_closes(text, ch, len) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = fence_open(text) {
            fence = Some(open);
            continue;
        }
        let trimmed = text.trim();
        if trimmed.starts_with("!{{")
            && trimmed.ends_with("}}")
            && contains_id_case_insensitive(trimmed, &source_lower)
        {
            warnings.push(BodyReferenceWarning {
                line: index + 1,
                kind: ReferenceWarningKind::Query,
                message: "query condition contains the source Content ID; not rewritten".to_owned(),
                excerpt: excerpt(trimmed, 200),
            });
        }
    }

    if let Ok(blocks) = scan_embedded_blocks(body) {
        for block in blocks {
            let Some(id) = block.spec.id.as_deref() else {
                continue;
            };
            if !id.eq_ignore_ascii_case(&source_lower) {
                continue;
            }
            let line = body[..block.start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            warnings.push(BodyReferenceWarning {
                line,
                kind: ReferenceWarningKind::CanonicalFence,
                message: "canonical `!` fence references the source Content ID; not rewritten"
                    .to_owned(),
                excerpt: excerpt(body[block.start..block.end].trim(), 200),
            });
        }
    }

    for call in parse_interpreter_calls(body) {
        if contains_id_case_insensitive(&call.args, &source_lower) {
            warnings.push(BodyReferenceWarning {
                line: call.line,
                kind: ReferenceWarningKind::Interpreter,
                message: "Interpreter argument contains the source Content ID; not rewritten"
                    .to_owned(),
                excerpt: excerpt(body[call.start..call.end].trim(), 200),
            });
        }
    }

    warnings.sort_by_key(|warning| warning.line);
    warnings
}

/// Attributes that carry a Content ID by contract.
pub fn is_known_id_attribute(namespace: &str, key: &str) -> bool {
    matches!(
        (namespace, key),
        ("wiki", "template")
            | ("wiki", "daily-template")
            | ("user", "daily-template")
            | ("user", "new-page-template")
    )
}

fn is_machine_managed_key(namespace: &str, key: &str) -> bool {
    matches!(
        (namespace, key),
        ("wiki", "title")
            | ("wiki", "type")
            | ("wiki", "format")
            | ("wiki", "language")
            | ("wiki", "created_at")
            | ("wiki", "updated_at")
            | ("wiki", "updated_label")
            | ("wiki", "schema")
    )
}

fn is_typed_page_key(namespace: &str, key: &str) -> bool {
    matches!(
        (namespace, key),
        ("wiki", "title") | ("wiki", "tags") | ("wiki", "aliases")
    )
}

/// Replace exact source-id strings in known reference attributes.
pub fn rewrite_known_reference_attributes(
    attributes: &BTreeMap<AttrKey, MergeValue>,
    from: &str,
    to: &str,
) -> (BTreeMap<AttrKey, MergeValue>, Vec<AttributeRewrite>) {
    let (Some(from_lower), Some(to_lower)) = (lower_id(from), lower_id(to)) else {
        return (attributes.clone(), Vec::new());
    };
    let mut out = attributes.clone();
    let mut rewrites = Vec::new();
    for (key, value) in attributes {
        if !is_known_id_attribute(&key.0, &key.1) {
            continue;
        }
        let MergeValue::String(text) = value else {
            continue;
        };
        if text.to_ascii_lowercase() != from_lower {
            continue;
        }
        let after = MergeValue::String(to_lower.clone());
        out.insert(key.clone(), after.clone());
        rewrites.push(AttributeRewrite {
            key: key.clone(),
            before: value.clone(),
            after,
        });
    }
    (out, rewrites)
}

fn find_id_in_value(value: &MergeValue, id_lower: &str) -> Option<String> {
    match value {
        MergeValue::String(text) => {
            contains_id_case_insensitive(text, id_lower).then(|| excerpt(text, 120))
        }
        MergeValue::Array(items) => items
            .iter()
            .find_map(|item| find_id_in_value(item, id_lower)),
        MergeValue::Object(map) => map
            .values()
            .find_map(|item| find_id_in_value(item, id_lower)),
        MergeValue::Null | MergeValue::Bool(_) | MergeValue::Number(_) => None,
    }
}

/// Warn about a source id in attributes that the merge does not rewrite.
pub fn scan_attribute_id_warnings(
    page_id: &str,
    attributes: &BTreeMap<AttrKey, MergeValue>,
    source_id: &str,
) -> Vec<MergeWarning> {
    let Some(source_lower) = lower_id(source_id) else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (key, value) in attributes {
        let known = is_known_id_attribute(&key.0, &key.1);
        if known
            && let MergeValue::String(text) = value
            && text.eq_ignore_ascii_case(&source_lower)
        {
            continue;
        }
        let Some(found) = find_id_in_value(value, &source_lower) else {
            continue;
        };
        warnings.push(MergeWarning {
            page_id: page_id.to_owned(),
            line: None,
            attribute: Some(key.clone()),
            kind: if known {
                ReferenceWarningKind::OtherAttributeShape
            } else {
                ReferenceWarningKind::UnknownAttribute
            },
            message: if known {
                "known reference attribute has a non-id or compound value containing the source Content ID; not rewritten".to_owned()
            } else {
                "unknown attribute contains the source Content ID; not rewritten".to_owned()
            },
            excerpt: found,
        });
    }
    warnings
}

fn resolve_reference(
    target: &str,
    pages_by_id: &BTreeMap<String, &WikiPage>,
    by_title: &BTreeMap<String, Vec<String>>,
    by_alias: &BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let raw = target.trim();
    let target = raw.split('|').next().unwrap_or(raw).trim();
    let before_fragment = target.split('#').next().unwrap_or(target).trim();
    let id = before_fragment
        .strip_prefix("id:")
        .unwrap_or(before_fragment);
    if is_256_hex(id) {
        let id = id.to_ascii_lowercase();
        return pages_by_id.contains_key(&id).then_some(id);
    }
    if let Some(ids) = by_title.get(before_fragment) {
        return (ids.len() == 1).then(|| ids[0].clone());
    }
    by_alias
        .get(before_fragment)
        .and_then(|ids| (ids.len() == 1).then(|| ids[0].clone()))
}

/// Count distinct source pages that reference each Content ID by body link,
/// embed, or a known ID-valued attribute. Self-references are excluded.
pub fn reference_counts(pages: &[WikiPage]) -> BTreeMap<String, usize> {
    let mut pages_by_id = BTreeMap::new();
    let mut by_title: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut by_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for page in pages {
        let id = page.id.to_ascii_lowercase();
        pages_by_id.insert(id.clone(), page);
        let title = page.title.trim();
        if !title.is_empty() {
            by_title
                .entry(title.to_owned())
                .or_default()
                .push(id.clone());
        }
        let mut aliases = BTreeSet::new();
        for alias in &page.aliases {
            let alias = alias.trim();
            if !alias.is_empty() && aliases.insert(alias.to_owned()) {
                by_alias
                    .entry(alias.to_owned())
                    .or_default()
                    .push(id.clone());
            }
        }
    }

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for page in pages {
        let source_id = page.id.to_ascii_lowercase();
        let mut targets = BTreeSet::new();
        for link in parse_links(&page.body) {
            if let Some(target) =
                resolve_reference(&link.target, &pages_by_id, &by_title, &by_alias)
                && target != source_id
            {
                targets.insert(target);
            }
        }
        for (key, value) in &page.attributes {
            if !is_known_id_attribute(&key.0, &key.1) {
                continue;
            }
            let MergeValue::String(text) = value else {
                continue;
            };
            if !is_256_hex(text) {
                continue;
            }
            let target = text.to_ascii_lowercase();
            if pages_by_id.contains_key(&target) && target != source_id {
                targets.insert(target);
            }
        }
        for target in targets {
            *counts.entry(target).or_default() += 1;
        }
    }
    counts.into_iter().filter(|(_, count)| *count > 0).collect()
}

fn summary_group(
    kind: DuplicateKind,
    name: &str,
    ids: &BTreeSet<String>,
    summaries: &BTreeMap<String, &PageSummary>,
) -> Option<DuplicateGroup> {
    let mut pages: Vec<PageSummary> = ids
        .iter()
        .filter_map(|id| summaries.get(id).map(|page| (*page).clone()))
        .collect();
    if pages.len() < 2 {
        return None;
    }
    sort_summaries(&mut pages);
    Some(DuplicateGroup {
        kind,
        name: name.to_owned(),
        pages,
    })
}

fn sort_summaries(pages: &mut [PageSummary]) {
    pages.sort_by(|left, right| {
        left.created
            .cmp(&right.created)
            .then_with(|| left.id.cmp(&right.id))
    });
}

/// The normal form used only for approximate duplicate candidates.
pub fn near_name_key(name: &str) -> String {
    normalize_search(name)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Find title-title, alias-alias, and title-alias collisions, plus (when
/// requested) NFKC/case/whitespace approximate candidates.
pub fn find_duplicate_groups(pages: &[PageSummary], include_near: bool) -> Vec<DuplicateGroup> {
    let mut summaries: BTreeMap<String, &PageSummary> = BTreeMap::new();
    for page in pages {
        summaries.insert(page.id.clone(), page);
    }

    let mut by_title: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut by_alias: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut names = BTreeSet::new();
    for page in pages {
        let title = page.title.trim();
        if !title.is_empty() {
            by_title
                .entry(title.to_owned())
                .or_default()
                .insert(page.id.clone());
            names.insert(title.to_owned());
        }
        let mut seen_aliases = BTreeSet::new();
        for alias in &page.aliases {
            let alias = alias.trim();
            if alias.is_empty() || !seen_aliases.insert(alias.to_owned()) {
                continue;
            }
            by_alias
                .entry(alias.to_owned())
                .or_default()
                .insert(page.id.clone());
            names.insert(alias.to_owned());
        }
    }

    let mut groups = Vec::new();
    for name in &names {
        let titles = by_title.get(name).cloned().unwrap_or_default();
        let aliases = by_alias.get(name).cloned().unwrap_or_default();
        if titles.len() >= 2
            && let Some(group) = summary_group(DuplicateKind::TitleTitle, name, &titles, &summaries)
        {
            groups.push(group);
        }
        if aliases.len() >= 2
            && let Some(group) =
                summary_group(DuplicateKind::AliasAlias, name, &aliases, &summaries)
        {
            groups.push(group);
        }
        if !titles.is_empty() {
            let mut cross = titles.clone();
            cross.extend(aliases.iter().filter(|id| !titles.contains(*id)).cloned());
            if cross.len() >= 2
                && let Some(group) =
                    summary_group(DuplicateKind::TitleAlias, name, &cross, &summaries)
            {
                groups.push(group);
            }
        }
    }

    if include_near {
        let mut by_near: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        for page in pages {
            let mut page_names = Vec::new();
            if !page.title.trim().is_empty() {
                page_names.push(page.title.trim().to_owned());
            }
            page_names.extend(
                page.aliases
                    .iter()
                    .map(|alias| alias.trim().to_owned())
                    .filter(|alias| !alias.is_empty()),
            );
            for name in page_names {
                let key = near_name_key(&name);
                if key.is_empty() {
                    continue;
                }
                let entry = by_near.entry(key).or_default();
                entry.0.insert(page.id.clone());
                entry.1.insert(name);
            }
        }
        for (key, (ids, raw_names)) in by_near {
            // Pure exact duplicates are already represented by exact groups.
            if raw_names.len() < 2 {
                continue;
            }
            if let Some(group) = summary_group(DuplicateKind::Near, &key, &ids, &summaries) {
                groups.push(group);
            }
        }
    }

    groups.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.name.cmp(&right.name))
    });
    groups
}

/// Join target-first with source and remove blank/duplicate entries.
pub fn union_names(target: &[String], source: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in target.iter().chain(source) {
        let value = value.trim();
        if !value.is_empty() && !out.iter().any(|existing| existing == value) {
            out.push(value.to_owned());
        }
    }
    out
}

/// Concatenate the two bodies exactly as specified, or return `None` when the
/// source is empty or already identical.
pub fn merge_bodies(target: &str, source: &str) -> Option<String> {
    if source.is_empty() || source == target {
        None
    } else {
        Some(format!("{target}\n\n---\n\n{source}"))
    }
}

fn add_warning(warnings: &mut Vec<MergeWarning>, page_id: &str, warning: BodyReferenceWarning) {
    warnings.push(MergeWarning {
        page_id: page_id.to_owned(),
        line: Some(warning.line),
        attribute: None,
        kind: warning.kind,
        message: warning.message,
        excerpt: warning.excerpt,
    });
}

fn attribute_changes(
    before: &BTreeMap<AttrKey, MergeValue>,
    after: &BTreeMap<AttrKey, MergeValue>,
) -> BTreeMap<AttrKey, MergeValue> {
    let mut changes = BTreeMap::new();
    for (key, value) in after {
        if before.get(key) != Some(value) {
            changes.insert(key.clone(), value.clone());
        }
    }
    changes
}

/// Plan a merge of `source_id` into `target_id`.
///
/// The target and source must exist in `pages`. Identity, page-kind,
/// title-equality, conflict-state, and attribute-conflict blockers are
/// returned in the plan instead of being treated as I/O errors.
pub fn plan_page_merge(
    pages: &[WikiPage],
    target_id: &str,
    source_id: &str,
    preference: Option<MergePreference>,
) -> MergePlan {
    let target = pages
        .iter()
        .find(|page| page.id.eq_ignore_ascii_case(target_id))
        .cloned()
        .expect("target page must be present");
    let source = pages
        .iter()
        .find(|page| page.id.eq_ignore_ascii_case(source_id))
        .cloned()
        .expect("source page must be present");

    let mut blockers = Vec::new();
    if target.id.eq_ignore_ascii_case(&source.id) {
        blockers.push(MergeBlocker {
            code: "same_page",
            message: "source and target are the same Content".to_owned(),
        });
        return MergePlan {
            target_original: target.clone(),
            source,
            target,
            append_source_body: false,
            target_body_replacements: Vec::new(),
            source_body_replacements: Vec::new(),
            target_attribute_rewrites: Vec::new(),
            source_attribute_rewrites: Vec::new(),
            edits: Vec::new(),
            attribute_conflicts: Vec::new(),
            warnings: Vec::new(),
            blockers,
        };
    }

    if !target.is_page || !source.is_page {
        blockers.push(MergeBlocker {
            code: "not_page",
            message: "both source and target must be wiki pages".to_owned(),
        });
    }
    if !target.kinds.contains("wiki") || !source.kinds.contains("wiki") {
        blockers.push(MergeBlocker {
            code: "missing_wiki_kind",
            message: "both source and target must have the wiki kind".to_owned(),
        });
    }
    if target.kinds != source.kinds {
        blockers.push(MergeBlocker {
            code: "kinds_mismatch",
            message: format!(
                "source kinds {:?} differ from target kinds {:?}",
                source.kinds, target.kinds
            ),
        });
    }
    if target.title.trim().is_empty() || source.title.trim().is_empty() {
        blockers.push(MergeBlocker {
            code: "missing_title",
            message: "source and target must both have a title".to_owned(),
        });
    } else if target.title.trim() != source.title.trim() {
        blockers.push(MergeBlocker {
            code: "title_mismatch",
            message: format!(
                "titles differ after trim: target {:?}, source {:?}",
                target.title.trim(),
                source.title.trim()
            ),
        });
    }
    if target.conflicted {
        blockers.push(MergeBlocker {
            code: "conflicted",
            message: format!("target {} is conflicted", target.id),
        });
    }
    if source.conflicted {
        blockers.push(MergeBlocker {
            code: "conflicted",
            message: format!("source {} is conflicted", source.id),
        });
    }

    let target_body = rewrite_content_id_links(&target.body, &source.id, &target.id);
    let source_body = rewrite_content_id_links(&source.body, &source.id, &target.id);
    let (target_attributes, target_attribute_rewrites) =
        rewrite_known_reference_attributes(&target.attributes, &source.id, &target.id);
    let (source_attributes, source_attribute_rewrites) =
        rewrite_known_reference_attributes(&source.attributes, &source.id, &target.id);

    let mut warnings = Vec::new();
    for page in pages {
        for warning in scan_body_id_warnings(&page.body, &source.id) {
            add_warning(&mut warnings, &page.id, warning);
        }
        warnings.extend(scan_attribute_id_warnings(
            &page.id,
            &page.attributes,
            &source.id,
        ));
    }

    let mut final_attributes = target_attributes.clone();
    let mut attribute_conflicts = Vec::new();
    for (key, source_value) in &source_attributes {
        if is_typed_page_key(&key.0, &key.1) || is_machine_managed_key(&key.0, &key.1) {
            continue;
        }
        let Some(target_value) = final_attributes.get(key) else {
            final_attributes.insert(key.clone(), source_value.clone());
            continue;
        };
        if target_value == source_value {
            continue;
        }
        let decision = preference;
        attribute_conflicts.push(AttributeConflict {
            key: key.clone(),
            target: target_value.clone(),
            source: source_value.clone(),
            decision,
        });
        match preference {
            Some(MergePreference::Target) => {}
            Some(MergePreference::Source) => {
                final_attributes.insert(key.clone(), source_value.clone());
            }
            None => {
                blockers.push(MergeBlocker {
                    code: "attribute_conflict",
                    message: format!(
                        "attribute {}.{} differs; use --prefer target|source",
                        key.0, key.1
                    ),
                });
            }
        }
    }

    let final_aliases = union_names(&target.aliases, &source.aliases);
    let final_tags = union_names(&target.tags, &source.tags);
    let append_source_body = !source_body.body.is_empty() && source_body.body != target_body.body;
    let final_body = match merge_bodies(&target_body.body, &source_body.body) {
        Some(merged) => merged,
        None => target_body.body.clone(),
    };

    let target_final = WikiPage {
        body: final_body,
        aliases: final_aliases,
        tags: final_tags,
        attributes: final_attributes,
        ..target.clone()
    };

    let mut edits = Vec::new();
    for page in pages {
        if page.id.eq_ignore_ascii_case(&target.id) || page.id.eq_ignore_ascii_case(&source.id) {
            continue;
        }
        let body = rewrite_content_id_links(&page.body, &source.id, &target.id);
        let (attributes, rewrites) =
            rewrite_known_reference_attributes(&page.attributes, &source.id, &target.id);
        let changes = attribute_changes(&page.attributes, &attributes);
        let body_changed = body.body != page.body;
        if !body_changed && changes.is_empty() {
            continue;
        }
        edits.push(PageEdit {
            id: page.id.clone(),
            body: body.body,
            body_changed,
            body_replacements: body.rewrites,
            attribute_changes: changes,
            attribute_rewrites: rewrites,
        });
    }
    edits.sort_by(|left, right| left.id.cmp(&right.id));
    warnings.sort_by(|left, right| {
        left.page_id
            .cmp(&right.page_id)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.attribute.cmp(&right.attribute))
    });

    MergePlan {
        target_original: target,
        source,
        target: target_final,
        append_source_body,
        target_body_replacements: target_body.rewrites,
        source_body_replacements: source_body.rewrites,
        target_attribute_rewrites,
        source_attribute_rewrites,
        edits,
        attribute_conflicts,
        warnings,
        blockers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> String {
        format!("{n:064x}")
    }

    fn page(id_value: &str, title: &str, body: &str) -> WikiPage {
        WikiPage {
            id: id_value.to_owned(),
            title: title.to_owned(),
            aliases: Vec::new(),
            tags: Vec::new(),
            kinds: BTreeSet::from(["wiki".to_owned()]),
            attributes: BTreeMap::new(),
            body: body.to_owned(),
            created: "2026-01-01".to_owned(),
            created_at: 1,
            updated_at: 1,
            updated_label: String::new(),
            is_page: true,
            conflicted: false,
        }
    }

    fn summary(id_value: &str, title: &str, aliases: &[&str], created: &str) -> PageSummary {
        PageSummary {
            id: id_value.to_owned(),
            title: title.to_owned(),
            aliases: aliases.iter().map(|value| (*value).to_owned()).collect(),
            tags: Vec::new(),
            kinds: BTreeSet::from(["wiki".to_owned()]),
            created: created.to_owned(),
            created_at: 1,
            updated_at: 1,
            updated_label: String::new(),
            body_bytes: 0,
            references: 0,
        }
    }

    #[test]
    fn rewrites_id_links_in_every_form_and_preserves_syntax() {
        let from = id(2);
        let to = id(1);
        let upper = from.to_ascii_uppercase();
        let other = id(9);
        let body = format!(
            "[[id:{from}]] [[id:{from}|label]] ![[id:{from}#frag|label]] [[{upper}]] ![[{from}#frag]] [[id:{upper}|upper]] [[id:{other}]] x [[id:{from}]] y\n`[[id:{from}]]`\n```\n[[id:{from}]]\n```\n"
        );
        let result = rewrite_content_id_links(&body, &from, &to);
        assert_eq!(
            result.body,
            format!(
                "[[id:{to}]] [[id:{to}|label]] ![[id:{to}#frag|label]] [[id:{to}]] ![[id:{to}#frag]] [[id:{to}|upper]] [[id:{other}]] x [[id:{to}]] y\n`[[id:{from}]]`\n```\n[[id:{from}]]\n```\n"
            )
        );
        assert_eq!(result.rewrites.len(), 7);
        assert_eq!(result.rewrites[0].line, 1);
        assert_eq!(result.rewrites[6].line, 1);
    }

    #[test]
    fn leaves_title_links_and_other_ids_alone() {
        let from = id(2);
        let to = id(1);
        let body = format!("[[Obsidian]] [[id:{}]] [[{}]]", id(9), id(9));
        let result = rewrite_content_id_links(&body, &from, &to);
        assert_eq!(result.body, body);
        assert!(!result.changed());
    }

    #[test]
    fn rewrites_known_reference_attributes_and_warns_on_other_shapes() {
        let from = id(2);
        let to = id(1);
        let attributes = BTreeMap::from([
            (
                ("wiki".to_owned(), "template".to_owned()),
                MergeValue::String(from.clone()),
            ),
            (
                ("user".to_owned(), "daily-template".to_owned()),
                MergeValue::String(from.clone()),
            ),
            (
                ("user".to_owned(), "new-page-template".to_owned()),
                MergeValue::String(from.clone()),
            ),
            (
                ("wiki".to_owned(), "daily-template".to_owned()),
                MergeValue::String(from.clone()),
            ),
            (
                ("user".to_owned(), "note".to_owned()),
                MergeValue::String(format!("see {from} here")),
            ),
            (
                ("wiki".to_owned(), "template-list".to_owned()),
                MergeValue::Array(vec![MergeValue::String(from.clone())]),
            ),
        ]);
        let (rewritten, rewrites) = rewrite_known_reference_attributes(&attributes, &from, &to);
        assert_eq!(rewrites.len(), 4);
        assert_eq!(
            rewritten.get(&("wiki".to_owned(), "template".to_owned())),
            Some(&MergeValue::String(to.clone()))
        );
        assert_eq!(
            rewritten.get(&("user".to_owned(), "daily-template".to_owned())),
            Some(&MergeValue::String(to.clone()))
        );
        assert_eq!(
            rewritten.get(&("user".to_owned(), "note".to_owned())),
            Some(&MergeValue::String(format!("see {from} here")))
        );
        let warnings = scan_attribute_id_warnings("page", &attributes, &from);
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.kind == ReferenceWarningKind::UnknownAttribute)
        );

        let shape = BTreeMap::from([(
            ("wiki".to_owned(), "template".to_owned()),
            MergeValue::Array(vec![MergeValue::String(from.clone())]),
        )]);
        let shape_warnings = scan_attribute_id_warnings("page", &shape, &from);
        assert_eq!(shape_warnings.len(), 1);
        assert_eq!(
            shape_warnings[0].kind,
            ReferenceWarningKind::OtherAttributeShape
        );
    }

    #[test]
    fn warns_for_queries_fences_and_interpreter_arguments_but_not_code() {
        let from = id(2);
        let body = format!(
            "!{{{{ wiki.template = {from} }}}}\n![provider(arg={from})]\n!```ledger||{from}\n```\n```\n!{{{{ wiki.template = {from} }}}}\n![provider({from})]\n```\n"
        );
        let warnings = scan_body_id_warnings(&body, &from);
        assert_eq!(warnings.len(), 3);
        assert_eq!(warnings[0].kind, ReferenceWarningKind::Query);
        assert_eq!(warnings[0].line, 1);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.kind == ReferenceWarningKind::Interpreter)
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.kind == ReferenceWarningKind::CanonicalFence)
        );
    }

    #[test]
    fn classifies_exact_duplicates_and_separates_near_candidates() {
        let pages = vec![
            summary("zz", "Dup", &[], "2026-01-01"),
            summary("aa", "Dup", &[], "2026-01-01"),
            summary("bb", "Dup", &[], "2026-01-02"),
            summary("alias1", "Alias One", &["Shared"], "2026-01-01"),
            summary("alias2", "Alias Two", &["Shared"], "2026-01-01"),
            summary("mixed1", "Mixed", &[], "2026-01-01"),
            summary("mixed2", "Other", &["Mixed"], "2026-01-01"),
            summary("near1", "Rust", &[], "2026-01-01"),
            summary("near2", "rust", &[], "2026-01-01"),
            summary("near3", "ＲＵＳＴ", &[], "2026-01-01"),
            summary("near4", "A  B", &[], "2026-01-01"),
            summary("near5", "A B", &[], "2026-01-01"),
        ];
        let exact = find_duplicate_groups(&pages, false);
        assert!(exact.iter().all(|group| group.kind != DuplicateKind::Near));
        let title_title = exact
            .iter()
            .find(|group| group.kind == DuplicateKind::TitleTitle && group.name == "Dup")
            .unwrap();
        assert_eq!(
            title_title
                .pages
                .iter()
                .map(|page| page.id.as_str())
                .collect::<Vec<_>>(),
            ["aa", "zz", "bb"]
        );
        let alias_alias = exact
            .iter()
            .find(|group| group.kind == DuplicateKind::AliasAlias && group.name == "Shared")
            .unwrap();
        assert_eq!(alias_alias.pages.len(), 2);
        let title_alias = exact
            .iter()
            .find(|group| group.kind == DuplicateKind::TitleAlias && group.name == "Mixed")
            .unwrap();
        assert_eq!(title_alias.pages.len(), 2);

        let with_near = find_duplicate_groups(&pages, true);
        let near = with_near
            .iter()
            .filter(|group| group.kind == DuplicateKind::Near)
            .collect::<Vec<_>>();
        assert_eq!(near.len(), 2);
        assert!(
            near.iter()
                .any(|group| group.name == "rust" && group.pages.len() == 3)
        );
        assert!(
            near.iter()
                .any(|group| group.name == "a b" && group.pages.len() == 2)
        );
        assert!(
            with_near
                .iter()
                .any(|group| group.kind == DuplicateKind::TitleTitle)
        );
    }

    #[test]
    fn counts_distinct_referencing_pages_from_links_embeds_and_attributes() {
        let target = id(1);
        let other = id(2);
        let mut a = page(&target, "Target", "");
        a.aliases = vec!["Alias".to_owned()];
        let mut b = page(
            &other,
            "Other",
            &format!("[[Target]] ![[Alias]] [[id:{target}]]"),
        );
        b.attributes.insert(
            ("wiki".to_owned(), "template".to_owned()),
            MergeValue::String(target.clone()),
        );
        let c = page(&id(3), "Third", &format!("[[{target}]]"));
        let counts = reference_counts(&[a, b, c]);
        assert_eq!(counts.get(&target), Some(&2));
    }

    #[test]
    fn merges_bodies_only_when_needed() {
        assert_eq!(merge_bodies("A", "B"), Some("A\n\n---\n\nB".to_owned()));
        assert_eq!(merge_bodies("A", ""), None);
        assert_eq!(merge_bodies("A", "A"), None);
        assert_eq!(
            union_names(
                &[" A ".to_owned(), "".to_owned()],
                &["A".to_owned(), "B".to_owned()]
            ),
            ["A", "B"]
        );
    }

    fn merge_page(id_value: &str, title: &str, body: &str) -> WikiPage {
        page(id_value, title, body)
    }

    #[test]
    fn plans_body_attribute_and_reference_merge() {
        let target_id = id(1);
        let source_id = id(2);
        let other_id = id(3);
        let mut target = merge_page(
            &target_id,
            "Obsidian",
            &format!("[[id:{source_id}]] target"),
        );
        target.aliases = vec!["Target Alias".to_owned()];
        target.tags = vec!["target-tag".to_owned()];
        target.attributes.insert(
            ("wiki".to_owned(), "period".to_owned()),
            MergeValue::String("daily".to_owned()),
        );
        target.attributes.insert(
            ("user".to_owned(), "conflict".to_owned()),
            MergeValue::String("target".to_owned()),
        );
        target.attributes.insert(
            ("wiki".to_owned(), "updated_label".to_owned()),
            MergeValue::String("target-label".to_owned()),
        );
        let mut source = merge_page(
            &source_id,
            "Obsidian",
            &format!("[[id:{source_id}]] source"),
        );
        source.aliases = vec!["Source Alias".to_owned()];
        source.tags = vec!["source-tag".to_owned()];
        source.attributes.insert(
            ("wiki".to_owned(), "period".to_owned()),
            MergeValue::String("daily".to_owned()),
        );
        source.attributes.insert(
            ("user".to_owned(), "conflict".to_owned()),
            MergeValue::String("source".to_owned()),
        );
        source.attributes.insert(
            ("wiki".to_owned(), "updated_label".to_owned()),
            MergeValue::String("source-label".to_owned()),
        );
        source.attributes.insert(
            ("wiki".to_owned(), "format".to_owned()),
            MergeValue::String("source-format".to_owned()),
        );
        source.attributes.insert(
            ("user".to_owned(), "source-only".to_owned()),
            MergeValue::String("kept".to_owned()),
        );
        source.attributes.insert(
            ("wiki".to_owned(), "template".to_owned()),
            MergeValue::String(source_id.clone()),
        );
        let mut other = merge_page(
            &other_id,
            "Other",
            &format!("[[id:{source_id}]] ![[id:{source_id}]]"),
        );
        other.attributes.insert(
            ("wiki".to_owned(), "template".to_owned()),
            MergeValue::String(source_id.clone()),
        );

        let pages = vec![target, source, other];
        let blocked = plan_page_merge(&pages, &target_id, &source_id, None);
        assert!(
            blocked
                .blockers
                .iter()
                .any(|blocker| blocker.code == "attribute_conflict")
        );
        assert_eq!(
            blocked.target.body,
            format!("[[id:{target_id}]] target\n\n---\n\n[[id:{target_id}]] source")
        );
        assert_eq!(blocked.target.aliases, ["Target Alias", "Source Alias"]);
        assert_eq!(blocked.target.tags, ["target-tag", "source-tag"]);
        assert_eq!(
            blocked
                .target
                .attributes
                .get(&("wiki".to_owned(), "updated_label".to_owned())),
            Some(&MergeValue::String("target-label".to_owned()))
        );
        assert!(
            !blocked
                .target
                .attributes
                .contains_key(&("wiki".to_owned(), "format".to_owned()))
        );
        assert_eq!(
            blocked
                .target
                .attributes
                .get(&("user".to_owned(), "source-only".to_owned())),
            Some(&MergeValue::String("kept".to_owned()))
        );
        assert_eq!(blocked.edits.len(), 1);
        assert_eq!(
            blocked.edits[0].body,
            format!("[[id:{target_id}]] ![[id:{target_id}]]")
        );
        assert_eq!(
            blocked.edits[0]
                .attribute_changes
                .get(&("wiki".to_owned(), "template".to_owned())),
            Some(&MergeValue::String(target_id.clone()))
        );
        assert!(blocked.edits[0].body_replacements.len() == 2);

        let source_pref = plan_page_merge(
            &pages,
            &target_id,
            &source_id,
            Some(MergePreference::Source),
        );
        assert!(source_pref.blockers.is_empty());
        assert_eq!(
            source_pref
                .target
                .attributes
                .get(&("user".to_owned(), "conflict".to_owned())),
            Some(&MergeValue::String("source".to_owned()))
        );
        let target_pref = plan_page_merge(
            &pages,
            &target_id,
            &source_id,
            Some(MergePreference::Target),
        );
        assert_eq!(
            target_pref
                .target
                .attributes
                .get(&("user".to_owned(), "conflict".to_owned())),
            Some(&MergeValue::String("target".to_owned()))
        );
    }

    #[test]
    fn blocks_title_mismatch_kind_mismatch_and_same_page() {
        let a = merge_page(&id(1), "One", "");
        let b = merge_page(&id(2), "Two", "");
        let mismatched = plan_page_merge(&[a.clone(), b.clone()], &a.id, &b.id, None);
        assert!(
            mismatched
                .blockers
                .iter()
                .any(|blocker| blocker.code == "title_mismatch")
        );
        let same = plan_page_merge(&[a.clone(), b.clone()], &a.id, &a.id, None);
        assert!(
            same.blockers
                .iter()
                .any(|blocker| blocker.code == "same_page")
        );
        let mut c = merge_page(&id(3), "One", "");
        c.kinds.insert("template".to_owned());
        let kinds = plan_page_merge(&[a, c], &id(1), &id(3), None);
        assert!(
            kinds
                .blockers
                .iter()
                .any(|blocker| blocker.code == "kinds_mismatch")
        );
    }
}
