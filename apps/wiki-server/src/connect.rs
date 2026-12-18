use super::*;

pub(super) fn connect(options: ConnectOptions) -> Result<(), Box<dyn std::error::Error>> {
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

pub(super) async fn connect_async(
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
