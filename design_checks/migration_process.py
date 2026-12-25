#!/usr/bin/env python3
"""Exercise upgrading a legacy-layout node with the new management plane.

Builds a node with real owner enrollment, Content and an approved OAuth
connection, rewrites its on-disk layout to the retired pre-management-plane
shape (node.json app_listen/oauth_listen, connection.json v1 endpoint, the
oauth_pending table, a bootstrap admin.secret and its App API row), then
starts the daemon and verifies data, owner policy, the ordinary connected app
and its token survive while the legacy admin credential is removed/revoked and
access moves to Unix sockets.

Run from the repository root after `cargo build -p harmiond -p harmion`:
    python3 design_checks/migration_process.py
"""
import hashlib
import json
import os
from pathlib import Path
import pty
import selectors
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
DAEMON = ROOT / "target/debug/harmiond"
CLI = ROOT / "target/debug/harmion"

STABLE_TABLES = [
    "apps",
    "app_kinds",
    "app_provide_names",
    "attachment_originals",
    "connection_requests",
    "content_records",
    "content_changes",
    "grant_generations",
    "interpreters",
    "membership_log",
    "membership_root",
    "oauth_clients",
    "oauth_families",
    "oauth_refresh",
    "oauth_access",
    "oauth_codes",
    "oauth_pending",
    "owner_audit",
    "owner_credentials",
    "owner_policy",
    "peers",
    "identity",
    "identity_pins",
]


def run(args, *, env, ok=True, timeout=45):
    result = subprocess.run(
        [str(arg) for arg in args], capture_output=True, text=True, timeout=timeout, env=env
    )
    if ok:
        assert result.returncode == 0, (args, result.stdout, result.stderr)
        return json.loads(result.stdout) if result.stdout.strip() else None
    assert result.returncode != 0, (args, result.stdout)
    return result


def pty_confirm(args, *, env):
    master, slave = pty.openpty()
    process = subprocess.Popen(
        [str(arg) for arg in args],
        stdin=slave,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=env,
    )
    os.close(slave)
    try:
        time.sleep(0.15)
        os.write(master, b"y\n")
        output, _ = process.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        process.kill()
        output, _ = process.communicate()
        raise
    finally:
        os.close(master)
    return process.returncode, output.decode(errors="replace")


class Daemon:
    def __init__(self, node, root, env):
        self.node = node
        self.log_path = root / "daemon.log"
        self.env = env
        self.process = None
        self.ready = None

    def start(self):
        assert self.process is None
        log = self.log_path.open("w")
        self.process = subprocess.Popen(
            [
                str(DAEMON),
                "run",
                str(self.node),
                "--peer-transport",
                "https",
                "--discovery",
                "none",
                "--sync-seconds",
                "0",
            ],
            stdout=log,
            stderr=subprocess.STDOUT,
            env=self.env,
        )
        log.close()
        for _ in range(120):
            text = self.log_path.read_text(errors="replace")
            if '"ready":true' in text:
                self.ready = json.loads(text.strip().splitlines()[-1])
                return self.ready
            if self.process.poll() is not None:
                raise AssertionError("daemon exited: " + text)
            time.sleep(0.1)
        raise AssertionError("daemon ready timeout: " + self.log_path.read_text(errors="replace"))

    def stop(self):
        if self.process is None:
            return
        process, self.process = self.process, None
        process.terminate()
        try:
            code = process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            process.kill()
            code = process.wait()
        assert code == 0, (code, self.log_path.read_text(errors="replace")[-1000:])


def unix_post(sock, operation, body=b"", token=None):
    request = (
        f"POST /app/v1/{operation} HTTP/1.1\r\n"
        "Host: localhost\r\n"
        "Connection: close\r\n"
        f"Content-Length: {len(body)}\r\n"
        "Content-Type: application/octet-stream\r\n"
    )
    if token:
        request += f"Authorization: Bearer {token}\r\n"
    payload = request.encode() + b"\r\n" + body
    stream = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    stream.settimeout(15)
    try:
        stream.connect(str(sock))
        stream.sendall(payload)
        response = bytearray()
        while True:
            chunk = stream.recv(65536)
            if not chunk:
                break
            response.extend(chunk)
    finally:
        stream.close()
    head, _, raw = bytes(response).partition(b"\r\n\r\n")
    status = int(head.split(b" ", 2)[1])
    return status, json.loads(raw) if raw else None


