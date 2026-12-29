use harmion_domain::*;
use harmion_node::{
    Error,
    access::{self, Credential, Filter, Grants},
    application::{self as app, Host},
    connect,
    interpreter::registry,
    oauth,
    storage::{Identity, Store},
};
use harmion_protocol::connect::{
    CONNECTION_TTL_SECONDS, ConnectionOffer, ConnectionStatus, MAX_PENDING_CONNECTIONS,
    decode_offer,
};
use harmion_protocol::interpreter::{
    CONTRACT_VERSION, DefaultQuery, ProviderRegistration, ProviderStatus,
};
use harmion_protocol::{FilterSpec, GrantSpec, LogEpoch};
use harmion_store_sqlite::SqliteStore;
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
        let path =
            std::env::temp_dir().join(format!("harmion-connect-test-{}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let mut store = SqliteStore::open(path.join("node.db"), identity()).unwrap();
        let mut host = TestHost {
            next: n * 100_000,
            now: 100,
        };
        let (_, admin) = app::seed_test_app(&mut store, &mut host, i64::MAX).unwrap();
        Self {
            path,
            store,
            host,
            admin,
        }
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
fn manifest() -> ProviderRegistration {
    manifest_named("ledger/balance")
}
fn manifest_named(name: &str) -> ProviderRegistration {
    ProviderRegistration {
        name: name.into(),
        contract_version: CONTRACT_VERSION,
        input_schema: json!({"type": "object"}),
        output_schema: json!({"type": "object"}),
        default_query: Some(DefaultQuery {
            kinds: vec!["ledger".into()],
        }),
    }
}
fn multi_offer(name: &str, provider_names: &[&str]) -> ConnectionOffer {
    ConnectionOffer {
        version: harmion_protocol::connect::CONNECTION_VERSION,
        name: name.into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            call: true,
            provide: true,
            provide_names: provider_names.iter().map(|name| (*name).into()).collect(),
        },
        provider: None,
        providers: provider_names
            .iter()
            .map(|name| manifest_named(name))
            .collect(),
        provider_replace: false,
    }
}
fn offer(name: &str, provider: bool) -> ConnectionOffer {
    ConnectionOffer {
        version: harmion_protocol::connect::CONNECTION_VERSION,
        name: name.into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            call: true,
            provide: provider,
            provide_names: if provider {
                vec!["ledger/balance".into()]
            } else {
                Vec::new()
            },
        },
        provider: provider.then(manifest),
        providers: Vec::new(),
        provider_replace: false,
    }
}

#[test]
fn integrated_connection_grants_app_and_provider_and_issues_tokens() {
    let mut t = Test::new();
    let offer = offer("AntiWebUI", true);
    decode_offer(&serde_json::to_vec(&offer).unwrap()).unwrap();
    let started = connect::start(&mut t.store, &mut t.host, offer.clone()).unwrap();
    assert_eq!(
        connect::status(&mut t.store, &mut t.host, started.id, started.secret)
            .unwrap()
            .status,
        "pending"
    );
    assert_eq!(
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now)
            .unwrap()
            .len(),
        1
    );
    let approved = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    assert_eq!(approved.status, ConnectionStatus::Approved);
    let provider = approved.provider.unwrap();
    assert_eq!(
        registry::describe(
            &mut t.store,
            harmion_node::access::Actor::Owner,
            t.host.now,
            provider
        )
        .unwrap()
        .status,
        ProviderStatus::Approved
    );
    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    assert_eq!(completion.provider, Some(provider));
    assert_eq!(completion.provider_name.as_deref(), Some("ledger/balance"));
    let tokens =
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code)
            .unwrap();
    let permissions = access::permissions(&mut t.store, &tokens.access, t.host.now).unwrap();
    assert_eq!(permissions.read, Some(Filter::All));
    assert!(permissions.call);
    assert!(permissions.provide);
    assert_eq!(
        permissions.provide_names,
        ["ledger/balance".to_string()].into()
    );
    assert!(matches!(
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret),
        Err(Error::ConnectionCompleted)
    ));
    assert!(matches!(
        connect::status(&mut t.store, &mut t.host, started.id, [0; 32]),
        Err(Error::ConnectionNotFound)
    ));
}

