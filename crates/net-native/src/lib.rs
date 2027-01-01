//! Native HTTP/TLS host adapters. Shared node semantics remain in harmion-node.
pub mod app;
mod connect;
mod error_map;
pub use error_map::code as error_code;
mod frontier;
mod interpreter;
pub mod iroh_peer;
pub mod management;
pub mod management_server;
mod membership_sync;
pub mod peer;
pub mod peer_v2;
pub mod recovery;
mod subscriptions;
pub mod sync;
pub mod tls;

use harmion_node::{application::Host, storage::Store};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// Bounds for a reused peer connection. A synchronization round can keep one
/// connection alive across many exchanges for up to a minute, so a single
/// fixed connection lifetime must not cut an active round short. These limits
/// separate the per-exchange deadline from the idle gap between exchanges and
/// from an absolute anti-abuse cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionLimits {
    /// Deadline for one request/response exchange.
    pub exchange: Duration,
    /// Maximum silence between two exchanges on the same connection.
    pub idle: Duration,
    /// Absolute lifetime cap, well above a full synchronization round budget.
    pub lifetime: Duration,
}
type RoundLocks =
    std::collections::BTreeMap<harmion_domain::NodeId, std::sync::Weak<tokio::sync::Mutex<()>>>;

#[derive(Debug, thiserror::Error)]
#[error("{self:?}")]
pub enum Error {
    Node(#[from] harmion_node::Error),
    Io(#[from] std::io::Error),
    Transport(String),
    /// The peer's signed-HTTPS replica is at its provisional challenge/rate
    /// capacity; retrying after `retry_after_ms` is appropriate.
    Capacity {
        retry_after_ms: u32,
    },
    /// The local `connect-start` rate budget is exhausted; retrying after a
    /// delay is appropriate.
    ConnectionCapacity,
    InvalidResponse,
    Timeout,
    RemoteRejected {
        update_id: harmion_domain::UpdateId,
        reason: harmion_protocol::Rejection,
    },
}
impl From<harmion_protocol::CodecError> for Error {
    fn from(e: harmion_protocol::CodecError) -> Self {
        Self::Node(e.into())
    }
}
/// Record transport failures without logging request headers or bodies.
fn trace_connection(
    service: &'static str,
    result: Result<Result<(), Error>, tokio::time::error::Elapsed>,
) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!(service, %error, "connection failed"),
        Err(_) => tracing::debug!(service, "connection timed out"),
    }
}

/// Record a rejected peer HTTP request without request bodies or credentials.
pub(crate) fn log_peer_rejection(
    service: &'static str,
    peer: Option<&harmion_domain::NodeId>,
    status: hyper::StatusCode,
    reason: &'static str,
) {
    if !status.is_client_error() && !status.is_server_error() {
        return;
    }
    let peer = peer.map(|node| harmion_protocol::hex(&node.0));
    let peer = peer.as_deref().unwrap_or("-");
    let status = status.as_u16();
    match status {
        400 | 404 => tracing::debug!(service, peer, status, reason, "peer request rejected"),
        _ => tracing::warn!(service, peer, status, reason, "peer request rejected"),
    }
}

fn transport(error: impl std::fmt::Display) -> Error {
    Error::Transport(error.to_string())
}

/// The `ring` crypto backend is kept deliberately: rustls 0.23.48 deprecated
/// `crypto::ring::default_provider` because `ring` has no post-quantum
/// algorithms, and this backend exposes no other provider constructor.
/// Switching to `aws-lc-rs` for post-quantum support is a separate decision.
#[allow(deprecated)]
pub fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

impl<S: Store + harmion_node::https_peer::ChallengeStore + Send + 'static> SharedStore<S> {
    /// Runs one synchronous challenge-store transaction off the async runtime.
    pub async fn run_challenge<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut S) -> Result<T, harmion_node::Error> + Send + 'static,
    ) -> Result<T, Error> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.run_blocking(f))
            .await
            .map_err(transport)?
            .map_err(Error::Node)
    }
}

