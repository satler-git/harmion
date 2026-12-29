//! Local application operations. Every entry point authenticates and reads current
//! grants inside its storage transaction; tokens never grant read or write access.
use crate::{
    Error,
    access::{App, Credential, Grants, authenticate, validate_grants},
    storage::{Store, Transaction, read_content_graph},
};
use harmion_domain::*;
use harmion_protocol::{AppId, Command, EditToken, Record, SaveRequest, encode_save_request};
use harmion_protocol::{
    hex,
    resolution::{MergeInput, MergeInputRequest, MergePart},
};
use std::collections::{BTreeMap, BTreeSet};

/// Host-provided entropy and UTC clock; neither is inferred from untrusted requests.
pub trait Host {
    fn random_bytes(&mut self) -> Result<[u8; 32], Error>;
    fn now_micros(&self) -> i64;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenPurpose {
    Edit,
    Resolve,
    Manage,
}

pub use harmion_protocol::TokenFormat;

/// Refuse to materialize an unbounded Content history for one get/save. The
/// normal read view is capped at `MAX_APP_RESPONSE_BYTES`, so reading far more
/// than this only enables resource exhaustion.
pub const MAX_CONTENT_HISTORY_BYTES: u64 = 64 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenState {
    pub content_id: ContentId,
    pub basis: BTreeSet<UpdateId>,
    pub purpose: TokenPurpose,
    /// Creation wall time in microseconds; zero marks rows that predate the
    /// retention policy and are kept.
    pub created_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestResult {
    pub request: Vec<u8>,
    pub update_id: UpdateId,
    pub snapshot_token: EditToken,
    pub return_view: bool,
    pub created_at: i64,
}

pub use harmion_protocol::{ConflictView, ReadView, SaveResult};

pub(crate) fn view(snapshot: &ContentSnapshot, token: EditToken, grants: &Grants) -> ReadView {
    ReadView {
        content: snapshot.content.clone(),
        edit_token: token,
        created_at: snapshot.created_at,
        updated_at: snapshot.updated_at,
        body_update_id: snapshot
            .fields
            .get(&Field::Body)
            .map(|state| state.selected),
        conflicts: snapshot
            .fields
            .iter()
            .filter(|(field, state)| {
                state.is_conflicted()
                    && (!matches!(field, Field::Kind(_)) || grants.is_administrator())
            })
            .map(|(field, _)| field.clone())
            .collect(),
        deletion_conflict: snapshot.life == Life::Conflict,
    }
}

pub(crate) fn mint_token(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    snapshot: &ContentSnapshot,
    purpose: TokenPurpose,
    format: TokenFormat,
) -> Result<EditToken, Error> {
    if format == TokenFormat::V2 && snapshot.basis.len() <= crate::edit_token::MAX_BASIS {
        return crate::edit_token::mint(
            &tx.edit_token_key()?,
            snapshot.content.id,
            purpose,
            &snapshot.basis,
            host.now_micros(),
            host.random_bytes()?,
        );
    }
    // A basis too large for a V2 token falls back to the stored form rather
    // than failing the read.
    let token = EditToken(host.random_bytes()?.to_vec());
    tx.insert_token(
        token.clone(),
        &TokenState {
            content_id: snapshot.content.id,
            basis: snapshot.basis.clone(),
            purpose,
            created_at: host.now_micros(),
        },
    )?;
    Ok(token)
}

/// Test-only seeding helper for an administrator App API credential.
///
/// Production initialization no longer creates a bootstrap admin app or an
/// `admin.secret` file; nodes start with no App API credentials and the owner
/// uses the management plane instead. Integration tests still need an ordinary
/// app principal with administrator grants to exercise App API behavior, so
/// this helper is kept out of documentation (`#[doc(hidden)]`) and must never
/// be called by production binaries. Revoked or expired apps still count, so
/// deleting grants cannot re-enable one-time seeding.
#[doc(hidden)]
pub fn seed_test_app(
    store: &mut impl Store,
    host: &mut impl Host,
    expires_at: i64,
) -> Result<(AppId, Credential), Error> {
    store.transaction(|tx| {
        if tx.has_apps()? {
            return Err(Error::AlreadyBootstrapped);
        }
        insert_app(tx, host, Grants::administrator(), expires_at)
    })
}

/// Retire App API credentials created by the former bootstrap-admin path.
///
/// Runs as one storage transaction. Every persisted app row except the
/// reserved owner-principal placeholder whose grants carry the full
/// administrator capability is invalidated:
///
/// - the row is marked `revoked` and its grants are reset to empty, so the
///   credential cannot authenticate directly, through OAuth, or as an
///   interpreter provider;
/// - its OAuth families and codes are revoked when it has an OAuth client;
/// - its interpreter providers are reconciled against the cleared grants.
///
/// Ordinary apps, Content, owner credentials, owner policy/enforcement, audit
/// entries and membership are untouched. A row that has been cleaned up no
/// longer matches, so repeated runs are idempotent and return zero. Storage
/// errors roll the transaction back and are returned to the caller, which must
/// fail closed instead of starting the node. Returns the number of app
/// credentials revoked.
pub fn revoke_legacy_admin_apps(store: &mut impl Store) -> Result<usize, Error> {
    store.transaction(|tx| {
        let mut revoked = 0;
        for mut app in tx.apps()? {
            if app.id == crate::access::OWNER_APP_ID || !app.grants.is_administrator() {
                continue;
            }
            app.revoked = true;
            app.grants = Grants::default();
            tx.update_app(&app)?;
            if tx.oauth_client(app.id)?.is_some() {
                tx.revoke_oauth_app(app.id)?;
            }
            crate::interpreter::registry::reconcile_grants(tx, app.id, &app.grants, true)?;
            revoked += 1;
        }
        Ok(revoked)
    })
}
fn insert_app(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    grants: Grants,
    expires_at: i64,
) -> Result<(AppId, Credential), Error> {
    if expires_at <= host.now_micros() {
        return Err(Error::InvalidRequest);
    }
    let id = AppId(host.random_bytes()?);
    let credential = Credential::from_bytes(host.random_bytes()?);
    tx.insert_app(&App {
        id,
        verifier: credential.verifier(),
        expires_at,
        revoked: false,
        grants,
    })?;
    Ok((id, credential))
}
pub fn issue_app(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    grants: Grants,
    expires_at: i64,
) -> Result<(AppId, Credential), Error> {
    validate_grants(&grants)?;
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        insert_app(tx, host, grants, expires_at)
    })
}
/// Update an app's grants. Returns session detach targets for registrations
/// narrowed or superseded by the change (contract §2.6).
pub fn change_grants(
    store: &mut impl Store,
    now: i64,
    actor: impl Into<crate::access::Actor>,
    id: AppId,
    grants: Grants,
    revoked: bool,
    expires_at: Option<i64>,
) -> Result<Vec<crate::interpreter::DetachTarget>, Error> {
    validate_grants(&grants)?;
    if let Some(expires) = expires_at {
        const MAX_TTL_MICROS: i64 = 10 * 365 * 24 * 60 * 60 * 1_000_000;
        if expires <= now || expires > now.saturating_add(MAX_TTL_MICROS) {
            return Err(Error::InvalidRequest);
        }
    }
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        let mut app = tx.app_by_id(id)?.ok_or(Error::NotFound)?;
        if app.grants == grants && app.revoked == revoked && expires_at.is_none() {
            return Ok(Vec::new());
        }
        if tx.oauth_client(app.id)?.is_some() {
            crate::oauth::restrict_grant_update(&app.grants, &grants)?;
            if revoked {
                tx.revoke_oauth_app(app.id)?;
            }
        }
        app.grants = grants;
        app.revoked = revoked;
        if let Some(expires) = expires_at {
            app.expires_at = expires;
        }
        tx.update_app(&app)?;
        crate::interpreter::registry::reconcile_grants(tx, app.id, &app.grants, app.revoked)
    })
}

