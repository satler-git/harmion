//! Integrated connection (v3 offer) for the Harmion MCP server.
//!
//! The flow is the standard local App API connection:
//! `Client::anonymous` -> `connect-start` (version 3 offer) -> `connect-status`
//! polling -> `connect-complete` -> `token_exchange` -> save credentials. If a
//! previous app credential exists it is revoked with `revoke-self` before the
//! new credential is stored (D-46).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use harmion_client::protocol::connect::{
    ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest,
};
use harmion_client::protocol::{self, FilterSpec, GrantSpec};
use harmion_client::{Client, Error as ClientError};
use serde_json::Value;

use crate::auth;

/// Default MCP connection name shown in the owner approval screen.
pub const DEFAULT_CONNECTION_NAME: &str = "harmion-mcp";
/// Default write kinds requested by the integrated connection.
pub const DEFAULT_WRITE_KINDS: [&str; 1] = ["agent"];

/// Options that build the v3 connection offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferOptions {
    pub name: String,
    /// `--read`: `all` (default) or comma-separated kind names.
    pub read: Vec<String>,
    /// `--write-kind`: kind names; defaults to `agent`.
    pub write_kind: Vec<String>,
    /// `--read-only`: omit `grants.write` entirely.
    pub read_only: bool,
    /// `--call-pattern`: Interpreter namespace patterns; defaults to `*`.
    pub call_pattern: Vec<String>,
    /// `--no-interpreters`: request no call patterns.
    pub no_interpreters: bool,
}

impl Default for OfferOptions {
    fn default() -> Self {
        Self {
            name: DEFAULT_CONNECTION_NAME.to_owned(),
            read: vec!["all".to_owned()],
            write_kind: DEFAULT_WRITE_KINDS
                .iter()
                .map(|kind| (*kind).to_owned())
                .collect(),
            read_only: false,
            call_pattern: vec!["*".to_owned()],
            no_interpreters: false,
        }
    }
}

/// Options for one `harmion-mcp connect` invocation.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub node: PathBuf,
    pub state_dir: PathBuf,
    pub offer: OfferOptions,
    pub timeout_secs: u64,
    pub poll_secs: u64,
}

fn normalized(values: &[String]) -> Vec<String> {
    let mut unique = Vec::new();
    for value in values {
        if !unique.contains(value) {
            unique.push(value.clone());
        }
    }
    unique
}

fn read_filter(specs: &[String]) -> Result<Option<FilterSpec>, String> {
    let kinds = normalized(specs);
    if kinds.is_empty() {
        return Ok(None);
    }
    if kinds.iter().any(|kind| kind == "all") {
        if kinds.len() != 1 {
            return Err("--read: 'all' cannot be combined with kind names".to_owned());
        }
        return Ok(Some(FilterSpec::All));
    }
    Ok(Some(FilterSpec::Kinds { kinds }))
}

fn write_filter(specs: &[String]) -> Result<FilterSpec, String> {
    let kinds = normalized(specs);
    if kinds.is_empty() {
        return Err(
            "--write-kind needs at least one kind; use --read-only for no write grant".to_owned(),
        );
    }
    if kinds.iter().any(|kind| kind == "all") {
        if kinds.len() != 1 {
            return Err("--write-kind: 'all' cannot be combined with kind names".to_owned());
        }
        return Ok(FilterSpec::All);
    }
    Ok(FilterSpec::Kinds { kinds })
}

/// Build and validate the version 3 integrated connection offer.
///
/// The MCP server never provides Interpreter manifests from the connection
/// (`provide_patterns: []`, `providers: []`). Defaults grant read-all,
/// write to `agent` only, and call-all so the catalog can be discovered.
pub fn build_offer(options: &OfferOptions) -> Result<ConnectionOffer, String> {
    let write = if options.read_only {
        None
    } else {
        Some(write_filter(&options.write_kind)?)
    };
    let call_patterns = if options.no_interpreters {
        Vec::new()
    } else {
        normalized(&options.call_pattern)
    };
    let offer = ConnectionOffer {
        version: protocol::connect::CONNECTION_VERSION,
        name: options.name.clone(),
        client_id: None,
        grants: GrantSpec {
            read: read_filter(&options.read)?,
            write,
            provide_patterns: Vec::new(),
            call_patterns,
        },
        providers: Vec::new(),
        provider_replace: false,
    };
    protocol::connect::validate_offer(&offer)
        .map_err(|error| format!("invalid connection offer: {error}"))?;
    Ok(offer)
}

