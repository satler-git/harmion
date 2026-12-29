//! Persistent subscription cache.
//!
//! The node stays authoritative. This module only keeps the last snapshot the
//! SDK published as complete, together with the cursor that produced it. The
//! initial fetch is staged inside [`Subscription`] and never written here, so a
//! process death during a refetch cannot replace the previous complete set.
//!
//! Entries are separated by authorization principal and by the canonical
//! encoded subscription condition. The principal is also stored inside the
//! envelope and checked again on read; a file copied or passed to another
//! principal is treated as unavailable rather than disclosed.

use crate::{
    Client, Error, Subscription, SubscriptionCheckpoint, SubscriptionNotification, protocol,
};
use protocol::{
    domain::ContentId,
    query::{Condition, MAX_QUERY_PAGE_ITEMS, QueryRequest, encode_request},
    subscription::{ResumeCursor, SubscriptionId},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Serializes writers across the whole process and guards the active generation
/// per cache file. A handle opened for the same principal and condition must not
/// be able to commit an older complete snapshot over a newer one.
static CACHE_WRITES: Mutex<()> = Mutex::new(());
static ACTIVE_SCOPES: LazyLock<Mutex<BTreeMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
static NEXT_STAGING: AtomicU64 = AtomicU64::new(1);

/// Same bound the Android app used for its snapshot cache. A larger snapshot
/// is not persisted; the previous complete snapshot remains in place.
pub const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;

const VERSION: u64 = 1;
const DIRECTORY: &str = "subscription-cache";
const MAX_IDENTIFIER_BYTES: usize = 4096;
/// The server returns at most one query page (32 items) per `changes` batch.
/// Four consecutive full batches cover the largest page a single sync round
/// delivers; bound the drain so a continuous writer cannot starve the caller.
const MAX_COALESCED_CHANGE_BATCHES: usize = 4;

/// Non-secret authorization principal the cache belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachePrincipal {
    pub cluster_id: String,
    pub node_id: String,
    pub client_id: String,
}

