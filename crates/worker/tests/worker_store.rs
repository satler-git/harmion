//! Worker SQL store over a real SQLite host, with the signed-HTTPS entry.
//!
//! The test host plays the Durable Object boundary: one synchronous transaction
//! and a physical sync gate. It is a native test double, not a Cloudflare
//! deployment.
use harmion_domain::{
    Action as UpdateAction, Change, ClusterId, ContentId, Field, NodeId, Update, UpdateId, Value,
};
use harmion_node::{
    Error,
    https_peer::{ChallengeStore, Config},
    identity::Provenance,
    membership_state::{self, MembershipSigner},
    storage::{Identity, OriginalStream, Store},
};
use harmion_protocol::{
    LogEntry, LogEpoch, Page, PeerCommand, PeerReply, PeerRequest, Record, encode_peer_request,
    hex,
    https_peer::{Body, Commitment, Common, ExchangeContext, Frame, PayloadClass, ResponseResult},
    membership::{Action, Binding, Certificate, Member, Statement},
};
use harmion_worker::outbound::{outbound_peer_hexes, outbound_sync_target};
use harmion_worker::{
    HostContext, MemoryKv, Request, SqlHost, SqlTransaction, SqlValue, StoreCache,
    WorkerChallenges, WorkerStore, entry,
};
use rusqlite::{Connection, TransactionBehavior, types::Value as SqliteValue};
use std::path::{Path, PathBuf};

const CLUSTER: ClusterId = ClusterId([1; 32]);
const ORIGIN: &str = "https://server.example";
const HOST: &str = "server.example";

fn signer(n: u8) -> MembershipSigner {
    MembershipSigner::from_bytes(&[n; 32])
}
fn node(n: u8) -> NodeId {
    NodeId([n; 32])
}
fn member(n: u8) -> Member {
    let key = signer(n).public_key();
    Member {
        node: node(n),
        signing_key: key,
        binding: Binding::SignedHttps(key),
        endpoint: format!("https://client{n}.example"),
    }
}
fn entropy() -> impl FnMut() -> Result<[u8; 32], Error> {
    let mut n = 0u8;
    move || {
        n = n.wrapping_add(1);
        Ok([n; 32])
    }
}
fn config() -> Config {
    Config {
        origin: ORIGIN.to_owned(),
    }
}
fn common(sender: u8, audience: u8) -> Common {
    Common {
        cluster: CLUSTER,
        sender: node(sender),
        audience: node(audience),
        origin: ORIGIN.to_owned(),
    }
}

/// Native test double for the synchronous DO SQL boundary. Committed data is
/// durable in the database file; a failed callback rolls back.
struct RusqliteHost {
    connection: Connection,
    syncs: usize,
    /// Counts schema DDL statements, so a reopen can prove it runs none.
    ddl: std::rc::Rc<std::cell::Cell<usize>>,
    /// Counts SQL reads and writes so a page transaction's cost is observable.
    reads: std::rc::Rc<std::cell::Cell<usize>>,
    writes: std::rc::Rc<std::cell::Cell<usize>>,
    /// Counts membership log reads so entry ordering is observable.
    membership_reads: std::rc::Rc<std::cell::Cell<usize>>,
}

impl RusqliteHost {
    fn open(path: impl AsRef<Path>) -> Self {
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")
            .unwrap();
        Self {
            connection,
            syncs: 0,
            ddl: std::rc::Rc::new(std::cell::Cell::new(0)),
            reads: std::rc::Rc::new(std::cell::Cell::new(0)),
            writes: std::rc::Rc::new(std::cell::Cell::new(0)),
            membership_reads: std::rc::Rc::new(std::cell::Cell::new(0)),
        }
    }

    fn ddl_counter(&self) -> std::rc::Rc<std::cell::Cell<usize>> {
        self.ddl.clone()
    }

    fn read_counter(&self) -> std::rc::Rc<std::cell::Cell<usize>> {
        self.reads.clone()
    }

    fn write_counter(&self) -> std::rc::Rc<std::cell::Cell<usize>> {
        self.writes.clone()
    }

    fn membership_read_counter(&self) -> std::rc::Rc<std::cell::Cell<usize>> {
        self.membership_reads.clone()
    }
}

struct RusqliteTransaction<'a> {
    transaction: &'a rusqlite::Transaction<'a>,
    ddl: std::rc::Rc<std::cell::Cell<usize>>,
    reads: std::rc::Rc<std::cell::Cell<usize>>,
    writes: std::rc::Rc<std::cell::Cell<usize>>,
    membership_reads: std::rc::Rc<std::cell::Cell<usize>>,
}

fn to_sqlite(value: &SqlValue) -> SqliteValue {
    match value {
        SqlValue::Null => SqliteValue::Null,
        SqlValue::Int(value) => SqliteValue::Integer(*value),
        SqlValue::Blob(bytes) => SqliteValue::Blob(bytes.clone()),
        SqlValue::Text(text) => SqliteValue::Text(text.clone()),
    }
}

impl SqlTransaction for RusqliteTransaction<'_> {
    fn execute(
        &mut self,
        sql: &str,
        params: &[SqlValue],
    ) -> Result<usize, harmion_worker::HostError> {
        let params: Vec<SqliteValue> = params.iter().map(to_sqlite).collect();
        self.writes.set(self.writes.get() + 1);
        if sql.trim_start().starts_with("CREATE") {
            self.ddl.set(self.ddl.get() + 1);
        }
        let changed = self
            .transaction
            .execute(sql, rusqlite::params_from_iter(params))
            .map_err(|error| harmion_worker::HostError(error.to_string()))?;
        Ok(changed)
    }

    fn query(
        &mut self,
        sql: &str,
        params: &[SqlValue],
    ) -> Result<Vec<Vec<SqlValue>>, harmion_worker::HostError> {
        let params: Vec<SqliteValue> = params.iter().map(to_sqlite).collect();
        self.reads.set(self.reads.get() + 1);
        if sql.contains("FROM membership_log") {
            self.membership_reads.set(self.membership_reads.get() + 1);
        }
        let mut statement = self
            .transaction
            .prepare(sql)
            .map_err(|error| harmion_worker::HostError(error.to_string()))?;
        let column_count = statement.column_count();
        let mut rows = statement
            .query(rusqlite::params_from_iter(params))
            .map_err(|error| harmion_worker::HostError(error.to_string()))?;
        let mut result = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|error| harmion_worker::HostError(error.to_string()))?
        {
            let mut values = Vec::with_capacity(column_count);
            for index in 0..column_count {
                let value = row
                    .get_ref(index)
                    .map_err(|error| harmion_worker::HostError(error.to_string()))?;
                values.push(match value {
                    rusqlite::types::ValueRef::Null => SqlValue::Null,
                    rusqlite::types::ValueRef::Integer(value) => SqlValue::Int(value),
                    rusqlite::types::ValueRef::Real(value) => SqlValue::Text(value.to_string()),
                    rusqlite::types::ValueRef::Text(text) => {
                        SqlValue::Text(String::from_utf8_lossy(text).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(bytes) => SqlValue::Blob(bytes.to_vec()),
                });
            }
            result.push(values);
        }
        Ok(result)
    }
}

