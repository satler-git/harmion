//! Unix-domain management server.
//!
//! The socket lives in a 0700 per-node directory under the user's runtime
//! directory and is reachable only by the node's OS user (peer credentials).
//! Remote access goes through an SSH stdio bridge that proxies the same bytes.
#[cfg(unix)]
use crate::{Error, error_map, management, transport};
#[cfg(unix)]
use harmion_node::{application::Host, storage::Store};
#[cfg(unix)]
use harmion_protocol::management::{self as wire, MAX_FRAME_BYTES, RequestFrame, ResponseFrame};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Write},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    task::{Context as TaskContext, Poll},
    time::Duration,
};
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, mpsc, watch},
    task::{AbortHandle, JoinSet},
    time::{Instant, sleep_until, timeout},
};

#[cfg(unix)]
const CONNECTION_LIMIT: usize = 32;
#[cfg(unix)]
const FRAME_READ_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(unix)]
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(unix)]
const OPERATION_TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(unix)]
pub async fn serve<S: Store + Send + 'static>(
    listener: UnixListener,
    context: Arc<management::Context<S>>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    let euid = rustix::process::geteuid().as_raw();
    let slots = Arc::new(Semaphore::new(CONNECTION_LIMIT));
    let mut connections = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    return Ok(());
                }
                continue;
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept() => accepted,
        };
        let stream = accepted?.0;
        let credential = match stream.peer_cred() {
            Ok(credential) => credential,
            Err(error) => {
                tracing::debug!(%error, "management peer credential unavailable");
                continue;
            }
        };
        if credential.uid() != euid {
            tracing::warn!(
                uid = credential.uid(),
                "rejected management connection from another uid"
            );
            continue;
        }
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let context = context.clone();
        connections.spawn(async move {
            let _permit = permit;
            if let Err(error) = connection(stream, context).await {
                tracing::debug!(%error, "management connection ended");
            }
        });
    }
}

#[cfg(unix)]
async fn read_frame(
    reader: &mut tokio::net::unix::OwnedReadHalf,
) -> Result<Option<Vec<u8>>, Error> {
    let mut length = [0u8; 4];
    // Wait for the first byte without a per-frame deadline; the connection
    // idle timer closes sockets that never start a frame.
    let mut first = [0u8; 1];
    match reader.read(&mut first).await {
        Ok(0) => return Ok(None),
        Ok(_) => length[0] = first[0],
        Err(error) => return Err(error.into()),
    }
    let bytes = timeout(FRAME_READ_TIMEOUT, async {
        reader.read_exact(&mut length[1..]).await?;
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > MAX_FRAME_BYTES - 4 {
            return Err(transport("invalid management frame length"));
        }
        // Grow with the bytes actually received instead of allocating the
        // declared length up front.
        let mut bytes = Vec::with_capacity(length.min(8 * 1024));
        let mut buffer = [0u8; 8 * 1024];
        let mut remaining = length;
        while remaining > 0 {
            let want = remaining.min(buffer.len());
            let read = reader.read(&mut buffer[..want]).await?;
            if read == 0 {
                return Err(transport("management frame truncated"));
            }
            bytes.extend_from_slice(&buffer[..read]);
            remaining -= read;
        }
        Ok::<_, Error>(bytes)
    })
    .await
    .map_err(|_| transport("management frame read timed out"))??;
    Ok(Some(bytes))
}

#[cfg(unix)]
async fn write_frame(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    frame: &ResponseFrame,
) -> Result<(), Error> {
    let bytes = serde_json::to_vec(frame).map_err(transport)?;
    if bytes.len() > MAX_FRAME_BYTES - 4 {
        return Err(transport("management response frame too large"));
    }
    writer
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .await?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(unix)]
const MAX_QUEUED_REQUESTS: usize = 32;
#[cfg(unix)]
const MAX_SUBSCRIPTIONS: usize = 8;
#[cfg(unix)]
const MAX_SUBSCRIPTION_TOPICS: usize = 4;
#[cfg(unix)]
const PROGRESS_OPERATIONS: [&str; 2] = ["export", "sync"];

