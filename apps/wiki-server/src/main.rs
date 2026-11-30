//! Wiki local-first JSON-RPC server.
//!
//! One JSON object per newline over a Unix socket. The M0 methods (`list`,
//! `open`, `workspace`, `search`, `save`) keep their request/response shapes;
//! M1/M3 adds persistence and the `status`, `create_page`, `create_snippet`,
//! `convert_fence`, `delete`, `transclude`, `export` and `conflicts` methods.

mod auth;
mod backend;
mod error;
mod export;
mod import;
mod model;
mod provider;
mod provider_loop;
mod search;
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

fn connect(options: ConnectOptions) -> Result<(), Box<dyn std::error::Error>> {
    let info = auth::connection_info(&options.node)?;
    if info.oauth_origin.is_none() {
        eprintln!(
            "warning: this node has no OAuth origin; connect will still issue tokens, \
             but they cannot be refreshed and `serve --node` will require a new connect"
        );
    }
    let client = Client::anonymous(info.clone())?;
    let pkce = auth::generate_pkce()?;
    let state = auth::random_state()?;

    let read_kind = if options.read_kind.is_empty() {
        vec!["wiki".to_owned()]
    } else {
        options.read_kind
    };
    let write_kind = if options.write_kind.is_empty() {
        vec!["wiki".to_owned(), "snippet".to_owned()]
    } else {
        options.write_kind
    };
    // One connection registers every built-in Provider manifest by default.
    let registrations = provider_loop::registrations_for_connect(
        options.provide,
        options.no_provider,
        options.provider_name.as_deref(),
    )?;
    let registered_names = registrations
        .iter()
        .map(|manifest| manifest.name.clone())
        .collect::<Vec<_>>();
    let provide_names = if options.provide {
        provider_loop::requested_provide_names(
            registered_names.first().map(String::as_str),
            &options.provide_name,
        )?
    } else {
        Vec::new()
    };
    let grants = GrantSpec {
        read: auth::filter_spec(options.read_all, read_kind.clone()),
        write: auth::filter_spec(options.write_all, write_kind.clone()),
        call: options.call,
        provide: options.provide,
        provide_names,
        manage_apps: false,
        manage_nodes: false,
    };
    let offer = ConnectionOffer {
        version: 1,
        name: options.name,
        redirect_uri: options.redirect_uri,
        web_origin: None,
        client_id: None,
        challenge: pkce.challenge,
        state,
        grants,
        provider: None,
        providers: registrations.clone(),
        provider_replace: false,
    };
    // Fail before creating a pending request if the offer violates the same
    // validation the node applies.
    harmion_client::protocol::connect::validate_offer(&offer)
        .map_err(|error| format!("invalid connection offer: {error}"))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot build connect runtime: {error}"))?;
    let completion = runtime.block_on(connect_async(
        &client,
        &offer,
        &pkce.verifier,
        options.timeout_secs,
        options.poll_secs,
    ))?;

    let now = auth::now_seconds();
    let expires_in = completion
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds > 0)
        .ok_or("node connect-complete returned no valid expires_in")?;
    let expected_names = registrations
        .iter()
        .map(|manifest| manifest.name.clone())
        .collect::<Vec<_>>();
    let providers = provider_loop::completion_providers(&completion, &expected_names)?;
    let provider_id = providers
        .first()
        .map(|binding| harmion_client::protocol::unhex::<32>(&binding.provider_id))
        .transpose()
        .map_err(|_| "connect-complete returned an invalid provider_id".to_owned())?
        .map(harmion_client::protocol::interpreter::ProviderId);
    if !expected_names.is_empty() && providers.is_empty() {
        eprintln!(
            "warning: the node approved the connection but returned no Provider registration; \
             `serve --node` will not attach a Provider"
        );
    }
    let credentials = auth::Credentials {
        version: 1,
        client_id: json_string(&completion, "client_id")?,
        access_token: json_string(&completion, "access_token")?,
        refresh_token: json_string(&completion, "refresh_token")?,
        expires_at: now.saturating_add(expires_in),
        scope: completion
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        oauth_origin: info.oauth_origin.clone(),
        provider_id,
        providers,
    };
    credentials.save(&options.node)?;
    let missing = credentials.missing_write_kinds(write_kind.iter());
    if !missing.is_empty() {
        eprintln!(
            "warning: the approved scope does not allow Write for kind(s): {}; \
             re-run connect with matching --write-kind values",
            missing.join(", ")
        );
    }
    println!("connected {} to {}", offer.name, info.endpoint);
    println!(
        "credentials: {} (mode 0600)",
        options.node.join(auth::CREDENTIALS_FILE).display()
    );
    println!("client_id: {}", credentials.client_id);
    if credentials.providers.is_empty() {
        println!("provider: no manifest registered");
    } else {
        for binding in &credentials.providers {
            println!(
                "provider: {} (provider_id {})",
                binding.name, binding.provider_id
            );
        }
    }
    println!(
        "access token expires at {} (unix seconds); it will refresh automatically",
        credentials.expires_at
    );
    if credentials.oauth_origin.is_none() {
        eprintln!("warning: no OAuth origin was published; automatic refresh is unavailable");
    }
    Ok(())
}

