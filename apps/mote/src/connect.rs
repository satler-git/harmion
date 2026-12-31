use super::*;

const CANCEL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) async fn connect_cmd(
    args: ConnectArgs,
    node: Option<String>,
    output: Output,
) -> Result<()> {
    connect_cmd_with_interrupt(args, node, output, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

async fn connect_cmd_with_interrupt<F>(
    args: ConnectArgs,
    node: Option<String>,
    output: Output,
    interrupt: F,
) -> Result<()>
where
    F: std::future::Future<Output = ()>,
{
    tokio::pin!(interrupt);
    let directory = resolve_mote_node(&node_spec(node)?)?;
    let info = auth::connection_info(&directory)?;
    // Keep the credential being replaced so the old grant can be revoked once
    // the new one is saved. Otherwise every reconnect leaves a second app and
    // family behind, which the TUI/CLI approval inbox then shows as another
    // connection.
    let previous = Credentials::load(&directory)?;
    let offer = auth::offer(&args.name)?;
    let client = Client::anonymous(info.clone())?;
    let started = tokio::select! {
        biased;
        _ = &mut interrupt => {
            return Err(Error::Interrupted);
        }
        started = client.connect_start(&offer) => started?,
    };
    let connection_id = json_string(&started, "connection_id")?;
    let request_secret = json_string(&started, "request_secret")?;
    let mut output_handle: Box<dyn Write> = if output.json {
        Box::new(io::stderr())
    } else {
        Box::new(io::stdout())
    };
    writeln!(output_handle, "connection: {connection_id}")?;
    writeln!(
        output_handle,
        "Approve this request in the Harmion management TUI/CLI."
    )?;
    writeln!(
        output_handle,
        "Waiting for owner approval (up to {}s)...",
        args.timeout
    )?;
    output_handle.flush()?;

    let deadline = Instant::now() + std::time::Duration::from_secs(args.timeout.max(1));
    let mut last_status = String::new();
    loop {
        let request = auth::status_request(&connection_id, &request_secret);
        let view = tokio::select! {
            biased;
            _ = &mut interrupt => {
                return interrupt_pending(&client, &connection_id, &request_secret).await;
            }
            view = client.connect_status(&request) => view?,
        };
        let status = json_string(&view, "status")?;
        if status != last_status {
            writeln!(io::stderr(), "mote: connection status: {status}")?;
            last_status = status.clone();
        }
        match status.as_str() {
            "approved" => break,
            "denied" => {
                return Err(Error::Message(
                    "the owner denied the connection request".into(),
                ));
            }
            "expired" => {
                return Err(Error::Message(
                    "the connection request expired before approval; run `mote connect` again"
                        .into(),
                ));
            }
            "completed" => {
                return Err(Error::Message(
                    "the connection was already completed without saved credentials; run `mote connect` again"
                        .into(),
                ));
            }
            "pending" => {}
            other => {
                return Err(Error::Message(format!(
                    "unexpected connection status `{other}`"
                )));
            }
        }
        if Instant::now() >= deadline {
            return Err(Error::Message(format!(
                "timed out after {}s waiting for owner approval",
                args.timeout
            )));
        }
        tokio::select! {
            biased;
            _ = &mut interrupt => {
                return interrupt_pending(&client, &connection_id, &request_secret).await;
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(args.poll)) => {}
        }
    }

    let complete_request = auth::complete_request(&connection_id, &request_secret);
    let completion = tokio::select! {
        biased;
        _ = &mut interrupt => return Err(Error::Interrupted),
        completion = client.connect_complete(&complete_request) => completion?,
    };
    let client_id = json_string(&completion, "client_id")?;
    let code = json_string(&completion, "code")?;
    let tokens = tokio::select! {
        biased;
        _ = &mut interrupt => return Err(Error::Interrupted),
        tokens = client.token_exchange(&client_id, &code) => tokens?,
    };
    if tokens.expires_in <= 0 {
        return Err(Error::Message(
            "the local token endpoint returned no valid lifetime".into(),
        ));
    }
    let credentials = Credentials {
        version: 1,
        client_id,
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: auth::now_seconds().saturating_add(tokens.expires_in),
        scope: tokens.scope,
    };
    // Revoke the old grant before saving the replacement: `revoke_credentials`
    // may refresh the stored credential, and after the save it would reload the
    // new one and revoke the connection that just succeeded.
    if let Some(mut previous) = previous
        && previous.client_id != credentials.client_id
        && let Err(error) = revoke_credentials(&directory, &mut previous).await
    {
        eprintln!(
            "mote: warning: the previous Mote connection could not be revoked: {}",
            render_error(&error)
        );
    }
    {
        let _lock = auth::lock_credentials(&directory)?;
        credentials.save(&directory)?;
    }
    if output.json {
        writeln!(
            io::stdout(),
            "{}",
            serde_json::to_string_pretty(&json!({
                "connected": true,
                "client_id": credentials.client_id,
                "expires_at": credentials.expires_at,
                "scope": credentials.scope,
                "refresh": true,
                "credentials_file": directory.join(auth::CREDENTIALS_FILE).display().to_string(),
            }))?
        )?;
    } else {
        writeln!(
            io::stdout(),
            "connected Mote to {}",
            info.socket
                .as_deref()
                .or(info.endpoint.as_deref())
                .unwrap_or("the node")
        )?;
        writeln!(
            io::stdout(),
            "credentials: {} (mode 0600)",
            directory.join(auth::CREDENTIALS_FILE).display()
        )?;
        writeln!(io::stdout(), "client_id: {}", credentials.client_id)?;
        writeln!(
            io::stdout(),
            "access token expires at unix {}; refresh enabled",
            credentials.expires_at,
        )?;
    }
    Ok(())
}

async fn interrupt_pending(
    client: &Client,
    connection_id: &str,
    request_secret: &str,
) -> Result<()> {
    let request = auth::status_request(connection_id, request_secret);
    let cancelled =
        match tokio::time::timeout(CANCEL_DEADLINE, client.connect_cancel(&request)).await {
            Ok(Ok(response)) => response["cancelled"] == true,
            _ => false,
        };
    if cancelled {
        eprintln!("mote: approval request cancelled");
    } else {
        eprintln!(
            "mote: warning: could not cancel the approval request; it will expire automatically"
        );
    }
    Err(Error::Interrupted)
}

pub(super) async fn auth_cmd(
    command: AuthCommand,
    node: Option<String>,
    output: Output,
) -> Result<()> {
    let directory = resolve_mote_node(&node_spec(node)?)?;
    match command {
        AuthCommand::Status => {
            let credentials = Credentials::load(&directory)?;
            if output.json {
                let value = match &credentials {
                    Some(credentials) => json!({
                        "connected": true,
                        "client_id": credentials.client_id,
                        "expires_at": credentials.expires_at,
                        "scope": credentials.scope,
                        "refresh": true,
                    }),
                    None => json!({"connected": false}),
                };
                writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&value)?)?;
            } else if let Some(credentials) = credentials {
                writeln!(io::stdout(), "connected to {}", directory.display())?;
                writeln!(io::stdout(), "client_id: {}", credentials.client_id)?;
                writeln!(
                    io::stdout(),
                    "access token expires at unix {} ({})",
                    credentials.expires_at,
                    if credentials.expires_at <= auth::now_seconds() {
                        "expired"
                    } else {
                        "valid"
                    }
                )?;
                writeln!(io::stdout(), "refresh: enabled")?;
                writeln!(io::stdout(), "scope: {}", one_line(&credentials.scope))?;
            } else {
                writeln!(io::stdout(), "not connected; run `mote connect`")?;
            }
        }
        AuthCommand::Logout => match Credentials::load(&directory)? {
            Some(mut credentials) => {
                revoke_credentials(&directory, &mut credentials).await?;
                Credentials::clear(&directory)?;
                if output.json {
                    writeln!(
                        io::stdout(),
                        "{}",
                        json!({"connected": false, "revoked": true})
                    )?;
                } else {
                    writeln!(io::stdout(), "logged out; node grant revoked")?;
                }
            }
            None => {
                if output.json {
                    writeln!(
                        io::stdout(),
                        "{}",
                        json!({"connected": false, "revoked": false})
                    )?;
                } else {
                    writeln!(io::stdout(), "not connected")?;
                }
            }
        },
    }
    Ok(())
}

