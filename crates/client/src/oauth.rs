//! Local token endpoint client and the process-wide refresh gate.
//!
//! The token endpoint uses the node's App API transport; the authorization code
//! or refresh token is the proof. Token values never enter diagnostics.
//!
//! Refresh tokens rotate on every use and the node treats a consumed token
//! presented after the replay grace window as theft, revoking the whole token
//! family. Every component that may refresh (App API calls, subscriptions and
//! Provider WebSocket reconnects) therefore shares one [`RefreshGate`]: inside
//! the gate the latest stored credentials are reloaded first, and an
//! `oauth-token` refresh runs only when the reloaded access token is still the
//! one that failed.

use crate::{Client, Error, protocol};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use protocol::connect::{TokenRequest, TokenResponse};
use protocol::{FilterSpec, GrantSpec};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, Condvar, Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex as TokioMutex;

/// Rotated token pair returned by the local token endpoint.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub scope: String,
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("expires_in", &self.expires_in)
            .field("scope", &self.scope)
            .finish()
    }
}

/// The stored rotating credential pair for one OAuth client.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredCredential {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
}

impl fmt::Debug for StoredCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredential")
            .field("client_id", &self.client_id)
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .finish()
    }
}

/// Cross-process lock held for one reload/refresh/save sequence.
///
/// Implementations release the lock on drop. File-backed sources use an
/// owner-only lock file next to the credential file.
pub trait CredentialLock: Send {}

impl CredentialLock for std::fs::File {}

/// Boxed future returned by [`CredentialSource::lock`].
pub type CredentialLockFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Box<dyn CredentialLock>, Error>> + Send + 'a>>;

struct NoopCredentialLock;
impl CredentialLock for NoopCredentialLock {}

/// Supplies the latest persisted credentials and stores rotated ones.
///
/// Implementations read from disk (or a host callback) on every `load`, so a
/// component that waited on the refresh gate sees a rotation performed by
/// another component. `save` validates under the same cross-process lock that
/// the stored `client_id` and consumed refresh token still match `expected`;
/// a `connect` replacement therefore cannot be overwritten by an old refresh.
pub trait CredentialSource: Send + Sync {
    fn load(&self) -> Result<StoredCredential, Error>;
    /// Persist the rotated token pair. Called before the new access token is
    /// used for any request, so a crash cannot lose the new refresh token.
    fn save(&self, expected: &StoredCredential, tokens: &OAuthTokens) -> Result<(), Error>;
    /// Acquire the cross-process lock for an async reload/refresh/save
    /// sequence without blocking a runtime worker thread.
    fn lock(&self) -> CredentialLockFuture<'_> {
        Box::pin(async move { self.lock_sync() })
    }
    /// Synchronous lock acquisition used by `load`'s rare pending-save retry.
    fn lock_sync(&self) -> Result<Box<dyn CredentialLock>, Error> {
        Ok(Box::new(NoopCredentialLock))
    }
    /// Durably record that this refresh token may have been consumed by the
    /// node, so it must not be presented again. Called after an ambiguous
    /// post-send failure or a failed save of a rotated pair.
    fn mark_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
        let _ = credential;
        Ok(())
    }
    /// Remove the durable re-authentication marker for `credential`.
    fn clear_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
        let _ = credential;
        Ok(())
    }
    /// True when the stored credential is marked as requiring reconnection.
    fn requires_reauth(&self, credential: &StoredCredential) -> Result<bool, Error> {
        let _ = credential;
        Ok(false)
    }
}

/// Encode the durable marker for a refresh token that may already be consumed.
/// Only the client id and SHA-256 of the refresh token are stored.
pub fn encode_reauth_marker(credential: &StoredCredential) -> Vec<u8> {
    serde_json::json!({
        "version": 1,
        "client_id": credential.client_id,
        "refresh_token_sha256": protocol::hex(&Sha256::digest(credential.refresh_token.as_bytes())),
    })
    .to_string()
    .into_bytes()
}

/// True when a marker applies to `credential`. A corrupt or unreadable marker
/// fails closed rather than silently allowing the old refresh token to be sent.
pub fn reauth_marker_matches(credential: &StoredCredential, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return true;
    };
    let expected = protocol::hex(&Sha256::digest(credential.refresh_token.as_bytes()));
    value.get("version").and_then(serde_json::Value::as_u64) == Some(1)
        && value.get("client_id").and_then(serde_json::Value::as_str)
            == Some(credential.client_id.as_str())
        && value
            .get("refresh_token_sha256")
            .and_then(serde_json::Value::as_str)
            == Some(expected.as_str())
}

/// Performs one `oauth-token` refresh request against the local node.
pub trait TokenRefresher: Send + Sync {
    fn refresh<'a>(
        &'a self,
        client_id: &'a str,
        refresh_token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>>;
}

impl TokenRefresher for Client {
    fn refresh<'a>(
        &'a self,
        client_id: &'a str,
        refresh_token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>> {
        Box::pin(async move { self.token_refresh(client_id, refresh_token).await })
    }
}

