use crate::{api, approval::Confirmer};
use bytes::Bytes;
use harmion_client::{
    Client, ProtectedDir, SshSigner,
    protocol::{MAX_APP_RESPONSE_BYTES, hex, unhex},
    random_id,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, Response, StatusCode, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};
use tokio_rustls::{TlsAcceptor, rustls::ServerConfig};

type Body = Full<Bytes>;
mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}
const BOOTSTRAP_TTL: Duration = Duration::from_secs(120);
const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
const SESSION_IDLE: Duration = Duration::from_secs(10 * 60);
/// How long a shutdown lets in-flight requests finish before closing them.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
const CONNECTION_LIMIT: usize = 128;
const REQUEST_LIMIT: usize = 16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct State {
    client: Client,
    node: ProtectedDir,
    host: String,
    origin: String,
    access: Mutex<Access>,
    confirmations: crate::transfer::Confirmations,
    signer: Option<SshSigner>,
    confirmer: Confirmer,
    enforce: bool,
    request_slots: Arc<Semaphore>,
}

struct Access {
    launch: Option<Secret>,
    session: Option<Secret>,
}

struct Secret {
    value: [u8; 32],
    expires: Instant,
    last_used: Instant,
}

impl Secret {
    fn matches(&self, candidate: &[u8; 32]) -> bool {
        self.expires > Instant::now()
            && self.last_used.elapsed() < SESSION_IDLE
            && bool::from(self.value.ct_eq(candidate))
    }
    fn touch(&mut self) {
        self.last_used = Instant::now();
    }
}

impl State {
    pub fn new(
        client: Client,
        node: ProtectedDir,
        address: SocketAddr,
        content: Option<&str>,
        signer: Option<SshSigner>,
        confirmer: Confirmer,
        enforce: bool,
    ) -> Result<(Self, String), harmion_client::Error> {
        let launch = random_id()?;
        let host = address.to_string();
        let origin = format!("https://{host}");
        let path = content.map_or_else(|| "/".into(), |id| format!("/?content={id}"));
        let link = format!("{origin}{path}#{}", hex(&launch));
        Ok((
            Self {
                client,
                node,
                host,
                origin,
                access: Mutex::new(Access {
                    launch: Some(Secret {
                        value: launch,
                        expires: Instant::now() + BOOTSTRAP_TTL,
                        last_used: Instant::now(),
                    }),
                    session: None,
                }),
                confirmations: Default::default(),
                signer,
                confirmer,
                enforce,
                request_slots: Arc::new(Semaphore::new(REQUEST_LIMIT)),
            },
            link,
        ))
    }

    fn establish(&self, launch: [u8; 32]) -> Result<[u8; 32], StatusCode> {
        let mut access = self
            .access
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !access
            .launch
            .as_ref()
            .is_some_and(|secret| secret.matches(&launch))
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let value = random_id().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let now = Instant::now();
        access.launch = None;
        access.session = Some(Secret {
            value,
            expires: now + SESSION_TTL,
            last_used: now,
        });
        Ok(value)
    }

    fn authorize(&self, request: &Request<Incoming>) -> Result<[u8; 32], StatusCode> {
        let token = header(request, "authorization")
            .and_then(|header| header.strip_prefix("Bearer "))
            .and_then(|token| unhex(token).ok())
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let mut access = self
            .access
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let secret = access
            .session
            .as_mut()
            .filter(|secret| secret.matches(&token))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        secret.touch();
        // The node stores this value in owner challenges and the audit log, and
        // `owner-status` returns it. Derive a correlation ID so a stored or
        // displayed audit field can never be replayed as the bearer token.
        Ok(Sha256::digest(secret.value).into())
    }

    fn enforcement(&self) -> (bool, Option<&SshSigner>) {
        (self.enforce, self.signer.as_ref())
    }
}

