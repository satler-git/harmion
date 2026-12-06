//! Canonicalize wiki links to the `[[id:<hex>|label]]` form.

use crate::plan::LinkStats;
use harmion_wiki_core::parse_links;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    One(String),
    Ambiguous,
    Missing,
}

pub trait Resolve {
    fn resolve(&self, target: &str) -> Resolution;
}

impl<F> Resolve for F
where
    F: Fn(&str) -> Resolution,
{
    fn resolve(&self, target: &str) -> Resolution {
        self(target)
    }
}

pub fn canonicalize(
    body: &str,
    resolver: &impl Resolve,
    current: Option<&str>,
    stats: &mut LinkStats,
    unresolved: &mut BTreeMap<String, usize>,
    ambiguous: &mut BTreeMap<String, usize>,
) -> String {
    let links = parse_links(body);
    let mut replacements = Vec::new();
    for link in links {
        let target = link.target.trim();
        if target.starts_with("id:") || is_content_id(target) {
            continue;
        }
        let (base, fragment) = split_fragment(target);
        if fragment.is_some_and(|fragment| fragment.starts_with('^')) {
            stats.unsupported += 1;
            continue;
        }
        let canonical = if base.is_empty() {
            match (current, fragment) {
                (Some(id), Some(fragment)) if !fragment.is_empty() => id.to_owned(),
                _ => {
                    stats.unresolved += 1;
                    *unresolved.entry(base.to_owned()).or_default() += 1;
                    continue;
                }
            }
        } else {
            match resolver.resolve(base) {
                Resolution::One(id) => id,
                Resolution::Ambiguous => {
                    stats.ambiguous += 1;
                    *ambiguous.entry(base.to_owned()).or_default() += 1;
                    continue;
                }
                Resolution::Missing => {
                    stats.unresolved += 1;
                    *unresolved.entry(base.to_owned()).or_default() += 1;
                    continue;
                }
            }
        };
        stats.resolved += 1;
        let mut target = format!("id:{}", canonical);
        if let Some(fragment) = fragment {
            target.push('#');
            target.push_str(fragment);
        }
        let label = link.label.clone().or_else(|| {
            if link.embed {
                None
            } else {
                Some(link.target.clone())
            }
        });
        let prefix = if link.embed { "![[" } else { "[[" };
        let mut replacement = String::with_capacity(prefix.len() + target.len() + 4);
        replacement.push_str(prefix);
        replacement.push_str(&target);
        if let Some(label) = label
            && !label.is_empty()
        {
            replacement.push('|');
            replacement.push_str(&label);
        }
        replacement.push_str("]]");
        replacements.push((link.start, link.end, replacement));
    }
    if replacements.is_empty() {
        return body.to_owned();
    }
    let mut out = body.to_owned();
    for (start, end, replacement) in replacements.into_iter().rev() {
        out.replace_range(start..end, &replacement);
    }
    out
}

fn split_fragment(target: &str) -> (&str, Option<&str>) {
    match target.split_once('#') {
        Some((base, fragment)) => (base.trim(), Some(fragment.trim())),
        None => (target, None),
    }
}

fn is_content_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn resolver<'a>(map: &'a BTreeMap<&'static str, Option<&'static str>>) -> impl Resolve + 'a {
        move |target: &str| match map.get(target) {
            Some(Some(id)) => Resolution::One((*id).to_owned()),
            Some(None) => Resolution::Ambiguous,
            None => Resolution::Missing,
        }
    }

    #[test]
    fn rewrites_links_labels_and_embeds() {
        let map = BTreeMap::from([("B", Some("bb")), ("Same", None), ("C", Some("cc"))]);
        let resolver = resolver(&map);
        let mut stats = LinkStats::default();
        let mut unresolved = BTreeMap::new();
        let mut ambiguous = BTreeMap::new();
        let body = "[[B]] [[B|bee]] ![[B]] [[Same]] [[Ghost]] [[C#section]] ![[C#section]]";
        let out = canonicalize(
            body,
            &resolver,
            None,
            &mut stats,
            &mut unresolved,
            &mut ambiguous,
        );
        assert_eq!(
            out,
            "[[id:bb|B]] [[id:bb|bee]] ![[id:bb]] [[Same]] [[Ghost]] [[id:cc#section|C#section]] ![[id:cc#section]]"
        );
        assert_eq!(
            stats,
            LinkStats {
                resolved: 5,
                ambiguous: 1,
                unresolved: 1,
                unsupported: 0,
            }
        );
        assert_eq!(unresolved.get("Ghost"), Some(&1));
        assert_eq!(ambiguous.get("Same"), Some(&1));
    }

    #[test]
    fn resolves_same_page_fragments() {
        let map = BTreeMap::new();
        let resolver = resolver(&map);
        let mut stats = LinkStats::default();
        let mut unresolved = BTreeMap::new();
        let mut ambiguous = BTreeMap::new();
        let out = canonicalize(
            "[[#Section]] ![[#Section]]",
            &resolver,
            Some("aa"),
            &mut stats,
            &mut unresolved,
            &mut ambiguous,
        );
        assert_eq!(out, "[[id:aa#Section|#Section]] ![[id:aa#Section]]");
        assert_eq!(stats.resolved, 2);
        assert!(unresolved.is_empty());
    }

    #[test]
    fn leaves_ids_block_refs_and_code_alone() {
        let map = BTreeMap::from([("B", Some("bb"))]);
        let resolver = resolver(&map);
        let mut stats = LinkStats::default();
        let mut unresolved = BTreeMap::new();
        let mut ambiguous = BTreeMap::new();
        let body = "[[id:aa|B]] [[B#^block]]\n```\n[[B]]\n```\n`[[B]]`";
        let out = canonicalize(
            body,
            &resolver,
            None,
            &mut stats,
            &mut unresolved,
            &mut ambiguous,
        );
        assert_eq!(out, body);
        assert_eq!(stats.unsupported, 1);
        assert_eq!(stats.resolved, 0);
    }
}