// One operation per connection is dispatched at a time. A cancel request is
// accepted while it runs; the state lets the operation and cancel race without
// both emitting a final frame.
#[cfg(unix)]
const OP_RUNNING: u8 = 0;
#[cfg(unix)]
const OP_FINISHED: u8 = 1;
#[cfg(unix)]
const OP_CANCELLED: u8 = 2;

#[cfg(unix)]
struct DecodedRequest {
    frame: RequestFrame,
    op: String,
    body: Vec<u8>,
    challenge: Option<[u8; 32]>,
    signature: Option<Vec<u8>>,
}

#[cfg(unix)]
struct ActiveOperation {
    id: u64,
    handle: AbortHandle,
    state: Arc<AtomicU8>,
}

#[cfg(unix)]
struct SubscriptionEvent {
    id: u64,
    sequence: u64,
}

#[cfg(unix)]
fn decode_request(raw: Vec<u8>) -> Result<DecodedRequest, Box<ResponseFrame>> {
    let request: RequestFrame = match serde_json::from_slice(&raw) {
        Ok(request) => request,
        Err(_) => return Err(Box::new(ResponseFrame::error(0, "invalid_request", None))),
    };
    let id = request.id;
    if request.v != wire::VERSION {
        return Err(Box::new(ResponseFrame::error(
            id,
            "unsupported_version",
            None,
        )));
    }
    if !wire::validate_operation(&request.op) {
        return Err(Box::new(ResponseFrame::error(id, "invalid_request", None)));
    }
    let body = match request.decode_body() {
        Ok(body) => body,
        Err(_) => return Err(Box::new(ResponseFrame::error(id, "invalid_body", None))),
    };
    let challenge = match request.decode_challenge() {
        Ok(value) => value,
        Err(_) => {
            return Err(Box::new(ResponseFrame::error(
                id,
                "invalid_challenge",
                None,
            )));
        }
    };
    let signature = match request.decode_signature() {
        Ok(value) => value,
        Err(_) => {
            return Err(Box::new(ResponseFrame::error(
                id,
                "invalid_signature",
                None,
            )));
        }
    };
    Ok(DecodedRequest {
        op: request.op.clone(),
        frame: request,
        body,
        challenge,
        signature,
    })
}

/// Messages to the connection writer. The writer drops any ordinary frame
/// for a request id after that id's final `done`/`error` frame was written, so
/// a cancelled task or blocking export cannot leave trailing frames that
/// corrupt the next request. Subscription events are not request finals and
/// are delivered explicitly.
#[cfg(unix)]
enum Outbound {
    Frame(ResponseFrame),
    SubscriptionEvent(ResponseFrame),
    Reopen(u64),
}

#[cfg(unix)]
async fn send_frame(frames: &mpsc::Sender<Outbound>, frame: ResponseFrame) -> Result<(), Error> {
    frames
        .send(Outbound::Frame(frame))
        .await
        .map_err(|_| transport("management writer closed"))
}

#[cfg(unix)]
async fn send_subscription_event(
    frames: &mpsc::Sender<Outbound>,
    frame: ResponseFrame,
) -> Result<(), Error> {
    frames
        .send(Outbound::SubscriptionEvent(frame))
        .await
        .map_err(|_| transport("management writer closed"))
}

#[cfg(unix)]
async fn reopen_request(frames: &mpsc::Sender<Outbound>, id: u64) -> Result<(), Error> {
    frames
        .send(Outbound::Reopen(id))
        .await
        .map_err(|_| transport("management writer closed"))
}

#[cfg(unix)]
async fn send_error(frames: &mpsc::Sender<Outbound>, id: u64, error: &Error) -> Result<(), Error> {
    let (code, index) = error_map::code(error);
    send_frame(frames, ResponseFrame::error(id, code, index)).await
}

#[cfg(unix)]
fn parse_u64_body(body: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(body).ok().map(u64::from_be_bytes)
}

