//! Owner-only management plane.
//!
//! Requests arrive through an OS-authenticated channel (Unix socket with peer
//! credentials, or the SSH stdio bridge). They execute as the owner principal:
//! management operations do not go through app grants; the owner principal is
//! established only by the OS-authenticated channel itself.
use crate::{Error, NativeTransport, SharedStore, SystemHost, peer};
use harmion_domain::{ClusterId, ContentId, NodeId};
use harmion_node::{
    access::{Actor, Grants},
    application::{self, Host},
    attachments, membership, membership_state, owner, provisioning,
    storage::Store,
    sync_status,
};
use harmion_protocol::owner::ChallengeRequest;
use harmion_protocol::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;
use tokio::sync::Semaphore;

pub struct Context<S> {
    pub store: SharedStore<S>,
    pub identity: Arc<NativeTransport>,
    pub registration: PeerRegistration,
    pub searches: Arc<harmion_node::search::Sessions>,
    pub export_slot: Arc<Semaphore>,
}

impl<S> Context<S> {
    pub fn new(
        store: SharedStore<S>,
        identity: Arc<NativeTransport>,
        registration: PeerRegistration,
    ) -> Self {
        Self {
            store,
            identity,
            registration,
            searches: Arc::new(harmion_node::search::Sessions::default()),
            export_slot: Arc::new(Semaphore::new(1)),
        }
    }
}

fn invalid() -> Error {
    harmion_node::Error::InvalidRequest.into()
}

fn id(bytes: &[u8]) -> Result<[u8; 32], harmion_node::Error> {
    bytes
        .try_into()
        .map_err(|_| harmion_node::Error::InvalidRequest)
}

fn member_json(member: &harmion_protocol::membership::Member) -> Json {
    let binding = match &member.binding {
        harmion_protocol::membership::Binding::Https(bytes) => {
            json!({"transport":"https","certificate":hex(bytes)})
        }
        harmion_protocol::membership::Binding::Iroh(key) => {
            json!({"transport":"iroh","endpoint_id":hex(key)})
        }
        harmion_protocol::membership::Binding::SignedHttps(key) => {
            json!({"transport":"signed_https","key":hex(key)})
        }
    };
    json!({
        "node": hex(&member.node.0),
        "signing_key": hex(&member.signing_key),
        "binding": binding,
        "endpoint": member.endpoint,
    })
}

fn manifest_json(manifest: &provisioning::ExportManifest) -> Json {
    json!({
        "own": member_json(&manifest.own),
        "root": hex(manifest.root.bytes()),
        "evidence": manifest.evidence.iter().map(|certificate| hex(certificate.bytes())).collect::<Vec<_>>(),
        "contacts": manifest.contacts.iter().map(member_json).collect::<Vec<_>>(),
    })
}

/// Non-enrollment R2 operations verify and consume the owner challenge before
/// the operation. `owner-enroll` is handled by [`preauthorize`] because its
/// first (zero-credential) call is the bootstrapping exception.
pub fn requires_owner_assertion(operation: &str) -> bool {
    operation != "owner-enroll" && harmion_protocol::owner::requires_assertion(operation)
}

/// Pre-authorize an operation in its own transaction before dispatch.
///
/// Returns whether a separate owner assertion was consumed for the operation.
/// For `owner-enroll`, zero credentials is the initial bootstrap (no assertion);
/// subsequent enrollment is R2 and consumes the challenge here, outside the
/// enrollment transaction, so a failed enrollment still leaves the challenge
/// consumed and the `authorized` audit durable.
pub async fn preauthorize<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    operation: &str,
    body: &[u8],
    challenge: Option<[u8; 32]>,
    signature: Option<Vec<u8>>,
) -> Result<bool, Error> {
    if operation == "owner-enroll" {
        let bootstrap = store
            .run(|s| s.transaction(|tx| owner::allows_management_bootstrap(tx)))
            .await?;
        if bootstrap {
            return Ok(false);
        }
        authorize(store, operation, body, challenge, signature).await?;
        return Ok(true);
    }
    if requires_owner_assertion(operation) {
        authorize(store, operation, body, challenge, signature).await?;
    }
    Ok(false)
}