async fn connect_async(
    client: &Client,
    offer: &ConnectionOffer,
    verifier: &str,
    timeout_secs: u64,
    poll_secs: u64,
) -> Result<Value, Box<dyn std::error::Error>> {
    let started = client
        .connect_start(offer)
        .await
        .map_err(|error| format!("connect-start failed: {error}"))?;
    let connection_id = json_string(&started, "connection_id")?;
    let request_secret = json_string(&started, "request_secret")?;
    println!("connection: {connection_id}");
    match started.get("verification_url").and_then(Value::as_str) {
        Some(url) => {
            println!("Open this URL, then approve the request in Harmion Admin > Connect:");
            println!("  {url}");
        }
        None => println!(
            "Approve this request in Harmion Admin > Connect (no OAuth verification URL was published)."
        ),
    }
    println!(
        "Waiting for owner approval (up to {timeout_secs}s; no browser is opened automatically)..."
    );
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let mut last_status = String::new();
    loop {
        let request = ConnectionStatusRequest {
            connection_id: connection_id.clone(),
            request_secret: request_secret.clone(),
        };
        let view = client
            .connect_status(&request)
            .await
            .map_err(|error| format!("connect-status failed: {error}"))?;
        let status = view
            .get("status")
            .and_then(Value::as_str)
            .ok_or("connect-status returned no status")?
            .to_owned();
        if status != last_status {
            println!("status: {status}");
            last_status = status.clone();
        }
        match status.as_str() {
            "approved" => break,
            "denied" => return Err("the owner denied the connection request".into()),
            "expired" => {
                return Err(
                    "the connection request expired before approval; run connect again".into(),
                );
            }
            "completed" => {
                return Err(
                    "the connection was already completed without the tokens being saved; run connect again"
                        .into(),
                );
            }
            "pending" => {}
            other => return Err(format!("unexpected connection status {other:?}").into()),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out after {timeout_secs}s waiting for owner approval; the request expires after 5 minutes"
            )
            .into());
        }
        tokio::time::sleep(Duration::from_secs(poll_secs.max(1))).await;
    }
    let request = ConnectionCompleteRequest {
        connection_id,
        request_secret,
        code_verifier: verifier.to_owned(),
    };
    client
        .connect_complete(&request)
        .await
        .map_err(|error| format!("connect-complete failed: {error}").into())
}

fn json_string(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("node response is missing string field {key:?}"))
}

fn print_call(
    socket: &Path,
    method: &str,
    params: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let value = call(socket, method, params)?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn serve(
    path: &Path,
    data: Option<PathBuf>,
    node: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let provider_dir = node.clone();
    let state = match node {
        Some(dir) => State::open_node(dir),
        None => State::load(data),
    }
    .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
    let status = state.status();
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            fs::remove_file(path)?;
        }
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("refusing to remove non-socket path {}", path.display()),
            )
            .into());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let listener = UnixListener::bind(path)?;
    // The local IPC endpoint carries the same data as the store; keep it
    // owner-only even when the process umask is permissive.
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    eprintln!(
        "wiki-server listening on {} (backend={}, persistence={})",
        path.display(),
        status["backend"].as_str().unwrap_or("?"),
        status["persistence"].as_str().unwrap_or("-")
    );
    let state = Arc::new(Mutex::new(state));
    let stop = Arc::new(AtomicBool::new(false));
    stop_on_signal(Arc::clone(&stop), path.to_path_buf());
    // The startup snapshot is complete; the Provider loop serves invocations
    // from it and never performs node writes.
    let (provider_stop, provider_watch) = tokio::sync::watch::channel(false);
    let provider_threads = match provider_dir {
        Some(dir) => provider_loop::spawn(dir, Arc::clone(&state), provider_watch),
        None => Vec::new(),
    };

    let clients = Arc::new(Mutex::new(Clients::default()));
    let mut handlers = Vec::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) => {
                eprintln!("accept failed: {error}");
                continue;
            }
        };
        // `stop_on_signal` wakes the blocking accept with a throwaway
        // connection; this one is not a client.
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let id = match clients.lock().expect("clients lock").register(&stream) {
            Ok(id) => id,
            Err(error) => {
                eprintln!("client failed: {error}");
                continue;
            }
        };
        let state = Arc::clone(&state);
        let clients = Arc::clone(&clients);
        let stop = Arc::clone(&stop);
        handlers.push(thread::spawn(move || {
            if let Err(error) = handle_client(stream, state, stop) {
                eprintln!("client failed: {error}");
            }
            clients.lock().expect("clients lock").unregister(id);
        }));
    }
    // No new clients. Requests already being served keep their connection
    // until they finish; a client blocked in `read_line` is woken by the
    // socket shutdown, so the handlers join without waiting for idle clients.
    let _ = fs::remove_file(path);
    clients.lock().expect("clients lock").shutdown_all();
    join_handlers(handlers);
    provider_loop::shutdown(provider_stop, provider_threads);
    eprintln!("wiki-server stopped");
    Ok(())
}

