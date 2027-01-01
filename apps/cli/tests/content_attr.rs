use harmion_client::protocol::{
    LogEpoch, PeerBinding, PeerRegistration,
    domain::{ClusterId, NodeId},
    hex,
};
use harmion_net_native::{
    NativeTransport, SharedStore, management, management_server, tls::TlsIdentity,
};
use harmion_node::storage::Identity;
use harmion_store_sqlite::SqliteStore;
use serde_json::{Value as Json, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Output,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{net::UnixListener, sync::watch, task::JoinHandle};

static NEXT: AtomicU64 = AtomicU64::new(0);
const NODE_ID: &str = "0202020202020202020202020202020202020202020202020202020202020202";

struct TestNode {
    base: PathBuf,
    node_dir: PathBuf,
    runtime_root: PathBuf,
    stop: watch::Sender<bool>,
    server: JoinHandle<()>,
}

impl TestNode {
    async fn start() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hca-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let node_dir = base.join("node");
        let runtime_root = base.join("runtime");
        for directory in [&base, &node_dir, &runtime_root] {
            std::fs::create_dir_all(directory).unwrap();
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let config = node_dir.join("node.json");
        std::fs::write(
            &config,
            serde_json::to_vec(&json!({"node_id": NODE_ID})).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();

        let socket_dir = runtime_root.join(&NODE_ID[..16]);
        std::fs::create_dir_all(&socket_dir).unwrap();
        std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = socket_dir.join("management.sock");

        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([2; 32]),
            epoch: LogEpoch([3; 32]),
        };
        let store = SharedStore::new(SqliteStore::open(":memory:", identity).unwrap());
        let tls = Arc::new(TlsIdentity::generate().unwrap());
        let registration = PeerRegistration {
            version: 2,
            cluster_id: hex(&[1; 32]),
            node_id: NODE_ID.to_owned(),
            binding: PeerBinding::Https {
                certificate: hex(&[4; 32]),
                endpoint: "127.0.0.1:0".into(),
            },
            signing_key: None,
            cluster_root: None,
        };
        let transport = Arc::new(NativeTransport {
            membership_signer: None,
            tls,
            iroh: None,
            signed_https_roots: Vec::new(),
        });
        let context = Arc::new(management::Context::new(store, transport, registration));
        let listener = UnixListener::bind(&socket).unwrap();
        let (stop, receiver) = watch::channel(false);
        let server = tokio::spawn(async move {
            let _ = management_server::serve(listener, context, receiver).await;
        });
        Self {
            base,
            node_dir,
            runtime_root,
            stop,
            server,
        }
    }

    async fn cli(&self, args: &[&str]) -> Output {
        let node_dir = self.node_dir.clone();
        let runtime_root = self.runtime_root.clone();
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        tokio::task::spawn_blocking(move || {
            let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_harmion"));
            command.arg("--node").arg(node_dir);
            command.args(args);
            command.env("HARMION_RUNTIME_DIR", runtime_root);
            command.output().expect("run harmion")
        })
        .await
        .unwrap()
    }

    fn request_file(&self, name: &str) -> String {
        self.runtime_root
            .join(name)
            .to_str()
            .expect("UTF-8 request path")
            .to_owned()
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn parse_json(output: &Output) -> Json {
    assert!(
        output.status.success(),
        "harmion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "harmion stdout is not JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn attribute<'a>(view: &'a Json, namespace: &str, key: &str) -> Option<&'a Json> {
    view["content"]["attributes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["namespace"] == namespace && entry["key"] == key)
        .map(|entry| &entry["value"])
}

async fn create_fixture(node: &TestNode, body: &Path, request_file: &str) -> String {
    let output = node
        .cli(&[
            "content",
            "create",
            body.to_str().unwrap(),
            request_file,
            "note",
            "--attr",
            "wiki.title=Page",
            "--attr-json",
            "user.flag=true",
            "--attr-json",
            "user.count=2",
        ])
        .await;
    let created = parse_json(&output);
    let id = created["content_id"].as_str().unwrap().to_owned();
    assert_eq!(created["result"]["saved"], true, "{created}");
    let view = &created["result"]["view"];
    assert_eq!(
        view["content"]["body"],
        std::fs::read_to_string(body).unwrap()
    );
    assert_eq!(view["content"]["kinds"], json!(["note"]));
    assert_eq!(attribute(view, "wiki", "title"), Some(&json!("Page")));
    assert_eq!(attribute(view, "user", "flag"), Some(&json!(true)));
    assert_eq!(attribute(view, "user", "count"), Some(&json!(2)));
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attr_set_unset_and_list_preserve_other_fields() {
    let node = TestNode::start().await;
    let body = node.base.join("body.txt");
    std::fs::write(&body, "hello\n").unwrap();
    let id = create_fixture(&node, &body, &node.request_file("req-create.bin")).await;

    let request = node.request_file("req-set-string.bin");
    let output = node
        .cli(&[
            "content",
            "attr",
            "set",
            &id,
            "wiki.daily-ext-date",
            "2026-12-03",
            &request,
        ])
        .await;
    let result = parse_json(&output);
    assert_eq!(result["changed"], true, "{result}");
    assert_eq!(result["result"]["saved"], true, "{result}");

    let output = node.cli(&["content", "get", &id]).await;
    let view = parse_json(&output);
    assert_eq!(view["content"]["body"], "hello\n");
    assert_eq!(view["content"]["kinds"], json!(["note"]));
    assert_eq!(
        attribute(&view, "wiki", "daily-ext-date"),
        Some(&json!("2026-12-03"))
    );
    assert_eq!(attribute(&view, "wiki", "title"), Some(&json!("Page")));
    assert_eq!(attribute(&view, "user", "flag"), Some(&json!(true)));
    assert_eq!(attribute(&view, "user", "count"), Some(&json!(2)));

    let request = node.request_file("req-set-json.bin");
    let output = node
        .cli(&[
            "content",
            "attr",
            "set",
            "--json",
            &id,
            "user.count",
            "3",
            &request,
        ])
        .await;
    let result = parse_json(&output);
    assert_eq!(result["changed"], true, "{result}");
    let output = node.cli(&["content", "get", &id]).await;
    let view = parse_json(&output);
    assert_eq!(attribute(&view, "user", "count"), Some(&json!(3)));
    assert_eq!(
        attribute(&view, "wiki", "daily-ext-date"),
        Some(&json!("2026-12-03"))
    );

    let request = node.request_file("req-unset.bin");
    let output = node
        .cli(&["content", "attr", "unset", &id, "wiki.title", &request])
        .await;
    let result = parse_json(&output);
    assert_eq!(result["changed"], true, "{result}");
    let output = node.cli(&["content", "get", &id]).await;
    let view = parse_json(&output);
    assert_eq!(attribute(&view, "wiki", "title"), None);
    assert_eq!(view["content"]["body"], "hello\n");
    assert_eq!(view["content"]["kinds"], json!(["note"]));
    assert_eq!(
        attribute(&view, "wiki", "daily-ext-date"),
        Some(&json!("2026-12-03"))
    );
    assert_eq!(attribute(&view, "user", "flag"), Some(&json!(true)));
    assert_eq!(attribute(&view, "user", "count"), Some(&json!(3)));

    let output = node
        .cli(&[
            "content",
            "attr",
            "unset",
            &id,
            "wiki.missing",
            &node.request_file("req-unset-absent.bin"),
        ])
        .await;
    let result = parse_json(&output);
    assert_eq!(result["changed"], false, "{result}");

    let output = node.cli(&["content", "attr", "list", &id]).await;
    let listed = parse_json(&output);
    assert_eq!(listed["content_id"], id);
    let entries = listed["attributes"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().any(|entry| {
        entry["namespace"] == "wiki"
            && entry["key"] == "daily-ext-date"
            && entry["value"] == json!("2026-12-03")
    }));
    assert!(entries.iter().any(|entry| {
        entry["namespace"] == "user" && entry["key"] == "count" && entry["value"] == json!(3)
    }));
    assert!(
        !entries
            .iter()
            .any(|entry| entry["namespace"] == "wiki" && entry["key"] == "title")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attr_set_without_request_file_persists_a_private_save_request() {
    let node = TestNode::start().await;
    let body = node.base.join("body.txt");
    std::fs::write(&body, "settings\n").unwrap();
    let id = create_fixture(&node, &body, &node.request_file("req-create-default.bin")).await;

    let output = node
        .cli(&["content", "attr", "set", &id, "user.theme", "dark"])
        .await;
    let result = parse_json(&output);
    assert_eq!(result["changed"], true, "{result}");
    let request_file = result["request_file"].as_str().unwrap();
    assert!(
        Path::new(request_file).starts_with(&node.runtime_root),
        "{request_file}"
    );
    let metadata = std::fs::metadata(request_file).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

    let output = node.cli(&["content", "get", &id]).await;
    let view = parse_json(&output);
    assert_eq!(attribute(&view, "user", "theme"), Some(&json!("dark")));
    assert_eq!(view["content"]["body"], "settings\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attr_set_and_unset_reject_invalid_keys_without_changing_content() {
    let node = TestNode::start().await;
    let body = node.base.join("body.txt");
    std::fs::write(&body, "hello\n").unwrap();
    let id = create_fixture(&node, &body, &node.request_file("req-create-bad.bin")).await;

    for key in ["wiki", "wiki.1bad", "wiki.bad key", "w i ki.key", "wiki."] {
        let output = node
            .cli(&[
                "content",
                "attr",
                "set",
                &id,
                key,
                "value",
                &node.request_file("req-invalid.bin"),
            ])
            .await;
        assert!(!output.status.success(), "{key} was accepted");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("属性"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = node.cli(&["content", "attr", "unset", &id, key]).await;
        assert!(!output.status.success(), "{key} was accepted");
    }

    let output = node
        .cli(&[
            "content",
            "attr",
            "set",
            "--json",
            &id,
            "wiki.daily-ext-date",
            "not-json",
            &node.request_file("req-invalid-json.bin"),
        ])
        .await;
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("属性"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = node.cli(&["content", "get", &id]).await;
    let view = parse_json(&output);
    assert_eq!(view["content"]["body"], "hello\n");
    assert_eq!(view["content"]["kinds"], json!(["note"]));
    assert_eq!(attribute(&view, "wiki", "title"), Some(&json!("Page")));
    assert_eq!(attribute(&view, "user", "flag"), Some(&json!(true)));
    assert_eq!(attribute(&view, "user", "count"), Some(&json!(2)));
    assert_eq!(attribute(&view, "wiki", "daily-ext-date"), None);
}