def counts(node):
    db = sqlite3.connect(f"file:{node / 'node.db'}?mode=ro", uri=True)
    try:
        return {
            table: db.execute(f'SELECT COUNT(*) FROM "{table}"').fetchone()[0]
            for table in STABLE_TABLES
        }
    finally:
        db.close()


def main():
    assert DAEMON.is_file() and CLI.is_file(), "build with `cargo build -p harmiond -p harmion` first"
    with tempfile.TemporaryDirectory(prefix="harmion-migration-check-") as temp:
        root = Path(temp)
        node = root / "node"
        run_dir = root / "run"
        keys = root / "keys"
        private = root / "private"
        for directory in (root, keys, private):
            directory.mkdir(mode=0o700, exist_ok=True)
            os.chmod(directory, 0o700)
        run_dir.mkdir(mode=0o700)
        env = os.environ.copy()
        env["HARMION_RUNTIME_DIR"] = str(run_dir)

        primary = keys / "primary"
        subprocess.run(
            ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "primary", "-f", str(primary)],
            check=True,
        )
        os.chmod(primary, 0o600)
        wrong = keys / "wrong"
        subprocess.run(
            ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "wrong", "-f", str(wrong)],
            check=True,
        )
        os.chmod(wrong, 0o600)

        identity = run([DAEMON, "init", node], env=env)
        run([DAEMON, "owner-enroll", "--ssh-key", primary.with_suffix(".pub"), "--label", "primary", node], env=env)
        daemon = Daemon(node, root, env)
        try:
            daemon.start()
            body_file = root / "body.txt"
            body_file.write_text("migration fixture body\n")
            request_file = private / "create.req"
            created = run(
                [CLI, "--node", node, "content", "create", body_file, request_file, "note"], env=env
            )
            content_id = created["content_id"]
            assert len(content_id) == 64

            # Disable enforcement only for setup, create an approved OAuth app,
            # then restore enforcement so migration preserves enforce=true.
            rc, out = pty_confirm(
                [CLI, "--node", node, "--owner-key", primary, "owner", "enforce", "false"], env=env
            )
            assert rc == 0, out
            sock = json.loads((node / "connection.json").read_text())["socket"]
            offer = {
                "version": 2,
                "name": "Migration fixture app",
                "grants": {"read": {"type": "all"}, "write": {"type": "all"}},
                "providers": [],
                "provider_replace": False,
            }
            status, started = unix_post(sock, "connect-start", json.dumps(offer).encode())
            assert status == 200, started
            connection_id = started["connection_id"]
            request_secret = started["request_secret"]
            run([CLI, "--node", node, "connect", "approve", connection_id], env=env)
            status_req = json.dumps(
                {"connection_id": connection_id, "request_secret": request_secret}
            ).encode()
            status, completion = unix_post(sock, "connect-complete", status_req)
            assert status == 200, completion
            status, tokens = unix_post(
                sock,
                "oauth-token",
                json.dumps(
                    {
                        "grant_type": "authorization_code",
                        "client_id": completion["client_id"],
                        "code": completion["code"],
                    }
                ).encode(),
            )
            assert status == 200 and tokens["token_type"] == "Bearer", tokens
            ordinary_access_token = tokens["access_token"]
            rc, out = pty_confirm(
                [CLI, "--node", node, "--owner-key", primary, "owner", "enforce", "true"], env=env
            )
            assert rc == 0, out
            daemon.stop()

            # Rewrite the node into the legacy pre-management-plane layout.
            config_path = node / "node.json"
            config = json.loads(config_path.read_text())
            config["app_listen"] = "127.0.0.1:33397"
            config["oauth_listen"] = "127.0.0.1:8788"
            config_path.write_text(json.dumps(config))
            cert_hex = (node / "certificate.der").read_bytes().hex()
            legacy_connection = {
                "version": 1,
                "cluster_id": config["cluster_id"],
                "node_id": config["node_id"],
                "endpoint": "127.0.0.1:33397",
                "certificate": cert_hex,
                "oauth_origin": "https://127.0.0.1:8788",
            }
            (node / "connection.json").write_text(json.dumps(legacy_connection))
            (node / "oauth-identity.json").write_text(json.dumps({"legacy": True}))
            db = sqlite3.connect(node / "node.db")
            try:
                db.execute(
                    """CREATE TABLE oauth_pending (
                        request BLOB PRIMARY KEY NOT NULL CHECK(length(request)=32),
                        app BLOB NOT NULL REFERENCES oauth_clients(app),
                        redirect TEXT NOT NULL,
                        challenge BLOB NOT NULL CHECK(length(challenge)=32),
                        state TEXT NOT NULL, grants TEXT NOT NULL, expires_at INTEGER NOT NULL)"""
                )
                db.execute("CREATE INDEX oauth_pending_expiry ON oauth_pending(expires_at)")
                # Legacy bootstrap admin credential and its App API row.
                admin_secret = bytes(range(32))
                (node / "admin.secret").write_bytes(admin_secret)
                os.chmod(node / "admin.secret", 0o600)
                legacy_admin_id = bytes([0xAD] * 32)
                legacy_admin_verifier = hashlib.sha256(
                    b"harmion:app-credential:v1\0" + admin_secret
                ).digest()
                db.execute(
                    """INSERT INTO apps(
                        app_id, verifier, expires_at, revoked, read_all, write_all,
                        call, provide, manage_apps, manage_nodes)
                        VALUES(?, ?, ?, 0, 1, 1, 1, 1, 1, 1)""",
                    (legacy_admin_id, legacy_admin_verifier, 2**63 - 1),
                )
                db.commit()
            finally:
                db.close()
            before = counts(node)
            assert before["apps"] >= 2 and before["content_records"] >= 1, before
            assert before["oauth_families"] == 1 and before["oauth_refresh"] == 1, before
            assert before["oauth_access"] >= 1 and before["owner_credentials"] == 1, before
            assert before["owner_policy"] == 1

            ready = daemon.start()
            connection = json.loads((node / "connection.json").read_text())
            assert connection["version"] == 2 and connection["socket"] == ready["app_socket"], connection
            assert connection.get("endpoint") is None and connection.get("certificate") is None
            migrated_config = json.loads(config_path.read_text())
            assert "app_listen" not in migrated_config and "oauth_listen" not in migrated_config
            after = counts(node)
            # The legacy admin row is revoked in place; only its authorization
            # generation advance is an expected new row.
            assert after["apps"] == before["apps"], (before, after)
            assert after["grant_generations"] == before["grant_generations"] + 1, (before, after)
            for table in STABLE_TABLES:
                if table != "grant_generations":
                    assert after[table] == before[table], (table, before[table], after[table])
            assert not (node / "admin.secret").exists()
            db = sqlite3.connect(f"file:{node / 'node.db'}?mode=ro", uri=True)
            try:
                legacy = db.execute(
                    """SELECT revoked, read_all, write_all, call, provide,
                        manage_apps, manage_nodes FROM apps WHERE app_id=?""",
                    (legacy_admin_id,),
                ).fetchone()
                ordinary = db.execute(
                    """SELECT a.app_id, a.revoked FROM apps a
                        JOIN oauth_clients c ON c.app = a.app_id"""
                ).fetchall()
            finally:
                db.close()
            assert legacy == (1, None, None, 0, 0, 0, 0), legacy
            assert len(ordinary) == 1 and ordinary[0][1] == 0, ordinary

            status = run([CLI, "--node", node, "owner", "status"], env=env)
            assert status["enforce"] is True and status["audit_valid"] is True, status
            assert len(status["credentials"]) == 1, status
            got = run([CLI, "--node", node, "content", "get", content_id], env=env)
            assert got["content"]["body"] == "migration fixture body\n", got
            # The retired admin credential no longer authenticates; the ordinary
            # connected app's OAuth token still reads the preserved Content.
            status, body = unix_post(sock, "get", bytes.fromhex(content_id), admin_secret.hex())
            assert status == 401 and body["error"] == "unauthenticated", (status, body)
            status, body = unix_post(
                sock, "get", bytes.fromhex(content_id), ordinary_access_token
            )
            assert status == 200 and body["content"]["body"] == "migration fixture body\n", (status, body)
            rc, out = pty_confirm(
                [CLI, "--node", node, "--owner-key", wrong, "owner", "enforce", "false"], env=env
            )
            assert rc != 0 and ("OwnerAssertionInvalid" in out or "owner_assertion_invalid" in out), out
            assert run([CLI, "--node", node, "owner", "status"], env=env)["enforce"] is True
            daemon.stop()

            # Restarting the migrated node is idempotent.
            daemon.start()
            assert counts(node) == after
            assert not (node / "admin.secret").exists()
            assert run([CLI, "--node", node, "owner", "status"], env=env)["enforce"] is True
            assert (node / "oauth-identity.json").exists()
        finally:
            daemon.stop()
    print("PASS: legacy-layout node migrated to management plane; legacy admin credential removed, ordinary app and data preserved", flush=True)


if __name__ == "__main__":
    main()