pub struct SystemHost;

/// Host selection is separate from the shared synchronization state machine.
#[derive(Clone)]
pub struct NativeTransport {
    pub membership_signer: Option<Arc<harmion_node::membership_state::MembershipSigner>>,
    pub tls: Arc<tls::TlsIdentity>,
    pub iroh: Option<iroh_peer::IrohTransport>,
    /// Owner-supplied additional WebPKI trust anchors for signed-HTTPS targets
    /// (for example a private CA). Empty means the standard public roots.
    pub signed_https_roots: Vec<Vec<u8>>,
}
impl sync::PeerTransport for NativeTransport {
    async fn exchange(
        &self,
        local: harmion_node::storage::Identity,
        peer: &harmion_node::membership::Peer,
        command: harmion_protocol::PeerCommand,
    ) -> Result<harmion_protocol::PeerReply, Error> {
        let mut session = self.session(local, peer.clone())?;
        sync::PeerSession::exchange(&mut session, command).await
    }
    fn session(
        &self,
        local: harmion_node::storage::Identity,
        peer: harmion_node::membership::Peer,
    ) -> Result<impl sync::PeerSession, Error> {
        match peer.key {
            harmion_node::membership::PeerKey::TlsCertificate(_) => Ok(NativeSession::Tls(
                peer::TlsSession::new(&self.tls, local, &peer)?,
            )),
            harmion_node::membership::PeerKey::Iroh(_) => {
                let iroh = self.iroh.as_ref().ok_or(Error::InvalidResponse)?;
                Ok(NativeSession::Iroh(iroh_peer::IrohSession::new(
                    iroh, local, &peer,
                )?))
            }
            harmion_node::membership::PeerKey::SignedHttps(_) => {
                let signer = self
                    .membership_signer
                    .clone()
                    .ok_or(Error::InvalidResponse)?;
                let client = peer_v2::SignedHttpsClient::new(
                    peer.endpoint.clone(),
                    signer,
                    &self.signed_https_roots,
                )?;
                Ok(NativeSession::SignedHttps(
                    peer_v2::SignedHttpsSession::new(client, local, &peer)?,
                ))
            }
        }
    }
}

/// Per-round transport selected for one peer. Every variant owns only its own
/// connection scope and closes it when the round ends.
pub enum NativeSession {
    Tls(peer::TlsSession),
    Iroh(iroh_peer::IrohSession),
    SignedHttps(peer_v2::SignedHttpsSession),
}

impl sync::PeerSession for NativeSession {
    async fn exchange(
        &mut self,
        command: harmion_protocol::PeerCommand,
    ) -> Result<harmion_protocol::PeerReply, Error> {
        match self {
            Self::Tls(session) => sync::PeerSession::exchange(session, command).await,
            Self::Iroh(session) => sync::PeerSession::exchange(session, command).await,
            Self::SignedHttps(session) => sync::PeerSession::exchange(session, command).await,
        }
    }
}
impl Host for SystemHost {
    fn random_bytes(&mut self) -> Result<[u8; 32], harmion_node::Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|e| harmion_node::Error::Entropy(e.to_string()))?;
        Ok(bytes)
    }
    fn now_micros(&self) -> i64 {
        match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(time) => time.as_micros().min(i64::MAX as u128) as i64,
            Err(time) => -(time.duration().as_micros().min(i64::MAX as u128) as i64),
        }
    }
}