/// Outcome of resolving a credential after a 401 response.
#[derive(Clone, Debug)]
pub struct RefreshOutcome {
    pub credential: StoredCredential,
    /// True when this call actually presented the refresh token to the node.
    pub refreshed: bool,
}

/// Single-flight coordinator for OAuth refresh-token rotation.
///
/// Clones share the same lock. [`RefreshGate::shared`] returns the process-wide
/// gate that independent components (normal App API client, subscriptions and
/// Provider WebSocket reconnects) use by default.
#[derive(Clone, Default)]
pub struct RefreshGate {
    lock: Arc<TokioMutex<()>>,
    cache: Arc<StdMutex<GateCache>>,
    inflight: Arc<InFlight>,
}

#[derive(Clone, Default)]
struct GateCache {
    pending: Option<PendingCredential>,
    /// In-process fail-closed set mirroring the durable marker. This also
    /// protects sources whose marker storage is unavailable.
    poisoned: BTreeSet<String>,
}

#[derive(Clone)]
struct PendingCredential {
    credential: StoredCredential,
    tokens: OAuthTokens,
    /// The credential whose refresh token was consumed before the failed save.
    expected: StoredCredential,
}

#[derive(Default)]
struct InFlight {
    count: StdMutex<usize>,
    idle: Condvar,
}

struct ActivityGuard {
    inflight: Arc<InFlight>,
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        if let Ok(mut count) = self.inflight.count.lock() {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.inflight.idle.notify_all();
            }
        }
    }
}

/// Marks the credential as possibly consumed if the refresh future is dropped
/// while the request may already have been sent (caller timeout, connection
/// abort, or process shutdown dropping the task).
struct RefreshAttempt<'a> {
    gate: &'a RefreshGate,
    source: &'a dyn CredentialSource,
    credential: &'a StoredCredential,
    armed: bool,
}

impl Drop for RefreshAttempt<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.gate.mark_consumed(self.source, self.credential);
        }
    }
}

fn credential_key(credential: &StoredCredential) -> String {
    format!("{}:{}", credential.client_id, credential.refresh_token)
}

fn same_refresh_identity(left: &StoredCredential, right: &StoredCredential) -> bool {
    left.client_id == right.client_id && left.refresh_token == right.refresh_token
}