impl CachePrincipal {
    pub fn new(
        cluster_id: impl Into<String>,
        node_id: impl Into<String>,
        client_id: impl Into<String>,
    ) -> Result<Self, Error> {
        fn checked(value: String) -> Result<String, Error> {
            if value.is_empty()
                || value.len() > MAX_IDENTIFIER_BYTES
                || value.chars().any(char::is_control)
            {
                return Err(Error::InvalidRequest);
            }
            Ok(value)
        }
        Ok(Self {
            cluster_id: checked(cluster_id.into())?,
            node_id: checked(node_id.into())?,
            client_id: checked(client_id.into())?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscriptionCacheState {
    /// No complete snapshot was ever stored for this principal and condition.
    Unavailable,
    /// A complete snapshot was stored and it contains no visible items.
    Empty,
    /// A complete snapshot with at least one visible item is stored.
    Ready,
}

pub struct SubscriptionCacheSnapshot {
    pub state: SubscriptionCacheState,
    pub saved_at_micros: Option<u64>,
    pub contents: BTreeMap<ContentId, Value>,
}

pub enum CacheNotification {
    SnapshotChunk,
    SnapshotEnd {
        contents: BTreeMap<ContentId, Value>,
        saved_at_micros: u64,
        stored: bool,
    },
    Changes {
        upserted: Vec<ContentId>,
        removed: Vec<ContentId>,
        contents: BTreeMap<ContentId, Value>,
        saved_at_micros: u64,
        stored: bool,
    },
    Idle,
    ResetRequired,
}

#[derive(Clone)]
struct SavedSnapshot {
    saved_at_micros: u64,
    checkpoint: SubscriptionCheckpoint,
}

pub struct SubscriptionCache {
    directory: PathBuf,
    path: PathBuf,
    principal: CachePrincipal,
    condition: Condition,
    condition_key: [u8; 32],
    saved: Option<SavedSnapshot>,
    subscription: Option<Subscription>,
    /// A `reset_required` notification whose replacement subscription could not
    /// be created. The next call retries the subscription instead of treating
    /// the empty slot as a usage error.
    resubscribe: bool,
    /// A resumed checkpoint becomes a live snapshot once the node answers,
    /// even when the answer is `idle` (there are no changes to deliver).
    needs_publish: bool,
    /// The newest subscribed handle for this path may commit; older handles
    /// cannot replace it with a stale complete snapshot.
    generation: u64,
    #[cfg(test)]
    commit_calls: usize,
}

impl SubscriptionCache {
    /// Loads the stored snapshot for exactly one principal and condition.
    /// Missing, unreadable, malformed, or foreign entries are unavailable.
    pub fn open(
        directory: impl AsRef<Path>,
        principal: CachePrincipal,
        condition: Condition,
    ) -> Result<Self, Error> {
        let condition_key = condition_key(&condition)?;
        let directory = directory.as_ref().join(DIRECTORY);
        let path = directory.join(file_name(&principal, &condition_key));
        let saved = read_snapshot(&path, &principal, &condition_key)
            .ok()
            .flatten();
        Ok(Self {
            directory,
            path,
            principal,
            condition,
            condition_key,
            saved,
            subscription: None,
            resubscribe: false,
            needs_publish: false,
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            #[cfg(test)]
            commit_calls: 0,
        })
    }

    pub fn principal(&self) -> &CachePrincipal {
        &self.principal
    }

    pub fn snapshot(&self) -> SubscriptionCacheSnapshot {
        match &self.saved {
            None => SubscriptionCacheSnapshot {
                state: SubscriptionCacheState::Unavailable,
                saved_at_micros: None,
                contents: BTreeMap::new(),
            },
            Some(saved) => SubscriptionCacheSnapshot {
                state: if saved.checkpoint.contents.is_empty() {
                    SubscriptionCacheState::Empty
                } else {
                    SubscriptionCacheState::Ready
                },
                saved_at_micros: Some(saved.saved_at_micros),
                contents: saved.checkpoint.contents.clone(),
            },
        }
    }

    /// Resumes the stored checkpoint when it belongs to this scope. Otherwise
    /// it starts a fresh staged snapshot. The stored snapshot is not cleared.
    pub async fn subscribe(&mut self, client: &Client) -> Result<bool, Error> {
        self.close(Some(client)).await;
        if let Some(saved) = &self.saved
            && let Ok(subscription) = Subscription::from_checkpoint(saved.checkpoint.clone())
        {
            self.subscription = Some(subscription);
            self.needs_publish = true;
            self.activate();
            return Ok(true);
        }
        let subscription = client.subscribe(self.condition.clone()).await?;
        self.subscription = Some(subscription);
        self.needs_publish = false;
        self.activate();
        Ok(false)
    }

    /// Applies one notification. Complete snapshots are persisted before they
    /// are returned to the caller. A reset starts a fresh subscription and
    /// leaves the previous stored snapshot untouched until its snapshot_end.
    /// When that replacement subscription cannot be created, the cache stays
    /// waiting for re-subscription and the next call retries it.
    pub async fn next(&mut self, client: &Client) -> Result<CacheNotification, Error> {
        let Some(mut subscription) = self.subscription.take() else {
            if !self.resubscribe {
                return Err(Error::InvalidRequest);
            }
            // Retry the replacement subscription a previous reset could not
            // create. The stored complete snapshot is still untouched.
            return match client.subscribe(self.condition.clone()).await {
                Ok(subscription) => {
                    self.resubscribe = false;
                    self.subscription = Some(subscription);
                    self.needs_publish = false;
                    Ok(CacheNotification::ResetRequired)
                }
                Err(error) => Err(error),
            };
        };
        let result = if self.needs_publish {
            client.subscription_next_immediate(&mut subscription).await
        } else {
            client.subscription_next(&mut subscription).await
        };
        let resuming = self.needs_publish;
        match result {
            Ok(SubscriptionNotification::ResetRequired) => {
                self.needs_publish = false;
                match client.subscribe(self.condition.clone()).await {
                    Ok(subscription) => {
                        self.resubscribe = false;
                        self.subscription = Some(subscription);
                        Ok(CacheNotification::ResetRequired)
                    }
                    Err(error) => {
                        // The reset already ended the old subscription. Keep the
                        // stored snapshot and retry on the next call rather than
                        // requiring an explicit subscribe() to recover.
                        self.resubscribe = true;
                        Err(error)
                    }
                }
            }
            Ok(SubscriptionNotification::SnapshotChunk) => {
                self.needs_publish = false;
                self.subscription = Some(subscription);
                Ok(CacheNotification::SnapshotChunk)
            }
            Ok(SubscriptionNotification::SnapshotEnd) => {
                self.needs_publish = false;
                let Some(checkpoint) = subscription.checkpoint() else {
                    self.subscription = Some(subscription);
                    return Err(Error::InvalidResponse);
                };
                let contents = checkpoint.contents.clone();
                let (saved_at_micros, stored) = self.commit(checkpoint);
                self.subscription = Some(subscription);
                Ok(CacheNotification::SnapshotEnd {
                    contents,
                    saved_at_micros,
                    stored,
                })
            }
            Ok(SubscriptionNotification::Changes { .. }) => {
                self.needs_publish = false;
                let mut previous = subscription.take_last_change_previous();
                let mut batches = 1_usize;
                let mut saturated = previous.len() >= MAX_QUERY_PAGE_ITEMS as usize;
                let mut reset = false;
                let mut drain_error = None;
                while saturated && batches < MAX_COALESCED_CHANGE_BATCHES {
                    match client.subscription_next_drain(&mut subscription).await {
                        Ok(SubscriptionNotification::Changes { .. }) => {
                            let touched = subscription.take_last_change_previous();
                            saturated = touched.len() >= MAX_QUERY_PAGE_ITEMS as usize;
                            for (id, value) in touched {
                                previous.entry(id).or_insert(value);
                            }
                            batches += 1;
                        }
                        Ok(SubscriptionNotification::Idle) => {
                            saturated = false;
                        }
                        Ok(SubscriptionNotification::ResetRequired) => {
                            reset = true;
                            break;
                        }
                        Ok(_) => {
                            drain_error = Some(Error::InvalidResponse);
                            break;
                        }
                        Err(error) => {
                            drain_error = Some(error);
                            break;
                        }
                    }
                }
                if reset {
                    return match client.subscribe(self.condition.clone()).await {
                        Ok(subscription) => {
                            self.resubscribe = false;
                            self.subscription = Some(subscription);
                            Ok(CacheNotification::ResetRequired)
                        }
                        Err(error) => {
                            self.resubscribe = true;
                            Err(error)
                        }
                    };
                }
                let mut upserted = Vec::new();
                let mut removed = Vec::new();
                let mut contents = BTreeMap::new();
                if let Some(current) = subscription.contents() {
                    for (id, old) in previous {
                        let new = current.get(&id);
                        if new == old.as_ref() {
                            continue;
                        }
                        if let Some(value) = new {
                            upserted.push(id);
                            contents.insert(id, value.clone());
                        } else {
                            removed.push(id);
                        }
                    }
                } else {
                    drain_error.get_or_insert(Error::InvalidResponse);
                }
                if upserted.is_empty() && removed.is_empty() {
                    if let Some(error) = drain_error {
                        // The resumption has not been published yet. Keep the
                        // restored checkpoint immediate so the retry still
                        // confirms it with SnapshotEnd (or a visible Changes)
                        // instead of silently degrading to a long poll.
                        self.needs_publish = resuming;
                        self.subscription = Some(subscription);
                        return Err(error);
                    }
                    let advanced = self.advanced_checkpoint(&subscription);
                    if resuming {
                        let saved = self.saved.as_ref().ok_or(Error::InvalidResponse)?;
                        let contents = saved.checkpoint.contents.clone();
                        let mut saved_at_micros = saved.saved_at_micros;
                        if let Some(checkpoint) = advanced {
                            saved_at_micros = self.commit(checkpoint).0;
                        }
                        self.subscription = Some(subscription);
                        return Ok(CacheNotification::SnapshotEnd {
                            contents,
                            saved_at_micros,
                            stored: true,
                        });
                    }
                    // The visible set did not change, but an advanced cursor or
                    // sequence must still survive a restart so the next process
                    // does not replay already-applied changes.
                    if let Some(checkpoint) = advanced {
                        self.commit(checkpoint);
                    }
                    self.subscription = Some(subscription);
                    return Ok(CacheNotification::Idle);
                }
                let Some(checkpoint) = subscription.checkpoint() else {
                    self.subscription = Some(subscription);
                    return Err(Error::InvalidResponse);
                };
                let (saved_at_micros, stored) = self.commit(checkpoint);
                self.subscription = Some(subscription);
                Ok(CacheNotification::Changes {
                    upserted,
                    removed,
                    contents,
                    saved_at_micros,
                    stored,
                })
            }
            Ok(SubscriptionNotification::Idle) => {
                if self.needs_publish {
                    // The node confirmed the resumed cursor but has nothing to
                    // deliver. Publish the stored complete snapshot as live so
                    // the app can leave its offline state.
                    self.needs_publish = false;
                    let saved = self.saved.as_ref().ok_or(Error::InvalidResponse)?;
                    let contents = saved.checkpoint.contents.clone();
                    let mut saved_at_micros = saved.saved_at_micros;
                    if let Some(checkpoint) = self.advanced_checkpoint(&subscription) {
                        saved_at_micros = self.commit(checkpoint).0;
                    }
                    self.subscription = Some(subscription);
                    return Ok(CacheNotification::SnapshotEnd {
                        contents,
                        saved_at_micros,
                        stored: true,
                    });
                }
                self.subscription = Some(subscription);
                Ok(CacheNotification::Idle)
            }
            Err(error) => {
                // Keep the subscription so close() can unsubscribe it. The last
                // complete persisted snapshot is unchanged and is used again on
                // the next connection.
                self.subscription = Some(subscription);
                Err(error)
            }
        }
    }

    pub async fn close(&mut self, client: Option<&Client>) {
        if let (Some(client), Some(mut subscription)) = (client, self.subscription.take()) {
            let _ = client.unsubscribe(&mut subscription).await;
        }
        self.subscription = None;
        self.resubscribe = false;
        self.needs_publish = false;
        let _guard = CACHE_WRITES.lock().expect("cache write lock");
        let mut active = ACTIVE_SCOPES.lock().expect("active cache scopes");
        if active.get(&self.path).copied() == Some(self.generation) {
            active.remove(&self.path);
        }
    }

    /// A subscribed handle becomes the only writer for its cache file. Older
    /// handles for the same principal and condition are superseded.
    fn activate(&self) {
        let _guard = CACHE_WRITES.lock().expect("cache write lock");
        ACTIVE_SCOPES
            .lock()
            .expect("active cache scopes")
            .insert(self.path.clone(), self.generation);
    }

    /// The checkpoint to persist when the subscription moved past the stored
    /// cursor or sequence, even if the visible contents did not change.
    fn advanced_checkpoint(&self, subscription: &Subscription) -> Option<SubscriptionCheckpoint> {
        let checkpoint = subscription.checkpoint()?;
        match &self.saved {
            Some(saved)
                if checkpoint.cursor == saved.checkpoint.cursor
                    && checkpoint.sequence == saved.checkpoint.sequence =>
            {
                None
            }
            _ => Some(checkpoint),
        }
    }

    fn commit(&mut self, checkpoint: SubscriptionCheckpoint) -> (u64, bool) {
        let saved_at_micros = now_micros();
        let candidate = SavedSnapshot {
            saved_at_micros,
            checkpoint,
        };
        // Holding this across the write keeps activation and replacement in a
        // total order: once a newer handle is active, an older handle cannot
        // write, and a newer handle cannot activate in the middle of a write.
        let _guard = CACHE_WRITES.lock().expect("cache write lock");
        let active = ACTIVE_SCOPES
            .lock()
            .expect("active cache scopes")
            .get(&self.path)
            .copied()
            == Some(self.generation);
        if !active {
            return (
                self.saved
                    .as_ref()
                    .map(|saved| saved.saved_at_micros)
                    .unwrap_or(0),
                false,
            );
        }
        #[cfg(test)]
        {
            self.commit_calls += 1;
        }
        match write_snapshot(
            &self.directory,
            &self.path,
            &self.principal,
            self.condition_key,
            &candidate,
        ) {
            Ok(()) => {
                self.saved = Some(candidate);
                (saved_at_micros, true)
            }
            Err(_) => (
                self.saved
                    .as_ref()
                    .map(|saved| saved.saved_at_micros)
                    .unwrap_or(0),
                false,
            ),
        }
    }

    #[cfg(test)]
    fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    fn activate_for_test(&self) {
        self.activate();
    }
}

fn condition_key(condition: &Condition) -> Result<[u8; 32], Error> {
    let request = QueryRequest::Start {
        condition: condition.clone(),
        limit: MAX_QUERY_PAGE_ITEMS,
    };
    let bytes = encode_request(&request).map_err(|_| Error::InvalidRequest)?;
    Ok(Sha256::digest(bytes).into())
}

fn file_name(principal: &CachePrincipal, condition_key: &[u8; 32]) -> String {
    let mut hash = Sha256::new();
    for part in [
        principal.cluster_id.as_bytes(),
        principal.node_id.as_bytes(),
        principal.client_id.as_bytes(),
        condition_key.as_slice(),
    ] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    format!("{}.json", protocol::hex(&hash.finalize()))
}

fn read_snapshot(
    path: &Path,
    principal: &CachePrincipal,
    condition_key: &[u8; 32],
) -> Result<Option<SavedSnapshot>, Error> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take((MAX_CACHE_BYTES as u64) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CACHE_BYTES {
        return Err(Error::InvalidResponse);
    }
    decode_snapshot(&bytes, principal, condition_key).map(Some)
}

fn decode_snapshot(
    bytes: &[u8],
    principal: &CachePrincipal,
    condition_key: &[u8; 32],
) -> Result<SavedSnapshot, Error> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Error::InvalidResponse)?;
    let root = root.as_object().ok_or(Error::InvalidResponse)?;
    if root.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err(Error::InvalidResponse);
    }
    let stored = root
        .get("principal")
        .and_then(Value::as_object)
        .ok_or(Error::InvalidResponse)?;
    let matches =
        |name: &str, expected: &str| stored.get(name).and_then(Value::as_str) == Some(expected);
    if !matches("cluster_id", &principal.cluster_id)
        || !matches("node_id", &principal.node_id)
        || !matches("client_id", &principal.client_id)
    {
        return Err(Error::InvalidResponse);
    }
    let stored_condition = root
        .get("condition")
        .and_then(Value::as_str)
        .ok_or(Error::InvalidResponse)?;
    if stored_condition != protocol::hex(condition_key) {
        return Err(Error::InvalidResponse);
    }
    let id = SubscriptionId(hex_field(root, "subscription")?);
    let cursor = ResumeCursor(hex_field(root, "cursor")?);
    let sequence = root
        .get("sequence")
        .and_then(Value::as_u64)
        .ok_or(Error::InvalidResponse)?;
    let saved_at_micros = root
        .get("saved_at_micros")
        .and_then(Value::as_u64)
        .ok_or(Error::InvalidResponse)?;
    let items = root
        .get("items")
        .and_then(Value::as_object)
        .ok_or(Error::InvalidResponse)?;
    let mut contents = BTreeMap::new();
    for (id, item) in items {
        let content = ContentId(protocol::unhex(id).map_err(|_| Error::InvalidResponse)?);
        if content_id(item)? != content || contents.insert(content, item.clone()).is_some() {
            return Err(Error::InvalidResponse);
        }
    }
    Ok(SavedSnapshot {
        saved_at_micros,
        checkpoint: SubscriptionCheckpoint {
            id,
            cursor,
            sequence,
            contents,
        },
    })
}

fn write_snapshot(
    directory: &Path,
    path: &Path,
    principal: &CachePrincipal,
    condition_key: [u8; 32],
    saved: &SavedSnapshot,
) -> Result<(), Error> {
    let bytes = encode_snapshot(principal, &condition_key, saved)?;
    if bytes.len() > MAX_CACHE_BYTES {
        return Err(Error::InvalidRequest);
    }
    create_cache_directory(directory)?;
    let staging = staging_path(path);
    let result = write_staging(&staging, path, directory, &bytes);
    if result.is_err() {
        // A unique staging name means this cannot delete another writer's file.
        let _ = fs::remove_file(&staging);
    }
    result
}

fn write_staging(staging: &Path, path: &Path, directory: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(staging)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(staging, path)?;
    // The rename is the commit point. A directory fsync failure is a durability
    // warning, not a reason to keep stale contents in memory while the new file
    // is already visible on disk.
    if let Ok(directory) = File::open(directory) {
        let _ = directory.sync_all();
    }
    Ok(())
}

fn create_cache_directory(directory: &Path) -> Result<(), Error> {
    if directory.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(directory)?;
    }
    #[cfg(not(unix))]
    fs::create_dir_all(directory)?;
    Ok(())
}

