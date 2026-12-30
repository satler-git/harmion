//! CLI entry point for the Harmion MCP server.
//!
//! Step 1 provides `connect` and `status`; `serve` accepts its Step 2 CLI
//! contract and exits with an explicit not-yet-implemented error.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use harmion_mcp::auth::{self, ClientFactory, Credentials};
use harmion_mcp::catalog::Catalog;
use harmion_mcp::connect::{ConnectOptions, OfferOptions, connect as run_connect};

#[derive(Debug, Parser)]
#[command(name = "harmion-mcp", about = "Harmion MCP server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Connect this MCP server to a local node through the integrated OAuth flow.
    Connect {
        /// Harmion node directory (contains connection.json).
        #[arg(long)]
        node: PathBuf,
        /// Directory holding credentials.json (defaults to --node).
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Connection name shown in the owner approval screen.
        #[arg(long, default_value = "harmion-mcp")]
        name: String,
        /// Read grant: `all` (default) or comma-separated kind names.
        #[arg(long, default_value = "all", value_delimiter = ',')]
        read: Vec<String>,
        /// Write kind grants; defaults to `agent`.
        #[arg(long = "write-kind", default_value = "agent", value_delimiter = ',')]
        write_kind: Vec<String>,
        /// Request no write grant.
        #[arg(long)]
        read_only: bool,
        /// Interpreter call patterns; defaults to `*`.
        #[arg(long = "call-pattern", default_value = "*", value_delimiter = ',')]
        call_pattern: Vec<String>,
        /// Request no Interpreter call patterns.
        #[arg(long)]
        no_interpreters: bool,
        /// Maximum wait for owner approval, in seconds.
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
        /// Status polling interval, in seconds.
        #[arg(long, default_value_t = 1)]
        poll_secs: u64,
    },
    /// Show saved credentials, node target and currently visible Interpreter tools.
    Status {
        /// Harmion node directory (contains connection.json).
        #[arg(long)]
        node: PathBuf,
        /// Directory holding credentials.json (defaults to --node).
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Serve the Streamable HTTP MCP endpoint on `/mcp` (implemented in Step 2).
    Serve {
        /// Harmion node directory (contains connection.json).
        #[arg(long)]
        node: PathBuf,
        /// Directory holding credentials.json (defaults to --node).
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Listen address; loopback only by default.
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        /// Bearer token required on /mcp (Step 2 defines omission semantics).
        #[arg(long)]
        token: Option<String>,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    match Cli::parse().command {
        Command::Connect {
            node,
            state_dir,
            name,
            read,
            write_kind,
            read_only,
            call_pattern,
            no_interpreters,
            timeout_secs,
            poll_secs,
        } => {
            let state_dir = state_dir.unwrap_or_else(|| node.clone());
            let offer = OfferOptions {
                name,
                read,
                write_kind,
                read_only,
                call_pattern,
                no_interpreters,
            };
            run_connect(ConnectOptions {
                node,
                state_dir,
                offer,
                timeout_secs,
                poll_secs,
            })
        }
        Command::Status { node, state_dir } => {
            let state_dir = state_dir.unwrap_or_else(|| node.clone());
            status(&node, state_dir)
        }
        Command::Serve { bind, .. } => Err(format!(
            "harmion-mcp serve is not implemented in Step 1; the Streamable HTTP endpoint (/mcp on {bind}) is planned for Step 2"
        )
        .into()),
    }
}

fn status(node: &Path, state_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let info = auth::connection_info(node)?;
    let credentials = Credentials::load(&state_dir)?;
    let client = ClientFactory::new(info.clone(), &state_dir).client()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let catalog = Catalog::new();
    runtime.block_on(catalog.sync(&client))?;
    let snapshot = catalog.snapshot();
    println!(
        "connection: {}",
        info.socket
            .clone()
            .or(info.endpoint.clone())
            .unwrap_or_default()
    );
    println!("node: {}", node.display());
    println!("state_dir: {}", state_dir.display());
    println!("client_id: {}", credentials.client_id);
    println!("scope: {}", credentials.scope);
    println!("expires_at: {} (unix seconds)", credentials.expires_at);
    if snapshot.tools.is_empty() {
        println!("tools: none");
    } else {
        println!("tools: {}", snapshot.tools.len());
        for (tool_name, entry) in &snapshot.tools {
            println!(
                "{tool_name}\t{}\tconnected={}\tmanifest_digest={}",
                entry.name, entry.connected, entry.manifest_digest
            );
        }
    }
    for exclusion in &snapshot.excluded {
        eprintln!(
            "excluded: {} ({:?}, tool={:?}, provider_id={:?})",
            exclusion.interpreter_name, exclusion.kind, exclusion.tool_name, exclusion.provider_id
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_defaults_match_the_default_mcp_offer() {
        let cli =
            Cli::try_parse_from(["harmion-mcp", "connect", "--node", "/tmp/harmion-node"]).unwrap();
        match cli.command {
            Command::Connect {
                node,
                state_dir,
                name,
                read,
                write_kind,
                read_only,
                call_pattern,
                no_interpreters,
                timeout_secs,
                poll_secs,
            } => {
                assert_eq!(node, PathBuf::from("/tmp/harmion-node"));
                assert_eq!(state_dir, None);
                assert_eq!(name, "harmion-mcp");
                assert_eq!(read, vec!["all".to_owned()]);
                assert_eq!(write_kind, vec!["agent".to_owned()]);
                assert!(!read_only);
                assert_eq!(call_pattern, vec!["*".to_owned()]);
                assert!(!no_interpreters);
                assert_eq!(timeout_secs, 300);
                assert_eq!(poll_secs, 1);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn connect_accepts_the_documented_flags() {
        let cli = Cli::try_parse_from([
            "harmion-mcp",
            "connect",
            "--node",
            "/tmp/n",
            "--state-dir",
            "/tmp/state",
            "--name",
            "custom",
            "--read",
            "wiki,mote",
            "--write-kind",
            "agent,wiki",
            "--call-pattern",
            "wiki/*",
            "--no-interpreters",
            "--timeout-secs",
            "5",
            "--poll-secs",
            "2",
        ])
        .unwrap();
        match cli.command {
            Command::Connect {
                state_dir,
                name,
                read,
                write_kind,
                call_pattern,
                no_interpreters,
                timeout_secs,
                poll_secs,
                ..
            } => {
                assert_eq!(state_dir, Some(PathBuf::from("/tmp/state")));
                assert_eq!(name, "custom");
                assert_eq!(read, vec!["wiki".to_owned(), "mote".to_owned()]);
                assert_eq!(write_kind, vec!["agent".to_owned(), "wiki".to_owned()]);
                assert_eq!(call_pattern, vec!["wiki/*".to_owned()]);
                assert!(no_interpreters);
                assert_eq!(timeout_secs, 5);
                assert_eq!(poll_secs, 2);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn serve_defaults_to_loopback_8787() {
        let cli =
            Cli::try_parse_from(["harmion-mcp", "serve", "--node", "/tmp/harmion-node"]).unwrap();
        match cli.command {
            Command::Serve { bind, token, .. } => {
                assert_eq!(bind, "127.0.0.1:8787");
                assert_eq!(token, None);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
