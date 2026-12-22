//! Wiki local-first JSON-RPC server.
//!
//! One JSON object per newline over a Unix socket. The M0 methods (`list`,
//! `open`, `workspace`, `search`, `save`) keep their request/response shapes;
//! M1/M3 adds persistence and the `status`, `create_page`, `create_snippet`,
//! `convert_fence`, `delete`, `transclude`, `export` and `conflicts` methods.

mod attachments;
mod auth;
mod backend;
mod error;
mod export;
mod import;
mod model;
mod provider;
mod provider_loop;
mod slug;
mod store;
mod transclude;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use clap::{Parser, Subcommand};
use harmion_client::Client;
use harmion_client::protocol::GrantSpec;
use harmion_client::protocol::connect::{
    ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

use error::{
    RpcError, RpcResult, optional_bool, optional_str, optional_str_array, optional_u64,
    required_str, required_u64,
};
use store::{FenceSelection, State};

const SOCKET_DEFAULT: &str = "/tmp/harmion-wiki-m0.sock";

#[derive(Debug, Parser)]
#[command(name = "wiki-server", about = "Wiki local-first JSON-RPC server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve the Unix-socket JSON-RPC endpoint.
    Serve {
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
        /// Persist all Contents to this JSON file (atomic, mode 0600).
        /// Omit for an in-memory server seeded with fixtures.
        #[arg(long, conflicts_with = "node")]
        data: Option<PathBuf>,
        /// Use OAuth credentials from `<DIR>/credentials.json` and read
        /// `kind=wiki` Contents from a real local node. Run
        /// `wiki-server connect --node DIR` once first.
        #[arg(long, conflicts_with = "data")]
        node: Option<PathBuf>,
    },
    /// Connect this Wiki app to a local node through the integrated OAuth flow.
    ///
    /// Prints the verification URL. Approve the request in Harmion Admin
    /// (Connect), then the command stores access/refresh tokens in
    /// `<DIR>/credentials.json` (mode 0600) without printing them.
    Connect {
        #[arg(long)]
        node: PathBuf,
        #[arg(long, default_value = "Harmion Wiki")]
        name: String,
        /// Loopback callback registered with the node. It is not opened or
        /// served by this command; owner approval happens in Harmion Admin.
        #[arg(long, default_value = "http://127.0.0.1:53682/wiki/callback")]
        redirect_uri: String,
        /// Read kind grants; defaults to `wiki`.
        #[arg(long = "read-kind", value_delimiter = ',')]
        read_kind: Vec<String>,
        /// Write kind grants; defaults to `wiki,snippet`. Snippet conversion
        /// kinds from `!` fences must be included here.
        #[arg(long = "write-kind", value_delimiter = ',')]
        write_kind: Vec<String>,
        #[arg(long)]
        read_all: bool,
        #[arg(long)]
        write_all: bool,
        /// Request Interpreter `call` (default; use --no-call to omit).
        #[arg(long)]
        no_call: bool,
        /// Request Provider registration (default; use --no-provide to omit).
        #[arg(long)]
        no_provide: bool,
        /// Provider names to request; defaults to the three built-in Wiki
        /// providers.
        #[arg(long = "provide-name", value_delimiter = ',')]
        provide_name: Vec<String>,
        /// Register only one built-in Provider manifest instead of all three:
        /// `wiki/backlinks`, `wiki/outline` or `wiki/transclude`.
        #[arg(
            long = "provider-name",
            value_name = "NAME",
            conflicts_with = "no_provider"
        )]
        provider_name: Option<String>,
        /// Do not register a Provider manifest. The requested provide_names
        /// (all three built-ins by default) are still granted.
        #[arg(long)]
        no_provider: bool,
        /// Maximum wait for owner approval, in seconds.
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
        #[arg(long, default_value_t = 1)]
        poll_secs: u64,
    },
    List {
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Open {
        id: String,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Workspace {
        id: String,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Search {
        query: String,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Save {
        id: String,
        #[arg(long)]
        rev: u64,
        /// Convert loose `!` fences into snippets and canonical host fences.
        #[arg(long)]
        auto_convert: bool,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Status {
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Conflicts {
        id: String,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Transclude {
        id: String,
        #[arg(long, default_value_t = 1)]
        depth: u32,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Export {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        raw: bool,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Import {
        dir: PathBuf,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    /// Create a page; the body is read from stdin.
    #[command(name = "create_page")]
    CreatePage {
        title: String,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        aliases: Vec<String>,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    /// Create a snippet; the body is read from stdin.
    #[command(name = "create_snippet")]
    CreateSnippet {
        title: String,
        #[arg(long)]
        format: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    /// Convert one loose `!` fenced block into a snippet + canonical host body.
    #[command(name = "convert_fence")]
    ConvertFence {
        page_id: String,
        #[arg(long, conflicts_with_all = ["start", "end"])]
        fence_index: Option<u64>,
        #[arg(long, requires = "end", conflicts_with = "fence_index")]
        start: Option<u64>,
        #[arg(long, requires = "start", conflicts_with = "fence_index")]
        end: Option<u64>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    #[command(name = "update_meta")]
    UpdateMeta {
        id: String,
        #[arg(long)]
        rev: Option<u64>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        aliases: Vec<String>,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    Delete {
        id: String,
        #[arg(long)]
        rev: Option<u64>,
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
    /// Remove CAS originals that no Content references. Never runs automatically.
    #[command(name = "attachment_gc")]
    AttachmentGc {
        #[arg(long, default_value = SOCKET_DEFAULT)]
        socket: PathBuf,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    match Cli::parse().command {
        Command::Serve { socket, data, node } => serve(&socket, data, node),
        Command::Connect {
            node,
            name,
            redirect_uri,
            read_kind,
            write_kind,
            read_all,
            write_all,
            no_call,
            no_provide,
            provide_name,
            provider_name,
            no_provider,
            timeout_secs,
            poll_secs,
        } => connect(ConnectOptions {
            node,
            name,
            redirect_uri,
            read_kind,
            write_kind,
            read_all,
            write_all,
            call: !no_call,
            provide: !no_provide,
            provide_name,
            provider_name,
            no_provider,
            timeout_secs,
            poll_secs,
        }),
        Command::List { socket } => print_call(&socket, "list", json!({})),
        Command::Open { id, socket } => print_call(&socket, "open", json!({ "id": id })),
        Command::Workspace { id, socket } => print_call(&socket, "workspace", json!({ "id": id })),
        Command::Search { query, socket } => {
            print_call(&socket, "search", json!({ "query": query }))
        }
        Command::Save {
            id,
            rev,
            auto_convert,
            socket,
        } => {
            let body = read_stdin_body()?;
            print_call(
                &socket,
                "save",
                json!({
                    "id": id,
                    "rev": rev,
                    "body": body,
                    "auto_convert": auto_convert,
                }),
            )
        }
        Command::Status { socket } => print_call(&socket, "status", json!({})),
        Command::Conflicts { id, socket } => print_call(&socket, "conflicts", json!({ "id": id })),
        Command::Transclude { id, depth, socket } => {
            print_call(&socket, "transclude", json!({ "id": id, "depth": depth }))
        }
        Command::Export { dir, raw, socket } => print_call(
            &socket,
            "export",
            json!({ "dir": dir.map(|dir| dir.display().to_string()), "raw": raw }),
        ),
        Command::Import { dir, socket } => print_call(
            &socket,
            "import",
            json!({ "dir": dir.display().to_string() }),
        ),
        Command::CreatePage {
            title,
            tags,
            aliases,
            socket,
        } => {
            let body = read_stdin_body()?;
            print_call(
                &socket,
                "create_page",
                json!({ "title": title, "body": body, "tags": tags, "aliases": aliases }),
            )
        }
        Command::CreateSnippet {
            title,
            format,
            language,
            kinds,
            socket,
        } => {
            let body = read_stdin_body()?;
            print_call(
                &socket,
                "create_snippet",
                json!({
                    "title": title,
                    "body": body,
                    "format": format,
                    "language": language,
                    "kinds": kinds,
                }),
            )
        }
        Command::ConvertFence {
            page_id,
            fence_index,
            start,
            end,
            title,
            socket,
        } => print_call(
            &socket,
            "convert_fence",
            json!({
                "page_id": page_id,
                "fence_index": fence_index,
                "start": start,
                "end": end,
                "title": title,
            }),
        ),
        Command::UpdateMeta {
            id,
            rev,
            title,
            tags,
            aliases,
            socket,
        } => print_call(
            &socket,
            "update_meta",
            json!({ "id": id, "rev": rev, "title": title, "tags": tags, "aliases": aliases }),
        ),
        Command::Delete { id, rev, socket } => {
            print_call(&socket, "delete", json!({ "id": id, "rev": rev }))
        }
        Command::AttachmentGc { socket } => print_call(&socket, "attachment_gc", json!({})),
    }
}

/// Read the whole body from stdin exactly once. Split out so `save` and the
/// create commands cannot accidentally consume stdin twice.
fn read_stdin_body() -> std::io::Result<String> {
    let mut body = String::new();
    std::io::stdin().read_to_string(&mut body)?;
    Ok(body)
}

struct ConnectOptions {
    node: PathBuf,
    name: String,
    redirect_uri: String,
    read_kind: Vec<String>,
    write_kind: Vec<String>,
    read_all: bool,
    write_all: bool,
    call: bool,
    provide: bool,
    provide_name: Vec<String>,
    provider_name: Option<String>,
    no_provider: bool,
    timeout_secs: u64,
    poll_secs: u64,
}

#[cfg(test)]
mod cli_tests;
mod connect;
mod serve;
pub(crate) use connect::*;
pub(crate) use serve::*;
