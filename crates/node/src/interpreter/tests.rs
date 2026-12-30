use super::invocation::{
    ActiveInvocation, BeginError, CancelOutcome, InvocationTable, PreparedCall, prepare_call,
    record_audit,
};
use super::provider_session::{AttachError, ConnectionId, SessionTable};
use super::registry::{
    self, ApproveOutcome, RegisterOutcome, UnregisterOutcome, is_tombstoned, tombstone_names_of,
};
use super::{InterpreterAudit, Registration};
use crate::Error;
use crate::access::{Actor, Credential, Filter, Grants};
use crate::application as app;
use crate::interpreter::provider_session::Session;
use crate::storage::Store;
use crate::test_store::{MemoryStore, TestHost};
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{
    CallId, CallRequest, DetachReason, InvocationId, ProviderId, ProviderManifest, ProviderStatus,
    validate_manifest,
};
use serde_json::json;
use std::collections::BTreeSet;

fn issue(store: &mut MemoryStore, host: &mut TestHost, grants: Grants) -> (AppId, Credential) {
    app::issue_app(store, host, Actor::Owner, grants, 1_000_000_000).unwrap()
}

fn provider_grants(patterns: &[&str], read: Option<Filter>) -> Grants {
    Grants {
        read,
        provide_patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
        ..Grants::default()
    }
}

fn manifest_reads(name: &str, title: &str, reads: &[&str]) -> ProviderManifest {
    ProviderManifest {
        contract_version: harmion_protocol::interpreter::CONTRACT_VERSION,
        name: name.into(),
        title: title.into(),
        description: "Description".into(),
        reads: reads.iter().map(|kind| (*kind).to_owned()).collect(),
        input_schema: json!({"type": "object"}),
        output_schema: json!({"type": "object"}),
        examples: None,
        max_concurrency: None,
        runtime: None,
    }
}

fn manifest(name: &str) -> ProviderManifest {
    manifest_reads(name, "Title", &["wiki"])
}

fn digest(manifest: &ProviderManifest) -> String {
    validate_manifest(manifest).unwrap()
}

fn call_request(provider: &str) -> CallRequest {
    CallRequest {
        invocation_id: None,
        provider: provider.into(),
        provider_id: None,
        manifest_digest: None,
        input: json!({"page": "a"}),
        timeout_ms: 5_000,
        no_cache: false,
    }
}

fn active_from(prepared: &PreparedCall, generation: u64, started_at: i64) -> ActiveInvocation {
    ActiveInvocation {
        call_id: prepared.call_id,
        invocation_id: prepared.invocation_id,
        app: prepared.caller,
        provider: prepared.provider,
        name: prepared.provider_name.clone(),
        generation,
        manifest_digest: prepared.manifest_digest.clone(),
        started_at,
        deadline: started_at + prepared.timeout_ms as i64 * 1_000,
    }
}

fn register_approved(
    store: &mut MemoryStore,
    host: &mut TestHost,
    credential: &Credential,
    manifest: ProviderManifest,
) -> Registration {
    let outcome = registry::register(store, host, credential, manifest).unwrap();
    assert_eq!(outcome.registration.status, ProviderStatus::Approved);
    outcome.registration
}

