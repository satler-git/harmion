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
    /// Creates the peer-only schema once and verifies the durable node identity.
    pub fn open(mut host: H, identity: Identity) -> Result<Self, Error> {
        let mut failure = None;
        let outcome = host.transaction(|sql| match schema::initialize(sql, identity) {
            Ok(()) => Ok(()),
            Err(error) => {
                failure = Some(error);
                Err(host_error_msg("could not open the Worker store"))
            }
        });
        match outcome {
            Ok(()) => Ok(Self { host, identity }),
            Err(error) => Err(failure.unwrap_or_else(|| host_error(error))),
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
