//! Native SQLite adapter for the node transaction port.

mod adapter;
mod attachments;
mod challenge;
mod changes;
mod oauth;
mod query;
mod query_session;
mod search;
mod startup;
mod sync_status;

use harmion_domain::{ClusterId, ContentId, ContentSnapshot, NodeId, UpdateId};
use harmion_node::identity::{KnownIdentity, Provenance};
use harmion_node::membership::{Peer, PeerKey};
use harmion_node::storage::{OriginalScan, OriginalStream};
use harmion_node::{
    Error,
    access::{App, Filter, Grants},
    application::{RequestResult, TokenPurpose, TokenState},
    owner::{OwnerAudit, OwnerChallenge, OwnerCredential, OwnerPolicy},
    query::{QueryPosition, QueryRevision},
    search::SearchQuery,
    storage::{ChangeWindow, ContentChange, Identity, Store, Transaction},
};
use harmion_protocol::connect::{ConnectionId, ConnectionStatus};
use harmion_protocol::interpreter::{ProviderId, ProviderStatus};
use harmion_protocol::membership::Certificate;
use harmion_protocol::{
    AppId, EditToken, LogEntry, LogEpoch, Record, RequestId,
    query::{Condition, QueryCursor},
};
use ring::rand::SecureRandom;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{collections::BTreeSet, path::Path, time::Duration};

/// Replay receipts retain the exact request body for 30 days. Cap their total
/// bytes so a high-frequency writer cannot grow the database without bound.
const MAX_REQUEST_RECEIPT_BYTES: i64 = 64 * 1024 * 1024;

fn db(e: rusqlite::Error) -> Error {
    Error::Storage(e.to_string())
}

fn wall_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_micros() as i64)
        .unwrap_or(0)
}

/// Consistent online SQLite snapshot for the node backup path.
///
/// `VACUUM INTO` reads under SQLite locking and writes a standalone database;
/// the daemon may keep running. The destination must not exist.
fn ensure_edit_token_key(tx: &rusqlite::Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS edit_token_key (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            key BLOB NOT NULL CHECK(length(key)=32));",
    )
    .map_err(db)?;
    let key: Option<Vec<u8>> = tx
        .query_row(
            "SELECT key FROM edit_token_key WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)?;
    if key
        .as_ref()
        .is_some_and(|key| key.len() == 32 && key.iter().any(|byte| *byte != 0))
    {
        return Ok(());
    }
    let mut key = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| Error::Storage("edit token key entropy unavailable".into()))?;
    tx.execute(
        "INSERT OR REPLACE INTO edit_token_key(singleton,key) VALUES(1,?1)",
        [&key[..]],
    )
    .map_err(db)?;
    Ok(())
}

pub fn snapshot_database(source: &Path, destination: &Path) -> Result<(), Error> {
    let connection = Connection::open(source).map_err(db)?;
    let escaped = destination.to_string_lossy().replace('\'', "''");
    connection
        .execute_batch(&format!("VACUUM INTO '{escaped}'"))
        .map_err(db)?;
    // A snapshot is not a runnable node, and restore re-keys anyway. Do not
    // leave the seal key in a backup that may leave the host.
    let snapshot = Connection::open(destination).map_err(db)?;
    snapshot
        .execute_batch(
            "DROP TABLE IF EXISTS edit_token_key;
             DROP TABLE IF EXISTS search_cursors;
             DROP TABLE IF EXISTS search_results;
             DROP TABLE IF EXISTS search_sessions;
             DROP TABLE IF EXISTS query_cursors;
             DROP TABLE IF EXISTS query_basis;
             DROP TABLE IF EXISTS query_sessions;
             DROP TABLE IF EXISTS search_field_grams;
             DROP TABLE IF EXISTS search_fields;
             DROP TABLE IF EXISTS search_index_meta;
             DROP TABLE IF EXISTS search_bodies;",
        )
        .map_err(db)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| Error::Storage(error.to_string()))?;
    }
    Ok(())
}

fn fixed(bytes: Vec<u8>) -> Result<[u8; 32], Error> {
    bytes.try_into().map_err(|_| Error::CorruptLog)
}

fn stored_patterns(text: &str) -> Result<Vec<String>, Error> {
    serde_json::from_str(text).map_err(|_| Error::CorruptLog)
}

type OwnerCredentialRow = (Vec<u8>, i64, String, String, String, i64, Option<i64>, bool);
type OwnerChallengeRow = (
    Vec<u8>,
    Vec<u8>,
    Option<Vec<u8>>,
    String,
    Option<Vec<u8>>,
    Vec<u8>,
    i64,
    i64,
    Option<i64>,
);
type OwnerAuditRow = (
    i64,
    i64,
    String,
    String,
    Option<Vec<u8>>,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    String,
    Vec<u8>,
    Vec<u8>,
);