#[test]
fn dynamic_registration_handles_occupancy_self_update_tombstones_and_approval() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, app_a) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let (_, app_b) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );

    let first_manifest = manifest("wiki/a");
    let first_digest = digest(&first_manifest);
    let RegisterOutcome {
        registration: first,
        replaced,
        detached,
    } = registry::register(&mut store, &mut host, &app_a, first_manifest.clone()).unwrap();
    assert_eq!(first.status, ProviderStatus::Approved);
    assert!(first.approved_at.is_some());
    assert!(replaced.is_empty());
    assert!(detached.is_empty());

    // Self-update with the same manifest keeps the id and does not drain.
    let same = registry::register(&mut store, &mut host, &app_a, first_manifest.clone()).unwrap();
    assert_eq!(same.registration.provider, first.provider);
    assert_eq!(same.registration.status, ProviderStatus::Approved);
    assert!(same.detached.is_empty());

    // Self-update with a changed digest keeps the id and drains the old digest.
    host.advance(1);
    let updated_manifest = manifest_reads("wiki/a", "Title v2", &["wiki"]);
    let updated_digest = digest(&updated_manifest);
    let updated =
        registry::register(&mut store, &mut host, &app_a, updated_manifest.clone()).unwrap();
    assert_eq!(updated.registration.provider, first.provider);
    assert_eq!(updated.registration.status, ProviderStatus::Approved);
    assert_eq!(
        updated.registration.manifest_digest().unwrap(),
        updated_digest
    );
    assert_eq!(updated.detached.len(), 1);
    assert_eq!(updated.detached[0].provider, first.provider);
    assert_eq!(updated.detached[0].manifest_digest, first_digest);
    assert_eq!(updated.detached[0].reason, DetachReason::ManifestUpdated);
    assert!(updated.detached[0].draining);

    // Another app's registration for an occupied name is pending and does not
    // overwrite the existing approved registration.
    let pending_manifest = manifest_reads("wiki/a", "Other", &["wiki"]);
    let pending_digest = digest(&pending_manifest);
    let pending = registry::register(&mut store, &mut host, &app_b, pending_manifest).unwrap();
    assert_eq!(pending.registration.status, ProviderStatus::Pending);
    assert_ne!(pending.registration.provider, first.provider);
    assert!(pending.registration.approved_at.is_none());
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, first.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Approved
    );

    // Approval of a pending row requires the exact digest; replace=false hits
    // the approved name conflict.
    assert!(matches!(
        registry::approve(
            &mut store,
            &mut host,
            Actor::Owner,
            pending.registration.provider,
            "00".repeat(32).as_str(),
            true,
        ),
        Err(Error::InterpreterMismatch)
    ));
    assert!(matches!(
        registry::approve(
            &mut store,
            &mut host,
            Actor::Owner,
            pending.registration.provider,
            &pending_digest,
            false,
        ),
        Err(Error::InterpreterNameConflict)
    ));
    let ApproveOutcome {
        registration: approved,
        replaced,
        detached,
    } = registry::approve(
        &mut store,
        &mut host,
        Actor::Owner,
        pending.registration.provider,
        &pending_digest,
        true,
    )
    .unwrap();
    assert_eq!(approved.status, ProviderStatus::Approved);
    assert_eq!(replaced, [first.provider]);
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].provider, first.provider);
    assert_eq!(detached[0].reason, DetachReason::Superseded);
    assert!(detached[0].draining);
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, first.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Superseded
    );
    // Re-approving an already approved row is not idempotent.
    assert!(matches!(
        registry::approve(
            &mut store,
            &mut host,
            Actor::Owner,
            approved.provider,
            &pending_digest,
            false,
        ),
        Err(Error::InterpreterNotApproved)
    ));

    // Revoke creates a tombstone; re-registering the same name (even by the
    // same app) is pending with a new provider_id.
    let revoked = registry::revoke(&mut store, &mut host, Actor::Owner, approved.provider).unwrap();
    assert_eq!(revoked.registration.status, ProviderStatus::Revoked);
    assert_eq!(revoked.detached.len(), 1);
    assert_eq!(revoked.detached[0].reason, DetachReason::Revoked);
    assert!(!revoked.detached[0].draining);
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(is_tombstoned(&listed, "wiki/a"));
    let after_revoke_manifest = manifest_reads("wiki/a", "Again", &["wiki"]);
    let after_revoke_digest = digest(&after_revoke_manifest);
    let tombstoned =
        registry::register(&mut store, &mut host, &app_b, after_revoke_manifest).unwrap();
    assert_eq!(tombstoned.registration.status, ProviderStatus::Pending);
    assert_ne!(tombstoned.registration.provider, approved.provider);
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, approved.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Revoked
    );

    // Owner approval clears the tombstone and approves the pending row.
    let cleared = registry::approve(
        &mut store,
        &mut host,
        Actor::Owner,
        tombstoned.registration.provider,
        &after_revoke_digest,
        false,
    )
    .unwrap();
    assert_eq!(cleared.registration.status, ProviderStatus::Approved);
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(!is_tombstoned(&listed, "wiki/a"));
    assert!(tombstone_names_of(&listed).is_empty());
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, approved.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Superseded
    );
    // The self-updated digest was persisted.
    assert_eq!(
        registry::describe_by_name(&mut store, Actor::Owner, host.now, "wiki/a")
            .unwrap()
            .registration
            .manifest_digest()
            .unwrap(),
        after_revoke_digest
    );
}

#[test]
fn revoked_pending_under_approved_name_does_not_create_a_tombstone() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, app_a) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let (_, app_b) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );

    let approved = register_approved(&mut store, &mut host, &app_a, manifest("wiki/shared"));
    let pending = registry::register(
        &mut store,
        &mut host,
        &app_b,
        manifest_reads("wiki/shared", "B", &["wiki"]),
    )
    .unwrap();
    assert_eq!(pending.registration.status, ProviderStatus::Pending);

    // Revoking the pending row while A still owns the approved name must not
    // make the name tombstoned (approved and a live tombstone cannot coexist).
    let revoked_pending = registry::revoke(
        &mut store,
        &mut host,
        Actor::Owner,
        pending.registration.provider,
    )
    .unwrap();
    assert_eq!(revoked_pending.registration.status, ProviderStatus::Revoked);
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(!is_tombstoned(&listed, "wiki/shared"));
    assert!(tombstone_names_of(&listed).is_empty());

    // Revoking the approved owner does leave an active tombstone. Both apps
    // must then land in pending on re-registration.
    registry::revoke(&mut store, &mut host, Actor::Owner, approved.provider).unwrap();
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(is_tombstoned(&listed, "wiki/shared"));
    assert!(tombstone_names_of(&listed).contains("wiki/shared"));

    let a_again = registry::register(
        &mut store,
        &mut host,
        &app_a,
        manifest_reads("wiki/shared", "A again", &["wiki"]),
    )
    .unwrap();
    assert_eq!(a_again.registration.status, ProviderStatus::Pending);
    let b_again = registry::register(
        &mut store,
        &mut host,
        &app_b,
        manifest_reads("wiki/shared", "B again", &["wiki"]),
    )
    .unwrap();
    assert_eq!(b_again.registration.status, ProviderStatus::Pending);

    // Self-updating the pending row while the tombstone is active stays
    // pending instead of auto-approving.
    let b_update = registry::register(
        &mut store,
        &mut host,
        &app_b,
        manifest_reads("wiki/shared", "B updated", &["wiki"]),
    )
    .unwrap();
    assert_eq!(
        b_update.registration.provider,
        b_again.registration.provider
    );
    assert_eq!(b_update.registration.status, ProviderStatus::Pending);
}