pub(super) async fn revoke_credentials(
    directory: &Path,
    credentials: &mut Credentials,
) -> Result<()> {
    if credentials.expires_at <= auth::now_seconds() {
        credentials.refresh(directory).await?;
    } else if credentials.needs_refresh()
        && let Err(error) = credentials.refresh(directory).await
    {
        eprintln!(
            "mote: warning: OAuth refresh failed; trying the current access token: {}",
            render_error(&error)
        );
    }
    let client = Client::from_directory_with_token(directory, credentials.token())?
        .with_token_format(protocol::TokenFormat::V2);
    match client.revoke_self().await {
        Ok(_) => Ok(()),
        // The family may already have been revoked or expired. Local cleanup is
        // still safe in that case.
        Err(harmion_client::Error::Api(api)) if api.status == 401 => Ok(()),
        Err(error) => Err(Error::Message(format!(
            "node grant revocation failed: {}; local credential kept so logout can be retried",
            render_error(&Error::Client(error))
        ))),
    }
}

pub(super) fn json_string(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Message(format!("node response is missing string field `{key}`")))
}

pub(super) fn resolve_mote_node(spec: &str) -> Result<std::path::PathBuf> {
    let path = Path::new(spec);
    if path.is_absolute() || spec.contains('/') {
        return Ok(harmion_local::resolve_node(spec)?);
    }
    // A bare name is a node under the Harmion root, never a cwd-relative
    // directory. Required to keep `--node main` deterministic in any cwd.
    let named = harmion_local::node_root()?.join(spec);
    if named.is_dir() {
        return Ok(named);
    }
    Err(Error::Message(format!(
        "node `{spec}` not found under {}",
        harmion_local::node_root()?.display()
    )))
}

