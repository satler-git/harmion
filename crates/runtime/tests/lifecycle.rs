use harmion_client::{Client, ManagementClient};
use harmion_domain::*;
use harmion_local::ProtectedDir;
use harmion_node::{
    access::{App, Credential, Filter, Grants},
    oauth::{Client as OAuthClient, Code as OAuthCode},
    storage::Store,
};
use harmion_protocol::*;
use harmion_runtime::{
    BlockReason, ConfigOverrides, InitializeOptions, NodeRuntime, RuntimeOptions, initialize,
    is_initialized,
};
use harmion_store_sqlite::SqliteStore;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Base(PathBuf);

impl Base {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "harmion-runtime-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn node(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Base {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn options(root: &Path) -> RuntimeOptions {
    RuntimeOptions {
        management_socket: Some(root.join("management.sock")),
        app_socket: Some(root.join("app.sock")),
        overrides: ConfigOverrides {
            use_iroh: Some(false),
            public_lookup: Some(false),
            relay_urls: Some(Vec::new()),
            sync_seconds: Some(0),
            ..ConfigOverrides::default()
        },
        ..RuntimeOptions::default()
    }
}

fn admin(root: &Path) -> ManagementClient {
    ManagementClient::unix(root.join("management.sock"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initialize_start_status_stop_and_restart() {
    let base = Base::new();
    let root = base.node("node");
    assert!(!is_initialized(&root));
    let initialized = initialize(&root, &InitializeOptions::default()).unwrap();
    assert!(is_initialized(&root));
    assert!(initialized.config.founder);
    for file in [
        "node.db",
        "certificate.der",
        "private-key.der",
        "iroh.secret",
        "node.json",
    ] {
        assert!(root.join(file).is_file(), "{file} must exist");
    }
    assert!(!root.join("admin.secret").exists());
    // Initialization is not idempotent: a second attempt must not rewrite keys.
    assert!(initialize(&root, &InitializeOptions::default()).is_err());

    let runtime = NodeRuntime::start(&root, options(&root)).await.unwrap();
    let status = runtime.status().await.unwrap();
    assert!(status.running);
    assert_eq!(status.membership, "active");
    assert_eq!(status.peers, 0);
    assert_eq!(status.node_id, initialized.config.node_id);
    assert!(status.storage.database_bytes > 0);
    assert!(status.app_socket.ends_with("/app.sock"));
    assert!(!status.sync.enabled);
    let apps = admin(&root).call("apps", &[]).await.unwrap();
    assert!(
        apps["apps"].as_array().unwrap().is_empty(),
        "initialization must not create an App API credential"
    );

    // A second runtime must not open a second writer for the same directory.
    assert!(NodeRuntime::start(&root, options(&root)).await.is_err());

    let connection: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("connection.json")).unwrap()).unwrap();
    assert_eq!(connection["version"], 2);
    assert_eq!(
        connection["socket"].as_str().unwrap(),
        runtime.ready().app_socket
    );
    assert_eq!(
        connection["node_id"].as_str().unwrap(),
        initialized.config.node_id
    );

    runtime.shutdown().await.unwrap();
    assert!(runtime.is_stopped());
    assert!(!runtime.status().await.unwrap().running);

    // Durable state reopens without replay, and the identity is stable.
    let restarted = NodeRuntime::start(&root, options(&root)).await.unwrap();
    assert_eq!(restarted.ready().peer.node_id, initialized.config.node_id);
    restarted.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_approve_and_sync_both_directions_through_the_app_api() {
    let base = Base::new();
    let a_root = base.node("a");
    let b_root = base.node("b");
    let a = initialize(&a_root, &InitializeOptions::default()).unwrap();
    let join = InitializeOptions {
        cluster_id: Some(a.config.cluster_id.clone()),
        ..InitializeOptions::default()
    };
    let b = initialize(&b_root, &join).unwrap();
    assert!(!b.config.founder);
    assert_eq!(b.config.cluster_id, a.config.cluster_id);

    let a_runtime = NodeRuntime::start(&a_root, options(&a_root)).await.unwrap();
    let b_runtime = NodeRuntime::start(&b_root, options(&b_root)).await.unwrap();
    // A joiner is not active until the existing cluster admits it.
    assert_eq!(b_runtime.status().await.unwrap().membership, "unconfirmed");

    let a_admin = admin(&a_root);
    let b_admin = admin(&b_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();
    let b_directory = ProtectedDir::open(&b_root).unwrap();
    let joined = b_admin.call("join", &a_registration).await.unwrap();
    b_directory
        .replace("peer.json", &serde_json::to_vec(&joined).unwrap())
        .unwrap();
    // The registration now carries the cluster root the owner verified.
    let b_registration: serde_json::Value =
        serde_json::from_slice(&std::fs::read(b_root.join("peer.json")).unwrap()).unwrap();
    assert!(b_registration["cluster_root"].is_string());
    let approved = a_admin
        .call("approve", &serde_json::to_vec(&b_registration).unwrap())
        .await
        .unwrap();
    assert_eq!(approved["approved"], true);

    let from_a = ContentId([4; 32]);
    a_admin
        .save(&SaveRequest {
            request_id: RequestId([1; 32]),
            content_id: from_a,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("from-a".into()))].into(),
            },
        })
        .await
        .unwrap();

    let report = tokio::time::timeout(std::time::Duration::from_secs(30), b_runtime.sync_now())
        .await
        .expect("sync round must converge within the bounded wait")
        .unwrap();
    assert!(
        report.peers.iter().all(|peer| peer.error.is_none()),
        "{report:?}"
    );
    assert_eq!(
        b_admin.get(from_a).await.unwrap()["content"]["body"],
        "from-a"
    );
    // Admitting B also delivers the membership evidence, so B becomes active.
    assert_eq!(b_runtime.status().await.unwrap().membership, "active");

    let from_b = ContentId([5; 32]);
    b_admin
        .save(&SaveRequest {
            request_id: RequestId([2; 32]),
            content_id: from_b,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("from-b".into()))].into(),
            },
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), a_runtime.sync_now())
        .await
        .expect("sync round must converge within the bounded wait")
        .unwrap();
    assert_eq!(
        a_admin.get(from_b).await.unwrap()["content"]["body"],
        "from-b"
    );
    let status = a_runtime.status().await.unwrap();
    assert_eq!(status.peers, 1);
    assert_eq!(status.sync.rounds_completed, 0); // manual sync does not bump the scheduler
    assert!(status.sync.last_error.is_none());

    a_runtime.shutdown().await.unwrap();
    b_runtime.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gated_sync_aborts_inflight_rounds_when_policy_becomes_blocked() {
    let base = Base::new();
    let a_root = base.node("a");
    let a = initialize(&a_root, &InitializeOptions::default()).unwrap();
    let join = InitializeOptions {
        cluster_id: Some(a.config.cluster_id.clone()),
        sync_seconds: 0,
        ..InitializeOptions::default()
    };
    let mut peer_roots = Vec::new();
    for index in 0..4 {
        let root = base.node(&format!("peer{index}"));
        initialize(&root, &join).unwrap();
        peer_roots.push(root);
    }
    // A has no scheduler wave of its own; the only rounds are sync_gated's.
    let mut a_options = options(&a_root);
    a_options.overrides.sync_seconds = Some(0);
    let a_runtime = Arc::new(NodeRuntime::start(&a_root, a_options).await.unwrap());
    let a_admin = admin(&a_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();

    // Every approved peer points at a listener that accepts TCP and holds the
    // connection without completing TLS, keeping four rounds in flight.
    let stall = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stall_addr = stall.local_addr().unwrap();
    let stall_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = stall.accept().await {
            held.push(stream);
        }
    });
    for root in &peer_roots {
        let peer_runtime = NodeRuntime::start(root, options(root)).await.unwrap();
        let joined = admin(root).call("join", &a_registration).await.unwrap();
        let mut registration = joined;
        registration["binding"]["endpoint"] = serde_json::Value::String(stall_addr.to_string());
        let approved = a_admin
            .call("approve", &serde_json::to_vec(&registration).unwrap())
            .await
            .unwrap();
        assert_eq!(approved["approved"], true);
        peer_runtime.shutdown().await.unwrap();
    }

    let runtime = a_runtime.clone();
    let sync = tokio::spawn(async move { runtime.sync_gated().await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !sync.is_finished(),
        "the gated sweep must still have rounds in flight"
    );
    a_runtime.set_sync_policy(false, Some(BlockReason::new("wifi_only")));
    let result = tokio::time::timeout(Duration::from_secs(2), sync)
        .await
        .expect("a blocked policy aborts in-flight rounds promptly")
        .unwrap();
    assert!(
        matches!(
            result,
            Err(harmion_runtime::Error::SyncBlocked(ref code)) if code == "wifi_only"
        ),
        "{result:?}"
    );
    a_runtime.shutdown().await.unwrap();
    stall_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_sync_success_refreshes_scheduler_backoff_and_status() {
    let base = Base::new();
    let a_root = base.node("a");
    let b_root = base.node("b");
    let a = initialize(
        &a_root,
        &InitializeOptions {
            sync_seconds: 1,
            ..InitializeOptions::default()
        },
    )
    .unwrap();
    let b = initialize(
        &b_root,
        &InitializeOptions {
            cluster_id: Some(a.config.cluster_id.clone()),
            sync_seconds: 0,
            ..InitializeOptions::default()
        },
    )
    .unwrap();
    let mut a_options = options(&a_root);
    a_options.overrides.sync_seconds = Some(1);
    let a_runtime = Arc::new(NodeRuntime::start(&a_root, a_options).await.unwrap());
    let a_admin = admin(&a_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();

    // B joins, then stops so A's automatic rounds fail with a reachability
    // error and accumulate backoff/unreachable status.
    let b_runtime = NodeRuntime::start(&b_root, options(&b_root)).await.unwrap();
    let b_admin = admin(&b_root);
    let b_directory = ProtectedDir::open(&b_root).unwrap();
    let joined = b_admin.call("join", &a_registration).await.unwrap();
    b_directory
        .replace("peer.json", &serde_json::to_vec(&joined).unwrap())
        .unwrap();
    let b_registration = serde_json::from_slice::<serde_json::Value>(
        &std::fs::read(b_root.join("peer.json")).unwrap(),
    )
    .unwrap();
    a_admin
        .call("approve", &serde_json::to_vec(&b_registration).unwrap())
        .await
        .unwrap();
    b_runtime.shutdown().await.unwrap();
    let b_hex = hex(&b.config.identity().unwrap().node.0);

    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(45);
    loop {
        let state = a_runtime.sync_state();
        if state.unreachable >= 1 && state.retrying.contains_key(&b_hex) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "peer did not reach backoff/unreachable state: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let before = a_runtime.sync_state();

    // Bring B back and repair it through the manual path.
    let b_runtime = NodeRuntime::start(&b_root, options(&b_root)).await.unwrap();
    let report = tokio::time::timeout(Duration::from_secs(30), a_runtime.sync_now())
        .await
        .expect("manual sync converges")
        .unwrap();
    assert!(
        report.peers.iter().all(|peer| peer.error.is_none()),
        "{report:?}"
    );

    // The scheduler ingests the manual outcome: the old backoff is cleared,
    // the peer is no longer reported as retrying/unreachable, and the next
    // automatic attempt is placed one interval out rather than hours away.
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(3);
    loop {
        let state = a_runtime.sync_state();
        if state.unreachable == 0
            && !state.retrying.contains_key(&b_hex)
            && state.last_success_at > before.last_success_at
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "manual success did not refresh scheduler state: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let after_manual = a_runtime.sync_state();
    let rounds_before = after_manual.rounds_completed;
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(6);
    loop {
        let state = a_runtime.sync_state();
        if state.rounds_completed > rounds_before {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the next automatic round did not follow the refreshed interval: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    a_runtime.shutdown().await.unwrap();
    b_runtime.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_sync_runs_peers_concurrently_despite_an_offline_peer() {
    let base = Base::new();
    let a_root = base.node("a");
    let b_root = base.node("b");
    let c_root = base.node("c");
    let a = initialize(&a_root, &InitializeOptions::default()).unwrap();
    let join = InitializeOptions {
        cluster_id: Some(a.config.cluster_id.clone()),
        ..InitializeOptions::default()
    };
    initialize(&b_root, &join).unwrap();
    initialize(&c_root, &join).unwrap();

    let a_runtime = Arc::new(NodeRuntime::start(&a_root, options(&a_root)).await.unwrap());
    let b_runtime = Arc::new(NodeRuntime::start(&b_root, options(&b_root)).await.unwrap());
    // Start C once to write its registration, then stop it and point its
    // endpoint at a listener that never completes the TLS handshake.
    {
        let c_runtime = NodeRuntime::start(&c_root, options(&c_root)).await.unwrap();
        c_runtime.shutdown().await.unwrap();
    }
    let stall = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stall_addr = stall.local_addr().unwrap();
    let stall_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = stall.accept().await {
            held.push(stream);
        }
    });

    let a_admin = admin(&a_root);
    let b_admin = admin(&b_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();
    let b_directory = ProtectedDir::open(&b_root).unwrap();
    let joined = b_admin.call("join", &a_registration).await.unwrap();
    b_directory
        .replace("peer.json", &serde_json::to_vec(&joined).unwrap())
        .unwrap();
    let b_registration = serde_json::from_slice::<serde_json::Value>(
        &std::fs::read(b_root.join("peer.json")).unwrap(),
    )
    .unwrap();
    a_admin
        .call("approve", &serde_json::to_vec(&b_registration).unwrap())
        .await
        .unwrap();

    let mut c_registration = serde_json::from_slice::<serde_json::Value>(
        &std::fs::read(c_root.join("peer.json")).unwrap(),
    )
    .unwrap();
    c_registration["binding"]["endpoint"] = serde_json::Value::String(stall_addr.to_string());
    let approved = a_admin
        .call("approve", &serde_json::to_vec(&c_registration).unwrap())
        .await
        .unwrap();
    assert_eq!(approved["approved"], true);

    let from_b = ContentId([5; 32]);
    b_admin
        .save(&SaveRequest {
            request_id: RequestId([2; 32]),
            content_id: from_b,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("from-b".into()))].into(),
            },
        })
        .await
        .unwrap();

    let runtime = a_runtime.clone();
    let sync_handle = tokio::spawn(async move { runtime.sync_now().await });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the online peer was blocked by the offline peer"
        );
        if let Ok(view) = a_admin.get(from_b).await
            && view["content"]["body"] == "from-b"
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !sync_handle.is_finished(),
        "the stalled peer must still be pending after the online peer finished"
    );
    sync_handle.abort();
    let _ = sync_handle.await;
    a_runtime.shutdown().await.unwrap();
    b_runtime.shutdown().await.unwrap();
    stall_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_sync_does_not_schedule_an_extra_recovery_wave() {
    let base = Base::new();
    let a_root = base.node("a");
    let b_root = base.node("b");
    let a = initialize(&a_root, &InitializeOptions::default()).unwrap();
    let join = InitializeOptions {
        cluster_id: Some(a.config.cluster_id.clone()),
        ..InitializeOptions::default()
    };
    initialize(&b_root, &join).unwrap();

    let mut a_options = options(&a_root);
    a_options.overrides.sync_seconds = Some(30);
    let a_runtime = Arc::new(NodeRuntime::start(&a_root, a_options).await.unwrap());
    let b_runtime = Arc::new(NodeRuntime::start(&b_root, options(&b_root)).await.unwrap());
    let a_admin = admin(&a_root);
    let b_admin = admin(&b_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();
    let b_directory = ProtectedDir::open(&b_root).unwrap();
    let joined = b_admin.call("join", &a_registration).await.unwrap();
    b_directory
        .replace("peer.json", &serde_json::to_vec(&joined).unwrap())
        .unwrap();
    let b_registration = serde_json::from_slice::<serde_json::Value>(
        &std::fs::read(b_root.join("peer.json")).unwrap(),
    )
    .unwrap();
    a_admin
        .call("approve", &serde_json::to_vec(&b_registration).unwrap())
        .await
        .unwrap();

    // Wait for the first automatic round so the next automatic slot is 30s
    // away; any round within the next few seconds is a manual-side wave.
    let mut automatic_ready = false;
    for _ in 0..200 {
        if a_runtime.status().await.unwrap().sync.rounds_completed >= 1 {
            automatic_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(automatic_ready, "automatic round did not complete");
    let before = a_runtime.sync_state();
    let report = tokio::time::timeout(Duration::from_secs(30), a_runtime.sync_now())
        .await
        .expect("manual sync converges")
        .unwrap();
    assert!(
        report.peers.iter().all(|peer| peer.error.is_none()),
        "{report:?}"
    );
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let after = a_runtime.sync_state();
    assert_eq!(
        after.rounds_completed, before.rounds_completed,
        "manual sync must not schedule a follow-up recovery round"
    );
    assert_eq!(after.last_round_at, before.last_round_at);
    assert!(after.inflight.is_empty());
    a_runtime.shutdown().await.unwrap();
    b_runtime.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_migrates_legacy_admin_secret_and_preserves_ordinary_apps_and_data() {
    const PUBLIC_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEQA48jpEO00FYkzCP5HvEDl3Jg+7s10JkfQ8b1yAS8z fixture";
    let base = Base::new();
    let root = base.node("node");
    let initialized = initialize(&root, &InitializeOptions::default()).unwrap();
    let runtime = NodeRuntime::start(&root, options(&root)).await.unwrap();
    let management = admin(&root);
    runtime.enroll_owner(PUBLIC_KEY, "test").await.unwrap();
    let content = ContentId([7; 32]);
    management
        .save(&SaveRequest {
            request_id: RequestId([1; 32]),
            content_id: content,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("legacy body".into()))].into(),
            },
        })
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let legacy_secret = [0x11; 32];
    let legacy_id = AppId([0x21; 32]);
    let ordinary_secret = [0x22; 32];
    let ordinary_id = AppId([0x23; 32]);
    let ordinary_grants = Grants {
        read: Some(Filter::All),
        write: Some(Filter::All),
        ..Grants::default()
    };
    {
        let identity = initialized.config.identity().unwrap();
        let mut store = SqliteStore::open(root.join("node.db"), identity).unwrap();
        store
            .transaction(|tx| {
                tx.insert_app(&App {
                    id: legacy_id,
                    verifier: Credential::from_bytes(legacy_secret).verifier(),
                    expires_at: i64::MAX,
                    revoked: false,
                    grants: Grants::administrator(),
                })?;
                tx.insert_app(&App {
                    id: ordinary_id,
                    verifier: Credential::from_bytes(ordinary_secret).verifier(),
                    expires_at: i64::MAX,
                    revoked: false,
                    grants: ordinary_grants.clone(),
                })?;
                let legacy_client = OAuthClient {
                    id: legacy_id,
                    name: "legacy admin".into(),
                    redirect: String::new(),
                };
                tx.put_oauth_client(&legacy_client)?;
                tx.put_oauth_family([0x31; 32], legacy_id, i64::MAX)?;
                tx.put_oauth_code(
                    [0x32; 32],
                    &OAuthCode {
                        client: legacy_id,
                        redirect: String::new(),
                        challenge: [0; 32],
                        generation: 0,
                        expires_at: i64::MAX,
                        family: Some([0x31; 32]),
                    },
                )?;
                let ordinary_client = OAuthClient {
                    id: ordinary_id,
                    name: "ordinary app".into(),
                    redirect: String::new(),
                };
                tx.put_oauth_client(&ordinary_client)?;
                tx.put_oauth_family([0x41; 32], ordinary_id, i64::MAX)?;
                Ok(())
            })
            .unwrap();
    }
    ProtectedDir::open(&root)
        .unwrap()
        .write_new("admin.secret", &legacy_secret)
        .unwrap();

    let runtime = NodeRuntime::start(&root, options(&root)).await.unwrap();
    assert!(!root.join("admin.secret").exists());
    let admin = admin(&root);
    let apps = admin.call("apps", &[]).await.unwrap();
    let apps = apps["apps"].as_array().unwrap();
    let legacy = apps
        .iter()
        .find(|app| app["app_id"] == hex(&legacy_id.0))
        .unwrap();
    assert_eq!(legacy["revoked"], true);
    let ordinary = apps
        .iter()
        .find(|app| app["app_id"] == hex(&ordinary_id.0))
        .unwrap();
    assert_eq!(ordinary["revoked"], false);

    let info: ConnectionInfo =
        serde_json::from_slice(&std::fs::read(root.join("connection.json")).unwrap()).unwrap();
    let legacy_client = Client::new(info.clone(), legacy_secret).unwrap();
    assert!(matches!(
        legacy_client.call("get", &content.0).await,
        Err(harmion_client::Error::Api(api)) if api.status == 401
    ));
    let ordinary_client = Client::new(info, ordinary_secret).unwrap();
    assert_eq!(
        ordinary_client.get(content).await.unwrap()["content"]["body"],
        "legacy body"
    );
    assert_eq!(
        admin.get(content).await.unwrap()["content"]["body"],
        "legacy body"
    );
    let status = admin.owner_status().await.unwrap();
    assert_eq!(status["enforce"], true);
    assert_eq!(status["credentials"].as_array().unwrap().len(), 1);
    assert_eq!(status["audit_valid"], true);
    runtime.shutdown().await.unwrap();

    let identity = initialized.config.identity().unwrap();
    let mut store = SqliteStore::open(root.join("node.db"), identity).unwrap();
    let stored_legacy = store
        .transaction(|tx| tx.app_by_id(legacy_id))
        .unwrap()
        .unwrap();
    assert!(stored_legacy.revoked);
    assert_eq!(stored_legacy.grants, Grants::default());
    let stored_ordinary = store
        .transaction(|tx| tx.app_by_id(ordinary_id))
        .unwrap()
        .unwrap();
    assert!(!stored_ordinary.revoked);
    assert_eq!(stored_ordinary.grants, ordinary_grants);
    store
        .transaction(|tx| {
            assert!(!tx.oauth_app_has_family(legacy_id, 0)?);
            assert!(tx.oauth_code([0x32; 32])?.is_none());
            assert!(tx.oauth_app_has_family(ordinary_id, 0)?);
            Ok(())
        })
        .unwrap();

    // Restarting the migrated node is idempotent.
    let runtime = NodeRuntime::start(&root, options(&root)).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_refuses_an_unsafe_legacy_admin_secret_path() {
    let base = Base::new();
    let root = base.node("node");
    initialize(&root, &InitializeOptions::default()).unwrap();
    let target = base.node("outside-secret");
    std::fs::write(&target, [9u8; 32]).unwrap();
    std::os::unix::fs::symlink(&target, root.join("admin.secret")).unwrap();
    assert!(NodeRuntime::start(&root, options(&root)).await.is_err());
    assert_eq!(std::fs::read(&target).unwrap(), [9u8; 32]);
    assert!(
        root.join("admin.secret")
            .symlink_metadata()
            .unwrap()
            .is_symlink()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_sync_ignores_the_host_policy_but_gated_sync_obeys_it() {
    let base = Base::new();
    let a_root = base.node("a");
    let b_root = base.node("b");
    let a = initialize(&a_root, &InitializeOptions::default()).unwrap();
    let join = InitializeOptions {
        cluster_id: Some(a.config.cluster_id.clone()),
        ..InitializeOptions::default()
    };
    initialize(&b_root, &join).unwrap();

    // A starts with the host policy already blocked, as on a metered network.
    let a_runtime = NodeRuntime::start(
        &a_root,
        RuntimeOptions {
            sync_blocked: Some(BlockReason::new("wifi_only")),
            ..options(&a_root)
        },
    )
    .await
    .unwrap();
    let b_runtime = NodeRuntime::start(&b_root, options(&b_root)).await.unwrap();

    let a_admin = admin(&a_root);
    let b_admin = admin(&b_root);
    let a_registration = std::fs::read(a_root.join("peer.json")).unwrap();
    let b_directory = ProtectedDir::open(&b_root).unwrap();
    let joined = b_admin.call("join", &a_registration).await.unwrap();
    b_directory
        .replace("peer.json", &serde_json::to_vec(&joined).unwrap())
        .unwrap();
    let b_registration: serde_json::Value =
        serde_json::from_slice(&std::fs::read(b_root.join("peer.json")).unwrap()).unwrap();
    a_admin
        .call("approve", &serde_json::to_vec(&b_registration).unwrap())
        .await
        .unwrap();

    // The policy-obeying path is refused before any peer is contacted (SR-2).
    assert!(a_runtime.sync_gated().await.is_err());
    // The owner-confirmed manual path ignores the host policy and reaches B.
    let report = tokio::time::timeout(std::time::Duration::from_secs(30), a_runtime.sync_now())
        .await
        .expect("sync round must converge within the bounded wait")
        .unwrap();
    assert!(
        report.peers.iter().all(|peer| peer.error.is_none()),
        "{report:?}"
    );

    a_runtime.shutdown().await.unwrap();
    b_runtime.shutdown().await.unwrap();
}
