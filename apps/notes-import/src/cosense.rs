//! Scrapbox (Cosense) export conversion.
//!
//! Several projects form one import unit. A project is a separate namespace:
//! a bare `[page]` resolves inside its own project, while `[/project/page]`
//! resolves against the named project when that project is part of the import.

use std::collections::BTreeMap;

use harmion_domain::AttributeValue;
use harmion_wiki_core::normalize_body;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::links::{self, Resolution};
use crate::manifest::SourceSpec;
use crate::plan::{Issue, LinkStats, PlannedPage, SourcePlan};

#[derive(Debug, Deserialize)]
struct Export {
    name: String,
    #[serde(default)]
    pages: Vec<ExportPage>,
}

#[derive(Debug, Deserialize)]
struct ExportPage {
    title: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    lines: Vec<ExportLine>,
}

#[derive(Debug, Deserialize)]
struct ExportLine {
    #[serde(default)]
    text: String,
}

struct Project {
    name: String,
    pages: Vec<ExportPage>,
    page_ids: BTreeMap<String, String>,
}

pub fn plan(specs: &[&SourceSpec], limit: Option<usize>) -> Result<Vec<SourcePlan>, String> {
    let mut projects = Vec::new();
    for spec in specs {
        let bytes = std::fs::read(&spec.path).map_err(|error| {
            format!(
                "cannot read Scrapbox export {}: {error}",
                spec.path.display()
            )
        })?;
        let export: Export = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid Scrapbox export {}: {error}", spec.path.display()))?;
        if export.name.trim().is_empty() {
            return Err(format!("{} has no project name", spec.path.display()));
        }
        if spec.name != export.name {
            return Err(format!(
                "source {:?} does not match the export project {:?} in {}",
                spec.name,
                export.name,
                spec.path.display()
            ));
        }
        let mut page_ids = BTreeMap::new();
        for page in &export.pages {
            let identity = page.id.as_deref().unwrap_or(&page.title);
            page_ids.insert(page.title.clone(), content_id(&export.name, identity));
        }
        projects.push(Project {
            name: export.name,
            pages: export.pages,
            page_ids,
        });
    }
    let mut maps = BTreeMap::<String, BTreeMap<String, Vec<String>>>::new();
    for project in &projects {
        let mut titles = BTreeMap::<String, Vec<String>>::new();
        for (title, id) in &project.page_ids {
            titles.entry(title.clone()).or_default().push(id.clone());
        }
        maps.insert(project.name.clone(), titles);
    }

    let mut plans = Vec::new();
    for project in &projects {
        let mut plan = SourcePlan::new(&project.name);
        let take = limit.unwrap_or(usize::MAX);
        for page in project.pages.iter().take(take) {
            let mut warnings = Vec::new();
            let mut links = LinkStats::default();
            let mut unresolved = BTreeMap::new();
            let mut ambiguous = BTreeMap::new();
            let identity = page.id.as_deref().unwrap_or(&page.title);
            let id = content_id(&project.name, identity);
            let lines = body_lines(page, &mut warnings);
            let body = convert_body(lines, &project.name, &maps, &mut warnings);
            let body = canonicalize_local(
                body,
                &project.page_ids,
                &id,
                &mut links,
                &mut unresolved,
                &mut ambiguous,
            );
            let body = normalize_body(&body);
            let mut attributes = BTreeMap::new();
            attributes.insert(
                "wiki.schema".to_owned(),
                AttributeValue::Number(1_i64.into()),
            );
            attributes.insert(
                "wiki.type".to_owned(),
                AttributeValue::String("page".to_owned()),
            );
            attributes.insert(
                "wiki.title".to_owned(),
                AttributeValue::String(page.title.clone()),
            );
            if is_iso_date(&page.title) {
                attributes.insert(
                    "wiki.period".to_owned(),
                    AttributeValue::String("daily".to_owned()),
                );
                attributes.insert(
                    "wiki.date".to_owned(),
                    AttributeValue::String(page.title.clone()),
                );
                *plan.periodic.entry("daily".to_owned()).or_default() += 1;
            }
            plan.pages.push(PlannedPage {
                id,
                relative: format!("{}/{}", project.name, page.title),
                title: page.title.clone(),
                body,
                attributes,
                kinds: vec!["wiki".to_owned()],
            });
            plan.links.add(links);
            plan.merge_links(unresolved, ambiguous);
            for warning in warnings {
                plan.warnings.push(Issue::new(
                    format!("{}/{}", project.name, page.title),
                    warning,
                ));
            }
        }
        plans.push(plan);
    }
    Ok(plans)
}