impl SqlHost for RusqliteHost {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn SqlTransaction) -> Result<T, harmion_worker::HostError>,
    ) -> Result<T, harmion_worker::HostError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| harmion_worker::HostError(error.to_string()))?;
        let value = {
            let mut sql = RusqliteTransaction {
                transaction: &transaction,
                ddl: self.ddl.clone(),
                reads: self.reads.clone(),
                writes: self.writes.clone(),
                membership_reads: self.membership_reads.clone(),
            };
            f(&mut sql)?
        };
        transaction
            .commit()
            .map_err(|error| harmion_worker::HostError(error.to_string()))?;
        Ok(value)
    }
    fn sync(&mut self) -> Result<(), harmion_worker::HostError> {
        self.syncs += 1;
        Ok(())
    }
}

fn identity() -> Identity {
    Identity {
        cluster: CLUSTER,
        node: node(2),
        epoch: LogEpoch([2; 32]),
    }
}

fn record() -> Record {
    let hex = include_str!("../../../contracts/fixtures/create-v1.hex").trim();
    let bytes: Vec<_> = hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    Record::from_bytes(&bytes).unwrap()
}

fn create_record(content: u8, update: u8, body: &str) -> Record {
    let update_id = UpdateId([update; 32]);
    let update = Update {
        format_version: 1,
        cluster_id: CLUSTER,
        content_id: ContentId([content; 32]),
        root_id: update_id,
        update_id,
        author_node_id: node(3),
        edited_at: i64::from(update),
        action: UpdateAction::Create,
        basis: Default::default(),
        changes: [(
            Field::Body,
            Change {
                value: Value::Body(body.to_owned()),
                replaces: Default::default(),
            },
        )]
        .into(),
    };
    Record::from_update(update).unwrap()
}

fn edit_record(content: u8, update: u8, body: &str, root_update: u8) -> Record {
    let root_id = UpdateId([root_update; 32]);
    let update_id = UpdateId([update; 32]);
    let update = Update {
        format_version: 1,
        cluster_id: CLUSTER,
        content_id: ContentId([content; 32]),
        root_id,
        update_id,
        author_node_id: node(3),
        edited_at: i64::from(update),
        action: UpdateAction::Edit,
        basis: [root_id].into(),
        changes: [(
            Field::Body,
            Change {
                value: Value::Body(body.to_owned()),
                replaces: [root_id].into(),
            },
        )]
        .into(),
    };
    Record::from_update(update).unwrap()
}