#[test]
fn provider_id_is_never_reused_after_unregistered_superseded_or_revoked() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, app_a) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let (_, app_b) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );

    // Unregistered -> new provider_id on re-registration.
    let unregistered = register_approved(&mut store, &mut host, &app_a, manifest("wiki/u"));
    let UnregisterOutcome {
        registration,
        detached,
    } = registry::unregister(&mut store, &app_a, host.now, unregistered.provider).unwrap();
    assert_eq!(registration.status, ProviderStatus::Unregistered);
    assert_eq!(detached[0].reason, DetachReason::Unregistered);
    assert!(!detached[0].draining);
    let re_registered = register_approved(&mut store, &mut host, &app_a, manifest("wiki/u"));
    assert_ne!(re_registered.provider, unregistered.provider);

    // Other apps cannot unregister; inactive rows are 404.
    assert!(matches!(
        registry::unregister(&mut store, &app_b, host.now, re_registered.provider),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        registry::unregister(&mut store, &app_b, host.now, ProviderId([7; 32])),
        Err(Error::NotFound)
    ));
    let unregistered_again =
        registry::unregister(&mut store, &app_a, host.now, unregistered.provider);
    assert!(matches!(unregistered_again, Err(Error::NotFound)));

    // Superseded through owner replacement -> new provider_id on re-registration.
    let superseded = register_approved(&mut store, &mut host, &app_a, manifest("wiki/s"));
    let replacement_manifest = manifest_reads("wiki/s", "Replacement", &["wiki"]);
    let replacement_digest = digest(&replacement_manifest);
    let replacement =
        registry::register(&mut store, &mut host, &app_b, replacement_manifest).unwrap();
    assert_eq!(replacement.registration.status, ProviderStatus::Pending);
    registry::approve(
        &mut store,
        &mut host,
        Actor::Owner,
        replacement.registration.provider,
        &replacement_digest,
        true,
    )
    .unwrap();
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, superseded.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Superseded
    );
    let after_superseded =
        registry::register(&mut store, &mut host, &app_a, manifest("wiki/s")).unwrap();
    assert_ne!(after_superseded.registration.provider, superseded.provider);
    assert_eq!(
        after_superseded.registration.status,
        ProviderStatus::Pending
    );

    // Pending self-update reuses the same provider_id.
    let updated_pending_manifest = manifest_reads("wiki/s", "Pending v2", &["wiki"]);
    let updated_pending =
        registry::register(&mut store, &mut host, &app_a, updated_pending_manifest).unwrap();
    assert_eq!(
        updated_pending.registration.provider,
        after_superseded.registration.provider
    );
    assert_eq!(updated_pending.registration.status, ProviderStatus::Pending);

    // Revoked -> new provider_id on re-registration.
    let revoked = register_approved(&mut store, &mut host, &app_a, manifest("wiki/r"));
    registry::revoke(&mut store, &mut host, Actor::Owner, revoked.provider).unwrap();
    let after_revoked =
        registry::register(&mut store, &mut host, &app_a, manifest("wiki/r")).unwrap();
    assert_ne!(after_revoked.registration.provider, revoked.provider);
    assert_eq!(after_revoked.registration.status, ProviderStatus::Pending);

    // A pending registration whose blockers disappear becomes approved on
    // self-update while keeping its provider_id.
    let owner_app = register_approved(&mut store, &mut host, &app_a, manifest("wiki/p"));
    let blocked_manifest = manifest_reads("wiki/p", "Blocked", &["wiki"]);
    let blocked = registry::register(&mut store, &mut host, &app_b, blocked_manifest).unwrap();
    assert_eq!(blocked.registration.status, ProviderStatus::Pending);
    registry::revoke(&mut store, &mut host, Actor::Owner, owner_app.provider).unwrap();
    // The name still has an active tombstone, so it stays pending.
    let still_pending = registry::register(
        &mut store,
        &mut host,
        &app_b,
        manifest_reads("wiki/p", "Blocked 2", &["wiki"]),
    )
    .unwrap();
    assert_eq!(
        still_pending.registration.provider,
        blocked.registration.provider
    );
    assert_eq!(still_pending.registration.status, ProviderStatus::Pending);
}

