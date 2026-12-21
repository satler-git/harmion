use super::*;

pub(super) async fn connect_cmd(
    args: ConnectArgs,
    node: Option<String>,
    output: Output,
) -> Result<()> {
    let directory = resolve_mote_node(&node_spec(node)?)?;
    let info = auth::connection_info(&directory)?;
    // Keep the credential being replaced so the old grant can be revoked once
    // the new one is saved. Otherwise every reconnect leaves a second app and
    // family behind, which the admin UI then shows as another connection.
    let previous = Credentials::load(&directory)?;
    // The integrated flow returns tokens from connect-complete. Bind a
    // loopback port only to satisfy the offer's redirect URI; no callback is
    // served.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/mote/callback");
    let Pkce {
        verifier,
        challenge,
    } = auth::generate_pkce()?;
    let state = auth::random_state()?;
    let offer = auth::offer(&args.name, &redirect_uri, &challenge, &state)?;
    let client = Client::anonymous(info.clone())?;
    let started = client.connect_start(&offer).await?;
    let connection_id = json_string(&started, "connection_id")?;
    let request_secret = json_string(&started, "request_secret")?;
    let verification_url = started
        .get("verification_url")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut output_handle: Box<dyn Write> = if output.json {
        Box::new(io::stderr())
    } else {
        Box::new(io::stdout())
    };
    writeln!(output_handle, "connection: {connection_id}")?;
    if let Some(url) = &verification_url {
        writeln!(output_handle, "Open this URL to approve Mote:")?;
        writeln!(output_handle, "  {url}")?;
    } else {
        writeln!(
            output_handle,
            "Approve this request in Harmion Admin > Connect (no verification URL was published)."
        )?;
    }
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
        let view = client.connect_status(&request).await?;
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
        tokio::time::sleep(std::time::Duration::from_secs(args.poll)).await;
    }

    let completion = client
        .connect_complete(&auth::complete_request(
            &connection_id,
            &request_secret,
            &verifier,
        ))
        .await?;
    let client_id = json_string(&completion, "client_id")?;
    let access_token = json_string(&completion, "access_token")?;
    let refresh_token = json_string(&completion, "refresh_token")?;
    let expires_in = completion
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| Error::Message("connect-complete returned no valid expires_in".into()))?;
    let scope = completion
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let credentials = Credentials {
        version: 1,
        client_id,
        access_token,
        refresh_token,
        expires_at: auth::now_seconds().saturating_add(expires_in),
        scope,
        oauth_origin: info.oauth_origin.clone(),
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
    credentials.save(&directory)?;
    if info.oauth_origin.is_none() {
        eprintln!(
            "mote: warning: node published no OAuth origin; automatic refresh is unavailable and re-connect is required after expiry"
        );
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
                "refresh": info.oauth_origin.is_some(),
                "credentials_file": directory.join(auth::CREDENTIALS_FILE).display().to_string(),
            }))?
        )?;
    } else {
        writeln!(io::stdout(), "connected Mote to {}", info.endpoint)?;
        writeln!(
            io::stdout(),
            "credentials: {} (mode 0600)",
            directory.join(auth::CREDENTIALS_FILE).display()
        )?;
        writeln!(io::stdout(), "client_id: {}", credentials.client_id)?;
        writeln!(
            io::stdout(),
            "access token expires at unix {}; refresh {}",
            credentials.expires_at,
            if info.oauth_origin.is_some() {
                "enabled"
            } else {
                "unavailable"
            }
        )?;
    }
    Ok(())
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
                        "refresh": credentials.oauth_origin.is_some(),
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
                writeln!(
                    io::stdout(),
                    "refresh: {}",
                    if credentials.oauth_origin.is_some() {
                        "enabled"
                    } else {
                        "unavailable"
                    }
                )?;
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
        if !credentials.refresh_available() {
            return Err(Error::Message(
                "access token expired and no OAuth origin is available; cannot revoke the node grant. Revoke the app in Harmion Admin, then remove the local credential."
                    .into(),
            ));
        }
        credentials.refresh(directory).await?;
    } else if credentials.needs_refresh()
        && credentials.refresh_available()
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
    owner: bool,
) -> Result<Client> {
    let node_spec = node_spec(node)?;
    let token = match token_file {
        Some(path) => Some(read_token_file(&path)?),
        None => env_value("MOTE_TOKEN")?,
    };
    if owner && token.is_some() {
        return Err(Error::Message(
            "--owner cannot be combined with a Mote token".into(),
        ));
    }
    let directory = resolve_mote_node(&node_spec)?;
    match token {
        Some(token) => {
            let token = token.trim().to_owned();
            validate_token(&token)?;
            Ok(Client::from_directory_with_token(&directory, &token)?
                .with_token_format(protocol::TokenFormat::V2))
        }
        None if owner => {
            eprintln!(
                "mote: warning: using the node admin credential (--owner); this is wider than the Mote grants"
            );
            Ok(Client::from_directory(&directory)?.with_token_format(protocol::TokenFormat::V2))
        }
        None => {
            let mut credentials = Credentials::load(&directory)?.ok_or_else(|| {
                Error::Message(format!(
                    "no Mote credentials for {}; run `mote connect` or pass --owner",
                    directory.display()
                ))
            })?;
            if credentials.expires_at <= auth::now_seconds() {
                if !credentials.refresh_available() {
                    return Err(Error::Message(
                        "Mote access token expired and no OAuth origin is available; run `mote connect` again"
                            .into(),
                    ));
                }
                credentials.refresh(&directory).await?;
            } else if credentials.needs_refresh()
                && credentials.refresh_available()
                && let Err(error) = credentials.refresh(&directory).await
            {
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
        return Err(Error::Message(
            "Mote token is empty; refusing the owner fallback".into(),
        ));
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
    use std::os::unix::fs::PermissionsExt;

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
}