fn temp_path(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

struct Test {
    path: PathBuf,
    store: WorkerStore<RusqliteHost>,
    challenges: WorkerChallenges<MemoryKv>,
    server: MembershipSigner,
    client: MembershipSigner,
    membership_reads: std::rc::Rc<std::cell::Cell<usize>>,
    /// Fresh per attempt, as the peer-v2 freshness rule requires. Spent
    /// challenge rows are reusable slots in the Worker store, so reusing a
    /// nonce for a different command is correctly rejected.
    nonce: [u8; 32],
}
impl Test {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "harmion-worker-store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let db = path.join("do.db");
        let host = RusqliteHost::open(&db);
        let membership_reads = host.membership_read_counter();
        let mut store = WorkerStore::open(host, identity()).unwrap();
        let server = signer(2);
        let client = signer(3);
        membership_state::initialize(&mut store, &server, member(2), true).unwrap();
        let admit = server
            .sign(Statement {
                cluster: CLUSTER,
                issuer: node(2),
                signing_key: server.public_key(),
                nonce: [7; 32],
                action: Action::Admit(member(3)),
            })
            .unwrap();
        store
            .transaction(|tx| membership_state::apply(tx, &[admit]))
            .unwrap();
        Self {
            path,
            store,
            challenges: WorkerChallenges::new(MemoryKv::new()),
            server,
            client,
            membership_reads,
            nonce: [4; 32],
        }
    }
    fn reopen(&mut self) {
        self.store =
            WorkerStore::open(RusqliteHost::open(self.path.join("do.db")), identity()).unwrap();
    }
    fn call(&mut self, path: &str, body: &[u8], now: i64) -> (u16, Vec<u8>) {
        let config = config();
        let context = HostContext {
            signer: &self.server,
            config: &config,
            local: identity(),
            now,
        };
        let response = entry::handle(
            &mut self.store,
            &mut self.challenges,
            &context,
            Request {
                method: "POST",
                path,
                host: Some(HOST),
                has_origin: false,
                body,
            },
            &mut entropy(),
        );
        (response.status, response.body)
    }
    fn class(command: &PeerCommand) -> PayloadClass {
        match command {
            PeerCommand::MembershipStatus
            | PeerCommand::MembershipCursor { .. }
            | PeerCommand::MembershipPage { .. }
            | PeerCommand::MembershipAccept(_) => PayloadClass::Evidence,
            _ => PayloadClass::Data,
        }
    }
    /// Runs the challenge and exchange for exact inner HPQ bytes and returns the
    /// final HTTP status plus the signed frame body.
    fn exchange_raw(&mut self, inner: Vec<u8>, class: PayloadClass, now: i64) -> (u16, Vec<u8>) {
        self.nonce[0] = self.nonce[0].wrapping_add(1);
        let nonce = self.nonce;
        let request = self
            .client
            .sign_challenge_request(
                common(3, 2),
                nonce,
                Commitment::from_request(&inner).unwrap(),
            )
            .unwrap();
        let (status, body) = self.call(
            harmion_protocol::https_peer::CHALLENGE_PATH,
            &request.encode().unwrap(),
            now,
        );
        assert_eq!(status, 200);
        let challenge = Frame::decode(&body).unwrap();
        let Body::Challenge {
            challenge_request_hash,
            client_nonce,
            generation,
            challenge_nonce,
            ..
        } = &challenge.body
        else {
            panic!("challenge")
        };
        let exchange = self
            .client
            .sign_exchange(
                common(3, 2),
                ExchangeContext {
                    challenge_request_hash: *challenge_request_hash,
                    challenge_hash: challenge.hash().unwrap(),
                    client_nonce: *client_nonce,
                    generation: *generation,
                    challenge_nonce: *challenge_nonce,
                },
                class,
                inner,
            )
            .unwrap();
        self.call(
            harmion_protocol::https_peer::EXCHANGE_PATH,
            &exchange.encode().unwrap(),
            now,
        )
    }
    fn exchange(&mut self, command: PeerCommand, now: i64) -> PeerReply {
        let inner = encode_peer_request(&PeerRequest {
            cluster: CLUSTER,
            node: node(3),
            command: command.clone(),
        })
        .unwrap();
        let class = Self::class(&command);
        let (status, body) = self.exchange_raw(inner, class, now);
        let response = Frame::decode(&body).unwrap();
        harmion_node::https_peer::verify_frame(&response, &self.server.public_key()).unwrap();
        let Body::Response { result, .. } = &response.body else {
            panic!("response")
        };
        match result {
            ResponseResult::Peer(bytes) => {
                assert_eq!(status, 200);
                harmion_protocol::decode_peer_response(bytes).unwrap().reply
            }
            ResponseResult::Error(error) => {
                assert_eq!(status, error.code.http_status());
                panic!("signed error {:?}", error.code)
            }
        }
    }
    fn accept_request(&mut self, page: Page) -> (u16, Vec<u8>) {
        let inner = encode_peer_request(&PeerRequest {
            cluster: CLUSTER,
            node: node(3),
            command: PeerCommand::Accept(page),
        })
        .unwrap();
        self.exchange_raw(inner, PayloadClass::Data, 1_000_000)
    }
    /// Runs challenge + exchange and returns the phase-two dispatch response
    /// directly, so its `wrote` flag is observable.
    fn dispatch_response(&mut self, command: PeerCommand, now: i64) -> entry::Response {
        let inner = encode_peer_request(&PeerRequest {
            cluster: CLUSTER,
            node: node(3),
            command: command.clone(),
        })
        .unwrap();
        self.nonce[0] = self.nonce[0].wrapping_add(1);
        let nonce = self.nonce;
        let request = self
            .client
            .sign_challenge_request(
                common(3, 2),
                nonce,
                Commitment::from_request(&inner).unwrap(),
            )
            .unwrap();
        let (status, body) = self.call(
            harmion_protocol::https_peer::CHALLENGE_PATH,
            &request.encode().unwrap(),
            now,
        );
        assert_eq!(status, 200);
        let challenge = Frame::decode(&body).unwrap();
        let Body::Challenge {
            challenge_request_hash,
            client_nonce,
            generation,
            challenge_nonce,
            ..
        } = &challenge.body
        else {
            panic!("challenge")
        };
        let exchange = self
            .client
            .sign_exchange(
                common(3, 2),
                ExchangeContext {
                    challenge_request_hash: *challenge_request_hash,
                    challenge_hash: challenge.hash().unwrap(),
                    client_nonce: *client_nonce,
                    generation: *generation,
                    challenge_nonce: *challenge_nonce,
                },
                Self::class(&command),
                inner,
            )
            .unwrap();
        let bytes = exchange.encode().unwrap();
        let config = config();
        let context = HostContext {
            signer: &self.server,
            config: &config,
            local: identity(),
            now,
        };
        let outcome = entry::begin(
            &mut self.store,
            &mut self.challenges,
            &context,
            Request {
                method: "POST",
                path: harmion_protocol::https_peer::EXCHANGE_PATH,
                host: Some(HOST),
                has_origin: false,
                body: &bytes,
            },
            &mut entropy(),
        );
        let signing_key = match outcome {
            entry::Outcome::Pending { signing_key } => signing_key,
            entry::Outcome::Response(response) => panic!("expected pending, {}", response.status),
        };
        entry::dispatch(
            &mut self.store,
            &context,
            Request {
                method: "POST",
                path: harmion_protocol::https_peer::EXCHANGE_PATH,
                host: Some(HOST),
                has_origin: false,
                body: &bytes,
            },
            signing_key,
        )
    }
}
impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn peer_only_store_serves_membership_and_record_pages_durably() {
    let mut t = Test::new();
    assert!(matches!(
        t.exchange(PeerCommand::MembershipStatus, 1_000_000),
        PeerReply::Status { .. }
    ));
    assert!(matches!(
        t.exchange(PeerCommand::Status, 1_000_000),
        PeerReply::Status { high: 0, .. }
    ));

    // Upload one record through the Peer Accept path. The page epoch is the
    // sender's, not this Worker's.
    let expected = record();
    let sender_epoch = LogEpoch([3; 32]);
    let page = Page {
        epoch: sender_epoch,
        after: 0,
        through: 1,
        high: 1,
        entries: vec![LogEntry {
            seq: 1,
            record: expected.clone(),
        }],
    };
    assert!(matches!(
        t.exchange(PeerCommand::Accept(page), 1_000_000),
        PeerReply::Ack { through: 1, .. }
    ));
    let PeerReply::Page(page) = t.exchange(
        PeerCommand::Page {
            epoch: identity().epoch,
            after: 0,
            high: 1,
        },
        1_000_000,
    ) else {
        panic!("page")
    };
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].record.bytes(), expected.bytes());

    // A restart preserves the log, cursor and pins; the identity is unchanged.
    t.reopen();
    let PeerReply::Status { high, .. } = t.exchange(PeerCommand::Status, 1_000_000) else {
        panic!("status")
    };
    assert_eq!(high, 1);
    t.store
        .transaction(|tx| {
            let pin = tx.known_peer_identity(node(3))?.expect("pin");
            assert_eq!(
                pin.provenance,
                Provenance::AcceptedAdmission(
                    tx.membership_entries()?
                        .into_iter()
                        .find(|entry| matches!(
                            &entry.record.statement().action,
                            Action::Admit(member) if member.node == node(3)
                        ))
                        .unwrap()
                        .record
                        .id()
                )
            );
            assert_eq!(tx.cursor(node(3), sender_epoch)?, 1);
            assert_eq!(tx.cursor(node(3), identity().epoch)?, 0);
            assert_eq!(tx.latest_cursor(node(3))?, Some((sender_epoch, 1)));
            Ok(())
        })
        .unwrap();

    let overview = harmion_worker::admin::handle("overview", &mut t.store, ORIGIN, 1);
    let overview: serde_json::Value = serde_json::from_slice(&overview.body).unwrap();
    assert_eq!(overview["peers"][0]["received_through"], "1");
    let stats = t
        .store
        .transaction(|tx| tx.replica_stats())
        .unwrap()
        .unwrap();
    assert_eq!(stats.contents, 1);
    assert_eq!(stats.accepted_updates, 1);
    assert_eq!(stats.record_bytes, expected.bytes().len() as u64);

    // Reopening with a different Node ID must fail closed.
    assert!(
        WorkerStore::open(
            RusqliteHost::open(t.path.join("do.db")),
            Identity {
                node: node(9),
                ..identity()
            }
        )
        .is_err()
    );
}

#[test]
fn app_and_query_surfaces_fail_closed_instead_of_faking_data() {
    let mut t = Test::new();
    assert!(matches!(
        t.store.transaction(|tx| tx.has_apps()),
        Err(Error::Storage(_))
    ));
    assert!(matches!(
        t.store.transaction(|tx| tx.node_metrics(0).map(|_| ())),
        Err(Error::Storage(_))
    ));
    assert!(matches!(
        t.store.transaction(|tx| tx.search_content_ids(
            &harmion_protocol::query::Condition::And(vec![]),
            &harmion_node::access::Filter::All,
            None,
            1
        )),
        Err(Error::Storage(_))
    ));
}