#[test]
fn connection_denial_and_expiry_are_terminal() {
    let mut t = Test::new();
    let denied = connect::start(&mut t.store, &mut t.host, offer("Denied", false)).unwrap();
    connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        denied.id,
        false,
        false,
        None,
    )
    .unwrap();
    assert!(matches!(
        connect::complete(&mut t.store, &mut t.host, denied.id, denied.secret),
        Err(Error::ConnectionDenied)
    ));
    let expired = connect::start(&mut t.store, &mut t.host, offer("Expired", false)).unwrap();
    t.host.now += (CONNECTION_TTL_SECONDS + 1) * 1_000_000;
    assert_eq!(
        connect::status(&mut t.store, &mut t.host, expired.id, expired.secret)
            .unwrap()
            .status,
        "expired"
    );
    assert!(matches!(
        connect::complete(&mut t.store, &mut t.host, expired.id, expired.secret),
        Err(Error::ConnectionExpired)
    ));
    t.host.now += 8 * 24 * 60 * 60 * 1_000_000;
    let fresh = connect::start(&mut t.store, &mut t.host, offer("Fresh", false)).unwrap();
    let listed =
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, fresh.id);
}

#[test]
fn only_the_request_secret_can_withdraw_a_pending_connection() {
    let mut t = Test::new();
    let pending = connect::start(&mut t.store, &mut t.host, offer("Pending", false)).unwrap();
    assert!(matches!(
        connect::cancel(&mut t.store, pending.id, [0; 32]),
        Err(Error::ConnectionNotFound)
    ));
    assert!(
        t.store
            .transaction(|tx| tx.connection_request(pending.id))
            .unwrap()
            .is_some(),
        "a caller without the request secret must not remove the request"
    );
    assert!(connect::cancel(&mut t.store, pending.id, pending.secret).unwrap());
    assert!(
        t.store
            .transaction(|tx| tx.connection_request(pending.id))
            .unwrap()
            .is_none()
    );
    let count = t
        .store
        .transaction(|tx| tx.connection_request_count(t.host.now))
        .unwrap();
    assert_eq!(count, 0);
    assert!(matches!(
        connect::cancel(&mut t.store, pending.id, pending.secret),
        Err(Error::ConnectionNotFound)
    ));

    let approved = connect::start(&mut t.store, &mut t.host, offer("Approved", false)).unwrap();
    connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        approved.id,
        true,
        false,
        None,
    )
    .unwrap();
    assert!(!connect::cancel(&mut t.store, approved.id, approved.secret).unwrap());
    let listed =
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, approved.id);
    assert_eq!(listed[0].status, ConnectionStatus::Approved);
}

#[test]
fn provider_replacement_requires_explicit_owner_approval() {
    let mut t = Test::new();
    let first = connect::start(&mut t.store, &mut t.host, offer("First", true)).unwrap();
    let first_approval = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        first.id,
        true,
        false,
        None,
    )
    .unwrap();
    let first_provider = first_approval.provider.unwrap();
    connect::complete(&mut t.store, &mut t.host, first.id, first.secret).unwrap();

    let second = connect::start(&mut t.store, &mut t.host, offer("Second", true)).unwrap();
    assert!(matches!(
        connect::approve(
            &mut t.store,
            &mut t.host,
            harmion_node::access::Actor::Owner,
            second.id,
            true,
            false,
            None
        ),
        Err(Error::InterpreterNameConflict)
    ));
    let second_approval = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        second.id,
        true,
        true,
        None,
    )
    .unwrap();
    assert_eq!(second_approval.replaced, Some(first_provider));
    assert_eq!(
        registry::describe(
            &mut t.store,
            harmion_node::access::Actor::Owner,
            t.host.now,
            first_provider
        )
        .unwrap()
        .status,
        ProviderStatus::Superseded
    );
}