pub(crate) async fn run(
    listener: TcpListener,
    state: Arc<State>,
    config: ServerConfig,
) -> io::Result<()> {
    tracing::info!(
        origin = %state.origin,
        bootstrap_ttl_secs = BOOTSTRAP_TTL.as_secs(),
        session_ttl_secs = SESSION_TTL.as_secs(),
        session_idle_secs = SESSION_IDLE.as_secs(),
        max_connections = CONNECTION_LIMIT,
        "admin UI listening"
    );
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let slots = Arc::new(Semaphore::new(CONNECTION_LIMIT));
    let mut connections = JoinSet::new();
    let (stop, connection_stop) = tokio::sync::watch::channel(false);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let outcome = loop {
        let socket = tokio::select! {
            result = &mut shutdown => {
                tracing::info!(connections = connections.len(), "shutdown requested");
                break result;
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            incoming = listener.accept() => incoming?.0,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::warn!(
                limit = CONNECTION_LIMIT,
                "connection limit reached; dropping connection"
            );
            continue;
        };
        let (acceptor, state) = (acceptor.clone(), state.clone());
        let mut connection_stop = connection_stop.clone();
        connections.spawn(async move {
            let _permit = permit;
            let _ = timeout(Duration::from_secs(150), async move {
                let stream = tokio::select! {
                    result = timeout(HANDSHAKE_TIMEOUT, acceptor.accept(socket)) => match result {
                        Ok(stream) => stream,
                        Err(_) => {
                            tracing::debug!("TLS handshake timed out");
                            return;
                        }
                    },
                    _ = connection_stop.changed() => return,
                };
                let stream = match stream {
                    Ok(stream) => stream,
                    Err(error) => {
                        tracing::debug!(%error, "TLS handshake failed");
                        return;
                    }
                };
                let conn = hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(HANDSHAKE_TIMEOUT)
                    .max_headers(24)
                    .max_buf_size(16 * 1024)
                    .serve_connection(
                        TokioIo::new(stream),
                        service_fn(move |request| {
                            let state = state.clone();
                            async move {
                                let method = request.method().clone();
                                let route = request.uri().path().to_owned();
                                Ok::<_, Infallible>(match dispatch(&state, request).await {
                                    Ok(response) => {
                                        tracing::debug!(
                                            %method,
                                            %route,
                                            status = response.status().as_u16(),
                                            "admin request completed"
                                        );
                                        response
                                    }
                                    Err(status) => {
                                        if status.is_server_error() {
                                            tracing::warn!(
                                                %method,
                                                %route,
                                                status = status.as_u16(),
                                                "admin request failed"
                                            );
                                        } else {
                                            tracing::debug!(
                                                %method,
                                                %route,
                                                status = status.as_u16(),
                                                "admin request rejected"
                                            );
                                        }
                                        json(status, serde_json::json!({"error":status.as_u16()}))
                                    }
                                })
                            }
                        }),
                    );
                tokio::pin!(conn);
                tokio::select! {
                    result = conn.as_mut() => {
                        if let Err(error) = result {
                            tracing::debug!(%error, "HTTP connection error");
                        }
                    }
                    _ = connection_stop.changed() => {
                        // Finish the response in flight, then close. An idle
                        // keep-alive connection has nothing left to finish.
                        conn.as_mut().graceful_shutdown();
                        if let Err(error) = conn.await {
                            tracing::debug!(%error, "HTTP connection error during shutdown");
                        }
                    }
                }
            })
            .await;
        });
    };
    // Stop accepting before in-flight requests finish, so no new client is
    // queued behind a server that is already closing.
    drop(listener);
    drain_connections(&stop, &mut connections).await;
    outcome
}

/// Let in-flight requests finish, then close what is left. A connection that
/// is still busy past the grace period is aborted.
async fn drain_connections(stop: &tokio::sync::watch::Sender<bool>, connections: &mut JoinSet<()>) {
    let _ = stop.send(true);
    let drained = timeout(SHUTDOWN_GRACE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            connections = connections.len(),
            "shutdown grace elapsed; closing connections"
        );
        connections.shutdown().await;
    }
}

async fn shutdown_signal() -> io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

fn header<'a>(request: &'a Request<Incoming>, name: &str) -> Option<&'a str> {
    if request.headers().get_all(name).iter().count() != 1 {
        return None;
    }
    request.headers().get(name)?.to_str().ok()
}

