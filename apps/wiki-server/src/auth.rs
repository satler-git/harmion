//! OAuth credentials, PKCE and refresh policy for the Wiki server.
//!
//! Tokens live only in `<node>/credentials.json` (mode 0600, owner-only
//! directory). They are never written to logs, status output or RPC errors.
//! Access tokens are short lived (10 minutes on the node) and refresh tokens
//! rotate on every use, so a refresh is persisted before the new access token is
//! used for any App API request.

use std::{
    collections::BTreeSet,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use harmion_client::protocol::interpreter::ProviderId;
use harmion_client::protocol::{self, ConnectionInfo, FilterSpec};
use harmion_client::{
    CredentialSource, Error as ClientError, OAuthTokens, ProtectedDir, RefreshGate,
    StoredCredential, parse_scope,
};
use serde::{Deserialize, Serialize};

pub const CREDENTIALS_FILE: &str = "credentials.json";
pub const CONNECTION_FILE: &str = "connection.json";
pub(crate) const CREDENTIALS_LOCK: &str = "credentials.lock";
const CREDENTIALS_VERSION: u32 = 1;
const MAX_CREDENTIALS_BYTES: usize = 64 * 1024;
/// Refresh shortly before the node would reject the access token.
pub const REFRESH_SKEW_SECONDS: i64 = 60;

/// The process-wide refresh gate shared by the node adapter, subscriptions and
/// Provider WebSocket reconnects. The node rotates the refresh token on every
/// use and treats a consumed token presented after the replay grace window as
/// theft, revoking the whole token family, so every component that may refresh
/// must resolve credentials through this one gate.
pub(crate) fn shared_refresh_gate() -> RefreshGate {
    RefreshGate::shared()
}

/// Reads and writes `<node>/credentials.json` for [`RefreshGate`]. The gate
/// reloads on every entry, so a rotation performed by another component is
/// adopted without presenting the old refresh token again.
#[derive(Clone, Debug)]
pub struct FileCredentialSource {
    dir: PathBuf,
}

impl FileCredentialSource {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
}

impl CredentialSource for FileCredentialSource {
    fn load(&self) -> Result<StoredCredential, ClientError> {
        let credentials = Credentials::load(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        Ok(StoredCredential {
            client_id: credentials.client_id,
            access_token: credentials.access_token,
            refresh_token: credentials.refresh_token,
        })
    }

    fn save(&self, tokens: &OAuthTokens) -> Result<(), ClientError> {
        let mut credentials =
            Credentials::load(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        credentials.apply_refresh(tokens.clone(), now_seconds());
        credentials
            .save(&self.dir)
            .map_err(|_| ClientError::InvalidResponse)
    }
}

pub(crate) fn credential_source(dir: &Path) -> Arc<FileCredentialSource> {
    Arc::new(FileCredentialSource::new(dir))
}

/// Serialize refresh-token rotation across processes (`serve` and `connect`).
///
/// The refresh token rotates on every use, so two processes that both reloaded
/// the same stale pair would make the loser persist a consumed token. Holding
/// this lock around the shared refresh gate's load/refresh/save sequence makes
/// the second process adopt the already-persisted rotation instead. The lock
/// file is owner-only like the credential file.
pub(crate) fn lock_credentials(dir: &Path) -> Result<std::fs::File, String> {
    let path = dir.join(CREDENTIALS_LOCK);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    file.lock()
        .map_err(|error| format!("cannot lock {}: {error}", path.display()))?;
    Ok(file)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderBinding {
    pub name: String,
    pub provider_id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    pub version: u32,
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds, as reported by the node's `expires_in`.
    pub expires_at: i64,
    pub scope: String,
    /// Provider registered by the integrated connection, if any. This is an
    /// identifier, not a token; it is persisted so `serve --node` can attach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<ProviderId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderBinding>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .field("provider_id", &self.provider_id)
            .field("providers", &self.providers)
            .finish()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WriteAccess {
    All,
    Kinds(BTreeSet<String>),
    None,
}

impl Credentials {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let directory = ProtectedDir::open(dir).map_err(|error| {
            format!(
                "cannot open node directory {}: {error} (the directory must be owner-only, mode 0700)",
                dir.display()
            )
        })?;
        let bytes = directory.read(CREDENTIALS_FILE, MAX_CREDENTIALS_BYTES).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "node credentials are missing ({}); run `wiki-server connect --node {}` first",
                    dir.join(CREDENTIALS_FILE).display(),
                    dir.display()
                )
            } else if error.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "{} must be a regular owner-only file with mode 0600",
                    dir.join(CREDENTIALS_FILE).display()
                )
            } else {
                format!(
                    "cannot read {}: {error}",
                    dir.join(CREDENTIALS_FILE).display()
                )
            }
        })?;
        let credentials: Self = serde_json::from_slice(&bytes).map_err(|_| {
            format!(
                "{} is not valid Harmion credentials JSON",
                dir.join(CREDENTIALS_FILE).display()
            )
        })?;
        credentials.validate()?;
        Ok(credentials)
    }

    /// Load existing credentials when present. A missing file is not an
    /// error: it distinguishes a first connection from a reconnect whose
    /// previous app should be revoked.
    pub fn load_optional(dir: &Path) -> Result<Option<Self>, String> {
        if !dir.join(CREDENTIALS_FILE).exists() {
            return Ok(None);
        }
        Self::load(dir).map(Some)
    }

    /// Atomic replace through `ProtectedDir`, which creates the temporary file
    /// with mode 0600 and rejects symlinks or shared ownership.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        self.validate()?;
        let directory = ProtectedDir::open(dir)
            .map_err(|error| format!("cannot open node directory {}: {error}", dir.display()))?;
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("cannot encode node credentials: {error}"))?;
        bytes.push(b'\n');
        directory
            .replace(CREDENTIALS_FILE, &bytes)
            .map_err(|error| {
                format!(
                    "cannot write {} (mode 0600): {error}",
                    dir.join(CREDENTIALS_FILE).display()
                )
            })
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != CREDENTIALS_VERSION {
            return Err(format!(
                "unsupported credentials version {} (expected {CREDENTIALS_VERSION})",
                self.version
            ));
        }
        protocol::unhex::<32>(&self.access_token)
            .map_err(|_| "credentials contain an invalid access token".to_owned())?;
        protocol::unhex::<32>(&self.refresh_token)
            .map_err(|_| "credentials contain an invalid refresh token".to_owned())?;
        protocol::unhex::<32>(&self.client_id)
            .map_err(|_| "credentials contain an invalid client_id".to_owned())?;
        if self.expires_at <= 0 {
            return Err("credentials contain an invalid expiry".to_owned());
        }
        Ok(())
    }

    pub fn access_bytes(&self) -> Result<[u8; 32], String> {
        protocol::unhex::<32>(&self.access_token)
            .map_err(|_| "credentials contain an invalid access token".to_owned())
    }

    /// True when the access token is expired or inside the refresh skew.
    pub fn needs_refresh(&self, now_seconds: i64) -> bool {
        self.expires_at.saturating_sub(now_seconds) <= REFRESH_SKEW_SECONDS
    }

    pub fn write_access(&self) -> WriteAccess {
        match parse_scope(&self.scope) {
            Ok(grants) => match grants.write {
                Some(FilterSpec::All) => WriteAccess::All,
                Some(FilterSpec::Kinds { kinds }) => {
                    let kinds = kinds.into_iter().collect::<BTreeSet<_>>();
                    if kinds.is_empty() {
                        WriteAccess::None
                    } else {
                        WriteAccess::Kinds(kinds)
                    }
                }
                None => WriteAccess::None,
            },
            Err(_) => WriteAccess::None,
        }
    }

    /// Interpreter v2 namespace patterns granted to this app. `parse_scope`
    /// rejects malformed patterns, so an unreadable scope grants nothing.
    pub fn provide_patterns(&self) -> Vec<String> {
        parse_scope(&self.scope)
            .map(|grants| grants.provide_patterns)
            .unwrap_or_default()
    }

    /// Kind names that the current grant does not allow this app to write.
    pub fn missing_write_kinds<'a>(
        &self,
        kinds: impl IntoIterator<Item = &'a String>,
    ) -> Vec<String> {
        match self.write_access() {
            WriteAccess::All => Vec::new(),
            WriteAccess::None => kinds.into_iter().cloned().collect(),
            WriteAccess::Kinds(allowed) => kinds
                .into_iter()
                .filter(|kind| !allowed.contains(*kind))
                .cloned()
                .collect(),
        }
    }

    /// Apply a rotated token pair. The refresh token changes on every use, so
    /// callers must persist the result before making the next request.
    pub fn apply_refresh(&mut self, tokens: OAuthTokens, now_seconds: i64) {
        self.access_token = tokens.access_token;
        self.refresh_token = tokens.refresh_token;
        self.expires_at = now_seconds.saturating_add(tokens.expires_in);
        self.scope = tokens.scope;
    }
}