/// Run the integrated connection flow and store the new credentials.
pub fn connect(options: ConnectOptions) -> Result<(), Box<dyn std::error::Error>> {
    let info = auth::connection_info(&options.node)?;
    let client = Client::anonymous(info.clone())?;
    // Keep the credential being replaced so the old app does not linger after
    // a successful reconnect.
    let previous = match auth::Credentials::load_optional(&options.state_dir) {
        Ok(previous) => previous,
        Err(error) => {
            eprintln!("harmion-mcp: warning: existing credentials could not be loaded: {error}");
            None
        }
    };
    let offer = build_offer(&options.offer)?;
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
        expires_at: auth::now_seconds().saturating_add(tokens.expires_in),
        scope: tokens.scope,
    };
    // Revoke the previous app before saving the replacement: revoking may
    // refresh the stored credential, and after the save it would reload the
    // new one and revoke the connection that just succeeded.
    if let Some(mut previous) = previous
        && previous.client_id != credentials.client_id
        && let Err(error) = revoke_previous(&runtime, &info, &options.state_dir, &mut previous)
    {
        eprintln!("harmion-mcp: warning: the previous connection could not be revoked: {error}");
    }
    credentials.save(&options.state_dir)?;
    if let Some(FilterSpec::Kinds { kinds }) = &offer.grants.write {
        let missing = credentials.missing_write_kinds(kinds.iter());
        if !missing.is_empty() {
            eprintln!(
                "harmion-mcp: warning: the approved scope does not allow Write for kind(s): {}; re-run connect with matching --write-kind values",
                missing.join(", ")
            );
        }
    } else if matches!(offer.grants.write, Some(FilterSpec::All))
        && credentials.write_access() != auth::WriteAccess::All
    {
        eprintln!("harmion-mcp: warning: the approved scope does not allow Write<all>");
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
        options.state_dir.join(auth::CREDENTIALS_FILE).display()
    );
    println!("client_id: {}", credentials.client_id);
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
        // One rotation at a time across processes sharing this state
        // directory. Inside the lock the shared gate adopts a pair another
        // process already rotated instead of presenting a consumed refresh
        // token, and persists the previous app's rotated pair before revoking.
        let _lock = auth::lock_credentials(dir)?;
        let disk = auth::Credentials::load(dir)
            .map_err(|error| format!("cannot reload the previous credentials: {error}"))?;
        if disk.client_id != previous.client_id {
            return Err(
                "the stored credentials changed while connecting; not revoking the previous \
                 connection"
                    .to_owned(),
            );
        }
        let (stored, mut save_error) = gate
            .load_with_status(source.as_ref())
            .map_err(|error| format!("cannot load the previous credentials: {error}"))?;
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
            save_error = outcome.save_error;
        }
        if let Some(error) = save_error {
            return Err(format!(
                "the refreshed previous credentials could not be persisted; not revoking the \
                 previous connection: {error}"
            ));
        }
        *previous = auth::Credentials::load(dir).map_err(|error| {
            format!("cannot reload the persisted previous credentials: {error}")
        })?;
        Ok::<_, String>(credential.access_token)
    })?;
    let access = protocol::unhex::<32>(&access_token)
        .map_err(|_| "node token endpoint returned an invalid access token".to_owned())?;
    let client = Client::new(info.clone(), access)
        .map_err(|error| format!("cannot open the node client: {error}"))?;
    match runtime.block_on(client.revoke_self()) {
        Ok(_) => Ok(()),
        Err(ClientError::Api(api)) if api.status == 401 => Ok(()),
        Err(error) => Err(format!("node grant revocation failed: {error}")),
    }
}

