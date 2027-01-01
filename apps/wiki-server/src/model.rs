//! Wire model for the wiki JSON-RPC server.
//!
//! The `Workspace` and `Summary` shapes are the M0 contract used by
//! `apps/wiki-gui`; do not add or remove their keys. `Content` gained optional
//! `tags` / `aliases` fields, but they are omitted from JSON when empty so the
//! existing fixture payload is byte-shape compatible. `Summary` gained
//! `created`, copied from `Content`, so the GUI can order same-title candidates
//! by creation time (design.md §9 / D-58); it is always serialized and old
//! payloads that lack it read as an empty string.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// One Content attribute in the wire shape shared with the node App API.
/// `value` is arbitrary JSON so new namespaces and value shapes survive a
/// local store round trip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attribute {
    pub namespace: String,
    pub key: String,
    pub value: Value,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Attribute {
    #[cfg(test)]
    pub fn new(namespace: &str, key: &str, value: Value) -> Self {
        Self {
            namespace: namespace.to_owned(),
            key: key.to_owned(),
            value,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Content {
    pub id: String,
    #[serde(rename = "type")]
    pub content_type: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<Attribute>,
    /// Unknown top-level fields are kept so a newer writer's payload is not
    /// silently stripped by this store version.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    pub rev: u64,
    pub created: String,
    /// Creation time in Unix epoch microseconds. Zero on old records that
    /// only carry the `created` date string.
    #[serde(default)]
    pub created_at: i64,
    pub updated_at: i64,
    pub updated_label: String,
    /// Opaque basis token for a subsequent write. Empty only in a payload from
    /// a backend or store version that predates the token contract.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub edit_token: String,
    /// The identity of the change that produced this Content. The in-memory
    /// test backend mints one per committed mutation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub update_id: String,
    /// The selected body version. Used to recognise this app's save echo; it
    /// is not a causal ordering between Contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_update_id: Option<String>,
}

impl Content {
    #[cfg(test)]
    pub fn fixture(id: &str, content_type: &str, title: &str, body: String) -> Self {
        Self {
            id: id.to_owned(),
            content_type: content_type.to_owned(),
            title: title.to_owned(),
            body,
            format: None,
            language: None,
            kinds: vec!["wiki".to_owned()],
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            extra: BTreeMap::new(),
            rev: 1,
            created: "2026-10-02".to_owned(),
            created_at: 0,
            updated_at: 0,
            updated_label: String::new(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        }
    }

    pub fn is_page(&self) -> bool {
        self.content_type == "page"
    }

    pub fn is_snippet(&self) -> bool {
        self.content_type == "snippet"
    }

    /// Approximate serialized Content size used for the 1 MiB save limit.
    pub fn size_hint(&self) -> usize {
        self.title.len()
            + self.body.len()
            + self.format.as_deref().map_or(0, str::len)
            + self.language.as_deref().map_or(0, str::len)
            + self.kinds.iter().map(String::len).sum::<usize>()
            + self.tags.iter().map(String::len).sum::<usize>()
            + self.aliases.iter().map(String::len).sum::<usize>()
            + self
                .attributes
                .iter()
                .map(|attribute| {
                    attribute.namespace.len()
                        + attribute.key.len()
                        + attribute.value.to_string().len()
                        + 32
                })
                .sum::<usize>()
            + self.created.len()
            + self.updated_label.len()
            + 128
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub id: String,
    #[serde(rename = "type")]
    pub content_type: String,
    pub title: String,
    pub format: Option<String>,
    pub language: Option<String>,
    pub kinds: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<Attribute>,
    pub rev: u64,
    /// Copied from `Content` for the same-title chooser's
    /// `(created, id)` order (design.md §9 / D-58).
    pub created: String,
    /// Creation time in Unix epoch microseconds, copied from `Content`, so
    /// the chooser can use the shared D-58 order instead of a date string.
    #[serde(default)]
    pub created_at: i64,
    /// Last write time in Unix epoch microseconds. The home's updated sort
    /// orders by this value instead of relying on list order alone.
    #[serde(default)]
    pub updated_at: i64,
    pub updated_label: String,
    pub excerpt: String,
    /// Distinct outgoing links that resolve to existing Content. Only `list`
    /// fills it; other payloads omit the count rather than claiming zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outgoing_count: Option<usize>,
    /// Pages linking to this Content. Only `list` fills it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backlinks_count: Option<usize>,
    /// The first attachment embedded by this page, when `list` finds one. The
    /// home cards use it as a thumbnail placeholder until bytes are loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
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
            excerpt: excerpt(&content.body),
            outgoing_count: None,
            backlinks_count: None,
            thumbnail: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OutlineView {
    pub level: u8,
    pub title: String,
    pub line: usize,
}

impl From<harmion_wiki_core::OutlineItem> for OutlineView {
    fn from(item: harmion_wiki_core::OutlineItem) -> Self {
        Self {
            level: item.level,
            title: item.title,
            line: item.line,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TwoHopView {
    pub via: Summary,
    pub target: Summary,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinksView {
    pub outgoing: Vec<Summary>,
    pub backlinks: Vec<Summary>,
    pub two_hop: Vec<TwoHopView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageInfo {
    pub created: String,
    pub updated: String,
    /// Minute-precision sources (UTC microseconds); zero when unavailable.
    pub created_at: i64,
    pub updated_at: i64,
    pub word_count: usize,
    pub tags: String,
    #[serde(default)]
    pub attributes: Vec<Attribute>,
}

/// The GUI contract. Keep the key set and value types stable.
#[derive(Debug, Clone, Serialize)]
pub struct EmbedView {
    pub before: Vec<String>,
    pub snippet: Content,
}

#[derive(Debug, Clone, Serialize)]
pub struct Workspace {
    pub page: Content,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub snippet: Option<Content>,
    pub embeds: Vec<EmbedView>,
    pub outline: Vec<OutlineView>,
    pub links: LinksView,
    pub related: Vec<Summary>,
    pub recent: Vec<Summary>,
    pub info: PageInfo,
}

/// Strip headings, fences and the legacy `関連:` suffix for excerpt-like text.
pub fn clean_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("!```")
                && !line.starts_with("```")
                && !line.starts_with("関連:")
        })
        .map(str::to_owned)
        .collect()
}

/// A card excerpt built from every prose line, not only the first one. Lines
/// are kept separate so the card can show their structure, and the result is
/// capped at the card's readable length so a long page does not build a huge
/// payload. Headings, fences and the legacy backlink suffix are skipped;
/// leading indentation is kept because the card renders nested lists.
pub fn excerpt(body: &str) -> String {
    const SUMMARY_EXCERPT_CHARS: usize = 160;
    let text = body
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("!```")
                || trimmed.starts_with("```")
                || trimmed.starts_with("関連:")
            {
                None
            } else {
                Some(line.trim_end())
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    harmion_wiki_core::rendered_excerpt_with(&text, SUMMARY_EXCERPT_CHARS, &|_| None)
        .trim_end()
        .to_owned()
}

/// Add `wiki` first, preserve every requested kind, and remove duplicates.
pub fn with_wiki_kind(kinds: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = vec!["wiki".to_owned()];
    for kind in kinds {
        let kind = kind.trim();
        if kind.is_empty() || kind == "wiki" {
            continue;
        }
        if !out.iter().any(|existing| existing == kind) {
            out.push(kind.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn excerpt_joins_multiple_prose_lines_without_stopping_at_the_first_newline() {
        let line =
            "長い行をカードのフェードで自然に処理するために、ハードカットと省略記号を付けない。";
        let text = excerpt(&format!("# 見出し\n\n{line}\n\n次の段落"));
        assert!(text.contains(line), "{text}");
        assert!(text.contains("次の段落"), "{text}");
        assert!(!text.contains("見出し"), "{text}");
        assert!(
            text.chars().count() <= 160,
            "the summary excerpt stays bounded: {}",
            text.chars().count()
        );
    }

    #[test]
    fn excerpt_keeps_bullet_items_and_caps_the_length() {
        let body = "- 一つ目の項目\n- 二つ目の項目\n- 三つ目の項目\n";
        let text = excerpt(body);
        assert!(text.contains("一つ目の項目"), "{text}");
        assert!(text.contains("二つ目の項目"), "{text}");
        assert!(text.contains("三つ目の項目"), "{text}");
        let long = "あ".repeat(300);
        assert_eq!(excerpt(&long).chars().count(), 160);
    }

    #[test]
    fn excerpt_preserves_nested_bullet_indentation() {
        let body =
            "- top   \n  - nested\n    - deeper\n\t- tabbed\n# 見出し\n```\n!```\n\n関連: legacy\n";
        let text = excerpt(body);
        assert_eq!(text, "- top\n  - nested\n    - deeper\n\t- tabbed");
    }

    #[test]
    fn excerpt_keeps_long_id_links_whole_instead_of_breaking_the_syntax() {
        let id = "a".repeat(64);
        let body = format!("[[id:{id}|短い表示名]] と [[id:{id}|別名]] と [[id:{id}|三つ目]]");
        assert!(body.chars().count() > 200);
        let text = excerpt(&body);
        assert_eq!(text, body, "the rendered text stays well below 160 chars");
        assert!(!text.is_empty());
    }

    #[test]
    fn content_attributes_and_unknown_fields_survive_a_round_trip() {
        let old = json!({
            "id": "p1",
            "type": "page",
            "title": "Old",
            "body": "body",
            "rev": 1,
            "created": "2026-10-02",
            "updated_at": 0,
            "updated_label": ""
        });
        let content: Content = serde_json::from_value(old).expect("old payload parses");
        assert!(content.attributes.is_empty());
        assert!(content.extra.is_empty());

        let payload = json!({
            "id": "p2",
            "type": "page",
            "title": "New",
            "body": "body",
            "attributes": [
                {"namespace": "attachment", "key": "name", "value": "a.png", "future": 1},
                {"namespace": "future", "key": "value", "value": {"nested": [1, 2]}}
            ],
            "unknown_top_level": {"kept": true},
            "rev": 1,
            "created": "2026-10-02",
            "updated_at": 0,
            "updated_label": ""
        });
        let content: Content = serde_json::from_value(payload).expect("new payload parses");
        assert_eq!(content.attributes.len(), 2);
        assert_eq!(content.extra["unknown_top_level"]["kept"], json!(true));
        let encoded = serde_json::to_value(&content).expect("content serializes");
        assert_eq!(encoded["attributes"][0]["future"], json!(1));
        assert_eq!(encoded["unknown_top_level"]["kept"], json!(true));
        let summary = serde_json::to_value(Summary::from(&content)).expect("summary serializes");
        assert_eq!(summary["attributes"][1]["value"]["nested"], json!([1, 2]));
    }

    #[test]
    fn summary_carries_the_content_creation_time() {
        let mut content = Content::fixture("p1", "page", "One", "body".to_owned());
        content.created = "2026-01-02".to_owned();
        content.created_at = 1_700_000_000_000_000;
        let summary = Summary::from(&content);
        assert_eq!(summary.created, "2026-01-02");
        assert_eq!(summary.created_at, 1_700_000_000_000_000);

        let json = serde_json::to_value(&summary).expect("summary serializes");
        assert_eq!(json["created"], "2026-01-02");
        assert_eq!(json["created_at"], 1_700_000_000_000_000i64);
        assert!(
            json.get("outgoing_count").is_none() && json.get("backlinks_count").is_none(),
            "Summary::from leaves the list-only counts out instead of claiming zero"
        );
    }
}
