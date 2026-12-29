use super::codec::{host_error, position, value};
use crate::sql::{SqlTransaction, SqlValue};
use harmion_domain::ContentId;
use harmion_node::{Error, storage::Identity};
use harmion_protocol::{LogEntry, Record};
use std::collections::BTreeMap;

/// Aggregate counters cached for one transaction and flushed once at commit.
#[derive(Clone, Copy, Default)]
pub(super) struct StatsCache {
    pub contents: u64,
    pub accepted: u64,
    pub bytes: u64,
}

pub(super) struct WorkerTransaction<'a> {
    pub(super) sql: &'a mut dyn SqlTransaction,
    pub(super) identity: Identity,
    /// Loaded on first stats read and kept in sync with appends in this transaction.
    pub(super) stats: Option<StatsCache>,
    pub(super) stats_dirty: bool,
    /// Cached accept_log high-water, advanced by each append in this transaction.
    pub(super) accepted_high: Option<u64>,
    /// Known existence of a Content in content_records for this transaction.
    pub(super) content_known: BTreeMap<ContentId, bool>,
}

impl<'a> WorkerTransaction<'a> {
    pub(super) fn new(sql: &'a mut dyn SqlTransaction, identity: Identity) -> Self {
        Self {
            sql,
            identity,
            stats: None,
            stats_dirty: false,
            accepted_high: None,
            content_known: BTreeMap::new(),
        }
    }
}

impl WorkerTransaction<'_> {
    pub(super) fn identity(&self) -> Identity {
        self.identity
    }
    pub(super) fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT value FROM meta WHERE key=?",
                &[SqlValue::Text(key.into())],
            )
            .map_err(host_error)?;
        rows.pop().map(|row| value(&row, 0)).transpose()
    }
    pub(super) fn put(&mut self, key: &str, bytes: Vec<u8>) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                &[SqlValue::Text(key.into()), SqlValue::Blob(bytes)],
            )
            .map_err(host_error)?;
        Ok(())
    }
    pub(super) fn high(&mut self, table: &str) -> Result<u64, Error> {
        // Table name is a fixed internal literal, never caller input.
        let sql = format!("SELECT seq FROM {table} ORDER BY seq DESC LIMIT 1");
        let mut rows = self.sql.query(&sql, &[]).map_err(host_error)?;
        rows.pop()
            .map(|row| position(&row, 0))
            .transpose()
            .map(|v| v.unwrap_or(0))
    }
    /// Whether `content` already has any accepted record. The cache is populated
    /// by `content_entries` and `append`; an unknown Content costs one lookup.
    pub(super) fn content_exists(&mut self, content: ContentId) -> Result<bool, Error> {
        if let Some(exists) = self.content_known.get(&content) {
            return Ok(*exists);
        }
        let rows = self
            .sql
            .query(
                "SELECT 1 FROM content_records WHERE content=? LIMIT 1",
                &[SqlValue::Blob(content.0.to_vec())],
            )
            .map_err(host_error)?;
        let exists = !rows.is_empty();
        self.content_known.insert(content, exists);
        Ok(exists)
    }
    pub(super) fn read_records(
        &mut self,
        sql: &str,
        params: &[SqlValue],
    ) -> Result<Vec<LogEntry>, Error> {
        let rows = self.sql.query(sql, params).map_err(host_error)?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let sequence = position(&row, 0)?;
            let id = super::codec::fixed(value(&row, 1)?)?;
            let bytes = value(&row, 2)?;
            let digest = super::codec::fixed(value(&row, 3)?)?;
            let record = Record::from_bytes(&bytes)?;
            if sequence == 0 || id != record.update().update_id.0 || digest != *record.digest() {
                return Err(Error::CorruptLog);
            }
            entries.push(LogEntry {
                seq: sequence,
                record,
            });
        }
        Ok(entries)
    }
}