#[test]
fn grant_narrowing_and_revoke_self_supersede_without_tombstones() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (app_id, credential) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let first = register_approved(&mut store, &mut host, &credential, manifest("wiki/one"));
    let second = register_approved(&mut store, &mut host, &credential, manifest("wiki/two"));

    // Narrow provide_patterns: wiki/two no longer matches.
    let detached = app::change_grants(
        &mut store,
        host.now,
        Actor::Owner,
        app_id,
        provider_grants(&["wiki/one"], Some(Filter::All)),
        false,
        None,
    )
    .unwrap();
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].provider, second.provider);
    assert_eq!(detached[0].reason, DetachReason::GrantNarrowed);
    assert!(!detached[0].draining);
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, second.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Superseded
    );
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, first.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Approved
    );
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(tombstone_names_of(&listed).is_empty());

    // Narrow Read<Filter>: wiki/one declares reads=["wiki"], now unusable.
    let detached = app::change_grants(
        &mut store,
        host.now,
        Actor::Owner,
        app_id,
        provider_grants(
            &["wiki/*"],
            Some(Filter::Kinds(BTreeSet::from(["mote".into()]))),
        ),
        false,
        None,
    )
    .unwrap();
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].provider, first.provider);
    assert_eq!(detached[0].reason, DetachReason::GrantNarrowed);
    assert!(!detached[0].draining);
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(tombstone_names_of(&listed).is_empty());

    // revoke-self supersedes active registrations without a tombstone.
    let (app_b_id, app_b) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let active = register_approved(&mut store, &mut host, &app_b, manifest("wiki/self"));
    let outcome = app::revoke_self(&mut store, host.now, &app_b).unwrap();
    assert_eq!(outcome.app, app_b_id);
    assert_eq!(outcome.detached.len(), 1);
    assert_eq!(outcome.detached[0].provider, active.provider);
    assert_eq!(outcome.detached[0].reason, DetachReason::Superseded);
    assert!(!outcome.detached[0].draining);
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, active.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Superseded
    );
    let listed: Vec<Registration> = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .map(|record| record.registration)
        .collect();
    assert!(tombstone_names_of(&listed).is_empty());
    // The revoked credential can no longer authenticate.
    assert!(matches!(
        app::revoke_self(&mut store, host.now, &app_b),
        Err(Error::Unauthenticated)
    ));
}

#[test]
fn registration_capacity_limits_per_app_and_node_but_allows_self_update() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, app_a) = issue(
        &mut store,
        &mut host,
        provider_grants(&["ns/*"], Some(Filter::All)),
    );
    for index in 0..64 {
        let manifest = manifest_reads(&format!("ns/a{index}"), "Title", &[]);
        register_approved(&mut store, &mut host, &app_a, manifest);
    }
    let over = registry::register(
        &mut store,
        &mut host,
        &app_a,
        manifest_reads("ns/overflow", "Title", &[]),
    );
    assert!(matches!(over, Err(Error::InterpreterCapacity)));
    // Updating one of the existing active registrations still succeeds.
    let updated = registry::register(
        &mut store,
        &mut host,
        &app_a,
        manifest_reads("ns/a0", "Updated", &[]),
    )
    .unwrap();
    assert_eq!(updated.registration.status, ProviderStatus::Approved);

    // Node-wide limit: 3 more apps add 64 each to reach 256 active entries.
    for app_index in 0..3 {
        let (_, credential) = app::issue_app(
            &mut store,
            &mut host,
            Actor::Owner,
            provider_grants(&["ns/*"], Some(Filter::All)),
            1_000_000_000,
        )
        .unwrap();
        for index in 0..64 {
            let manifest = manifest_reads(&format!("ns/b{app_index}x{index}"), "Title", &[]);
            register_approved(&mut store, &mut host, &credential, manifest);
        }
    }
    let (_, app_e) = issue(
        &mut store,
        &mut host,
        provider_grants(&["ns/*"], Some(Filter::All)),
    );
    let over_node = registry::register(
        &mut store,
        &mut host,
        &app_e,
        manifest_reads("ns/node-overflow", "Title", &[]),
    );
    assert!(matches!(over_node, Err(Error::InterpreterCapacity)));
}

