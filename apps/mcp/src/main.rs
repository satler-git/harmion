//! CLI entry point for the Harmion MCP server.
//!
//! `connect` obtains credentials, `status` inspects the visible tools, and
//! `serve` runs the Streamable HTTP `/mcp` endpoint backed by a local node.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use harmion_mcp::adapters::{FactoryDataApi, FactoryInterpreterApi};
use harmion_mcp::auth::{self, ClientFactory, Credentials, WriteAccess};
use harmion_mcp::catalog::{Catalog, InterpreterApi};
use harmion_mcp::connect::{ConnectOptions, OfferOptions, connect as run_connect};
use harmion_mcp::server::{
    self, ServerContext, generate_token, resolve_token, validate_bind_security,
};
use harmion_mcp::service::McpService;
use harmion_mcp::tools::HarmionDataApi;
use tokio::sync::watch;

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
        /// Directory holding mcp-credentials.json (defaults to --node).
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
        /// Directory holding mcp-credentials.json (defaults to --node).
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Serve the Streamable HTTP MCP endpoint on `/mcp`.
    Serve {
        /// Harmion node directory (contains connection.json).
        #[arg(long)]
        node: PathBuf,
        /// Directory holding mcp-credentials.json (defaults to --node).
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Listen address; loopback by default.
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        /// Bearer token required on /mcp (falls back to HARMION_MCP_TOKEN, or a generated token printed to stderr).
        #[arg(long)]
        token: Option<String>,
        /// Allow requests without a bearer token. Only permitted on loopback addresses.
        #[arg(long)]
        allow_unauthenticated: bool,
        /// Hide the write tools and reject write calls even if credentials grant write.
        #[arg(long)]
        read_only: bool,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    harmion_logging::init("harmion_mcp=info");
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
        Command::Serve {
            node,
            state_dir,
            bind,
            token,
            allow_unauthenticated,
            read_only,
        } => {
            let state_dir = state_dir.unwrap_or_else(|| node.clone());
            serve(
                node,
                state_dir,
                &bind,
                token,
                allow_unauthenticated,
                read_only,
            )
        }
    }
}

fn serve(
    node: PathBuf,
    state_dir: PathBuf,
    bind: &str,
    token: Option<String>,
    allow_unauthenticated: bool,
    read_only_flag: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let addr = parse_bind(bind)?;
    validate_bind_security(addr, allow_unauthenticated)?;

    let info = auth::connection_info(&node)?;
    let credentials = Credentials::load(&state_dir)?;
    let read_only = read_only_flag || matches!(credentials.write_access(), WriteAccess::None);
    let factory = ClientFactory::new(info, &state_dir);

    let auth_token = if allow_unauthenticated {
        eprintln!(
            "harmion-mcp: warning: authentication disabled (--allow-unauthenticated is only allowed on loopback)"
        );
        None
    } else {
        match resolve_token(token)? {
            Some(token) => Some(token),
            None => {
                let token = generate_token()?;
                eprintln!("harmion-mcp: generated bearer token: {token}");
                Some(token)
            }
        }
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve_async(
        addr,
        factory,
        auth_token,
        allow_unauthenticated,
        read_only,
    ))
}

fn parse_bind(bind: &str) -> Result<SocketAddr, String> {
    if let Ok(addr) = bind.parse::<SocketAddr>() {
        return Ok(addr);
    }
    bind.to_socket_addrs()
        .map_err(|error| format!("cannot resolve --bind {bind:?}: {error}"))?
        .next()
        .ok_or_else(|| format!("--bind {bind:?} resolved to no address"))
}

async fn serve_async(
    addr: SocketAddr,
    factory: ClientFactory,
    auth_token: Option<String>,
    allow_unauthenticated: bool,
    read_only: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let catalog = Arc::new(Catalog::new());
    let interpreter_api: Arc<dyn InterpreterApi> =
        Arc::new(FactoryInterpreterApi::new(factory.clone()));
    let data_api: Arc<dyn HarmionDataApi> = Arc::new(FactoryDataApi::new(factory));

    catalog
        .sync(interpreter_api.as_ref())
        .await
        .map_err(|error| {
            format!(
                "interpreter catalog initial sync failed: {error}; check the local node and saved credentials"
            )
        })?;
    let watch_handle = catalog.spawn_watch(Arc::clone(&interpreter_api));

    let service = Arc::new(McpService::new(
        Arc::clone(&catalog),
        data_api,
        interpreter_api,
        read_only,
    ));
    let context = if allow_unauthenticated {
        ServerContext::unauthenticated(Arc::clone(&catalog), service)
    } else {
        let token = auth_token
            .as_deref()
            .ok_or("bearer token is required (or pass --allow-unauthenticated on loopback)")?;
        ServerContext::with_token(Arc::clone(&catalog), service, token)
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let local = listener.local_addr()?;
    eprintln!("harmion-mcp listening on http://{local}/mcp");

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let server = server::serve(listener, Arc::new(context), shutdown_rx);
    tokio::pin!(server);
    let signal = wait_for_signal();
    tokio::pin!(signal);
    let server_result = tokio::select! {
        result = &mut server => result,
        signal_result = &mut signal => {
            if let Err(error) = signal_result {
                eprintln!("harmion-mcp: cannot watch shutdown signals: {error}");
            }
            let _ = shutdown_tx.send(true);
            match tokio::time::timeout(Duration::from_secs(15), &mut server).await {
                Ok(result) => result,
                Err(_) => {
                    eprintln!("harmion-mcp: shutdown timed out; closing");
                    Ok(())
                }
            }
        }
    };
    // The background interpreter watch task is aborted when its handle drops;
    // give an active refresh in that task the same bounded send-through-save
    // completion window first.
    let gate = harmion_client::RefreshGate::shared();
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while gate.in_flight() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    drop(watch_handle);
    server_result.map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
    eprintln!("harmion-mcp stopped");
    Ok(())
}

async fn wait_for_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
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
            Command::Serve {
                node,
                state_dir,
                bind,
                token,
                allow_unauthenticated,
                read_only,
            } => {
                assert_eq!(node, PathBuf::from("/tmp/harmion-node"));
                assert_eq!(state_dir, None);
                assert_eq!(bind, "127.0.0.1:8787");
                assert_eq!(token, None);
                assert!(!allow_unauthenticated);
                assert!(!read_only);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn serve_accepts_security_and_read_only_flags() {
        let cli = Cli::try_parse_from([
            "harmion-mcp",
            "serve",
            "--node",
            "/tmp/n",
            "--state-dir",
            "/tmp/state",
            "--bind",
            "127.0.0.1:9999",
            "--token",
            "secret",
            "--read-only",
        ])
        .unwrap();
        match cli.command {
            Command::Serve {
                state_dir,
                bind,
                token,
                allow_unauthenticated,
                read_only,
                ..
            } => {
                assert_eq!(state_dir, Some(PathBuf::from("/tmp/state")));
                assert_eq!(bind, "127.0.0.1:9999");
                assert_eq!(token.as_deref(), Some("secret"));
                assert!(!allow_unauthenticated);
                assert!(read_only);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from([
            "harmion-mcp",
            "serve",
            "--node",
            "/tmp/n",
            "--allow-unauthenticated",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Serve {
                allow_unauthenticated: true,
                ..
            }
        ));
    }
}