/// Join request handlers, but only for a bounded time: a handler in the middle
/// of a long local operation must not hold the process open.
fn join_handlers(handlers: Vec<thread::JoinHandle<()>>) {
    let deadline = Instant::now() + Duration::from_secs(2);
    for handler in handlers {
        while !handler.is_finished() {
            if Instant::now() >= deadline {
                eprintln!("client failed: a request handler did not stop; leaving it to exit");
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = handler.join();
    }
}

/// Connections a shutdown must close. Without this, an idle client keeps its
/// handler thread blocked in `read_line` while the process tries to exit.
#[derive(Default)]
struct Clients {
    next_id: u64,
    open: HashMap<u64, UnixStream>,
}

impl Clients {
    fn register(&mut self, stream: &UnixStream) -> std::io::Result<u64> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.open.insert(id, stream.try_clone()?);
        Ok(id)
    }

    fn unregister(&mut self, id: u64) {
        self.open.remove(&id);
    }

    fn shutdown_all(&mut self) {
        for (_, stream) in self.open.drain() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Set `stop` on SIGINT or SIGTERM. The accept loop is blocking, so the signal
/// thread also connects once to wake it.
fn stop_on_signal(stop: Arc<AtomicBool>, socket: PathBuf) {
    thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("signal: cannot build the runtime: {error}");
                return;
            }
        };
        runtime.block_on(async {
            #[cfg(unix)]
            {
                let mut terminate =
                    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    {
                        Ok(terminate) => terminate,
                        Err(error) => {
                            eprintln!("signal: cannot watch SIGTERM: {error}");
                            return;
                        }
                    };
                tokio::select! {
                    result = tokio::signal::ctrl_c() => {
                        if let Err(error) = result {
                            eprintln!("signal: cannot watch SIGINT: {error}");
                            return;
                        }
                    }
                    _ = terminate.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                if let Err(error) = tokio::signal::ctrl_c().await {
                    eprintln!("signal: cannot watch SIGINT: {error}");
                    return;
                }
            }
        });
        stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(1);
        while UnixStream::connect(&socket).is_err() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    });
}

#[derive(Debug, Deserialize)]
struct Request {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

fn handle_client(
    mut stream: UnixStream,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 2 * 1024 * 1024 {
            let response = json!({
                "id": null,
                "error": { "code": 413, "message": "request line exceeds 2 MiB" }
            });
            let mut bytes = serde_json::to_vec(&response).expect("response serializes");
            bytes.push(b'\n');
            stream.write_all(&bytes)?;
            stream.flush()?;
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => dispatch(&state, request, &stop),
            Err(error) => json!({
                "id": null,
                "error": { "code": 400, "message": format!("invalid request: {error}") }
            }),
        };
        // The socket is already shut down during a stop request; writing would
        // only report a broken pipe.
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut bytes = serde_json::to_vec(&response).expect("response serializes");
        bytes.push(b'\n');
        stream.write_all(&bytes)?;
        stream.flush()?;
    }
    Ok(())
}

fn dispatch(state: &Arc<Mutex<State>>, request: Request, stop: &AtomicBool) -> Value {
    let request_id = request.id;
    let result = dispatch_result(state, &request, stop);
    match result {
        Ok(result) => json!({ "id": request_id, "result": result }),
        Err(error) => error.to_json(request_id),
    }
}

