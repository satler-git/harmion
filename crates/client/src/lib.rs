//! Native App API client. Does not open node databases or execute node use cases.
pub use harmion_local::ProtectedDir;
pub use harmion_protocol as protocol;
mod error;
mod export;
mod export_directory;
mod frontier;
mod oauth;
mod provider;
mod resolution;
mod subscription;
mod subscription_cache;
mod view;
pub use error::{ApiError, ApiErrorCode, Error};
pub use frontier::FrontierWait;
pub use oauth::{OAuthTokenClient, OAuthTokens};
pub use protocol::frontier::Frontier;
pub use provider::{ProviderClient, ProviderEvent};
pub use subscription::{Subscription, SubscriptionCheckpoint, SubscriptionNotification};
pub use subscription_cache::{
    CacheNotification, CachePrincipal, MAX_CACHE_BYTES, SubscriptionCache,
    SubscriptionCacheSnapshot, SubscriptionCacheState,
};
pub use view::ViewPage;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use protocol::connect::{
    ConnectionApproval, ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest,
};
use protocol::interpreter::{CallRequest, InvocationId, ProviderId, ProviderRegistration};
use protocol::owner::{Challenge, ChallengeRequest};
use protocol::query::{Condition, QueryCursor, QueryRequest};
use protocol::search::{SearchCursor, SearchField, SearchPage, SearchRequest};
use protocol::{ConnectionInfo, GrantSpec, MAX_APP_RESPONSE_BYTES, MAX_RECORD_BYTES, TLS_NAME};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;

const DEADLINE: Duration = Duration::from_secs(60);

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
    endpoint: SocketAddr,
    certificate: Vec<u8>,
    credential: [u8; 32],
    tls: Arc<ClientConfig>,
    token_format: protocol::TokenFormat,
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

