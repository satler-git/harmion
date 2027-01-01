//! Node App API backend for the Wiki server.
//!
//! `serve --node DIR` authenticates with an OAuth access token from
//! `<node>/credentials.json` (created by `wiki-server connect`), refreshes it
//! against the node's OAuth origin when needed, and loads every `kind=wiki`
//! Content through the pinned App API certificate.
//!
//! Writes are real App API operations: `Create` and `Edit` with a fresh
//! `request_id`, plus `Delete` for removals. A `401` triggers one refresh and
//! retry; a `410 token_expired` re-fetches the edit token and retries once. The
//! local conversion orchestration (loose fence -> snippet + canonical host) is
//! performed in `store.rs`; this module only maps the resulting Content writes.
//!
//! Subscriptions use an independent adapter and runtime: the pump waits on the
//! node without holding the store mutex, then maps snapshot/change/reset events
//! to server Content changes. Metadata edits map wiki fields and arbitrary
//! attributes to node Edit fields; conflict resolution stays local.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use harmion_client::protocol::{
    Command, ConnectionInfo, EditToken, RequestId, SaveRequest,
    batch::{BatchOperation, SaveBatch},
    domain::AttributeValue,
    domain::ContentId,
    domain::Field,
    domain::Number,
    domain::Value,
    hex,
    query::Condition,
    search::SearchField,
    unhex, unhex_bytes,
};
use harmion_client::{
    ApiErrorCode, Client, CredentialSource, Error as ClientError, RefreshGate, Subscription,
    SubscriptionNotification, random_id,
};
use serde_json::Value as Json;
use serde_json::json;

use crate::auth::{self, Credentials};
use crate::error::{RpcError, RpcResult};
use crate::model::{Attribute, Content};
use crate::write::{SaveOperation, SaveStatus};
use harmion_wiki_core::harmion_settings::HARMION_SETTINGS_KIND;

/// One accepted node edit. The view is only used to refresh the server's own
/// snapshot; the RPC receipt carries metadata and never requires it.
#[derive(Debug)]
pub(crate) struct NodeSavedOperation {
    pub(crate) update_id: String,
    pub(crate) edit_token: String,
    pub(crate) body_update_id: Option<String>,
    pub(crate) conflicts: Vec<Json>,
    /// The node omitted the conflict field list because the receipt itself was
    /// too large. The field list is unavailable, but the save is still a
    /// conflict and must never be treated as a plain success.
    pub(crate) conflicts_omitted: bool,
    pub(crate) deletion_conflict: bool,
    pub(crate) updated_at: i64,
    pub(crate) view: Option<Content>,
}

impl NodeSavedOperation {
    pub(crate) fn status(&self) -> SaveStatus {
        if self.conflicts.is_empty() && !self.conflicts_omitted && !self.deletion_conflict {
            SaveStatus::Saved
        } else {
            SaveStatus::Conflicted
        }
    }

    /// Structured conflict data for a receipt that must be surfaced as a 409
    /// instead of being installed as a plain success.
    pub(crate) fn conflict_data(&self, id: &str) -> Json {
        let mut fields = Vec::new();
        for conflict in &self.conflicts {
            if let Some(field) = client_conflict_field(conflict)
                && !fields.contains(&field)
            {
                fields.push(field);
            }
        }
        let conflict_type = if self.deletion_conflict {
            "deletion_conflict"
        } else {
            "revision_conflict"
        };
        json!({
            "type": conflict_type,
            "id": id,
            "conflicts": self.conflicts,
            "conflicts_omitted": self.conflicts_omitted,
            "deletion_conflict": self.deletion_conflict,
            "fields": fields,
            "reason": "the node selected a different Content version",
            "resolution": "re-open the Content from the node snapshot and merge manually",
        })
    }

    pub(crate) fn conflict_error(&self, id: &str) -> RpcError {
        let message = if self.deletion_conflict {
            "deletion conflict"
        } else {
            "the node save conflicted with a newer version"
        };
        RpcError::conflict(message).with_data(self.conflict_data(id))
    }
}

/// The local snapshot metadata a node metadata edit was based on. The node
/// adapter compares the fields being overwritten against the latest node view
/// so another device's metadata change is never silently overwritten.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaBasis {
    pub(crate) title: String,
    pub(crate) tags: Vec<String>,
    pub(crate) aliases: Vec<String>,
    pub(crate) attributes: Vec<Attribute>,
}

/// The metadata and attribute changes for one combined node Edit.
#[derive(Clone, Debug, Default)]
pub(crate) struct MetaUpdate<'a> {
    pub(crate) title: Option<&'a str>,
    pub(crate) tags: Option<&'a [String]>,
    pub(crate) aliases: Option<&'a [String]>,
    pub(crate) attributes: Option<&'a [Attribute]>,
}

