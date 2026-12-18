use super::codec::{byte, fixed, host_error, small, text, value};
use super::transaction::WorkerTransaction;
use crate::sql::SqlValue;
use harmion_domain::NodeId;
use harmion_node::{
    Error,
    identity::{KnownIdentity, Provenance},
    membership::{Peer, PeerKey},
};

impl WorkerTransaction<'_> {
    pub(super) fn peer(&mut self, node: NodeId) -> Result<Option<Peer>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT key_kind,key_bytes,endpoint,retired FROM peers WHERE node=?",
                &[SqlValue::Blob(node.0.to_vec())],
            )
            .map_err(host_error)?;
        rows.pop()
            .map(|row| {
                Ok(Peer {
                    node,
                    key: PeerKey::from_parts(small(&row, 0)?, value(&row, 1)?)?,
                    endpoint: text(&row, 2)?,
                    retired: small(&row, 3)? != 0,
                })
            })
            .transpose()
    }
    pub(super) fn peers(&mut self) -> Result<Vec<Peer>, Error> {
        let rows = self
            .sql
            .query("SELECT node FROM peers ORDER BY node", &[])
            .map_err(host_error)?;
        rows.into_iter()
            .map(|row| {
                let node = NodeId(fixed(value(&row, 0)?)?);
                self.peer(node)?.ok_or(Error::CorruptLog)
            })
            .collect()
    }
    pub(super) fn put_peer(&mut self, peer: &Peer) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO peers(node,key_kind,key_bytes,endpoint,retired) VALUES(?,?,?,?,?)
                 ON CONFLICT(node) DO UPDATE SET key_kind=excluded.key_kind,
                   key_bytes=excluded.key_bytes,endpoint=excluded.endpoint,retired=excluded.retired",
                &[
                    SqlValue::Blob(peer.node.0.to_vec()),
                    byte(peer.key.kind()),
                    SqlValue::Blob(peer.key.bytes().to_vec()),
                    SqlValue::Text(peer.endpoint.clone()),
                    byte(u8::from(peer.retired)),
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }

    pub(super) fn known_peer_identity(
        &mut self,
        node: NodeId,
    ) -> Result<Option<KnownIdentity>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT signing_key,key_kind,key_bytes,provenance_kind,provenance_id
                 FROM identity_pins WHERE node=?",
                &[SqlValue::Blob(node.0.to_vec())],
            )
            .map_err(host_error)?;
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        let evidence = match row.get(4) {
            Some(SqlValue::Blob(bytes)) if !bytes.is_empty() => Some(fixed(bytes.clone())?),
            Some(SqlValue::Null) | None => None,
            _ => return Err(Error::CorruptLog),
        };
        Ok(Some(KnownIdentity {
            node,
            signing_key: fixed(value(&row, 0)?)?,
            key: PeerKey::from_parts(small(&row, 1)?, value(&row, 2)?)?,
            provenance: Provenance::from_parts(small(&row, 3)?, evidence)?,
        }))
    }
    pub(super) fn known_peer_identities(&mut self) -> Result<Vec<KnownIdentity>, Error> {
        let rows = self
            .sql
            .query("SELECT node FROM identity_pins ORDER BY node", &[])
            .map_err(host_error)?;
        rows.into_iter()
            .map(|row| {
                let node = NodeId(fixed(value(&row, 0)?)?);
                self.known_peer_identity(node)?.ok_or(Error::CorruptLog)
            })
            .collect()
    }
    pub(super) fn put_known_identity(&mut self, identity: &KnownIdentity) -> Result<(), Error> {
        if let Some(existing) = self.known_peer_identity(identity.node)? {
            if existing == *identity {
                return Ok(());
            }
            return Err(Error::IdentityMismatch);
        }
        for existing in self.known_peer_identities()? {
            if existing.signing_key == identity.signing_key || existing.key == identity.key {
                return Err(Error::IdentityMismatch);
            }
        }
        self.sql
            .execute(
                "INSERT INTO identity_pins(node,signing_key,key_kind,key_bytes,provenance_kind,provenance_id)
                 VALUES(?,?,?,?,?,?)",
                &[
                    SqlValue::Blob(identity.node.0.to_vec()),
                    SqlValue::Blob(identity.signing_key.to_vec()),
                    byte(identity.key.kind()),
                    SqlValue::Blob(identity.key.bytes().to_vec()),
                    byte(identity.provenance.kind()),
                    match identity.provenance.certificate() {
                        Some(id) => SqlValue::Blob(id.to_vec()),
                        None => SqlValue::Null,
                    },
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }
}
