use super::codec::{fixed, host_error, position, value};
use super::transaction::WorkerTransaction;
use crate::sql::{blob_u64, SqlValue};
use harmion_domain::NodeId;
use harmion_node::Error;
use harmion_protocol::membership::Certificate;
use harmion_protocol::{LogEntry, LogEpoch};

impl WorkerTransaction<'_> {
    pub(super) fn membership_identity(&mut self) -> Result<Option<Certificate>, Error> {
        self.get("membership_identity")?
            .map(|bytes| Certificate::from_bytes(&bytes).map_err(Into::into))
            .transpose()
    }
    pub(super) fn set_membership_identity(&mut self, identity: &Certificate) -> Result<(), Error> {
        if let Some(previous) = self.membership_identity()? {
            if previous != *identity {
                return Err(Error::IdentityMismatch);
            }
            return Ok(());
        }
        self.put("membership_identity", identity.bytes().to_vec())
    }
    pub(super) fn recovery_roots(&mut self) -> Result<Vec<Certificate>, Error> {
        let rows = self
            .sql
            .query(
                "SELECT id,bytes FROM membership_recovery_roots ORDER BY id",
                &[],
            )
            .map_err(host_error)?;
        rows.into_iter()
            .map(|row| {
                let certificate = Certificate::from_bytes(&value(&row, 1)?)?;
                if fixed(value(&row, 0)?)? != certificate.id() {
                    return Err(Error::CorruptLog);
                }
                Ok(certificate)
            })
            .collect()
    }
    pub(super) fn insert_recovery_root(&mut self, root: &Certificate) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO membership_recovery_roots(id,bytes) VALUES(?,?)",
                &[
                    SqlValue::Blob(root.id().to_vec()),
                    SqlValue::Blob(root.bytes().to_vec()),
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }
    pub(super) fn membership_root(&mut self) -> Result<Option<Certificate>, Error> {
        self.get("membership_root")?
            .map(|bytes| Certificate::from_bytes(&bytes).map_err(Into::into))
            .transpose()
    }
    pub(super) fn set_membership_root(&mut self, root: &Certificate) -> Result<(), Error> {
        if let Some(existing) = self.membership_root()? {
            if existing != *root {
                return Err(Error::IdentityMismatch);
            }
            return Ok(());
        }
        self.put("membership_root", root.bytes().to_vec())
    }
    pub(super) fn membership_entries(&mut self) -> Result<Vec<LogEntry<Certificate>>, Error> {
        let rows = self
            .sql
            .query("SELECT seq,id,bytes FROM membership_log ORDER BY seq", &[])
            .map_err(host_error)?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let sequence = position(&row, 0)?;
            let certificate = Certificate::from_bytes(&value(&row, 2)?)?;
            if sequence == 0 || fixed(value(&row, 1)?)? != certificate.id() {
                return Err(Error::CorruptLog);
            }
            entries.push(LogEntry {
                seq: sequence,
                record: certificate,
            });
        }
        Ok(entries)
    }
    pub(super) fn append_membership(&mut self, certificate: &Certificate) -> Result<u64, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT seq,bytes FROM membership_log WHERE id=?",
                &[SqlValue::Blob(certificate.id().to_vec())],
            )
            .map_err(host_error)?;
        if let Some(row) = rows.pop() {
            if value(&row, 1)? != certificate.bytes() {
                return Err(Error::IdentityMismatch);
            }
            return position(&row, 0);
        }
        let sequence = self.high("membership_log")? + 1;
        self.sql
            .execute(
                "INSERT INTO membership_log(seq,id,bytes) VALUES(?,?,?)",
                &[
                    blob_u64(sequence),
                    SqlValue::Blob(certificate.id().to_vec()),
                    SqlValue::Blob(certificate.bytes().to_vec()),
                ],
            )
            .map_err(host_error)?;
        Ok(sequence)
    }
    pub(super) fn membership_cursor(
        &mut self,
        sender: NodeId,
        epoch: LogEpoch,
    ) -> Result<u64, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT through FROM membership_cursors WHERE sender=? AND epoch=?",
                &[
                    SqlValue::Blob(sender.0.to_vec()),
                    SqlValue::Blob(epoch.0.to_vec()),
                ],
            )
            .map_err(host_error)?;
        rows.pop()
            .map(|row| position(&row, 0))
            .transpose()
            .map(|v| v.unwrap_or(0))
    }
    pub(super) fn set_membership_cursor(
        &mut self,
        sender: NodeId,
        epoch: LogEpoch,
        through: u64,
    ) -> Result<(), Error> {
        // Re-insert on update so rowid order stays write order; latest_cursor
        // selects the newest row by rowid.
        self.sql
            .execute(
                "DELETE FROM membership_cursors WHERE sender=?1 AND epoch=?2",
                &[
                    SqlValue::Blob(sender.0.to_vec()),
                    SqlValue::Blob(epoch.0.to_vec()),
                ],
            )
            .map_err(host_error)?;
        self.sql
            .execute(
                "INSERT INTO membership_cursors(sender,epoch,through) VALUES(?,?,?)",
                &[
                    SqlValue::Blob(sender.0.to_vec()),
                    SqlValue::Blob(epoch.0.to_vec()),
                    blob_u64(through),
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }
    pub(super) fn latest_membership_cursor(
        &mut self,
        sender: NodeId,
    ) -> Result<Option<(LogEpoch, u64)>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT epoch, through FROM membership_cursors WHERE sender=?
                 ORDER BY rowid DESC LIMIT 1",
                &[SqlValue::Blob(sender.0.to_vec())],
            )
            .map_err(host_error)?;
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        Ok(Some((
            LogEpoch(fixed(value(&row, 0)?)?),
            position(&row, 1)?,
        )))
    }
}
