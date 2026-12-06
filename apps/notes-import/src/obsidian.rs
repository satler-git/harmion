//! Obsidian vault conversion.
//!
//! A vault is resolved on its own: links never leak into another vault. The
//! note title is the file stem; frontmatter metadata becomes attributes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use harmion_domain::AttributeValue;
use harmion_protocol::MAX_ORIGINAL_BYTES;
use harmion_wiki_core::{normalize_body, parse_links};
use sha2::{Digest, Sha256};

use crate::frontmatter::{self, FmValue};
use crate::links::{self, Resolution};
use crate::manifest::SourceSpec;
use crate::plan::{Issue, LinkStats, PlannedImage, PlannedPage, SourcePlan};

struct RawNote {
    path: PathBuf,
    relative: String,
    stem: String,
    title: String,
    body: String,
    frontmatter: Vec<(String, FmValue)>,
    periodic: Option<Periodic>,
    id: String,
}

#[derive(Clone)]
struct Periodic {
    period: &'static str,
    date: String,
    canonical_title: String,
    source_alias: Option<String>,
}

pub fn plan(spec: &SourceSpec, limit: Option<usize>) -> Result<SourcePlan, String> {
    let root = spec
        .path
        .canonicalize()
        .map_err(|error| format!("cannot open vault {}: {error}", spec.path.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    let mut plan = SourcePlan::new(&spec.name);
    let files = collect_markdown(&root)?;
    let images = image_index(&root)?;

    let mut raw_notes = Vec::new();
    for path in files {
        let relative = match relative_path(&root, &path) {
            Ok(relative) => relative,
            Err(error) => {
                plan.failures
                    .push(Issue::new(path.display().to_string(), error));
                continue;
            }
        };
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) => {
                plan.failures
                    .push(Issue::new(relative, format!("cannot read note: {error}")));
                continue;
            }
        };
        let parsed = frontmatter::parse(&raw);
        if raw.starts_with("---") && parsed.values.is_empty() && parsed.body.starts_with("---") {
            plan.warnings.push(Issue::new(
                relative.clone(),
                "frontmatter has no closing delimiter; it stays in the body",
            ));
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Imported")
            .to_owned();
        let periodic = periodic_note(&root, &path, &stem);
        let title = periodic
            .as_ref()
            .map_or_else(|| stem.clone(), |periodic| periodic.canonical_title.clone());
        let id = content_id(&spec.name, &relative);
        raw_notes.push(RawNote {
            path,
            relative,
            stem,
            title,
            body: parsed.body,
            frontmatter: parsed.values,
            periodic,
            id,
        });
    }
    raw_notes.sort_by(|left, right| left.relative.cmp(&right.relative));

    // Link resolution is vault-local. Titles and aliases are collected before
    // any body is converted so forward links resolve too.
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for note in &raw_notes {
        add_name(&mut by_name, &note.title, &note.id);
        for (key, value) in &note.frontmatter {
            if key.eq_ignore_ascii_case("aliases") {
                for alias in values_of(value) {
                    add_name(&mut by_name, &alias, &note.id);
                }
            }
        }
        if let Some(periodic) = &note.periodic {
            if let Some(alias) = &periodic.source_alias {
                add_name(&mut by_name, alias, &note.id);
            }
            add_name(&mut by_name, &periodic.canonical_title, &note.id);
        }
    }
    let resolver = |target: &str| match by_name.get(target) {
        Some(ids) if ids.len() == 1 => Resolution::One(ids[0].clone()),
        Some(_) => Resolution::Ambiguous,
        None => Resolution::Missing,
    };

    let take = limit.unwrap_or(usize::MAX);
    for note in raw_notes.iter().take(take) {
        if let Some(periodic) = &note.periodic {
            *plan.periodic.entry(periodic.period.to_owned()).or_default() += 1;
        }
        let mut body = note.body.clone();
        let mut planned_images = BTreeMap::<String, PlannedImage>::new();
        import_images(
            &mut body,
            &root,
            &note.path,
            &note.relative,
            &images,
            &spec.name,
            &mut planned_images,
            &mut plan,
        );
        import_local_cover(
            &note.frontmatter,
            &root,
            &note.path,
            &note.relative,
            &images,
            &spec.name,
            &mut planned_images,
            &mut plan,
        );
        let mut stats = LinkStats::default();
        let mut unresolved = BTreeMap::new();
        let mut ambiguous = BTreeMap::new();
        body = links::canonicalize(
            &body,
            &resolver,
            Some(&note.id),
            &mut stats,
            &mut unresolved,
            &mut ambiguous,
        );
        plan.links.add(stats);
        plan.merge_links(unresolved, ambiguous);
        body = normalize_body(&body);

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
            AttributeValue::String(note.title.clone()),
        );
        if let Some(periodic) = &note.periodic {
            attributes.insert(
                "wiki.period".to_owned(),
                AttributeValue::String(periodic.period.to_owned()),
            );
            attributes.insert(
                "wiki.date".to_owned(),
                AttributeValue::String(periodic.date.clone()),
            );
        }

        let mut aliases = Vec::new();
        let mut tags = Vec::new();
        for (key, value) in &note.frontmatter {
            if key.eq_ignore_ascii_case("aliases") {
                aliases.extend(values_of(value));
                continue;
            }
            if key.eq_ignore_ascii_case("tags") {
                tags.extend(values_of(value));
                continue;
            }
            let Some(key) = attribute_key(key) else {
                plan.warnings.push(Issue::new(
                    note.relative.clone(),
                    "frontmatter key becomes empty after normalization",
                ));
                continue;
            };
            let qualified = format!("user.{key}");
            let value = attribute_value(value);
            if matches!(&value, AttributeValue::String(text) if text.is_empty())
                || matches!(&value, AttributeValue::Array(items) if items.is_empty())
            {
                continue;
            }
            if attributes.insert(qualified.clone(), value).is_some() {
                plan.warnings.push(Issue::new(
                    note.relative.clone(),
                    format!(
                        "frontmatter key {qualified} appears more than once; the last value wins"
                    ),
                ));
            }
        }
        if let Some(periodic) = &note.periodic
            && periodic.canonical_title != note.stem
        {
            aliases.push(note.stem.clone());
        }
        dedupe(&mut aliases);
        dedupe(&mut tags);
        if !aliases.is_empty() {
            attributes.insert(
                "wiki.aliases".to_owned(),
                AttributeValue::Array(aliases.into_iter().map(AttributeValue::String).collect()),
            );
        }
        if !tags.is_empty() {
            attributes.insert(
                "wiki.tags".to_owned(),
                AttributeValue::Array(tags.into_iter().map(AttributeValue::String).collect()),
            );
        }

        plan.pages.push(PlannedPage {
            id: note.id.clone(),
            relative: note.relative.clone(),
            title: note.title.clone(),
            body,
            attributes,
            kinds: vec!["wiki".to_owned()],
        });
        plan.images.extend(planned_images.into_values());
    }
    let mut seen_images = BTreeSet::new();
    plan.images
        .retain(|image| seen_images.insert(image.id.clone()));
    Ok(plan)
}

