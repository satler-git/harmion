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

pub struct WorkerStore<H: SqlHost> {
    host: H,
    identity: Identity,
}

impl<H: SqlHost> WorkerStore<H> {
    /// Verifies the durable node identity and creates or migrates the peer-only
    /// schema on first use or after a layout change. Steady-state requests run a
    /// read-only probe: DDL and the write transaction it needs happen only when
    /// the schema is absent, behind, or incomplete, so an unauthenticated peer
    /// cannot make the DO pay for schema creation on every request.
    pub fn open(mut host: H, identity: Identity) -> Result<Self, Error> {
        match probe(&mut host, identity)? {
            schema::State::Ready => {}
            schema::State::Outdated => initialize(&mut host, identity)?,
        }
        Ok(Self { host, identity })
    }

    /// Physical durability gate. The host must call it after a committed
    /// transaction and before releasing an ACK.
    pub fn sync(&mut self) -> Result<(), Error> {
        self.host.sync().map_err(host_error)
    }

    pub fn identity(&self) -> Identity {
        self.identity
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
            let mut transaction = WorkerTransaction { sql, identity };
            match f(&mut transaction) {
                Ok(value) => Ok(Some(value)),
                Err(error) => {
                    failure = Some(error);
                    Err(host_error_msg("node transaction failed"))
                }
            }
        });
        match outcome {
            Ok(Some(value)) => Ok(value),
            Ok(None) => Err(Error::Storage("missing transaction result".into())),
            Err(error) => Err(failure.unwrap_or_else(|| host_error(error))),
        }
    }
}
