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
use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex as StdMutex, OnceLock},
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

/// Supplies the latest persisted credentials and stores rotated ones.
///
/// Implementations read from disk (or a host callback) on every `load`, so a
/// component that waited on the refresh gate sees a rotation performed by
/// another component.
pub trait CredentialSource: Send + Sync {
    fn load(&self) -> Result<StoredCredential, Error>;
    /// Persist the rotated token pair. Called before the new access token is
    /// used for any request, so a crash cannot lose the new refresh token.
    fn save(&self, tokens: &OAuthTokens) -> Result<(), Error>;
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
    /// Present when the rotated pair could not be persisted through
    /// `CredentialSource::save`. The caller can still use `credential`, which
    /// the gate keeps in memory and retries on the next resolution.
    pub save_error: Option<String>,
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
}

#[derive(Clone, Default)]
struct GateCache {
    pending: Option<PendingCredential>,
}

#[derive(Clone)]
struct PendingCredential {
    credential: StoredCredential,
    tokens: OAuthTokens,
    stale_disk: StoredCredential,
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

    /// Load the latest credential, preferring an in-memory rotated pair whose
    /// `save` failed over the older value still on disk. Retries the save when
    /// the disk still holds the stale credential.
    fn load_and_reconcile(
        &self,
        source: &dyn CredentialSource,
    ) -> Result<(StoredCredential, Option<String>), Error> {
        let pending = self.pending();
        match source.load() {
            Ok(disk) => Ok(self.reconcile_pending(source, pending, disk)),
            Err(error) => match pending {
                Some(pending) => {
                    let save_error = match source.save(&pending.tokens) {
                        Ok(()) => {
                            self.clear_pending();
                            None
                        }
                        Err(error) => Some(format!("{error}")),
                    };
                    Ok((pending.credential, save_error))
                }
                None => Err(error),
            },
        }
    }

    fn reconcile_pending(
        &self,
        source: &dyn CredentialSource,
        pending: Option<PendingCredential>,
        disk: StoredCredential,
    ) -> (StoredCredential, Option<String>) {
        let Some(pending) = pending else {
            return (disk, None);
        };
        if disk == pending.credential {
            self.clear_pending();
            return (disk, None);
        }
        if disk == pending.stale_disk {
            return match source.save(&pending.tokens) {
                Ok(()) => {
                    self.clear_pending();
                    (pending.credential, None)
                }
                Err(error) => (pending.credential, Some(format!("{error}"))),
            };
        }
        // Another writer replaced the stale credential with a different value;
        // treat the persisted value as authoritative.
        self.clear_pending();
        (disk, None)
    }

    /// Synchronous credential load used when constructing a client. Prefers a
    /// rotated in-memory credential when the last disk save failed.
    pub fn load(&self, source: &dyn CredentialSource) -> Result<StoredCredential, Error> {
        self.load_and_reconcile(source)
            .map(|(credential, _)| credential)
    }

    /// Like [`RefreshGate::load`], and also reports a failed re-save attempt.
    pub fn load_with_status(
        &self,
        source: &dyn CredentialSource,
    ) -> Result<(StoredCredential, Option<String>), Error> {
        self.load_and_reconcile(source)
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
        let (current, mut save_error) = self.load_and_reconcile(source)?;
        if current.access_token != failed_access_token {
            return Ok(RefreshOutcome {
                credential: current,
                refreshed: false,
                save_error,
            });
        }
        let tokens = refresher
            .refresh(&current.client_id, &current.refresh_token)
            .await?;
        let credential = StoredCredential {
            client_id: current.client_id,
            access_token: tokens.access_token.clone(),
            refresh_token: tokens.refresh_token.clone(),
        };
        let stale_disk = source.load().unwrap_or_else(|_| credential.clone());
        match source.save(&tokens) {
            Ok(()) => {
                self.clear_pending();
                save_error = None;
            }
            Err(error) => {
                self.set_pending(Some(PendingCredential {
                    credential: credential.clone(),
                    tokens,
                    stale_disk,
                }));
                save_error = Some(format!("{error}"));
            }
        }
        Ok(RefreshOutcome {
            credential,
            refreshed: true,
            save_error,
        })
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
        let value = match self.call("oauth-token", &body).await {
            Ok(value) => value,
            Err(Error::Api(api))
                if api.code.as_ref().map(|code| code.as_str()) == Some("invalid_grant") =>
            {
                return Err(Error::OAuth("invalid_grant".into()));
            }
            Err(error) => return Err(error),
        };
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
    use std::time::Duration;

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
    }