fn add_name(map: &mut BTreeMap<String, Vec<String>>, name: &str, id: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let ids = map.entry(name.to_owned()).or_default();
    if !ids.iter().any(|existing| existing == id) {
        ids.push(id.to_owned());
    }
}

fn values_of(value: &FmValue) -> Vec<String> {
    match value {
        FmValue::Scalar(text) => {
            let text = text.trim();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![text.to_owned()]
            }
        }
        FmValue::List(items) => items
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
    }
}

fn dedupe(items: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    items.retain(|item| seen.insert(item.clone()));
    items.retain(|item| !item.is_empty());
}

fn attribute_value(value: &FmValue) -> AttributeValue {
    match value {
        FmValue::Scalar(text) => AttributeValue::String(text.clone()),
        FmValue::List(items) => {
            AttributeValue::Array(items.iter().cloned().map(AttributeValue::String).collect())
        }
    }
}

fn attribute_key(raw: &str) -> Option<String> {
    let mut key = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            key.push(ch);
        } else {
            key.push('-');
        }
    }
    while key.ends_with('-') {
        key.pop();
    }
    if key.is_empty() {
        return None;
    }
    if !key
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
    {
        key.insert_str(0, "k-");
    }
    key.truncate(64);
    Some(key)
}

#[allow(clippy::too_many_arguments)]
fn import_images(
    body: &mut String,
    root: &Path,
    note_path: &Path,
    note_relative: &str,
    index: &BTreeMap<String, Vec<PathBuf>>,
    source: &str,
    planned: &mut BTreeMap<String, PlannedImage>,
    plan: &mut SourcePlan,
) {
    let links = parse_links(body);
    let mut replacements = Vec::new();
    for link in links {
        if !link.embed {
            continue;
        }
        let target = link.target.trim();
        if target.is_empty() || target.starts_with("id:") || is_url(target) {
            if is_url(target) && media_type(target).is_some() {
                plan.warnings.push(Issue::new(
                    note_relative,
                    format!("remote image left as-is: {target}"),
                ));
            }
            continue;
        }
        let Some(media_type) = media_type(target) else {
            if has_extension(target) {
                plan.warnings.push(Issue::new(
                    note_relative,
                    format!("non-image attachment left as-is: {target}"),
                ));
            }
            continue;
        };
        let path = match resolve_image(root, note_path, target, index) {
            Ok(path) => path,
            Err(ImageError::Missing) => {
                plan.warnings.push(Issue::new(
                    note_relative,
                    format!("image not found: {target}"),
                ));
                continue;
            }
            Err(ImageError::Ambiguous(count)) => {
                plan.warnings.push(Issue::new(
                    note_relative,
                    format!("image {target} is ambiguous ({count} files)"),
                ));
                continue;
            }
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                plan.warnings.push(Issue::new(
                    note_relative,
                    format!("cannot read image {}: {error}", path.display()),
                ));
                continue;
            }
        };
        if bytes.len() > MAX_ORIGINAL_BYTES {
            plan.warnings.push(Issue::new(
                note_relative,
                format!("image {} exceeds the 10 MiB limit", path.display()),
            ));
            continue;
        }
        let relative = relative_path(root, &path).unwrap_or_else(|_| target.to_owned());
        let id = content_id(source, &relative);
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        planned.entry(id.clone()).or_insert_with(|| PlannedImage {
            id: id.clone(),
            relative,
            name: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("image")
                .to_owned(),
            media_type: media_type.to_owned(),
            bytes,
            hash,
        });
        let label = link
            .label
            .as_deref()
            .filter(|label| !label.is_empty())
            .map(|label| format!("|{label}"))
            .unwrap_or_default();
        replacements.push((link.start, link.end, format!("![[id:{}{}]]", id, label)));
    }
    for (start, end, replacement) in replacements.into_iter().rev() {
        body.replace_range(start..end, &replacement);
    }
}