#[test]
fn an_inconsistent_accept_page_rolls_back_the_log_and_cursor() {
    let mut t = Test::new();
    // through/high disagree with the only entry: the page is invalid before any
    // record or cursor write is committed.
    let page = Page {
        epoch: identity().epoch,
        after: 0,
        through: 2,
        high: 2,
        entries: vec![LogEntry {
            seq: 1,
            record: record(),
        }],
    };
    let (status, _) = t.accept_request(page);
    assert_ne!(status, 200);
    t.store
        .transaction(|tx| {
            assert_eq!(tx.accepted_high()?, 0);
            assert_eq!(tx.cursor(node(3), identity().epoch)?, 0);
            Ok(())
        })
        .unwrap();
}

fn admit(issuer: u8, target: Member) -> Certificate {
    signer(issuer)
        .sign(Statement {
            cluster: CLUSTER,
            issuer: node(issuer),
            signing_key: signer(issuer).public_key(),
            nonce: [target.node.0[0]; 32],
            action: Action::Admit(target),
        })
        .unwrap()
}

fn provisioned_store(path: &Path) -> WorkerStore<RusqliteHost> {
    let identity = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let mut store = WorkerStore::open(RusqliteHost::open(path.join("do.db")), identity).unwrap();
    let root = admit(2, member(2));
    let evidence = [admit(2, member(3))];
    harmion_node::provisioning::provision(
        &mut store,
        &signer(3),
        &harmion_node::provisioning::Manifest {
            own: member(3),
            root,
            evidence: &evidence,
            contacts: &[member(2)],
        },
    )
    .unwrap();
    store
}

#[test]
fn unprovisioned_worker_reports_an_unconfigured_replica() {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-unconfigured-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let identity = Identity {
        cluster: CLUSTER,
        node: node(3),
        epoch: LogEpoch([3; 32]),
    };
    let mut store = WorkerStore::open(RusqliteHost::open(path.join("do.db")), identity).unwrap();

    let overview = harmion_worker::admin::handle("overview", &mut store, ORIGIN, 1);
    let overview: serde_json::Value = serde_json::from_slice(&overview.body).unwrap();
    assert_eq!(overview["self_state"], "unconfigured");
    assert_eq!(overview["configured"], false);
    assert_eq!(overview["stats"]["accepted_updates"], "0");
    assert_eq!(overview["members"]["members"], serde_json::json!([]));
    assert_eq!(overview["peers"], serde_json::json!([]));
}

