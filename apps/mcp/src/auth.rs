//! OAuth credentials and client construction for the Harmion MCP server.
//!
//! Tokens live only in `<state_dir>/mcp-credentials.json` (mode 0600, owner-only
//! directory). They are never written to logs, status output or errors.
//! Access tokens are short lived and refresh tokens rotate on every use, so
//! every component that may refresh resolves credentials through the
//! process-wide [`RefreshGate::shared`] gate.

use std::{
    collections::BTreeSet,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use harmion_client::protocol::{self, ConnectionInfo, FilterSpec};
use harmion_client::{
    Client, CredentialSource, Error as ClientError, OAuthTokens, ProtectedDir, RefreshGate,
    StoredCredential, encode_reauth_marker, parse_scope, reauth_marker_matches,
};
use serde::{Deserialize, Serialize};

pub const CREDENTIALS_FILE: &str = "mcp-credentials.json";
pub const CONNECTION_FILE: &str = "connection.json";
pub const CREDENTIALS_LOCK: &str = "mcp-credentials.lock";
pub const CREDENTIALS_REAUTH_FILE: &str = "mcp-credentials.reauth";
const CREDENTIALS_VERSION: u32 = 1;
const MAX_CREDENTIALS_BYTES: usize = 64 * 1024;
/// Refresh shortly before the node would reject the access token.
pub const REFRESH_SKEW_SECONDS: i64 = 60;

/// The process-wide refresh gate shared by every App API call in this server.
pub fn shared_refresh_gate() -> RefreshGate {
    RefreshGate::shared()
}

/// Reads and writes `<state_dir>/mcp-credentials.json` for [`RefreshGate`]. The
/// gate reloads on every entry, so a rotation performed by another component
/// is adopted without presenting the old refresh token again.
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

    fn save(&self, expected: &StoredCredential, tokens: &OAuthTokens) -> Result<(), ClientError> {
        let mut credentials =
            Credentials::load(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        if credentials.client_id != expected.client_id {
            return Err(ClientError::CredentialReplaced);
        }
        if credentials.refresh_token != expected.refresh_token {
            let already_new = credentials.access_token == tokens.access_token
                && credentials.refresh_token == tokens.refresh_token;
            if !already_new {
                return Err(ClientError::CredentialReplaced);
            }
            self.clear_reauth_required(expected)?;
            return Ok(());
        }
        credentials.apply_refresh(tokens.clone(), now_seconds());
        credentials
            .save(&self.dir)
            .map_err(|_| ClientError::InvalidResponse)?;
        let _ = self.clear_reauth_required(expected);
        Ok(())
    }

    fn lock(&self) -> harmion_client::CredentialLockFuture<'_> {
        let dir = self.dir.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let file = lock_credentials(&dir).map_err(|_| ClientError::InvalidResponse)?;
                Ok(Box::new(file) as Box<dyn harmion_client::CredentialLock>)
            })
            .await
            .map_err(|_| ClientError::InvalidResponse)?
        })
    }

    fn lock_sync(&self) -> Result<Box<dyn harmion_client::CredentialLock>, ClientError> {
        let file = lock_credentials(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        Ok(Box::new(file))
    }

    fn mark_reauth_required(&self, credential: &StoredCredential) -> Result<(), ClientError> {
        let directory = ProtectedDir::open(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        directory
            .replace(CREDENTIALS_REAUTH_FILE, &encode_reauth_marker(credential))
            .map_err(|_| ClientError::InvalidResponse)
    }

    fn clear_reauth_required(&self, _credential: &StoredCredential) -> Result<(), ClientError> {
        let directory = ProtectedDir::open(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        directory
            .remove(CREDENTIALS_REAUTH_FILE)
            .map_err(|_| ClientError::InvalidResponse)
    }

    fn requires_reauth(&self, credential: &StoredCredential) -> Result<bool, ClientError> {
        let directory = ProtectedDir::open(&self.dir).map_err(|_| ClientError::InvalidResponse)?;
        match directory.read(CREDENTIALS_REAUTH_FILE, 4096) {
            Ok(bytes) => Ok(reauth_marker_matches(credential, &bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(ClientError::InvalidResponse),
        }
    }
}

pub fn credential_source(dir: &Path) -> Arc<FileCredentialSource> {
    Arc::new(FileCredentialSource::new(dir))
}

/// Serialize refresh-token rotation across processes sharing a state
/// directory (`connect`, `status`, and a later `serve`). The lock file is
/// owner-only like the credential file.
pub fn lock_credentials(dir: &Path) -> Result<std::fs::File, String> {
    let path = dir.join(CREDENTIALS_LOCK);
    harmion_client::open_credential_lock(&path)
        .map_err(|error| format!("cannot lock {}: {error}", path.display()))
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
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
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
                "cannot open state directory {}: {error} (the directory must be owner-only, mode 0700)",
                dir.display()
            )
        })?;
        let bytes = directory
            .read(CREDENTIALS_FILE, MAX_CREDENTIALS_BYTES)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    format!(
                        "credentials are missing ({}); run `harmion-mcp connect --node {}` first",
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

    /// Load existing credentials when present. A missing file is not an error:
    /// it distinguishes a first connection from a reconnect whose previous app
    /// should be revoked.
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
            .map_err(|error| format!("cannot open state directory {}: {error}", dir.display()))?;
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("cannot encode credentials: {error}"))?;
        bytes.push(b'\n');
        directory
            .replace(CREDENTIALS_FILE, &bytes)
            .map_err(|error| {
                format!(
                    "cannot write {} (mode 0600): {error}",
                    dir.join(CREDENTIALS_FILE).display()
                )
            })?;
        let _ = directory.remove(CREDENTIALS_REAUTH_FILE);
        Ok(())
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

/// Map a refresh failure to an actionable message. `invalid_grant` means the
/// refresh family is gone; other failures are transient and leave the on-disk
/// credentials intact.
pub fn refresh_failure_message(dir: &Path, error: &ClientError) -> String {
    let reconnect = format!(
        "the node refresh token was consumed, expired or revoked; run `harmion-mcp connect` again (state dir {})",
        dir.display()
    );
    match error {
        ClientError::OAuth(code) if code == "invalid_grant" => reconnect,
        ClientError::Api(api) if api.status == 400 => reconnect,
        ClientError::ReauthenticationRequired
        | ClientError::CredentialReplaced
        | ClientError::ResponseLost => reconnect,
        ClientError::Unreachable
        | ClientError::Io(_)
        | ClientError::Transport
        | ClientError::Timeout => format!(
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

/// Build a fresh [`Client`] for one request.
///
/// Each client owns its own HTTP connection, so a long-running `interpreter-watch`
/// or `interpreter-call` never blocks a `cancel` or another tool call. Every
/// client reloads credentials through the shared refresh gate and therefore
/// coordinates refresh-token rotation with the rest of the process.
#[derive(Clone)]
pub struct ClientFactory {
    info: ConnectionInfo,
    source: Arc<FileCredentialSource>,
    gate: RefreshGate,
}

impl ClientFactory {
    pub fn new(info: ConnectionInfo, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            info,
            source: Arc::new(FileCredentialSource::new(state_dir)),
            gate: RefreshGate::shared(),
        }
    }

    pub fn info(&self) -> &ConnectionInfo {
        &self.info
    }

    pub fn credential_source(&self) -> Arc<dyn CredentialSource> {
        let source: Arc<dyn CredentialSource> = self.source.clone();
        source
    }

    pub fn client(&self) -> Result<Client, ClientError> {
        Client::from_source(
            self.info.clone(),
            self.credential_source(),
            self.gate.clone(),
        )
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
            scope: "read:all write:kind:YWdlbnQ".to_owned(),
        }
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "harmion-mcp-auth-{name}-{}-{}-{}",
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
    fn credentials_round_trip_with_mode_0600() {
        let directory = TempDir::new("roundtrip");
        let credentials = credentials();
        credentials.save(&directory.path).unwrap();
        let path = directory.path.join(CREDENTIALS_FILE);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mcp-credentials.json must be owner-only");
        assert_eq!(Credentials::load(&directory.path).unwrap(), credentials);
        assert!(!format!("{credentials:?}").contains(ACCESS));
        assert!(!format!("{credentials:?}").contains(REFRESH));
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
        assert!(error.contains("harmion-mcp connect"), "{error}");
    }

    #[test]
    fn write_scope_reads_the_agent_kind_grant() {
        let mut credentials = credentials();
        assert_eq!(
            credentials.write_access(),
            WriteAccess::Kinds(["agent".to_owned()].into())
        );
        assert!(
            credentials
                .missing_write_kinds(["agent".to_owned()].iter())
                .is_empty()
        );
        assert_eq!(
            credentials.missing_write_kinds(["wiki".to_owned()].iter()),
            ["wiki".to_owned()]
        );
        credentials.scope = "read:all".to_owned();
        assert_eq!(credentials.write_access(), WriteAccess::None);
    }

    #[test]
    fn client_factory_builds_independent_clients_from_saved_credentials() {
        let directory = TempDir::new("factory");
        credentials().save(&directory.path).unwrap();
        let info = ConnectionInfo {
            version: protocol::CONNECTION_INFO_VERSION,
            cluster_id: "aa".repeat(32),
            node_id: "bb".repeat(32),
            socket: Some("/tmp/harmion-mcp-test.sock".to_owned()),
            endpoint: None,
            certificate: None,
        };
        let factory = ClientFactory::new(info, &directory.path);
        let first = factory.client().unwrap();
        let second = factory.client().unwrap();
        // Both clients exist independently; no shared single connection object.
        drop(first);
        drop(second);
    }

    #[test]
    fn invalid_grant_is_a_reconnect_error() {
        let directory = TempDir::new("reconnect");
        let message = refresh_failure_message(
            &directory.path,
            &ClientError::OAuth("invalid_grant".to_owned()),
        );
        assert!(message.contains("harmion-mcp connect"), "{message}");
    }

    #[test]
    fn mcp_and_wiki_credentials_do_not_collide_in_the_same_node_directory() {
        assert_eq!(CREDENTIALS_FILE, "mcp-credentials.json");
        assert_eq!(CREDENTIALS_LOCK, "mcp-credentials.lock");
        let directory = TempDir::new("separate-files");
        let wiki_credentials = serde_json::json!({
            "version": 1,
            "client_id": "aa".repeat(32),
            "access_token": "bb".repeat(32),
            "refresh_token": "cc".repeat(32),
            "expires_at": 1_000,
            "scope": "read:all",
        });
        let wiki_path = directory.path.join("credentials.json");
        fs::write(
            &wiki_path,
            serde_json::to_vec_pretty(&wiki_credentials).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&wiki_path, fs::Permissions::from_mode(0o600)).unwrap();

        let mut mcp_credentials = credentials();
        mcp_credentials.client_id = "dd".repeat(32);
        mcp_credentials.save(&directory.path).unwrap();
        let _lock = lock_credentials(&directory.path).unwrap();
        let source = FileCredentialSource::new(&directory.path);
        let stored = source.load().unwrap();
        assert_eq!(stored.client_id, "dd".repeat(32));
        assert_eq!(stored.access_token, ACCESS.to_owned());
        assert_eq!(stored.refresh_token, REFRESH.to_owned());
        let wiki: serde_json::Value =
            serde_json::from_slice(&fs::read(&wiki_path).unwrap()).unwrap();
        assert_eq!(wiki["client_id"], "aa".repeat(32));
        assert_eq!(wiki["access_token"], "bb".repeat(32));
        assert!(directory.path.join("mcp-credentials.lock").exists());
        assert!(!directory.path.join("credentials.lock").exists());
    }

    #[test]
    fn mcp_marker_is_durable_and_cleared_by_a_new_connection() {
        let directory = TempDir::new("mcp-marker");
        let credentials = credentials();
        credentials.save(&directory.path).unwrap();
        let stored = StoredCredential {
            client_id: credentials.client_id.clone(),
            access_token: credentials.access_token.clone(),
            refresh_token: credentials.refresh_token.clone(),
        };
        let source = FileCredentialSource::new(&directory.path);
        source.mark_reauth_required(&stored).unwrap();
        assert!(
            FileCredentialSource::new(&directory.path)
                .requires_reauth(&stored)
                .unwrap()
        );
        let mut replacement = credentials;
        replacement.refresh_token = "aa".repeat(32);
        replacement.save(&directory.path).unwrap();
        assert!(
            !FileCredentialSource::new(&directory.path)
                .requires_reauth(&StoredCredential {
                    client_id: replacement.client_id.clone(),
                    access_token: replacement.access_token.clone(),
                    refresh_token: replacement.refresh_token.clone(),
                })
                .unwrap()
        );
    }

    #[test]
    fn mcp_save_rejects_a_replaced_connection() {
        let directory = TempDir::new("mcp-replace");
        let credentials = credentials();
        credentials.save(&directory.path).unwrap();
        let expected = StoredCredential {
            client_id: credentials.client_id.clone(),
            access_token: credentials.access_token.clone(),
            refresh_token: credentials.refresh_token.clone(),
        };
        let source = FileCredentialSource::new(&directory.path);
        let mut replacement = credentials;
        replacement.client_id = "44".repeat(32);
        replacement.access_token = "55".repeat(32);
        replacement.refresh_token = "66".repeat(32);
        replacement.save(&directory.path).unwrap();
        let error = source
            .save(
                &expected,
                &OAuthTokens {
                    access_token: "77".repeat(32),
                    refresh_token: "88".repeat(32),
                    expires_in: 600,
                    scope: "read:all".into(),
                },
            )
            .unwrap_err();
        assert!(
            matches!(error, ClientError::CredentialReplaced),
            "{error:?}"
        );
        let persisted = Credentials::load(&directory.path).unwrap();
        assert_eq!(persisted.client_id, "44".repeat(32));
        assert_eq!(persisted.access_token, "55".repeat(32));
        assert_eq!(persisted.refresh_token, "66".repeat(32));
    }
}