struct InterpreterRow {
    provider: Vec<u8>,
    app: Vec<u8>,
    name: String,
    contract_version: i64,
    manifest: Vec<u8>,
    status: i64,
    created_at: i64,
    approved_at: Option<i64>,
}
struct ConnectionRow {
    id: Vec<u8>,
    secret_verifier: Vec<u8>,
    name: String,
    redirect: String,
    web_origin: Option<String>,
    client: Option<Vec<u8>>,
    challenge: Vec<u8>,
    state: String,
    grants: String,
    provider_manifest: Option<Vec<u8>>,
    provider_replace: bool,
    status: i64,
    created_at: i64,
    expires_at: i64,
    approved_at: Option<i64>,
    completed_at: Option<i64>,
    app: Option<Vec<u8>>,
    provider: Option<Vec<u8>>,
    providers: String,
}
fn connection_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionRow> {
    Ok(ConnectionRow {
        id: row.get(0)?,
        secret_verifier: row.get(1)?,
        name: row.get(2)?,
        redirect: row.get(3)?,
        web_origin: row.get(4)?,
        client: row.get(5)?,
        challenge: row.get(6)?,
        state: row.get(7)?,
        grants: row.get(8)?,
        provider_manifest: row.get(9)?,
        provider_replace: row.get(10)?,
        status: row.get(11)?,
        created_at: row.get(12)?,
        expires_at: row.get(13)?,
        approved_at: row.get(14)?,
        completed_at: row.get(15)?,
        app: row.get(16)?,
        provider: row.get(17)?,
        providers: row.get(18)?,
    })
}
fn connection_from(row: ConnectionRow) -> Result<harmion_node::connect::ConnectionRequest, Error> {
    let grants: harmion_protocol::GrantSpec =
        serde_json::from_str(&row.grants).map_err(|_| Error::CorruptLog)?;
    let provider_ids: Vec<ProviderId> =
        serde_json::from_str(&row.providers).map_err(|_| Error::CorruptLog)?;
    Ok(harmion_node::connect::ConnectionRequest {
        id: ConnectionId(fixed(row.id)?),
        secret_verifier: fixed(row.secret_verifier)?,
        name: row.name,
        redirect: row.redirect,
        web_origin: row.web_origin,
        client: row.client.map(fixed).transpose()?.map(AppId),
        challenge: fixed(row.challenge)?,
        state: row.state,
        grants: grants.into(),
        provider_manifest: row.provider_manifest,
        provider_replace: row.provider_replace,
        status: ConnectionStatus::from_storage(row.status).ok_or(Error::CorruptLog)?,
        created_at: row.created_at,
        expires_at: row.expires_at,
        approved_at: row.approved_at,
        completed_at: row.completed_at,
        app: row.app.map(fixed).transpose()?.map(AppId),
        provider_id: row.provider.map(fixed).transpose()?.map(ProviderId),
        provider_ids,
    })
}
fn interpreter_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InterpreterRow> {
    Ok(InterpreterRow {
        provider: row.get(0)?,
        app: row.get(1)?,
        name: row.get(2)?,
        contract_version: row.get(3)?,
        manifest: row.get(4)?,
        status: row.get(5)?,
        created_at: row.get(6)?,
        approved_at: row.get(7)?,
    })
}
fn interpreter_from(row: InterpreterRow) -> Result<harmion_node::interpreter::Registration, Error> {
    Ok(harmion_node::interpreter::Registration {
        provider: ProviderId(fixed(row.provider)?),
        app: AppId(fixed(row.app)?),
        name: row.name,
        contract_version: row
            .contract_version
            .try_into()
            .map_err(|_| Error::CorruptLog)?,
        manifest: row.manifest,
        status: ProviderStatus::from_storage(row.status).ok_or(Error::CorruptLog)?,
        created_at: row.created_at,
        approved_at: row.approved_at,
    })
}
fn seq(value: u64) -> Result<i64, Error> {
    value.try_into().map_err(|_| Error::InvalidPage)
}

fn verify_identity(sql: &Connection, identity: Identity) -> Result<(), Error> {
    let (cluster, node, epoch) = sql
        .query_row(
            "SELECT cluster,node,epoch FROM identity WHERE singleton=1",
            [],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .map_err(db)?;
    let stored = Identity {
        cluster: ClusterId(fixed(cluster)?),
        node: NodeId(fixed(node)?),
        epoch: LogEpoch(fixed(epoch)?),
    };
    if stored != identity {
        return Err(Error::IdentityMismatch);
    }
    Ok(())
}

pub struct SqliteStore {
    connection: Connection,
    identity: Identity,
    auth_clock: harmion_node::https_peer::AuthClock,
}

/// A partial or simulated upgrade can already carry the retention column.
/// Table and column names here are fixed literals, never user input.
fn has_column(tx: &rusqlite::Transaction<'_>, table: &str, column: &str) -> Result<bool, Error> {
    let mut statement = tx
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(db)?;
    let mut rows = statement.query([]).map_err(db)?;
    while let Some(row) = rows.next().map_err(db)? {
        let name: String = row.get(1).map_err(db)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Normalize one v25 `Grants` JSON blob in `connection_requests` to the v26
/// pattern representation. Returns `None` when the row cannot be understood
/// and is safe to prune.
fn normalize_connection_grants(text: &str) -> Option<String> {
    if let Ok(spec) = serde_json::from_str::<harmion_protocol::GrantSpec>(text) {
        return serde_json::to_string(&spec).ok();
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let read = object
        .get("read")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let write = object
        .get("write")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let call = object
        .get("call")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let provide = object
        .get("provide")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let names: BTreeSet<String> = object
        .get("provide_names")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(ToOwned::to_owned))
                .filter(|name| harmion_protocol::interpreter::validate_provider_name(name).is_ok())
                .collect()
        })
        .unwrap_or_default();
    // v1 treated an empty `provide_names` as "any name". v2 treats `*` as a
    // standing delegation, so the migration must fail closed instead of
    // widening the old grant.
    let provide_patterns: Vec<String> = if provide {
        names.into_iter().collect()
    } else {
        Vec::new()
    };
    let call_patterns = if call {
        vec!["*".to_owned()]
    } else {
        Vec::new()
    };
    let value = serde_json::json!({
        "read": read,
        "write": write,
        "provide_patterns": provide_patterns,
        "call_patterns": call_patterns,
    });
    let spec: harmion_protocol::GrantSpec = serde_json::from_value(value).ok()?;
    serde_json::to_string(&spec).ok()
}

/// Normalize one legacy v1 provider name into the v2 hierarchy grammar.
fn legacy_provider_name(name: &str) -> String {
    if harmion_protocol::interpreter::validate_provider_name(name).is_ok() {
        return name.to_owned();
    }
    let mut sanitized = String::with_capacity(name.len());
    for ch in name.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '.' | '_' | '-')
        {
            sanitized.push(lower);
        } else {
            sanitized.push('-');
        }
    }
    let sanitized =
        sanitized.trim_start_matches(|ch: char| !(ch.is_ascii_lowercase() || ch.is_ascii_digit()));
    let mut segment = if sanitized.is_empty() {
        "provider".to_owned()
    } else {
        sanitized.to_owned()
    };
    const PREFIX: &str = "legacy/";
    let max_segment = harmion_protocol::interpreter::MAX_NAME_BYTES.saturating_sub(PREFIX.len());
    if segment.len() > max_segment {
        segment.truncate(max_segment);
    }
    format!("{PREFIX}{segment}")
}