pub struct RevokeSelfOutcome {
    pub app: AppId,
    /// Active Provider registrations superseded by this revocation.
    pub detached: Vec<crate::interpreter::DetachTarget>,
}

/// Let a non-administrator app revoke its own grant and OAuth family. The
/// owner-management credential must not use this to lock itself out. Active
/// Provider registrations become `superseded` without creating tombstones.
pub fn revoke_self(
    store: &mut impl Store,
    now: i64,
    actor: impl Into<crate::access::Actor>,
) -> Result<RevokeSelfOutcome, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        if principal.owner || principal.app.grants.is_administrator() {
            return Err(Error::Forbidden);
        }
        let mut app = tx.app_by_id(principal.app.id)?.ok_or(Error::NotFound)?;
        if app.revoked {
            return Ok(RevokeSelfOutcome {
                app: app.id,
                detached: Vec::new(),
            });
        }
        tx.revoke_oauth_app(app.id)?;
        app.revoked = true;
        app.grants = Grants::default();
        tx.update_app(&app)?;
        let detached =
            crate::interpreter::registry::reconcile_grants(tx, app.id, &app.grants, true)?;
        Ok(RevokeSelfOutcome {
            app: app.id,
            detached,
        })
    })
}

pub fn get(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
) -> Result<ReadView, Error> {
    get_with_tokens(store, host, actor, id, true, TokenFormat::V1)
}

