//! Owner-authorized, fixed export snapshot.

use crate::{
    Error,
    access::{Actor, authenticate},
    storage::{Identity, Store, Transaction, read_content_graph_through},
};
use harmion_domain::{ContentId, Graph};
use harmion_protocol::AppId;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnerIdentity {
    App(AppId),
    Owner,
}

pub struct Snapshot {
    identity: Identity,
    owner: OwnerIdentity,
    through: u64,
}

impl Snapshot {
    pub fn start(store: &mut impl Store, actor: impl Into<Actor>, now: i64) -> Result<Self, Error> {
        let actor = actor.into();
        store.transaction(|tx| {
            let owner = authorize(tx, actor, now)?;
            Ok(Self {
                identity: tx.identity(),
                owner,
                through: tx.accepted_high()?,
            })
        })
    }

    pub fn ids(
        &self,
        store: &mut impl Store,
        actor: impl Into<Actor>,
        now: i64,
        after: Option<ContentId>,
    ) -> Result<Vec<ContentId>, Error> {
        let actor = actor.into();
        store.transaction(|tx| {
            self.reauthorize(tx, actor, now)?;
            tx.export_content_ids(self.through, after, 128)
        })
    }

    pub fn content(
        &self,
        store: &mut impl Store,
        actor: impl Into<Actor>,
        now: i64,
        id: ContentId,
    ) -> Result<Graph, Error> {
        let actor = actor.into();
        store.transaction(|tx| {
            self.reauthorize(tx, actor, now)?;
            read_content_graph_through(tx, id, Some(self.through))
        })
    }

    pub fn original(
        &self,
        store: &mut impl Store,
        actor: impl Into<Actor>,
        now: i64,
        hash: &[u8; 32],
    ) -> Result<Option<Vec<u8>>, Error> {
        let actor = actor.into();
        store.transaction(|tx| {
            self.reauthorize(tx, actor, now)?;
            tx.original(hash)
        })
    }

    fn reauthorize(&self, tx: &mut dyn Transaction, actor: Actor, now: i64) -> Result<(), Error> {
        if tx.identity() != self.identity || authorize(tx, actor, now)? != self.owner {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}

fn authorize(tx: &mut dyn Transaction, actor: Actor, now: i64) -> Result<OwnerIdentity, Error> {
    let principal = authenticate(tx, actor, now)?;
    if principal.owner {
        return Ok(OwnerIdentity::Owner);
    }
    if !principal.app.grants.is_administrator() {
        return Err(Error::Forbidden);
    }
    Ok(OwnerIdentity::App(principal.app.id))
}