#[cfg(unix)]
async fn run_operation<S: Store + Send + 'static>(
    request: DecodedRequest,
    context: Arc<management::Context<S>>,
    frames: mpsc::Sender<Outbound>,
    done: mpsc::Sender<u64>,
    state: Arc<AtomicU8>,
) {
    let id = request.frame.id;
    let operation = request.op.as_str();
    let progress = PROGRESS_OPERATIONS.contains(&operation);
    let cancelled = || state.load(Ordering::SeqCst) == OP_CANCELLED;
    if cancelled() {
        return;
    }
    let owner_authorized = match management::preauthorize(
        &context.store,
        operation,
        &request.body,
        request.challenge,
        request.signature.clone(),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => {
            if state
                .compare_exchange(OP_RUNNING, OP_FINISHED, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                let _ = send_error(&frames, id, &error).await;
                let _ = done.send(id).await;
            }
            return;
        }
    };
    if cancelled() {
        return;
    }
    if progress {
        let _ = send_frame(
            &frames,
            ResponseFrame::progress(id, json!({"operation": operation, "phase": "started"})),
        )
        .await;
    }
    let export_audit_body = if operation == "export" {
        request.body.clone()
    } else {
        Vec::new()
    };
    let outcome = timeout(OPERATION_TIMEOUT, async {
        if operation == "export" {
            run_export(context.clone(), id, &frames, &state)
                .await
                .map(|()| json!({"exported": true}))
        } else {
            management::dispatch(&context, operation, request.body, owner_authorized).await
        }
    })
    .await
    .unwrap_or(Err(Error::Timeout));
    if operation == "export" {
        management::record_outcome(
            &context.store,
            operation,
            &export_audit_body,
            outcome.is_ok(),
        )
        .await;
    }
    if state
        .compare_exchange(OP_RUNNING, OP_FINISHED, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // Cancel already emitted the final `cancelled` error frame; the writer
        // also drops any frame that raced past this point.
        return;
    }
    let final_frame = match outcome {
        Ok(value) => {
            if progress {
                let _ = send_frame(
                    &frames,
                    ResponseFrame::progress(
                        id,
                        json!({"operation": operation, "phase": "completed"}),
                    ),
                )
                .await;
            }
            ResponseFrame::done(id, value)
        }
        Err(error) => {
            let (code, index) = error_map::code(&error);
            ResponseFrame::error(id, code, index)
        }
    };
    let _ = send_frame(&frames, final_frame).await;
    let _ = done.send(id).await;
}