pub(super) async fn open_client(
    node: Option<String>,
    token_file: Option<PathBuf>,
) -> Result<Client> {
    let node_spec = node_spec(node)?;
    let token = match token_file {
        Some(path) => Some(read_token_file(&path)?),
        None => env_value("MOTE_TOKEN")?,
    };
    let directory = resolve_mote_node(&node_spec)?;
    match token {
        Some(token) => {
            let token = token.trim().to_owned();
            validate_token(&token)?;
            Ok(Client::from_directory_with_token(&directory, &token)?
                .with_token_format(protocol::TokenFormat::V2))
        }
        None => {
            let mut credentials = Credentials::load_checked(&directory)?.ok_or_else(|| {
                Error::Message(format!(
                    "no Mote credentials for {}; run `mote connect` or pass --token-file/MOTE_TOKEN",
                    directory.display()
                ))
            })?;
            if credentials.expires_at <= auth::now_seconds() {
                credentials.refresh(&directory).await?;
            } else if credentials.needs_refresh()
                && let Err(error) = credentials.refresh(&directory).await
            {
                // A post-send ambiguity or failed save has recorded a durable
                // re-auth marker; fail closed instead of using the old token.
                let _ = Credentials::load_checked(&directory)?;
                eprintln!(
                    "mote: warning: OAuth refresh failed; using the current access token: {}",
                    render_error(&error)
                );
            }
            Ok(
                Client::from_directory_with_token(&directory, credentials.token())?
                    .with_token_format(protocol::TokenFormat::V2),
            )
        }
    }
}

pub(super) fn node_spec(node: Option<String>) -> Result<String> {
    match node.or(env_value("MOTE_NODE")?) {
        Some(node) if !node.trim().is_empty() => Ok(node),
        Some(_) => Err(Error::Message(
            "--node/MOTE_NODE is empty; refusing to guess a node".into(),
        )),
        None => Ok("main".to_owned()),
    }
}

pub(super) fn env_value(name: &str) -> Result<Option<String>> {
    match std::env::var_os(name) {
        None => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| Error::Message(format!("{name} is not valid UTF-8"))),
    }
}

pub(super) fn validate_token(token: &str) -> Result<()> {
    if token.is_empty() {
        return Err(Error::Message("Mote token is empty".into()));
    }
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Message(
            "Mote token must be a 64-character hex string".into(),
        ));
    }
    Ok(())
}

