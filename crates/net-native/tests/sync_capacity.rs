//! Data Page/Accept retries after a signed-HTTPS capacity answer.
use harmion_domain::*;
use harmion_net_native::{
    Error, SharedStore, SystemHost,
    sync::{self, PeerTransport},
};
use harmion_node::{
    access::Credential,
    application,
    membership::{self, Peer},
    storage::{Identity, Store},
};
use harmion_protocol::*;
use harmion_store_sqlite::SqliteStore;
use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

async fn bounded_sync(
    future: impl std::future::Future<
        Output = Result<harmion_net_native::sync::SyncReport, harmion_net_native::Error>,
    >,
) -> Result<harmion_net_native::sync::SyncReport, harmion_net_native::Error> {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("sync round must converge within the bounded wait")
}

struct Node {
    store: SharedStore<SqliteStore>,
    identity: Identity,
    binding: Peer,
    admin: Credential,
}
impl Node {
    fn new(n: u8) -> Self {
        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([n; 32]),
            epoch: LogEpoch([n; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).unwrap();
        let (_, admin) = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
        Self {
            store: SharedStore::new(db),
            identity,
            binding: Peer {
                node: identity.node,
                key: membership::PeerKey::Iroh([n; 32]),
                endpoint: "in-process".into(),
                retired: false,
            },
            admin,
        }
    }
    async fn approve(&self, other: &Node) {
        let _credential = self.admin.clone();
        let peer = other.binding.clone();
        let cluster = self.identity.cluster;
        self.store
            .run(move |s| {
                membership::approve(s, 0, harmion_node::access::Actor::Owner, cluster, peer)
            })
            .await
            .unwrap();
    }
    async fn create(&self, content: u8) {
        let credential = self.admin.clone();
        self.store
            .run(move |s| {
                application::save(
                    s,
                    &mut SystemHost,
                    &credential,
                    &SaveRequest {
                        request_id: RequestId([content; 32]),
                        content_id: ContentId([content; 32]),
                        command: Command::Create {
                            fields: [(Field::Body, Value::Body(format!("content {content}")))]
                                .into(),
                        },
                    },
                )
            })
            .await
            .unwrap();
    }
}

struct InProcess<'a> {
    local: &'a Node,
    remote: &'a Node,
}
impl PeerTransport for InProcess<'_> {
    async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        assert_eq!(peer, &self.remote.binding);
        let certificate = self.local.binding.key.clone();
        let response = self
            .remote
            .store
            .run(move |s| {
                membership::handle(
                    s,
                    &certificate,
                    &PeerRequest {
                        cluster: local.cluster,
                        node: local.node,
                        command,
                    },
                )
            })
            .await?;
        Ok(response.reply)
    }
}

struct Flaky<'a> {
    inner: InProcess<'a>,
    retry_after_ms: u32,
    fail_page: AtomicU32,
    fail_accept: AtomicU32,
    page_attempts: AtomicU32,
    accept_attempts: AtomicU32,
    status_count: AtomicU32,
    cursor_count: AtomicU32,
}
impl<'a> Flaky<'a> {
    fn new(inner: InProcess<'a>, retry_after_ms: u32) -> Self {
        Self {
            inner,
            retry_after_ms,
            fail_page: AtomicU32::new(0),
            fail_accept: AtomicU32::new(0),
            page_attempts: AtomicU32::new(0),
            accept_attempts: AtomicU32::new(0),
            status_count: AtomicU32::new(0),
            cursor_count: AtomicU32::new(0),
        }
    }
}
impl PeerTransport for Flaky<'_> {
    async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        match &command {
            PeerCommand::Page { .. } => {
                let attempt = self.page_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt <= self.fail_page.load(Ordering::SeqCst) {
                    return Err(Error::Capacity {
                        retry_after_ms: self.retry_after_ms,
                    });
                }
            }
            PeerCommand::Accept(_) => {
                let attempt = self.accept_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt <= self.fail_accept.load(Ordering::SeqCst) {
                    return Err(Error::Capacity {
                        retry_after_ms: self.retry_after_ms,
                    });
                }
            }
            PeerCommand::Status => {
                self.status_count.fetch_add(1, Ordering::SeqCst);
            }
            PeerCommand::Cursor { .. } => {
                self.cursor_count.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
        self.inner.exchange(local, peer, command).await
    }
}

/// Returns a slow Capacity answer forever, counting how many attempts reached
/// the transport.
struct SlowCapacity<'a> {
    #[allow(dead_code)]
    inner: InProcess<'a>,
    delay: Duration,
    retry_after_ms: u32,
    attempts: AtomicU32,
}