/// Verify an owner challenge signature without executing the operation.
pub async fn authorize<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    operation: &str,
    body: &[u8],
    challenge: Option<[u8; 32]>,
    signature: Option<Vec<u8>>,
) -> Result<(), Error> {
    let operation = operation.to_owned();
    let body = body.to_vec();
    let outcome = store
        .run(move |s| {
            s.transaction(|tx| {
                let result = owner::authorize(
                    tx,
                    Actor::Owner,
                    &operation,
                    &body,
                    challenge,
                    signature.as_deref(),
                    "management",
                    SystemHost.now_micros(),
                );
                match result {
                    Ok(()) => Ok(Ok(())),
                    Err(error) if is_owner_denial(&error) => Ok(Err(error)),
                    Err(error) => Err(error),
                }
            })
        })
        .await?;
    outcome.map_err(Error::Node)
}

fn is_owner_denial(error: &harmion_node::Error) -> bool {
    matches!(
        error,
        harmion_node::Error::OwnerAssertionRequired
            | harmion_node::Error::OwnerAssertionInvalid
            | harmion_node::Error::OwnerChallengeExpired
            | harmion_node::Error::OwnerChallengeUsed
            | harmion_node::Error::CorruptLog
            | harmion_node::Error::OwnerVerifierUnavailable
    )
}

/// Start an owner-principal export snapshot.
pub(crate) async fn export_snapshot<S: Store + Send + 'static>(
    store: &SharedStore<S>,
) -> Result<harmion_node::export::Snapshot, Error> {
    let now = SystemHost.now_micros();
    store
        .run(move |s| harmion_node::export::Snapshot::start(s, Actor::Owner, now))
        .await
}

/// Execute one management operation as the owner principal.
pub async fn dispatch<S: Store + Send + 'static>(
    context: &Context<S>,
    operation: &str,
    body: Vec<u8>,
    owner_authorized: bool,
) -> Result<Json, Error> {
    let audit = harmion_protocol::owner::requires_assertion(operation);
    let audit_body = if audit { body.clone() } else { Vec::new() };
    let result = dispatch_inner(context, operation, body, owner_authorized).await;
    if audit {
        record_outcome(&context.store, operation, &audit_body, result.is_ok()).await;
    }
    result
}

/// Record the success/failure of an already-authorized management operation.
pub async fn record_outcome<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    operation: &str,
    body: &[u8],
    succeeded: bool,
) {
    let operation = operation.to_owned();
    let body = body.to_vec();
    let result_name = if succeeded { "succeeded" } else { "failed" };
    let now = SystemHost.now_micros();
    if let Err(error) = store
        .run(move |s| {
            s.transaction(|tx| {
                owner::record_management_result(
                    tx,
                    "management",
                    &operation,
                    &body,
                    result_name,
                    now,
                )
            })
        })
        .await
    {
        tracing::warn!(%error, "failed to record owner operation outcome");
    }
}

