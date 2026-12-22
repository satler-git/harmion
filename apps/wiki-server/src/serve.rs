use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

pub(super) fn serve(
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

pub(super) fn handle_client(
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
        // A 10 MiB attachment is about 13.3 MiB as base64 plus the JSON
        // envelope. The old 2 MiB line cap could not carry one at all.
        const MAX_REQUEST_LINE: usize = 16 * 1024 * 1024;
        if line.len() > MAX_REQUEST_LINE {
            let response = json!({
                "id": null,
                "error": { "code": 413, "message": "request line exceeds 16 MiB" }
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

pub(super) fn dispatch(state: &Arc<Mutex<State>>, request: Request, stop: &AtomicBool) -> Value {
    let request_id = request.id;
    let result = dispatch_result(state, &request, stop);
    match result {
        Ok(result) => json!({ "id": request_id, "result": result }),
        Err(error) => error.to_json(request_id),
    }
}

pub(super) fn dispatch_result(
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
        "attachment_put" => {
            let name = required_str(params, "name")?;
            let media_type = required_str(params, "media_type")?;
            let data = required_str(params, "data")?;
            let width = optional_u64(params, "width")?;
            let height = optional_u64(params, "height")?;
            let bytes = BASE64
                .decode(data.as_bytes())
                .map_err(|error| RpcError::bad_request(format!("invalid base64 data: {error}")))?;
            let mut state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.attachment_put(
                &name,
                &media_type,
                &bytes,
                width,
                height,
            )?)
            .expect("content serializes"))
        }
        "attachment_get" => {
            let id = required_str(params, "id")?;
            let state = state.lock().expect("state lock");
            let content = state.open(&id)?;
            let bytes = state.attachment_get(&id)?;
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