#[test]
fn list_and_describe_visibility_and_owner_app_name() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (app_a_id, app_a) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    store
        .transaction(|tx| {
            tx.put_oauth_client(&crate::oauth::Client {
                id: app_a_id,
                name: "wiki-server".into(),
                redirect: String::new(),
            })
        })
        .unwrap();
    let widget = register_approved(&mut store, &mut host, &app_a, manifest("wiki/a"));
    let (_, app_b) = issue(
        &mut store,
        &mut host,
        provider_grants(&["ledger/*"], Some(Filter::All)),
    );
    let ledger = register_approved(
        &mut store,
        &mut host,
        &app_b,
        manifest_reads("ledger/x", "Ledger", &[]),
    );
    let (_, caller) = issue(
        &mut store,
        &mut host,
        Grants {
            read: Some(Filter::All),
            write: None,
            provide_patterns: vec!["mote/*".into()],
            call_patterns: vec!["wiki/*".into()],
        },
    );
    let visible = registry::list(&mut store, &caller, host.now).unwrap();
    assert!(
        visible
            .iter()
            .any(|record| record.registration.provider == widget.provider)
    );
    assert!(
        !visible
            .iter()
            .any(|record| record.registration.provider == ledger.provider)
    );
    let widget_record = visible
        .iter()
        .find(|record| record.registration.provider == widget.provider)
        .unwrap();
    assert_eq!(widget_record.owner_app_name.as_deref(), Some("wiki-server"));
    // A non-OAuth app reports owner_app_name = None.
    let ledger_owner = registry::list(&mut store, Actor::Owner, host.now)
        .unwrap()
        .into_iter()
        .find(|record| record.registration.provider == ledger.provider)
        .unwrap();
    assert_eq!(ledger_owner.owner_app_name, None);

    // A non-matching approved provider is invisible via describe.
    assert!(matches!(
        registry::describe(&mut store, &caller, host.now, ledger.provider),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        registry::describe_by_name(&mut store, &caller, host.now, "ledger/x"),
        Err(Error::NotFound)
    ));
    // The owner can describe every state, and describe_by_name returns the
    // currently approved registration.
    assert_eq!(
        registry::describe(&mut store, Actor::Owner, host.now, ledger.provider)
            .unwrap()
            .registration
            .status,
        ProviderStatus::Approved
    );
    assert_eq!(
        registry::describe_by_name(&mut store, &caller, host.now, "wiki/a")
            .unwrap()
            .registration
            .provider,
        widget.provider
    );

    // Own pending registrations are visible to their owner app.
    let (_, app_m) = issue(
        &mut store,
        &mut host,
        provider_grants(&["mote/*"], Some(Filter::All)),
    );
    register_approved(
        &mut store,
        &mut host,
        &app_m,
        manifest_reads("mote/blocked", "Blocked", &[]),
    );
    let pending_manifest = manifest_reads("mote/blocked", "Own", &[]);
    let pending = registry::register(&mut store, &mut host, &caller, pending_manifest).unwrap();
    assert_eq!(pending.registration.status, ProviderStatus::Pending);
    let own = registry::list(&mut store, &caller, host.now).unwrap();
    assert!(
        own.iter()
            .any(|record| record.registration.provider == pending.registration.provider)
    );
    // The same pending row is hidden from an unrelated caller.
    let viewer = ledger_owner_app(&mut store, &mut host);
    let unrelated = registry::list(&mut store, &viewer, host.now).unwrap();
    assert!(
        unrelated
            .iter()
            .all(|record| record.registration.provider != pending.registration.provider)
    );
}

fn ledger_owner_app(store: &mut MemoryStore, host: &mut TestHost) -> Credential {
    let (_, credential) = issue(
        store,
        host,
        Grants {
            read: Some(Filter::All),
            call_patterns: vec!["ledger/*".into()],
            ..Grants::default()
        },
    );
    credential
}

