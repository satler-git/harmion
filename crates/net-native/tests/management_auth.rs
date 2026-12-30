//! Management-plane auth over the real UDS server: initial enrollment, R2
//! owner assertions, credential enrollment and single-use challenges.
use harmion_client::{OwnerSigner, SshSigner};
use harmion_domain::*;
use harmion_net_native::{SharedStore, tls::TlsIdentity};
use harmion_node::{
    owner,
    storage::{Identity, Store},
};
use harmion_protocol::*;
use harmion_store_sqlite::SqliteStore;
use serde_json::json;
use std::{process::Command, sync::Arc};

mod support;
use support::OwnerApi;

fn key(directory: &std::path::Path, name: &str) -> String {
    let path = directory.join(name);
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::read_to_string(directory.join(format!("{name}.pub"))).unwrap()
}

fn identity() -> Identity {
    Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    }
}

fn registration() -> PeerRegistration {
    PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: hex(&[1; 32]),
        node_id: hex(&[2; 32]),
        binding: PeerBinding::Https {
            certificate: hex(&[4; 32]),
            endpoint: "127.0.0.1:0".into(),
        },
    }
}

async fn start(db: SqliteStore) -> (OwnerApi, SharedStore<SqliteStore>, Arc<TlsIdentity>) {
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let api = OwnerApi::start(store.clone(), tls.clone(), registration(), None).await;
    (api, store, tls)
}

#[tokio::test]
async fn initial_enrollment_is_available_only_while_no_credential_exists() {
    let keys = std::env::temp_dir().join(format!("harmion-mgmt-init-{}", std::process::id()));
    std::fs::create_dir_all(&keys).unwrap();
    let primary = key(&keys, "primary");
    let db = SqliteStore::open(":memory:", identity()).unwrap();
    let (api, _store, _tls) = start(db).await;
    let body = serde_json::to_vec(&json!({"public_key": primary, "label": "primary"})).unwrap();
    let enrolled = api.call("owner-enroll", &body).await.unwrap();
    assert_eq!(enrolled["enrolled"], true);
    assert_eq!(enrolled["recovery_code"].as_str().unwrap().len(), 64);
    // A second enrollment needs the existing owner's assertion.
    assert!(matches!(
        api.call("owner-enroll", &body).await,
        Err(error) if error.is_status(403)
    ));
    let _ = std::fs::remove_dir_all(&keys);
}