fn staging_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("cache");
    let nonce = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}.{}.new", std::process::id(), nonce))
}

fn encode_snapshot(
    principal: &CachePrincipal,
    condition_key: &[u8; 32],
    saved: &SavedSnapshot,
) -> Result<Vec<u8>, Error> {
    let mut items = Map::new();
    for (id, view) in &saved.checkpoint.contents {
        items.insert(protocol::hex(&id.0), view.clone());
    }
    let root = json!({
        "version": VERSION,
        "principal": {
            "cluster_id": principal.cluster_id,
            "node_id": principal.node_id,
            "client_id": principal.client_id,
        },
        "condition": protocol::hex(condition_key),
        "subscription": protocol::hex(&saved.checkpoint.id.0),
        "cursor": protocol::hex(&saved.checkpoint.cursor.0),
        "sequence": saved.checkpoint.sequence,
        "saved_at_micros": saved.saved_at_micros,
        "items": items,
    });
    serde_json::to_vec(&root).map_err(|_| Error::InvalidRequest)
}

fn hex_field(root: &Map<String, Value>, name: &str) -> Result<[u8; 32], Error> {
    protocol::unhex(
        root.get(name)
            .and_then(Value::as_str)
            .ok_or(Error::InvalidResponse)?,
    )
    .map_err(|_| Error::InvalidResponse)
}