fn dispatch_result(
    state: &Arc<Mutex<State>>,
    request: &Request,
    stop: &AtomicBool,
) -> RpcResult<Value> {
    let params = &request.params;
    match request.method.as_str() {
        "list" => {
            let filter = optional_str(params, "type")?;
            let state = state.lock().expect("state lock");
            let mut items = state.list();
            if let Some(filter) = filter {
                items.retain(|item| item.content_type == filter);
            }
            Ok(json!({ "items": items }))
        }
        "open" => {
            let id = required_str(params, "id")?;
            let state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.open(&id)?).expect("content serializes"))
        }
        "workspace" => {
            let id = required_str(params, "id")?;
            let state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.workspace(&id)?).expect("workspace serializes"))
        }
        "search" => {
            let query = optional_str(params, "query")?.unwrap_or_default();
            let state = state.lock().expect("state lock");
            Ok(json!({ "items": state.search(&query) }))
        }
        "save" => {
            let id = required_str(params, "id")?;
            let rev = required_u64(params, "rev")?;
            let body = required_str(params, "body")?;
            let auto_convert = optional_bool(params, "auto_convert")?.unwrap_or(false);
            let mut state = state.lock().expect("state lock");
            if auto_convert {
                Ok(
                    serde_json::to_value(state.save_with_conversion(&id, rev, body)?)
                        .expect("save report serializes"),
                )
            } else {
                Ok(serde_json::to_value(state.save(&id, rev, body)?).expect("content serializes"))
            }
        }
        "status" => {
            let state = state.lock().expect("state lock");
            Ok(state.status())
        }
        "provider_list" => Ok(provider::list()),
        "provider_call" => {
            let name = required_str(params, "name")?;
            let state = state.lock().expect("state lock");
            provider::call(&state, &name, params)
        }
        "update_meta" => {
            let id = required_str(params, "id")?;
            let rev = optional_u64(params, "rev")?;
            let title = optional_str(params, "title")?;
            let tags = if params.get("tags").is_some() {
                Some(optional_str_array(params, "tags")?)
            } else {
                None
            };
            let aliases = if params.get("aliases").is_some() {
                Some(optional_str_array(params, "aliases")?)
            } else {
                None
            };
            let mut state = state.lock().expect("state lock");
            Ok(
                serde_json::to_value(state.update_meta(&id, rev, title, tags, aliases)?)
                    .expect("content serializes"),
            )
        }
        "create_page" => {
            let title = required_str(params, "title")?;
            let body = required_str(params, "body")?;
            let tags = optional_str_array(params, "tags")?;
            let aliases = optional_str_array(params, "aliases")?;
            let mut state = state.lock().expect("state lock");
            Ok(
                serde_json::to_value(state.create_page(&title, body, tags, aliases)?)
                    .expect("content serializes"),
            )
        }
        "create_snippet" => {
            let title = required_str(params, "title")?;
            let body = required_str(params, "body")?;
            let format = optional_str(params, "format")?;
            let language = optional_str(params, "language")?;
            let kinds = optional_str_array(params, "kinds")?;
            let mut state = state.lock().expect("state lock");
            Ok(
                serde_json::to_value(state.create_snippet(&title, body, format, language, kinds)?)
                    .expect("content serializes"),
            )
        }
        "convert_fence" => {
            let page_id = required_str(params, "page_id")?;
            let fence_index = optional_u64(params, "fence_index")?;
            let start = optional_u64(params, "start")?;
            let end = optional_u64(params, "end")?;
            let selection = match (fence_index, start, end) {
                (Some(_), _, _) => {
                    if start.is_some() || end.is_some() {
                        return Err(RpcError::bad_request(
                            "use either fence_index or start+end, not both",
                        ));
                    }
                    FenceSelection::Index(
                        usize::try_from(fence_index.unwrap())
                            .map_err(|_| RpcError::bad_request("fence_index is out of range"))?,
                    )
                }
                (None, Some(start), Some(end)) => FenceSelection::Span {
                    start: usize::try_from(start)
                        .map_err(|_| RpcError::bad_request("start is out of range"))?,
                    end: usize::try_from(end)
                        .map_err(|_| RpcError::bad_request("end is out of range"))?,
                },
                (None, None, None) => {
                    return Err(RpcError::bad_request(
                        "convert_fence requires fence_index or start+end",
                    ));
                }
                (None, Some(_), None) | (None, None, Some(_)) => {
                    return Err(RpcError::bad_request(
                        "convert_fence span requires both start and end",
                    ));
                }
            };
            let title = optional_str(params, "title")?;
            let mut state = state.lock().expect("state lock");
            let report = state.convert_fence(&page_id, selection, title)?;
            Ok(serde_json::to_value(report).expect("convert report serializes"))
        }
        "delete" => {
            let id = required_str(params, "id")?;
            let rev = optional_u64(params, "rev")?;
            let mut state = state.lock().expect("state lock");
            let content = state.delete_with_rev(&id, rev)?;
            Ok(json!({ "deleted": true, "id": id, "content": content }))
        }
        "transclude" => {
            let id = required_str(params, "id")?;
            let depth = optional_u64(params, "depth")?.unwrap_or(1);
            let depth =
                u32::try_from(depth).map_err(|_| RpcError::bad_request("depth is out of range"))?;
            let state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.transclude(&id, depth)?)
                .expect("transclusion serializes"))
        }
        "export" => {
            let raw = optional_bool(params, "raw")?.unwrap_or(false);
            let dir = optional_str(params, "dir")?;
            let state = state.lock().expect("state lock");
            Ok(state.export(raw, dir.as_deref().map(Path::new))?)
        }
        "import" => {
            let dir = required_str(params, "dir")?;
            let mut state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.import_dir(Path::new(&dir))?)
                .expect("import report serializes"))
        }
        "watch" => {
            let since = optional_u64(params, "since")?.unwrap_or(0);
            let timeout_ms = optional_u64(params, "timeout_ms")?.unwrap_or(20_000);
            let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000));
            let watch = state.lock().expect("state lock").watch_handle();
            let (generation, changed) = &*watch;
            let mut current = generation.lock().expect("watch lock");
            // Wait in slices so a shutdown does not have to wait for the whole
            // long-poll timeout before the handler can exit.
            let deadline = Instant::now() + timeout;
            while *current == since && !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let (next, wait) = changed
                    .wait_timeout(current, remaining.min(Duration::from_millis(100)))
                    .expect("watch lock");
                current = next;
                if wait.timed_out() && Instant::now() >= deadline {
                    break;
                }
            }
            let generation = *current;
            drop(current);
            let state = state.lock().expect("state lock");
            Ok(json!({
                "generation": generation,
                "changed": generation != since,
                "items": state.list(),
            }))
        }
        "conflicts" => {
            let id = required_str(params, "id")?;
            let state = state.lock().expect("state lock");
            state.conflicts(&id)
        }
        other => Err(RpcError::new(404, format!("unknown method {other}"))),
    }
}