/// The operations the store needs from a node-backed connection. Keeping this
/// as a trait lets the store contract be tested with a scripted node without a
/// live HTTPS App API.
pub(crate) trait NodeBackend: Send {
    fn dir(&self) -> &Path;
    fn save_body(
        &mut self,
        id: &str,
        body: &str,
        expected_body: &str,
    ) -> RpcResult<NodeSavedOperation>;
    fn save_edits(
        &mut self,
        request_id: &str,
        operations: &[SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>>;
    fn create_content(&mut self, content: &Content) -> RpcResult<Content>;
    fn delete_content(&mut self, id: &str, expected_body: &str) -> RpcResult<()>;
    fn update_meta(
        &mut self,
        id: &str,
        expected_body: &str,
        basis: &MetaBasis,
        update: &MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation>;
    fn search(&mut self, query: &str) -> RpcResult<Vec<String>>;
    fn fetch_content(&mut self, id: &str) -> RpcResult<Content>;
    /// Reads every `harmion-settings` Content visible to the app credential.
    fn load_settings(&mut self) -> RpcResult<Vec<Content>> {
        Err(self.write_unsupported("settings_get"))
    }
    /// Store one attachment original and create its Content on the node.
    fn attachment_put(
        &mut self,
        id: &str,
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        let _ = (id, prepared, bytes);
        Err(self.write_unsupported("attachment_put"))
    }
    /// Fetch the verified original bytes for an attachment Content.
    fn attachment_get(&mut self, id: &str) -> RpcResult<Vec<u8>> {
        let _ = id;
        Err(self.write_unsupported("attachment_get"))
    }
    /// Report (or perform) collection of unreferenced originals.
    fn attachment_gc(&mut self, referenced: &BTreeSet<String>) -> RpcResult<Json> {
        let _ = referenced;
        Err(self.write_unsupported("attachment_gc"))
    }
    fn write_unsupported(&self, method: &str) -> RpcError;
}

pub struct NodeAdapter {
    dir: PathBuf,
    info: ConnectionInfo,
    credentials: Credentials,
    client: Client,
    source: std::sync::Arc<auth::FileCredentialSource>,
    gate: RefreshGate,
    runtime: std::sync::Arc<tokio::runtime::Runtime>,
}

impl NodeAdapter {
    /// Load credentials, refresh them if they are at or near expiry, and build
    /// the pinned App API client. A missing `credentials.json` is an actionable
    /// error: the caller must run `wiki-server connect --node DIR` first.
    pub fn connect(dir: impl AsRef<Path>) -> Result<Self, String> {
        let dir = dir.as_ref().to_path_buf();
        let info = auth::connection_info(&dir)?;
        let credentials = Credentials::load(&dir)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("cannot build node runtime: {error}"))?;
        let source = auth::credential_source(&dir);
        let gate = auth::shared_refresh_gate();
        let credential_source: std::sync::Arc<dyn CredentialSource> = source.clone();
        let client = Client::from_source(info.clone(), credential_source, gate.clone()).map_err(
            |error| {
                format!(
                    "cannot build the pinned App API client for {}: {error}",
                    dir.display()
                )
            },
        )?;
        let mut adapter = Self {
            dir,
            info,
            credentials,
            client,
            source,
            gate,
            runtime: std::sync::Arc::new(runtime),
        };
        if adapter.credentials.needs_refresh(auth::now_seconds()) {
            adapter
                .refresh_credentials()
                .map_err(|error| error.message)?;
        }
        Ok(adapter)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Load every `kind=wiki` Content visible to the app credential. This is a
    /// startup snapshot; subscription catch-up is not implemented.
    pub fn load_contents(&mut self) -> Result<BTreeMap<String, Content>, String> {
        let runtime = self.runtime.clone();
        let mut contents = BTreeMap::new();
        let mut cursor = None;
        loop {
            let page = match cursor {
                None => self
                    .call(|client| {
                        runtime.block_on(client.query(Condition::Kind("wiki".to_owned()), 32))
                    })
                    .map_err(|error| error.message),
                Some(cursor) => self
                    .call(|client| runtime.block_on(client.query_next(cursor, 32)))
                    .map_err(|error| error.message),
            }?;
            for item in &page.items {
                if let Some(content) = content_from_view(item) {
                    // The node query is scoped to `kind=wiki`; keep the local
                    // snapshot strictly wiki-only even when a test node
                    // ignores the condition.
                    if content.kinds.iter().any(|kind| kind == "wiki") {
                        contents.insert(content.id.clone(), content);
                    }
                }
            }
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(contents)
    }

    /// Load every `harmion-settings` Content visible to the app credential.
    /// Settings are kept out of the wiki snapshot and resolved on demand.
    pub fn load_settings(&mut self) -> RpcResult<Vec<Content>> {
        let runtime = self.runtime.clone();
        let kind = HARMION_SETTINGS_KIND.to_owned();
        let mut contents = Vec::new();
        let mut cursor = None;
        loop {
            let page = match cursor {
                None => self.call(|client| {
                    runtime.block_on(client.query(Condition::Kind(kind.clone()), 32))
                })?,
                Some(cursor) => {
                    self.call(|client| runtime.block_on(client.query_next(cursor, 32)))?
                }
            };
            for item in &page.items {
                if let Some(content) = content_from_view(item)
                    && content.kinds.len() == 1
                    && content.kinds[0] == HARMION_SETTINGS_KIND
                {
                    contents.push(content);
                }
            }
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(contents)
    }

    /// Body-only edit for the legacy `rev` RPC. The server still checks the
    /// snapshot body because that caller has no token contract. A `410` is
    /// returned as-is; only the client can decide to obtain a new basis and
    /// issue a new logical request.
    pub fn save_body(
        &mut self,
        id: &str,
        body: &str,
        expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        let content = parse_content_id(id)?;
        let view = self.get_view(content)?;
        let current_body = view
            .pointer("/content/body")
            .and_then(Json::as_str)
            .unwrap_or_default();
        if current_body != expected_body {
            return Err(RpcError::conflict(
                "the node Content changed since this snapshot; reload before saving",
            )
            .with_data(json!({
                "type": "revision_conflict",
                "id": id,
                "field": {"type": "body"},
                "reason": "node body differs from the local snapshot",
                "resolution": "re-open the Content from the node snapshot and merge manually",
            })));
        }
        let token = read_edit_token(&view)?;
        let request_id = RequestId(random_id().map_err(|error| {
            RpcError::internal(format!("cannot create node request id: {error}"))
        })?);
        self.save_edit_single(request_id, content, token, body.to_owned())
    }

    /// Saves one logical request through the node's C-8 API. A single edit uses
    /// the rich save result (including the view-omitted receipt shape); several
    /// edits use one atomic `save-batch` call and fill each operation from its
    /// resulting view.
    pub fn save_edits(
        &mut self,
        request_id: &str,
        operations: &[SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        if operations.is_empty() {
            return Err(RpcError::bad_request(
                "a node save needs at least one operation",
            ));
        }
        let request_id = RequestId(
            unhex::<32>(request_id)
                .map_err(|_| RpcError::bad_request("request_id must be 64 hex characters"))?,
        );
        if operations.len() == 1 {
            let operation = &operations[0];
            let content = parse_content_id(&operation.id)?;
            let token = parse_edit_token(&operation.edit_token)?;
            return Ok(vec![self.save_edit_single(
                request_id,
                content,
                token,
                operation.body.clone(),
            )?]);
        }

        let batch = node_batch_request(request_id, operations)?;
        let runtime = self.runtime.clone();
        let receipt = self.call(move |client| runtime.block_on(client.save_batch(&batch)))?;
        let items = receipt
            .get("results")
            .and_then(Json::as_array)
            .ok_or_else(|| node_protocol_error("node batch receipt has no results"))?;
        if items.len() != operations.len() {
            return Err(node_protocol_error(
                "node batch receipt has a different operation count",
            ));
        }
        let mut views = Vec::with_capacity(operations.len());
        for operation in operations {
            let content = parse_content_id(&operation.id)?;
            // The batch result is compact by contract. Read each resulting view
            // so the server snapshot and the selected body version are current.
            // A failed read does not turn an accepted batch into a failed write.
            views.push(
                self.get_view(content)
                    .ok()
                    .and_then(|view| content_from_view(&view)),
            );
        }
        batch_saved_operations(operations, items, &views)
    }

    fn save_edit_single(
        &mut self,
        request_id: RequestId,
        content: [u8; 32],
        token: Vec<u8>,
        body: String,
    ) -> RpcResult<NodeSavedOperation> {
        let mut fields = BTreeMap::new();
        fields.insert(Field::Body, Value::Body(body));
        let request = SaveRequest {
            request_id,
            content_id: ContentId(content),
            command: Command::Edit {
                token: EditToken(token),
                fields,
            },
        };
        let value = self.save_request(&request)?;
        saved_operation(&value)
    }

    /// Create a page or snippet from the locally built Content. The local ID is
    /// the node Content ID; the node's Write filter allows a Content when any
    /// of its kinds is granted, so the precheck uses the same rule and a
    /// denied create fails before creating any Content (§5.4, S29).
    pub fn create_content(&mut self, content: &Content) -> RpcResult<Content> {
        let content_id = parse_content_id(&content.id)?;
        self.ensure_any_write_kind(&content.kinds)?;
        let fields = create_fields(content)?;
        let request = SaveRequest {
            request_id: RequestId(random_id().map_err(|error| {
                RpcError::internal(format!("cannot create node request id: {error}"))
            })?),
            content_id: ContentId(content_id),
            command: Command::Create { fields },
        };
        let receipt = self.save_request(&request)?;
        let saved = saved_operation(&receipt)?;
        let installed = saved
            .view
            .clone()
            .or_else(|| {
                self.get_view(content_id)
                    .ok()
                    .and_then(|view| content_from_view(&view))
            })
            .unwrap_or_else(|| content.clone());
        Ok(with_saved_identity(installed, &saved))
    }

    /// The node's Write filter allows a Content when any of its kinds is
    /// granted. Attachment Contents carry both `attachment` and `wiki`, so an
    /// existing connection granted `wiki` can still create them.
    fn ensure_any_write_kind(&self, kinds: &[String]) -> RpcResult<()> {
        let allowed = match self.credentials.write_access() {
            auth::WriteAccess::All => true,
            auth::WriteAccess::Kinds(granted) => kinds.iter().any(|kind| granted.contains(kind)),
            auth::WriteAccess::None => false,
        };
        if allowed {
            return Ok(());
        }
        let missing = self.credentials.missing_write_kinds(kinds.iter());
        Err(RpcError::new(
            403,
            format!(
                "the node Write grant does not allow kind(s): {}",
                missing.join(", ")
            ),
        )
        .with_data(json!({
            "type": "kind_write_denied",
            "missing_kinds": missing,
            "retryable": false,
            "transient": false,
            "resolution": "re-run `wiki-server connect` with the required --write-kind values",
        })))
    }

    /// Store an image original through `original-prepare` and create its
    /// Content. The node's `original-commit` requires a page save in the same
    /// batch, so a standalone attachment uses the node-issued Create descriptor
    /// with a normal save. The descriptor already carries the verified
    /// `attachment.hash`/`binding`; the local store's derived dimensions are
    /// added before saving so both backends return the same metadata.
    pub fn attachment_put(
        &mut self,
        id: &str,
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        let content_id = parse_content_id(id)?;
        if !prepared.media_type.starts_with("image/") {
            return Err(RpcError::new(
                415,
                format!(
                    "the node backend stores image attachments only (media_type {:?})",
                    prepared.media_type
                ),
            )
            .with_data(json!({
                "type": "attachment_media_type_unsupported",
                "retryable": false,
                "transient": false,
                "media_type": prepared.media_type,
                "resolution": "attach an image; the node backend stores image attachments only",
            })));
        }
        let kinds = ["attachment".to_owned(), "wiki".to_owned()];
        self.ensure_any_write_kind(&kinds)?;
        if prepared.size != bytes.len() || crate::attachments::sha256_hex(bytes) != prepared.hash {
            return Err(node_validation_error(
                "prepared attachment does not match the supplied bytes",
                "prepared_bytes",
            ));
        }
        let name_len = u16::try_from(prepared.name.len())
            .map_err(|_| RpcError::bad_request("attachment name is too long"))?;
        let media_len = u16::try_from(prepared.media_type.len())
            .map_err(|_| RpcError::bad_request("attachment media_type is too long"))?;
        let mut upload =
            Vec::with_capacity(36 + prepared.name.len() + prepared.media_type.len() + bytes.len());
        upload.extend(content_id);
        upload.extend(name_len.to_be_bytes());
        upload.extend(media_len.to_be_bytes());
        upload.extend(prepared.name.as_bytes());
        upload.extend(prepared.media_type.as_bytes());
        upload.extend(bytes);
        let runtime = self.runtime.clone();
        let descriptor =
            self.call(move |client| runtime.block_on(client.call("original-prepare", &upload)))?;
        let descriptor = descriptor
            .get("descriptor")
            .and_then(Json::as_str)
            .ok_or_else(|| {
                node_validation_error(
                    "the node original-prepare returned no descriptor",
                    "descriptor_missing",
                )
            })?;
        let descriptor = unhex_bytes(descriptor, 8192).map_err(|_| {
            node_validation_error(
                "the node original-prepare returned an invalid descriptor",
                "descriptor_decode",
            )
        })?;
        let mut request =
            harmion_client::protocol::decode_save_request(&descriptor).map_err(|_| {
                node_validation_error(
                    "the node original-prepare returned an invalid save request",
                    "descriptor_decode",
                )
            })?;
        validate_attachment_descriptor(content_id, id, prepared, bytes, &request)?;
        {
            let Command::Create { fields } = &mut request.command else {
                unreachable!("the descriptor was validated as a Create request");
            };
            if let Some((width, height)) = prepared.dimensions {
                for (key, value) in [("width", width), ("height", height)] {
                    fields.insert(
                        Field::Attribute {
                            namespace: "attachment".to_owned(),
                            key: key.to_owned(),
                        },
                        Value::Attribute(AttributeValue::Number(Number::from(value))),
                    );
                }
            }
        }
        match self.save_request(&request) {
            Ok(receipt) => {
                let view_present = receipt.get("view").is_some_and(|view| !view.is_null());
                let saved = saved_operation(&receipt)?;
                let installed = match saved.view.clone() {
                    Some(view) => {
                        validate_attachment_view_id(&view, id)?;
                        view
                    }
                    None if view_present => {
                        return Err(node_validation_error(
                            format!("the node returned an unreadable view for attachment {id}"),
                            "view_content_id",
                        ));
                    }
                    None => {
                        // The receipt may omit the view when it is too large.
                        // Rebuild the same Content from the validated Create
                        // descriptor and the prepared metadata instead of
                        // swallowing a second view-read failure.
                        let Command::Create { fields } = &request.command else {
                            unreachable!("the descriptor was validated as a Create request");
                        };
                        content_from_create_fields(id, fields, &saved.edit_token)?
                    }
                };
                Ok(with_saved_identity(installed, &saved))
            }
            Err(save_error) => {
                self.recover_attachment_put(id, content_id, prepared, bytes, save_error)
            }
        }
    }

    /// A create whose response was lost may still have committed on the node.
    /// Look the Content up and recover the success only when the stored
    /// attachment matches the upload; a preparation placeholder is not a commit.
    fn recover_attachment_put(
        &mut self,
        id: &str,
        content_id: [u8; 32],
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
        save_error: RpcError,
    ) -> RpcResult<Content> {
        let view = match self.get_view(content_id) {
            Ok(view) => view,
            Err(_) => return Err(save_error),
        };
        let content = content_from_view(&view).ok_or_else(|| {
            node_validation_error(
                format!("the node returned a malformed view for attachment {id}"),
                "view_content_id",
            )
        })?;
        validate_attachment_view_id(&content, id)?;
        if !attachment_content_matches_prepared(&content, prepared, bytes) {
            return Err(save_error);
        }
        Ok(content)
    }

    /// Read the attachment original from the node. The node verifies its own
    /// reference and read grant; the caller verifies the bytes against the
    /// Content metadata like the server's other attachment paths.
    pub fn attachment_get(&mut self, id: &str) -> RpcResult<Vec<u8>> {
        let content = parse_content_id(id)?;
        let runtime = self.runtime.clone();
        match self.call(move |client| runtime.block_on(client.open_original(ContentId(content)))) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.code == 404 => Err(RpcError::not_found(format!(
                "attachment original for {id} is not available on the node"
            ))
            .with_data(json!({
                "type": "attachment_original_missing",
                "retryable": false,
                "transient": false,
                "reason": "the node has no readable original bytes for this Content (not arrived, not visible, or missing)",
            }))),
            Err(error) => Err(error),
        }
    }

    /// Node originals are owned by the node and the App API has no operation
    /// that deletes them. Report the referenced set without claiming a removal.
    pub fn attachment_gc(&self, referenced: &BTreeSet<String>) -> RpcResult<Json> {
        Ok(json!({
            "removed": [],
            "kept": referenced.len(),
            "referenced": referenced.iter().cloned().collect::<Vec<_>>(),
            "backend": "node",
            "note": "node originals are owned by the node; the App API cannot delete them, so nothing was removed",
        }))
    }

    /// Delete with the current edit token. The expected body is checked first so
    /// a stale snapshot cannot silently remove changed Content. A `410` is
    /// returned to the caller rather than retried with a new logical request.
    pub fn delete_content(&mut self, id: &str, expected_body: &str) -> RpcResult<()> {
        let content = parse_content_id(id)?;
        let view = self.get_view(content)?;
        let current_body = view
            .pointer("/content/body")
            .and_then(Json::as_str)
            .unwrap_or_default();
        if current_body != expected_body {
            return Err(RpcError::conflict(
                "the node Content changed since this snapshot; reload before deleting",
            )
            .with_data(json!({
                "type": "revision_conflict",
                "id": id,
                "field": {"type": "body"},
                "reason": "node body differs from the local snapshot",
            })));
        }
        let token = read_edit_token(&view)?;
        let request = SaveRequest {
            request_id: RequestId(random_id().map_err(|error| {
                RpcError::internal(format!("cannot create node request id: {error}"))
            })?),
            content_id: ContentId(content),
            command: Command::Delete {
                token: EditToken(token),
            },
        };
        self.save_request(&request)?;
        Ok(())
    }

    pub fn update_meta(
        &mut self,
        id: &str,
        expected_body: &str,
        basis: &MetaBasis,
        update: &MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        let content = parse_content_id(id)?;
        let view = self.get_view(content)?;
        let current_body = view
            .pointer("/content/body")
            .and_then(Json::as_str)
            .unwrap_or_default();
        if current_body != expected_body {
            return Err(RpcError::conflict(
                "the node Content changed since this snapshot",
            ));
        }
        let token = read_edit_token(&view)?;
        let current_content = content_from_view(&view)
            .ok_or_else(|| node_protocol_error("node returned a malformed content view"))?;
        let conflict_fields = meta_conflict_fields(
            basis,
            &current_content,
            update.title,
            update.tags,
            update.aliases,
            update.attributes,
        );
        if !conflict_fields.is_empty() {
            return Err(meta_conflict_error(id, conflict_fields));
        }
        let fields = meta_edit_fields(
            &current_content,
            update.title,
            update.tags,
            update.aliases,
            update.attributes,
        );
        if fields.is_empty() {
            return Ok(NodeSavedOperation {
                update_id: String::new(),
                edit_token: current_content.edit_token,
                body_update_id: current_content.body_update_id,
                conflicts: Vec::new(),
                conflicts_omitted: false,
                deletion_conflict: false,
                updated_at: 0,
                view: None,
            });
        }
        let current_body_update_id = current_content.body_update_id.clone();
        let request = SaveRequest {
            request_id: RequestId(random_id().map_err(|error| {
                RpcError::internal(format!("cannot create node request id: {error}"))
            })?),
            content_id: ContentId(content),
            command: Command::Edit {
                token: EditToken(token),
                fields,
            },
        };
        let value = self.save_request(&request)?;
        let mut saved = saved_operation(&value)?;
        if saved.view.is_none() {
            // A metadata edit does not create a new body version. If the node
            // omits its view, keep the body version from the current view so
            // the receipt still matches the subscription echo.
            saved.body_update_id = current_body_update_id;
        }
        Ok(saved)
    }

    /// Search through the node's standard Search API. Title, aliases, snippet
    /// name and metadata are searched before the body, matching the Wiki RPC
    /// summary fields that callers render.
    pub fn search(&mut self, query: &str) -> RpcResult<Vec<String>> {
        let text = query.trim();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let fields = search_fields();
        let runtime = self.runtime.clone();
        let text = text.to_owned();
        let condition = Condition::Kind("wiki".to_owned());
        let page = self.call(move |client| {
            runtime.block_on(client.search(&text, Some(&fields), condition.clone(), 20))
        })?;
        Ok(page.items.into_iter().map(|item| hex(&item.id.0)).collect())
    }

    /// Re-read a Content that is missing from the startup snapshot, such as one
    /// created after this server started. Search results always reflect the
    /// node's current index.
    pub fn fetch_content(&mut self, id: &str) -> RpcResult<Content> {
        let content = parse_content_id(id)?;
        let view = self.get_view(content)?;
        content_from_view(&view)
            .ok_or_else(|| node_protocol_error("node returned a malformed content view"))
    }

    pub fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(format!("node backend does not implement {method} yet")).with_data(
            json!({
                "backend": "node",
                "method": method,
                "node_dir": self.dir.display().to_string(),
                "reason": "this method has no node-backed mapping in the Wiki JSON-RPC contract",
                "limitations": [
                    "reads are a startup snapshot; no subscribe/resume catch-up",
                    "conflict resolution is not exposed to apps",
                    "node attachment originals accept image/* media types and are collected by the node, not the Wiki server",
                ],
            }),
        )
    }

    fn get_view(&mut self, content: [u8; 32]) -> RpcResult<Json> {
        let runtime = self.runtime.clone();
        self.call(move |client| runtime.block_on(client.get(ContentId(content))))
    }

    fn save_request(&mut self, request: &SaveRequest) -> RpcResult<Json> {
        let request = request.clone();
        let runtime = self.runtime.clone();
        self.call(move |client| runtime.block_on(client.save(&request)))
    }

    /// Run one App API call. A 401 refreshes the access token once and retries;
    /// every other error is mapped to an explicit JSON-RPC status.
    fn call<T>(&mut self, mut call: impl FnMut(&Client) -> Result<T, ClientError>) -> RpcResult<T> {
        // A long-running server refreshes before the 10-minute access token
        // expires. The client itself also retries a 401 once through the shared
        // refresh gate, so both normal RPCs and other components share one
        // rotation and a failed save keeps the rotated pair in memory.
        self.ensure_fresh_credentials()?;
        call(&self.client).map_err(|error| map_client_error(error, &self.dir))
    }

    fn ensure_fresh_credentials(&mut self) -> RpcResult<()> {
        // Fail closed on a durable re-authentication marker or a pending save
        // retry before using the cached credentials.
        self.gate
            .load(self.source.as_ref())
            .map_err(|error| refresh_error(&self.dir, error))?;
        self.credentials = Credentials::load(&self.dir).map_err(|error| {
            RpcError::new(503, format!("cannot reload node credentials: {error}"))
        })?;
        if self.credentials.needs_refresh(auth::now_seconds()) {
            self.refresh_credentials()?;
        }
        Ok(())
    }

    /// Refresh and persist the rotated token pair before rebuilding the client.
    /// The shared gate reloads the disk credentials first, so a rotation done by
    /// another component is adopted without presenting a consumed refresh
    /// token. A failed save keeps the rotated pair in memory inside the gate.
    fn refresh_credentials(&mut self) -> RpcResult<()> {
        let disk = Credentials::load(&self.dir).map_err(|error| {
            RpcError::new(503, format!("cannot reload node credentials: {error}"))
        })?;
        self.credentials = disk;
        if !self.credentials.needs_refresh(auth::now_seconds()) {
            // Another component rotated the pair while we waited. Adopt the
            // fresh stored access token without presenting the refresh token.
            let access = self
                .credentials
                .access_bytes()
                .map_err(|message| RpcError::new(500, message))?;
            let credential_source: std::sync::Arc<dyn CredentialSource> = self.source.clone();
            self.client = Client::new(self.info.clone(), access)
                .map_err(|error| {
                    RpcError::new(500, format!("cannot rebuild the node client: {error}"))
                })?
                .with_shared_refresh(credential_source);
            return Ok(());
        }
        let info =
            auth::connection_info(&self.dir).map_err(|message| RpcError::new(503, message))?;
        let token_client = Client::anonymous(info).map_err(|error| {
            RpcError::new(503, format!("cannot open the node token endpoint: {error}"))
        })?;
        let failed = self.credentials.access_token.clone();
        let outcome = self
            .runtime
            .block_on(self.gate.resolve_after_unauthorized(
                &failed,
                self.source.as_ref(),
                &token_client,
            ))
            .map_err(|error| refresh_error(&self.dir, error))?;
        let access = harmion_client::protocol::unhex::<32>(&outcome.credential.access_token)
            .map_err(|_| {
                RpcError::new(500, "node token endpoint returned an invalid access token")
            })?;
        let credential_source: std::sync::Arc<dyn CredentialSource> = self.source.clone();
        self.client = Client::new(self.info.clone(), access)
            .map_err(|error| {
                RpcError::new(500, format!("cannot rebuild the node client: {error}"))
            })?
            .with_shared_refresh(credential_source);
        self.credentials = Credentials::load(&self.dir).map_err(|error| {
            RpcError::new(503, format!("cannot reload node credentials: {error}"))
        })?;
        Ok(())
    }
}

fn refresh_error(dir: &Path, error: ClientError) -> RpcError {
    let code = match &error {
        ClientError::OAuth(code) if code == "invalid_grant" => 401,
        ClientError::ReauthenticationRequired
        | ClientError::CredentialReplaced
        | ClientError::ResponseLost => 401,
        ClientError::Api(api) if api.status == 400 => 401,
        _ => 503,
    };
    RpcError::new(code, auth::refresh_failure_message(dir, &error))
}

/// The Folio search field order is part of the ranking contract. It follows
/// `docs/apps/folio/requirements.md` and the Android client: title, aliases,
/// snippet name, format, language, then body. Legacy `wiki.tags` is not used.
fn search_fields() -> Vec<SearchField> {
    vec![
        SearchField::Attribute {
            namespace: "wiki".to_owned(),
            key: "title".to_owned(),
        },
        SearchField::Attribute {
            namespace: "wiki".to_owned(),
            key: "aliases".to_owned(),
        },
        SearchField::Attribute {
            namespace: "wiki".to_owned(),
            key: "name".to_owned(),
        },
        SearchField::Attribute {
            namespace: "wiki".to_owned(),
            key: "format".to_owned(),
        },
        SearchField::Attribute {
            namespace: "wiki".to_owned(),
            key: "language".to_owned(),
        },
        SearchField::Body,
    ]
}

fn create_fields(content: &Content) -> RpcResult<BTreeMap<Field, Value>> {
    let mut fields = BTreeMap::new();
    fields.insert(Field::Body, Value::Body(content.body.clone()));
    for kind in &content.kinds {
        fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
    }
    let settings_only = content.kinds.len() == 1 && content.kinds[0] == HARMION_SETTINGS_KIND;
    // Settings Contents are standalone and carry only their own attributes.
    // Wiki display metadata would masquerade as page metadata (and make an
    // older `wiki.updated_at` decide the settings priority).
    if !settings_only {
        let mut attribute = |key: &str, value: AttributeValue| {
            fields.insert(
                Field::Attribute {
                    namespace: "wiki".to_owned(),
                    key: key.to_owned(),
                },
                Value::Attribute(value),
            );
        };
        attribute("type", AttributeValue::String(content.content_type.clone()));
        attribute("title", AttributeValue::String(content.title.clone()));
        if let Some(format) = &content.format {
            attribute("format", AttributeValue::String(format.clone()));
        }
        if let Some(language) = &content.language {
            attribute("language", AttributeValue::String(language.clone()));
        }
        attribute(
            "tags",
            AttributeValue::Array(
                content
                    .tags
                    .iter()
                    .cloned()
                    .map(AttributeValue::String)
                    .collect(),
            ),
        );
        attribute(
            "aliases",
            AttributeValue::Array(
                content
                    .aliases
                    .iter()
                    .cloned()
                    .map(AttributeValue::String)
                    .collect(),
            ),
        );
        attribute(
            "created_at",
            AttributeValue::String(if content.created_at > 0 {
                content.created_at.to_string()
            } else {
                content.created.clone()
            }),
        );
        attribute(
            "updated_at",
            AttributeValue::Number(Number::from(content.updated_at)),
        );
        attribute(
            "updated_label",
            AttributeValue::String(content.updated_label.clone()),
        );
    }
    // Carry every stored attribute, including non-wiki namespaces such as
    // `attachment.*` and future namespaces. Fields already mapped above win.
    for stored in &content.attributes {
        let field = Field::Attribute {
            namespace: stored.namespace.clone(),
            key: stored.key.clone(),
        };
        fields
            .entry(field)
            .or_insert_with(|| Value::Attribute(attribute_value_from_json(&stored.value)));
    }
    Ok(fields)
}

/// Node Edit fields that turn the current arbitrary attributes into the
/// desired list: changed/new attributes are written and missing ones are
/// removed. Unchanged attributes are left out of the Edit.
fn attribute_update_fields(current: &[Attribute], desired: &[Attribute]) -> BTreeMap<Field, Value> {
    let current = current
        .iter()
        .map(|attribute| {
            (
                (attribute.namespace.clone(), attribute.key.clone()),
                attribute_value_from_json(&attribute.value),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let desired = desired
        .iter()
        .map(|attribute| {
            (
                (attribute.namespace.clone(), attribute.key.clone()),
                attribute_value_from_json(&attribute.value),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut fields = BTreeMap::new();
    for (key, value) in &desired {
        if current.get(key) != Some(value) {
            fields.insert(
                Field::Attribute {
                    namespace: key.0.clone(),
                    key: key.1.clone(),
                },
                Value::Attribute(value.clone()),
            );
        }
    }
    for key in current.keys() {
        if !desired.contains_key(key) {
            fields.insert(
                Field::Attribute {
                    namespace: key.0.clone(),
                    key: key.1.clone(),
                },
                Value::Absent,
            );
        }
    }
    fields
}

/// Node Edit fields for one combined metadata + attributes update. Dedicated
/// wiki metadata and arbitrary attributes are sent in the same request so a
/// failure cannot leave the node half-updated.
fn meta_edit_fields(
    current: &Content,
    title: Option<&str>,
    tags: Option<&[String]>,
    aliases: Option<&[String]>,
    attributes: Option<&[Attribute]>,
) -> BTreeMap<Field, Value> {
    let mut fields = BTreeMap::new();
    if let Some(attributes) = attributes {
        fields.extend(attribute_update_fields(&current.attributes, attributes));
    }
    let mut attribute = |key: &str, value: AttributeValue| {
        fields.insert(
            Field::Attribute {
                namespace: "wiki".to_owned(),
                key: key.to_owned(),
            },
            Value::Attribute(value),
        );
    };
    if let Some(title) = title
        && current.title != title
    {
        attribute("title", AttributeValue::String(title.to_owned()));
    }
    if let Some(tags) = tags
        && current.tags != tags
    {
        attribute(
            "tags",
            AttributeValue::Array(tags.iter().cloned().map(AttributeValue::String).collect()),
        );
    }
    if let Some(aliases) = aliases
        && current.aliases != aliases
    {
        attribute(
            "aliases",
            AttributeValue::Array(
                aliases
                    .iter()
                    .cloned()
                    .map(AttributeValue::String)
                    .collect(),
            ),
        );
    }
    fields
}

/// The fields being overwritten whose latest node value differs from the local
/// snapshot the update was based on.
pub(crate) fn meta_conflict_fields(
    basis: &MetaBasis,
    current: &Content,
    title: Option<&str>,
    tags: Option<&[String]>,
    aliases: Option<&[String]>,
    attributes: Option<&[Attribute]>,
) -> Vec<Json> {
    let mut fields = Vec::new();
    if let Some(title) = title
        && current.title != basis.title
    {
        fields.push(json!({
            "field": {"type": "title"},
            "current": current.title,
            "provided": title,
        }));
    }
    if let Some(tags) = tags
        && current.tags != basis.tags
    {
        fields.push(json!({
            "field": {"type": "tags"},
            "current": current.tags,
            "provided": tags,
        }));
    }
    if let Some(aliases) = aliases
        && current.aliases != basis.aliases
    {
        fields.push(json!({
            "field": {"type": "aliases"},
            "current": current.aliases,
            "provided": aliases,
        }));
    }
    if let Some(attributes) = attributes
        && !same_attributes(&current.attributes, &basis.attributes)
    {
        fields.push(json!({
            "field": {"type": "attributes"},
            "current": current.attributes,
            "provided": attributes,
        }));
    }
    fields
}

fn same_attributes(left: &[Attribute], right: &[Attribute]) -> bool {
    fn values(attributes: &[Attribute]) -> BTreeMap<(&str, &str), &Json> {
        attributes
            .iter()
            .map(|attribute| {
                (
                    (attribute.namespace.as_str(), attribute.key.as_str()),
                    &attribute.value,
                )
            })
            .collect()
    }
    values(left) == values(right)
}

pub(crate) fn meta_conflict_error(id: &str, fields: Vec<Json>) -> RpcError {
    RpcError::conflict("the node Content changed since this snapshot").with_data(json!({
        "type": "revision_conflict",
        "id": id,
        "fields": fields,
        "reason": "node metadata differs from the local snapshot",
        "resolution": "re-open the Content from the node snapshot and merge manually",
    }))
}

/// Translate a node conflict field into the client's `fields` vocabulary.
fn client_conflict_field(conflict: &Json) -> Option<Json> {
    let kind = conflict.get("type").and_then(Json::as_str)?;
    let field = match kind {
        "body" => json!({"type": "body"}),
        "attribute" => {
            let namespace = conflict.get("namespace").and_then(Json::as_str);
            let key = conflict.get("key").and_then(Json::as_str);
            match (namespace, key) {
                (Some("wiki"), Some("title")) => json!({"type": "title"}),
                (Some("wiki"), Some("tags")) => json!({"type": "tags"}),
                (Some("wiki"), Some("aliases")) => json!({"type": "aliases"}),
                _ => json!({
                    "type": "attribute",
                    "namespace": namespace,
                    "key": key,
                }),
            }
        }
        "kind" => json!({
            "type": "kind",
            "name": conflict.get("name").cloned().unwrap_or(Json::Null),
        }),
        other => json!({"type": other}),
    };
    Some(json!({"field": field}))
}

/// Convert a JSON attribute value into the node's typed attribute value.
fn attribute_value_from_json(value: &Json) -> AttributeValue {
    match value {
        Json::Null => AttributeValue::Null,
        Json::Bool(value) => AttributeValue::Bool(*value),
        Json::Number(number) => number
            .to_string()
            .parse::<Number>()
            .map(AttributeValue::Number)
            .unwrap_or_else(|_| AttributeValue::String(number.to_string())),
        Json::String(value) => AttributeValue::String(value.clone()),
        Json::Array(items) => {
            AttributeValue::Array(items.iter().map(attribute_value_from_json).collect())
        }
        Json::Object(map) => AttributeValue::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), attribute_value_from_json(value)))
                .collect(),
        ),
    }
}

fn parse_content_id(id: &str) -> RpcResult<[u8; 32]> {
    unhex::<32>(id)
        .map_err(|_| RpcError::bad_request(format!("content id must be 64 hex characters: {id:?}")))
}

/// A permanent failure while verifying node-issued data or a node view. The
/// caller must not retry the same payload, but a fresh upload may succeed.
fn node_validation_error(message: impl Into<String>, check: impl Into<String>) -> RpcError {
    RpcError::new(502, message).with_data(json!({
        "type": "node_validation_failed",
        "check": check.into(),
        "retryable": false,
        "transient": false,
    }))
}

/// A malformed or incomplete response from the node App API. This is a
/// permanent protocol failure for the current request, not a transient outage.
fn node_protocol_error(message: impl Into<String>) -> RpcError {
    RpcError::new(502, message).with_data(json!({
        "type": "node_protocol_error",
        "retryable": false,
        "transient": false,
    }))
}

/// A temporary node-side failure (capacity limit or upstream 5xx) that the
/// GUI may retry after a short backoff.
fn node_transient_error(
    code: u16,
    message: impl Into<String>,
    kind: &str,
    node_status: Option<u16>,
) -> RpcError {
    let mut data = json!({
        "type": kind,
        "retryable": true,
        "transient": true,
        "resolution": "retry the operation shortly",
    });
    if let Some(status) = node_status {
        data["node_status"] = json!(status);
    }
    RpcError::new(code, message).with_data(data)
}

/// Why a failed node write was rejected, beyond its HTTP status.
fn node_rejection_error(
    code: u16,
    message: impl Into<String>,
    kind: &str,
    status: u16,
) -> RpcError {
    RpcError::new(code, message).with_data(json!({
        "type": kind,
        "node_status": status,
        "retryable": false,
        "transient": false,
    }))
}

fn validate_attachment_descriptor(
    content_id: [u8; 32],
    id: &str,
    prepared: &crate::store::PreparedAttachment,
    bytes: &[u8],
    request: &SaveRequest,
) -> RpcResult<()> {
    if request.content_id.0 != content_id {
        return Err(node_validation_error(
            format!(
                "the node original-prepare descriptor is for Content {}, not {id}",
                hex(&request.content_id.0)
            ),
            "descriptor_content_id",
        ));
    }
    let Command::Create { fields } = &request.command else {
        return Err(node_validation_error(
            "the node original-prepare descriptor is not a Create request",
            "descriptor_command",
        ));
    };
    let binding = crate::attachments::binding(id, bytes);
    for (key, expected) in [
        ("hash", prepared.hash.as_str()),
        ("binding", binding.as_str()),
        ("name", prepared.name.as_str()),
        ("media_type", prepared.media_type.as_str()),
    ] {
        match attachment_descriptor_field(fields, key) {
            Some(AttributeValue::String(actual)) if actual == expected => {}
            _ => {
                return Err(node_validation_error(
                    format!(
                        "the node original-prepare descriptor has a mismatched attachment.{key}"
                    ),
                    format!("descriptor_{key}"),
                ));
            }
        }
    }
    match attachment_descriptor_field(fields, "size") {
        Some(AttributeValue::Number(number))
            if *number == Number::from(u64::try_from(bytes.len()).unwrap_or(u64::MAX)) => {}
        _ => {
            return Err(node_validation_error(
                "the node original-prepare descriptor has a mismatched attachment.size",
                "descriptor_size",
            ));
        }
    }
    Ok(())
}

fn attachment_descriptor_field<'a>(
    fields: &'a BTreeMap<Field, Value>,
    key: &str,
) -> Option<&'a AttributeValue> {
    match fields.get(&Field::Attribute {
        namespace: "attachment".to_owned(),
        key: key.to_owned(),
    }) {
        Some(Value::Attribute(value)) => Some(value),
        _ => None,
    }
}

fn validate_attachment_view_id(content: &Content, id: &str) -> RpcResult<()> {
    if content.id != id {
        return Err(node_validation_error(
            format!(
                "the node returned a view for Content {:?} instead of the requested attachment {id:?}",
                content.id
            ),
            "view_content_id",
        ));
    }
    Ok(())
}

fn attachment_attribute<'a>(content: &'a Content, key: &str) -> Option<&'a Json> {
    content
        .attributes
        .iter()
        .find(|attribute| attribute.namespace == "attachment" && attribute.key == key)
        .map(|attribute| &attribute.value)
}

fn attachment_content_matches_prepared(
    content: &Content,
    prepared: &crate::store::PreparedAttachment,
    bytes: &[u8],
) -> bool {
    let binding = crate::attachments::binding(&content.id, bytes);
    attachment_attribute(content, "hash").and_then(Json::as_str) == Some(prepared.hash.as_str())
        && attachment_attribute(content, "binding").and_then(Json::as_str) == Some(binding.as_str())
        && attachment_attribute(content, "name").and_then(Json::as_str)
            == Some(prepared.name.as_str())
        && attachment_attribute(content, "media_type").and_then(Json::as_str)
            == Some(prepared.media_type.as_str())
        && attachment_attribute(content, "size").and_then(Json::as_u64)
            == u64::try_from(bytes.len()).ok()
}

fn number_to_json(number: &Number) -> Json {
    let (negative, coefficient, exponent) = number.decimal_parts();
    if exponent >= 0
        && !coefficient.contains('.')
        && let Ok(zeros) = usize::try_from(exponent)
        && zeros <= 20
    {
        let mut digits = coefficient.to_owned();
        digits.extend(std::iter::repeat_n('0', zeros));
        if negative {
            digits.insert(0, '-');
        }
        if let Ok(value) = digits.parse::<i64>() {
            return json!(value);
        }
        if let Ok(value) = digits.parse::<u64>() {
            return json!(value);
        }
    }
    if let Ok(value) = number.to_string().parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(value)
    {
        return Json::Number(number);
    }
    Json::String(number.to_string())
}

fn attribute_value_to_json(value: &AttributeValue) -> Json {
    match value {
        AttributeValue::Null => Json::Null,
        AttributeValue::Bool(flag) => json!(flag),
        AttributeValue::Number(number) => number_to_json(number),
        AttributeValue::String(text) => Json::String(text.clone()),
        AttributeValue::Array(items) => {
            Json::Array(items.iter().map(attribute_value_to_json).collect())
        }
        AttributeValue::Object(map) => Json::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), attribute_value_to_json(value)))
                .collect(),
        ),
    }
}

