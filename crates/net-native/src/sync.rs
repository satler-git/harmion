//! Fixed-high synchronization independent of HTTP and TLS framing.
use crate::{Error, SharedStore, SystemHost};
use harmion_domain::NodeId;
use harmion_node::{application::Host, sync_status};
use harmion_node::{
    membership::{self, Peer},
    replication,
    storage::{Identity, Store},
};
use harmion_protocol::*;
use std::{future::Future, time::Duration};

/// A manual or owner-visible round keeps the historical 30-second budget.
pub const DEFAULT_SYNC_DEADLINE: Duration = Duration::from_secs(30);

/// Attachment inventory is exchanged in bounded pages, but a peer can always
/// return a full page again. Cap the *new downloads* one round may do, and bound
/// the whole scan by time, so a peer cannot hold the round (and its scheduler
/// slot) open indefinitely (NN-1). The count charges new downloads only: the scan
/// restarts from the peer's first page every round, so charging enumerated items
/// would stop at the same prefix forever (RV-1).
const MAX_ORIGINAL_FETCHES_PER_ROUND: usize = 256;
const ORIGINAL_ROUND_BUDGET: Duration = Duration::from_secs(60);

/// A connection-reuse scope for one synchronization round against one peer.
/// Implementations keep any connection private to this session, discard it on
/// an error, and close it on drop.
pub trait PeerSession: Send {
    fn exchange(
        &mut self,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send;
}

struct DirectSession<'a, T: PeerTransport + ?Sized> {
    transport: &'a T,
    local: Identity,
    peer: Peer,
}

impl<T: PeerTransport + ?Sized> PeerSession for DirectSession<'_, T> {
    fn exchange(
        &mut self,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send {
        self.transport.exchange(self.local, &self.peer, command)
    }
}

/// Host transport authenticates the remote against the approved binding before
/// sending data, and verifies the response cluster/node. A response from an
/// unverified connection must never be returned. Implementations bound frames,
/// deadlines and connection lifetime; they do not commit records or cursors.
pub trait PeerTransport: Send + Sync {
    fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send;

    /// Opens a round-scoped session. The default opens one connection per
    /// exchange for simple test transports; real transports reuse one
    /// connection across the round and close it when the session drops.
    fn session(&self, local: Identity, peer: Peer) -> Result<impl PeerSession, Error> {
        Ok(DirectSession {
            transport: self,
            local,
            peer,
        })
    }
}

/// Bounds one exchange. Background rounds use a shorter budget than a manual
/// round so an offline peer cannot hold a scheduled sync for the full 30s.
pub(crate) async fn session_exchange_within(
    session: &mut (impl PeerSession + ?Sized),
    deadline: Duration,
    command: PeerCommand,
) -> Result<PeerReply, Error> {
    match tokio::time::timeout(deadline, session.exchange(command)).await {
        Ok(reply) => reply,
        Err(_) => Err(Error::Timeout),
    }
}

/// Capacity answers are a temporary rate limit, not a lost round. Retry a
/// bounded number of times, honouring the server's `retry_after_ms` with a
/// per-wait and total-wait cap, and keep the current cursor intact.
pub(crate) const MAX_CAPACITY_RETRIES: u32 = 3;
pub(crate) const MAX_CAPACITY_WAIT: Duration = Duration::from_secs(5);
pub(crate) const MAX_CAPACITY_TOTAL_WAIT: Duration = Duration::from_secs(10);

