use harmion_domain::{ClusterId, NodeId};
use harmion_node::access::Actor;
use harmion_node::{
    Error,
    access::Credential,
    application::{self as app, Host},
    owner,
    storage::{Identity, Store},
};
use harmion_protocol::{hex, owner::ChallengeRequest};
use harmion_store_sqlite::SqliteStore;
use std::{
    path::PathBuf,
    process::Command,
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
    keys: PathBuf,
    store: SqliteStore,
    host: TestHost,
    #[allow(dead_code)]
    admin: Credential,
}
impl Test {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("harmion-owner-test-{}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let keys = path.join("keys");
        std::fs::create_dir(&keys).unwrap();
        let key = keys.join("owner_key");
        assert!(
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "owner", "-f"])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        let mut store = SqliteStore::open(path.join("node.db"), identity()).unwrap();
        let mut host = TestHost {
            next: n * 100_000,
            now: 100,
        };
        let (_, admin) = app::seed_test_app(&mut store, &mut host, 10_000).unwrap();
        Self {
            path,
            keys,
            store,
            host,
            admin,
        }
    }

    fn public_key(&self) -> String {
        std::fs::read_to_string(self.keys.join("owner_key.pub")).unwrap()
    }

    fn sign(&self, statement: &[u8]) -> Vec<u8> {
        let message = self.keys.join("statement");
        let mut signature = message.as_os_str().to_owned();
        signature.push(".sig");
        let signature = PathBuf::from(signature);
        let _ = std::fs::remove_file(&signature);
        std::fs::write(&message, statement).unwrap();
        assert!(
            Command::new("ssh-keygen")
                .args(["-Y", "sign", "-f"])
                .arg(self.keys.join("owner_key.pub"))
                .args(["-n", "harmion-owner"])
                .arg(&message)
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        std::fs::read(signature).unwrap()
    }

    fn enroll(&mut self) {
        let public = self.public_key();
        let id = self.host.random_bytes().unwrap();
        let recovery = [7; 32];
        self.store
            .transaction(|tx| owner::enroll_initial(tx, &public, "primary", &recovery, id, 100))
            .unwrap();
    }

    fn challenge(&mut self, operation: &str, body: &[u8]) -> harmion_protocol::owner::Challenge {
        let request = ChallengeRequest {
            operation: operation.to_owned(),
            target: None,
            args_sha256: hex(&harmion_protocol::owner::args_hash(body)),
            session: None,
        };
        let id = self.host.random_bytes().unwrap();
        self.store
            .transaction(move |tx| owner::challenge(tx, Actor::Owner, request, id, 200))
            .unwrap()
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
        node: NodeId([2; 32]),
        epoch: harmion_protocol::LogEpoch([3; 32]),
    }
}

fn statement(challenge: &harmion_protocol::owner::Challenge) -> Vec<u8> {
    harmion_protocol::unhex_bytes(&challenge.statement, 16 * 1024).unwrap()
}

#[test]
fn ssh_owner_assertion_is_single_use_and_bound_to_the_body() {
    let mut test = Test::new();
    test.enroll();

    let body = br#"{"app_id":"00","revoked":false}"#;
    let challenge = test.challenge("change-grants", body);
    let signature = test.sign(&statement(&challenge));
    let replay = signature.clone();
    let id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let _credential = test.admin.clone();
    test.store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "change-grants",
                body,
                Some(id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap();

    // The same challenge cannot authorize a second operation.
    let _credential = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "change-grants",
                body,
                Some(id),
                Some(&replay),
                "test",
                200,
            )
        })
        .unwrap_err();
    assert!(matches!(error, Error::OwnerChallengeUsed));

    // A signature for one body cannot be moved to another body.
    let other = br#"{"app_id":"01","revoked":true}"#;
    let challenge = test.challenge("change-grants", other);
    let signature = test.sign(&statement(&challenge));
    let id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let _credential = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "change-grants",
                body,
                Some(id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap_err();
    assert!(matches!(error, Error::OwnerAssertionInvalid));
}