async fn dispatch_inner<S: Store + Send + 'static>(
    context: &Context<S>,
    operation: &str,
    body: Vec<u8>,
    owner_authorized: bool,
) -> Result<Json, Error> {
    let store = &context.store;
    let identity = context.identity.as_ref();
    let registration = context.registration.clone();
    match operation {
        "identity" if body.is_empty() => {
            let mut registration = registration;
            registration.cluster_root = store
                .run(|s| {
                    s.transaction(|tx| Ok(tx.membership_root()?.map(|root| hex(root.bytes()))))
                })
                .await?;
            Ok(json!(registration))
        }
        "capabilities" if body.is_empty() => {
            let methods = vec![
                "identity",
                "capabilities",
                "permissions",
                "owner-status",
                "owner-challenge",
                "owner-enroll",
                "owner-revoke",
                "owner-recover",
                "owner-rotate-recovery",
                "owner-enforce",
                "members",
                "apps",
                "metrics",
                "sync-status",
                "connect-list",
                "connect-approve",
                "interpreter-list",
                "interpreter-describe",
                "interpreter-approve",
                "get",
                "query",
                "search",
                "conflicts",
                "inspect",
                "merge-input",
                "merge-plan",
                "original-open",
                "original-prepare",
                "original-commit",
                "save",
                "save-batch",
                "sync",
                "export",
                "change-grants",
                "issue-app",
                "approve",
                "join",
                "join-recovery",
                "trust-recovery-peer",
                "provision-manifest",
                "retire",
                "confirm-retirement",
                "dismiss-retirement",
            ];
            Ok(json!({
                "version": 1,
                "management_version": harmion_protocol::management::VERSION,
                "management_subscriptions": true,
                "management_progress": true,
                "management_cancel": true,
                "save_batch_v1": true,
                "query": true,
                "search": true,
                "interpreter": true,
                "interpreter_contract_version": harmion_protocol::interpreter::CONTRACT_VERSION,
                "query_max_page_items": harmion_protocol::query::MAX_QUERY_PAGE_ITEMS,
                "query_ttl_seconds": harmion_node::query::QUERY_TTL_MICROS / 1_000_000,
                "query_max_active": harmion_node::query::MAX_ACTIVE_QUERIES,
                "search_max_page_items": harmion_protocol::search::MAX_SEARCH_PAGE_ITEMS,
                "search_ttl_seconds": harmion_node::search::SEARCH_TTL_MICROS / 1_000_000,
                "search_max_active": harmion_node::search::MAX_ACTIVE_SEARCHES,
                "search_max_results": harmion_node::search::MAX_SEARCH_RESULTS,
                "search_max_fields": harmion_protocol::search::MAX_SEARCH_FIELDS,
                "search_max_terms": harmion_protocol::search::MAX_SEARCH_TERMS,
                "search_max_text_bytes": harmion_protocol::search::MAX_SEARCH_TEXT_BYTES,
                "methods": methods,
            }))
        }
        "permissions" if body.is_empty() => Ok(json!(GrantSpec::from(Grants::administrator()))),
        "owner-status" => {
            if !body.is_empty() {
                return Err(invalid());
            }
            let status = store.run(|s| s.transaction(|tx| owner::status(tx))).await?;
            Ok(json!(status))
        }
        "owner-challenge" => {
            let request: ChallengeRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let challenge_id = SystemHost.random_bytes()?;
            let now = SystemHost.now_micros();
            let challenge = store
                .run(move |s| {
                    s.transaction(|tx| {
                        owner::challenge(tx, Actor::Owner, request, challenge_id, now)
                    })
                })
                .await?;
            Ok(json!(challenge))
        }
        "owner-enroll" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Request {
                public_key: String,
                #[serde(default)]
                label: String,
            }
            let request: Request = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let id = SystemHost.random_bytes()?;
            let recovery = SystemHost.random_bytes()?;
            let now = SystemHost.now_micros();
            let outcome = store
                .run(move |s| {
                    s.transaction(|tx| {
                        if tx.owner_credentials()?.is_empty() {
                            if !owner::allows_management_bootstrap(tx)? {
                                return Err(harmion_node::Error::OwnerAssertionRequired);
                            }
                            let enrolled = owner::enroll_initial(
                                tx,
                                &request.public_key,
                                &request.label,
                                &recovery,
                                id,
                                now,
                            )?;
                            return Ok(json!({
                                "enrolled": true,
                                "credential": hex(&enrolled.id),
                                "fingerprint": enrolled.fingerprint,
                                "label": enrolled.label,
                                "recovery_code": hex(&recovery),
                            }));
                        }
                        if !owner_authorized {
                            return Err(harmion_node::Error::OwnerAssertionRequired);
                        }
                        let enrolled = owner::enroll(
                            tx,
                            &request.public_key,
                            &request.label,
                            id,
                            "owner",
                            now,
                        )?;
                        Ok(json!({
                            "credential": hex(&enrolled.id),
                            "fingerprint": enrolled.fingerprint,
                            "label": enrolled.label,
                        }))
                    })
                })
                .await?;
            Ok(outcome)
        }
        "owner-revoke" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Request {
                credential: String,
            }
            let request: Request = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let credential_id = unhex::<32>(&request.credential)?;
            let now = SystemHost.now_micros();
            store
                .run(move |s| s.transaction(|tx| owner::revoke(tx, credential_id, "owner", now)))
                .await?;
            Ok(json!({"revoked": true}))
        }
        "owner-recover" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Request {
                recovery_code: String,
                public_key: String,
                #[serde(default)]
                label: String,
            }
            let request: Request = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let recovery_code = unhex::<32>(&request.recovery_code)?;
            let new_recovery_code = SystemHost.random_bytes()?;
            let id = SystemHost.random_bytes()?;
            let now = SystemHost.now_micros();
            let credential = store
                .run(move |s| {
                    s.transaction(|tx| {
                        owner::recover(
                            tx,
                            &recovery_code,
                            &request.public_key,
                            &request.label,
                            &new_recovery_code,
                            id,
                            now,
                        )
                    })
                })
                .await?;
            Ok(json!({
                "credential": hex(&credential.id),
                "fingerprint": credential.fingerprint,
                "label": credential.label,
                "recovery_code": hex(&new_recovery_code),
            }))
        }
        "owner-enforce" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Request {
                enforce: bool,
            }
            let request: Request = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let now = SystemHost.now_micros();
            store
                .run(move |s| {
                    s.transaction(|tx| owner::set_enforce(tx, request.enforce, "owner", now))
                })
                .await?;
            Ok(json!({"enforce": request.enforce}))
        }
        "owner-rotate-recovery" => {
            if !body.is_empty() {
                return Err(invalid());
            }
            let new_recovery_code = SystemHost.random_bytes()?;
            let now = SystemHost.now_micros();
            store
                .run(move |s| {
                    s.transaction(|tx| owner::rotate_recovery(tx, &new_recovery_code, "owner", now))
                })
                .await?;
            Ok(json!({"recovery_code": hex(&new_recovery_code)}))
        }
        "connect-list" | "connect-approve" => {
            return crate::connect::handle_admin(store, operation, body).await;
        }
        "interpreter-list" | "interpreter-describe" | "interpreter-approve" => {
            return store.interpreter.manage(store, operation, body).await;
        }
        "change-grants" => {
            let request: ChangeGrantsRequest =
                serde_json::from_slice(&body).map_err(|_| invalid())?;
            let app = AppId(unhex(&request.app_id)?);
            let grants = Grants::from(request.grants.clone());
            let revoked = request.revoked;
            let expires_at = request
                .expires_at
                .as_deref()
                .map(str::parse::<i64>)
                .transpose()
                .map_err(|_| invalid())?;
            let internal = store
                .run(move |s| {
                    s.transaction(|tx| {
                        Ok(tx
                            .app_by_id(app)?
                            .is_some_and(|app| app.grants.manage_apps || app.grants.manage_nodes))
                    })
                })
                .await?;
            if internal {
                // Startup migration revokes legacy admin apps and clears
                // their grants. Refuse edits while an unmigrated row still
                // carries the retired management marker so it cannot be
                // mutated into an ordinary app.
                return Err(harmion_node::Error::Forbidden.into());
            }
            let grants_for_db = grants.clone();
            store
                .run(move |s| {
                    application::change_grants(
                        s,
                        SystemHost.now_micros(),
                        Actor::Owner,
                        app,
                        grants_for_db,
                        revoked,
                        expires_at,
                    )
                })
                .await?;
            store.notify_app_changed(app, &grants, revoked).await?;
            store.changes.send_replace(());
            Ok(json!({"changed": true}))
        }
        "issue-app" => {
            let request: IssueAppRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let grants = Grants::from(request.grants);
            let expires_at = request.expires_at.parse::<i64>().map_err(|_| invalid())?;
            let (app, secret) = store
                .run(move |s| {
                    application::issue_app(s, &mut SystemHost, Actor::Owner, grants, expires_at)
                })
                .await?;
            Ok(json!({"app_id": hex(&app.0), "credential": hex(secret.expose_bytes())}))
        }
        "sync" => {
            let node = NodeId(id(&body)?);
            let report = crate::sync::sync_once(store, identity, node).await?;
            Ok(json!({
                "uploaded": report.uploaded.to_string(),
                "downloaded": report.downloaded.to_string(),
                "local_high": report.local_high.to_string(),
                "remote_high": report.remote_high.to_string(),
            }))
        }
        "provision-manifest" => {
            let info: PeerRegistration = serde_json::from_slice(&body).map_err(|_| invalid())?;
            if info.version != 4 {
                return Err(invalid());
            }
            let PeerBinding::SignedHttps { origin } = info.binding else {
                return Err(invalid());
            };
            let signing_key: [u8; 32] = unhex(info.signing_key.as_deref().ok_or_else(invalid)?)?;
            harmion_node::identity::validate_signing_key(&signing_key).map_err(|_| invalid())?;
            let member = harmion_protocol::membership::Member {
                node: NodeId(unhex(&info.node_id)?),
                signing_key,
                binding: harmion_protocol::membership::Binding::SignedHttps(signing_key),
                endpoint: origin,
            };
            let cluster = ClusterId(unhex(&info.cluster_id)?);
            let manifest = store
                .run(move |s| {
                    provisioning::export_manifest(
                        s,
                        Actor::Owner,
                        SystemHost.now_micros(),
                        cluster,
                        member,
                    )
                })
                .await?;
            Ok(manifest_json(&manifest))
        }
        "approve" | "trust-recovery-peer" | "join" | "join-recovery" => {
            return membership_operation(context, operation, body).await;
        }
        "retire" | "confirm-retirement" | "dismiss-retirement" => {
            let signer = identity.membership_signer.clone();
            let node_id = id(&body)?;
            let operation = operation.to_owned();
            let resolve = operation != "retire";
            let changes = store.changes.clone();
            store
                .run(move |s| {
                    let mut host = SystemHost;
                    if operation == "retire" {
                        if let Some(signer) = signer {
                            membership_state::retire(
                                s,
                                host.now_micros(),
                                Actor::Owner,
                                &signer,
                                NodeId(node_id),
                                host.random_bytes()?,
                            )?;
                        } else {
                            membership::retire(
                                s,
                                host.now_micros(),
                                Actor::Owner,
                                NodeId(node_id),
                            )?;
                        }
                        Ok(json!({"retired": true}))
                    } else {
                        let signer = signer.ok_or(harmion_node::Error::InvalidRequest)?;
                        let confirm = operation == "confirm-retirement";
                        membership_state::resolve_retirement(
                            s,
                            host.now_micros(),
                            Actor::Owner,
                            &signer,
                            node_id,
                            confirm,
                            host.random_bytes()?,
                        )?;
                        Ok(json!({"resolved": true, "retired": confirm}))
                    }
                })
                .await?;
            changes.send_replace(());
            if resolve {
                Ok(json!({"resolved": true}))
            } else {
                Ok(json!({"retired": true}))
            }
        }
        "members" => {
            if !body.is_empty() {
                return Err(invalid());
            }
            let now = SystemHost.now_micros();
            let state = store
                .run(move |s| membership_state::inspect(s, Actor::Owner, now))
                .await?;
            let nodes: Vec<_> = state
                .nodes
                .into_iter()
                .map(|(node, status)| {
                    let state = match status {
                        membership_state::Status::Active(_) => "active",
                        membership_state::Status::Retired => "retired",
                        membership_state::Status::Conflict => "conflict",
                        membership_state::Status::Unconfirmed => "unconfirmed",
                    };
                    json!({"node_id": hex(&node.0), "state": state})
                })
                .collect();
            let pending: Vec<_> = state
                .pending_retirements
                .iter()
                .map(|(id, (issuer, target))| {
                    json!({
                        "certificate_id": hex(id),
                        "issuer": hex(&issuer.0),
                        "target": hex(&target.0),
                    })
                })
                .collect();
            Ok(json!({
                "members": nodes,
                "confirmed_certificates": state.confirmed.len(),
                "pending_retirements": pending,
            }))
        }
        "apps" => {
            let now = SystemHost.now_micros();
            let apps = store
                .run(move |s| application::list_apps(s, Actor::Owner, now))
                .await?;
            let mut output = Vec::with_capacity(apps.len());
            for app in apps {
                let client = store
                    .run(move |s| s.transaction(|tx| tx.oauth_client(app.id)))
                    .await?;
                // Only legacy rows (or test seeding) can carry the retired
                // management flags; a started daemon has migrated them away.
                let internal = app.grants.manage_apps || app.grants.manage_nodes;
                output.push(json!({
                    "app_id": hex(&app.id.0),
                    "expires_at": app.expires_at.to_string(),
                    "revoked": app.revoked,
                    "grants": harmion_protocol::GrantSpec::from(app.grants.clone()),
                    "name": client.as_ref().map(|c| c.name.clone()),
                    "internal": internal,
                }));
            }
            Ok(json!({"apps": output}))
        }
        "metrics" if body.is_empty() => {
            let now = SystemHost.now_micros();
            let metrics = store
                .run(move |s| application::metrics(s, Actor::Owner, now))
                .await?;
            Ok(json!(metrics))
        }
        "sync-status" => {
            let update = if body.is_empty() {
                None
            } else {
                Some(harmion_domain::UpdateId(id(&body)?))
            };
            let now = SystemHost.now_micros();
            let status = store
                .run(move |s| sync_status::get(s, Actor::Owner, now, update))
                .await?;
            Ok(json!(status))
        }
        "get" => {
            let content = ContentId(id(&body)?);
            let view = store
                .run(move |s| {
                    application::get_with_tokens(
                        s,
                        &mut SystemHost,
                        Actor::Owner,
                        content,
                        true,
                        TokenFormat::V1,
                    )
                })
                .await?;
            Ok(read_view_json(&view, true))
        }
        "query" => {
            use harmion_protocol::query::QueryRequest;
            let request = harmion_protocol::query::decode_request(&body)?;
            let page = store
                .run(move |s| {
                    let mut host = SystemHost;
                    match request {
                        QueryRequest::Start { condition, limit } => harmion_node::query::start(
                            s,
                            &mut host,
                            Actor::Owner,
                            &condition,
                            limit,
                            true,
                            TokenFormat::V1,
                        ),
                        QueryRequest::Next { cursor, limit } => harmion_node::query::next(
                            s,
                            &mut host,
                            Actor::Owner,
                            cursor,
                            limit,
                            true,
                            TokenFormat::V1,
                        ),
                    }
                })
                .await?;
            let items: Vec<_> = page
                .items
                .iter()
                .map(|item| read_view_json(item, true))
                .collect();
            Ok(json!({"items": items, "next": page.next.map(|cursor| hex(&cursor.0))}))
        }
        "search" => {
            use harmion_protocol::search::{
                SearchCoverage, SearchPage, SearchRequest, SearchSemanticState, SearchSource,
                decode_request, page_json,
            };
            let request = decode_request(&body)?;
            let sessions = context.searches.clone();
            let page = store
                .run(move |s| {
                    let mut host = SystemHost;
                    match request {
                        SearchRequest::Start {
                            text,
                            fields,
                            condition,
                            limit,
                        } => harmion_node::search::start(
                            &sessions,
                            s,
                            &mut host,
                            Actor::Owner,
                            &text,
                            fields.as_deref(),
                            &condition,
                            limit,
                        ),
                        SearchRequest::Next { cursor, limit } => harmion_node::search::next(
                            &sessions,
                            s,
                            &mut host,
                            Actor::Owner,
                            cursor,
                            limit,
                        ),
                    }
                })
                .await?;
            Ok(page_json(&SearchPage {
                items: page.items,
                next: page.next,
                source: SearchSource::Node,
                coverage: SearchCoverage::All,
                semantic: SearchSemanticState::Unavailable,
            }))
        }
        "conflicts" => {
            let content = ContentId(id(&body)?);
            let view = store
                .run(move |s| {
                    application::get_conflicts_with_format(
                        s,
                        &mut SystemHost,
                        Actor::Owner,
                        content,
                        TokenFormat::V1,
                    )
                })
                .await?;
            Ok(conflict_view_json(&view))
        }
        "inspect" => {
            let content = ContentId(id(&body)?);
            let view = store
                .run(move |s| {
                    application::inspect_with_format(
                        s,
                        &mut SystemHost,
                        Actor::Owner,
                        content,
                        TokenFormat::V1,
                    )
                })
                .await?;
            Ok(conflict_view_json(&view))
        }
        "merge-input" => {
            let request = harmion_protocol::resolution::MergeInputRequest::decode(&body)?;
            return serde_json::to_value(merge_input_owner(context, request).await?)
                .map_err(|_| invalid());
        }
        "merge-plan" => {
            let request = harmion_protocol::resolution::MergeInputRequest::decode(&body)?;
            return merge_plan_owner(context, request).await;
        }
        "original-open" => {
            let content = ContentId(id(&body)?);
            let now = SystemHost.now_micros();
            let bytes = store
                .run(move |s| attachments::open(s, Actor::Owner, now, content))
                .await?;
            Ok(json!({
                "size": bytes.len(),
                "data": harmion_protocol::management::encode_bytes(&bytes),
            }))
        }
        "original-prepare" => {
            let descriptor = store
                .run(move |s| attachments::prepare_image(s, &mut SystemHost, Actor::Owner, &body))
                .await?;
            Ok(json!({"descriptor": hex(&descriptor)}))
        }
        "original-commit" => {
            let (result, inserted) = store
                .run(move |s| {
                    attachments::commit(s, &mut SystemHost, Actor::Owner, &body, TokenFormat::V1)
                })
                .await?;
            if inserted {
                store.local_save_notified().await;
                store.changes.send_replace(());
            }
            Ok(save_result_json(&result))
        }
        "save" => {
            let request = decode_save_request(&body)?;
            let (result, inserted) = store
                .run(move |s| {
                    application::save_with_outcome_format(
                        s,
                        &mut SystemHost,
                        Actor::Owner,
                        &request,
                        TokenFormat::V1,
                    )
                })
                .await?;
            if inserted {
                store.local_save.notify_one();
                store.changes.send_replace(());
            }
            Ok(save_result_json(&result))
        }
        "save-batch" => {
            let (results, inserted) = store
                .run(move |s| {
                    application::save_batch(
                        s,
                        &mut SystemHost,
                        Actor::Owner,
                        &body,
                        TokenFormat::V1,
                    )
                })
                .await?;
            if inserted {
                store.local_save.notify_one();
                store.changes.send_replace(());
            }
            Ok(json!({"saved": true, "results": results}))
        }
        "export" => Err(invalid()),
        _ => Err(invalid()),
    }
}

