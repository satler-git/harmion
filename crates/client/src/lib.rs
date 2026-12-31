//! Native App API client. Does not open node databases or execute node use cases.
pub use harmion_local::{ProtectedDir, open_credential_lock};
pub use harmion_protocol as protocol;
mod error;
mod export_directory;
mod frontier;
pub mod management;
mod oauth;
mod provider;
mod resolution;
mod subscription;
mod subscription_cache;
mod view;
pub use error::{ApiError, ApiErrorCode, Error};
pub use frontier::FrontierWait;
pub use management::{ManagementClient, ManagementSubscription};
pub use oauth::{
    CredentialLock, CredentialLockFuture, CredentialSource, OAuthTokens, RefreshGate,
    RefreshOutcome, StoredCredential, TokenRefresher, encode_reauth_marker, parse_scope,
    reauth_marker_matches,
};
pub use protocol::frontier::Frontier;
pub use provider::{ProviderClient, ProviderEvent};
pub use subscription::{Subscription, SubscriptionCheckpoint, SubscriptionNotification};
pub use subscription_cache::{
    CacheNotification, CachePrincipal, MAX_CACHE_BYTES, SubscriptionCache,
    SubscriptionCacheSnapshot, SubscriptionCacheState,
};
pub use view::ViewPage;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use protocol::connect::{ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest};
use protocol::interpreter::{
    CallRequest, CallResponse, CancelResponse, DescribeRequest, InvocationId, ListResponse,
    ProviderDescription, ProviderId, ProviderManifest, RegisterResponse, UnregisterResponse,
    WatchRequest, WatchResponse,
};
use protocol::query::{Condition, QueryCursor, QueryRequest};
use protocol::search::{SearchCursor, SearchField, SearchPage, SearchRequest};
use protocol::{
    CONNECTION_INFO_VERSION, ConnectionInfo, GrantSpec, MAX_APP_RESPONSE_BYTES, MAX_RECORD_BYTES,
    TLS_NAME,
};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream, UnixStream},
    time::timeout,
};
use tokio_rustls::TlsConnector;

const DEADLINE: Duration = Duration::from_secs(60);
pub(crate) const RESUME_WAIT_HEADER: &str = "x-harmion-resume-wait";

/// Whether a `resume` waits for a change or only confirms the current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResumeWait {
    Wait,
    None,
}

impl ResumeWait {
    fn header_value(self) -> Option<&'static str> {
        match self {
            Self::Wait => None,
            Self::None => Some("none"),
        }
    }
}

/// The `ring` crypto backend is kept deliberately: rustls 0.23.48 deprecated
/// `crypto::ring::default_provider` because `ring` has no post-quantum
/// algorithms, and this backend exposes no other provider constructor.
/// Switching to `aws-lc-rs` for post-quantum support is a separate decision.
#[allow(deprecated)]
pub(crate) fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Abort the transport when the request or its response consumer is dropped.
struct Connection(tokio::task::JoinHandle<()>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn random_id() -> Result<[u8; 32], Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::InvalidRequest)?;
    Ok(bytes)
}

impl From<protocol::CodecError> for Error {
    fn from(_: protocol::CodecError) -> Self {
        Self::InvalidRequest
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::InvalidRequest
    }
}

pub(crate) async fn api_error(response: Response<Incoming>) -> Error {
    let status = response.status().as_u16();
    let body = Limited::new(response.into_body(), MAX_APP_RESPONSE_BYTES)
        .collect()
        .await
        .map(|body| body.to_bytes().to_vec())
        .unwrap_or_default();
    error::parse_api_error(status, body)
}

/// No Debug implementation: the bearer credential must never enter diagnostics.
pub struct Client {
    transport: Transport,
    info: ConnectionInfo,
    credential: RwLock<[u8; 32]>,
    token_format: protocol::TokenFormat,
    refresh: Option<Arc<RefreshConfig>>,
    /// Per-client deadline for the local OAuth token endpoint. Normal App API
    /// calls keep their operation-specific deadlines in `call_bytes`.
    token_deadline: Duration,
}

struct RefreshConfig {
    gate: RefreshGate,
    source: Arc<dyn CredentialSource>,
}

enum Transport {
    Unix(PathBuf),
    Tls {
        endpoint: SocketAddr,
        certificate: Vec<u8>,
        tls: Arc<ClientConfig>,
    },
}

/// Type-erased bidirectional stream for the two supported local transports.
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

impl Client {
    pub fn new(info: ConnectionInfo, credential: [u8; 32]) -> Result<Self, Error> {
        Ok(Self {
            transport: parse_connection(&info)?,
            info,
            credential: RwLock::new(credential),
            token_format: protocol::TokenFormat::V1,
            refresh: None,
            token_deadline: DEADLINE,
        })
    }

    /// Attach a credential source and refresh gate so a 401 refreshes once
    /// through the shared single-flight gate and retries the request.
    pub fn with_refresh(mut self, source: Arc<dyn CredentialSource>, gate: RefreshGate) -> Self {
        self.refresh = Some(Arc::new(RefreshConfig { gate, source }));
        self
    }