#[test]
fn status_reports_enforcement_and_the_audit_chain() {
    let mut test = Test::new();
    test.enroll();
    let body = b"{}";
    let challenge = test.challenge("export", body);
    let signature = test.sign(&statement(&challenge));
    let id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let _credential = test.admin.clone();
    test.store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "export",
                body,
                Some(id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap();
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(status.enforce);
    assert!(status.recovery_configured);
    assert!(status.audit_valid);
    assert_eq!(status.credentials.len(), 1);
    assert!(!status.credentials[0].revoked);
    assert!(status.audit.iter().any(|entry| entry.operation == "export"));
    assert!(
        status
            .audit
            .iter()
            .any(|entry| entry.operation == "owner-enroll")
    );
}

#[test]
fn recovery_replaces_all_credentials_and_rotates_the_code() {
    let mut test = Test::new();
    test.enroll();
    let public = test.public_key();
    let new_id = test.host.random_bytes().unwrap();
    let new_code = [8; 32];
    test.store
        .transaction(|tx| owner::recover(tx, &[7; 32], &public, "backup", &new_code, new_id, 300))
        .unwrap();
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert_eq!(status.credentials.len(), 2);
    assert!(
        status
            .credentials
            .iter()
            .filter(|credential| !credential.revoked)
            .count()
            == 1
    );
    assert!(status.recovery_configured);

    // The old recovery code is no longer valid.
    let another = test.host.random_bytes().unwrap();
    let error = test
        .store
        .transaction(|tx| owner::recover(tx, &[7; 32], &public, "again", &[9; 32], another, 400))
        .unwrap_err();
    assert!(matches!(error, Error::OwnerRecoveryInvalid));
}

#[test]
fn recovery_rotation_invalidates_the_old_code() {
    let mut test = Test::new();
    test.enroll();
    let public = test.public_key();
    test.store
        .transaction(|tx| owner::rotate_recovery(tx, &[11; 32], "test", 250))
        .unwrap();

    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(status.recovery_configured);
    assert!(
        status
            .audit
            .iter()
            .any(|entry| entry.operation == "owner-rotate-recovery")
    );

    let id = test.host.random_bytes().unwrap();
    let error = test
        .store
        .transaction(|tx| owner::recover(tx, &[7; 32], &public, "old", &[9; 32], id, 300))
        .unwrap_err();
    assert!(matches!(error, Error::OwnerRecoveryInvalid));

    let id = test.host.random_bytes().unwrap();
    test.store
        .transaction(|tx| owner::recover(tx, &[11; 32], &public, "new", &[12; 32], id, 310))
        .unwrap();
}

#[test]
fn recovery_rotation_requires_enforced_owner_credentials() {
    let mut test = Test::new();
    test.enroll();
    test.store
        .transaction(|tx| owner::set_enforce(tx, false, "test", 200))
        .unwrap();
    let error = test
        .store
        .transaction(|tx| owner::rotate_recovery(tx, &[11; 32], "test", 250))
        .unwrap_err();
    assert!(matches!(error, Error::OwnerAssertionRequired));
}

#[test]
fn disabled_enforcement_still_requires_an_administrator() {
    let mut test = Test::new();
    test.enroll();
    test.store
        .transaction(|tx| owner::set_enforce(tx, false, "test", 200))
        .unwrap();

    let body = b"{}";
    test.store
        .transaction(|tx| {
            owner::authorize(tx, Actor::Owner, "export", body, None, None, "test", 200)
        })
        .unwrap();

    // Disabling enforcement does not let an app credential use R2 operations;
    // the separate management channel is the only owner principal.
    let app = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| owner::authorize(tx, &app, "export", body, None, None, "test", 200))
        .unwrap_err();
    assert!(matches!(error, Error::Forbidden));
}

fn owner_credential(id: u8, revoked: bool) -> owner::OwnerCredential {
    owner::OwnerCredential {
        id: [id; 32],
        mechanism: owner::MECHANISM_SSH,
        public_key: format!("ssh-ed25519 synthetic-{id}"),
        fingerprint: format!("SHA256:synthetic-{id}"),
        label: format!("credential-{id}"),
        created_at: 100,
        last_used_at: None,
        revoked,
    }
}