#[cfg(unix)]
async fn connection<S: Store + Send + 'static>(
    stream: UnixStream,
    context: Arc<management::Context<S>>,
) -> Result<(), Error> {
    let (mut reader, writer) = stream.into_split();
    let (frames_tx, mut frames_rx) = mpsc::channel::<Outbound>(128);
    let write_task = tokio::spawn(async move {
        let mut writer = writer;
        let mut finalized = HashSet::new();
        while let Some(message) = frames_rx.recv().await {
            let frame = match message {
                Outbound::Reopen(id) => {
                    finalized.remove(&id);
                    continue;
                }
                Outbound::SubscriptionEvent(frame) => frame,
                Outbound::Frame(frame) => {
                    if finalized.contains(&frame.id) {
                        continue;
                    }
                    // `done` and `error` have `ok` set and no event; chunks,
                    // progress and subscription events are non-final events.
                    if frame.event.is_none() && frame.ok.is_some() {
                        finalized.insert(frame.id);
                    }
                    frame
                }
            };
            if write_frame(&mut writer, &frame).await.is_err() {
                break;
            }
        }
    });
    let (reader_tx, mut reader_rx) = mpsc::channel::<Vec<u8>>(MAX_QUEUED_REQUESTS + 2);
    let read_task = tokio::spawn(async move {
        while let Ok(Some(raw)) = read_frame(&mut reader).await {
            if reader_tx.send(raw).await.is_err() {
                break;
            }
        }
    });
    let (done_tx, mut done_rx) = mpsc::channel::<u64>(MAX_QUEUED_REQUESTS + 2);
    let (events_tx, mut events_rx) = mpsc::channel::<SubscriptionEvent>(64);
    let mut queue: VecDeque<DecodedRequest> = VecDeque::new();
    let mut active: Option<ActiveOperation> = None;
    let mut subscriptions: HashMap<u64, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut idle_deadline = Instant::now() + IDLE_TIMEOUT;

    let start_next = |queue: &mut VecDeque<DecodedRequest>,
                      active: &mut Option<ActiveOperation>| {
        if active.is_none()
            && let Some(request) = queue.pop_front()
        {
            let id = request.frame.id;
            let state = Arc::new(AtomicU8::new(OP_RUNNING));
            let task_state = state.clone();
            let context = context.clone();
            let frames = frames_tx.clone();
            let done = done_tx.clone();
            let handle = tokio::spawn(async move {
                run_operation(request, context, frames, done, task_state).await;
            });
            *active = Some(ActiveOperation {
                id,
                handle: handle.abort_handle(),
                state,
            });
        }
    };

    let outcome: Result<(), Error> = async {
        loop {
            tokio::select! {
                raw = reader_rx.recv() => {
                    let Some(raw) = raw else { break; };
                    idle_deadline = Instant::now() + IDLE_TIMEOUT;
                    let decoded = match decode_request(raw) {
                        Ok(decoded) => decoded,
                        Err(response) => {
                            reopen_request(&frames_tx, response.id).await?;
                            send_frame(&frames_tx, *response).await?;
                            continue;
                        }
                    };
                    let id = decoded.frame.id;
                    reopen_request(&frames_tx, id).await?;
                    match decoded.op.as_str() {
                        "cancel" => {
                            let target = match parse_u64_body(&decoded.body) {
                                Some(target) => target,
                                None => {
                                    send_frame(&frames_tx, ResponseFrame::error(id, "invalid_request", None)).await?;
                                    continue;
                                }
                            };
                            let mut cancelled = false;
                            if active.as_ref().is_some_and(|active| active.id == target) {
                                let active_ref = active.as_ref().expect("checked");
                                if active_ref.state.compare_exchange(
                                    OP_RUNNING,
                                    OP_CANCELLED,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                ).is_ok() {
                                    active_ref.handle.abort();
                                    active.take();
                                    send_frame(&frames_tx, ResponseFrame::error(target, "cancelled", None)).await?;
                                    cancelled = true;
                                }
                            } else if let Some(position) =
                                queue.iter().position(|queued| queued.frame.id == target)
                            {
                                queue.remove(position);
                                send_frame(&frames_tx, ResponseFrame::error(target, "cancelled", None)).await?;
                                cancelled = true;
                            }
                            send_frame(&frames_tx, ResponseFrame::done(id, json!({"cancelled": cancelled}))).await?;
                            start_next(&mut queue, &mut active);
                        }
                        "unsubscribe" => {
                            let removed = match parse_u64_body(&decoded.body) {
                                Some(target) => {
                                    let removed = subscriptions.remove(&target);
                                    if let Some(handle) = removed { handle.abort(); true } else { false }
                                }
                                None => {
                                    send_frame(&frames_tx, ResponseFrame::error(id, "invalid_request", None)).await?;
                                    continue;
                                }
                            };
                            send_frame(&frames_tx, ResponseFrame::done(id, json!({"unsubscribed": removed}))).await?;
                        }
                        "subscribe" => {
                            #[derive(serde::Deserialize)]
                            #[serde(deny_unknown_fields)]
                            struct Request { topics: Vec<String> }
                            let request: Request = match serde_json::from_slice(&decoded.body) {
                                Ok(request) => request,
                                Err(_) => {
                                    send_frame(&frames_tx, ResponseFrame::error(id, "invalid_request", None)).await?;
                                    continue;
                                }
                            };
                            if request.topics.is_empty()
                                || request.topics.len() > MAX_SUBSCRIPTION_TOPICS
                                || request.topics.iter().any(|topic| topic != "changes")
                                || subscriptions.contains_key(&id)
                            {
                                send_frame(&frames_tx, ResponseFrame::error(id, "invalid_request", None)).await?;
                                continue;
                            }
                            if subscriptions.len() >= MAX_SUBSCRIPTIONS {
                                send_frame(&frames_tx, ResponseFrame::error(id, "capacity", None)).await?;
                                continue;
                            }
                            send_frame(
                                &frames_tx,
                                ResponseFrame::done(id, json!({"subscription": id, "topics": request.topics})),
                            ).await?;
                            let mut changes = context.store.subscribe_changes();
                            let events = events_tx.clone();
                            let mut sequence = 0u64;
                            subscriptions.insert(
                                id,
                                tokio::spawn(async move {
                                    while changes.changed().await.is_ok() {
                                        sequence += 1;
                                        if events.send(SubscriptionEvent { id, sequence }).await.is_err() {
                                            break;
                                        }
                                    }
                                }),
                            );
                        }
                        _ => {
                            if active.is_none() && queue.is_empty() {
                                queue.push_back(decoded);
                                start_next(&mut queue, &mut active);
                            } else if queue.len() >= MAX_QUEUED_REQUESTS {
                                send_frame(&frames_tx, ResponseFrame::error(id, "capacity", None)).await?;
                            } else {
                                queue.push_back(decoded);
                            }
                        }
                    }
                }
                completed = done_rx.recv() => {
                    let Some(id) = completed else { break; };
                    idle_deadline = Instant::now() + IDLE_TIMEOUT;
                    if active.as_ref().is_some_and(|active| active.id == id) {
                        active.take();
                        start_next(&mut queue, &mut active);
                    }
                }
                event = events_rx.recv() => {
                    let Some(event) = event else { break; };
                    idle_deadline = Instant::now() + IDLE_TIMEOUT;
                    if !subscriptions.contains_key(&event.id) {
                        continue;
                    }
                    send_subscription_event(
                        &frames_tx,
                        ResponseFrame::event(
                            event.id,
                            "changes",
                            json!({"topic": "changes", "sequence": event.sequence}),
                        ),
                    ).await?;
                }
                _ = sleep_until(idle_deadline) => {
                    if active.is_some() || !subscriptions.is_empty() {
                        idle_deadline = Instant::now() + IDLE_TIMEOUT;
                    } else {
                        tracing::debug!("management connection idle timeout");
                        break;
                    }
                }
            }
        }
        Ok(())
    }.await;

    read_task.abort();
    let _ = read_task.await;
    if let Some(active) = active.take() {
        active.state.store(OP_CANCELLED, Ordering::SeqCst);
        active.handle.abort();
    }
    for (_, handle) in subscriptions.drain() {
        handle.abort();
    }
    drop(frames_tx);
    write_task.abort();
    let _ = write_task.await;
    outcome
}