#[allow(clippy::too_many_arguments)]
fn import_local_cover(
    frontmatter: &[(String, FmValue)],
    root: &Path,
    note_path: &Path,
    note_relative: &str,
    index: &BTreeMap<String, Vec<PathBuf>>,
    source: &str,
    planned: &mut BTreeMap<String, PlannedImage>,
    plan: &mut SourcePlan,
) {
    let Some((_, value)) = frontmatter
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("localCover"))
    else {
        return;
    };
    let Some(target) = values_of(value).into_iter().next() else {
        return;
    };
    if target.is_empty() || is_url(&target) || media_type(&target).is_none() {
        return;
    }
    let Ok(path) = resolve_image(root, note_path, &target, index) else {
        plan.warnings.push(Issue::new(
            note_relative,
            format!("localCover image not found: {target}"),
        ));
        return;
    };
    let Ok(bytes) = fs::read(&path) else {
        plan.warnings.push(Issue::new(
            note_relative,
            format!("cannot read localCover image {}: {target}", path.display()),
        ));
        return;
    };
    if bytes.len() > MAX_ORIGINAL_BYTES {
        plan.warnings.push(Issue::new(
            note_relative,
            format!("localCover image exceeds the 10 MiB limit: {target}"),
        ));
        return;
    }
    let relative = relative_path(root, &path).unwrap_or_else(|_| target.clone());
    let id = content_id(source, &relative);
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    let media_type = media_type(&target).unwrap_or("application/octet-stream");
    planned.entry(id.clone()).or_insert_with(|| PlannedImage {
        id,
        relative,
        name: path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_owned(),
        media_type: media_type.to_owned(),
        bytes,
        hash,
    });
}

enum ImageError {
    Missing,
    Ambiguous(usize),
}