/// Rebuild the created attachment Content from the node-issued Create fields so
/// a receipt without a view still returns the same metadata as a read view.
fn content_from_create_fields(
    id: &str,
    fields: &BTreeMap<Field, Value>,
    edit_token: &str,
) -> RpcResult<Content> {
    let mut body = String::new();
    let mut kinds = Vec::new();
    let mut attributes = Vec::new();
    for (field, value) in fields {
        match (field, value) {
            (Field::Body, Value::Body(text)) => body = text.clone(),
            (Field::Kind(kind), Value::Kind(true)) => kinds.push(json!(kind)),
            (Field::Attribute { namespace, key }, Value::Attribute(value)) => {
                attributes.push(json!({
                    "namespace": namespace,
                    "key": key,
                    "value": attribute_value_to_json(value),
                }))
            }
            _ => {}
        }
    }
    let view = json!({
        "content": {
            "id": id,
            "body": body,
            "kinds": kinds,
            "attributes": attributes,
        },
        "edit_token": edit_token,
    });
    content_from_view(&view).ok_or_else(|| {
        node_validation_error(
            "the node original-prepare descriptor could not be converted to a Content",
            "descriptor_fields",
        )
    })
}

fn map_client_error(error: ClientError, dir: &Path) -> RpcError {
    match error {
        ClientError::Api(api) if api.status == 401 => node_rejection_error(
            401,
            format!(
                "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                dir.display()
            ),
            "node_auth_required",
            401,
        ),
        ClientError::Api(api) if api.status == 403 => node_rejection_error(
            403,
            "the node denied this write; the app grant or kind Write permission is missing",
            "node_forbidden",
            403,
        ),
        ClientError::Api(api) if api.status == 409 => {
            let kind = match api.code {
                Some(ApiErrorCode::RequestIdReuse) => "request_id_reuse",
                Some(ApiErrorCode::BatchConflict) => "revision_conflict",
                _ => "save_rejected",
            };
            let resolution = if kind == "request_id_reuse" {
                "this request_id already names a different node write; use a fresh request_id"
            } else {
                "reload the current Content basis; the node did not accept this write"
            };
            RpcError::conflict("the node rejected the save").with_data(json!({
                "type": kind,
                "node_code": api.code.map(|code| format!("{code:?}")),
                "node_status": 409,
                "retryable": false,
                "transient": false,
                "resolution": resolution,
            }))
        }
        ClientError::Api(api) if api.status == 410 => RpcError::new(
            410,
            "the node edit token expired; the write was not accepted",
        )
        .with_data(json!({
            "type": "token_expired",
            "accepted": false,
            "node_status": 410,
            "retryable": false,
            "transient": false,
            "resolution": "read the current Content and start a new logical write with its edit_token",
        })),
        ClientError::Api(api) if api.status == 413 => node_rejection_error(
            413,
            "the node rejected the Content: it exceeds the 1 MiB record limit",
            "node_payload_too_large",
            413,
        ),
        ClientError::Api(api) if api.status == 429 => {
            node_transient_error(
                429,
                "the node is at capacity; retry the operation shortly",
                "node_rate_limited",
                Some(429),
            )
        }
        ClientError::Api(api) if api.status == 404 => {
            node_rejection_error(404, "the node Content was not found", "node_not_found", 404)
        }
        ClientError::Api(api) if api.status == 400 => node_rejection_error(
            400,
            "the node rejected the request as invalid",
            "node_request_invalid",
            400,
        ),
        ClientError::Api(api) if matches!(api.status, 500 | 502 | 503 | 504) => {
            node_transient_error(
                503,
                format!("node App API returned HTTP {}", api.status),
                "node_unavailable",
                Some(api.status),
            )
        }
        ClientError::Api(api) => {
            node_rejection_error(
                502,
                format!("node App API returned HTTP {}", api.status),
                "node_request_rejected",
                api.status,
            )
        }
        ClientError::Timeout
        | ClientError::Transport
        | ClientError::Unreachable
        | ClientError::Io(_) => {
            node_transient_error(
                503,
                "the node is unreachable",
                "node_unavailable",
                None,
            )
        }
        ClientError::ReauthenticationRequired
        | ClientError::CredentialReplaced
        | ClientError::ResponseLost => RpcError::new(
            401,
            format!(
                "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                dir.display()
            ),
        )
        .with_data(json!({
            "type": "node_auth_required",
            "retryable": false,
            "transient": false,
        })),
        ClientError::OAuth(code) if code == "invalid_grant" => RpcError::new(
            401,
            format!(
                "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                dir.display()
            ),
        )
        .with_data(json!({
            "type": "node_auth_required",
            "retryable": false,
            "transient": false,
        })),
        other => node_protocol_error(format!("node App API call failed: {other}")),
    }
}