/// Minimal valid v2 manifest stored for a legacy v1 history row.
fn legacy_provider_placeholder(name: &str) -> Result<Vec<u8>, Error> {
    let value = serde_json::json!({
        "contract_version": 2,
        "name": name,
        "title": "Legacy v1 provider",
        "description": "Migrated from Interpreter v1 (superseded)",
        "reads": [],
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"},
    });
    let bytes = serde_json::to_vec(&value).map_err(|_| Error::CorruptLog)?;
    harmion_protocol::interpreter::decode_manifest(&bytes).map_err(|_| Error::CorruptLog)?;
    Ok(bytes)
}

struct LegacyInterpreterRow {
    provider_id: Vec<u8>,
    app_id: Vec<u8>,
    name: String,
    manifest: Vec<u8>,
    created_at: i64,
    approved_at: Option<i64>,
}

/// v26 migrations (contract `interpreter-v2.md` §9):
/// 1. Persist `provide_patterns` / `call_patterns` on `apps` as JSON arrays,
///    converting the legacy boolean/name columns once.
/// 2. Rebuild `interpreters` with the five states, replacing the old
///    `UNIQUE(app_id, name)` with a partial unique index over active rows.
///    Existing v1 `approved` / `pending` rows become `superseded` without
///    creating `revoked` tombstones.
/// 3. Create the minimal `interpreter_audit` table.
/// 4. Normalize or prune legacy `connection_requests` rows so reads never
///    fail with `CorruptLog`.
fn migrate_v26(tx: &rusqlite::Transaction<'_>) -> Result<(), Error> {
    let add_provide = !has_column(tx, "apps", "provide_patterns")?;
    let add_call = !has_column(tx, "apps", "call_patterns")?;
    if add_provide {
        tx.execute_batch(
            "ALTER TABLE apps ADD COLUMN provide_patterns TEXT NOT NULL DEFAULT '[]';",
        )
        .map_err(db)?;
    }
    if add_call {
        tx.execute_batch("ALTER TABLE apps ADD COLUMN call_patterns TEXT NOT NULL DEFAULT '[]';")
            .map_err(db)?;
    }
    let has_legacy_flags = has_column(tx, "apps", "call")?
        && has_column(tx, "apps", "provide")?
        && has_column(tx, "apps", "manage_apps")?
        && has_column(tx, "apps", "manage_nodes")?;
    if has_legacy_flags {
        let rows: Vec<(Vec<u8>, bool, bool, bool, bool)> = {
            let mut statement = tx
                .prepare(
                    "SELECT app_id,call,provide,manage_apps,manage_nodes FROM apps ORDER BY app_id",
                )
                .map_err(db)?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                })
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?
        };
        for (app_id, call, provide, manage_apps, manage_nodes) in rows {
            // The reserved owner placeholder row is not an App credential.
            if app_id == harmion_node::access::OWNER_APP_ID.0 {
                continue;
            }
            // A row carrying either retired management flag is a legacy
            // bootstrap administrator. Revoke it in the migration itself so
            // startup never has to guess from the v2 grant shape.
            if manage_apps || manage_nodes {
                tx.execute(
                    "UPDATE apps SET revoked=1,read_all=NULL,write_all=NULL,
                         provide_patterns='[]',call_patterns='[]'
                     WHERE app_id=?1",
                    params![app_id],
                )
                .map_err(db)?;
                tx.execute("DELETE FROM app_kinds WHERE app_id=?1", params![app_id])
                    .map_err(db)?;
                tx.execute("DELETE FROM oauth_families WHERE app=?1", params![app_id])
                    .map_err(db)?;
                tx.execute("DELETE FROM oauth_codes WHERE app=?1", params![app_id])
                    .map_err(db)?;
                tx.execute(
                    "UPDATE interpreters SET status=2 WHERE app_id=?1",
                    params![app_id],
                )
                .map_err(db)?;
                continue;
            }
            let provide_patterns: Vec<String> = if provide {
                let names: Vec<String> = {
                    let mut statement = tx
                        .prepare("SELECT name FROM app_provide_names WHERE app_id=?1 ORDER BY name")
                        .map_err(db)?;
                    statement
                        .query_map([&app_id], |row| row.get::<_, String>(0))
                        .map_err(db)?
                        .collect::<Result<_, _>>()
                        .map_err(db)?
                };
                // Empty `provide_names` was "any name" in v1; fail closed to
                // the empty pattern set instead of promoting it to `*`.
                names
                    .into_iter()
                    .filter(|name| {
                        harmion_protocol::interpreter::validate_provider_name(name).is_ok()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let call_patterns = if call {
                vec!["*".to_owned()]
            } else {
                Vec::new()
            };
            let provide_text =
                serde_json::to_string(&provide_patterns).map_err(|_| Error::CorruptLog)?;
            let call_text = serde_json::to_string(&call_patterns).map_err(|_| Error::CorruptLog)?;
            tx.execute(
                "UPDATE apps SET provide_patterns=?2, call_patterns=?3 WHERE app_id=?1",
                params![app_id, provide_text, call_text],
            )
            .map_err(db)?;
        }
    }
    // The v2 grant representation replaces the legacy boolean flags and the
    // provide-name table. Drop them so every read and write uses only
    // provide_patterns / call_patterns.
    for column in ["call", "provide", "manage_apps", "manage_nodes"] {
        if has_column(tx, "apps", column)? {
            tx.execute_batch(&format!("ALTER TABLE apps DROP COLUMN {column};"))
                .map_err(db)?;
        }
    }
    tx.execute_batch("DROP TABLE IF EXISTS app_provide_names;")
        .map_err(db)?;

    let interpreter_sql: Option<String> = tx
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='interpreters'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)?;
    let rebuild_interpreters = interpreter_sql
        .as_deref()
        .is_none_or(|sql| !sql.contains("status IN (0,1,2,3,4)"));
    if rebuild_interpreters {
        let legacy_rows: Vec<LegacyInterpreterRow> = if interpreter_sql.is_some() {
            let mut statement = tx
                .prepare(
                    "SELECT provider_id,app_id,name,manifest,created_at,approved_at
                     FROM interpreters ORDER BY created_at,provider_id",
                )
                .map_err(db)?;
            statement
                .query_map([], |row| {
                    Ok(LegacyInterpreterRow {
                        provider_id: row.get(0)?,
                        app_id: row.get(1)?,
                        name: row.get(2)?,
                        manifest: row.get(3)?,
                        created_at: row.get(4)?,
                        approved_at: row.get(5)?,
                    })
                })
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?
        } else {
            Vec::new()
        };
        tx.execute_batch(
            "DROP TABLE IF EXISTS interpreters_v26;
             CREATE TABLE interpreters_v26 (
                 provider_id BLOB PRIMARY KEY CHECK(length(provider_id)=32),
                 app_id BLOB NOT NULL REFERENCES apps(app_id),
                 name TEXT NOT NULL,
                 contract_version INTEGER NOT NULL,
                 manifest BLOB NOT NULL,
                 status INTEGER NOT NULL CHECK(status IN (0,1,2,3,4)),
                 created_at INTEGER NOT NULL,
                 approved_at INTEGER,
                 CHECK(status != 1 OR approved_at IS NOT NULL));",
        )
        .map_err(db)?;
        for row in legacy_rows {
            let LegacyInterpreterRow {
                provider_id,
                app_id,
                name,
                manifest,
                created_at,
                approved_at,
            } = row;
            // Old v1 manifests carry fields such as `default_query` that the
            // v2 decoder rejects. Replace them with the minimal v2 placeholder
            // so `list` / `describe` keep decoding history after migration.
            let (name, contract_version, manifest) =
                match harmion_protocol::interpreter::decode_manifest(&manifest) {
                    Ok((decoded, _)) if decoded.name == name => {
                        let contract_version = decoded.contract_version;
                        (name, contract_version, manifest)
                    }
                    _ => {
                        let normalized = legacy_provider_name(&name);
                        let placeholder = legacy_provider_placeholder(&normalized)?;
                        (
                            normalized,
                            harmion_protocol::interpreter::CONTRACT_VERSION,
                            placeholder,
                        )
                    }
                };
            tx.execute(
                "INSERT INTO interpreters_v26
                     (provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at)
                 VALUES(?1,?2,?3,?4,?5,2,?6,?7)",
                params![
                    provider_id,
                    app_id,
                    name,
                    contract_version,
                    manifest,
                    created_at,
                    approved_at
                ],
            )
            .map_err(db)?;
        }
        if interpreter_sql.is_some() {
            tx.execute_batch("DROP TABLE interpreters;").map_err(db)?;
        }
        tx.execute_batch("ALTER TABLE interpreters_v26 RENAME TO interpreters;")
            .map_err(db)?;
    }
    tx.execute_batch(
        "DROP INDEX IF EXISTS interpreters_approved_name;
         CREATE UNIQUE INDEX IF NOT EXISTS interpreters_active_app_name
             ON interpreters(app_id,name) WHERE status IN (0,1);
         CREATE UNIQUE INDEX IF NOT EXISTS interpreters_approved_name
             ON interpreters(name) WHERE status=1;",
    )
    .map_err(db)?;

    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS interpreter_audit (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            caller_app_id BLOB NOT NULL CHECK(length(caller_app_id)=32),
            provider_id BLOB NOT NULL CHECK(length(provider_id)=32),
            name TEXT NOT NULL,
            owner_app_id BLOB NOT NULL CHECK(length(owner_app_id)=32),
            manifest_digest TEXT NOT NULL,
            invocation_id BLOB NOT NULL CHECK(length(invocation_id)=32),
            status TEXT NOT NULL,
            duration_ms INTEGER NOT NULL CHECK(duration_ms>=0));",
    )
    .map_err(db)?;

    let connection_rows: Vec<(Vec<u8>, String, Option<Vec<u8>>)> = {
        let mut statement = tx
            .prepare("SELECT id,grants,provider_manifest FROM connection_requests")
            .map_err(db)?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            })
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?
    };
    let mut prune = Vec::new();
    let mut updates = Vec::new();
    for (id, grants, manifest) in connection_rows {
        let Some(normalized) = normalize_connection_grants(&grants) else {
            prune.push(id);
            continue;
        };
        if let Some(bytes) = manifest
            && serde_json::from_slice::<Vec<harmion_protocol::interpreter::ProviderManifest>>(
                &bytes,
            )
            .is_err()
        {
            prune.push(id);
            continue;
        }
        if normalized != grants {
            updates.push((id, normalized));
        }
    }
    for id in prune {
        tx.execute("DELETE FROM connection_requests WHERE id=?1", params![id])
            .map_err(db)?;
    }
    for (id, grants) in updates {
        tx.execute(
            "UPDATE connection_requests SET grants=?2 WHERE id=?1",
            params![id, grants],
        )
        .map_err(db)?;
    }
    Ok(())
}

