//! Native App API on the node's local Unix domain socket (HTTP/1 + WebSocket).
use crate::{Error, SharedStore, SystemHost, transport};
use bytes::Bytes;
use harmion_domain::ContentId;
use harmion_node::{
    access::{self, Credential},
    application::{self, Host},
    storage::Store,
};
use harmion_protocol::*;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, StatusCode, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value as Json, json};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UnixListener, UnixStream},
    sync::{Semaphore, watch},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

use crate::Body;
use crate::interpreter::{Service, switching_protocols, validate_upgrade};
const DEADLINE: Duration = Duration::from_secs(60);
const BODY_TIMEOUT: Duration = Duration::from_secs(30);
/// Idle TCP/TLS connections are cheap to hold, so the connection cap is larger
/// than the number of requests the node will process at once.
const CONNECTION_LIMIT: usize = 128;
const REQUEST_LIMIT: usize = 16;
const PUBLIC_REQUEST_LIMIT: usize = 16;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

struct RequestContext<S> {
    store: SharedStore<S>,
    registration: PeerRegistration,
    subscriptions: Arc<crate::subscriptions::Service>,
    searches: Arc<harmion_node::search::Sessions>,
    interpreter: Arc<Service>,
    frontier: Arc<crate::frontier::Service>,
    /// Bounds request processing, not idle connections: a client that opens a
    /// TLS connection and sends nothing must not consume a request slot.
    request_slots: Arc<Semaphore>,
    /// Unauthenticated public endpoints get their own bounded pool so they
    /// cannot starve the authenticated App API request slots.
    public_slots: Arc<Semaphore>,
}

pub async fn serve<S: Store + Send + 'static>(
    listener: UnixListener,
    store: SharedStore<S>,
    registration: PeerRegistration,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    let slots = Arc::new(Semaphore::new(CONNECTION_LIMIT));
    let interpreter = store.interpreter.clone();
    let context = Arc::new(RequestContext {
        store,
        registration,
        subscriptions: Arc::new(crate::subscriptions::Service::new()),
        searches: Arc::new(harmion_node::search::Sessions::default()),
        interpreter,
        frontier: crate::frontier::Service::new(),
        request_slots: Arc::new(Semaphore::new(REQUEST_LIMIT)),
        public_slots: Arc::new(Semaphore::new(PUBLIC_REQUEST_LIMIT)),
    });
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let stream: UnixStream = tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    return Ok(());
                }
                continue;
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept() => accepted?.0,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::warn!(
                service = "App UDS",
                limit = CONNECTION_LIMIT,
                "connection limit reached; dropping connection"
            );
            continue;
        };
        let context = context.clone();
        connections.spawn(async move {
            let _permit = permit;
            let (activity, mut progress) = watch::channel(());
            let idle = async move {
                while let Ok(Ok(())) = timeout(DEADLINE, progress.changed()).await {}
            };
            let service =
                service_fn(move |request| respond(context.clone(), activity.clone(), request));
            let serve = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HANDSHAKE_TIMEOUT)
                .max_headers(32)
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::select! {
                result = serve => {
                    crate::trace_connection("App UDS", Ok(result.map_err(transport)));
                },
                _ = idle => tracing::debug!(service = "App UDS", "connection idle timeout"),
            }
        });
    }
}