#[test]
fn provisioned_worker_exposes_only_the_read_only_admin_surface() {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-admin-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let mut store = provisioned_store(&path);

    let status = harmion_worker::admin::handle("provision-status", &mut store, ORIGIN, 1);
    assert_eq!(status.status, 200);
    let status: serde_json::Value = serde_json::from_slice(&status.body).unwrap();
    assert_eq!(status["configured"], true);
    assert_eq!(status["node_id"], serde_json::json!(hex(&node(3).0)));

    let members = harmion_worker::admin::handle("members", &mut store, ORIGIN, 1);
    let members: serde_json::Value = serde_json::from_slice(&members.body).unwrap();
    let states: Vec<_> = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["node_id"].as_str().unwrap().to_owned(),
                m["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(states.contains(&(hex(&node(2).0), "active".to_owned())));
    assert!(states.contains(&(hex(&node(3).0), "active".to_owned())));
    let active = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["node_id"] == hex(&node(3).0))
        .unwrap();
    assert_eq!(
        active["signing_key"],
        serde_json::json!(hex(&signer(3).public_key()))
    );
    assert_eq!(active["binding"]["transport"], "signed_https");
    assert_eq!(
        active["binding"]["origin"],
        serde_json::json!(member(3).endpoint)
    );
    assert_eq!(active["endpoint"], serde_json::json!(member(3).endpoint));

    let peers = harmion_worker::admin::handle("peers", &mut store, ORIGIN, 1);
    let peers: serde_json::Value = serde_json::from_slice(&peers.body).unwrap();
    let peer = &peers["peers"][0];
    assert_eq!(peer["node_id"], serde_json::json!(hex(&node(2).0)));
    assert_eq!(peer["pinned"], true);
    assert_eq!(peer["pin"]["provenance"], "owner_registration");
    assert_eq!(peer["binding"]["transport"], "signed_https");
    assert!(peer["received_through"].is_null());
    assert!(peer["membership_received_through"].is_null());

    let overview = harmion_worker::admin::handle("overview", &mut store, ORIGIN, 1);
    let overview: serde_json::Value = serde_json::from_slice(&overview.body).unwrap();
    assert_eq!(overview["self_state"], "active");
    assert_eq!(overview["stats"]["accepted_updates"], "0");
    assert_eq!(overview["stats"]["contents"], "0");
    assert_eq!(overview["stats"]["record_bytes"], "0");
    // The root and one evidence admission were written by provisioning.
    assert_eq!(overview["stats"]["membership_high"], "3");
    assert!(overview["peers"][0]["received_through"].is_null());
    assert_eq!(
        overview["identity"]["signing_key"],
        serde_json::json!(hex(&signer(3).public_key()))
    );

    let capabilities = harmion_worker::admin::handle("capabilities", &mut store, ORIGIN, 1);
    let capabilities: serde_json::Value = serde_json::from_slice(&capabilities.body).unwrap();
    assert_eq!(capabilities["mode"], "worker");
    assert_eq!(capabilities["read_only"], true);
    assert_eq!(capabilities["sections"]["contents"], false);
    assert!(capabilities["sections"].get("members").is_none());
    assert_eq!(capabilities["operations"]["peer_approve"], false);

    // Unknown and write operations are not routed.
    assert_eq!(
        harmion_worker::admin::handle("contents", &mut store, ORIGIN, 1).status,
        404
    );
    assert_eq!(
        harmion_worker::admin::handle("approve", &mut store, ORIGIN, 1).status,
        404
    );

    // The bearer is required whenever the host configured one; an unset token
    // fails closed instead of allowing open access.
    assert!(harmion_worker::bearer_matches(
        Some("secret-token"),
        "secret-token"
    ));
    assert!(!harmion_worker::bearer_matches(
        Some("secret-tokeN"),
        "secret-token"
    ));
    assert!(!harmion_worker::bearer_matches(None, "secret-token"));
    assert!(!harmion_worker::bearer_matches(Some("anything"), ""));

    // A provisioned worker still answers pinned peers through the Peer entry.
    let mut challenges = WorkerChallenges::new(MemoryKv::new());
    let client = signer(2);
    let inner = encode_peer_request(&PeerRequest {
        cluster: CLUSTER,
        node: node(2),
        command: PeerCommand::MembershipStatus,
    })
    .unwrap();
    let request = client
        .sign_challenge_request(
            common(2, 3),
            [4; 32],
            Commitment::from_request(&inner).unwrap(),
        )
        .unwrap();
    let config = config();
    let context = HostContext {
        signer: &signer(3),
        config: &config,
        local: Identity {
            cluster: CLUSTER,
            node: node(3),
            epoch: LogEpoch([3; 32]),
        },
        now: 1_000_000,
    };
    let response = entry::handle(
        &mut store,
        &mut challenges,
        &context,
        Request {
            method: "POST",
            path: harmion_protocol::https_peer::CHALLENGE_PATH,
            host: Some(HOST),
            has_origin: false,
            body: &request.encode().unwrap(),
        },
        &mut entropy(),
    );
    assert_eq!(response.status, 200);
    let challenge = Frame::decode(&response.body).unwrap();
    harmion_node::https_peer::verify_frame(&challenge, &signer(3).public_key()).unwrap();
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn latest_cursor_tracks_the_most_recent_write() {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-cursor-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let mut store = WorkerStore::open(RusqliteHost::open(path.join("do.db")), identity()).unwrap();

    store
        .transaction(|tx| {
            tx.set_cursor(node(2), LogEpoch([1; 32]), 1)?;
            tx.set_cursor(node(2), LogEpoch([1; 32]), 5)?;
            assert_eq!(tx.latest_cursor(node(2))?, Some((LogEpoch([1; 32]), 5)));
            Ok(())
        })
        .unwrap();
}

#[test]
fn attachment_originals_round_trip_across_worker_reopen() {
    use harmion_node::attachments::{MAX_ORIGINAL_BYTES, read, register};
    let mut test = Test::new();
    for size in [0, MAX_ORIGINAL_BYTES] {
        let bytes: Vec<_> = (0..size).map(|index| (index % 251) as u8).collect();
        assert!(register(&mut test.store, &bytes, Some([0; 32])).is_err());
        let hash = register(&mut test.store, &bytes, None).unwrap();
        test.reopen();
        assert_eq!(read(&mut test.store, &hash).unwrap(), Some(bytes));
    }
}

#[test]
fn signed_peer_reads_original_in_bounded_parts() {
    use harmion_node::attachments::register;
    let mut test = Test::new();
    let mut bytes = vec![23; harmion_protocol::ORIGINAL_CHUNK_BYTES];
    bytes.extend([1, 2, 3]);
    let hash = register(&mut test.store, &bytes, None).unwrap();
    for (part, chunk) in bytes
        .chunks(harmion_protocol::ORIGINAL_CHUNK_BYTES)
        .enumerate()
    {
        assert_eq!(
            test.exchange(
                PeerCommand::OriginalChunk {
                    hash,
                    part: part as u32
                },
                100 + part as i64
            ),
            PeerReply::OriginalChunk(chunk.to_vec())
        );
    }
    assert_eq!(
        test.exchange(
            PeerCommand::OriginalChunk {
                hash: [0; 32],
                part: 0
            },
            110
        ),
        PeerReply::OriginalMissing
    );
}

#[test]
fn worker_receives_a_multi_chunk_original_and_skips_it_on_next_offer() {
    use harmion_node::attachments;
    let mut test = Test::new();
    let mut src = harmion_store_sqlite::SqliteStore::open(":memory:", identity()).unwrap();
    let bytes = vec![19; harmion_protocol::ORIGINAL_CHUNK_BYTES + 5];
    let hash = attachments::register(&mut src, &bytes, None).unwrap();
    let offer = PeerCommand::OriginalOffer(vec![hash]);
    assert_eq!(
        test.exchange(offer.clone(), 100),
        PeerReply::OriginalNeeded(vec![(hash, 0)])
    );
    for (i, chunk) in bytes
        .chunks(harmion_protocol::ORIGINAL_CHUNK_BYTES)
        .enumerate()
    {
        assert!(attachments::read(&mut test.store, &hash).unwrap().is_none());
        assert_eq!(
            test.exchange(
                PeerCommand::OriginalPut {
                    hash,
                    size: bytes.len() as u32,
                    part: i as u32,
                    bytes: chunk.to_vec()
                },
                101 + i as i64
            ),
            PeerReply::OriginalAccepted
        );
        test.reopen();
    }
    assert_eq!(
        attachments::read(&mut test.store, &hash).unwrap(),
        Some(bytes)
    );
    assert_eq!(
        test.exchange(offer, 110),
        PeerReply::OriginalNeeded(Vec::new())
    );
}

#[test]
fn reopening_the_store_runs_no_schema_ddl() {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-open-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let db = path.join("do.db");

    // The first open creates the schema, so it runs DDL.
    let first = RusqliteHost::open(&db);
    let first_ddl = first.ddl_counter();
    let store = WorkerStore::open(first, identity()).unwrap();
    assert!(first_ddl.get() > 0, "the first open creates the schema");
    drop(store);

    // A steady-state open only reads the durable identity: an unauthenticated
    // peer must not make the DO pay for schema creation on every request.
    let second = RusqliteHost::open(&db);
    let second_ddl = second.ddl_counter();
    let store = WorkerStore::open(second, identity()).unwrap();
    assert_eq!(second_ddl.get(), 0, "a reopen runs no DDL");
    drop(store);

    // The read-only probe still fails closed for a different identity.
    let other = Identity {
        cluster: CLUSTER,
        node: node(9),
        epoch: LogEpoch([9; 32]),
    };
    assert!(WorkerStore::open(RusqliteHost::open(&db), other).is_err());
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn an_outdated_or_incomplete_schema_is_repaired() {
    let path = std::env::temp_dir().join(format!(
        "harmion-worker-migrate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let db = path.join("do.db");
    let store = WorkerStore::open(RusqliteHost::open(&db), identity()).unwrap();
    drop(store);

    // A DO deployed before the schema carried a version: the marker is present
    // but `schema_version` is missing and a later table was never created.
    {
        let connection = Connection::open(&db).unwrap();
        connection.execute("DROP TABLE kv", []).unwrap();
        connection
            .execute("DELETE FROM meta WHERE key='schema_version'", [])
            .unwrap();
    }
    let host = RusqliteHost::open(&db);
    let ddl = host.ddl_counter();
    let store = WorkerStore::open(host, identity()).unwrap();
    assert!(ddl.get() > 0, "an outdated schema is re-initialized");
    drop(store);
    {
        let connection = Connection::open(&db).unwrap();
        let present: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='kv'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 1, "the missing table was repaired");
        let version: Vec<u8> = connection
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 1i64.to_be_bytes().to_vec());
    }

    // A marker with no `meta` table (a crash during the old two-transaction
    // open) is repaired instead of being reported Ready forever.
    {
        let connection = Connection::open(&db).unwrap();
        connection.execute("DROP TABLE meta", []).unwrap();
    }
    let host = RusqliteHost::open(&db);
    let ddl = host.ddl_counter();
    let store = WorkerStore::open(host, identity()).unwrap();
    assert!(ddl.get() > 0, "a marker without meta is re-initialized");
    drop(store);

    // The repaired store is current: a following open runs no DDL.
    let host = RusqliteHost::open(&db);
    let ddl = host.ddl_counter();
    let store = WorkerStore::open(host, identity()).unwrap();
    assert_eq!(ddl.get(), 0, "a current schema runs no DDL");
    drop(store);
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn abandoned_attachment_staging_is_reclaimed_after_its_ttl() {
    let mut test = Test::new();
    let db = test.path.join("do.db");
    // Senders whose hex spelling contains a-f: the stamp key and the
    // reclamation join must agree on the casing SQLite's `hex()` produces.
    let stale = OriginalStream {
        peer: NodeId([0xab; 32]),
        pulling: true,
    };
    let fresh = OriginalStream {
        peer: NodeId([0xcd; 32]),
        pulling: true,
    };
    let orphan = OriginalStream {
        peer: NodeId([0xef; 32]),
        pulling: true,
    };
    let stale_hash = [0x01; 32];
    let fresh_hash = [0x02; 32];
    let orphan_hash = [0x03; 32];
    for (stream, hash) in [(stale, stale_hash), (fresh, fresh_hash)] {
        test.store
            .transaction(|tx| tx.stage_original_chunk(stream, &hash, 0, &[1, 2, 3], false))
            .unwrap();
    }
    // An orphan staging row with no stamp at all (a crash before the stamp).
    {
        let connection = Connection::open(&db).unwrap();
        connection
            .execute(
                "INSERT INTO original_incoming(sender,hash,part,bytes) VALUES (?,?,0,x'00')",
                rusqlite::params![orphan.storage_key(), orphan_hash.to_vec()],
            )
            .unwrap();
    }
    let now_seconds = || -> i64 {
        Connection::open(&db)
            .unwrap()
            .query_row("SELECT CAST(strftime('%s','now') AS INTEGER)", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let set_stamp = |stream: OriginalStream, value: i64| {
        Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE meta SET value=? WHERE key = 'original_incoming/' || hex(?)",
                rusqlite::params![value, stream.storage_key()],
            )
            .unwrap();
    };
    let staged =
        |store: &mut WorkerStore<RusqliteHost>, stream: OriginalStream, hash: &[u8; 32]| {
            store
                .transaction(|tx| tx.original_next_part(stream, hash))
                .unwrap()
        };

    // Exactly the TTL boundary is still fresh (the check is `>= now - TTL`). The
    // assertion is skipped if the wall clock ticks across the reclaim.
    let before = now_seconds();
    set_stamp(stale, before - 900);
    test.store.reclaim_staging().unwrap();
    if now_seconds() == before {
        assert_eq!(
            staged(&mut test.store, stale, &stale_hash),
            1,
            "exactly the TTL boundary is still fresh"
        );
    }

    // One second past the TTL is reclaimed, and so is an unstamped orphan.
    set_stamp(stale, before - 901);
    test.store.reclaim_staging().unwrap();
    assert_eq!(staged(&mut test.store, stale, &stale_hash), 0);
    assert_eq!(staged(&mut test.store, orphan, &orphan_hash), 0);
    // Another sender's fresh staging is untouched.
    assert_eq!(staged(&mut test.store, fresh, &fresh_hash), 1);

    // Finishing the transfer clears the sender's stamp row.
    test.store
        .transaction(|tx| tx.stage_original_chunk(fresh, &fresh_hash, 1, &[4, 5], true))
        .unwrap();
    assert_eq!(staged(&mut test.store, fresh, &fresh_hash), 0);
    let stamps: i64 = Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM meta WHERE key GLOB 'original_incoming/*'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stamps, 0, "completing the transfer clears its stamp");
    let _ = std::fs::remove_dir_all(&test.path);
}

#[test]
fn accept_and_stats_sql_statement_budget() {
    let path = temp_path("sql-counts");
    let db = path.join("do.db");
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let writes = host.write_counter();
    let mut store = WorkerStore::open(host, identity()).unwrap();
    let snapshot =
        |reads: &std::rc::Rc<std::cell::Cell<usize>>,
         writes: &std::rc::Rc<std::cell::Cell<usize>>| { (reads.get(), writes.get()) };
    let delta = |before: (usize, usize),
                 reads: &std::rc::Rc<std::cell::Cell<usize>>,
                 writes: &std::rc::Rc<std::cell::Cell<usize>>| {
        (reads.get() - before.0, writes.get() - before.1)
    };

    // One-time stats backfill: one meta lookup, one count scan, and one
    // multi-row flush at finish.
    let before = snapshot(&reads, &writes);
    store.transaction(|tx| tx.replica_stats()).unwrap();
    assert_eq!(delta(before, &reads, &writes), (3, 1));

    // One new Content/record: duplicate prefetch, content graph, one high-water
    // read, stats load, two inserts, and one stats flush.
    let before = snapshot(&reads, &writes);
    store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &[create_record(1, 1, "a")]))
        .unwrap();
    assert_eq!(delta(before, &reads, &writes), (4, 3));

    // A duplicate record only runs the batched duplicate lookup.
    let before = snapshot(&reads, &writes);
    store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &[create_record(1, 1, "a")]))
        .unwrap();
    assert_eq!(delta(before, &reads, &writes), (1, 0));

    let before = snapshot(&reads, &writes);
    store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &[create_record(2, 2, "b")]))
        .unwrap();
    assert_eq!(delta(before, &reads, &writes), (4, 3));

    // Steady stats read: one meta lookup plus the membership high-water.
    let before = snapshot(&reads, &writes);
    store.transaction(|tx| tx.replica_stats()).unwrap();
    assert_eq!(delta(before, &reads, &writes), (2, 0));

    // Two records in one transaction share the stats load, high-water read,
    // batched duplicate prefetch, and final stats flush.
    let before = snapshot(&reads, &writes);
    store
        .transaction(|tx| {
            harmion_node::storage::accept_records(
                tx,
                &[create_record(3, 3, "c"), create_record(4, 4, "d")],
            )
        })
        .unwrap();
    assert_eq!(delta(before, &reads, &writes), (5, 5));
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn cached_open_skips_probe_only_for_the_same_identity() {
    let path = temp_path("cache");
    let db = path.join("do.db");
    let identity = identity();
    let other = Identity {
        node: node(9),
        ..identity
    };
    let mut cache = StoreCache::new();

    // A cold activation probes and initializes the schema.
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let ddl = host.ddl_counter();
    {
        let store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
        assert!(
            store.initialized(),
            "a cold cache initializes the absent schema"
        );
        assert_eq!(cache.cached_identity(), Some(identity));
    }
    assert!(reads.get() > 0, "a cold cache probes");
    assert!(ddl.get() > 0, "a cold cache initializes an absent schema");

    // Repeated cached opens for the same identity touch the durable store not at all.
    for _ in 0..3 {
        let host = RusqliteHost::open(&db);
        let reads = host.read_counter();
        let writes = host.write_counter();
        let ddl = host.ddl_counter();
        let store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
        assert!(!store.initialized(), "a cache hit runs no initializer");
        assert_eq!(reads.get(), 0, "a cache hit skips the schema probe");
        assert_eq!(writes.get(), 0, "a cache hit runs no DDL");
        assert_eq!(ddl.get(), 0);
    }

    // A different identity misses the cache, probes, and fails closed.
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let result = WorkerStore::open_cached(host, other, &mut cache);
    assert!(matches!(result, Err(Error::IdentityMismatch)));
    assert!(reads.get() > 0, "an identity change re-probes");
    assert_eq!(
        cache.cached_identity(),
        None,
        "the failed open clears the cache"
    );

    // The cleared cache probes again for the configured identity, and explicit
    // invalidation forces another probe even after a successful open.
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    {
        let _store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
    }
    assert!(reads.get() > 0, "a cleared cache re-probes");
    cache.invalidate();
    assert_eq!(cache.cached_identity(), None);
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    {
        let _store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
    }
    assert!(reads.get() > 0, "an invalidated cache re-probes");
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn store_cache_reprobes_and_repairs_after_a_schema_change() {
    let path = temp_path("cache-repair");
    let db = path.join("do.db");
    let identity = identity();
    let mut cache = StoreCache::new();
    {
        let host = RusqliteHost::open(&db);
        let _store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
    }

    // A DO restart (new cache) probes even though the schema is already current.
    let mut restarted = StoreCache::new();
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let ddl = host.ddl_counter();
    {
        let store = WorkerStore::open_cached(host, identity, &mut restarted).unwrap();
        assert!(
            !store.initialized(),
            "a current schema needs no initializer"
        );
    }
    assert!(reads.get() > 0, "a cold activation probes");
    assert_eq!(ddl.get(), 0, "a current schema runs no DDL");

    let corrupt = |db: &Path| {
        let connection = Connection::open(db).unwrap();
        connection.execute("DROP TABLE kv", []).unwrap();
        connection
            .execute("DELETE FROM meta WHERE key='schema_version'", [])
            .unwrap();
    };
    corrupt(&db);

    // While the token's cached store is still ready, it skips the probe. This
    // is why the host rotates the token on failure and restart.
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let ddl = host.ddl_counter();
    {
        let store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
        assert!(!store.initialized());
    }
    assert_eq!(reads.get(), 0);
    assert_eq!(ddl.get(), 0);

    // Rotating/invalidating the cache re-probes and repairs the drifted schema.
    cache.invalidate();
    let host = RusqliteHost::open(&db);
    let reads = host.read_counter();
    let ddl = host.ddl_counter();
    {
        let store = WorkerStore::open_cached(host, identity, &mut cache).unwrap();
        assert!(
            store.initialized(),
            "repairing an outdated schema is a write"
        );
    }
    assert!(reads.get() > 0);
    assert!(
        ddl.get() > 0,
        "an invalidated cache repairs an outdated schema"
    );
    {
        let connection = Connection::open(&db).unwrap();
        let present: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='kv'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 1);
        let version: Vec<u8> = connection
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 1i64.to_be_bytes().to_vec());
    }
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn dispatch_reports_wrote_only_for_mutating_commands() {
    let mut t = Test::new();
    let now = 1_000_000;
    for command in [
        PeerCommand::Status,
        PeerCommand::Cursor {
            epoch: identity().epoch,
        },
        PeerCommand::Page {
            epoch: identity().epoch,
            after: 0,
            high: 0,
        },
        PeerCommand::MembershipStatus,
        PeerCommand::MembershipCursor {
            epoch: identity().epoch,
        },
        PeerCommand::MembershipPage {
            epoch: identity().epoch,
            after: 0,
            high: 0,
        },
        PeerCommand::OriginalOffer(vec![[0; 32]]),
        PeerCommand::OriginalList { after: None },
        PeerCommand::OriginalChunk {
            hash: [0; 32],
            part: 0,
        },
    ] {
        let response = t.dispatch_response(command, now);
        assert_eq!(response.status, 200);
        assert!(
            !response.wrote,
            "read-only command must not request a flush"
        );
    }

    let put = t.dispatch_response(
        PeerCommand::OriginalPut {
            hash: [0; 32],
            size: 1,
            part: 0,
            bytes: vec![1],
        },
        now,
    );
    assert_eq!(put.status, 200);
    assert!(put.wrote);

    let page = Page {
        epoch: LogEpoch([3; 32]),
        after: 0,
        through: 1,
        high: 1,
        entries: vec![LogEntry {
            seq: 1,
            record: create_record(1, 1, "hello"),
        }],
    };
    let accepted = t.dispatch_response(PeerCommand::Accept(page), now);
    assert_eq!(accepted.status, 200);
    assert!(accepted.wrote);
}