fn content_id(item: &Value) -> Result<ContentId, Error> {
    Ok(ContentId(hex_field(
        item.get("content")
            .and_then(Value::as_object)
            .ok_or(Error::InvalidResponse)?,
        "id",
    )?))
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::query::Condition;
    use serde_json::json;
    use std::path::PathBuf;

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "harmion-subscription-cache-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn principal(client: &str) -> CachePrincipal {
        CachePrincipal::new("cluster", "node", client).unwrap()
    }

    fn condition() -> Condition {
        Condition::Kind("capture".to_owned())
    }

    /// A client whose transport never connects, so `subscribe` always fails.
    fn failing_client() -> Client {
        Client {
            transport: crate::Transport::Unix(std::path::PathBuf::from(
                "/nonexistent-harmion-subscription-test.sock",
            )),
            credential: [0; 32],
            token_format: protocol::TokenFormat::V1,
        }
    }

    fn view(body: &str) -> Value {
        json!({"content": {"id": protocol::hex(&[7; 32]), "body": body}})
    }

    fn checkpoint(contents: BTreeMap<ContentId, Value>) -> SubscriptionCheckpoint {
        SubscriptionCheckpoint {
            id: SubscriptionId([1; 32]),
            cursor: ResumeCursor([2; 32]),
            sequence: 3,
            contents,
        }
    }

    #[test]
    fn missing_and_foreign_entries_are_unavailable() {
        let directory = temp_dir();
        let first = SubscriptionCache::open(&directory, principal("app-a"), condition()).unwrap();
        assert_eq!(first.snapshot().state, SubscriptionCacheState::Unavailable);

        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        let path = first.path().to_path_buf();
        write_snapshot(
            &first.directory,
            &path,
            &principal("app-a"),
            [3; 32],
            &saved,
        )
        .unwrap();
        assert_eq!(first.snapshot().state, SubscriptionCacheState::Unavailable);

        // The same path addressed through another principal is never disclosed.
        let other = SubscriptionCache::open(&directory, principal("app-b"), condition()).unwrap();
        assert_eq!(other.snapshot().state, SubscriptionCacheState::Unavailable);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn empty_snapshot_is_distinct_from_missing() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint(BTreeMap::new()),
        };
        write_snapshot(
            &cache.directory,
            &cache.path,
            &cache.principal,
            cache.condition_key,
            &saved,
        )
        .unwrap();
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.state, SubscriptionCacheState::Empty);
        assert_eq!(snapshot.saved_at_micros, Some(10));
        assert!(snapshot.contents.is_empty());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn corrupt_or_oversized_files_are_ignored() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        fs::create_dir_all(&cache.directory).unwrap();
        fs::write(&cache.path, b"not json").unwrap();
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        assert_eq!(
            reopened.snapshot().state,
            SubscriptionCacheState::Unavailable
        );

        fs::write(&cache.path, vec![b'0'; MAX_CACHE_BYTES + 1]).unwrap();
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        assert_eq!(
            reopened.snapshot().state,
            SubscriptionCacheState::Unavailable
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn envelope_rejects_another_principal_and_content_id_mismatch() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        let bytes = encode_snapshot(&cache.principal, &cache.condition_key, &saved).unwrap();
        assert!(decode_snapshot(&bytes, &principal("other"), &cache.condition_key).is_err());

        let mut root: Value = serde_json::from_slice(&bytes).unwrap();
        root["items"] = json!({
            protocol::hex(&[8; 32]): view("one"),
        });
        let bytes = serde_json::to_vec(&root).unwrap();
        assert!(decode_snapshot(&bytes, &cache.principal, &cache.condition_key).is_err());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn condition_key_is_canonical() {
        let first = condition_key(&condition()).unwrap();
        let second = condition_key(&condition()).unwrap();
        assert_eq!(first, second);
        assert_ne!(
            first,
            condition_key(&Condition::Kind("wiki".to_owned())).unwrap()
        );
    }

    #[test]
    fn round_trip_preserves_cursor_sequence_and_values() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 42,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 9,
                contents: [(ContentId([7; 32]), view("one"))].into(),
            },
        };
        write_snapshot(
            &cache.directory,
            &cache.path,
            &cache.principal,
            cache.condition_key,
            &saved,
        )
        .unwrap();
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let restored = reopened.saved.unwrap();
        assert_eq!(restored.saved_at_micros, 42);
        assert_eq!(restored.checkpoint.id, SubscriptionId([1; 32]));
        assert_eq!(restored.checkpoint.cursor, ResumeCursor([2; 32]));
        assert_eq!(restored.checkpoint.sequence, 9);
        assert_eq!(
            restored.checkpoint.contents[&ContentId([7; 32])],
            view("one")
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn failed_replace_keeps_the_previous_complete_snapshot() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        write_snapshot(
            &cache.directory,
            &cache.path,
            &cache.principal,
            cache.condition_key,
            &saved,
        )
        .unwrap();

        let oversized = SavedSnapshot {
            saved_at_micros: 11,
            checkpoint: checkpoint([(
                ContentId([7; 32]),
                json!({"content": {"id": protocol::hex(&[7; 32]), "body": "x".repeat(MAX_CACHE_BYTES)}}),
            )]
            .into()),
        };
        assert!(
            write_snapshot(
                &cache.directory,
                &cache.path,
                &cache.principal,
                cache.condition_key,
                &oversized,
            )
            .is_err()
        );
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let restored = reopened.saved.unwrap();
        assert_eq!(restored.saved_at_micros, 10);
        assert_eq!(
            restored.checkpoint.contents[&ContentId([7; 32])],
            view("one")
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn an_uncommitted_staging_file_never_replaces_the_main_snapshot() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        write_snapshot(
            &cache.directory,
            &cache.path,
            &cache.principal,
            cache.condition_key,
            &saved,
        )
        .unwrap();
        fs::write(staging_path(&cache.path), b"partial").unwrap();
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let restored = reopened.saved.unwrap();
        assert_eq!(restored.saved_at_micros, 10);
        assert_eq!(
            restored.checkpoint.contents[&ContentId([7; 32])],
            view("one")
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn staging_names_are_unique_per_write() {
        let path = Path::new("/tmp/cache.json");
        assert_ne!(staging_path(path), staging_path(path));
    }

    #[test]
    fn a_superseded_handle_cannot_replace_a_newer_snapshot() {
        let directory = temp_dir();
        let mut first = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        first.activate_for_test();
        assert!(
            first
                .commit(checkpoint([(ContentId([7; 32]), view("one"))].into()))
                .1
        );

        let mut second =
            SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        second.activate_for_test();
        assert!(
            second
                .commit(checkpoint([(ContentId([7; 32]), view("two"))].into()))
                .1
        );

        // The older handle completes late with a stale but complete set. It
        // must not replace the newer handle's file.
        assert!(
            !first
                .commit(checkpoint([(ContentId([7; 32]), view("stale"))].into()))
                .1
        );
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let restored = reopened.saved.unwrap();
        assert_eq!(
            restored.checkpoint.contents[&ContentId([7; 32])],
            view("two")
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn principals_and_conditions_do_not_share_files() {
        let directory = temp_dir();
        let first = SubscriptionCache::open(&directory, principal("a"), condition()).unwrap();
        let second = SubscriptionCache::open(&directory, principal("b"), condition()).unwrap();
        let third = SubscriptionCache::open(
            &directory,
            principal("a"),
            Condition::Kind("wiki".to_owned()),
        )
        .unwrap();
        assert_ne!(first.path, second.path);
        assert_ne!(first.path, third.path);
        let _ = fs::remove_dir_all(directory);
    }

    /// A reset whose replacement subscription cannot be created must stay
    /// recoverable: the next call retries the subscription instead of failing
    /// as a usage error, and the last complete snapshot is kept.
    #[tokio::test]
    async fn failed_resubscribe_is_retried_instead_of_becoming_a_usage_error() {
        let directory = temp_dir();
        let cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        write_snapshot(
            &cache.directory,
            &cache.path,
            &cache.principal,
            cache.condition_key,
            &saved,
        )
        .unwrap();
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        // An already reset subscription makes `subscription_next` report
        // `ResetRequired` without a round trip; the replacement `subscribe`
        // then fails against the dead endpoint.
        cache.subscription = Some(Subscription::reset_for_test());
        let client = failing_client();
        assert!(cache.next(&client).await.is_err());
        assert!(cache.resubscribe);
        assert!(cache.subscription.is_none());

        // Without the retry state this second call would return
        // `Error::InvalidRequest`, which reads as a usage error and is
        // unrecoverable without an explicit `subscribe()`.
        let error = match cache.next(&client).await {
            Err(error) => error,
            Ok(_) => panic!("the retry must report the subscribe failure"),
        };
        assert!(!matches!(error, Error::InvalidRequest));

        let snapshot = cache.snapshot();
        assert_eq!(snapshot.state, SubscriptionCacheState::Ready);
        assert_eq!(snapshot.contents[&ContentId([7; 32])], view("one"));
        let _ = fs::remove_dir_all(directory);
    }

    async fn read_http_request(stream: &mut tokio::net::UnixStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = stream.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            let Some(headers_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
            else {
                continue;
            };
            let headers_end = headers_end + 4;
            let headers = String::from_utf8_lossy(&buffer[..headers_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if buffer.len() >= headers_end + content_length {
                break;
            }
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    async fn fake_app_server(
        path: PathBuf,
    ) -> (
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let request = read_http_request(&mut stream).await;
                let index = {
                    let mut recorded = recorded.lock().unwrap();
                    recorded.push(request);
                    recorded.len() - 1
                };
                if index > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                let body = r#"{"type":"idle"}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                use tokio::io::AsyncWriteExt;
                if stream.write_all(response.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        (requests, task)
    }

    async fn scripted_app_server(
        path: PathBuf,
        responses: Vec<String>,
    ) -> (
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let request = read_http_request(&mut stream).await;
                let index = {
                    let mut recorded = recorded.lock().unwrap();
                    recorded.push(request);
                    recorded.len() - 1
                };
                let body = responses
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| r#"{"type":"idle"}"#.to_owned());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                use tokio::io::AsyncWriteExt;
                if stream.write_all(response.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        (requests, task)
    }

    fn value_for(id: ContentId, body: &str) -> Value {
        json!({"content": {"id": protocol::hex(&id.0), "body": body}})
    }

    fn changes_response(
        sequence: u64,
        cursor: [u8; 32],
        upserts: Vec<Value>,
        removes: Vec<ContentId>,
    ) -> String {
        json!({
            "type": "changes",
            "sequence": sequence.to_string(),
            "cursor": protocol::hex(&cursor),
            "upserts": upserts,
            "removes": removes.iter().map(|id| protocol::hex(&id.0)).collect::<Vec<_>>(),
        })
        .to_string()
    }

    fn content_id(number: u64) -> ContentId {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&number.to_le_bytes());
        ContentId(bytes)
    }

    #[tokio::test]
    async fn consecutive_full_change_batches_commit_once_and_keep_the_final_state() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 0,
                contents: BTreeMap::new(),
            },
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let mut responses = Vec::new();
        for batch in 0..4_u64 {
            let upserts = (0..32_u64)
                .map(|offset| {
                    let id = content_id(batch * 32 + offset);
                    value_for(id, &format!("body-{}", batch * 32 + offset))
                })
                .collect();
            responses.push(changes_response(
                batch + 1,
                [10 + batch as u8; 32],
                upserts,
                Vec::new(),
            ));
        }
        let (requests, server) = scripted_app_server(socket.clone(), responses).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        assert!(cache.subscribe(&client).await.unwrap());
        let notification = cache.next(&client).await.unwrap();
        let CacheNotification::Changes {
            upserted,
            removed,
            contents,
            stored,
            ..
        } = notification
        else {
            panic!("expected one coalesced changes notification");
        };
        assert_eq!(upserted.len(), 128);
        assert_eq!(contents.len(), 128);
        assert!(removed.is_empty());
        assert!(stored);
        assert_eq!(cache.commit_calls, 1, "one atomic commit for four batches");
        let snapshot = cache.snapshot();
        assert_eq!(snapshot.state, SubscriptionCacheState::Ready);
        assert_eq!(snapshot.contents.len(), 128);
        for index in 0..128_u64 {
            let id = content_id(index);
            assert_eq!(
                snapshot.contents[&id],
                value_for(id, &format!("body-{index}"))
            );
        }
        let checkpoint = cache.subscription.as_ref().unwrap().checkpoint().unwrap();
        assert_eq!(checkpoint.sequence, 4);
        assert_eq!(checkpoint.cursor, ResumeCursor([13; 32]));
        assert_eq!(checkpoint.contents, snapshot.contents);
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 4);
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn a_single_change_is_committed_and_published_immediately() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let id = content_id(1);
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 0,
                contents: BTreeMap::new(),
            },
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let responses = vec![changes_response(
            1,
            [3; 32],
            vec![value_for(id, "one")],
            Vec::new(),
        )];
        let (requests, server) = scripted_app_server(socket.clone(), responses).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        cache.subscription = Some(Subscription::from_checkpoint(saved.checkpoint).unwrap());
        cache.needs_publish = false;
        cache.activate_for_test();
        let notification = cache.next(&client).await.unwrap();
        let CacheNotification::Changes { upserted, .. } = notification else {
            panic!("a single change must be published immediately");
        };
        assert_eq!(upserted, vec![id]);
        assert_eq!(cache.commit_calls, 1);
        assert_eq!(cache.snapshot().contents[&id], value_for(id, "one"));
        let recorded = requests.lock().unwrap();
        assert_eq!(
            recorded.len(),
            1,
            "no extra drain request for a short batch"
        );
        assert!(
            !recorded[0]
                .to_ascii_lowercase()
                .contains("x-harmion-resume-wait"),
            "a live single batch uses the normal long poll"
        );
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn reset_during_a_coalesced_drain_keeps_the_previous_snapshot_until_the_refetch() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let old_id = content_id(999);
        let new_id = content_id(1000);
        let old_contents = BTreeMap::from([(old_id, value_for(old_id, "old"))]);
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 0,
                contents: old_contents.clone(),
            },
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let upserts = (0..32_u64)
            .map(|index| {
                let id = content_id(index);
                value_for(id, "intermediate")
            })
            .collect();
        let responses = vec![
            changes_response(1, [3; 32], upserts, Vec::new()),
            r#"{"type":"reset_required"}"#.to_owned(),
            json!({
                "type": "snapshot_begin",
                "subscription": protocol::hex(&[5; 32]),
                "cursor": protocol::hex(&[6; 32]),
            })
            .to_string(),
            json!({
                "type": "snapshot_chunk",
                "items": [value_for(new_id, "new")],
                "cursor": protocol::hex(&[7; 32]),
            })
            .to_string(),
            json!({
                "type": "snapshot_end",
                "cursor": protocol::hex(&[8; 32]),
            })
            .to_string(),
        ];
        let (requests, server) = scripted_app_server(socket.clone(), responses).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        assert!(cache.subscribe(&client).await.unwrap());
        assert!(matches!(
            cache.next(&client).await.unwrap(),
            CacheNotification::ResetRequired
        ));
        assert_eq!(cache.commit_calls, 0, "a reset discards the partial drain");
        let snapshot = cache.snapshot();
        assert_eq!(snapshot.contents, old_contents);
        assert_eq!(snapshot.saved_at_micros, Some(10));
        assert!(matches!(
            cache.next(&client).await.unwrap(),
            CacheNotification::SnapshotChunk
        ));
        let CacheNotification::SnapshotEnd {
            contents, stored, ..
        } = cache.next(&client).await.unwrap()
        else {
            panic!("expected the replacement snapshot to complete");
        };
        assert!(stored);
        assert_eq!(
            contents,
            BTreeMap::from([(new_id, value_for(new_id, "new"))])
        );
        assert_eq!(cache.commit_calls, 1);
        assert_eq!(cache.snapshot().contents, contents);
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 5);
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn a_change_that_does_not_alter_contents_persists_the_cursor_without_publication() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let id = content_id(1);
        let contents = BTreeMap::from([(id, value_for(id, "same"))]);
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 0,
                contents: contents.clone(),
            },
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let responses = vec![changes_response(
            1,
            [3; 32],
            vec![value_for(id, "same")],
            Vec::new(),
        )];
        let (requests, server) = scripted_app_server(socket.clone(), responses).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        cache.subscription = Some(Subscription::from_checkpoint(saved.checkpoint).unwrap());
        cache.needs_publish = false;
        cache.activate_for_test();
        assert!(matches!(
            cache.next(&client).await.unwrap(),
            CacheNotification::Idle
        ));
        assert_eq!(cache.commit_calls, 1);
        assert_eq!(cache.snapshot().contents, contents);
        let reopened = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let restored = reopened.saved.unwrap();
        assert_eq!(restored.checkpoint.cursor, ResumeCursor([3; 32]));
        assert_eq!(restored.checkpoint.sequence, 1);
        assert_eq!(restored.checkpoint.contents, contents);
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn a_drain_error_keeps_needs_publish_for_the_same_handle_retry() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let contents: BTreeMap<ContentId, Value> = (0..32_u64)
            .map(|index| {
                let id = content_id(index);
                (id, value_for(id, &format!("body-{index}")))
            })
            .collect();
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: SubscriptionCheckpoint {
                id: SubscriptionId([1; 32]),
                cursor: ResumeCursor([2; 32]),
                sequence: 0,
                contents: contents.clone(),
            },
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let upserts = contents.values().cloned().collect();
        let responses = vec![
            changes_response(1, [3; 32], upserts, Vec::new()),
            r#"{"type":"invalid"}"#.to_owned(),
            r#"{"type":"idle"}"#.to_owned(),
        ];
        let (requests, server) = scripted_app_server(socket.clone(), responses).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        assert!(cache.subscribe(&client).await.unwrap());
        assert!(cache.needs_publish);

        assert!(cache.next(&client).await.is_err());
        assert!(
            cache.needs_publish,
            "the failed drain must keep the resumption pending"
        );

        let retried = cache.next(&client).await.unwrap();
        let CacheNotification::SnapshotEnd {
            contents: returned,
            stored,
            ..
        } = retried
        else {
            panic!("the retry must publish the resumed snapshot");
        };
        assert_eq!(returned, contents);
        assert!(stored);
        assert_eq!(cache.commit_calls, 1);
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 3);
        assert!(
            recorded[2]
                .to_ascii_lowercase()
                .contains("x-harmion-resume-wait: none"),
            "the retry must still confirm the restored checkpoint immediately"
        );
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn restored_checkpoint_confirms_immediately_then_uses_long_poll() {
        let directory = temp_dir();
        let socket = directory.join("app.sock");
        let saved = SavedSnapshot {
            saved_at_micros: 10,
            checkpoint: checkpoint([(ContentId([7; 32]), view("one"))].into()),
        };
        let seed = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        write_snapshot(
            &seed.directory,
            &seed.path,
            &seed.principal,
            seed.condition_key,
            &saved,
        )
        .unwrap();
        let mut cache = SubscriptionCache::open(&directory, principal("app"), condition()).unwrap();
        let (requests, server) = fake_app_server(socket.clone()).await;
        let client = Client {
            transport: crate::Transport::Unix(socket),
            credential: [1; 32],
            token_format: protocol::TokenFormat::V1,
        };
        assert!(cache.subscribe(&client).await.unwrap());
        assert!(cache.needs_publish);

        let started = std::time::Instant::now();
        let first = cache.next(&client).await.unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
        match first {
            CacheNotification::SnapshotEnd { contents, .. } => {
                assert_eq!(contents[&ContentId([7; 32])], view("one"));
            }
            _ => panic!("restored checkpoint must publish SnapshotEnd"),
        }
        assert!(!cache.needs_publish);

        let started = std::time::Instant::now();
        let second = cache.next(&client).await.unwrap();
        let elapsed = started.elapsed();
        assert!(matches!(second, CacheNotification::Idle));
        assert!(
            elapsed >= std::time::Duration::from_millis(200),
            "{elapsed:?}"
        );

        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[0].starts_with("POST /app/v1/resume "));
        assert!(
            recorded[0]
                .to_ascii_lowercase()
                .contains("x-harmion-resume-wait: none")
        );
        assert!(
            !recorded[1]
                .to_ascii_lowercase()
                .contains("x-harmion-resume-wait")
        );
        drop(recorded);
        server.abort();
        let _ = fs::remove_dir_all(directory);
    }
}
