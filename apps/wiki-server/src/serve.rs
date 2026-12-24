use super::*;
use crate::write::{BatchSaveRequest, SaveOperation};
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
        let response = match serde_json::from_str::<Request>(line) {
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
        write_response(&mut stream, &response)?;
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
            if let Some(request_id) = optional_str(params, "request_id")? {
                let request = BatchSaveRequest::single(
                    request_id,
                    required_str(params, "id")?,
                    required_str(params, "edit_token")?,
                    required_str(params, "body")?,
                );
                let mut state = state.lock().expect("state lock");
                return Ok(serde_json::to_value(state.save_batch(request)?)
                    .expect("save receipt serializes"));
            }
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
            let mut state = state.lock().expect("state lock");
            Ok(serde_json::to_value(state.save_batch(BatchSaveRequest {
                request_id,
                operations,
            })?)
            .expect("save receipt serializes"))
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
            let cas = {
                let state = state.lock().expect("state lock");
                state.ensure_writable("attachment_put")?;
                state.cas_handle()
            };
            cas.write(&prepared.hash, &bytes)
                .map_err(RpcError::internal)?;
            let mut state = state.lock().expect("state lock");
            Ok(
                serde_json::to_value(state.attachment_create(prepared, &bytes)?)
                    .expect("content serializes"),
            )
        }
        "attachment_get" => {
            let id = required_str(params, "id")?;
            let (cas, content) = {
                let state = state.lock().expect("state lock");
                state.attachment_source(&id)?
            };
            // CAS read, hash/binding verification and base64 run without the
            // store lock.
            let bytes = crate::store::attachment_bytes(&cas, &content)?;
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
            let (cas, referenced) = {
                let state = state.lock().expect("state lock");
                state.attachment_gc_inputs()?
            };
            crate::store::gc_cas(&cas, &referenced)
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
        "import" => {
            let dir = required_str(params, "dir")?;
            let dir = Path::new(&dir);
            // Restore originals outside the store lock, then apply the Content
            // changes under it.
            let cas = {
                let state = state.lock().expect("state lock");
                state.ensure_writable("import")?;
                state.cas_handle()
            };
            let originals =
                crate::import::restore_originals(dir, &cas).map_err(RpcError::bad_request)?;
            let mut state = state.lock().expect("state lock");
            let mut report = state.import_dir_contents(dir)?;
            report.originals = originals;
            Ok(serde_json::to_value(report).expect("import report serializes"))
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
        let state = Arc::new(Mutex::new(State::load(None).unwrap()));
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
        let state = Arc::new(Mutex::new(State::load(None).unwrap()));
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
}
