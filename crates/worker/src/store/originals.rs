use super::codec::{fixed, host_error, nonnegative, small, value};
use super::transaction::WorkerTransaction;
use crate::sql::{SqlTransaction, SqlValue};
use harmion_domain::NodeId;
use harmion_node::{
    Error,
    storage::{OriginalScan, OriginalStream},
};

/// Staging rows a peer abandons by never sending the final chunk are reclaimed
/// after this many seconds. A live transfer refreshes the stamp on every part.
const STAGING_TTL_SECONDS: i64 = 15 * 60;
/// `meta` key prefix for the per-sender staging stamp. The sender bytes are
/// hex-encoded by SQLite's `hex()` so the key stays a text key and the
/// reclamation join matches the same spelling.
const STAGING_KEY_PREFIX: &str = "original_incoming/";

/// Reclaims abandoned `original_incoming` staging rows: those whose sender has
/// no fresh stamp, including orphans left by a crash before the stamp was
/// written. Runs inside a transaction, so a peer cannot hold bytes forever.
pub(super) fn reclaim_staging(sql: &mut dyn SqlTransaction) -> Result<(), Error> {
    let prefix = SqlValue::Text(STAGING_KEY_PREFIX.to_owned());
    sql.execute(
        "DELETE FROM original_incoming WHERE NOT EXISTS (
             SELECT 1 FROM meta
             WHERE meta.key = ? || hex(original_incoming.sender)
               AND CAST(meta.value AS INTEGER) >= CAST(strftime('%s','now') AS INTEGER) - ?
         )",
        &[prefix.clone(), SqlValue::Int(STAGING_TTL_SECONDS)],
    )
    .map_err(host_error)?;
    sql.execute(
        "DELETE FROM meta WHERE key GLOB ? || '*'
           AND CAST(value AS INTEGER) < CAST(strftime('%s','now') AS INTEGER) - ?",
        &[prefix, SqlValue::Int(STAGING_TTL_SECONDS)],
    )
    .map_err(host_error)?;
    Ok(())
}

fn mark_staging(sql: &mut dyn SqlTransaction, sender: &[u8]) -> Result<(), Error> {
    sql.execute(
        "INSERT OR REPLACE INTO meta(key,value)
         VALUES (? || hex(?), CAST(strftime('%s','now') AS INTEGER))",
        &[
            SqlValue::Text(STAGING_KEY_PREFIX.to_owned()),
            SqlValue::Blob(sender.to_vec()),
        ],
    )
    .map_err(host_error)?;
    Ok(())
}

fn clear_staging(sql: &mut dyn SqlTransaction, sender: &[u8]) -> Result<(), Error> {
    sql.execute(
        "DELETE FROM meta WHERE key = ? || hex(?)",
        &[
            SqlValue::Text(STAGING_KEY_PREFIX.to_owned()),
            SqlValue::Blob(sender.to_vec()),
        ],
    )
    .map_err(host_error)?;
    Ok(())
}