fn seed_owner_credentials(
    test: &mut Test,
    credentials: &[owner::OwnerCredential],
    recovery_hash: Option<[u8; 32]>,
) {
    let credentials = credentials.to_vec();
    test.store
        .transaction(move |tx| {
            for credential in &credentials {
                tx.insert_owner_credential(credential)?;
            }
            tx.put_owner_policy(&owner::OwnerPolicy {
                enforce: true,
                recovery_hash,
                updated_at: 100,
            })
        })
        .unwrap();
}

#[test]
fn revoke_marks_only_the_requested_credential_and_unknown_ids_are_not_found() {
    let mut test = Test::new();
    let first = owner_credential(1, false);
    let second = owner_credential(2, false);
    seed_owner_credentials(&mut test, &[first, second], Some([7; 32]));

    assert!(matches!(
        test.store
            .transaction(|tx| owner::revoke(tx, [99; 32], "owner", 200)),
        Err(Error::NotFound)
    ));
    test.store
        .transaction(|tx| owner::revoke(tx, [1; 32], "owner", 200))
        .unwrap();
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    let by_id = |id: u8| {
        status
            .credentials
            .iter()
            .find(|credential| credential.id == hex(&[id; 32]))
            .unwrap()
    };
    assert!(by_id(1).revoked);
    assert!(!by_id(2).revoked);
    assert!(
        status
            .audit
            .iter()
            .any(|entry| entry.operation == "owner-revoke" && entry.result == "revoked")
    );
}

#[test]
fn revoking_the_last_credential_without_recovery_is_forbidden() {
    let mut test = Test::new();
    seed_owner_credentials(&mut test, &[owner_credential(1, false)], None);
    assert!(matches!(
        test.store
            .transaction(|tx| owner::revoke(tx, [1; 32], "owner", 200)),
        Err(Error::Forbidden)
    ));
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(!status.credentials[0].revoked);
}

#[test]
fn revoking_the_last_credential_is_allowed_when_recovery_is_configured() {
    let mut test = Test::new();
    seed_owner_credentials(&mut test, &[owner_credential(1, false)], Some([7; 32]));
    test.store
        .transaction(|tx| owner::revoke(tx, [1; 32], "owner", 200))
        .unwrap();
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(status.credentials[0].revoked);
}

#[test]
fn audit_valid_checks_the_whole_chain_including_genesis_and_sequence() {
    let mut test = Test::new();
    test.enroll();
    for index in 0..40u8 {
        let enforce = index.is_multiple_of(2);
        test.store
            .transaction(|tx| owner::set_enforce(tx, enforce, "test", 200 + i64::from(index)))
            .unwrap();
    }
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(status.audit_valid);
    assert_eq!(status.audit.len(), 32);

    // Corrupt an entry older than the recent 32-entry window. The returned
    // window still looks internally consistent, but the full chain is broken.
    let db = rusqlite::Connection::open(test.path.join("node.db")).unwrap();
    db.execute("UPDATE owner_audit SET result='tampered' WHERE seq=1", [])
        .unwrap();
    drop(db);
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(!status.audit_valid);

    // Restore the entry and remove one in the middle to create a sequence gap.
    let db = rusqlite::Connection::open(test.path.join("node.db")).unwrap();
    db.execute("UPDATE owner_audit SET result='enrolled' WHERE seq=1", [])
        .unwrap();
    db.execute("DELETE FROM owner_audit WHERE seq=2", [])
        .unwrap();
    drop(db);
    let status = test.store.transaction(|tx| owner::status(tx)).unwrap();
    assert!(!status.audit_valid);
}