fn body_lines<'a>(page: &'a ExportPage, warnings: &mut Vec<String>) -> &'a [ExportLine] {
    let Some(first) = page.lines.first() else {
        return &page.lines;
    };
    let first = first.text.trim();
    if first == page.title.trim() {
        &page.lines[1..]
    } else {
        if !first.is_empty() {
            warnings.push(format!(
                "first line does not match the page title: {first:?}"
            ));
        }
        &page.lines
    }
}

fn canonicalize_local(
    body: String,
    page_ids: &BTreeMap<String, String>,
    current: &str,
    stats: &mut LinkStats,
    unresolved: &mut BTreeMap<String, usize>,
    ambiguous: &mut BTreeMap<String, usize>,
) -> String {
    let resolver = |target: &str| match page_ids.get(target) {
        Some(id) => Resolution::One(id.clone()),
        None => Resolution::Missing,
    };
    links::canonicalize(
        &body,
        &resolver,
        Some(current),
        stats,
        unresolved,
        ambiguous,
    )
}

fn convert_body(
    lines: &[ExportLine],
    project: &str,
    projects: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    warnings: &mut Vec<String>,
) -> String {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = &lines[index].text;
        let trimmed = line.trim_start();
        if let Some(kind) = trimmed.strip_prefix("code:") {
            let base = leading_indent(line);
            let mut code = Vec::new();
            let mut next = index + 1;
            while next < lines.len() {
                let candidate = &lines[next].text;
                if candidate.trim().is_empty() {
                    code.push(String::new());
                    next += 1;
                    continue;
                }
                if leading_indent(candidate) <= base {
                    break;
                }
                code.push(strip_indent(candidate, base + 1).to_owned());
                next += 1;
            }
            while code.last().is_some_and(String::is_empty) {
                code.pop();
            }
            if !code.is_empty() {
                out.push(code_block(kind.trim(), &code));
            }
            index = next;
            continue;
        }
        if let Some(kind) = trimmed.strip_prefix("table:") {
            let base = leading_indent(line);
            let mut rows = Vec::new();
            let mut next = index + 1;
            while next < lines.len() {
                let candidate = &lines[next].text;
                if candidate.trim().is_empty() {
                    next += 1;
                    continue;
                }
                if leading_indent(candidate) <= base {
                    break;
                }
                let row = strip_indent(candidate, base + 1);
                rows.push(
                    row.split('\t')
                        .map(|cell| cell.trim().to_owned())
                        .collect::<Vec<_>>(),
                );
                next += 1;
            }
            if !rows.is_empty() {
                out.push(table_block(kind.trim(), &rows));
            }
            index = next;
            continue;
        }
        out.push(convert_line(line, project, projects, warnings));
        index += 1;
    }
    out.join("\n")
}

fn convert_line(
    line: &str,
    project: &str,
    projects: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    warnings: &mut Vec<String>,
) -> String {
    let indent = leading_indent(line);
    let content = strip_indent(line, indent);
    let content = content.trim_end();
    if content.is_empty() {
        return String::new();
    }
    if let Some((level, inner)) = heading(content) {
        let prefix = "#".repeat(level);
        return format!(
            "{prefix} {}",
            convert_inline(inner.trim(), project, projects, warnings)
                .trim()
                .to_owned()
        );
    }
    if let Some(inner) = content
        .strip_prefix("[> ")
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return format!(
            "> {}",
            convert_inline(inner.trim(), project, projects, warnings)
                .trim()
                .to_owned()
        );
    }
    let converted = convert_inline(content, project, projects, warnings);
    let converted = converted.trim();
    if converted.is_empty() {
        return String::new();
    }
    if indent > 0 {
        let depth = indent.min(6).saturating_sub(1);
        format!("{}- {converted}", "  ".repeat(depth))
    } else {
        converted.to_owned()
    }
}

fn heading(content: &str) -> Option<(usize, &str)> {
    for (stars, level) in [("***", 3usize), ("**", 2), ("*", 0)] {
        let prefix = format!("[{stars} ");
        if let Some(rest) = content.strip_prefix(&prefix)
            && let Some(inner) = rest.strip_suffix(']')
        {
            return (level > 0).then_some((level, inner));
        }
    }
    None
}

