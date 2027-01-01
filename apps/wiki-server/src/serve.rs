use super::*;
use crate::subscription::SubscriptionScope;
use crate::write::{BatchSaveRequest, SaveOperation};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

fn optional_attributes(params: &Value, key: &str) -> RpcResult<Vec<crate::model::Attribute>> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                serde_json::from_value::<crate::model::Attribute>(item.clone()).map_err(|error| {
                    RpcError::bad_request(format!(
                        "parameter {key:?} contains an invalid attribute: {error}"
                    ))
                })
            })
            .collect(),
        Some(_) => Err(RpcError::bad_request(format!(
            "parameter {key:?} must be an array of attributes"
        ))),
    }
}

fn settings_changes(params: &Value) -> RpcResult<Vec<(String, Option<String>)>> {
    let changes = params
        .get("changes")
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::bad_request("missing object parameter \"changes\""))?;
    let mut out = Vec::with_capacity(changes.len());
    for (key, value) in changes {
        let value = match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            _ => {
                return Err(RpcError::bad_request(format!(
                    "settings change for {key:?} must be a string or null"
                )));
            }
        };
        out.push((key.clone(), value));
    }
    Ok(out)
}

fn settings_wire(resolved: &harmion_wiki_core::harmion_settings::ResolvedSettings) -> Value {
    json!({
        "timezone": resolved.timezone,
        "day_start": resolved.day_start.map(|day_start| day_start.format()),
        "daily_template": resolved.folio_daily_template,
        "new_page_template": resolved.folio_new_page_template,
        "home_sort": resolved.folio_home_sort,
    })
}

pub(super) fn serve(path: &Path, node: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let provider_dir = node.clone();
    let state =
        State::open_node(node).map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
    ensure_socket_parent(path)?;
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
    eprintln!("wiki-server listening on {}", path.display());
    let state = Arc::new(Mutex::new(state));
    let stop = Arc::new(AtomicBool::new(false));
    stop_on_signal(Arc::clone(&stop), path.to_path_buf());
    // The startup snapshot is complete; the Provider loop serves invocations
    // from it and never performs node writes.
    let (provider_stop, provider_watch) = tokio::sync::watch::channel(false);
    let provider_threads = provider_loop::spawn(provider_dir, Arc::clone(&state), provider_watch);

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
    wait_for_refresh_shutdown();
    eprintln!("wiki-server stopped");
    Ok(())
}

/// Bounded wait for an OAuth refresh (reload through save) that is still in
/// flight in a request handler, subscription pump, or provider loop when the
/// server is asked to stop. Interrupting between node rotation and disk save
/// would leave a consumed refresh token on disk.
fn wait_for_refresh_shutdown() {
    let gate = crate::auth::shared_refresh_gate();
    let deadline = Instant::now() + Duration::from_secs(10);
    while gate.in_flight() > 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if gate.in_flight() > 0 {
        eprintln!("wiki-server: an OAuth refresh did not finish before shutdown; exiting anyway");
    }
}

/// A fresh node may not have created `$XDG_RUNTIME_DIR/harmion` yet; the
/// wiki server owns its socket directory and keeps it owner-only.
fn ensure_socket_parent(path: &Path) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() || parent.is_dir() {
        return Ok(());
    }
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
}

/// Join request handlers, but only for a bounded time: a handler in the middle
/// of a long local operation must not hold the process open.
pub(super) fn join_handlers(handlers: Vec<thread::JoinHandle<()>>) {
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
pub(super) struct Clients {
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
pub(super) fn stop_on_signal(stop: Arc<AtomicBool>, socket: PathBuf) {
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
pub(super) struct Request {
    pub(crate) id: u64,
    pub(crate) method: String,
    #[serde(default)]
    pub(crate) params: Value,
}

/// A 10 MiB attachment is about 13.3 MiB as base64 plus the JSON envelope.
pub(super) const MAX_REQUEST_LINE: usize = 16 * 1024 * 1024;

enum BoundedLine {
    Line,
    Eof,
    TooLong,
}

/// Read one newline-terminated request into `out` without ever buffering more
/// than `max` bytes. The old `read_line` check only ran after the whole line
/// had already been allocated, so an oversized request could exhaust memory.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max: usize,
    out: &mut Vec<u8>,
) -> std::io::Result<BoundedLine> {
    out.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if out.is_empty() {
                BoundedLine::Eof
            } else {
                BoundedLine::Line
            });
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            if out.len() + position + 1 > max {
                return Ok(BoundedLine::TooLong);
            }
            out.extend_from_slice(&available[..=position]);
            reader.consume(position + 1);
            return Ok(BoundedLine::Line);
        }
        if out.len() + available.len() > max {
            return Ok(BoundedLine::TooLong);
        }
        let len = available.len();
        out.extend_from_slice(available);
        reader.consume(len);
    }
}

fn write_response(stream: &mut UnixStream, response: &Value) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(response).expect("response serializes");
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()
}

pub(super) fn handle_client(
    mut stream: UnixStream,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = Vec::new();
    loop {
        match read_bounded_line(&mut reader, MAX_REQUEST_LINE, &mut line)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLong => {
                tracing::warn!(code = 413, message = "request line exceeds 16 MiB");
                write_response(
                    &mut stream,
                    &json!({
                        "id": null,
                        "error": { "code": 413, "message": "request line exceeds 16 MiB" }
                    }),
                )?;
                break;
            }
            BoundedLine::Line => {}
        }
        let Ok(line) = std::str::from_utf8(&line) else {
            tracing::debug!(code = 400, message = "invalid request: invalid UTF-8");
            write_response(
                &mut stream,
                &json!({
                    "id": null,
                    "error": { "code": 400, "message": "invalid request: invalid UTF-8" }
                }),
            )?;
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let (response, context) = match serde_json::from_str::<Request>(line) {
            Ok(request) => {
                let context = format!("{} id={}", request.method, request.id);
                (dispatch(&state, request, &stop), Some(context))
            }
            Err(error) => {
                tracing::debug!(
                    code = 400,
                    message = "invalid request",
                    reason = ?error.classify(),
                    line = error.line(),
                    column = error.column()
                );
                (
                    json!({
                        "id": null,
                        "error": { "code": 400, "message": format!("invalid request: {error}") }
                    }),
                    None,
                )
            }
        };
        // The socket is already shut down during a stop request; writing would
        // only report a broken pipe.
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Err(error) = write_response(&mut stream, &response) {
            return Err(match context {
                Some(context) => std::io::Error::new(error.kind(), format!("{context}: {error}")),
                None => error,
            });
        }
    }
    Ok(())
}

/// Runs the node call for a batch save without the store mutex, then commits
/// the result. The store lock is only held for validation and the local
/// transaction, so a slow node does not block reads or subscriptions.
fn save_batch_rpc(
    state: &Arc<Mutex<State>>,
    request: BatchSaveRequest,
) -> RpcResult<crate::write::BatchSaveReceipt> {
    let start = {
        let state = state.lock().expect("state lock");
        state.save_batch_start(&request)?
    };
    match start {
        crate::store::BatchSaveStart::Cached(receipt) => Ok(receipt),
        crate::store::BatchSaveStart::Ready { node: None, .. } => {
            let mut state = state.lock().expect("state lock");
            state.save_batch(request)
        }
        crate::store::BatchSaveStart::Ready {
            key,
            fingerprint,
            node: Some(node),
            gate,
        } => {
            let _gate = gate.as_ref().map(|gate| gate.lock().expect("node gate"));
            let saved = {
                let mut node = node.lock().expect("node lock");
                node.save_edits(&key, &request.operations)?
            };
            let mut state = state.lock().expect("state lock");
            state.commit_node_batch(key, fingerprint, request, saved)
        }
    }
}

/// Serializes a node write with other node writes and the node subscription
/// pump's apply transactions. The gate is acquired without holding the store
/// mutex, matching the save-batch path.
fn with_node_gate<T>(
    state: &Arc<Mutex<State>>,
    operation: impl FnOnce(&mut State) -> RpcResult<T>,
) -> RpcResult<T> {
    let gate = state.lock().expect("state lock").node_gate();
    let _gate = gate.lock().expect("node gate");
    let mut state = state.lock().expect("state lock");
    operation(&mut state)
}