impl RefreshGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// The process-wide shared gate.
    pub fn shared() -> Self {
        static GATE: OnceLock<RefreshGate> = OnceLock::new();
        GATE.get_or_init(Self::new).clone()
    }

    fn enter(&self) -> ActivityGuard {
        if let Ok(mut count) = self.inflight.count.lock() {
            *count = count.saturating_add(1);
        }
        ActivityGuard {
            inflight: Arc::clone(&self.inflight),
        }
    }

    /// Number of refresh sequences currently inside the cross-process lock.
    pub fn in_flight(&self) -> usize {
        self.inflight.count.lock().map(|count| *count).unwrap_or(0)
    }

    /// Wait up to `timeout` for an in-progress refresh (reload through save) to
    /// finish. Returns false when the timeout elapsed first.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut count = match self.inflight.count.lock() {
            Ok(count) => count,
            Err(error) => error.into_inner(),
        };
        while *count > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = match self.inflight.idle.wait_timeout(count, remaining) {
                Ok(result) => result,
                Err(error) => error.into_inner(),
            };
            count = guard;
            if result.timed_out() && *count > 0 {
                return false;
            }
        }
        true
    }

    fn clear_pending(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.pending = None;
        }
    }

    fn pending(&self) -> Option<PendingCredential> {
        self.cache
            .lock()
            .ok()
            .and_then(|cache| cache.pending.clone())
    }

    fn set_pending(&self, pending: Option<PendingCredential>) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.pending = pending;
        }
    }

    fn poison(&self, credential: &StoredCredential) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.poisoned.insert(credential_key(credential));
        }
    }

    fn unpoison(&self, credential: &StoredCredential) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.poisoned.remove(&credential_key(credential));
        }
    }

    fn is_poisoned(&self, credential: &StoredCredential) -> bool {
        self.cache
            .lock()
            .map(|cache| cache.poisoned.contains(&credential_key(credential)))
            .unwrap_or(true)
    }

    fn mark_consumed(&self, source: &dyn CredentialSource, credential: &StoredCredential) {
        self.poison(credential);
        let _ = source.mark_reauth_required(credential);
    }

    fn clear_consumed(&self, source: &dyn CredentialSource, credential: &StoredCredential) {
        self.unpoison(credential);
        let _ = source.clear_reauth_required(credential);
    }

    fn check_reauth(
        &self,
        source: &dyn CredentialSource,
        credential: &StoredCredential,
    ) -> Result<(), Error> {
        if self.is_poisoned(credential) || source.requires_reauth(credential).unwrap_or(true) {
            return Err(Error::ReauthenticationRequired);
        }
        Ok(())
    }

    /// Load the latest credential, preferring an in-memory rotated pair whose
    /// `save` failed over the older value still on disk. Retries the save when
    /// the disk still holds the stale credential. The caller holds the
    /// cross-process lock.
    fn load_locked(&self, source: &dyn CredentialSource) -> Result<StoredCredential, Error> {
        let pending = self.pending();
        let credential = match source.load() {
            Ok(disk) => self.reconcile_pending(source, pending, disk)?,
            Err(error) => match pending {
                Some(pending) => match source.save(&pending.expected, &pending.tokens) {
                    Ok(()) => {
                        self.clear_pending();
                        self.clear_consumed(source, &pending.expected);
                        pending.credential
                    }
                    Err(save_error) => match save_error {
                        Error::CredentialReplaced => {
                            self.clear_pending();
                            self.clear_consumed(source, &pending.expected);
                            return Err(save_error);
                        }
                        _ => {
                            self.mark_consumed(source, &pending.expected);
                            return Err(Error::ReauthenticationRequired);
                        }
                    },
                },
                None => return Err(error),
            },
        };
        self.check_reauth(source, &credential)?;
        Ok(credential)
    }

    fn reconcile_pending(
        &self,
        source: &dyn CredentialSource,
        pending: Option<PendingCredential>,
        disk: StoredCredential,
    ) -> Result<StoredCredential, Error> {
        let Some(pending) = pending else {
            return Ok(disk);
        };
        if disk == pending.credential {
            self.clear_pending();
            self.clear_consumed(source, &pending.expected);
            return Ok(disk);
        }
        if same_refresh_identity(&disk, &pending.expected) {
            return match source.save(&pending.expected, &pending.tokens) {
                Ok(()) => {
                    self.clear_pending();
                    self.clear_consumed(source, &pending.expected);
                    Ok(pending.credential)
                }
                Err(Error::CredentialReplaced) => {
                    self.clear_pending();
                    self.clear_consumed(source, &pending.expected);
                    Ok(disk)
                }
                Err(_) => {
                    self.mark_consumed(source, &pending.expected);
                    Err(Error::ReauthenticationRequired)
                }
            };
        }
        // Another writer replaced the stale credential with a different value;
        // treat the persisted value as authoritative.
        self.clear_pending();
        self.clear_consumed(source, &pending.expected);
        Ok(disk)
    }

    /// Synchronous credential load used when constructing a client. Prefers a
    /// rotated in-memory credential when the last disk save failed.
    pub fn load(&self, source: &dyn CredentialSource) -> Result<StoredCredential, Error> {
        loop {
            if self.pending().is_some() {
                let _lock = source.lock_sync()?;
                return self.load_locked(source);
            }
            let credential = source.load()?;
            if self.pending().is_some() {
                // A failed save was recorded while we read the disk; take the
                // cross-process lock and reconcile it instead of racing a write.
                continue;
            }
            self.check_reauth(source, &credential)?;
            return Ok(credential);
        }
    }

    /// Resolve usable credentials after `failed_access_token` was rejected with
    /// 401.
    ///
    /// The gate serializes callers. Inside it, the latest stored credential is
    /// reloaded: if another component already rotated the pair (the reloaded
    /// access token differs from the failed one), the new credential is adopted
    /// without presenting the refresh token again. Only when the reloaded
    /// access token is still the failed one does a single refresh run, and the
    /// rotated pair is persisted through `source.save` before returning.
    pub async fn resolve_after_unauthorized(
        &self,
        failed_access_token: &str,
        source: &dyn CredentialSource,
        refresher: &dyn TokenRefresher,
    ) -> Result<RefreshOutcome, Error> {
        let _guard = self.lock.lock().await;
        // Serialize rotation across processes and hold the lock across the
        // reload, refresh request, and save. The activity guard lets a
        // graceful shutdown wait for the send-through-save window.
        let _cross = source.lock().await?;
        let _activity = self.enter();
        let current = self.load_locked(source)?;
        if current.access_token != failed_access_token {
            return Ok(RefreshOutcome {
                credential: current,
                refreshed: false,
            });
        }
        let tokens = {
            let mut attempt = RefreshAttempt {
                gate: self,
                source,
                credential: &current,
                armed: true,
            };
            let result = refresher
                .refresh(&current.client_id, &current.refresh_token)
                .await;
            attempt.armed = false;
            result
        };
        let tokens = match tokens {
            Ok(tokens) => tokens,
            Err(error) => return Err(self.refresh_error(source, &current, error)),
        };
        let credential = StoredCredential {
            client_id: current.client_id.clone(),
            access_token: tokens.access_token.clone(),
            refresh_token: tokens.refresh_token.clone(),
        };
        match source.save(&current, &tokens) {
            Ok(()) => {
                self.clear_pending();
                self.clear_consumed(source, &current);
                Ok(RefreshOutcome {
                    credential,
                    refreshed: true,
                })
            }
            Err(Error::CredentialReplaced) => {
                self.clear_pending();
                self.clear_consumed(source, &current);
                Err(Error::CredentialReplaced)
            }
            Err(_) => {
                self.mark_consumed(source, &current);
                self.set_pending(Some(PendingCredential {
                    credential,
                    tokens,
                    expected: current,
                }));
                Err(Error::ReauthenticationRequired)
            }
        }
    }

    /// Decide whether a failed `oauth-token` request consumed the refresh
    /// token. Pre-send failures leave the credential usable; post-send
    /// ambiguity and terminal rejections record the durable re-auth marker.
    fn refresh_error(
        &self,
        source: &dyn CredentialSource,
        current: &StoredCredential,
        error: Error,
    ) -> Error {
        match &error {
            Error::Unreachable | Error::InvalidRequest => {
                self.clear_consumed(source, current);
                error
            }
            Error::OAuth(code) if code == "invalid_grant" => {
                self.mark_consumed(source, current);
                error
            }
            Error::Api(api)
                if api.status == 429
                    || (api.status == 503
                        && matches!(
                            api.code.as_ref().map(crate::ApiErrorCode::as_str),
                            Some("capacity" | "oauth_capacity")
                        )) =>
            {
                // The node rejected the request before rotating the token.
                self.clear_consumed(source, current);
                error
            }
            Error::Api(api) if api.status >= 400 && api.status < 500 => {
                self.mark_consumed(source, current);
                error
            }
            // A 200 with an invalid body, HTTP 5xx after receiving the request,
            // timeout, reset, or response truncation: the node may have
            // committed the rotation, so never present the old token again.
            Error::Api(_)
            | Error::ResponseLost
            | Error::Timeout
            | Error::Transport
            | Error::InvalidResponse
            | Error::Io(_) => {
                self.mark_consumed(source, current);
                Error::ReauthenticationRequired
            }
            _ => {
                self.mark_consumed(source, current);
                Error::ReauthenticationRequired
            }
        }
    }
}

