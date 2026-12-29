use harmion_domain::*;
use harmion_node::{
    Error,
    access::{Actor, Credential, Filter, Grants},
    application::{self as app, Host},
    interpreter::{InterpreterAudit, Registration, invocation, registry},
    oauth,
    storage::{Identity, Store},
};
use harmion_protocol::AppId;
use harmion_protocol::LogEpoch;
use harmion_protocol::interpreter::{
    CONTRACT_VERSION, CallRequest, InvocationId, ProviderId, ProviderManifest, ProviderStatus,
};
use harmion_store_sqlite::SqliteStore;
use rusqlite::params;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct TestHost {
    next: u64,
    now: i64,
}
impl Host for TestHost {
    fn random_bytes(&mut self) -> Result<[u8; 32], Error> {
        self.next += 1;
        let mut bytes = [0; 32];
        bytes[24..].copy_from_slice(&self.next.to_be_bytes());
        Ok(bytes)
    }
    fn now_micros(&self) -> i64 {
        self.now
    }
}
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Test {
    path: PathBuf,
    store: SqliteStore,
    host: TestHost,
    #[allow(dead_code)]
    admin: Credential,
}
impl Test {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "harmion-interpreter-test-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        let mut store = SqliteStore::open(path.join("node.db"), identity()).unwrap();
        let mut host = TestHost {
            next: n * 100_000,
            now: 100,
        };
        let (_, admin) = app::seed_test_app(&mut store, &mut host, 10_000_000).unwrap();
        Self {
            path,
            store,
            host,
            admin,
        }
    }
    fn issue(&mut self, grants: Grants) -> Credential {
        self.issue_app(grants).1
    }
    fn issue_app(&mut self, grants: Grants) -> (AppId, Credential) {
        app::issue_app(
            &mut self.store,
            &mut self.host,
            Actor::Owner,
            grants,
            10_000_000,
        )
        .unwrap()
    }
    fn app_id(&mut self, credential: &Credential) -> AppId {
        self.store
            .transaction(|tx| Ok(tx.app_by_verifier(credential.verifier())?.map(|app| app.id)))
            .unwrap()
            .unwrap()
    }
    fn restart(&mut self) {
        self.store = SqliteStore::open(self.path.join("node.db"), identity()).unwrap();
    }
}
impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
fn identity() -> Identity {
    Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([1; 32]),
        epoch: LogEpoch([1; 32]),
    }
}
fn provider_grants(patterns: &[&str]) -> Grants {
    Grants {
        read: Some(Filter::All),
        provide_patterns: patterns
            .iter()
            .map(|pattern| (*pattern).to_owned())
            .collect(),
        ..Grants::default()
    }
}
fn caller_grants(patterns: &[&str]) -> Grants {
    Grants {
        call_patterns: patterns
            .iter()
            .map(|pattern| (*pattern).to_owned())
            .collect(),
        ..Grants::default()
    }
}
fn manifest(name: &str) -> ProviderManifest {
    ProviderManifest {
        contract_version: CONTRACT_VERSION,
        name: name.into(),
        title: "Ledger balance".into(),
        description: "Returns the balance for a ledger.".into(),
        reads: vec!["ledger".into()],
        input_schema: json!({"type": "object"}),
        output_schema: json!({"type": "object"}),
        examples: None,
        max_concurrency: None,
        runtime: None,
    }
}

struct LegacyV25App {
    id: AppId,
    credential: Credential,
    read_all: Option<i64>,
    write_all: Option<i64>,
    manage_apps: bool,
    manage_nodes: bool,
    call: bool,
    provide: bool,
    provide_names: Vec<&'static str>,
}

struct LegacyV25Interpreter {
    provider: [u8; 32],
    app: AppId,
    name: &'static str,
    manifest: Vec<u8>,
    status: i64,
    approved_at: Option<i64>,
}

fn legacy_v1_manifest(name: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "name": name,
        "contract_version": 1,
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"},
        "default_query": {"kinds": ["wiki"]}
    }))
    .unwrap()
}

