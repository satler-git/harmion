//! Peer-only node `Store` over the Durable Object SQL host boundary.
//!
//! This adapter is intentionally narrow: it implements the records, cursors,
//! membership log, peers and identity pins that Peer synchronization needs.
//! App/Query/OAuth/Subscription methods fail closed instead of silently
//! pretending the data exists. Record bytes are kept verbatim; positions are
//! 8-byte big-endian BLOBs so 64-bit values never pass through a JS Number.
use crate::sql::SqlHost;
use harmion_node::{
    Error,
    storage::{Identity, Store, Transaction},
};

mod codec;
mod cursor;
mod log;
mod membership;
mod oauth;
mod originals;
mod peers;
mod schema;
mod stats;
mod sync;
mod transaction;
mod transaction_impl;

use codec::{host_error, host_error_msg};
use transaction::WorkerTransaction;

const UNSUPPORTED: &str = "not supported by the peer-only Worker store";

/// Remembers one durable store whose schema was successfully probed or
/// initialized for an exact identity. A cached open for the same identity skips
/// the read-only probe and all DDL; an identity change, a cache miss, an open
/// error, or an explicit invalidation forces a fresh probe (and fails closed on
/// `IdentityMismatch`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreCache {
    ready: bool,
    identity: Option<Identity>,
}

impl StoreCache {
    pub const fn new() -> Self {
        Self {
            ready: false,
            identity: None,
        }
    }

    /// Forget the cached state so the next open probes the durable schema again.
    pub fn invalidate(&mut self) {
        *self = Self::new();
    }

    pub fn is_ready(&self, identity: Identity) -> bool {
        self.ready && self.identity == Some(identity)
    }

    pub fn cached_identity(&self) -> Option<Identity> {
        if self.ready { self.identity } else { None }
    }
}

pub struct WorkerStore<H: SqlHost> {
    host: H,
    identity: Identity,
    /// Whether this open ran the schema initializer (DDL) against durable
    /// storage. The host must flush after a dispatch that included this write.
    initialized: bool,
}

impl<H: SqlHost> WorkerStore<H> {
    /// Verifies the durable node identity and creates or migrates the peer-only
    /// schema on first use or after a layout change. Steady-state requests run a
    /// read-only probe: DDL and the write transaction it needs happen only when
    /// the schema is absent, behind, or incomplete, so an unauthenticated peer
    /// cannot make the DO pay for schema creation on every request.
    pub fn open(mut host: H, identity: Identity) -> Result<Self, Error> {
        let initialized = match probe(&mut host, identity)? {
            schema::State::Ready => false,
            schema::State::Outdated => {
                initialize(&mut host, identity)?;
                true
            }
        };
        Ok(Self {
            host,
            identity,
            initialized,
        })
    }

    /// Opens the store through a caller-owned cache. A hit for the same identity
    /// skips the schema probe and DDL; a miss, identity change, or any error
    /// clears the cache and re-verifies through [`WorkerStore::open`].
    pub fn open_cached(host: H, identity: Identity, cache: &mut StoreCache) -> Result<Self, Error> {
        if cache.is_ready(identity) {
            return Ok(Self {
                host,
                identity,
                initialized: false,
            });
        }
        cache.invalidate();
        match Self::open(host, identity) {
            Ok(store) => {
                cache.identity = Some(identity);
                cache.ready = true;
                Ok(store)
            }
            Err(error) => {
                cache.invalidate();
                Err(error)
            }
        }
    }

    /// Physical durability gate. The host must call it after a committed
    /// transaction and before releasing an ACK.
    pub fn sync(&mut self) -> Result<(), Error> {
        self.host.sync().map_err(host_error)
    }

    pub fn identity(&self) -> Identity {
        self.identity
    }

    /// True when the open that produced this store ran DDL initialization.
    pub fn initialized(&self) -> bool {
        self.initialized
    }

    /// Reclaims abandoned attachment staging rows. The host calls this at DO
    /// startup; `stage_original_chunk` also reclaims opportunistically, so a
    /// peer that never sends the final chunk cannot hold bytes indefinitely.
    pub fn reclaim_staging(&mut self) -> Result<(), Error> {
        let mut failure = None;
        let outcome = self
            .host
            .transaction(|sql| match originals::reclaim_staging(sql) {
                Ok(()) => Ok(()),
                Err(error) => {
                    failure = Some(error);
                    Err(host_error_msg("could not reclaim staging"))
                }
            });
        outcome.map_err(|error| failure.unwrap_or_else(|| host_error(error)))
    }
}

/// Read-only schema probe. Returns `Outdated` when the schema is absent, behind
/// the current layout version, or missing a required table, so the caller can
/// run the idempotent initializer.
fn probe<H: SqlHost>(host: &mut H, identity: Identity) -> Result<schema::State, Error> {
    let mut failure = None;
    let outcome = host.transaction(|sql| match schema::state(sql, identity) {
        Ok(state) => Ok(Some(state)),
        Err(error) => {
            failure = Some(error);
            Err(host_error_msg("could not read the Worker store"))
        }
    });
    match outcome {
        Ok(Some(state)) => Ok(state),
        Ok(None) => Err(Error::Storage("missing state result".into())),
        Err(error) => Err(failure.unwrap_or_else(|| host_error(error))),
    }
}

fn initialize<H: SqlHost>(host: &mut H, identity: Identity) -> Result<(), Error> {
    let mut failure = None;
    let outcome = host.transaction(|sql| match schema::initialize(sql, identity) {
        Ok(()) => Ok(()),
        Err(error) => {
            failure = Some(error);
            Err(host_error_msg("could not initialize the Worker store"))
        }
    });
    outcome.map_err(|error| failure.unwrap_or_else(|| host_error(error)))
}

impl<H: SqlHost> Store for WorkerStore<H> {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn Transaction) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let identity = self.identity;
        let mut failure = None;
        let outcome = self.host.transaction(|sql| {
            let mut transaction = WorkerTransaction::new(sql, identity);
            let value = match f(&mut transaction) {
                Ok(value) => value,
                Err(error) => {
                    failure = Some(error);
                    return Err(host_error_msg("node transaction failed"));
                }
            };
            if let Err(error) = transaction.finish() {
                failure = Some(error);
                return Err(host_error_msg("node transaction failed"));
            }
            Ok(Some(value))
        });
        match outcome {
            Ok(Some(value)) => Ok(value),
            Ok(None) => Err(Error::Storage("missing transaction result".into())),
            Err(error) => Err(failure.unwrap_or_else(|| host_error(error))),
        }
    }
}
