use super::codec::{host_error, position};
use super::transaction::WorkerTransaction;
use crate::sql::{SqlValue, blob_u64};
use harmion_domain::{ContentId, ContentSnapshot, UpdateId};
use harmion_node::Error;
use harmion_protocol::{
    LogEntry, MAX_PAGE_ENTRIES, MAX_PAGE_RECORD_BYTES, MAX_RECORD_BYTES, Record,
};
use std::collections::BTreeMap;

impl WorkerTransaction<'_> {
    pub(super) fn entries(&mut self) -> Result<Vec<LogEntry>, Error> {
        self.read_records(
            "SELECT seq,update_id,bytes,digest FROM accept_log ORDER BY seq",
            &[],
        )
    }
    pub(super) fn content_entries(
        &mut self,
        content: ContentId,
        through: Option<u64>,
    ) -> Result<Vec<LogEntry>, Error> {
        let entries = self.read_records(
            "SELECT log.seq,log.update_id,log.bytes,log.digest
             FROM content_records AS records JOIN accept_log AS log ON log.seq=records.seq
             WHERE records.content=? AND records.seq<=? ORDER BY records.seq",
            &[
                SqlValue::Blob(content.0.to_vec()),
                blob_u64(through.unwrap_or(u64::MAX)),
            ],
        )?;
        if entries
            .iter()
            .any(|entry| entry.record.update().content_id != content)
        {
            return Err(Error::CorruptLog);
        }
        if !entries.is_empty() {
            self.content_known.insert(content, true);
        } else if through.is_none() {
            // The full history is empty, so a later append creates this Content.
            self.content_known.insert(content, false);
        }
        Ok(entries)
    }
    pub(super) fn accepted_high(&mut self) -> Result<u64, Error> {
        if let Some(high) = self.accepted_high {
            return Ok(high);
        }
        let high = self.high("accept_log")?;
        self.accepted_high = Some(high);
        Ok(high)
    }
    pub(super) fn accepted_page(&mut self, after: u64, high: u64) -> Result<Vec<LogEntry>, Error> {
        let mut entries = self.read_records(
            "SELECT seq,update_id,bytes,digest FROM accept_log
             WHERE seq>? AND seq<=? ORDER BY seq LIMIT ?",
            &[
                blob_u64(after),
                blob_u64(high),
                SqlValue::Int(MAX_PAGE_ENTRIES as i64),
            ],
        )?;
        // Keep the first record even if it exceeds the budget, matching the
        // native adapter; never send more than the page byte budget.
        let mut bytes = 0;
        let mut keep = 0;
        for entry in &entries {
            let length = entry.record.bytes().len();
            if length > MAX_RECORD_BYTES {
                return Err(Error::InvalidPage);
            }
            if keep > 0 && bytes + length > MAX_PAGE_RECORD_BYTES {
                break;
            }
            bytes += length;
            keep += 1;
        }
        entries.truncate(keep);
        Ok(entries)
    }
    pub(super) fn accepted_record(&mut self, id: UpdateId) -> Result<Option<Record>, Error> {
        let mut entries = self.read_records(
            "SELECT seq,update_id,bytes,digest FROM accept_log WHERE update_id=?",
            &[SqlValue::Blob(id.0.to_vec())],
        )?;
        Ok(entries.pop().map(|entry| entry.record))
    }
    pub(super) fn accepted_records(
        &mut self,
        ids: &[UpdateId],
    ) -> Result<Vec<Option<Record>>, Error> {
        // Keep the IN list well below SQLite's bound-parameter limit even if a
        // caller passes more IDs than one replication page.
        const CHUNK: usize = 64;
        let mut found: BTreeMap<UpdateId, Record> = BTreeMap::new();
        for chunk in ids.chunks(CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT seq,update_id,bytes,digest FROM accept_log WHERE update_id IN ({placeholders})"
            );
            let params: Vec<SqlValue> = chunk
                .iter()
                .map(|id| SqlValue::Blob(id.0.to_vec()))
                .collect();
            for entry in self.read_records(&sql, &params)? {
                found.insert(entry.record.update().update_id, entry.record);
            }
        }
        Ok(ids.iter().map(|id| found.get(id).cloned()).collect())
    }
    pub(super) fn accepted_sequence(&mut self, id: UpdateId) -> Result<Option<u64>, Error> {
        let mut rows = self
            .sql
            .query(
                "SELECT seq FROM accept_log WHERE update_id=?",
                &[SqlValue::Blob(id.0.to_vec())],
            )
            .map_err(host_error)?;
        rows.pop().map(|row| position(&row, 0)).transpose()
    }
    pub(super) fn accepted_count_after(&mut self, after: u64) -> Result<u64, Error> {
        let rows = self
            .sql
            .query(
                "SELECT COUNT(*) FROM accept_log WHERE seq>?",
                &[blob_u64(after)],
            )
            .map_err(host_error)?;
        match rows.first().and_then(|row| row.first()) {
            Some(SqlValue::Int(count)) if *count >= 0 => Ok(*count as u64),
            _ => Err(Error::CorruptLog),
        }
    }
    pub(super) fn append(&mut self, record: &Record) -> Result<u64, Error> {
        // Backfill must observe the log before this append's inserts, so a
        // missing counter cannot count the same record twice.
        self.ensure_stats()?;
        let content_id = record.update().content_id;
        let new_content = !self.content_exists(content_id)?;
        let sequence = self
            .accepted_high()?
            .checked_add(1)
            .ok_or(Error::CorruptLog)?;
        self.sql
            .execute(
                "INSERT INTO accept_log(seq,update_id,bytes,digest) VALUES(?,?,?,?)",
                &[
                    blob_u64(sequence),
                    SqlValue::Blob(record.update().update_id.0.to_vec()),
                    SqlValue::Blob(record.bytes().to_vec()),
                    SqlValue::Blob(record.digest().to_vec()),
                ],
            )
            .map_err(host_error)?;
        self.sql
            .execute(
                "INSERT INTO content_records(content,seq) VALUES(?,?)",
                &[SqlValue::Blob(content_id.0.to_vec()), blob_u64(sequence)],
            )
            .map_err(host_error)?;
        self.content_known.insert(content_id, true);
        self.record_append(new_content, record.bytes().len())?;
        self.accepted_high = Some(sequence);
        Ok(sequence)
    }
    pub(super) fn put_search_projection(
        &mut self,
        _snapshot: &ContentSnapshot,
    ) -> Result<(), Error> {
        // Peer-only replica: the search/subscription projection is not built.
        Ok(())
    }
}