#[test]
fn multi_provider_connection_registers_all_and_persists_ids() {
    let mut t = Test::new();
    let names = ["wiki/backlinks", "wiki/outline", "wiki/transclude"];
    let expected_names = names
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let started = connect::start(&mut t.store, &mut t.host, multi_offer("Wiki", &names)).unwrap();
    let pending =
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(pending[0].provider_names().unwrap(), expected_names);

    let approved = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    let providers = approved.providers.clone();
    assert_eq!(providers.len(), 3);
    assert_eq!(approved.provider, Some(providers[0]));
    assert_eq!(approved.provider_names, expected_names);
    assert_eq!(approved.replaced_providers, Vec::new());
    for provider in &providers {
        assert_eq!(
            registry::describe(
                &mut t.store,
                harmion_node::access::Actor::Owner,
                t.host.now,
                *provider
            )
            .unwrap()
            .status,
            ProviderStatus::Approved
        );
    }
    let view = connect::status(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    assert_eq!(view.provider_name.as_deref(), Some("wiki/backlinks"));
    assert_eq!(view.provider_names, expected_names);

    // The unpacked `providers` column must round-trip through a real reopen.
    let path = t.path.join("node.db");
    t.store = SqliteStore::open(&path, identity()).unwrap();
    let listed =
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(listed[0].provider_ids, providers);
    assert_eq!(listed[0].provider_id, Some(providers[0]));
    assert_eq!(listed[0].provider_names().unwrap(), expected_names);

    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    assert_eq!(completion.providers, providers);
    assert_eq!(completion.provider_names, expected_names);
    assert_eq!(completion.provider, Some(providers[0]));
    assert_eq!(completion.provider_name.as_deref(), Some("wiki/backlinks"));
}

#[test]
fn one_provider_name_conflict_rejects_the_whole_multi_provider_request() {
    let mut t = Test::new();
    let first = connect::start(
        &mut t.store,
        &mut t.host,
        multi_offer("First", &["wiki/backlinks"]),
    )
    .unwrap();
    let first_provider = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        first.id,
        true,
        false,
        None,
    )
    .unwrap()
    .provider
    .unwrap();

    let second = connect::start(
        &mut t.store,
        &mut t.host,
        multi_offer("Second", &["wiki/backlinks", "wiki/outline"]),
    )
    .unwrap();
    assert!(matches!(
        connect::approve(
            &mut t.store,
            &mut t.host,
            harmion_node::access::Actor::Owner,
            second.id,
            true,
            false,
            None
        ),
        Err(Error::InterpreterNameConflict)
    ));
    // The conflicting approval must not leave the other manifest registered.
    let registrations =
        registry::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0].provider, first_provider);

    let approved = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        second.id,
        true,
        true,
        None,
    )
    .unwrap();
    assert_eq!(approved.providers.len(), 2);
    assert_eq!(approved.replaced_providers, vec![first_provider]);
}

#[test]
fn legacy_single_object_manifest_row_still_approves_and_completes() {
    let mut t = Test::new();
    let started = connect::start(&mut t.store, &mut t.host, offer("Legacy", true)).unwrap();
    let sql = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    sql.execute(
        "UPDATE connection_requests SET provider_manifest=?2,providers='[]' WHERE id=?1",
        rusqlite::params![
            started.id.0.as_slice(),
            serde_json::to_vec(&manifest()).unwrap()
        ],
    )
    .unwrap();
    drop(sql);

    let approved = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    let provider = approved.provider.unwrap();
    // Pre-v18 rows have no Provider ID array; completion falls back to `provider`.
    let sql = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    sql.execute(
        "UPDATE connection_requests SET providers='[]' WHERE id=?1",
        rusqlite::params![started.id.0.as_slice()],
    )
    .unwrap();
    drop(sql);

    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    assert_eq!(completion.providers, vec![provider]);
    assert_eq!(completion.provider, Some(provider));
    assert_eq!(completion.provider_name.as_deref(), Some("ledger/balance"));
}