#[cfg(unix)]
fn write_export<S: Store + Send + 'static>(
    store: &crate::SharedStore<S>,
    snapshot: &harmion_node::export::Snapshot,
    output: impl Write,
) -> Result<(), Error> {
    let mut writer = harmion_protocol::export::ExportWriter::start(output)?;
    let mut after = None;
    let mut exported = std::collections::BTreeSet::new();
    loop {
        let ids = store
            .run_blocking(|db| {
                snapshot.ids(
                    db,
                    harmion_node::access::Actor::Owner,
                    crate::SystemHost.now_micros(),
                    after,
                )
            })
            .map_err(Error::Node)?;
        if ids.is_empty() {
            writer.finish()?;
            return Ok(());
        }
        for id in ids {
            let graph = store
                .run_blocking(|db| {
                    snapshot.content(
                        db,
                        harmion_node::access::Actor::Owner,
                        crate::SystemHost.now_micros(),
                        id,
                    )
                })
                .map_err(Error::Node)?;
            writer.content(&graph, id)?;
            for hash in harmion_protocol::export::original_hashes(&graph, id) {
                if exported.insert(hash) {
                    let data = store
                        .run_blocking(|db| {
                            snapshot.original(
                                db,
                                harmion_node::access::Actor::Owner,
                                crate::SystemHost.now_micros(),
                                &hash,
                            )
                        })
                        .map_err(Error::Node)?;
                    writer.original(hash, data.as_deref())?;
                }
            }
            after = Some(id);
        }
    }
}

