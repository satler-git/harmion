//! End-to-end socket test: start the real binary, exercise the M0 + M1/M3
//! methods, then restart against the same `--data` file.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Server {
    child: Child,
    socket: PathBuf,
}

impl Server {
    /// Stop the server the way a session manager does, and wait for it.
    fn stop(mut self) -> std::process::ExitStatus {
        let sent = Command::new("kill")
            .arg("-TERM")
            .arg(self.child.id().to_string())
            .status()
            .expect("send SIGTERM");
        assert!(sent.success(), "kill failed: {sent:?}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("wait for wiki-server") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        panic!("wiki-server did not stop after SIGTERM");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn temp_root() -> PathBuf {
    let name = format!(
        "ws-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    // The default socket path adds `/runtime/harmion/wiki.sock` below the
    // root, and Unix socket paths are limited to SUN_LEN (108 bytes on Linux).
    // CI's TMPDIR is a long nix-shell directory, so use /tmp when needed.
    const SUN_PATH_LIMIT: usize = 108;
    let suffix = "/runtime/harmion/wiki.sock";
    let base = if std::env::temp_dir().as_os_str().as_bytes().len() + 1 + name.len() + suffix.len()
        >= SUN_PATH_LIMIT
    {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    let root = base.join(name);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn start(root: &Path) -> Server {
    let socket = root.join("wiki.sock");
    let data = root.join("wiki.json");
    let child = Command::new(env!("CARGO_BIN_EXE_wiki-server"))
        .arg("serve")
        .arg("--socket")
        .arg(&socket)
        .arg("--data")
        .arg(&data)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wiki-server");
    let server = Server { child, socket };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if UnixStream::connect(&server.socket).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "wiki-server did not start listening on {}",
        server.socket.display()
    );
}

fn rpc(socket: &Path, method: &str, params: Value) -> Value {
    let mut stream = UnixStream::connect(socket).expect("connect");
    let request = json!({ "id": 1, "method": method, "params": params });
    let mut bytes = serde_json::to_vec(&request).unwrap();
    bytes.push(b'\n');
    stream.write_all(&bytes).unwrap();
    stream.flush().unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("valid JSON response")
}

fn ok(socket: &Path, method: &str, params: Value) -> Value {
    let response = rpc(socket, method, params);
    assert!(
        response.get("error").is_none(),
        "{method} failed: {response}"
    );
    response["result"].clone()
}

fn cli(socket: &Path, args: &[&str], stdin: &str) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wiki-server"))
        .args(args)
        .arg("--socket")
        .arg(socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wiki-server CLI");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(stdin.as_bytes())
        .expect("write CLI stdin");
    let output = child.wait_with_output().expect("CLI output");
    assert!(
        output.status.success(),
        "CLI {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("CLI returns JSON")
}

#[test]
fn cli_reads_stdin_once_and_exposes_create_convert_save_and_delete() {
    let root = temp_root();
    let server = start(&root);
    let socket = server.socket.clone();

    let page = cli(
        &socket,
        &["create_page", "CLI page", "--tags", "a,b"],
        "# CLI\n\n!```rust|code\nfn main() {}\n```\n",
    );
    let page_id = page["id"].as_str().unwrap().to_owned();
    assert_eq!(page["type"], "page");
    assert_eq!(page["title"], "CLI page");
    assert_eq!(page["tags"], json!(["a", "b"]));
    assert_eq!(page["body"], "# CLI\n\n!```rust|code\nfn main() {}\n```\n");

    let report = cli(
        &socket,
        &["convert_fence", &page_id, "--fence-index", "0"],
        "",
    );
    assert_eq!(report["snippet"]["title"], "fn main() {}");
    assert_eq!(report["snippet"]["format"], "rust");
    assert_eq!(report["snippet"]["kinds"], json!(["wiki", "code"]));
    assert_eq!(report["page"]["rev"], 2);
    let snippet_id = report["snippet"]["id"].as_str().unwrap().to_owned();

    // A stdin body must arrive exactly once and must not be replaced by EOF.
    let saved = cli(
        &socket,
        &["save", &page_id, "--rev", "2"],
        "# Saved by CLI\n",
    );
    assert_eq!(saved["body"], "# Saved by CLI\n");
    assert_eq!(saved["rev"], 3);
    assert_eq!(
        ok(&socket, "open", json!({ "id": page_id }))["body"],
        "# Saved by CLI\n"
    );

    let snippet = cli(
        &socket,
        &["create_snippet", "CLI snippet", "--format", "hledger"],
        "2026-11-16 * z\n",
    );
    assert_eq!(snippet["type"], "snippet");
    assert_eq!(snippet["body"], "2026-11-16 * z\n");
    assert_eq!(snippet["format"], "hledger");
    assert_eq!(snippet["language"], "ledger");
    assert_eq!(snippet["kinds"], json!(["wiki", "ledger"]));

    let deleted = cli(&socket, &["delete", &snippet_id], "");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(
        rpc(&socket, "open", json!({ "id": snippet_id }))["error"]["code"],
        404
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn socket_round_trip_create_convert_save_export_and_restart() {
    let root = temp_root();
    let server = start(&root);
    let socket = server.socket.clone();

    let status = ok(&socket, "status", json!({}));
    assert_eq!(status["backend"], "json");
    assert_eq!(status["contents"]["pages"], 17);
    assert_eq!(status["contents"]["snippets"], 5);
    assert_eq!(
        status["persistence"],
        root.join("wiki.json").display().to_string()
    );
    let socket_mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(socket_mode, 0o600);

    let list = ok(&socket, "list", json!({}));
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "p-home")
    );
    let pages = ok(&socket, "list", json!({ "type": "page" }));
    assert!(
        pages["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["type"] == "page")
    );

    let search = rpc(&socket, "search", json!({ "query": "電気" }));
    assert_eq!(search["error"]["code"], 503);

    let workspace = ok(&socket, "workspace", json!({ "id": "p-home" }));
    for key in [
        "page", "before", "after", "snippet", "outline", "links", "related", "recent", "info",
    ] {
        assert!(workspace.get(key).is_some(), "workspace missing {key}");
    }
    assert_eq!(workspace["page"]["title"], "家計の記録");
    assert_eq!(
        workspace["snippet"]["id"],
        "3f2a9c1e00000000000000000000000000000000000000000000000000000001"
    );
    assert!(workspace["before"].as_array().unwrap().iter().any(|line| {
        line.as_str()
            .is_some_and(|line| line.contains("毎月の支出"))
    }));
    assert!(workspace["info"]["word_count"].as_u64().unwrap() > 0);

    let created_snippet = ok(
        &socket,
        "create_snippet",
        json!({ "title": "Socket snippet", "body": "2026-11-16 * y\n", "format": "hledger" }),
    );
    assert_eq!(created_snippet["type"], "snippet");
    assert_eq!(created_snippet["format"], "hledger");
    assert_eq!(created_snippet["language"], "ledger");
    assert_eq!(created_snippet["kinds"], json!(["wiki", "ledger"]));

    let created = ok(
        &socket,
        "create_page",
        json!({
            "title": "Integration page",
            "body": "# Integration\n\n!```rust|code\nfn main() {}\n```\n"
        }),
    );
    let page_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(page_id.len(), 64);
    assert_eq!(created["type"], "page");
    assert_eq!(created["rev"], 1);

    let report = ok(
        &socket,
        "convert_fence",
        json!({ "page_id": page_id, "fence_index": 0 }),
    );
    let snippet_id = report["snippet"]["id"].as_str().unwrap().to_owned();
    assert_eq!(report["snippet"]["type"], "snippet");
    assert_eq!(report["snippet"]["format"], "rust");
    assert_eq!(report["snippet"]["language"], "rust");
    assert_eq!(report["snippet"]["kinds"], json!(["wiki", "code"]));
    assert!(
        report["before_body"]
            .as_str()
            .unwrap()
            .contains("fn main() {}")
    );
    assert_eq!(
        report["after_body"].as_str().unwrap(),
        format!("# Integration\n\n!```rust|code||{snippet_id}\n```\n")
    );
    assert_eq!(report["page"]["rev"], 2);

    let opened = ok(&socket, "open", json!({ "id": page_id }));
    assert_eq!(opened["body"], report["after_body"]);
    assert_eq!(opened["rev"], 2);

    let saved = ok(
        &socket,
        "save",
        json!({ "id": page_id, "rev": 2, "body": "# Saved\n\ntext\n" }),
    );
    assert_eq!(saved["rev"], 3);
    assert_eq!(saved["body"], "# Saved\n\ntext\n");

    let conflict = rpc(
        &socket,
        "save",
        json!({ "id": page_id, "rev": 2, "body": "stale\n" }),
    );
    assert_eq!(conflict["error"]["code"], 409);
    assert_eq!(conflict["error"]["data"]["type"], "revision_conflict");
    assert_eq!(conflict["error"]["data"]["provided_rev"], 2);
    assert_eq!(conflict["error"]["data"]["current_rev"], 3);
    assert_eq!(
        ok(&socket, "open", json!({ "id": page_id }))["body"],
        "# Saved\n\ntext\n"
    );

    let conflicts = ok(&socket, "conflicts", json!({ "id": page_id }));
    assert_eq!(conflicts["supported"], true);
    assert_eq!(conflicts["type"], "revision_conflict");
    assert_eq!(conflicts["fields"][0]["field"]["type"], "body");

    let export_dir = root.join("export");
    let export = ok(
        &socket,
        "export",
        json!({ "dir": export_dir.display().to_string() }),
    );
    assert_eq!(export["raw"], false);
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(export_dir.join("manifest.json")).unwrap())
            .unwrap();
    assert!(
        manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["id"] == page_id.as_str() && entry["type"] == "page" })
    );
    let raw_export = ok(
        &socket,
        "export",
        json!({ "dir": export_dir.join("raw").display().to_string(), "raw": true }),
    );
    let page_file = raw_export["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| {
            file["path"]
                .as_str()
                .is_some_and(|path| path.starts_with("pages/") && path.contains(&page_id[..8]))
        })
        .unwrap();
    assert!(page_file["content"].as_str().unwrap().contains("# Saved"));

    let transcluded = ok(&socket, "transclude", json!({ "id": "p-home", "depth": 1 }));
    assert!(transcluded["body"].as_str().unwrap().contains("2026-11-16"));
    assert!(!transcluded["children"].as_array().unwrap().is_empty());

    let deleted = ok(&socket, "delete", json!({ "id": snippet_id }));
    assert_eq!(deleted["deleted"], true);
    assert_eq!(
        rpc(&socket, "open", json!({ "id": snippet_id }))["error"]["code"],
        404
    );

    drop(server);

    // Restart against the same data file: the created page and its final body
    // must survive, while the deleted snippet must not return.
    let server = start(&root);
    let reopened = ok(&server.socket, "open", json!({ "id": page_id }));
    assert_eq!(reopened["body"], "# Saved\n\ntext\n");
    assert_eq!(reopened["rev"], 3);
    assert_eq!(
        rpc(&server.socket, "open", json!({ "id": snippet_id }))["error"]["code"],
        404
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn watch_blocks_until_a_mutation_and_returns_new_generation() {
    let root = temp_root();
    let server = start(&root);
    let socket = server.socket.clone();
    let first = ok(&socket, "watch", json!({"since": 0, "timeout_ms": 100}));
    let generation = first["generation"].as_u64().unwrap_or(0);
    let watcher_socket = socket.clone();
    let watcher = std::thread::spawn(move || {
        ok(
            &watcher_socket,
            "watch",
            json!({"since": generation, "timeout_ms": 3000}),
        )
    });
    std::thread::sleep(Duration::from_millis(100));
    ok(
        &socket,
        "update_meta",
        json!({"id": "p-home", "title": "watch test"}),
    );
    let changed = watcher.join().expect("watch thread");
    assert_eq!(changed["changed"], true);
    assert!(changed["generation"].as_u64().unwrap_or(0) > generation);
    assert!(
        changed["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
}

#[test]
fn sigterm_stops_gracefully_removes_the_socket_and_releases_watchers() {
    let root = temp_root();
    let server = start(&root);
    let socket = server.socket.clone();
    assert!(
        ok(&socket, "list", json!({}))["items"].is_array(),
        "the server should answer before the stop request"
    );

    let watcher_socket = socket.clone();
    let watcher = std::thread::spawn(move || {
        let mut stream = UnixStream::connect(&watcher_socket).expect("connect watcher");
        let request = json!({
            "id": 2,
            "method": "watch",
            "params": { "since": 0, "timeout_ms": 30_000 },
        });
        let mut bytes = serde_json::to_vec(&request).unwrap();
        bytes.push(b'\n');
        stream.write_all(&bytes).unwrap();
        stream.flush().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap()
    });
    std::thread::sleep(Duration::from_millis(100));

    let status = server.stop();
    assert!(status.success(), "wiki-server exited with {status:?}");
    assert!(
        !socket.exists(),
        "socket {} was left behind",
        socket.display()
    );
    assert_eq!(
        watcher.join().expect("watcher"),
        0,
        "the watch request should end with EOF instead of its timeout"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn socket_attachment_put_get_round_trip_and_large_payload() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let root = temp_root();
    let server = start(&root);
    let socket = server.socket.clone();

    // A small valid PNG header (1x1) so the server records dimensions.
    let mut png = vec![0u8; 33];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[12..16].copy_from_slice(b"IHDR");
    png[16..20].copy_from_slice(&1u32.to_be_bytes());
    png[20..24].copy_from_slice(&1u32.to_be_bytes());
    let encoded = BASE64.encode(&png);
    let created = ok(
        &socket,
        "attachment_put",
        json!({
            "name": "pixel.png",
            "media_type": "image/png",
            "data": encoded,
        }),
    );
    assert_eq!(created["type"], "attachment");
    assert_eq!(created["title"], "pixel.png");
    assert!(
        created["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind == "attachment")
    );
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(
        created["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attribute| attribute["key"] == "width")
            .unwrap()["value"],
        json!(1)
    );

    let fetched = ok(&socket, "attachment_get", json!({ "id": id }));
    assert_eq!(fetched["data"], encoded);
    assert_eq!(fetched["media_type"], "image/png");
    assert_eq!(fetched["size"], json!(png.len()));

    // A payload over the old 2 MiB request line cap still travels: the socket
    // carries up to 10 MiB attachments (base64 plus the JSON envelope).
    let big = vec![9u8; 2 * 1024 * 1024 + 4096];
    let big_encoded = BASE64.encode(&big);
    let big_created = ok(
        &socket,
        "attachment_put",
        json!({
            "name": "big.bin",
            "media_type": "application/octet-stream",
            "data": big_encoded,
        }),
    );
    let big_id = big_created["id"].as_str().unwrap().to_owned();
    let big_fetched = ok(&socket, "attachment_get", json!({ "id": big_id }));
    assert_eq!(big_fetched["data"], big_encoded);

    // A Content without `attachment.hash` cannot be fetched as an attachment.
    let error = rpc(&socket, "attachment_get", json!({ "id": "p-home" }));
    assert_eq!(error["error"]["code"], 400);
    // A missing Content is 404.
    let error = rpc(&socket, "attachment_get", json!({ "id": "missing" }));
    assert_eq!(error["error"]["code"], 404);

    // Deleting a Content leaves its original until an explicit GC. GC removes
    // only the unreferenced original and keeps the live attachment readable.
    let deleted = ok(&socket, "delete", json!({ "id": big_id }));
    assert_eq!(deleted["deleted"], true);
    let hash_hex = |bytes: &[u8]| {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let big_hash = hash_hex(&big);
    let pixel_hash = hash_hex(&png);
    let gc = ok(&socket, "attachment_gc", json!({}));
    assert!(
        gc["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hash| hash == &json!(big_hash)),
        "unreferenced original is collected: {gc}"
    );
    assert!(
        gc["referenced"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hash| hash == &json!(pixel_hash)),
        "the live original stays referenced: {gc}"
    );
    assert_eq!(
        ok(&socket, "attachment_get", json!({ "id": id }))["data"],
        encoded
    );
    assert_eq!(
        rpc(&socket, "attachment_get", json!({ "id": big_id }))["error"]["code"],
        404
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

fn wait_for_socket(server: &Server) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if UnixStream::connect(&server.socket).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "wiki-server did not start listening on {}",
        server.socket.display()
    );
}

#[test]
fn default_socket_is_inside_the_xdg_runtime_directory() {
    let root = temp_root();
    let runtime = root.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = runtime.join("harmion").join("wiki.sock");
    let data = root.join("wiki.json");
    let child = Command::new(env!("CARGO_BIN_EXE_wiki-server"))
        .arg("serve")
        .arg("--data")
        .arg(&data)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("WIKI_SOCKET")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wiki-server");
    let server = Server {
        child,
        socket: socket.clone(),
    };
    wait_for_socket(&server);

    let dir_mode = std::fs::metadata(runtime.join("harmion"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "socket directory must be owner-only");
    let socket_mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(socket_mode, 0o600, "socket must be owner-only");
    let status = server.stop();
    assert!(status.success(), "wiki-server exited with {status:?}");
    assert!(
        !socket.exists(),
        "socket {} was left behind",
        socket.display()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn wiki_socket_environment_overrides_the_xdg_default() {
    let root = temp_root();
    let runtime = root.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = root.join("override.sock");
    let data = root.join("wiki.json");
    let child = Command::new(env!("CARGO_BIN_EXE_wiki-server"))
        .arg("serve")
        .arg("--data")
        .arg(&data)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("WIKI_SOCKET", &socket)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wiki-server");
    let server = Server {
        child,
        socket: socket.clone(),
    };
    wait_for_socket(&server);
    assert!(
        !runtime.join("harmion").join("wiki.sock").exists(),
        "WIKI_SOCKET must win over the XDG default"
    );
    let status = server.stop();
    assert!(status.success(), "wiki-server exited with {status:?}");
    let _ = std::fs::remove_dir_all(root);
}