/// `edit_tokens = false` serves a display-only view without minting a token.
pub fn get_with_tokens(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
    edit_tokens: bool,
    format: TokenFormat,
) -> Result<ReadView, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        let grants = &principal.app.grants;
        // Cheap checks before materializing the whole history: an app without
        // Read cannot learn anything from it, and an oversized history is
        // rejected before it is allocated.
        if grants.read.is_none() {
            return Err(Error::NotFound);
        }
        if tx.content_history_bytes(id)? > MAX_CONTENT_HISTORY_BYTES {
            return Err(Error::ResponseTooLarge);
        }
        let snapshot = read_content_graph(tx, id)?
            .snapshot(id)
            .ok_or(Error::NotFound)?;
        if !grants.can_read_snapshot(&snapshot) {
            return Err(Error::NotFound);
        }
        // The protocol preflight uses a 32-byte token placeholder; adjust the
        // budget so the negotiated token length is accounted before minting.
        let token_hex = if edit_tokens {
            2 * crate::edit_token::token_bytes(format, snapshot.basis.len())
        } else {
            0
        };
        let limit =
            harmion_protocol::MAX_APP_RESPONSE_BYTES.saturating_sub(token_hex.saturating_sub(64));
        harmion_protocol::snapshot_read_view_size(&snapshot, grants.is_administrator(), limit)
            .ok_or(Error::ResponseTooLarge)?;
        let token = if edit_tokens {
            mint_token(tx, host, &snapshot, TokenPurpose::Edit, format)?
        } else {
            EditToken::none()
        };
        Ok(view(&snapshot, token, &principal.app.grants))
    })
}

pub fn get_conflicts(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
) -> Result<ConflictView, Error> {
    get_conflicts_with_format(store, host, actor, id, TokenFormat::V1)
}

pub fn get_conflicts_with_format(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
    format: TokenFormat,
) -> Result<ConflictView, Error> {
    read_conflicts(store, host, actor, id, false, format)
}
/// Owner management tool can inspect deleted contents and obtain a restore token.
pub fn inspect(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
) -> Result<ConflictView, Error> {
    inspect_with_format(store, host, actor, id, TokenFormat::V1)
}

pub fn inspect_with_format(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
    format: TokenFormat,
) -> Result<ConflictView, Error> {
    read_conflicts(store, host, actor, id, true, format)
}