#[test]
fn accept_records_detects_id_mismatch_and_skips_identical_duplicates() {
    let path = temp_path("accept-dups");
    let db = path.join("do.db");
    let mut store = WorkerStore::open(RusqliteHost::open(&db), identity()).unwrap();
    let first = create_record(7, 7, "alpha");
    let twin = create_record(7, 7, "alpha");

    // An identical duplicate inside one page is inserted once.
    let inserted = store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &[first.clone(), twin]))
        .unwrap();
    assert_eq!(inserted, 1);

    // Replaying it against durable state is skipped.
    let inserted = store
        .transaction(|tx| harmion_node::storage::accept_records(tx, std::slice::from_ref(&first)))
        .unwrap();
    assert_eq!(inserted, 0);

    // The same Update ID with different bytes is an IdMismatch.
    let result = store.transaction(|tx| {
        harmion_node::storage::accept_records(tx, &[create_record(7, 7, "beta")])
    });
    assert!(matches!(
        result,
        Err(Error::RecordRejected {
            update_id,
            reason: harmion_domain::Error::IdMismatch,
        }) if update_id == UpdateId([7; 32])
    ));

    // The same mismatch inside one page is caught by the local map and rolls
    // the whole transaction back.
    let page = [create_record(8, 8, "gamma"), create_record(8, 8, "delta")];
    let result = store.transaction(|tx| harmion_node::storage::accept_records(tx, &page));
    assert!(matches!(
        result,
        Err(Error::RecordRejected {
            update_id,
            reason: harmion_domain::Error::IdMismatch,
        }) if update_id == UpdateId([8; 32])
    ));
    let stats = store.transaction(|tx| tx.replica_stats()).unwrap().unwrap();
    assert_eq!(stats.contents, 1);
    assert_eq!(stats.accepted_updates, 1);
    assert_eq!(stats.record_bytes, first.bytes().len() as u64);
    assert_eq!(store.transaction(|tx| tx.accepted_high()).unwrap(), 1);
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn replica_stats_stay_exact_across_transactions_and_reopen() {
    let path = temp_path("stats");
    let db = path.join("do.db");
    let records = [
        create_record(10, 10, "a"),
        edit_record(10, 11, "bb", 10),
        create_record(12, 12, "ccc"),
    ];
    let expected_bytes: u64 = records
        .iter()
        .map(|record| record.bytes().len() as u64)
        .sum();
    let mut store = WorkerStore::open(RusqliteHost::open(&db), identity()).unwrap();

    store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &records[..1]))
        .unwrap();
    let first = store.transaction(|tx| tx.replica_stats()).unwrap().unwrap();
    assert_eq!(first.contents, 1);
    assert_eq!(first.accepted_updates, 1);
    assert_eq!(first.record_bytes, records[0].bytes().len() as u64);

    // The edit shares the first Content; the third record introduces another.
    store
        .transaction(|tx| harmion_node::storage::accept_records(tx, &records[1..]))
        .unwrap();
    let all = store.transaction(|tx| tx.replica_stats()).unwrap().unwrap();
    assert_eq!(all.contents, 2);
    assert_eq!(all.accepted_updates, 3);
    assert_eq!(all.record_bytes, expected_bytes);
    assert_eq!(store.transaction(|tx| tx.accepted_high()).unwrap(), 3);

    // A mid-page error after an in-memory append leaves the stored counters and
    // log untouched: the whole page transaction rolls back.
    let before = all;
    let page = [create_record(20, 20, "x"), edit_record(20, 21, "y", 99)];
    let result = store.transaction(|tx| harmion_node::storage::accept_records(tx, &page));
    assert!(result.is_err());
    let after = store.transaction(|tx| tx.replica_stats()).unwrap().unwrap();
    assert_eq!(after, before);
    assert_eq!(store.transaction(|tx| tx.accepted_high()).unwrap(), 3);

    // Reopening from disk sees the exact aggregated values.
    drop(store);
    let mut reopened = WorkerStore::open(RusqliteHost::open(&db), identity()).unwrap();
    let persisted = reopened
        .transaction(|tx| tx.replica_stats())
        .unwrap()
        .unwrap();
    assert_eq!(persisted, before);
    // A second page for the same Content does not increase `contents`.
    reopened
        .transaction(|tx| {
            harmion_node::storage::accept_records(tx, &[edit_record(10, 13, "final", 10)])
        })
        .unwrap();
    let extended = reopened
        .transaction(|tx| tx.replica_stats())
        .unwrap()
        .unwrap();
    assert_eq!(extended.contents, 2);
    assert_eq!(extended.accepted_updates, 4);
    assert_eq!(
        extended.record_bytes,
        expected_bytes + edit_record(10, 13, "final", 10).bytes().len() as u64
    );
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn invalid_data_signature_is_rejected_before_membership_evaluation() {
    let mut t = Test::new();
    let inner = encode_peer_request(&PeerRequest {
        cluster: CLUSTER,
        node: node(3),
        command: PeerCommand::Status,
    })
    .unwrap();
    let commitment = Commitment::from_request(&inner).unwrap();
    assert_eq!(commitment.class, PayloadClass::Data);
    let path = harmion_protocol::https_peer::CHALLENGE_PATH;

    // The sender is a known, pinned peer, but the frame is signed by another
    // key. It must be rejected without evaluating the membership log.
    let forged = signer(9)
        .sign_challenge_request(common(3, 2), [5; 32], commitment.clone())
        .unwrap();
    t.membership_reads.set(0);
    let (status, body) = t.call(path, &forged.encode().unwrap(), 1_000_000);
    assert_eq!((status, body.len()), (403, 0));
    assert_eq!(
        t.membership_reads.get(),
        0,
        "an unauthenticated Data frame must not evaluate membership"
    );
    assert_eq!(
        t.challenges
            .challenge_transaction(|tx| tx.count_challenges(None))
            .unwrap(),
        0
    );

    // A properly signed Data frame still reaches membership evaluation after
    // authentication, and an inactive member is denied with 403.
    let retire = t
        .server
        .sign(Statement {
            cluster: CLUSTER,
            issuer: node(2),
            signing_key: t.server.public_key(),
            nonce: [8; 32],
            action: Action::Retire {
                target: node(3),
                retained: Default::default(),
            },
        })
        .unwrap();
    t.store
        .transaction(|tx| membership_state::apply(tx, &[retire]))
        .unwrap();
    let authentic = t
        .client
        .sign_challenge_request(common(3, 2), [6; 32], commitment)
        .unwrap();
    t.membership_reads.set(0);
    let (status, body) = t.call(path, &authentic.encode().unwrap(), 1_000_000);
    assert_eq!((status, body.len()), (403, 0));
    assert!(
        t.membership_reads.get() > 0,
        "a valid signature must be followed by membership evaluation"
    );
    assert_eq!(
        t.challenges
            .challenge_transaction(|tx| tx.count_challenges(None))
            .unwrap(),
        0
    );
}