/// Runs a node subscription pump until it resets, disconnects, or fails.
/// `next()` waits without the store mutex; the mutex is taken only around the
/// short apply transaction.
fn run_node_pump(
    state: &Arc<Mutex<State>>,
    scope: &SubscriptionScope,
    mut pump: Box<dyn crate::backend::NodeSubscriptionPump>,
) -> RpcResult<()> {
    let apply = |upserts: Vec<crate::model::Content>, removes: Vec<String>| -> RpcResult<()> {
        // Serialize with node saves through their local commit, so this node
        // echo is recognised as already saved instead of becoming a second
        // server sequence. The gate is acquired without the store mutex.
        let gate = state.lock().expect("state lock").node_gate();
        let _gate = gate.lock().expect("node gate");
        let mut state = state.lock().expect("state lock");
        state.apply_node_changes(upserts, removes)
    };
    let apply_snapshot = |upserts: Vec<crate::model::Content>| -> RpcResult<()> {
        let gate = state.lock().expect("state lock").node_gate();
        let _gate = gate.lock().expect("node gate");
        let mut state = state.lock().expect("state lock");
        state.apply_node_snapshot(scope, upserts)
    };
    let result = (|| -> RpcResult<()> {
        loop {
            match pump.next()? {
                crate::backend::NodeSubscriptionEvent::SnapshotChunk
                | crate::backend::NodeSubscriptionEvent::Idle => {}
                crate::backend::NodeSubscriptionEvent::SnapshotEnd(items) => {
                    apply_snapshot(items)?;
                }
                crate::backend::NodeSubscriptionEvent::Changes { upserts, removes } => {
                    apply(upserts, removes)?;
                }
                crate::backend::NodeSubscriptionEvent::ResetRequired => {
                    tracing::info!(
                        kind = ?scope.kind,
                        "node subscription reset required; stopping pump"
                    );
                    return Ok(());
                }
            }
        }
    })();
    let state = state.lock().expect("state lock");
    state.hub().invalidate_scope(scope);
    result
}

/// Starts one node subscription pump per scope. The pump never holds the store
/// mutex while it waits on the node; it only takes it briefly to apply changes.
fn ensure_node_subscription(state: &Arc<Mutex<State>>, dir: PathBuf, scope: SubscriptionScope) {
    let start = {
        let state = state.lock().expect("state lock");
        state.hub().start_node_pump(&scope)
    };
    if !start {
        return;
    }
    let state = Arc::clone(state);
    thread::spawn(move || {
        let pump = match crate::backend::open_node_subscription(&dir, scope.kind.clone()) {
            Ok(pump) => pump,
            Err(error) => {
                eprintln!("wiki-server: node subscription could not start: {error:?}");
                let state = state.lock().expect("state lock");
                state.hub().invalidate_scope(&scope);
                return;
            }
        };
        if let Err(error) = run_node_pump(&state, &scope, pump) {
            eprintln!("wiki-server: node subscription stopped: {error:?}");
        }
    });
}

pub(super) fn dispatch(state: &Arc<Mutex<State>>, request: Request, stop: &AtomicBool) -> Value {
    let request_id = request.id;
    let result = dispatch_result(state, &request, stop);
    match result {
        Ok(result) => json!({ "id": request_id, "result": result }),
        Err(error) => error.to_json(request_id),
    }
}

/// Keeps an untrusted or long RPC diagnostic on one bounded log line.
fn short_log_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, character) in text.chars().enumerate() {
        if index == max_chars {
            out.push('…');
            break;
        }
        out.push(match character {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        });
    }
    out
}

/// Records a returned RPC error once. Only the method, id, code, a bounded
/// message and the structured `type`/`node_status` are logged; request params
/// and the full error `data` stay out of the log.
fn log_rpc_error(method: &str, id: u64, error: &RpcError) {
    let data_type = error
        .data
        .as_ref()
        .and_then(|data| data.get("type"))
        .and_then(Value::as_str);
    let node_status = error
        .data
        .as_ref()
        .and_then(|data| data.get("node_status"))
        .and_then(Value::as_u64);
    let method = short_log_text(method, 128);
    let message = short_log_text(&error.message, 200);
    match error.code {
        400 | 404 => tracing::debug!(
            method = %method,
            id,
            code = error.code,
            message = %message,
            "type" = ?data_type,
            node_status = ?node_status
        ),
        500..=599 => tracing::error!(
            method = %method,
            id,
            code = error.code,
            message = %message,
            "type" = ?data_type,
            node_status = ?node_status
        ),
        _ => tracing::warn!(
            method = %method,
            id,
            code = error.code,
            message = %message,
            "type" = ?data_type,
            node_status = ?node_status
        ),
    }
}

/// Local Interpreter RPCs are a bridge to the node App API. The node
/// connection directory is read under a short store lock and the node call
/// itself runs without the store mutex so a long `interpreter-call` or
/// `interpreter-watch` never blocks other local RPCs or `interpreter-cancel`.
fn interpreter_node_dir(state: &Arc<Mutex<State>>) -> RpcResult<PathBuf> {
    let dir = state.lock().expect("state lock").node_dir();
    dir.ok_or_else(|| RpcError::unsupported("Interpreter RPC requires a node-backed wiki-server"))
}

pub(super) fn dispatch_result(
    state: &Arc<Mutex<State>>,
    request: &Request,
    stop: &AtomicBool,
) -> RpcResult<Value> {
    let result = dispatch_result_inner(state, request, stop);
    if let Err(error) = &result {
        log_rpc_error(&request.method, request.id, error);
    }
    result
}

