use super::codec::{host_error, value};
use crate::sql::{SqlTransaction, SqlValue};
use harmion_node::{Error, storage::Identity};

const SCHEMA: [&str; 16] = [
    "CREATE TABLE IF NOT EXISTS original_scans(peer BLOB PRIMARY KEY, pushing INTEGER NOT NULL, after_hash BLOB NOT NULL) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS original_incoming(sender BLOB NOT NULL, hash BLOB NOT NULL, part INTEGER NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(sender,part)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS original_chunks (hash BLOB NOT NULL, part INTEGER NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(hash, part)) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS accept_log (seq BLOB PRIMARY KEY, update_id BLOB NOT NULL UNIQUE, bytes BLOB NOT NULL, digest BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS content_records (content BLOB NOT NULL, seq BLOB NOT NULL, PRIMARY KEY(content,seq))",
    "CREATE TABLE IF NOT EXISTS peer_cursors (sender BLOB NOT NULL, epoch BLOB NOT NULL, through BLOB NOT NULL, PRIMARY KEY(sender,epoch))",
    "CREATE TABLE IF NOT EXISTS peers (node BLOB PRIMARY KEY, key_kind BLOB NOT NULL, key_bytes BLOB NOT NULL, endpoint TEXT NOT NULL, retired BLOB NOT NULL, UNIQUE(key_kind,key_bytes))",
    "CREATE TABLE IF NOT EXISTS identity_pins (node BLOB PRIMARY KEY, signing_key BLOB NOT NULL UNIQUE, key_kind BLOB NOT NULL, key_bytes BLOB NOT NULL, provenance_kind BLOB NOT NULL, provenance_id BLOB, UNIQUE(key_kind,key_bytes))",
    "CREATE TABLE IF NOT EXISTS membership_log (seq BLOB PRIMARY KEY, id BLOB NOT NULL UNIQUE, bytes BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS membership_cursors (sender BLOB NOT NULL, epoch BLOB NOT NULL, through BLOB NOT NULL, PRIMARY KEY(sender,epoch))",
    "CREATE TABLE IF NOT EXISTS membership_recovery_roots (id BLOB PRIMARY KEY, bytes BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS sync_observations (node BLOB PRIMARY KEY, value BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS sync_failures (node BLOB PRIMARY KEY, value BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS schema_marker (id INTEGER PRIMARY KEY CHECK(id=1))",
    "INSERT OR IGNORE INTO schema_marker VALUES(1)",
];

fn identity_bytes(identity: Identity) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(96);
    bytes.extend_from_slice(&identity.cluster.0);
    bytes.extend_from_slice(&identity.node.0);
    bytes.extend_from_slice(&identity.epoch.0);
    bytes
}

pub(super) fn initialize(sql: &mut dyn SqlTransaction, identity: Identity) -> Result<(), Error> {
    for statement in SCHEMA {
        sql.execute(statement, &[]).map_err(host_error)?;
    }
    let expected = identity_bytes(identity);
    let mut rows = sql
        .query("SELECT value FROM meta WHERE key='identity'", &[])
        .map_err(host_error)?;
    match rows.pop() {
        Some(row) => {
            if value(&row, 0)? != expected {
                return Err(Error::IdentityMismatch);
            }
        }
        None => {
            sql.execute(
                "INSERT INTO meta(key,value) VALUES('identity',?)",
                &[SqlValue::Blob(expected)],
            )
            .map_err(host_error)?;
        }
    }
    Ok(())
}
