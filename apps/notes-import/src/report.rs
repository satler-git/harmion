//! Serializable import report and human summary.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

use crate::manifest::SourceKind;
use crate::node::{WriteReport, WriteStats};
use crate::plan::{Issue, LinkStats, Plan};

#[derive(Debug, Serialize)]
pub struct Report {
    pub node: String,
    pub dry_run: bool,
    pub sources: Vec<SourceReport>,
    pub totals: Totals,
    pub failures: Vec<Issue>,
    pub warnings: Vec<Issue>,
}

#[derive(Debug, Default, Serialize)]
pub struct Totals {
    pub pages: PageReport,
    pub images: ImageReport,
    pub links: LinkStats,
}

#[derive(Debug, Default, Serialize)]
pub struct SourceReport {
    pub name: String,
    pub kind: String,
    pub pages: PageReport,
    pub images: ImageReport,
    pub periodic: BTreeMap<String, usize>,
    pub links: LinkStats,
    pub unresolved_links: BTreeMap<String, usize>,
    pub ambiguous_links: BTreeMap<String, usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct PageReport {
    pub planned: usize,
    pub created: usize,
    pub skipped: usize,
    pub failed: usize,
    pub would_create: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct ImageReport {
    pub planned: usize,
    pub created: usize,
    pub skipped: usize,
    pub failed: usize,
    pub would_create: usize,
}

impl From<WriteStats> for PageReport {
    fn from(stats: WriteStats) -> Self {
        Self {
            planned: stats.planned,
            created: stats.created,
            skipped: stats.skipped,
            failed: stats.failed,
            would_create: stats.would_create,
        }
    }
}

impl From<WriteStats> for ImageReport {
    fn from(stats: WriteStats) -> Self {
        Self {
            planned: stats.planned,
            created: stats.created,
            skipped: stats.skipped,
            failed: stats.failed,
            would_create: stats.would_create,
        }
    }
}

pub fn build(node: &Path, dry_run: bool, plan: &Plan, write: &WriteReport) -> Report {
    let mut sources = Vec::new();
    let mut failures = Vec::new();
    let mut warnings = Vec::new();
    for (source, written) in plan.sources.iter().zip(write.sources.iter()) {
        let source_failures: Vec<Issue> = source
            .failures
            .iter()
            .cloned()
            .chain(written.issues.iter().cloned())
            .collect();
        failures.extend(source_failures);
        warnings.extend(source.warnings.iter().cloned());
        sources.push(SourceReport {
            name: source.name.clone(),
            kind: source
                .kind
                .map(SourceKind::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            pages: written.pages.into(),
            images: written.images.into(),
            periodic: source.periodic.clone(),
            links: source.links,
            unresolved_links: source.unresolved_links.clone(),
            ambiguous_links: source.ambiguous_links.clone(),
        });
    }
    let totals = totals(&sources);
    Report {
        node: node.display().to_string(),
        dry_run,
        sources,
        totals,
        failures,
        warnings,
    }
}

fn totals(sources: &[SourceReport]) -> Totals {
    let mut totals = Totals::default();
    for source in sources {
        totals.pages.planned += source.pages.planned;
        totals.pages.created += source.pages.created;
        totals.pages.skipped += source.pages.skipped;
        totals.pages.failed += source.pages.failed;
        totals.pages.would_create += source.pages.would_create;
        totals.images.planned += source.images.planned;
        totals.images.created += source.images.created;
        totals.images.skipped += source.images.skipped;
        totals.images.failed += source.images.failed;
        totals.images.would_create += source.images.would_create;
        totals.links.add(source.links);
    }
    totals
}

pub fn print_human(report: &Report) {
    println!(
        "node {} ({})",
        report.node,
        if report.dry_run { "dry run" } else { "written" }
    );
    for source in &report.sources {
        let pages = &source.pages;
        let images = &source.images;
        println!(
            "{} [{}]: pages {} create {}, skip {}, fail {}, would create {}; images {} create {}, skip {}, fail {}; links {} resolved, {} ambiguous, {} unresolved, {} unsupported",
            source.name,
            source.kind,
            pages.planned,
            pages.created,
            pages.skipped,
            pages.failed,
            pages.would_create,
            images.planned,
            images.created,
            images.skipped,
            images.failed,
            source.links.resolved,
            source.links.ambiguous,
            source.links.unresolved,
            source.links.unsupported,
        );
        if !source.periodic.is_empty() {
            let periodic = source
                .periodic
                .iter()
                .map(|(period, count)| format!("{period} {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            println!("  periodic: {periodic}");
        }
        print_link_examples("unresolved", &source.unresolved_links);
        print_link_examples("ambiguous", &source.ambiguous_links);
    }
    let totals = &report.totals;
    println!(
        "total: pages {} create {}, skip {}, fail {}, would create {}; images {} create {}, skip {}, fail {}",
        totals.pages.planned,
        totals.pages.created,
        totals.pages.skipped,
        totals.pages.failed,
        totals.pages.would_create,
        totals.images.planned,
        totals.images.created,
        totals.images.skipped,
        totals.images.failed,
    );
    print_issues("warning", &report.warnings);
    print_issues("failure", &report.failures);
}

fn print_link_examples(label: &str, links: &BTreeMap<String, usize>) {
    if links.is_empty() {
        return;
    }
    let mut entries: Vec<(&String, &usize)> = links.iter().collect();
    entries.sort_by(|left, right| right.1.cmp(left.1).then_with(|| left.0.cmp(right.0)));
    println!("  {label} links:");
    for (target, count) in entries.iter().take(10) {
        println!("    {target} ({count})");
    }
    if entries.len() > 10 {
        println!("    ... and {} more", entries.len() - 10);
    }
}

fn print_issues(label: &str, issues: &[Issue]) {
    if issues.is_empty() {
        return;
    }
    eprintln!("{label}s: {}", issues.len());
    for issue in issues.iter().take(20) {
        eprintln!("  {}: {}", issue.path, issue.message);
    }
    if issues.len() > 20 {
        eprintln!("  ... and {} more", issues.len() - 20);
    }
}