    /// Attach a credential source using the process-wide shared refresh gate.
    pub fn with_shared_refresh(self, source: Arc<dyn CredentialSource>) -> Self {
        self.with_refresh(source, RefreshGate::shared())
    }

    #[cfg(test)]
    pub(crate) fn with_token_deadline(mut self, deadline: Duration) -> Self {
        self.token_deadline = deadline;
        self
    }

    /// Build a client whose initial credential is loaded from `source`.
    pub fn from_source(
        info: ConnectionInfo,
        source: Arc<dyn CredentialSource>,
        gate: RefreshGate,
    ) -> Result<Self, Error> {
        let credential = gate.load(source.as_ref())?;
        let access =
            protocol::unhex::<32>(&credential.access_token).map_err(|_| Error::InvalidResponse)?;
        Ok(Self::new(info, access)?.with_refresh(source, gate))
    }

    fn credential_bytes(&self) -> [u8; 32] {
        *self.credential.read().expect("credential lock")
    }
}

#[cfg(test)]
pub(crate) fn test_client(transport: Transport, credential: [u8; 32]) -> Client {
    Client {
        transport,
        info: ConnectionInfo {
            version: CONNECTION_INFO_VERSION,
            cluster_id: protocol::hex(&[0; 32]),
            node_id: protocol::hex(&[0; 32]),
            socket: Some("/nonexistent-harmion-test.sock".into()),
            endpoint: None,
            certificate: None,
        },
        credential: RwLock::new(credential),
        token_format: protocol::TokenFormat::V1,
        refresh: None,
        token_deadline: DEADLINE,
    }
}

pub struct QueryPage {
    pub items: Vec<serde_json::Value>,
    pub next: Option<QueryCursor>,
}

pub struct OwnerAssertion {
    pub challenge: [u8; 32],
    pub signature: Vec<u8>,
}

/// Signs the node-issued canonical statement. The node verifies the signature;
/// this trait only keeps the transport independent of the key backend.
pub trait OwnerSigner: Send + Sync {
    fn sign(&self, statement: &[u8]) -> Result<Vec<u8>, Error>;
}

/// OpenSSH signer. `key` may be a public key whose private half is held by
/// ssh-agent, or a private key file. No key material is read by this process.
#[derive(Clone, Debug)]
pub struct SshSigner {
    pub key: PathBuf,
    pub namespace: String,
    /// Effective agent socket (for example 1Password from `IdentityAgent`).
    pub agent_socket: Option<PathBuf>,
}

impl SshSigner {
    pub fn new(key: impl Into<PathBuf>) -> Self {
        Self {
            key: key.into(),
            namespace: protocol::owner::NAMESPACE.to_owned(),
            agent_socket: None,
        }
    }

    pub fn with_agent_socket(key: impl Into<PathBuf>, socket: impl Into<PathBuf>) -> Self {
        Self {
            key: key.into(),
            namespace: protocol::owner::NAMESPACE.to_owned(),
            agent_socket: Some(socket.into()),
        }
    }
}

/// Probe `ssh-add -L` with a short deadline. A locked or unresponsive agent
/// must not hang every CLI/admin startup; callers fall back to a key file.
fn agent_socket() -> Option<PathBuf> {
    if let Some(socket) = std::env::var_os("HARMION_SSH_AUTH_SOCK") {
        return Some(PathBuf::from(socket));
    }
    let current = std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from);
    let output = Command::new("ssh")
        .args(["-G", "harmion.invalid"])
        .output()
        .ok()?;
    let config = String::from_utf8(output.stdout).ok()?;
    let Some(configured) = config
        .lines()
        .find_map(|line| line.strip_prefix("identityagent "))
    else {
        return current;
    };
    let path = PathBuf::from(configured.trim());
    path.exists().then_some(path).or(current)
}