pub(crate) async fn session_exchange_retrying(
    session: &mut (impl PeerSession + ?Sized),
    deadline: Duration,
    command: &PeerCommand,
) -> Result<PeerReply, Error> {
    // One cumulative budget for this logical exchange, including every
    // capacity retry and wait. Each attempt and wait decision only receives
    // what remains, so repeated slow 429 answers cannot exceed `deadline`.
    let limit = tokio::time::Instant::now() + deadline;
    let mut retries = 0u32;
    let mut waited = Duration::ZERO;
    let mut last_capacity = None;
    loop {
        let remaining = limit.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(match last_capacity {
                Some(retry_after_ms) => Error::Capacity { retry_after_ms },
                None => Error::Timeout,
            });
        }
        match session_exchange_within(session, remaining, command.clone()).await {
            Err(Error::Capacity { retry_after_ms }) if retries < MAX_CAPACITY_RETRIES => {
                last_capacity = Some(retry_after_ms);
                let wait = Duration::from_millis(u64::from(retry_after_ms)).min(MAX_CAPACITY_WAIT);
                let remaining = limit.saturating_duration_since(tokio::time::Instant::now());
                if wait >= remaining || waited.saturating_add(wait) > MAX_CAPACITY_TOTAL_WAIT {
                    return Err(Error::Capacity { retry_after_ms });
                }
                waited = waited.saturating_add(wait);
                retries += 1;
                tokio::time::sleep(wait).await;
                if tokio::time::Instant::now() >= limit {
                    return Err(Error::Capacity { retry_after_ms });
                }
            }
            Err(Error::Timeout)
                if last_capacity.is_some() && tokio::time::Instant::now() >= limit =>
            {
                return Err(Error::Capacity {
                    retry_after_ms: last_capacity.expect("checked"),
                });
            }
            result => return result,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub uploaded: u64,
    pub downloaded: u64,
    pub local_high: u64,
    pub remote_high: u64,
}

async fn check_remote_cursor(
    session: &mut (impl PeerSession + ?Sized),
    deadline: Duration,
    epoch: LogEpoch,
    cursor: u64,
    frozen_high: u64,
) -> Result<(), Error> {
    if cursor <= frozen_high {
        return Ok(());
    }
    // Another inbound transfer can finish beyond this round's frozen high.
    // Distinguish that from a sender rolling its log back without changing epoch.
    match session_exchange_retrying(session, deadline, &PeerCommand::Status).await? {
        PeerReply::Status {
            epoch: current_epoch,
            high,
        } if current_epoch == epoch && cursor <= high => Ok(()),
        _ => Err(Error::InvalidResponse),
    }
}

#[tracing::instrument(level = "debug", skip_all, fields(peer = %hex(&node.0)))]
pub async fn sync_once<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    transport: &(impl PeerTransport + ?Sized),
    node: NodeId,
) -> Result<SyncReport, Error> {
    sync_once_within(store, transport, node, DEFAULT_SYNC_DEADLINE).await
}

/// One outgoing round with an explicit per-exchange deadline. The default
/// [`sync_once`] keeps the 30-second manual budget; the runtime passes a
/// shorter deadline for automatic rounds.
pub async fn sync_once_within<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    transport: &(impl PeerTransport + ?Sized),
    node: NodeId,
    deadline: Duration,
) -> Result<SyncReport, Error> {
    // A stalled remote must not hold up unrelated peers. Keep same-peer outgoing
    // rounds serialized; inbound receipt still uses durable transactional cursors.
    let lock = store.round_lock(node)?;
    // Outcome writes run on blocking workers and may outlive a cancelled caller.
    // Keep serialization until those writes actually finish, not just until await
    // is dropped, so an older outcome cannot overwrite a newer same-peer round.
    let round = std::sync::Arc::new(lock.lock_owned().await);
    let result = sync_round(store, transport, node, round.clone(), deadline).await;
    if let Err(error) = &result {
        let code = failure_code(error);
        // Diagnostics must not replace the original synchronization failure.
        // Once submitted, this write may commit even if the caller is cancelled.
        if let Err(record_error) = store
            .run(move |s| {
                let _round = round;
                s.transaction(|tx| {
                    sync_status::record_failure(tx, node, SystemHost.now_micros(), code)
                })
            })
            .await
        {
            tracing::debug!(%record_error, "could not persist sync failure");
        }
    }
    result
}

