use super::*;

pub(super) fn connect(options: ConnectOptions) -> Result<(), Box<dyn std::error::Error>> {
    let info = auth::connection_info(&options.node)?;
    let client = Client::anonymous(info.clone())?;
    // Keep the credential being replaced so the old app and its approved
    // providers do not linger after a successful reconnect.
    let previous = match auth::Credentials::load_optional(&options.node) {
        Ok(previous) => previous,
        Err(error) => {
            eprintln!(
                "wiki-server: warning: existing node credentials could not be loaded: {error}"
            );
            None
        }
    };

    let read_kind = if options.read_kind.is_empty() {
        vec![
            "wiki".to_owned(),
            "attachment".to_owned(),
            "harmion-settings".to_owned(),
        ]
    } else {
        options.read_kind
    };
    let write_kind = if options.write_kind.is_empty() {
        vec![
            "wiki".to_owned(),
            "snippet".to_owned(),
            "attachment".to_owned(),
            "harmion-settings".to_owned(),
        ]
    } else {
        options.write_kind
    };
    // One connection registers every built-in Provider manifest by default.
    let registrations = provider_loop::manifests_for_connect(
        options.provide,
        options.no_provider,
        options.provider_name.as_deref(),
    )?;
    let provide_patterns = provider_loop::provide_patterns_for_connect(
        options.provide,
        options.provider_name.as_deref(),
        &options.provide_name,
    );
    let call_patterns = if options.call {
        vec!["*".to_owned()]
    } else {
        Vec::new()
    };
    let grants = GrantSpec {
        read: auth::filter_spec(options.read_all, read_kind.clone()),
        write: auth::filter_spec(options.write_all, write_kind.clone()),
        provide_patterns,
        call_patterns,
    };
    let offer = ConnectionOffer {
        version: harmion_client::protocol::connect::CONNECTION_VERSION,
        name: options.name,
        client_id: None,
        grants,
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
        options.timeout_secs,
        options.poll_secs,
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    ))?;

    let now = auth::now_seconds();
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
    let client_id = json_string(&completion, "client_id")?;
    let code = json_string(&completion, "code")?;
    let tokens = runtime
        .block_on(client.token_exchange(&client_id, &code))
        .map_err(|error| format!("local token exchange failed: {error}"))?;
    if tokens.expires_in <= 0 {
        return Err("local token endpoint returned no valid expires_in".into());
    }
    let credentials = auth::Credentials {
        version: 1,
        client_id,
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: now.saturating_add(tokens.expires_in),
        scope: tokens.scope,
        provider_id,
        providers,
    };
    // Revoke the previous app before saving the replacement: revoking may
    // refresh the stored credential, and after the save it would reload the
    // new one and revoke the connection that just succeeded.
    if let Some(mut previous) = previous
        && previous.client_id != credentials.client_id
        && let Err(error) = revoke_previous(&runtime, &info, &options.node, &mut previous)
    {
        eprintln!(
            "wiki-server: warning: the previous Wiki connection could not be revoked: {error}"
        );
    }
    {
        // Serialize the replacement save with any in-flight refresh save under
        // the same cross-process lock; the old refresh then fails its
        // optimistic check instead of overwriting the new connection.
        let _lock = auth::lock_credentials(&options.node).map_err(std::io::Error::other)?;
        credentials.save(&options.node)?;
    }
    let missing = credentials.missing_write_kinds(write_kind.iter());
    if !missing.is_empty() {
        eprintln!(
            "warning: the approved scope does not allow Write for kind(s): {}; \
             re-run connect with matching --write-kind values",
            missing.join(", ")
        );
    }
    println!(
        "connected {} to {}",
        offer.name,
        info.socket
            .clone()
            .or(info.endpoint.clone())
            .unwrap_or_default()
    );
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
    Ok(())
}