async fn merge_input_owner<S: Store + Send + 'static>(
    context: &Context<S>,
    request: harmion_protocol::resolution::MergeInputRequest,
) -> Result<harmion_protocol::resolution::MergeInput, Error> {
    let now = SystemHost.now_micros();
    context
        .store
        .run(move |s| application::merge_input(s, Actor::Owner, now, request))
        .await
}

async fn merge_plan_owner<S: Store + Send + 'static>(
    context: &Context<S>,
    request: harmion_protocol::resolution::MergeInputRequest,
) -> Result<Json, Error> {
    use harmion_protocol::resolution::{MergeInput, MergeInputRequest, MergePart, MergePlan};
    if !matches!(request.part, MergePart::Base(_)) {
        return Err(invalid());
    }
    let (base_version, base) = match merge_input_owner(context, request.clone()).await? {
        MergeInput::Body { version, text } => (version, text),
        MergeInput::ChooseBase { versions } => {
            return serde_json::to_value(MergePlan::ChooseBase { versions }).map_err(|_| invalid());
        }
        MergeInput::NoBase => {
            return serde_json::to_value(MergePlan::NoBase).map_err(|_| invalid());
        }
    };
    let left_request = MergeInputRequest {
        part: MergePart::Left,
        ..request.clone()
    };
    let right_request = MergeInputRequest {
        part: MergePart::Right,
        ..request
    };
    let (left, right) = tokio::try_join!(
        merge_input_owner(context, left_request),
        merge_input_owner(context, right_request),
    )?;
    let (MergeInput::Body { text: left, .. }, MergeInput::Body { text: right, .. }) = (left, right)
    else {
        return Err(invalid());
    };
    let (text, has_conflicts) = match diffy::merge(&base, &left, &right) {
        Ok(text) => (text, false),
        Err(text) => (text, true),
    };
    serde_json::to_value(MergePlan::Proposed {
        base_version,
        text,
        has_conflicts,
    })
    .map_err(|_| invalid())
}