/// One runtime/client pair for a local Interpreter bridge request. Every call
/// builds its own client from the shared credential source and process-wide
/// refresh gate, so a long-running `interpreter-watch` or `interpreter-call`
/// never blocks `interpreter-cancel` on another local connection.
fn interpreter_client(dir: &Path) -> RpcResult<(tokio::runtime::Runtime, Client)> {
    Credentials::load(dir).map_err(|message| RpcError::new(503, message))?;
    let info = auth::connection_info(dir).map_err(|message| RpcError::new(503, message))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            RpcError::internal(format!("cannot build interpreter runtime: {error}"))
        })?;
    let source: std::sync::Arc<dyn CredentialSource> = auth::credential_source(dir);
    let client = Client::from_source(info, source, auth::shared_refresh_gate())
        .map_err(|error| map_interpreter_error(error, dir))?;
    Ok((runtime, client))
}

fn interpreter_rpc_error(status: u16, code: &str, message: impl Into<String>) -> RpcError {
    let transient = matches!(status, 429 | 503 | 504);
    RpcError::new(status, message).with_data(json!({
        "code": code,
        "status": status,
        "retryable": transient,
        "transient": transient,
    }))
}

fn interpreter_invalid_request(message: impl Into<String>) -> RpcError {
    interpreter_rpc_error(400, "invalid_request", message)
}