#[test]
fn call_checks_call_patterns_before_pins_and_separates_call_ids() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, provider) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let registration = register_approved(&mut store, &mut host, &provider, manifest("wiki/a"));
    let manifest_digest = registration.manifest_digest().unwrap();
    let (allowed_caller_id, allowed_caller) = issue(
        &mut store,
        &mut host,
        Grants {
            read: Some(Filter::All),
            call_patterns: vec!["wiki/*".into()],
            ..Grants::default()
        },
    );
    let (_, other_caller) = issue(
        &mut store,
        &mut host,
        Grants {
            read: Some(Filter::All),
            call_patterns: vec!["wiki/*".into()],
            ..Grants::default()
        },
    );
    let (_, denied_caller) = issue(
        &mut store,
        &mut host,
        Grants {
            read: Some(Filter::All),
            call_patterns: vec!["ledger/*".into()],
            ..Grants::default()
        },
    );

    // Unauthorized name is forbidden even with a pinned provider_id.
    let mut unauthorized = call_request("wiki/a");
    unauthorized.provider_id = Some(harmion_protocol::hex(&registration.provider.0));
    assert!(matches!(
        prepare_call(&mut store, &mut host, &denied_caller, &unauthorized),
        Err(Error::Forbidden)
    ));
    // Authorization is checked before existence too.
    assert!(matches!(
        prepare_call(
            &mut store,
            &mut host,
            &denied_caller,
            &call_request("wiki/missing")
        ),
        Err(Error::Forbidden)
    ));

    // Authorized name with a wrong provider_id / manifest_digest pin is 409.
    let mut wrong_provider = call_request("wiki/a");
    wrong_provider.provider_id = Some(harmion_protocol::hex(&[9u8; 32]));
    assert!(matches!(
        prepare_call(&mut store, &mut host, &allowed_caller, &wrong_provider),
        Err(Error::InterpreterMismatch)
    ));
    let mut wrong_digest = call_request("wiki/a");
    wrong_digest.manifest_digest = Some("00".repeat(32));
    assert!(matches!(
        prepare_call(&mut store, &mut host, &allowed_caller, &wrong_digest),
        Err(Error::InterpreterMismatch)
    ));

    let invocation_hex = "11".repeat(32);
    let mut request = call_request("wiki/a");
    request.invocation_id = Some(invocation_hex.clone());
    request.provider_id = Some(harmion_protocol::hex(&registration.provider.0));
    request.manifest_digest = Some(manifest_digest.clone());
    request.no_cache = true;
    let prepared_a = prepare_call(&mut store, &mut host, &allowed_caller, &request).unwrap();
    assert_eq!(prepared_a.caller, allowed_caller_id);
    assert_eq!(prepared_a.owner_app_id, registration.app);
    assert_eq!(prepared_a.provider, registration.provider);
    assert_eq!(prepared_a.provider_name, "wiki/a");
    assert_eq!(prepared_a.manifest_digest, manifest_digest);
    assert_eq!(prepared_a.invocation_id, InvocationId([0x11; 32]));
    assert_eq!(prepared_a.input, json!({"page": "a"}));
    assert_eq!(prepared_a.max_concurrency, 8);
    assert!(prepared_a.no_cache);
    assert_ne!(prepared_a.call_id, CallId([0; 32]));

    // Node-generated invocation ids are distinct per call as well.
    let generated_1 = prepare_call(
        &mut store,
        &mut host,
        &allowed_caller,
        &call_request("wiki/a"),
    )
    .unwrap();
    let generated_2 = prepare_call(
        &mut store,
        &mut host,
        &allowed_caller,
        &call_request("wiki/a"),
    )
    .unwrap();
    assert_ne!(generated_1.invocation_id, generated_2.invocation_id);
    assert_ne!(generated_1.call_id, generated_2.call_id);

    // Two apps may use the same invocation_id; their node-issued call_ids do
    // not collide and both can be active.
    let prepared_b = prepare_call(&mut store, &mut host, &other_caller, &request).unwrap();
    assert_eq!(prepared_b.invocation_id, prepared_a.invocation_id);
    assert_ne!(prepared_b.call_id, prepared_a.call_id);
    assert_ne!(prepared_b.caller, prepared_a.caller);

    let mut table = InvocationTable::default_limits();
    table
        .begin(
            active_from(&prepared_a, 1, host.now),
            prepared_a.max_concurrency,
        )
        .unwrap();
    assert_eq!(
        table.begin(
            active_from(&prepared_b, 1, host.now),
            prepared_b.max_concurrency,
        ),
        Ok(())
    );
    // The same app repeating an active invocation_id conflicts.
    let mut duplicate = active_from(&prepared_a, 1, host.now);
    duplicate.call_id = prepared_b.call_id;
    assert_eq!(
        table.begin(duplicate, prepared_a.max_concurrency),
        Err(BeginError::Duplicate)
    );
    assert!(matches!(
        Error::from(BeginError::Duplicate),
        Error::InvocationIdConflict
    ));

    // Audit entries contain only the minimal metadata.
    let audit = InterpreterAudit {
        at: host.now,
        caller_app_id: prepared_a.caller,
        provider_id: prepared_a.provider,
        name: prepared_a.provider_name.clone(),
        owner_app_id: prepared_a.owner_app_id,
        manifest_digest: prepared_a.manifest_digest.clone(),
        invocation_id: prepared_a.invocation_id,
        status: "ok".into(),
        duration_ms: 42,
    };
    record_audit(&mut store, &audit).unwrap();
    assert_eq!(store.audit_len(), 1);
    let entries = store
        .transaction(|tx| tx.interpreter_audit_entries(10))
        .unwrap();
    assert_eq!(entries, [audit]);
}

#[test]
fn invocation_table_enforces_capacity_cancel_and_generation_failure() {
    let mut table = InvocationTable::new(2, 1, 2);
    let make =
        |call: u8, app: u8, provider: u8, invocation: u8, generation: u64| ActiveInvocation {
            call_id: CallId([call; 32]),
            invocation_id: InvocationId([invocation; 32]),
            app: AppId([app; 32]),
            provider: ProviderId([provider; 32]),
            name: format!("wiki/n{provider}"),
            generation,
            manifest_digest: "aa".repeat(32),
            started_at: 0,
            deadline: 100,
        };
    table.begin(make(1, 1, 9, 1, 10), 2).unwrap();
    // App capacity (1) is enforced before node capacity (2).
    assert_eq!(
        table.begin(make(2, 1, 9, 2, 10), 2),
        Err(BeginError::AppCapacity)
    );
    table.begin(make(3, 2, 9, 1, 11), 2).unwrap();
    assert_eq!(
        table.begin(make(4, 3, 9, 3, 12), 2),
        Err(BeginError::NodeCapacity)
    );
    // Provider concurrency respects the per-manifest limit.
    assert_eq!(
        InvocationTable::new(8, 8, 8).begin(make(5, 4, 7, 4, 13), 1),
        Ok(())
    );
    let mut provider_limited = InvocationTable::new(8, 8, 8);
    provider_limited.begin(make(5, 4, 7, 4, 13), 1).unwrap();
    assert_eq!(
        provider_limited.begin(make(6, 5, 7, 5, 13), 1),
        Err(BeginError::ProviderCapacity)
    );

    // Cancellation is scoped by app; another app sees Forbidden for an active
    // id it does not own, and NotFound for an unknown one.
    assert_eq!(
        table.cancel(InvocationId([1; 32]), AppId([1; 32])),
        CancelOutcome::Canceled(make(1, 1, 9, 1, 10))
    );
    assert_eq!(
        table.cancel(InvocationId([99; 32]), AppId([1; 32])),
        CancelOutcome::NotFound
    );
    assert_eq!(
        table.cancel(InvocationId([1; 32]), AppId([2; 32])),
        CancelOutcome::Canceled(make(3, 2, 9, 1, 11))
    );
    assert!(table.is_empty());

    // Generation-scoped failures leave other generations alone.
    let mut generations = InvocationTable::new(8, 8, 8);
    generations.begin(make(1, 1, 9, 1, 10), 8).unwrap();
    generations.begin(make(2, 1, 9, 2, 11), 8).unwrap();
    let failed = generations.fail_generation(10);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].call_id, CallId([1; 32]));
    assert_eq!(generations.len(), 1);
    let expired = generations.expire(100);
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].call_id, CallId([2; 32]));
}