/// Allow `key_kind` 2 (signed HTTPS) in the routing projection. SQLite cannot
/// change a CHECK in place, and the sync-status tables carry a foreign key to
/// `peers`, so the documented 12-step rebuild must run with foreign-key
/// enforcement off, i.e. outside the schema transaction. It is idempotent: it
/// only rebuilds a v4+ `peers` table whose CHECK still excludes kind 2.
fn widen_peer_keys(connection: &mut Connection) -> Result<(), Error> {
    let sql: Option<String> = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='peers'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(db)?;
    let Some(sql) = sql else {
        return Ok(());
    };
    // A pre-v4 table has no key_kind; the v4 migration creates the widened form.
    if !sql.contains("key_kind") || sql.contains("key_kind IN (0,1,2)") {
        return Ok(());
    }
    connection
        .execute_batch("PRAGMA foreign_keys=OFF;")
        .map_err(db)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    tx.execute_batch(
        "CREATE TABLE peers_widened (node BLOB PRIMARY KEY CHECK(length(node)=32),
            key_kind INTEGER NOT NULL CHECK(key_kind IN (0,1,2)), key_bytes BLOB NOT NULL,
            endpoint TEXT NOT NULL, retired INTEGER NOT NULL CHECK(retired IN (0,1)),
            UNIQUE(key_kind,key_bytes), CHECK(key_kind=0 OR length(key_bytes)=32));
        INSERT INTO peers_widened SELECT node,key_kind,key_bytes,endpoint,retired FROM peers;
        DROP TABLE peers;
        ALTER TABLE peers_widened RENAME TO peers;",
    )
    .map_err(db)?;
    tx.commit().map_err(db)?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(db)?;
    Ok(())
}

