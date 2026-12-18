use super::codec::{host_error, nonnegative};
use super::transaction::WorkerTransaction;
use crate::sql::SqlTransaction;
use harmion_node::{Error, storage::ReplicaStats};

/// Incremental aggregates kept in `meta`, so `/overview` does not rescan the
/// append-only log while it holds the Durable Object's serialization slot.
const STATS_CONTENTS: &str = "stats_contents";
const STATS_ACCEPTED: &str = "stats_accepted_updates";
const STATS_BYTES: &str = "stats_record_bytes";

/// One-time backfill for the incremental counters. This is the only path that
/// scans `content_records` / `accept_log`.
fn compute_counts(sql: &mut dyn SqlTransaction) -> Result<(u64, u64, u64), Error> {
    let rows = sql
        .query(
            "SELECT
                (SELECT COUNT(DISTINCT content) FROM content_records),
                (SELECT COUNT(*) FROM accept_log),
                (SELECT COALESCE(SUM(length(bytes)),0) FROM accept_log)",
            &[],
        )
        .map_err(host_error)?;
    let Some(row) = rows.first() else {
        return Err(Error::CorruptLog);
    };
    Ok((
        nonnegative(row, 0)?,
        nonnegative(row, 1)?,
        nonnegative(row, 2)?,
    ))
}

impl WorkerTransaction<'_> {
    /// Backfills the counters once for a store created by an older build. On
    /// the normal path this is three indexed meta reads and no table scan.
    pub(super) fn ensure_stats(&mut self) -> Result<(), Error> {
        if self.get_u64(STATS_CONTENTS)?.is_some()
            && self.get_u64(STATS_ACCEPTED)?.is_some()
            && self.get_u64(STATS_BYTES)?.is_some()
        {
            return Ok(());
        }
        let (contents, accepted, bytes) = compute_counts(self.sql)?;
        self.put_u64(STATS_CONTENTS, contents)?;
        self.put_u64(STATS_ACCEPTED, accepted)?;
        self.put_u64(STATS_BYTES, bytes)?;
        Ok(())
    }

    pub(super) fn record_append(
        &mut self,
        new_content: bool,
        record_bytes: usize,
    ) -> Result<(), Error> {
        let contents = self.get_u64(STATS_CONTENTS)?.ok_or(Error::CorruptLog)?
            + if new_content { 1 } else { 0 };
        let accepted = self.get_u64(STATS_ACCEPTED)?.ok_or(Error::CorruptLog)? + 1;
        let bytes = self.get_u64(STATS_BYTES)?.ok_or(Error::CorruptLog)? + record_bytes as u64;
        self.put_u64(STATS_CONTENTS, contents)?;
        self.put_u64(STATS_ACCEPTED, accepted)?;
        self.put_u64(STATS_BYTES, bytes)?;
        Ok(())
    }

    pub(super) fn replica_stats(&mut self) -> Result<Option<ReplicaStats>, Error> {
        self.ensure_stats()?;
        Ok(Some(ReplicaStats {
            contents: self.get_u64(STATS_CONTENTS)?.ok_or(Error::CorruptLog)?,
            accepted_updates: self.get_u64(STATS_ACCEPTED)?.ok_or(Error::CorruptLog)?,
            record_bytes: self.get_u64(STATS_BYTES)?.ok_or(Error::CorruptLog)?,
            membership_high: self.high("membership_log")?,
        }))
    }
}