/// Build a signer from the first (preferably `harmion-owner`) public key
/// exposed by `ssh-add -L`. `ssh-keygen -Y sign -f <public key>` asks the
/// agent for the signature, so no private key is read here.
pub fn ssh_agent_signer() -> Option<SshSigner> {
    let socket = agent_socket();
    let keys = agent_keys(socket.as_deref())?;

    let mut lines = keys.lines().filter(|line| {
        line.starts_with("ssh-")
            || line.starts_with("ecdsa-")
            || line.starts_with("sk-ssh-")
            || line.starts_with("sk-ecdsa-")
    });
    let line = lines
        .clone()
        .find(|line| line.contains("harmion-owner"))
        .or_else(|| lines.next())?;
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
    fs::write(&path, format!("{line}\n")).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Some(match socket {
        Some(socket) => SshSigner::with_agent_socket(path, socket),
        None => SshSigner::new(path),
    })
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
    pub fn from_directory(path: impl AsRef<Path>) -> Result<Self, Error> {
        let directory = ProtectedDir::open(path)?;
        let info = Self::read_connection(&directory)?;
        let credential = directory
            .read("admin.secret", 32)?
            .try_into()
            .map_err(|_| Error::InvalidDiscovery)?;
        Self::new(info, credential)
    }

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

    pub fn new(info: ConnectionInfo, credential: [u8; 32]) -> Result<Self, Error> {
        let pinned = PinnedEndpoint::new(&info)?;
        Ok(Self {
            endpoint: pinned.endpoint,
            certificate: pinned.certificate,
            credential,
            tls: pinned.tls,
            token_format: protocol::TokenFormat::V1,
        })
    }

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
        timeout(DEADLINE, async {
            let (response, _connection) = self.request(operation, body, owner, read_only).await?;
            let bytes = Limited::new(response.into_body(), MAX_APP_RESPONSE_BYTES)
                .collect()
                .await
                .map_err(|_| Error::InvalidResponse)?
                .to_bytes();
            protocol::decode_app_json(&bytes).map_err(|_| Error::InvalidResponse)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    pub async fn owner_status(&self) -> Result<serde_json::Value, Error> {
        self.call("owner-status", &[]).await
    }

    pub async fn owner_challenge(
        &self,
        operation: &str,
        target: Option<[u8; 32]>,
        body: &[u8],
        session: Option<[u8; 32]>,
    ) -> Result<Challenge, Error> {
        let request = ChallengeRequest {
            operation: operation.to_owned(),
            target: target.map(|target| protocol::hex(&target)),
            args_sha256: protocol::hex(&protocol::owner::args_hash(body)),
            session: session.map(|session| protocol::hex(&session)),
        };
        let value = self
            .call("owner-challenge", &serde_json::to_vec(&request)?)
            .await?;
        serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
    }

    /// Request a challenge, sign its canonical statement and submit the
    /// operation with the owner assertion. The caller must have already shown
    /// the terminal summary; the signature is the node-verifiable proof.
    pub async fn call_owner(
        &self,
        operation: &str,
        body: &[u8],
        target: Option<[u8; 32]>,
        session: Option<[u8; 32]>,
        signer: &dyn OwnerSigner,
    ) -> Result<serde_json::Value, Error> {
        let challenge = self
            .owner_challenge(operation, target, body, session)
            .await?;
        let statement = protocol::unhex_bytes(&challenge.statement, MAX_RECORD_BYTES)?;
        let signature = signer.sign(&statement)?;
        let assertion = OwnerAssertion {
            challenge: protocol::unhex(&challenge.challenge)?,
            signature,
        };
        self.call_with(operation, body, Some(&assertion)).await
    }

    /// Verify the pinned TLS leaf before constructing or sending Authorization.
    async fn request(
        &self,
        operation: &str,
        body: &[u8],
        owner: Option<&OwnerAssertion>,
        read_only: bool,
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
        let tcp = TcpStream::connect(self.endpoint).await?;
        let tls = TlsConnector::from(self.tls.clone())
            .connect(
                TLS_NAME.try_into().map_err(|_| Error::InvalidDiscovery)?,
                tcp,
            )
            .await
            .map_err(|_| Error::Transport)?;
        if tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.as_ref())
            != Some(self.certificate.as_slice())
        {
            return Err(Error::InvalidResponse);
        }
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|_| Error::Transport)?;
        let connection = tokio::spawn(async move {
            let _ = connection.await;
        });
        let connection = Connection(connection);
        let mut authorization = hyper::header::HeaderValue::from_str(&format!(
            "Bearer {}",
            protocol::hex(&self.credential)
        ))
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
        let request = builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(|_| Error::InvalidRequest)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| Error::Transport)?;
        if response.status() != hyper::StatusCode::OK {
            return Err(api_error(response).await);
        }
        Ok((response, connection))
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
            let (response, _connection) = self.request("original-open", &id.0, None, false).await?;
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

    pub async fn connect_list(&self) -> Result<serde_json::Value, Error> {
        self.call("connect-list", &[]).await
    }

    pub async fn connect_approve(
        &self,
        approval: &ConnectionApproval,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(approval).map_err(|_| Error::InvalidRequest)?;
        self.call("connect-approve", &bytes).await
    }

    /// Revoke the calling app's grant and OAuth family. This is the only
    /// management-like operation available to a non-administrator app.
    pub async fn revoke_self(&self) -> Result<serde_json::Value, Error> {
        self.call("revoke-self", &[]).await
    }

    pub async fn interpreter_list(&self) -> Result<serde_json::Value, Error> {
        self.call("interpreter-list", &[]).await
    }

    pub async fn interpreter_describe(
        &self,
        provider: ProviderId,
    ) -> Result<serde_json::Value, Error> {
        self.call("interpreter-describe", &provider.0).await
    }

    pub async fn interpreter_register(
        &self,
        registration: &ProviderRegistration,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(registration).map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-register", &bytes).await
    }

    pub async fn interpreter_approve(
        &self,
        provider: ProviderId,
        replace: bool,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "provider_id": provider,
            "replace": replace,
        }))
        .map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-approve", &bytes).await
    }

    pub async fn interpreter_call(
        &self,
        request: &CallRequest,
    ) -> Result<serde_json::Value, Error> {
        let bytes = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        self.call("interpreter-call", &bytes).await
    }

    pub async fn interpreter_cancel(
        &self,
        invocation: InvocationId,
    ) -> Result<serde_json::Value, Error> {
        self.call("interpreter-cancel", &invocation.0).await
    }

    pub async fn interpreter_ticket(
        &self,
        provider: ProviderId,
    ) -> Result<serde_json::Value, Error> {
        self.call("interpreter-ticket", &provider.0).await
    }

    /// Read owner-only historical replication confirmations without contacting peers.
    /// An unconfirmed update may already have arrived through another node.
    pub async fn sync_status(
        &self,
        update: Option<protocol::domain::UpdateId>,
    ) -> Result<protocol::sync_status::SyncStatus, Error> {
        let body = update.as_ref().map_or(&[][..], |id| id.0.as_slice());
        serde_json::from_value(self.call("sync-status", body).await?)
            .map_err(|_| Error::InvalidResponse)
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

/// A loopback App/Provider TLS endpoint with a pinned leaf certificate.
pub(crate) struct PinnedEndpoint {
    pub endpoint: SocketAddr,
    pub certificate: Vec<u8>,
    pub tls: Arc<ClientConfig>,
}
impl PinnedEndpoint {
    pub(crate) fn new(info: &ConnectionInfo) -> Result<Self, Error> {
        let endpoint: SocketAddr = info.endpoint.parse().map_err(|_| Error::InvalidDiscovery)?;
        if info.version != 1
            || !endpoint.ip().is_loopback()
            || endpoint.port() == 0
            || protocol::unhex::<32>(&info.cluster_id).is_err()
            || protocol::unhex::<32>(&info.node_id).is_err()
        {
            return Err(Error::InvalidDiscovery);
        }
        let certificate = protocol::unhex_bytes(&info.certificate, 64 * 1024)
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
        Ok(Self {
            endpoint,
            certificate,
            tls: Arc::new(tls),
        })
    }
}
