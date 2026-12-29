use super::codec::{host_error, nonnegative, position, text};
use super::transaction::{StatsCache, WorkerTransaction};
use crate::sql::{SqlTransaction, SqlValue};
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
    /// Loads all three counters with one indexed meta read. A store created by
    /// an older build is backfilled once; the flush happens at transaction
    /// finish together with any appends made in this transaction.
    pub(super) fn ensure_stats(&mut self) -> Result<(), Error> {
        if self.stats.is_some() {
            return Ok(());
        }
        let rows = self
            .sql
            .query(
                "SELECT key,value FROM meta WHERE key IN (?,?,?)",
                &[
                    SqlValue::Text(STATS_CONTENTS.into()),
                    SqlValue::Text(STATS_ACCEPTED.into()),
                    SqlValue::Text(STATS_BYTES.into()),
                ],
            )
            .map_err(host_error)?;
        let mut contents = None;
        let mut accepted = None;
        let mut bytes = None;
        for row in rows {
            let key = text(&row, 0)?;
            let value = position(&row, 1)?;
            match key.as_str() {
                STATS_CONTENTS => contents = Some(value),
                STATS_ACCEPTED => accepted = Some(value),
                STATS_BYTES => bytes = Some(value),
                _ => {}
            }
        }
        if let (Some(contents), Some(accepted), Some(bytes)) = (contents, accepted, bytes) {
            self.stats = Some(StatsCache {
                contents,
                accepted,
                bytes,
            });
            return Ok(());
        }
        let (contents, accepted, bytes) = compute_counts(self.sql)?;
        self.stats = Some(StatsCache {
            contents,
            accepted,
            bytes,
        });
        self.stats_dirty = true;
        Ok(())
    }

    pub(super) fn record_append(
        &mut self,
        new_content: bool,
        record_bytes: usize,
    ) -> Result<(), Error> {
        self.ensure_stats()?;
        let stats = self.stats.as_mut().ok_or(Error::CorruptLog)?;
        if new_content {
            stats.contents = stats.contents.checked_add(1).ok_or(Error::CorruptLog)?;
        }
        stats.accepted = stats.accepted.checked_add(1).ok_or(Error::CorruptLog)?;
        stats.bytes = stats
            .bytes
            .checked_add(record_bytes as u64)
            .ok_or(Error::CorruptLog)?;
        self.stats_dirty = true;
        Ok(())
    }

    /// Flushes all three counters with one multi-row UPSERT. Called before the
    /// host commits an otherwise successful transaction.
    pub(super) fn finish(&mut self) -> Result<(), Error> {
        if !self.stats_dirty {
            return Ok(());
        }
        let stats = self.stats.ok_or(Error::CorruptLog)?;
        self.sql
            .execute(
                "INSERT INTO meta(key,value) VALUES(?,?),(?,?),(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                &[
                    SqlValue::Text(STATS_CONTENTS.into()),
                    SqlValue::Blob(stats.contents.to_be_bytes().to_vec()),
                    SqlValue::Text(STATS_ACCEPTED.into()),
                    SqlValue::Blob(stats.accepted.to_be_bytes().to_vec()),
                    SqlValue::Text(STATS_BYTES.into()),
                    SqlValue::Blob(stats.bytes.to_be_bytes().to_vec()),
                ],
            )
            .map_err(host_error)?;
        self.stats_dirty = false;
        Ok(())
    }

    pub(super) fn replica_stats(&mut self) -> Result<Option<ReplicaStats>, Error> {
        self.ensure_stats()?;
        let stats = *self.stats.as_ref().ok_or(Error::CorruptLog)?;
        Ok(Some(ReplicaStats {
            contents: stats.contents,
            accepted_updates: stats.accepted,
            record_bytes: stats.bytes,
            membership_high: self.high("membership_log")?,
        }))
    }
}