/// Rewrite an open test database into a v25 shape with the given apps and
/// legacy interpreters rows, then bump `user_version` to 25.
fn rewrite_as_v25(
    path: &std::path::Path,
    apps: &[LegacyV25App],
    interpreters: &[LegacyV25Interpreter],
) {
    let raw = rusqlite::Connection::open(path).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    raw.execute_batch(
        "CREATE TABLE apps_v25 (
             app_id BLOB PRIMARY KEY CHECK(length(app_id)=32),
             verifier BLOB UNIQUE NOT NULL CHECK(length(verifier)=32),
             expires_at INTEGER NOT NULL,
             revoked INTEGER NOT NULL CHECK(revoked IN (0,1)),
             read_all INTEGER CHECK(read_all IN (0,1)),
             write_all INTEGER CHECK(write_all IN (0,1)),
             manage_apps INTEGER NOT NULL CHECK(manage_apps IN (0,1)),
             manage_nodes INTEGER NOT NULL CHECK(manage_nodes IN (0,1)),
             call INTEGER NOT NULL DEFAULT 0,
             provide INTEGER NOT NULL DEFAULT 0);",
    )
    .unwrap();
    for app in apps {
        raw.execute(
            "INSERT INTO apps_v25
                 (app_id,verifier,expires_at,revoked,read_all,write_all,
                  manage_apps,manage_nodes,call,provide)
                 VALUES(?1,?2,10000000,0,?3,?4,?5,?6,?7,?8)",
            params![
                app.id.0,
                app.credential.verifier(),
                app.read_all,
                app.write_all,
                app.manage_apps as i64,
                app.manage_nodes as i64,
                app.call as i64,
                app.provide as i64
            ],
        )
        .unwrap();
    }
    raw.execute_batch(
        "DROP TABLE apps;
         ALTER TABLE apps_v25 RENAME TO apps;
         DROP TABLE IF EXISTS app_provide_names;
         CREATE TABLE app_provide_names (
             app_id BLOB NOT NULL REFERENCES apps(app_id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             PRIMARY KEY(app_id, name));
         DROP TABLE interpreters;
         CREATE TABLE interpreters (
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
         CREATE UNIQUE INDEX interpreters_approved_name
             ON interpreters(name) WHERE status=1;",
    )
    .unwrap();
    for app in apps {
        for name in &app.provide_names {
            raw.execute(
                "INSERT INTO app_provide_names(app_id,name) VALUES(?1,?2)",
                params![app.id.0, name],
            )
            .unwrap();
        }
    }
    for (index, row) in interpreters.iter().enumerate() {
        raw.execute(
            "INSERT INTO interpreters
                 (provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at)
                 VALUES(?1,?2,?3,1,?4,?5,?6,?7)",
            params![
                row.provider,
                row.app.0,
                row.name,
                row.manifest,
                row.status,
                100 + index as i64,
                row.approved_at
            ],
        )
        .unwrap();
    }
    raw.execute_batch("PRAGMA user_version=25;").unwrap();
}

#[test]
fn registration_unregister_reregister_and_revoke_survive_restart() {
    let mut t = Test::new();
    let provider = t.issue(provider_grants(&["ledger/*"]));
    let caller = t.issue(caller_grants(&["ledger/*"]));

    let first = registry::register(
        &mut t.store,
        &mut t.host,
        &provider,
        manifest("ledger/balance"),
    )
    .unwrap()
    .registration;
    assert_eq!(first.status, ProviderStatus::Approved);
    assert!(first.approved_at.is_some());
    let described =
        registry::describe(&mut t.store, Actor::Owner, t.host.now, first.provider).unwrap();
    assert_eq!(described.registration.status, ProviderStatus::Approved);
    assert_eq!(described.owner_app_name, None);
    assert_eq!(
        registry::list(&mut t.store, &caller, t.host.now)
            .unwrap()
            .len(),
        1
    );

    t.restart();
    assert_eq!(
        registry::describe(&mut t.store, Actor::Owner, t.host.now, first.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Approved
    );

    registry::unregister(&mut t.store, &provider, t.host.now, first.provider).unwrap();
    assert!(
        t.store
            .transaction(|tx| tx.interpreter_registration_by_app_name(first.app, &first.name))
            .unwrap()
            .is_none()
    );
    // Re-registration after unregister allocates a fresh provider_id and is
    // immediately approved because unregistered history is not a tombstone.
    let second = registry::register(
        &mut t.store,
        &mut t.host,
        &provider,
        manifest("ledger/balance"),
    )
    .unwrap()
    .registration;
    assert_ne!(second.provider, first.provider);
    assert_eq!(second.status, ProviderStatus::Approved);

    registry::revoke(&mut t.store, &mut t.host, Actor::Owner, second.provider).unwrap();
    let third = registry::register(
        &mut t.store,
        &mut t.host,
        &provider,
        manifest("ledger/balance"),
    )
    .unwrap()
    .registration;
    assert_eq!(third.status, ProviderStatus::Pending);

    t.restart();
    let all = registry::list(&mut t.store, Actor::Owner, t.host.now).unwrap();
    assert_eq!(all.len(), 3);
    let statuses: Vec<ProviderStatus> = all
        .iter()
        .filter(|record| record.registration.app == first.app)
        .map(|record| record.registration.status)
        .collect();
    assert_eq!(statuses.len(), 3);
    assert!(statuses.contains(&ProviderStatus::Pending));
    assert!(statuses.contains(&ProviderStatus::Unregistered));
    assert!(statuses.contains(&ProviderStatus::Revoked));
}

#[test]
fn five_states_keep_history_and_enforce_active_uniqueness() {
    let mut t = Test::new();
    let (app_a, _) = t.issue_app(Grants::default());
    let (app_b, _) = t.issue_app(Grants::default());
    let name = "ledger/history";
    let manifest_bytes = serde_json::to_vec(&manifest(name)).unwrap();
    let registration = |app: AppId, provider: u8, status: ProviderStatus| Registration {
        provider: ProviderId([provider; 32]),
        app,
        name: name.to_owned(),
        contract_version: CONTRACT_VERSION,
        manifest: manifest_bytes.clone(),
        status,
        created_at: i64::from(provider),
        approved_at: (status == ProviderStatus::Approved).then_some(100),
    };

    // Historical rows are retained under the same (app_id, name) even though
    // v1 had a global UNIQUE(app_id, name).
    for (provider, status) in [
        (1, ProviderStatus::Unregistered),
        (2, ProviderStatus::Superseded),
        (3, ProviderStatus::Revoked),
    ] {
        t.store
            .transaction(|tx| {
                tx.insert_interpreter_registration(&registration(app_a, provider, status))
            })
            .unwrap();
    }

    // A fresh Pending row with a new provider_id is allowed.
    t.store
        .transaction(|tx| {
            tx.insert_interpreter_registration(&registration(app_a, 4, ProviderStatus::Pending))
        })
        .unwrap();
    let active = t
        .store
        .transaction(|tx| tx.interpreter_registration_by_app_name(app_a, name))
        .unwrap()
        .unwrap();
    assert_eq!(active.provider, ProviderId([4; 32]));
    assert_eq!(active.status, ProviderStatus::Pending);

    // A second active row for the same (app_id, name) is rejected by the
    // partial unique index, even when the statuses differ.
    assert!(
        t.store
            .transaction(|tx| {
                tx.insert_interpreter_registration(&registration(
                    app_a,
                    5,
                    ProviderStatus::Approved,
                ))
            })
            .is_err()
    );

    // Once the pending row leaves the active set, a new Approved row with
    // another provider_id is accepted.
    t.store
        .transaction(|tx| {
            tx.set_interpreter_status(ProviderId([4; 32]), ProviderStatus::Unregistered, None)
        })
        .unwrap();
    t.store
        .transaction(|tx| {
            tx.insert_interpreter_registration(&registration(app_a, 5, ProviderStatus::Approved))
        })
        .unwrap();
    let active = t
        .store
        .transaction(|tx| tx.interpreter_registration_by_app_name(app_a, name))
        .unwrap()
        .unwrap();
    assert_eq!(active.provider, ProviderId([5; 32]));
    assert_eq!(active.status, ProviderStatus::Approved);

    // Only one approved row per name exists node-wide, so another app's
    // Approved row with the same name is rejected.
    assert!(
        t.store
            .transaction(|tx| {
                tx.insert_interpreter_registration(&registration(
                    app_b,
                    6,
                    ProviderStatus::Approved,
                ))
            })
            .is_err()
    );
    // Another app may still hold a Pending row for the same name.
    t.store
        .transaction(|tx| {
            tx.insert_interpreter_registration(&registration(app_b, 7, ProviderStatus::Pending))
        })
        .unwrap();

    let all = t
        .store
        .transaction(|tx| tx.interpreter_registrations())
        .unwrap();
    let statuses: Vec<ProviderStatus> = all
        .iter()
        .filter(|registration| registration.app == app_a)
        .map(|registration| registration.status)
        .collect();
    assert!(statuses.contains(&ProviderStatus::Unregistered));
    assert!(statuses.contains(&ProviderStatus::Superseded));
    assert!(statuses.contains(&ProviderStatus::Revoked));
    assert!(statuses.contains(&ProviderStatus::Approved));
    assert_eq!(
        all.iter()
            .filter(|registration| registration.app == app_a)
            .count(),
        5
    );
    assert_eq!(
        all.iter()
            .filter(|registration| {
                registration.app == app_b && registration.status == ProviderStatus::Pending
            })
            .count(),
        1
    );
    assert_eq!(
        t.store
            .transaction(|tx| tx.interpreter_registration_by_app_name(app_b, name))
            .unwrap()
            .unwrap()
            .provider,
        ProviderId([7; 32])
    );
}

#[test]
fn interpreter_audit_roundtrips_newest_first_and_field_identical() {
    let mut t = Test::new();
    let entries: Vec<InterpreterAudit> = (0i64..4)
        .map(|index| InterpreterAudit {
            at: 1_000 + index,
            caller_app_id: AppId([index as u8 + 1; 32]),
            provider_id: ProviderId([index as u8 + 11; 32]),
            name: format!("ledger/entry{index}"),
            owner_app_id: AppId([index as u8 + 21; 32]),
            manifest_digest: format!("{:064x}", index + 1),
            invocation_id: InvocationId([index as u8 + 31; 32]),
            status: format!("status-{index}"),
            duration_ms: 10 * index as u64 + 1,
        })
        .collect();
    for entry in &entries {
        t.store
            .transaction(|tx| tx.append_interpreter_audit(entry))
            .unwrap();
    }
    t.restart();

    let two = t
        .store
        .transaction(|tx| tx.interpreter_audit_entries(2))
        .unwrap();
    assert_eq!(two.len(), 2);
    assert_eq!(two[0], entries[3]);
    assert_eq!(two[1], entries[2]);

    let all = t
        .store
        .transaction(|tx| tx.interpreter_audit_entries(10))
        .unwrap();
    assert_eq!(all.len(), 4);
    for (index, entry) in all.iter().enumerate() {
        assert_eq!(*entry, entries[entries.len() - 1 - index]);
    }
    let empty = t
        .store
        .transaction(|tx| tx.interpreter_audit_entries(0))
        .unwrap();
    assert!(empty.is_empty());
}

#[test]
fn interpreter_grants_roundtrip_through_new_columns_not_legacy_columns() {
    let mut t = Test::new();
    let credential = t.issue(Grants {
        read: Some(Filter::All),
        write: Some(Filter::Kinds(["wiki".into()].into())),
        provide_patterns: vec!["wiki/*".into(), "ledger/balance".into()],
        call_patterns: vec!["*".into()],
    });
    let id = t.app_id(&credential);
    let app = t.store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
    assert_eq!(app.grants.provide_patterns, ["wiki/*", "ledger/balance"]);
    assert_eq!(app.grants.call_patterns, ["*"]);
    assert_eq!(
        app.grants.write,
        Some(Filter::Kinds(["wiki".into()].into()))
    );

    // v26 removes the legacy grant columns and provide-name table; all reads
    // and writes use the persisted pattern arrays.
    {
        let raw = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        for column in ["call", "provide", "manage_apps", "manage_nodes"] {
            let count: i64 = raw
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('apps') WHERE name=?1",
                    [column],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{column} must be removed in v26");
        }
        let provide_names_table: i64 = raw
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_provide_names'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(provide_names_table, 0);
    }
    t.restart();
    let app = t.store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
    assert_eq!(app.grants.provide_patterns, ["wiki/*", "ledger/balance"]);
    assert_eq!(app.grants.call_patterns, ["*"]);

    let mut updated = app.clone();
    updated.grants.provide_patterns = vec!["wiki/*".into()];
    updated.grants.call_patterns = Vec::new();
    t.store.transaction(|tx| tx.update_app(&updated)).unwrap();
    let stored = t.store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
    assert_eq!(stored.grants.provide_patterns, ["wiki/*"]);
    assert!(stored.grants.call_patterns.is_empty());
}

#[test]
fn call_preparation_uses_call_patterns_and_owner_app_name_comes_from_oauth_clients() {
    let mut t = Test::new();
    let (provider_id, provider) = t.issue_app(Grants {
        read: Some(Filter::Kinds(["ledger".into()].into())),
        provide_patterns: vec!["ledger/*".into()],
        ..Grants::default()
    });
    t.store
        .transaction(|tx| {
            tx.put_oauth_client(&oauth::Client {
                id: provider_id,
                name: "ledger-server".into(),
                redirect: String::new(),
            })
        })
        .unwrap();
    let registration = registry::register(
        &mut t.store,
        &mut t.host,
        &provider,
        manifest("ledger/balance"),
    )
    .unwrap()
    .registration;
    assert_eq!(registration.status, ProviderStatus::Approved);

    let described = registry::describe(
        &mut t.store,
        Actor::Owner,
        t.host.now,
        registration.provider,
    )
    .unwrap();
    assert_eq!(described.owner_app_name.as_deref(), Some("ledger-server"));

    let caller = t.issue(caller_grants(&["ledger/*"]));
    let request = CallRequest {
        invocation_id: None,
        provider: "ledger/balance".into(),
        provider_id: None,
        manifest_digest: None,
        input: json!({"account": "a"}),
        timeout_ms: 5_000,
        no_cache: false,
    };
    let prepared = invocation::prepare_call(&mut t.store, &mut t.host, &caller, &request).unwrap();
    assert_eq!(prepared.provider, registration.provider);
    assert_eq!(prepared.provider_name, "ledger/balance");
    assert_eq!(prepared.owner_app_id, provider_id);
    assert_eq!(prepared.input, json!({"account": "a"}));

    let unauthorized = t.issue(caller_grants(&["other/*"]));
    assert!(matches!(
        invocation::prepare_call(&mut t.store, &mut t.host, &unauthorized, &request),
        Err(Error::Forbidden)
    ));
    let no_call = t.issue(Grants {
        read: Some(Filter::All),
        ..Grants::default()
    });
    assert!(matches!(
        invocation::prepare_call(&mut t.store, &mut t.host, &no_call, &request),
        Err(Error::Forbidden)
    ));

    // Widening the manifest's reads beyond the provider's Read filter and
    // narrowing provide_patterns both supersede the registration.
    let mut changed = manifest("ledger/balance");
    changed.reads = vec!["secret".into()];
    assert!(matches!(
        registry::register(&mut t.store, &mut t.host, &provider, changed),
        Err(Error::Forbidden)
    ));
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        provider_id,
        Grants::default(),
        false,
        None,
    )
    .unwrap();
    assert!(matches!(
        invocation::prepare_call(&mut t.store, &mut t.host, &caller, &request),
        Err(Error::NotFound)
    ));
}

#[test]
fn v25_database_migrates_grants_interpreters_audit_and_connection_requests() {
    let mut t = Test::new();
    let path = t.path.join("node.db");
    // Release the v26 connection before rewriting the file as a v25 shape.
    t.store = SqliteStore::open(":memory:", identity()).unwrap();

    let admin_id = {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.query_row("SELECT app_id FROM apps LIMIT 1", [], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .unwrap()
    };
    let caller_id = [101u8; 32];
    let all_provide_id = [102u8; 32];
    let named_provide_id = [103u8; 32];
    let no_grants_id = [104u8; 32];

    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    raw.execute_batch(
        "CREATE TABLE apps_v25 (
             app_id BLOB PRIMARY KEY CHECK(length(app_id)=32),
             verifier BLOB UNIQUE NOT NULL CHECK(length(verifier)=32),
             expires_at INTEGER NOT NULL,
             revoked INTEGER NOT NULL CHECK(revoked IN (0,1)),
             read_all INTEGER CHECK(read_all IN (0,1)),
             write_all INTEGER CHECK(write_all IN (0,1)),
             manage_apps INTEGER NOT NULL CHECK(manage_apps IN (0,1)),
             manage_nodes INTEGER NOT NULL CHECK(manage_nodes IN (0,1)),
             call INTEGER NOT NULL DEFAULT 0,
             provide INTEGER NOT NULL DEFAULT 0);
         INSERT INTO apps_v25
             (app_id,verifier,expires_at,revoked,read_all,write_all,
              manage_apps,manage_nodes,call,provide)
             SELECT app_id,verifier,expires_at,revoked,read_all,write_all,1,1,0,0 FROM apps;",
    )
    .unwrap();
    for (id, call, provide) in [
        (caller_id, 1, 0),
        (all_provide_id, 0, 1),
        (named_provide_id, 0, 1),
        (no_grants_id, 0, 0),
    ] {
        raw.execute(
            "INSERT INTO apps_v25
                 (app_id,verifier,expires_at,revoked,read_all,write_all,
                  manage_apps,manage_nodes,call,provide)
                 VALUES(?1,?2,?3,0,1,0,0,0,?4,?5)",
            params![
                id,
                id.map(|byte| byte.wrapping_add(1)),
                10_000_000,
                call,
                provide
            ],
        )
        .unwrap();
    }
    raw.execute_batch(
        "DROP TABLE apps;
         ALTER TABLE apps_v25 RENAME TO apps;
         DROP TABLE IF EXISTS app_provide_names;
         CREATE TABLE app_provide_names (
             app_id BLOB NOT NULL REFERENCES apps(app_id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             PRIMARY KEY(app_id, name));
         DELETE FROM interpreters;",
    )
    .unwrap();
    raw.execute(
        "INSERT INTO app_provide_names(app_id,name) VALUES(?1,?2),(?1,?3)",
        params![named_provide_id, "ledger/balance", "wiki/2hop"],
    )
    .unwrap();
    raw.execute_batch(
        "DROP TABLE interpreters;
         CREATE TABLE interpreters (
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
         CREATE UNIQUE INDEX interpreters_approved_name
             ON interpreters(name) WHERE status=1;",
    )
    .unwrap();
    let legacy_manifest = b"{\"legacy\":true}";
    for (provider, app, name, status, approved_at) in [
        (1u8, named_provide_id, "ledger/balance", 1i64, Some(10i64)),
        (2u8, all_provide_id, "wiki/pending", 0i64, None),
        (3u8, no_grants_id, "legacy/superseded", 2i64, Some(5i64)),
    ] {
        raw.execute(
            "INSERT INTO interpreters
                 (provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at)
                 VALUES(?1,?2,?3,1,?4,?5,?6,?7)",
            params![
                [provider; 32],
                app,
                name,
                legacy_manifest.as_slice(),
                status,
                100 + i64::from(provider),
                approved_at
            ],
        )
        .unwrap();
    }
    let valid_manifest = manifest("wiki/legacy");
    let valid_manifest_array = serde_json::to_vec(&vec![valid_manifest.clone()]).unwrap();
    let legacy_grants = serde_json::to_string(&json!({
        "read": {"type": "all"},
        "write": null,
        "call": true,
        "provide": true,
        "provide_names": ["wiki/legacy", "ledger/balance"]
    }))
    .unwrap();
    let insert_connection = |id: [u8; 32], grants: &str, provider_manifest: Option<Vec<u8>>| {
        raw.execute(
            "INSERT INTO connection_requests
                 (id,secret_verifier,name,redirect,web_origin,client,challenge,state,grants,
                  provider_manifest,provider_replace,status,created_at,expires_at,approved_at,
                  completed_at,app,provider,providers)
                 VALUES(?1,?2,'Legacy','',NULL,NULL,?3,'',?4,?5,0,0,1,9000000000000,NULL,NULL,
                        NULL,NULL,'[]')",
            params![
                id,
                [9u8; 32],
                [8u8; 32],
                grants,
                provider_manifest.as_deref()
            ],
        )
        .unwrap();
    };
    let convert_id = [201u8; 32];
    insert_connection(
        convert_id,
        &legacy_grants,
        Some(valid_manifest_array.clone()),
    );
    let legacy_manifest_id = [202u8; 32];
    insert_connection(
        legacy_manifest_id,
        &legacy_grants,
        Some(serde_json::to_vec(&valid_manifest).unwrap()),
    );
    raw.execute_batch("PRAGMA user_version=25;").unwrap();
    drop(raw);

    let mut store = SqliteStore::open(&path, identity()).unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = raw
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 26);

    // Old management-flag rows are revoked by the migration itself and lose
    // all grants; a normal v2 full-grant app is a different case.
    let admin = store
        .transaction(|tx| tx.app_by_id(AppId(admin_id.clone().try_into().unwrap())))
        .unwrap()
        .unwrap();
    assert!(admin.revoked);
    assert_eq!(admin.grants, Grants::default());
    assert!(admin.grants.provide_patterns.is_empty());
    assert!(admin.grants.call_patterns.is_empty());

    let caller = store
        .transaction(|tx| tx.app_by_id(AppId(caller_id)))
        .unwrap()
        .unwrap();
    assert_eq!(caller.grants.call_patterns, ["*"]);
    assert!(caller.grants.provide_patterns.is_empty());

    let all_provide = store
        .transaction(|tx| tx.app_by_id(AppId(all_provide_id)))
        .unwrap()
        .unwrap();
    assert!(all_provide.grants.call_patterns.is_empty());
    // `provide=1` with an empty name list fails closed instead of becoming `*`.
    assert!(all_provide.grants.provide_patterns.is_empty());

    let named_provide = store
        .transaction(|tx| tx.app_by_id(AppId(named_provide_id)))
        .unwrap()
        .unwrap();
    assert!(named_provide.grants.call_patterns.is_empty());
    assert_eq!(
        named_provide.grants.provide_patterns,
        ["ledger/balance", "wiki/2hop"]
    );

    let no_grants = store
        .transaction(|tx| tx.app_by_id(AppId(no_grants_id)))
        .unwrap()
        .unwrap();
    assert!(no_grants.grants.call_patterns.is_empty());
    assert!(no_grants.grants.provide_patterns.is_empty());

    // Every legacy approved/pending row becomes superseded, with no revoked
    // tombstone created.
    let registrations = store
        .transaction(|tx| tx.interpreter_registrations())
        .unwrap();
    assert_eq!(registrations.len(), 3);
    for registration in &registrations {
        assert_eq!(registration.status, ProviderStatus::Superseded);
        assert_ne!(registration.status, ProviderStatus::Revoked);
    }
    assert!(
        store
            .transaction(|tx| tx
                .interpreter_registration_by_app_name(AppId(named_provide_id), "ledger/balance",))
            .unwrap()
            .is_none()
    );

    // Legacy connection requests are converted or pruned and load without
    // CorruptLog.
    let requests = store.transaction(|tx| tx.connection_requests()).unwrap();
    let converted = requests
        .iter()
        .find(|request| request.id.0 == convert_id)
        .expect("legacy grants row converted");
    assert_eq!(converted.grants.call_patterns, ["*"]);
    assert_eq!(
        converted.grants.provide_patterns,
        ["ledger/balance", "wiki/legacy"]
    );
    assert_eq!(
        converted.provider_registrations().unwrap(),
        vec![valid_manifest]
    );
    assert!(
        requests
            .iter()
            .all(|request| request.id.0 != legacy_manifest_id)
    );

    // The new audit table is usable immediately after migration.
    let entry = InterpreterAudit {
        at: 1,
        caller_app_id: AppId(caller_id),
        provider_id: ProviderId([1; 32]),
        name: "ledger/balance".into(),
        owner_app_id: AppId(named_provide_id),
        manifest_digest: "ab".repeat(32),
        invocation_id: InvocationId([7; 32]),
        status: "ok".into(),
        duration_ms: 3,
    };
    store
        .transaction(|tx| tx.append_interpreter_audit(&entry))
        .unwrap();
    assert_eq!(
        store
            .transaction(|tx| tx.interpreter_audit_entries(5))
            .unwrap(),
        vec![entry]
    );
    // Reopening a v26 database is a no-op and keeps its data.
    drop(store);
    let mut store = SqliteStore::open(&path, identity()).unwrap();
    assert_eq!(
        store
            .transaction(|tx| tx.interpreter_audit_entries(5))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn v13_database_gains_v26_grants_and_registry_for_ordinary_app() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    // Recreate the deployed v13 app table without the interpreter columns.
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             CREATE TABLE apps_v13 (app_id BLOB PRIMARY KEY CHECK(length(app_id)=32),
                 verifier BLOB UNIQUE NOT NULL CHECK(length(verifier)=32),
                 expires_at INTEGER NOT NULL,
                 revoked INTEGER NOT NULL CHECK(revoked IN (0,1)),
                 read_all INTEGER CHECK(read_all IN (0,1)),
                 write_all INTEGER CHECK(write_all IN (0,1)),
                 manage_apps INTEGER NOT NULL CHECK(manage_apps IN (0,1)),
                 manage_nodes INTEGER NOT NULL CHECK(manage_nodes IN (0,1)));
             INSERT INTO apps_v13 SELECT app_id,verifier,expires_at,revoked,read_all,write_all,0,0 FROM apps;
             DROP TABLE apps;
             ALTER TABLE apps_v13 RENAME TO apps;
             DROP TABLE interpreters;
             PRAGMA user_version=13;",
        )
        .unwrap();
    }
    t.restart();
    let grants = harmion_node::access::permissions(&mut t.store, &admin, t.host.now).unwrap();
    assert_eq!(grants.read, Some(Filter::All));
    assert_eq!(grants.write, Some(Filter::All));
    assert!(!grants.is_administrator());
    assert!(grants.provide_patterns.is_empty());
    assert!(grants.call_patterns.is_empty());

    // The migrated database can still issue an interpreter-capable app and
    // persist a new registry.
    let provider = t.issue(provider_grants(&["ledger/*"]));
    let registration = registry::register(
        &mut t.store,
        &mut t.host,
        &provider,
        manifest("ledger/balance"),
    )
    .unwrap()
    .registration;
    assert_eq!(registration.status, ProviderStatus::Approved);
    t.restart();
    assert_eq!(
        registry::describe(
            &mut t.store,
            Actor::Owner,
            t.host.now,
            registration.provider
        )
        .unwrap()
        .registration
        .status,
        ProviderStatus::Approved
    );
}

#[test]
fn migrated_v1_manifest_rows_list_and_describe_for_owner_and_app() {
    let mut t = Test::new();
    let path = t.path.join("node.db");
    t.store = SqliteStore::open(":memory:", identity()).unwrap();
    let provider_app = AppId([0x71; 32]);
    let provider_credential = Credential::from_bytes([0x72; 32]);
    rewrite_as_v25(
        &path,
        &[LegacyV25App {
            id: provider_app,
            credential: provider_credential.clone(),
            read_all: Some(1),
            write_all: None,
            manage_apps: false,
            manage_nodes: false,
            call: false,
            provide: true,
            provide_names: vec!["wiki/legacy", "single"],
        }],
        &[
            LegacyV25Interpreter {
                provider: [1; 32],
                app: provider_app,
                name: "wiki/legacy",
                manifest: legacy_v1_manifest("wiki/legacy"),
                status: 1,
                approved_at: Some(10),
            },
            LegacyV25Interpreter {
                provider: [2; 32],
                app: provider_app,
                name: "single",
                manifest: legacy_v1_manifest("single"),
                status: 0,
                approved_at: None,
            },
        ],
    );

    let mut store = SqliteStore::open(&path, identity()).unwrap();
    // Only the name that already fits the v2 hierarchy survives the grant
    // migration.
    let app = store
        .transaction(|tx| tx.app_by_id(provider_app))
        .unwrap()
        .unwrap();
    assert_eq!(app.grants.provide_patterns, ["wiki/legacy"]);

    let now = 100;
    let owner_records = registry::list(&mut store, Actor::Owner, now).unwrap();
    assert_eq!(owner_records.len(), 2);
    for record in &owner_records {
        record.summary(false).unwrap();
        record.describe(false).unwrap();
    }
    let app_records = registry::list(&mut store, &provider_credential, now).unwrap();
    assert_eq!(app_records.len(), 2);
    for record in &app_records {
        record.summary(false).unwrap();
        record.describe(false).unwrap();
    }

    let legacy = registry::describe(&mut store, Actor::Owner, now, ProviderId([1; 32])).unwrap();
    assert_eq!(legacy.registration.name, "wiki/legacy");
    assert_eq!(legacy.registration.status, ProviderStatus::Superseded);
    let decoded = legacy.registration.decoded().unwrap();
    assert_eq!(decoded.contract_version, CONTRACT_VERSION);
    assert_eq!(decoded.name, "wiki/legacy");
    assert_eq!(decoded.title, "Legacy v1 provider");
    assert_eq!(
        decoded.description,
        "Migrated from Interpreter v1 (superseded)"
    );
    assert!(decoded.reads.is_empty());
    assert_eq!(decoded.input_schema, json!({"type": "object"}));
    assert_eq!(decoded.output_schema, json!({"type": "object"}));

    let normalized =
        registry::describe(&mut store, &provider_credential, now, ProviderId([2; 32])).unwrap();
    assert_eq!(normalized.registration.name, "legacy/single");
    assert_eq!(normalized.registration.contract_version, 2);
    assert_eq!(normalized.registration.status, ProviderStatus::Superseded);
    let decoded = normalized.registration.decoded().unwrap();
    assert_eq!(decoded.name, "legacy/single");
}

#[test]
fn migrated_empty_provide_names_fails_closed_and_rejects_registration() {
    let mut t = Test::new();
    let path = t.path.join("node.db");
    t.store = SqliteStore::open(":memory:", identity()).unwrap();
    let app_id = AppId([0x81; 32]);
    let credential = Credential::from_bytes([0x82; 32]);
    rewrite_as_v25(
        &path,
        &[LegacyV25App {
            id: app_id,
            credential: credential.clone(),
            read_all: Some(1),
            write_all: None,
            manage_apps: false,
            manage_nodes: false,
            call: true,
            provide: true,
            provide_names: Vec::new(),
        }],
        &[],
    );

    let mut store = SqliteStore::open(&path, identity()).unwrap();
    let app = store
        .transaction(|tx| tx.app_by_id(app_id))
        .unwrap()
        .unwrap();
    assert!(app.grants.provide_patterns.is_empty());
    assert_eq!(app.grants.call_patterns, ["*"]);

    let mut host = TestHost { next: 0, now: 100 };
    let outcome = registry::register(
        &mut store,
        &mut host,
        &credential,
        manifest("ledger/balance"),
    );
    assert!(matches!(outcome, Err(Error::Forbidden)), "{outcome:?}");
}

#[test]
fn migrated_legacy_management_rows_are_revoked_in_the_migration() {
    let mut t = Test::new();
    let path = t.path.join("node.db");
    t.store = SqliteStore::open(":memory:", identity()).unwrap();
    let incomplete_id = AppId([0x91; 32]);
    let incomplete_credential = Credential::from_bytes([0x92; 32]);
    let node_admin_id = AppId([0x93; 32]);
    let node_admin_credential = Credential::from_bytes([0x94; 32]);
    let ordinary_id = AppId([0x95; 32]);
    let ordinary_credential = Credential::from_bytes([0x96; 32]);
    let family: [u8; 32] = [0x51; 32];
    let code: [u8; 32] = [0x52; 32];
    rewrite_as_v25(
        &path,
        &[
            LegacyV25App {
                id: incomplete_id,
                credential: incomplete_credential.clone(),
                read_all: Some(0),
                write_all: Some(0),
                manage_apps: true,
                manage_nodes: false,
                call: true,
                provide: true,
                provide_names: vec!["wiki/admin"],
            },
            LegacyV25App {
                id: node_admin_id,
                credential: node_admin_credential.clone(),
                read_all: Some(1),
                write_all: Some(1),
                manage_apps: false,
                manage_nodes: true,
                call: false,
                provide: false,
                provide_names: Vec::new(),
            },
            LegacyV25App {
                id: ordinary_id,
                credential: ordinary_credential.clone(),
                read_all: Some(1),
                write_all: None,
                manage_apps: false,
                manage_nodes: false,
                call: false,
                provide: true,
                provide_names: vec!["wiki/ordinary"],
            },
        ],
        &[LegacyV25Interpreter {
            provider: [3; 32],
            app: incomplete_id,
            name: "wiki/admin",
            manifest: legacy_v1_manifest("wiki/admin"),
            status: 1,
            approved_at: Some(10),
        }],
    );
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute(
            "INSERT INTO oauth_clients(app,name,redirect) VALUES(?1,'legacy admin','')",
            params![incomplete_id.0],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO oauth_families(id,app,expires_at) VALUES(?1,?2,9000000000000)",
            params![family, incomplete_id.0],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO oauth_codes
                 (digest,app,redirect,challenge,generation,expires_at,family)
                 VALUES(?1,?2,'',?3,0,9000000000000,?4)",
            params![code, incomplete_id.0, [0u8; 32], family],
        )
        .unwrap();
    }

    let mut store = SqliteStore::open(&path, identity()).unwrap();
    for (id, credential) in [
        (incomplete_id, &incomplete_credential),
        (node_admin_id, &node_admin_credential),
    ] {
        let app = store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
        assert!(app.revoked);
        assert_eq!(app.grants, Grants::default());
        assert!(app.grants.provide_patterns.is_empty());
        assert!(app.grants.call_patterns.is_empty());
        assert!(matches!(
            harmion_node::access::permissions(&mut store, credential.clone(), 100),
            Err(Error::Unauthenticated)
        ));
    }
    let ordinary = store
        .transaction(|tx| tx.app_by_id(ordinary_id))
        .unwrap()
        .unwrap();
    assert!(!ordinary.revoked);
    assert_eq!(ordinary.grants.provide_patterns, ["wiki/ordinary"]);
    let registration = store
        .transaction(|tx| tx.interpreter_registration(ProviderId([3; 32])))
        .unwrap()
        .unwrap();
    assert_eq!(registration.status, ProviderStatus::Superseded);
    store
        .transaction(|tx| {
            assert!(!tx.oauth_app_has_family(incomplete_id, 0)?);
            assert!(tx.oauth_code(code)?.is_none());
            Ok(())
        })
        .unwrap();

    // Startup's legacy-admin step is a no-op and must not revoke a normal v2
    // app that carries full read/write plus wildcard patterns.
    assert_eq!(app::revoke_legacy_admin_apps(&mut store).unwrap(), 0);
    let mut host = TestHost {
        next: 500_000,
        now: 100,
    };
    let (full_id, full_credential) = app::issue_app(
        &mut store,
        &mut host,
        Actor::Owner,
        Grants::administrator(),
        10_000_000,
    )
    .unwrap();
    assert_eq!(app::revoke_legacy_admin_apps(&mut store).unwrap(), 0);
    let full = store
        .transaction(|tx| tx.app_by_id(full_id))
        .unwrap()
        .unwrap();
    assert!(!full.revoked);
    assert_eq!(full.grants, Grants::administrator());
    assert!(harmion_node::access::permissions(&mut store, full_credential, 100).is_ok());
}
