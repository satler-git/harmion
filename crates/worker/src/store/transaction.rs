use super::codec::{host_error, position, value};
use crate::sql::{SqlTransaction, SqlValue};
use harmion_node::{
    Error,
    storage::Identity,
};
use harmion_protocol::{LogEntry, Record};

pub(super) struct WorkerTransaction<'a> {
    pub(super) sql: &'a mut dyn SqlTransaction,
    pub(super) identity: Identity,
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
    pub(super) fn get_u64(&mut self, key: &str) -> Result<Option<u64>, Error> {
        self.get(key)?
            .map(|bytes| {
                <[u8; 8]>::try_from(bytes)
                    .map(u64::from_be_bytes)
                    .map_err(|_| Error::CorruptLog)
            })
            .transpose()
    }
    pub(super) fn put_u64(&mut self, key: &str, value: u64) -> Result<(), Error> {
        self.put(key, value.to_be_bytes().to_vec())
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