pub fn metrics(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
) -> Result<harmion_protocol::metrics::NodeMetrics, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        if !authenticate(tx, actor, now)?.owner {
            return Err(Error::Forbidden);
        }
        tx.node_metrics(now)
    })
}
fn read_conflicts(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    id: ContentId,
    management: bool,
    format: TokenFormat,
) -> Result<ConflictView, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        let grants = &principal.app.grants;
        if management && !principal.owner {
            return Err(Error::Forbidden);
        }
        let snapshot = read_content_graph(tx, id)?
            .snapshot(id)
            .ok_or(Error::NotFound)?;
        if !grants.can_read(&snapshot.content) || (!management && snapshot.life == Life::Deleted) {
            return Err(Error::NotFound);
        }
        let token_hex = 2 * crate::edit_token::token_bytes(format, snapshot.basis.len());
        let limit =
            harmion_protocol::MAX_APP_RESPONSE_BYTES.saturating_sub(token_hex.saturating_sub(64));
        harmion_protocol::snapshot_conflict_view_size(&snapshot, grants.is_administrator(), limit)
            .ok_or(Error::ResponseTooLarge)?;
        let purpose = if management {
            TokenPurpose::Manage
        } else {
            TokenPurpose::Resolve
        };
        let token = mint_token(tx, host, &snapshot, purpose, format)?;
        Ok(ConflictView {
            view: view(&snapshot, token, grants),
            deleted: snapshot.life == Life::Deleted,
            candidates: snapshot
                .fields
                .iter()
                .filter(|(field, _)| !matches!(field, Field::Kind(_)) || grants.is_administrator())
                .map(|(field, state)| (field.clone(), state.candidates.clone()))
                .collect(),
        })
    })
}

pub(crate) fn token_identity(
    tx: &mut dyn Transaction,
    token: &EditToken,
    now: i64,
) -> Result<(TokenPurpose, ContentId, BTreeSet<UpdateId>), Error> {
    if token.as_bytes().len() != 32 {
        let (content, purpose, basis) = crate::edit_token::open(&tx.edit_token_key()?, token, now)?
            .ok_or(Error::TokenExpired)?;
        return Ok((purpose, content, basis));
    }
    let state = tx.token(token)?.ok_or(Error::TokenExpired)?;
    Ok((state.purpose, state.content_id, state.basis))
}

fn token_snapshot(
    tx: &mut dyn Transaction,
    graph: &Graph,
    token: &EditToken,
    content: ContentId,
    now: i64,
) -> Result<(TokenPurpose, ContentSnapshot), Error> {
    let (purpose, token_content, basis) = token_identity(tx, token, now)?;
    if token_content != content {
        return Err(Error::InvalidToken);
    }
    Ok((purpose, graph.snapshot_at(content, &basis)?))
}

fn candidate_value<'a>(
    snapshot: &'a ContentSnapshot,
    field: &Field,
    version: UpdateId,
) -> Option<&'a Value> {
    let state = snapshot.fields.get(field)?;
    state
        .candidates
        .iter()
        .find(|candidate| candidate.versions.contains(&version))
        .map(|candidate| &candidate.value)
}

/// Historical bodies are available only to the owner for two body versions in
/// the fixed management snapshot. Concurrent arrivals cannot change the pair.
pub fn merge_input(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
    request: MergeInputRequest,
) -> Result<MergeInput, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        if !authenticate(tx, actor, now)?.owner {
            return Err(Error::Forbidden);
        }
        let graph = read_content_graph(tx, request.content)?;
        let (purpose, snapshot) = token_snapshot(tx, &graph, &request.token, request.content, now)?;
        if purpose != TokenPurpose::Manage {
            return Err(Error::InvalidToken);
        }
        let body = snapshot.fields.get(&Field::Body).ok_or(Error::CorruptLog)?;
        let is_candidate = |version| {
            body.candidates
                .iter()
                .any(|c| c.versions.contains(&version))
        };
        if request.left == request.right
            || !is_candidate(request.left)
            || !is_candidate(request.right)
        {
            return Err(Error::InvalidRequest);
        }
        let version = match request.part {
            MergePart::Left => request.left,
            MergePart::Right => request.right,
            MergePart::Base(selected) => {
                let bases = graph.common_body_versions(request.left, request.right)?;
                match selected {
                    Some(version) if bases.contains(&version) => version,
                    Some(_) => return Err(Error::InvalidRequest),
                    None if bases.is_empty() => return Ok(MergeInput::NoBase),
                    None if bases.len() == 1 => *bases.first().expect("one base"),
                    None => {
                        return Ok(MergeInput::ChooseBase {
                            versions: bases.into_iter().map(|version| hex(&version.0)).collect(),
                        });
                    }
                }
            }
        };
        let Some(Value::Body(text)) = graph
            .update(version)
            .and_then(|update| update.changes.get(&Field::Body))
            .map(|change| &change.value)
        else {
            return Err(Error::CorruptLog);
        };
        Ok(MergeInput::Body {
            version: hex(&version.0),
            text: text.clone(),
        })
    })
}