async fn dispatch(state: &State, request: Request<Incoming>) -> Result<Response<Body>, StatusCode> {
    let Ok(_request_permit) = state.request_slots.clone().try_acquire_owned() else {
        tracing::warn!(status = 503, "request capacity exhausted");
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    if header(&request, "host") != Some(state.host.as_str()) {
        tracing::warn!(reason = "host_mismatch", status = 400, "request rejected");
        return Err(StatusCode::BAD_REQUEST);
    }
    let path = request.uri().path().to_owned();
    if request.method() == Method::GET {
        let (mime, bytes) = assets::asset(&path).ok_or(StatusCode::NOT_FOUND)?;
        return Ok(response(StatusCode::OK, mime, Bytes::from_static(bytes)));
    }
    if request.method() != Method::POST || request.uri().query().is_some() {
        return Err(StatusCode::NOT_FOUND);
    }
    if header(&request, "origin") != Some(state.origin.as_str()) {
        tracing::warn!(reason = "origin_mismatch", status = 403, "request rejected");
        return Err(StatusCode::FORBIDDEN);
    }
    if header(&request, "content-type") != Some("application/json") {
        tracing::debug!(
            reason = "unsupported_content_type",
            status = 415,
            "request rejected"
        );
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    // The Worker owns this route; answering 401 here would make the UI mistake
    // a native server for a Worker and skip the launch-link exchange.
    if path == "/capabilities" {
        return Err(StatusCode::NOT_FOUND);
    }
    let session = if path != "/session" {
        match state.authorize(&request) {
            Ok(session) => Some(session),
            Err(status) => {
                tracing::warn!(
                    route = %path,
                    reason = "authentication_failed",
                    status = status.as_u16(),
                    "authentication failed"
                );
                return Err(status);
            }
        }
    } else {
        None
    };
    let body = Limited::new(request.into_body(), MAX_APP_RESPONSE_BYTES)
        .collect()
        .await
        .map_err(|_| {
            tracing::warn!(
                limit_bytes = MAX_APP_RESPONSE_BYTES,
                status = 413,
                "request body too large"
            );
            StatusCode::PAYLOAD_TOO_LARGE
        })?
        .to_bytes();
    if path == "/session" {
        let launch: String = serde_json::from_slice(&body).map_err(|_| {
            tracing::warn!(
                reason = "invalid_session_exchange",
                status = 400,
                "session establishment failed"
            );
            StatusCode::BAD_REQUEST
        })?;
        let launch = unhex(&launch).map_err(|_| {
            tracing::warn!(
                reason = "invalid_session_exchange",
                status = 400,
                "session establishment failed"
            );
            StatusCode::BAD_REQUEST
        })?;
        let session = state.establish(launch).inspect_err(|status| {
            tracing::warn!(
                reason = "launch_token_rejected",
                status = status.as_u16(),
                "session establishment failed"
            );
        })?;
        tracing::info!(
            session_ttl_secs = SESSION_TTL.as_secs(),
            "admin session established"
        );
        return Ok(json(
            StatusCode::OK,
            serde_json::json!({"session":hex(&session),"expires_in":SESSION_TTL.as_secs()}),
        ));
    }
    if path == "/session/end" {
        state
            .access
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .session = None;
        tracing::info!("admin session ended");
        return Ok(json(StatusCode::OK, serde_json::json!({})));
    }
    if path == "/connect-approve" {
        // Unlike the body-derived summaries, this one needs a read from the
        // node. If it cannot be produced, deny instead of executing R2 without
        // a terminal prompt.
        let Some(summary) = api::connection_approval_summary(&state.client, &body).await else {
            tracing::warn!(
                route = %path,
                reason = "approval_summary_unavailable",
                "R2 request denied"
            );
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        };
        if !state.confirmer.confirm(&path, summary).await {
            tracing::warn!(route = %path, reason = "owner_approval_denied", "R2 request denied");
            return Err(StatusCode::FORBIDDEN);
        }
    } else if let Some(summary) = api::approval_summary(&path, &body, &state.confirmations)
        && !state.confirmer.confirm(&path, summary).await
    {
        tracing::warn!(route = %path, reason = "owner_approval_denied", "R2 request denied");
        return Err(StatusCode::FORBIDDEN);
    }
    let (enforce, signer) = state.enforcement();
    let caller = api::Caller::new(&state.client, signer, enforce, session.unwrap_or([0; 32]));
    let mut result =
        api::dispatch(&caller, &state.node, &state.confirmations, &path, &body).await?;
    if path == "/overview" {
        // Expose the out-of-band approval mode so the connection screen can
        // explain whether a terminal prompt is expected before the owner acts.
        let status = state.confirmer.status();
        result["approval"] = serde_json::json!({
            "mode": status.mode,
            "terminal_required": status.terminal_required,
            "terminal_available": status.terminal_available,
        });
    }
    Ok(json(StatusCode::OK, result))
}

fn json(status: StatusCode, value: serde_json::Value) -> Response<Body> {
    response(status, "application/json", value.to_string())
}

fn response(status: StatusCode, content_type: &str, body: impl Into<Bytes>) -> Response<Body> {
    Response::builder().status(status)
        .header("content-type", content_type)
        .header("cache-control", "no-store")
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff")
        .header("permissions-policy", "camera=(self), microphone=(), geolocation=()")
        .header("content-security-policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")
        .body(Full::new(body.into())).expect("static headers")
}