    impl MemorySource {
        fn new(credential: StoredCredential) -> Self {
            Self {
                credential: StdMutex::new(credential),
                saves: AtomicUsize::new(0),
            }
        }
    }

    impl CredentialSource for MemorySource {
        fn load(&self) -> Result<StoredCredential, Error> {
            Ok(self.credential.lock().unwrap().clone())
        }

        fn save(&self, tokens: &OAuthTokens) -> Result<(), Error> {
            let mut credential = self.credential.lock().unwrap();
            credential.access_token = tokens.access_token.clone();
            credential.refresh_token = tokens.refresh_token.clone();
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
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
    }

    impl FailingSaveSource {
        fn new(credential: StoredCredential) -> Self {
            Self {
                credential: StdMutex::new(credential),
                saves: AtomicUsize::new(0),
                save_attempts: AtomicUsize::new(0),
                fail: AtomicBool::new(true),
            }
        }
    }

    impl CredentialSource for FailingSaveSource {
        fn load(&self) -> Result<StoredCredential, Error> {
            Ok(self.credential.lock().unwrap().clone())
        }

        fn save(&self, tokens: &OAuthTokens) -> Result<(), Error> {
            self.save_attempts.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(Error::InvalidResponse);
            }
            let mut credential = self.credential.lock().unwrap();
            credential.access_token = tokens.access_token.clone();
            credential.refresh_token = tokens.refresh_token.clone();
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn failed_save_keeps_rotated_pair_in_memory_and_never_reuses_old_refresh_token() {
        let old_access = "aa".repeat(32);
        let old_refresh = "bb".repeat(32);
        let source = Arc::new(FailingSaveSource::new(stored(&old_access, &old_refresh)));
        let refresher = Arc::new(CountingRefresher {
            calls: AtomicUsize::new(0),
        });
        let gate = RefreshGate::new();
        let outcome = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap();
        assert!(outcome.refreshed);
        assert!(outcome.save_error.is_some());
        assert_eq!(outcome.credential.access_token, "11".repeat(32));
        assert_eq!(outcome.credential.refresh_token, "22".repeat(32));
        // The disk still holds the stale pair because saving failed.
        assert_eq!(source.load().unwrap().access_token, old_access);
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);

        // Presenting the old rejected access token again adopts the in-memory
        // pair without presenting the old (rotated) refresh token again.
        let adopted = gate
            .resolve_after_unauthorized(&old_access, source.as_ref(), refresher.as_ref())
            .await
            .unwrap();
        assert!(!adopted.refreshed);
        assert!(adopted.save_error.is_some());
        assert_eq!(adopted.credential.access_token, "11".repeat(32));
        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);

        // `load` prefers the in-memory pair over the stale disk value.
        let loaded = gate.load(source.as_ref()).unwrap();
        assert_eq!(loaded.access_token, "11".repeat(32));
        assert!(source.save_attempts.load(Ordering::SeqCst) >= 3);

        // Once saving succeeds, the retry persists the held pair.
        source.fail.store(false, Ordering::SeqCst);
        let (loaded, save_error) = gate.load_with_status(source.as_ref()).unwrap();
        assert!(save_error.is_none());
        assert_eq!(loaded.access_token, "11".repeat(32));
        assert_eq!(source.load().unwrap().access_token, "11".repeat(32));
        assert_eq!(source.load().unwrap().refresh_token, "22".repeat(32));
        assert_eq!(source.saves.load(Ordering::SeqCst), 1);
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
}