#[cfg(unix)]
struct FrameWriter<'a> {
    id: u64,
    frames: &'a mpsc::Sender<Outbound>,
    state: &'a AtomicU8,
    chunks: u64,
}

#[cfg(unix)]
impl Write for FrameWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.state.load(Ordering::SeqCst) != OP_RUNNING {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        for chunk in bytes.chunks(32 * 1024) {
            if self.state.load(Ordering::SeqCst) != OP_RUNNING {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            self.frames
                .blocking_send(Outbound::Frame(ResponseFrame::chunk(self.id, chunk)))
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client disconnected"))?;
            self.chunks += 1;
            if self.chunks.is_multiple_of(16) {
                if self.state.load(Ordering::SeqCst) != OP_RUNNING {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                let _ = self
                    .frames
                    .blocking_send(Outbound::Frame(ResponseFrame::progress(
                        self.id,
                        json!({"operation": "export", "phase": "streaming", "chunks": self.chunks}),
                    )));
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
async fn run_export<S: Store + Send + 'static>(
    context: Arc<management::Context<S>>,
    id: u64,
    frames: &mpsc::Sender<Outbound>,
    state: &Arc<AtomicU8>,
) -> Result<(), Error> {
    let permit = match context.export_slot.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return Err(Error::Node(harmion_node::Error::ExportBusy)),
    };
    let snapshot = management::export_snapshot(&context.store).await?;
    let store = context.store.clone();
    let sender = frames.clone();
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut output = FrameWriter {
            id,
            frames: &sender,
            state: &state,
            chunks: 0,
        };
        write_export(&store, &snapshot, &mut output)
    })
    .await
    .map_err(|_| transport("export task failed"))?
}

// Keep unused-import warnings quiet on non-unix targets where the server is
// not compiled yet.
#[cfg(not(unix))]
#[allow(dead_code)]
fn _unused() {}
#[cfg(unix)]
#[allow(dead_code)]
fn _assert_poll_types(
    _: Pin<&mut (dyn std::future::Future<Output = ()> + Send)>,
    _: &mut TaskContext<'_>,
    _: Poll<()>,
) {
}
#[cfg(unix)]
#[allow(dead_code)]
fn _unused_io(_: &dyn io::Write) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;

    #[tokio::test]
    async fn read_frame_reads_incrementally_and_rejects_truncated_large_frames() {
        let (mut writer, peer) = UnixStream::pair().unwrap();
        let (mut reader, _) = peer.into_split();
        let payload = vec![7u8; 32 * 1024];
        let expected = payload.clone();
        let task = tokio::spawn(async move {
            writer
                .write_all(&(payload.len() as u32).to_be_bytes())
                .await
                .unwrap();
            for chunk in payload.chunks(1024) {
                writer.write_all(chunk).await.unwrap();
                writer.flush().await.unwrap();
            }
        });
        let frame = read_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(frame, expected);
        task.await.unwrap();

        // A huge declared length followed by EOF must fail without waiting for
        // the full declared frame or preallocating it.
        let (mut writer, peer) = UnixStream::pair().unwrap();
        let (mut reader, _) = peer.into_split();
        writer
            .write_all(&((MAX_FRAME_BYTES - 4) as u32).to_be_bytes())
            .await
            .unwrap();
        writer.write_all(&[1, 2, 3]).await.unwrap();
        writer.shutdown().await.unwrap();
        let error = tokio::time::timeout(FRAME_READ_TIMEOUT, read_frame(&mut reader))
            .await
            .expect("truncated frame must fail promptly")
            .unwrap_err();
        assert!(error.to_string().contains("truncated"));
    }
}