#[test]
fn schema_v17_database_upgrades_and_keeps_existing_connection_rows() {
    let mut t = Test::new();
    let started = connect::start(&mut t.store, &mut t.host, offer("Existing", true)).unwrap();
    let path = t.path.join("node.db");
    let store = std::mem::replace(
        &mut t.store,
        SqliteStore::open(":memory:", identity()).unwrap(),
    );
    drop(store);

    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "ALTER TABLE connection_requests DROP COLUMN providers; PRAGMA user_version=17;",
    )
    .unwrap();
    drop(sql);

    t.store = SqliteStore::open(&path, identity()).unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = sql
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 25);
    let columns: i64 = sql
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('connection_requests') WHERE name='providers'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(columns, 1);
    drop(sql);

    let listed =
        connect::list(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, started.id);
    assert_eq!(
        listed[0].provider_names().unwrap(),
        ["ledger/balance".to_string()]
    );
    assert!(listed[0].provider_ids.is_empty());
}

#[test]
fn approval_can_set_an_app_deadline() {
    let mut t = Test::new();
    let started = connect::start(&mut t.store, &mut t.host, offer("Expiry", false)).unwrap();
    let now = t.host.now;
    let deadline = now + 30 * 24 * 60 * 60 * 1_000_000;
    let approved = connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        Some(deadline),
    )
    .unwrap();
    let app = approved.app.expect("approved app");
    let apps =
        app::list_apps(&mut t.store, harmion_node::access::Actor::Owner, t.host.now).unwrap();
    let stored = apps.iter().find(|candidate| candidate.id == app).unwrap();
    assert_eq!(stored.expires_at, deadline);

    let other = connect::start(&mut t.store, &mut t.host, offer("Expiry2", false)).unwrap();
    assert!(matches!(
        connect::approve(
            &mut t.store,
            &mut t.host,
            harmion_node::access::Actor::Owner,
            other.id,
            true,
            false,
            Some(now - 1),
        ),
        Err(Error::InvalidRequest)
    ));
}

#[test]
fn capacity_evicts_the_oldest_unapproved_connection() {
    let mut t = Test::new();
    let mut ids = Vec::new();
    for index in 0..MAX_PENDING_CONNECTIONS {
        t.host.now += 1;
        let started = connect::start(
            &mut t.store,
            &mut t.host,
            offer(&format!("App {index}"), false),
        )
        .unwrap();
        ids.push(started.id);
    }
    t.host.now += 1;
    let now = t.host.now;
    let newest = connect::start(&mut t.store, &mut t.host, offer("Newest", false)).unwrap();
    let count = t
        .store
        .transaction(|tx| tx.connection_request_count(now))
        .unwrap();
    assert_eq!(count, MAX_PENDING_CONNECTIONS);
    assert!(
        t.store
            .transaction(|tx| tx.connection_request(ids[0]))
            .unwrap()
            .is_none(),
        "the oldest pending request is evicted"
    );
    assert!(
        t.store
            .transaction(|tx| tx.connection_request(newest.id))
            .unwrap()
            .is_some(),
        "the new request is accepted"
    );
}

#[test]
fn connection_code_is_single_use_and_expires_after_sixty_seconds() {
    let mut t = Test::new();
    let started = connect::start(&mut t.store, &mut t.host, offer("Code expiry", false)).unwrap();
    connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    assert!(matches!(
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret),
        Err(Error::ConnectionCompleted)
    ));
    let issued_at = t.host.now;
    t.host.now = issued_at + 60 * 1_000_000;
    assert!(matches!(
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code),
        Err(Error::OAuthInvalidGrant)
    ));
}

#[test]
fn replaying_a_consumed_connection_code_revokes_the_family() {
    let mut t = Test::new();
    let started = connect::start(&mut t.store, &mut t.host, offer("Code replay", false)).unwrap();
    connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    let tokens =
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code)
            .unwrap();
    assert_eq!(
        access::permissions(&mut t.store, &tokens.access, t.host.now).unwrap(),
        Grants {
            read: Some(Filter::All),
            call: true,
            provide: false,
            ..Grants::default()
        }
    );
    assert!(matches!(
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code),
        Err(Error::OAuthInvalidGrant)
    ));
    assert!(matches!(
        access::permissions(&mut t.store, &tokens.access, t.host.now),
        Err(Error::Unauthenticated)
    ));
    assert!(matches!(
        oauth::refresh(&mut t.store, &mut t.host, completion.app, tokens.refresh),
        Err(Error::OAuthInvalidGrant)
    ));
}