pub fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

pub fn connection_info(dir: &Path) -> Result<ConnectionInfo, String> {
    let directory = ProtectedDir::open(dir)
        .map_err(|error| format!("cannot open node directory {}: {error}", dir.display()))?;
    let bytes = directory.read(CONNECTION_FILE, 150_000).map_err(|error| {
        format!(
            "cannot read {}: {error}; is this an initialized Harmion node?",
            dir.join(CONNECTION_FILE).display()
        )
    })?;
    let info: ConnectionInfo = serde_json::from_slice(&bytes).map_err(|_| {
        format!(
            "{} is not a valid Harmion connection file",
            dir.join(CONNECTION_FILE).display()
        )
    })?;
    harmion_client::validate_connection(&info).map_err(|_| {
        format!(
            "{} contains an invalid connection",
            dir.join(CONNECTION_FILE).display()
        )
    })?;
    Ok(info)
}

/// Map a refresh failure to an actionable message. `invalid_grant` (and a bare
/// HTTP 400 from the token endpoint) means the refresh family is gone; all
/// other failures are transient and leave the on-disk credentials intact.
pub fn refresh_failure_message(dir: &Path, error: &ClientError) -> String {
    let reconnect = format!(
        "the node refresh token was consumed, expired or revoked; run `wiki-server connect --node {}` again",
        dir.display()
    );
    match error {
        ClientError::OAuth(code) if code == "invalid_grant" => reconnect,
        ClientError::Api(api) if api.status == 400 => reconnect,
        ClientError::Transport | ClientError::Timeout => format!(
            "cannot reach the node token endpoint ({}); the saved credentials were not changed",
            dir.display()
        ),
        ClientError::Api(api) => format!(
            "node token endpoint returned HTTP {}; the saved credentials were not changed",
            api.status
        ),
        _ => format!("node token refresh failed ({error}); the saved credentials were not changed"),
    }
}