fn save_response(
    tx: &mut dyn Transaction,
    graph: &Graph,
    result: &RequestResult,
    content: ContentId,
    grants: &Grants,
    now: i64,
) -> Result<SaveResult, Error> {
    let (_, saved) = token_snapshot(tx, graph, &result.snapshot_token, content, now)?;
    let current = graph.snapshot(content).ok_or(Error::NotFound)?;
    let readable = result.return_view
        && saved.life != Life::Deleted
        && current.life != Life::Deleted
        && grants.can_read(&saved.content)
        && grants.can_read(&current.content);
    let view = readable.then(|| self::view(&saved, result.snapshot_token.clone(), grants));
    Ok(SaveResult {
        update_id: result.update_id,
        edit_token: result.snapshot_token.clone(),
        created_at: saved.created_at,
        updated_at: saved.updated_at,
        conflicts: view
            .as_ref()
            .map(|view| view.conflicts.clone())
            .unwrap_or_default(),
        deletion_conflict: view.as_ref().is_some_and(|view| view.deletion_conflict),
        view,
        view_error: None,
        conflicts_omitted: false,
    })
}

pub fn save(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    request: &SaveRequest,
) -> Result<SaveResult, Error> {
    save_with_outcome(store, host, actor, request).map(|(result, _)| result)
}

/// Returns the receipt and whether the transaction committed a new update.
pub fn save_with_outcome(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    request: &SaveRequest,
) -> Result<(SaveResult, bool), Error> {
    save_with_outcome_format(store, host, actor, request, TokenFormat::V1)
}

pub fn save_with_outcome_format(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    request: &SaveRequest,
    format: TokenFormat,
) -> Result<(SaveResult, bool), Error> {
    let actor = actor.into();
    store.transaction(|tx| save_in_transaction(tx, host, actor, request, SaveMode::Content, format))
}

pub(crate) enum SaveMode {
    Content,
    /// The page receipt identifies the entire batch, and a new page edit must
    /// leave a conflict-free snapshot, including fields hidden from the caller.
    AttachmentPage([u8; 32]),
}

pub(crate) fn save_in_transaction(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    request: &SaveRequest,
    mode: SaveMode,
    format: TokenFormat,
) -> Result<(SaveResult, bool), Error> {
    let principal = authenticate(tx, actor, host.now_micros())?;
    let grants = &principal.app.grants;
    let (bytes, policy) = match mode {
        SaveMode::Content => (encode_save_request(request)?, ConflictPolicy::Allow),
        SaveMode::AttachmentPage(hash) => (hash.to_vec(), ConflictPolicy::LivePage),
    };
    if let Some(result) = tx.request(principal.app.id, request.request_id)? {
        if result.request != bytes {
            return Err(Error::RequestIdReuse);
        }
        // No new write. Reauthorize response content against both saved and current kinds.
        let graph = read_content_graph(tx, request.content_id)?;
        return Ok((
            save_response(
                tx,
                &graph,
                &result,
                request.content_id,
                grants,
                host.now_micros(),
            )?,
            false,
        ));
    }
    let (graph, result) = write_new(tx, host, grants, request, policy, format, bytes)?;
    tx.insert_request(principal.app.id, request.request_id, &result)?;
    Ok((
        save_response(
            tx,
            &graph,
            &result,
            request.content_id,
            grants,
            host.now_micros(),
        )?,
        true,
    ))
}