fn convert_inline(
    text: &str,
    project: &str,
    projects: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    warnings: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        let ch = rest.chars().next().expect("non-empty");
        if ch == '`' {
            if let Some(end) = rest[1..].find('`') {
                let end = index + 1 + end + 1;
                out.push_str(&text[index..end]);
                index = end;
            } else {
                out.push_str(rest);
                break;
            }
            continue;
        }
        if ch == '[' {
            if let Some(end) = matching_bracket(text, index) {
                let inner = &text[index + 1..end];
                out.push_str(&convert_bracket(inner, project, projects, warnings));
                index = end + 1;
                continue;
            }
            out.push('[');
            index += 1;
            continue;
        }
        if ch == '#' && hashtag_allowed(text, index) {
            let mut end = index + 1;
            while end < text.len() {
                let next = text[end..].chars().next().expect("non-empty");
                if next.is_whitespace() || matches!(next, ']' | ')' | ',' | '、' | '。') {
                    break;
                }
                end += next.len_utf8();
            }
            if end > index + 1 {
                out.push_str("[[");
                out.push_str(&text[index + 1..end]);
                out.push_str("]]");
                index = end;
                continue;
            }
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn convert_bracket(
    inner: &str,
    project: &str,
    projects: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    warnings: &mut Vec<String>,
) -> String {
    let inner = inner.trim();
    if inner.is_empty() {
        return String::new();
    }
    if inner.ends_with(".icon") || inner == "-" {
        return String::new();
    }
    if let Some(rest) = inner.strip_prefix("** ") {
        return format!("## {}", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("*** ") {
        return format!("### {}", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("* ") {
        return format!("**{}**", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("- ") {
        return format!("~~{}~~", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("/ ") {
        return format!("*{}*", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("$ ") {
        return format!("${}$", convert_inline(rest, project, projects, warnings));
    }
    if let Some(rest) = inner.strip_prefix("> ") {
        return format!("> {}", convert_inline(rest, project, projects, warnings));
    }
    if inner.starts_with('/') {
        return cross_project(inner, project, projects, warnings);
    }
    if inner.starts_with("http://") || inner.starts_with("https://") {
        let mut parts = inner.splitn(2, char::is_whitespace);
        let url = parts.next().unwrap_or(inner);
        let label = parts
            .next()
            .map(str::trim)
            .filter(|label| !label.is_empty());
        return match label {
            Some(label) => format!("[{}]({url})", escape_label(label)),
            None => format!("[{url}]({url})"),
        };
    }
    if let Some((label, url)) = inner.rsplit_once(' ')
        && (url.starts_with("http://") || url.starts_with("https://"))
        && !label.trim().is_empty()
    {
        return format!("[{}]({url})", escape_label(label.trim()));
    }
    format!("[[{inner}]]")
}

fn escape_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn cross_project(
    inner: &str,
    project: &str,
    projects: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    warnings: &mut Vec<String>,
) -> String {
    let path = inner.trim_start_matches('/');
    let Some((project_name, page)) = path.split_once('/') else {
        return format!("[{path}](https://scrapbox.io/{path}/)");
    };
    if project_name.is_empty() || page.is_empty() {
        return format!("[{path}](https://scrapbox.io/{path})");
    }
    if project_name == project {
        return format!("[[{page}]]");
    }
    let Some(map) = projects.get(project_name) else {
        return format!("[{page}](https://scrapbox.io/{project_name}/{page})");
    };
    match map.get(page) {
        Some(ids) if ids.len() == 1 => format!("[[id:{}|{}]]", ids[0], page),
        Some(ids) => {
            warnings.push(format!(
                "cross-project link /{project_name}/{page} is ambiguous ({} pages)",
                ids.len()
            ));
            format!("[{page}](https://scrapbox.io/{project_name}/{page})")
        }
        None => {
            warnings.push(format!(
                "cross-project link /{project_name}/{page} has no page in the export"
            ));
            format!("[{page}](https://scrapbox.io/{project_name}/{page})")
        }
    }
}

fn hashtag_allowed(text: &str, index: usize) -> bool {
    let before = text[..index].chars().next_back();
    if before.is_some_and(|ch| !ch.is_whitespace()) {
        return false;
    }
    let after = text[index + 1..].chars().next();
    after.is_some_and(|ch| !ch.is_whitespace() && !matches!(ch, ']' | ')' | '#' | '['))
}

fn matching_bracket(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in text[start..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn leading_indent(line: &str) -> usize {
    line.chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .count()
}

fn strip_indent(line: &str, count: usize) -> &str {
    let end = line
        .char_indices()
        .take(count)
        .take_while(|(_, ch)| *ch == ' ' || *ch == '\t')
        .last()
        .map_or(0, |(offset, ch)| offset + ch.len_utf8());
    &line[end..]
}

fn code_block(name: &str, lines: &[String]) -> String {
    let language = language_of(name);
    let fence = if lines.iter().any(|line| line.contains("```")) {
        "~~~"
    } else {
        "```"
    };
    let mut out = String::new();
    out.push_str(fence);
    out.push_str(language);
    out.push('\n');
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(fence);
    out
}

fn language_of(name: &str) -> &str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    match extension.unwrap_or(name) {
        "js" | "mjs" | "cjs" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "rs" => "rust",
        "py" => "python",
        "rb" => "ruby",
        "sh" | "bash" => "bash",
        "css" => "css",
        "html" | "htm" => "html",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "md" => "markdown",
        "bib" => "bibtex",
        "hledger" | "ledger" | "journal" => "ledger",
        other => other,
    }
}

fn table_block(name: &str, rows: &[Vec<String>]) -> String {
    let _ = name;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return String::new();
    }
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        out.push('|');
        for column in 0..columns {
            let cell = row.get(column).map_or("", String::as_str);
            out.push(' ');
            out.push_str(&cell.replace('|', "\\|").replace('\n', " "));
            out.push_str(" |");
        }
        out.push('\n');
        if index == 0 {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

fn content_id(source: &str, identity: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"harmion/vault-import/v1\0");
    hash.update(source.as_bytes());
    hash.update([0]);
    hash.update(format!("page/{identity}").as_bytes());
    harmion_protocol::hex(&hash.finalize())
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::SourceKind;

    #[test]
    fn converts_links_hashtags_and_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let satler = dir.path().join("satler.json");
        let other = dir.path().join("other.json");
        std::fs::write(
            &satler,
            r#"{"name":"satler","pages":[{"title":"Local","id":"a","lines":[{"text":"Local"},{"text":" [Local] [Other] #tag"},{"text":" [https://example.com Example]"},{"text":" code:a.js"},{"text":"  const x = 1;"},{"text":" table:t"},{"text":"  key\tvalue"}]}]}"#,
        )
        .unwrap();
        std::fs::write(
            &other,
            r#"{"name":"satler-p","pages":[{"title":"Other","id":"b","lines":[{"text":"Other"}]}]}"#,
        )
        .unwrap();
        let specs = [
            SourceSpec {
                kind: SourceKind::Cosense,
                name: "satler".into(),
                path: satler,
            },
            SourceSpec {
                kind: SourceKind::Cosense,
                name: "satler-p".into(),
                path: other,
            },
        ];
        let refs: Vec<&SourceSpec> = specs.iter().collect();
        let plans = plan(&refs, None).unwrap();
        let local = plans[0]
            .pages
            .iter()
            .find(|page| page.title == "Local")
            .unwrap();
        assert!(local.body.contains("[[id:"));
        assert!(local.body.contains("[Example](https://example.com)"));
        assert!(!local.body.starts_with("Local"));
        assert!(local.body.contains("```javascript"));
        assert!(local.body.contains("| key | value |"));
    }

    #[test]
    fn preserves_project_boundaries_in_cross_links() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("one.json");
        let second = dir.path().join("two.json");
        std::fs::write(
            &first,
            r#"{"name":"one","pages":[{"title":"Page","id":"1","lines":[{"text":"Page"},{"text":"[/two/Page] [/three/Page] [Page]"}]}]}"#,
        )
        .unwrap();
        std::fs::write(
            &second,
            r#"{"name":"two","pages":[{"title":"Page","id":"2","lines":[{"text":"Page"}]}]}"#,
        )
        .unwrap();
        let specs = [
            SourceSpec {
                kind: SourceKind::Cosense,
                name: "one".into(),
                path: first,
            },
            SourceSpec {
                kind: SourceKind::Cosense,
                name: "two".into(),
                path: second,
            },
        ];
        let refs: Vec<&SourceSpec> = specs.iter().collect();
        let plans = plan(&refs, None).unwrap();
        let body = &plans[0].pages[0].body;
        assert!(body.contains("[[id:"));
        assert!(body.contains("https://scrapbox.io/three/Page"));
        assert!(!body.contains("[[Page]]"));
    }
}