/// Map a node App API failure to the local JSON-RPC error shape while
/// preserving the Interpreter v2 contract code (for example 409
/// `interpreter_mismatch` or 503 `interpreter_buffer_exhausted`).
fn map_interpreter_error(error: ClientError, dir: &Path) -> RpcError {
    match error {
        ClientError::Api(api) => {
            let code = api
                .code
                .as_ref()
                .map(|code| code.as_str().to_owned())
                .unwrap_or_else(|| {
                    match api.status {
                        400 => "invalid_request",
                        401 => "unauthenticated",
                        403 => "forbidden",
                        404 => "not_found",
                        409 => "conflict",
                        413 => "interpreter_input_too_large",
                        429 => "interpreter_capacity",
                        502 => "interpreter_invalid_response",
                        503 => "interpreter_unavailable",
                        504 => "interpreter_timeout",
                        _ => "interpreter_error",
                    }
                    .to_owned()
                });
            let message = if api.status == 401 {
                format!(
                    "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                    dir.display()
                )
            } else {
                api.json()
                    .and_then(|value| {
                        value
                            .get("message")
                            .and_then(Json::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| format!("{api}"))
            };
            interpreter_rpc_error(api.status, &code, message)
        }
        ClientError::ReauthenticationRequired
        | ClientError::CredentialReplaced
        | ClientError::ResponseLost => interpreter_rpc_error(
            401,
            "unauthenticated",
            format!(
                "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                dir.display()
            ),
        ),
        ClientError::OAuth(code) if code == "invalid_grant" => interpreter_rpc_error(
            401,
            "unauthenticated",
            format!(
                "node credentials expired or were revoked; run `wiki-server connect --node {}` again",
                dir.display()
            ),
        ),
        ClientError::Timeout => interpreter_rpc_error(
            504,
            "interpreter_timeout",
            "the node did not answer the interpreter request in time",
        ),
        ClientError::Transport | ClientError::Unreachable | ClientError::Io(_) => {
            interpreter_rpc_error(503, "interpreter_unavailable", "the node is unreachable")
        }
        ClientError::InvalidResponse
        | ClientError::InvalidDiscovery
        | ClientError::InvalidRequest => interpreter_rpc_error(
            502,
            "interpreter_invalid_response",
            format!("the node returned an invalid interpreter response: {error}"),
        ),
        other => interpreter_rpc_error(
            502,
            "interpreter_invalid_response",
            format!("node interpreter request failed: {other}"),
        ),
    }
}

/// Bridge the node's Interpreter v2 `interpreter-list` to local clients. Each
/// provider entry is enriched with the `describe` fields (schemas, examples,
/// runtime, approved_at) when available.
pub(crate) fn interpreter_list(dir: &Path) -> RpcResult<Json> {
    let (runtime, client) = interpreter_client(dir)?;
    let list = runtime
        .block_on(client.interpreter_list())
        .map_err(|error| map_interpreter_error(error, dir))?;
    let mut providers = Vec::with_capacity(list.providers.len());
    for summary in list.providers {
        let value =
            match runtime.block_on(client.interpreter_describe_provider(summary.provider_id)) {
                Ok(description) => serde_json::to_value(description),
                Err(_) => serde_json::to_value(&summary),
            }
            .map_err(|error| RpcError::internal(format!("cannot encode provider: {error}")))?;
        providers.push(value);
    }
    Ok(json!({
        "watch_epoch": list.watch_epoch,
        "sequence": list.sequence,
        "providers": providers,
    }))
}

pub(crate) fn interpreter_describe(dir: &Path, params: &Json) -> RpcResult<Json> {
    use harmion_client::protocol::interpreter::{
        DescribeRequest, ProviderId, validate_describe_request,
    };
    let request = if let Some(name) = params.as_str() {
        match harmion_client::protocol::unhex::<32>(name) {
            Ok(bytes) => DescribeRequest {
                provider_id: Some(ProviderId(bytes)),
                name: None,
            },
            Err(_) => DescribeRequest {
                provider_id: None,
                name: Some(name.to_owned()),
            },
        }
    } else {
        serde_json::from_value(params.clone()).map_err(|error| {
            interpreter_invalid_request(format!("invalid interpreter-describe request: {error}"))
        })?
    };
    validate_describe_request(&request).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-describe request: {error}"))
    })?;
    let (runtime, client) = interpreter_client(dir)?;
    let description = runtime
        .block_on(client.interpreter_describe(&request))
        .map_err(|error| map_interpreter_error(error, dir))?;
    serde_json::to_value(description)
        .map_err(|error| RpcError::internal(format!("cannot encode provider description: {error}")))
}

pub(crate) fn interpreter_watch(dir: &Path, params: &Json) -> RpcResult<Json> {
    use harmion_client::protocol::interpreter::{WatchRequest, validate_watch_request};
    let request: WatchRequest = serde_json::from_value(params.clone()).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-watch request: {error}"))
    })?;
    validate_watch_request(&request).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-watch request: {error}"))
    })?;
    let (runtime, client) = interpreter_client(dir)?;
    let response = runtime
        .block_on(client.interpreter_watch(&request))
        .map_err(|error| map_interpreter_error(error, dir))?;
    serde_json::to_value(response)
        .map_err(|error| RpcError::internal(format!("cannot encode watch response: {error}")))
}

pub(crate) fn interpreter_call(dir: &Path, params: &Json) -> RpcResult<Json> {
    use harmion_client::protocol::interpreter::{CallRequest, validate_call_request};
    let request: CallRequest = serde_json::from_value(params.clone()).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-call request: {error}"))
    })?;
    validate_call_request(&request).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-call request: {error}"))
    })?;
    let (runtime, client) = interpreter_client(dir)?;
    let response = runtime
        .block_on(client.interpreter_call(&request))
        .map_err(|error| map_interpreter_error(error, dir))?;
    serde_json::to_value(response)
        .map_err(|error| RpcError::internal(format!("cannot encode call response: {error}")))
}

pub(crate) fn interpreter_cancel(dir: &Path, params: &Json) -> RpcResult<Json> {
    use harmion_client::protocol::interpreter::{InvocationId, decode_cancel_request};
    let bytes = serde_json::to_vec(params).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-cancel request: {error}"))
    })?;
    let request = decode_cancel_request(&bytes).map_err(|error| {
        interpreter_invalid_request(format!("invalid interpreter-cancel request: {error}"))
    })?;
    let invocation = harmion_client::protocol::unhex::<32>(&request.invocation_id)
        .map_err(|_| interpreter_invalid_request("invocation_id must be 32-byte lowercase hex"))?;
    let (runtime, client) = interpreter_client(dir)?;
    let response = runtime
        .block_on(client.interpreter_cancel(InvocationId(invocation)))
        .map_err(|error| map_interpreter_error(error, dir))?;
    serde_json::to_value(response)
        .map_err(|error| RpcError::internal(format!("cannot encode cancel response: {error}")))
}

pub(crate) fn batch_saved_operations(
    operations: &[SaveOperation],
    items: &[Json],
    views: &[Option<Content>],
) -> RpcResult<Vec<NodeSavedOperation>> {
    if items.len() != operations.len() || views.len() != operations.len() {
        return Err(node_protocol_error(
            "node batch receipt has a different operation count",
        ));
    }
    let mut saved = Vec::with_capacity(operations.len());
    for ((_operation, item), view) in operations.iter().zip(items).zip(views) {
        let update_id = item
            .get("update_id")
            .and_then(Json::as_str)
            .ok_or_else(|| node_protocol_error("node batch item has no update_id"))?
            .to_owned();
        unhex::<32>(&update_id)
            .map_err(|_| node_protocol_error("node batch item has an invalid update_id"))?;
        let edit_token = item
            .get("edit_token")
            .and_then(Json::as_str)
            .ok_or_else(|| node_protocol_error("node batch item has no edit_token"))?
            .to_owned();
        parse_edit_token(&edit_token)?;
        let body_update_id = view
            .as_ref()
            .and_then(|content| content.body_update_id.clone())
            .or_else(|| Some(update_id.clone()));
        let updated_at = view.as_ref().map_or(0, |content| content.updated_at);
        saved.push(NodeSavedOperation {
            update_id,
            edit_token,
            body_update_id,
            conflicts: Vec::new(),
            conflicts_omitted: false,
            deletion_conflict: false,
            updated_at,
            view: view.clone(),
        });
        // Keep the operation id out of the receipt: callers already have it
        // from the request order. The binding is here so a missing result
        // cannot silently shift the remaining operations.
    }
    Ok(saved)
}

fn node_batch_request(request_id: RequestId, operations: &[SaveOperation]) -> RpcResult<SaveBatch> {
    let mut batch_operations = Vec::with_capacity(operations.len());
    for operation in operations {
        let content = parse_content_id(&operation.id)?;
        let token = parse_edit_token(&operation.edit_token)?;
        let mut fields = BTreeMap::new();
        fields.insert(Field::Body, Value::Body(operation.body.clone()));
        batch_operations.push(BatchOperation {
            content_id: ContentId(content),
            command: Command::Edit {
                token: EditToken(token),
                fields,
            },
        });
    }
    Ok(SaveBatch {
        request_id,
        operations: batch_operations,
    })
}

fn read_edit_token(view: &Json) -> RpcResult<Vec<u8>> {
    let token = view
        .get("edit_token")
        .and_then(Json::as_str)
        .ok_or_else(|| node_protocol_error("node view has no edit_token"))?;
    parse_edit_token(token)
}

fn parse_edit_token(token: &str) -> RpcResult<Vec<u8>> {
    if token.is_empty() {
        return Err(node_protocol_error("node returned an empty edit_token"));
    }
    unhex_bytes(token, harmion_client::protocol::MAX_EDIT_TOKEN_BYTES)
        .map_err(|_| node_protocol_error("node returned an invalid edit_token"))
}

fn with_saved_identity(mut content: Content, saved: &NodeSavedOperation) -> Content {
    content.update_id = saved.update_id.clone();
    content.edit_token = saved.edit_token.clone();
    content.body_update_id = saved.body_update_id.clone();
    if saved.updated_at > 0 {
        content.updated_at = saved.updated_at;
    }
    content
}

/// Maps the rich single-save receipt. The node repeats the next token and the
/// selected body version even when the Content view was omitted.
fn saved_operation(value: &Json) -> RpcResult<NodeSavedOperation> {
    if value.get("saved").and_then(Json::as_bool) != Some(true) {
        return Err(node_protocol_error("node save receipt is not saved"));
    }
    let update_id = value
        .get("update_id")
        .and_then(Json::as_str)
        .ok_or_else(|| node_protocol_error("node save receipt has no update_id"))?
        .to_owned();
    unhex::<32>(&update_id)
        .map_err(|_| node_protocol_error("node save receipt has an invalid update_id"))?;
    let edit_token = value
        .get("edit_token")
        .and_then(Json::as_str)
        .ok_or_else(|| node_protocol_error("node save receipt has no edit_token"))?
        .to_owned();
    parse_edit_token(&edit_token)?;
    let conflicts = value
        .get("conflicts")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    let conflicts_omitted = value
        .get("conflicts_omitted")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let deletion_conflict = value
        .get("deletion_conflict")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let view = value
        .get("view")
        .filter(|view| !view.is_null())
        .and_then(content_from_view);
    let body_update_id = view
        .as_ref()
        .and_then(|content| content.body_update_id.clone())
        .or_else(|| {
            (conflicts.is_empty() && !conflicts_omitted && !deletion_conflict)
                .then(|| update_id.clone())
        });
    let updated_at = value
        .get("updated_at")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .or_else(|| view.as_ref().map(|content| content.updated_at))
        .unwrap_or(0);
    Ok(NodeSavedOperation {
        update_id,
        edit_token,
        body_update_id,
        conflicts,
        conflicts_omitted,
        deletion_conflict,
        updated_at,
        view,
    })
}