impl WorkerTransaction<'_> {
    pub(super) fn original_scan(&mut self, peer: NodeId) -> Result<OriginalScan, Error> {
        let rows = self
            .sql
            .query(
                "SELECT pushing,after_hash FROM original_scans WHERE peer=?",
                &[SqlValue::Blob(peer.0.to_vec())],
            )
            .map_err(host_error)?;
        let Some(row) = rows.first() else {
            return Ok(OriginalScan::default());
        };
        let after = value(row, 1)?;
        Ok(OriginalScan {
            pushing: small(row, 0)? != 0,
            after: if after.is_empty() {
                None
            } else {
                Some(fixed(after)?)
            },
        })
    }
    pub(super) fn set_original_scan(
        &mut self,
        peer: NodeId,
        scan: OriginalScan,
    ) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT OR REPLACE INTO original_scans VALUES (?,?,?)",
                &[
                    SqlValue::Blob(peer.0.to_vec()),
                    SqlValue::Int(i64::from(scan.pushing)),
                    SqlValue::Blob(scan.after.map(Vec::from).unwrap_or_default()),
                ],
            )
            .map_err(host_error)?;
        Ok(())
    }
    pub(super) fn original_next_part(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
    ) -> Result<u32, Error> {
        let rows = self
            .sql
            .query(
                "SELECT count(*) FROM original_incoming WHERE sender=? AND hash=?",
                &[
                    SqlValue::Blob(stream.storage_key()),
                    SqlValue::Blob(hash.to_vec()),
                ],
            )
            .map_err(host_error)?;
        nonnegative(rows.first().ok_or(Error::CorruptLog)?, 0)?
            .try_into()
            .map_err(|_| Error::CorruptLog)
    }
    pub(super) fn stage_original_chunk(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
        part: u32,
        bytes: &[u8],
        last: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let sender = SqlValue::Blob(stream.storage_key());
        let hash = SqlValue::Blob(hash.to_vec());
        // Opportunistic reclamation: repeated or abandoned staging attempts
        // cannot grow the staging set without bound.
        reclaim_staging(self.sql)?;
        if part == 0 {
            self.sql
                .execute(
                    "DELETE FROM original_incoming WHERE sender=?",
                    std::slice::from_ref(&sender),
                )
                .map_err(host_error)?;
        }
        self.sql
            .execute(
                "INSERT OR REPLACE INTO original_incoming(sender,hash,part,bytes) VALUES (?,?,?,?)",
                &[
                    sender.clone(),
                    hash.clone(),
                    SqlValue::Int(i64::from(part)),
                    SqlValue::Blob(bytes.to_vec()),
                ],
            )
            .map_err(host_error)?;
        mark_staging(self.sql, &stream.storage_key())?;
        if !last {
            return Ok(None);
        }
        let rows = self
            .sql
            .query(
                "SELECT bytes FROM original_incoming WHERE sender=? AND hash=? ORDER BY part",
                &[sender.clone(), hash],
            )
            .map_err(host_error)?;
        let mut original = Vec::new();
        for row in rows {
            original.extend(value(&row, 0)?);
        }
        self.sql
            .execute("DELETE FROM original_incoming WHERE sender=?", &[sender])
            .map_err(host_error)?;
        clear_staging(self.sql, &stream.storage_key())?;
        Ok(Some(original))
    }
    pub(super) fn has_original(&mut self, hash: &[u8; 32]) -> Result<bool, Error> {
        Ok(!self
            .sql
            .query(
                "SELECT 1 FROM original_chunks WHERE hash=? AND part=0",
                &[SqlValue::Blob(hash.to_vec())],
            )
            .map_err(host_error)?
            .is_empty())
    }
    pub(super) fn original_list(
        &mut self,
        after: Option<[u8; 32]>,
    ) -> Result<Vec<([u8; 32], u32)>, Error> {
        let rows = self.sql.query(
            "SELECT hash, sum(length(bytes)) FROM original_chunks WHERE hash > ? GROUP BY hash ORDER BY hash LIMIT ?",
            &[SqlValue::Blob(after.map(Vec::from).unwrap_or_default()),SqlValue::Int(harmion_protocol::MAX_PAGE_ENTRIES as i64)],
        ).map_err(host_error)?;
        rows.iter()
            .map(|row| {
                let Some(SqlValue::Int(size)) = row.get(1) else {
                    return Err(Error::CorruptLog);
                };
                let hash = value(row, 0)?.try_into().map_err(|_| Error::CorruptLog)?;
                Ok((hash, u32::try_from(*size).map_err(|_| Error::CorruptLog)?))
            })
            .collect()
    }
    pub(super) fn original_chunk(
        &mut self,
        hash: &[u8; 32],
        part: u32,
    ) -> Result<Option<Vec<u8>>, Error> {
        self.sql
            .query(
                "SELECT bytes FROM original_chunks WHERE hash=? AND part=?",
                &[
                    SqlValue::Blob(hash.to_vec()),
                    SqlValue::Int(i64::from(part)),
                ],
            )
            .map_err(host_error)?
            .first()
            .map(|row| value(row, 0))
            .transpose()
    }
    pub(super) fn insert_original(&mut self, hash: &[u8; 32], bytes: &[u8]) -> Result<(), Error> {
        // Keep each SQL row small enough for a Durable Object. All chunks commit together.
        let key = SqlValue::Blob(hash.to_vec());
        let mut chunks = bytes
            .chunks(harmion_protocol::ORIGINAL_CHUNK_BYTES)
            .peekable();
        if chunks.peek().is_none() {
            self.sql
                .execute(
                    "INSERT OR IGNORE INTO original_chunks VALUES (?,0,x'')",
                    &[key],
                )
                .map_err(host_error)?;
            return Ok(());
        }
        for (part, chunk) in chunks.enumerate() {
            self.sql
                .execute(
                    "INSERT OR IGNORE INTO original_chunks VALUES (?,?,?)",
                    &[
                        key.clone(),
                        SqlValue::Int(part as i64),
                        SqlValue::Blob(chunk.to_vec()),
                    ],
                )
                .map_err(host_error)?;
        }
        Ok(())
    }

    pub(super) fn original(&mut self, hash: &[u8; 32]) -> Result<Option<Vec<u8>>, Error> {
        let rows = self
            .sql
            .query(
                "SELECT bytes FROM original_chunks WHERE hash=? ORDER BY part",
                &[SqlValue::Blob(hash.to_vec())],
            )
            .map_err(host_error)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        for row in rows {
            bytes.extend(value(&row, 0)?);
        }
        Ok(Some(bytes))
    }
}