/// Parse the OAuth `scope` string into a [`GrantSpec`].
///
/// The node encodes filters as `read:all` / `write:all` /
/// `read:kind:<b64url>` / `write:kind:<b64url>` and Interpreter v2 patterns as
/// `call:<b64url(pattern)>` / `provide:<b64url(pattern)>`.
pub fn parse_scope(scope: &str) -> Result<GrantSpec, Error> {
    let mut read_all = false;
    let mut write_all = false;
    let mut read_kinds = Vec::new();
    let mut write_kinds = Vec::new();
    let mut call_patterns = Vec::new();
    let mut provide_patterns = Vec::new();
    for grant in scope.split_whitespace() {
        if grant == "read:all" {
            read_all = true;
        } else if grant == "write:all" {
            write_all = true;
        } else if let Some(encoded) = grant.strip_prefix("read:kind:") {
            read_kinds.push(decode_scope_kind(encoded)?);
        } else if let Some(encoded) = grant.strip_prefix("write:kind:") {
            write_kinds.push(decode_scope_kind(encoded)?);
        } else if let Some(encoded) = grant.strip_prefix("call:") {
            call_patterns.push(decode_scope_pattern(encoded)?);
        } else if let Some(encoded) = grant.strip_prefix("provide:") {
            provide_patterns.push(decode_scope_pattern(encoded)?);
        } else {
            return Err(Error::InvalidResponse);
        }
    }
    let filter = |all: bool, kinds: Vec<String>| -> Result<Option<FilterSpec>, Error> {
        if all {
            if !kinds.is_empty() {
                return Err(Error::InvalidResponse);
            }
            Ok(Some(FilterSpec::All))
        } else if kinds.is_empty() {
            Ok(None)
        } else {
            let mut unique = Vec::with_capacity(kinds.len());
            for kind in kinds {
                if !unique.contains(&kind) {
                    unique.push(kind);
                }
            }
            Ok(Some(FilterSpec::Kinds { kinds: unique }))
        }
    };
    protocol::interpreter::validate_patterns(&call_patterns).map_err(|_| Error::InvalidResponse)?;
    protocol::interpreter::validate_patterns(&provide_patterns)
        .map_err(|_| Error::InvalidResponse)?;
    Ok(GrantSpec {
        read: filter(read_all, read_kinds)?,
        write: filter(write_all, write_kinds)?,
        provide_patterns,
        call_patterns,
    })
}

fn decode_scope_text(encoded: &str) -> Result<String, Error> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| Error::InvalidResponse)?;
    String::from_utf8(bytes).map_err(|_| Error::InvalidResponse)
}

fn decode_scope_kind(encoded: &str) -> Result<String, Error> {
    let kind = decode_scope_text(encoded)?;
    if kind.is_empty() || kind.len() > protocol::interpreter::MAX_KIND_BYTES {
        return Err(Error::InvalidResponse);
    }
    Ok(kind)
}

fn decode_scope_pattern(encoded: &str) -> Result<String, Error> {
    let pattern = decode_scope_text(encoded)?;
    protocol::interpreter::validate_pattern(&pattern).map_err(|_| Error::InvalidResponse)?;
    Ok(pattern)
}

impl OAuthTokens {
    /// Decode this token response's `scope` into the requested grants.
    pub fn grants(&self) -> Result<GrantSpec, Error> {
        parse_scope(&self.scope)
    }
}