fn revoke_previous(
    runtime: &tokio::runtime::Runtime,
    info: &harmion_client::protocol::ConnectionInfo,
    dir: &Path,
    previous: &mut auth::Credentials,
) -> Result<(), String> {
    let source = auth::credential_source(dir);
    let gate = auth::shared_refresh_gate();
    let access_token = runtime.block_on(async {
        let disk = auth::Credentials::load(dir)
            .map_err(|error| format!("cannot reload the previous node credentials: {error}"))?;
        if disk.client_id != previous.client_id {
            return Err(
                "the stored node credentials changed while connecting; not revoking the previous \
                 connection"
                    .to_owned(),
            );
        }
        let stored = gate
            .load(source.as_ref())
            .map_err(|error| format!("cannot load the previous node credentials: {error}"))?;
        let mut credential = stored;
        if disk.needs_refresh(auth::now_seconds()) && credential.access_token == disk.access_token {
            let token_client = Client::anonymous(info.clone())
                .map_err(|error| format!("cannot open the node token endpoint: {error}"))?;
            let outcome = gate
                .resolve_after_unauthorized(
                    &credential.access_token,
                    source.as_ref(),
                    &token_client,
                )
                .await
                .map_err(|error| format!("previous token refresh failed: {error}"))?;
            credential = outcome.credential;
        }
        let persisted = auth::Credentials::load(dir).map_err(|error| {
            format!("cannot reload the persisted previous credentials: {error}")
        })?;
        if persisted.client_id != previous.client_id {
            return Err(
                "the stored node credentials changed while connecting; not revoking the previous \
                 connection"
                    .to_owned(),
            );
        }
        *previous = persisted;
        Ok::<_, String>(credential.access_token)
    })?;
    let access = harmion_client::protocol::unhex::<32>(&access_token)
        .map_err(|_| "node token endpoint returned an invalid access token".to_owned())?;
    let client = Client::new(info.clone(), access)
        .map_err(|error| format!("cannot open the node client: {error}"))?;
    match runtime.block_on(client.revoke_self()) {
        Ok(_) => Ok(()),
        Err(harmion_client::Error::Api(api)) if api.status == 401 => Ok(()),
        Err(error) => Err(format!("node grant revocation failed: {error}")),
    }
}

pub(super) async fn connect_async(
    client: &Client,
    offer: &ConnectionOffer,
    timeout_secs: u64,
    poll_secs: u64,
    interrupt: impl std::future::Future<Output = ()>,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut interrupt = Box::pin(interrupt);
    let started = tokio::select! {
        biased;
        _ = interrupt.as_mut() => {
            return Err("interrupted while waiting for owner approval".into());
        }
        started = client.connect_start(offer) => {
            started.map_err(|error| format!("connect-start failed: {error}"))?
        }
    };
    let connection_id = json_string(&started, "connection_id")?;
    let request_secret = json_string(&started, "request_secret")?;
    println!("connection: {connection_id}");
    println!("Approve this request in the Harmion management TUI/CLI.");
    println!("Waiting for owner approval (up to {timeout_secs}s)...");
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let mut last_status = String::new();
    loop {
        let request = ConnectionStatusRequest {
            connection_id: connection_id.clone(),
            request_secret: request_secret.clone(),
        };
        let view = tokio::select! {
            biased;
            _ = interrupt.as_mut() => {
                cancel_pending(client, &connection_id, &request_secret).await;
                return Err("interrupted while waiting for owner approval".into());
            }
            view = client.connect_status(&request) => match view {
                Ok(view) => view,
                Err(error) => {
                    cancel_pending(client, &connection_id, &request_secret).await;
                    return Err(format!("connect-status failed: {error}").into());
                }
            },
        };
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
            cancel_pending(client, &connection_id, &request_secret).await;
            return Err(
                format!("timed out after {timeout_secs}s waiting for owner approval").into(),
            );
        }
        tokio::select! {
            biased;
            _ = interrupt.as_mut() => {
                cancel_pending(client, &connection_id, &request_secret).await;
                return Err("interrupted while waiting for owner approval".into());
            }
            _ = tokio::time::sleep(Duration::from_secs(poll_secs.max(1))) => {}
        }
    }
    let request = ConnectionCompleteRequest {
        connection_id,
        request_secret,
    };
    client
        .connect_complete(&request)
        .await
        .map_err(|error| format!("connect-complete failed: {error}").into())
}

