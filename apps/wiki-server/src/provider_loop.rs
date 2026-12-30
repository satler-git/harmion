//! Provider registration/attach loop for a node-backed Wiki server.
//!
//! Interpreter v2 uses dynamic registration (C case): on startup the Wiki
//! server registers each built-in Provider manifest with `interpreter-register`
//! and attaches every approved `(provider_id, manifest_digest)` over one shared
//! `/provider/v2/connect` WebSocket. A `pending` registration is rechecked with
//! bounded backoff until the owner approves it; a `revoked` or `grant_narrowed`
//! detach is logged and waited out instead of tight-looping.
//!
//! # Safety
//!
//! The loop uses only the OAuth credentials from `<node>/credentials.json`
//! through the shared refresh gate, prints neither access nor refresh tokens,
//! performs no App API writes to Harmion Content, and answers each invocation
//! from the already-loaded local snapshot.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use harmion_client::protocol::interpreter::{
    DetachReason, ProviderFailure, ProviderId, ProviderManifest, ProviderStatus,
    RPC_ALREADY_ATTACHED, RPC_DIGEST_MISMATCH, RPC_NOT_APPROVED, compute_manifest_digest,
    patterns_match, validate_provider_name,
};
use harmion_client::protocol::{self, ConnectionInfo};
use harmion_client::{
    Client, CredentialSource, Error as ClientError, ProviderClient, ProviderEvent, RefreshGate,
};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::sleep;

use crate::auth::{self, Credentials, FileCredentialSource};
use crate::error::RpcError;
use crate::provider::{self, NAMES, ProviderOutput};
use crate::store::State;

/// Provider registered by `connect` when `--provider-name` is omitted.
#[cfg(test)]
pub const DEFAULT_PROVIDER_NAME: &str = "wiki/outline";

/// First reconnect delay; doubled after each consecutive failure.
const RECONNECT_BASE_MILLIS: u64 = 100;
/// Reconnect delay never exceeds this value.
pub const MAX_RECONNECT_MILLIS: u64 = 30_000;
/// Pending-approval recheck base delay.
const PENDING_BASE_MILLIS: u64 = 250;
/// Pending-approval recheck never exceeds this value.
const MAX_PENDING_MILLIS: u64 = 5_000;
/// Wait before re-registering a Provider detached with `draining: false` or
/// superseded by another owner/session. Prevents reconnect loops from hammering
/// the node while the grant or tombstone still forbids the Provider.
const BLOCKED_RETRY_MILLIS: u64 = 30_000;
/// Provider failures are bounded by the interpreter contract.
const MAX_FAILURE_MESSAGE_BYTES: usize = 1024;

/// Build one v2 manifest for the integrated connection or dynamic registration.
///
/// Only the three names implemented by `provider::invoke` are accepted, so the
/// manifest cannot promise an operation this process cannot serve.
pub fn registration(name: &str) -> Result<ProviderManifest, String> {
    validate_provider_name(name)
        .map_err(|error| format!("invalid provider name {name:?}: {error}"))?;
    if !NAMES.contains(&name) {
        return Err(format!(
            "unsupported Wiki provider {name:?}; choose one of {}",
            NAMES.join(", ")
        ));
    }
    provider::manifest(name)
}

/// Resolve the connect-time provider choice. Registration requires a provide
/// grant; `--no-provide` therefore also suppresses the manifest, while
/// `--no-provider` only skips the manifest and keeps the requested patterns.
pub fn manifests_for_connect(
    provide: bool,
    no_provider: bool,
    provider_name: Option<&str>,
) -> Result<Vec<ProviderManifest>, String> {
    if !provide || no_provider {
        return Ok(Vec::new());
    }
    let names: Vec<&str> = match provider_name {
        Some(name) => vec![name],
        None => NAMES.to_vec(),
    };
    names.into_iter().map(registration).collect()
}

#[cfg(test)]
pub fn registration_for_connect(
    provide: bool,
    no_provider: bool,
    provider_name: Option<&str>,
) -> Result<Option<ProviderManifest>, String> {
    Ok(manifests_for_connect(provide, no_provider, provider_name)?
        .into_iter()
        .next())
}

/// Provider namespace patterns to request for this connection. All built-in
/// names are covered by `wiki/*` unless the caller requested explicit patterns
/// or a single provider name.
pub fn provide_patterns_for_connect(
    provide: bool,
    provider_name: Option<&str>,
    requested: &[String],
) -> Vec<String> {
    if !provide {
        return Vec::new();
    }
    if !requested.is_empty() {
        return requested.to_vec();
    }
    match provider_name {
        Some(name) => vec![name.to_owned()],
        None => vec!["wiki/*".to_owned()],
    }
}

/// Extract all persisted Provider bindings from a `connect-complete` response
/// and verify the node returned the requested names. No token is touched here.
pub fn completion_providers(
    completion: &Value,
    expected_names: &[String],
) -> Result<Vec<auth::ProviderBinding>, String> {
    let entries = completion
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| {
            completion
                .get("provider")
                .filter(|value| !value.is_null())
                .map(|value| vec![value.clone()])
        })
        .unwrap_or_default();
    let mut bindings = Vec::new();
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or("connect-complete returned a provider without name")?
            .to_owned();
        let id = entry
            .get("provider_id")
            .and_then(Value::as_str)
            .ok_or("connect-complete returned a provider without provider_id")?;
        protocol::unhex::<32>(id)
            .map_err(|_| "connect-complete returned an invalid provider_id".to_owned())?;
        if !expected_names.is_empty() && !expected_names.iter().any(|expected| expected == &name) {
            return Err(format!(
                "node registered provider {name:?}, expected one of {expected_names:?}"
            ));
        }
        bindings.push(auth::ProviderBinding {
            name,
            provider_id: id.to_owned(),
        });
    }
    Ok(bindings)
}

