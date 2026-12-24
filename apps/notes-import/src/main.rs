//! One-off Scrapbox/Obsidian import into a stopped Harmion node.
//!
//! This is a migration tool, not a general import API. It opens the stopped
//! node under its directory lock and writes directly as the owner principal
//! (no `admin.secret`), refuses to overwrite existing Content, and uses a
//! deterministic Content ID per source path so a retry is safe.

mod cosense;
mod frontmatter;
mod links;
mod manifest;
mod node;
mod obsidian;
mod plan;
mod report;

use clap::Parser;
use std::path::PathBuf;

use manifest::{Manifest, SourceKind};
use plan::Plan;

#[derive(Debug, Parser)]
#[command(
    name = "notes-import",
    about = "Import Scrapbox and Obsidian notes into a stopped Harmion node"
)]
struct Cli {
    /// Node directory, or a name under ~/.local/share/harmion.
    #[arg(long, default_value = "main")]
    node: String,
    /// JSON manifest listing sources.
    #[arg(long)]
    manifest: PathBuf,
    /// Import only this source. Cosense sources are always imported together.
    #[arg(long = "source")]
    sources: Vec<String>,
    /// Plan and report without writing to the node.
    #[arg(long)]
    dry_run: bool,
    /// Print the JSON report instead of the human summary.
    #[arg(long)]
    json: bool,
    /// Stop after this many pages per source (for smoke tests).
    #[arg(long)]
    limit: Option<usize>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("notes-import: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    let (manifest, _) = Manifest::load(&cli.manifest)?;
    let selected = manifest.select(&cli.sources)?;
    let plan = plan_sources(&manifest, &selected, cli.limit)?;
    let mut session = node::open(&cli.node)?;
    let write = node::write_plan(&mut session, &plan, cli.dry_run);
    let report = report::build(&session.node_path, cli.dry_run, &plan, &write);
    if cli.json {
        let json = serde_json::to_string_pretty(&report)
            .map_err(|error| format!("cannot serialize report: {error}"))?;
        println!("{json}");
    } else {
        report::print_human(&report);
    }
    if report.failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} failure(s); the node was not rolled back",
            report.failures.len()
        ))
    }
}

fn plan_sources(
    manifest: &Manifest,
    selected: &[usize],
    limit: Option<usize>,
) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let cosense: Vec<&manifest::SourceSpec> = selected
        .iter()
        .map(|index| &manifest.sources[*index])
        .filter(|source| source.kind == SourceKind::Cosense)
        .collect();
    for index in selected {
        let source = &manifest.sources[*index];
        if source.kind == SourceKind::Cosense {
            continue;
        }
        let mut planned = obsidian::plan(source, limit)?;
        planned.kind = Some(SourceKind::Obsidian);
        plan.sources.push(planned);
    }
    if !cosense.is_empty() {
        for mut planned in cosense::plan(&cosense, limit)? {
            planned.kind = Some(SourceKind::Cosense);
            plan.sources.push(planned);
        }
    }
    Ok(plan)
}