/// Android App API transport: pinned loopback HTTPS. Third-party SDK apps are
/// separate Android UIDs and cannot reach the node app's private Unix socket,
/// so they keep the certificate-pinned loopback connection until a Binder FD
/// bridge replaces it. The management plane stays in-process on Android.
pub async fn serve_tls<S: Store + Send + 'static>(
    listener: TcpListener,
    store: SharedStore<S>,
    tls: Arc<crate::tls::TlsIdentity>,
    registration: PeerRegistration,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(harmion_node::Error::InvalidRequest.into());
    }
    let acceptor = TlsAcceptor::from(Arc::new(tls.app_server_config()?));
    let slots = Arc::new(Semaphore::new(CONNECTION_LIMIT));
    let interpreter = store.interpreter.clone();
    let context = Arc::new(RequestContext {
        store,
        registration,
        subscriptions: Arc::new(crate::subscriptions::Service::new()),
        searches: Arc::new(harmion_node::search::Sessions::default()),
        interpreter,
        frontier: crate::frontier::Service::new(),
        request_slots: Arc::new(Semaphore::new(REQUEST_LIMIT)),
        public_slots: Arc::new(Semaphore::new(PUBLIC_REQUEST_LIMIT)),
    });
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let tcp = tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    return Ok(());
                }
                continue;
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept() => accepted?.0,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::warn!(
                service = "App TLS",
                limit = CONNECTION_LIMIT,
                "connection limit reached; dropping connection"
            );
            continue;
        };
        let acceptor = acceptor.clone();
        let context = context.clone();
        connections.spawn(async move {
            let _permit = permit;
            let stream = match timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(error)) => {
                    tracing::warn!(service = "App TLS", %error, "TLS handshake failed");
                    return;
                }
                Err(_) => {
                    tracing::warn!(
                        service = "App TLS",
                        timeout_secs = HANDSHAKE_TIMEOUT.as_secs(),
                        "TLS handshake timed out"
                    );
                    return;
                }
            };
            let (activity, mut progress) = watch::channel(());
            let idle = async move {
                while let Ok(Ok(())) = timeout(DEADLINE, progress.changed()).await {}
            };
            let service =
                service_fn(move |request| respond(context.clone(), activity.clone(), request));
            let serve = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HANDSHAKE_TIMEOUT)
                .max_headers(32)
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::select! {
                result = serve => {
                    crate::trace_connection("App TLS", Ok(result.map_err(transport)));
                },
                _ = idle => tracing::debug!(service = "App TLS", "connection idle timeout"),
            }
        });
    }
}

/// Refuse each write before extending the encoded buffer beyond its budget.
struct BoundedJson {
    bytes: Vec<u8>,
    limit: usize,
}
impl std::io::Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn encode_response(value: &Json, limit: usize) -> Option<Vec<u8>> {
    let mut output = BoundedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut output, value).ok()?;
    Some(output.bytes)
}
fn build_response(
    status: StatusCode,
    bytes: Vec<u8>,
    retry_after: Option<&'static str>,
) -> Response<Body> {
    let mut builder = Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff");
    if let Some(retry_after) = retry_after {
        builder = builder.header("retry-after", retry_after);
    }
    builder
        .body(
            Full::new(Bytes::from(bytes))
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .expect("static headers")
}

fn success(info: &RequestInfo, value: Json, limit: usize) -> Response<Body> {
    match encode_response(&value, limit) {
        Some(bytes) => build_response(StatusCode::OK, bytes, None),
        None => {
            info.log_rejection(StatusCode::PAYLOAD_TOO_LARGE, "response_too_large", None);
            build_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                br#"{"error":"response_too_large"}"#.to_vec(),
                None,
            )
        }
    }
}

fn error_response(
    info: &RequestInfo,
    status: StatusCode,
    code: &str,
    index: Option<u32>,
    value: Json,
    limit: usize,
    retry_after: Option<&'static str>,
) -> Response<Body> {
    let (status, bytes, code, index) = match encode_response(&value, limit) {
        Some(bytes) => (status, bytes, code, index),
        None => (
            StatusCode::PAYLOAD_TOO_LARGE,
            br#"{"error":"response_too_large"}"#.to_vec(),
            "response_too_large",
            None,
        ),
    };
    info.log_rejection(status, code, index);
    build_response(status, bytes, retry_after)
}

fn reject(info: &RequestInfo, status: StatusCode, code: &'static str) -> Response<Body> {
    let retry_after = (status == StatusCode::TOO_MANY_REQUESTS).then_some("1");
    error_response(
        info,
        status,
        code,
        None,
        json!({"error":code}),
        MAX_APP_RESPONSE_BYTES,
        retry_after,
    )
}

fn failure(error: Error, info: &RequestInfo) -> Response<Body> {
    let (status, code, index) = crate::error_map::parts(&error);
    let mut body = json!({"error":code});
    if let Some(index) = index {
        body["index"] = json!(index);
    }
    let retry_after = (status == StatusCode::TOO_MANY_REQUESTS).then_some("1");
    error_response(
        info,
        status,
        code,
        index,
        body,
        MAX_APP_RESPONSE_BYTES,
        retry_after,
    )
}