impl PeerTransport for SlowCapacity<'_> {
    async fn exchange(
        &self,
        _local: Identity,
        _peer: &Peer,
        _command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        Err(Error::Capacity {
            retry_after_ms: self.retry_after_ms,
        })
    }
}

#[tokio::test]
async fn page_capacity_waits_and_resumes_from_the_same_cursor() {
    let a = Node::new(2);
    let b = Node::new(3);
    a.approve(&b).await;
    b.approve(&a).await;
    b.create(5).await;
    let transport = Flaky::new(
        InProcess {
            local: &a,
            remote: &b,
        },
        40,
    );
    transport.fail_page.store(2, Ordering::SeqCst);
    let started = Instant::now();
    let report = bounded_sync(sync::sync_once(&a.store, &transport, b.identity.node))
        .await
        .unwrap();
    assert_eq!(report.downloaded, 1);
    assert_eq!(transport.page_attempts.load(Ordering::SeqCst), 3);
    // Two retries waited for the server's retry_after_ms each.
    assert!(started.elapsed() >= Duration::from_millis(60));
    // The round kept its cursor and did not restart the preflight exchanges.
    assert_eq!(transport.status_count.load(Ordering::SeqCst), 1);
    assert_eq!(transport.cursor_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn accept_capacity_waits_and_completes_the_upload() {
    let a = Node::new(2);
    let b = Node::new(3);
    a.approve(&b).await;
    b.approve(&a).await;
    a.create(5).await;
    let transport = Flaky::new(
        InProcess {
            local: &a,
            remote: &b,
        },
        40,
    );
    transport.fail_accept.store(1, Ordering::SeqCst);
    let started = Instant::now();
    let report = bounded_sync(sync::sync_once(&a.store, &transport, b.identity.node))
        .await
        .unwrap();
    assert_eq!(report.uploaded, 1);
    assert_eq!(transport.accept_attempts.load(Ordering::SeqCst), 2);
    assert!(started.elapsed() >= Duration::from_millis(30));
    assert_eq!(transport.status_count.load(Ordering::SeqCst), 1);
    assert_eq!(transport.cursor_count.load(Ordering::SeqCst), 1);
    let entries = b
        .store
        .run(|s| s.transaction(|tx| Ok(tx.entries()?.len())))
        .await
        .unwrap();
    assert_eq!(entries, 1);
}

#[tokio::test]
async fn repeated_capacity_is_bounded_and_ends_the_round() {
    let a = Node::new(2);
    let b = Node::new(3);
    a.approve(&b).await;
    b.approve(&a).await;
    b.create(5).await;
    let transport = Flaky::new(
        InProcess {
            local: &a,
            remote: &b,
        },
        5,
    );
    transport.fail_page.store(u32::MAX, Ordering::SeqCst);
    let error = bounded_sync(sync::sync_once(&a.store, &transport, b.identity.node))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Capacity { retry_after_ms: 5 }));
    // One initial attempt plus the bounded retry budget, never an infinite
    // loop of capacity POSTs.
    assert_eq!(transport.page_attempts.load(Ordering::SeqCst), 4);
    assert_eq!(transport.status_count.load(Ordering::SeqCst), 1);
    assert_eq!(transport.cursor_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn repeated_slow_capacity_answers_stay_within_one_cumulative_deadline() {
    let a = Node::new(2);
    let b = Node::new(3);
    a.approve(&b).await;
    b.approve(&a).await;
    let deadline = Duration::from_millis(600);
    let transport = SlowCapacity {
        inner: InProcess {
            local: &a,
            remote: &b,
        },
        delay: Duration::from_millis(180),
        retry_after_ms: 60,
        attempts: AtomicU32::new(0),
    };
    let started = std::time::Instant::now();
    let error = sync::sync_once_within(&a.store, &transport, b.identity.node, deadline)
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        matches!(error, Error::Capacity { retry_after_ms: 60 }),
        "the budget is exhausted by retrying a Capacity answer: {error:?}"
    );
    // Old behaviour gave each attempt a fresh deadline and waited the full
    // retry_after each time (about 900ms for four attempts). The single
    // cumulative budget must bound the whole loop.
    assert!(
        elapsed <= deadline + Duration::from_millis(220),
        "cumulative capacity retries exceeded the single deadline: {elapsed:?}"
    );
    assert!(
        transport.attempts.load(Ordering::SeqCst) <= 3,
        "no attempt may start after the cumulative budget is spent"
    );
}
