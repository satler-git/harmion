//! Interpreter v2 provider catalog synchronization.
//!
//! `interpreter-list` is fetched on demand and cached in [`CatalogStore`].
//! A dedicated background thread with its own connection long-polls
//! `interpreter-watch`; `changed` / `reset_required` triggers a fresh
//! `interpreter-list` without blocking the LSP main loop. A 501 `unsupported`
//! answer (standalone non-node `wiki-server`) or a missing server leaves the
//! catalog unavailable instead of failing the LSP.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::providers::{ProviderCatalog, ProviderInfo};
use crate::server::{ServerClient, ServerError};

/// How long `interpreter-watch` waits for a change on the server side.
pub const WATCH_WAIT_MS: u64 = 1_000;
const WATCH_RETRY_PAUSE: Duration = Duration::from_millis(250);
const WATCH_IDLE_PAUSE: Duration = Duration::from_millis(25);
const WATCH_TIMEOUT_MARGIN: Duration = Duration::from_millis(2_000);

#[derive(Debug, Clone, Default)]
pub struct CatalogSnapshot {
    pub available: bool,
    pub catalog: ProviderCatalog,
}

/// Thread-safe holder for the latest catalog snapshot.
pub struct CatalogStore {
    snapshot: RwLock<Arc<CatalogSnapshot>>,
    revision: AtomicU64,
}

impl Default for CatalogStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogStore {
    pub fn new() -> Self {
        Self {
            snapshot: RwLock::new(Arc::new(CatalogSnapshot::default())),
            revision: AtomicU64::new(0),
        }
    }

    pub fn snapshot(&self) -> Arc<CatalogSnapshot> {
        match self.snapshot.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    pub fn replace(&self, catalog: ProviderCatalog) {
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = Arc::new(CatalogSnapshot {
                available: true,
                catalog,
            });
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Keep cached providers for completion but stop claiming the catalog is
    /// authoritative for diagnostics and hover.
    pub fn mark_unavailable(&self) {
        if let Ok(mut guard) = self.snapshot.write()
            && guard.available
        {
            let catalog = guard.catalog.clone();
            *guard = Arc::new(CatalogSnapshot {
                available: false,
                catalog,
            });
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Fetch `interpreter-list` and fill missing schemas via `interpreter-describe`.
pub fn fetch_catalog(client: &ServerClient) -> Result<ProviderCatalog, ServerError> {
    let value = client.interpreter_list()?;
    let mut catalog = ProviderCatalog::from_list_value(&value).map_err(ServerError::new)?;
    for provider in &mut catalog.providers {
        if provider.input_schema.is_some() && provider.output_schema.is_some() {
            continue;
        }
        let Ok(description) = client.interpreter_describe(&provider.name) else {
            continue;
        };
        let Some(full) = ProviderInfo::from_value(&description) else {
            continue;
        };
        if provider.input_schema.is_none() {
            provider.input_schema = full.input_schema;
        }
        if provider.output_schema.is_none() {
            provider.output_schema = full.output_schema;
        }
        if provider.examples.is_empty() {
            provider.examples = full.examples;
        }
        if provider.runtime.is_none() {
            provider.runtime = full.runtime;
        }
        if provider.approved_at.is_none() {
            provider.approved_at = full.approved_at;
        }
        if provider.owner_app_name.is_none() {
            provider.owner_app_name = full.owner_app_name;
        }
    }
    Ok(catalog)
}

/// Handle to the background `interpreter-watch` thread.
pub struct WatchHandle {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WatchHandle {
    pub fn spawn(socket: PathBuf, store: Arc<CatalogStore>) -> Option<Self> {
        let snapshot = store.snapshot();
        if !snapshot.available || snapshot.catalog.watch_epoch.is_empty() {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || watch_loop(socket, store, thread_stop));
        Some(Self {
            stop,
            handle: Some(handle),
        })
    }

    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn watch_loop(socket: PathBuf, store: Arc<CatalogStore>, stop: Arc<AtomicBool>) {
    let timeout = Duration::from_millis(WATCH_WAIT_MS) + WATCH_TIMEOUT_MARGIN;
    let client = ServerClient::with_timeout(socket, timeout);
    let snapshot = store.snapshot();
    let mut watch_epoch = snapshot.catalog.watch_epoch.clone();
    let mut since_sequence = snapshot.catalog.sequence.clone();

    while !stop.load(Ordering::Relaxed) {
        match client.interpreter_watch(&watch_epoch, &since_sequence, WATCH_WAIT_MS) {
            Ok(response) => {
                if response.reset_required || response.changed {
                    match fetch_catalog(&client) {
                        Ok(catalog) => {
                            watch_epoch = catalog.watch_epoch.clone();
                            since_sequence = catalog.sequence.clone();
                            store.replace(catalog);
                        }
                        Err(error) => {
                            if error.is_unsupported() {
                                store.mark_unavailable();
                                break;
                            }
                            if wait_or_stop(&stop, WATCH_RETRY_PAUSE) {
                                break;
                            }
                        }
                    }
                } else {
                    if !response.watch_epoch.is_empty() {
                        watch_epoch = response.watch_epoch;
                    }
                    if !response.sequence.is_empty() {
                        since_sequence = response.sequence;
                    }
                    if wait_or_stop(&stop, WATCH_IDLE_PAUSE) {
                        break;
                    }
                }
            }
            Err(error) => {
                if error.is_unsupported() {
                    store.mark_unavailable();
                    break;
                }
                if wait_or_stop(&stop, WATCH_RETRY_PAUSE) {
                    break;
                }
            }
        }
    }
}

fn wait_or_stop(stop: &AtomicBool, duration: Duration) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}