impl SqliteStore {
    /// Host supplies cryptographically random IDs for a new DB and the same IDs
    /// when reopening. Existing metadata is never silently replaced.
    pub fn open(path: impl AsRef<Path>, identity: Identity) -> Result<Self, Error> {
        let mut connection = Connection::open(path).map_err(db)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(db)?;
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
            )
            .map_err(db)?;
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db)?;
        if !(0..=26).contains(&version) {
            return Err(Error::Storage(format!(
                "unsupported schema version {version}"
            )));
        }
        if version < 11 {
            widen_peer_keys(&mut connection)?;
        }
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        // The legacy trigram body index was superseded by the standard search
        // index. Drop it unconditionally so backups and old databases do not
        // keep maintaining unused full-text data.
        tx.execute_batch("DROP TABLE IF EXISTS search_bodies;")
            .map_err(db)?;
        if version < 25 {
            // Search tables are derived and their shape may predate the current
            // index. Drop them before earlier migrations run projections.
            search::drop_tables(&tx)?;
        }
        if version == 0 {
            tx.execute_batch("
                CREATE TABLE identity (singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    cluster BLOB NOT NULL CHECK(length(cluster)=32), node BLOB NOT NULL CHECK(length(node)=32),
                    epoch BLOB NOT NULL CHECK(length(epoch)=32));
                CREATE TABLE accept_log (seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    update_id BLOB NOT NULL UNIQUE CHECK(length(update_id)=32),
                    bytes BLOB NOT NULL, digest BLOB NOT NULL CHECK(length(digest)=32));
                CREATE TABLE peer_cursors (sender BLOB NOT NULL CHECK(length(sender)=32),
                    epoch BLOB NOT NULL CHECK(length(epoch)=32), through INTEGER NOT NULL CHECK(through>=0),
                    PRIMARY KEY(sender,epoch));
                PRAGMA user_version=1;
            ").map_err(db)?;
            tx.execute(
                "INSERT INTO identity VALUES(1,?1,?2,?3)",
                params![identity.cluster.0, identity.node.0, identity.epoch.0],
            )
            .map_err(db)?;
        }
        if version < 2 {
            tx.execute_batch("
                CREATE TABLE apps (app_id BLOB PRIMARY KEY CHECK(length(app_id)=32),
                    verifier BLOB UNIQUE NOT NULL CHECK(length(verifier)=32), expires_at INTEGER NOT NULL,
                    revoked INTEGER NOT NULL CHECK(revoked IN (0,1)),
                    read_all INTEGER CHECK(read_all IN (0,1)), write_all INTEGER CHECK(write_all IN (0,1)),
                    manage_apps INTEGER NOT NULL CHECK(manage_apps IN (0,1)),
                    manage_nodes INTEGER NOT NULL CHECK(manage_nodes IN (0,1)));
                CREATE TABLE app_kinds (app_id BLOB NOT NULL REFERENCES apps(app_id),
                    permission INTEGER NOT NULL CHECK(permission IN (0,1)), kind TEXT NOT NULL,
                    PRIMARY KEY(app_id,permission,kind));
                CREATE TABLE edit_tokens (token BLOB PRIMARY KEY CHECK(length(token)=32),
                    content BLOB NOT NULL CHECK(length(content)=32),
                    purpose INTEGER NOT NULL CHECK(purpose IN (0,1,2)));
                CREATE TABLE token_basis (token BLOB NOT NULL REFERENCES edit_tokens(token),
                    update_id BLOB NOT NULL REFERENCES accept_log(update_id), PRIMARY KEY(token,update_id));
                CREATE TABLE request_results (app_id BLOB NOT NULL REFERENCES apps(app_id),
                    request_id BLOB NOT NULL CHECK(length(request_id)=32), request BLOB NOT NULL,
                    update_id BLOB NOT NULL REFERENCES accept_log(update_id),
                    snapshot_token BLOB NOT NULL REFERENCES edit_tokens(token),
                    return_view INTEGER NOT NULL CHECK(return_view IN (0,1)),
                    PRIMARY KEY(app_id,request_id));
                PRAGMA user_version=2;
            ").map_err(db)?;
        }
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE peers (node BLOB PRIMARY KEY CHECK(length(node)=32),
                certificate BLOB NOT NULL UNIQUE, endpoint TEXT NOT NULL,
                retired INTEGER NOT NULL CHECK(retired IN (0,1))); PRAGMA user_version=3;",
            )
            .map_err(db)?;
        }
        if version < 4 {
            tx.execute_batch(
                "ALTER TABLE peers RENAME TO peers_v3;
                CREATE TABLE peers (node BLOB PRIMARY KEY CHECK(length(node)=32),
                    key_kind INTEGER NOT NULL CHECK(key_kind IN (0,1,2)), key_bytes BLOB NOT NULL,
                    endpoint TEXT NOT NULL, retired INTEGER NOT NULL CHECK(retired IN (0,1)),
                    UNIQUE(key_kind,key_bytes), CHECK(key_kind=0 OR length(key_bytes)=32));
                INSERT INTO peers SELECT node,0,certificate,endpoint,retired FROM peers_v3;
                DROP TABLE peers_v3; PRAGMA user_version=4;",
            )
            .map_err(db)?;
        }
        if version < 5 {
            tx.execute_batch("CREATE TABLE membership_root (singleton INTEGER PRIMARY KEY CHECK(singleton=1), bytes BLOB NOT NULL);
                CREATE TABLE membership_log (seq INTEGER PRIMARY KEY AUTOINCREMENT, id BLOB NOT NULL UNIQUE CHECK(length(id)=32), bytes BLOB NOT NULL);
                CREATE TABLE membership_cursors (sender BLOB NOT NULL CHECK(length(sender)=32), epoch BLOB NOT NULL CHECK(length(epoch)=32), through INTEGER NOT NULL CHECK(through>=0), PRIMARY KEY(sender,epoch));
                CREATE TABLE membership_recovery_roots (id BLOB PRIMARY KEY CHECK(length(id)=32), bytes BLOB NOT NULL);
                CREATE TABLE membership_identity (singleton INTEGER PRIMARY KEY CHECK(singleton=1), bytes BLOB NOT NULL);
                PRAGMA user_version=5;").map_err(db)?;
        }
        verify_identity(&tx, identity)?;
        if version < 8 {
            changes::initialize(&tx)?;
        }
        if version < 9 {
            oauth::initialize(&tx)?;
            tx.pragma_update(None, "user_version", 9).map_err(db)?;
        }
        if version < 10 {
            sync_status::initialize(&tx)?;
            tx.pragma_update(None, "user_version", 10).map_err(db)?;
        }
        if version < 11 {
            // Authentication identity pins are durable and independent of current
            // membership grants. key_kind 2 (signed HTTPS) is the HMC v2 binding.
            // A pin is never rewritten and a key is never reused for another node.
            tx.execute_batch(
                "CREATE TABLE identity_pins (
                    node BLOB PRIMARY KEY CHECK(length(node)=32),
                    signing_key BLOB NOT NULL UNIQUE CHECK(length(signing_key)=32),
                    key_kind INTEGER NOT NULL CHECK(key_kind IN (0,1,2)),
                    key_bytes BLOB NOT NULL,
                    provenance_kind INTEGER NOT NULL CHECK(provenance_kind IN (0,1,2,3)),
                    provenance_id BLOB,
                    CHECK((provenance_kind=2 AND provenance_id IS NOT NULL AND length(provenance_id)=32)
                       OR (provenance_kind IN (0,1,3) AND provenance_id IS NULL)),
                    UNIQUE(key_kind,key_bytes));
                PRAGMA user_version=11;",
            )
            .map_err(db)?;
        }
        if version < 12 {
            challenge::initialize(&tx)?;
        }
        if version < 13 {
            // Retention metadata. Existing rows keep 0 and are grandfathered;
            // only newly created tokens/receipts are reclaimed after 30 days.
            if !has_column(&tx, "edit_tokens", "created_at")? {
                tx.execute_batch(
                    "ALTER TABLE edit_tokens ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;",
                )
                .map_err(db)?;
            }
            if !has_column(&tx, "request_results", "created_at")? {
                tx.execute_batch(
                    "ALTER TABLE request_results ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;",
                )
                .map_err(db)?;
            }
            tx.pragma_update(None, "user_version", 13).map_err(db)?;
        }
        if version < 14 {
            // Interpreter is a local-App capability. Peer-only hosts leave these
            // columns false and do not implement the registry methods.
            if !has_column(&tx, "apps", "call")? {
                tx.execute_batch("ALTER TABLE apps ADD COLUMN call INTEGER NOT NULL DEFAULT 0;")
                    .map_err(db)?;
            }
            if !has_column(&tx, "apps", "provide")? {
                tx.execute_batch("ALTER TABLE apps ADD COLUMN provide INTEGER NOT NULL DEFAULT 0;")
                    .map_err(db)?;
            }
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS interpreters (
                    provider_id BLOB PRIMARY KEY CHECK(length(provider_id)=32),
                    app_id BLOB NOT NULL REFERENCES apps(app_id),
                    name TEXT NOT NULL,
                    contract_version INTEGER NOT NULL,
                    manifest BLOB NOT NULL,
                    status INTEGER NOT NULL CHECK(status IN (0,1,2)),
                    created_at INTEGER NOT NULL,
                    approved_at INTEGER,
                    CHECK(status != 1 OR approved_at IS NOT NULL),
                    UNIQUE(app_id, name));
                CREATE UNIQUE INDEX IF NOT EXISTS interpreters_approved_name
                    ON interpreters(name) WHERE status=1;
                PRAGMA user_version=14;",
            )
            .map_err(db)?;
        }
        if version < 15 {
            // OAuth `provide:NAME` pre-approvals are local App grants, not
            // replicated membership or Interpreter state.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_provide_names (
                    app_id BLOB NOT NULL REFERENCES apps(app_id) ON DELETE CASCADE,
                    name TEXT NOT NULL,
                    PRIMARY KEY(app_id, name));
                PRAGMA user_version=15;",
            )
            .map_err(db)?;
        }
        if version < 16 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS connection_requests (
                    id BLOB PRIMARY KEY CHECK(length(id)=32),
                    secret_verifier BLOB NOT NULL CHECK(length(secret_verifier)=32),
                    name TEXT NOT NULL,
                    redirect TEXT NOT NULL,
                    web_origin TEXT,
                    client BLOB CHECK(client IS NULL OR length(client)=32),
                    challenge BLOB NOT NULL CHECK(length(challenge)=32),
                    state TEXT NOT NULL,
                    grants TEXT NOT NULL,
                    provider_manifest BLOB,
                    provider_replace INTEGER NOT NULL CHECK(provider_replace IN (0,1)),
                    status INTEGER NOT NULL CHECK(status IN (0,1,2,3,4)),
                    created_at INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    approved_at INTEGER,
                    completed_at INTEGER,
                    app BLOB CHECK(app IS NULL OR length(app)=32),
                    provider BLOB CHECK(provider IS NULL OR length(provider)=32));
                CREATE INDEX IF NOT EXISTS connection_requests_expiry
                    ON connection_requests(expires_at);
                PRAGMA user_version=16;",
            )
            .map_err(db)?;
        }
        if version < 17 {
            // Owner approvals are node-local. Existing nodes keep enforce=0 and
            // continue to work until the host runs the offline enrollment.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS owner_credentials (
                    id BLOB PRIMARY KEY CHECK(length(id)=32),
                    mechanism INTEGER NOT NULL CHECK(mechanism=1),
                    public_key TEXT NOT NULL,
                    fingerprint TEXT NOT NULL,
                    label TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    last_used_at INTEGER,
                    revoked INTEGER NOT NULL CHECK(revoked IN (0,1)));
                CREATE TABLE IF NOT EXISTS owner_policy (
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    enforce INTEGER NOT NULL CHECK(enforce IN (0,1)),
                    recovery_hash BLOB CHECK(recovery_hash IS NULL OR length(recovery_hash)=32),
                    updated_at INTEGER NOT NULL);
                CREATE TABLE IF NOT EXISTS owner_challenges (
                    id BLOB PRIMARY KEY CHECK(length(id)=32),
                    app BLOB NOT NULL CHECK(length(app)=32),
                    statement_hash BLOB NOT NULL CHECK(length(statement_hash)=32),
                    session BLOB CHECK(session IS NULL OR length(session)=32),
                    operation TEXT NOT NULL,
                    target BLOB CHECK(target IS NULL OR length(target)=32),
                    args_hash BLOB NOT NULL CHECK(length(args_hash)=32),
                    issued_at INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    used_at INTEGER);
                CREATE INDEX IF NOT EXISTS owner_challenges_expiry
                    ON owner_challenges(expires_at);
                CREATE INDEX IF NOT EXISTS owner_challenges_app
                    ON owner_challenges(app, used_at, expires_at);
                CREATE TABLE IF NOT EXISTS owner_audit (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    at INTEGER NOT NULL,
                    actor TEXT NOT NULL,
                    operation TEXT NOT NULL,
                    target BLOB CHECK(target IS NULL OR length(target)=32),
                    args_hash BLOB NOT NULL CHECK(length(args_hash)=32),
                    credential BLOB CHECK(credential IS NULL OR length(credential)=32),
                    challenge BLOB CHECK(challenge IS NULL OR length(challenge)=32),
                    session BLOB CHECK(session IS NULL OR length(session)=32),
                    result TEXT NOT NULL,
                    prev_hash BLOB NOT NULL CHECK(length(prev_hash)=32),
                    entry_hash BLOB NOT NULL UNIQUE CHECK(length(entry_hash)=32));
                PRAGMA user_version=17;",
            )
            .map_err(db)?;
        }
        if version < 18 {
            // Multi-Provider connection approvals. `provider_manifest` keeps its
            // column and now holds a JSON array; `providers` stores the approved
            // Provider IDs as a JSON array. Legacy rows keep the column default.
            if !has_column(&tx, "connection_requests", "providers")? {
                tx.execute_batch(
                    "ALTER TABLE connection_requests ADD COLUMN providers TEXT NOT NULL DEFAULT '[]';",
                )
                .map_err(db)?;
            }
            tx.pragma_update(None, "user_version", 18).map_err(db)?;
        }
        if version < 19 {
            // Query filters on conflict state, so the projection carries it.
            // Fresh databases create it below; existing rows are filled from the
            // graph in the same startup.
            if version >= 6 && !has_column(&tx, "search_contents", "conflicted")? {
                tx.execute_batch(
                    "ALTER TABLE search_contents
                        ADD COLUMN conflicted INTEGER NOT NULL DEFAULT 0;
                     CREATE INDEX IF NOT EXISTS search_conflicted ON search_contents(content)
                        WHERE conflicted=1;",
                )
                .map_err(db)?;
            }
            tx.pragma_update(None, "user_version", 19).map_err(db)?;
        }
        {
            let mut storage = SqlTransaction { sql: &tx, identity };
            // Reject broken bytes/dependencies at startup; never salvage only the
            // normal value. Legacy migrations still need the complete graph to
            // initialize the per-Content history and projection indexes.
            let membership = if version < 7 {
                let graph = harmion_node::storage::read_graph(&mut storage)?;
                let membership = harmion_node::membership_state::state(&mut storage)?;
                if version < 6 {
                    query::initialize(&tx)?;
                }
                search::initialize_fields(&tx)?;
                query::initialize_version_refs(&tx, &graph)?;
                query_session::initialize(&tx)?;
                membership
            } else {
                startup::verify_content_history(&tx, identity)?;
                if version < 19 {
                    let graph = harmion_node::storage::read_graph(&mut storage)?;
                    query::backfill_conflicts(&tx, &graph)?;
                }
                harmion_node::membership_state::state(&mut storage)?
            };
            if version < 11 {
                // Seed only identities whose exact key/binding is validated from
                // effective membership state; raw historical claims are not replayed.
                harmion_node::identity::migrate(&mut storage, membership.as_ref())?;
            }
            if let Some(state) = &membership {
                harmion_node::identity::verify_active_identities(&mut storage, state)?;
            }
        };
        if version < 20 {
            tx.pragma_update(None, "user_version", 20).map_err(db)?;
        }
        if version < 21 {
            // The token endpoint records when a refresh token was consumed so a
            // client that lost the response can retry inside a short window
            // without the retry being mistaken for reuse.
            if !has_column(&tx, "oauth_refresh", "used_at")? {
                tx.execute_batch(
                    "ALTER TABLE oauth_refresh ADD COLUMN used_at INTEGER NOT NULL DEFAULT 0;",
                )
                .map_err(db)?;
            }
            tx.pragma_update(None, "user_version", 21).map_err(db)?;
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS original_scans(peer BLOB PRIMARY KEY, pushing INTEGER NOT NULL, after_hash BLOB NOT NULL) WITHOUT ROWID").map_err(db)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS original_incoming(sender BLOB NOT NULL, hash BLOB NOT NULL, part INTEGER NOT NULL, bytes BLOB NOT NULL, updated_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(sender,part)) WITHOUT ROWID").map_err(db)?;
        // Rows staged before the retention column existed are backfilled with the
        // migration time, not 0, so GC reclaims abandoned staging once the
        // deadline passes instead of keeping it forever (AU-36). The UPDATE also
        // runs when the column already exists so an interrupted earlier migration
        // (ALTER committed, UPDATE not) cannot leave rows at 0 permanently.
        if !has_column(&tx, "original_incoming", "updated_at")? {
            tx.execute_batch(
                "ALTER TABLE original_incoming ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;",
            )
            .map_err(db)?;
        }
        tx.execute(
            "UPDATE original_incoming SET updated_at=?1 WHERE updated_at=0",
            [wall_micros()],
        )
        .map_err(db)?;
        if version < 22 {
            attachments::initialize(&tx)?;
            tx.pragma_update(None, "user_version", 22).map_err(db)?;
        }
        if version < 23 {
            // Self-describing edit tokens carry their basis and are sealed with
            // a node-local key. Receipts store the token bytes, so the table no
            // longer references minted tokens.
            tx.execute_batch(
                "DROP TABLE IF EXISTS request_results_v23;
                 CREATE TABLE request_results_v23 (
                    app_id BLOB NOT NULL REFERENCES apps(app_id),
                    request_id BLOB NOT NULL CHECK(length(request_id)=32),
                    request BLOB NOT NULL,
                    update_id BLOB NOT NULL REFERENCES accept_log(update_id),
                    snapshot_token BLOB NOT NULL,
                    return_view INTEGER NOT NULL CHECK(return_view IN (0,1)),
                    created_at INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY(app_id, request_id));
                INSERT INTO request_results_v23
                    (app_id, request_id, request, update_id, snapshot_token, return_view, created_at)
                    SELECT app_id, request_id, request, update_id, snapshot_token, return_view, created_at
                    FROM request_results;
                DROP TABLE request_results;
                ALTER TABLE request_results_v23 RENAME TO request_results;",
            )
            .map_err(db)?;
            tx.pragma_update(None, "user_version", 23).map_err(db)?;
        }
        let rebuild_search = version < 25 || search::needs_rebuild(&tx);
        if rebuild_search {
            search::drop_tables(&tx)?;
            search::initialize_fields(&tx)?;
            rebuild_search_fields(&tx, identity)?;
        }
        // A backup omits derived indexes and ephemeral fixed-session tables.
        // Recreate the Query session schema when opening a snapshot so normal
        // queries remain possible.
        query_session::initialize(&tx)?;
        if version < 25 {
            tx.pragma_update(None, "user_version", 25).map_err(db)?;
        }
        if version < 26 {
            migrate_v26(&tx)?;
            tx.pragma_update(None, "user_version", 26).map_err(db)?;
        }
        ensure_edit_token_key(&tx)?;
        tx.commit().map_err(db)?;
        Ok(Self {
            connection,
            identity,
            auth_clock: Default::default(),
        })
    }

    pub fn identity(&self) -> Identity {
        self.identity
    }

    /// Restore Content records into a fresh identity. The caller must acquire
    /// the owner-protected backup's daemon lock before opening it.
    pub fn restore_backup(
        &mut self,
        path: impl AsRef<Path>,
        identity: Identity,
    ) -> Result<(), Error> {
        if self.identity.cluster != identity.cluster || self.identity.node == identity.node {
            return Err(Error::IdentityMismatch);
        }
        let mut connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(db)?;
        let tx = connection.transaction().map_err(db)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db)?;
        if !(1..=26).contains(&version) {
            return Err(Error::Storage(format!(
                "unsupported schema version {version}"
            )));
        }
        verify_identity(&tx, identity)?;
        let mut source = SqlTransaction { sql: &tx, identity };
        let high = source.accepted_high()?;
        let restored_at = wall_micros();
        let output = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        {
            let destination = &mut SqlTransaction {
                sql: &output,
                identity: self.identity,
            };
            if destination.accepted_high()? != 0 {
                return Err(Error::InvalidRequest);
            }
            let mut after = 0;
            while after < high {
                let entries = source.accepted_page(after, high)?;
                after = entries.last().ok_or(Error::CorruptLog)?.seq;
                let records: Vec<_> = entries.into_iter().map(|entry| entry.record).collect();
                harmion_node::storage::accept_records(destination, &records)?;
            }
            // Owner policy, credentials, audit and membership do not cross the
            // restore boundary. Enforce the owner boundary with no credential so
            // R2 fails closed until offline `owner-enroll` re-establishes a key.
            harmion_node::owner::require_rebootstrap(destination, restored_at)?;
        }
        if version >= 22 {
            attachments::restore(&tx, &output)?;
        }
        output.commit().map_err(db)
    }
}