/// Moves DB callbacks off async network tasks; each callback holds the DB mutex
/// only for synchronous work. No lock is held across a network await.
pub struct SharedStore<S> {
    inner: Arc<Mutex<S>>,
    pub(crate) interpreter: Arc<interpreter::Service>,
    sync: Arc<Mutex<RoundLocks>>,
    local_save: Arc<tokio::sync::Notify>,
    changes: tokio::sync::watch::Sender<()>,
    /// Peers that sent an authenticated sync command since the scheduler last
    /// looked. The scheduler uses this to clear a failure backoff without
    /// another database read on every inbound request.
    seen: Arc<Mutex<std::collections::BTreeSet<harmion_domain::NodeId>>>,
}
impl<S> Clone for SharedStore<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            interpreter: self.interpreter.clone(),
            sync: self.sync.clone(),
            local_save: self.local_save.clone(),
            changes: self.changes.clone(),
            seen: self.seen.clone(),
        }
    }
}
impl<S: Store + Send + 'static> SharedStore<S> {
    pub fn new(store: S) -> Self {
        Self {
            inner: Arc::new(Mutex::new(store)),
            interpreter: Arc::new(interpreter::Service::new()),
            sync: Arc::new(Mutex::new(RoundLocks::new())),
            local_save: Arc::new(tokio::sync::Notify::new()),
            changes: tokio::sync::watch::Sender::new(()),
            seen: Arc::new(Mutex::new(std::collections::BTreeSet::new())),
        }
    }

    /// Records a peer that just completed an authenticated sync command. The
    /// scheduler drains this set and resets that peer's retry state.
    pub fn note_peer_seen(&self, node: harmion_domain::NodeId) {
        if let Ok(mut seen) = self.seen.lock() {
            seen.insert(node);
        }
    }

    /// Drains the peers seen since the previous call.
    pub fn take_peers_seen(&self) -> std::collections::BTreeSet<harmion_domain::NodeId> {
        self.seen
            .lock()
            .map(|mut seen| std::mem::take(&mut *seen))
            .unwrap_or_default()
    }

    /// Wait for a committed App update. The single sync driver can coalesce saves.
    pub async fn local_save_notified(&self) {
        self.local_save.notified().await;
    }

    /// Observe committed node changes (coalescing notifications) for the
    /// management protocol's `changes` subscription. The receiver starts at
    /// the current state and fires on each subsequent `send_replace`.
    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }

    pub(crate) async fn run_notifying<T: Send + 'static>(
        &self,
        changed: bool,
        f: impl FnOnce(&mut S) -> Result<T, harmion_node::Error> + Send + 'static,
    ) -> Result<T, Error> {
        let changes = self.changes.clone();
        self.run(move |store| {
            let value = f(store)?;
            if changed {
                changes.send_replace(());
            }
            Ok(value)
        })
        .await
    }

    /// Shorten the Provider WebSocket Ping/Pong heartbeat timings (tests).
    pub fn set_provider_heartbeat(&self, ping: std::time::Duration, pong: std::time::Duration) {
        self.interpreter.set_heartbeat(ping, pong);
    }

    pub(crate) fn round_lock(
        &self,
        node: harmion_domain::NodeId,
    ) -> Result<Arc<tokio::sync::Mutex<()>>, Error> {
        let mut locks = self
            .sync
            .lock()
            .map_err(|_| Error::Transport("round locks poisoned".into()))?;
        locks.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = locks.get(&node).and_then(std::sync::Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(node, Arc::downgrade(&lock));
        Ok(lock)
    }
    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut S) -> Result<T, harmion_node::Error> + Send + 'static,
    ) -> Result<T, Error> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.run_blocking(f))
            .await
            .map_err(transport)?
            .map_err(Error::Node)
    }

    pub(crate) fn run_blocking<T>(
        &self,
        f: impl FnOnce(&mut S) -> Result<T, harmion_node::Error>,
    ) -> Result<T, harmion_node::Error> {
        let mut store = self
            .inner
            .lock()
            .map_err(|_| harmion_node::Error::Storage("DB worker poisoned".into()))?;
        f(&mut *store)
    }
}

/// HTTP response body type shared by the App API and WebSocket transport.
pub(crate) type Body = http_body_util::combinators::UnsyncBoxBody<bytes::Bytes, std::io::Error>;
