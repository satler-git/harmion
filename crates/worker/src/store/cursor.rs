use super::codec::{fixed, host_error, position, value};
use super::transaction::WorkerTransaction;
use crate::sql::{SqlValue, blob_u64};
use harmion_domain::NodeId;
use harmion_node::Error;
use harmion_protocol::LogEpoch;

impl WorkerTransaction<'_> {
    pub(super) fn cursor(&mut self, sender: NodeId, epoch: LogEpoch) -> Result<u64, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT through FROM peer_cursors WHERE sender=? AND epoch=?",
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
    pub(super) fn latest_cursor(
        &mut self,
        sender: NodeId,
    ) -> Result<Option<(LogEpoch, u64)>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT epoch, through FROM peer_cursors WHERE sender=?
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

    pub(super) fn set_cursor(
        &mut self,
        sender: NodeId,
        epoch: LogEpoch,
        through: u64,
    ) -> Result<(), Error> {
        // Re-insert on update so rowid order stays write order; latest_cursor
        // selects the newest row by rowid.
        self.sql
            .execute(
                "DELETE FROM peer_cursors WHERE sender=?1 AND epoch=?2",
                &[
                    SqlValue::Blob(sender.0.to_vec()),
                    SqlValue::Blob(epoch.0.to_vec()),
                ],
            )
            .map_err(host_error)?;
        self.sql
            .execute(
                "INSERT INTO peer_cursors(sender,epoch,through) VALUES(?,?,?)",
                &[
                    SqlValue::Blob(sender.0.to_vec()),
                    SqlValue::Blob(epoch.0.to_vec()),
                    blob_u64(through),
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }
}