const CANCEL_DEADLINE: Duration = Duration::from_secs(2);

/// Withdraw a pending approval request with the same request secret that
/// authorized it. Failure is reported but never blocks leaving `connect`; the
/// node expires the request on its own.
async fn cancel_pending(client: &Client, connection_id: &str, request_secret: &str) {
    let request = ConnectionStatusRequest {
        connection_id: connection_id.to_owned(),
        request_secret: request_secret.to_owned(),
    };
    match tokio::time::timeout(CANCEL_DEADLINE, client.connect_cancel(&request)).await {
        Ok(Ok(response)) if response.get("cancelled").and_then(Value::as_bool) == Some(true) => {
            eprintln!("wiki-server: approval request cancelled");
        }
        Ok(Ok(_)) => {
            eprintln!("wiki-server: approval request was already handled; not cancelled");
        }
        Ok(Err(error)) => {
            eprintln!(
                "wiki-server: warning: could not cancel the approval request: {error}; it will expire automatically"
            );
        }
        Err(_) => {
            eprintln!(
                "wiki-server: warning: could not cancel the approval request in time; it will expire automatically"
            );
        }
    }
}

pub(super) fn json_string(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("node response is missing string field {key:?}"))
}

pub(super) fn print_call(
    socket: &Path,
    method: &str,
    params: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let value = call(socket, method, params)?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

pub(super) fn call(
    socket: &Path,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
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
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    fn test_socket() -> (PathBuf, PathBuf) {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from("/tmp").join(format!(
            "harmion-wiki-connect-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let socket = root.join("app.sock");
        (root, socket)
    }

    fn node_dir() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "harmion-wiki-connect-node-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn read_request(stream: &mut std::os::unix::net::UnixStream) -> (String, Vec<u8>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).unwrap_or(0) == 0 {
                return (String::new(), Vec::new());
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let path = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("")
            .to_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix("content-length:")
                    .and_then(|value| value.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        if length > 0 {
            stream.read_exact(&mut body).unwrap();
        }
        (path, body)
    }

    fn write_json(stream: &mut std::os::unix::net::UnixStream, status: u16, body: &Value) {
        let body = serde_json::to_vec(body).unwrap();
        let reason = if status == 200 { "OK" } else { "Error" };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
        let _ = stream.flush();
    }

    struct FakeNode {
        root: PathBuf,
        socket: PathBuf,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl FakeNode {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&str, &[u8]) -> (u16, Value) + Send + Sync + 'static,
        {
            let (root, socket) = test_socket();
            let listener = UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let handle = thread::spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let (path, body) = read_request(&mut stream);
                            if path.is_empty() {
                                continue;
                            }
                            let (status, response) = handler(&path, &body);
                            write_json(&mut stream, status, &response);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                root,
                socket,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for FakeNode {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn info(socket: &Path) -> harmion_client::protocol::ConnectionInfo {
        harmion_client::protocol::ConnectionInfo {
            version: 2,
            cluster_id: "aa".repeat(32),
            node_id: "bb".repeat(32),
            socket: Some(socket.to_string_lossy().into_owned()),
            endpoint: None,
            certificate: None,
        }
    }

    fn offer() -> ConnectionOffer {
        ConnectionOffer {
            version: harmion_client::protocol::connect::CONNECTION_VERSION,
            name: "Harmion Wiki".into(),
            client_id: None,
            grants: GrantSpec {
                read: Some(harmion_client::protocol::FilterSpec::All),
                write: None,
                provide_patterns: vec!["wiki/*".to_owned()],
                call_patterns: vec!["*".to_owned()],
            },
            providers: Vec::new(),
            provider_replace: false,
        }
    }

    fn started() -> Value {
        json!({
            "connection_id": "11".repeat(32),
            "request_secret": "22".repeat(32),
            "expires_at": "0",
        })
    }

    fn pending() -> Value {
        json!({
            "connection_id": "11".repeat(32),
            "status": "pending",
            "name": "Harmion Wiki",
            "provider_name": null,
            "provider_names": [],
            "expires_at": "0",
        })
    }

    fn run_connect(
        runtime: &tokio::runtime::Runtime,
        client: &Client,
        timeout_secs: u64,
        interrupt: impl std::future::Future<Output = ()> + 'static,
    ) -> bool {
        runtime
            .block_on(connect_async(client, &offer(), timeout_secs, 1, interrupt))
            .is_err()
    }

    #[test]
    fn ctrl_c_cancels_the_pending_connection_request() {
        let (interrupt_tx, interrupt_rx) = tokio::sync::oneshot::channel();
        let interrupt_tx = Mutex::new(Some(interrupt_tx));
        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let thread_seen = Arc::clone(&seen);
        let fake = FakeNode::start(move |path, body| {
            thread_seen
                .lock()
                .unwrap()
                .push((path.to_owned(), body.to_vec()));
            if path.ends_with("/connect-start") {
                (200, started())
            } else if path.ends_with("/connect-status") {
                if let Some(tx) = interrupt_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                (200, pending())
            } else if path.ends_with("/connect-cancel") {
                (200, json!({"cancelled": true}))
            } else {
                (404, json!({"error": "not_found"}))
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = Client::anonymous(info(&fake.socket)).unwrap();
        assert!(run_connect(&runtime, &client, 30, async move {
            let _ = interrupt_rx.await;
        }));
        let requests = seen.lock().unwrap().clone();
        let cancel = requests
            .iter()
            .find(|(path, _)| path.ends_with("/connect-cancel"))
            .expect("the pending request must be cancelled");
        let body: Value = serde_json::from_slice(&cancel.1).unwrap();
        assert_eq!(body["connection_id"], "11".repeat(32));
        assert_eq!(body["request_secret"], "22".repeat(32));
    }

    #[test]
    fn timeout_cancels_the_pending_connection_request() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let thread_seen = Arc::clone(&seen);
        let fake = FakeNode::start(move |path, body| {
            thread_seen
                .lock()
                .unwrap()
                .push((path.to_owned(), body.to_vec()));
            if path.ends_with("/connect-start") {
                (200, started())
            } else if path.ends_with("/connect-status") {
                (200, pending())
            } else if path.ends_with("/connect-cancel") {
                (200, json!({"cancelled": true}))
            } else {
                (404, json!({"error": "not_found"}))
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = Client::anonymous(info(&fake.socket)).unwrap();
        assert!(run_connect(&runtime, &client, 0, async {
            std::future::pending::<()>().await
        }));
        let requests = seen.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|(path, _)| path.ends_with("/connect-cancel")),
            "a timed-out pending request must be cancelled"
        );
    }

    #[test]
    fn previous_app_is_revoked_with_its_own_access_token() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let thread_seen = Arc::clone(&seen);
        let fake = FakeNode::start(move |path, body| {
            thread_seen
                .lock()
                .unwrap()
                .push((path.to_owned(), body.to_vec()));
            if path.ends_with("/revoke-self") {
                (200, json!({"revoked": true}))
            } else {
                (404, json!({"error": "not_found"}))
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut previous = auth::Credentials {
            version: 1,
            client_id: "33".repeat(32),
            access_token: "44".repeat(32),
            refresh_token: "55".repeat(32),
            expires_at: auth::now_seconds() + 3600,
            scope: String::new(),
            provider_id: None,
            providers: Vec::new(),
        };
        let node = node_dir();
        previous.save(&node).unwrap();
        revoke_previous(&runtime, &info(&fake.socket), &node, &mut previous).unwrap();
        let requests = seen.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|(path, _)| path.ends_with("/revoke-self"))
        );
        assert!(
            !requests
                .iter()
                .any(|(path, _)| path.ends_with("/oauth-token")),
            "a fresh access token must be used without refreshing"
        );
        let _ = std::fs::remove_dir_all(&node);
    }

    #[test]
    fn revoke_previous_persists_a_refreshed_pair_before_revoking_self() {
        let node = node_dir();
        let old_access = "44".repeat(32);
        let old_refresh = "55".repeat(32);
        let new_access = "66".repeat(32);
        let new_refresh = "77".repeat(32);
        let mut previous = auth::Credentials {
            version: 1,
            client_id: "33".repeat(32),
            access_token: old_access,
            refresh_token: old_refresh,
            expires_at: auth::now_seconds() - 10,
            scope: "read:all".to_owned(),
            provider_id: None,
            providers: Vec::new(),
        };
        previous.save(&node).unwrap();

        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let persisted_at_revoke = Arc::new(Mutex::new(None::<(String, String)>));
        let thread_seen = Arc::clone(&seen);
        let thread_persisted = Arc::clone(&persisted_at_revoke);
        let node_for_handler = node.clone();
        let response_access = new_access.clone();
        let response_refresh = new_refresh.clone();
        let fake = FakeNode::start(move |path, body| {
            thread_seen
                .lock()
                .unwrap()
                .push((path.to_owned(), body.to_vec()));
            if path.ends_with("/oauth-token") {
                (
                    200,
                    json!({
                        "token_type": "Bearer",
                        "access_token": response_access,
                        "refresh_token": response_refresh,
                        "expires_in": 600,
                        "scope": "read:all",
                        "client_id": "33".repeat(32),
                    }),
                )
            } else if path.ends_with("/revoke-self") {
                let disk: Value = serde_json::from_slice(
                    &std::fs::read(node_for_handler.join("credentials.json")).unwrap(),
                )
                .unwrap();
                *thread_persisted.lock().unwrap() = Some((
                    disk["access_token"].as_str().unwrap().to_owned(),
                    disk["refresh_token"].as_str().unwrap().to_owned(),
                ));
                (200, json!({"revoked": true}))
            } else {
                (404, json!({"error": "not_found"}))
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        revoke_previous(&runtime, &info(&fake.socket), &node, &mut previous).unwrap();

        let requests = seen.lock().unwrap().clone();
        let token_index = requests
            .iter()
            .position(|(path, _)| path.ends_with("/oauth-token"))
            .expect("an expired previous token must be refreshed");
        let revoke_index = requests
            .iter()
            .position(|(path, _)| path.ends_with("/revoke-self"))
            .expect("the previous app must be revoked");
        assert!(token_index < revoke_index);
        assert_eq!(
            requests
                .iter()
                .filter(|(path, _)| path.ends_with("/oauth-token"))
                .count(),
            1,
            "the shared gate must refresh at most once"
        );
        assert_eq!(
            persisted_at_revoke.lock().unwrap().clone(),
            Some((new_access.clone(), new_refresh.clone())),
            "rotated tokens must be on disk before revoke-self runs"
        );
        let disk: Value =
            serde_json::from_slice(&std::fs::read(node.join("credentials.json")).unwrap()).unwrap();
        assert_eq!(disk["access_token"], new_access);
        assert_eq!(disk["refresh_token"], new_refresh);
        assert_eq!(previous.access_token, new_access);
        assert_eq!(previous.refresh_token, new_refresh);
        assert!(
            node.join(auth::CREDENTIALS_LOCK).exists(),
            "rotation must hold the credential file lock"
        );
        let _ = std::fs::remove_dir_all(&node);
    }
}