#[test]
fn issuing_challenges_at_capacity_evicts_the_oldest_instead_of_locking_out() {
    let mut test = Test::new();
    test.enroll();
    let first = test.challenge("export", b"{}");
    let first_id = harmion_protocol::unhex(&first.challenge).unwrap();
    for _ in 1..=owner::MAX_PENDING_CHALLENGES {
        test.challenge("export", b"{}");
    }
    // The 17th issuance must succeed by evicting the oldest unused challenge.
    let latest = test.challenge("export", b"{}");
    let latest_id = harmion_protocol::unhex(&latest.challenge).unwrap();
    let (first_present, latest_present) = test
        .store
        .transaction(|tx| {
            Ok((
                tx.owner_challenge(first_id)?.is_some(),
                tx.owner_challenge(latest_id)?.is_some(),
            ))
        })
        .unwrap();
    assert!(!first_present);
    assert!(latest_present);
}

#[test]
fn signed_challenge_rejects_target_or_session_contradicting_the_body() {
    let mut test = Test::new();
    test.enroll();

    let body = [2u8; 32];
    let request = ChallengeRequest {
        operation: "retire".into(),
        target: Some(hex(&[1u8; 32])),
        args_sha256: hex(&harmion_protocol::owner::args_hash(&body)),
        session: None,
    };
    let id = test.host.random_bytes().unwrap();
    let challenge = test
        .store
        .transaction(move |tx| owner::challenge(tx, Actor::Owner, request, id, 200))
        .unwrap();
    let challenge_id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let signature = test.sign(&statement(&challenge));
    let _credential = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "retire",
                &body,
                Some(challenge_id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap_err();
    assert!(matches!(error, Error::OwnerAssertionInvalid));

    let body = br#"{"enforce":true}"#;
    let request = ChallengeRequest {
        operation: "owner-enforce".into(),
        target: None,
        args_sha256: hex(&harmion_protocol::owner::args_hash(body)),
        session: Some(hex(&[5u8; 32])),
    };
    let id = test.host.random_bytes().unwrap();
    let challenge = test
        .store
        .transaction(move |tx| owner::challenge(tx, Actor::Owner, request, id, 200))
        .unwrap();
    let challenge_id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let signature = test.sign(&statement(&challenge));
    let _credential = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "owner-enforce",
                body,
                Some(challenge_id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap_err();
    assert!(matches!(error, Error::OwnerAssertionInvalid));
}

#[test]
fn interpreter_revoke_target_must_match_the_body_provider_id() {
    let mut test = Test::new();
    test.enroll();

    let provider_id = [9u8; 32];
    let body = format!(r#"{{"provider_id":"{}"}}"#, hex(&provider_id)).into_bytes();

    let request = ChallengeRequest {
        operation: "interpreter-revoke".into(),
        target: Some(hex(&provider_id)),
        args_sha256: hex(&harmion_protocol::owner::args_hash(&body)),
        session: None,
    };
    let id = test.host.random_bytes().unwrap();
    let challenge = test
        .store
        .transaction(move |tx| owner::challenge(tx, Actor::Owner, request, id, 200))
        .unwrap();
    let challenge_id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let signature = test.sign(&statement(&challenge));
    let _credential = test.admin.clone();
    test.store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "interpreter-revoke",
                &body,
                Some(challenge_id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap();

    let body = format!(r#"{{"provider_id":"{}"}}"#, hex(&provider_id)).into_bytes();
    let request = ChallengeRequest {
        operation: "interpreter-revoke".into(),
        target: Some(hex(&[1u8; 32])),
        args_sha256: hex(&harmion_protocol::owner::args_hash(&body)),
        session: None,
    };
    let id = test.host.random_bytes().unwrap();
    let challenge = test
        .store
        .transaction(move |tx| owner::challenge(tx, Actor::Owner, request, id, 200))
        .unwrap();
    let challenge_id = harmion_protocol::unhex(&challenge.challenge).unwrap();
    let signature = test.sign(&statement(&challenge));
    let _credential = test.admin.clone();
    let error = test
        .store
        .transaction(move |tx| {
            owner::authorize(
                tx,
                Actor::Owner,
                "interpreter-revoke",
                &body,
                Some(challenge_id),
                Some(&signature),
                "test",
                200,
            )
        })
        .unwrap_err();
    assert!(matches!(error, Error::OwnerAssertionInvalid));
}