#[test]
fn replaying_an_expired_consumed_connection_code_still_revokes_the_family() {
    let mut t = Test::new();
    let started = connect::start(
        &mut t.store,
        &mut t.host,
        offer("Code replay expiry", false),
    )
    .unwrap();
    connect::approve(
        &mut t.store,
        &mut t.host,
        harmion_node::access::Actor::Owner,
        started.id,
        true,
        false,
        None,
    )
    .unwrap();
    let completion =
        connect::complete(&mut t.store, &mut t.host, started.id, started.secret).unwrap();
    let tokens =
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code)
            .unwrap();
    // Past the code TTL the expiry check used to run before reuse detection.
    t.host.now += 60 * 1_000_000;
    assert!(matches!(
        oauth::exchange_connection_code(&mut t.store, &mut t.host, completion.app, completion.code),
        Err(Error::OAuthInvalidGrant)
    ));
    assert!(matches!(
        access::permissions(&mut t.store, &tokens.access, t.host.now),
        Err(Error::Unauthenticated)
    ));
    assert!(matches!(
        oauth::refresh(&mut t.store, &mut t.host, completion.app, tokens.refresh),
        Err(Error::OAuthInvalidGrant)
    ));
}

#[test]
fn oauth_access_tokens_for_management_grants_never_authenticate() {
    use harmion_node::access::App;
    use harmion_protocol::AppId;

    let mut t = Test::new();
    let now = t.host.now;
    let cases = [
        (
            "manage-apps",
            Credential::from_bytes([41; 32]),
            AppId([51; 32]),
            Grants {
                manage_apps: true,
                ..Grants::default()
            },
        ),
        (
            "manage-nodes",
            Credential::from_bytes([42; 32]),
            AppId([52; 32]),
            Grants {
                manage_nodes: true,
                ..Grants::default()
            },
        ),
    ];
    for (label, credential, app_id, grants) in cases {
        let access_verifier = credential.verifier();
        let app_verifier = app_id.0;
        let family = app_id.0;
        t.store
            .transaction(move |tx| {
                tx.insert_app(&App {
                    id: app_id,
                    verifier: app_verifier,
                    expires_at: i64::MAX,
                    revoked: false,
                    grants,
                })?;
                tx.put_oauth_client(&harmion_node::oauth::Client {
                    id: app_id,
                    name: "oauth-test".into(),
                    redirect: String::new(),
                })?;
                tx.put_oauth_family(family, app_id, i64::MAX)?;
                tx.put_oauth_access(access_verifier, family, now + 60_000_000)
            })
            .unwrap();
        assert!(
            matches!(
                access::permissions(&mut t.store, &credential, now),
                Err(Error::Unauthenticated)
            ),
            "{label} OAuth token must not authenticate"
        );
    }

    // A non-management OAuth app still authenticates through the same path.
    let credential = Credential::from_bytes([43; 32]);
    let verifier = credential.verifier();
    t.store
        .transaction(move |tx| {
            tx.insert_app(&App {
                id: AppId([53; 32]),
                verifier: [53; 32],
                expires_at: i64::MAX,
                revoked: false,
                grants: Grants {
                    read: Some(Filter::All),
                    ..Grants::default()
                },
            })?;
            tx.put_oauth_client(&harmion_node::oauth::Client {
                id: AppId([53; 32]),
                name: "oauth-control".into(),
                redirect: String::new(),
            })?;
            tx.put_oauth_family([53; 32], AppId([53; 32]), i64::MAX)?;
            tx.put_oauth_access(verifier, [53; 32], now + 60_000_000)
        })
        .unwrap();
    assert_eq!(
        access::permissions(&mut t.store, &credential, now)
            .unwrap()
            .read,
        Some(Filter::All)
    );
}