#[test]
fn outbound_peer_listing_propagates_storage_and_corrupt_log_errors() {
    let mut t = Test::new();
    let peers = t.store.transaction(outbound_peer_hexes).unwrap();
    assert_eq!(peers, vec![hex(&node(3).0)]);

    // A storage failure while checking membership must fail the listing
    // instead of silently dropping the peer.
    let db = t.path.join("do.db");
    Connection::open(&db)
        .unwrap()
        .execute("DROP TABLE membership_log", [])
        .unwrap();
    let result = t.store.transaction(outbound_peer_hexes);
    assert!(matches!(result, Err(Error::Storage(_))), "{result:?}");

    // A corrupt membership state must also propagate.
    let mut corrupt = Test::new();
    let corrupt_db = corrupt.path.join("do.db");
    Connection::open(&corrupt_db)
        .unwrap()
        .execute("DELETE FROM meta WHERE key='membership_identity'", [])
        .unwrap();
    let result = corrupt.store.transaction(outbound_peer_hexes);
    assert!(matches!(result, Err(Error::CorruptLog)), "{result:?}");
}

#[test]
fn outbound_sync_target_propagates_storage_and_corrupt_log_errors() {
    let mut t = Test::new();
    let target = outbound_sync_target(&mut t.store, node(3).0).unwrap();
    assert_eq!(target.map(|peer| peer.node), Some(node(3)));
    assert!(
        outbound_sync_target(&mut t.store, node(9).0)
            .unwrap()
            .is_none()
    );

    let mut corrupt = Test::new();
    let corrupt_db = corrupt.path.join("do.db");
    Connection::open(&corrupt_db)
        .unwrap()
        .execute(
            "UPDATE peers SET endpoint = x'00' WHERE node = ?",
            rusqlite::params![node(3).0.to_vec()],
        )
        .unwrap();
    let result = outbound_sync_target(&mut corrupt.store, node(3).0);
    assert!(matches!(result, Err(Error::CorruptLog)), "{result:?}");

    let mut storage = Test::new();
    let storage_db = storage.path.join("do.db");
    Connection::open(&storage_db)
        .unwrap()
        .execute("DROP TABLE peers", [])
        .unwrap();
    let result = outbound_sync_target(&mut storage.store, node(3).0);
    assert!(matches!(result, Err(Error::Storage(_))), "{result:?}");
}
