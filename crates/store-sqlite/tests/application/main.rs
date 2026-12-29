use harmion_domain::*;
use harmion_node::{
    Error,
    access::{Actor, Credential, Filter, Grants},
    application::{self as app, Host, TokenFormat},
    storage::{Identity, Store, read_graph},
};
use harmion_protocol::{
    AppId, Command, EditToken, LogEpoch, RequestId, SaveRequest, query::Condition,
};
use harmion_store_sqlite::SqliteStore;
use std::{
    collections::{BTreeMap, BTreeSet},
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

fn connection_tokens(t: &mut Test) -> (AppId, harmion_node::oauth::Tokens) {
    let offer = harmion_protocol::connect::ConnectionOffer {
        version: harmion_protocol::connect::CONNECTION_VERSION,
        name: "example".into(),
        client_id: None,
        grants: harmion_protocol::GrantSpec {
            read: Some(harmion_protocol::FilterSpec::All),
            write: Some(harmion_protocol::FilterSpec::All),
            provide_patterns: Vec::new(),
            call_patterns: Vec::new(),
        },
        providers: Vec::new(),
        provider_replace: false,
    };
    let started = harmion_node::connect::start(&mut t.store, &mut t.host, offer).unwrap();
    harmion_node::connect::approve(
        &mut t.store,
        &mut t.host,
        Actor::Owner,
        started.id,
        harmion_node::connect::ApprovalOptions {
            allow: true,
            ..Default::default()
        },
    )
    .unwrap();
    let completion =
        harmion_node::connect::complete(&mut t.store, &mut t.host, started.id, started.secret)
            .unwrap();
    let tokens = harmion_node::oauth::exchange_connection_code(
        &mut t.store,
        &mut t.host,
        completion.app,
        completion.code,
    )
    .unwrap();
    (completion.app, tokens)
}

#[test]
fn connection_tokens_use_persisted_deadlines_and_expire_access() {
    use harmion_node::{access, oauth};
    let mut t = Test::new();
    let (app, tokens) = connection_tokens(&mut t);
    let issued_at = t.host.now;
    assert_eq!(
        access::permissions(&mut t.store, &tokens.access, t.host.now).unwrap(),
        read_write()
    );
    t.restart();
    t.host.now = issued_at + 60_000_000;
    assert_eq!(
        access::permissions(&mut t.store, &tokens.access, t.host.now).unwrap(),
        read_write()
    );
    t.host.now = issued_at + 600_000_000;
    assert!(matches!(
        access::permissions(&mut t.store, &tokens.access, t.host.now),
        Err(Error::Unauthenticated)
    ));
    let rotated = oauth::refresh(&mut t.store, &mut t.host, app, tokens.refresh).unwrap();
    assert_eq!(
        access::permissions(&mut t.store, &rotated.access, t.host.now).unwrap(),
        read_write()
    );
    t.host.now = issued_at + 30 * 24 * 60 * 60 * 1_000_000;
    assert!(matches!(
        oauth::refresh(&mut t.store, &mut t.host, app, rotated.refresh),
        Err(Error::OAuthInvalidGrant)
    ));
}

#[test]
fn replaying_a_just_rotated_refresh_token_does_not_revoke_the_family() {
    use harmion_node::{access, oauth};
    let mut t = Test::new();
    let (client, tokens) = connection_tokens(&mut t);
    let now = t.host.now;
    assert!(
        t.store
            .transaction(|tx| tx.oauth_app_has_family(client, now))
            .unwrap()
    );

    // The first rotation consumes the original refresh token.
    let rotated = oauth::refresh(&mut t.store, &mut t.host, client, tokens.refresh).unwrap();
    // Retrying with that token inside the grace window is a lost response, not
    // reuse: it gets a fresh pair and the family survives.
    let replayed = oauth::refresh(&mut t.store, &mut t.host, client, tokens.refresh).unwrap();
    assert_eq!(
        access::permissions(&mut t.store, &replayed.access, t.host.now).unwrap(),
        read_write()
    );
    oauth::refresh(&mut t.store, &mut t.host, client, rotated.refresh).unwrap();

    // Past the window the same presentation is reuse and revokes the family.
    t.host.now += oauth::REFRESH_REPLAY_GRACE + 1;
    assert!(matches!(
        oauth::refresh(&mut t.store, &mut t.host, client, tokens.refresh),
        Err(Error::OAuthInvalidGrant)
    ));
    assert!(matches!(
        oauth::refresh(&mut t.store, &mut t.host, client, replayed.refresh),
        Err(Error::OAuthInvalidGrant)
    ));
    let now = t.host.now;
    assert!(
        !t.store
            .transaction(|tx| tx.oauth_app_has_family(client, now))
            .unwrap()
    );
}

#[test]
fn v3_peer_migration_preserves_tls_binding_and_separates_iroh_keys() {
    use harmion_node::membership::{self, Peer, PeerKey};
    let mut t = Test::new();
    let _admin = t.admin.clone();
    // Simulate a deployed v3 database, retaining all other state.
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    db.execute_batch("DROP TABLE sync_failures; DROP TABLE sync_observations;
        DROP TABLE oauth_refresh; DROP TABLE oauth_access; DROP TABLE oauth_families;
        DROP TABLE oauth_codes; DROP TABLE oauth_clients;
        DROP TABLE grant_generations; DROP TABLE content_changes;
        DROP TABLE query_cursors; DROP TABLE query_basis; DROP TABLE query_sessions;
        DROP TABLE search_basis; DROP TABLE content_records;
        DROP TABLE search_elements; DROP TABLE search_attributes; DROP TABLE search_kinds; DROP TABLE search_contents;
        DROP TABLE membership_identity; DROP TABLE membership_recovery_roots; DROP TABLE membership_root; DROP TABLE membership_log; DROP TABLE membership_cursors; DROP TABLE identity_pins; DROP TABLE https_state; DROP TABLE https_challenges; DROP TABLE https_rate; DROP TABLE peers; CREATE TABLE peers(node BLOB PRIMARY KEY, certificate BLOB UNIQUE NOT NULL, endpoint TEXT NOT NULL, retired INTEGER NOT NULL); PRAGMA user_version=3;").unwrap();
    db.execute(
        "INSERT INTO peers VALUES(?1,?2,?3,0)",
        rusqlite::params![[8u8; 32], [9u8; 32], "127.0.0.1:1"],
    )
    .unwrap();
    drop(db);
    t.restart();
    let tls = t
        .store
        .transaction(|tx| tx.peer(NodeId([8; 32])))
        .unwrap()
        .unwrap();
    assert_eq!(tls.key, PeerKey::TlsCertificate(vec![9; 32]));
    let peer = Peer {
        node: NodeId([7; 32]),
        key: PeerKey::Iroh([9; 32]),
        endpoint: String::new(),
        retired: false,
    };
    membership::approve(
        &mut t.store,
        100,
        Actor::Owner,
        identity().cluster,
        peer.clone(),
    )
    .unwrap();
    t.restart();
    assert_eq!(
        t.store.transaction(|tx| tx.peer(peer.node)).unwrap(),
        Some(peer.clone())
    );
    let replacement = Peer {
        key: PeerKey::Iroh([10; 32]),
        ..peer.clone()
    };
    assert!(matches!(
        membership::approve(
            &mut t.store,
            100,
            Actor::Owner,
            identity().cluster,
            replacement
        ),
        Err(Error::IdentityMismatch)
    ));
    membership::retire(&mut t.store, 100, Actor::Owner, peer.node).unwrap();
    assert!(matches!(
        membership::approve(&mut t.store, 100, Actor::Owner, identity().cluster, peer),
        Err(Error::PeerRetired)
    ));
}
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
            std::env::temp_dir().join(format!("harmion-app-test-{}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let mut store = SqliteStore::open(path.join("node.db"), identity()).unwrap();
        let mut host = TestHost {
            next: n * 100_000,
            now: 100,
        };
        let (_, admin) = app::seed_test_app(&mut store, &mut host, 10_000).unwrap();
        Self {
            path,
            store,
            host,
            admin,
        }
    }
    fn issue(&mut self, grants: Grants) -> (AppId, Credential) {
        app::issue_app(&mut self.store, &mut self.host, Actor::Owner, grants, 1000).unwrap()
    }
    fn create(&mut self) -> app::SaveResult {
        app::save(
            &mut self.store,
            &mut self.host,
            &self.admin,
            &create_request(1),
        )
        .unwrap()
    }
    fn get(&mut self, credential: &Credential) -> app::ReadView {
        app::get(&mut self.store, &mut self.host, credential, content()).unwrap()
    }
    fn save(
        &mut self,
        credential: &Credential,
        n: u8,
        command: Command,
    ) -> Result<app::SaveResult, Error> {
        app::save(
            &mut self.store,
            &mut self.host,
            credential,
            &request(n, command),
        )
    }
    fn count(&mut self) -> usize {
        self.store
            .transaction(|tx| Ok(tx.entries()?.len()))
            .unwrap()
    }
    fn snapshot(&mut self) -> ContentSnapshot {
        self.store
            .transaction(|tx| Ok(read_graph(tx)?.snapshot(content()).unwrap()))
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
fn content() -> ContentId {
    ContentId([1; 32])
}
fn attr() -> Field {
    Field::Attribute {
        namespace: "app".into(),
        key: "title".into(),
    }
}
fn body(s: &str) -> BTreeMap<Field, Value> {
    BTreeMap::from([(Field::Body, Value::Body(s.into()))])
}
fn request(n: u8, command: Command) -> SaveRequest {
    SaveRequest {
        request_id: RequestId([n; 32]),
        content_id: content(),
        command,
    }
}
fn create_request(n: u8) -> SaveRequest {
    let mut fields = body("base");
    fields.insert(Field::Kind("wiki".into()), Value::Kind(true));
    fields.insert(
        attr(),
        Value::Attribute(AttributeValue::String("title".into())),
    );
    request(n, Command::Create { fields })
}
fn read_write() -> Grants {
    Grants {
        read: Some(Filter::All),
        write: Some(Filter::All),
        ..Grants::default()
    }
}
fn wiki() -> Filter {
    Filter::Kinds(BTreeSet::from(["wiki".into()]))
}

mod mutations;
mod search;
mod subscription_query;
mod tokens_batch;