enum ConflictPolicy<'a> {
    Allow,
    LivePage,
    Batch(&'a mut u64),
}

fn write_new(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    grants: &Grants,
    request: &SaveRequest,
    mut policy: ConflictPolicy<'_>,
    format: TokenFormat,
    bytes: Vec<u8>,
) -> Result<(Graph, RequestResult), Error> {
    // Only a write-capable app may create a new update. Check before the
    // history is materialized and reject an oversized history up front.
    if grants.write.is_none() {
        return Err(Error::Forbidden);
    }
    let history_bytes = tx.content_history_bytes(request.content_id)?;
    if let ConflictPolicy::Batch(ref mut remaining) = policy {
        **remaining = remaining
            .checked_sub(history_bytes)
            .ok_or(Error::ResponseTooLarge)?;
    }
    if history_bytes > MAX_CONTENT_HISTORY_BYTES {
        return Err(Error::ResponseTooLarge);
    }
    let mut graph = read_content_graph(tx, request.content_id)?;
    let before = graph.snapshot(request.content_id);
    if let Some(snapshot) = &before
        && !grants.can_write(&snapshot.content)
    {
        return Err(Error::Forbidden);
    }
    let fixed = request
        .command
        .token()
        .map(|token| token_snapshot(tx, &graph, token, request.content_id, host.now_micros()))
        .transpose()?;
    let update_id = UpdateId(host.random_bytes()?);
    let mut update = Update {
        format_version: 1,
        cluster_id: tx.identity().cluster,
        content_id: request.content_id,
        root_id: update_id,
        update_id,
        author_node_id: tx.identity().node,
        edited_at: host.now_micros(),
        action: Action::Create,
        basis: BTreeSet::new(),
        changes: BTreeMap::new(),
    };
    if let Some((_, snapshot)) = &fixed {
        update.basis = snapshot.basis.clone();
        update.root_id = graph
            .update(*snapshot.basis.first().ok_or(Error::InvalidToken)?)
            .ok_or(Error::InvalidToken)?
            .root_id;
    }
    match &request.command {
        Command::Create { fields } => {
            if before.is_some() {
                return Err(Error::InvalidRequest);
            }
            update.changes = fields
                .iter()
                .map(|(field, value)| {
                    (
                        field.clone(),
                        Change {
                            value: value.clone(),
                            replaces: BTreeSet::new(),
                        },
                    )
                })
                .collect();
        }
        Command::Edit { fields, .. } => {
            let (purpose, snapshot) = fixed.as_ref().ok_or(Error::InvalidToken)?;
            if !matches!(purpose, TokenPurpose::Edit | TokenPurpose::Manage) {
                return Err(Error::InvalidToken);
            }
            if fields.is_empty() {
                return Err(Error::InvalidRequest);
            }
            update.action = Action::Edit;
            let parents = snapshot.edit_parents();
            for (field, value) in fields {
                if matches!(field, Field::Kind(_))
                    && !grants.is_administrator()
                    && (snapshot
                        .fields
                        .get(field)
                        .is_some_and(FieldState::is_conflicted)
                        || before
                            .as_ref()
                            .and_then(|s| s.fields.get(field))
                            .is_some_and(FieldState::is_conflicted))
                {
                    return Err(Error::Forbidden);
                }
                update.changes.insert(
                    field.clone(),
                    Change {
                        value: value.clone(),
                        replaces: parents.get(field).cloned().unwrap_or_default(),
                    },
                );
            }
        }
        Command::Resolve { .. } | Command::Select { .. } => {
            let (purpose, snapshot) = fixed.as_ref().ok_or(Error::InvalidToken)?;
            if !matches!(purpose, TokenPurpose::Resolve | TokenPurpose::Manage) {
                return Err(Error::InvalidToken);
            }
            let changes = match &request.command {
                Command::Resolve { changes, .. } => changes.clone(),
                Command::Select { selections, .. } => selections
                    .iter()
                    .map(|(field, selection)| {
                        if matches!(field, Field::Kind(_)) && !grants.is_administrator() {
                            return Err(Error::Forbidden);
                        }
                        let value = candidate_value(snapshot, field, selection.version)
                            .filter(|_| selection.replaces.contains(&selection.version))
                            .ok_or(Error::InvalidRequest)?;
                        Ok((
                            field.clone(),
                            Change {
                                value: value.clone(),
                                replaces: selection.replaces.clone(),
                            },
                        ))
                    })
                    .collect::<Result<_, Error>>()?,
                _ => unreachable!(),
            };
            if changes.is_empty() {
                return Err(Error::InvalidRequest);
            }
            for (field, change) in &changes {
                if matches!(field, Field::Kind(_)) && !grants.is_administrator() {
                    return Err(Error::Forbidden);
                }
                let state = snapshot.fields.get(field).ok_or(Error::InvalidRequest)?;
                let allowed: BTreeSet<_> = state
                    .candidates
                    .iter()
                    .flat_map(|c| c.versions.iter().copied())
                    .collect();
                if change.replaces.is_empty() || !change.replaces.is_subset(&allowed) {
                    return Err(Error::InvalidRequest);
                }
            }
            update.action = Action::Edit;
            update.changes = changes;
        }
        Command::Delete { .. } => {
            let (purpose, snapshot) = fixed.as_ref().ok_or(Error::InvalidToken)?;
            // Delete is an ordinary content mutation, so it needs the same token
            // purpose as Edit; a Resolve token must not delete (Low: consistency).
            if !matches!(purpose, TokenPurpose::Edit | TokenPurpose::Manage) {
                return Err(Error::InvalidToken);
            }
            if !grants.is_administrator()
                && (snapshot.life == Life::Conflict
                    || before.as_ref().is_some_and(|s| s.life == Life::Conflict))
            {
                return Err(Error::Forbidden);
            }
            update.action = Action::Delete;
        }
        Command::Keep { .. } | Command::Restore { .. } | Command::RestoreFrom { .. } => {
            let (purpose, snapshot) = fixed.as_ref().ok_or(Error::InvalidToken)?;
            if !grants.is_administrator() {
                return Err(Error::Forbidden);
            }
            if *purpose != TokenPurpose::Manage {
                return Err(Error::InvalidToken);
            }
            match &request.command {
                Command::Restore { fields, .. } => {
                    update.action = Action::Restore;
                    update.changes = graph.restore_changes(&update.basis, fields.clone())?;
                }
                Command::RestoreFrom { body, fields, .. } => {
                    let mut values = BTreeMap::from([(Field::Body, Value::Body(body.clone()))]);
                    for (field, version) in fields {
                        let value = candidate_value(snapshot, field, *version)
                            .ok_or(Error::InvalidRequest)?;
                        values.insert(field.clone(), value.clone());
                    }
                    update.action = Action::Restore;
                    update.changes = graph.restore_changes(&update.basis, values)?;
                }
                _ => update.action = Action::Keep,
            }
        }
    }
    let record = Record::from_update(update)?;
    if tx.accepted_record(update_id)?.is_some() {
        return Err(Error::Domain(harmion_domain::Error::IdMismatch));
    }
    if graph.accept(record.update().clone())? != Acceptance::Inserted {
        return Err(Error::InvalidRequest);
    }
    let after = graph.snapshot(request.content_id).ok_or(Error::NotFound)?;
    if !grants.can_write(&after.content) {
        return Err(Error::Forbidden);
    }
    if matches!(policy, ConflictPolicy::Batch(_))
        && (after.life == Life::Conflict || after.fields.values().any(FieldState::is_conflicted))
    {
        return Err(Error::BatchConflict);
    }
    if matches!(policy, ConflictPolicy::LivePage)
        && (after.life != Life::Live || after.fields.values().any(FieldState::is_conflicted))
    {
        return Err(Error::InvalidRequest);
    }
    tx.append(&record)?;
    tx.put_search_projection(&after)?;
    let format = match TokenFormat::from_token(request.command.token()) {
        TokenFormat::V2 => TokenFormat::V2,
        TokenFormat::V1 => format,
    };
    let token = mint_token(tx, host, &after, TokenPurpose::Edit, format)?;
    let result = RequestResult {
        request: bytes,
        update_id,
        snapshot_token: token,
        return_view: after.life != Life::Deleted && grants.can_read(&after.content),
        created_at: host.now_micros(),
    };
    Ok((graph, result))
}