#[test]
fn session_multiplexes_providers_and_drains_old_generations_on_reattach() {
    let mut sessions = SessionTable::new();
    let app = AppId([1; 32]);
    let provider = ProviderId([2; 32]);
    let other = ProviderId([3; 32]);
    let connection = sessions.open_connection(app, 1);
    let first = sessions.attach(connection.id, provider, "aa", 10).unwrap();
    assert_eq!(first.detached.len(), 0);
    assert!(sessions.is_connected(provider));
    // Multiplexing a second provider on the same connection leaves the first.
    let second = sessions.attach(connection.id, other, "bb", 11).unwrap();
    assert_eq!(second.session.provider, other);
    assert_eq!(second.session.app, app);
    assert!(second.detached.is_empty());
    assert!(sessions.is_connected(provider));
    assert!(sessions.is_connected(other));
    assert_eq!(sessions.len(), 2);
    // The same (provider_id, manifest_digest) on the same connection is -32012,
    // even once that generation is draining.
    assert_eq!(
        sessions
            .attach(connection.id, provider, "aa", 12)
            .unwrap_err(),
        AttachError::AlreadyAttached
    );

    // manifest_updated puts the old digest generation into drain.
    let drained = sessions.apply_detach(provider, Some("aa"), DetachReason::ManifestUpdated, true);
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].session.generation, first.session.generation);
    assert!(drained[0].session.draining);
    assert!(drained[0].draining);
    assert_eq!(sessions.active_generation(provider), None);
    assert!(!sessions.is_connected(provider));
    assert!(sessions.accepts_response(first.session.generation));
    assert_eq!(
        sessions
            .attach(connection.id, provider, "aa", 13)
            .unwrap_err(),
        AttachError::AlreadyAttached
    );

    // After manifest_updated, the same connection may attach the new digest.
    // The old generation keeps its starting digest and keeps draining.
    let promoted = sessions.attach(connection.id, provider, "cc", 14).unwrap();
    assert_eq!(promoted.session.manifest_digest, "cc");
    assert!(promoted.detached.is_empty());
    assert_eq!(
        sessions.active_generation(provider),
        Some(promoted.session.generation)
    );
    let old = sessions.session(first.session.generation).unwrap();
    assert_eq!(old.manifest_digest, "aa");
    assert!(old.draining);
    assert!(sessions.accepts_response(first.session.generation));
    assert!(sessions.is_active_with_digest(provider, "cc"));

    // An invocation started on the old generation keeps the starting digest
    // while the new generation is active.
    let call_id = CallId([9; 32]);
    let mut invocations = InvocationTable::default_limits();
    invocations
        .begin(
            ActiveInvocation {
                call_id,
                invocation_id: InvocationId([8; 32]),
                app,
                provider,
                name: "wiki/n".into(),
                generation: first.session.generation,
                manifest_digest: "aa".into(),
                started_at: 10,
                deadline: 10_000,
            },
            8,
        )
        .unwrap();
    let finished = invocations.finish(call_id).unwrap();
    assert_eq!(finished.manifest_digest, "aa");
    assert_eq!(finished.generation, first.session.generation);
    assert!(sessions.accepts_response(finished.generation));

    // A different connection replaces the active generation with a new one;
    // the old active generation enters drain with replaced_by_new_session.
    let connection_two = sessions.open_connection(app, 20);
    let replaced = sessions
        .attach(connection_two.id, provider, "cc", 21)
        .unwrap();
    assert_eq!(replaced.detached.len(), 1);
    assert_eq!(
        replaced.detached[0].session.generation,
        promoted.session.generation
    );
    assert_eq!(
        replaced.detached[0].reason,
        DetachReason::ReplacedByNewSession
    );
    assert!(replaced.detached[0].draining);
    assert_eq!(
        sessions.active_generation(provider),
        Some(replaced.session.generation)
    );
    assert!(sessions.accepts_response(promoted.session.generation));
    assert!(sessions.accepts_response(first.session.generation));

    // Provider-initiated detach on the old connection removes only that
    // connection's generations and leaves the multiplexed provider and the
    // new active connection alone.
    let detached_on_first = sessions.detach(connection.id, provider);
    assert_eq!(detached_on_first.len(), 2);
    assert!(!sessions.accepts_response(first.session.generation));
    assert!(!sessions.accepts_response(promoted.session.generation));
    assert!(sessions.accepts_response(replaced.session.generation));
    assert!(sessions.is_connected(other));

    // draining: false terminates immediately and removes every generation of
    // the provider, including older draining ones.
    let third = sessions.attach(connection.id, provider, "dd", 30).unwrap();
    let terminated = sessions.apply_detach(
        replaced.session.provider,
        Some("aa"),
        DetachReason::Revoked,
        false,
    );
    assert!(terminated.iter().all(|event| !event.draining));
    assert!(
        terminated
            .iter()
            .all(|event| event.reason == DetachReason::Revoked)
    );
    assert!(!sessions.accepts_response(replaced.session.generation));
    assert!(!sessions.accepts_response(third.session.generation));
    assert!(!sessions.is_connected(provider));
    assert!(sessions.is_connected(other));

    // Closing a connection returns all remaining generations.
    let remaining = sessions.close_connection(connection.id);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].provider, other);
    assert!(!sessions.is_connected(other));
    let _: ConnectionId = connection.id;
    let _: Session = remaining[0].clone();
}