#[cfg(test)]
pub fn completion_provider_id(
    completion: &Value,
    expected_name: Option<&str>,
) -> Result<Option<ProviderId>, String> {
    let provider = match completion.get("provider") {
        None | Some(Value::Null) => return Ok(None),
        Some(provider) => provider,
    };
    let text = provider
        .get("provider_id")
        .and_then(Value::as_str)
        .ok_or("connect-complete returned a provider without provider_id")?;
    let bytes = protocol::unhex::<32>(text)
        .map_err(|_| "connect-complete returned an invalid provider_id".to_owned())?;
    if let Some(expected) = expected_name
        && let Some(name) = provider.get("name").and_then(Value::as_str)
        && name != expected
    {
        return Err(format!(
            "node registered provider {name:?}, expected {expected:?}"
        ));
    }
    Ok(Some(ProviderId(bytes)))
}

/// Run one invocation through the same implementation as local `provider_call`.
pub fn dispatch(
    state: &State,
    name: &str,
    input: &Value,
) -> Result<ProviderOutput, ProviderFailure> {
    provider::invoke(state, name, input).map_err(|error| provider_failure(&error))
}

fn provider_failure(error: &RpcError) -> ProviderFailure {
    let code = match error.code {
        400 => "invalid_input",
        404 => "not_found",
        409 => "conflict",
        413 => "too_large",
        500 => "internal",
        503 => "unavailable",
        _ => "provider_error",
    };
    ProviderFailure {
        code: code.to_owned(),
        message: bounded_message(&error.message),
        details: error.data.clone(),
    }
}

fn bounded_message(message: &str) -> String {
    if message.len() <= MAX_FAILURE_MESSAGE_BYTES {
        return message.to_owned();
    }
    let mut end = MAX_FAILURE_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message[..end].to_owned()
}

/// Bounded exponential backoff for reconnects. The delay is reset after a
/// successful attach, so a healthy connection that later closes retries quickly.
pub fn reconnect_delay(attempt: u32) -> Duration {
    let factor = 1u64 << attempt.min(9);
    Duration::from_millis(
        RECONNECT_BASE_MILLIS
            .saturating_mul(factor)
            .min(MAX_RECONNECT_MILLIS),
    )
}

fn pending_delay(attempt: u32) -> Duration {
    let factor = 1u64 << attempt.min(9);
    Duration::from_millis(
        PENDING_BASE_MILLIS
            .saturating_mul(factor)
            .min(MAX_PENDING_MILLIS),
    )
}

/// Load the granted provide patterns and start the single multiplexed Provider
/// loop on its own thread. A missing credential or no matching provide pattern
/// is not fatal for `serve`: the local JSON-RPC endpoint still works, and the
/// reason is printed for the operator. `stop` asks the loop to close its node
/// connection and return.
pub fn spawn(
    dir: PathBuf,
    state: Arc<Mutex<State>>,
    stop: watch::Receiver<bool>,
) -> Vec<thread::JoinHandle<()>> {
    let credentials = match Credentials::load(&dir) {
        Ok(credentials) => credentials,
        Err(error) => {
            eprintln!("provider: cannot load node credentials: {error}");
            return Vec::new();
        }
    };
    let patterns = credentials.provide_patterns();
    if patterns.is_empty() {
        eprintln!(
            "provider: the node grant has no provide_patterns; run `wiki-server connect --node {}` \
             with provider registration enabled to attach providers",
            dir.display()
        );
        return Vec::new();
    }
    let all = match provider::manifests() {
        Ok(manifests) => manifests,
        Err(error) => {
            eprintln!("provider: cannot build built-in manifests: {error}");
            return Vec::new();
        }
    };
    let manifests: Vec<ProviderManifest> = all
        .into_iter()
        .filter(|manifest| patterns_match(&patterns, &manifest.name))
        .collect();
    if manifests.is_empty() {
        eprintln!(
            "provider: no built-in Provider matches provide_patterns [{}]",
            patterns.join(", ")
        );
        return Vec::new();
    }
    let info = match auth::connection_info(&dir) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("provider: cannot read the node connection: {error}");
            return Vec::new();
        }
    };
    let source = auth::credential_source(&dir);
    let names = manifests
        .iter()
        .map(|manifest| manifest.name.clone())
        .collect::<Vec<_>>();
    eprintln!(
        "provider: starting multiplexed attach loop for {}",
        names.join(", ")
    );
    let handle = thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("provider: cannot build the attach runtime: {error}");
                return;
            }
        };
        runtime.block_on(
            ProviderLoop {
                dir,
                info,
                manifests,
                source,
                gate: auth::shared_refresh_gate(),
                state,
                stop,
            }
            .run(),
        );
    });
    vec![handle]
}