fn view_timestamp(value: Option<&Json>) -> Option<i64> {
    match value? {
        Json::Number(number) => number.as_i64(),
        Json::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

fn content_from_view(view: &Json) -> Option<Content> {
    let content = view.get("content")?;
    let id = content.get("id")?.as_str()?.to_owned();
    let body = content
        .get("body")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned();
    let kinds = content
        .get("kinds")
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Json::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let attributes = content
        .get("attributes")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    let attr = |key: &str| {
        attributes.iter().find_map(|entry| {
            (entry.get("namespace").and_then(Json::as_str) == Some("wiki")
                && entry.get("key").and_then(Json::as_str) == Some(key))
            .then(|| entry.get("value"))
            .flatten()
        })
    };
    let attr_string = |key: &str| {
        attr(key).and_then(|value| match value {
            Json::String(text) => Some(text.clone()),
            Json::Number(number) => Some(number.to_string()),
            _ => None,
        })
    };
    let attr_strings = |key: &str| {
        attr(key)
            .and_then(Json::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let is_attachment = kinds.iter().any(|kind| kind == "attachment");
    let attachment_name = attributes.iter().find_map(|entry| {
        (entry.get("namespace").and_then(Json::as_str) == Some("attachment")
            && entry.get("key").and_then(Json::as_str) == Some("name"))
        .then(|| entry.get("value").and_then(Json::as_str))
        .flatten()
        .map(str::to_owned)
    });
    let content_type = attr_string("type").unwrap_or_else(|| {
        if is_attachment {
            "attachment".to_owned()
        } else {
            "page".to_owned()
        }
    });
    let title = attr_string("title").unwrap_or_else(|| {
        if is_attachment {
            attachment_name.unwrap_or_else(|| id.clone())
        } else {
            id.clone()
        }
    });
    // Keep every attribute without a dedicated Content field. Besides non-wiki
    // namespaces (`attachment.*`, `user.*`), this preserves wiki attributes
    // added for daily notes and templates (`wiki.period`, `wiki.date`,
    // `wiki.template`) so a page created through `--node` comes back with the
    // same attributes the local store would keep.
    let attributes = attributes
        .iter()
        .filter_map(|entry| {
            let namespace = entry.get("namespace")?.as_str()?;
            let key = entry.get("key")?.as_str()?;
            if namespace == "wiki" && is_mapped_wiki_key(key) {
                return None;
            }
            let extra = entry
                .as_object()
                .map(|object| {
                    object
                        .iter()
                        .filter(|(key, _)| !matches!(key.as_str(), "namespace" | "key" | "value"))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            Some(Attribute {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
                value: entry.get("value")?.clone(),
                extra,
            })
        })
        .collect();
    Some(Content {
        id,
        content_type,
        title,
        body,
        format: attr_string("format"),
        language: attr_string("language"),
        kinds,
        tags: attr_strings("tags"),
        aliases: attr_strings("aliases"),
        attributes,
        extra: std::collections::BTreeMap::new(),
        // The node has edit tokens, not local revisions. Reads are snapshot
        // only, so every loaded Content starts at revision 1.
        rev: 1,
        created: attr_string("created_at").unwrap_or_default(),
        // The App API view carries the authoritative timestamps at the top
        // level as decimal strings (see docs/core/app-api.md). Older payloads
        // only had wiki.created_at / wiki.updated_at attributes; keep those as
        // the fallback. Number values are accepted as well.
        created_at: view_timestamp(view.get("created_at"))
            .or_else(|| view_timestamp(attr("created_at")))
            .unwrap_or(0),
        updated_at: view_timestamp(view.get("updated_at"))
            .or_else(|| view_timestamp(attr("updated_at")))
            .unwrap_or(0),
        updated_label: attr_string("updated_label").unwrap_or_default(),
        edit_token: view
            .get("edit_token")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned(),
        update_id: String::new(),
        body_update_id: view
            .get("body_update_id")
            .and_then(Json::as_str)
            .map(str::to_owned),
    })
}

/// Wiki attributes that `content_from_view` turns into dedicated `Content`
/// fields. Every other wiki attribute is kept in `Content::attributes`
/// verbatim.
fn is_mapped_wiki_key(key: &str) -> bool {
    matches!(
        key,
        "type"
            | "title"
            | "format"
            | "language"
            | "tags"
            | "aliases"
            | "created_at"
            | "updated_at"
            | "updated_label"
    )
}

/// One node subscription event after mapping to server Content.
pub(crate) enum NodeSubscriptionEvent {
    SnapshotChunk,
    SnapshotEnd(Vec<Content>),
    Changes {
        upserts: Vec<Content>,
        removes: Vec<String>,
    },
    Idle,
    ResetRequired,
}

pub(crate) trait NodeSubscriptionPump: Send {
    fn next(&mut self) -> RpcResult<NodeSubscriptionEvent>;
}

struct AdapterSubscriptionPump {
    adapter: NodeAdapter,
    subscription: Subscription,
}

impl NodeSubscriptionPump for AdapterSubscriptionPump {
    fn next(&mut self) -> RpcResult<NodeSubscriptionEvent> {
        let runtime = self.adapter.runtime.clone();
        let subscription = &mut self.subscription;
        let notification = self
            .adapter
            .call(move |client| runtime.block_on(client.subscription_next(subscription)))?;
        let contents = || {
            self.subscription
                .contents()
                .map(|contents| {
                    contents
                        .values()
                        .filter_map(content_from_view)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        Ok(match notification {
            SubscriptionNotification::SnapshotChunk => NodeSubscriptionEvent::SnapshotChunk,
            SubscriptionNotification::SnapshotEnd => NodeSubscriptionEvent::SnapshotEnd(contents()),
            SubscriptionNotification::Changes { upserted, removed } => {
                let map = self.subscription.contents().cloned().unwrap_or_default();
                let upserts = upserted
                    .iter()
                    .filter_map(|id| map.get(id))
                    .filter_map(content_from_view)
                    .collect::<Vec<_>>();
                let removes = removed.iter().map(|id| hex(&id.0)).collect::<Vec<_>>();
                NodeSubscriptionEvent::Changes { upserts, removes }
            }
            SubscriptionNotification::Idle => NodeSubscriptionEvent::Idle,
            SubscriptionNotification::ResetRequired => NodeSubscriptionEvent::ResetRequired,
        })
    }
}

/// Opens an independent node client and subscription for the server's pump.
/// It gets its own runtime, so waiting for a node subscription does not occupy
/// the runtime used by saves and reads.
pub(crate) fn open_node_subscription(
    dir: &Path,
    kind: Option<String>,
) -> RpcResult<Box<dyn NodeSubscriptionPump>> {
    let mut adapter = NodeAdapter::connect(dir).map_err(|error| {
        RpcError::new(
            503,
            format!("cannot connect node for subscription: {error}"),
        )
    })?;
    let condition = Condition::Kind(kind.unwrap_or_else(|| "wiki".to_owned()));
    let runtime = adapter.runtime.clone();
    let subscription =
        adapter.call(move |client| runtime.block_on(client.subscribe(condition.clone())))?;
    Ok(Box::new(AdapterSubscriptionPump {
        adapter,
        subscription,
    }))
}

impl NodeBackend for NodeAdapter {
    fn dir(&self) -> &Path {
        NodeAdapter::dir(self)
    }

    fn save_body(
        &mut self,
        id: &str,
        body: &str,
        expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        NodeAdapter::save_body(self, id, body, expected_body)
    }

    fn save_edits(
        &mut self,
        request_id: &str,
        operations: &[SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        NodeAdapter::save_edits(self, request_id, operations)
    }

    fn create_content(&mut self, content: &Content) -> RpcResult<Content> {
        NodeAdapter::create_content(self, content)
    }

    fn delete_content(&mut self, id: &str, expected_body: &str) -> RpcResult<()> {
        NodeAdapter::delete_content(self, id, expected_body)
    }

    fn update_meta(
        &mut self,
        id: &str,
        expected_body: &str,
        basis: &MetaBasis,
        update: &MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        NodeAdapter::update_meta(self, id, expected_body, basis, update)
    }

    fn search(&mut self, query: &str) -> RpcResult<Vec<String>> {
        NodeAdapter::search(self, query)
    }

    fn fetch_content(&mut self, id: &str) -> RpcResult<Content> {
        NodeAdapter::fetch_content(self, id)
    }

    fn load_settings(&mut self) -> RpcResult<Vec<Content>> {
        NodeAdapter::load_settings(self)
    }

    fn attachment_put(
        &mut self,
        id: &str,
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        NodeAdapter::attachment_put(self, id, prepared, bytes)
    }

    fn attachment_get(&mut self, id: &str) -> RpcResult<Vec<u8>> {
        NodeAdapter::attachment_get(self, id)
    }

    fn attachment_gc(&mut self, referenced: &BTreeSet<String>) -> RpcResult<Json> {
        NodeAdapter::attachment_gc(self, referenced)
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        NodeAdapter::write_unsupported(self, method)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_wiki_attributes_from_a_read_view() {
        let view = json!({
            "content": {
                "id": "3f2a9c1e00000000000000000000000000000000000000000000000000000001",
                "body": "# Hi\n",
                "kinds": ["wiki", "ledger"],
                "attributes": [
                    {"namespace": "wiki", "key": "type", "value": "snippet"},
                    {"namespace": "wiki", "key": "title", "value": "Journal"},
                    {"namespace": "wiki", "key": "format", "value": "hledger"},
                    {"namespace": "wiki", "key": "language", "value": "ledger"},
                    {"namespace": "wiki", "key": "tags", "value": ["money"]},
                    {"namespace": "wiki", "key": "updated_at", "value": 123},
                    {"namespace": "other", "key": "title", "value": "kept", "future": 7}
                ]
            },
            "edit_token": "00",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).unwrap();
        assert_eq!(content.content_type, "snippet");
        assert_eq!(content.title, "Journal");
        assert_eq!(content.format.as_deref(), Some("hledger"));
        assert_eq!(content.tags, ["money"]);
        assert_eq!(content.kinds, ["wiki", "ledger"]);
        assert_eq!(content.updated_at, 123);
        let other = content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == "other")
            .expect("non-wiki attribute survives the read view");
        assert_eq!(other.key, "title");
        assert_eq!(other.value, json!("kept"));
        assert_eq!(other.extra["future"], json!(7));
    }

    #[test]
    fn maps_string_encoded_updated_at_from_a_node_read_view() {
        let view = json!({
            "content": {
                "id": "3f2a9c1e00000000000000000000000000000000000000000000000000000001",
                "body": "body\n",
                "kinds": ["wiki"],
                "attributes": [
                    {"namespace": "wiki", "key": "type", "value": "page"},
                    {"namespace": "wiki", "key": "title", "value": "Page"},
                    {"namespace": "wiki", "key": "created_at", "value": "1700000000000000"},
                    {"namespace": "wiki", "key": "updated_at", "value": "1766000000000000"}
                ]
            },
            "edit_token": "00",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).expect("the view maps");
        assert_eq!(content.updated_at, 1_766_000_000_000_000);
        assert_eq!(content.created_at, 1_700_000_000_000_000);
    }

    #[test]
    fn top_level_view_timestamps_win_over_wiki_attributes() {
        let view = json!({
            "content": {
                "id": "4a22c8873b9f3168df0506494be1ad61b4ea0bc8e146921bd3f8334b67e7963d",
                "body": "",
                "kinds": ["harmion-settings"],
                "attributes": [
                    {"namespace": "wiki", "key": "created_at", "value": "100"},
                    {"namespace": "wiki", "key": "updated_at", "value": "100"}
                ]
            },
            "created_at": "200",
            "updated_at": "300",
            "edit_token": "00",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).expect("the view maps");
        assert_eq!(content.created_at, 200);
        assert_eq!(content.updated_at, 300);
    }

    #[test]
    fn a_cli_created_settings_view_takes_its_top_level_timestamps() {
        let view = json!({
            "content": {
                "id": "4a22c8873b9f3168df0506494be1ad61b4ea0bc8e146921bd3f8334b67e7963d",
                "body": "",
                "kinds": ["harmion-settings"],
                "attributes": [
                    {"namespace": "harmion", "key": "timezone", "value": "Asia/Tokyo"}
                ]
            },
            "created_at": "500",
            "updated_at": "600",
            "edit_token": "00",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).expect("the view maps");
        assert_eq!(content.created_at, 500);
        assert_eq!(content.updated_at, 600);
    }

    #[test]
    fn maps_an_imported_attachment_without_wiki_type_or_title() {
        // notes-import writes image Contents with kind=attachment/wiki and only
        // attachment.* attributes; the node view has no wiki.type or wiki.title.
        let view = json!({
            "content": {
                "id": "22".repeat(32),
                "body": "",
                "kinds": ["wiki", "attachment"],
                "attributes": [
                    {"namespace": "attachment", "key": "hash", "value": "ab".repeat(32)},
                    {"namespace": "attachment", "key": "binding", "value": "cd".repeat(32)},
                    {"namespace": "attachment", "key": "name", "value": "photo.png"},
                    {"namespace": "attachment", "key": "media_type", "value": "image/png"},
                    {"namespace": "attachment", "key": "size", "value": 123}
                ]
            },
            "edit_token": "11",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).unwrap();
        assert_eq!(content.content_type, "attachment");
        assert_eq!(content.title, "photo.png");
        let attribute = |key: &str| {
            content
                .attributes
                .iter()
                .find(|attribute| attribute.namespace == "attachment" && attribute.key == key)
                .map(|attribute| attribute.value.clone())
        };
        assert_eq!(attribute("media_type"), Some(json!("image/png")));
        assert_eq!(attribute("binding"), Some(json!("cd".repeat(32))));
    }

    #[test]
    fn read_view_keeps_daily_page_attributes_that_have_no_dedicated_field() {
        let view = json!({
            "content": {
                "id": "3f2a9c1e00000000000000000000000000000000000000000000000000000001",
                "body": "",
                "kinds": ["wiki", "template"],
                "attributes": [
                    {"namespace": "wiki", "key": "type", "value": "page"},
                    {"namespace": "wiki", "key": "title", "value": "2026-12-25"},
                    {"namespace": "wiki", "key": "period", "value": "daily"},
                    {"namespace": "wiki", "key": "date", "value": "2026-12-25"},
                    {"namespace": "wiki", "key": "template", "value": "daily-template"},
                    {"namespace": "user", "key": "status", "value": "active", "future": 3},
                    {"namespace": "attachment", "key": "size", "value": 12}
                ]
            },
            "edit_token": "11",
            "conflicts": [],
            "deletion_conflict": false
        });
        let content = content_from_view(&view).unwrap();
        assert_eq!(content.kinds, ["wiki", "template"]);
        assert_eq!(content.title, "2026-12-25");
        let attribute = |namespace: &str, key: &str| {
            content
                .attributes
                .iter()
                .find(|attribute| attribute.namespace == namespace && attribute.key == key)
        };
        assert_eq!(
            attribute("wiki", "period").map(|attribute| attribute.value.clone()),
            Some(json!("daily"))
        );
        assert_eq!(
            attribute("wiki", "date").map(|attribute| attribute.value.clone()),
            Some(json!("2026-12-25"))
        );
        assert_eq!(
            attribute("wiki", "template").map(|attribute| attribute.value.clone()),
            Some(json!("daily-template"))
        );
        let user = attribute("user", "status").expect("user attribute survives the read view");
        assert_eq!(user.value, json!("active"));
        assert_eq!(user.extra["future"], json!(3));
        assert_eq!(
            attribute("attachment", "size").map(|attribute| attribute.value.clone()),
            Some(json!(12))
        );
        assert!(
            attribute("wiki", "title").is_none(),
            "mapped wiki keys are not duplicated"
        );
        assert!(
            attribute("wiki", "type").is_none(),
            "mapped wiki keys are not duplicated"
        );
    }

    #[test]
    fn create_fields_carry_daily_page_attributes_and_template_kind() {
        let content = Content {
            id: "3f2a9c1e00000000000000000000000000000000000000000000000000000001".into(),
            content_type: "page".into(),
            title: "2026-12-25".into(),
            body: "# 2026-12-25\n".into(),
            format: None,
            language: None,
            kinds: vec!["wiki".into(), "template".into()],
            tags: vec![],
            aliases: vec![],
            attributes: vec![
                Attribute::new("wiki", "period", json!("daily")),
                Attribute::new("wiki", "date", json!("2026-12-25")),
                Attribute::new("wiki", "template", json!("daily-template")),
                Attribute::new("user", "status", json!("active")),
            ],
            extra: std::collections::BTreeMap::new(),
            rev: 1,
            created: "2026-12-25".into(),
            created_at: 0,
            updated_at: 5,
            updated_label: "now".into(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        let fields = create_fields(&content).unwrap();
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(true));
        assert_eq!(fields[&Field::Kind("template".into())], Value::Kind(true));
        let attribute = |namespace: &str, key: &str| {
            fields[&Field::Attribute {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
            }]
                .clone()
        };
        assert_eq!(
            attribute("wiki", "period"),
            Value::Attribute(AttributeValue::String("daily".into()))
        );
        assert_eq!(
            attribute("wiki", "date"),
            Value::Attribute(AttributeValue::String("2026-12-25".into()))
        );
        assert_eq!(
            attribute("wiki", "template"),
            Value::Attribute(AttributeValue::String("daily-template".into()))
        );
        assert_eq!(
            attribute("user", "status"),
            Value::Attribute(AttributeValue::String("active".into()))
        );
    }

    #[test]
    fn create_fields_omit_wiki_metadata_for_standalone_settings() {
        let mut content = Content::fixture(
            "4a22c8873b9f3168df0506494be1ad61b4ea0bc8e146921bd3f8334b67e7963d",
            "page",
            "Harmion Settings",
            "\n".to_owned(),
        );
        content.kinds = vec![HARMION_SETTINGS_KIND.to_owned()];
        content.attributes = vec![Attribute::new("harmion", "timezone", json!("Asia/Tokyo"))];
        let fields = create_fields(&content).unwrap();
        assert!(
            !fields.keys().any(|field| matches!(
                field,
                Field::Attribute { namespace, .. } if namespace == "wiki"
            )),
            "settings Contents carry no wiki.* metadata: {fields:?}"
        );
        assert_eq!(
            fields[&Field::Kind(HARMION_SETTINGS_KIND.to_owned())],
            Value::Kind(true)
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "harmion".to_owned(),
                key: "timezone".to_owned(),
            }],
            Value::Attribute(AttributeValue::String("Asia/Tokyo".into()))
        );
        assert_eq!(fields[&Field::Body], Value::Body("\n".into()));
    }

    #[test]
    fn attribute_update_fields_only_emit_changed_and_removed_entries() {
        let current = vec![
            Attribute::new("user", "status", json!("draft")),
            Attribute::new("user", "keep", json!(1)),
            Attribute::new("attachment", "old", json!(true)),
        ];
        let desired = vec![
            Attribute::new("user", "status", json!("done")),
            Attribute::new("user", "keep", json!(1)),
            Attribute::new("user", "new", json!({"nested": [1]})),
        ];
        let fields = attribute_update_fields(&current, &desired);
        assert_eq!(
            fields.len(),
            3,
            "changed, added and removed only: {fields:?}"
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "status".into(),
            }],
            Value::Attribute(AttributeValue::String("done".into()))
        );
        assert!(matches!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "new".into(),
            }],
            Value::Attribute(AttributeValue::Object(_))
        ));
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "attachment".into(),
                key: "old".into(),
            }],
            Value::Absent
        );
        assert!(!fields.contains_key(&Field::Attribute {
            namespace: "user".into(),
            key: "keep".into(),
        }));
        assert!(attribute_update_fields(&desired, &desired).is_empty());
    }

    #[test]
    fn meta_edit_fields_combine_wiki_metadata_and_attributes_in_one_edit() {
        let current = Content::fixture("p-meta", "page", "Old", "body\n".to_owned());
        let mut current = current;
        current.tags = vec!["old".into()];
        current.aliases = vec!["old-alias".into()];
        current.attributes = vec![
            Attribute::new("user", "status", json!("draft")),
            Attribute::new("user", "keep", json!(1)),
        ];
        let attributes = vec![
            Attribute::new("user", "status", json!("done")),
            Attribute::new("user", "keep", json!(1)),
            Attribute::new("user", "new", json!("value")),
        ];
        let fields = meta_edit_fields(
            &current,
            Some("New"),
            Some(&["new".to_owned()]),
            Some(&["new-alias".to_owned()]),
            Some(&attributes),
        );
        let wiki = |key: &str| Field::Attribute {
            namespace: "wiki".into(),
            key: key.into(),
        };
        assert_eq!(
            fields[&wiki("title")],
            Value::Attribute(AttributeValue::String("New".into()))
        );
        assert_eq!(
            fields[&wiki("tags")],
            Value::Attribute(AttributeValue::Array(vec![AttributeValue::String(
                "new".into()
            )]))
        );
        assert_eq!(
            fields[&wiki("aliases")],
            Value::Attribute(AttributeValue::Array(vec![AttributeValue::String(
                "new-alias".into()
            )]))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "status".into(),
            }],
            Value::Attribute(AttributeValue::String("done".into()))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "new".into(),
            }],
            Value::Attribute(AttributeValue::String("value".into()))
        );
        assert!(!fields.contains_key(&Field::Attribute {
            namespace: "user".into(),
            key: "keep".into(),
        }));
        assert!(
            meta_edit_fields(
                &current,
                Some("Old"),
                Some(&["old".to_owned()]),
                Some(&["old-alias".to_owned()]),
                Some(&current.attributes),
            )
            .is_empty(),
            "unchanged fields produce an empty update"
        );
    }

    #[test]
    fn meta_conflict_fields_only_report_fields_being_overwritten() {
        let basis = MetaBasis {
            title: "Local".into(),
            tags: vec!["local".into()],
            aliases: vec!["local-alias".into()],
            attributes: vec![Attribute::new("user", "status", json!("draft"))],
        };
        let mut current = Content::fixture("p-meta", "page", "Remote", "body\n".to_owned());
        current.tags = vec!["remote".into()];
        current.aliases = vec!["remote-alias".into()];
        current.attributes = vec![Attribute::new("user", "status", json!("done"))];

        assert!(
            meta_conflict_fields(&basis, &current, None, None, None, None).is_empty(),
            "fields that are not overwritten do not conflict"
        );
        let fields = meta_conflict_fields(
            &basis,
            &current,
            Some("Local New"),
            Some(&["local-new".to_owned()]),
            Some(&["local-new-alias".to_owned()]),
            Some(&[Attribute::new("user", "status", json!("final"))]),
        );
        assert_eq!(fields.len(), 4);
        for kind in ["title", "tags", "aliases", "attributes"] {
            assert!(
                fields.iter().any(|field| field["field"]["type"] == kind),
                "missing {kind}: {fields:?}"
            );
        }
        let title = fields
            .iter()
            .find(|field| field["field"]["type"] == "title")
            .unwrap();
        assert_eq!(title["current"], "Remote");
        assert_eq!(title["provided"], "Local New");

        let same = MetaBasis {
            title: current.title.clone(),
            tags: current.tags.clone(),
            aliases: current.aliases.clone(),
            attributes: current.attributes.clone(),
        };
        assert!(
            meta_conflict_fields(
                &same,
                &current,
                Some("Local New"),
                Some(&["local-new".to_owned()]),
                Some(&["local-new-alias".to_owned()]),
                Some(&[Attribute::new("user", "status", json!("final"))]),
            )
            .is_empty(),
            "an unchanged basis matches the latest view"
        );
    }

    #[test]
    fn conflicted_operation_data_translates_node_conflict_fields() {
        let saved = NodeSavedOperation {
            update_id: "11".repeat(32),
            edit_token: "22".repeat(32),
            body_update_id: None,
            conflicts: vec![
                json!({"type": "body"}),
                json!({"type": "attribute", "namespace": "wiki", "key": "title"}),
            ],
            conflicts_omitted: false,
            deletion_conflict: false,
            updated_at: 0,
            view: None,
        };
        let error = saved.conflict_error("p-meta");
        assert_eq!(error.code, 409);
        let data = error.data.unwrap();
        assert_eq!(data["type"], "revision_conflict");
        let fields = data["fields"].as_array().unwrap();
        assert!(fields.iter().any(|field| field["field"]["type"] == "body"));
        assert!(fields.iter().any(|field| field["field"]["type"] == "title"));
    }

    #[test]
    fn create_fields_include_wiki_attributes_and_kinds() {
        let content = Content {
            id: "3f2a9c1e00000000000000000000000000000000000000000000000000000001".into(),
            content_type: "snippet".into(),
            title: "Journal".into(),
            body: "x".into(),
            format: Some("hledger".into()),
            language: Some("ledger".into()),
            kinds: vec!["wiki".into(), "ledger".into()],
            tags: vec!["money".into()],
            aliases: vec![],
            attributes: vec![],
            extra: std::collections::BTreeMap::new(),
            rev: 1,
            created: "2026-11-23".into(),
            created_at: 0,
            updated_at: 5,
            updated_label: "now".into(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        let fields = create_fields(&content).unwrap();
        assert_eq!(fields[&Field::Body], Value::Body("x".into()));
        assert_eq!(fields[&Field::Kind("ledger".into())], Value::Kind(true));
        let title = Field::Attribute {
            namespace: "wiki".into(),
            key: "title".into(),
        };
        assert_eq!(
            fields[&title],
            Value::Attribute(AttributeValue::String("Journal".into()))
        );
        let tags = Field::Attribute {
            namespace: "wiki".into(),
            key: "tags".into(),
        };
        assert_eq!(
            fields[&tags],
            Value::Attribute(AttributeValue::Array(vec![AttributeValue::String(
                "money".into()
            )]))
        );
    }

    #[test]
    fn create_fields_carry_non_wiki_attributes() {
        let content = Content {
            id: "3f2a9c1e00000000000000000000000000000000000000000000000000000001".into(),
            content_type: "attachment".into(),
            title: "photo.png".into(),
            body: String::new(),
            format: None,
            language: None,
            kinds: vec!["wiki".into(), "attachment".into()],
            tags: vec![],
            aliases: vec![],
            attributes: vec![
                Attribute {
                    namespace: "attachment".into(),
                    key: "size".into(),
                    value: json!(3),
                    extra: std::collections::BTreeMap::from([("future".into(), json!(1))]),
                },
                Attribute {
                    namespace: "attachment".into(),
                    key: "meta".into(),
                    value: json!({"nested": [true, null]}),
                    extra: std::collections::BTreeMap::new(),
                },
            ],
            extra: std::collections::BTreeMap::new(),
            rev: 1,
            created: "2026-11-23".into(),
            created_at: 0,
            updated_at: 5,
            updated_label: "now".into(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        let fields = create_fields(&content).unwrap();
        let size = Field::Attribute {
            namespace: "attachment".into(),
            key: "size".into(),
        };
        assert_eq!(
            fields[&size],
            Value::Attribute(AttributeValue::Number(3u64.into()))
        );
        let meta = Field::Attribute {
            namespace: "attachment".into(),
            key: "meta".into(),
        };
        assert!(matches!(
            fields[&meta],
            Value::Attribute(AttributeValue::Object(_))
        ));
    }

    #[test]
    fn maps_explicit_http_failures_without_leaking_tokens() {
        let dir = Path::new("/tmp/node");
        assert_eq!(
            map_client_error(ClientError::api_status(403), dir).code,
            403
        );
        assert_eq!(
            map_client_error(ClientError::api_status(410), dir).code,
            410
        );
        assert_eq!(
            map_client_error(ClientError::api_status(413), dir).code,
            413
        );
        assert_eq!(
            map_client_error(ClientError::api_status(429), dir).code,
            429
        );
        assert_eq!(
            map_client_error(ClientError::api_status(401), dir).code,
            401
        );
        let error = map_client_error(ClientError::Transport, dir);
        assert_eq!(error.code, 503);
        assert!(!error.message.contains("1111"));
    }
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    fn read_view(body: &str, token: &str, body_update_id: &str) -> Json {
        json!({
            "content": {
                "id": "3f2a9c1e00000000000000000000000000000000000000000000000000000001",
                "body": body,
                "kinds": ["wiki"],
                "attributes": [
                    {"namespace": "wiki", "key": "type", "value": "page"},
                    {"namespace": "wiki", "key": "title", "value": "Page"},
                    {"namespace": "wiki", "key": "updated_at", "value": 44}
                ]
            },
            "edit_token": token,
            "body_update_id": body_update_id,
            "conflicts": [],
            "deletion_conflict": false
        })
    }

    #[test]
    fn a_view_omitted_save_receipt_keeps_the_next_token_and_update_id() {
        let update_id = "22".repeat(32);
        let token = "33".repeat(32);
        let value = json!({
            "update_id": update_id,
            "saved": true,
            "edit_token": token,
            "created_at": "4",
            "updated_at": "7",
            "conflicts": [],
            "deletion_conflict": false,
            "view": null
        });
        let saved = saved_operation(&value).unwrap();
        assert_eq!(saved.status(), SaveStatus::Saved);
        assert_eq!(saved.edit_token, token);
        assert_eq!(saved.body_update_id.as_deref(), Some(update_id.as_str()));
        assert_eq!(saved.updated_at, 7);
        assert!(saved.view.is_none());

        let omitted = json!({
            "update_id": update_id,
            "saved": true,
            "edit_token": token,
            "created_at": "4",
            "updated_at": "7",
            "conflicts": [],
            "conflicts_omitted": true,
            "deletion_conflict": false,
            "view": null
        });
        let saved = saved_operation(&omitted).unwrap();
        assert_eq!(saved.status(), SaveStatus::Conflicted);
        assert!(saved.body_update_id.is_none());
        assert!(saved.conflicts_omitted);
    }

    #[test]
    fn a_conflicting_node_save_is_not_an_ordinary_success() {
        let conflict = json!({"type": "body"});
        let value = json!({
            "update_id": "44".repeat(32),
            "saved": true,
            "edit_token": "55".repeat(32),
            "created_at": "4",
            "updated_at": "7",
            "conflicts": [conflict],
            "deletion_conflict": false,
            "view": read_view("other\n", &"55".repeat(32), &"66".repeat(32))
        });
        let saved = saved_operation(&value).unwrap();
        assert_eq!(saved.status(), SaveStatus::Conflicted);
        assert_eq!(saved.conflicts, vec![conflict]);
        assert_eq!(saved.body_update_id, Some("66".repeat(32)));
        assert_eq!(saved.view.unwrap().body, "other\n");
    }

    #[test]
    fn node_token_expiry_and_reused_request_are_distinct_rejections() {
        let expired = ClientError::Api(harmion_client::ApiError {
            status: 410,
            code: Some(ApiErrorCode::TokenExpired),
            index: None,
            body: Vec::new(),
        });
        let error = map_client_error(expired, Path::new("/tmp/node"));
        assert_eq!(error.code, 410);
        let data = error.data.unwrap();
        assert_eq!(data["type"], "token_expired");
        assert_eq!(data["accepted"], false);

        let reused = ClientError::Api(harmion_client::ApiError {
            status: 409,
            code: Some(ApiErrorCode::RequestIdReuse),
            index: None,
            body: Vec::new(),
        });
        let error = map_client_error(reused, Path::new("/tmp/node"));
        assert_eq!(error.code, 409);
        assert_eq!(error.data.unwrap()["type"], "request_id_reuse");

        let conflict = ClientError::Api(harmion_client::ApiError {
            status: 409,
            code: Some(ApiErrorCode::BatchConflict),
            index: Some(1),
            body: Vec::new(),
        });
        let error = map_client_error(conflict, Path::new("/tmp/node"));
        assert_eq!(error.code, 409);
        assert_eq!(error.data.unwrap()["type"], "revision_conflict");
    }

    #[test]
    fn a_batch_request_carries_one_request_id_and_each_edit_token() {
        let request_id = "88".repeat(32);
        let operations = [
            SaveOperation {
                id: "aa".repeat(32),
                edit_token: "11".repeat(32),
                body: "one\n".to_owned(),
            },
            SaveOperation {
                id: "bb".repeat(32),
                edit_token: "22".repeat(32),
                body: "two\n".to_owned(),
            },
        ];
        let batch =
            node_batch_request(RequestId(unhex::<32>(&request_id).unwrap()), &operations).unwrap();
        assert_eq!(hex(&batch.request_id.0), request_id);
        assert_eq!(batch.operations.len(), 2);
        for (operation, built) in operations.iter().zip(&batch.operations) {
            assert_eq!(hex(&built.content_id.0), operation.id);
            match &built.command {
                Command::Edit { token, fields } => {
                    assert_eq!(token.0, unhex::<32>(&operation.edit_token).unwrap());
                    assert_eq!(fields[&Field::Body], Value::Body(operation.body.clone()));
                }
                _ => panic!("batch must send an Edit"),
            }
        }
    }

    #[test]
    fn a_batch_receipt_keeps_each_update_and_falls_back_when_a_view_is_missing() {
        let operations = [
            SaveOperation {
                id: "aa".repeat(32),
                edit_token: "11".repeat(32),
                body: "one\n".to_owned(),
            },
            SaveOperation {
                id: "bb".repeat(32),
                edit_token: "22".repeat(32),
                body: "two\n".to_owned(),
            },
        ];
        let items = [
            json!({"update_id": "cc".repeat(32), "edit_token": "33".repeat(32)}),
            json!({"update_id": "dd".repeat(32), "edit_token": "44".repeat(32)}),
        ];
        let mut view = read_view("two\n", &"44".repeat(32), &"ee".repeat(32));
        view["content"]["id"] = json!("bb".repeat(32));
        let content = content_from_view(&view).unwrap();
        let built = batch_saved_operations(&operations, &items, &[None, Some(content)]).unwrap();
        assert_eq!(built.len(), 2);
        assert_eq!(built[0].body_update_id, Some("cc".repeat(32)));
        assert_eq!(built[0].edit_token, "33".repeat(32));
        assert_eq!(built[1].body_update_id, Some("ee".repeat(32)));
        assert_eq!(built[1].view.as_ref().unwrap().body, "two\n");

        let short = batch_saved_operations(&operations, &items[..1], &[None, None]).unwrap_err();
        assert_eq!(short.code, 502);
    }

    fn attachment_descriptor_request(
        id: &str,
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
    ) -> SaveRequest {
        let content_id = parse_content_id(id).unwrap();
        let mut fields = BTreeMap::new();
        fields.insert(Field::Body, Value::Body(String::new()));
        fields.insert(Field::Kind("attachment".to_owned()), Value::Kind(true));
        fields.insert(Field::Kind("wiki".to_owned()), Value::Kind(true));
        let attr = |key: &str, value: AttributeValue| {
            (
                Field::Attribute {
                    namespace: "attachment".to_owned(),
                    key: key.to_owned(),
                },
                Value::Attribute(value),
            )
        };
        for (key, value) in [
            ("hash", prepared.hash.clone()),
            ("binding", crate::attachments::binding(id, bytes)),
            ("name", prepared.name.clone()),
            ("media_type", prepared.media_type.clone()),
        ] {
            let (field, value) = attr(key, AttributeValue::String(value));
            fields.insert(field, value);
        }
        let (field, value) = attr(
            "size",
            AttributeValue::Number(Number::from(bytes.len() as u64)),
        );
        fields.insert(field, value);
        SaveRequest {
            request_id: RequestId([1; 32]),
            content_id: ContentId(content_id),
            command: Command::Create { fields },
        }
    }

    fn set_attachment_field(request: &mut SaveRequest, key: &str, value: AttributeValue) {
        let Command::Create { fields } = &mut request.command else {
            panic!("test descriptor is Create");
        };
        fields.insert(
            Field::Attribute {
                namespace: "attachment".to_owned(),
                key: key.to_owned(),
            },
            Value::Attribute(value),
        );
    }

    #[test]
    fn an_attachment_descriptor_must_match_the_upload_and_stay_a_create() {
        let bytes = b"original image bytes";
        let prepared = crate::store::prepare_attachment("photo.png", "image/png", bytes).unwrap();
        let id = "ab".repeat(32);
        let content_id = parse_content_id(&id).unwrap();
        let valid = attachment_descriptor_request(&id, &prepared, bytes);
        validate_attachment_descriptor(content_id, &id, &prepared, bytes, &valid).unwrap();

        let check = |request: SaveRequest, expected: &str| {
            let error = validate_attachment_descriptor(content_id, &id, &prepared, bytes, &request)
                .unwrap_err();
            let data = error.data.expect("validation error carries data");
            assert_eq!(error.code, 502);
            assert_eq!(data["type"], "node_validation_failed");
            assert_eq!(data["check"], expected);
            assert_eq!(data["retryable"], false);
            assert_eq!(data["transient"], false);
        };

        let mut wrong_id = valid.clone();
        wrong_id.content_id = ContentId([0; 32]);
        check(wrong_id, "descriptor_content_id");

        let mut edit = valid.clone();
        edit.command = Command::Edit {
            token: EditToken(vec![1; 32]),
            fields: BTreeMap::new(),
        };
        check(edit, "descriptor_command");

        let mut wrong_hash = valid.clone();
        set_attachment_field(
            &mut wrong_hash,
            "hash",
            AttributeValue::String("00".repeat(32)),
        );
        check(wrong_hash, "descriptor_hash");

        let mut wrong_binding = valid.clone();
        set_attachment_field(
            &mut wrong_binding,
            "binding",
            AttributeValue::String("00".repeat(32)),
        );
        check(wrong_binding, "descriptor_binding");

        let mut wrong_size = valid.clone();
        set_attachment_field(
            &mut wrong_size,
            "size",
            AttributeValue::Number(Number::from(1u64)),
        );
        check(wrong_size, "descriptor_size");

        let mut wrong_name = valid.clone();
        set_attachment_field(
            &mut wrong_name,
            "name",
            AttributeValue::String("other.png".to_owned()),
        );
        check(wrong_name, "descriptor_name");

        let mut wrong_media = valid.clone();
        set_attachment_field(
            &mut wrong_media,
            "media_type",
            AttributeValue::String("image/jpeg".to_owned()),
        );
        check(wrong_media, "descriptor_media_type");
    }

    #[test]
    fn a_receipt_without_a_view_rebuilds_the_attachment_from_the_descriptor() {
        let bytes = b"original image bytes";
        let prepared = crate::store::prepare_attachment("photo.png", "image/png", bytes).unwrap();
        let id = "ab".repeat(32);
        let mut request = attachment_descriptor_request(&id, &prepared, bytes);
        {
            let Command::Create { fields } = &mut request.command else {
                panic!("test descriptor is Create");
            };
            fields.insert(
                Field::Attribute {
                    namespace: "attachment".to_owned(),
                    key: "width".to_owned(),
                },
                Value::Attribute(AttributeValue::Number(Number::from(6u64))),
            );
            fields.insert(
                Field::Attribute {
                    namespace: "attachment".to_owned(),
                    key: "height".to_owned(),
                },
                Value::Attribute(AttributeValue::Number(Number::from(4u64))),
            );
        }
        let Command::Create { fields } = &request.command else {
            panic!("test descriptor is Create");
        };
        let token = "33".repeat(32);
        let content = content_from_create_fields(&id, fields, &token).unwrap();
        assert_eq!(content.id, id);
        assert_eq!(content.content_type, "attachment");
        assert_eq!(content.title, "photo.png");
        assert!(content.kinds.contains(&"attachment".to_owned()));
        assert!(content.kinds.contains(&"wiki".to_owned()));
        assert_eq!(content.edit_token, token);
        assert!(attachment_content_matches_prepared(
            &content, &prepared, bytes
        ));
        assert_eq!(
            attachment_attribute(&content, "width").and_then(Json::as_u64),
            Some(6)
        );
        assert_eq!(
            attachment_attribute(&content, "height").and_then(Json::as_u64),
            Some(4)
        );

        validate_attachment_view_id(&content, &id).unwrap();
        let mismatch = validate_attachment_view_id(&content, &"cd".repeat(32)).unwrap_err();
        let data = mismatch.data.expect("view mismatch carries data");
        assert_eq!(mismatch.code, 502);
        assert_eq!(data["type"], "node_validation_failed");
        assert_eq!(data["check"], "view_content_id");
        assert_eq!(data["retryable"], false);
    }

    #[test]
    fn transient_node_failures_and_permanent_rejections_are_distinguishable() {
        let dir = Path::new("/tmp/node");
        for status in [500, 502, 503, 504] {
            let error = map_client_error(ClientError::api_status(status), dir);
            assert_eq!(error.code, 503);
            let data = error.data.expect("transient error carries data");
            assert_eq!(data["type"], "node_unavailable");
            assert_eq!(data["node_status"], status);
            assert_eq!(data["retryable"], true);
            assert_eq!(data["transient"], true);
        }
        let rate_limited = map_client_error(ClientError::api_status(429), dir);
        assert_eq!(rate_limited.code, 429);
        let data = rate_limited.data.expect("rate limit carries data");
        assert_eq!(data["type"], "node_rate_limited");
        assert_eq!(data["node_status"], 429);
        assert_eq!(data["retryable"], true);
        assert_eq!(data["transient"], true);

        for (status, code, kind) in [
            (400, 400, "node_request_invalid"),
            (403, 403, "node_forbidden"),
            (404, 404, "node_not_found"),
            (413, 413, "node_payload_too_large"),
        ] {
            let error = map_client_error(ClientError::api_status(status), dir);
            assert_eq!(error.code, code);
            let data = error.data.expect("rejection carries data");
            assert_eq!(data["type"], kind);
            assert_eq!(data["node_status"], status);
            assert_eq!(data["retryable"], false);
            assert_eq!(data["transient"], false);
        }
        let rejected = map_client_error(ClientError::api_status(501), dir);
        assert_eq!(rejected.code, 502);
        let data = rejected.data.expect("rejection carries data");
        assert_eq!(data["type"], "node_request_rejected");
        assert_eq!(data["node_status"], 501);
        assert_eq!(data["retryable"], false);

        let transport = map_client_error(ClientError::Transport, dir);
        assert_eq!(transport.code, 503);
        let data = transport.data.expect("transport carries data");
        assert_eq!(data["type"], "node_unavailable");
        assert_eq!(data["retryable"], true);

        let validation = node_validation_error("bad view", "view_content_id");
        let data = validation.data.expect("validation carries data");
        assert_eq!(validation.code, 502);
        assert_eq!(data["type"], "node_validation_failed");
        assert_eq!(data["retryable"], false);
    }

    #[test]
    fn search_fields_match_the_folio_contract() {
        let fields = search_fields();
        let keys: Vec<_> = fields
            .iter()
            .map(|field| match field {
                SearchField::Attribute { namespace, key } => format!("{namespace}.{key}"),
                SearchField::Body => "body".to_owned(),
            })
            .collect();
        assert_eq!(
            keys,
            [
                "wiki.title",
                "wiki.aliases",
                "wiki.name",
                "wiki.format",
                "wiki.language",
                "body",
            ]
        );
    }
}