impl Client {
    async fn token_request(&self, request: &TokenRequest) -> Result<OAuthTokens, Error> {
        let body = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        let bytes = match self.token_call_bytes("oauth-token", &body).await {
            Ok(bytes) => bytes,
            Err(Error::Api(api))
                if api.code.as_ref().map(|code| code.as_str()) == Some("invalid_grant") =>
            {
                return Err(Error::OAuth("invalid_grant".into()));
            }
            Err(error) => return Err(error),
        };
        let value = protocol::decode_app_json(&bytes).map_err(|_| Error::InvalidResponse)?;
        let response: TokenResponse =
            serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        Ok(OAuthTokens {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_in: response.expires_in,
            scope: response.scope,
        })
    }

    /// Exchange a single-use connection code for access and refresh tokens.
    pub async fn token_exchange(&self, client_id: &str, code: &str) -> Result<OAuthTokens, Error> {
        validate_hex32(client_id)?;
        validate_hex32(code)?;
        self.token_request(&TokenRequest::AuthorizationCode {
            client_id: client_id.to_owned(),
            code: code.to_owned(),
        })
        .await
    }

    /// Refresh with rotation and theft detection. `Error::OAuth("invalid_grant")`
    /// means the family was consumed, expired, or revoked and the app must
    /// connect again.
    pub async fn token_refresh(
        &self,
        client_id: &str,
        refresh_token: &str,
    ) -> Result<OAuthTokens, Error> {
        validate_hex32(client_id)?;
        validate_hex32(refresh_token)?;
        self.token_request(&TokenRequest::RefreshToken {
            client_id: client_id.to_owned(),
            refresh_token: refresh_token.to_owned(),
        })
        .await
    }
}