fn resolve_image(
    root: &Path,
    note_path: &Path,
    target: &str,
    index: &BTreeMap<String, Vec<PathBuf>>,
) -> Result<PathBuf, ImageError> {
    let target_path = Path::new(target);
    let parent = note_path.parent().unwrap_or(root);
    let mut candidates = Vec::new();
    if target_path.is_absolute() {
        candidates.push(target_path.to_path_buf());
    } else {
        candidates.push(parent.join(target_path));
        candidates.push(root.join(target_path));
        if !target.contains('/') && !target.contains('\\') {
            candidates.push(root.join("Attachment").join(target_path));
        }
    }
    if let Some(name) = target_path.file_name().and_then(|name| name.to_str())
        && let Some(paths) = index.get(name)
    {
        candidates.extend(paths.iter().cloned());
    }
    let mut found = BTreeSet::new();
    for candidate in candidates {
        let Ok(canonical) = candidate.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(root) || !canonical.is_file() {
            continue;
        }
        let Ok(relative) = canonical.strip_prefix(root) else {
            continue;
        };
        if relative
            .components()
            .any(|component| excluded(component.as_os_str()))
        {
            continue;
        }
        found.insert(canonical);
    }
    match found.len() {
        0 => Err(ImageError::Missing),
        1 => Ok(found.into_iter().next().expect("one image")),
        count => Err(ImageError::Ambiguous(count)),
    }
}

fn collect_markdown(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    walk(root, &mut |path, is_dir| {
        if is_dir {
            return;
        }
        let is_markdown = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
        if is_markdown {
            files.push(path.to_path_buf());
        }
    })?;
    files.sort();
    Ok(files)
}

fn image_index(root: &Path) -> Result<BTreeMap<String, Vec<PathBuf>>, String> {
    let mut index = BTreeMap::<String, Vec<PathBuf>>::new();
    walk(root, &mut |path, is_dir| {
        if is_dir || media_type(path.to_string_lossy().as_ref()).is_none() {
            return;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let Ok(canonical) = path.canonicalize() else {
            return;
        };
        let ok = canonical.starts_with(root)
            && canonical.strip_prefix(root).ok().is_none_or(|relative| {
                !relative
                    .components()
                    .any(|component| excluded(component.as_os_str()))
            });
        if ok {
            index.entry(name.to_owned()).or_default().push(canonical);
        }
    })?;
    Ok(index)
}

fn walk(directory: &Path, visit: &mut impl FnMut(&Path, bool)) -> Result<(), String> {
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                return Err(format!("cannot stat {}: {error}", path.display()));
            }
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let name = path.file_name().unwrap_or_default();
        if excluded(name) {
            continue;
        }
        if metadata.is_dir() {
            visit(&path, true);
            walk(&path, visit)?;
        } else if metadata.is_file() {
            visit(&path, false);
        }
    }
    Ok(())
}

fn excluded(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".obsidian" | ".trash" | "templates" | "tpl"
    )
}

fn relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("{} is outside the vault", path.display()))?;
    relative
        .to_str()
        .map(|text| text.replace('\\', "/"))
        .ok_or_else(|| format!("non-UTF-8 path {}", path.display()))
}

fn content_id(source: &str, relative: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"harmion/vault-import/v1\0");
    hash.update(source.as_bytes());
    hash.update([0]);
    hash.update(relative.as_bytes());
    harmion_protocol::hex(&hash.finalize())
}

fn media_type(target: &str) -> Option<&'static str> {
    let extension = Path::new(target)
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "svg" => Some("image/svg+xml"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn has_extension(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| !extension.is_empty())
}

fn is_url(target: &str) -> bool {
    target.starts_with("http://") || target.starts_with("https://")
}

fn periodic_note(root: &Path, path: &Path, stem: &str) -> Option<Periodic> {
    if is_iso_date(stem) {
        return Some(Periodic {
            period: "daily",
            date: stem.to_owned(),
            canonical_title: stem.to_owned(),
            source_alias: None,
        });
    }
    if stem.len() == 4
        && stem.bytes().all(|byte| byte.is_ascii_digit())
        && path_has_periodic(path, root)
    {
        return Some(Periodic {
            period: "yearly",
            date: stem.to_owned(),
            canonical_title: stem.to_owned(),
            source_alias: None,
        });
    }
    let year = year_of(path, root)?;
    if let Some(week) = stem.strip_prefix('W')
        && week.len() == 2
        && week.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(Periodic {
            period: "weekly",
            date: format!("{year}-W{week}"),
            canonical_title: format!("{year}-W{week}"),
            source_alias: Some(stem.to_owned()),
        });
    }
    if let Some(month) = stem.strip_prefix('M')
        && month.len() == 2
        && month.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(Periodic {
            period: "monthly",
            date: format!("{year}-{month}"),
            canonical_title: format!("{year}-{month}"),
            source_alias: Some(stem.to_owned()),
        });
    }
    if stem.len() == 4 && stem.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(Periodic {
            period: "yearly",
            date: stem.to_owned(),
            canonical_title: stem.to_owned(),
            source_alias: None,
        });
    }
    None
}