/// A `write` filter from the CLI. `None` keeps the caller's requested kinds.
pub fn filter_spec(all: bool, kinds: Vec<String>) -> Option<FilterSpec> {
    if all {
        Some(FilterSpec::All)
    } else if kinds.is_empty() {
        None
    } else {
        Some(FilterSpec::Kinds { kinds })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{fs, os::unix::fs::PermissionsExt};
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    const ACCESS: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const REFRESH: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const CLIENT: &str = "3333333333333333333333333333333333333333333333333333333333333333";

    fn credentials() -> Credentials {
        Credentials {
            version: 1,
            client_id: CLIENT.to_owned(),
            access_token: ACCESS.to_owned(),
            refresh_token: REFRESH.to_owned(),
            expires_at: 1_000,
            scope: "read:kind:d2lraQ write:all".to_owned(),
            provider_id: None,
            providers: Vec::new(),
        }
    }

    struct TempDir {
        path: std::path::PathBuf,
    }
    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "harmion-wiki-auth-{name}-{}-{}-{}",
                std::process::id(),
                now_seconds(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self { path }
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn refresh_is_selected_before_expiry_using_the_skew() {
        let credentials = credentials();
        assert!(!credentials.needs_refresh(0));
        assert!(!credentials.needs_refresh(939)); // 61 seconds left
        assert!(credentials.needs_refresh(940)); // exactly the 60 second skew
        assert!(credentials.needs_refresh(1_001));
        let mut refreshed = credentials.clone();
        refreshed.apply_refresh(
            OAuthTokens {
                access_token: CLIENT.to_owned(),
                refresh_token: REFRESH.to_owned(),
                expires_in: 600,
                scope: "write:kind:d2lraQ".to_owned(),
            },
            1_000,
        );
        assert_eq!(refreshed.expires_at, 1_600);
        assert!(!refreshed.needs_refresh(1_539));
        assert!(refreshed.needs_refresh(1_540));
    }

    #[test]
    fn credentials_round_trip_with_mode_0600() {
        let directory = TempDir::new("roundtrip");
        let credentials = credentials();
        credentials.save(&directory.path).unwrap();
        let path = directory.path.join(CREDENTIALS_FILE);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "credentials.json must be owner-only");
        assert_eq!(Credentials::load(&directory.path).unwrap(), credentials);
        assert!(!format!("{credentials:?}").contains(ACCESS));
        assert!(!format!("{credentials:?}").contains(REFRESH));
    }

    #[test]
    fn credentials_persist_all_provider_bindings() {
        let directory = TempDir::new("providers");
        let mut value = credentials();
        value.providers = vec![
            ProviderBinding {
                name: "wiki/backlinks".to_owned(),
                provider_id: "11".repeat(32),
            },
            ProviderBinding {
                name: "wiki/outline".to_owned(),
                provider_id: "22".repeat(32),
            },
        ];
        value.save(&directory.path).unwrap();
        let loaded = Credentials::load(&directory.path).unwrap();
        assert_eq!(loaded.providers, value.providers);
    }

    #[test]
    fn credentials_persist_the_registered_provider_id() {
        let directory = TempDir::new("provider");
        let mut credentials = credentials();
        credentials.provider_id = Some(ProviderId([0x2a; 32]));
        credentials.save(&directory.path).unwrap();
        let path = directory.path.join(CREDENTIALS_FILE);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let loaded = Credentials::load(&directory.path).unwrap();
        assert_eq!(loaded.provider_id, Some(ProviderId([0x2a; 32])));
        // Credentials written before provider registration stay readable.
        let mut old = serde_json::to_value(credentials).unwrap();
        old.as_object_mut().unwrap().remove("provider_id");
        fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            Credentials::load(&directory.path).unwrap().provider_id,
            None
        );
    }

    #[test]
    fn credentials_with_permissive_mode_are_rejected() {
        let directory = TempDir::new("mode");
        credentials().save(&directory.path).unwrap();
        let path = directory.path.join(CREDENTIALS_FILE);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let error = Credentials::load(&directory.path).unwrap_err();
        assert!(error.contains("0600"), "{error}");
    }

    #[test]
    fn missing_credentials_tell_the_user_to_connect() {
        let directory = TempDir::new("missing");
        let error = Credentials::load(&directory.path).unwrap_err();
        assert!(error.contains("wiki-server connect"), "{error}");
    }

    #[test]
    fn write_scope_accepts_only_granted_kinds() {
        let mut credentials = credentials();
        assert_eq!(credentials.write_access(), WriteAccess::All);
        assert!(
            credentials
                .missing_write_kinds(["wiki".to_owned()].iter())
                .is_empty()
        );

        credentials.scope = "read:kind:d2lraQ write:kind:d2lraQ write:kind:bGVkZ2Vy".to_owned();
        assert_eq!(
            credentials.write_access(),
            WriteAccess::Kinds(["wiki".to_owned(), "ledger".to_owned()].into())
        );
        assert!(
            credentials
                .missing_write_kinds(["wiki".to_owned(), "ledger".to_owned()].iter())
                .is_empty()
        );
        assert_eq!(
            credentials.missing_write_kinds(
                ["wiki".to_owned(), "ledger".to_owned(), "free".to_owned()].iter()
            ),
            ["free".to_owned()]
        );

        credentials.scope = "read:kind:d2lraQ".to_owned();
        assert_eq!(credentials.write_access(), WriteAccess::None);
        assert_eq!(
            credentials.missing_write_kinds(["wiki".to_owned()].iter()),
            ["wiki".to_owned()]
        );
    }

    #[test]
    fn invalid_grant_is_a_reconnect_error() {
        let directory = TempDir::new("reconnect");
        let message = refresh_failure_message(
            &directory.path,
            &ClientError::OAuth("invalid_grant".to_owned()),
        );
        assert!(message.contains("wiki-server connect"), "{message}");
    }
}