#[test]
fn unavailable_and_revoked_approval_outcomes_carry_session_events() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, provider) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let first = register_approved(&mut store, &mut host, &provider, manifest("wiki/e"));
    let unregistered =
        registry::unregister(&mut store, &provider, host.now, first.provider).unwrap();
    assert_eq!(
        unregistered.detached[0].manifest_digest,
        first.manifest_digest().unwrap()
    );
    assert_eq!(unregistered.detached[0].reason, DetachReason::Unregistered);
    assert!(!unregistered.detached[0].draining);

    let second = register_approved(&mut store, &mut host, &provider, manifest("wiki/f"));
    let pending_manifest = manifest_reads("wiki/f", "Pending", &["wiki"]);
    let (_, other_app) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    let denied = registry::register(&mut store, &mut host, &other_app, pending_manifest).unwrap();
    assert_eq!(denied.registration.status, ProviderStatus::Pending);
    let revoked = registry::revoke(&mut store, &mut host, Actor::Owner, second.provider).unwrap();
    assert_eq!(revoked.detached[0].reason, DetachReason::Revoked);
    assert!(!revoked.detached[0].draining);
}

#[test]
fn registration_requires_matching_provide_patterns_and_read_subset() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (_, credential) = issue(
        &mut store,
        &mut host,
        Grants {
            read: Some(Filter::Kinds(BTreeSet::from(["wiki".into()]))),
            provide_patterns: vec!["wiki/*".into()],
            ..Grants::default()
        },
    );
    assert!(matches!(
        registry::register(&mut store, &mut host, &credential, manifest("ledger/x")),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        registry::register(
            &mut store,
            &mut host,
            &credential,
            manifest_reads("wiki/a", "Title", &["mote"])
        ),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        registry::register(
            &mut store,
            &mut host,
            &credential,
            manifest_reads("wiki/a", "Title", &["*"])
        ),
        Err(Error::Forbidden)
    ));
    let approved = registry::register(
        &mut store,
        &mut host,
        &credential,
        manifest_reads("wiki/a", "Title", &["wiki"]),
    )
    .unwrap();
    assert_eq!(approved.registration.status, ProviderStatus::Approved);
}

#[test]
fn register_and_unregister_do_not_revoke_the_oauth_family() {
    let mut store = MemoryStore::new();
    let mut host = TestHost::new();
    let (app_id, credential) = issue(
        &mut store,
        &mut host,
        provider_grants(&["wiki/*"], Some(Filter::All)),
    );
    store
        .transaction(|tx| {
            tx.put_oauth_client(&crate::oauth::Client {
                id: app_id,
                name: "wiki-server".into(),
                redirect: String::new(),
            })?;
            tx.put_oauth_family([7; 32], app_id, 1_000_000_000)
        })
        .unwrap();
    let registered =
        registry::register(&mut store, &mut host, &credential, manifest("wiki/a")).unwrap();
    assert!(
        store
            .transaction(|tx| tx.oauth_app_has_family(app_id, host.now))
            .unwrap()
    );
    registry::unregister(
        &mut store,
        &credential,
        host.now,
        registered.registration.provider,
    )
    .unwrap();
    assert!(
        store
            .transaction(|tx| tx.oauth_app_has_family(app_id, host.now))
            .unwrap()
    );
    assert!(
        store
            .transaction(|tx| Ok(tx.oauth_client(app_id)?.is_some()))
            .unwrap()
    );
}