pub(super) fn read_token_file(path: &Path) -> Result<String> {
    // Check and read the same descriptor. A path-based check followed by a
    // re-open lets a symlink be swapped in between (AC-5); `O_NOFOLLOW` refuses
    // the symlink at open time and `metadata()` then describes what was opened.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::Message(
            "token file must be a regular file, not a symlink".into(),
        ));
    }
    if metadata.len() > 256 {
        return Err(Error::Message("token file is too large".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(Error::Message(
                "token file must not be readable or writable by group/other (chmod 600)".into(),
            ));
        }
    }
    use std::io::Read;
    let mut token = String::new();
    file.read_to_string(&mut token)?;
    let token = token.trim().to_owned();
    validate_token(&token)?;
    Ok(token)
}

// O_NOFOLLOW on the platforms mote ships for. Without it an opened path may
// silently be a symlink to another file.
#[cfg(all(unix, target_os = "linux"))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW: i32 = 0x0100;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::PermissionsExt,
        sync::{Arc, Mutex},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::oneshot,
    };

    fn scratch(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("harmion-mote-token-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_symlinked_token_file_is_rejected() {
        let dir = scratch("symlink");
        let real = dir.join("real");
        std::fs::write(&real, format!("{}\n", "ab".repeat(32))).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(read_token_file(&link).is_err(), "a symlink must be refused");
        assert!(read_token_file(&real).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn node_directory() -> (std::path::PathBuf, std::path::PathBuf) {
        let directory = std::env::temp_dir().join(format!(
            "harmion-mote-connect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = directory.join("app.sock");
        let connection = json!({
            "version": 2,
            "cluster_id": "aa".repeat(32),
            "node_id": "bb".repeat(32),
            "socket": socket.to_string_lossy(),
        });
        let path = directory.join("connection.json");
        std::fs::write(&path, serde_json::to_vec(&connection).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        (directory, socket)
    }

    async fn fake_node<F>(socket: std::path::PathBuf, handler: F) -> tokio::task::JoinHandle<()>
    where
        F: Fn(&str, &[u8]) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let request = loop {
                        let mut chunk = [0u8; 1024];
                        let read = match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => read,
                        };
                        buffer.extend_from_slice(&chunk[..read]);
                        let Some(head_end) =
                            buffer.windows(4).position(|window| window == b"\r\n\r\n")
                        else {
                            continue;
                        };
                        let head = String::from_utf8_lossy(&buffer[..head_end]);
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let line = line.to_ascii_lowercase();
                                line.strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if buffer.len() < head_end + 4 + length {
                            continue;
                        }
                        let path = head
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("")
                            .to_owned();
                        break (path, buffer[head_end + 4..head_end + 4 + length].to_vec());
                    };
                    let (status, body) = handler(&request.0, &request.1);
                    if status == 0 {
                        // Simulate a node that accepts the request but never
                        // sends a response.
                        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                        return;
                    }
                    let reason = match status {
                        200 => "OK",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        })
    }

    fn started() -> String {
        json!({
            "connection_id": "11".repeat(32),
            "request_secret": "22".repeat(32),
            "expires_at": "0",
        })
        .to_string()
    }

    fn pending() -> String {
        json!({
            "connection_id": "11".repeat(32),
            "status": "pending",
            "name": "Mote",
            "provider_name": null,
            "provider_names": [],
            "expires_at": "0",
        })
        .to_string()
    }

    fn connect_args() -> ConnectArgs {
        ConnectArgs {
            name: "Mote".into(),
            timeout: 30,
            poll: 1,
        }
    }

    async fn run_connect(
        directory: &std::path::Path,
        interrupt: impl std::future::Future<Output = ()>,
    ) -> Result<()> {
        connect_cmd_with_interrupt(
            connect_args(),
            Some(directory.to_string_lossy().into_owned()),
            Output {
                json: false,
                tsv: false,
                color: false,
            },
            interrupt,
        )
        .await
    }

    #[tokio::test]
    async fn ctrl_c_withdraws_a_pending_request_with_its_secret() {
        let (directory, socket) = node_directory();
        let (interrupt_tx, interrupt_rx) = oneshot::channel();
        let interrupt_tx = Arc::new(Mutex::new(Some(interrupt_tx)));
        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let server = fake_node(socket, {
            let interrupt_tx = interrupt_tx.clone();
            let seen = seen.clone();
            move |path, body| {
                seen.lock().unwrap().push((path.to_owned(), body.to_vec()));
                if path.ends_with("/connect-start") {
                    (200, started())
                } else if path.ends_with("/connect-status") {
                    if let Some(tx) = interrupt_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    (200, pending())
                } else if path.ends_with("/connect-cancel") {
                    (200, r#"{"cancelled":true}"#.to_owned())
                } else {
                    (404, r#"{"error":"not_found"}"#.to_owned())
                }
            }
        })
        .await;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            run_connect(&directory, async move {
                let _ = interrupt_rx.await;
            }),
        )
        .await
        .expect("Ctrl-C must not hang");
        assert!(matches!(result, Err(Error::Interrupted)));
        server.abort();
        let requests = seen.lock().unwrap().clone();
        let cancel = requests
            .iter()
            .find(|(path, _)| path.ends_with("/connect-cancel"))
            .expect("the pending request must be cancelled");
        let body: Value = serde_json::from_slice(&cancel.1).unwrap();
        assert_eq!(body["connection_id"], "11".repeat(32));
        assert_eq!(body["request_secret"], "22".repeat(32));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn a_node_without_cancel_does_not_block_ctrl_c_exit() {
        let (directory, socket) = node_directory();
        let (interrupt_tx, interrupt_rx) = oneshot::channel();
        let interrupt_tx = Arc::new(Mutex::new(Some(interrupt_tx)));
        let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let server = fake_node(socket, {
            let interrupt_tx = interrupt_tx.clone();
            let seen = seen.clone();
            move |path, body| {
                seen.lock().unwrap().push((path.to_owned(), body.to_vec()));
                if path.ends_with("/connect-start") {
                    (200, started())
                } else if path.ends_with("/connect-status") {
                    if let Some(tx) = interrupt_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    (200, pending())
                } else if path.ends_with("/connect-cancel") {
                    // An older node has no cancel route and returns an error.
                    (404, r#"{"error":"connection_not_found"}"#.to_owned())
                } else {
                    (404, r#"{"error":"not_found"}"#.to_owned())
                }
            }
        })
        .await;
        let started_at = std::time::Instant::now();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            run_connect(&directory, async move {
                let _ = interrupt_rx.await;
            }),
        )
        .await
        .expect("an unsupported cancel response must not hang Ctrl-C exit");
        assert!(matches!(result, Err(Error::Interrupted)));
        assert!(
            started_at.elapsed() < std::time::Duration::from_secs(2),
            "Ctrl-C exit must stay short"
        );
        server.abort();
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.ends_with("/connect-cancel"))
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn an_unresponsive_cancel_is_bounded_by_the_short_timeout() {
        let (directory, socket) = node_directory();
        let (interrupt_tx, interrupt_rx) = oneshot::channel();
        let interrupt_tx = Arc::new(Mutex::new(Some(interrupt_tx)));
        let server = fake_node(socket, {
            let interrupt_tx = interrupt_tx.clone();
            move |path, _body| {
                if path.ends_with("/connect-start") {
                    (200, started())
                } else if path.ends_with("/connect-status") {
                    if let Some(tx) = interrupt_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    (200, pending())
                } else if path.ends_with("/connect-cancel") {
                    (0, String::new())
                } else {
                    (404, r#"{"error":"not_found"}"#.to_owned())
                }
            }
        })
        .await;
        let started_at = std::time::Instant::now();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            run_connect(&directory, async move {
                let _ = interrupt_rx.await;
            }),
        )
        .await
        .expect("Ctrl-C must not wait for an unresponsive cancel response");
        assert!(matches!(result, Err(Error::Interrupted)));
        assert!(
            started_at.elapsed() < CANCEL_DEADLINE + std::time::Duration::from_secs(1),
            "cancellation must be bounded by its short timeout"
        );
        server.abort();
        let _ = std::fs::remove_dir_all(directory);
    }
}