fn dispatch_result_inner(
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
            let mut state = state.lock().expect("state lock");
            Ok(json!({ "items": state.search(&query)? }))
        }
        "save" => {
            if let Some(request_id) = optional_str(params, "request_id")? {
                let request = BatchSaveRequest::single(
                    request_id,
                    required_str(params, "id")?,
                    required_str(params, "edit_token")?,
                    required_str(params, "body")?,
                );
                return Ok(serde_json::to_value(save_batch_rpc(state, request)?)
                    .expect("save receipt serializes"));
            }
            let id = required_str(params, "id")?;
            let rev = required_u64(params, "rev")?;
            let body = required_str(params, "body")?;
            let auto_convert = optional_bool(params, "auto_convert")?.unwrap_or(false);
            with_node_gate(state, |state| {
                if auto_convert {
                    Ok(
                        serde_json::to_value(state.save_with_conversion(&id, rev, body)?)
                            .expect("save report serializes"),
                    )
                } else {
                    Ok(serde_json::to_value(state.save(&id, rev, body)?)
                        .expect("content serializes"))
                }
            })
        }
        "save_batch" => {
            let request_id = required_str(params, "request_id")?;
            let items = params
                .get("operations")
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::bad_request("missing array parameter \"operations\""))?;
            let mut operations = Vec::with_capacity(items.len());
            for item in items {
                operations.push(SaveOperation {
                    id: required_str(item, "id")?,
                    edit_token: required_str(item, "edit_token")?,
                    body: required_str(item, "body")?,
                });
            }
            Ok(serde_json::to_value(save_batch_rpc(
                state,
                BatchSaveRequest {
                    request_id,
                    operations,
                },
            )?)
            .expect("save receipt serializes"))
        }
        "status" => {
            let state = state.lock().expect("state lock");
            Ok(state.status())
        }
        "settings_get" => {
            let gate = state.lock().expect("state lock").node_gate();
            let _gate = gate.lock().expect("node gate");
            let node = {
                let state = state.lock().expect("state lock");
                state.node_handle()
            };
            let loaded = match node {
                Some(node) => Some(node.lock().expect("node lock").load_settings()?),
                None => None,
            };
            let mut state = state.lock().expect("state lock");
            let resolved = match loaded {
                Some(loaded) => state.install_node_settings(loaded),
                None => state.resolved_settings()?,
            };
            Ok(json!({ "settings": settings_wire(&resolved) }))
        }
        "settings_update" => {
            let changes = settings_changes(params)?;
            with_node_gate(state, |state| {
                let (content, resolved) = state.update_settings(&changes)?;
                Ok(json!({
                    "content": serde_json::to_value(content).expect("content serializes"),
                    "settings": settings_wire(&resolved),
                }))
            })
        }
        "provider_list" => Ok(provider::list()),
        "provider_call" => {
            let name = required_str(params, "name")?;
            // `name` routes the RPC and `args` is a legacy transport field from
            // the old `provider_call` shape. The Provider itself only sees its
            // manifest input, so strict validation still rejects every other
            // unknown key.
            let mut input = params.as_object().cloned().unwrap_or_default();
            input.remove("name");
            input.remove("args");
            let input = Value::Object(input);
            let state = state.lock().expect("state lock");
            provider::call(&state, &name, &input)
        }
        "interpreter-list" | "interpreter_list" => {
            let dir = interpreter_node_dir(state)?;
            crate::backend::interpreter_list(&dir)
        }
        "interpreter-describe" | "interpreter_describe" => {
            let dir = interpreter_node_dir(state)?;
            crate::backend::interpreter_describe(&dir, params)
        }
        "interpreter-watch" | "interpreter_watch" => {
            let dir = interpreter_node_dir(state)?;
            crate::backend::interpreter_watch(&dir, params)
        }
        "interpreter-call" | "interpreter_call" => {
            let dir = interpreter_node_dir(state)?;
            crate::backend::interpreter_call(&dir, params)
        }
        "interpreter-cancel" | "interpreter_cancel" => {
            let dir = interpreter_node_dir(state)?;
            crate::backend::interpreter_cancel(&dir, params)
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
            let attributes = if params.get("attributes").is_some() {
                Some(optional_attributes(params, "attributes")?)
            } else {
                None
            };
            with_node_gate(state, |state| {
                let updated = match attributes {
                    Some(attributes) => state.update_meta_with_attributes(
                        &id,
                        rev,
                        title,
                        tags,
                        aliases,
                        Some(attributes),
                    )?,
                    None => state.update_meta(&id, rev, title, tags, aliases)?,
                };
                Ok(serde_json::to_value(updated).expect("content serializes"))
            })
        }
        "create_page" => {
            let title = required_str(params, "title")?;
            let body = required_str(params, "body")?;
            let tags = optional_str_array(params, "tags")?;
            let aliases = optional_str_array(params, "aliases")?;
            let kinds = optional_str_array(params, "kinds")?;
            let attributes = optional_attributes(params, "attributes")?;
            with_node_gate(state, |state| {
                Ok(serde_json::to_value(
                    state.create_page_with(&title, body, tags, aliases, kinds, attributes)?,
                )
                .expect("content serializes"))
            })
        }
        "create_snippet" => {
            let title = required_str(params, "title")?;
            let body = required_str(params, "body")?;
            let format = optional_str(params, "format")?;
            let language = optional_str(params, "language")?;
            let kinds = optional_str_array(params, "kinds")?;
            with_node_gate(state, |state| {
                Ok(serde_json::to_value(
                    state.create_snippet(&title, body, format, language, kinds)?,
                )
                .expect("content serializes"))
            })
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
            with_node_gate(state, |state| {
                let report = state.convert_fence(&page_id, selection, title)?;
                Ok(serde_json::to_value(report).expect("convert report serializes"))
            })
        }
        "delete" => {
            let id = required_str(params, "id")?;
            let rev = optional_u64(params, "rev")?;
            with_node_gate(state, |state| {
                let content = state.delete_with_rev(&id, rev)?;
                Ok(json!({ "deleted": true, "id": id, "content": content }))
            })
        }
        "attachment_put" => {
            let name = required_str(params, "name")?;
            let media_type = required_str(params, "media_type")?;
            let data = required_str(params, "data")?;
            // Client-supplied dimensions are accepted for compatibility but
            // ignored: metadata is derived from the actual bytes.
            let _width = optional_u64(params, "width")?;
            let _height = optional_u64(params, "height")?;
            let bytes = BASE64
                .decode(data.as_bytes())
                .map_err(|error| RpcError::bad_request(format!("invalid base64 data: {error}")))?;
            // Hash, validation and CAS I/O happen outside the store lock so a
            // 10 MiB attachment does not block watch/list/save.
            let prepared = crate::store::prepare_attachment(&name, &media_type, &bytes)?;
            let node = {
                let state = state.lock().expect("state lock");
                state.ensure_writable("attachment_put")?;
                state.node_handle()
            }
            .ok_or_else(|| RpcError::internal("attachment_put requires a node connection"))?;
            let gate = {
                let state = state.lock().expect("state lock");
                state.node_gate()
            };
            let _gate = gate.lock().expect("node gate");
            let id = {
                let state = state.lock().expect("state lock");
                state.fresh_id()
            };
            let content = node
                .lock()
                .expect("node lock")
                .attachment_put(&id, &prepared, &bytes)?;
            let mut state = state.lock().expect("state lock");
            let content = state.remember_node_content(content)?;
            Ok(serde_json::to_value(content).expect("content serializes"))
        }
        "attachment_get" => {
            let id = required_str(params, "id")?;
            let source = {
                let state = state.lock().expect("state lock");
                state.attachment_source(&id)?
            };
            // CAS/node read, hash/binding verification and base64 run without
            // the store lock.
            let (content, bytes) = match source {
                crate::store::AttachmentSource::Node { node, content } => {
                    let bytes = node.lock().expect("node lock").attachment_get(&id)?;
                    crate::store::verify_attachment_bytes(&content, &bytes)?;
                    (content, bytes)
                }
                crate::store::AttachmentSource::NodeMissing { node } => {
                    let (content, bytes) = crate::store::node_attachment(&node, &id)?;
                    crate::store::verify_attachment_bytes(&content, &bytes)?;
                    (content, bytes)
                }
                #[cfg(test)]
                crate::store::AttachmentSource::Local { .. } => {
                    return Err(RpcError::internal(
                        "attachment_get requires a node connection",
                    ));
                }
            };
            let attr = |key: &str| {
                content
                    .attributes
                    .iter()
                    .find(|attribute| attribute.namespace == "attachment" && attribute.key == key)
                    .map(|attribute| attribute.value.clone())
            };
            Ok(json!({
                "id": id,
                "hash": attr("hash"),
                "name": attr("name"),
                "media_type": attr("media_type"),
                "size": bytes.len(),
                "data": BASE64.encode(&bytes),
            }))
        }
        "attachment_gc" => {
            let source = {
                let state = state.lock().expect("state lock");
                state.attachment_gc_source()?
            };
            match source {
                crate::store::AttachmentGcSource::Node { node, referenced } => {
                    let gate = state.lock().expect("state lock").node_gate();
                    let _gate = gate.lock().expect("node gate");
                    node.lock().expect("node lock").attachment_gc(&referenced)
                }
                #[cfg(test)]
                crate::store::AttachmentGcSource::Local { .. } => Err(RpcError::internal(
                    "attachment_gc requires a node connection",
                )),
            }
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
            // Snapshot under the lock, then read Content and CAS originals
            // without blocking watch/list/save.
            let (contents, cas) = {
                let state = state.lock().expect("state lock");
                state.export_inputs()
            };
            crate::export::export(&contents, raw, dir.as_deref().map(Path::new), &cas)
        }
        "subscribe" => {
            let scope = SubscriptionScope::from_params(params).map_err(RpcError::bad_request)?;
            let snapshot = optional_bool(params, "snapshot")?.unwrap_or(true);
            let (reply, node) = {
                let state = state.lock().expect("state lock");
                let reply = state.subscribe(scope.clone(), snapshot);
                let node = state.node_dir();
                (reply, node)
            };
            if let Some(dir) = node {
                ensure_node_subscription(state, dir, scope);
            }
            Ok(serde_json::json!({
                "subscription": reply.subscription,
                "cursor": reply.cursor,
                "snapshot_required": reply.snapshot_required,
                "sequence": reply.sequence,
            }))
        }
        "resume" => {
            let subscription = required_str(params, "subscription")?;
            let cursor = required_str(params, "cursor")?;
            let timeout_ms = optional_u64(params, "timeout_ms")?.unwrap_or(20_000);
            let requested_scope = if params.get("condition").is_some() {
                Some(SubscriptionScope::from_params(params).map_err(RpcError::bad_request)?)
            } else {
                None
            };
            let hub = {
                let state = state.lock().expect("state lock");
                state.hub()
            };
            Ok(hub.resume(
                &subscription,
                &cursor,
                timeout_ms.clamp(0, 30_000),
                requested_scope,
            ))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_line_reader_rejects_oversized_lines_without_buffering_them() {
        let mut out = Vec::new();
        let mut cursor = std::io::Cursor::new(b"{\"id\":1}\nnext\n".to_vec());
        assert!(matches!(
            read_bounded_line(&mut cursor, 64, &mut out).unwrap(),
            BoundedLine::Line
        ));
        assert_eq!(out, b"{\"id\":1}\n");

        let mut oversized = std::io::Cursor::new(vec![b'x'; 65]);
        assert!(matches!(
            read_bounded_line(&mut oversized, 64, &mut out).unwrap(),
            BoundedLine::TooLong
        ));
        assert!(out.len() <= 64);

        let mut eof = std::io::Cursor::new(Vec::new());
        assert!(matches!(
            read_bounded_line(&mut eof, 64, &mut out).unwrap(),
            BoundedLine::Eof
        ));
    }

    #[test]
    fn oversized_request_gets_413_over_the_socket() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = thread::spawn(move || handle_client(server, state, stop));
        let payload = vec![b'x'; MAX_REQUEST_LINE + 1];
        let _ = client.write_all(&payload);
        let _ = client.shutdown(Shutdown::Write);
        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).unwrap();
        handle.join().unwrap().unwrap();
        let value: Value = serde_json::from_str(response.trim()).unwrap();
        assert_eq!(value["error"]["code"], 413);
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("16 MiB")
        );
    }

    #[test]
    fn single_and_batch_save_share_one_receipt_contract() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let stop = AtomicBool::new(false);
        let (first_id, second_id, first_token, second_token) = {
            let state = state.lock().unwrap();
            let ids: Vec<String> = state
                .list()
                .into_iter()
                .filter(|summary| summary.content_type == "page")
                .take(2)
                .map(|summary| summary.id)
                .collect();
            let first = state.open(&ids[0]).unwrap();
            let second = state.open(&ids[1]).unwrap();
            (
                ids[0].clone(),
                ids[1].clone(),
                first.edit_token,
                second.edit_token,
            )
        };
        let request_id = "77".repeat(32);
        let single = dispatch(
            &state,
            Request {
                id: 1,
                method: "save".to_owned(),
                params: json!({
                    "request_id": request_id,
                    "id": first_id,
                    "edit_token": first_token,
                    "body": "single\n",
                }),
            },
            &stop,
        );
        assert_eq!(single["result"]["operations"][0]["status"], "saved");
        let first_sequence = single["result"]["sequence"].as_u64().unwrap();
        let replay = dispatch(
            &state,
            Request {
                id: 2,
                method: "save".to_owned(),
                params: json!({
                    "request_id": request_id,
                    "id": first_id,
                    "edit_token": first_token,
                    "body": "single\n",
                }),
            },
            &stop,
        );
        assert_eq!(replay["result"], single["result"]);

        let batch_request_id = "78".repeat(32);
        let first_token_after_single = state.lock().unwrap().open(&first_id).unwrap().edit_token;
        let batch = dispatch(
            &state,
            Request {
                id: 3,
                method: "save_batch".to_owned(),
                params: json!({
                    "request_id": batch_request_id,
                    "operations": [
                        {"id": first_id, "edit_token": first_token_after_single, "body": "batch one\n"},
                        {"id": second_id, "edit_token": second_token, "body": "batch two\n"},
                    ],
                }),
            },
            &stop,
        );
        assert_eq!(batch["result"]["operations"].as_array().unwrap().len(), 2);
        assert!(
            batch["result"]["sequence"].as_u64().unwrap() > first_sequence,
            "a batch is one new change position"
        );
        let legacy = dispatch(
            &state,
            Request {
                id: 4,
                method: "save".to_owned(),
                params: json!({
                    "id": first_id,
                    "rev": state.lock().unwrap().open(&first_id).unwrap().rev,
                    "body": "legacy\n",
                }),
            },
            &stop,
        );
        assert_eq!(legacy["result"]["body"], "legacy\n");
    }

    #[test]
    fn update_meta_round_trips_attributes_and_checks_revision() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 1);
        let (id, _, rev) = pages[0].clone();
        let updated = rpc(
            &state,
            "update_meta",
            json!({
                "id": id,
                "rev": rev,
                "attributes": [
                    {"namespace": "user", "key": "status", "value": "進行中"},
                    {"namespace": "user", "key": "due", "value": {"date": "2026-12-31"}}
                ]
            }),
        );
        assert!(
            updated.get("error").is_none(),
            "update_meta failed: {updated}"
        );
        let attributes = updated["result"]["attributes"].as_array().unwrap();
        assert_eq!(attributes.len(), 2);
        assert_eq!(attributes[0]["namespace"], "user");
        assert_eq!(attributes[0]["key"], "status");
        assert_eq!(attributes[0]["value"], "進行中");
        assert_eq!(attributes[1]["value"]["date"], "2026-12-31");
        let updated_rev = updated["result"]["rev"].as_u64().unwrap();
        assert_eq!(updated_rev, rev + 1);

        let conflict = rpc(
            &state,
            "update_meta",
            json!({"id": id, "rev": rev, "attributes": []}),
        );
        assert_eq!(conflict["error"]["code"], 409);
        assert_eq!(
            conflict["error"]["data"]["fields"][0]["field"]["type"],
            "attributes"
        );

        let cleared = rpc(
            &state,
            "update_meta",
            json!({"id": id, "rev": updated_rev, "attributes": []}),
        );
        assert!(cleared.get("error").is_none(), "clear failed: {cleared}");
        assert!(
            state
                .lock()
                .unwrap()
                .open(&id)
                .unwrap()
                .attributes
                .is_empty()
        );
    }

    fn rpc(state: &Arc<Mutex<State>>, method: &str, params: Value) -> Value {
        let stop = AtomicBool::new(false);
        dispatch(
            state,
            Request {
                id: 1,
                method: method.to_owned(),
                params,
            },
            &stop,
        )
    }

    fn subscribe(state: &Arc<Mutex<State>>, kind: &str, snapshot: bool) -> (String, String, u64) {
        let reply = rpc(
            state,
            "subscribe",
            json!({"condition": {"kind": kind}, "snapshot": snapshot}),
        );
        let result = &reply["result"];
        assert!(result.is_object(), "subscribe failed: {reply}");
        (
            result["subscription"].as_str().unwrap().to_owned(),
            result["cursor"].as_str().unwrap().to_owned(),
            result["sequence"].as_u64().unwrap(),
        )
    }

    fn resume_with(
        state: &Arc<Mutex<State>>,
        subscription: &str,
        cursor: &str,
        timeout_ms: u64,
        condition: Option<Value>,
    ) -> Value {
        let mut params = json!({
            "subscription": subscription,
            "cursor": cursor,
            "timeout_ms": timeout_ms,
        });
        if let Some(condition) = condition {
            params["condition"] = condition;
        }
        let reply = rpc(state, "resume", params);
        assert!(reply.get("error").is_none(), "resume failed: {reply}");
        reply["result"].clone()
    }

    fn page_ids(state: &Arc<Mutex<State>>, count: usize) -> Vec<(String, String, u64)> {
        let state = state.lock().unwrap();
        state
            .list()
            .into_iter()
            .filter(|summary| summary.content_type == "page")
            .take(count)
            .map(|summary| {
                let page = state.open(&summary.id).unwrap();
                (summary.id, page.edit_token, page.rev)
            })
            .collect()
    }

    #[test]
    fn snapshot_streams_consistently_then_changes_continue_from_its_base() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 1);
        let target = pages[0].0.clone();
        let token = pages[0].1.clone();
        let old_body = {
            let state = state.lock().unwrap();
            state.open(&target).unwrap().body.clone()
        };
        let (subscription, initial_cursor, base_sequence) = subscribe(&state, "wiki", true);
        let request_id = "a1".repeat(32);
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": request_id,
                "operations": [{"id": target, "edit_token": token, "body": "after base\n"}],
            }),
        );
        let save_sequence = saved["result"]["sequence"].as_u64().unwrap();
        assert!(save_sequence > base_sequence);

        let mut cursor = initial_cursor;
        let mut saw_begin = false;
        let mut saw_end = false;
        let mut snapshot_body = None;
        let mut snapshot_ids = Vec::new();
        while !saw_end {
            let event = resume_with(&state, &subscription, &cursor, 0, None);
            match event["type"].as_str().unwrap() {
                "snapshot_begin" => {
                    assert!(!saw_begin);
                    saw_begin = true;
                    assert_eq!(event["sequence"], base_sequence);
                    cursor = event["cursor"].as_str().unwrap().to_owned();
                }
                "snapshot_chunk" => {
                    assert!(saw_begin, "chunks only follow snapshot_begin");
                    assert!(!event["items"].as_array().unwrap().is_empty());
                    for item in event["items"].as_array().unwrap() {
                        let id = item["id"].as_str().unwrap().to_owned();
                        if id == target {
                            snapshot_body = item["body"].as_str().map(str::to_owned);
                        }
                        snapshot_ids.push(id);
                    }
                    cursor = event["cursor"].as_str().unwrap().to_owned();
                }
                "snapshot_end" => {
                    assert!(saw_begin);
                    saw_end = true;
                    assert_eq!(event["sequence"], base_sequence);
                    cursor = event["cursor"].as_str().unwrap().to_owned();
                }
                "changes" => panic!("changes must not cut into a snapshot stream"),
                other => panic!("unexpected snapshot event: {other}"),
            }
        }
        assert_eq!(snapshot_body.as_deref(), Some(old_body.as_str()));
        let unique: std::collections::BTreeSet<&String> = snapshot_ids.iter().collect();
        assert_eq!(
            unique.len(),
            snapshot_ids.len(),
            "no duplicate snapshot chunks"
        );

        let changes = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(changes["type"], "changes");
        assert_eq!(changes["sequence"], save_sequence);
        let changed = changes["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["id"] == target)
            .expect("the post-snapshot change");
        assert_eq!(changed["content"]["body"], "after base\n");
        cursor = changes["cursor"].as_str().unwrap().to_owned();
        let heartbeat = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(heartbeat["type"], "heartbeat");
    }

    #[test]
    fn a_batch_save_is_one_sequence_and_one_change_batch() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 2);
        let (first, first_token, _) = pages[0].clone();
        let (second, second_token, _) = pages[1].clone();
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        let request_id = "b2".repeat(32);
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": request_id,
                "operations": [
                    {"id": first, "edit_token": first_token, "body": "batch first\n"},
                    {"id": second, "edit_token": second_token, "body": "batch second\n"},
                ],
            }),
        );
        let result = &saved["result"];
        let sequence = result["sequence"].as_u64().unwrap();
        assert_eq!(result["operations"].as_array().unwrap().len(), 2);
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        assert_eq!(event["sequence"], sequence);
        let changes = event["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 2);
        let ids: std::collections::BTreeSet<&str> = changes
            .iter()
            .map(|change| change["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [first.as_str(), second.as_str()].into_iter().collect());
        assert!(changes.iter().all(|change| change["deleted"] == false));
        assert!(
            changes
                .iter()
                .all(|change| change["summary"]["id"] == change["id"])
        );
        let next_cursor = event["cursor"].as_str().unwrap();
        let heartbeat = resume_with(&state, &subscription, next_cursor, 0, None);
        assert_eq!(heartbeat["type"], "heartbeat");
    }

    #[test]
    fn old_save_title_update_and_delete_all_emit_changes() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 3);
        let (subscription, mut cursor, _) = subscribe(&state, "wiki", false);

        let (save_id, _, save_rev) = pages[0].clone();
        let legacy = rpc(
            &state,
            "save",
            json!({"id": save_id, "rev": save_rev, "body": "legacy body\n"}),
        );
        assert_eq!(legacy["result"]["body"], "legacy body\n");
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        let change = event["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["id"] == save_id)
            .unwrap();
        assert_eq!(change["content"]["body"], "legacy body\n");
        cursor = event["cursor"].as_str().unwrap().to_owned();

        let (title_id, _, title_rev) = pages[1].clone();
        let updated = rpc(
            &state,
            "update_meta",
            json!({"id": title_id, "rev": title_rev, "title": "購読タイトル"}),
        );
        assert_eq!(updated["result"]["title"], "購読タイトル");
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        let change = event["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["id"] == title_id)
            .unwrap();
        assert_eq!(change["content"]["title"], "購読タイトル");
        cursor = event["cursor"].as_str().unwrap().to_owned();

        let (delete_id, _, delete_rev) = pages[2].clone();
        let deleted = rpc(
            &state,
            "delete",
            json!({"id": delete_id, "rev": delete_rev}),
        );
        assert_eq!(deleted["result"]["deleted"], true);
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        let change = event["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["id"] == delete_id)
            .unwrap();
        assert_eq!(change["deleted"], true);
        assert!(change.get("content").is_none());
        assert!(!change["kinds"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_summary_only_in_scope_update_is_delivered_without_an_in_scope_change() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let (wiki_id, wiki_token) = {
            let mut state = state.lock().unwrap();
            let page = state
                .create_page("Wiki Only", String::new(), vec![], vec![])
                .unwrap();
            (page.id, page.edit_token)
        };
        let ledger_id = {
            let mut state = state.lock().unwrap();
            state
                .create_snippet(
                    "Ledger Target",
                    "x\n".to_owned(),
                    None,
                    None,
                    vec!["ledger".to_owned()],
                )
                .unwrap()
                .id
        };
        let (subscription, cursor, _) = subscribe(&state, "ledger", false);
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "e5".repeat(32),
                "operations": [{
                    "id": wiki_id,
                    "edit_token": wiki_token,
                    "body": format!("[[id:{ledger_id}]]\n"),
                }],
            }),
        );
        let sequence = saved["result"]["sequence"].as_u64().unwrap();

        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes", "summary update: {event}");
        assert_eq!(event["sequence"], sequence);
        assert!(
            event["changes"].as_array().unwrap().is_empty(),
            "the changed page is outside the ledger scope"
        );
        let summary = event["summaries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|summary| summary["id"] == ledger_id)
            .expect("the ledger page's backlink count changed");
        assert_eq!(summary["backlinks_count"], 1);
    }

    #[test]
    fn stale_scoped_and_restarted_cursors_require_a_reset() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 1);
        let (id, _, mut rev) = pages[0].clone();
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);

        let changed_scope = resume_with(
            &state,
            &subscription,
            &cursor,
            0,
            Some(json!({"kind": "snippet"})),
        );
        assert_eq!(changed_scope["type"], "reset_required");
        let tampered = resume_with(&state, &subscription, "not-a-cursor", 0, None);
        assert_eq!(tampered["type"], "reset_required");

        let (other_sub, other_cursor, _) = subscribe(&state, "snippet", false);
        let crossed = resume_with(&state, &subscription, &other_cursor, 0, None);
        assert_eq!(crossed["type"], "reset_required");
        let _ = other_sub;
        let future = resume_with(
            &state,
            &subscription,
            &format!(
                "{}.{}.{}",
                cursor.split('.').next().unwrap(),
                cursor.split('.').nth(1).unwrap(),
                999_999
            ),
            0,
            None,
        );
        assert_eq!(future["type"], "reset_required");

        for index in 0..=512 {
            let updated = rpc(
                &state,
                "update_meta",
                json!({"id": id, "rev": rev, "title": format!("連番 {index}")}),
            );
            rev = updated["result"]["rev"].as_u64().unwrap();
        }
        // The cursor still points at the pre-loop point, now pushed out of
        // the bounded change log.
        let stale = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(stale["type"], "reset_required");

        let first = Arc::new(Mutex::new(State::fixture_state()));
        let (first_sub, first_cursor, _) = subscribe(&first, "wiki", false);
        let second = Arc::new(Mutex::new(State::fixture_state()));
        let restarted = resume_with(&second, &first_sub, &first_cursor, 0, None);
        assert_eq!(restarted["type"], "reset_required");
    }

    #[test]
    fn a_waiting_resume_does_not_hold_the_store_mutex_or_block_saves_and_reads() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 1);
        let (id, token, _) = pages[0].clone();
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let state_for_resume = Arc::clone(&state);
        let subscription_for_resume = subscription.clone();
        let cursor_for_resume = cursor.clone();
        let waiter = thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let event = dispatch(
                &state_for_resume,
                Request {
                    id: 7,
                    method: "resume".to_owned(),
                    params: json!({
                        "subscription": subscription_for_resume,
                        "cursor": cursor_for_resume,
                        "timeout_ms": 2000,
                    }),
                },
                &stop,
            );
            event_tx.send(event["result"]["type"].clone()).unwrap();
        });
        let ready = std::time::Instant::now();
        loop {
            if state.try_lock().is_ok() {
                break;
            }
            assert!(ready.elapsed() < std::time::Duration::from_secs(2));
            thread::yield_now();
        }
        let save = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "c3".repeat(32),
                "operations": [{"id": id, "edit_token": token, "body": "while waiting\n"}],
            }),
        );
        assert!(save.get("error").is_none(), "save blocked: {save}");
        let listing = rpc(&state, "list", json!({}));
        assert!(listing["result"]["items"].is_array());
        let event_type = event_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("resume wakes on the save");
        assert_eq!(event_type, "changes");
        waiter.join().unwrap();
    }

    struct ScriptedPump {
        ready: std::sync::mpsc::Sender<()>,
        events: std::sync::mpsc::Receiver<RpcResult<crate::backend::NodeSubscriptionEvent>>,
    }

    impl crate::backend::NodeSubscriptionPump for ScriptedPump {
        fn next(&mut self) -> RpcResult<crate::backend::NodeSubscriptionEvent> {
            let _ = self.ready.send(());
            self.events.recv().expect("scripted node event")
        }
    }

    fn scripted_pump() -> (
        Box<ScriptedPump>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<RpcResult<crate::backend::NodeSubscriptionEvent>>,
    ) {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        (
            Box::new(ScriptedPump {
                ready: ready_tx,
                events: event_rx,
            }),
            ready_rx,
            event_tx,
        )
    }

    #[test]
    fn a_node_pump_wait_never_holds_the_store_and_maps_changes_and_reset() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 2);
        let (save_id, save_token, _) = pages[0].clone();
        let (remote_id, _, _) = pages[1].clone();
        let remote = {
            let state = state.lock().unwrap();
            let mut content = state.open(&remote_id).unwrap();
            content.body = "from node\n".to_owned();
            content.edit_token = "node-token".to_owned();
            content.body_update_id = Some("node-body-update".to_owned());
            content
        };
        let scope = SubscriptionScope {
            kind: Some("wiki".to_owned()),
        };
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        {
            let state = state.lock().unwrap();
            assert!(state.hub().start_node_pump(&scope));
        }
        let (pump, ready, events) = scripted_pump();
        let state_for_pump = Arc::clone(&state);
        let scope_for_pump = scope.clone();
        let pump_thread =
            thread::spawn(move || run_node_pump(&state_for_pump, &scope_for_pump, pump as Box<_>));
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        // The pump is blocked in node next(); the store is free.
        assert!(state.try_lock().is_ok());

        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "d4".repeat(32),
                "operations": [{"id": save_id, "edit_token": save_token, "body": "local while pump waits\n"}],
            }),
        );
        let save_sequence = saved["result"]["sequence"].as_u64().unwrap();
        let local_change = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(local_change["type"], "changes");
        assert_eq!(local_change["sequence"], save_sequence);
        let cursor = local_change["cursor"].as_str().unwrap().to_owned();

        events
            .send(Ok(crate::backend::NodeSubscriptionEvent::Changes {
                upserts: vec![remote],
                removes: Vec::new(),
            }))
            .unwrap();
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let applied = state.lock().unwrap().open(&remote_id).unwrap();
        assert_eq!(applied.body, "from node\n");
        assert_eq!(applied.edit_token, "node-token");
        let remote_change = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(remote_change["type"], "changes");
        assert!(
            remote_change["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|change| change["id"] == remote_id
                    && change["content"]["body"] == "from node\n")
        );
        assert!(remote_change["sequence"].as_u64().unwrap() > save_sequence);

        events
            .send(Ok(crate::backend::NodeSubscriptionEvent::ResetRequired))
            .unwrap();
        pump_thread.join().unwrap().unwrap();
        let reset = resume_with(
            &state,
            &subscription,
            remote_change["cursor"].as_str().unwrap(),
            0,
            None,
        );
        assert_eq!(reset["type"], "reset_required");
        // Even a subscription issued after the reset cannot reuse a cursor
        // from before the grant/node generation changed.
        let (fresh_subscription, _, _) = subscribe(&state, "wiki", false);
        let old_generation = resume_with(
            &state,
            &fresh_subscription,
            remote_change["cursor"].as_str().unwrap(),
            0,
            None,
        );
        assert_eq!(old_generation["type"], "reset_required");
    }

    #[test]
    fn a_node_disconnect_resets_subscriptions() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let scope = SubscriptionScope {
            kind: Some("wiki".to_owned()),
        };
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        {
            let state = state.lock().unwrap();
            assert!(state.hub().start_node_pump(&scope));
        }
        let (pump, ready, events) = scripted_pump();
        let state_for_pump = Arc::clone(&state);
        let scope_for_pump = scope.clone();
        let pump_thread =
            thread::spawn(move || run_node_pump(&state_for_pump, &scope_for_pump, pump as Box<_>));
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        events
            .send(Err(crate::error::RpcError::new(503, "node disconnected")))
            .unwrap();
        let result = pump_thread.join().unwrap();
        assert!(result.is_err());
        let reset = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(reset["type"], "reset_required");
    }

    #[test]
    fn a_node_snapshot_removes_contents_deleted_while_the_pump_was_down() {
        let state = Arc::new(Mutex::new(State::fixture_state()));
        let pages = page_ids(&state, 2);
        let kept = pages[0].0.clone();
        let removed = pages[1].0.clone();
        let kept_content = {
            let state = state.lock().unwrap();
            state.open(&kept).unwrap()
        };
        let scope = SubscriptionScope {
            kind: Some("wiki".to_owned()),
        };
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        {
            let state = state.lock().unwrap();
            assert!(state.hub().start_node_pump(&scope));
        }
        let (pump, ready, events) = scripted_pump();
        let state_for_pump = Arc::clone(&state);
        let scope_for_pump = scope.clone();
        let pump_thread =
            thread::spawn(move || run_node_pump(&state_for_pump, &scope_for_pump, pump as Box<_>));
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();

        events
            .send(Ok(crate::backend::NodeSubscriptionEvent::SnapshotEnd(
                vec![kept_content],
            )))
            .unwrap();
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        {
            let state = state.lock().unwrap();
            assert!(state.open(&kept).is_ok(), "the snapshot keeps its item");
            assert_eq!(
                state.open(&removed).unwrap_err().code,
                404,
                "an item missing from the fixed snapshot was deleted on the node"
            );
        }
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        let changes = event["changes"].as_array().unwrap();
        assert!(
            changes
                .iter()
                .any(|change| change["id"] == removed && change["deleted"] == true),
            "the removal is published to subscribers: {event}"
        );

        events
            .send(Ok(crate::backend::NodeSubscriptionEvent::ResetRequired))
            .unwrap();
        pump_thread.join().unwrap().unwrap();
    }

    struct BlockingNode {
        entered: std::sync::mpsc::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
        saved: Option<Vec<crate::backend::NodeSavedOperation>>,
    }

    impl crate::backend::NodeBackend for BlockingNode {
        fn dir(&self) -> &Path {
            Path::new("/tmp/blocking-node")
        }

        fn save_body(
            &mut self,
            _id: &str,
            _body: &str,
            _expected_body: &str,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn save_edits(
            &mut self,
            _request_id: &str,
            _operations: &[SaveOperation],
        ) -> RpcResult<Vec<crate::backend::NodeSavedOperation>> {
            let _ = self.entered.send(());
            self.release.recv().expect("release blocking node");
            Ok(self.saved.take().expect("saved result"))
        }

        fn create_content(
            &mut self,
            _content: &crate::model::Content,
        ) -> RpcResult<crate::model::Content> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn update_meta(
            &mut self,
            _id: &str,
            _expected_body: &str,
            _basis: &crate::backend::MetaBasis,
            _update: &crate::backend::MetaUpdate<'_>,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn fetch_content(&mut self, _id: &str) -> RpcResult<crate::model::Content> {
            Err(RpcError::unsupported("blocking-node"))
        }

        fn write_unsupported(&self, method: &str) -> RpcError {
            RpcError::unsupported(method)
        }
    }

    struct EchoNodeState {
        content: crate::model::Content,
        next: u64,
    }

    impl EchoNodeState {
        fn new(content: crate::model::Content) -> Self {
            Self { content, next: 0 }
        }

        fn mint(&mut self, body_changed: bool) -> (String, String) {
            self.next += 1;
            let update_id = format!("echo-update-{}", self.next);
            let edit_token = format!("echo-token-{}", self.next);
            self.content.update_id = update_id.clone();
            self.content.edit_token = edit_token.clone();
            if body_changed {
                self.content.body_update_id = Some(update_id.clone());
            }
            self.content.updated_at = 1000 + self.next as i64;
            self.content.updated_label = "たった今".to_owned();
            (update_id, edit_token)
        }

        fn saved(
            &self,
            update_id: String,
            edit_token: String,
            view: Option<crate::model::Content>,
        ) -> crate::backend::NodeSavedOperation {
            crate::backend::NodeSavedOperation {
                update_id,
                edit_token,
                body_update_id: self.content.body_update_id.clone(),
                conflicts: Vec::new(),
                conflicts_omitted: false,
                deletion_conflict: false,
                updated_at: self.content.updated_at,
                view,
            }
        }
    }

    struct EchoNode {
        state: Arc<Mutex<EchoNodeState>>,
    }

    impl EchoNode {
        fn new(content: crate::model::Content) -> (Self, Arc<Mutex<EchoNodeState>>) {
            let state = Arc::new(Mutex::new(EchoNodeState::new(content)));
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
            )
        }
    }

    impl crate::backend::NodeBackend for EchoNode {
        fn dir(&self) -> &Path {
            Path::new("/tmp/echo-node")
        }

        fn save_body(
            &mut self,
            id: &str,
            body: &str,
            expected_body: &str,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            let mut state = self.state.lock().expect("echo node lock");
            if state.content.id != id || state.content.body != expected_body {
                return Err(RpcError::conflict("node body changed"));
            }
            state.content.body = body.to_owned();
            let (update_id, edit_token) = state.mint(true);
            let saved = state.saved(update_id, edit_token, Some(state.content.clone()));
            Ok(saved)
        }

        fn save_edits(
            &mut self,
            _request_id: &str,
            operations: &[SaveOperation],
        ) -> RpcResult<Vec<crate::backend::NodeSavedOperation>> {
            let mut state = self.state.lock().expect("echo node lock");
            let mut saved = Vec::with_capacity(operations.len());
            for operation in operations {
                if state.content.id != operation.id {
                    return Err(RpcError::not_found("node content not found"));
                }
                state.content.body = operation.body.clone();
                let (update_id, edit_token) = state.mint(true);
                saved.push(state.saved(update_id, edit_token, Some(state.content.clone())));
            }
            Ok(saved)
        }

        fn create_content(
            &mut self,
            _content: &crate::model::Content,
        ) -> RpcResult<crate::model::Content> {
            Err(RpcError::unsupported("echo-node"))
        }

        fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
            Err(RpcError::unsupported("echo-node"))
        }

        fn update_meta(
            &mut self,
            id: &str,
            expected_body: &str,
            _basis: &crate::backend::MetaBasis,
            update: &crate::backend::MetaUpdate<'_>,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            let mut state = self.state.lock().expect("echo node lock");
            if state.content.id != id || state.content.body != expected_body {
                return Err(RpcError::conflict("node content changed"));
            }
            if let Some(title) = update.title {
                state.content.title = title.to_owned();
            }
            if let Some(tags) = update.tags {
                state.content.tags = tags.to_vec();
            }
            if let Some(aliases) = update.aliases {
                state.content.aliases = aliases.to_vec();
            }
            if let Some(attributes) = update.attributes {
                state.content.attributes = attributes.to_vec();
            }
            let (update_id, edit_token) = state.mint(false);
            let saved = state.saved(update_id, edit_token, Some(state.content.clone()));
            Ok(saved)
        }

        fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
            Err(RpcError::unsupported("echo-node"))
        }

        fn fetch_content(&mut self, id: &str) -> RpcResult<crate::model::Content> {
            let state = self.state.lock().expect("echo node lock");
            if state.content.id == id {
                Ok(state.content.clone())
            } else {
                Err(RpcError::not_found("node content not found"))
            }
        }

        fn write_unsupported(&self, method: &str) -> RpcError {
            RpcError::unsupported(method)
        }
    }

    struct DelayedAttachmentNode {
        entered: std::sync::mpsc::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
        content: crate::model::Content,
        bytes: Vec<u8>,
    }

    impl crate::backend::NodeBackend for DelayedAttachmentNode {
        fn dir(&self) -> &Path {
            Path::new("/tmp/delayed-attachment-node")
        }

        fn save_body(
            &mut self,
            _id: &str,
            _body: &str,
            _expected_body: &str,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn save_edits(
            &mut self,
            _request_id: &str,
            _operations: &[SaveOperation],
        ) -> RpcResult<Vec<crate::backend::NodeSavedOperation>> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn create_content(
            &mut self,
            _content: &crate::model::Content,
        ) -> RpcResult<crate::model::Content> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn update_meta(
            &mut self,
            _id: &str,
            _expected_body: &str,
            _basis: &crate::backend::MetaBasis,
            _update: &crate::backend::MetaUpdate<'_>,
        ) -> RpcResult<crate::backend::NodeSavedOperation> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
            Err(RpcError::unsupported("delayed-attachment-node"))
        }

        fn fetch_content(&mut self, _id: &str) -> RpcResult<crate::model::Content> {
            let _ = self.entered.send(());
            self.release.recv().expect("release delayed node");
            Ok(self.content.clone())
        }

        fn attachment_get(&mut self, _id: &str) -> RpcResult<Vec<u8>> {
            Ok(self.bytes.clone())
        }

        fn write_unsupported(&self, method: &str) -> RpcError {
            RpcError::unsupported(method)
        }
    }

    #[test]
    fn attachment_get_node_lookup_does_not_block_other_rpcs() {
        use crate::model::{Attribute, Content};

        let id = "ab".repeat(32);
        let bytes = b"delayed attachment original".to_vec();
        let hash = crate::attachments::sha256_hex(&bytes);
        let binding = crate::attachments::binding(&id, &bytes);
        let mut content = Content::fixture(&id, "attachment", "photo.png", String::new());
        content.kinds = vec!["wiki".to_owned(), "attachment".to_owned()];
        content.attributes = vec![
            Attribute::new("attachment", "hash", json!(hash)),
            Attribute::new("attachment", "binding", json!(binding)),
            Attribute::new("attachment", "name", json!("photo.png")),
            Attribute::new("attachment", "media_type", json!("image/png")),
            Attribute::new("attachment", "size", json!(bytes.len())),
        ];
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let state = Arc::new(Mutex::new(State::with_node_for_test(
            std::collections::BTreeMap::new(),
            Box::new(DelayedAttachmentNode {
                entered: entered_tx,
                release: release_rx,
                content,
                bytes,
            }),
        )));
        let stop = Arc::new(AtomicBool::new(false));

        let getter_state = Arc::clone(&state);
        let getter_stop = Arc::clone(&stop);
        let getter_id = id.clone();
        let getter = thread::spawn(move || {
            dispatch(
                &getter_state,
                Request {
                    id: 1,
                    method: "attachment_get".to_owned(),
                    params: json!({ "id": getter_id }),
                },
                &getter_stop,
            )
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the delayed node lookup started");

        // The node lookup is blocked inside fetch_content. Another RPC must
        // still be able to take the state mutex and answer.
        assert!(
            state.try_lock().is_ok(),
            "state mutex was held across node I/O"
        );
        let list_state = Arc::clone(&state);
        let list_stop = Arc::clone(&stop);
        let (list_tx, list_rx) = std::sync::mpsc::channel();
        let lister = thread::spawn(move || {
            let value = dispatch(
                &list_state,
                Request {
                    id: 2,
                    method: "list".to_owned(),
                    params: json!({}),
                },
                &list_stop,
            );
            let _ = list_tx.send(value);
        });
        let listed = list_rx.recv_timeout(Duration::from_secs(1));
        release_tx.send(()).expect("release delayed node");
        let got = getter.join().expect("attachment_get thread");
        lister.join().expect("list thread");
        let listed = listed.expect("list RPC was blocked by the node lookup");
        assert!(listed.get("result").is_some(), "{listed}");
        assert_eq!(got["result"]["name"], json!("photo.png"));
        assert!(got.get("error").is_none(), "{got}");
    }

    #[test]
    fn a_node_save_releases_the_store_and_its_receipt_matches_the_change_sequence() {
        let page = crate::model::Content::fixture("p1", "page", "Page", "before\n".to_owned());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let saved = crate::backend::NodeSavedOperation {
            update_id: "node-update".to_owned(),
            edit_token: "node-token".to_owned(),
            body_update_id: Some("node-body".to_owned()),
            conflicts: Vec::new(),
            conflicts_omitted: false,
            deletion_conflict: false,
            updated_at: 10,
            view: None,
        };
        let state = State::with_node_for_test(
            [("p1".to_owned(), page)].into_iter().collect(),
            Box::new(BlockingNode {
                entered: entered_tx,
                release: release_rx,
                saved: Some(vec![saved]),
            }),
        );
        let token = state.open("p1").unwrap().edit_token;
        let state = Arc::new(Mutex::new(state));
        let (subscription, cursor) = {
            let state = state.lock().expect("state lock");
            let reply = state.subscribe(
                SubscriptionScope {
                    kind: Some("wiki".to_owned()),
                },
                false,
            );
            (reply.subscription, reply.cursor)
        };
        let saver_state = Arc::clone(&state);
        let saver = thread::spawn(move || {
            save_batch_rpc(
                &saver_state,
                BatchSaveRequest {
                    request_id: "e5".repeat(32),
                    operations: vec![SaveOperation {
                        id: "p1".to_owned(),
                        edit_token: token,
                        body: "after\n".to_owned(),
                    }],
                },
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("node save entered");
        // The node call is blocked, yet the store mutex is free for reads.
        assert!(state.try_lock().is_ok());
        release_tx.send(()).unwrap();
        let receipt = saver.join().unwrap().unwrap();
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        assert_eq!(event["sequence"], receipt.sequence);
        assert_eq!(event["changes"][0]["content"]["edit_token"], "node-token");
        let cursor = event["cursor"].as_str().unwrap().to_owned();
        // The node subscription echo of this save carries the same token and
        // body version. It must not create a second server sequence.
        let echo = state.lock().unwrap().open("p1").unwrap();
        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![echo], Vec::new())
            .unwrap();
        let after_echo = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(after_echo["type"], "heartbeat");
    }

    fn echo_node_state(
        id: &str,
        title: &str,
        body: &str,
    ) -> (Arc<Mutex<State>>, Arc<Mutex<EchoNodeState>>) {
        let mut page = crate::model::Content::fixture(id, "page", title, body.to_owned());
        page.edit_token = "seed-token".to_owned();
        page.update_id = "seed-update".to_owned();
        page.body_update_id = Some("seed-body".to_owned());
        let (node, node_state) = EchoNode::new(page.clone());
        let state = State::with_node_for_test(
            [(id.to_owned(), page)].into_iter().collect(),
            Box::new(node),
        );
        (Arc::new(Mutex::new(state)), node_state)
    }

    fn subscribe_local(state: &Arc<Mutex<State>>, kind: &str) -> (String, String) {
        let state = state.lock().unwrap();
        let reply = state.subscribe(
            SubscriptionScope {
                kind: Some(kind.to_owned()),
            },
            false,
        );
        (reply.subscription, reply.cursor)
    }

    #[test]
    fn own_node_echo_with_a_fresh_token_neither_advances_rev_nor_republishes() {
        let (state, node) = echo_node_state("p1", "Old", "# Old\n\nbody");
        let (subscription, mut cursor) = subscribe_local(&state, "wiki");
        let token = state.lock().unwrap().open("p1").unwrap().edit_token;
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "b1".repeat(32),
                "operations": [{
                    "id": "p1",
                    "edit_token": token,
                    "body": "# Old\n\nsaved\n",
                }],
            }),
        );
        assert_eq!(saved["result"]["operations"][0]["status"], "saved");
        let save_rev = saved["result"]["operations"][0]["rev"].as_u64().unwrap();
        let save_token = saved["result"]["operations"][0]["edit_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let save_cursor = {
            let event = resume_with(&state, &subscription, &cursor, 0, None);
            assert_eq!(event["type"], "changes");
            event["cursor"].as_str().unwrap().to_owned()
        };
        cursor = save_cursor;
        let generation = state.lock().unwrap().current_generation();

        let mut echo = node.lock().unwrap().content.clone();
        echo.edit_token = "subscription-token-body".to_owned();
        echo.update_id.clear();
        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![echo], Vec::new())
            .unwrap();
        let after_save_echo = state.lock().unwrap().open("p1").unwrap();
        assert_eq!(after_save_echo.rev, save_rev);
        assert_eq!(
            after_save_echo.edit_token, save_token,
            "a subscription token must not roll back the saved token"
        );
        assert_eq!(state.lock().unwrap().current_generation(), generation);
        let no_body_echo = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(no_body_echo["type"], "heartbeat");

        let updated = rpc(
            &state,
            "update_meta",
            json!({"id": "p1", "rev": save_rev, "title": "Renamed"}),
        );
        assert!(updated.get("error").is_none(), "{updated}");
        let meta_rev = updated["result"]["rev"].as_u64().unwrap();
        let meta_token = updated["result"]["edit_token"].as_str().unwrap().to_owned();
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        cursor = event["cursor"].as_str().unwrap().to_owned();
        let generation = state.lock().unwrap().current_generation();

        let mut echo = node.lock().unwrap().content.clone();
        echo.edit_token = "subscription-token-meta".to_owned();
        echo.update_id.clear();
        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![echo], Vec::new())
            .unwrap();
        let after_meta_echo = state.lock().unwrap().open("p1").unwrap();
        assert_eq!(after_meta_echo.rev, meta_rev);
        assert_eq!(
            after_meta_echo.edit_token, meta_token,
            "the metadata echo does not replace the saved basis token"
        );
        assert_eq!(after_meta_echo.title, "Renamed");
        assert_eq!(state.lock().unwrap().current_generation(), generation);
        let no_meta_echo = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(no_meta_echo["type"], "heartbeat");
    }

    #[test]
    fn foreign_title_only_node_change_advances_rev_without_fabricating_update_id() {
        let (state, node) = echo_node_state("p1", "Old", "body\n");
        let (subscription, mut cursor) = subscribe_local(&state, "wiki");
        let token = state.lock().unwrap().open("p1").unwrap().edit_token;
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "b2".repeat(32),
                "operations": [{
                    "id": "p1",
                    "edit_token": token,
                    "body": "saved\n",
                }],
            }),
        );
        assert_eq!(saved["result"]["operations"][0]["status"], "saved");
        let save_event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(save_event["type"], "changes");
        cursor = save_event["cursor"].as_str().unwrap().to_owned();
        let before = state.lock().unwrap().open("p1").unwrap();
        let old_body_update_id = before.body_update_id.clone().expect("body version");
        let mut foreign = node.lock().unwrap().content.clone();
        foreign.title = "Remote".to_owned();
        foreign.edit_token = "foreign-title-token".to_owned();
        foreign.update_id.clear();
        foreign.body_update_id = Some(old_body_update_id.clone());

        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![foreign], Vec::new())
            .unwrap();
        let after = state.lock().unwrap().open("p1").unwrap();
        assert_eq!(
            after.rev,
            before.rev + 1,
            "a foreign title change advances the local revision"
        );
        assert_eq!(after.title, "Remote");
        assert_eq!(after.edit_token, "foreign-title-token");
        assert_eq!(
            after.body_update_id.as_deref(),
            Some(old_body_update_id.as_str())
        );
        assert!(
            after.update_id.is_empty(),
            "the old body_update_id must not be copied into update_id"
        );

        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        let change = event["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["id"] == "p1")
            .expect("title change published");
        assert_eq!(change["content"]["title"], "Remote");
        assert!(
            change["content"].get("update_id").is_none(),
            "empty update_id stays absent in the published change: {change}"
        );
    }

    #[test]
    fn h1_rename_through_node_echo_and_update_meta_never_self_conflicts() {
        let (state, node) = echo_node_state("p1", "Old", "# Old\n\nbody");
        let token = state.lock().unwrap().open("p1").unwrap().edit_token;
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "b3".repeat(32),
                "operations": [{
                    "id": "p1",
                    "edit_token": token,
                    "body": "# New\n\nbody",
                }],
            }),
        );
        assert_eq!(saved["result"]["operations"][0]["status"], "saved");
        let save_rev = saved["result"]["operations"][0]["rev"].as_u64().unwrap();

        let mut echo = node.lock().unwrap().content.clone();
        echo.edit_token = "h1-echo-token".to_owned();
        echo.update_id.clear();
        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![echo], Vec::new())
            .unwrap();
        assert_eq!(state.lock().unwrap().open("p1").unwrap().rev, save_rev);

        let updated = rpc(
            &state,
            "update_meta",
            json!({"id": "p1", "rev": save_rev, "title": "New"}),
        );
        assert!(
            updated.get("error").is_none(),
            "the H1 rename must not conflict with its own body echo: {updated}"
        );
        assert_eq!(updated["result"]["title"], "New");
        let meta_rev = updated["result"]["rev"].as_u64().unwrap();
        assert_eq!(state.lock().unwrap().open("p1").unwrap().rev, meta_rev);

        let mut meta_echo = node.lock().unwrap().content.clone();
        meta_echo.edit_token = "h1-meta-echo-token".to_owned();
        meta_echo.update_id.clear();
        state
            .lock()
            .unwrap()
            .apply_node_changes(vec![meta_echo], Vec::new())
            .unwrap();
        assert_eq!(state.lock().unwrap().open("p1").unwrap().rev, meta_rev);

        let next = rpc(
            &state,
            "update_meta",
            json!({"id": "p1", "rev": meta_rev, "title": "Newer"}),
        );
        assert!(next.get("error").is_none(), "{next}");
        assert_eq!(next["result"]["title"], "Newer");
    }

    #[test]
    fn changes_carry_affected_link_count_summaries() {
        let mut store = State::fixture_state();
        let first = store
            .create_page("Link Source", String::new(), Vec::new(), Vec::new())
            .unwrap();
        let second = store
            .create_page("Link Target", String::new(), Vec::new(), Vec::new())
            .unwrap();
        let first_id = first.id.clone();
        let second_id = second.id.clone();
        let token = store.open(&first_id).unwrap().edit_token;
        let state = Arc::new(Mutex::new(store));
        let (subscription, cursor, _) = subscribe(&state, "wiki", false);
        let saved = rpc(
            &state,
            "save_batch",
            json!({
                "request_id": "f6".repeat(32),
                "operations": [{
                    "id": first_id,
                    "edit_token": token,
                    "body": format!("[[{second_id}]]\n"),
                }],
            }),
        );
        let sequence = saved["result"]["sequence"].as_u64().unwrap();
        let event = resume_with(&state, &subscription, &cursor, 0, None);
        assert_eq!(event["type"], "changes");
        assert_eq!(event["sequence"], sequence);
        let summaries = event["summaries"].as_array().unwrap();
        let first_summary = summaries
            .iter()
            .find(|summary| summary["id"] == first_id)
            .expect("changed page summary");
        assert_eq!(first_summary["outgoing_count"], 1);
        let second_summary = summaries
            .iter()
            .find(|summary| summary["id"] == second_id)
            .expect("backlink page summary");
        assert_eq!(second_summary["backlinks_count"], 1);
    }
}