async fn membership_operation<S: Store + Send + 'static>(
    context: &Context<S>,
    operation: &str,
    body: Vec<u8>,
) -> Result<Json, Error> {
    let store = &context.store;
    let identity = context.identity.as_ref();
    let registration = context.registration.clone();
    let info: PeerRegistration = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let has_signer = identity.membership_signer.is_some();
    let supported = match &info.binding {
        PeerBinding::SignedHttps { .. } => {
            info.version == 4 && has_signer && info.signing_key.is_some()
        }
        _ => info.version == if has_signer { 3 } else { 2 },
    };
    if !supported {
        return Err(invalid());
    }
    let signing_key: Option<[u8; 32]> = info.signing_key.as_deref().map(unhex::<32>).transpose()?;
    if let Some(key) = signing_key {
        harmion_node::identity::validate_signing_key(&key).map_err(|_| invalid())?;
    }
    let (key, endpoint) = match info.binding {
        PeerBinding::Https {
            certificate,
            endpoint,
        } => (
            membership::PeerKey::TlsCertificate(unhex_bytes(
                &certificate,
                membership::MAX_CERTIFICATE_BYTES,
            )?),
            endpoint,
        ),
        PeerBinding::Iroh {
            endpoint_id,
            relay_url,
        } => (
            membership::PeerKey::Iroh(unhex(&endpoint_id)?),
            relay_url.unwrap_or_default(),
        ),
        PeerBinding::SignedHttps { origin } => (
            membership::PeerKey::SignedHttps(signing_key.ok_or_else(invalid)?),
            origin,
        ),
    };
    let peer = membership::Peer {
        node: NodeId(unhex(&info.node_id)?),
        key,
        endpoint,
        retired: false,
    };
    if let Some(signer) = identity.membership_signer.clone() {
        peer::validate_binding(&peer)?;
        let member = harmion_protocol::membership::Member {
            node: peer.node,
            signing_key: signing_key.ok_or_else(invalid)?,
            binding: match peer.key {
                membership::PeerKey::TlsCertificate(bytes) => {
                    harmion_protocol::membership::Binding::Https(bytes)
                }
                membership::PeerKey::Iroh(key) => harmion_protocol::membership::Binding::Iroh(key),
                membership::PeerKey::SignedHttps(key) => {
                    harmion_protocol::membership::Binding::SignedHttps(key)
                }
            },
            endpoint: peer.endpoint,
        };
        let cluster = ClusterId(unhex(&info.cluster_id)?);
        if operation == "join" || operation == "join-recovery" {
            let root = harmion_protocol::membership::Certificate::from_bytes(&unhex_bytes(
                info.cluster_root.as_deref().ok_or_else(invalid)?,
                harmion_protocol::membership::MAX_CERTIFICATE_BYTES,
            )?)?;
            let root_hex = hex(root.bytes());
            let recovery = operation == "join-recovery";
            store
                .run(move |s| {
                    membership_state::join(
                        s,
                        SystemHost.now_micros(),
                        Actor::Owner,
                        cluster,
                        member,
                        root,
                        recovery,
                    )
                })
                .await?;
            let mut registration = registration;
            registration.cluster_root = Some(root_hex);
            return Ok(json!(registration));
        }
        let recovery = operation == "trust-recovery-peer";
        store
            .run(move |s| {
                if recovery {
                    membership_state::trust_recovery_peer(
                        s,
                        SystemHost.now_micros(),
                        Actor::Owner,
                        &signer,
                        cluster,
                        member,
                        SystemHost.random_bytes()?,
                    )
                } else {
                    membership_state::approve(
                        s,
                        SystemHost.now_micros(),
                        Actor::Owner,
                        &signer,
                        cluster,
                        member,
                        SystemHost.random_bytes()?,
                    )
                }
            })
            .await?;
        return Ok(if recovery {
            json!({"trusted_locally": true, "requires_owner_verification_on_each_affected_node": true})
        } else {
            json!({"approved": true})
        });
    }
    if operation != "approve" {
        return Err(invalid());
    }
    peer::approve(
        store,
        Actor::Owner,
        SystemHost.now_micros(),
        ClusterId(unhex(&info.cluster_id)?),
        peer,
    )
    .await?;
    Ok(json!({"approved": true}))
}