/// Wait for owner approval and complete the connection. The caller exchanges
/// the returned single-use code at the local token endpoint.
pub async fn connect_async(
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
/// authorized it. Failure is reported but never blocks leaving `connect`.
async fn cancel_pending(client: &Client, connection_id: &str, request_secret: &str) {
    let request = ConnectionStatusRequest {
        connection_id: connection_id.to_owned(),
        request_secret: request_secret.to_owned(),
    };
    match tokio::time::timeout(CANCEL_DEADLINE, client.connect_cancel(&request)).await {
        Ok(Ok(response)) if response.get("cancelled").and_then(Value::as_bool) == Some(true) => {
            eprintln!("harmion-mcp: approval request cancelled");
        }
        Ok(Ok(_)) => {
            eprintln!("harmion-mcp: approval request was already handled; not cancelled");
        }
        Ok(Err(error)) => {
            eprintln!(
                "harmion-mcp: warning: could not cancel the approval request: {error}; it will expire automatically"
            );
        }
        Err(_) => {
            eprintln!(
                "harmion-mcp: warning: could not cancel the approval request in time; it will expire automatically"
            );
        }
    }
}

fn json_string(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("node response is missing string field {key:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer_with(edit: impl FnOnce(&mut OfferOptions)) -> ConnectionOffer {
        let mut options = OfferOptions::default();
        edit(&mut options);
        build_offer(&options).unwrap()
    }

    #[test]
    fn default_offer_grants_read_all_agent_write_and_call_all() {
        let offer = build_offer(&OfferOptions::default()).unwrap();
        assert_eq!(offer.version, 3);
        assert_eq!(offer.name, "harmion-mcp");
        assert_eq!(offer.grants.read, Some(FilterSpec::All));
        assert_eq!(
            offer.grants.write,
            Some(FilterSpec::Kinds {
                kinds: vec!["agent".to_owned()]
            })
        );
        assert_eq!(offer.grants.call_patterns, vec!["*".to_owned()]);
        assert!(offer.grants.provide_patterns.is_empty());
        assert!(offer.providers.is_empty());
        assert!(!offer.provider_replace);
    }

    #[test]
    fn read_only_omits_the_write_grant() {
        let offer = offer_with(|options| options.read_only = true);
        assert_eq!(offer.grants.write, None);
        assert_eq!(offer.grants.read, Some(FilterSpec::All));
    }

    #[test]
    fn read_kinds_are_split_from_the_cli_list() {
        let offer = offer_with(|options| {
            options.read = vec!["wiki".to_owned(), "mote".to_owned()];
        });
        assert_eq!(
            offer.grants.read,
            Some(FilterSpec::Kinds {
                kinds: vec!["wiki".to_owned(), "mote".to_owned()]
            })
        );
    }

    #[test]
    fn write_kinds_default_to_agent_and_accept_multiple_kinds() {
        let default = build_offer(&OfferOptions::default()).unwrap();
        assert_eq!(
            default.grants.write,
            Some(FilterSpec::Kinds {
                kinds: vec!["agent".to_owned()]
            })
        );
        let multiple = offer_with(|options| {
            options.write_kind = vec!["agent".to_owned(), "wiki".to_owned()];
        });
        assert_eq!(
            multiple.grants.write,
            Some(FilterSpec::Kinds {
                kinds: vec!["agent".to_owned(), "wiki".to_owned()]
            })
        );
    }

    #[test]
    fn call_patterns_are_configurable_and_can_be_disabled() {
        let scoped = offer_with(|options| {
            options.call_pattern = vec!["wiki/*".to_owned()];
        });
        assert_eq!(scoped.grants.call_patterns, vec!["wiki/*".to_owned()]);

        let disabled = offer_with(|options| options.no_interpreters = true);
        assert!(disabled.grants.call_patterns.is_empty());
        // The rest of the offer still validates with no call patterns.
        assert_eq!(disabled.grants.read, Some(FilterSpec::All));
    }

    #[test]
    fn name_is_configurable() {
        let offer = offer_with(|options| options.name = "custom-mcp".to_owned());
        assert_eq!(offer.name, "custom-mcp");
    }

    #[test]
    fn invalid_offers_are_rejected_before_contacting_the_node() {
        let options = OfferOptions {
            call_pattern: vec!["Bad Pattern".to_owned()],
            ..OfferOptions::default()
        };
        assert!(build_offer(&options).is_err());

        let options = OfferOptions {
            read: vec!["all".to_owned(), "wiki".to_owned()],
            ..OfferOptions::default()
        };
        assert!(build_offer(&options).is_err());

        let options = OfferOptions {
            write_kind: Vec::new(),
            ..OfferOptions::default()
        };
        assert!(build_offer(&options).is_err());
    }
}