fn agent_keys(socket: Option<&Path>) -> Option<String> {
    use std::{
        io::Read,
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut command = Command::new("ssh-add");
    command
        .arg("-L")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(socket) = socket {
        command.env("SSH_AUTH_SOCK", socket);
    }
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = child.stdout.take()?;
    let mut bytes = Vec::new();
    stdout.read_to_end(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

fn is_key_line(line: &str) -> bool {
    line.starts_with("ssh-")
        || line.starts_with("ecdsa-")
        || line.starts_with("sk-ssh-")
        || line.starts_with("sk-ecdsa-")
}

/// OpenSSH's `SHA256:` fingerprint for an OpenSSH public key line.
pub fn ssh_key_fingerprint(public_key: &str) -> Option<String> {
    let line = public_key
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let mut parts = line.split_whitespace();
    let algorithm = parts.next()?;
    if !(algorithm.starts_with("ssh-")
        || algorithm.starts_with("ecdsa-")
        || algorithm.starts_with("sk-"))
    {
        return None;
    }
    let blob = STANDARD.decode(parts.next()?).ok()?;
    Some(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(blob))
    ))
}

/// Fingerprint of an OpenSSH public key file or private key file. Public key
/// files are parsed directly; private key files go through `ssh-keygen -l`.
pub fn ssh_key_file_fingerprint(path: &Path) -> Option<String> {
    if let Ok(text) = fs::read_to_string(path)
        && let Some(fingerprint) = ssh_key_fingerprint(&text)
    {
        return Some(fingerprint);
    }
    let output = Command::new("ssh-keygen")
        .args(["-l", "-f"])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let fingerprint = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .nth(1)?
        .to_owned();
    fingerprint.starts_with("SHA256:").then_some(fingerprint)
}

fn select_agent_line<'a>(
    mut lines: impl Iterator<Item = &'a str>,
    expected_fingerprints: &[String],
) -> Option<&'a str> {
    if expected_fingerprints.is_empty() {
        return None;
    }
    lines.find(|line| {
        ssh_key_fingerprint(line)
            .is_some_and(|fingerprint| expected_fingerprints.contains(&fingerprint))
    })
}

fn write_agent_key_file(path: &Path, line: &str) -> Option<()> {
    // `ssh-keygen -Y sign -f` reads this file to choose the agent key, so a
    // previous selection must never survive a successful new selection.
    fs::write(path, format!("{line}\n")).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Some(())
}

fn write_agent_signer(line: &str, socket: Option<PathBuf>) -> Option<SshSigner> {
    let home = std::env::var_os("HOME")?;
    let directory = PathBuf::from(home).join(".local/share/harmion");
    fs::create_dir_all(&directory).ok()?;
    // The public key is not secret, but another local user must not be able to
    // swap it and change which agent key signs (CF-9).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&directory, fs::Permissions::from_mode(0o700));
    }
    let path = directory.join("owner-agent.pub");
    write_agent_key_file(&path, line)?;
    Some(match socket {
        Some(socket) => SshSigner::with_agent_socket(path, socket),
        None => SshSigner::new(path),
    })
}

fn agent_key_lines(socket: Option<&Path>) -> Option<Vec<String>> {
    let keys = agent_keys(socket)?;
    Some(
        keys.lines()
            .filter(|line| is_key_line(line))
            .map(str::to_owned)
            .collect(),
    )
}

/// Build a signer from the first (preferably `harmion-owner`) public key
/// exposed by `ssh-add -L`. `ssh-keygen -Y sign -f <public key>` asks the
/// agent for the signature, so no private key is read here.
///
/// This is a best-effort fallback for callers that do not know the node's
/// registered owner credentials. Prefer [`ssh_agent_signer_for`], which never
/// guesses an unrelated agent key.
pub fn ssh_agent_signer() -> Option<SshSigner> {
    let socket = agent_socket();
    let keys = agent_keys(socket.as_deref())?;
    let lines = keys.lines().filter(|line| is_key_line(line));
    let line = lines
        .clone()
        .find(|line| line.contains("harmion-owner") || line.contains("harmion_owner"))
        .or_else(|| lines.into_iter().next())?;
    write_agent_signer(line, socket)
}

/// Build a signer from the first ssh-agent key whose OpenSSH fingerprint is
/// one of the node's active owner credentials. Returns `None` rather than
/// picking an unrelated key when none matches.
pub fn ssh_agent_signer_for(expected_fingerprints: &[String]) -> Option<SshSigner> {
    let socket = agent_socket();
    let keys = agent_key_lines(socket.as_deref())?;
    let line = select_agent_line(keys.iter().map(String::as_str), expected_fingerprints)?;
    write_agent_signer(line, socket)
}

/// Fingerprints currently exposed by ssh-agent, for diagnostics.
pub fn ssh_agent_key_fingerprints() -> Option<Vec<String>> {
    let socket = agent_socket();
    let keys = agent_key_lines(socket.as_deref())?;
    Some(
        keys.iter()
            .filter_map(|line| ssh_key_fingerprint(line))
            .collect(),
    )
}

impl OwnerSigner for SshSigner {
    fn sign(&self, statement: &[u8]) -> Result<Vec<u8>, Error> {
        let directory = temp_dir()?;
        let result = (|| {
            let statement_path = directory.join("statement");
            fs::write(&statement_path, statement)?;
            let mut command = Command::new("ssh-keygen");
            command
                .args(["-Y", "sign", "-f"])
                .arg(&self.key)
                .args(["-n", &self.namespace])
                .arg(&statement_path)
                .stdin(Stdio::null())
                .env("LC_ALL", "C");
            if let Some(socket) = &self.agent_socket {
                command.env("SSH_AUTH_SOCK", socket);
            }
            let output = command
                .output()
                .map_err(|error| Error::Signer(error.to_string()))?;
            if !output.status.success() {
                return Err(Error::Signer(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                ));
            }
            let mut path = statement_path.into_os_string();
            path.push(".sig");
            let signature = fs::read(PathBuf::from(path))?;
            if signature.is_empty() {
                return Err(Error::Signer("empty SSH signature".into()));
            }
            Ok(signature)
        })();
        let _ = fs::remove_dir_all(directory);
        result
    }
}