#[derive(Debug)]
struct RequestInfo {
    method: hyper::Method,
    operation: String,
}

impl RequestInfo {
    fn from_request(request: &Request<Incoming>) -> Self {
        let path = request.uri().path();
        Self {
            method: request.method().clone(),
            operation: path.strip_prefix("/app/v1/").unwrap_or(path).to_owned(),
        }
    }

    fn log_rejection(&self, status: StatusCode, code: &str, index: Option<u32>) {
        let method = self.method.as_str();
        let operation = self.operation.as_str();
        let status = status.as_u16();
        match status {
            400 | 404 => {
                tracing::debug!(
                    method,
                    operation,
                    status,
                    error = code,
                    index = ?index,
                    "App API request rejected"
                );
            }
            500..=599 => {
                tracing::error!(
                    method,
                    operation,
                    status,
                    error = code,
                    index = ?index,
                    "App API request failed"
                );
            }
            _ => {
                tracing::warn!(
                    method,
                    operation,
                    status,
                    error = code,
                    index = ?index,
                    "App API request rejected"
                );
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReadMode {
    edit_tokens: bool,
    format: harmion_protocol::TokenFormat,
}

fn read_mode(headers: &hyper::HeaderMap) -> Result<ReadMode, ()> {
    let mut values = headers.get_all(harmion_protocol::EDIT_TOKENS_HEADER).iter();
    let edit_tokens = match values.next() {
        None => true,
        Some(value) => {
            if values.next().is_some() {
                return Err(());
            }
            match value.to_str().map_err(|_| ())? {
                "edit" | "1" => true,
                "none" | "0" => false,
                _ => return Err(()),
            }
        }
    };
    let mut values = headers
        .get_all(harmion_protocol::EDIT_TOKEN_FORMAT_HEADER)
        .iter();
    let format = match values.next() {
        None => harmion_protocol::TokenFormat::V1,
        Some(value) => {
            if values.next().is_some() {
                return Err(());
            }
            harmion_protocol::TokenFormat::from_header(value.to_str().map_err(|_| ())?).ok_or(())?
        }
    };
    Ok(ReadMode {
        edit_tokens,
        format,
    })
}

async fn respond<S: Store + Send + 'static>(
    context: Arc<RequestContext<S>>,
    activity: watch::Sender<()>,
    mut request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let _ = activity.send(());
    let info = RequestInfo::from_request(&request);
    let provider_upgrade =
        request.method() == hyper::Method::GET && request.uri().path() == "/provider/v2/connect";
    if !crate::peer::single_host(request.headers(), harmion_protocol::TLS_NAME)
        || (request.headers().contains_key("origin") && !provider_upgrade)
    {
        return Ok(reject(&info, StatusCode::BAD_REQUEST, "invalid_request"));
    }
    if request.uri().query().is_some() {
        return Ok(reject(&info, StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let credential = if request.headers().get_all("authorization").iter().count() == 1 {
        request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .and_then(|v| unhex(v).ok())
            .map(Credential::from_bytes)
    } else {
        None
    };
    if request.method() == hyper::Method::GET && request.uri().path() == "/provider/v2/connect" {
        if request.headers().contains_key(hyper::header::ORIGIN) {
            return Ok(failure(harmion_node::Error::Forbidden.into(), &info));
        }
        let Some(credential) = credential else {
            return Ok(failure(harmion_node::Error::Unauthenticated.into(), &info));
        };
        let Ok(_request_permit) = context.request_slots.clone().try_acquire_owned() else {
            return Ok(reject(&info, StatusCode::SERVICE_UNAVAILABLE, "capacity"));
        };
        let auth = credential.clone();
        let caller = match context
            .store
            .run(move |s| {
                harmion_node::interpreter::registry::caller(s, &auth, SystemHost.now_micros())
            })
            .await
        {
            Ok(caller) => caller,
            Err(error) => return Ok(failure(error, &info)),
        };
        let key = match validate_upgrade(request.headers()) {
            Ok(key) => key,
            Err(_) => {
                return Ok(reject(
                    &info,
                    StatusCode::BAD_REQUEST,
                    "invalid_websocket_upgrade",
                ));
            }
        };
        let upgrade = hyper::upgrade::on(&mut request);
        let interpreter = context.interpreter.clone();
        let store = context.store.clone();
        tokio::spawn(async move {
            match upgrade.await {
                Ok(upgraded) => {
                    if let Err(error) = interpreter
                        .serve_provider(store, caller.app, upgraded)
                        .await
                    {
                        tracing::debug!(%error, "Provider connection ended");
                    }
                }
                Err(error) => tracing::debug!(%error, "Provider upgrade failed"),
            }
        });
        return Ok(switching_protocols(&key));
    }
    if request.method() != hyper::Method::POST {
        return Ok(reject(&info, StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let operation = request
        .uri()
        .path()
        .strip_prefix("/app/v1/")
        .unwrap_or("")
        .to_owned();
    let mode = match read_mode(request.headers()) {
        Ok(mode) => mode,
        Err(()) => {
            return Ok(reject(&info, StatusCode::BAD_REQUEST, "invalid_read_mode"));
        }
    };
    let resume_wait = match crate::subscriptions::ResumeWait::from_headers(request.headers()) {
        Ok(wait) => wait,
        Err(()) => {
            return Ok(reject(&info, StatusCode::BAD_REQUEST, "invalid_request"));
        }
    };
    let public = operation == "oauth-token"
        || matches!(
            operation.as_str(),
            "connect-start" | "connect-status" | "connect-cancel" | "connect-complete"
        );
    let limit = if operation == "original-prepare" {
        let Some(auth) = credential.clone() else {
            return Ok(failure(harmion_node::Error::Unauthenticated.into(), &info));
        };
        if let Err(err) = context
            .store
            .run(move |db| {
                let grants = harmion_node::access::permissions(db, &auth, SystemHost.now_micros())?;
                if grants.write.is_none() {
                    return Err(harmion_node::Error::Forbidden);
                }
                Ok(())
            })
            .await
        {
            return Ok(failure(err, &info));
        }
        MAX_ORIGINAL_UPLOAD
    } else if operation == "interpreter-call" {
        harmion_protocol::interpreter::MAX_CALL_BODY_BYTES
    } else if operation == "interpreter-register" {
        harmion_protocol::interpreter::MAX_MANIFEST_BYTES
    } else if operation == "connect-start" {
        harmion_protocol::connect::MAX_OFFER_BYTES
    } else {
        if !public && credential.is_none() {
            return Ok(failure(harmion_node::Error::Unauthenticated.into(), &info));
        }
        MAX_RECORD_BYTES
    };
    let body = match timeout(
        BODY_TIMEOUT,
        Limited::new(request.into_body(), limit).collect(),
    )
    .await
    {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => {
            if operation == "interpreter-call" {
                return Ok(failure(
                    harmion_node::Error::InterpreterInputTooLarge.into(),
                    &info,
                ));
            }
            if operation == "interpreter-register" {
                return Ok(failure(harmion_node::Error::InvalidRequest.into(), &info));
            }
            return Ok(reject(&info, StatusCode::PAYLOAD_TOO_LARGE, "invalid_body"));
        }
        Err(_) => {
            return Ok(reject(&info, StatusCode::REQUEST_TIMEOUT, "timeout"));
        }
    };
    let _ = activity.send(());
    // The local token endpoint and connection requests do not require an app
    // credential: the code/refresh token or one-time request secret is the proof.
    if operation == "oauth-token" {
        let Ok(_public_permit) = context.public_slots.clone().try_acquire_owned() else {
            return Ok(reject(&info, StatusCode::SERVICE_UNAVAILABLE, "capacity"));
        };
        return Ok(
            match crate::connect::handle_token(&context.store, &body).await {
                Ok(value) => success(&info, value, MAX_APP_RESPONSE_BYTES),
                Err(error) => failure(error, &info),
            },
        );
    }
    // A connection offer starts without an app credential. The one-time
    // request secret authorizes status and completion; owner approval is a
    // separate management operation.
    if matches!(
        operation.as_str(),
        "connect-start" | "connect-status" | "connect-cancel" | "connect-complete"
    ) {
        let Ok(_public_permit) = context.public_slots.clone().try_acquire_owned() else {
            return Ok(reject(&info, StatusCode::SERVICE_UNAVAILABLE, "capacity"));
        };
        return Ok(
            match crate::connect::handle_public(&context.store, &operation, body.to_vec()).await {
                Ok(value) => success(&info, value, MAX_APP_RESPONSE_BYTES),
                Err(error) => failure(error, &info),
            },
        );
    }
    let Some(credential) = credential else {
        return Ok(failure(harmion_node::Error::Unauthenticated.into(), &info));
    };
    let Ok(_request_permit) = context.request_slots.clone().try_acquire_owned() else {
        return Ok(reject(&info, StatusCode::SERVICE_UNAVAILABLE, "capacity"));
    };
    if operation == "frontier" {
        let outcome = crate::frontier::current(&context.store, credential, &body).await;
        return Ok(match outcome {
            Ok(value) => success(&info, value, MAX_APP_RESPONSE_BYTES),
            Err(error) => failure(error, &info),
        });
    }
    if operation == "frontier-wait" {
        let outcome = crate::frontier::wait(
            &context.store,
            context.frontier.clone(),
            credential,
            &body,
            _request_permit,
        )
        .await;
        return Ok(match outcome {
            Ok(value) => success(&info, value, MAX_APP_RESPONSE_BYTES),
            Err(error) => failure(error, &info),
        });
    }
    if operation == "original-open" {
        let outcome = context
            .store
            .run(move |s| {
                harmion_node::attachments::open(
                    s,
                    &credential,
                    SystemHost.now_micros(),
                    ContentId(id(&body)?),
                )
            })
            .await;
        return Ok(match outcome {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/octet-stream")
                .header("cache-control", "no-store")
                .header("x-content-type-options", "nosniff")
                .body(
                    Full::new(Bytes::from(bytes))
                        .map_err(|never| match never {})
                        .boxed_unsync(),
                )
                .unwrap(),
            Err(err) => failure(err, &info),
        });
    }
    let response_limit = if operation == "interpreter-call" {
        harmion_protocol::interpreter::MAX_RESPONSE_BYTES
    } else {
        MAX_APP_RESPONSE_BYTES
    };
    let result = dispatch(
        &context,
        credential,
        operation,
        body.to_vec(),
        mode,
        resume_wait,
    )
    .await;
    Ok(match result {
        Ok(value) => success(&info, value, response_limit),
        Err(error) => failure(error, &info),
    })
}

fn invalid() -> harmion_node::Error {
    harmion_node::Error::InvalidRequest
}
fn id(bytes: &[u8]) -> Result<[u8; 32], harmion_node::Error> {
    bytes.try_into().map_err(|_| invalid())
}
async fn dispatch<S: Store + Send + 'static>(
    context: &RequestContext<S>,
    credential: Credential,
    operation: String,
    body: Vec<u8>,
    mode: ReadMode,
    resume_wait: crate::subscriptions::ResumeWait,
) -> Result<Json, Error> {
    let store = &context.store;
    let subscriptions = context.subscriptions.clone();
    let interpreter = &context.interpreter;
    let registration = context.registration.clone();
    if matches!(
        operation.as_str(),
        "interpreter-list"
            | "interpreter-describe"
            | "interpreter-watch"
            | "interpreter-register"
            | "interpreter-unregister"
            | "interpreter-call"
            | "interpreter-cancel"
    ) {
        return interpreter
            .handle(store, credential, &operation, body)
            .await;
    }
    if matches!(operation.as_str(), "subscribe" | "resume" | "unsubscribe") {
        return subscriptions
            .handle(
                store,
                credential,
                &operation,
                &body,
                mode.format,
                resume_wait,
            )
            .await;
    }
    if operation == "revoke-self" {
        let before = Service::snapshot_registrations(store).await?;
        let outcome = store
            .run(move |s| application::revoke_self(s, SystemHost.now_micros(), &credential))
            .await?;
        let after = Service::snapshot_registrations(store).await;
        if let Ok(after) = &after {
            interpreter.record_registry_diff(&before, after).await;
        }
        interpreter.record_app_grants_change(outcome.app);
        interpreter
            .apply_detach_targets(store, &outcome.detached)
            .await;
        interpreter
            .app_changed(
                store,
                outcome.app,
                &harmion_node::access::Grants::default(),
                true,
            )
            .await;
        if let Err(error) = after {
            tracing::warn!(%error, "failed to snapshot interpreter registrations");
        }
        store.changes.send_replace(());
        return Ok(json!({"revoked":true}));
    }
    let searches = context.searches.clone();
    let local_save = store.local_save.clone();
    let changes = store.changes.clone();
    store.run(move |s| {
        let mut host = SystemHost;
        match operation.as_str() {
            "get" => {
                let view = application::get_with_tokens(
                    s,
                    &mut host,
                    &credential,
                    ContentId(id(&body)?),
                    mode.edit_tokens,
                    mode.format,
                )?;
                Ok(read_view_json(&view, mode.edit_tokens))
            }
            "query" => {
                use harmion_protocol::query::QueryRequest;
                let page = match harmion_protocol::query::decode_request(&body)? {
                    QueryRequest::Start { condition, limit } =>     harmion_node::query::start(s, &mut host, &credential, &condition, limit, mode.edit_tokens, mode.format)?,
                    QueryRequest::Next { cursor, limit } =>     harmion_node::query::next(s, &mut host, &credential, cursor, limit, mode.edit_tokens, mode.format)?,
                };
                let items: Vec<_> = page.items.iter().map(|item| read_view_json(item, mode.edit_tokens)).collect();
                Ok(json!({"items":items,"next":page.next.map(|cursor| hex(&cursor.0))}))
            },
            "search" => {
                use harmion_protocol::search::{
                    SearchCoverage, SearchPage, SearchRequest, SearchSemanticState, SearchSource,
                    decode_request, page_json,
                };
                let page = match decode_request(&body)? {
                    SearchRequest::Start {
                        text,
                        fields,
                        condition,
                        limit,
                    } => harmion_node::search::start(
                        &searches,
                        s,
                        &mut host,
                        &credential,
                        &text,
                        fields.as_deref(),
                        &condition,
                        limit,
                    )?,
                    SearchRequest::Next { cursor, limit } => harmion_node::search::next(
                        &searches,
                        s,
                        &mut host,
                        &credential,
                        cursor,
                        limit,
                    )?
                };
                Ok(page_json(&SearchPage {
                    items: page.items,
                    next: page.next,
                    source: SearchSource::Node,
                    coverage: SearchCoverage::All,
                    semantic: SearchSemanticState::Unavailable,
                }))
            },
            "conflicts" => Ok(conflict_view_json(&application::get_conflicts_with_format(
                    s,
                    &mut host,
                    &credential,
                    ContentId(id(&body)?),
                    mode.format,
                )?)),
            "original-prepare" => {
                let descriptor = harmion_node::attachments::prepare_image(s, &mut host, &credential, &body)?;
                Ok(json!({"descriptor": hex(&descriptor)}))
            }
            "save-batch" => {
                let (results, inserted) = application::save_batch(s, &mut host, &credential, &body, mode.format)?;
                if inserted {
                    local_save.notify_one();
                    changes.send_replace(());
                }
                Ok(json!({"saved":true,"results":results}))
            }
            "original-commit" => {
                let (result, inserted) = harmion_node::attachments::commit(s, &mut host, &credential, &body, mode.format)?;
                if inserted {
                    local_save.notify_one();
                    changes.send_replace(());
                }
                Ok(save_result_json(&result))
            }
            "save" => {
                let request = decode_save_request(&body)?;
                let (result, inserted) = application::save_with_outcome_format(s, &mut host, &credential, &request, mode.format)?;
                if inserted {
                    // The DB worker can finish a commit after the HTTP task is cancelled.
                    local_save.notify_one();
                    changes.send_replace(());
                }
                Ok(save_result_json(&result))
            },
            "identity" | "capabilities" | "permissions" if body.is_empty() => {
                let permissions = access::permissions(s, &credential, host.now_micros())?;
                Ok(match operation.as_str() {
                    "identity" => {
                        let mut registration = registration;
                        registration.cluster_root = s.transaction(|tx| Ok(tx.membership_root()?.map(|root| hex(root.bytes()))))?;
                        json!(registration)
                    },
                    "permissions" => json!(GrantSpec::from(permissions)),
                    _ => {
                        let methods = vec!["save-batch","original-open","original-prepare","original-commit","get","query","search","subscribe","resume","unsubscribe","conflicts","save","identity","permissions","capabilities","revoke-self","frontier","frontier-wait","interpreter-list","interpreter-describe","interpreter-register","interpreter-unregister","interpreter-watch","interpreter-call","interpreter-cancel"];
                        json!({"version":1,"save_batch_v1":true,"query":true,"search":true,"subscriptions":true,
                        "interpreter":true,
                        "interpreter_contract_version":harmion_protocol::interpreter::CONTRACT_VERSION,
                        "interpreter_max_active":harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS,
                        "interpreter_max_active_per_app":harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS_PER_APP,
                        "interpreter_max_active_per_provider":harmion_protocol::interpreter::MAX_ACTIVE_INVOCATIONS_PER_PROVIDER,
                        "interpreter_default_timeout_ms":harmion_protocol::interpreter::DEFAULT_TIMEOUT_MS,
                        "interpreter_max_timeout_ms":harmion_protocol::interpreter::MAX_TIMEOUT_MS,
                        "interpreter_max_call_body_bytes":harmion_protocol::interpreter::MAX_CALL_BODY_BYTES,
                        "interpreter_max_input_bytes":harmion_protocol::interpreter::MAX_INPUT_BYTES,
                        "interpreter_max_response_bytes":harmion_protocol::interpreter::MAX_RESPONSE_BYTES,
                        "interpreter_max_ws_frame_bytes":harmion_protocol::interpreter::MAX_WS_FRAME_BYTES,
                        "interpreter_max_assembly_buffer_bytes":harmion_protocol::interpreter::MAX_NODE_ASSEMBLY_BUFFER_BYTES,
                        "interpreter_max_providers_per_app":harmion_protocol::interpreter::MAX_PROVIDERS_PER_APP,
                        "interpreter_max_providers_per_node":harmion_protocol::interpreter::MAX_PROVIDERS_PER_NODE,
                        "query_max_page_items":harmion_protocol::query::MAX_QUERY_PAGE_ITEMS,
                        "query_ttl_seconds":harmion_node::query::QUERY_TTL_MICROS / 1_000_000,
                        "query_max_active":harmion_node::query::MAX_ACTIVE_QUERIES,
                        "query_max_version_refs":harmion_node::query::MAX_QUERY_VERSION_REFS,
                        "search_max_page_items":harmion_protocol::search::MAX_SEARCH_PAGE_ITEMS,
                        "search_ttl_seconds":harmion_node::search::SEARCH_TTL_MICROS / 1_000_000,
                        "search_max_active":harmion_node::search::MAX_ACTIVE_SEARCHES,
                        "search_max_results":harmion_node::search::MAX_SEARCH_RESULTS,
                        "search_max_fields":harmion_protocol::search::MAX_SEARCH_FIELDS,
                        "search_max_terms":harmion_protocol::search::MAX_SEARCH_TERMS,
                        "search_max_text_bytes":harmion_protocol::search::MAX_SEARCH_TEXT_BYTES,
                        "subscription_max_active":harmion_node::subscription::MAX_SUBSCRIPTIONS,
                        "subscription_max_visible":harmion_node::subscription::MAX_VISIBLE_CONTENTS,
                        "subscription_retained_changes":harmion_node::storage::MAX_RETAINED_CHANGES,
                        "subscription_idle_seconds":harmion_node::subscription::SUBSCRIPTION_IDLE_MICROS / 1_000_000,
                        "methods":methods})
                    },
                })
            },
            _ => Err(invalid()),
        }
    }).await
}

#[cfg(test)]
mod read_mode_tests;
#[cfg(test)]
mod response_tests;