fn validate_hex32(value: &str) -> Result<(), Error> {
    protocol::unhex::<32>(value)
        .map(|_| ())
        .map_err(|_| Error::InvalidRequest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[test]
    fn token_validation_rejects_bad_client_and_token_ids() {
        assert!(validate_hex32("zz").is_err());
        assert!(validate_hex32(&"00".repeat(32)).is_ok());
    }

    #[test]
    fn scope_parses_patterns_and_filters() {
        let call = URL_SAFE_NO_PAD.encode("wiki/*");
        let provide = URL_SAFE_NO_PAD.encode("ledger/balance");
        let kind = URL_SAFE_NO_PAD.encode("wiki");
        let scope = format!("read:kind:{kind} write:all call:{call} provide:{provide}");
        let grants = parse_scope(&scope).unwrap();
        assert_eq!(
            grants.read,
            Some(FilterSpec::Kinds {
                kinds: vec!["wiki".into()]
            })
        );
        assert_eq!(grants.write, Some(FilterSpec::All));
        assert_eq!(grants.call_patterns, vec!["wiki/*".to_owned()]);
        assert_eq!(grants.provide_patterns, vec!["ledger/balance".to_owned()]);

        let wildcard = URL_SAFE_NO_PAD.encode("*");
        let all = parse_scope(&format!("call:{wildcard} provide:{wildcard}")).unwrap();
        assert_eq!(all.call_patterns, vec!["*".to_owned()]);
        assert_eq!(all.provide_patterns, vec!["*".to_owned()]);
        assert!(all.read.is_none());
        assert!(parse_scope("call:not-base64!").is_err());
        assert!(parse_scope("unknown:thing").is_err());
    }

    struct MemorySource {
        credential: StdMutex<StoredCredential>,
        saves: AtomicUsize,
        reauth: StdMutex<BTreeSet<String>>,
    }

    impl MemorySource {
        fn new(credential: StoredCredential) -> Self {
            Self {
                credential: StdMutex::new(credential),
                saves: AtomicUsize::new(0),
                reauth: StdMutex::new(BTreeSet::new()),
            }
        }
    }

    impl CredentialSource for MemorySource {
        fn load(&self) -> Result<StoredCredential, Error> {
            Ok(self.credential.lock().unwrap().clone())
        }

        fn save(&self, expected: &StoredCredential, tokens: &OAuthTokens) -> Result<(), Error> {
            let mut credential = self.credential.lock().unwrap();
            if !same_refresh_identity(&credential, expected) {
                return Err(Error::CredentialReplaced);
            }
            self.reauth
                .lock()
                .unwrap()
                .remove(&credential_key(expected));
            credential.access_token = tokens.access_token.clone();
            credential.refresh_token = tokens.refresh_token.clone();
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn mark_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
            self.reauth
                .lock()
                .unwrap()
                .insert(credential_key(credential));
            Ok(())
        }

        fn clear_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
            self.reauth
                .lock()
                .unwrap()
                .remove(&credential_key(credential));
            Ok(())
        }

        fn requires_reauth(&self, credential: &StoredCredential) -> Result<bool, Error> {
            Ok(self
                .reauth
                .lock()
                .unwrap()
                .contains(&credential_key(credential)))
        }
    }

    struct CountingRefresher {
        calls: AtomicUsize,
    }

    impl TokenRefresher for CountingRefresher {
        fn refresh<'a>(
            &'a self,
            _client_id: &'a str,
            _refresh_token: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                // Widen the window in which other tasks are waiting on the gate.
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(OAuthTokens {
                    access_token: "11".repeat(32),
                    refresh_token: "22".repeat(32),
                    expires_in: 600,
                    scope: "read:all".into(),
                })
            })
        }
    }

    fn stored(access: &str, refresh: &str) -> StoredCredential {
        StoredCredential {
            client_id: "33".repeat(32),
            access_token: access.to_owned(),
            refresh_token: refresh.to_owned(),
        }
    }

    #[tokio::test]
    async fn concurrent_401s_on_one_gate_refresh_exactly_once() {
        let source = Arc::new(MemorySource::new(stored(
            &"aa".repeat(32),
            &"bb".repeat(32),
        )));
        let refresher = Arc::new(CountingRefresher {
            calls: AtomicUsize::new(0),
        });
        let gate = RefreshGate::new();
        let failed = "aa".repeat(32);
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let gate = gate.clone();
            let source = Arc::clone(&source);
            let refresher = Arc::clone(&refresher);
            let failed = failed.clone();
            tasks.push(tokio::spawn(async move {
                gate.resolve_after_unauthorized(&failed, source.as_ref(), refresher.as_ref())
                    .await
                    .unwrap()
            }));
        }
        let mut adopted = 0;
        for task in tasks {
            let outcome = task.await.unwrap();
            assert_eq!(outcome.credential.access_token, "11".repeat(32));
            assert_eq!(outcome.credential.refresh_token, "22".repeat(32));
            if outcome.refreshed {
                adopted += 1;
            }
        }
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(source.saves.load(Ordering::SeqCst), 1);
        assert_eq!(adopted, 1);
    }

    #[tokio::test]
    async fn already_rotated_disk_credential_skips_refresh() {
        let source = MemorySource::new(stored(&"11".repeat(32), &"22".repeat(32)));
        let refresher = CountingRefresher {
            calls: AtomicUsize::new(0),
        };
        let outcome = RefreshGate::new()
            .resolve_after_unauthorized(&"aa".repeat(32), &source, &refresher)
            .await
            .unwrap();
        assert!(!outcome.refreshed);
        assert_eq!(outcome.credential.access_token, "11".repeat(32));
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 0);
        assert_eq!(source.saves.load(Ordering::SeqCst), 0);
    }

    struct FailingSaveSource {
        credential: StdMutex<StoredCredential>,
        saves: AtomicUsize,
        save_attempts: AtomicUsize,
        fail: AtomicBool,
        reauth: StdMutex<BTreeSet<String>>,
    }

    impl FailingSaveSource {
        fn new(credential: StoredCredential) -> Self {
            Self {
                credential: StdMutex::new(credential),
                saves: AtomicUsize::new(0),
                save_attempts: AtomicUsize::new(0),
                fail: AtomicBool::new(true),
                reauth: StdMutex::new(BTreeSet::new()),
            }
        }
    }

    impl CredentialSource for FailingSaveSource {
        fn load(&self) -> Result<StoredCredential, Error> {
            Ok(self.credential.lock().unwrap().clone())
        }

        fn save(&self, expected: &StoredCredential, tokens: &OAuthTokens) -> Result<(), Error> {
            self.save_attempts.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(Error::InvalidResponse);
            }
            let mut credential = self.credential.lock().unwrap();
            if !same_refresh_identity(&credential, expected) {
                return Err(Error::CredentialReplaced);
            }
            self.reauth
                .lock()
                .unwrap()
                .remove(&credential_key(expected));
            credential.access_token = tokens.access_token.clone();
            credential.refresh_token = tokens.refresh_token.clone();
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn mark_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
            self.reauth
                .lock()
                .unwrap()
                .insert(credential_key(credential));
            Ok(())
        }

        fn clear_reauth_required(&self, credential: &StoredCredential) -> Result<(), Error> {
            self.reauth
                .lock()
                .unwrap()
                .remove(&credential_key(credential));
            Ok(())
        }

        fn requires_reauth(&self, credential: &StoredCredential) -> Result<bool, Error> {
            Ok(self
                .reauth
                .lock()
                .unwrap()
                .contains(&credential_key(credential)))
        }
    }

    #[tokio::test]
    async fn failed_save_fails_closed_and_never_reuses_old_refresh_token() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(FailingSaveSource::new(stored(&old_access, &old_refresh)));
        let refresher = Arc::new(CountingRefresher {
            calls: AtomicUsize::new(0),
        });
        let gate = RefreshGate::new();
        let error = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::ReauthenticationRequired),
            "{error:?}"
        );
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
        // The disk still holds the stale pair because saving failed.
        assert_eq!(source.load().unwrap().access_token, old_access);
        assert!(
            source
                .requires_reauth(&stored(&old_access, &old_refresh))
                .unwrap()
        );

        // The next call retries the in-memory save, still fails, and remains
        // fail-closed instead of presenting the consumed refresh token again.
        let repeated = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(
            matches!(repeated, Error::ReauthenticationRequired),
            "{repeated:?}"
        );
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
        assert!(gate.load(source.as_ref()).is_err());

        // A fresh gate (restart) must not present the stale refresh token either.
        let restarted = RefreshGate::new();
        let restarted_error = restarted
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(
            matches!(restarted_error, Error::ReauthenticationRequired),
            "{restarted_error:?}"
        );
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);

        // Once saving succeeds, the retry persists the held pair.
        source.fail.store(false, Ordering::SeqCst);
        let loaded = gate.load(source.as_ref()).unwrap();
        assert_eq!(loaded.access_token, "11".repeat(32));
        assert_eq!(source.load().unwrap().access_token, "11".repeat(32));
        assert_eq!(source.load().unwrap().refresh_token, "22".repeat(32));
        assert_eq!(source.saves.load(Ordering::SeqCst), 1);
    }

    enum RefreshFailure {
        None,
        Unreachable,
        ResponseLost,
    }

    struct ControllableRefresher {
        calls: AtomicUsize,
        failure: std::sync::Mutex<RefreshFailure>,
    }

    impl TokenRefresher for ControllableRefresher {
        fn refresh<'a>(
            &'a self,
            _client_id: &'a str,
            _refresh_token: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let failure = match &*self.failure.lock().unwrap() {
                RefreshFailure::None => 0,
                RefreshFailure::Unreachable => 1,
                RefreshFailure::ResponseLost => 2,
            };
            Box::pin(async move {
                match failure {
                    1 => Err(Error::Unreachable),
                    2 => Err(Error::ResponseLost),
                    _ => Ok(OAuthTokens {
                        access_token: "11".repeat(32),
                        refresh_token: "22".repeat(32),
                        expires_in: 600,
                        scope: "read:all".into(),
                    }),
                }
            })
        }
    }

    #[tokio::test]
    async fn unreachable_token_endpoint_keeps_credential_retryable() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(MemorySource::new(stored(&old_access, &old_refresh)));
        let refresher = Arc::new(ControllableRefresher {
            calls: AtomicUsize::new(0),
            failure: StdMutex::new(RefreshFailure::Unreachable),
        });
        let gate = RefreshGate::new();
        let error = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Unreachable), "{error:?}");
        assert!(
            !source
                .requires_reauth(&stored(&old_access, &old_refresh))
                .unwrap()
        );
        assert_eq!(source.load().unwrap().refresh_token, old_refresh);
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);

        *refresher.failure.lock().unwrap() = RefreshFailure::None;
        let outcome = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap();
        assert!(outcome.refreshed);
        assert_eq!(outcome.credential.access_token, "11".repeat(32));
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 2);
        assert_eq!(source.load().unwrap().refresh_token, "22".repeat(32));
    }

    #[tokio::test]
    async fn post_send_ambiguous_failure_marks_reauth_across_restart() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(MemorySource::new(stored(&old_access, &old_refresh)));
        let refresher = Arc::new(ControllableRefresher {
            calls: AtomicUsize::new(0),
            failure: StdMutex::new(RefreshFailure::ResponseLost),
        });
        let gate = RefreshGate::new();
        let error = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::ReauthenticationRequired),
            "{error:?}"
        );
        assert!(
            source
                .requires_reauth(&stored(&old_access, &old_refresh))
                .unwrap()
        );
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(source.load().unwrap().refresh_token, old_refresh);

        *refresher.failure.lock().unwrap() = RefreshFailure::None;
        let restarted = RefreshGate::new();
        let error = restarted
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::ReauthenticationRequired),
            "{error:?}"
        );
        assert_eq!(
            refresher.calls.load(Ordering::SeqCst),
            1,
            "the consumed refresh token must never be presented again"
        );
    }

    struct HangingRefresher {
        calls: AtomicUsize,
        started: Arc<tokio::sync::Notify>,
    }

    impl TokenRefresher for HangingRefresher {
        fn refresh<'a>(
            &'a self,
            _client_id: &'a str,
            _refresh_token: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let started = Arc::clone(&self.started);
            Box::pin(async move {
                started.notify_one();
                std::future::pending::<Result<OAuthTokens, Error>>().await
            })
        }
    }

    #[tokio::test]
    async fn cancelled_refresh_marks_credential_consumed() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(MemorySource::new(stored(&old_access, &old_refresh)));
        let started = Arc::new(tokio::sync::Notify::new());
        let refresher = Arc::new(HangingRefresher {
            calls: AtomicUsize::new(0),
            started: Arc::clone(&started),
        });
        let gate = RefreshGate::new();
        let task = {
            let gate = gate.clone();
            let source = Arc::clone(&source);
            let refresher = Arc::clone(&refresher);
            let failed = old_access.clone();
            tokio::spawn(async move {
                gate.resolve_after_unauthorized(&failed, source.as_ref(), refresher.as_ref())
                    .await
            })
        };
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(
            source
                .requires_reauth(&stored(&old_access, &old_refresh))
                .unwrap()
        );
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);

        let restarted = RefreshGate::new();
        let success = CountingRefresher {
            calls: AtomicUsize::new(0),
        };
        let error = restarted
            .resolve_after_unauthorized(&old_access, source.as_ref(), &success)
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::ReauthenticationRequired),
            "{error:?}"
        );
        assert_eq!(success.calls.load(Ordering::SeqCst), 0);
        assert_eq!(gate.in_flight(), 0);
    }

    #[tokio::test]
    async fn concurrent_connect_replacement_makes_old_refresh_save_fail() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(MemorySource::new(stored(&old_access, &old_refresh)));
        struct ReplacingRefresher {
            source: Arc<MemorySource>,
        }
        impl TokenRefresher for ReplacingRefresher {
            fn refresh<'a>(
                &'a self,
                _client_id: &'a str,
                _refresh_token: &'a str,
            ) -> Pin<Box<dyn Future<Output = Result<OAuthTokens, Error>> + Send + 'a>> {
                let source = Arc::clone(&self.source);
                Box::pin(async move {
                    // Simulate a `connect` replacement while the refresh was in flight.
                    let mut credential = source.credential.lock().unwrap();
                    credential.client_id = "44".repeat(32);
                    credential.access_token = "55".repeat(32);
                    credential.refresh_token = "66".repeat(32);
                    Ok(OAuthTokens {
                        access_token: "11".repeat(32),
                        refresh_token: "22".repeat(32),
                        expires_in: 600,
                        scope: "read:all".into(),
                    })
                })
            }
        }
        let gate = RefreshGate::new();
        let error = gate
            .resolve_after_unauthorized(
                &old_access,
                source.as_ref(),
                &ReplacingRefresher {
                    source: Arc::clone(&source),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, Error::CredentialReplaced), "{error:?}");
        // The replacement credential must remain intact.
        let current = source.load().unwrap();
        assert_eq!(current.client_id, "44".repeat(32));
        assert_eq!(current.access_token, "55".repeat(32));
        assert_eq!(current.refresh_token, "66".repeat(32));
        assert_eq!(source.saves.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn adopted_rotated_token_can_fall_back_to_one_real_refresh() {
        let source = MemorySource::new(stored(&"bb".repeat(32), &"44".repeat(32)));
        let refresher = CountingRefresher {
            calls: AtomicUsize::new(0),
        };
        let gate = RefreshGate::new();
        // Another component already rotated the disk to `bb`; adopting it skips
        // refresh. When that adopted token is itself rejected, one more gate
        // entry performs the real refresh exactly once.
        let adopted = gate
            .resolve_after_unauthorized(&"aa".repeat(32), &source, &refresher)
            .await
            .unwrap();
        assert!(!adopted.refreshed);
        assert_eq!(adopted.credential.access_token, "bb".repeat(32));
        let refreshed = gate
            .resolve_after_unauthorized(&"bb".repeat(32), &source, &refresher)
            .await
            .unwrap();
        assert!(refreshed.refreshed);
        assert_eq!(refreshed.credential.access_token, "11".repeat(32));
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn token_transport_separates_unreachable_from_response_loss() {
        let socket_path = std::path::PathBuf::from("/tmp").join(format!(
            "hc-{}-{}.sock",
            std::process::id(),
            &protocol::hex(&crate::random_id().unwrap())[..8]
        ));
        let info = protocol::ConnectionInfo {
            version: protocol::CONNECTION_INFO_VERSION,
            cluster_id: protocol::hex(&[1; 32]),
            node_id: protocol::hex(&[2; 32]),
            socket: Some(socket_path.to_string_lossy().into_owned()),
            endpoint: None,
            certificate: None,
        };
        let client = Client::anonymous(info)
            .unwrap()
            .with_token_deadline(Duration::from_millis(80));
        let client_id = "33".repeat(32);
        let refresh_token = "44".repeat(32);
        // No listener: connection setup fails before any request is sent.
        let error = client
            .token_refresh(&client_id, &refresh_token)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Unreachable), "{error:?}");

        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            // Accept and hold the connection past the client deadline without
            // sending a response: the request was sent, so the outcome is
            // ambiguous rather than unreachable.
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(stream);
        });
        let error = client
            .token_refresh(&client_id, &refresh_token)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::ResponseLost), "{error:?}");
        server.abort();
        let _ = std::fs::remove_file(&socket_path);
    }

    #[tokio::test]
    async fn wait_idle_waits_for_the_refresh_to_finish() {
        let source = Arc::new(MemorySource::new(stored(
            &"aa".repeat(32),
            &"bb".repeat(32),
        )));
        let refresher = Arc::new(CountingRefresher {
            calls: AtomicUsize::new(0),
        });
        let gate = RefreshGate::new();
        let failed = "aa".repeat(32);
        let task = {
            let gate = gate.clone();
            let source = Arc::clone(&source);
            let refresher = Arc::clone(&refresher);
            tokio::spawn(async move {
                gate.resolve_after_unauthorized(&failed, source.as_ref(), refresher.as_ref())
                    .await
            })
        };
        while gate.in_flight() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let waiter = {
            let gate = gate.clone();
            tokio::task::spawn_blocking(move || gate.wait_idle(Duration::from_secs(1)))
        };
        assert!(waiter.await.unwrap());
        assert_eq!(gate.in_flight(), 0);
        assert!(task.await.unwrap().unwrap().refreshed);
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
    }
}