/// Lists app credentials for the owner management surface. It never exposes
/// verifiers or tokens.
pub fn list_apps(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
) -> Result<Vec<crate::access::App>, Error> {
    let actor = actor.into();
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, now)?;
        if !principal.owner {
            return Err(Error::Forbidden);
        }
        Ok(tx
            .apps()?
            .into_iter()
            .filter(|app| app.id != crate::access::OWNER_APP_ID)
            .collect())
    })
}

/// Compact public result. Its stored representation contains no readable Content.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BatchItemResult {
    pub update_id: String,
    pub edit_token: String,
}

impl std::fmt::Debug for BatchItemResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchItemResult")
            .field("update_id", &self.update_id)
            .finish_non_exhaustive()
    }
}

/// Commit the operations and their single replay receipt in the same transaction.
pub fn save_batch(
    store: &mut impl Store,
    host: &mut impl Host,
    actor: impl Into<crate::access::Actor>,
    body: &[u8],
    format: TokenFormat,
) -> Result<(Vec<BatchItemResult>, bool), Error> {
    let actor = actor.into();
    use sha2::{Digest, Sha256};
    let batch = harmion_protocol::batch::decode_save_batch_indexed(body).map_err(|err| {
        let source = Error::Codec(err.source);
        match err.index {
            Some(index) => Error::BatchOperation {
                index,
                source: Box::new(source),
            },
            None => source,
        }
    })?;
    // HRQ identities begin with HRQ; attachment identities are exactly 32 bytes.
    // Keeping the compact result in this blob charges it to the receipt GC budget.
    let mut identity = b"HBS\0".to_vec();
    identity.extend(Sha256::digest(body));
    store.transaction(|tx| {
        let principal = authenticate(tx, actor, host.now_micros())?;
        if let Some(receipt) = tx.request(principal.app.id, batch.request_id)? {
            let payload = receipt
                .request
                .strip_prefix(identity.as_slice())
                .ok_or(Error::RequestIdReuse)?;
            let items = serde_json::from_slice(payload).map_err(|_| Error::CorruptLog)?;
            return Ok((items, false));
        }
        let mut items = Vec::with_capacity(batch.operations.len());
        let mut first = None;
        let mut history_remaining = MAX_CONTENT_HISTORY_BYTES;
        for (index, op) in batch.operations.into_iter().enumerate() {
            let request = SaveRequest {
                request_id: batch.request_id,
                content_id: op.content_id,
                command: op.command,
            };
            let (_, result) = write_new(
                tx,
                host,
                &principal.app.grants,
                &request,
                ConflictPolicy::Batch(&mut history_remaining),
                format,
                Vec::new(),
            )
            .map_err(|source| match source {
                Error::Storage(_) | Error::Entropy(_) | Error::CorruptLog => source,
                _ => Error::BatchOperation {
                    index,
                    source: Box::new(source),
                },
            })?;
            items.push(BatchItemResult {
                update_id: hex(&result.update_id.0),
                edit_token: hex(&result.snapshot_token.0),
            });
            first.get_or_insert(result);
        }
        let mut receipt = first.ok_or(Error::InvalidRequest)?;
        serde_json::to_writer(&mut identity, &items).map_err(|_| Error::CorruptLog)?;
        receipt.request = identity;
        receipt.return_view = false;
        tx.insert_request(principal.app.id, batch.request_id, &receipt)?;
        Ok((items, true))
    })
}