fn temp_dir() -> Result<PathBuf, Error> {
    let base = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = base.join(format!("harmion-owner-sign-{}-{nanos}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&path)?;
    Ok(path)
}

impl Client {
    /// Connect with an OAuth access token using the node's pinned App API certificate.
    pub fn from_directory_with_token(path: impl AsRef<Path>, token: &str) -> Result<Self, Error> {
        let credential = protocol::unhex(token).map_err(|_| Error::InvalidRequest)?;
        Self::new(
            Self::read_connection(&ProtectedDir::open(path)?)?,
            credential,
        )
    }

    fn read_connection(directory: &ProtectedDir) -> Result<ConnectionInfo, Error> {
        serde_json::from_slice(&directory.read("connection.json", 150_000)?)
            .map_err(|_| Error::InvalidDiscovery)
    }

    /// Request self-describing edit tokens where the node supports them. Old
    /// Request self-describing edit tokens where the node supports them. Old
    /// nodes ignore the header and keep returning V1 tokens.
    pub fn with_token_format(mut self, format: protocol::TokenFormat) -> Self {
        self.token_format = format;
        self
    }

    pub async fn call(&self, operation: &str, body: &[u8]) -> Result<serde_json::Value, Error> {
        self.call_with(operation, body, None).await
    }

    pub async fn call_with(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
    ) -> Result<serde_json::Value, Error> {
        self.call_mode(operation, body, owner, false).await
    }

    async fn call_read_only(
        &self,
        operation: &str,
        body: &[u8],
    ) -> Result<serde_json::Value, Error> {
        self.call_mode(operation, body, None, true).await
    }

    async fn call_mode(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
    ) -> Result<serde_json::Value, Error> {
        self.call_mode_with(operation, body, owner, read_only, ResumeWait::Wait)
            .await
    }

    async fn call_mode_with(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
        resume_wait: ResumeWait,
    ) -> Result<serde_json::Value, Error> {
        let bytes = self
            .call_bytes(operation, body, owner, read_only, resume_wait)
            .await?;
        protocol::decode_app_json(&bytes).map_err(|_| Error::InvalidResponse)
    }

    async fn call_bytes(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
        resume_wait: ResumeWait,
    ) -> Result<Vec<u8>, Error> {
        let deadline = if operation == "interpreter-call" {
            Duration::from_millis(protocol::interpreter::MAX_TIMEOUT_MS + 5_000)
        } else {
            DEADLINE
        };
        let limit = if operation == "interpreter-call" {
            protocol::interpreter::MAX_RESPONSE_BYTES
        } else {
            MAX_APP_RESPONSE_BYTES
        };
        timeout(deadline, async {
            let (response, _connection) = self
                .request(operation, body, owner, read_only, resume_wait)
                .await?;
            let bytes = Limited::new(response.into_body(), limit)
                .collect()
                .await
                .map_err(|_| Error::InvalidResponse)?
                .to_bytes();
            Ok(bytes.to_vec())
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    /// Verify the pinned TLS leaf before constructing or sending Authorization.
    async fn request(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
        resume_wait: ResumeWait,
    ) -> Result<(Response<Incoming>, Connection), Error> {
        if operation.is_empty()
            || !operation
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-')
            || body.len()
                > if matches!(operation, "original-prepare" | "original-commit") {
                    // `original-commit` carries the record plus up to 128
                    // descriptors, so it may exceed the plain record limit that
                    // the FFI already accepted (CF-8).
                    protocol::MAX_ORIGINAL_UPLOAD + MAX_RECORD_BYTES
                } else {
                    MAX_RECORD_BYTES
                }
        {
            return Err(Error::InvalidRequest);
        }
        let credential = self.credential_bytes();
        let (response, connection) = self
            .request_once(credential, operation, body, owner, read_only, resume_wait)
            .await?;
        if response.status() == hyper::StatusCode::OK {
            return Ok((response, connection));
        }
        if response.status() == hyper::StatusCode::UNAUTHORIZED
            && self.refresh.is_some()
            && operation != "oauth-token"
        {
            let mut credential = credential;
            let mut connection = Some(connection);
            let mut actual_refresh = false;
            let mut gate_entries = 0u8;
            loop {
                // Drop the rejected connection before entering the refresh gate.
                drop(connection.take());
                gate_entries += 1;
                let outcome = self.refresh_after_unauthorized(credential).await?;
                if outcome.refreshed {
                    actual_refresh = true;
                }
                credential = self.credential_bytes();
                let (response, next_connection) = self
                    .request_once(credential, operation, body, owner, read_only, resume_wait)
                    .await?;
                if response.status() == hyper::StatusCode::OK {
                    return Ok((response, next_connection));
                }
                if response.status() == hyper::StatusCode::UNAUTHORIZED
                    && !actual_refresh
                    && gate_entries < 2
                {
                    // Another component had rotated the credential to a token
                    // that is also expired. Re-enter the gate once so a real
                    // refresh can run; actual refresh is capped at one.
                    connection = Some(next_connection);
                    continue;
                }
                return Err(api_error(response).await);
            }
        }
        Err(api_error(response).await)
    }

    fn build_request(
        &self,
        credential: [u8; 32],
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
        resume_wait: ResumeWait,
    ) -> Result<Request<Full<Bytes>>, Error> {
        let mut authorization =
            hyper::header::HeaderValue::from_str(&format!("Bearer {}", protocol::hex(&credential)))
                .map_err(|_| Error::InvalidRequest)?;
        authorization.set_sensitive(true);
        let mut builder = Request::post(format!("/app/v1/{operation}"))
            .header("host", TLS_NAME)
            .header("authorization", authorization)
            .header("content-type", "application/octet-stream");
        if let Some(owner) = owner {
            builder = builder
                .header(
                    protocol::owner::CHALLENGE_HEADER,
                    protocol::hex(&owner.challenge),
                )
                .header(
                    protocol::owner::SIGNATURE_HEADER,
                    URL_SAFE_NO_PAD.encode(&owner.signature),
                );
        }
        if read_only {
            builder = builder.header(protocol::EDIT_TOKENS_HEADER, "none");
        }
        if self.token_format == protocol::TokenFormat::V2 {
            builder = builder.header(
                protocol::EDIT_TOKEN_FORMAT_HEADER,
                protocol::TokenFormat::V2.header_value(),
            );
        }
        if let Some(value) = resume_wait.header_value() {
            builder = builder.header(RESUME_WAIT_HEADER, value);
        }
        let request = builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(|_| Error::InvalidRequest)?;
        Ok(request)
    }

    async fn request_once(
        &self,
        credential: [u8; 32],
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
        resume_wait: ResumeWait,
    ) -> Result<(Response<Incoming>, Connection), Error> {
        let stream = open_transport(&self.transport).await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| Error::Transport)?;
        let connection = tokio::spawn(async move {
            let _ = connection.await;
        });
        let connection = Connection(connection);
        let request =
            self.build_request(credential, operation, body, owner, read_only, resume_wait)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| Error::Transport)?;
        Ok((response, connection))
    }

    /// Send the local OAuth token request with a strict send-phase split.
    ///
    /// Connection establishment failures are reported as [`Error::Unreachable`]:
    /// the node never received the refresh token and retrying is safe. Once the
    /// HTTP request has been sent, a timeout, reset, or malformed reply is
    /// [`Error::ResponseLost`] because the node may already have committed a
    /// refresh-token rotation.
    pub(crate) async fn token_call_bytes(
        &self,
        operation: &str,
        body: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if operation.is_empty()
            || !operation
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-')
            || body.len() > MAX_RECORD_BYTES
        {
            return Err(Error::InvalidRequest);
        }
        let credential = self.credential_bytes();
        let request =
            self.build_request(credential, operation, body, None, false, ResumeWait::Wait)?;
        let stream = match timeout(self.token_deadline, open_transport(&self.transport)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(_)) | Err(_) => return Err(Error::Unreachable),
        };
        let (mut sender, connection) = match timeout(
            self.token_deadline,
            hyper::client::conn::http1::handshake(TokioIo::new(stream)),
        )
        .await
        {
            Ok(Ok(pair)) => pair,
            Ok(Err(_)) | Err(_) => return Err(Error::Unreachable),
        };
        let _connection = Connection(tokio::spawn(async move {
            let _ = connection.await;
        }));
        let response = match timeout(self.token_deadline, sender.send_request(request)).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) | Err(_) => return Err(Error::ResponseLost),
        };
        let status = response.status();
        if status == hyper::StatusCode::OK {
            let limited = Limited::new(response.into_body(), MAX_APP_RESPONSE_BYTES);
            let bytes = match timeout(self.token_deadline, limited.collect()).await {
                Ok(Ok(body)) => body.to_bytes().to_vec(),
                Ok(Err(_)) | Err(_) => return Err(Error::ResponseLost),
            };
            return Ok(bytes);
        }
        match timeout(self.token_deadline, api_error(response)).await {
            Ok(error) => Err(error),
            Err(_) => Err(Error::api_status(status.as_u16())),
        }
    }

    async fn refresh_after_unauthorized(&self, failed: [u8; 32]) -> Result<RefreshOutcome, Error> {
        let Some(config) = &self.refresh else {
            return Err(Error::InvalidRequest);
        };
        let token_client = Client::anonymous(self.info.clone())?;
        let outcome = config
            .gate
            .resolve_after_unauthorized(
                &protocol::hex(&failed),
                config.source.as_ref(),
                &token_client,
            )
            .await?;
        let credential = protocol::unhex::<32>(&outcome.credential.access_token)
            .map_err(|_| Error::InvalidResponse)?;
        *self.credential.write().expect("credential lock") = credential;
        Ok(outcome)
    }

    /// Read the current grants for this connection from the node.
    pub async fn permissions(&self) -> Result<GrantSpec, Error> {
        serde_json::from_value(self.call("permissions", &[]).await?)
            .map_err(|_| Error::InvalidResponse)
    }

    pub async fn supports_save_batch(&self) -> Result<bool, Error> {
        Ok(self.call("capabilities", &[]).await?["save_batch_v1"].as_bool() == Some(true))
    }

    pub async fn save_batch(
        &self,
        batch: &protocol::batch::SaveBatch,
    ) -> Result<serde_json::Value, Error> {
        let bytes = protocol::batch::encode_save_batch(batch).map_err(|_| Error::InvalidRequest)?;
        let receipt = self.call("save-batch", &bytes).await?;
        let results = receipt["results"]
            .as_array()
            .ok_or(Error::InvalidResponse)?;
        if receipt["saved"] != true || results.len() != batch.operations.len() {
            return Err(Error::InvalidResponse);
        }
        for item in results {
            let id = item["update_id"].as_str().ok_or(Error::InvalidResponse)?;
            let token = item["edit_token"].as_str().ok_or(Error::InvalidResponse)?;
            if protocol::unhex::<32>(id).is_err()
                || token.is_empty()
                || protocol::unhex_bytes(token, protocol::MAX_EDIT_TOKEN_BYTES).is_err()
            {
                return Err(Error::InvalidResponse);
            }
        }
        Ok(receipt)
    }

    pub async fn save(&self, request: &protocol::SaveRequest) -> Result<serde_json::Value, Error> {
        let bytes = protocol::encode_save_request(request).map_err(|_| Error::InvalidRequest)?;
        self.call("save", &bytes).await
    }

    /// Join through an owner-verified peer registration and publish the updated
    /// local registration for subsequent peer approvals.
    pub async fn join_directory(
        &self,
        directory: &ProtectedDir,
        peer_registration: &[u8],
        recovery: bool,
    ) -> Result<serde_json::Value, Error> {
        let operation = if recovery { "join-recovery" } else { "join" };
        let registration = self.call(operation, peer_registration).await?;
        let bytes = serde_json::to_vec(&registration).map_err(|_| Error::InvalidResponse)?;
        directory.replace("peer.json", &bytes)?;
        Ok(registration)
    }
    pub async fn open_original(&self, id: protocol::domain::ContentId) -> Result<Vec<u8>, Error> {
        timeout(DEADLINE, async {
            let (response, _connection) = self
                .request("original-open", &id.0, None, false, ResumeWait::Wait)
                .await?;
            Ok(
                Limited::new(response.into_body(), protocol::MAX_ORIGINAL_BYTES)
                    .collect()
                    .await
                    .map_err(|_| Error::InvalidResponse)?
                    .to_bytes()
                    .to_vec(),
            )
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    pub async fn get(
        &self,
        content: protocol::domain::ContentId,
    ) -> Result<serde_json::Value, Error> {
        self.call("get", &content.0).await
    }

    /// Read without minting an edit token. Use for display-only views.
    pub async fn get_read_only(
        &self,
        content: protocol::domain::ContentId,
    ) -> Result<serde_json::Value, Error> {
        self.call_read_only("get", &content.0).await
    }

    /// Public connection endpoints do not require an app credential; the
    // one-time request secret authorizes status and completion.
    pub fn anonymous(info: ConnectionInfo) -> Result<Self, Error> {
        Self::new(info, [0; 32])
    }

    pub async fn connect_start(&self, offer: &ConnectionOffer) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(offer).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-start", &bytes).await
    }

    pub async fn connect_status(
        &self,
        request: &ConnectionStatusRequest,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-status", &bytes).await
    }

    pub async fn connect_complete(
        &self,
        request: &ConnectionCompleteRequest,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-complete", &bytes).await
    }

    /// Withdraw a pending connection request using its one-time request secret.
    pub async fn connect_cancel(
        &self,
        request: &ConnectionStatusRequest,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-cancel", &bytes).await
    }

    /// Revoke the calling app's grant and OAuth family. This is the only
    /// management-like operation available to a non-administrator app.
    pub async fn revoke_self(&self) -> Result<serde_json::Value, Error> {
        self.call("revoke-self", &[]).await
    }

    pub async fn interpreter_list(&self) -> Result<ListResponse, Error> {
        let value = self.call("interpreter-list", &[]).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_describe(
        &self,
        request: &DescribeRequest,
    ) -> Result<ProviderDescription, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        let value = self.call("interpreter-describe", &bytes).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_describe_provider(
        &self,
        provider: ProviderId,
    ) -> Result<ProviderDescription, Error> {
        self.interpreter_describe(&DescribeRequest {
            provider_id: Some(provider),
            name: None,
        })
        .await
    }

    pub async fn interpreter_describe_name(
        &self,
        name: &str,
    ) -> Result<ProviderDescription, Error> {
        self.interpreter_describe(&DescribeRequest {
            provider_id: None,
            name: Some(name.to_owned()),
        })
        .await
    }

    pub async fn interpreter_register(
        &self,
        manifest: &ProviderManifest,
    ) -> Result<RegisterResponse, Error> {
        let bytes = serde_json::to_vec(manifest).map_err(|_| Error::InvalidRequest)?;
        let value = self.call("interpreter-register", &bytes).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_unregister(
        &self,
        provider: ProviderId,
    ) -> Result<UnregisterResponse, Error> {
        let bytes = serde_json::to_vec(&protocol::interpreter::UnregisterRequest {
            provider_id: provider,
        })
        .map_err(|_| Error::InvalidRequest)?;
        let value = self.call("interpreter-unregister", &bytes).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_watch(&self, request: &WatchRequest) -> Result<WatchResponse, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        let value = self.call("interpreter-watch", &bytes).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_call(&self, request: &CallRequest) -> Result<CallResponse, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        let response = self
            .call_bytes("interpreter-call", &bytes, None, false, ResumeWait::Wait)
            .await?;
        protocol::interpreter::decode_call_response(&response).map_err(|_| Error::InvalidResponse)
    }

    pub async fn interpreter_cancel(
        &self,
        invocation: InvocationId,
    ) -> Result<CancelResponse, Error> {
        let request = protocol::interpreter::CancelRequest {
            invocation_id: protocol::hex(&invocation.0),
        };
        let bytes = serde_json::to_vec(&request).map_err(|_| Error::InvalidRequest)?;
        let value = self.call("interpreter-cancel", &bytes).await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn query(&self, condition: Condition, limit: u32) -> Result<QueryPage, Error> {
        self.query_page(QueryRequest::Start { condition, limit }, true)
            .await
    }

    /// Display-only query: the node omits edit tokens from every item.
    pub async fn query_read_only(
        &self,
        condition: Condition,
        limit: u32,
    ) -> Result<QueryPage, Error> {
        self.query_page(QueryRequest::Start { condition, limit }, false)
            .await
    }

    pub async fn query_next(&self, cursor: QueryCursor, limit: u32) -> Result<QueryPage, Error> {
        self.query_page(QueryRequest::Next { cursor, limit }, true)
            .await
    }

    pub async fn query_next_read_only(
        &self,
        cursor: QueryCursor,
        limit: u32,
    ) -> Result<QueryPage, Error> {
        self.query_page(QueryRequest::Next { cursor, limit }, false)
            .await
    }

    /// Start a standard Search. `None` fields use the node default (body only).
    pub async fn search(
        &self,
        text: &str,
        fields: Option<&[SearchField]>,
        condition: Condition,
        limit: u32,
    ) -> Result<SearchPage, Error> {
        self.search_page(SearchRequest::Start {
            text: text.to_owned(),
            fields: fields.map(<[SearchField]>::to_vec),
            condition,
            limit,
        })
        .await
    }

    pub async fn search_next(&self, cursor: SearchCursor, limit: u32) -> Result<SearchPage, Error> {
        self.search_page(SearchRequest::Next { cursor, limit })
            .await
    }

    async fn search_page(&self, request: SearchRequest) -> Result<SearchPage, Error> {
        let request =
            protocol::search::encode_request(&request).map_err(|_| Error::InvalidRequest)?;
        let response = self.call("search", &request).await?;
        protocol::search::decode_page(&response).map_err(|_| Error::InvalidResponse)
    }

    async fn query_page(
        &self,
        request: QueryRequest,
        edit_tokens: bool,
    ) -> Result<QueryPage, Error> {
        let request =
            protocol::query::encode_request(&request).map_err(|_| Error::InvalidRequest)?;
        let mut response = self
            .call_mode("query", &request, None, !edit_tokens)
            .await?;
        let items = match response.get_mut("items").map(serde_json::Value::take) {
            Some(serde_json::Value::Array(items)) => items,
            _ => return Err(Error::InvalidResponse),
        };
        let next = match response.get("next") {
            Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(cursor)) => Some(QueryCursor(
                protocol::unhex(cursor).map_err(|_| Error::InvalidResponse)?,
            )),
            _ => return Err(Error::InvalidResponse),
        };
        Ok(QueryPage { items, next })
    }
}

/// Validate connection discovery fields before attempting to connect.
pub fn validate_connection(info: &ConnectionInfo) -> Result<(), Error> {
    parse_connection(info).map(|_| ())
}

fn parse_connection(info: &ConnectionInfo) -> Result<Transport, Error> {
    if info.version != CONNECTION_INFO_VERSION
        || protocol::unhex::<32>(&info.cluster_id).is_err()
        || protocol::unhex::<32>(&info.node_id).is_err()
    {
        return Err(Error::InvalidDiscovery);
    }
    match (&info.socket, &info.endpoint, &info.certificate) {
        (Some(socket), None, None) => {
            if socket.is_empty()
                || socket.len() > 4096
                || socket.contains('\0')
                || !socket.starts_with('/')
            {
                return Err(Error::InvalidDiscovery);
            }
            Ok(Transport::Unix(PathBuf::from(socket)))
        }
        (None, Some(endpoint), Some(certificate)) => {
            let endpoint: SocketAddr = endpoint.parse().map_err(|_| Error::InvalidDiscovery)?;
            if !endpoint.ip().is_loopback() || endpoint.port() == 0 {
                return Err(Error::InvalidDiscovery);
            }
            let certificate = protocol::unhex_bytes(certificate, 64 * 1024)
                .map_err(|_| Error::InvalidDiscovery)?;
            let mut roots = RootCertStore::empty();
            roots
                .add(CertificateDer::from(certificate.clone()))
                .map_err(|_| Error::InvalidDiscovery)?;
            let tls = ClientConfig::builder_with_provider(crypto_provider().into())
                .with_safe_default_protocol_versions()
                .map_err(|_| Error::InvalidDiscovery)?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Transport::Tls {
                endpoint,
                certificate,
                tls: Arc::new(tls),
            })
        }
        _ => Err(Error::InvalidDiscovery),
    }
}

pub(crate) async fn open_transport(transport: &Transport) -> Result<Box<dyn Io>, Error> {
    match transport {
        Transport::Unix(socket) => {
            let stream = UnixStream::connect(socket).await.map_err(Error::Io)?;
            Ok(Box::new(stream))
        }
        Transport::Tls {
            endpoint,
            certificate,
            tls,
        } => {
            let tcp = TcpStream::connect(endpoint).await.map_err(Error::Io)?;
            let stream = TlsConnector::from(tls.clone())
                .connect(
                    TLS_NAME.try_into().map_err(|_| Error::InvalidDiscovery)?,
                    tcp,
                )
                .await
                .map_err(|_| Error::Transport)?;
            if stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|c| c.first())
                .map(|c| c.as_ref())
                != Some(certificate.as_slice())
            {
                return Err(Error::InvalidResponse);
            }
            Ok(Box::new(stream))
        }
    }
}

/// Build a stream for an arbitrary ConnectionInfo (used by ProviderClient).
pub(crate) async fn open_connection_stream(info: &ConnectionInfo) -> Result<Box<dyn Io>, Error> {
    open_transport(&parse_connection(info)?).await
}

// Keep TcpListener referenced so the import stays valid when feature sets vary.
#[allow(dead_code)]
fn _listener(_: TcpListener) {}

#[cfg(test)]
mod tests {
    use super::*;

    const WRONG_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPLEIcTW9/WPL4KQi3mmyEwt/sqAFWtAGWnGPMOZZcrO moshi-phone";
    const WRONG_FINGERPRINT: &str = "SHA256:all0rSpyPxhb2G4CdqNOztPXsKCjPlYsfz16ZcUCveM";
    const OWNER_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEE8ohCDkSWONc9L68gObQmsPlxSdjRVKSbCjbhC2w0L harmion_owner";
    const OWNER_FINGERPRINT: &str = "SHA256:qLzIj0MBHoAuXBVkiLPxe2s5nIHD3dH/bg7ChLYA5BY";

    #[test]
    fn fingerprints_match_openssh_and_reject_non_keys() {
        assert_eq!(
            ssh_key_fingerprint(WRONG_KEY).as_deref(),
            Some(WRONG_FINGERPRINT)
        );
        assert_eq!(
            ssh_key_fingerprint(OWNER_KEY).as_deref(),
            Some(OWNER_FINGERPRINT)
        );
        assert_eq!(ssh_key_fingerprint("not a key"), None);
    }

    #[test]
    fn agent_selection_uses_the_registered_fingerprint_not_the_first_key() {
        let registered = vec![OWNER_FINGERPRINT.to_owned()];
        let selected = select_agent_line([WRONG_KEY, OWNER_KEY].into_iter(), &registered);
        assert_eq!(selected, Some(OWNER_KEY));
        assert_eq!(
            select_agent_line([WRONG_KEY, OWNER_KEY].into_iter(), &[]),
            None
        );
        assert_eq!(
            select_agent_line(
                [WRONG_KEY, OWNER_KEY].into_iter(),
                &[WRONG_FINGERPRINT.to_owned()]
            ),
            Some(WRONG_KEY)
        );
    }

    #[test]
    fn selected_agent_key_overwrites_a_stale_cached_public_key() {
        let directory = std::env::temp_dir().join(format!(
            "harmion-client-agent-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("owner-agent.pub");
        // This is the exact stale state left by the old "first agent key"
        // selection: the wrong key was cached on disk.
        fs::write(&path, format!("{WRONG_KEY}\n")).unwrap();
        write_agent_key_file(&path, OWNER_KEY).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{OWNER_KEY}\n"));
        assert_eq!(
            ssh_key_file_fingerprint(&path).as_deref(),
            Some(OWNER_FINGERPRINT)
        );
        let _ = fs::remove_dir_all(directory);
    }
}