/// Stable, bounded diagnostic codes; never persist transport messages or payloads.
fn failure_code(error: &Error) -> &'static str {
    use harmion_node::Error as N;
    match error {
        Error::Timeout => "timeout",
        Error::Capacity { .. } => "capacity",
        Error::Io(_) | Error::Transport(_) => "transport_error",
        Error::InvalidResponse => "invalid_response",
        Error::RemoteRejected { .. } | Error::Node(N::RecordRejected { .. }) => "record_rejected",
        Error::Node(N::PeerRetired) => "peer_retired",
        Error::Node(N::MembershipConflict) => "membership_conflict",
        Error::Node(N::Unauthenticated) => "unauthenticated",
        Error::Node(N::IdentityMismatch) => "identity_mismatch",
        Error::Node(N::Storage(_) | N::CorruptLog) => "storage_error",
        _ => "sync_error",
    }
}

async fn sync_round<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    transport: &(impl PeerTransport + ?Sized),
    node: NodeId,
    round: std::sync::Arc<tokio::sync::OwnedMutexGuard<()>>,
    deadline: Duration,
) -> Result<SyncReport, Error> {
    let control = store
        .run(move |s| {
            s.transaction(|tx| {
                if tx.membership_root()?.is_none() {
                    return Ok(None);
                }
                Ok(Some((
                    tx.identity(),
                    tx.peer(node)?.ok_or(harmion_node::Error::Unauthenticated)?,
                )))
            })
        })
        .await?;
    let mut carried = None;
    if let Some((identity, peer)) = control {
        let mut session = transport.session(identity, peer.clone())?;
        crate::membership_sync::exchange(store, &mut session, identity, &peer, deadline).await?;
        carried = Some((identity, peer, session));
    }
    let (local, peer, local_high) = store
        .run(move |s| {
            s.transaction(|tx| {
                Ok((
                    tx.identity(),
                    membership::active_peer(tx, node)?,
                    replication::high(tx)?,
                ))
            })
        })
        .await?;
    let mut session = match carried {
        Some((identity, carried_peer, session)) if identity == local && carried_peer == peer => {
            session
        }
        _ => transport.session(local, peer.clone())?,
    };
    let PeerReply::Status {
        epoch,
        high: remote_high,
    } = session_exchange_retrying(&mut session, deadline, &PeerCommand::Status).await?
    else {
        return Err(Error::InvalidResponse);
    };
    let PeerReply::Cursor {
        epoch: echoed,
        through: mut upload,
    } = session_exchange_retrying(
        &mut session,
        deadline,
        &PeerCommand::Cursor { epoch: local.epoch },
    )
    .await?
    else {
        return Err(Error::InvalidResponse);
    };
    if echoed != local.epoch {
        return Err(Error::InvalidResponse);
    }
    if upload > local_high && upload > store.run(|s| s.transaction(replication::high)).await? {
        return Err(Error::InvalidResponse);
    }
    let mut download = store
        .run(move |s| {
            s.transaction(|tx| {
                membership::active_peer(tx, node)?;
                tx.cursor(node, epoch)
            })
        })
        .await?;
    check_remote_cursor(&mut session, deadline, epoch, download, remote_high).await?;
    let mut report = SyncReport {
        local_high,
        remote_high,
        ..SyncReport::default()
    };
    while upload < local_high || download < remote_high {
        if upload < local_high {
            let page = store
                .run(move |s| {
                    s.transaction(|tx| {
                        membership::active_peer(tx, node)?;
                        replication::page(tx, local.epoch, upload, local_high)
                    })
                })
                .await?;
            let through = page.through;
            let count = page.entries.len() as u64;
            match session_exchange_retrying(&mut session, deadline, &PeerCommand::Accept(page))
                .await?
            {
                PeerReply::Ack {
                    epoch: received,
                    through: accepted,
                } if received == local.epoch && accepted == through && accepted > upload => {
                    upload = accepted;
                    report.uploaded += count;
                }
                PeerReply::CursorMismatch {
                    epoch: received,
                    current,
                } if received == local.epoch && current > upload => {
                    if current > local_high
                        && current > store.run(|s| s.transaction(replication::high)).await?
                    {
                        return Err(Error::InvalidResponse);
                    }
                    upload = current
                }
                _ => return Err(Error::InvalidResponse),
            }
        }
        if download < remote_high {
            store
                .run(move |s| s.transaction(|tx| membership::active_peer(tx, node).map(|_| ())))
                .await?;
            let command = PeerCommand::Page {
                epoch,
                after: download,
                high: remote_high,
            };
            let PeerReply::Page(page) =
                session_exchange_retrying(&mut session, deadline, &command).await?
            else {
                return Err(Error::InvalidResponse);
            };
            if page.epoch != epoch
                || page.after != download
                || page.high != remote_high
                || page.through <= download
            {
                return Err(Error::InvalidResponse);
            }
            let count = page.entries.len() as u64;
            let expected = peer.clone();
            let received = store
                .run_notifying(true, move |s| {
                    membership::receive_response(s, &expected, &page)
                })
                .await;
            match received {
                Ok(through) => {
                    download = through;
                    report.downloaded += count;
                }
                Err(Error::Node(harmion_node::Error::CursorMismatch { current }))
                    if current > download =>
                {
                    check_remote_cursor(&mut session, deadline, epoch, current, remote_high)
                        .await?;
                    download = current;
                }
                Err(error) => return Err(error),
            }
        }
    }
    let mut after = None;
    let original_deadline = std::time::Instant::now() + ORIGINAL_ROUND_BUDGET;
    let mut fetched = 0usize;
    loop {
        // Bound the round by time, and the downloads by a per-round count. The
        // count must charge *new* downloads, not enumerated items: the scan
        // restarts from the peer's first page every round, so a count on the
        // enumeration would permanently stop at the same prefix (RV-1).
        if std::time::Instant::now() >= original_deadline
            || fetched >= MAX_ORIGINAL_FETCHES_PER_ROUND
        {
            // Partial progress is durable; the next round resumes from here.
            break;
        }
        let PeerReply::OriginalList(items) =
            session_exchange_retrying(&mut session, deadline, &PeerCommand::OriginalList { after })
                .await?
        else {
            return Err(Error::InvalidResponse);
        };
        let last = items.len() < MAX_PAGE_ENTRIES;
        for (hash, size) in items {
            if after.is_some_and(|prev| prev >= hash)
                || size as usize > harmion_node::attachments::MAX_ORIGINAL_BYTES
            {
                return Err(Error::InvalidResponse);
            }
            after = Some(hash);
            if !store
                .run(move |s| s.transaction(|tx| tx.has_original(&hash)))
                .await?
            {
                fetch_original_with_session(
                    store,
                    &mut session,
                    &peer,
                    node,
                    hash,
                    size as usize,
                    deadline,
                )
                .await?;
                fetched += 1;
                if fetched >= MAX_ORIGINAL_FETCHES_PER_ROUND {
                    break;
                }
            }
        }
        if last || fetched >= MAX_ORIGINAL_FETCHES_PER_ROUND {
            break;
        }
    }
    let mut after = None;
    loop {
        // The upload scan is driven by the local list and the peer's own state,
        // so a time bound is enough; a count on enumerated offers would starve
        // the tail the same way (RV-1).
        if std::time::Instant::now() >= original_deadline {
            break;
        }
        let offered = store
            .run(move |s| {
                s.transaction(|tx| {
                    membership::active_peer(tx, node)?;
                    tx.original_list(after)
                })
            })
            .await?;
        if offered.is_empty() {
            break;
        }
        let PeerReply::OriginalNeeded(needed) = session_exchange_retrying(
            &mut session,
            deadline,
            &PeerCommand::OriginalOffer(offered.iter().map(|(hash, _)| *hash).collect()),
        )
        .await?
        else {
            return Err(Error::InvalidResponse);
        };
        for (hash, size, next) in harmion_node::attachments::requested_originals(&offered, needed)?
        {
            for part in next..(size as usize).div_ceil(ORIGINAL_CHUNK_BYTES).max(1) as u32 {
                let expected = peer.clone();
                let bytes = store
                    .run(move |s| {
                        s.transaction(|tx| {
                            if membership::active_peer(tx, node)? != expected {
                                return Err(harmion_node::Error::Unauthenticated);
                            }
                            tx.original_chunk(&hash, part)?
                                .ok_or(harmion_node::Error::NotFound)
                        })
                    })
                    .await?;
                if session_exchange_retrying(
                    &mut session,
                    deadline,
                    &PeerCommand::OriginalPut {
                        hash,
                        size,
                        part,
                        bytes,
                    },
                )
                .await?
                    != PeerReply::OriginalAccepted
                {
                    return Err(Error::InvalidResponse);
                }
            }
        }
        after = offered.last().map(|(hash, _)| *hash);
        if offered.len() < MAX_PAGE_ENTRIES {
            break;
        }
    }
    let observation = sync_status::Observation {
        local_epoch: local.epoch,
        acknowledged_through: upload,
        remote_epoch: epoch,
        remote_high,
        received_through: download,
        succeeded_at: SystemHost.now_micros(),
    };
    store
        .run(move |s| {
            let _round = round;
            s.transaction(|tx| {
                if membership::active_peer(tx, node)? != peer {
                    return Err(harmion_node::Error::IdentityMismatch);
                }
                sync_status::record_success(tx, node, &observation)
            })
        })
        .await?;
    tracing::debug!(
        uploaded = report.uploaded,
        downloaded = report.downloaded,
        local_high = report.local_high,
        remote_high = report.remote_high,
        "sync completed"
    );
    Ok(report)
}