/// Ask the attach loop to stop and wait a bounded time for its close frames. A
/// loop still inside a network call is detached: the process is about to exit,
/// and the node expires the connection on its own.
pub fn shutdown(stop: watch::Sender<bool>, handles: Vec<thread::JoinHandle<()>>) {
    let _ = stop.send(true);
    if handles.is_empty() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    for handle in handles {
        while !handle.is_finished() {
            if Instant::now() >= deadline {
                eprintln!("provider: an attach loop did not stop; leaving it to process exit");
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = handle.join();
    }
}

struct ProviderLoop {
    dir: PathBuf,
    info: ConnectionInfo,
    manifests: Vec<ProviderManifest>,
    source: Arc<FileCredentialSource>,
    gate: RefreshGate,
    state: Arc<Mutex<State>>,
    stop: watch::Receiver<bool>,
}

/// Per-built-in-provider lifecycle state. The node remains the authority; this
/// only tracks when to re-register, re-attach, or wait out a detach.
struct ProviderState {
    manifest: ProviderManifest,
    provider_id: Option<ProviderId>,
    digest: Option<String>,
    status: Option<ProviderStatus>,
    attached_digest: Option<String>,
    reconcile_at: Option<Instant>,
    attach_retry_at: Option<Instant>,
    hold_until: Option<Instant>,
    /// Set when this process must stop serving the Provider until it is
    /// restarted: its local manifest no longer matches the node's active
    /// generation, or another session took the Provider over.
    halted: bool,
    attempts: u32,
}

impl ProviderState {
    fn new(manifest: ProviderManifest) -> Self {
        Self {
            manifest,
            provider_id: None,
            digest: None,
            status: None,
            attached_digest: None,
            reconcile_at: Some(Instant::now()),
            attach_retry_at: None,
            hold_until: None,
            halted: false,
            attempts: 0,
        }
    }

    fn needs_reconcile(&self, now: Instant) -> bool {
        if self.halted {
            return false;
        }
        if self.hold_until.is_some_and(|until| now < until) {
            return false;
        }
        self.reconcile_at.is_some_and(|at| now >= at)
    }

    fn wants_attach(&self, now: Instant) -> Option<(ProviderId, String)> {
        if self.halted {
            return None;
        }
        if self.hold_until.is_some_and(|until| now < until) {
            return None;
        }
        if self.attach_retry_at.is_some_and(|at| now < at) {
            return None;
        }
        if self.status != Some(ProviderStatus::Approved) {
            return None;
        }
        let provider_id = self.provider_id?;
        let digest = self.digest.as_ref()?;
        if self.attached_digest.as_deref() == Some(digest.as_str()) {
            return None;
        }
        Some((provider_id, digest.clone()))
    }

    fn next_wake(&self, now: Instant) -> Option<Instant> {
        if self.halted {
            return None;
        }
        let mut next: Option<Instant> = None;
        for candidate in [self.reconcile_at, self.attach_retry_at, self.hold_until]
            .into_iter()
            .flatten()
        {
            if candidate > now {
                next = Some(next.map_or(candidate, |current| current.min(candidate)));
            }
        }
        next
    }

    /// Stop reconciling and attaching this Provider until `wiki-server` is
    /// restarted. Used when re-attaching would misrepresent the local
    /// implementation or fight the session that already owns the Provider.
    fn halt(&mut self) {
        self.halted = true;
        self.status = None;
        self.digest = None;
        self.attached_digest = None;
        self.reconcile_at = None;
        self.attach_retry_at = None;
        self.hold_until = None;
    }
}

enum SessionEnd {
    Stopped,
    Connection(ClientError),
}

impl ProviderLoop {
    async fn run(self) {
        let mut providers = self
            .manifests
            .iter()
            .cloned()
            .map(ProviderState::new)
            .collect::<Vec<_>>();
        let app = match self.app_client() {
            Ok(client) => client,
            Err(message) => {
                eprintln!("provider: {message}");
                return;
            }
        };
        let mut client: Option<ProviderClient> = None;
        let mut failures = 0u32;
        loop {
            if *self.stop.borrow() {
                if let Some(mut active) = client.take() {
                    let _ = active.close().await;
                }
                return;
            }
            if providers
                .iter()
                .any(|provider| provider.needs_reconcile(Instant::now()))
            {
                self.reconcile_registrations(&app, &mut providers).await;
            }
            let wants_any = providers
                .iter()
                .any(|provider| provider.wants_attach(Instant::now()).is_some());
            if !wants_any {
                if let Some(mut active) = client.take() {
                    let _ = active.close().await;
                }
                let delay = providers
                    .iter()
                    .filter_map(|provider| provider.next_wake(Instant::now()))
                    .min()
                    .map(|at| at.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::from_secs(5))
                    .clamp(Duration::from_millis(1), Duration::from_secs(30));
                if !self.wait_stop(delay).await {
                    return;
                }
                continue;
            }
            if client.is_none() {
                match self.connect_client().await {
                    Ok(connected) => {
                        failures = 0;
                        client = Some(connected);
                    }
                    Err(message) => {
                        eprintln!("provider: {message}");
                        failures = failures.saturating_add(1);
                        let delay = reconnect_delay(failures);
                        eprintln!("provider: reconnecting in {delay:?}");
                        if !self.wait_stop(delay).await {
                            return;
                        }
                        continue;
                    }
                }
            }
            let mut active = client.take().expect("provider client is connected");
            let end = self.serve_session(&mut active, &app, &mut providers).await;
            match end {
                SessionEnd::Stopped => {
                    let _ = active.close().await;
                    return;
                }
                SessionEnd::Connection(error) => {
                    eprintln!("provider: connection ended: {error}");
                    match active
                        .reconnect_with_shared_refresh(self.source.as_ref())
                        .await
                    {
                        Ok(()) => {
                            failures = 0;
                            // The reconnected client already re-attached its tracked
                            // set; clear local tracking so duplicate attaches are
                            // treated as `already attached` and rejected ones surface.
                            for provider in &mut providers {
                                provider.attached_digest = None;
                            }
                            client = Some(active);
                        }
                        Err(reconnect_error) => {
                            eprintln!("provider: reconnect failed: {reconnect_error}");
                            failures = failures.saturating_add(1);
                            if matches!(reconnect_error, ClientError::ProviderAttachRejected { .. })
                            {
                                for provider in &mut providers {
                                    if provider.halted {
                                        continue;
                                    }
                                    provider.attached_digest = None;
                                    provider.status = None;
                                    provider.digest = None;
                                    provider.reconcile_at = Some(Instant::now());
                                }
                            }
                            let delay = reconnect_delay(failures);
                            eprintln!("provider: reconnecting in {delay:?}");
                            if !self.wait_stop(delay).await {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    fn app_client(&self) -> Result<Client, String> {
        let source: Arc<dyn CredentialSource> = self.source.clone();
        Client::from_source(self.info.clone(), source, self.gate.clone())
            .map_err(|error| format!("cannot build the node client: {error}"))
    }

    /// Resolve an access token through the shared gate, proactively refreshing
    /// only when the stored credential is at or inside the refresh skew. A
    /// rotated pair kept in memory after a failed save is preferred by the gate.
    async fn access_token(&self) -> Result<[u8; 32], String> {
        let disk = Credentials::load(&self.dir)?;
        let now = auth::now_seconds();
        // Hold the cross-process credential lock only when a refresh may be
        // needed, so a rotation by another `wiki-server` process is adopted
        // instead of presenting a consumed refresh token.
        let _lock = if disk.needs_refresh(now) {
            Some(auth::lock_credentials(&self.dir)?)
        } else {
            None
        };
        let stored = self.gate.load(self.source.as_ref()).map_err(|_| {
            "cannot load node credentials through the shared refresh gate".to_owned()
        })?;
        if disk.needs_refresh(now) && stored.access_token == disk.access_token {
            let token_client = Client::anonymous(self.info.clone())
                .map_err(|error| format!("cannot open the node token endpoint: {error}"))?;
            let outcome = self
                .gate
                .resolve_after_unauthorized(
                    &stored.access_token,
                    self.source.as_ref(),
                    &token_client,
                )
                .await
                .map_err(|error| auth::refresh_failure_message(&self.dir, &error))?;
            if outcome.save_error.is_some() {
                eprintln!(
                    "provider: warning: refreshed credentials could not be saved; keeping them in memory"
                );
            }
            return protocol::unhex::<32>(&outcome.credential.access_token)
                .map_err(|_| "node token endpoint returned an invalid access token".to_owned());
        }
        protocol::unhex::<32>(&stored.access_token)
            .map_err(|_| "credentials contain an invalid access token".to_owned())
    }

    async fn connect_client(&self) -> Result<ProviderClient, String> {
        let mut gate_entries = 0u8;
        let mut actual_refresh = false;
        loop {
            let access = self.access_token().await?;
            match ProviderClient::connect(self.info.clone(), access).await {
                Ok(client) => return Ok(client),
                Err(ClientError::Api(api)) if api.status == 401 => {
                    if actual_refresh || gate_entries >= 2 {
                        return Err(
                            "provider websocket was rejected with 401 after the shared refresh gate"
                                .to_owned(),
                        );
                    }
                    gate_entries += 1;
                    let _lock = auth::lock_credentials(&self.dir)?;
                    let token_client = Client::anonymous(self.info.clone())
                        .map_err(|error| format!("cannot open the node token endpoint: {error}"))?;
                    let failed = protocol::hex(&access);
                    let outcome = self
                        .gate
                        .resolve_after_unauthorized(&failed, self.source.as_ref(), &token_client)
                        .await
                        .map_err(|error| auth::refresh_failure_message(&self.dir, &error))?;
                    if outcome.refreshed {
                        actual_refresh = true;
                    }
                    if outcome.save_error.is_some() {
                        eprintln!(
                            "provider: warning: refreshed credentials could not be saved; keeping them in memory"
                        );
                    }
                }
                Err(error) => return Err(format!("attach failed: {error}")),
            }
        }
    }

    async fn reconcile_registrations(&self, app: &Client, providers: &mut [ProviderState]) {
        for state in providers.iter_mut() {
            if !state.needs_reconcile(Instant::now()) {
                continue;
            }
            match app.interpreter_register(&state.manifest).await {
                Ok(response) => {
                    state.provider_id = Some(response.provider_id);
                    state.digest = Some(response.manifest_digest.clone());
                    state.status = Some(response.status);
                    state.reconcile_at = None;
                    match response.status {
                        ProviderStatus::Approved => {
                            state.attempts = 0;
                            state.attach_retry_at = None;
                            eprintln!(
                                "provider: registered {} ({} {})",
                                state.manifest.name,
                                protocol::hex(&response.provider_id.0),
                                response.manifest_digest
                            );
                        }
                        ProviderStatus::Pending => {
                            let delay = pending_delay(state.attempts);
                            state.attempts = state.attempts.saturating_add(1);
                            state.reconcile_at = Some(Instant::now() + delay);
                            eprintln!(
                                "provider: {} is pending owner approval; rechecking in {delay:?}",
                                state.manifest.name
                            );
                        }
                        other => {
                            let delay = pending_delay(state.attempts);
                            state.attempts = state.attempts.saturating_add(1);
                            state.reconcile_at = Some(Instant::now() + delay);
                            eprintln!(
                                "provider: {} registration is {}; rechecking in {delay:?}",
                                state.manifest.name,
                                other.as_str()
                            );
                        }
                    }
                }
                Err(error) => {
                    state.attempts = state.attempts.saturating_add(1);
                    if error.is_status(403) {
                        let delay = reconnect_delay(state.attempts)
                            .max(Duration::from_millis(BLOCKED_RETRY_MILLIS));
                        state.reconcile_at = Some(Instant::now() + delay);
                        eprintln!(
                            "provider: registration of {} is forbidden (provide_patterns or reads \
                             mismatch); waiting {delay:?} before rechecking",
                            state.manifest.name
                        );
                    } else if error.is_status(401) {
                        let delay = Duration::from_millis(BLOCKED_RETRY_MILLIS);
                        state.reconcile_at = Some(Instant::now() + delay);
                        eprintln!(
                            "provider: registration of {} was rejected with 401; run \
                             `wiki-server connect` again (waiting {delay:?})",
                            state.manifest.name
                        );
                    } else {
                        let delay = reconnect_delay(state.attempts);
                        state.reconcile_at = Some(Instant::now() + delay);
                        eprintln!(
                            "provider: registration of {} failed: {error}; retrying in {delay:?}",
                            state.manifest.name
                        );
                    }
                }
            }
        }
    }

    async fn attach_wanted(
        &self,
        client: &mut ProviderClient,
        providers: &mut [ProviderState],
    ) -> Result<(), ClientError> {
        let now = Instant::now();
        for state in providers.iter_mut() {
            let Some((provider_id, digest)) = state.wants_attach(now) else {
                continue;
            };
            match client.attach(provider_id, &digest).await {
                Ok(_) => {
                    state.attached_digest = Some(digest);
                    state.attempts = 0;
                    state.attach_retry_at = None;
                    eprintln!(
                        "provider: attached {} ({})",
                        state.manifest.name,
                        protocol::hex(&provider_id.0)
                    );
                }
                Err(ClientError::ProviderAttachRejected { code })
                    if code == RPC_ALREADY_ATTACHED =>
                {
                    state.attached_digest = Some(digest);
                    state.attempts = 0;
                    state.attach_retry_at = None;
                }
                Err(ClientError::ProviderAttachRejected { code })
                    if code == RPC_DIGEST_MISMATCH =>
                {
                    eprintln!(
                        "provider: manifest_digest mismatch attaching {}; refreshing registration",
                        state.manifest.name
                    );
                    state.attached_digest = None;
                    state.status = None;
                    state.digest = None;
                    state.reconcile_at = Some(Instant::now());
                }
                Err(ClientError::ProviderAttachRejected { code }) if code == RPC_NOT_APPROVED => {
                    eprintln!(
                        "provider: {} is not approved for attach; waiting for owner approval",
                        state.manifest.name
                    );
                    state.attached_digest = None;
                    state.status = Some(ProviderStatus::Pending);
                    let delay = pending_delay(state.attempts);
                    state.attempts = state.attempts.saturating_add(1);
                    state.reconcile_at = Some(Instant::now() + delay);
                }
                Err(error) if error.is_status(401) => return Err(error),
                Err(error) => {
                    eprintln!(
                        "provider: attach failed for {}: {error}",
                        state.manifest.name
                    );
                    state.attempts = state.attempts.saturating_add(1);
                    state.attach_retry_at = Some(Instant::now() + reconnect_delay(state.attempts));
                }
            }
        }
        Ok(())
    }

    async fn serve_session(
        &self,
        client: &mut ProviderClient,
        app: &Client,
        providers: &mut [ProviderState],
    ) -> SessionEnd {
        loop {
            if *self.stop.borrow() {
                return SessionEnd::Stopped;
            }
            if providers
                .iter()
                .any(|provider| provider.needs_reconcile(Instant::now()))
            {
                self.reconcile_registrations(app, providers).await;
            }
            if let Err(error) = self.attach_wanted(client, providers).await {
                return SessionEnd::Connection(error);
            }
            let now = Instant::now();
            let sleep_for = providers
                .iter()
                .filter_map(|provider| provider.next_wake(now))
                .min()
                .map(|at| at.saturating_duration_since(now))
                .unwrap_or(Duration::from_secs(3600));
            let mut stop = self.stop.clone();
            tokio::select! {
                biased;
                _ = stop.changed() => {
                    if *stop.borrow() {
                        return SessionEnd::Stopped;
                    }
                }
                _ = sleep(sleep_for.max(Duration::from_millis(1))) => {}
                event = client.next() => {
                    match event {
                        Ok(ProviderEvent::Invocation { call_id, params }) => {
                            // Built-in providers evaluate directly against the
                            // current local snapshot on every call; there is no
                            // memoization cache, so `no_cache` is already satisfied.
                            let outcome = {
                                let state = self.state.lock().expect("state lock");
                                dispatch(&state, &params.name, &params.input)
                            };
                            let sent = match outcome {
                                Ok(output) => {
                                    let displays = output.displays();
                                    let partial = output.partial;
                                    let watermark = output.watermark.clone();
                                    client
                                        .succeed_with(
                                            call_id,
                                            output.data,
                                            displays,
                                            partial,
                                            watermark,
                                        )
                                        .await
                                }
                                Err(failure) => client.fail(call_id, failure).await,
                            };
                            if let Err(error) = sent {
                                eprintln!(
                                    "provider: could not send the result for {}: {error}",
                                    params.name
                                );
                                if error.is_status(401) {
                                    return SessionEnd::Connection(error);
                                }
                            }
                        }
                        Ok(ProviderEvent::Cancel { call_id }) => {
                            // Wiki providers are synchronous snapshot reads, so no
                            // partial result is left to cancel by the time the next
                            // event is read. Consume the notification explicitly so
                            // a later reconnection never replays canceled work.
                            eprintln!(
                                "provider: cancellation received for {}",
                                protocol::hex(&call_id.0)
                            );
                        }
                        Ok(ProviderEvent::Detached {
                            provider_id,
                            manifest_digest,
                            reason,
                            draining,
                        }) => {
                            self.handle_detached(
                                app,
                                providers,
                                provider_id,
                                manifest_digest,
                                reason,
                                draining,
                            )
                            .await;
                        }
                        Ok(ProviderEvent::Closed) => {
                            return SessionEnd::Connection(ClientError::Transport);
                        }
                        Err(error) => return SessionEnd::Connection(error),
                    }
                }
            }
        }
    }

    async fn handle_detached(
        &self,
        app: &Client,
        providers: &mut [ProviderState],
        provider_id: ProviderId,
        manifest_digest: String,
        reason: DetachReason,
        draining: bool,
    ) {
        let Some(state) = providers
            .iter_mut()
            .find(|provider| provider.provider_id == Some(provider_id))
        else {
            eprintln!(
                "provider: detached unknown provider {} ({manifest_digest})",
                protocol::hex(&provider_id.0)
            );
            return;
        };
        if state.attached_digest.as_deref() == Some(manifest_digest.as_str()) {
            state.attached_digest = None;
        }
        eprintln!(
            "provider: detached {} ({}) reason={} draining={draining}",
            state.manifest.name,
            protocol::hex(&provider_id.0),
            reason.as_str()
        );
        if reason == DetachReason::ManifestUpdated {
            // The node has already promoted a new generation; fetch its digest
            // and re-attach on this same connection while in-flight calls drain.
            // Only attach with the digest computed from this process's own
            // manifest: an outdated implementation must not claim the new
            // generation's digest.
            let local_digest = match compute_manifest_digest(&state.manifest) {
                Ok(digest) => digest,
                Err(error) => {
                    eprintln!(
                        "provider: cannot compute the local manifest digest for {}: {error}; \
                         stopping this Provider until wiki-server is restarted",
                        state.manifest.name
                    );
                    state.halt();
                    return;
                }
            };
            match app.interpreter_describe_provider(provider_id).await {
                Ok(description) if description.manifest_digest != local_digest => {
                    eprintln!(
                        "provider: refusing to attach {} as manifest_digest {}; this process \
                         serves local manifest_digest {}; stopping this Provider until \
                         wiki-server is restarted",
                        state.manifest.name, description.manifest_digest, local_digest
                    );
                    state.halt();
                }
                Ok(description) if description.status == ProviderStatus::Approved => {
                    state.status = Some(description.status);
                    state.digest = Some(local_digest);
                    state.attached_digest = None;
                    state.attempts = 0;
                    state.attach_retry_at = None;
                    state.reconcile_at = None;
                }
                Ok(description) => {
                    state.status = Some(description.status);
                    state.digest = Some(local_digest);
                    state.attached_digest = None;
                    state.attempts = state.attempts.saturating_add(1);
                    state.reconcile_at = Some(Instant::now() + pending_delay(state.attempts));
                }
                Err(error) => {
                    eprintln!(
                        "provider: describe after manifest_updated failed for {}: {error}",
                        state.manifest.name
                    );
                    state.status = None;
                    state.digest = None;
                    state.attached_digest = None;
                    state.attempts = state.attempts.saturating_add(1);
                    state.reconcile_at = Some(Instant::now() + reconnect_delay(state.attempts));
                }
            }
            return;
        }
        if reason == DetachReason::ReplacedByNewSession {
            // Another session owns the Provider now. Retrying after any delay
            // would steal the session back from it, so stop until an explicit
            // restart of this process.
            eprintln!(
                "provider: {} ({}) was replaced by a new session; not reattaching until \
                 wiki-server is restarted",
                state.manifest.name,
                protocol::hex(&provider_id.0)
            );
            state.halt();
            return;
        }
        // `revoked`, `grant_narrowed`, `unregistered` and `superseded` must not
        // be answered with an immediate reconnect loop. Log the reason and wait
        // before rechecking the grant or tombstone state.
        state.status = None;
        state.digest = None;
        state.attached_digest = None;
        state.attempts = state.attempts.saturating_add(1);
        let until = Instant::now() + Duration::from_millis(BLOCKED_RETRY_MILLIS);
        state.hold_until = Some(until);
        state.reconcile_at = Some(until);
        eprintln!(
            "provider: waiting {:?} before rechecking {} after {}",
            Duration::from_millis(BLOCKED_RETRY_MILLIS),
            state.manifest.name,
            reason.as_str()
        );
    }

    async fn wait_stop(&self, delay: Duration) -> bool {
        if *self.stop.borrow() {
            return false;
        }
        let mut stop = self.stop.clone();
        tokio::select! {
            _ = sleep(delay) => !*self.stop.borrow(),
            _ = stop.changed() => !*self.stop.borrow(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::protocol::interpreter::CONTRACT_VERSION;
    use serde_json::json;

    #[test]
    fn manifest_defaults_to_outline_and_rejects_unknown_names() {
        let outline = registration(DEFAULT_PROVIDER_NAME).unwrap();
        assert_eq!(outline.name, "wiki/outline");
        assert_eq!(outline.contract_version, CONTRACT_VERSION);
        assert!(outline.input_schema.is_object());
        assert!(outline.output_schema.is_object());
        assert_eq!(outline.reads, ["wiki"]);
        assert_eq!(outline.max_concurrency, Some(8));
        assert!(
            outline
                .examples
                .as_ref()
                .is_some_and(|items| !items.is_empty())
        );

        let transclude = registration("wiki/transclude").unwrap();
        assert_eq!(transclude.input_schema["properties"]["depth"]["maximum"], 3);
        assert!(
            registration("wiki/nope")
                .unwrap_err()
                .contains("unsupported Wiki provider")
        );
        assert!(registration("../escape").is_err());
    }

    #[test]
    fn connect_choice_keeps_all_three_names_and_the_registered_name() {
        let registration = registration_for_connect(true, false, Some("wiki/transclude")).unwrap();
        let name = registration.as_ref().map(|manifest| manifest.name.as_str());
        assert_eq!(
            manifests_for_connect(true, false, None)
                .unwrap()
                .into_iter()
                .map(|manifest| manifest.name)
                .collect::<Vec<_>>(),
            NAMES.map(str::to_owned).to_vec()
        );
        assert_eq!(
            provide_patterns_for_connect(true, name, &[]),
            ["wiki/transclude"]
        );
        assert_eq!(
            provide_patterns_for_connect(true, name, &["wiki/*".to_owned()]),
            ["wiki/*"]
        );
        assert_eq!(
            provide_patterns_for_connect(false, None, &[]),
            Vec::<String>::new()
        );

        assert_eq!(
            manifests_for_connect(true, false, Some("wiki/outline"))
                .unwrap()
                .len(),
            1
        );
        assert!(
            registration_for_connect(false, false, None)
                .unwrap()
                .is_none()
        );
        assert!(
            registration_for_connect(true, true, Some("wiki/outline"))
                .unwrap()
                .is_none()
        );
        assert!(registration_for_connect(true, false, Some("wiki/nope")).is_err());
    }

    #[test]
    fn websocket_dispatch_matches_local_provider_call() {
        let state = State::fixture_state();
        for (name, input) in [
            (
                "wiki/links",
                json!({"id": "p-home", "include": ["outgoing"], "limit": 5}),
            ),
            ("wiki/outline", json!({"id": "p-home"})),
            ("wiki/transclude", json!({"id": "p-home", "depth": 2})),
        ] {
            assert!(NAMES.contains(&name));
            let local = provider::call(&state, name, &input).unwrap();
            let attached = dispatch(&state, name, &input).unwrap();
            assert_eq!(local["data"], attached.data, "{name} data drifted");
            assert_eq!(local["display"], attached.display, "{name} display drifted");
            assert_eq!(
                local["media_type"], attached.media_type,
                "{name} media type drifted"
            );
            assert_eq!(local["partial"], attached.partial, "{name} partial drifted");
            assert_eq!(
                local["watermark"],
                serde_json::to_value(&attached.watermark).unwrap(),
                "{name} watermark drifted"
            );
            assert_eq!(
                local["displays"],
                serde_json::to_value(attached.displays()).unwrap(),
                "{name} displays drifted"
            );
        }
    }

    #[test]
    fn dispatch_turns_local_errors_into_provider_failures() {
        let state = State::fixture_state();
        let unknown = dispatch(&state, "wiki/nope", &json!({"id": "p-home"})).unwrap_err();
        assert_eq!(unknown.code, "not_found");
        assert!(unknown.message.contains("unknown Wiki provider"));
        let retired = dispatch(&state, "wiki/backlinks", &json!({"id": "p-home"})).unwrap_err();
        assert_eq!(retired.code, "not_found");

        let missing_id = dispatch(&state, "wiki/outline", &json!({})).unwrap_err();
        assert_eq!(missing_id.code, "invalid_input");
        assert!(missing_id.message.contains("id"));

        for (name, input) in [
            ("wiki/links", json!({"id": "p-home", "bogus": true})),
            ("wiki/outline", json!({"id": "p-home", "bogus": true})),
            ("wiki/transclude", json!({"id": "p-home", "bogus": true})),
            ("wiki/transclude", json!({"id": "p-home", "depth": 0})),
            ("wiki/transclude", json!({"id": "p-home", "depth": 4})),
            ("wiki/links", json!({"id": "p-home", "include": []})),
            ("wiki/links", json!({"id": "p-home", "include": ["nope"]})),
            ("wiki/links", json!({"id": "p-home", "limit": 0})),
            ("wiki/links", json!({"id": "p-home", "limit": 201})),
        ] {
            let failure = dispatch(&state, name, &input).unwrap_err();
            assert_eq!(failure.code, "invalid_input", "{name} {input}: {failure:?}");
        }
    }

    #[test]
    fn completion_extracts_and_checks_the_provider_id() {
        let id = "11".repeat(32);
        let completion = json!({
            "provider": {"provider_id": id, "name": "wiki/outline"}
        });
        assert_eq!(
            completion_provider_id(&completion, Some("wiki/outline"))
                .unwrap()
                .unwrap(),
            ProviderId([0x11; 32])
        );
        assert!(
            completion_provider_id(&completion, Some("wiki/links"))
                .unwrap_err()
                .contains("expected")
        );
        assert!(
            completion_provider_id(&json!({"provider": null}), None)
                .unwrap()
                .is_none()
        );
        assert!(completion_provider_id(&json!({}), None).unwrap().is_none());
        assert!(completion_provider_id(&json!({"provider": {}}), None).is_err());
    }

    #[test]
    fn connect_defaults_to_all_three_manifests() {
        let names = manifests_for_connect(true, false, None)
            .unwrap()
            .into_iter()
            .map(|manifest| manifest.name)
            .collect::<Vec<_>>();
        assert_eq!(names, NAMES.map(str::to_owned).to_vec());
        assert_eq!(
            manifests_for_connect(true, false, Some("wiki/transclude"))
                .unwrap()
                .len(),
            1
        );
        assert!(
            manifests_for_connect(false, false, None)
                .unwrap()
                .is_empty()
        );
        assert!(manifests_for_connect(true, true, None).unwrap().is_empty());
    }

    #[test]
    fn completion_returns_every_provider() {
        let completion = json!({
            "providers": [
                {"provider_id": "11".repeat(32), "name": "wiki/links"},
                {"provider_id": "22".repeat(32), "name": "wiki/outline"},
                {"provider_id": "33".repeat(32), "name": "wiki/transclude"}
            ]
        });
        let expected = NAMES.map(str::to_owned).to_vec();
        let bindings = completion_providers(&completion, &expected).unwrap();
        assert_eq!(bindings.len(), 3);
        assert_eq!(bindings[1].name, "wiki/outline");
        assert_eq!(bindings[2].provider_id, "33".repeat(32));
        let legacy = json!({"provider": {"provider_id": "44".repeat(32), "name": "wiki/outline"}});
        assert_eq!(completion_providers(&legacy, &[]).unwrap().len(), 1);
        assert!(completion_providers(&json!({}), &[]).unwrap().is_empty());
    }

    #[test]
    fn reconnect_delay_is_exponential_and_bounded() {
        assert_eq!(reconnect_delay(0), Duration::from_millis(100));
        assert_eq!(reconnect_delay(1), Duration::from_millis(200));
        assert_eq!(reconnect_delay(2), Duration::from_millis(400));
        assert_eq!(
            reconnect_delay(9),
            Duration::from_millis(MAX_RECONNECT_MILLIS)
        );
        assert_eq!(
            reconnect_delay(u32::MAX),
            Duration::from_millis(MAX_RECONNECT_MILLIS)
        );
    }

    #[test]
    fn provider_state_waits_out_blocked_detaches_and_retries_pending() {
        let manifest = registration("wiki/outline").unwrap();
        let mut state = ProviderState::new(manifest);
        let now = Instant::now();
        assert!(state.needs_reconcile(now));
        assert!(state.wants_attach(now).is_none());

        state.provider_id = Some(ProviderId([0x11; 32]));
        state.digest = Some("aa".repeat(32));
        state.status = Some(ProviderStatus::Approved);
        state.reconcile_at = None;
        assert_eq!(
            state.wants_attach(now).map(|(_, digest)| digest),
            Some("aa".repeat(32))
        );

        state.status = Some(ProviderStatus::Pending);
        state.reconcile_at = Some(now + Duration::from_secs(1));
        assert!(!state.needs_reconcile(now));
        assert!(state.needs_reconcile(now + Duration::from_secs(2)));

        let until = now + Duration::from_secs(30);
        state.status = Some(ProviderStatus::Approved);
        state.hold_until = Some(until);
        state.reconcile_at = Some(until);
        assert!(state.wants_attach(now).is_none());
        assert!(!state.needs_reconcile(now));
        assert_eq!(state.next_wake(now), Some(until));
    }

    #[test]
    fn provider_reads_rotated_credentials_from_disk_without_refreshing() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "harmion-wiki-provider-refresh-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let token = |byte: u8| format!("{byte:02x}").repeat(32);
        let fresh = Credentials {
            version: 1,
            client_id: token(0xaa),
            access_token: token(0x11),
            refresh_token: token(0x12),
            expires_at: auth::now_seconds() + 3600,
            scope: "read:kind:d2lraQ provide:Ki8".to_owned(),
            provider_id: None,
            providers: Vec::new(),
        };
        fresh.save(&dir).unwrap();

        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let provider = ProviderLoop {
            dir: dir.clone(),
            info: ConnectionInfo {
                version: 1,
                cluster_id: "00".repeat(32),
                node_id: "00".repeat(32),
                socket: Some("/nonexistent/harmion.sock".to_owned()),
                endpoint: None,
                certificate: None,
            },
            manifests: Vec::new(),
            source: auth::credential_source(&dir),
            gate: RefreshGate::new(),
            state: Arc::new(Mutex::new(State::fixture_state())),
            stop: stop_rx,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // The fresh access token is read from disk without any token endpoint
        // call (the socket path does not exist).
        let access = runtime.block_on(provider.access_token()).unwrap();
        assert_eq!(access, fresh.access_bytes().unwrap());

        let _ = stop;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replaced_by_new_session_does_not_reattach_or_reconcile() {
        let manifest = registration("wiki/outline").unwrap();
        let digest = compute_manifest_digest(&manifest).unwrap();
        let provider_id = ProviderId([0x11; 32]);
        let mut state = ProviderState::new(manifest);
        state.provider_id = Some(provider_id);
        state.digest = Some(digest.clone());
        state.status = Some(ProviderStatus::Approved);
        state.attached_digest = Some(digest.clone());
        state.reconcile_at = None;

        let info = ConnectionInfo {
            version: 2,
            cluster_id: "aa".repeat(32),
            node_id: "bb".repeat(32),
            socket: Some("/nonexistent/harmion.sock".to_owned()),
            endpoint: None,
            certificate: None,
        };
        let app = Client::anonymous(info.clone()).unwrap();
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let provider = ProviderLoop {
            dir: PathBuf::new(),
            info,
            manifests: Vec::new(),
            source: auth::credential_source(std::path::Path::new("")),
            gate: RefreshGate::new(),
            state: Arc::new(Mutex::new(State::fixture_state())),
            stop: stop_rx,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut providers = vec![state];
        runtime.block_on(provider.handle_detached(
            &app,
            &mut providers,
            provider_id,
            digest,
            DetachReason::ReplacedByNewSession,
            true,
        ));
        let state = &providers[0];
        assert!(state.halted);
        let later = Instant::now() + Duration::from_secs(24 * 3600);
        assert!(
            !state.needs_reconcile(later),
            "a provider replaced by another session must not re-register automatically"
        );
        assert!(
            state.wants_attach(later).is_none(),
            "a provider replaced by another session must not attach again automatically"
        );

        let _ = stop;
    }
}