fn rebuild_search_fields(tx: &rusqlite::Transaction<'_>, identity: Identity) -> Result<(), Error> {
    let mut ids = Vec::new();
    {
        let mut statement = tx
            .prepare("SELECT DISTINCT content FROM content_records ORDER BY content")
            .map_err(db)?;
        let mut rows = statement.query([]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            ids.push(ContentId(fixed(row.get(0).map_err(db)?)?));
        }
    }
    let mut storage = SqlTransaction { sql: tx, identity };
    for id in ids {
        let graph = harmion_node::storage::read_content_graph(&mut storage, id)?;
        let snapshot = graph.snapshot(id).ok_or(Error::CorruptLog)?;
        if let Some(content) = snapshot.visible_content() {
            search::write_fields(tx, content)?;
        }
    }
    Ok(())
}

struct SqlTransaction<'a> {
    sql: &'a rusqlite::Transaction<'a>,
    identity: Identity,
}

impl SqlTransaction<'_> {
    fn read_entries(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<LogEntry>, Error> {
        let mut statement = self.sql.prepare_cached(sql).map_err(db)?;
        let mut rows = statement.query(params).map_err(db)?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            let sequence: i64 = row.get(0).map_err(db)?;
            let id: Vec<u8> = row.get(1).map_err(db)?;
            let bytes: Vec<u8> = row.get(2).map_err(db)?;
            let digest: Vec<u8> = row.get(3).map_err(db)?;
            let record = Record::from_bytes(&bytes)?;
            if sequence <= 0
                || fixed(id)? != record.update().update_id.0
                || fixed(digest)? != *record.digest()
            {
                return Err(Error::CorruptLog);
            }
            entries.push(LogEntry {
                seq: sequence as u64,
                record,
            });
        }
        Ok(entries)
    }

    fn filter(
        &self,
        app: AppId,
        permission: i64,
        all: Option<i64>,
    ) -> Result<Option<Filter>, Error> {
        match all {
            None => Ok(None),
            Some(1) => Ok(Some(Filter::All)),
            Some(0) => {
                let mut statement = self.sql.prepare("SELECT kind FROM app_kinds WHERE app_id=?1 AND permission=?2 ORDER BY kind").map_err(db)?;
                let kinds = statement
                    .query_map(params![app.0, permission], |r| r.get::<_, String>(0))
                    .map_err(db)?
                    .collect::<Result<BTreeSet<_>, _>>()
                    .map_err(db)?;
                Ok(Some(Filter::Kinds(kinds)))
            }
            _ => Err(Error::CorruptLog),
        }
    }
    fn write_kinds(&self, app: &App) -> Result<(), Error> {
        self.sql
            .execute("DELETE FROM app_kinds WHERE app_id=?1", [app.id.0])
            .map_err(db)?;
        for (permission, filter) in [(0, &app.grants.read), (1, &app.grants.write)] {
            if let Some(Filter::Kinds(kinds)) = filter {
                for kind in kinds {
                    self.sql
                        .execute(
                            "INSERT INTO app_kinds VALUES(?1,?2,?3)",
                            params![app.id.0, permission, kind],
                        )
                        .map_err(db)?;
                }
            }
        }
        Ok(())
    }
}
fn all_flag(filter: &Option<Filter>) -> Option<i64> {
    filter.as_ref().map(|f| i64::from(matches!(f, Filter::All)))
}