fn call(socket: &Path, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
    let mut stream = UnixStream::connect(socket)?;
    let request = json!({ "id": 1, "method": method, "params": params });
    let mut bytes = serde_json::to_vec(&request)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()?;

    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let response: Value = serde_json::from_str(&line)?;
    if let Some(error) = response.get("error") {
        return Err(format!("server error: {error}").into());
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn connect_command(args: &[&str]) -> Command {
        let mut argv = vec!["wiki-server", "connect", "--node", "/tmp/harmion-test-node"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv).expect("connect arguments parse");
        cli.command
    }

    #[test]
    fn connect_parses_the_provider_options() {
        let Command::Connect {
            provider_name,
            no_provider,
            provide_name,
            no_provide,
            ..
        } = connect_command(&[])
        else {
            panic!("expected connect");
        };
        assert_eq!(provider_name, None);
        assert!(!no_provider);
        assert!(provide_name.is_empty());
        assert!(!no_provide);

        let Command::Connect {
            provider_name,
            no_provider,
            provide_name,
            ..
        } = connect_command(&[
            "--provider-name",
            "wiki/transclude",
            "--provide-name",
            "wiki/outline",
        ])
        else {
            panic!("expected connect");
        };
        assert_eq!(provider_name.as_deref(), Some("wiki/transclude"));
        assert!(!no_provider);
        assert_eq!(provide_name, ["wiki/outline"]);

        let Command::Connect {
            no_provider,
            no_provide,
            ..
        } = connect_command(&["--no-provider", "--no-provide"])
        else {
            panic!("expected connect");
        };
        assert!(no_provider);
        assert!(no_provide);
    }

    #[test]
    fn no_provider_conflicts_with_an_explicit_provider_name() {
        assert!(
            Cli::try_parse_from([
                "wiki-server",
                "connect",
                "--node",
                "/tmp/harmion-test-node",
                "--no-provider",
                "--provider-name",
                "wiki/outline",
            ])
            .is_err()
        );
    }
}
