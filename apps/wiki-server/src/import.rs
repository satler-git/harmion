//! Deterministic Markdown import. It accepts the `--raw` export layout:
//! frontmatter plus `pages/` and `snippets/` Markdown files. Imports are
//! keyed by a 64-hex frontmatter id, so re-running over the same tree updates
//! rather than duplicating Content.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::attachments::{Cas, sha256_hex, valid_hash};
use crate::model::{Attribute, Content, with_wiki_kind};
use crate::store::{new_content_id, now_micros, today_utc};
use harmion_wiki_core::normalize_body;

#[derive(Debug, Default, Serialize)]
pub struct ImportReport {
    pub imported: usize,
    pub updated: usize,
    pub skipped: usize,
    pub originals: usize,
    pub files: Vec<String>,
}

#[cfg(test)]
pub fn import(
    contents: &mut BTreeMap<String, Content>,
    dir: &Path,
    cas: &Cas,
) -> Result<ImportReport, String> {
    let mut report = import_contents(contents, dir)?;
    report.originals = restore_originals(dir, cas)?;
    Ok(report)
}

/// Import the Markdown Content files without touching the CAS. Originals are
/// restored separately so the caller can do CAS I/O outside the store lock.
pub(crate) fn import_contents(
    contents: &mut BTreeMap<String, Content>,
    dir: &Path,
) -> Result<ImportReport, String> {
    let mut files = Vec::new();
    collect(dir, &mut files).map_err(|error| format!("walk {}: {error}", dir.display()))?;
    files.sort();
    let mut report = ImportReport::default();
    for path in files {
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => {
                report.skipped += 1;
                continue;
            }
        };
        let Some(parsed) = parse(&raw, &path) else {
            report.skipped += 1;
            continue;
        };
        let path_string = path.display().to_string();
        report.files.push(path_string);
        let mut parsed = parsed;
        if let Some(existing) = contents.get(&parsed.id) {
            // Re-importing over an existing store updates content without
            // resetting its revision history or creation date.
            parsed.rev = existing.rev;
            parsed.created = existing.created.clone();
            report.updated += 1;
        } else {
            report.imported += 1;
        }
        contents.insert(parsed.id.clone(), parsed);
    }
    Ok(report)
}

/// Restore `originals/<hash>` files into the CAS, verifying each hash.
pub(crate) fn restore_originals(dir: &Path, cas: &Cas) -> Result<usize, String> {
    let originals = dir.join("originals");
    let entries = match fs::read_dir(&originals) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("read {}: {error}", originals.display())),
    };
    let mut restored = 0usize;
    for entry in entries {
        let entry = entry.map_err(|error| format!("read {}: {error}", originals.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !valid_hash(name) {
            continue;
        }
        let hash = name.to_ascii_lowercase();
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        if sha256_hex(&bytes) != hash {
            return Err(format!(
                "original {} does not match its hash",
                path.display()
            ));
        }
        cas.write(&hash, &bytes)
            .map_err(|error| format!("store original {hash}: {error}"))?;
        restored += 1;
    }
    Ok(restored)
}

fn collect(dir: &Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.file_name().is_some_and(|name| name != "README.md") {
            let is_markdown = path.extension().is_some_and(|extension| extension == "md");
            let is_snippet = path
                .parent()
                .and_then(|parent| parent.file_name())
                .is_some_and(|name| name == "snippets");
            if is_markdown || is_snippet {
                files.push(path);
            }
        }
    }
    Ok(())
}

fn parse(raw: &str, path: &Path) -> Option<Content> {
    let mut title = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Imported")
        .to_owned();
    let mut id = None::<String>;
    let mut content_type = "page".to_owned();
    let mut tags = Vec::new();
    let mut aliases = Vec::new();
    let mut format = None::<String>;
    let mut language = None::<String>;
    let mut kinds = Vec::new();
    let mut attributes = Vec::new();
    let mut created = None::<String>;
    let mut rev = None::<u64>;
    let mut updated_at = None::<i64>;
    let mut updated_label = None::<String>;
    let mut body_start = 0usize;
    if let Some(rest) = raw.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---\n")
    {
        let frontmatter = &rest[..end];
        for line in frontmatter.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "id" | "harmion_id" if !value.is_empty() => {
                    id = Some(unquote(value));
                }
                "title" => title = unquote(value),
                "type" => content_type = unquote(value),
                "tags" => tags = string_list(value),
                "aliases" => aliases = string_list(value),
                "format" | "snippet_format" => format = Some(unquote(value)),
                "language" | "snippet_language" => language = Some(unquote(value)),
                "kinds" | "snippet_kinds" => kinds = string_list(value),
                "attributes" => {
                    if let Ok(parsed) = serde_json::from_str::<Vec<Attribute>>(value) {
                        attributes = parsed;
                    }
                }
                "created_at" => created = Some(unquote(value)),
                "rev" => rev = value.parse().ok(),
                "updated_at" => updated_at = value.parse().ok(),
                "updated_label" => updated_label = Some(unquote(value)),
                _ => {}
            }
        }
        body_start = 4 + end + 5;
    }
    let body = raw.get(body_start..).unwrap_or(raw).to_owned();
    let is_attachment = content_type == "attachment";
    if body.trim().is_empty() && !is_attachment {
        return None;
    }
    let id = id.unwrap_or_else(new_content_id);
    let content_type = match content_type.as_str() {
        "snippet" => "snippet",
        "attachment" => "attachment",
        _ => "page",
    };
    let kinds = with_wiki_kind(kinds);
    let body = if is_attachment && body.trim().is_empty() {
        String::new()
    } else {
        normalize_body(&body)
    };
    Some(Content {
        id,
        content_type: content_type.to_owned(),
        title,
        body,
        format,
        language,
        kinds,
        tags,
        aliases,
        attributes,
        extra: std::collections::BTreeMap::new(),
        rev: rev.unwrap_or(1),
        created: created.unwrap_or_else(today_utc),
        created_at: 0,
        updated_at: updated_at.unwrap_or_else(now_micros),
        updated_label: updated_label.unwrap_or_else(|| "取り込み".to_owned()),
        edit_token: String::new(),
        update_id: String::new(),
        body_update_id: None,
    })
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.starts_with('"')
        && let Ok(parsed) = serde_json::from_str::<String>(value)
    {
        return parsed;
    }
    value.trim_matches('\'').to_owned()
}

fn string_list(value: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(value).unwrap_or_else(|_| list(value))
}

fn list(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|item| item.trim().trim_matches('"').trim_matches('\''))
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_frontmatter_and_ids() {
        let dir = std::env::temp_dir().join(format!("wiki-import-{}", std::process::id()));
        let pages = dir.join("pages");
        fs::create_dir_all(&pages).unwrap();
        fs::write(
            pages.join("Home.md"),
            "---\nid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\ntitle: Home\ntags: [a, b]\n---\n# Home\n\nbody\n",
        )
        .unwrap();
        let mut contents = BTreeMap::new();
        let report = import(&mut contents, &dir, &Cas::memory()).unwrap();
        assert_eq!(report.imported, 1);
        let content = contents.values().next().unwrap();
        assert_eq!(content.title, "Home");
        assert_eq!(content.tags, ["a", "b"]);
        assert_eq!(content.body, "# Home\n\nbody\n");
        let _ = fs::remove_dir_all(dir);
    }
}
