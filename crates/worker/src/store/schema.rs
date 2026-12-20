use super::codec::{host_error, value};
use crate::sql::{SqlTransaction, SqlValue};
use harmion_node::{Error, storage::Identity};
use std::collections::BTreeSet;

/// Layout version stored in `meta.schema_version`. Bump this whenever `SCHEMA`
/// gains a table, so an existing Durable Object re-runs the idempotent
/// initializer instead of silently missing the new table.
const SCHEMA_VERSION: i64 = 1;
const VERSION_KEY: &str = "schema_version";
const IDENTITY_KEY: &str = "identity";

const SCHEMA: [&str; 17] = [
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
    // Challenge rows live in SQL so the challenge-store CAS is synchronous with
    // the node store. Owned by the DO adapter, created with the rest of the
    // schema so an unauthenticated request never runs DDL.
    "CREATE TABLE IF NOT EXISTS kv (k BLOB PRIMARY KEY, v BLOB NOT NULL)",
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

fn table_name(statement: &str) -> Option<&str> {
    statement
        .strip_prefix("CREATE TABLE IF NOT EXISTS ")?
        .split([' ', '('])
        .next()
}

/// Whether the durable schema is present, current and ours, checked without
/// creating or changing anything.
pub(super) enum State {
    /// Every required table exists at the current version and the identity is ours.
    Ready,
    /// Absent, behind, or missing a required table. The idempotent initializer
    /// creates or repairs it.
    Outdated,
}

/// Reads the durable schema version and identity without running DDL. A missing
/// or behind schema is a normal repair state; an existing schema with a
/// different identity fails closed.
pub(super) fn state(sql: &mut dyn SqlTransaction, identity: Identity) -> Result<State, Error> {
    let rows = sql
        .query("SELECT name FROM sqlite_master WHERE type='table'", &[])
        .map_err(host_error)?;
    let mut present = BTreeSet::new();
    for row in rows {
        if let Some(SqlValue::Text(name)) = row.first() {
            present.insert(name.clone());
        }
    }
    // A marker alone is not enough: a crash between the old DDL and a later
    // table left partially initialized databases behind.
    for statement in SCHEMA {
        if let Some(name) = table_name(statement)
            && !present.contains(name)
        {
            return Ok(State::Outdated);
        }
    }
    let mut rows = sql
        .query(
            "SELECT value FROM meta WHERE key=?",
            &[SqlValue::Text(IDENTITY_KEY.to_owned())],
        )
        .map_err(host_error)?;
    match rows.pop() {
        Some(row) => {
            if value(&row, 0)? != identity_bytes(identity) {
                return Err(Error::IdentityMismatch);
            }
        }
        // `meta` exists but carries no identity: the initializer inserts the
        // configured one, as the previous every-request open did.
        None => return Ok(State::Outdated),
    }
    let mut rows = sql
        .query(
            "SELECT value FROM meta WHERE key=?",
            &[SqlValue::Text(VERSION_KEY.to_owned())],
        )
        .map_err(host_error)?;
    let version = match rows.pop() {
        Some(row) => i64::from_be_bytes(value(&row, 0)?.try_into().map_err(|_| Error::CorruptLog)?),
        None => return Ok(State::Outdated),
    };
    if version < SCHEMA_VERSION {
        return Ok(State::Outdated);
    }
    Ok(State::Ready)
}

pub(super) fn initialize(sql: &mut dyn SqlTransaction, identity: Identity) -> Result<(), Error> {
    for statement in SCHEMA {
        sql.execute(statement, &[]).map_err(host_error)?;
    }
    let expected = identity_bytes(identity);
    let mut rows = sql
        .query(
            "SELECT value FROM meta WHERE key=?",
            &[SqlValue::Text(IDENTITY_KEY.to_owned())],
        )
        .map_err(host_error)?;
    match rows.pop() {
        Some(row) => {
            if value(&row, 0)? != expected {
                return Err(Error::IdentityMismatch);
            }
        }
        None => {
            sql.execute(
                "INSERT INTO meta(key,value) VALUES(?,?)",
                &[
                    SqlValue::Text(IDENTITY_KEY.to_owned()),
                    SqlValue::Blob(expected),
                ],
            )
            .map_err(host_error)?;
        }
    }
    sql.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)",
        &[
            SqlValue::Text(VERSION_KEY.to_owned()),
            SqlValue::Blob(SCHEMA_VERSION.to_be_bytes().to_vec()),
        ],
    )
    .map_err(host_error)?;
    Ok(())
}