fn path_has_periodic(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    relative.parent().is_some_and(|parent| {
        parent.components().any(|component| {
            component.as_os_str().to_str().is_some_and(|name| {
                name.eq_ignore_ascii_case("periodic") || name.eq_ignore_ascii_case("yearly")
            })
        })
    })
}

fn year_of(path: &Path, root: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut components: Vec<&str> = relative
        .parent()?
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    components.reverse();
    components
        .into_iter()
        .find(|component| {
            component.len() == 4 && component.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map(str::to_owned)
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let month = &value[5..7];
    let day = &value[8..10];
    matches!(
        month,
        "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
    ) && matches!(
        day,
        "01" | "02"
            | "03"
            | "04"
            | "05"
            | "06"
            | "07"
            | "08"
            | "09"
            | "10"
            | "11"
            | "12"
            | "13"
            | "14"
            | "15"
            | "16"
            | "17"
            | "18"
            | "19"
            | "20"
            | "21"
            | "22"
            | "23"
            | "24"
            | "25"
            | "26"
            | "27"
            | "28"
            | "29"
            | "30"
            | "31"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::SourceKind;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn converts_periodic_titles_and_local_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("Periodic/2025/M01/W02.md"),
            "- [[2025-01-05]]\n\n![[Pasted image 20250111223905.png]]\n",
        );
        write(&root.join("Periodic/2025/M01/W03.md"), "- [[W02]]\n");
        write(
            &root.join("Attachment/Pasted image 20250111223905.png"),
            "png",
        );
        let spec = SourceSpec {
            kind: SourceKind::Obsidian,
            name: "vault".into(),
            path: root.to_path_buf(),
        };
        let plan = plan(&spec, None).unwrap();
        let weekly = plan
            .pages
            .iter()
            .find(|page| page.title == "2025-W02")
            .unwrap();
        assert_eq!(
            weekly.attributes.get("wiki.period"),
            Some(&AttributeValue::String("weekly".into()))
        );
        assert_eq!(
            weekly.attributes.get("wiki.date"),
            Some(&AttributeValue::String("2025-W02".into()))
        );
        assert!(weekly.body.contains("![[id:"));
        assert!(!weekly.body.contains("]]|"));
        let other = plan
            .pages
            .iter()
            .find(|page| page.title == "2025-W03")
            .unwrap();
        assert!(other.body.contains("[[id:"));
    }

    #[test]
    fn detects_yearly_notes_under_periodic() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("Daily/Periodic/Yearly/2024.md"), "year\n");
        let spec = SourceSpec {
            kind: SourceKind::Obsidian,
            name: "vault".into(),
            path: root.to_path_buf(),
        };
        let plan = plan(&spec, None).unwrap();
        let page = &plan.pages[0];
        assert_eq!(page.title, "2024");
        assert_eq!(
            page.attributes.get("wiki.period"),
            Some(&AttributeValue::String("yearly".into()))
        );
        assert_eq!(
            page.attributes.get("wiki.date"),
            Some(&AttributeValue::String("2024".into()))
        );
    }

    #[test]
    fn frontmatter_becomes_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("Note.md"),
            "---\naliases:\n  - Alias\ncreation date: 2024-01-01\n---\nbody\n",
        );
        let spec = SourceSpec {
            kind: SourceKind::Obsidian,
            name: "vault".into(),
            path: root.to_path_buf(),
        };
        let plan = plan(&spec, None).unwrap();
        let page = &plan.pages[0];
        assert_eq!(
            page.attributes.get("wiki.aliases"),
            Some(&AttributeValue::Array(vec![AttributeValue::String(
                "Alias".into()
            )]))
        );
        assert_eq!(
            page.attributes.get("user.creation-date"),
            Some(&AttributeValue::String("2024-01-01".into()))
        );
    }
}