#[cfg(test)]
mod cancellation_tests;

/// Pull an original described by replicated metadata from an approved peer.
/// Partial data is private until the final hash matches. A missing first chunk lets the caller try another peer.
pub async fn fetch_original<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    transport: &(impl PeerTransport + ?Sized),
    node: NodeId,
    hash: [u8; 32],
    size: usize,
) -> Result<bool, Error> {
    let (local, peer) = store
        .run(move |s| s.transaction(|tx| Ok((tx.identity(), membership::active_peer(tx, node)?))))
        .await?;
    let mut session = transport.session(local, peer.clone())?;
    fetch_original_with_session(
        store,
        &mut session,
        &peer,
        node,
        hash,
        size,
        DEFAULT_SYNC_DEADLINE,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_original_with_session<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    session: &mut (impl PeerSession + ?Sized),
    peer: &Peer,
    node: NodeId,
    hash: [u8; 32],
    size: usize,
    deadline: Duration,
) -> Result<bool, Error> {
    use harmion_node::attachments;
    if size > attachments::MAX_ORIGINAL_BYTES {
        return Err(Error::InvalidResponse);
    }
    let stream = harmion_node::storage::OriginalStream {
        peer: node,
        pulling: true,
    };
    let next = store
        .run(move |s| s.transaction(|tx| tx.original_next_part(stream, &hash)))
        .await?;
    let count = size.div_ceil(ORIGINAL_CHUNK_BYTES).max(1) as u32;
    for part in (if next < count { next } else { 0 })..count {
        let reply = session_exchange_retrying(
            session,
            deadline,
            &PeerCommand::OriginalChunk { hash, part },
        )
        .await?;
        let chunk = match reply {
            PeerReply::OriginalMissing if part == 0 => return Ok(false),
            PeerReply::OriginalChunk(chunk) => chunk,
            _ => return Err(Error::InvalidResponse),
        };
        let expected = peer.clone();
        let accepted = store
            .run(move |s| {
                s.transaction(|tx| {
                    if membership::active_peer(tx, node)? != expected {
                        return Err(harmion_node::Error::Unauthenticated);
                    }
                    attachments::receive_chunk(tx, stream, hash, size as u32, part, &chunk)
                })
            })
            .await?;
        if !accepted {
            return Err(Error::InvalidResponse);
        }
    }
    Ok(true)
}
