//! Unix-domain management server.
//!
//! The socket lives in a 0700 per-node directory under the user's runtime
//! directory and is reachable only by the node's OS user (peer credentials).
//! Remote access goes through an SSH stdio bridge that proxies the same bytes.
#[cfg(unix)]
use crate::{Error, SharedStore, SystemHost, error_map, management, transport};
#[cfg(unix)]
use harmion_node::{access::Actor, application::Host, storage::Store};
#[cfg(unix)]
use harmion_protocol::management::{self as wire, MAX_FRAME_BYTES, RequestFrame, ResponseFrame};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::{
    io::{self, Write},
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
};
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, mpsc, watch},
    task::JoinSet,
};

#[cfg(unix)]
const CONNECTION_LIMIT: usize = 32;
#[cfg(unix)]
const MAX_CONCURRENT_REQUESTS: usize = 8;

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
    match reader.read_exact(&mut length).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME_BYTES - 4 {
        return Err(transport("invalid management frame length"));
    }
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes).await?;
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
async fn connection<S: Store + Send + 'static>(
    stream: UnixStream,
    context: Arc<management::Context<S>>,
) -> Result<(), Error> {
    let (mut reader, mut writer) = stream.into_split();
    let slots = Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS));
    loop {
        let Some(raw) = read_frame(&mut reader).await? else {
            return Ok(());
        };
        let request: RequestFrame = match serde_json::from_slice(&raw) {
            Ok(request) => request,
            Err(_) => {
                let done = ResponseFrame::error(0, "invalid_request", None);
                write_frame(&mut writer, &done).await?;
                continue;
            }
        };
        let id = request.id;
        if request.v != wire::VERSION {
            let done = ResponseFrame::error(id, "unsupported_version", None);
            write_frame(&mut writer, &done).await?;
            continue;
        }
        if !wire::validate_operation(&request.op) {
            let done = ResponseFrame::error(id, "invalid_request", None);
            write_frame(&mut writer, &done).await?;
            continue;
        }
        let body = match request.decode_body() {
            Ok(body) => body,
            Err(_) => {
                let done = ResponseFrame::error(id, "invalid_body", None);
                write_frame(&mut writer, &done).await?;
                continue;
            }
        };
        let challenge = match request.decode_challenge() {
            Ok(value) => value,
            Err(_) => {
                let done = ResponseFrame::error(id, "invalid_challenge", None);
                write_frame(&mut writer, &done).await?;
                continue;
            }
        };
        let signature = match request.decode_signature() {
            Ok(value) => value,
            Err(_) => {
                let done = ResponseFrame::error(id, "invalid_signature", None);
                write_frame(&mut writer, &done).await?;
                continue;
            }
        };
        let Ok(_permit) = slots.clone().try_acquire_owned() else {
            let done = ResponseFrame::error(id, "capacity", None);
            write_frame(&mut writer, &done).await?;
            continue;
        };
        if request.op == "export" {
            if !body.is_empty() {
                let done = ResponseFrame::error(id, "invalid_request", None);
                write_frame(&mut writer, &done).await?;
                continue;
            }
            if let Err(error) =
                management::authorize(&context.store, "export", &[], challenge, signature).await
            {
                let (code, index) = error_map::code(&error);
                write_frame(&mut writer, &ResponseFrame::error(id, code, index)).await?;
                continue;
            }
            send_export(&context, id, &mut writer).await?;
            continue;
        }
        if management::requires_owner_assertion(&request.op)
            && let Err(error) = management::authorize(
                &context.store,
                &request.op,
                &body,
                challenge,
                signature.clone(),
            )
            .await
        {
            let (code, index) = error_map::code(&error);
            write_frame(&mut writer, &ResponseFrame::error(id, code, index)).await?;
            continue;
        }
        let response =
            match management::dispatch(&context, &request.op, body, challenge, signature).await {
                Ok(value) => ResponseFrame::done(id, value),
                Err(error) => {
                    let (code, index) = error_map::code(&error);
                    ResponseFrame::error(id, code, index)
                }
            };
        write_frame(&mut writer, &response).await?;
    }
}

#[cfg(unix)]
enum StreamMessage {
    Chunk(Vec<u8>),
    Done,
    Failed(Error),
}

#[cfg(unix)]
struct ChunkWriter<'a>(&'a mpsc::Sender<StreamMessage>);

#[cfg(unix)]
impl Write for ChunkWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let mut offset = 0;
        while offset < bytes.len() {
            let end = (offset + 32 * 1024).min(bytes.len());
            self.0
                .blocking_send(StreamMessage::Chunk(bytes[offset..end].to_vec()))
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client disconnected"))?;
            offset = end;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
async fn send_export<S: Store + Send + 'static>(
    context: &management::Context<S>,
    id: u64,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
) -> Result<(), Error> {
    let permit = match context.export_slot.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            let (code, index) = error_map::code(&Error::Node(harmion_node::Error::ExportBusy));
            write_frame(writer, &ResponseFrame::error(id, code, index)).await?;
            return Ok(());
        }
    };
    let snapshot = match management::export_snapshot(&context.store).await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let (code, index) = error_map::code(&error);
            write_frame(writer, &ResponseFrame::error(id, code, index)).await?;
            return Ok(());
        }
    };
    let store = context.store.clone();
    let (sender, mut receiver) = mpsc::channel::<StreamMessage>(2);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut output = ChunkWriter(&sender);
        let outcome = write_export(&store, &snapshot, &mut output);
        match outcome {
            Ok(()) => {
                let _ = sender.blocking_send(StreamMessage::Done);
            }
            Err(error) => {
                let _ = sender.blocking_send(StreamMessage::Failed(error));
            }
        }
    });
    let mut failure = None;
    while let Some(message) = receiver.recv().await {
        match message {
            StreamMessage::Chunk(bytes) => {
                write_frame(writer, &ResponseFrame::chunk(id, &bytes)).await?;
            }
            StreamMessage::Done => break,
            StreamMessage::Failed(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let done = match failure {
        None => ResponseFrame::done(id, json!({"exported": true})),
        Some(error) => {
            let (code, index) = error_map::code(&error);
            ResponseFrame::error(id, code, index)
        }
    };
    write_frame(writer, &done).await?;
    Ok(())
}

#[cfg(unix)]
fn write_export<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    snapshot: &harmion_node::export::Snapshot,
    output: impl Write,
) -> Result<(), Error> {
    let mut writer = harmion_protocol::export::ExportWriter::start(output)?;
    let mut after = None;
    let mut exported = std::collections::BTreeSet::new();
    loop {
        let ids = store
            .run_blocking(|db| snapshot.ids(db, Actor::Owner, SystemHost.now_micros(), after))
            .map_err(Error::Node)?;
        if ids.is_empty() {
            writer.finish()?;
            return Ok(());
        }
        for id in ids {
            let graph = store
                .run_blocking(|db| snapshot.content(db, Actor::Owner, SystemHost.now_micros(), id))
                .map_err(Error::Node)?;
            writer.content(&graph, id)?;
            for hash in harmion_protocol::export::original_hashes(&graph, id) {
                if exported.insert(hash) {
                    let data = store
                        .run_blocking(|db| {
                            snapshot.original(db, Actor::Owner, SystemHost.now_micros(), &hash)
                        })
                        .map_err(Error::Node)?;
                    writer.original(hash, data.as_deref())?;
                }
            }
            after = Some(id);
        }
    }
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