#[tokio::test]
async fn r2_requires_owner_signature_and_consumes_the_challenge_once() {
    let keys = std::env::temp_dir().join(format!("harmion-mgmt-r2-{}", std::process::id()));
    std::fs::create_dir_all(&keys).unwrap();
    let primary = key(&keys, "primary");
    let backup = key(&keys, "backup");
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    db.transaction(|tx| owner::enroll_initial(tx, &primary, "primary", &[7; 32], [9; 32], 100))
        .unwrap();
    let (api, _store, _tls) = start(db).await;
    let owner_signer = SshSigner::new(keys.join("primary.pub"));

    let body = serde_json::to_vec(&json!({"public_key": backup, "label": "backup"})).unwrap();
    assert!(matches!(
        api.call("owner-enroll", &body).await,
        Err(error) if error.is_status(403)
    ));
    let enrolled = api
        .call_owner("owner-enroll", &body, None, None, &owner_signer)
        .await
        .unwrap();
    assert_eq!(enrolled["label"], "backup");
    let status = api.management().owner_status().await.unwrap();
    assert_eq!(status["enforce"], true);
    assert_eq!(status["credentials"].as_array().unwrap().len(), 2);

    assert!(matches!(
        api.call("owner-enroll", &body).await,
        Err(error) if error.is_status(403)
    ));
    let _outsider_key = key(&keys, "outsider");
    let outsider = SshSigner::new(keys.join("outsider.pub"));
    assert!(matches!(
        api.call_owner("owner-enroll", &body, None, None, &outsider)
            .await,
        Err(error) if error.is_status(403)
    ));

    // A valid R2 challenge cannot be replayed; the first call consumes it.
    let challenge = api
        .management()
        .owner_challenge("owner-rotate-recovery", None, &[], None)
        .await
        .unwrap();
    let statement = unhex_bytes(&challenge.statement, MAX_RECORD_BYTES).unwrap();
    let signature = owner_signer.sign(&statement).unwrap();
    let id: [u8; 32] = unhex(&challenge.challenge).unwrap();
    let first = api
        .management()
        .call_with_owner("owner-rotate-recovery", &[], id, &signature)
        .await
        .unwrap();
    assert_eq!(first["recovery_code"].as_str().unwrap().len(), 64);
    assert!(matches!(
        api.management()
            .call_with_owner("owner-rotate-recovery", &[], id, &signature)
            .await,
        Err(error) if error.is_status(409)
    ));

    // Capabilities include merge-plan and export stream framing reaches done.
    let capabilities = api.call("capabilities", &[]).await.unwrap();
    assert!(
        capabilities["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|method| method == "merge-plan")
    );
    let export_challenge = api
        .management()
        .owner_challenge("export", None, &[], None)
        .await
        .unwrap();
    let export_statement = unhex_bytes(&export_challenge.statement, MAX_RECORD_BYTES).unwrap();
    let export_signature = owner_signer.sign(&export_statement).unwrap();
    let export_id: [u8; 32] = unhex(&export_challenge.challenge).unwrap();
    let mut types = Vec::new();
    api.management()
        .export_signed(export_id, export_signature, |record| {
            types.push(record["type"].as_str().unwrap_or("").to_owned());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(types.first().map(String::as_str), Some("header"));

    let _ = std::fs::remove_dir_all(&keys);
}

#[tokio::test]
async fn failed_owner_enrollment_leaves_challenge_consumed_and_audit() {
    let keys =
        std::env::temp_dir().join(format!("harmion-mgmt-enroll-fail-{}", std::process::id()));
    std::fs::create_dir_all(&keys).unwrap();
    let primary = key(&keys, "primary");
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    db.transaction(|tx| owner::enroll_initial(tx, &primary, "primary", &[7; 32], [9; 32], 100))
        .unwrap();
    let (api, _store, _tls) = start(db).await;
    let signer = SshSigner::new(keys.join("primary.pub"));

    // Enrolling the already-registered public key reaches owner::enroll and
    // fails there, after preauthorization has committed separately.
    let body = serde_json::to_vec(&json!({"public_key": primary, "label": "duplicate"})).unwrap();
    let challenge = api
        .management()
        .owner_challenge("owner-enroll", None, &body, None)
        .await
        .unwrap();
    let statement = unhex_bytes(&challenge.statement, MAX_RECORD_BYTES).unwrap();
    let signature = signer.sign(&statement).unwrap();
    let id: [u8; 32] = unhex(&challenge.challenge).unwrap();
    let first = api
        .management()
        .call_with_owner("owner-enroll", &body, id, &signature)
        .await;
    assert!(first.is_err(), "duplicate enrollment must fail: {first:?}");
    // The authorization transaction already committed: the same challenge
    // cannot authorize a retry even though the operation body rolled back.
    assert!(matches!(
        api.management()
            .call_with_owner("owner-enroll", &body, id, &signature)
            .await,
        Err(error) if error.is_status(409)
    ));
    let status = api.management().owner_status().await.unwrap();
    assert_eq!(status["credentials"].as_array().unwrap().len(), 1);
    let audit = status["audit"].as_array().unwrap();
    assert!(
        audit.iter().any(|entry| {
            entry["operation"] == "owner-enroll" && entry["result"] == "authorized"
        })
    );
    assert!(
        audit
            .iter()
            .any(|entry| { entry["operation"] == "owner-enroll" && entry["result"] == "failed" })
    );
    let _ = std::fs::remove_dir_all(&keys);
}

#[tokio::test]
async fn restored_node_rejects_unsigned_management_enrollment() {
    let keys = std::env::temp_dir().join(format!("harmion-mgmt-restored-{}", std::process::id()));
    std::fs::create_dir_all(&keys).unwrap();
    let primary = key(&keys, "primary");
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    db.transaction(|tx| owner::require_rebootstrap(tx, 100))
        .unwrap();
    let (api, store, _tls) = start(db).await;
    let body = serde_json::to_vec(&json!({"public_key": primary, "label": "primary"})).unwrap();
    assert!(matches!(
        api.call("owner-enroll", &body).await,
        Err(error) if error.is_status(403)
    ));
    let status = api.management().owner_status().await.unwrap();
    assert_eq!(status["enforce"], true);
    assert_eq!(status["credentials"].as_array().unwrap().len(), 0);
    assert!(
        status["audit"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["operation"] == "owner-enroll" && entry["result"] == "denied" })
    );

    // The host-only offline enrollment path remains available.
    let public = primary;
    store
        .run(move |s| {
            s.transaction(|tx| {
                owner::enroll_initial(tx, &public, "primary", &[7; 32], [9; 32], 200)
            })
        })
        .await
        .unwrap();
    let status = api.management().owner_status().await.unwrap();
    assert_eq!(status["credentials"].as_array().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&keys);
}

#[tokio::test]
async fn owner_audit_records_unenforced_denied_and_outcome_entries() {
    let keys = std::env::temp_dir().join(format!("harmion-mgmt-audit-{}", std::process::id()));
    std::fs::create_dir_all(&keys).unwrap();
    let primary = key(&keys, "primary");
    let mut db = SqliteStore::open(":memory:", identity()).unwrap();
    db.transaction(|tx| owner::enroll_initial(tx, &primary, "primary", &[7; 32], [9; 32], 100))
        .unwrap();
    db.transaction(|tx| owner::set_enforce(tx, false, "test", 110))
        .unwrap();
    let (api, _store, _tls) = start(db).await;

    // enforce=0 R2 execution is recorded and the operation outcome is distinct.
    let disable = serde_json::to_vec(&json!({"enforce": false})).unwrap();
    api.call("owner-enforce", &disable).await.unwrap();
    let status = api.management().owner_status().await.unwrap();
    let audit = status["audit"].as_array().unwrap();
    assert!(audit.iter().any(|entry| {
        entry["operation"] == "owner-enforce" && entry["result"] == "not-enforced"
    }));
    assert!(
        audit.iter().any(|entry| {
            entry["operation"] == "owner-enforce" && entry["result"] == "succeeded"
        })
    );
    assert_eq!(status["audit_valid"], true);

    // Re-enable enforcement, then verify a rejected assertion is recorded.
    let enable = serde_json::to_vec(&json!({"enforce": true})).unwrap();
    api.call("owner-enforce", &enable).await.unwrap();
    assert!(matches!(
        api.call("owner-rotate-recovery", &[]).await,
        Err(error) if error.is_status(403)
    ));
    let status = api.management().owner_status().await.unwrap();
    let audit = status["audit"].as_array().unwrap();
    assert!(audit.iter().any(|entry| {
        entry["operation"] == "owner-rotate-recovery" && entry["result"] == "denied"
    }));
    assert_eq!(status["audit_valid"], true);

    // A valid authorization whose operation body fails is recorded as failed.
    let signer = SshSigner::new(keys.join("primary.pub"));
    let duplicate =
        serde_json::to_vec(&json!({"public_key": primary, "label": "duplicate"})).unwrap();
    assert!(
        api.call_owner("owner-enroll", &duplicate, None, None, &signer)
            .await
            .is_err()
    );
    let status = api.management().owner_status().await.unwrap();
    let audit = status["audit"].as_array().unwrap();
    assert!(
        audit.iter().any(|entry| {
            entry["operation"] == "owner-enroll" && entry["result"] == "authorized"
        })
    );
    assert!(
        audit
            .iter()
            .any(|entry| { entry["operation"] == "owner-enroll" && entry["result"] == "failed" })
    );
    assert_eq!(status["audit_valid"], true);
    let _ = std::fs::remove_dir_all(&keys);
}
