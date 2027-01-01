use super::*;
use crate::source::InterpreterRpcError;
use anti_webui::core::Ui;
use anti_webui::core::event::*;
use anti_webui::core::geometry::{PointF, Scale, SizeI};
use anti_webui::core::tree::{Document, NodeId, NodeKind, with_doc};
use serde_json::{Value, json};

type Normalizer = Box<dyn Fn(&str) -> String>;
type EditorProbe = (Rc<RefCell<Vec<(String, String)>>>, Rc<Cell<bool>>);
type SettingsUpdates = Vec<Vec<(String, Option<String>)>>;

/// The 409 shapes the two backends send: the store's `fields[]`, the node
/// backend's `save_body` singular `field`, and the node `update_meta`
/// conflict with no `data` at all.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConflictShape {
    Store,
    NodeField,
    NodeBare,
}

struct FakeSource {
    summaries: RefCell<Vec<Summary>>,
    workspaces: RefCell<BTreeMap<String, Workspace>>,
    saves: RefCell<Vec<(String, u64, String)>>,
    title_updates: RefCell<Vec<(String, u64, String)>>,
    attribute_updates: RefCell<Vec<(String, u64, Vec<Attribute>)>>,
    deletes: RefCell<Vec<(String, u64)>>,
    save_attempts: Cell<usize>,
    workspace_calls: Cell<usize>,
    search_calls: RefCell<Vec<String>>,
    provider_calls: RefCell<Vec<InterpreterCallRequest>>,
    provider_cancel_calls: RefCell<Vec<String>>,
    provider_results: RefCell<BTreeMap<String, InterpreterCallResult>>,
    provider_failure: RefCell<Option<InterpreterCallError>>,
    attachments: RefCell<BTreeMap<String, Vec<u8>>>,
    attachment_puts: RefCell<Vec<(String, String, Vec<u8>)>>,
    attachment_gets: Cell<usize>,
    attachment_failures: RefCell<BTreeMap<(String, String), AttachmentFailure>>,
    fail_attachment_get: Cell<bool>,
    fail_attachment_put: Cell<bool>,
    next_attachment: Cell<usize>,
    next_page: Cell<usize>,
    session: RefCell<Option<SessionFile>>,
    frecency: RefCell<Vec<FrecencyEntry>>,
    fail_save: Cell<bool>,
    /// Raw message returned by a failed save; defaults to "offline save".
    save_error_message: RefCell<Option<String>>,
    fail_load: Cell<bool>,
    fail_refresh: Cell<bool>,
    fail_search: Cell<bool>,
    fail_create: Cell<bool>,
    fail_title: Cell<bool>,
    conflict_title: Cell<bool>,
    fail_delete: Cell<bool>,
    conflict_delete: Cell<bool>,
    /// A body save answers 409 `revision_conflict` with the fields below.
    conflict_save: Cell<bool>,
    conflict_fields: RefCell<Vec<&'static str>>,
    conflict_shape: Cell<ConflictShape>,
    status: Cell<Source>,
    normalize: RefCell<Option<Normalizer>>,
    /// The exact plans received under the new save contract.
    save_plans: RefCell<Vec<WritePlan>>,
    /// Result of an accepted request, used to answer a retry without
    /// applying the write twice.
    receipts: RefCell<BTreeMap<String, (String, WriteReceipt)>>,
    save_sequence: Cell<u64>,
    /// The next write is accepted and applied but its response is lost.
    drop_receipt_once: Cell<bool>,
    /// The next write is rejected with 410 token_expired (not accepted).
    expire_once: Cell<bool>,
    /// The next write is accepted as a conflict candidate.
    conflicted_accept: Cell<bool>,
    /// Conflict fields reported by that conflicted receipt.
    conflicted_fields: RefCell<Vec<&'static str>>,
    /// Omit the conflict field list from that receipt.
    conflicts_omitted: Cell<bool>,
    /// Model a server that answers a missing save target with 404 instead
    /// of the local store's 409 deletion conflict.
    save_missing_as_not_found: Cell<bool>,
    /// Runs while save_plan is inside the "network" call, to model local
    /// input arriving before the receipt returns.
    during_save: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Runs while update_title is inside the "network" call, to model a
    /// newer title change arriving before the response is applied.
    during_title_update: RefCell<Option<Box<dyn FnOnce()>>>,
    subscription_checkpoints: RefCell<BTreeMap<String, SubscriptionCheckpoint>>,
    settings: RefCell<ResolvedSettings>,
    settings_updates: RefCell<SettingsUpdates>,
}

fn fake_outline(body: &str) -> Vec<OutlineItem> {
    harmion_wiki_core::outline(body)
        .into_iter()
        .map(|item| OutlineItem {
            level: item.level,
            title: item.title,
            line: item.line,
        })
        .collect()
}

fn apply_fake_setting(settings: &mut ResolvedSettings, key: &str, value: Option<&str>) {
    let value = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    match key {
        HARMION_TIMEZONE => settings.timezone = value,
        HARMION_DAY_START => {
            settings.day_start = value
                .as_deref()
                .and_then(harmion_wiki_core::harmion_settings::parse_day_start);
        }
        FOLIO_DAILY_TEMPLATE => settings.folio_daily_template = value,
        FOLIO_NEW_PAGE_TEMPLATE => settings.folio_new_page_template = value,
        FOLIO_HOME_SORT => settings.folio_home_sort = value,
        _ => {}
    }
}

impl FakeSource {
    /// Adds one page with explicit kinds and attributes for tests.
    fn seed_page(
        &self,
        id: &str,
        title: &str,
        body: &str,
        kinds: &[&str],
        attributes: &[(&str, &str, &str)],
    ) {
        let mut content = Content {
            id: id.to_owned(),
            content_type: "page".to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            format: None,
            language: None,
            kinds: kinds.iter().map(|kind| (*kind).to_owned()).collect(),
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: attributes
                .iter()
                .map(|(namespace, key, value)| attribute_string_value(namespace, key, value))
                .collect(),
            extra: BTreeMap::new(),
            rev: 1,
            created: String::new(),
            created_at: 0,
            updated_at: 0,
            updated_label: String::new(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        Self::rotate_fake_identity(&mut content, true);
        self.summaries
            .borrow_mut()
            .insert(0, Summary::from(&content));
        let info = PageInfo {
            attributes: content.attributes.clone(),
            ..Default::default()
        };
        self.workspaces.borrow_mut().insert(
            id.to_owned(),
            Workspace {
                page: content,
                before: Vec::new(),
                after: Vec::new(),
                snippet: None,
                embeds: Vec::new(),
                outline: fake_outline(body),
                links: Links::default(),
                related: Vec::new(),
                recent: Vec::new(),
                info,
            },
        );
    }

    fn rotate_fake_identity(content: &mut Content, body_changed: bool) {
        content.update_id = format!("{}:u{}", content.id, content.rev);
        content.edit_token = format!("{}:t{}", content.id, content.rev);
        if body_changed || content.body_update_id.is_none() {
            content.body_update_id = Some(content.update_id.clone());
        }
    }

    fn plan_fingerprint(plan: &WritePlan) -> String {
        plan.operations
            .iter()
            .map(|operation| {
                format!(
                    "{}:{}:{}",
                    operation.id, operation.basis.edit_token, operation.body
                )
            })
            .collect::<Vec<_>>()
            .join("\u{1f}")
    }

    fn new(pages: &[(&str, &str, &str)]) -> Rc<Self> {
        let mut summaries = Vec::new();
        let mut workspaces = BTreeMap::new();
        for (id, title, body) in pages {
            let mut content = Content {
                id: (*id).to_owned(),
                content_type: "page".to_owned(),
                title: (*title).to_owned(),
                body: (*body).to_owned(),
                format: None,
                language: None,
                kinds: vec!["wiki".to_owned()],
                tags: Vec::new(),
                aliases: Vec::new(),
                attributes: Vec::new(),
                extra: BTreeMap::new(),
                rev: 1,
                created: String::new(),
                created_at: 0,
                updated_at: 0,
                updated_label: String::new(),
                edit_token: format!("{id}:t1"),
                update_id: format!("{id}:u1"),
                body_update_id: Some(format!("{id}:u1")),
            };
            Self::rotate_fake_identity(&mut content, true);
            summaries.push(Summary::from(&content));
            let info = PageInfo {
                attributes: content.attributes.clone(),
                ..Default::default()
            };
            workspaces.insert(
                (*id).to_owned(),
                Workspace {
                    page: content,
                    before: Vec::new(),
                    after: Vec::new(),
                    snippet: None,
                    embeds: Vec::new(),
                    outline: fake_outline(body),
                    links: Links::default(),
                    related: Vec::new(),
                    recent: Vec::new(),
                    info,
                },
            );
        }
        Rc::new(Self {
            summaries: RefCell::new(summaries),
            workspaces: RefCell::new(workspaces),
            saves: RefCell::new(Vec::new()),
            title_updates: RefCell::new(Vec::new()),
            attribute_updates: RefCell::new(Vec::new()),
            deletes: RefCell::new(Vec::new()),
            save_attempts: Cell::new(0),
            workspace_calls: Cell::new(0),
            search_calls: RefCell::new(Vec::new()),
            provider_calls: RefCell::new(Vec::new()),
            provider_cancel_calls: RefCell::new(Vec::new()),
            provider_results: RefCell::new(BTreeMap::new()),
            provider_failure: RefCell::new(None),
            attachments: RefCell::new(BTreeMap::new()),
            attachment_puts: RefCell::new(Vec::new()),
            attachment_gets: Cell::new(0),
            attachment_failures: RefCell::new(BTreeMap::new()),
            fail_attachment_get: Cell::new(false),
            fail_attachment_put: Cell::new(false),
            next_attachment: Cell::new(0),
            next_page: Cell::new(0),
            session: RefCell::new(None),
            frecency: RefCell::new(Vec::new()),
            fail_save: Cell::new(false),
            save_error_message: RefCell::new(None),
            fail_load: Cell::new(false),
            fail_refresh: Cell::new(false),
            fail_search: Cell::new(false),
            fail_create: Cell::new(false),
            fail_title: Cell::new(false),
            conflict_title: Cell::new(false),
            fail_delete: Cell::new(false),
            conflict_delete: Cell::new(false),
            conflict_save: Cell::new(false),
            conflict_fields: RefCell::new(vec!["body"]),
            conflict_shape: Cell::new(ConflictShape::Store),
            status: Cell::new(Source::Server),
            normalize: RefCell::new(None),
            save_plans: RefCell::new(Vec::new()),
            receipts: RefCell::new(BTreeMap::new()),
            save_sequence: Cell::new(0),
            drop_receipt_once: Cell::new(false),
            expire_once: Cell::new(false),
            conflicted_accept: Cell::new(false),
            conflicted_fields: RefCell::new(vec!["body"]),
            conflicts_omitted: Cell::new(false),
            save_missing_as_not_found: Cell::new(false),
            during_save: RefCell::new(None),
            during_title_update: RefCell::new(None),
            subscription_checkpoints: RefCell::new(BTreeMap::new()),
            settings: RefCell::new(ResolvedSettings::default()),
            settings_updates: RefCell::new(Vec::new()),
        })
    }

    fn seed_settings(&self, fields: &[(&str, &str)]) {
        let mut settings = self.settings.borrow_mut();
        for (key, value) in fields {
            apply_fake_setting(&mut settings, key, Some(value));
        }
    }

    fn settings_updates(&self) -> SettingsUpdates {
        self.settings_updates.borrow().clone()
    }

    /// Models another client editing a page: the workspace and the summary
    /// list both move to the new revision.
    fn external_save(&self, id: &str, body: &str) {
        let content = {
            let mut workspaces = self.workspaces.borrow_mut();
            let workspace = workspaces.get_mut(id).expect("the page exists");
            workspace.page.rev += 1;
            workspace.page.body = body.to_owned();
            Self::rotate_fake_identity(&mut workspace.page, true);
            workspace.page.clone()
        };
        let mut summaries = self.summaries.borrow_mut();
        summaries.retain(|summary| summary.id != id);
        summaries.insert(0, Summary::from(&content));
    }

    /// Models the page being deleted elsewhere.
    fn remove_page(&self, id: &str) {
        self.summaries
            .borrow_mut()
            .retain(|summary| summary.id != id);
        self.workspaces.borrow_mut().remove(id);
    }

    fn summary(&self, id: &str) -> Summary {
        self.summaries
            .borrow()
            .iter()
            .find(|summary| summary.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("missing summary {id}"))
    }

    fn set_provider_result(&self, provider: &str, display: &str, media_type: &str) {
        self.set_provider_result_with_partial(provider, display, media_type, false);
    }

    fn set_provider_result_with_partial(
        &self,
        provider: &str,
        display: &str,
        media_type: &str,
        partial: bool,
    ) {
        let display = match media_type {
            "text/plain" | "text/markdown" => InterpreterDisplay::Text {
                media_type: media_type.to_owned(),
                text: display.to_owned(),
            },
            other => InterpreterDisplay::Fallback {
                media_type: other.to_owned(),
                text: display.to_owned(),
            },
        };
        self.set_provider_displays(provider, vec![display], json!(null), partial, None);
    }

    fn set_provider_displays(
        &self,
        provider: &str,
        displays: Vec<InterpreterDisplay>,
        data: Value,
        partial: bool,
        watermark: Option<String>,
    ) {
        self.provider_results.borrow_mut().insert(
            provider.to_owned(),
            InterpreterCallResult {
                invocation_id: String::new(),
                provider_id: "ab".repeat(32),
                manifest_digest: "cd".repeat(32),
                data,
                displays,
                partial,
                watermark,
            },
        );
    }

    fn fail_provider(&self, error: InterpreterCallError) {
        *self.provider_failure.borrow_mut() = Some(error);
    }

    /// Adds an attachment Content with optional bytes. `None` models an
    /// original that has not arrived yet.
    fn add_attachment(
        &self,
        id: &str,
        name: &str,
        media_type: &str,
        bytes: Option<&[u8]>,
    ) -> Content {
        let size = bytes.map_or(0, |bytes| bytes.len());
        let hash = bytes.map(crate::source::sha256_hex).unwrap_or_default();
        let binding = bytes
            .map(|bytes| crate::source::attachment_binding(id, bytes))
            .unwrap_or_default();
        let mut content = Content {
            id: id.to_owned(),
            content_type: "attachment".to_owned(),
            title: name.to_owned(),
            body: String::new(),
            format: None,
            language: None,
            kinds: vec!["wiki".to_owned(), "attachment".to_owned()],
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: vec![
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "hash".to_owned(),
                    value: json!(hash),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "binding".to_owned(),
                    value: json!(binding),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "name".to_owned(),
                    value: json!(name),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "media_type".to_owned(),
                    value: json!(media_type),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "size".to_owned(),
                    value: json!(size),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "width".to_owned(),
                    value: json!(1),
                    extra: BTreeMap::new(),
                },
                Attribute {
                    namespace: "attachment".to_owned(),
                    key: "height".to_owned(),
                    value: json!(1),
                    extra: BTreeMap::new(),
                },
            ],
            extra: BTreeMap::new(),
            rev: 1,
            created: String::new(),
            created_at: 0,
            updated_at: 0,
            updated_label: String::new(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        Self::rotate_fake_identity(&mut content, false);
        if let Some(bytes) = bytes {
            self.attachments
                .borrow_mut()
                .insert(id.to_owned(), bytes.to_vec());
        }
        self.summaries
            .borrow_mut()
            .insert(0, Summary::from(&content));
        self.workspaces.borrow_mut().insert(
            id.to_owned(),
            Workspace {
                page: content.clone(),
                before: Vec::new(),
                after: Vec::new(),
                snippet: None,
                embeds: Vec::new(),
                outline: Vec::new(),
                links: Links::default(),
                related: Vec::new(),
                recent: Vec::new(),
                info: PageInfo::default(),
            },
        );
        content
    }

    fn set_links(&self, id: &str, links: Links) {
        self.workspaces
            .borrow_mut()
            .get_mut(id)
            .expect("the page exists")
            .links = links;
    }

    fn set_summary_counts(&self, id: &str, outgoing: usize, backlinks: usize) {
        let mut summaries = self.summaries.borrow_mut();
        let summary = summaries
            .iter_mut()
            .find(|summary| summary.id == id)
            .unwrap_or_else(|| panic!("missing summary {id}"));
        summary.outgoing_count = Some(outgoing);
        summary.backlinks_count = Some(backlinks);
    }

    /// The 409 the server returns. `Store` is `store::save` /
    /// `store::update_meta`; `NodeField` is the node backend's `save_body`;
    /// `NodeBare` is the node backend's `update_meta`, which sends no
    /// `data`.
    fn conflict_error(&self, id: &str, fields: &[&str]) -> SourceError {
        let current_rev = self
            .workspaces
            .borrow()
            .get(id)
            .map(|workspace| workspace.page.rev)
            .unwrap_or(1);
        match self.conflict_shape.get() {
            ConflictShape::Store => {
                let fields: Vec<Value> = fields
                    .iter()
                    .map(|name| json!({"field": {"type": name}, "current": "", "provided": ""}))
                    .collect();
                SourceError::from_rpc_error(&json!({
                    "code": 409,
                    "message": "revision conflict",
                    "data": {
                        "type": "revision_conflict",
                        "id": id,
                        "current_rev": current_rev,
                        "current_updated_label": "たった今",
                        "fields": fields,
                    }
                }))
            }
            ConflictShape::NodeField => SourceError::from_rpc_error(&json!({
                "code": 409,
                "message": "the node Content changed since this snapshot; reload before saving",
                "data": {
                    "type": "revision_conflict",
                    "id": id,
                    "field": {"type": fields.first().copied().unwrap_or("body")},
                    "reason": "node body differs from the local snapshot",
                    "resolution": "re-open the Content from the node snapshot and merge manually",
                }
            })),
            ConflictShape::NodeBare => SourceError::from_rpc_error(&json!({
                "code": 409,
                "message": "the node Content changed since this snapshot",
            })),
        }
    }
}

impl WikiSource for FakeSource {
    fn identity(&self) -> String {
        "fake".to_owned()
    }

    fn subscription_checkpoint(&self, condition: &str) -> Option<SubscriptionCheckpoint> {
        self.subscription_checkpoints
            .borrow()
            .get(condition)
            .cloned()
    }

    fn store_subscription_checkpoint(
        &self,
        condition: &str,
        checkpoint: Option<SubscriptionCheckpoint>,
    ) {
        match checkpoint {
            Some(checkpoint) => {
                self.subscription_checkpoints
                    .borrow_mut()
                    .insert(condition.to_owned(), checkpoint);
            }
            None => {
                self.subscription_checkpoints.borrow_mut().remove(condition);
            }
        }
    }

    fn record_subscription_state(
        &self,
        contents: &[Content],
        summaries: &[Summary],
        removed: &[String],
    ) {
        let mut workspaces = self.workspaces.borrow_mut();
        for content in contents {
            if let Some(workspace) = workspaces.get_mut(&content.id)
                && content.rev >= workspace.page.rev
            {
                workspace.page = content.clone();
            }
        }
        for id in removed {
            workspaces.remove(id);
        }
        drop(workspaces);
        let mut list = self.summaries.borrow_mut();
        for summary in summaries {
            if let Some(existing) = list.iter_mut().find(|item| item.id == summary.id) {
                if summary.rev > 0 && existing.rev > summary.rev {
                    continue;
                }
                let mut next = summary.clone();
                if next.outgoing_count.is_none() {
                    next.outgoing_count = existing.outgoing_count;
                }
                if next.backlinks_count.is_none() {
                    next.backlinks_count = existing.backlinks_count;
                }
                if next.thumbnail.is_none() {
                    next.thumbnail = existing.thumbnail.clone();
                }
                *existing = next;
            } else {
                list.insert(0, summary.clone());
            }
        }
        for id in removed {
            list.retain(|summary| summary.id != *id);
        }
    }

    fn replace_subscription_snapshot(&self, contents: &[Content], summaries: &[Summary]) {
        let allowed: BTreeSet<String> = contents.iter().map(|c| c.id.clone()).collect();
        let mut workspaces = self.workspaces.borrow_mut();
        workspaces.retain(|id, _| allowed.contains(id));
        for content in contents {
            if let Some(workspace) = workspaces.get_mut(&content.id)
                && content.rev >= workspace.page.rev
            {
                workspace.page = content.clone();
            }
        }
        drop(workspaces);
        *self.summaries.borrow_mut() = summaries.to_vec();
    }

    fn status(&self) -> Source {
        self.status.get()
    }

    fn summaries(&self) -> Vec<Summary> {
        self.summaries.borrow().clone()
    }

    fn refresh(&self) -> Result<Vec<Summary>, String> {
        if self.fail_refresh.get() {
            self.status.set(Source::Offline);
            return Err("offline refresh".to_owned());
        }
        self.status.set(Source::Server);
        Ok(self.summaries())
    }

    fn fresh_workspace(&self, id: &str) -> Result<Workspace, BasisFailure> {
        self.workspace_calls.set(self.workspace_calls.get() + 1);
        if self.fail_load.get() {
            self.status.set(Source::Offline);
            return Err(BasisFailure::unhealthy("offline load"));
        }
        self.status.set(Source::Server);
        self.workspaces
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| BasisFailure::unhealthy("missing"))
    }

    fn workspace(&self, id: &str) -> Result<Workspace, String> {
        self.workspace_calls.set(self.workspace_calls.get() + 1);
        if self.fail_load.get() {
            self.status.set(Source::Offline);
            return Err("offline load".to_owned());
        }
        self.status.set(Source::Server);
        self.workspaces
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| "missing".to_owned())
    }

    fn search(&self, query: &str) -> Result<Vec<Summary>, String> {
        self.search_calls.borrow_mut().push(query.to_owned());
        if self.fail_search.get() {
            return Err("offline search".to_owned());
        }
        let needle = query.to_lowercase();
        Ok(self
            .summaries
            .borrow()
            .iter()
            .filter(|summary| {
                summary.title.to_lowercase().contains(&needle)
                    || summary.excerpt.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect())
    }

    fn save_plan(&self, plan: &WritePlan) -> Result<WriteReceipt, SourceError> {
        self.save_plans.borrow_mut().push(plan.clone());
        self.save_attempts.set(self.save_attempts.get() + 1);
        if self.fail_save.get() {
            self.status.set(Source::Offline);
            let message = self
                .save_error_message
                .borrow()
                .clone()
                .unwrap_or_else(|| "offline save".to_owned());
            return Err(SourceError::plain(message));
        }
        self.status.set(Source::Server);
        let fingerprint = Self::plan_fingerprint(plan);
        if let Some((stored, receipt)) = self.receipts.borrow().get(&plan.request_id) {
            if stored != &fingerprint {
                return Err(SourceError::rejected("request_id_reuse"));
            }
            return Ok(receipt.clone());
        }
        if self.expire_once.replace(false) {
            return Err(SourceError::token_expired("token expired"));
        }
        if self.conflict_save.get() {
            return Err(self.conflict_error(&plan.operations[0].id, &self.conflict_fields.borrow()));
        }
        let mut workspaces = self.workspaces.borrow_mut();
        for operation in &plan.operations {
            let workspace = workspaces.get(&operation.id).ok_or_else(|| {
                if self.save_missing_as_not_found.get() {
                    SourceError::from_rpc_error(&json!({
                        "code": 404,
                        "message": "the Content was not found",
                    }))
                } else {
                    SourceError::from_rpc_error(&json!({
                        "code": 409,
                        "message": "deletion conflict",
                        "data": {
                            "type": "deletion_conflict",
                            "deletion_conflict": true,
                            "id": operation.id,
                        }
                    }))
                }
            })?;
            if workspace.page.edit_token != operation.basis.edit_token {
                let current_rev = workspace.page.rev;
                return Err(SourceError::from_rpc_error(&json!({
                    "code": 409,
                    "message": "revision conflict",
                    "data": {
                        "type": "revision_conflict",
                        "id": operation.id,
                        "current_rev": current_rev,
                        "fields": [{"field": {"type": "body"}}],
                    }
                })));
            }
        }
        let sequence = self.save_sequence.get() + 1;
        self.save_sequence.set(sequence);
        let conflicted = self.conflicted_accept.get();
        let conflicted_fields = self.conflicted_fields.borrow().clone();
        let omitted = self.conflicts_omitted.get();
        let mut operations = Vec::with_capacity(plan.operations.len());
        for operation in &plan.operations {
            let workspace = workspaces
                .get_mut(&operation.id)
                .ok_or_else(|| SourceError::plain("missing"))?;
            if conflicted {
                workspace.page.rev += 1;
                Self::rotate_fake_identity(&mut workspace.page, false);
                operations.push(OperationReceipt {
                    id: operation.id.clone(),
                    status: WriteStatus::Conflicted,
                    rev: workspace.page.rev,
                    update_id: format!("{}:c{}", operation.id, sequence),
                    body_update_id: workspace.page.body_update_id.clone(),
                    edit_token: workspace.page.edit_token.clone(),
                    updated_at: workspace.page.rev as i64,
                    conflicts: if omitted {
                        Vec::new()
                    } else {
                        conflicted_fields
                            .iter()
                            .map(|field| json!({"type": field}))
                            .collect()
                    },
                    conflicts_omitted: omitted,
                    deletion_conflict: false,
                    stored_body: None,
                });
                continue;
            }
            let stored = self
                .normalize
                .borrow()
                .as_ref()
                .map(|normalize| normalize(&operation.body))
                .unwrap_or_else(|| operation.body.clone());
            workspace.page.rev += 1;
            workspace.page.body = stored;
            Self::rotate_fake_identity(&mut workspace.page, true);
            let content = workspace.page.clone();
            self.saves.borrow_mut().push((
                operation.id.clone(),
                operation.revision,
                operation.body.clone(),
            ));
            if let Some(existing) = self
                .summaries
                .borrow_mut()
                .iter_mut()
                .find(|summary| summary.id == operation.id)
            {
                let mut updated = Summary::from(&content);
                updated.outgoing_count = existing.outgoing_count;
                updated.backlinks_count = existing.backlinks_count;
                *existing = updated;
            }
            operations.push(OperationReceipt {
                id: operation.id.clone(),
                status: WriteStatus::Saved,
                rev: content.rev,
                update_id: content.update_id.clone(),
                body_update_id: content.body_update_id.clone(),
                edit_token: content.edit_token.clone(),
                updated_at: content.rev as i64,
                conflicts: Vec::new(),
                conflicts_omitted: false,
                deletion_conflict: false,
                stored_body: Some(content.body.clone()),
            });
        }
        let receipt = WriteReceipt {
            request_id: plan.request_id.clone(),
            sequence,
            operations,
        };
        self.receipts
            .borrow_mut()
            .insert(plan.request_id.clone(), (fingerprint, receipt.clone()));
        drop(workspaces);
        if let Some(callback) = self.during_save.borrow_mut().take() {
            callback();
        }
        if self.drop_receipt_once.replace(false) {
            return Err(SourceError::plain("response lost"));
        }
        Ok(receipt)
    }

    fn create_page(&self, title: &str, body: &str) -> Result<Content, String> {
        self.create_page_with(title, body, &[], &[])
    }

    fn create_page_with(
        &self,
        title: &str,
        body: &str,
        attributes: &[Attribute],
        kinds: &[String],
    ) -> Result<Content, String> {
        if self.fail_create.get() {
            self.status.set(Source::Offline);
            return Err("offline create".to_owned());
        }
        self.status.set(Source::Server);
        let number = self.next_page.get();
        self.next_page.set(number + 1);
        let id = format!("new-{number}");
        let mut content_kinds = vec!["wiki".to_owned()];
        for kind in kinds {
            if kind != "wiki" && !content_kinds.iter().any(|existing| existing == kind) {
                content_kinds.push(kind.clone());
            }
        }
        let mut content = Content {
            id: id.clone(),
            content_type: "page".to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            format: None,
            language: None,
            kinds: content_kinds,
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: attributes.to_vec(),
            extra: BTreeMap::new(),
            rev: 1,
            created: String::new(),
            created_at: 0,
            updated_at: 0,
            updated_label: String::new(),
            edit_token: String::new(),
            update_id: String::new(),
            body_update_id: None,
        };
        Self::rotate_fake_identity(&mut content, true);
        self.summaries
            .borrow_mut()
            .insert(0, Summary::from(&content));
        let info = PageInfo {
            attributes: content.attributes.clone(),
            ..Default::default()
        };
        self.workspaces.borrow_mut().insert(
            id,
            Workspace {
                page: content.clone(),
                before: Vec::new(),
                after: Vec::new(),
                snippet: None,
                embeds: Vec::new(),
                outline: fake_outline(body),
                links: Links::default(),
                related: Vec::new(),
                recent: Vec::new(),
                info,
            },
        );
        Ok(content)
    }

    fn attachment_put(
        &self,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<Content, String> {
        if self.fail_attachment_put.get() {
            return Err("attachment upload failed".to_owned());
        }
        self.attachment_puts.borrow_mut().push((
            name.to_owned(),
            media_type.to_owned(),
            bytes.to_vec(),
        ));
        let number = self.next_attachment.get();
        self.next_attachment.set(number + 1);
        let id = format!("att-{number}");
        Ok(self.add_attachment(&id, name, media_type, Some(bytes)))
    }

    fn attachment_get(&self, id: &str, _hash: &str) -> Result<Vec<u8>, String> {
        self.attachment_gets.set(self.attachment_gets.get() + 1);
        if self.fail_attachment_get.get() {
            return Err("attachment unavailable".to_owned());
        }
        self.attachments
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| "attachment unavailable".to_owned())
    }

    fn attachment_failure(&self, id: &str, hash: &str) -> Option<AttachmentFailure> {
        self.attachment_failures
            .borrow()
            .get(&(id.to_owned(), hash.to_owned()))
            .cloned()
    }

    fn update_title(&self, id: &str, rev: u64, title: &str) -> Result<Content, SourceError> {
        if self.fail_title.get() {
            self.status.set(Source::Offline);
            return Err(SourceError::plain("offline title"));
        }
        self.status.set(Source::Server);
        if self.conflict_title.get() {
            // The shape the server returns for a 409 (store::update_meta).
            return Err(self.conflict_error(id, &["title"]));
        }
        let server_rev = self
            .workspaces
            .borrow()
            .get(id)
            .map(|workspace| workspace.page.rev)
            .unwrap_or(1);
        if server_rev != rev {
            return Err(self.conflict_error(id, &["title"]));
        }
        self.title_updates
            .borrow_mut()
            .push((id.to_owned(), rev, title.to_owned()));
        if let Some(hook) = self.during_title_update.borrow_mut().take() {
            hook();
        }
        let mut workspaces = self.workspaces.borrow_mut();
        let workspace = workspaces
            .get_mut(id)
            .ok_or_else(|| SourceError::plain("missing"))?;
        workspace.page.rev = rev + 1;
        workspace.page.title = title.to_owned();
        Self::rotate_fake_identity(&mut workspace.page, false);
        let content = workspace.page.clone();
        if let Some(existing) = self
            .summaries
            .borrow_mut()
            .iter_mut()
            .find(|summary| summary.id == id)
        {
            let mut updated = Summary::from(&content);
            updated.outgoing_count = existing.outgoing_count;
            updated.backlinks_count = existing.backlinks_count;
            *existing = updated;
        }
        Ok(content)
    }

    fn update_attributes(
        &self,
        id: &str,
        rev: u64,
        attributes: &[Attribute],
    ) -> Result<Content, SourceError> {
        if self.fail_title.get() || self.fail_save.get() {
            self.status.set(Source::Offline);
            return Err(SourceError::plain("offline attributes"));
        }
        self.status.set(Source::Server);
        if self.conflict_title.get() {
            return Err(self.conflict_error(id, &["attributes"]));
        }
        if self.conflict_save.get() {
            return Err(self.conflict_error(id, &["attributes"]));
        }
        self.attribute_updates
            .borrow_mut()
            .push((id.to_owned(), rev, attributes.to_vec()));
        let mut workspaces = self.workspaces.borrow_mut();
        let workspace = workspaces
            .get_mut(id)
            .ok_or_else(|| SourceError::plain("missing"))?;
        if workspace.page.rev != rev {
            let current_rev = workspace.page.rev;
            return Err(SourceError::from_rpc_error(&json!({
                "code": 409,
                "message": "revision conflict",
                "data": {
                    "type": "revision_conflict",
                    "id": id,
                    "current_rev": current_rev,
                    "fields": [{"field": {"type": "attributes"}}],
                }
            })));
        }
        workspace.page.rev = rev + 1;
        workspace.page.attributes = attributes.to_vec();
        workspace.page.updated_label = "たった今".to_owned();
        workspace.info.attributes = attributes.to_vec();
        Self::rotate_fake_identity(&mut workspace.page, false);
        let content = workspace.page.clone();
        drop(workspaces);
        if let Some(existing) = self
            .summaries
            .borrow_mut()
            .iter_mut()
            .find(|summary| summary.id == id)
        {
            let mut updated = Summary::from(&content);
            updated.outgoing_count = existing.outgoing_count;
            updated.backlinks_count = existing.backlinks_count;
            updated.thumbnail = existing.thumbnail.clone();
            *existing = updated;
        }
        Ok(content)
    }

    fn settings(&self) -> Result<ResolvedSettings, String> {
        Ok(self.settings.borrow().clone())
    }

    fn update_settings(
        &self,
        changes: &[(String, Option<String>)],
    ) -> Result<ResolvedSettings, String> {
        if self.fail_save.get() {
            return Err("保存できません".to_owned());
        }
        self.settings_updates.borrow_mut().push(changes.to_vec());
        let mut settings = self.settings.borrow_mut();
        for (key, value) in changes {
            apply_fake_setting(&mut settings, key, value.as_deref());
        }
        Ok(settings.clone())
    }

    fn delete(&self, id: &str, rev: u64) -> Result<(), SourceError> {
        if self.fail_delete.get() {
            self.status.set(Source::Offline);
            return Err(SourceError::plain("offline delete"));
        }
        self.status.set(Source::Server);
        let server_rev = self
            .workspaces
            .borrow()
            .get(id)
            .map(|workspace| workspace.page.rev)
            .unwrap_or(0);
        // `conflict_delete` models another client updating the page just
        // before this delete; the real check is always against the rev the
        // server holds, so a retry with the refreshed rev succeeds.
        let forced = self.conflict_delete.get() && rev == server_rev;
        let current_rev = if forced {
            let next = server_rev + 1;
            if let Some(workspace) = self.workspaces.borrow_mut().get_mut(id) {
                workspace.page.rev = next;
            }
            next
        } else {
            server_rev
        };
        if forced || rev != current_rev {
            let data = if self.conflict_shape.get() == ConflictShape::NodeBare {
                json!({
                    "type": "revision_conflict",
                    "id": id,
                    "field": {"type": "deletion"},
                    "provided_rev": rev,
                })
            } else {
                json!({
                    "type": "revision_conflict",
                    "id": id,
                    "field": {"type": "deletion"},
                    "provided_rev": rev,
                    "current_rev": current_rev,
                    "current_updated_label": "たった今",
                })
            };
            return Err(SourceError::from_rpc_error(&json!({
                "code": 409,
                "message": "revision conflict",
                "data": data,
            })));
        }
        self.deletes.borrow_mut().push((id.to_owned(), rev));
        self.summaries
            .borrow_mut()
            .retain(|summary| summary.id != id);
        self.workspaces.borrow_mut().remove(id);
        Ok(())
    }

    fn interpreter_call(
        &self,
        request: &InterpreterCallRequest,
    ) -> Result<InterpreterCallResult, InterpreterCallError> {
        self.provider_calls.borrow_mut().push(request.clone());
        if let Some(error) = self.provider_failure.borrow().clone() {
            return Err(error);
        }
        let mut result = self
            .provider_results
            .borrow()
            .get(&request.provider)
            .cloned()
            .unwrap_or_else(|| InterpreterCallResult {
                invocation_id: String::new(),
                provider_id: "ab".repeat(32),
                manifest_digest: "cd".repeat(32),
                data: json!(null),
                displays: Vec::new(),
                partial: false,
                watermark: None,
            });
        if result.invocation_id.is_empty() {
            result.invocation_id = request.invocation_id.clone();
        }
        Ok(result)
    }

    fn interpreter_cancel(&self, invocation_id: &str) -> Result<(), InterpreterRpcError> {
        self.provider_cancel_calls
            .borrow_mut()
            .push(invocation_id.to_owned());
        Ok(())
    }

    fn session(&self) -> Option<SessionFile> {
        self.session.borrow().clone()
    }

    fn store_session(&self, session: SessionFile) {
        *self.session.borrow_mut() = Some(session);
    }

    fn frecency(&self) -> Vec<FrecencyEntry> {
        self.frecency.borrow().clone()
    }

    fn store_frecency(&self, entries: Vec<FrecencyEntry>) {
        *self.frecency.borrow_mut() = entries;
    }
}

/// Manual async runner for Interpreter worker tests: requests stay pending
/// until the test pushes a result, so the running/cancel UI is observable.
struct ManualInterpreterRunner {
    requests: RefCell<Vec<InterpreterWorkerRequest>>,
    copy_requests: RefCell<Vec<InterpreterCallRequest>>,
    cancels: RefCell<Vec<String>>,
    events: RefCell<VecDeque<InterpreterEvent>>,
}

impl ManualInterpreterRunner {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            requests: RefCell::new(Vec::new()),
            copy_requests: RefCell::new(Vec::new()),
            cancels: RefCell::new(Vec::new()),
            events: RefCell::new(VecDeque::new()),
        })
    }

    fn push_finished(
        &self,
        invocation_id: &str,
        result: Result<InterpreterCallResult, InterpreterCallError>,
    ) {
        let request = self
            .requests
            .borrow()
            .iter()
            .find(|request| request.request.invocation_id == invocation_id)
            .cloned()
            .expect("the request was submitted");
        self.events
            .borrow_mut()
            .push_back(InterpreterEvent::Finished {
                owner_id: request.owner_id,
                key: request.key,
                fingerprint: request.fingerprint,
                invocation_id: invocation_id.to_owned(),
                result,
            });
    }

    fn push_copy_finished(
        &self,
        invocation_id: &str,
        result: Result<InterpreterCallResult, InterpreterCallError>,
    ) {
        self.events
            .borrow_mut()
            .push_back(InterpreterEvent::ExpandedCopyFinished {
                invocation_id: invocation_id.to_owned(),
                result,
            });
    }
}

impl InterpreterRunner for ManualInterpreterRunner {
    fn is_async(&self) -> bool {
        true
    }

    fn submit(&self, request: InterpreterWorkerRequest) {
        self.requests.borrow_mut().push(request);
    }

    fn submit_copy(&self, request: InterpreterCallRequest) -> bool {
        self.copy_requests.borrow_mut().push(request);
        true
    }

    fn cancel(&self, invocation_id: &str) {
        self.cancels.borrow_mut().push(invocation_id.to_owned());
    }

    fn try_take(&self) -> Option<InterpreterEvent> {
        self.events.borrow_mut().pop_front()
    }
}

fn fixture_source() -> Rc<FakeSource> {
    let source = FakeSource::new(&[("p-home", "家計の記録", "body")]);
    *source.summaries.borrow_mut() = crate::fixtures::fixture_summaries();
    let summaries = source.summaries.borrow();
    let summary = |id: &str| {
        summaries
            .iter()
            .find(|summary| summary.id == id)
            .expect("fixture summary")
            .clone()
    };
    let links = vec![
        summary("p-goals"),
        summary("p-receipts"),
        summary("p-fixed"),
    ];
    source.set_links(
        "p-home",
        Links {
            outgoing: links.clone(),
            backlinks: links,
            ..Links::default()
        },
    );
    drop(summaries);
    source
}

fn mount(state: FolioState) -> Ui {
    mount_at_scale(state, Scale(100))
}

fn assert_invocation_id(id: &str) {
    assert_eq!(
        id.len(),
        64,
        "invocation_id is 32 bytes of lowercase hex: {id}"
    );
    assert!(
        id.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "invocation_id is lowercase hex: {id}"
    );
}

fn mount_at_scale(state: FolioState, scale: Scale) -> Ui {
    let mut ui = Ui::new(move || layout(&state));
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale,
    });
    ui.handle_event(WindowEvent::Focused(true));
    ui.update();
    ui
}

fn visible_table_scrollbars() -> usize {
    with_doc(|document| {
        let track_height = document
            .scale
            .px_min1(crate::editor_proof::TABLE_SCROLLBAR_HIT_HEIGHT);
        let thumb_height = document
            .scale
            .px_min1(crate::editor_proof::TABLE_SCROLLBAR_HEIGHT);
        document
            .nodes
            .iter()
            .filter(|&(id, node)| {
                node.visible
                    && node.rect.height == track_height
                    && document
                        .window_rect(id)
                        .is_some_and(|rect| document.scale.to_logical(rect.width as f32) > 100.0)
                    && node.children.iter().any(|&child| {
                        let thumb = &document.nodes[child];
                        thumb.rect.height == thumb_height
                            && matches!(thumb.computed.background, HAIRLINE_STRONG | CONTROL_BORDER)
                    })
            })
            .count()
    })
}

fn wide_table(rows: usize) -> String {
    let long = "長い列のテキスト".repeat(30);
    let row = format!("| {long} | {long} | {long} | {long} | {long} |");
    let rows = vec![row.as_str(); rows].join("\n");
    format!("| A | B | C | D | E |\n| --- | --- | --- | --- | --- |\n{rows}\n")
}

fn advance_ui(ui: &mut Ui, millis: u64) {
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(millis));
    ui.update();
}

fn open_status(ui: &mut Ui, state: &FolioState) {
    let dot = state.status_dot.get().expect("the status dot is mounted");
    click_node(ui, dot);
    ui.update();
}

fn wait_for_grammar(ui: &mut Ui, language: &str, code: &str) {
    let initially_ready = !crate::syntax::highlight(language, code).is_empty();
    let before = crate::syntax::ready_count();
    let _ = crate::syntax::highlight(language, code);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        anti_webui::core::channel::pump();
        ui.update();
        if !crate::syntax::highlight(language, code).is_empty()
            && (initially_ready || crate::syntax::ready_count() > before)
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the {language} grammar did not compile in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Drain the ready notification into the editor's redecorate effect too.
    anti_webui::core::channel::pump();
    ui.update();
}

fn ime_preedit(ui: &mut Ui, text: Option<&str>) {
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: text.map(|text| (text.to_owned(), None)),
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
}

fn state_with_today(
    source: Rc<dyn WikiSource>,
    snapshot: bool,
    date: Date,
) -> (FolioState, Rc<Cell<Date>>) {
    let day = Rc::new(Cell::new(date));
    let clock_day = day.clone();
    let state = FolioState::new_with_clock(source, snapshot, Rc::new(move || clock_day.get()));
    (state, day)
}

fn state_with_local_now(
    source: Rc<dyn WikiSource>,
    snapshot: bool,
    now: OffsetDateTime,
) -> (FolioState, Rc<Cell<OffsetDateTime>>) {
    let clock = Rc::new(Cell::new(now));
    let now_clock = clock.clone();
    let state = FolioState::new_with_now_clock_and_runners(
        source,
        snapshot,
        Rc::new(move || now_clock.get()),
        None,
        None,
        None,
        None,
    );
    (state, clock)
}

fn type_text(ui: &mut Ui, text: &str) {
    for c in text.chars() {
        let text = c.to_string();
        for pressed in [true, false] {
            ui.handle_event(WindowEvent::Key(KeyEvent {
                key: Key::Character(text.clone()),
                text: pressed.then(|| text.clone()),
                modifiers: Modifiers::default(),
                pressed,
                repeat: false,
            }));
        }
        ui.update();
    }
}

fn insert_text_at_once(ui: &mut Ui, text: &str) {
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: Key::Character(text.to_owned()),
            text: pressed.then(|| text.to_owned()),
            modifiers: Modifiers::default(),
            pressed,
            repeat: false,
        }));
    }
    ui.update();
}

fn shortcut(ui: &mut Ui, ch: &str) {
    shortcut_with(ui, ch, Modifiers::PRIMARY);
}

fn shortcut_with(ui: &mut Ui, ch: &str, modifiers: Modifiers) {
    shortcut_with_repeat(ui, ch, modifiers, false);
}

fn shortcut_with_repeat(ui: &mut Ui, ch: &str, modifiers: Modifiers, repeat: bool) {
    let key = Key::Character(ch.to_owned());
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: key.clone(),
            text: None,
            modifiers,
            pressed,
            repeat,
        }));
    }
    ui.update();
}

fn focus_window(ui: &mut Ui, focused: bool) {
    ui.handle_event(WindowEvent::Focused(focused));
    ui.update();
}

fn collect_node(document: &Document, id: NodeId, out: &mut String) {
    let Some(node) = document.get(id) else {
        return;
    };
    if !node.visible {
        return;
    }
    match &node.kind {
        NodeKind::Text(text) if !text.text.trim().is_empty() => {
            out.push_str(&text.text);
            out.push('\n');
        }
        // The editable page title is an input, not a text node.
        NodeKind::Edit(edit) if !edit.text.trim().is_empty() => {
            out.push_str(&edit.text);
            out.push('\n');
        }
        _ => {}
    }
    for &child in &node.children {
        collect_node(document, child, out);
    }
}

fn visible_text() -> String {
    with_doc(|document| {
        let mut out = String::new();
        if let Some(root) = document.root {
            collect_node(document, root, &mut out);
        }
        out
    })
}

fn collect_palette_footer_text(document: &Document, id: NodeId, out: &mut Vec<String>) {
    let Some(node) = document.get(id) else {
        return;
    };
    if !node.visible {
        return;
    }
    if let NodeKind::Text(text) = &node.kind
        && !text.text.trim().is_empty()
    {
        out.push(text.text.clone());
    }
    for &child in &node.children {
        collect_palette_footer_text(document, child, out);
    }
}

fn palette_footer_lines() -> Vec<String> {
    with_doc(|document| {
        let hint = document.nodes.iter().find_map(|(id, node)| {
            matches!(&node.kind, NodeKind::Text(text) if text.text == PALETTE_HINTS).then_some(id)
        });
        let Some(hint) = hint else {
            return Vec::new();
        };
        let row = document.nodes[hint].parent.expect("palette hint row");
        let footer = document.nodes[row].parent.expect("palette footer");
        let mut lines = Vec::new();
        collect_palette_footer_text(document, footer, &mut lines);
        lines
    })
}

fn dot_color(state: &FolioState) -> Color {
    let id = state.status_dot.get().expect("status dot node");
    with_doc(|document| document.nodes[id].computed.background)
}

fn focused_node() -> Option<NodeId> {
    with_doc(|document| document.state.focused)
}

fn find_bar_root(state: &FolioState) -> Option<NodeId> {
    let input = state.find.query_input.get()?;
    with_doc(|document| {
        let mut current = Some(input);
        while let Some(id) = current {
            let node = document.get(id)?;
            if node.computed.background == ELEVATED {
                return Some(id);
            }
            current = node.parent;
        }
        None
    })
}

fn buffer_of(state: &FolioState, id: &str) -> Rc<DocumentBuffer> {
    state.buffer(id).expect("buffer")
}

fn focused_buffer_cell(buffer: &DocumentBuffer) -> Option<usize> {
    let focused = focused_node()?;
    buffer
        .cells
        .borrow()
        .iter()
        .position(|reference| reference.get() == Some(focused))
}

/// Replaces the external-editor launcher with a probe that records calls
/// and can be switched to fail.
fn install_editor_probe(state: &FolioState) -> EditorProbe {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let fail = Rc::new(Cell::new(false));
    let probe_opened = opened.clone();
    let probe_fail = fail.clone();
    *state.core.editor_opener.borrow_mut() = Box::new(move |id: &str, title: &str| {
        probe_opened
            .borrow_mut()
            .push((id.to_owned(), title.to_owned()));
        if probe_fail.get() {
            Err("neovide is unavailable".to_owned())
        } else {
            Ok(crate::neovide::OpenOutcome {
                message: format!("Neovide · {title}"),
                warning: None,
            })
        }
    });
    (opened, fail)
}

fn second_view(buffer: &Rc<DocumentBuffer>) -> Rc<BufferView> {
    buffer
        .views
        .borrow()
        .values()
        .find(|view| !Rc::ptr_eq(view, &buffer.primary))
        .cloned()
        .expect("second view")
}

fn embed_view_of(buffer: &Rc<DocumentBuffer>) -> EmbedView {
    buffer
        .embed_views
        .borrow()
        .values()
        .next()
        .cloned()
        .expect("an embed view")
}

fn find_text_node(wanted: &str) -> Option<NodeId> {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == wanted
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
}

/// The clickable card that holds the title text.
fn find_card_node(title: &str) -> NodeId {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == title
            {
                let mut at = id;
                while let Some(parent) = document.nodes[at].parent {
                    if document.nodes[parent].listeners.click.is_some() {
                        return parent;
                    }
                    at = parent;
                }
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        panic!("no card titled {title:?}");
    })
}

/// The border colour of the page-embed bracket (`[`) in the current tree.
fn embed_bracket_color() -> Option<Color> {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            let computed = &document.nodes[id].computed;
            if computed.border_left_width == EMBED_BRACKET_WIDTH
                && computed.border_top_width == EMBED_BRACKET_WIDTH
                && computed.border_bottom_width == EMBED_BRACKET_WIDTH
            {
                return Some(computed.border_color);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
}

/// Visible page-embed brackets, sorted left to right, with their colours.
fn embed_brackets() -> Vec<(i32, Color)> {
    with_doc(|document| {
        let mut brackets = Vec::new();
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            let computed = &document.nodes[id].computed;
            if computed.border_left_width == EMBED_BRACKET_WIDTH
                && computed.border_top_width == EMBED_BRACKET_WIDTH
                && computed.border_bottom_width == EMBED_BRACKET_WIDTH
                && computed.display != Display::None
                && let Some(rect) = document.window_rect(id)
            {
                brackets.push((rect.x, computed.border_color));
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        brackets.sort_by_key(|(x, _)| *x);
        brackets
    })
}

fn find_image_node() -> Option<NodeId> {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if matches!(document.nodes[id].kind, NodeKind::Image(_)) {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
}

fn tiny_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = vec![0u8; 33];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[12..16].copy_from_slice(b"IHDR");
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    png
}

fn write_temp_png(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wiki-gui-attachment-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn click_node(ui: &mut Ui, id: NodeId) {
    click_node_with(ui, id, Modifiers::default());
}

fn click_node_with(ui: &mut Ui, id: NodeId, modifiers: Modifiers) {
    let point = with_doc(|document| {
        let rect = document.window_rect(id).expect("node laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button: PointerButton::Primary,
            pressed,
            modifiers,
            time: 0,
        });
    }
    ui.update();
}

fn hover_node(ui: &mut Ui, id: NodeId) {
    let point = with_doc(|document| {
        let rect = document.window_rect(id).expect("node laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: point,
        modifiers: Modifiers::default(),
    });
    ui.update();
}

fn click_other_button(ui: &mut Ui, point: PointF, button: PointerButton) {
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button,
            pressed,
            modifiers: Modifiers::default(),
            time: if pressed { 0 } else { 5 },
        });
    }
    ui.update();
}

fn click_point(ui: &mut Ui, point: PointF) {
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
            time: 0,
        });
    }
    ui.update();
}

fn click_text_with(ui: &mut Ui, label: &str, modifiers: Modifiers) {
    let node = find_text_node(label).unwrap_or_else(|| panic!("no text node {label:?}"));
    click_node_with(ui, node, modifiers);
}

fn click_icon_button_node(glyph: &str) -> NodeId {
    let icon = find_text_node(glyph).expect("the icon is drawn");
    with_doc(|document| {
        let mut id = icon;
        while document.nodes[id].listeners.click.is_none() {
            id = document.nodes[id]
                .parent
                .expect("the icon sits in a button");
        }
        id
    })
}

fn click_icon_button(ui: &mut Ui, glyph: &str) {
    click_node(ui, click_icon_button_node(glyph));
}

/// Clicks the `⋯` menu button of the embed cap that shows `title`, so a
/// nested embed can be targeted when several caps are on screen.
fn click_embed_menu_for_title(ui: &mut Ui, title: &str) {
    let title_node = find_text_node(title).expect("the embed title is drawn");
    let glyph = icons::MORE_HORIZ.ch.to_string();
    let button = with_doc(|document| {
        let mut root = title_node;
        loop {
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text == glyph
                {
                    let mut button = id;
                    while document.nodes[button].listeners.click.is_none() {
                        button = document.nodes[button]
                            .parent
                            .expect("the glyph sits in a menu button");
                    }
                    return button;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            root = document.nodes[root]
                .parent
                .expect("the title sits inside an embed cap");
        }
    });
    click_node(ui, button);
}

fn has_cushion_rule() -> bool {
    with_doc(|document| {
        let Some(root) = document.root else {
            return false;
        };
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = &document.nodes[id];
            if node.visible && node.rect.height == 1 && node.computed.background == HAIRLINE {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
        false
    })
}

fn order_of<'a>(text: &str, needles: &[&'a str]) -> Vec<&'a str> {
    let mut positions: Vec<(usize, &'a str)> = needles
        .iter()
        .map(|needle| {
            (
                text.find(needle)
                    .unwrap_or_else(|| panic!("missing {needle:?} in {text:?}")),
                *needle,
            )
        })
        .collect();
    positions.sort_by_key(|(position, _)| *position);
    positions.into_iter().map(|(_, needle)| needle).collect()
}

/// Clicks the quiet text action whose label is `label`.
fn click_text_action(ui: &mut Ui, label: &str) {
    click_text_action_with(ui, label, Modifiers::default());
}

fn click_text_action_with(ui: &mut Ui, label: &str, modifiers: Modifiers) {
    let text = find_text_node(label).expect("the action is drawn");
    let button = with_doc(|document| {
        let mut id = text;
        while document.nodes[id].listeners.click.is_none() {
            id = document.nodes[id]
                .parent
                .expect("the label sits in a button");
        }
        id
    });
    click_node_with(ui, button, modifiers);
}

/// Clicks `needle` in one editor row of `id`'s body. The point is found by
/// scanning the line so it lands on the glyphs, not on the row's empty width.
fn editor_text_point(state: &FolioState, id: &str, row: usize, needle: &str) -> PointF {
    let buffer = buffer_of(state, id);
    let host = buffer.host.get().expect("editor node");
    let text = buffer.text.get_untracked();
    let line_start: usize = text.split_inclusive('\n').take(row).map(str::len).sum();
    let line = text.split_inclusive('\n').nth(row).unwrap_or_default();
    let found = line.find(needle).expect("the needle is on the row") + line_start;
    let range = found..found + needle.len();
    let rect = with_doc(|document| {
        let row_node = document.nodes[host].children[row];
        let text_node = document.nodes[row_node]
            .children
            .first()
            .copied()
            .unwrap_or(row_node);
        document.window_rect(text_node).expect("line text laid out")
    });
    let mut point = PointF::new(rect.x as f32, rect.y as f32 + rect.height as f32 * 0.5);
    for step in 0..=200 {
        let candidate = PointF::new(
            rect.x as f32 + rect.width as f32 * (step as f32 / 200.0),
            rect.y as f32 + rect.height as f32 * 0.5,
        );
        if buffer
            .editor
            .offset_at(candidate)
            .is_some_and(|at| range.contains(&at))
        {
            point = candidate;
            break;
        }
    }
    point
}

fn click_editor_text(
    ui: &mut Ui,
    state: &FolioState,
    id: &str,
    row: usize,
    needle: &str,
    modifiers: Modifiers,
) {
    click_editor_text_with_button(
        ui,
        state,
        id,
        row,
        needle,
        modifiers,
        PointerButton::Primary,
    );
}

fn click_editor_text_with_button(
    ui: &mut Ui,
    state: &FolioState,
    id: &str,
    row: usize,
    needle: &str,
    modifiers: Modifiers,
    button: PointerButton,
) {
    let point = editor_text_point(state, id, row, needle);
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button,
            pressed,
            modifiers,
            time: if pressed { 0 } else { 5 },
        });
    }
    ui.update();
}

fn press_named(ui: &mut Ui, key: NamedKey, modifiers: Modifiers) {
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: Key::Named(key),
            text: None,
            modifiers,
            pressed,
            repeat: false,
        }));
    }
    ui.update();
}

/// Drives a key event like `Runner::on_event`: after each window event,
/// request and run a frame only when `Ui::needs_redraw` says one is due.
/// Returns whether the key press requested a frame before any explicit
/// `Ui::update` call.
fn settle_redraw_frames(ui: &mut Ui) {
    for _ in 0..32 {
        if !ui.needs_redraw() {
            break;
        }
        let now = std::time::Instant::now();
        ui.animate(now);
        ui.update();
        let _ = ui.paint(now);
    }
}

fn press_named_through_redraw_loop(ui: &mut Ui, key: NamedKey, modifiers: Modifiers) -> bool {
    let mut requested_on_press = false;
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: Key::Named(key),
            text: None,
            modifiers,
            pressed,
            repeat: false,
        }));
        let requested = ui.needs_redraw();
        if pressed {
            requested_on_press = requested;
        }
        if requested {
            let now = std::time::Instant::now();
            ui.animate(now);
            ui.update();
            let _ = ui.paint(now);
        }
    }
    requested_on_press
}

/// The editable title field, found by its text.
fn find_edit_node(text: &str) -> Option<NodeId> {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Edit(edit) = &document.nodes[id].kind
                && edit.text == text
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
}

/// Focuses the title field and submits `title` with Enter.
fn submit_title(ui: &mut Ui, state: &FolioState, id: &str, title: &str) {
    let buffer = buffer_of(state, id);
    let current = buffer.title_draft.get_untracked();
    let input = find_edit_node(&current).expect("the title field is drawn");
    with_doc(|document| document.pending_focus = Some(Some(input)));
    ui.update();
    buffer.title_draft.set(title.to_owned());
    ui.update();
    press_named(ui, NamedKey::Enter, Modifiers::default());
}

#[test]
fn an_embed_resolves_once_and_not_on_every_decorate() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    // p1's own load and the embed target, once each.
    assert_eq!(source.workspace_calls.get(), 2);
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    for caret in 0..3 {
        buffer.editor.select(caret, caret);
        ui.update();
    }
    assert_eq!(
        source.workspace_calls.get(),
        2,
        "decorating again must not ask the source again"
    );
    assert!(
        visible_text().contains("Two"),
        "the embed resolved: {}",
        visible_text()
    );
}

#[test]
fn editing_a_depth_one_page_embed_saves_its_own_buffer_and_not_the_host() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");

    assert_eq!(p2.text.get_untracked(), "xreferenced");
    assert_eq!(p1.text.get_untracked(), "intro\n\n![[id:p2]]\n");
    assert!(!p1.dirty.get(), "the host body stays clean");
    assert!(p2.dirty.get(), "the target buffer owns the draft");
    assert_eq!(p1.save_error.get_untracked(), None);
    assert!(visible_text().contains("xreferenced"));

    // The autosave timer writes the target, never the host.
    ui.tick(std::time::Instant::now() + std::time::Duration::from_secs(10));
    ui.update();
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 1, "xreferenced".to_owned())],
        "only the embedded target is saved"
    );
    assert!(!p2.dirty.get());
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
}

#[test]
fn editing_a_page_embed_shares_the_buffer_with_its_tab() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    ui.update();
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);

    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p2.text.get_untracked(), "xreferenced");
    assert_eq!(
        p2.editor.with(|editor| (*editor.text).clone()),
        Some("xreferenced".to_owned()),
        "the open tab editor follows the shared buffer"
    );

    // The other direction: editing in the tab updates the embed editor.
    state.switch_tab(1);
    ui.update();
    p2.host.focus();
    p2.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "y");
    assert_eq!(p2.text.get_untracked(), "yxreferenced");
    assert_eq!(
        view.editor.with(|editor| (*editor.text).clone()),
        Some("yxreferenced".to_owned()),
        "the embed editor follows the shared buffer"
    );
    assert_eq!(
        p1.text.get_untracked(),
        "intro\n\n![[id:p2]]\n",
        "the host body is never rewritten"
    );
}

#[test]
fn a_depth_three_embed_stays_read_only() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "![[id:p3]]"),
        ("p3", "Three", "![[id:p4]]"),
        ("p4", "Four", "read only"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("read only"), "{}", visible_text());

    let p2 = buffer_of(&state, "p2");
    let p3 = buffer_of(&state, "p3");
    assert!(!p2.embed_views.borrow().is_empty(), "depth 1 is editable");
    assert!(!p3.embed_views.borrow().is_empty(), "depth 2 is editable");
    assert!(
        state.buffer("p4").is_none(),
        "depth 3 is a read-only preview from the cache, not an editing buffer"
    );
    assert_eq!(
        source.workspace_calls.get(),
        4,
        "each page is read once for the preview; no extra depth-4 body is read"
    );
    ui.update();
}

#[test]
fn collapsing_an_editable_embed_keeps_the_title_and_editing_resumes() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "body text"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("body text"));

    click_icon_button(&mut ui, &icons::EXPAND_MORE.ch.to_string());
    let text = visible_text();
    assert!(text.contains("Two"), "the title stays: {text}");
    assert!(!text.contains("body text"), "the body is hidden: {text}");

    click_icon_button(&mut ui, &icons::CHEVRON_RIGHT.ch.to_string());
    assert!(
        visible_text().contains("body text"),
        "expanding restores the editable body"
    );

    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p2.text.get_untracked(), "xbody text");
    assert_eq!(p1.text.get_untracked(), "intro\n\n![[id:p2]]\n");
}

#[test]
fn editing_a_snippet_embed_edits_its_own_buffer() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:s1]]\n"),
        ("s1", "Journal", "2026-11-16 buy"),
    ]);
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("s1").expect("s1").page;
        page.content_type = "snippet".to_owned();
        page.language = Some("ledger".to_owned());
    }
    {
        let mut summaries = source.summaries.borrow_mut();
        let summary = summaries
            .iter_mut()
            .find(|summary| summary.id == "s1")
            .expect("s1 summary");
        summary.content_type = "snippet".to_owned();
        summary.language = Some("ledger".to_owned());
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let s1 = buffer_of(&state, "s1");
    let view = embed_view_of(&s1);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");

    assert_eq!(s1.text.get_untracked(), "x2026-11-16 buy");
    assert_eq!(p1.text.get_untracked(), "intro\n\n![[id:s1]]\n");
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
}

#[test]
fn a_snippet_embed_is_coloured_while_it_is_edited() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:s1]]\n"),
        (
            "s1",
            "Journal",
            "; journal\n2026-11-16 * Coffee\n    Expenses:Food   $4.50\n    Assets:Cash",
        ),
    ]);
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("s1").expect("s1").page;
        page.content_type = "snippet".to_owned();
        page.language = Some("ledger".to_owned());
    }
    {
        let mut summaries = source.summaries.borrow_mut();
        let summary = summaries
            .iter_mut()
            .find(|summary| summary.id == "s1")
            .expect("s1 summary");
        summary.content_type = "snippet".to_owned();
        summary.language = Some("ledger".to_owned());
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let s1 = buffer_of(&state, "s1");
    let view = embed_view_of(&s1);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    wait_for_grammar(
        &mut ui,
        "ledger",
        "2026-11-16 * Coffee\n    Expenses:Food   $4.50\n    Assets:Cash",
    );

    let colors_containing = |needle: &str| -> Vec<Color> {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.contains(needle)
                {
                    return text
                        .rich
                        .as_ref()
                        .map(|rich| {
                            rich.spans
                                .iter()
                                .filter_map(|span| span.style.color)
                                .collect()
                        })
                        .unwrap_or_default();
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            Vec::new()
        })
    };
    let p = crate::syntax::palette();
    let expense = colors_containing("Expenses:Food");
    assert!(expense.contains(&p.property), "account: {expense:?}");
    assert!(expense.contains(&p.number), "amount: {expense:?}");
    let comment = colors_containing("; journal");
    assert!(comment.contains(&p.comment), "comment: {comment:?}");
}

#[test]
fn clicking_an_embed_focuses_it_and_escape_returns_to_the_host() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);

    ui.update();
    let body_node = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("referenced")
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("the embedded body line is drawn");
    click_node(&mut ui, body_node);
    assert_eq!(
        focused_node(),
        view.host.get(),
        "clicking the embedded body focuses its editor"
    );
    // Where the click lands inside the line is layout-dependent; select the
    // end explicitly so the typed character has a stable position.
    let end = p2.text.get_untracked().len();
    view.editor.select(end, end);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p2.text.get_untracked(), "referencedx");

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(
        focused_node(),
        p1.host.get(),
        "Escape ends embed editing and returns to the host editor"
    );
}

#[test]
fn tapping_an_editable_embed_bottom_padding_focuses_the_inner_editor_end() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    let inner_editor = view.host.get().expect("the inner editor is mounted");

    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    let point = with_doc(|document| {
        let body = document.nodes[inner_editor]
            .parent
            .expect("the inner editor sits in its body");
        let rect = document
            .window_rect(body)
            .expect("the editable embed body is laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 - 4.0,
        )
    });
    click_point(&mut ui, point);

    let end = p2.text.get_untracked().len();
    assert_eq!(
        focused_node(),
        Some(inner_editor),
        "the bottom padding focuses the inner editor"
    );
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((end, end)),
        "the caret moves to the inner editor's end"
    );
    assert_eq!(
        p1.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 0)),
        "the host embed source line keeps its old caret"
    );
}

#[test]
fn an_embed_save_failure_stays_on_the_target_buffer() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    source.fail_save.set(true);

    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    ui.tick(std::time::Instant::now() + std::time::Duration::from_secs(10));
    ui.update();

    assert!(p2.dirty.get(), "the target draft is kept");
    assert_eq!(
        p2.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert_eq!(
        p1.save_error.get_untracked(),
        None,
        "the host save channel stays clean"
    );
    assert!(!p1.dirty.get());
    assert_eq!(p1.text.get_untracked(), "intro\n\n![[id:p2]]\n");
    assert!(
        visible_text().contains("保存できません"),
        "the target's failure is shown in its own embed"
    );
}

#[test]
fn an_embed_only_buffer_is_released_with_the_host_but_a_tab_buffer_stays() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(state.buffer("p2").is_some(), "the embed target is loaded");

    state.open_page("p3", "Three", "page");
    ui.update();
    assert!(state.buffer("p1").is_none());
    assert!(
        state.buffer("p2").is_none(),
        "the clean embed-only buffer is released with its host"
    );

    state.open_page("p1", "One", "page");
    ui.update();
    state.open("p2", "Two", "page", true);
    ui.update();
    state.open_page("p3", "Three", "page");
    ui.update();
    assert!(state.buffer("p1").is_none());
    assert!(
        state.buffer("p2").is_some(),
        "a buffer open in a tab stays alive"
    );
}

#[test]
fn an_embed_conflict_keeps_its_draft_off_the_host_and_stops_autosave() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p2.text.get_untracked(), "xreferenced");

    source.external_save("p2", "server body");
    source.conflict_save.set(true);
    state.save_document("p2");
    ui.update();

    assert!(p2.dirty.get());
    assert_eq!(p2.text.get_untracked(), "xreferenced");
    assert!(p2.conflict.get_untracked().is_some());
    assert_eq!(p2.save_error.get_untracked(), None);
    assert_eq!(p1.save_error.get_untracked(), None);
    assert!(!p1.dirty.get());
    assert_eq!(p1.text.get_untracked(), "intro\n\n![[id:p2]]\n");

    // A list refresh must not overwrite the dirty target draft.
    state.refresh_summaries();
    ui.update();
    assert_eq!(p2.text.get_untracked(), "xreferenced");

    // Autosave stays stopped while the conflict is unresolved.
    let attempts = source.save_attempts.get();
    state.save_document("p2");
    assert_eq!(source.save_attempts.get(), attempts, "no retry loop");
}

#[test]
fn the_open_button_opens_the_embedded_page_in_a_tab() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    assert_eq!(state.active_id().as_deref(), Some("p1"));

    click_icon_button(&mut ui, &icons::OPEN_IN_NEW.ch.to_string());

    assert_eq!(
        state.active_id().as_deref(),
        Some("p2"),
        "open page navigates the current tab"
    );
}

#[test]
fn the_embed_menu_has_open_and_unlink_and_focusing_uses_a_quiet_cap() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    ui.update();

    click_icon_button(&mut ui, &icons::MORE_HORIZ.ch.to_string());
    ui.update();
    let menu = visible_text();
    assert!(menu.contains("ページで開く"), "{menu}");
    assert!(menu.contains("リンク解除"), "{menu}");
    assert!(!menu.contains("編集"), "the menu has two items: {menu}");
    let menu_item = find_text_node("ページで開く").expect("the menu item is drawn");
    let (popup_border, item_height) = with_doc(|document| {
        let mut id = menu_item;
        let mut item_height = None;
        let mut popup_border = None;
        while let Some(parent) = document.nodes[id].parent {
            if document.nodes[id].listeners.click.is_some() && item_height.is_none() {
                item_height = document.window_rect(id).map(|rect| rect.height);
            }
            if document.nodes[parent].computed.background == ELEVATED {
                popup_border = Some((
                    document.nodes[parent].computed.border_top_width,
                    document.nodes[parent].computed.border_color,
                ));
                break;
            }
            id = parent;
        }
        (popup_border, item_height)
    });
    assert_eq!(
        popup_border,
        Some((1.0, HAIRLINE)),
        "the popup menu has a 1px hairline border"
    );
    assert!(
        item_height.is_some_and(|height| height >= 28),
        "the menu item keeps a 28px hit target: {item_height:?}"
    );
    click_icon_button(&mut ui, &icons::MORE_HORIZ.ch.to_string());
    ui.update();

    let body_node = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("referenced")
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("the embedded body is drawn");
    click_node(&mut ui, body_node);
    assert_eq!(
        focused_node(),
        view.host.get(),
        "clicking the embedded body focuses its editor"
    );
    let text = visible_text();
    assert!(!text.contains("Esc"), "the focused cap has no key hint");
    assert!(
        !text.contains(icons::CHECK.ch),
        "the focused cap has no done button"
    );
    assert_eq!(
        embed_bracket_color(),
        Some(EMBED_BRACKET_FOCUS),
        "the focused page embed colours its bracket instead of filling the cap"
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(focused_node(), p1.host.get());
    assert_eq!(
        embed_bracket_color(),
        Some(EMBED_BRACKET),
        "leaving the embed returns the bracket to the quiet colour"
    );
}

#[test]
fn unlinking_a_page_embed_dirties_and_saves_the_host_and_releases_the_target() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    assert!(state.buffer("p2").is_some(), "the embed target is loaded");
    ui.update();

    click_icon_button(&mut ui, &icons::MORE_HORIZ.ch.to_string());
    click_text_action(&mut ui, "リンク解除");
    ui.update();

    assert_eq!(p1.text.get_untracked(), "intro\n\n[[id:p2]]\n");
    assert!(p1.dirty.get(), "the host body owns the unlink edit");
    assert!(
        state.buffer("p2").is_none(),
        "the unreferenced embed buffer is released"
    );

    ui.tick(std::time::Instant::now() + std::time::Duration::from_secs(10));
    ui.update();
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "intro\n\n[[id:p2]]\n".to_owned())],
        "the unlinked host saves through the normal autosave"
    );
    assert!(!p1.dirty.get());
}

#[test]
fn unlinking_a_nested_page_embed_edits_its_own_target_buffer() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "middle\n\n![[id:p3]]\n"),
        ("p3", "Three", "deep"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    assert!(state.buffer("p3").is_some(), "the nested target is loaded");
    ui.update();

    click_embed_menu_for_title(&mut ui, "Three");
    click_text_action(&mut ui, "リンク解除");
    ui.update();

    assert_eq!(p2.text.get_untracked(), "middle\n\n[[id:p3]]\n");
    assert_eq!(
        p1.text.get_untracked(),
        "intro\n\n![[id:p2]]\n",
        "the outer host body is untouched"
    );
    assert!(p2.dirty.get(), "the nested target buffer owns the edit");
    assert!(!p1.dirty.get());
    assert!(
        state.buffer("p3").is_none(),
        "the no-longer-embedded target buffer is released"
    );

    ui.tick(std::time::Instant::now() + std::time::Duration::from_secs(10));
    ui.update();
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 1, "middle\n\n[[id:p3]]\n".to_owned())],
        "only the edited target buffer saves"
    );
}

#[test]
fn focusing_a_table_cell_in_an_embed_keeps_the_focus_cap() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "| A | B |\n| --- | --- |\n| 1 | 2 |\n"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    ui.update();

    let cell = view.cells.borrow()[0]
        .get()
        .expect("the embedded table cell is mounted");
    click_node(&mut ui, cell);
    ui.update();
    assert_eq!(
        focused_node(),
        Some(cell),
        "the table cell inside the embed takes focus"
    );
    let text = visible_text();
    assert!(
        !text.contains("Esc"),
        "the focused cap has no key hint: {text}"
    );
    assert!(
        !text.contains(icons::CHECK.ch),
        "the focused cap has no done check: {text}"
    );
    assert_eq!(
        embed_bracket_color(),
        Some(EMBED_BRACKET_FOCUS),
        "a table cell inside the embed keeps the embed's bracket focused"
    );

    p1.host.focus();
    ui.update();
    assert_eq!(
        embed_bracket_color(),
        Some(EMBED_BRACKET),
        "leaving the embed returns the bracket to the quiet colour"
    );
}

#[test]
fn an_embed_refreshes_when_the_target_changes_elsewhere() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "old body"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("old body"), "{}", visible_text());
    let calls = source.workspace_calls.get();

    // Another client edits the target; the next list refresh reports it.
    source.external_save("p2", "new body");
    state.refresh_summaries();
    ui.update();

    assert!(visible_text().contains("new body"), "{}", visible_text());
    assert!(!visible_text().contains("old body"), "{}", visible_text());
    assert_eq!(
        source.workspace_calls.get(),
        calls + 1,
        "the changed target is read exactly once more"
    );
}

#[test]
fn an_embed_refreshes_when_the_target_is_saved_in_app() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "old body"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("old body"), "{}", visible_text());

    // Open the target in a background tab, edit it and save it here.
    state.open("p2", "Two", "page", true);
    let p2 = buffer_of(&state, "p2");
    p2.text.set("new body".to_owned());
    state.on_buffer_change("p2", "new body");
    state.save_document("p2");
    ui.update();

    assert!(visible_text().contains("new body"), "{}", visible_text());
    assert!(!visible_text().contains("old body"), "{}", visible_text());
}

#[test]
fn an_embed_becomes_unresolved_when_the_target_is_deleted() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("referenced"), "{}", visible_text());
    let calls = source.workspace_calls.get();

    source.remove_page("p2");
    state.refresh_summaries();
    ui.update();

    let text = visible_text();
    assert!(
        text.contains(icons::LINK_OFF.ch),
        "the unresolved row is shown: {text}"
    );
    assert!(!text.contains(icons::WARNING.ch), "{text}");
    assert!(!text.contains("referenced"), "{text}");
    assert_eq!(
        source.workspace_calls.get(),
        calls,
        "a target the list no longer knows costs no read"
    );
}

#[test]
fn creating_the_target_resolves_a_previously_unresolved_title_embed() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[Missing Page]]\n")]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());
    let initial = visible_text();
    assert!(
        initial.contains("Missing Page") && initial.contains(icons::LINK_OFF.ch),
        "{initial}"
    );

    // The page is created elsewhere and appears in the next list refresh.
    source
        .create_page("Missing Page", "created body")
        .expect("the page is created");
    state.refresh_summaries();
    ui.update();

    let resolved = visible_text();
    assert!(resolved.contains("created body"), "{resolved}");
    assert!(!resolved.contains(icons::LINK_OFF.ch), "{resolved}");
}

#[test]
fn a_depth_four_embed_shows_the_target_title_not_its_id() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "![[id:p3]]"),
        ("p3", "Three", "![[id:p4]]"),
        ("p4", "Four", "![[id:p5]]"),
        ("p5", "Five", "deep"),
    ]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, true);
    let mut ui = mount(state.clone());

    let text = visible_text();
    assert!(text.contains("Five"), "{text}");
    assert!(
        !text.contains("id:p5"),
        "the depth-4 link shows the title: {text}"
    );
    assert_eq!(
        source.workspace_calls.get(),
        4,
        "the depth-4 target's body is never fetched"
    );
    assert!(
        state.buffer("p5").is_none(),
        "a depth-4 link gets no editing buffer"
    );

    ui.update();
    click_text_action(&mut ui, "Five");
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p5"),
        "the depth-4 link opens the target page"
    );
}

#[test]
fn flush_all_saves_dirty_embedded_targets_and_shows_a_failing_one() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert!(p2.dirty.get());

    assert!(state.flush_all());
    assert!(!p2.dirty.get(), "the embedded draft is flushed on close");
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 1, "xreferenced".to_owned())],
        "the embed target saves to its own Content"
    );

    // A failing embedded target keeps its draft and its error is visible in
    // the host's embed.
    p2.text.set("draft".to_owned());
    state.on_buffer_change("p2", "draft");
    source.fail_save.set(true);
    assert!(!state.flush_all());
    assert!(p2.dirty.get());
    ui.update();
    assert!(
        visible_text().contains("保存できません"),
        "the host shows the embedded target's failure: {}",
        visible_text()
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
}

#[test]
fn ctrl_s_flushes_dirty_embedded_targets() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert!(p2.dirty.get());
    assert!(!p1.dirty.get());

    shortcut(&mut ui, "s");
    assert!(!p2.dirty.get(), "Ctrl+S flushes the embedded draft");
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 1, "xreferenced".to_owned())]
    );
}

#[test]
fn an_embed_conflict_shows_the_notice_and_the_reload_action_in_place() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    source.external_save("p2", "server body");
    source.conflict_save.set(true);
    state.save_document("p2");
    ui.update();

    assert!(p2.conflict.get_untracked().is_some());
    assert_eq!(p2.save_error.get_untracked(), None);
    assert_eq!(p1.save_error.get_untracked(), None);
    let text = visible_text();
    assert!(text.contains("別の端末で更新されました"), "{text}");
    assert!(text.contains("読み直す"), "{text}");
    assert!(text.contains("この端末の下書きで上書き"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");

    click_text_action(&mut ui, "読み直す");
    assert_eq!(p2.conflict.get_untracked(), None);
    assert_eq!(p2.text.get_untracked(), "server body");
    assert!(!p2.dirty.get());
    ui.update();
    assert!(
        !visible_text().contains("別の端末で更新されました"),
        "{}",
        visible_text()
    );
}

#[test]
fn an_embed_conflict_overwrite_action_saves_the_embedded_draft() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    source.external_save("p2", "server body");
    source.conflict_save.set(true);
    state.save_document("p2");
    ui.update();
    assert!(p2.conflict.get_untracked().is_some());

    source.conflict_save.set(false);
    click_text_action(&mut ui, "この端末の下書きで上書き");
    assert_eq!(p2.conflict.get_untracked(), None);
    assert!(!p2.dirty.get());
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 2, "xreferenced".to_owned())],
        "the explicit action overwrites against the server's current revision"
    );
    assert!(
        source.title_updates.borrow().is_empty(),
        "a body-only conflict on an untabbed embed must not issue a title update"
    );
}

#[test]
fn a_self_embed_is_read_only_and_redecoration_does_not_panic() {
    let source = FakeSource::new(&[("p1", "One", "self\n\n![[id:p1]]\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    assert!(
        p1.embed_views.borrow().is_empty(),
        "a self embed is never an editing target"
    );
    assert!(
        visible_text().contains("self"),
        "the read-only preview still shows the page: {}",
        visible_text()
    );

    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    ui.update();
    p1.redecorate_all();
    ui.update();
    assert!(p1.text.get_untracked().starts_with("xself"));
    assert!(p1.embed_views.borrow().is_empty());
}

#[test]
fn a_cyclic_embed_releases_its_buffers_when_the_tab_leaves() {
    let source = FakeSource::new(&[
        ("p1", "One", "![[id:p2]]"),
        ("p2", "Two", "![[id:p1]]"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(state.buffer("p1").is_some());
    assert!(state.buffer("p2").is_some(), "depth 1 is loaded");
    assert!(
        buffer_of(&state, "p2")
            .direct_embeds
            .borrow()
            .contains("p1"),
        "the direct reference is recorded root-independently"
    );
    assert!(
        buffer_of(&state, "p2").embed_views.borrow().is_empty(),
        "the cycle back to p1 is not an editing target"
    );

    state.open_page("p3", "Three", "page");
    ui.update();
    assert!(
        state.buffer("p1").is_none(),
        "the closed tab's buffer is released"
    );
    assert!(
        state.buffer("p2").is_none(),
        "the cyclic embed target is released with the tab"
    );
}

#[test]
fn a_fragment_embed_stays_read_only() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2#sec]]\n"),
        ("p2", "Two", "fragment body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(
        visible_text().contains("fragment body"),
        "the fragment embed still shows a preview: {}",
        visible_text()
    );
    assert!(
        state.buffer("p2").is_none(),
        "a fragment embed does not load an editing buffer"
    );
    assert!(buffer_of(&state, "p1").embed_views.borrow().is_empty());

    // Even when the page is open in a tab, the fragment embed stays
    // read-only instead of editing the whole page.
    state.open("p2", "Two", "page", true);
    ui.update();
    let p2 = buffer_of(&state, "p2");
    assert_eq!(p2.text.get_untracked(), "fragment body");
    assert!(p2.embed_views.borrow().is_empty());
    assert!(buffer_of(&state, "p1").embed_views.borrow().is_empty());
}

#[test]
fn a_depth_three_preview_follows_edits_to_the_same_target_immediately() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "![[id:p3]]"),
        ("p3", "Three", "![[id:p4]]"),
        ("p4", "Four", "read only"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("read only"), "{}", visible_text());

    state.open("p4", "Four", "page", true);
    ui.update();
    let p4 = buffer_of(&state, "p4");
    p4.text.set("new deep".to_owned());
    state.on_buffer_change("p4", "new deep");
    ui.update();

    let text = visible_text();
    assert!(
        text.contains("new deep"),
        "the depth-3 preview follows the loaded buffer without a save: {text}"
    );
    assert!(
        !text.contains("read only"),
        "the old cached preview body is gone: {text}"
    );
    assert_eq!(p4.rev.get(), 1, "no save or revision change was needed");
    assert!(source.saves.borrow().is_empty());
}

#[test]
fn nested_prefetch_shares_the_fetch_budget_across_the_tree() {
    let mut p2_body = String::new();
    for number in 4..=43 {
        p2_body.push_str(&format!("![[id:p{number}]]\n\n"));
    }
    let mut p3_body = String::new();
    for number in 44..=83 {
        p3_body.push_str(&format!("![[id:p{number}]]\n\n"));
    }
    let mut pages: Vec<(String, String, String)> = vec![
        (
            "p1".to_owned(),
            "One".to_owned(),
            "![[id:p2]]\n\n![[id:p3]]\n".to_owned(),
        ),
        ("p2".to_owned(), "Two".to_owned(), p2_body),
        ("p3".to_owned(), "Three".to_owned(), p3_body),
    ];
    for number in 4..=83 {
        pages.push((
            format!("p{number}"),
            format!("Page {number}"),
            format!("body {number}"),
        ));
    }
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    assert_eq!(
        source.workspace_calls.get(),
        1 + MAX_PREFETCH_FETCHES,
        "one pass reads the host plus one shared budget across nested targets"
    );

    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();
    assert_eq!(
        source.workspace_calls.get(),
        1 + 2 + 80,
        "the deferred nested targets resolve on the next pass, with no extra reads"
    );
}

#[test]
fn refresh_summaries_does_not_read_embed_only_buffer_metadata() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let calls = source.workspace_calls.get();
    assert_eq!(calls, 2, "the host and its embed target are loaded");

    state.refresh_summaries();
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();
    assert_eq!(
        source.workspace_calls.get(),
        calls + 1,
        "only the tab's metadata is refreshed, not the embed-only buffer"
    );
}

#[test]
fn an_unreferenced_embed_buffer_is_released_after_its_save_succeeds() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    p2.text.set("draft".to_owned());
    state.on_buffer_change("p2", "draft");
    source.fail_save.set(true);
    p1.text.set("intro\n".to_owned());
    state.on_buffer_change("p1", "intro\n");
    ui.update();

    assert!(
        state.buffer("p2").is_some(),
        "a failed save keeps the unreferenced target so its retry can run"
    );
    assert!(p2.dirty.get());

    source.fail_save.set(false);
    state.save_document("p2");
    ui.update();
    assert!(!p2.dirty.get());
    assert!(
        state.buffer("p2").is_none(),
        "the buffer is released once the save succeeds and nothing references it"
    );
}

#[test]
fn an_unreferenced_conflicted_embed_buffer_is_released_after_reload() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    p2.text.set("draft".to_owned());
    state.on_buffer_change("p2", "draft");
    source.external_save("p2", "server body");
    source.conflict_save.set(true);
    state.save_document("p2");
    ui.update();
    assert!(p2.conflict.get_untracked().is_some());

    p1.text.set("intro\n".to_owned());
    state.on_buffer_change("p1", "intro\n");
    ui.update();
    assert!(
        state.buffer("p2").is_some(),
        "a conflicted buffer stays while the conflict is unresolved"
    );

    state.reload_document("p2");
    ui.update();
    assert!(
        state.buffer("p2").is_none(),
        "the buffer is released once the conflict is cleared and nothing references it"
    );
}

#[test]
fn a_shared_embed_buffer_keeps_its_direct_targets_across_roots() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "![[id:p3]]"),
        ("p3", "Three", "three\n\n![[id:p4]]\n"),
        ("p4", "Four", "read only"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(state.buffer("p2").is_some(), "depth 1 is loaded");
    assert!(state.buffer("p3").is_some(), "depth 2 is loaded");
    assert!(
        state.buffer("p4").is_none(),
        "depth 3 is a read-only preview under the p1 root"
    );
    assert!(
        buffer_of(&state, "p3")
            .direct_embeds
            .borrow()
            .contains("p4"),
        "the direct reference is recorded even when this root sees it at depth 3"
    );

    // The same p3 buffer is also opened as a tab, where p4 is depth 1 and
    // needs its editing buffer and view.
    state.open("p3", "Three", "page", true);
    state.switch_to_id("p3");
    ui.update();
    ui.update();
    let p3 = buffer_of(&state, "p3");
    assert!(
        state.buffer("p4").is_some(),
        "the p3 tab root buffers its depth-1 target"
    );
    let p4 = buffer_of(&state, "p4");
    assert!(
        !p4.embed_views.borrow().is_empty(),
        "the p3 tab's editable view for p4 exists"
    );

    // Re-run the p1 root's prefetch. It must not overwrite p3's shared
    // direct set or release p4, which the p3 tab still edits.
    let p1 = buffer_of(&state, "p1");
    p1.text.set("intro\n\n![[id:p2]]\n\n".to_owned());
    state.on_buffer_change("p1", "intro\n\n![[id:p2]]\n\n");
    ui.update();

    assert!(
        p3.direct_embeds.borrow().contains("p4"),
        "the p1 root does not erase p3's direct target"
    );
    assert!(
        state.buffer("p4").is_some(),
        "the p4 buffer needed by the p3 tab survives the p1 prefetch"
    );
    assert!(
        !p4.embed_views.borrow().is_empty(),
        "the p3 tab's editing view still exists"
    );
    let view = embed_view_of(&p4);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p4.text.get_untracked(), "xread only");
}

#[test]
fn a_deferred_prefetch_timeout_is_safe_after_the_tab_closes() {
    let mut body = String::from("intro\n\n");
    let mut pages: Vec<(String, String, String)> =
        vec![("p1".to_owned(), "One".to_owned(), String::new())];
    for number in 2..=66 {
        body.push_str(&format!("![[id:p{number}]]\n\n"));
    }
    pages[0].2 = body;
    for number in 2..=66 {
        pages.push((
            format!("p{number}"),
            format!("Page {number}"),
            format!("body {number}"),
        ));
    }
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    // The first pass stopped at the budget and scheduled a deferred pass.
    assert!(state.buffer("p1").is_some());

    // Leave the tab and release p1 (and its owner) before the timer runs.
    state.open_page("p2", "Page 2", "page");
    assert!(
        state.buffer("p1").is_none(),
        "the old tab buffer is released"
    );
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();
    assert!(
        state.buffer("p1").is_none(),
        "the deferred pass does not resurrect or read the disposed buffer"
    );
}

#[test]
fn saving_does_not_refresh_an_embed_only_buffers_metadata() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let calls = source.workspace_calls.get();
    assert_eq!(calls, 2, "the host and its embed target are loaded");
    let p1 = buffer_of(&state, "p1");
    p1.text.set("intro\n\n![[id:p2]]\nchanged".to_owned());
    state.on_buffer_change("p1", "intro\n\n![[id:p2]]\nchanged");
    state.save_document("p1");
    assert_eq!(
        source.workspace_calls.get(),
        calls + 1,
        "a save refreshes only the saved page's metadata"
    );
    assert!(
        buffer_of(&state, "p2").meta_stale.get(),
        "the embed-only buffer is marked stale for a future tab"
    );

    state.refresh_summaries();
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();
    assert_eq!(
        source.workspace_calls.get(),
        calls + 2,
        "the refresh reads the tab's metadata but not the embed-only buffer"
    );
}

#[test]
fn history_navigation_restores_each_entrys_scroll_position() {
    let body = (0..60)
        .map(|index| format!("段落 {index} の本文です。\n\n"))
        .collect::<String>();
    let source = FakeSource::new(&[("p1", "One", body.as_str()), ("p2", "Two", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1_scroll = state.view_for_id("p1").expect("p1 view").1.scroll;
    p1_scroll.scroll_to(0.0, 400.0);
    ui.update();
    let p1_position = p1_scroll.scroll_offset().y;
    assert!(p1_position > 0.0, "the long page can scroll");

    state.open_page("p2", "Two", "page");
    ui.update();
    ui.update();
    ui.update();
    let p2_scroll = state.view_for_id("p2").expect("p2 view").1.scroll;
    p2_scroll.scroll_to(0.0, 250.0);
    ui.update();
    let p2_position = p2_scroll.scroll_offset().y;
    assert!(p2_position > 0.0);

    state.back();
    ui.update();
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    let restored_p1 = state
        .view_for_id("p1")
        .expect("p1 view")
        .1
        .scroll
        .scroll_offset()
        .y;
    assert!(
        (restored_p1 - p1_position).abs() < 2.0,
        "back restores p1's scroll: {restored_p1} vs {p1_position}"
    );

    state.forward();
    ui.update();
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    let restored_p2 = state
        .view_for_id("p2")
        .expect("p2 view")
        .1
        .scroll
        .scroll_offset()
        .y;
    assert!(
        (restored_p2 - p2_position).abs() < 2.0,
        "forward restores p2's scroll: {restored_p2} vs {p2_position}"
    );
}

#[test]
fn opening_a_page_uses_the_current_tab_and_keeps_history() {
    let source = FakeSource::new(&[
        ("p1", "One", "# One\n\nfirst"),
        ("p2", "Two", "# Two\n\nsecond"),
    ]);
    let state = FolioState::new(source, true);
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "# One\n\nfirst"
    );

    state.open_page("p2", "Two", "page");
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(
        buffer_of(&state, "p2").text.get_untracked(),
        "# Two\n\nsecond"
    );

    state.back();
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "# One\n\nfirst"
    );
    state.forward();
    assert_eq!(
        buffer_of(&state, "p2").text.get_untracked(),
        "# Two\n\nsecond"
    );
}

#[test]
fn background_tabs_are_loaded_when_switched_to() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Two", "page", true);
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_index(), 0);
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "one");
    state.switch_tab(1);
    assert_eq!(state.active_index(), 1);
    assert_eq!(buffer_of(&state, "p2").text.get_untracked(), "two");
}

#[test]
fn editing_flushes_through_the_source_and_updates_the_revision() {
    let source = FakeSource::new(&[("p1", "One", "one")]);
    let fake: Rc<dyn WikiSource> = source.clone();
    let state = FolioState::new(fake, false);
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    state.save_active();
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "changed".to_owned())]
    );
    assert_eq!(buffer.rev.get(), 2);
    assert_eq!(buffer.saved_body.borrow().as_str(), "changed");
}

#[test]
fn ui_renders_the_page_without_permanent_chrome() {
    let source = FakeSource::new(&[("p1", "One", "# One\n\nbody")]);
    let state = FolioState::new(source, true);
    let _ui = mount(state);
}

#[test]
fn typing_in_the_shell_updates_the_active_body() {
    let source = FakeSource::new(&[("p1", "One", "hello")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(buffer.text.get_untracked(), "xhello");
}

#[test]
fn closing_a_tab_keeps_the_remaining_one_active() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Two", "page", true);
    state.switch_tab(1);
    state.close_tab(1);
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_index(), 0);
}

#[test]
fn tab_bar_updates_reactively_when_tabs_open_switch_and_close() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("first"), "{text}");
    assert!(!text.contains("Beta"), "{text}");

    state.open("p2", "Beta", "page", true);
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("Alpha"),
        "tab bar shows the first tab: {text}"
    );
    assert!(text.contains("Beta"), "tab bar shows the new tab: {text}");
    assert!(
        !text.contains("second"),
        "background page stays hidden: {text}"
    );

    state.switch_tab(1);
    ui.update();
    let text = visible_text();
    assert!(text.contains("Beta"), "{text}");
    assert!(text.contains("second"), "active page is shown: {text}");
    assert!(!text.contains("first"), "inactive page is hidden: {text}");

    state.close_tab(1);
    ui.update();
    let text = visible_text();
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("first"), "{text}");
    assert!(!text.contains("Beta"), "closed tab is gone: {text}");
    assert!(!text.contains("second"), "{text}");
}

#[test]
fn long_titles_clip_in_the_tab_and_wrap_in_the_page_heading() {
    let long_title = "0".repeat(64);
    let source = FakeSource::new(&[
        ("p1", long_title.as_str(), "first"),
        ("p2", "Beta", "second"),
    ]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();

    let tab_label = fit_chars(&long_title, 124.0, TYPE_SMALL);
    assert!(
        tab_label.ends_with('…'),
        "the long tab title is ellipsized: {tab_label:?}"
    );
    let tab_text = find_text_node(&tab_label).expect("the clipped tab title is drawn");
    let tab_title_rect = with_doc(|document| {
        let parent = document.nodes[tab_text].parent.expect("tab entry");
        let close = document.nodes[parent]
            .children
            .last()
            .copied()
            .expect("close slot");
        (
            document.window_rect(tab_text).expect("title rect"),
            document.window_rect(close).expect("close rect"),
        )
    });
    assert!(
        tab_title_rect.0.right() <= tab_title_rect.1.x,
        "the tab title never overlaps the close button: {tab_title_rect:?}"
    );
    assert!(
        tab_title_rect.0.height <= (TYPE_SMALL * 1.6).ceil() as i32 + 2,
        "the tab title stays on one line: {tab_title_rect:?}"
    );

    let heading = find_edit_node(&long_title).expect("the title field is drawn");
    let heading_rect = with_doc(|document| {
        document
            .window_rect(heading)
            .expect("the title field is laid out")
    });
    assert!(
        heading_rect.height > (TYPE_DISPLAY * 1.3) as i32 + 2,
        "a long heading wraps to more than one line: {heading_rect:?}"
    );
    assert!(
        heading_rect.right() <= 1280,
        "the wrapped heading stays inside the window: {heading_rect:?}"
    );
}

#[test]
fn tabs_and_top_bar_controls_use_the_36px_target() {
    let long_title = "とても長いタイトルのページでタブの幅を確かめる";
    let source = FakeSource::new(&[
        ("p1", "Alpha", "first"),
        ("p2", "Beta", "second"),
        ("p3", long_title, "third"),
    ]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    state.open("p3", long_title, "page", true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();

    let tab_text = find_text_node("Alpha").expect("the tab title is drawn");
    with_doc(|document| {
        let mut top = document.nodes[tab_text].parent.expect("tab entry");
        loop {
            if document.nodes[top].rect.height == 42 {
                break;
            }
            top = document.nodes[top].parent.expect("the top bar ancestor");
        }
        assert_eq!(document.nodes[top].rect.height, 42, "the top bar is 42px");
        let layout = document.nodes[top].parent.expect("layout root");
        let siblings = &document.nodes[layout].children;
        let index = siblings
            .iter()
            .position(|child| *child == top)
            .expect("the top bar is a layout child");
        let body = siblings[index + 1];
        assert_eq!(document.nodes[body].rect.y, 42, "the body starts at 42px");
        assert_eq!(
            document.nodes[body].rect.height, 858,
            "the body is 858px tall"
        );
    });
    let (tab_height, tab_width, tab_x) = with_doc(|document| {
        let tab = document.nodes[tab_text].parent.expect("tab entry");
        (
            document.nodes[tab].rect.height,
            document.nodes[tab].rect.width,
            document.nodes[tab].abs.x,
        )
    });
    assert_eq!(tab_height, 36, "tabs are 36px tall");
    assert_eq!(tab_width, 100, "a short tab takes the 100px minimum");
    assert_eq!(
        tab_x, 100,
        "the tabs follow the 16px padding and the 76px nav pair"
    );
    with_doc(|document| {
        assert_eq!(document.nodes[tab_text].computed.font_size, 13.0);
        assert_eq!(
            document.nodes[tab_text].computed.font_weight,
            FontWeight::SEMIBOLD
        );
    });

    let long_text = find_text_node(&fit_chars(long_title, 124.0, TYPE_SMALL))
        .expect("the long tab title is drawn");
    let long_width = with_doc(|document| {
        document.nodes[document.nodes[long_text].parent.expect("tab entry")]
            .rect
            .width
    });
    assert!(
        (100..=180).contains(&long_width),
        "a long tab stays between 100 and 180px: {long_width}"
    );

    let close_glyph = icons::CLOSE.ch.to_string();
    let close_count = || {
        with_doc(|document| {
            let mut count = 0;
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if matches!(
                    &document.nodes[id].kind,
                    NodeKind::Text(text) if text.text == close_glyph
                ) {
                    count += 1;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            count
        })
    };
    assert_eq!(
        close_count(),
        1,
        "only the active tab always shows its close button"
    );
    let close_glyph_node =
        find_text_node(&icons::CLOSE.ch.to_string()).expect("active close glyph");
    let (tab_rect, title_rect, close_rect) = with_doc(|document| {
        let tab = document.nodes[tab_text].parent.expect("tab entry");
        let close_icon = document.nodes[close_glyph_node].parent.expect("close icon");
        let close_button = document.nodes[close_icon].parent.expect("close button");
        (
            document.window_rect(tab).expect("tab laid out"),
            document.window_rect(tab_text).expect("title laid out"),
            document
                .window_rect(close_button)
                .expect("close button laid out"),
        )
    });
    assert_eq!(
        title_rect.x,
        tab_rect.x + 12,
        "the short tab title stays left aligned with 12px padding"
    );
    assert_eq!(
        close_rect.x + close_rect.width,
        tab_rect.x + tab_rect.width - 10,
        "the close button stays pinned to the right padding even at the 100px minimum"
    );
    let beta = find_text_node("Beta").expect("the inactive tab is drawn");
    let beta_rect = with_doc(|document| {
        let tab = document.nodes[beta].parent.expect("tab entry");
        document.window_rect(tab).expect("laid out")
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: PointF::new(
            beta_rect.x as f32 + beta_rect.width as f32 / 2.0,
            beta_rect.y as f32 + beta_rect.height as f32 / 2.0,
        ),
        modifiers: Modifiers::default(),
    });
    ui.update();
    assert_eq!(
        close_count(),
        2,
        "hovering an inactive tab reveals its close button"
    );
    ui.handle_event(WindowEvent::PointerLeft);
    ui.update();
    assert_eq!(
        close_count(),
        1,
        "leaving hides the inactive close button again"
    );

    let add = state.add_button.get().expect("the add button is laid out");
    assert_eq!(
        with_doc(|document| document.nodes[add].rect.height),
        36,
        "the add button is 36px"
    );
    let back = find_text_node(&icons::ARROW_BACK.ch.to_string()).expect("the back arrow");
    let (back_height, back_x) = with_doc(|document| {
        let icon = document.nodes[back].parent.expect("icon box");
        let button = document.nodes[icon].parent.expect("back button");
        (
            document.nodes[button].rect.height,
            document.nodes[button].abs.x,
        )
    });
    assert_eq!(back_height, 36, "back/forward are 36px");
    assert_eq!(back_x, 16, "the top bar keeps its 16px left padding");
    let close = find_text_node(&close_glyph).expect("the tab close icon");
    let close_height = with_doc(|document| {
        let icon = document.nodes[close].parent.expect("icon box");
        document.nodes[document.nodes[icon].parent.expect("close button")]
            .rect
            .height
    });
    assert_eq!(
        close_height, 28,
        "the tab close target is 28px inside the 36px tab"
    );
}

#[test]
fn tab_bar_chrome_text_is_not_selectable_and_keeps_its_actions() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    state.refresh_error.set(Some("更新できません".to_owned()));
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();

    let alpha = find_text_node("Alpha").expect("the tab title is drawn");
    let (texts, selectable) = with_doc(|document| {
        let mut top = document.nodes[alpha].parent.expect("tab entry");
        while document.nodes[top].rect.height != TOP_BAR_HEIGHT as i32 {
            top = document.nodes[top].parent.expect("top bar ancestor");
        }
        let mut texts = Vec::new();
        let mut selectable = Vec::new();
        let mut stack = vec![top];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind {
                texts.push(text.text.clone());
                if document.nodes[id].computed.user_select != UserSelect::None {
                    selectable.push(text.text.clone());
                }
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        (texts, selectable)
    });
    assert!(texts.iter().any(|text| text == "Alpha"), "{texts:?}");
    assert!(texts.iter().any(|text| text == "Beta"), "{texts:?}");
    assert!(
        texts.iter().any(|text| text == "更新できません"),
        "the notices live in the top bar: {texts:?}"
    );
    assert!(
        selectable.is_empty(),
        "top bar chrome must not be selectable: {selectable:?}"
    );

    // Dragging across the title must not start a document selection.
    let rect = with_doc(|document| {
        document
            .window_rect(alpha)
            .expect("the tab title is laid out")
    });
    let start = PointF::new(
        rect.x as f32 + 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    );
    let end = PointF::new(rect.x as f32 + rect.width as f32 - 2.0, start.y);
    ui.handle_event(WindowEvent::PointerButton {
        position: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: end,
        modifiers: Modifiers::default(),
    });
    ui.handle_event(WindowEvent::PointerButton {
        position: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 100,
    });
    ui.update();
    assert!(
        with_doc(|document| document.state.selection.is_none()),
        "dragging across a tab title must not select its text"
    );

    // Clicking the other tab still switches to it, and its close button
    // still closes it.
    click_text_with(&mut ui, "Beta", Modifiers::default());
    assert_eq!(state.active_index(), 1);
    click_icon_button(&mut ui, &icons::CLOSE.ch.to_string());
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_id().as_deref(), Some("p1"));
}

#[test]
fn home_header_aligns_with_the_centered_card_grid() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source, true);
    state.open_home();
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1600, 900),
        scale: Scale::ONE,
    });
    ui.update();
    ui.update();

    let sort_icon = find_text_node(&icons::SORT.ch.to_string()).expect("the sort icon");
    let (sort_x, sort_width, sort_height, group_height, group_bg, group_padding, group_x) =
        with_doc(|document| {
            let icon = document.nodes[sort_icon].parent.expect("icon box");
            let button = document.nodes[icon].parent.expect("sort button");
            let group = document.nodes[button].parent.expect("sort group");
            let rect = document.nodes[button].rect;
            (
                document.nodes[button].abs.x,
                rect.width,
                rect.height,
                document.nodes[group].rect.height,
                document.nodes[group].computed.background,
                document.nodes[group].computed.padding_left,
                document.nodes[group].abs.x,
            )
        });
    assert_eq!(sort_width, 38, "sort buttons are 38px wide");
    assert_eq!(sort_height, 32, "sort buttons are 32px tall");
    assert_eq!(group_height, 36, "the sort group is 36px tall");
    assert_eq!(group_bg, SURFACE, "the sort group sits on a surface fill");
    assert_eq!(group_padding, 2.0, "the sort group has 2px padding");

    let action_button = |glyph: &str| {
        let node = find_text_node(glyph).expect("the action icon is drawn");
        with_doc(|document| {
            let icon = document.nodes[node].parent.expect("icon box");
            let button = document.nodes[icon].parent.expect("action button");
            (
                document.nodes[button].abs.x,
                document.nodes[button].rect.width,
                document.nodes[button].rect.height,
            )
        })
    };
    let period = action_button(&icons::SCHEDULE.ch.to_string());
    let new_page = action_button(&icons::ADD.ch.to_string());
    let palette = action_button(&icons::SEARCH.ch.to_string());
    for (name, (_, width, height)) in [
        ("period", period),
        ("new page", new_page),
        ("palette", palette),
    ] {
        assert_eq!((width, height), (36, 36), "{name} action is 36x36");
    }
    assert_eq!(
        new_page.0 - period.0,
        44,
        "the action buttons are 36px wide with an 8px gap"
    );
    assert_eq!(palette.0 - new_page.0, 44);

    let title = find_text_node("Alpha").expect("the card title");
    let card = with_doc(|document| {
        let mut id = title;
        loop {
            let rect = document.nodes[id].rect;
            if rect.width == 220 && rect.height == 220 {
                return document.nodes[id].abs;
            }
            id = document.nodes[id].parent.expect("the card ancestor");
        }
    });
    assert_eq!(
        card.x, 100,
        "the 1400px grid is centered in a 1600px window"
    );
    assert_eq!(
        group_x, card.x,
        "the header segment starts at the grid's left edge"
    );
    assert_eq!(
        sort_x,
        card.x + 2,
        "the sort buttons sit inside the segment's 2px padding"
    );
}

#[test]
fn folds_live_per_tab_and_reset_when_the_tab_navigates() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "first"),
        ("p2", "Beta", "second"),
        ("p3", "Gamma", "third"),
    ]);
    let state = FolioState::new(source, true);
    let _ui = mount(state.clone());
    let tab0 = state.tabs.get_untracked()[0].folded;
    tab0.set(vec![0]);

    state.open("p2", "Beta", "page", true);
    let tab1 = state.tabs.get_untracked()[1].folded;
    tab1.set(vec![10]);
    state.switch_tab(0);
    assert_eq!(tab0.get_untracked(), vec![0], "tab 0 keeps its fold");
    assert_eq!(tab1.get_untracked(), vec![10], "tab 1 keeps its fold");
    state.switch_tab(1);
    assert_eq!(tab1.get_untracked(), vec![10]);

    // Navigating the active tab to another page resets that tab's folds;
    // the other tab's view state is untouched.
    state.open("p3", "Gamma", "page", false);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p3"));
    assert!(
        state.tabs.get_untracked()[state.active_index()]
            .folded
            .get_untracked()
            .is_empty(),
        "a new page in the tab starts unfolded"
    );
    assert_eq!(tab0.get_untracked(), vec![0], "tab 0 is untouched");
}

#[test]
fn save_failure_keeps_dirty_edits_across_switch_and_close() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Beta", "page", true);
    let p1 = buffer_of(&state, "p1");
    p1.text.set("edited first".to_owned());
    state.on_buffer_change("p1", "edited first");
    assert!(p1.dirty.get());

    source.fail_save.set(true);
    state.switch_tab(1);
    assert_eq!(state.active_index(), 1);
    assert!(p1.dirty.get(), "switching must not clear dirty");
    assert_eq!(p1.text.get_untracked(), "edited first");
    assert_eq!(
        p1.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(source.saves.borrow().is_empty());

    state.switch_tab(0);
    assert!(p1.dirty.get());
    assert_eq!(
        p1.save_error.get_untracked().as_deref(),
        Some("保存できません"),
        "switching back must not clear the save error"
    );

    let tabs_before = state.tabs.get_untracked().len();
    state.close_tab(0);
    assert_eq!(
        state.tabs.get_untracked().len(),
        tabs_before,
        "a failed save keeps the tab open"
    );
    assert!(state.buffer("p1").is_some());
    assert_eq!(p1.text.get_untracked(), "edited first");

    source.fail_save.set(false);
    state.save_active();
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "edited first".to_owned())]
    );

    state.close_tab(0);
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert!(state.buffer("p1").is_none());
    assert_eq!(state.active_index(), 0);
}

#[test]
fn cross_document_undo_does_not_touch_or_save_another_page() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");

    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "A");
    assert_eq!(p1.text.get_untracked(), "Afirst");

    state.switch_tab(1);
    ui.update();
    p2.host.focus();
    p2.editor.select(0, 0);
    ui.update();
    // p2 has no undo step from switching: undo must not restore p1's text.
    shortcut(&mut ui, "z");
    assert_eq!(p2.text.get_untracked(), "second");
    assert_eq!(p1.text.get_untracked(), "Afirst");

    type_text(&mut ui, "B");
    assert_eq!(p2.text.get_untracked(), "Bsecond");
    shortcut(&mut ui, "z");
    assert_eq!(p2.text.get_untracked(), "second");
    assert_eq!(p1.text.get_untracked(), "Afirst");

    state.save_active();
    for (id, _, body) in source.saves.borrow().iter() {
        assert!(
            !(id == "p2" && body == "Afirst"),
            "p1's text was saved into p2"
        );
    }
}

#[test]
fn save_response_normalization_reconciles_the_editor_without_a_save_loop() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    *source.normalize.borrow_mut() = Some(Box::new(|body| format!("{}\n", body.trim_end())));
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(p1.text.get_untracked(), "xfirst");

    state.save_active();
    assert_eq!(source.saves.borrow().len(), 1);
    assert_eq!(p1.saved_body.borrow().as_str(), "xfirst\n");
    assert_eq!(
        p1.text.get_untracked(),
        "xfirst",
        "the receipt must not add the canonical newline while editing"
    );
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
    assert_eq!(
        p1.editor.with(|editor| (*editor.text).clone()),
        Some("xfirst".to_owned())
    );

    state.save_active();
    assert_eq!(
        source.saves.borrow().len(),
        1,
        "reconciliation must not schedule another save"
    );

    p1.editor.select(6, 6);
    ui.update();
    type_text(&mut ui, "!");
    assert_eq!(p1.text.get_untracked(), "xfirst!");
    state.save_active();
    assert_eq!(source.saves.borrow().len(), 2);
    assert_eq!(
        p1.text.get_untracked(),
        "xfirst!",
        "each save keeps the editor text without a newline jump"
    );
}

#[test]
fn errors_use_separate_channels_and_short_copy() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    source.fail_refresh.set(true);
    state.refresh_summaries();
    ui.update();
    assert_eq!(
        state.refresh_error.get_untracked().as_deref(),
        Some("更新できません")
    );
    let p1 = buffer_of(&state, "p1");
    assert_eq!(p1.save_error.get_untracked(), None);
    let text = visible_text();
    assert!(text.contains("更新できません"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");
    assert!(!text.contains("offline"), "{text}");

    source.fail_save.set(true);
    p1.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    state.save_active();
    ui.update();
    assert_eq!(
        p1.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    let text = visible_text();
    assert!(text.contains("保存できません"), "{text}");
    assert!(!text.contains("offline"), "{text}");

    source.fail_create.set(true);
    state.new_page();
    ui.update();
    assert_eq!(
        state.new_page_error.get_untracked().as_deref(),
        Some("新規ページを作成できません")
    );
    assert_eq!(
        p1.save_error.get_untracked().as_deref(),
        Some("保存できません"),
        "a new-page failure is not a save failure"
    );
    let text = visible_text();
    assert!(text.contains("新規ページを作成できません"), "{text}");
    assert!(!text.contains("offline"), "{text}");
}

#[test]
fn connection_status_dot_tracks_source_failures() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert_eq!(dot_color(&state), HAIRLINE_STRONG);

    let p1 = buffer_of(&state, "p1");
    p1.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    source.fail_save.set(true);
    state.save_active();
    ui.update();
    assert_eq!(state.status.get_untracked(), Source::Offline);
    assert_eq!(
        dot_color(&state),
        MISSING,
        "an unreachable save is the grey offline dot"
    );

    source.fail_save.set(false);
    state.save_active();
    ui.update();
    assert_eq!(state.status.get_untracked(), Source::Server);
    assert_eq!(dot_color(&state), HAIRLINE_STRONG);
}

#[test]
fn status_dot_shows_saving_retrying_and_error_states() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    assert_eq!(dot_color(&state), HAIRLINE_STRONG);

    let buffer = edit_buffer(&state, "p1", "draft");
    ui.update();
    assert_eq!(dot_color(&state), ACCENT, "a dirty draft is saving");
    state.save_document("p1");
    ui.update();
    assert_eq!(dot_color(&state), ACCENT);

    let plan = runner.plans.borrow()[0].clone();
    runner.push(SaveEvent::PlanRetry {
        request_id: plan.request_id.clone(),
        error: SourceError::plain("response lost"),
    });
    state.pump_save_events();
    ui.update();
    assert_eq!(
        dot_color(&state),
        WARNING,
        "PlanRetry is the retry-waiting state"
    );

    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Err(SourceError::plain("HTTP 500: internal error")),
    });
    state.pump_save_events();
    ui.update();
    assert_eq!(
        dot_color(&state),
        DANGER,
        "a server-side failure needs intervention"
    );
    assert!(buffer.dirty.get());
}

#[test]
fn status_popover_shows_details_copy_and_closes() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let _buffer = edit_buffer(&state, "p1", "draft");
    *source.save_error_message.borrow_mut() = Some("HTTP 500: internal error".to_owned());
    source.fail_save.set(true);
    state.save_active();
    state.save_active();
    ui.update();

    let snapshot = status_snapshot(&state);
    assert_eq!(snapshot.kind, StatusKind::Error);
    assert_eq!(snapshot.badge, "応答なし");
    assert_eq!(snapshot.pending, 1);
    let problem = snapshot.problem.as_ref().expect("a save problem");
    assert_eq!(problem.http_status, Some(500));
    assert_eq!(problem.attempts, 2);

    open_status(&mut ui, &state);
    assert!(state.status_open.get_untracked());
    let text = visible_text();
    assert!(text.contains("接続先 ローカル"), "{text}");
    assert!(text.contains("応答なし"), "{text}");
    assert!(!text.contains("接続済み"), "{text}");
    assert!(text.contains("未回収の保存"), "{text}");
    assert!(text.contains("1件"), "{text}");
    assert!(text.contains("サーバーが応答しません"), "{text}");
    assert!(text.contains("詳細"), "{text}");
    assert!(!text.contains("HTTP 500 · 2回試行"), "{text}");

    click_text_action(&mut ui, "詳細");
    assert!(state.status_detail_open.get_untracked());
    let text = visible_text();
    assert!(text.contains("HTTP 500 · 2回試行"), "{text}");
    assert!(text.contains("最終試行"), "{text}");
    assert!(text.contains("HTTP 500: internal error"), "{text}");
    let detail = find_text_node("HTTP 500: internal error").expect("the raw error is shown");
    assert_eq!(
        with_doc(|document| document.nodes[detail].computed.user_select),
        UserSelect::Text,
        "the detail body is selectable"
    );

    ui.take_requests();
    let copy = click_icon_button_node(&icons::CONTENT_COPY.ch.to_string());
    click_node(&mut ui, copy);
    let copied = ui
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: ClipboardKind::Clipboard,
                text,
            } => Some(text),
            _ => None,
        })
        .expect("the diagnostic text is copied");
    assert!(copied.contains("接続先 ローカル"), "{copied}");
    assert!(copied.contains("HTTP 500 · 2回試行"), "{copied}");
    assert!(copied.contains("HTTP 500: internal error"), "{copied}");
    assert!(state.status_copied.get_untracked());

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.status_open.get_untracked());
    assert!(!visible_text().contains("未回収の保存"));

    open_status(&mut ui, &state);
    click_point(&mut ui, PointF::new(640.0, 10.0));
    assert!(
        !state.status_open.get_untracked(),
        "an outside click closes the popover"
    );
}

#[test]
fn status_popover_stops_retries_and_keeps_the_local_draft() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = edit_buffer(&state, "p1", "draft");
    *source.save_error_message.borrow_mut() = Some("HTTP 500: internal error".to_owned());
    source.fail_save.set(true);
    state.save_active();
    ui.update();
    let attempts = source.save_attempts.get();
    assert_eq!(attempts, 1);

    open_status(&mut ui, &state);
    let text = visible_text();
    assert!(
        text.contains("再試行を中止（ローカル下書きを保持）"),
        "{text}"
    );
    assert!(text.contains("今すぐ再試行"), "{text}");
    click_text_action(&mut ui, "再試行を中止（ローカル下書きを保持）");
    assert!(buffer.retry_stopped.get());
    assert!(buffer.dirty.get());
    assert_eq!(buffer.text.get_untracked(), "draft");
    assert!(buffer.pending_write.borrow().is_none());
    assert_eq!(source.save_attempts.get(), attempts);
    advance_ui(&mut ui, 60_000);
    assert_eq!(
        source.save_attempts.get(),
        attempts,
        "a stopped retry does not fire automatically"
    );

    source.fail_save.set(false);
    click_text_action(&mut ui, "今すぐ再試行");
    assert_eq!(source.save_attempts.get(), attempts + 1);
    assert!(!buffer.dirty.get());
    assert_eq!(buffer.save_error.get_untracked(), None);
    assert!(buffer.save_problem.get_untracked().is_none());
    assert_eq!(dot_color(&state), HAIRLINE_STRONG);
}

#[test]
fn snapshot_mode_ignores_the_cached_session() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    *source.session.borrow_mut() = Some(SessionFile {
        tabs: vec![SessionTab {
            id: "p2".to_owned(),
            title: "Beta".to_owned(),
            kind: "page".to_owned(),
            scroll: 0.0,
            outline: 0,
        }],
        active: 0,
        ..Default::default()
    });

    let snapshot = FolioState::new(source.clone(), true);
    assert_eq!(snapshot.tabs.get_untracked().len(), 1);
    assert_eq!(snapshot.tabs.get_untracked()[0].id, "p1");

    let restored = FolioState::new(source, false);
    assert_eq!(restored.tabs.get_untracked().len(), 1);
    assert_eq!(restored.tabs.get_untracked()[0].id, "p2");
}

#[test]
fn keyboard_tab_switch_moves_focus_to_the_new_document() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "A");
    assert_eq!(p1.text.get_untracked(), "Afirst");

    let tab_key = Key::Named(NamedKey::Tab);
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: tab_key.clone(),
            text: None,
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            pressed,
            repeat: false,
        }));
    }
    ui.update();
    assert_eq!(state.active_index(), 1);

    // No manual p2.host.focus(): the switch itself must move focus.
    type_text(&mut ui, "B");
    assert_eq!(p2.text.get_untracked(), "Bsecond");
    assert_eq!(p1.text.get_untracked(), "Afirst");
}

#[test]
fn autosave_retry_attempts_save_again_while_status_is_offline() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let p1 = buffer_of(&state, "p1");
    p1.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");

    source.fail_save.set(true);
    state.save_active();
    assert_eq!(source.save_attempts.get(), 1);
    assert_eq!(state.status.get_untracked(), Source::Offline);
    assert!(p1.dirty.get());
    assert_eq!(
        p1.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );

    // The cached status is still Offline; the retry must still try the RPC.
    source.fail_save.set(false);
    state.save_active();
    assert_eq!(source.save_attempts.get(), 2);
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
    assert_eq!(state.status.get_untracked(), Source::Server);
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "changed".to_owned())]
    );
}

#[test]
fn flush_all_keeps_dirty_documents_when_save_fails() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Beta", "page", true);
    let p2 = buffer_of(&state, "p2");
    p2.text.set("changed".to_owned());
    state.on_buffer_change("p2", "changed");
    assert_eq!(state.active_index(), 0);

    source.fail_save.set(true);
    assert!(!state.flush_all());
    assert_eq!(
        state.active_index(),
        1,
        "the failing document is brought into view"
    );
    assert!(p2.dirty.get());
    assert_eq!(p2.text.get_untracked(), "changed");
    assert_eq!(
        p2.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(source.saves.borrow().is_empty());

    source.fail_save.set(false);
    assert!(state.flush_all());
    assert!(!p2.dirty.get());
    assert_eq!(p2.save_error.get_untracked(), None);
    assert_eq!(source.saves.borrow().len(), 1);
}

#[test]
fn load_failure_is_retried_when_returning_to_the_tab() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    source.fail_load.set(true);
    let state = FolioState::new(source.clone(), true);
    let p1 = buffer_of(&state, "p1");
    assert_eq!(
        p1.load_error.get_untracked().as_deref(),
        Some("ページを読み込めません")
    );
    assert_eq!(p1.text.get_untracked(), "");

    source.fail_load.set(false);
    state.open("p2", "Beta", "page", true);
    assert_eq!(buffer_of(&state, "p2").text.get_untracked(), "second");
    state.switch_tab(1);
    state.switch_tab(0);
    assert_eq!(p1.load_error.get_untracked(), None);
    assert_eq!(p1.text.get_untracked(), "first");
}

#[test]
fn load_failure_is_retried_on_refresh() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    source.fail_load.set(true);
    let state = FolioState::new(source.clone(), true);
    let p1 = buffer_of(&state, "p1");
    assert!(p1.load_error.get_untracked().is_some());

    source.fail_load.set(false);
    state.refresh_summaries();
    assert_eq!(p1.load_error.get_untracked(), None);
    assert_eq!(p1.text.get_untracked(), "first");
    assert_eq!(state.status.get_untracked(), Source::Server);
}

#[test]
fn ctrl_n_focuses_the_new_page_after_its_row_mounts() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "A");
    assert_eq!(p1.text.get_untracked(), "Afirst");

    let n_key = Key::Character("n".to_owned());
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::Key(KeyEvent {
            key: n_key.clone(),
            text: None,
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            pressed,
            repeat: false,
        }));
    }
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_index(), 1);
    let new_id = state.tabs.get_untracked()[1].id.clone();
    let new_page = buffer_of(&state, &new_id);
    assert_eq!(
        focused_node(),
        new_page.host.get(),
        "the new page's editor must receive focus"
    );

    type_text(&mut ui, "X");
    assert!(
        new_page.text.get_untracked().starts_with('X'),
        "typing must go to the new page: {}",
        new_page.text.get_untracked()
    );
    assert_eq!(
        p1.text.get_untracked(),
        "Afirst",
        "the hidden previous page must not receive edits"
    );
}

#[test]
fn initial_page_focuses_its_editor() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.update();
    let p1 = buffer_of(&state, "p1");
    assert_eq!(focused_node(), p1.host.get());
}

#[test]
fn clicking_add_opens_a_new_home_tab_and_keeps_the_page_edit() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "A");

    let rect = state.add_button.rect().expect("add button laid out");
    let center = PointF::new(
        rect.x as f32 + rect.width as f32 * 0.5,
        rect.y as f32 + rect.height as f32 * 0.5,
    );
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: center,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
            time: if pressed { 0 } else { 5 },
        });
    }
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 3);
    assert_eq!(state.active_index(), 2);
    assert!(is_home_id(
        &state.active_id_untracked().expect("active tab")
    ));
    assert_eq!(p1.text.get_untracked(), "Afirst");
    assert_eq!(
        state.tabs.get_untracked()[0].id,
        "p1",
        "the page tab stays open"
    );
}

#[test]
fn clicking_a_body_link_opens_the_target_in_the_current_tab() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    assert_eq!(state.active_id().as_deref(), Some("p1"));

    click_editor_text(&mut ui, &state, "p1", 0, "Two", Modifiers::default());

    assert_eq!(
        state.active_id().as_deref(),
        Some("p2"),
        "a plain click replaces the current tab"
    );
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(buffer_of(&state, "p2").text.get_untracked(), "two body");
}

#[test]
fn ctrl_clicking_a_body_link_opens_a_background_tab_without_switching() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Two", Modifiers::PRIMARY);

    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_index(), 0, "the current tab keeps focus");
    assert_eq!(state.tabs.get_untracked()[1].id, "p2");
    assert_eq!(state.active_id().as_deref(), Some("p1"));
}

#[test]
fn clicking_an_unresolved_title_link_creates_and_opens_the_page() {
    let source = FakeSource::new(&[("p1", "One", "[[Fresh Page]]")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Fresh Page", Modifiers::default());

    let active = state.active_id().expect("a page is open");
    assert_ne!(active, "p1");
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == active)
        .expect("the created page is listed");
    assert_eq!(summary.title, "Fresh Page");
    assert_eq!(
        buffer_of(&state, &active).text.get_untracked(),
        "",
        "a page created from an unresolved link starts with an empty body"
    );
}

#[test]
fn clicking_a_non_link_byte_does_not_navigate() {
    let source = FakeSource::new(&[("p1", "One", "plain text"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "plain", Modifiers::default());

    assert_eq!(state.active_id().as_deref(), Some("p1"));
    assert_eq!(state.tabs.get_untracked().len(), 1);
}

#[test]
fn typing_after_a_link_click_still_edits() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Two", Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("p2"));

    type_text(&mut ui, "X");
    let p2 = buffer_of(&state, "p2");
    assert!(
        p2.text.get_untracked().starts_with('X'),
        "typing must go to the opened page: {}",
        p2.text.get_untracked()
    );
}

#[test]
fn clicking_a_link_navigates_in_one_click_without_opening_completion() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n[[Two|Label]]"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    // The link line is inactive, so its markers reveal under the pointer
    // after the press while the completion binding is active.
    click_editor_text(&mut ui, &state, "p1", 1, "Label", Modifiers::default());

    assert_eq!(state.active_id().as_deref(), Some("p2"));
    assert!(
        state.completion.open.get_untracked().is_none(),
        "clicking a link must not open link completion"
    );
}

#[test]
fn clicking_an_unresolved_link_with_completion_active_stays_one_click() {
    let source = FakeSource::new(&[("p1", "One", "intro\n[[Fresh Page]]")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    source.fail_create.set(true);

    click_editor_text(&mut ui, &state, "p1", 1, "Fresh Page", Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    assert!(
        state.completion.open.get_untracked().is_none(),
        "even when creation fails, a click never opens completion"
    );

    source.fail_create.set(false);
    click_editor_text(&mut ui, &state, "p1", 1, "Fresh Page", Modifiers::default());
    let active = state.active_id().expect("the created page is active");
    assert_ne!(active, "p1");
    assert!(state.completion.open.get_untracked().is_none());
}

#[test]
fn a_link_click_is_claimed_at_pointer_down_and_activates_on_release() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n[[Two|Label]] tail"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let editor = buffer.editor;
    let end = buffer.text.get_untracked().len();
    editor.select(end, end);
    ui.update();
    let before = editor.with(|e| (e.anchor, e.focus));
    let point = editor_text_point(&state, "p1", 1, "Label");

    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.update();
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "the press only records the pending link"
    );
    assert_eq!(
        editor.with(|e| (e.anchor, e.focus)),
        before,
        "the press over a link does not move the editor caret"
    );
    assert_eq!(buffer.text.get_untracked(), "intro\n[[Two|Label]] tail");

    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 5,
    });
    ui.update();
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p2"),
        "the release without a drag opens the link in one click"
    );
}

#[test]
fn dragging_from_a_link_selects_text_instead_of_navigating() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n[[Two|Label]] tail"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let start = editor_text_point(&state, "p1", 1, "Label");
    let end = PointF::new(start.x + 24.0, start.y);
    ui.handle_event(WindowEvent::PointerButton {
        position: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: end,
        modifiers: Modifiers::default(),
    });
    ui.handle_event(WindowEvent::PointerButton {
        position: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 50,
    });
    ui.update();

    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "a drag from a link is a selection, not a navigation"
    );
    let (anchor, focus) = buffer
        .editor
        .with(|e| (e.anchor, e.focus))
        .expect("editor data");
    assert_ne!(anchor, focus, "the drag selected text");
}

#[test]
fn a_link_drag_that_returns_to_the_press_point_does_not_navigate() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n[[Two|Label]] tail"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let start = editor_text_point(&state, "p1", 1, "Label");
    let far = PointF::new(start.x + 24.0, start.y);
    let back = PointF::new(start.x + 1.0, start.y);
    ui.handle_event(WindowEvent::PointerButton {
        position: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: far,
        modifiers: Modifiers::default(),
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: back,
        modifiers: Modifiers::default(),
    });
    ui.handle_event(WindowEvent::PointerButton {
        position: back,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 50,
    });
    ui.update();

    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "a drag cancels the link even when it returns near the start"
    );
}

#[test]
fn url_clicks_open_the_browser_without_creating_a_page_or_chooser() {
    let source = FakeSource::new(&[(
        "p1",
        "One",
        "[仕様](https://example.net/a) と https://example.org/x",
    )]);
    let state = FolioState::new(source.clone(), true);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = opened.clone();
    *state.open_url_runner.borrow_mut() = Box::new(move |url| {
        record.borrow_mut().push(url.to_owned());
        Ok(())
    });
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let before = buffer.editor.with(|editor| (editor.anchor, editor.focus));

    click_editor_text(&mut ui, &state, "p1", 0, "仕様", Modifiers::default());
    assert_eq!(
        *opened.borrow(),
        vec!["https://example.net/a".to_owned()],
        "the Markdown link opens its destination"
    );
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "a URL click stays in the current page"
    );
    assert_eq!(
        buffer.editor.with(|editor| (editor.anchor, editor.focus)),
        before,
        "claiming the URL click keeps the editor caret in place"
    );
    assert!(state.chooser.get_untracked().is_none());
    assert_eq!(
        source.summaries.borrow().len(),
        1,
        "a URL is not treated as a creatable wiki title"
    );

    click_editor_text(
        &mut ui,
        &state,
        "p1",
        0,
        "https://example.org/x",
        Modifiers::default(),
    );
    assert_eq!(
        *opened.borrow(),
        vec![
            "https://example.net/a".to_owned(),
            "https://example.org/x".to_owned()
        ],
        "a bare URL also opens its destination"
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    assert!(state.chooser.get_untracked().is_none());
}

#[test]
fn right_clicking_a_url_does_not_show_the_wiki_link_menu() {
    let source = FakeSource::new(&[("p1", "One", "[仕様](https://example.net/a)")]);
    let state = FolioState::new(source, true);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = opened.clone();
    *state.open_url_runner.borrow_mut() = Box::new(move |url| {
        record.borrow_mut().push(url.to_owned());
        Ok(())
    });
    let mut ui = mount(state.clone());
    let point = editor_text_point(&state, "p1", 0, "仕様");

    click_other_button(&mut ui, point, PointerButton::Secondary);
    assert!(state.link_menu.get_untracked().is_none());
    assert!(!visible_text().contains("新しいウィンドウで開く"));
    assert!(
        opened.borrow().is_empty(),
        "the right click neither opens the browser nor the wiki link menu"
    );
}

#[test]
fn open_url_prefers_xdg_open_and_falls_back_to_gio() {
    let calls: RefCell<Vec<(String, Vec<String>)>> = RefCell::new(Vec::new());
    let run = |program: &str, args: &[&str]| {
        calls.borrow_mut().push((
            program.to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        ));
        program == "gio"
    };
    assert_eq!(open_url_with("https://example.org/x", &run), Ok(()));
    assert_eq!(
        *calls.borrow(),
        vec![
            (
                "xdg-open".to_owned(),
                vec!["https://example.org/x".to_owned()]
            ),
            (
                "gio".to_owned(),
                vec!["open".to_owned(), "https://example.org/x".to_owned()]
            )
        ]
    );

    calls.borrow_mut().clear();
    assert!(open_url_with("file:///tmp/x", &run).is_err());
    assert!(
        calls.borrow().is_empty(),
        "non-HTTP URLs never reach the opener"
    );

    assert!(
        open_url_with("https://example.org/x", &|_, _| false).is_err(),
        "a missing browser is reported, not silently ignored"
    );
}

#[test]
fn a_same_title_link_shows_the_chooser_and_the_row_opens_its_page() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());

    let chooser = state.chooser.get_untracked().expect("the chooser is shown");
    assert_eq!(
        chooser
            .candidates
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"],
        "candidates are ordered deterministically"
    );
    assert_eq!(
        state.active_id().as_deref(),
        Some("p1"),
        "nothing opened yet"
    );

    click_node(
        &mut ui,
        find_text_node("alpha body").expect("the excerpt is drawn"),
    );

    assert_eq!(state.active_id().as_deref(), Some("a"));
    assert!(state.chooser.get_untracked().is_none());
}

#[test]
fn the_same_title_chooser_renders_aliases_and_markdown_as_plain_previews() {
    let target_id = "a".repeat(64);
    let candidate_body =
        format!("[[id:{target_id}|短い表示名]] [表示](https://example.net/a) **強調**");
    let label_less_body = format!("[[id:{target_id}]] の抜粋");
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", candidate_body.as_str()),
        ("b", "Dup", label_less_body.as_str()),
        (target_id.as_str(), "解決先", "target body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    assert!(state.chooser.get_untracked().is_some());
    let text = visible_text();
    assert!(
        text.contains("短い表示名 表示 強調"),
        "the chooser renders the alias label and strips Markdown: {text}"
    );
    assert!(
        text.contains("解決先 の抜粋"),
        "the chooser resolves a label-less id to the current title: {text}"
    );
    assert!(!text.contains("id:"), "the raw id must not leak: {text}");
    assert!(
        !text.contains("]("),
        "raw Markdown links must not leak: {text}"
    );
    assert!(!text.contains("**"), "raw emphasis must not leak: {text}");
}

#[test]
fn editing_the_title_commits_through_the_source_and_updates_the_tab() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    submit_title(&mut ui, &state, "p1", "New Title");

    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 1, "New Title".to_owned())]
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "New Title");
    assert_eq!(buffer.rev.get(), 2, "update_meta bumps the revision");
    assert_eq!(buffer.title_error.get_untracked(), None);
    assert_eq!(buffer.title_draft.get_untracked(), "New Title");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.title == "New Title")
    );
    ui.update();
    assert!(visible_text().contains("New Title"), "{}", visible_text());
}

#[test]
fn a_failed_title_commit_keeps_the_previous_title_and_shows_an_error() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.fail_title.set(true);

    submit_title(&mut ui, &state, "p1", "Renamed");

    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(
        state.tabs.get_untracked()[0].title,
        "Old",
        "a failed commit keeps the previous title"
    );
    assert_eq!(
        buffer.title_error.get_untracked().as_deref(),
        Some("タイトルを変更できません")
    );
    assert_eq!(
        buffer.title_draft.get_untracked(),
        "Renamed",
        "the typed value is not lost"
    );
    let text = visible_text();
    assert!(text.contains("タイトルを変更できません"), "{text}");
    assert!(!text.contains("offline"), "{text}");
}

#[test]
fn an_empty_title_is_not_committed() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    submit_title(&mut ui, &state, "p1", "   ");

    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert_eq!(buffer.title_draft.get_untracked(), "Old");
}

#[test]
fn renaming_a_page_offers_and_updates_text_backlinks() {
    let source = FakeSource::new(&[
        ("p1", "Old", "body"),
        ("p2", "Other", "see [[Old]] and [[Old|alias]] and ![[Old]]"),
        ("p3", "Code", "```\n[[Old]]\n```\n`[[Old]]`"),
        ("p4", "Id", "[[id:p1]] and ![[id:p1]]"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("他 1 ページの参照も更新"),
        "one page references the old title: {text}"
    );
    assert!(text.contains("更新"), "{text}");
    assert!(
        source.saves.borrow().is_empty(),
        "the prompt waits for the update button"
    );

    click_text_with(&mut ui, "更新", Modifiers::default());
    ui.update();

    assert!(!visible_text().contains("他 1 ページの参照も更新"));
    let saves: Vec<(String, String)> = source
        .saves
        .borrow()
        .iter()
        .map(|(id, _, body)| (id.clone(), body.clone()))
        .collect();
    assert_eq!(
        saves,
        vec![(
            "p2".to_owned(),
            "see [[New]] and [[New|alias]] and ![[New]]".to_owned()
        )],
        "only the page with a text reference is rewritten and saved"
    );
    let p3 = source
        .workspaces
        .borrow()
        .get("p3")
        .unwrap()
        .page
        .body
        .clone();
    assert_eq!(p3, "```\n[[Old]]\n```\n`[[Old]]`");
    let p4 = source
        .workspaces
        .borrow()
        .get("p4")
        .unwrap()
        .page
        .body
        .clone();
    assert_eq!(p4, "[[id:p1]] and ![[id:p1]]");
}

#[test]
fn backlink_batch_refreshes_the_current_page_and_allows_the_next_rename() {
    let source = FakeSource::new(&[("p1", "Old", "body"), ("p2", "Other", "see [[Old]]")]);
    // Before the rename the server's link graph resolves `[[Old]]` to p1.
    let p2_summary = source.summary("p2");
    source.set_links(
        "p1",
        Links {
            backlinks: vec![p2_summary.clone()],
            ..Links::default()
        },
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let title_hook = source.clone();
    *source.during_title_update.borrow_mut() = Some(Box::new(move || {
        // The rename moved the title, so p2's still-old link no longer
        // resolves and p1's backlinks are temporarily empty.
        title_hook.set_links("p1", Links::default());
    }));

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    let p1 = buffer_of(&state, "p1");
    assert!(
        p1.links.get_untracked().backlinks.is_empty(),
        "the stale reference dropped out of the backlinks before the batch"
    );
    assert!(visible_text().contains("他 1 ページの参照も更新"));

    let save_hook = source.clone();
    *source.during_save.borrow_mut() = Some(Box::new(move || {
        // Saving p2 with `[[New]]` puts it back into p1's backlinks on
        // the server's link graph.
        let p2 = save_hook.summary("p2");
        save_hook.set_links(
            "p1",
            Links {
                backlinks: vec![p2.clone()],
                two_hop: vec![TwoHop {
                    via: p2,
                    target: save_hook.summary("p1"),
                    reason: String::new(),
                }],
                ..Links::default()
            },
        );
    }));
    click_text_with(&mut ui, "更新", Modifiers::default());
    ui.update();

    assert!(!state.rename_updating.get_untracked());
    let links = p1.links.get_untracked();
    assert!(
        links.backlinks.iter().any(|entry| entry.id == "p2"),
        "the current page's backlinks are re-read after the batch: {links:?}"
    );
    assert!(
        links.two_hop.iter().any(|row| row.via.id == "p2"),
        "the current page's 2-hop rows are re-read after the batch"
    );
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.backlinks_count == Some(1)),
        "the summary cache reflects the new backlink count"
    );
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p2" && summary.excerpt.contains("[[New]]")),
        "the rewritten page's summary excerpt follows the save"
    );
    assert!(
        visible_text().contains("Other"),
        "the link region redraws with the refreshed backlink card: {}",
        visible_text()
    );

    // The very next title change must not conflict with ourselves.
    *source.during_save.borrow_mut() = None;
    submit_title(&mut ui, &state, "p1", "Newer");
    ui.update();
    assert!(
        p1.conflict.get_untracked().is_none(),
        "the next rename has no self-conflict"
    );
    assert_eq!(p1.saved_title.borrow().as_str(), "Newer");
    assert!(
        !visible_text().contains("別の端末で更新されました"),
        "{}",
        visible_text()
    );
}

#[test]
fn stale_subscription_content_after_a_rename_does_not_move_the_basis_back() {
    let source = FakeSource::new(&[("p1", "Old", "body"), ("p2", "Other", "see [[Old]]")]);
    let subscription = ManualSubscriptionRunner::new();
    let state =
        FolioState::new_with_subscription_runner(source.clone(), true, subscription.clone());
    let mut ui = mount(state.clone());
    let old_p1 = fake_content(&source, "p1");
    let old_summary = Summary::from(&old_p1);

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    click_text_with(&mut ui, "更新", Modifiers::default());
    ui.update();
    let buffer = buffer_of(&state, "p1");
    assert_eq!(buffer.rev.get(), 2);
    assert_eq!(buffer.saved_title.borrow().as_str(), "New");

    // A late changes batch from before the rename must not roll the title,
    // body, revision or basis back.
    push_changes(
        &subscription,
        10,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: false,
            content: Some(old_p1.clone()),
            summary: Some(old_summary.clone()),
            kinds: Vec::new(),
        }],
        vec![old_summary.clone()],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.rev.get(), 2, "stale content does not move rev back");
    assert_eq!(buffer.saved_title.borrow().as_str(), "New");
    assert_eq!(buffer.basis.borrow().edit_token.as_str(), "p1:t2");

    // The same holds for a stale snapshot delivered after the writes.
    subscription.push(SubscriptionEvent::SnapshotBegin {
        subscription: "sub".to_owned(),
        cursor: "c11".to_owned(),
        sequence: 11,
    });
    subscription.push(SubscriptionEvent::SnapshotChunk {
        subscription: "sub".to_owned(),
        cursor: "c11".to_owned(),
        items: vec![old_p1.clone()],
        summaries: vec![old_summary],
    });
    subscription.push(SubscriptionEvent::SnapshotEnd {
        subscription: "sub".to_owned(),
        cursor: "c11".to_owned(),
        sequence: 11,
    });
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.rev.get(), 2);
    assert_eq!(buffer.saved_title.borrow().as_str(), "New");
    assert_eq!(buffer.basis.borrow().edit_token.as_str(), "p1:t2");
    let title = state
        .summaries
        .get_untracked()
        .iter()
        .find(|summary| summary.id == "p1")
        .map(|summary| summary.title.clone());
    assert_eq!(title.as_deref(), Some("New"));

    submit_title(&mut ui, &state, "p1", "Newer");
    ui.update();
    assert!(
        buffer.conflict.get_untracked().is_none(),
        "a stale echo/snapshot never causes a self-conflict on the next rename"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Newer");
}

#[test]
fn the_backlink_update_button_shows_progress_then_a_toast() {
    let source = FakeSource::new(&[("p1", "Old", "body"), ("p2", "Other", "see [[Old]]")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    assert!(visible_text().contains("他 1 ページの参照も更新"));
    click_text_with(&mut ui, "更新", Modifiers::default());
    ui.update();
    assert!(
        state.rename_updating.get_untracked(),
        "the update is running until its save settles"
    );
    assert!(
        visible_text().contains("更新中…"),
        "the button shows its busy label: {}",
        visible_text()
    );
    assert!(
        state.rename_prompt.get_untracked().is_some(),
        "the prompt stays open while the update runs"
    );
    let plan = runner
        .plans
        .borrow()
        .iter()
        .find(|plan| plan.operations[0].id == "p2")
        .cloned()
        .expect("the backlink save is planned");
    let receipt = source.save_plan(&plan).expect("backlink save accepted");
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    ui.update();

    assert!(!state.rename_updating.get_untracked());
    assert!(state.rename_prompt.get_untracked().is_none());
    assert_eq!(
        state.rename_toast.get_untracked().as_deref(),
        Some("他 1 ページの参照を更新しました")
    );
    assert!(visible_text().contains("他 1 ページの参照を更新しました"));
}

#[test]
fn a_failed_backlink_update_reports_the_failed_count_and_closes_the_prompt() {
    let source = FakeSource::new(&[
        ("p1", "Old", "body"),
        ("p2", "Two", "[[Old]]"),
        ("p3", "Three", "[[Old|alias]]"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    assert!(visible_text().contains("他 2 ページの参照も更新"));
    source.fail_save.set(true);
    click_text_with(&mut ui, "更新", Modifiers::default());
    ui.update();

    let text = visible_text();
    assert!(
        text.contains("2 ページを更新できませんでした"),
        "partial failures report the count: {text}"
    );
    assert!(!text.contains("他 2 ページの参照も更新"));
    let source = source.clone();
    assert_eq!(
        source.workspaces.borrow().get("p2").unwrap().page.body,
        "[[Old]]",
        "failed saves leave the stored body untouched"
    );
}

#[test]
fn the_rename_prompt_closes_on_escape_title_edit_and_tab_switch() {
    let source = FakeSource::new(&[("p1", "Old", "body"), ("p2", "Other", "[[Old]]")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "New");
    ui.update();
    assert!(visible_text().contains("他 1 ページの参照も更新"));
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(state.rename_prompt.get_untracked().is_none());

    // A click outside the prompt must not dismiss it: the update button
    // would otherwise become unreachable after any stray click.
    state.rename_prompt.set(Some(RenamePrompt {
        source_id: "p1".to_owned(),
        old_title: "Old".to_owned(),
        new_title: "New".to_owned(),
        pages: vec!["p2".to_owned()],
    }));
    ui.update();
    click_point(&mut ui, PointF::new(4.0, 4.0));
    ui.update();
    assert!(
        state.rename_prompt.get_untracked().is_some(),
        "an outside click keeps the rename prompt"
    );

    // Editing the title again closes a newly offered prompt.
    state
        .buffer("p1")
        .unwrap()
        .title_draft
        .set("Newer".to_owned());
    state.rename_prompt.set(Some(RenamePrompt {
        source_id: "p1".to_owned(),
        old_title: "Old".to_owned(),
        new_title: "New".to_owned(),
        pages: vec!["p2".to_owned()],
    }));
    ui.update();
    let input = find_edit_node("Newer").expect("title input");
    with_doc(|document| document.pending_focus = Some(Some(input)));
    ui.update();
    type_text(&mut ui, "!");
    assert!(
        state.rename_prompt.get_untracked().is_none(),
        "typing in the title closes the stale prompt"
    );

    // Switching tabs also closes it.
    state.rename_prompt.set(Some(RenamePrompt {
        source_id: "p1".to_owned(),
        old_title: "Old".to_owned(),
        new_title: "New".to_owned(),
        pages: vec!["p2".to_owned()],
    }));
    ui.update();
    state.open("p2", "Other", "page", true);
    state.switch_tab(1);
    ui.update();
    assert!(
        state.rename_prompt.get_untracked().is_none(),
        "leaving the renamed tab closes the prompt"
    );
}

#[test]
fn renaming_a_page_keeps_the_body_heading_in_sync() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    submit_title(&mut ui, &state, "p1", "New");

    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "# New\n\nbody".to_owned())],
        "the body heading is renamed through the normal save"
    );
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "New".to_owned())],
        "update_meta uses the revision the body save returned"
    );
    assert_eq!(buffer.text.get_untracked(), "# New\n\nbody");
    assert_eq!(buffer.rev.get(), 3);
    assert_eq!(state.tabs.get_untracked()[0].title, "New");
    assert_eq!(buffer.title_draft.get_untracked(), "New");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.title == "New")
    );
    ui.update();
    assert!(visible_text().contains("New"), "{}", visible_text());
}

#[test]
fn a_title_commit_waits_for_an_in_flight_body_save_and_uses_its_revision() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("draft".to_owned());
    state.on_buffer_change("p1", "draft");
    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 1);
    let plan = runner.plans.borrow()[0].clone();
    // The server commits the body write before its receipt reaches the UI.
    let receipt = source.save_plan(&plan).expect("body save accepted");

    submit_title(&mut ui, &state, "p1", "New");

    assert!(
        source.title_updates.borrow().is_empty(),
        "the title update waits instead of using the pre-save revision"
    );
    assert!(buffer.conflict.get_untracked().is_none());
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();

    assert!(buffer.conflict.get_untracked().is_none());
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "New".to_owned())]
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "New");
    let identity = source.identity();
    let title_update_id = source.workspace("p1").expect("workspace").page.update_id;
    assert!(
        state
            .write_log
            .borrow()
            .is_own_version(&identity, "p1", &title_update_id, None,),
        "the title update's own subscription echo is recognized"
    );

    // The body plan after the rename uses the edit token the title update
    // returned, not the one from before the metadata bump.
    buffer.text.set("after rename".to_owned());
    state.on_buffer_change("p1", "after rename");
    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 2);
    let second = runner.plans.borrow()[1].clone();
    let receipt = source
        .save_plan(&second)
        .expect("the post-rename body save uses the new basis");
    runner.push(SaveEvent::Plan {
        request_id: second.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    assert!(buffer.conflict.get_untracked().is_none());
    assert_eq!(buffer.saved_body.borrow().as_str(), "after rename");
}

#[test]
fn a_deferred_title_update_after_a_heading_save_offers_and_updates_backlinks() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody"), ("p2", "Two", "[[Old]]")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "New");
    assert_eq!(runner.plans.borrow().len(), 1);
    assert!(
        source.title_updates.borrow().is_empty(),
        "the metadata rename waits for the heading save receipt"
    );
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "# New\n\nbody"
    );
    let plan = runner.plans.borrow()[0].clone();
    let receipt = source.save_plan(&plan).expect("heading save accepted");
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();

    let prompt = state.rename_prompt.get_untracked().expect("rename prompt");
    assert_eq!(prompt.old_title, "Old");
    assert_eq!(prompt.new_title, "New");
    assert_eq!(prompt.pages, vec!["p2".to_owned()]);
    state.update_rename_backlinks();
    let backlink = runner
        .plans
        .borrow()
        .iter()
        .find(|plan| plan.operations[0].id == "p2")
        .cloned()
        .expect("the backlink save is planned");
    let receipt = source.save_plan(&backlink).expect("backlink save accepted");
    runner.push(SaveEvent::Plan {
        request_id: backlink.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();

    assert!(state.rename_prompt.get_untracked().is_none());
    assert_eq!(
        source.workspaces.borrow().get("p2").unwrap().page.body,
        "[[New]]"
    );
    assert!(state.rename_notice.get_untracked().is_none());
}

#[test]
fn a_title_update_echo_is_not_treated_as_an_external_conflict() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("draft".to_owned());
    state.on_buffer_change("p1", "draft");

    submit_title(&mut ui, &state, "p1", "New");
    assert!(buffer.conflict.get_untracked().is_none());
    assert!(buffer.dirty.get(), "the body draft is still pending");
    let content = source.workspace("p1").expect("workspace").page;
    let summary = Summary::from(&content);
    push_changes(
        &sub_runner,
        1,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: false,
            content: Some(content),
            summary: None,
            kinds: Vec::new(),
        }],
        vec![summary],
    );
    state.pump_subscription_events();
    ui.update();

    assert!(
        buffer.conflict.get_untracked().is_none(),
        "the title update's own echo must not conflict with the body draft"
    );
    assert!(buffer.dirty.get());
    assert_eq!(*buffer.saved_title.borrow(), "New");
}

#[test]
fn a_foreign_title_only_change_is_not_an_own_echo_and_the_next_title_update_succeeds() {
    let source = FakeSource::new(&[("p1", "Old", "old body")]);
    let subscription = ManualSubscriptionRunner::new();
    let state =
        FolioState::new_with_subscription_runner(source.clone(), true, subscription.clone());
    let mut ui = mount(state.clone());
    push_started(&subscription, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");

    edit_buffer(&state, "p1", "saved body");
    state.save_document("p1");
    assert_eq!(buffer.saved_body.borrow().as_str(), "saved body");
    let saved = fake_content(&source, "p1");
    let own_body_update_id = saved.body_update_id.clone().expect("own body version");

    // Another writer changes only the title. The server rotates update_id
    // but keeps the body version this client wrote.
    let mut foreign = saved;
    foreign.title = "Remote".to_owned();
    foreign.rev += 1;
    foreign.update_id = "foreign-title:u".to_owned();
    foreign.edit_token = "foreign-title:t".to_owned();
    foreign.body_update_id = Some(own_body_update_id);
    {
        let mut workspaces = source.workspaces.borrow_mut();
        workspaces.get_mut("p1").expect("p1 workspace").page = foreign.clone();
    }
    let foreign_summary = Summary::from(&foreign);
    push_changes(
        &subscription,
        2,
        vec![sub_change(&foreign)],
        vec![foreign_summary],
    );
    state.pump_subscription_events();
    ui.update();

    assert_eq!(
        buffer.saved_title.borrow().as_str(),
        "Remote",
        "the foreign title change is applied instead of being mistaken for an own echo"
    );
    assert_eq!(buffer.rev.get(), foreign.rev);
    assert_eq!(buffer.title_draft.get_untracked(), "Remote");
    assert_eq!(state.tabs.get_untracked()[0].title, "Remote");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.title == "Remote"),
        "the summary reflects the foreign title"
    );

    submit_title(&mut ui, &state, "p1", "Mine");
    ui.update();
    assert!(
        buffer.conflict.get_untracked().is_none(),
        "the next title update uses the reflected revision and does not self-conflict"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Mine");
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), foreign.rev, "Mine".to_owned())],
        "the title update is sent at the foreign revision"
    );

    // Our own title echo still matches by update_id and is skipped even
    // while a body draft is dirty.
    let own_title = fake_content(&source, "p1");
    let title_rev = buffer.rev.get();
    buffer.text.set("draft after title".to_owned());
    state.on_buffer_change("p1", "draft after title");
    let own_summary = Summary::from(&own_title);
    push_changes(
        &subscription,
        3,
        vec![sub_change(&own_title)],
        vec![own_summary],
    );
    state.pump_subscription_events();
    ui.update();
    assert!(
        buffer.conflict.get_untracked().is_none(),
        "the own title echo is recognized and skipped"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Mine");
    assert_eq!(buffer.rev.get(), title_rev);
    assert_eq!(buffer.saved_body.borrow().as_str(), "saved body");
    assert!(buffer.dirty.get(), "the local body draft stays dirty");
}

#[test]
fn a_node_title_change_with_empty_update_id_is_not_an_own_echo() {
    let source = FakeSource::new(&[("p1", "Old", "old body")]);
    let subscription = ManualSubscriptionRunner::new();
    let state =
        FolioState::new_with_subscription_runner(source.clone(), true, subscription.clone());
    let mut ui = mount(state.clone());
    push_started(&subscription, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");

    edit_buffer(&state, "p1", "saved body");
    state.save_document("p1");
    let saved = fake_content(&source, "p1");
    let own_body_update_id = saved.body_update_id.clone().expect("own body version");

    // The node subscription view carries no whole-change update_id. Its
    // body version is still ours, but the title changed on another
    // writer, so this must not be treated as an own echo.
    let mut foreign = saved;
    foreign.title = "Remote".to_owned();
    foreign.rev += 1;
    foreign.update_id.clear();
    foreign.edit_token = "foreign-title:empty-update-id".to_owned();
    foreign.body_update_id = Some(own_body_update_id.clone());
    {
        let mut workspaces = source.workspaces.borrow_mut();
        workspaces.get_mut("p1").expect("p1 workspace").page = foreign.clone();
    }
    let foreign_summary = Summary::from(&foreign);
    push_changes(
        &subscription,
        2,
        vec![sub_change(&foreign)],
        vec![foreign_summary],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.saved_title.borrow().as_str(), "Remote");
    assert_eq!(buffer.rev.get(), foreign.rev);
    assert_eq!(buffer.title_draft.get_untracked(), "Remote");
    assert_eq!(state.tabs.get_untracked()[0].title, "Remote");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.title == "Remote")
    );

    submit_title(&mut ui, &state, "p1", "Mine");
    ui.update();
    assert!(
        buffer.conflict.get_untracked().is_none(),
        "the next title update uses the revision adopted from the node echo"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Mine");
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), foreign.rev, "Mine".to_owned())]
    );

    // The same empty-update_id shape is still recognised as our own echo
    // when the local title and attributes match and the body version is
    // the one this GUI saved.
    let mut own_echo = fake_content(&source, "p1");
    own_echo.update_id.clear();
    own_echo.body_update_id = Some(own_body_update_id);
    let title_rev = buffer.rev.get();
    buffer.text.set("draft after title".to_owned());
    state.on_buffer_change("p1", "draft after title");
    push_changes(
        &subscription,
        3,
        vec![sub_change(&own_echo)],
        vec![Summary::from(&own_echo)],
    );
    state.pump_subscription_events();
    ui.update();
    assert!(buffer.conflict.get_untracked().is_none());
    assert_eq!(buffer.saved_title.borrow().as_str(), "Mine");
    assert_eq!(buffer.rev.get(), title_rev);
    assert!(buffer.dirty.get());
}

#[test]
fn rapid_consecutive_title_renames_do_not_self_conflict() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "Two");
    ui.update();
    submit_title(&mut ui, &state, "p1", "Three");
    ui.update();
    submit_title(&mut ui, &state, "p1", "Four");
    ui.update();

    let buffer = buffer_of(&state, "p1");
    assert!(
        buffer.conflict.get_untracked().is_none(),
        "rapid renames are serialized instead of self-conflicting"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Four");
    assert_eq!(buffer.text.get_untracked(), "# Four\n\nbody");
    assert_eq!(state.tabs.get_untracked()[0].title, "Four");
    let updates = source.title_updates.borrow();
    assert_eq!(
        updates
            .iter()
            .map(|(_, _, title)| title.as_str())
            .collect::<Vec<_>>(),
        vec!["Two", "Three", "Four"]
    );
    assert!(
        updates.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "each rename uses the revision returned by the previous write: {updates:?}"
    );
    assert!(
        !visible_text().contains("別の端末で更新されました"),
        "{}",
        visible_text()
    );
}

#[test]
fn queued_title_renames_keep_the_latest_heading_before_update_meta() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    submit_title(&mut ui, &state, "p1", "Two");
    ui.update();
    assert_eq!(runner.plans.borrow().len(), 1);
    assert!(
        source.title_updates.borrow().is_empty(),
        "the title waits for the heading save receipt"
    );
    submit_title(&mut ui, &state, "p1", "Three");
    ui.update();
    submit_title(&mut ui, &state, "p1", "Four");
    ui.update();
    assert_eq!(
        buffer
            .pending_title
            .borrow()
            .as_ref()
            .map(|pending| pending.title.as_str()),
        Some("Four"),
        "the queue keeps the newest title"
    );

    let first = runner.plans.borrow()[0].clone();
    let receipt = source
        .save_plan(&first)
        .expect("first heading save accepted");
    runner.push(SaveEvent::Plan {
        request_id: first.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "# Four\n\nbody");
    assert_eq!(
        runner.plans.borrow().len(),
        2,
        "the newest heading is saved before the metadata rename"
    );
    assert!(source.title_updates.borrow().is_empty());

    let second = runner.plans.borrow()[1].clone();
    let receipt = source
        .save_plan(&second)
        .expect("second heading save accepted");
    runner.push(SaveEvent::Plan {
        request_id: second.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    ui.update();
    assert!(buffer.conflict.get_untracked().is_none());
    assert_eq!(buffer.saved_title.borrow().as_str(), "Four");
    assert_eq!(buffer.text.get_untracked(), "# Four\n\nbody");
    assert_eq!(state.tabs.get_untracked()[0].title, "Four");
    assert_eq!(source.title_updates.borrow().len(), 1);
    assert_eq!(source.title_updates.borrow()[0].2, "Four");
}

#[test]
fn a_title_change_during_update_meta_uses_the_response_basis() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let hook_state = state.clone();
    *source.during_title_update.borrow_mut() = Some(Box::new(move || {
        hook_state.commit_title("p1", "Third");
    }));

    submit_title(&mut ui, &state, "p1", "Second");
    ui.update();

    let buffer = buffer_of(&state, "p1");
    assert!(buffer.conflict.get_untracked().is_none());
    assert_eq!(state.tabs.get_untracked()[0].title, "Third");
    assert_eq!(buffer.saved_title.borrow().as_str(), "Third");
    assert_eq!(buffer.text.get_untracked(), "# Third\n\nbody");
    let updates = source.title_updates.borrow();
    assert_eq!(
        updates
            .iter()
            .map(|(_, _, title)| title.as_str())
            .collect::<Vec<_>>(),
        vec!["Second", "Third"],
        "the queued title is sent after the in-flight response"
    );
    assert!(
        updates.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "the queued title inherits the newer revision: {updates:?}"
    );
    assert!(
        buffer.pending_title.borrow().as_ref().is_none(),
        "the queue is drained"
    );
}

#[test]
fn rapid_title_update_echoes_do_not_revert_or_conflict() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let subscription = ManualSubscriptionRunner::new();
    let state =
        FolioState::new_with_subscription_runner(source.clone(), true, subscription.clone());
    let mut ui = mount(state.clone());

    submit_title(&mut ui, &state, "p1", "Second");
    ui.update();
    let second = fake_content(&source, "p1");
    submit_title(&mut ui, &state, "p1", "Third");
    ui.update();
    let third = fake_content(&source, "p1");
    submit_title(&mut ui, &state, "p1", "Fourth");
    ui.update();
    let buffer = buffer_of(&state, "p1");
    assert!(buffer.conflict.get_untracked().is_none());

    for (sequence, content) in [(1, second), (2, third)] {
        let summary = Summary::from(&content);
        push_changes(
            &subscription,
            sequence,
            vec![SubscriptionChange {
                id: "p1".to_owned(),
                deleted: false,
                content: Some(content),
                summary: None,
                kinds: Vec::new(),
            }],
            vec![summary],
        );
    }
    state.pump_subscription_events();
    ui.update();

    assert!(
        buffer.conflict.get_untracked().is_none(),
        "own title echoes arriving late are recognized by the write log"
    );
    assert_eq!(buffer.saved_title.borrow().as_str(), "Fourth");
    assert_eq!(state.tabs.get_untracked()[0].title, "Fourth");
}

#[test]
fn a_page_created_by_new_page_can_be_renamed() {
    let source = FakeSource::new(&[]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.new_page();
    ui.update();
    let id = state.active_id().expect("the new page is active");
    let buffer = buffer_of(&state, &id);
    assert_eq!(
        buffer.text.get_untracked(),
        "",
        "a new page starts with an empty body, not an auto heading"
    );

    submit_title(&mut ui, &state, &id, "Renamed");

    assert_eq!(state.tabs.get_untracked()[0].title, "Renamed");
    assert_eq!(buffer.text.get_untracked(), "");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == id && summary.title == "Renamed")
    );
}

#[test]
fn a_page_created_by_a_link_can_be_renamed() {
    let source = FakeSource::new(&[("p1", "One", "[[Fresh Page]]")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Fresh Page", Modifiers::default());
    ui.update();
    let id = state.active_id().expect("the created page is active");
    assert_ne!(id, "p1");

    submit_title(&mut ui, &state, &id, "Renamed");

    assert_eq!(state.tabs.get_untracked()[0].title, "Renamed");
    assert_eq!(
        buffer_of(&state, &id).text.get_untracked(),
        "",
        "renaming an empty-body page stays metadata-only"
    );
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == id && summary.title == "Renamed")
    );
}

#[test]
fn a_title_revision_conflict_uses_the_shared_conflict_path() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    // Another client moved the page on to revision 2.
    source.external_save("p1", "external");
    source.conflict_title.set(true);

    submit_title(&mut ui, &state, "p1", "New");

    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert_eq!(
        buffer.rev.get(),
        1,
        "the base revision is kept until the explicit overwrite"
    );
    assert_eq!(buffer.title_draft.get_untracked(), "New");
    let conflict = buffer
        .conflict
        .get_untracked()
        .expect("a conflict is recorded");
    assert_eq!(conflict.fields, vec![ConflictField::Title]);
    assert_eq!(buffer.title_error.get_untracked(), None);
    let text = visible_text();
    assert!(text.contains("別の端末で更新されました"), "{text}");
    assert!(text.contains("タイトル"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");

    // The explicit overwrite retries the draft against the refreshed
    // revision.
    source.conflict_title.set(false);
    state.resume_save("p1");

    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "New".to_owned())]
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "New");
    assert_eq!(buffer.conflict.get_untracked(), None);
}

#[test]
fn a_conflicting_save_stops_retries_and_shows_the_field_list() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    // Another device moved the page to revision 2.
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");

    source.conflict_save.set(true);
    state.save_active();
    ui.update();

    assert!(p1.dirty.get(), "the edited body stays dirty");
    assert_eq!(p1.text.get_untracked(), "local draft");
    assert_eq!(
        p1.save_error.get_untracked(),
        None,
        "a conflict is not a generic save failure"
    );
    let conflict = p1.conflict.get_untracked().expect("a conflict is recorded");
    assert_eq!(conflict.fields, vec![ConflictField::Body]);
    assert_eq!(conflict.current_rev, 2);
    assert_eq!(
        p1.rev.get(),
        1,
        "the draft's base revision is kept until the explicit overwrite"
    );
    assert_eq!(source.save_attempts.get(), 1, "the conflict stops retries");

    let text = visible_text();
    assert!(text.contains("別の端末で更新されました"), "{text}");
    assert!(text.contains("本文"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");

    // Autosave stays stopped; only the explicit action retries.
    state.save_document("p1");
    assert_eq!(source.save_attempts.get(), 1, "no retry loop");
}

#[test]
fn a_conflict_does_not_flip_the_connection_status() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("draft".to_owned());
    state.on_buffer_change("p1", "draft");

    source.conflict_save.set(true);
    state.save_active();
    ui.update();

    assert_eq!(
        state.status.get_untracked(),
        Source::Server,
        "the server answered, so the connection is healthy"
    );
    assert_eq!(dot_color(&state), HAIRLINE_STRONG);
}

#[test]
fn reloading_after_a_conflict_drops_the_draft_and_clears_it() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // An explicit click replaces the local draft with the server copy.
    click_text_action(&mut ui, "読み直す");

    assert_eq!(p1.conflict.get_untracked(), None);
    assert!(!p1.dirty.get());
    assert_eq!(p1.text.get_untracked(), "server body");
    assert_eq!(p1.saved_body.borrow().as_str(), "server body");
    assert_eq!(p1.rev.get(), 2);
    ui.update();
    assert!(
        !visible_text().contains("別の端末で更新されました"),
        "{}",
        visible_text()
    );

    // Autosave resumes against the refreshed revision.
    source.conflict_save.set(false);
    p1.text.set("after reload".to_owned());
    state.on_buffer_change("p1", "after reload");
    state.save_active();
    assert!(!p1.dirty.get());
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 2, "after reload".to_owned())]
    );
}

#[test]
fn the_explicit_resume_saves_the_draft_and_clears_the_conflict() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // The user resolves elsewhere, then explicitly resumes here.
    source.conflict_save.set(false);
    click_text_action(&mut ui, "この端末の下書きで上書き");

    assert_eq!(p1.conflict.get_untracked(), None);
    assert!(!p1.dirty.get());
    assert_eq!(p1.save_error.get_untracked(), None);
    assert_eq!(p1.text.get_untracked(), "local draft");
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 2, "local draft".to_owned())],
        "the draft is saved against the server's current revision"
    );
    ui.update();
    assert!(!visible_text().contains("別の端末で更新されました"));
}

#[test]
fn a_node_backend_singular_field_409_stops_autosave_and_names_the_field() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.conflict_shape.set(ConflictShape::NodeField);
    source.conflict_save.set(true);
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    state.save_active();
    ui.update();

    let conflict = p1
        .conflict
        .get_untracked()
        .expect("the singular field is a conflict");
    assert_eq!(conflict.fields, vec![ConflictField::Body]);
    assert_eq!(
        conflict.current_rev, 0,
        "the node payload carries no revision"
    );
    assert!(p1.dirty.get(), "the draft stays");
    assert_eq!(source.save_attempts.get(), 1, "the conflict stops retries");
    let text = visible_text();
    assert!(text.contains("別の端末で更新されました"), "{text}");
    assert!(text.contains("本文"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");
}

#[test]
fn a_data_less_409_from_the_node_backend_stops_autosave() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.conflict_shape.set(ConflictShape::NodeBare);
    source.conflict_save.set(true);
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    state.save_active();
    ui.update();

    let conflict = p1
        .conflict
        .get_untracked()
        .expect("a data-less 409 is a conflict, not a generic error");
    assert!(conflict.fields.is_empty());
    assert!(p1.dirty.get(), "the draft stays");
    assert_eq!(source.save_attempts.get(), 1);
    // Autosave is stopped: a plain save attempt does nothing.
    state.save_document("p1");
    assert_eq!(source.save_attempts.get(), 1, "no retry loop");
    let text = visible_text();
    assert!(text.contains("別の端末で更新されました"), "{text}");
    assert!(!text.contains("保存できません"), "{text}");
}

#[test]
fn reloading_without_a_newer_revision_keeps_the_draft_and_the_conflict() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    // No external save: the conflict's current revision is the one the draft
    // was based on, so the reload (the offline cache or the node startup
    // snapshot) hands back the same revision.
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    click_text_action(&mut ui, "読み直す");

    assert!(
        p1.conflict.get_untracked().is_some(),
        "the conflict stays without a newer revision"
    );
    assert!(p1.dirty.get(), "the draft is not discarded");
    assert_eq!(p1.text.get_untracked(), "local draft");
    ui.update();
    let text = visible_text();
    assert!(text.contains("新しい版が見つかりません"), "{text}");
    assert!(text.contains("別の端末で更新されました"), "{text}");
}

#[test]
fn resuming_with_a_transport_failure_keeps_the_conflict_and_the_draft() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // The explicit overwrite now fails at the transport, not with a 409.
    source.conflict_save.set(false);
    source.fail_save.set(true);
    let token = p1.schedule_token.get();
    state.resume_save("p1");

    assert!(
        p1.conflict.get_untracked().is_some(),
        "a transport failure must not hide the conflict"
    );
    assert!(p1.dirty.get(), "the draft stays");
    assert_eq!(p1.text.get_untracked(), "local draft");
    assert_eq!(
        p1.schedule_token.get(),
        token,
        "the autosave retry timer is not re-armed while conflicted"
    );
    assert_eq!(
        p1.retry_delay_ms.get(),
        AUTOSAVE_DELAY_MS,
        "no backoff while the conflict is unresolved"
    );
}

#[test]
fn ctrl_s_on_a_conflicted_buffer_retries_through_the_overwrite_path() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    let attempts = source.save_attempts.get();

    // The other side resolved; Ctrl+S now explicitly overwrites instead of
    // silently doing nothing.
    source.conflict_save.set(false);
    shortcut(&mut ui, "s");

    assert_eq!(source.save_attempts.get(), attempts + 1, "Ctrl+S retries");
    assert_eq!(p1.conflict.get_untracked(), None);
    assert_eq!(
        source.saves.borrow().last().map(|save| save.2.as_str()),
        Some("local draft")
    );
}

#[test]
fn reverting_the_draft_to_the_saved_body_keeps_the_conflict_and_blocks_autosave() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // The user undoes back to the saved text. The server still holds a
    // newer revision, so the conflict must stay: clearing it here would let
    // the next autosave write with the conflict's revision and silently
    // overwrite the other device.
    p1.text.set("first".to_owned());
    state.on_buffer_change("p1", "first");

    assert!(!p1.dirty.get());
    assert!(
        p1.conflict.get_untracked().is_some(),
        "the conflict stays until an explicit action"
    );
    assert_eq!(
        p1.rev.get(),
        1,
        "the base revision is not advanced while conflicted"
    );

    // Typing again must not autosave against the conflict's revision.
    p1.text.set("first again".to_owned());
    state.on_buffer_change("p1", "first again");
    let attempts = source.save_attempts.get();
    state.save_document("p1");
    assert_eq!(
        source.save_attempts.get(),
        attempts,
        "autosave stays blocked while conflicted"
    );
    assert!(p1.dirty.get());
    assert!(source.saves.borrow().is_empty(), "nothing was written");
    ui.update();
    assert!(visible_text().contains("別の端末で更新されました"));
}

#[test]
fn a_clean_conflicted_buffer_can_still_be_closed_and_switched() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // Reverting leaves the buffer clean but conflicted: that must not block
    // closing or switching (flush_buffer returns true for a clean buffer).
    p1.text.set("first".to_owned());
    state.on_buffer_change("p1", "first");
    assert!(!p1.dirty.get());
    assert!(p1.conflict.get_untracked().is_some());
    assert!(
        state.flush_all(),
        "a clean conflicted buffer does not hang close"
    );

    // Switching away and back works. Open p2 in the background so p1 keeps
    // its tab (a plain open navigates the current tab's history).
    state.open("p2", "Beta", "page", true);
    ui.update();
    assert!(state.find_tab("p2").is_some());
    state.switch_to_id("p2");
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
    state.switch_to_id("p1");
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    assert!(
        p1.conflict.get_untracked().is_some(),
        "the conflict survives"
    );

    // Closing p1 keeps its buffer but drops the tab, since it is clean.
    let index = state.find_tab("p1").expect("p1 has a tab");
    state.close_tab(index);
    assert!(state.find_tab("p1").is_none(), "the clean tab closes");
}

#[test]
fn the_explicit_overwrite_writes_the_reverted_body_at_the_current_revision() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());

    // The user reverted the body, then explicitly chooses to overwrite the
    // other device with what this device holds.
    p1.text.set("first".to_owned());
    state.on_buffer_change("p1", "first");
    assert!(p1.conflict.get_untracked().is_some());
    source.conflict_save.set(false);

    click_text_action(&mut ui, "この端末の下書きで上書き");

    assert_eq!(p1.conflict.get_untracked(), None);
    assert!(!p1.dirty.get());
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 2, "first".to_owned())],
        "the reverted body is written at the server's current revision"
    );
    assert_eq!(p1.rev.get(), 3);
}

#[test]
fn a_body_conflict_during_a_title_commit_keeps_the_conflict_notice() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    // Another device moved the page on, and the heading sync's body save
    // then hits a revision conflict.
    source.external_save("p1", "server body");
    source.conflict_save.set(true);
    let refreshes = source.workspace_calls.get();

    submit_title(&mut ui, &state, "p1", "New");

    let conflict = buffer
        .conflict
        .get_untracked()
        .expect("the body conflict is recorded");
    assert_eq!(conflict.fields, vec![ConflictField::Body]);
    assert_eq!(
        buffer.title_error.get_untracked(),
        None,
        "the conflict notice owns the state, not a generic title error"
    );
    assert_eq!(buffer.title_draft.get_untracked(), "New");
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(
        source.workspace_calls.get(),
        refreshes,
        "the revision is not refreshed a second time"
    );
}

#[test]
fn the_conflict_overwrite_action_names_its_consequence() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflict_save.set(true);
    state.save_active();
    ui.update();

    let text = visible_text();
    assert!(text.contains("この端末の下書きで上書き"), "{text}");
    assert!(
        !text.contains("保存を再開"),
        "the old retry-sounding label is gone: {text}"
    );
}

#[test]
fn a_body_save_failure_does_not_commit_the_title() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.fail_save.set(true);

    submit_title(&mut ui, &state, "p1", "New");

    assert!(source.saves.borrow().is_empty());
    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert_eq!(buffer.title_draft.get_untracked(), "New");
    assert_eq!(
        buffer.title_error.get_untracked().as_deref(),
        Some("本文を保存できないため変更できません")
    );
    assert_eq!(
        buffer.text.get_untracked(),
        "# Old\n\nbody",
        "the heading is restored instead of staying as an unsaved draft"
    );
    assert!(
        !buffer.dirty.get(),
        "the cancelled rewrite leaves no dirty body"
    );
    assert_eq!(
        buffer.rev.get(),
        1,
        "a transport failure keeps the revision"
    );
    // The autosave the rewrite scheduled was cancelled: advancing the timer
    // must not save the heading while the title stays old.
    let token = buffer.schedule_token.get();
    ui.tick(std::time::Instant::now() + std::time::Duration::from_secs(10));
    ui.update();
    assert_eq!(buffer.schedule_token.get(), token);
    assert!(source.saves.borrow().is_empty());
    assert!(source.title_updates.borrow().is_empty());
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert_eq!(buffer.text.get_untracked(), "# Old\n\nbody");
}

#[test]
fn a_non_conflict_body_save_failure_during_a_title_commit_keeps_the_revision() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    // Another device moved the page to revision 2.
    source.external_save("p1", "server body");
    source.fail_save.set(true);
    let refreshes = source.workspace_calls.get();

    submit_title(&mut ui, &state, "p1", "New");

    assert_eq!(
        buffer.rev.get(),
        1,
        "a non-conflict failure must not adopt the server's current revision"
    );
    assert_eq!(
        source.workspace_calls.get(),
        refreshes,
        "the revision is not refreshed after a non-conflict failure"
    );
    assert_eq!(buffer.text.get_untracked(), "# Old\n\nbody");
    assert!(!buffer.dirty.get());
    assert!(source.saves.borrow().is_empty());

    // Retrying with the kept revision must detect the concurrent update.
    source.fail_save.set(false);
    source.conflict_save.set(true);
    submit_title(&mut ui, &state, "p1", "New");

    let conflict = buffer
        .conflict
        .get_untracked()
        .expect("the retry reports the revision conflict");
    assert_eq!(conflict.fields, vec![ConflictField::Body]);
    assert_eq!(buffer.rev.get(), 1);
    assert!(source.saves.borrow().is_empty());
}

#[test]
fn explicit_overwrite_clears_a_title_only_conflict_after_the_draft_is_reverted() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.external_save("p1", "external");
    source.conflict_title.set(true);
    submit_title(&mut ui, &state, "p1", "New");
    assert_eq!(
        buffer
            .conflict
            .get_untracked()
            .expect("the title conflict is recorded")
            .fields,
        vec![ConflictField::Title]
    );

    // The user edits the title field back to the committed title.
    buffer.title_draft.set("Old".to_owned());
    ui.update();
    source.conflict_title.set(false);
    state.resume_save("p1");

    assert_eq!(buffer.conflict.get_untracked(), None);
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "Old".to_owned())],
        "the explicit overwrite writes the reverted title at the current revision"
    );
}

#[test]
fn same_title_candidates_are_ordered_by_creation_time_then_id() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
        ("c", "Dup", "gamma body"),
    ]);
    for summary in source.summaries.borrow_mut().iter_mut() {
        summary.created_at = match summary.id.as_str() {
            "b" => 1,
            "a" | "c" => 2,
            _ => 0,
        };
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());

    let chooser = state.chooser.get_untracked().expect("the chooser is shown");
    assert_eq!(
        chooser
            .candidates
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "a", "c"],
        "created-oldest first, ContentId ascending on a tie"
    );
}

#[test]
fn the_chooser_traps_the_keyboard_and_opens_the_highlighted_row() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    // The overlay is focused on the update after it is built.
    ui.update();
    assert!(state.chooser.get_untracked().is_some());

    type_text(&mut ui, "X");
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "[[Dup]]",
        "keys must not reach the editor behind the chooser"
    );

    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.chooser_selected.get_untracked(), 1);

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("b"));
    assert!(state.chooser.get_untracked().is_none());
}

#[test]
fn escape_dismisses_the_chooser_and_returns_focus_to_the_editor() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();

    assert!(state.chooser.get_untracked().is_none());
    assert_eq!(
        focused_node(),
        buffer_of(&state, "p1").host.get(),
        "focus returns to the body"
    );
    type_text(&mut ui, "X");
    assert!(
        buffer_of(&state, "p1").text.get_untracked().contains('X'),
        "typing goes to the body again: {}",
        buffer_of(&state, "p1").text.get_untracked()
    );
}

#[test]
fn chooser_checkbox_normalizes_the_clicked_link_and_saves_it() {
    let source = FakeSource::new(&[
        ("p1", "One", "see [[Dup|表示名]] here"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "表示名", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());
    click_text_with(&mut ui, "今後もこのページを開く", Modifiers::default());
    assert!(state.chooser_always.get_untracked());

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());

    assert_eq!(state.active_id().as_deref(), Some("a"));
    assert!(state.chooser.get_untracked().is_none());
    assert!(
        !state.chooser_always.get_untracked(),
        "the checkbox resets for the next chooser"
    );
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "see [[id:a|表示名]] here".to_owned())],
        "the normalized body is flushed before the tab moves on"
    );
}

#[test]
fn chooser_checkbox_preserves_the_heading_fragment_and_records_the_source_id() {
    let source = FakeSource::new(&[
        ("p1", "One", "see [[Dup#節]] here"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup#節", Modifiers::default());
    ui.update();
    let chooser = state.chooser.get_untracked().expect("the chooser is shown");
    assert_eq!(
        chooser.source_id, "p1",
        "the chooser edits the clicked buffer"
    );
    click_text_with(&mut ui, "今後もこのページを開く", Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());

    assert_eq!(state.active_id().as_deref(), Some("a"));
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "see [[id:a#節|Dup#節]] here".to_owned())],
        "the heading fragment moves into the id reference"
    );
}

#[test]
fn chooser_checkbox_normalizes_an_empty_label_link() {
    let source = FakeSource::new(&[
        ("p1", "One", "see [[Dup|]] here"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());
    click_text_with(&mut ui, "今後もこのページを開く", Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());

    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "see [[id:a|Dup]] here".to_owned())],
        "the empty-label pipe is replaced with the label"
    );
}

#[test]
fn links_inside_code_and_embed_blocks_do_not_open_or_show_the_chooser() {
    let source = FakeSource::new(&[
        ("p1", "One", "```\n[[Dup]]\n```\n\n![[Dup]]\n"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    // Reveal the code lines by putting the caret in the fence, then click
    // the link text inside it.
    let code_start = buffer_of(&state, "p1")
        .text
        .get_untracked()
        .find("```")
        .unwrap();
    buffer_of(&state, "p1")
        .editor
        .select(code_start, code_start);
    ui.update();
    click_editor_text(&mut ui, &state, "p1", 1, "[[Dup]]", Modifiers::default());
    assert!(
        state.chooser.get_untracked().is_none(),
        "a link in a code block is not a link"
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));

    // The embed line is rendered as a block; clicking the embed line's
    // link text must not activate it either.
    click_editor_text(&mut ui, &state, "p1", 4, "Dup", Modifiers::default());
    assert!(
        state.chooser.get_untracked().is_none(),
        "a link in an embed block is not a link"
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
}

#[test]
fn chooser_panel_padding_click_does_not_dismiss_the_chooser() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());

    let panel = {
        let label = find_text_node("今後もこのページを開く").expect("the checkbox label");
        with_doc(|document| {
            let mut id = label;
            loop {
                let node = &document.nodes[id];
                if node.listeners.click.is_some() && node.rect.width > 300 {
                    return id;
                }
                id = node.parent.expect("the panel ancestor");
            }
        })
    };
    let rect = with_doc(|document| document.window_rect(panel).expect("panel laid out"));
    click_point(
        &mut ui,
        PointF::new(rect.x as f32 + 2.0, rect.y as f32 + 2.0),
    );
    assert!(
        state.chooser.get_untracked().is_some(),
        "a click in the panel padding stays inside the chooser"
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
}

#[test]
fn chooser_shows_the_mockup_header_title_and_close_button() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();

    let text = visible_text();
    assert!(text.contains("同名のページがあります"), "{text}");
    assert!(text.contains("Dup"), "the linked page name is the title");
    assert!(
        find_text_node("alpha body").is_some(),
        "the excerpt preview is drawn"
    );

    let label = find_text_node("今後もこのページを開く").expect("the checkbox label");
    let panel = with_doc(|document| {
        let mut id = label;
        loop {
            let node = &document.nodes[id];
            if node.listeners.click.is_some() && node.rect.width > 300 {
                return document.window_rect(id).expect("panel laid out");
            }
            id = node.parent.expect("the panel ancestor");
        }
    });
    assert_eq!(panel.width, 560, "the chooser is 560px wide: {panel:?}");

    click_icon_button(&mut ui, &icons::CLOSE.ch.to_string());
    ui.update();
    assert!(state.chooser.get_untracked().is_none());
    assert_eq!(
        focused_node(),
        buffer_of(&state, "p1").host.get(),
        "closing returns focus to the body"
    );
}

#[test]
fn chooser_previews_use_the_body_face_for_prose_and_mono_for_code() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "2026-11-16 * 買い物"),
    ]);
    for summary in source.summaries.borrow_mut().iter_mut() {
        if summary.id == "b" {
            summary.kinds = vec!["wiki".to_owned(), "code".to_owned()];
        }
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();

    let (sans, mono) = crate::fonts();
    let prose = find_text_node("alpha body").expect("the prose preview is drawn");
    let code = find_text_node("2026-11-16 買い物").expect("the code preview is drawn");
    with_doc(|document| {
        assert_eq!(
            document.nodes[prose].computed.font_family.0.to_string(),
            sans.as_str(),
            "prose candidates use the body face"
        );
        assert_eq!(document.nodes[prose].computed.font_size, 12.0);
        assert_eq!(
            document.nodes[prose].computed.line_height,
            LineHeight::Px(24.0),
            "prose preview lines use the mockup's taller line box"
        );
        assert_eq!(
            document.nodes[code].computed.font_family.0.to_string(),
            mono.as_str(),
            "code candidates use the mono face"
        );
        assert_eq!(document.nodes[code].computed.font_size, 12.0);
        assert_eq!(
            document.nodes[code].computed.line_height,
            LineHeight::Px(17.0),
            "code preview lines use the mockup's tight line box"
        );
    });
}

#[test]
fn chooser_checkbox_normalization_is_one_undo_step_and_autosaves() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]] tail"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::PRIMARY);
    ui.update();
    press_named(&mut ui, NamedKey::Space, Modifiers::default());
    assert!(state.chooser_always.get_untracked());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());

    let p1 = buffer_of(&state, "p1");
    assert_eq!(
        state.active_id().as_deref(),
        Some("p1"),
        "a background open keeps the source page active"
    );
    assert_eq!(p1.text.get_untracked(), "[[id:a|Dup]] tail");
    assert!(p1.dirty.get());
    assert_eq!(focused_node(), p1.host.get());

    advance_ui(&mut ui, AUTOSAVE_DELAY_MS);
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "[[id:a|Dup]] tail".to_owned())]
    );
    assert!(!p1.dirty.get());

    shortcut(&mut ui, "z");
    assert_eq!(
        p1.text.get_untracked(),
        "[[Dup]] tail",
        "one undo restores the clicked link"
    );
}

#[test]
fn ctrl_i_shows_page_info_and_escape_returns_focus() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    {
        let mut summaries = source.summaries.borrow_mut();
        let summary = summaries
            .iter_mut()
            .find(|summary| summary.id == "p1")
            .expect("p1");
        summary.aliases = vec!["別名A".to_owned()];
        summary.tags = vec!["tag1".to_owned(), "tag2".to_owned()];
        summary.format = Some("note".to_owned());
    }
    {
        let mut workspaces = source.workspaces.borrow_mut();
        workspaces.get_mut("p1").expect("p1").info = PageInfo {
            created: "2026-10-02 09:00".to_owned(),
            updated: "2026-12-21 14:31".to_owned(),
            created_at: 0,
            updated_at: 0,
            word_count: 42,
            tags: "家計, ledger".to_owned(),
            attributes: vec![
                crate::source::Attribute {
                    namespace: "user".to_owned(),
                    key: "status".to_owned(),
                    value: json!("進行中"),
                    ..Default::default()
                },
                crate::source::Attribute {
                    namespace: "user".to_owned(),
                    key: "due".to_owned(),
                    value: json!("2026-12-27"),
                    ..Default::default()
                },
                crate::source::Attribute {
                    namespace: "attachment".to_owned(),
                    key: "hash".to_owned(),
                    value: json!("deadbeef"),
                    ..Default::default()
                },
            ],
        };
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());
    assert_eq!(focused_node(), state.info_overlay.get());
    let text = visible_text();
    for expected in [
        "Alpha",
        "プロパティ",
        "status",
        "進行中",
        "due",
        "2026-12-27",
        "作成",
        "2026-10-02 09:00",
        "更新",
        "2026-12-21 14:31",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in {text:?}");
    }
    assert!(
        !text.contains("attachment") && !text.contains("hash") && !text.contains("deadbeef"),
        "only user.* properties are listed: {text}"
    );

    type_text(&mut ui, "X");
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "body",
        "keys behind the popup do not edit the body"
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.info_open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());
    type_text(&mut ui, "X");
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "Xbody");
}

#[test]
fn ctrl_i_omits_the_properties_section_when_no_user_property_exists() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    {
        let mut workspaces = source.workspaces.borrow_mut();
        workspaces.get_mut("p1").expect("p1").info.attributes = vec![crate::source::Attribute {
            namespace: "attachment".to_owned(),
            key: "hash".to_owned(),
            value: json!("deadbeef"),
            ..Default::default()
        }];
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("プロパティ"),
        "the editable property section stays available with no user.* rows: {text}"
    );
    assert!(text.contains("追加"), "the add button is visible: {text}");
    let placeholders: Vec<String> = with_doc(|document| {
        let mut out = Vec::new();
        let mut stack = vec![document.root.expect("root")];
        while let Some(id) = stack.pop() {
            if let NodeKind::Edit(edit) = &document.nodes[id].kind
                && !edit.placeholder.is_empty()
            {
                out.push(edit.placeholder.clone());
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        out
    });
    assert!(
        placeholders.iter().any(|text| text == "名前"),
        "{placeholders:?}"
    );
    assert!(
        placeholders.iter().any(|text| text == "値"),
        "{placeholders:?}"
    );
    assert!(
        !text.contains("deadbeef"),
        "non-user attributes stay hidden: {text}"
    );
}

#[test]
fn ctrl_i_toggles_and_scrim_click_closes() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    {
        let mut summaries = source.summaries.borrow_mut();
        let summary = summaries
            .iter_mut()
            .find(|summary| summary.id == "p1")
            .expect("p1");
        summary.tags = vec!["fallback-tag".to_owned()];
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());
    assert!(
        !visible_text().contains("fallback-tag"),
        "tags are not part of the inspector"
    );
    shortcut(&mut ui, "i");
    ui.update();
    assert!(!state.info_open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());

    shortcut(&mut ui, "i");
    ui.update();
    click_point(&mut ui, PointF::new(4.0, 4.0));
    assert!(!state.info_open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "body");
}

#[test]
fn ctrl_i_modal_traps_shortcuts_and_ignores_the_home_and_empty_tabs() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());
    let tabs_before = state.tabs.get_untracked().len();

    // Unhandled keys inside the modal must not reach the shell or editor.
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    type_text(&mut ui, "X");
    assert_eq!(
        state.tabs.get_untracked().len(),
        tabs_before,
        "Ctrl+W does not close a tab behind the info popup"
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "body",
        "typing does not edit the body behind the info popup"
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.info_open.get_untracked());

    state.open_home();
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    shortcut(&mut ui, "i");
    ui.update();
    assert!(
        !state.info_open.get_untracked(),
        "Ctrl+I is ignored on the temporary home tab"
    );

    let empty = FakeSource::new(&[]);
    let empty_state = FolioState::new(empty, true);
    let mut empty_ui = mount(empty_state.clone());
    assert_eq!(empty_state.active_id_untracked(), None);
    shortcut(&mut empty_ui, "i");
    empty_ui.update();
    assert!(
        !empty_state.info_open.get_untracked(),
        "Ctrl+I is ignored when there is no active page"
    );
}

#[test]
fn a_title_link_does_not_resolve_to_a_snippet() {
    let source = FakeSource::new(&[("p1", "One", "[[Dup]]"), ("s1", "Dup", "snippet")]);
    if let Some(summary) = source
        .summaries
        .borrow_mut()
        .iter_mut()
        .find(|summary| summary.id == "s1")
    {
        summary.content_type = "snippet".to_owned();
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());

    let active = state.active_id().expect("a page is active");
    assert_ne!(active, "s1", "a snippet must not satisfy a page link");
    assert_eq!(
        buffer_of(&state, &active).text.get_untracked(),
        "",
        "the page is created instead"
    );
}

#[test]
fn reloading_after_a_conflict_refreshes_embeds_and_the_summary() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "old body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("old body"), "{}", visible_text());
    state.open("p2", "Two", "page", true);
    let p2 = buffer_of(&state, "p2");
    source.external_save("p2", "new body");
    p2.conflict_base_rev.set(1);

    state.reload_document("p2");
    ui.update();

    assert_eq!(p2.rev.get(), 2);
    assert_eq!(
        state.embed_revs.get_untracked().get("p2"),
        Some(&2),
        "embeds of the reloaded page follow its revision"
    );
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == "p2")
        .expect("the summary is present");
    assert_eq!(summary.rev, 2, "the summary is replaced");
    assert!(
        visible_text().contains("new body"),
        "the other tab's embed updates: {}",
        visible_text()
    );
    assert!(!visible_text().contains("old body"), "{}", visible_text());
}

#[test]
fn prefetch_resolves_more_targets_than_the_budget_in_later_passes() {
    let mut body = String::from("intro\n\n");
    let mut pages: Vec<(String, String, String)> =
        vec![("p1".to_owned(), "One".to_owned(), String::new())];
    for number in 2..=66 {
        body.push_str(&format!("![[id:p{number}]]\n\n"));
    }
    pages[0].2 = body;
    for number in 2..=66 {
        pages.push((
            format!("p{number}"),
            format!("Page {number}"),
            format!("body {number}"),
        ));
    }
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    assert_eq!(
        source.workspace_calls.get(),
        1 + MAX_PREFETCH_FETCHES,
        "the first pass reads the page plus the fetch budget"
    );
    let buffer = buffer_of(&state, "p1");
    let embeds = embeds_in(&buffer.text.get_untracked());
    let last_key = embed_cache_key(embeds.last().expect("the last embed"));
    assert_eq!(buffer.embeds.get_untracked().len(), 64);
    assert!(
        !buffer.embeds.get_untracked().contains_key(&last_key),
        "the last target is deferred past the budget"
    );

    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();

    assert_eq!(
        source.workspace_calls.get(),
        1 + 65,
        "the deferred pass resolves the remaining target"
    );
    assert!(
        buffer.embeds.get_untracked().contains_key(&last_key),
        "the last embed resolves on the next pass"
    );
    assert_eq!(buffer.embeds.get_untracked().len(), 65);
}

#[test]
fn refresh_summaries_reflects_an_external_rename_in_open_tabs() {
    let source = FakeSource::new(&[("p1", "Old", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    source
        .summaries
        .borrow_mut()
        .iter_mut()
        .find(|summary| summary.id == "p1")
        .expect("p1")
        .title = "Renamed".to_owned();
    state.refresh_summaries();
    ui.update();

    assert_eq!(state.tabs.get_untracked()[0].title, "Renamed");
    assert_eq!(buffer.title_draft.get_untracked(), "Renamed");

    // A typed title draft is not overwritten by a later external rename.
    buffer.title_draft.set("Typed".to_owned());
    source
        .summaries
        .borrow_mut()
        .iter_mut()
        .find(|summary| summary.id == "p1")
        .expect("p1")
        .title = "Other".to_owned();
    state.refresh_summaries();
    ui.update();

    assert_eq!(state.tabs.get_untracked()[0].title, "Other");
    assert_eq!(buffer.title_draft.get_untracked(), "Typed");
}

#[test]
fn known_link_titles_include_aliases() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.summaries.borrow_mut()[0]
        .aliases
        .push("別名".to_owned());
    let state = FolioState::new(source.clone(), true);
    assert!(state.titles.borrow().contains("別名"));

    source.summaries.borrow_mut()[0].aliases = vec!["新別名".to_owned()];
    state.refresh_summaries();
    assert!(state.titles.borrow().contains("新別名"));
    assert!(!state.titles.borrow().contains("別名"));
}

#[test]
fn heading_sync_requires_the_exact_first_nonempty_line() {
    assert_eq!(
        sync_title_heading("# Old\nbody", "Old", "New"),
        Some("# New\nbody".to_owned())
    );
    assert_eq!(
        sync_title_heading("\n\n# Old\nbody", "Old", "New"),
        Some("\n\n# New\nbody".to_owned())
    );
    assert_eq!(
        sync_title_heading("  # Old\nbody", "Old", "New"),
        None,
        "leading whitespace is not an exact heading match"
    );
    assert_eq!(
        sync_title_heading("# Old \nbody", "Old", "New"),
        None,
        "trailing whitespace is not an exact heading match"
    );
    assert_eq!(sync_title_heading("body", "Old", "New"), None);
}

#[test]
fn root_escape_handler_also_returns_focus_from_the_chooser() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha body"),
        ("b", "Dup", "beta body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());

    // Focus the editor directly so the root handler, not the overlay
    // handler, receives Escape.
    buffer_of(&state, "p1").host.focus();
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    assert!(state.chooser.get_untracked().is_none());
    assert_eq!(
        focused_node(),
        buffer_of(&state, "p1").host.get(),
        "focus returns to the body from the root handler too"
    );
}

#[test]
fn missing_body_links_appear_as_cards_and_create_on_click() {
    let source = FakeSource::new(&[("p1", "One", "[[新しい項目]]")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("新しい項目"), "{text}");
    assert!(
        !text.contains("未作成"),
        "the missing link card is told apart by its title style alone: {text}"
    );
    click_node(&mut ui, find_card_node("新しい項目"));
    let active = state.active_id_untracked().expect("an active tab");
    let tab = state
        .tab_for(&active)
        .expect("the created page is open in a tab");
    assert_eq!(tab.title, "新しい項目");
    assert!(
        active.starts_with("new-"),
        "the click created the page: {active}"
    );
}

#[test]
fn the_link_region_shows_deduped_links_and_two_hop_cards() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
        ("via", "Via", "via"),
        ("child", "Child", "child"),
    ]);
    let p2 = source.summary("p2");
    let p3 = source.summary("p3");
    let via = source.summary("via");
    let child = source.summary("child");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p2.clone()],
            backlinks: vec![p2, p3],
            two_hop: vec![TwoHop {
                via,
                target: child,
                reason: String::new(),
            }],
        },
    );
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    let text = visible_text();
    assert_eq!(text.matches("Two").count(), 1, "{text}");
    assert!(text.contains("Three"), "{text}");
    assert!(text.contains("Via"), "{text}");
    assert!(text.contains("Child"), "{text}");
    assert!(has_cushion_rule());

    state.open_page("p2", "Two", "page");
    ui.update();
    let text = visible_text();
    assert!(!text.contains("Via"), "{text}");
    assert!(!text.contains("Child"), "{text}");
    assert!(
        !has_cushion_rule(),
        "a page with no links draws no cushion rule"
    );
}

#[test]
fn link_cards_open_pages_with_the_click_gesture() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
        ("via", "Via", "via"),
    ]);
    let p2 = source.summary("p2");
    let p3 = source.summary("p3");
    let via = source.summary("via");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p2],
            backlinks: Vec::new(),
            two_hop: vec![TwoHop {
                via,
                target: p3,
                reason: String::new(),
            }],
        },
    );
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    click_text_with(&mut ui, "Two", Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    assert_eq!(state.tabs.get_untracked().len(), 1);

    state.open_page("p1", "One", "page");
    ui.update();
    click_text_with(&mut ui, "Via", Modifiers::default());
    assert_eq!(
        state.active_id().as_deref(),
        Some("via"),
        "the anchor card opens the via page"
    );

    state.open_page("p1", "One", "page");
    ui.update();
    click_text_with(&mut ui, "Three", Modifiers::PRIMARY);
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.tabs.get_untracked()[1].id, "p3");
}

#[test]
fn each_tab_shows_its_own_link_region() {
    let source = FakeSource::new(&[
        ("p1", "One", "body1"),
        ("p2", "Two", "body2"),
        ("a", "Alpha", "alpha body"),
        ("b", "Beta", "beta body"),
    ]);
    let alpha = source.summary("a");
    let beta = source.summary("b");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![alpha],
            ..Links::default()
        },
    );
    source.set_links(
        "p2",
        Links {
            outgoing: vec![beta],
            ..Links::default()
        },
    );
    let state = FolioState::new(source, true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());

    let text = visible_text();
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("Beta"), "{text}");

    state.switch_to_id("p2");
    ui.update();
    let text = visible_text();
    assert!(text.contains("Beta"), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
}

#[test]
fn saving_and_refreshing_update_the_open_pages_link_region() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(!visible_text().contains("Two"));

    let p2 = source.summary("p2");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p2],
            ..Links::default()
        },
    );
    state.refresh_summaries();
    ui.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));
    ui.update();
    assert!(
        visible_text().contains("Two"),
        "refresh updates the link region: {}",
        visible_text()
    );

    let p3 = source.summary("p3");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p3],
            ..Links::default()
        },
    );
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    state.save_document("p1");
    ui.update();

    let text = visible_text();
    assert!(text.contains("Three"), "{text}");
    assert!(!text.contains("Two"), "{text}");
    assert_eq!(
        buffer.text.get_untracked(),
        "changed",
        "a metadata refresh never overwrites the edited body"
    );
}

#[test]
fn saving_refreshes_only_the_saved_pages_metadata_and_switching_refreshes_the_other() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    let p3 = source.summary("p3");
    source.set_links(
        "p2",
        Links {
            outgoing: vec![p3],
            ..Links::default()
        },
    );
    let calls = source.workspace_calls.get();
    let p1 = buffer_of(&state, "p1");
    p1.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    state.save_document("p1");
    assert_eq!(
        source.workspace_calls.get(),
        calls + 1,
        "a save re-reads only the saved page's metadata, not every open tab"
    );

    state.switch_to_id("p2");
    ui.update();
    assert_eq!(
        source.workspace_calls.get(),
        calls + 2,
        "the stale tab refreshes once when it is shown"
    );
    assert!(
        visible_text().contains("Three"),
        "the other tab's link region updates on switch: {}",
        visible_text()
    );

    state.switch_to_id("p1");
    assert_eq!(
        source.workspace_calls.get(),
        calls + 2,
        "switching to a fresh tab costs no metadata read"
    );
}

#[test]
fn saving_and_renaming_update_and_keep_summary_link_counts() {
    let source = FakeSource::new(&[("p1", "Old", "body"), ("p2", "Two", "two")]);
    source.set_summary_counts("p1", 7, 8);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p2 = source.summary("p2");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p2.clone(), p2.clone()],
            backlinks: vec![p2],
            ..Links::default()
        },
    );
    let p1 = buffer_of(&state, "p1");
    p1.text.set("changed".to_owned());
    state.on_buffer_change("p1", "changed");
    state.save_document("p1");
    let counts = |state: &FolioState| {
        let summary = state
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == "p1")
            .expect("p1 summary");
        (summary.outgoing_count, summary.backlinks_count)
    };
    assert_eq!(
        counts(&state),
        (Some(1), Some(1)),
        "a save updates the counts from deduplicated workspace links"
    );

    submit_title(&mut ui, &state, "p1", "New");
    assert_eq!(
        counts(&state),
        (Some(1), Some(1)),
        "a rename keeps the counts instead of replacing them with None"
    );
}

#[test]
fn replacing_a_summary_keeps_its_existing_link_counts() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source.clone(), true);
    state.summaries.update(|items| {
        let summary = items
            .iter_mut()
            .find(|summary| summary.id == "p1")
            .expect("p1 summary");
        summary.outgoing_count = Some(4);
        summary.backlinks_count = Some(5);
    });
    let content = source.workspace("p1").unwrap().page;
    state.replace_summary(&content);
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == "p1")
        .expect("p1 summary");
    assert_eq!(
        (summary.outgoing_count, summary.backlinks_count),
        (Some(4), Some(5)),
        "Summary::from has no counts, so replace_summary must keep the old ones"
    );
}

#[test]
fn fixture_home_sorts_by_fixture_link_counts() {
    let source = fixture_source();
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p-home");
    ui.update();

    click_icon_button(&mut ui, &icons::LINK.ch.to_string());
    ui.update();
    let text = visible_text();
    let expected = [
        "2026年の目標",
        "固定費の見直し",
        "レシート処理",
        "読書ノート",
        "Rustのメモ",
    ];
    assert_eq!(order_of(&text, &expected), expected, "{text}");

    click_icon_button(&mut ui, &icons::BLOCK.ch.to_string());
    ui.update();
    let text = visible_text();
    assert!(text.contains("日記 11/22"), "{text}");
    assert!(!text.contains("2026年の目標"), "{text}");
    assert!(!text.contains("家計の記録"), "{text}");
}

#[test]
fn ctrl_t_opens_a_temporary_home_tab_and_focuses_it() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    assert_eq!(state.tabs.get_untracked().len(), 1);

    shortcut(&mut ui, "t");
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    assert!(visible_text().contains("Two"));

    let first_home = state.active_id_untracked().expect("first home");
    shortcut(&mut ui, "t");
    let second_home = state.active_id_untracked().expect("second home");
    assert_eq!(
        state.tabs.get_untracked().len(),
        3,
        "Ctrl+T opens another independent home tab"
    );
    assert!(is_home_id(&first_home));
    assert!(is_home_id(&second_home));
    assert_ne!(first_home, second_home);
    assert_eq!(state.tabs.get_untracked()[1].id, first_home);
    assert_eq!(state.tabs.get_untracked()[2].id, second_home);

    click_text_with(&mut ui, "Two", Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    assert_eq!(state.tabs.get_untracked().len(), 3);
    assert!(
        state
            .tabs
            .get_untracked()
            .iter()
            .filter(|tab| is_home_id(&tab.id))
            .count()
            == 1,
        "opening a page overwrites only the active home tab"
    );
    assert_eq!(state.tabs.get_untracked()[0].id, "p1");
}

#[test]
fn home_defaults_to_updated_and_keeps_frecency_as_a_sort_choice() {
    let source = FakeSource::new(&[
        ("a", "Alpha", "ex-alpha"),
        ("b", "Beta", "ex-beta"),
        ("c", "Gamma", "ex-gamma"),
    ]);
    source.set_summary_counts("a", 0, 0);
    source.set_summary_counts("b", 3, 1);
    source.set_summary_counts("c", 1, 2);
    let now = unix_now();
    *source.frecency.borrow_mut() = vec![
        FrecencyEntry {
            id: "a".to_owned(),
            count: 10,
            last_open: now,
        },
        FrecencyEntry {
            id: "c".to_owned(),
            count: 1,
            last_open: now,
        },
    ];
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("a");
    ui.update();

    let text = visible_text();
    assert_eq!(
        order_of(&text, &["Alpha", "Beta", "Gamma"]),
        vec!["Alpha", "Beta", "Gamma"],
        "the default home order is the recent-write list order"
    );
    assert!(
        !text.contains("更新順")
            && !text.contains("よく開く順")
            && !text.contains("リンクが多い順"),
        "tooltips stay hidden until hovered: {text}"
    );

    let sort_icon = find_text_node(&icons::SORT.ch.to_string()).expect("sort icon");
    hover_node(&mut ui, sort_icon);
    assert!(
        visible_text().contains("更新順"),
        "the updated-sort icon explains itself on hover"
    );
    let tooltip = find_text_node("更新順").expect("the tooltip text");
    with_doc(|document| {
        assert_eq!(
            document.nodes[tooltip].computed.white_space,
            WhiteSpace::Pre,
            "the tooltip stays on one horizontal line instead of wrapping per glyph"
        );
    });

    click_icon_button(&mut ui, &icons::HISTORY.ch.to_string());
    ui.update();
    let text = visible_text();
    assert_eq!(
        order_of(&text, &["Alpha", "Beta", "Gamma"]),
        vec!["Alpha", "Gamma", "Beta"],
        "frecency remains a selectable sort"
    );
    assert!(
        visible_text().contains("よく開く順"),
        "the frecency icon explains itself on hover"
    );

    click_icon_button(&mut ui, &icons::LINK.ch.to_string());
    ui.update();
    let text = visible_text();
    assert_eq!(
        order_of(&text, &["Alpha", "Beta", "Gamma"]),
        vec!["Beta", "Gamma", "Alpha"]
    );
    assert!(text.contains("リンクが多い順"), "{text}");
    assert!(!text.contains("よく開く順"), "{text}");

    click_icon_button(&mut ui, &icons::BLOCK.ch.to_string());
    ui.update();
    let text = visible_text();
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("Beta"), "{text}");
    assert!(!text.contains("Gamma"), "{text}");
    assert!(text.contains("孤立ページ"), "{text}");

    let selected = click_icon_button_node(&icons::BLOCK.ch.to_string());
    with_doc(|document| assert_eq!(document.nodes[selected].computed.background, SURFACE_RAISED));
    let other = click_icon_button_node(&icons::HISTORY.ch.to_string());
    with_doc(|document| assert_ne!(document.nodes[other].computed.background, SURFACE_RAISED));
}

#[test]
fn home_loads_more_cards_automatically_near_the_end() {
    let pages: Vec<(String, String, String)> = (0..130)
        .map(|index| {
            (
                format!("p{index}"),
                format!("Page {index:03}"),
                format!("body {index}"),
            )
        })
        .collect();
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 600),
        scale: Scale::ONE,
    });
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p0");
    ui.update();

    let text = visible_text();
    assert!(text.contains("Page 000"), "the first page is drawn");
    assert!(text.contains("Page 059"), "the first batch is drawn");
    assert!(
        !text.contains("Page 060"),
        "cards past the first batch are not built"
    );
    assert!(
        !text.contains("さらに表示"),
        "there is no manual load button"
    );

    let home_id = state.active_id().expect("home tab active");
    let scroll = state
        .home_scrolls
        .borrow()
        .get(&home_id)
        .copied()
        .expect("home scroll node");
    scroll.scroll_to(0.0, 100_000.0);
    ui.update();
    ui.update();
    let text = visible_text();
    assert!(text.contains("Page 060"));
    assert!(text.contains("Page 119"));
    assert!(!text.contains("Page 120"));

    scroll.scroll_to(0.0, 200_000.0);
    ui.update();
    ui.update();
    let text = visible_text();
    assert!(text.contains("Page 129"));
    assert!(
        !text.contains("さらに表示"),
        "the list ends without a load-more action"
    );
}

#[test]
fn home_palette_and_link_cards_show_formatted_excerpts() {
    let target_id = "a1".repeat(32);
    let raw_body = format!("- [[id:{target_id}]] [表示](https://example.com) **強調** 箇条書き\n");
    let source = FakeSource::new(&[
        ("p1", "One", raw_body.as_str()),
        (target_id.as_str(), "解決先", "target body"),
        ("p2", "Two", &format!("[[id:{target_id}]] の抜粋")),
    ]);
    let now = unix_now();
    *source.frecency.borrow_mut() = vec![
        FrecencyEntry {
            id: "p1".to_owned(),
            count: 5,
            last_open: now,
        },
        FrecencyEntry {
            id: "p2".to_owned(),
            count: 4,
            last_open: now,
        },
    ];
    let two = source.summary("p2");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![two],
            ..Links::default()
        },
    );
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("解決先 表示 強調 箇条書き"),
        "home resolves and strips the excerpt: {text}"
    );
    assert!(
        text.contains("解決先 の抜粋"),
        "the link card excerpt is formatted: {text}"
    );
    assert!(!text.contains("id:"), "a raw id must not leak: {text}");
    assert!(
        !text.contains("[["),
        "raw wiki brackets must not leak: {text}"
    );
    assert!(!text.contains("**"), "raw emphasis must not leak: {text}");
    assert!(
        !text.contains("]("),
        "raw markdown link syntax must not leak: {text}"
    );

    shortcut(&mut ui, "k");
    let text = visible_text();
    assert!(
        text.contains("解決先 表示 強調 箇条書き"),
        "the palette excerpt is formatted: {text}"
    );
    assert!(!text.contains("id:"), "the palette hides raw ids: {text}");
    assert!(
        !text.contains("[["),
        "the palette hides raw brackets: {text}"
    );
}

#[test]
fn long_alias_ids_do_not_leak_in_home_link_and_palette_excerpts() {
    let target_id = "a1".repeat(32);
    let raw_body = format!(
        "[[id:{target_id}|短い表示名]] と [[id:{target_id}|別名]] と [[id:{target_id}|三つ目]]"
    );
    assert!(
        raw_body.chars().count() > 200,
        "the raw body exceeds the old 160-char cutoff"
    );
    let link_body = format!("[[id:{target_id}|別名]] の抜粋");
    let source = FakeSource::new(&[
        ("p1", "One", raw_body.as_str()),
        (target_id.as_str(), "解決先", "target body"),
        ("p2", "Two", link_body.as_str()),
    ]);
    let now = unix_now();
    *source.frecency.borrow_mut() = vec![
        FrecencyEntry {
            id: "p1".to_owned(),
            count: 5,
            last_open: now,
        },
        FrecencyEntry {
            id: "p2".to_owned(),
            count: 4,
            last_open: now,
        },
    ];
    let two = source.summary("p2");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![two],
            ..Links::default()
        },
    );
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("短い表示名 と 別名 と 三つ目"),
        "the home card keeps the rendered text: {text}"
    );
    assert!(
        text.contains("別名 の抜粋"),
        "the link card keeps the rendered text: {text}"
    );
    assert!(!text.contains("id:"), "the home cards hide raw ids: {text}");
    assert!(
        !text.contains("[["),
        "the home cards hide raw brackets: {text}"
    );

    shortcut(&mut ui, "k");
    let text = visible_text();
    assert!(
        text.contains("短い表示名 と 別名 と 三つ目"),
        "the palette keeps the rendered text: {text}"
    );
    assert!(!text.contains("id:"), "the palette hides raw ids: {text}");
    assert!(
        !text.contains("[["),
        "the palette hides raw brackets: {text}"
    );
}

#[test]
fn the_home_new_page_button_creates_a_page_and_overwrites_the_home_tab() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();

    click_icon_button(&mut ui, &icons::ADD.ch.to_string());
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 1);
    assert_ne!(tabs[0].id, HOME_TAB_ID);
    assert_eq!(tabs[0].title, "無題のページ");
    assert_eq!(state.active_id().as_deref(), Some(tabs[0].id.as_str()));
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == tabs[0].id)
        .expect("the new page's summary");
    assert_eq!(
        (summary.outgoing_count, summary.backlinks_count),
        (Some(0), Some(0)),
        "a new page is known to have no links"
    );
}

#[test]
fn ctrl_k_opens_the_palette_on_home_and_after_closing_it() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));

    shortcut(&mut ui, "k");
    assert!(
        state.palette_open.get_untracked(),
        "Ctrl+K opens the palette on the home tab"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.palette_open.get_untracked());
    assert_eq!(
        focused_node(),
        state.root.get(),
        "closing a modal on home returns focus to the shell root"
    );
    shortcut(&mut ui, "k");
    assert!(
        state.palette_open.get_untracked(),
        "Ctrl+K still works after the modal closes on home"
    );
}

#[test]
fn home_cards_and_body_links_record_frecency() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    click_editor_text(&mut ui, &state, "p1", 0, "Two", Modifiers::default());
    assert!(
        state
            .frecency
            .get_untracked()
            .iter()
            .any(|entry| entry.id == "p2"),
        "a body link records frecency"
    );

    shortcut(&mut ui, "t");
    ui.update();
    click_text_action(&mut ui, "One");
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    let entry = state
        .frecency
        .get_untracked()
        .into_iter()
        .find(|entry| entry.id == "p1")
        .expect("opening a home card records frecency");
    assert_eq!(entry.count, 1);
}

#[test]
fn direct_link_that_is_a_two_hop_via_stays_in_the_top_row() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("via", "Via", "via"),
        ("child", "Child", "child"),
    ]);
    let p2 = source.summary("p2");
    let via = source.summary("via");
    let child = source.summary("child");
    let links = Links {
        outgoing: vec![p2.clone()],
        two_hop: vec![TwoHop {
            via,
            target: child,
            reason: String::new(),
        }],
        ..Links::default()
    };
    let summaries = source.summaries.borrow().clone();
    let titles = BTreeMap::from([("p2".to_owned(), "Two".to_owned())]);
    let rows = link_rows(&links, "", &summaries, &titles, "One", &|_| None);
    assert!(
        rows.top.iter().any(|card| card.id == "p2"),
        "a direct link stays in the top row even when it anchors a 2-hop row"
    );
    assert_eq!(rows.rows[0].anchor.id, "via");
}

#[test]
fn outgoing_direct_link_can_anchor_a_two_hop_row_and_stays_in_the_top_row() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Two", "two"),
        ("child", "Child", "child"),
    ]);
    let p2 = source.summary("p2");
    let child = source.summary("child");
    let links = Links {
        outgoing: vec![p2.clone()],
        two_hop: vec![TwoHop {
            via: p2.clone(),
            target: child,
            reason: String::new(),
        }],
        ..Links::default()
    };
    let summaries = source.summaries.borrow().clone();
    let titles = BTreeMap::from([("p2".to_owned(), "Two".to_owned())]);
    let rows = link_rows(&links, "", &summaries, &titles, "One", &|_| None);
    assert_eq!(
        rows.top
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p2"],
        "an outgoing link that anchors a 2-hop row is still a direct link"
    );
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(rows.rows[0].anchor.id, "p2");
    assert_eq!(
        rows.rows[0]
            .children
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        vec!["child"]
    );
}

#[test]
fn ctrl_k_opens_the_palette_in_frecency_order_with_the_daily_row() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "alpha body"),
        ("p2", "Beta", "beta body"),
        ("p3", "Gamma", "gamma body"),
    ]);
    let now = unix_now();
    *source.frecency.borrow_mut() = vec![
        FrecencyEntry {
            id: "p1".to_owned(),
            count: 1,
            last_open: now - 10 * 86_400,
        },
        FrecencyEntry {
            id: "p2".to_owned(),
            count: 2,
            last_open: now,
        },
    ];
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");

    assert!(state.palette_open.get_untracked());
    assert_eq!(focused_node(), state.palette_input.get());
    let items = state.palette_items.get_untracked();
    let titles: Vec<&str> = items.iter().map(|item| item.title.as_str()).collect();
    let today = iso_date(state.today.get_untracked());
    assert_eq!(titles, vec!["Beta", "Alpha", "Gamma", today.as_str()]);
    let daily = items.last().expect("daily row");
    assert!(matches!(daily.action, PaletteAction::Daily { .. }));
    assert_eq!(daily.shortcut, Some("Ctrl+D"));
}

#[test]
fn palette_neovim_command_only_on_keywords_and_an_active_page() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Neovim)),
        "the neovim command is hidden on empty input"
    );

    for query in [
        "neovim",
        "Neovim",
        "nvim",
        "neovide",
        "ネオビム",
        "ネオヴィム",
    ] {
        state.set_palette_query(query);
        ui.update();
        let items = state.palette_items.get_untracked();
        let item = items
            .iter()
            .find(|item| matches!(item.action, PaletteAction::Neovim))
            .unwrap_or_else(|| panic!("missing neovim command for {query}"));
        assert_eq!(item.title, "Neovim で開く");
        assert!(
            items.iter().any(|item| matches!(
                &item.action,
                PaletteAction::Create { title } if title == query
            )),
            "the neovim keyword still offers creating a page for {query}"
        );
    }

    state.set_palette_query("Alpha");
    ui.update();
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Neovim)),
        "a normal search does not offer the neovim command"
    );

    state.close_palette();
    state.open_home();
    shortcut(&mut ui, "k");
    state.set_palette_query("neovim");
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Neovim)),
        "the home tab has no page Content to open"
    );
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "neovim"
        )),
        "the create row stays available even on the home tab"
    );
}

#[test]
fn palette_neovim_flushes_a_dirty_page_before_opening_and_closes() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let (opened, _fail) = install_editor_probe(&state);
    let p1 = buffer_of(&state, "p1");
    p1.text.set("edited body".to_owned());
    state.on_buffer_change("p1", "edited body");
    assert!(p1.dirty.get());

    shortcut(&mut ui, "k");
    state.set_palette_query("neovim");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(!state.palette_open.get_untracked());
    assert!(!p1.dirty.get(), "the dirty page was flushed before opening");
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "edited body".to_owned())]
    );
    assert_eq!(
        opened.borrow().as_slice(),
        &[("p1".to_owned(), "Alpha".to_owned())]
    );
}

#[test]
fn palette_neovim_keeps_the_palette_open_when_save_or_launch_fails() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let (opened, fail) = install_editor_probe(&state);
    let p1 = buffer_of(&state, "p1");
    p1.text.set("edited body".to_owned());
    state.on_buffer_change("p1", "edited body");
    source.fail_save.set(true);

    shortcut(&mut ui, "k");
    state.set_palette_query("neovim");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(state.palette_open.get_untracked());
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(
        opened.borrow().is_empty(),
        "the editor is not opened on a failed save"
    );
    assert!(
        p1.dirty.get(),
        "the draft stays dirty after the failed flush"
    );

    source.fail_save.set(false);
    fail.set(true);
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(state.palette_open.get_untracked());
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("エディタを開けません")
    );
    assert!(!p1.dirty.get(), "the retry flushed the dirty page first");
    assert_eq!(
        opened.borrow().as_slice(),
        &[("p1".to_owned(), "Alpha".to_owned())]
    );
}

#[test]
fn palette_copy_commands_are_paired_search_only_and_carry_the_create_row() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(
                item.action,
                PaletteAction::CopyPlain | PaletteAction::CopyExpanded
            )),
        "copy commands are hidden on empty input"
    );

    for query in ["コピー", "copy", "展開", "expand", "plain", "markdown"] {
        state.set_palette_query(query);
        ui.update();
        let items = state.palette_items.get_untracked();
        assert!(
            items
                .iter()
                .any(|item| matches!(item.action, PaletteAction::CopyPlain)),
            "missing raw copy for {query}"
        );
        assert!(
            items
                .iter()
                .any(|item| matches!(item.action, PaletteAction::CopyExpanded)),
            "missing expanded copy for {query}"
        );
        assert!(
            items.iter().any(
                |item| matches!(&item.action, PaletteAction::Create { title } if title == query)
            ),
            "the create row is not suppressed for {query}"
        );
    }

    state.set_palette_query("Alpha");
    ui.update();
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(
                item.action,
                PaletteAction::CopyPlain | PaletteAction::CopyExpanded
            )),
        "a normal page search does not show the copy commands"
    );

    state.close_palette();
    state.open_home();
    shortcut(&mut ui, "k");
    state.set_palette_query("コピー");
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    let items = state.palette_items.get_untracked();
    assert!(
        items.iter().all(|item| !matches!(
            item.action,
            PaletteAction::CopyPlain | PaletteAction::CopyExpanded
        )),
        "the home tab has no page to copy"
    );
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "コピー"
        )),
        "the create row remains usable on the home tab"
    );
}

#[test]
fn palette_copy_plain_copies_the_current_buffer_verbatim_without_saving() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let draft = "# Alpha\n\n[[id:p2|Beta]]\n\n![[id:p2]]\n".to_owned();
    p1.text.set(draft.clone());
    state.on_buffer_change("p1", &draft);
    assert!(p1.dirty.get());

    shortcut(&mut ui, "k");
    state.set_palette_query("plain");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(!state.palette_open.get_untracked());
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if *text == draft
        )),
        "the raw Markdown source is copied: {requests:?}"
    );
    assert!(p1.dirty.get(), "copying does not save the draft");
    assert!(source.saves.borrow().is_empty());
}

#[test]
fn palette_copy_expanded_uses_transclude_and_resolves_internal_links() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "# Alpha\n\n![[id:p2]]\n"),
        ("p2", "Beta", "beta body"),
    ]);
    source.set_provider_result(
        "wiki/transclude",
        "# Alpha\n\n+expanded\n\n<!-- transclude cycle: p2 -->\n\n[[id:p2]] / [[id:p2|Beta label]] / [[Alpha|shown]]\n",
        "text/markdown",
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("展開");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(!state.palette_open.get_untracked());
    let calls = source.provider_calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].provider, "wiki/transclude");
    assert_eq!(calls[0].input, json!({"id": "p1", "depth": 3}));
    assert!(!calls[0].no_cache);
    assert_invocation_id(&calls[0].invocation_id);
    drop(calls);
    let expected =
        "# Alpha\n\n+expanded\n\n<!-- transclude cycle: p2 -->\n\nBeta / Beta label / shown\n";
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if *text == expected
        )),
        "the expanded and rewritten text is copied: {requests:?}"
    );
}

#[test]
fn palette_copy_expanded_reports_a_transclude_failure_and_stays_open() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    source.fail_provider(InterpreterCallError::Unavailable {
        code: Some(503),
        contract_code: "interpreter_unavailable".to_owned(),
        message: "offline".to_owned(),
        transport: false,
    });
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("コピー");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(state.palette_open.get_untracked());
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("展開できません")
    );
    assert!(
        !ui.take_requests().iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard { .. }
        )),
        "nothing is copied when expansion fails"
    );
}

#[test]
fn palette_copy_expanded_runs_off_the_ui_thread_and_copies_on_completion() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "# Alpha\n\n![[id:p2]]\n"),
        ("p2", "Beta", "beta body"),
    ]);
    let runner = ManualInterpreterRunner::new();
    let state = FolioState::new_with_interpreter_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("展開");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(
        source.provider_calls.borrow().is_empty(),
        "the UI thread must not block on the transclude call"
    );
    let requests = runner.copy_requests.borrow();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].provider, "wiki/transclude");
    assert_eq!(requests[0].input, json!({"id": "p1", "depth": 3}));
    let invocation_id = requests[0].invocation_id.clone();
    drop(requests);
    assert!(state.palette_open.get_untracked());
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("展開しています")
    );
    assert!(
        !ui.take_requests().iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard { .. }
        )),
        "nothing is copied before the background call finishes"
    );

    runner.push_copy_finished(
        &invocation_id,
        Ok(InterpreterCallResult {
            invocation_id: invocation_id.clone(),
            provider_id: "ab".repeat(32),
            manifest_digest: "cd".repeat(32),
            data: json!({"unused": true}),
            displays: vec![InterpreterDisplay::Text {
                media_type: "text/markdown".to_owned(),
                text: "# Alpha\n\n[[id:p2|Beta label]]".to_owned(),
            }],
            partial: false,
            watermark: None,
        }),
    );
    state.pump_interpreter_events();
    ui.update();

    assert!(!state.palette_open.get_untracked());
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == "# Alpha\n\nBeta label"
        )),
        "the expanded and rewritten text is copied after completion: {requests:?}"
    );
    assert_eq!(
        state.rename_toast.get_untracked().as_deref(),
        Some("展開してコピーしました")
    );
}

#[test]
fn palette_copy_expanded_async_failure_reports_without_copying() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let runner = ManualInterpreterRunner::new();
    let state = FolioState::new_with_interpreter_runner(source, true, runner.clone());
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("展開");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let invocation_id = runner.copy_requests.borrow()[0].invocation_id.clone();
    runner.push_copy_finished(
        &invocation_id,
        Err(InterpreterCallError::Unavailable {
            code: Some(503),
            contract_code: "interpreter_unavailable".to_owned(),
            message: "offline".to_owned(),
            transport: false,
        }),
    );
    state.pump_interpreter_events();
    ui.update();

    assert!(state.palette_open.get_untracked());
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("展開できません")
    );
    assert!(
        !ui.take_requests().iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard { .. }
        )),
        "nothing is copied when the async expansion fails"
    );
}

#[test]
fn palette_search_shows_the_create_row_only_without_an_exact_page() {
    let source = FakeSource::new(&[
        (
            "p1",
            "固定費の見直し",
            "家賃・通信・保険の3つを対象にする。",
        ),
        ("p2", "家計の記録", "毎月の支出を管理する。"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");

    state.set_palette_query("固定費");
    advance_ui(&mut ui, 200);
    assert_eq!(
        source.search_calls.borrow().as_slice(),
        &["固定費".to_owned()]
    );
    let items = state.palette_items.get_untracked();
    assert_eq!(items[0].title, "固定費の見直し");
    let create = items.last().expect("create row");
    assert!(matches!(create.action, PaletteAction::Create { .. }));
    assert_eq!(create.title, "『固定費』を作る");
    assert_eq!(create.shortcut, Some("Ctrl+Enter"));

    state.set_palette_query("家計の記録");
    advance_ui(&mut ui, 200);
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Create { .. })),
        "an exact page suppresses the create row"
    );
}

#[test]
fn palette_search_failure_shows_a_short_notice_and_keeps_create() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");

    source.fail_search.set(true);
    state.set_palette_query("zzz");
    advance_ui(&mut ui, 200);
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("検索できません")
    );
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .any(|item| matches!(item.action, PaletteAction::Create { .. }))
    );

    source.fail_search.set(false);
    state.set_palette_query("qqq");
    advance_ui(&mut ui, 200);
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        Some("見つかりません")
    );
}

#[test]
fn palette_create_row_creates_opens_and_records_frecency() {
    let source = FakeSource::new(&[("p1", "Home", "body")]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    type_text(&mut ui, "新規");

    assert_eq!(state.palette_query.get_untracked(), "新規");
    assert!(
        state
            .palette_items
            .get_untracked()
            .last()
            .is_some_and(|item| matches!(item.action, PaletteAction::Create { .. }))
    );
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    assert!(!state.palette_open.get_untracked());
    let active = state.active_id_untracked().expect("active page");
    let tab = state
        .tabs
        .get_untracked()
        .into_iter()
        .find(|tab| tab.id == active)
        .expect("created tab");
    assert_eq!(tab.title, "新規");
    assert_eq!(
        buffer_of(&state, &active).text.get_untracked(),
        "",
        "a page created from the palette starts without an auto heading"
    );
    let entries = source.frecency.borrow();
    let entry = entries
        .iter()
        .find(|entry| entry.id == active)
        .expect("frecency entry");
    assert_eq!(entry.count, 1);
    assert!(entry.last_open > 0);
}

#[test]
fn palette_settings_is_a_command_only_when_searching_settings() {
    let source = FakeSource::new(&[("p1", "Home", "body")]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Settings))
    );

    state.set_palette_query("設定");
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(matches!(items[0].action, PaletteAction::Settings));
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::Create { .. })),
        "a command keyword still offers creating a page when no exact page exists"
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    assert!(!state.palette_open.get_untracked());
    assert!(
        state.settings.open.get_untracked(),
        "the settings command opens the settings modal"
    );
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "opening settings does not replace the active page"
    );
    assert!(
        !source.summaries.borrow().iter().any(|s| s.title == "設定"),
        "the modal does not create a settings page until a change is saved"
    );
    assert!(visible_text().contains("設定"));
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.settings.open.get_untracked());

    shortcut(&mut ui, "k");
    state.set_palette_query("設定");
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::Settings))
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::Create { .. })),
        "without a settings page the create row remains"
    );
}

#[test]
fn palette_home_command_only_when_searching_home_or_home_in_english() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Home)),
        "the home command is hidden on empty input"
    );

    state.set_palette_query("ホーム");
    ui.update();
    let items = state.palette_items.get_untracked();
    let home = items
        .iter()
        .find(|item| matches!(item.action, PaletteAction::Home))
        .expect("the home command");
    assert_eq!(home.title, "ホーム");
    assert_eq!(home.shortcut, Some("Ctrl+T"));
    assert!(matches!(home.action, PaletteAction::Home));
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "ホーム"
        )),
        "the home command still offers creating a page with the same name"
    );
    assert_eq!(state.palette_notice.get_untracked(), None);

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    assert!(
        state
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == HOME_TAB_ID)
    );

    shortcut(&mut ui, "k");
    state.set_palette_query("home");
    ui.update();
    let items = state.palette_items.get_untracked();
    let home = items
        .iter()
        .find(|item| matches!(item.action, PaletteAction::Home))
        .expect("the english home query is case-insensitive");
    assert_eq!(home.shortcut, Some("Ctrl+T"));
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "home"
        )),
        "the english home keyword also leaves the create row available"
    );
}

#[test]
fn palette_ctrl_t_opens_home_from_the_keyboard() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    shortcut(&mut ui, "t");
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
}

#[test]
fn home_header_opens_the_daily_new_page_and_palette() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();

    click_icon_button(&mut ui, &icons::SCHEDULE.ch.to_string());
    let today = iso_date(state.today.get_untracked());
    let active = state.active_id().expect("active page");
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].title, today);
    assert_eq!(
        state
            .buffer(&active)
            .expect("daily buffer")
            .title_draft
            .get_untracked(),
        today
    );

    shortcut(&mut ui, "t");
    click_icon_button(&mut ui, &icons::SEARCH.ch.to_string());
    assert!(state.palette_open.get_untracked());

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    shortcut(&mut ui, "t");
    click_icon_button(&mut ui, &icons::ADD.ch.to_string());
    let tabs = state.tabs.get_untracked();
    assert!(tabs.iter().any(|tab| tab.title == "無題のページ"));
}

#[test]
fn session_restore_keeps_a_home_tab_without_loading_it() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    *source.session.borrow_mut() = Some(SessionFile {
        tabs: vec![
            SessionTab {
                id: HOME_TAB_ID.to_owned(),
                title: HOME_TAB_TITLE.to_owned(),
                kind: "home".to_owned(),
                scroll: 0.0,
                outline: 0,
            },
            SessionTab {
                id: "p1".to_owned(),
                title: "One".to_owned(),
                kind: "page".to_owned(),
                scroll: 0.0,
                outline: 0,
            },
        ],
        active: 0,
        ..Default::default()
    });
    let state = FolioState::new(source.clone(), false);
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].id, HOME_TAB_ID);
    assert_eq!(tabs[1].id, "p1");
    assert_eq!(source.workspace_calls.get(), 1, "only the page is loaded");
    assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
}

#[test]
fn palette_heading_jump_lists_the_outline_and_moves_the_cursor() {
    let body = "# Top\n\nintro\n\n## Section\n\ntext\n";
    let source = FakeSource::new(&[("p1", "Page", body)]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut_with(
        &mut ui,
        "o",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(state.palette_open.get_untracked());
    let items = state.palette_items.get_untracked();
    assert_eq!(
        items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Top", "Section"]
    );
    assert!(!items[0].nested);
    assert!(items[1].nested);

    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    let buffer = buffer_of(&state, "p1");
    let expected = line_start_offset(body, 5);
    assert_eq!(
        buffer.editor.with(|editor| editor.selection_range()),
        Some((expected, expected))
    );
    assert_eq!(focused_node(), buffer.host.get());

    // A leading `#` in the query also switches to heading jump.
    shortcut(&mut ui, "k");
    type_text(&mut ui, "#");
    ui.update();
    assert_eq!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Top", "Section"]
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
}

#[test]
fn palette_keyboard_moves_selection_and_escape_returns_focus_to_the_editor() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let host = buffer_of(&state, "p1").host;
    shortcut(&mut ui, "k");
    assert_eq!(focused_node(), state.palette_input.get());
    assert_eq!(state.palette_selected.get_untracked(), 0);
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.palette_selected.get_untracked(), 1);
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(state.palette_selected.get_untracked(), 0);
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.palette_open.get_untracked());
    assert_eq!(focused_node(), host.get());
}

#[test]
fn palette_keyboard_navigation_scrolls_the_selected_row_into_view() {
    let pages: Vec<(String, String, &str)> = (0..24)
        .map(|index| (format!("p{index}"), format!("Page {index:02}"), "body"))
        .collect();
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), *body))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    ui.update();
    let length = state.palette_items.get_untracked().len();
    assert!(length > 12, "the palette lists enough rows to scroll");

    let visible = |state: &FolioState| -> (bool, i32, Option<RectI>, RectI) {
        let index = state.palette_selected.get_untracked();
        let reference = state.palette_rows.borrow().get(&index).copied();
        let node = reference.and_then(|reference| reference.get());
        with_doc(|document| {
            let Some(node) = node else {
                return (false, 0, None, RectI::default());
            };
            let mut at = document.nodes[node].parent;
            let mut list = None;
            while let Some(id) = at {
                if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                    list = Some(id);
                    break;
                }
                at = document.nodes[id].parent;
            }
            let Some(list) = list else {
                return (false, 0, None, RectI::default());
            };
            let row = document.window_rect(node).unwrap_or_default();
            let inner =
                document.rect_to_window(&document.nodes[list], document.nodes[list].padding_abs());
            let scroll = document.nodes[list].scroll.y;
            let inside = row.y >= inner.y - 1 && row.bottom() <= inner.bottom() + 1;
            (inside, scroll, Some(row), inner)
        })
    };

    for _ in 0..12 {
        press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    }
    assert_eq!(state.palette_selected.get_untracked(), 12);
    let (inside, scroll, row, inner) = visible(&state);
    assert!(scroll > 0, "the list follows the highlight downward");
    assert!(
        inside,
        "the selected row stays visible after ↓: {row:?} in {inner:?}"
    );

    for _ in 0..12 {
        press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    }
    assert_eq!(state.palette_selected.get_untracked(), 0);
    let (inside, scroll, row, inner) = visible(&state);
    assert_eq!(scroll, 0, "moving back to the first row scrolls to the top");
    assert!(inside, "the first row is visible: {row:?} in {inner:?}");

    // Up from the first row wraps to the last row and scrolls to it.
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(state.palette_selected.get_untracked(), length - 1);
    let (inside, scroll, row, inner) = visible(&state);
    assert!(scroll > 0, "wrapping to the last row scrolls to the bottom");
    assert!(
        inside,
        "the last row is visible after wrapping: {row:?} in {inner:?}"
    );

    // Down from the last row wraps back to the first row.
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.palette_selected.get_untracked(), 0);
    let (inside, scroll, row, inner) = visible(&state);
    assert_eq!(scroll, 0);
    assert!(inside, "the first row is visible: {row:?} in {inner:?}");

    // Ctrl+N / Ctrl+P share the same movement and follow-up scroll.
    shortcut_with(&mut ui, "n", Modifiers::PRIMARY);
    assert_eq!(state.palette_selected.get_untracked(), 1);
    shortcut_with(&mut ui, "p", Modifiers::PRIMARY);
    assert_eq!(state.palette_selected.get_untracked(), 0);
    for _ in 0..12 {
        shortcut_with(&mut ui, "n", Modifiers::PRIMARY);
    }
    assert_eq!(state.palette_selected.get_untracked(), 12);
    let (inside, scroll, row, inner) = visible(&state);
    assert!(scroll > 0, "Ctrl+N scrolls with the highlight");
    assert!(
        inside,
        "the selected row stays visible after Ctrl+N: {row:?} in {inner:?}"
    );
    shortcut_with(&mut ui, "p", Modifiers::PRIMARY);
    assert_eq!(state.palette_selected.get_untracked(), 11);
    let (inside, _, row, inner) = visible(&state);
    assert!(
        inside,
        "the selected row stays visible after Ctrl+P: {row:?} in {inner:?}"
    );
}

#[test]
fn palette_row_click_opens_current_and_ctrl_click_opens_background() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
    ]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    click_text_action(&mut ui, "Beta");
    assert!(!state.palette_open.get_untracked());
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));

    shortcut(&mut ui, "k");
    click_text_action_with(
        &mut ui,
        "Gamma",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    assert!(!state.palette_open.get_untracked());
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p2"),
        "Ctrl+click leaves the active tab alone"
    );
    assert!(state.tabs.get_untracked().iter().any(|tab| tab.id == "p3"));
    let entries = source.frecency.borrow();
    assert!(
        entries
            .iter()
            .any(|entry| entry.id == "p2" && entry.count == 1)
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.id == "p3" && entry.count == 1)
    );
}

#[test]
fn palette_shift_enter_opens_a_background_tab_and_keeps_the_palette() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("a");
    advance_ui(&mut ui, 200);
    state.palette_selected.set(1);
    ui.update();
    let selected_before = state.palette_selected.get_untracked();
    assert_eq!(state.palette_query.get_untracked(), "a");

    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    assert!(
        state.palette_open.get_untracked(),
        "Shift+Enter keeps the palette open for consecutive opens"
    );
    assert_eq!(state.palette_query.get_untracked(), "a");
    assert_eq!(
        state.palette_selected.get_untracked(),
        selected_before,
        "the highlighted row stays where it was"
    );
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"],
        "Shift+Enter appends a background tab without replacing the current one"
    );
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "the active tab does not move"
    );
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        None,
        "Shift+Enter shows no confirmation notice"
    );
    assert_eq!(focused_node(), state.palette_input.get());

    // The create row also opens in a background tab and keeps the palette.
    state.set_palette_query("Delta");
    ui.update();
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(state.palette_open.get_untracked());
    assert_eq!(state.palette_query.get_untracked(), "Delta");
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 3);
    assert_eq!(tabs[2].title, "Delta");
}

#[test]
fn palette_ctrl_shift_enter_opens_a_foreground_tab_and_closes() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("Beta");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::PRIMARY.with_shift());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"]
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
}

#[test]
fn palette_ctrl_alt_enter_sends_to_the_mru_other_window_and_keeps_the_palette() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
        ("p4", "Delta", "d"),
    ]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p2", "Beta", "page");
    let mut ui2 = mount(state2.clone());
    let state3 = state1.window_opening("p3", "Gamma", "page");
    let mut ui3 = mount(state3.clone());
    for ui in [&mut ui1, &mut ui2, &mut ui3] {
        focus_window(ui, false);
    }
    focus_window(&mut ui3, true);
    focus_window(&mut ui2, true);
    focus_window(&mut ui1, true);
    let _ = anti_webui::core::window::take_opens();

    shortcut(&mut ui1, "k");
    state1.set_palette_query("Delta");
    ui1.update();
    let selected_before = state1.palette_selected.get_untracked();
    press_named(
        &mut ui1,
        NamedKey::Enter,
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        },
    );
    ui1.update();

    assert!(
        state1.palette_open.get_untracked(),
        "sending to an existing window keeps the palette open"
    );
    assert_eq!(state1.palette_query.get_untracked(), "Delta");
    assert_eq!(state1.palette_selected.get_untracked(), selected_before);
    assert_eq!(
        state1.palette_notice.get_untracked().as_deref(),
        None,
        "Ctrl+Alt+Enter shows no confirmation notice"
    );
    assert_eq!(
        state1
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1"],
        "the sending window adds no tab"
    );
    assert_eq!(state1.active_id_untracked().as_deref(), Some("p1"));
    assert_eq!(focused_node(), state1.palette_input.get());
    assert!(
        state2.tabs.get_untracked().iter().any(|tab| tab.id == "p4"),
        "the MRU second window receives the background tab"
    );
    assert_eq!(
        state2.active_id_untracked().as_deref(),
        Some("p2"),
        "the other window's active tab does not move"
    );
    assert!(
        state3.tabs.get_untracked().iter().all(|tab| tab.id != "p4"),
        "a less recently focused window is not chosen"
    );
    assert!(
        anti_webui::core::window::take_opens().is_empty(),
        "no new window is created when another window exists"
    );
}

#[test]
fn palette_ctrl_alt_enter_creates_a_window_when_it_is_the_only_one() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    shortcut(&mut ui, "k");
    state.set_palette_query("Beta");
    ui.update();
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(
        state.palette_open.get_untracked(),
        "creating the only other window keeps the source window's palette open"
    );
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        None,
        "Ctrl+Alt+Enter shows no confirmation notice when it creates a window"
    );
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "a new window is requested");
    assert!(
        state.all_tabs().iter().any(|tab| tab.id == "p2"),
        "the requested window opens the page"
    );
}

#[test]
fn palette_footer_shows_one_hint_line_after_shift_enter_and_keeps_empty_heading_notice() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut_with(&mut ui, "o", Modifiers::PRIMARY.with_shift());
    let text = visible_text();
    assert!(text.contains("見出しがありません"), "{text}");
    assert!(
        text.contains(PALETTE_HINTS),
        "the key hints stay visible with the empty-heading notice: {text}"
    );
    assert_eq!(
        palette_footer_lines(),
        vec!["見出しがありません".to_owned(), PALETTE_HINTS.to_owned()],
        "the empty-heading notice sits above the hints without hiding them"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    shortcut(&mut ui, "k");
    state.set_palette_query("Alpha");
    advance_ui(&mut ui, 200);
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        None,
        "Shift+Enter shows no confirmation notice"
    );
    assert!(state.palette_open.get_untracked());
    assert_eq!(
        palette_footer_lines(),
        vec![PALETTE_HINTS.to_owned()],
        "the footer shows only the key hints on one line"
    );
    let text = visible_text();
    assert!(!text.contains("新しいタブで開きました"), "{text}");
    assert!(text.contains(PALETTE_HINTS), "{text}");
    assert!(text.contains("Ctrl+Alt+Enter 別窓"), "{text}");
}

#[test]
fn palette_footer_shows_one_hint_line_after_ctrl_alt_enter() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    shortcut(&mut ui, "k");
    state.set_palette_query("Beta");
    advance_ui(&mut ui, 200);
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(
        state.palette_open.get_untracked(),
        "Ctrl+Alt+Enter keeps the palette open even when it creates a window"
    );
    assert_eq!(
        state.palette_notice.get_untracked().as_deref(),
        None,
        "Ctrl+Alt+Enter shows no confirmation notice"
    );
    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "a new window opens the page when no other window exists"
    );
    assert_eq!(
        palette_footer_lines(),
        vec![PALETTE_HINTS.to_owned()],
        "the footer shows only the key hints on one line"
    );
    let text = visible_text();
    assert!(!text.contains("別ウィンドウへ送りました"), "{text}");
    assert!(text.contains(PALETTE_HINTS), "{text}");
    assert!(text.contains("Ctrl+Alt+Enter 別窓"), "{text}");
}

#[test]
fn palette_alt_enter_opens_a_new_window_and_closes() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    shortcut(&mut ui, "k");
    state.set_palette_query("Beta");
    ui.update();
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(!state.palette_open.get_untracked());
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1);
    assert!(state.all_tabs().iter().any(|tab| tab.id == "p2"));
}

#[test]
fn palette_toggle_keys_close_and_ignore_repeat() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "k");
    assert!(state.palette_open.get_untracked());
    shortcut_with_repeat(&mut ui, "k", Modifiers::PRIMARY, true);
    assert!(
        state.palette_open.get_untracked(),
        "a repeated Ctrl+K must not close the palette"
    );
    shortcut_with(&mut ui, "k", Modifiers::PRIMARY);
    assert!(
        !state.palette_open.get_untracked(),
        "Ctrl+K toggles the open palette closed"
    );

    shortcut_with(&mut ui, "o", Modifiers::PRIMARY.with_shift());
    assert!(state.palette_open.get_untracked());
    shortcut_with_repeat(&mut ui, "o", Modifiers::PRIMARY.with_shift(), true);
    assert!(
        state.palette_open.get_untracked(),
        "a repeated Ctrl+Shift+O must not close the palette"
    );
    shortcut_with(&mut ui, "o", Modifiers::PRIMARY.with_shift());
    assert!(
        !state.palette_open.get_untracked(),
        "Ctrl+Shift+O toggles the open palette closed"
    );
}

#[test]
fn palette_window_shortcut_hints_execute_while_open() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();

    shortcut(&mut ui, "k");
    shortcut_with(&mut ui, "n", Modifiers::PRIMARY.with_shift());
    assert!(!state.palette_open.get_untracked());
    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "Ctrl+Shift+N opens a new window while the palette is shown"
    );

    shortcut(&mut ui, "k");
    shortcut_with(
        &mut ui,
        "n",
        Modifiers {
            alt: true,
            ..Modifiers::PRIMARY
        },
    );
    assert!(!state.palette_open.get_untracked());
    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "Ctrl+Alt+N detaches the active tab while the palette is shown"
    );
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p2"]
    );
}

#[test]
fn palette_ctrl_d_opens_todays_daily_and_records_frecency() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), false, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    shortcut_with(
        &mut ui,
        "d",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(!state.palette_open.get_untracked());
    let active = state.active_id_untracked().expect("active page");
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-21"
    );
    assert!(
        source
            .frecency
            .borrow()
            .iter()
            .any(|entry| entry.id == active && entry.count == 1)
    );
}

#[test]
fn palette_frecency_updates_counts_and_survives_a_new_state() {
    let source = FakeSource::new(&[("p1", "Alpha", "a"), ("p2", "Beta", "b")]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    click_text_action(&mut ui, "Beta");
    shortcut(&mut ui, "k");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();

    let entries = source.frecency.borrow().clone();
    let entry = entries
        .iter()
        .find(|entry| entry.id == "p2")
        .expect("frecency entry");
    assert_eq!(entry.count, 2);
    assert!(entry.last_open > 0);

    let restored = FolioState::new(source.clone(), true);
    assert_eq!(restored.frecency.get_untracked(), entries);
    restored.open_palette();
    assert_eq!(restored.palette_items.get_untracked()[0].title, "Beta");
    let before = source.frecency.borrow().clone();
    restored.record_frecency("p2");
    assert_eq!(
        *source.frecency.borrow(),
        before,
        "snapshot mode updates memory but not the cache"
    );
    assert_eq!(
        restored
            .frecency
            .get_untracked()
            .iter()
            .find(|entry| entry.id == "p2")
            .expect("entry")
            .count,
        3
    );
}

#[test]
fn date_overlay_shows_today_and_toggles_the_calendar() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    let label = jp_date(today);
    let overlay_colors = || {
        with_doc(|document| {
            let mut label_node = None;
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text == label
                {
                    label_node = Some(id);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            let label_node = label_node.expect("the date label is drawn");
            let root = document.nodes[label_node]
                .parent
                .expect("the date overlay wraps the label");
            let glyph = icons::CALENDAR_MONTH.ch.to_string();
            let mut stack = vec![root];
            let mut icon_node = None;
            while let Some(id) = stack.pop() {
                if matches!(
                    &document.nodes[id].kind,
                    NodeKind::Text(text) if text.text == glyph
                ) {
                    icon_node = Some(id);
                    break;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            let icon_node = icon_node.expect("the calendar icon is drawn");
            (
                document.nodes[root].computed.background,
                document.nodes[icon_node].computed.color,
                document.nodes[label_node].computed.color,
            )
        })
    };

    assert!(visible_text().contains(&label));
    assert_eq!(
        overlay_colors(),
        (SURFACE, TEXT_FAINT, TEXT_MUTED),
        "the closed overlay stays quiet like editor.elyx"
    );
    click_text_action(&mut ui, &label);
    assert!(state.calendar_open.get_untracked());
    assert_eq!(state.calendar_month.get_untracked(), first_of_month(today));
    assert_eq!(focused_node(), state.calendar_overlay.get());
    assert!(visible_text().contains("2026年12月"));
    assert_eq!(
        overlay_colors(),
        (SURFACE_RAISED, ACCENT, TEXT),
        "the open overlay follows calendar.elyx"
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.calendar_open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());
    ui.handle_event(WindowEvent::PointerLeft);
    ui.update();
    assert_eq!(
        overlay_colors(),
        (SURFACE, TEXT_FAINT, TEXT_MUTED),
        "closing the calendar restores the quiet overlay"
    );
}

#[test]
fn calendar_selected_day_today_and_month_label_follow_the_mockup() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("d20", "2026-12-20", "# 2026-12-20\n\n"),
        ("d18", "2026-12-18", "# 2026-12-18\n\n"),
    ]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    click_text_action(&mut ui, &jp_date(today));
    ui.update();

    // (background, number color, weight, dot color, top border width)
    let cell_style = |day: &str| {
        let number = find_text_node(day).expect("the day number is drawn");
        with_doc(|document| {
            let cell = document.nodes[number].parent.expect("the day cell");
            let dot = document.nodes[cell].children[1];
            (
                document.nodes[cell].computed.background,
                document.nodes[number].computed.color,
                document.nodes[number].computed.font_weight,
                document.nodes[dot].computed.background,
                document.nodes[cell].computed.border_top_width,
            )
        })
    };
    let border_color = |day: &str| {
        let number = find_text_node(day).expect("the day number is drawn");
        with_doc(|document| {
            let cell = document.nodes[number].parent.expect("the day cell");
            document.nodes[cell].computed.border_color
        })
    };
    let cell_node = |day: &str| {
        find_text_node(day)
            .and_then(|number| with_doc(|document| document.nodes[number].parent))
            .expect("the day cell")
    };

    assert_eq!(
        cell_style("21"),
        (
            SURFACE_HOVER,
            ACCENT,
            FontWeight::SEMIBOLD,
            Color::TRANSPARENT,
            1.0,
        ),
        "opening the calendar selects today; both the surface-hover fill and today's accent text, SemiBold and outline are present; no daily note means no dot"
    );

    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    ui.update();
    assert_eq!(
        state.calendar_selected.get_untracked(),
        Date::from_calendar_date(2026, Month::December, 20).expect("date")
    );
    assert_eq!(
        cell_style("20"),
        (SURFACE_HOVER, TEXT, FontWeight::NORMAL, TEXT_FAINT, 0.0,),
        "a selected day has the neutral surface-hover fill and text, and keeps the daily-note dot"
    );
    assert_eq!(
        cell_style("21"),
        (
            Color::TRANSPARENT,
            ACCENT,
            FontWeight::SEMIBOLD,
            Color::TRANSPARENT,
            1.0,
        ),
        "today without selection keeps accent text, SemiBold and the outline"
    );
    assert_eq!(
        cell_style("18"),
        (
            Color::TRANSPARENT,
            TEXT_MUTED,
            FontWeight::NORMAL,
            TEXT_FAINT,
            0.0,
        ),
        "a normal day with a daily note only gains the text-faint dot"
    );
    assert_eq!(
        cell_style("19"),
        (
            Color::TRANSPARENT,
            TEXT_MUTED,
            FontWeight::NORMAL,
            Color::TRANSPARENT,
            0.0,
        ),
        "a normal day without a daily note has no dot"
    );

    // Hovering the selected cell must not replace its selection surface.
    let selected = cell_node("20");
    let point = with_doc(|document| {
        let rect = document
            .window_rect(selected)
            .expect("selected cell laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    ui.handle_event(WindowEvent::PointerMoved {
        position: point,
        modifiers: Modifiers::default(),
    });
    ui.update();
    assert_eq!(
        cell_style("20").0,
        SURFACE_HOVER,
        "hovering a selected day keeps the surface-hover selection"
    );

    // Moving the selection onto today keeps both axes: the selected
    // surface and today's accent text/SemiBold/outline.
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    ui.update();
    assert_eq!(state.calendar_selected.get_untracked(), today);
    assert_eq!(
        cell_style("21"),
        (
            SURFACE_HOVER,
            ACCENT,
            FontWeight::SEMIBOLD,
            Color::TRANSPARENT,
            1.0,
        ),
        "today plus selected keeps the surface-hover fill, accent SemiBold text, outline and no daily dot"
    );
    assert_eq!(
        border_color("21"),
        ACCENT,
        "the today outline is drawn in accent"
    );

    let label = find_text_node("2026年12月").expect("the month label is drawn");
    let weight = with_doc(|document| document.nodes[label].computed.font_weight);
    assert_eq!(
        weight,
        FontWeight::SEMIBOLD,
        "the month label stays SemiBold"
    );
    let mut panel = with_doc(|document| document.nodes[label].parent);
    let panel_bg = with_doc(|document| {
        while let Some(node) = panel {
            if document.nodes[node].computed.background == ELEVATED {
                return Some(ELEVATED);
            }
            panel = document.nodes[node].parent;
        }
        None
    });
    assert_eq!(
        panel_bg,
        Some(ELEVATED),
        "the calendar panel uses the elevated surface"
    );
    assert!(
        !visible_text().contains(icons::LOCATE_FIXED.ch),
        "the return button is hidden while showing the current month"
    );
}

#[test]
fn date_overlay_sits_above_the_calendar_scrim_and_hides_behind_other_modals() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    let label = jp_date(today);

    click_text_action(&mut ui, &label);
    ui.update();
    assert!(state.calendar_open.get_untracked());
    let label_node = find_text_node(&label).expect("the date label is drawn");
    with_doc(|document| {
        let mut order = Vec::new();
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            order.push(id);
            stack.extend(document.nodes[id].children.iter().rev().copied());
        }
        let position = |id: NodeId| order.iter().position(|candidate| *candidate == id);
        let calendar = state.calendar_overlay.get().expect("calendar overlay");
        let date_root = document.nodes[label_node]
            .parent
            .expect("date overlay root");
        assert!(
            position(date_root) > position(calendar),
            "the date chip paints above the calendar scrim"
        );
    });

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.calendar_open.get_untracked());

    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
    assert!(
        !visible_text().contains(&label),
        "the palette hides the date chip"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());
    assert!(
        !visible_text().contains(&label),
        "the inspector hides the date chip"
    );
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(
        !visible_text().contains(&label),
        "delete hides the date chip"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
}

#[test]
fn calendar_moves_months_and_opens_a_daily_page_for_the_clicked_day() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), false, today);
    let mut ui = mount(state.clone());
    let label = jp_date(today);
    click_text_action(&mut ui, &label);
    ui.update();

    click_icon_button(&mut ui, &icons::CHEVRON_RIGHT.ch.to_string());
    assert_eq!(
        state.calendar_month.get_untracked(),
        Date::from_calendar_date(2027, Month::January, 1).expect("date")
    );
    assert_eq!(
        state.calendar_selected.get_untracked(),
        Date::from_calendar_date(2027, Month::January, 1).expect("date")
    );
    click_icon_button(&mut ui, &icons::CHEVRON_LEFT.ch.to_string());
    click_icon_button(&mut ui, &icons::CHEVRON_LEFT.ch.to_string());
    assert_eq!(
        state.calendar_month.get_untracked(),
        Date::from_calendar_date(2026, Month::November, 1).expect("date")
    );
    click_icon_button(&mut ui, &icons::LOCATE_FIXED.ch.to_string());
    assert_eq!(state.calendar_month.get_untracked(), first_of_month(today));
    assert_eq!(state.calendar_selected.get_untracked(), today);
    assert!(
        !visible_text().contains(icons::LOCATE_FIXED.ch),
        "returning to the current month hides the button again"
    );

    click_text_action(&mut ui, "15");
    ui.update();
    assert!(!state.calendar_open.get_untracked());
    let active = state.active_id_untracked().expect("active page");
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-15"
    );
    assert_eq!(
        buffer_of(&state, &active).text.get_untracked(),
        "# 2026-12-15\n\n"
    );

    // Clicking the same day again opens the existing page.
    click_text_action(&mut ui, &label);
    ui.update();
    click_text_action(&mut ui, "15");
    ui.update();
    assert_eq!(
        source
            .summaries
            .borrow()
            .iter()
            .filter(|summary| summary.title == "2026-12-15")
            .count(),
        1
    );
}

#[test]
fn calendar_keyboard_moves_the_selection_and_opens_it() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    click_text_action(&mut ui, &jp_date(today));
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        state.calendar_selected.get_untracked(),
        Date::from_calendar_date(2026, Month::December, 22).expect("date")
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.calendar_open.get_untracked());
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-22"
    );
}

#[test]
fn day_start_five_uses_the_previous_day_before_five() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC"), (HARMION_DAY_START, "05:00")]);
    let day22 = Date::from_calendar_date(2026, Month::December, 22).expect("date");
    let day21 = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let before_five = day22.midnight().assume_utc() + time::Duration::minutes(4 * 60 + 59);
    let (state, clock) = state_with_local_now(source.clone(), true, before_five);
    let mut ui = mount(state.clone());
    assert_eq!(
        state.today.get_untracked(),
        day21,
        "04:59 belongs to the previous daily day"
    );
    assert!(visible_text().contains(&jp_date(day21)));
    assert!(!visible_text().contains(&jp_date(day22)));

    clock.set(day22.midnight().assume_utc() + time::Duration::hours(5));
    state.refresh_today();
    ui.update();
    assert_eq!(
        state.today.get_untracked(),
        day22,
        "05:00 starts the new daily day"
    );
    assert!(visible_text().contains(&jp_date(day22)));

    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-22",
        "Ctrl+D opens the 05:00 daily"
    );
    assert_eq!(
        source.workspaces.borrow().get("p1").unwrap().page.title,
        "Alpha"
    );
}

#[test]
fn today_uses_harmion_timezone_and_day_start_and_updates_immediately() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    source.seed_settings(&[
        (HARMION_TIMEZONE, "Asia/Tokyo"),
        (HARMION_DAY_START, "04:30"),
    ]);
    let day22 = Date::from_calendar_date(2026, Month::December, 22).expect("date");
    let day21 = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    // 2026-12-21 20:00 UTC is 2026-12-22 05:00 in Asia/Tokyo, after 04:30.
    let instant = day21.midnight().assume_utc() + time::Duration::hours(20);
    let (state, _) = state_with_local_now(source.clone(), true, instant);
    assert_eq!(state.today.get_untracked(), day22);

    state
        .update_setting(HARMION_TIMEZONE, Some("UTC"))
        .expect("switch to UTC");
    assert_eq!(
        state.today.get_untracked(),
        day21,
        "changing the time zone re-evaluates today immediately"
    );
    assert_eq!(source.settings.borrow().timezone.as_deref(), Some("UTC"));
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(HARMION_TIMEZONE.to_owned(), Some("UTC".to_owned()))])
    );
}

#[test]
fn settings_day_start_saves_immediately_and_updates_the_date_button() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC")]);
    let day22 = Date::from_calendar_date(2026, Month::December, 22).expect("date");
    let day21 = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let before_five = day22.midnight().assume_utc() + time::Duration::minutes(4 * 60 + 59);
    let (state, _) = state_with_local_now(source.clone(), true, before_five);
    let mut ui = mount(state.clone());
    assert_eq!(state.today.get_untracked(), day22);

    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let text = visible_text();
    assert!(
        text.contains("タイムゾーン") && text.contains("デイリーの開始時刻"),
        "the settings modal shows the time fields: {text}"
    );
    let input = state
        .settings
        .day_start_input
        .get()
        .expect("day start input");
    click_node(&mut ui, input);
    type_text(&mut ui, "05:00");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(
        source.settings.borrow().day_start,
        Some(harmion_wiki_core::harmion_settings::DayStart { hour: 5, minute: 0 })
    );
    assert_eq!(
        source.settings_updates(),
        vec![vec![(
            HARMION_DAY_START.to_owned(),
            Some("05:00".to_owned())
        )]],
        "only the changed key is sent"
    );
    assert_eq!(
        state.today.get_untracked(),
        day21,
        "saving 05:00 immediately re-evaluates the daily date"
    );
    assert!(state.settings.open.get_untracked(), "the modal stays open");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    let label = jp_date(day21);
    assert!(
        visible_text().contains(&label),
        "the lower-left date button shows the shifted day: {}",
        visible_text()
    );
    assert!(!visible_text().contains(&jp_date(day22)));
}

#[test]
fn ctrl_d_opens_or_creates_todays_daily() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("active page");
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-21"
    );
    assert_eq!(
        buffer_of(&state, &active).text.get_untracked(),
        "# 2026-12-21\n\n"
    );
    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(
        source
            .summaries
            .borrow()
            .iter()
            .filter(|summary| summary.title == "2026-12-21")
            .count(),
        1
    );
}

#[test]
fn ctrl_d_expands_the_configured_daily_template_and_writes_attributes() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    source.seed_page(
        "tpl1",
        "Daily",
        "---\nuser.status: active\n---\n# {today}\n\n{yesterday} / {title} / {today|%a}\n",
        &["wiki", "template"],
        &[],
    );
    source.seed_settings(&[(FOLIO_DAILY_TEMPLATE, "tpl1")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();

    let active = state.active_id_untracked().expect("active page");
    let content = source
        .workspaces
        .borrow()
        .get(&active)
        .expect("created page")
        .page
        .clone();
    assert_eq!(content.title, "2026-12-21");
    assert_eq!(
        content.body,
        "# 2026-12-21\n\n2026-12-20 / 2026-12-21 / Mon\n"
    );
    let attribute = |namespace: &str, key: &str| {
        content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == namespace && attribute.key == key)
            .map(|attribute| attribute.value.clone())
    };
    assert_eq!(attribute("wiki", "period"), Some(json!("daily")));
    assert_eq!(attribute("wiki", "date"), Some(json!("2026-12-21")));
    assert_eq!(attribute("wiki", "template"), Some(json!("tpl1")));
    assert_eq!(attribute("user", "status"), Some(json!("active")));

    // A second open reuses the attributed daily and never duplicates it.
    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some(active.as_str())
    );
    assert_eq!(
        source
            .summaries
            .borrow()
            .iter()
            .filter(|summary| summary.title == "2026-12-21")
            .count(),
        1
    );
    let summary_attributes = source
        .summaries
        .borrow()
        .iter()
        .find(|summary| summary.id == active)
        .expect("summary")
        .attributes
        .clone();
    assert_eq!(summary_attributes, content.attributes);
}

#[test]
fn daily_template_missing_or_invalid_falls_back_to_the_default_body() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    source.seed_settings(&[(FOLIO_DAILY_TEMPLATE, "missing")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("active page");
    let content = source
        .workspaces
        .borrow()
        .get(&active)
        .expect("created page")
        .page
        .clone();
    assert_eq!(content.body, "# 2026-12-21\n\n");
    assert!(content.attributes.iter().any(|attribute| {
        attribute.namespace == "wiki"
            && attribute.key == "date"
            && attribute.value == json!("2026-12-21")
    }));
    assert!(
        !content
            .attributes
            .iter()
            .any(|attribute| { attribute.namespace == "wiki" && attribute.key == "template" })
    );

    let invalid_source = FakeSource::new(&[("p1", "Alpha", "a")]);
    invalid_source.seed_page(
        "tpl-bad",
        "Bad",
        "# {today|%Q}\n",
        &["wiki", "template"],
        &[],
    );
    invalid_source.seed_settings(&[(FOLIO_DAILY_TEMPLATE, "tpl-bad")]);
    let (state, _) = state_with_today(invalid_source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("active page");
    let content = invalid_source
        .workspaces
        .borrow()
        .get(&active)
        .expect("created page")
        .page
        .clone();
    assert_eq!(content.body, "# 2026-12-21\n\n");
    assert!(content.attributes.iter().any(|attribute| {
        attribute.namespace == "wiki"
            && attribute.key == "template"
            && attribute.value == json!("tpl-bad")
    }));
}

#[test]
fn daily_lookup_prefers_attributes_and_reuses_a_legacy_iso_title() {
    let source = FakeSource::new(&[]);
    source.seed_page(
        "d-other",
        "Today",
        "existing",
        &["wiki"],
        &[("wiki", "period", "daily"), ("wiki", "date", "2026-12-21")],
    );
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("d-other"));
    assert_eq!(source.workspaces.borrow().len(), 1);

    let legacy = FakeSource::new(&[("d-title", "2026-12-21", "legacy body")]);
    let (state, _) = state_with_today(legacy.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("d-title"));
    assert_eq!(legacy.workspaces.borrow().len(), 1);

    // A daily attributed to another day is not reopened by a matching title.
    let other_day = FakeSource::new(&[]);
    other_day.seed_page(
        "d-yesterday",
        "2026-12-21",
        "wrong day",
        &["wiki"],
        &[("wiki", "period", "daily"), ("wiki", "date", "2026-12-20")],
    );
    let (state, _) = state_with_today(other_day.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("created page");
    assert_ne!(active, "d-yesterday");
    assert_eq!(
        other_day
            .workspaces
            .borrow()
            .get(&active)
            .expect("created")
            .page
            .title,
        "2026-12-21"
    );
}

#[test]
fn query_embed_expands_from_summaries_and_keeps_source_editable() {
    let source = FakeSource::new(&[(
        "p1",
        "Host",
        "intro\n\n!{{ kind=wiki, user.topic = topic }}\n\nafter\n",
    )]);
    source.seed_page(
        "p2",
        "Beta",
        "body beta",
        &["wiki"],
        &[("user", "topic", "topic")],
    );
    source.seed_page(
        "p3",
        "Alpha",
        "body alpha",
        &["wiki"],
        &[("user", "topic", "topic")],
    );
    source.seed_page(
        "p4",
        "Gamma",
        "body gamma",
        &["wiki"],
        &[("user", "topic", "other")],
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p1", "Host", "page", false);
    ui.update();
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    let texts = visible_text();
    assert!(texts.contains("Alpha"), "{texts}");
    assert!(texts.contains("body alpha"), "{texts}");
    assert!(texts.contains("Beta"), "{texts}");
    assert!(texts.contains("body beta"), "{texts}");
    assert!(!texts.contains("body gamma"), "{texts}");
    let calls = source.workspace_calls.get();
    assert!(
        calls <= 4,
        "the host and only the matches were read: {calls}"
    );

    // Caret inside the query line shows the editable source instead.
    let offset = buffer.text.get_untracked().find("!{{").expect("query line");
    buffer.editor.select(offset, offset);
    ui.update();
    let texts = visible_text();
    assert!(
        texts.contains("!{{ kind=wiki, user.topic = topic }}"),
        "{texts}"
    );
    assert!(!texts.contains("body alpha"), "{texts}");

    // Leaving the line re-expands the cached collection without another read.
    buffer.editor.select(0, 0);
    ui.update();
    assert!(visible_text().contains("body alpha"));
    assert_eq!(source.workspace_calls.get(), calls);
}

#[test]
fn query_embed_excludes_its_host_and_does_not_recurse_through_items() {
    let source = FakeSource::new(&[]);
    source.seed_page(
        "p1",
        "HostTitle",
        "intro\n\n!{{ kind=wiki, user.topic = foo }}\n",
        &["wiki"],
        &[("user", "topic", "foo")],
    );
    source.seed_page(
        "p2",
        "Two",
        "body two\n\n!{{ kind=wiki, user.topic = foo }}\n",
        &["wiki"],
        &[("user", "topic", "foo")],
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p1", "HostTitle", "page", false);
    ui.update();
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    let texts = visible_text();
    assert!(texts.contains("Two"), "{texts}");
    assert!(texts.contains("body two"), "{texts}");
    let key = embed_cache_key(&EmbedRef::Query {
        text: "kind=wiki, user.topic = foo".to_owned(),
    });
    let embeds = buffer.embeds.get_untracked();
    let EmbedState::Collection(collection) = &embeds.get(&key).expect("query cache").state else {
        panic!("expected a resolved collection: {:?}", embeds.get(&key));
    };
    assert_eq!(
        collection
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["p2"],
        "the query host is not its own result"
    );
}

#[test]
fn daily_template_query_expands_after_generation() {
    let source = FakeSource::new(&[]);
    source.seed_page(
        "tpl1",
        "Daily",
        "# {today}\n\n!{{ kind=wiki, wiki.daily-ext-date = {today} }}\n",
        &["wiki", "template"],
        &[],
    );
    source.seed_settings(&[(FOLIO_DAILY_TEMPLATE, "tpl1")]);
    source.seed_page(
        "n1",
        "Note A",
        "alpha body",
        &["wiki"],
        &[("wiki", "daily-ext-date", "2026-12-21")],
    );
    source.seed_page(
        "n2",
        "Note B",
        "beta body",
        &["wiki"],
        &[("wiki", "daily-ext-date", "2026-12-21")],
    );
    source.seed_page(
        "n3",
        "Note C",
        "gamma body",
        &["wiki"],
        &[("wiki", "daily-ext-date", "2026-12-20")],
    );
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("created daily");
    let buffer = buffer_of(&state, &active);
    assert_eq!(
        buffer.text.get_untracked(),
        "# 2026-12-21\n\n!{{ kind=wiki, wiki.daily-ext-date = 2026-12-21 }}\n"
    );
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    let texts = visible_text();
    assert!(texts.contains("Note A"), "{texts}");
    assert!(texts.contains("alpha body"), "{texts}");
    assert!(texts.contains("Note B"), "{texts}");
    assert!(texts.contains("beta body"), "{texts}");
    assert!(!texts.contains("gamma body"), "{texts}");
}

#[test]
fn calendar_dot_uses_daily_attributes_and_keeps_title_only_pages() {
    let source = FakeSource::new(&[("d-title", "2026-12-20", "# 2026-12-20\n\n")]);
    source.seed_page(
        "d-attr",
        "Different title",
        "body",
        &["wiki"],
        &[("wiki", "period", "daily"), ("wiki", "date", "2026-12-19")],
    );
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    click_text_action(&mut ui, &jp_date(today));
    ui.update();
    let dot_color = |day: &str| {
        let number = find_text_node(day).expect("day number");
        with_doc(|document| {
            let cell = document.nodes[number].parent.expect("cell");
            let dot = document.nodes[cell].children[1];
            document.nodes[dot].computed.background
        })
    };
    assert_eq!(dot_color("19"), TEXT_FAINT, "attribute-dated daily");
    assert_eq!(dot_color("20"), TEXT_FAINT, "legacy ISO title daily");
    assert_eq!(dot_color("18"), Color::TRANSPARENT);
}

#[test]
fn modals_keep_tab_focus_inside_and_away_from_the_editor() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    let editor = buffer_of(&state, "p1").host;

    shortcut(&mut ui, "k");
    assert_eq!(focused_node(), state.palette_input.get());
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(
        focused_node(),
        state.palette_input.get(),
        "Tab stays on the palette input"
    );
    press_named(
        &mut ui,
        NamedKey::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        focused_node(),
        state.palette_input.get(),
        "Shift+Tab stays on the palette input"
    );
    type_text(&mut ui, "A");
    assert_eq!(state.palette_query.get_untracked(), "A");
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "body",
        "the body behind the palette is not edited"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    click_text_action(&mut ui, &jp_date(today));
    ui.update();
    assert_eq!(focused_node(), state.calendar_overlay.get());
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    press_named(
        &mut ui,
        NamedKey::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        focused_node(),
        state.calendar_overlay.get(),
        "Tab stays on the calendar overlay"
    );
    assert_ne!(focused_node(), editor.get());
    type_text(&mut ui, "X");
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "body",
        "the body behind the calendar is not edited"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
}

#[test]
fn palette_panel_click_restores_input_focus_and_space_does_not_close() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    let input = state.palette_input.get().expect("palette input");
    let (panel, overlay) = with_doc(|document| {
        let panel = document
            .ancestors(input)
            .into_iter()
            .find(|id| {
                document.nodes[*id].computed.background == ELEVATED
                    && document
                        .window_rect(*id)
                        .is_some_and(|rect| rect.height > 56)
            })
            .expect("palette panel");
        let overlay = document.nodes[panel].parent.expect("palette overlay");
        (panel, overlay)
    });
    let (overlay_rect, panel_rect) = with_doc(|document| {
        (
            document.window_rect(overlay).expect("overlay laid out"),
            document.window_rect(panel).expect("panel laid out"),
        )
    });
    assert_eq!(
        overlay_rect.y, 0,
        "the scrim covers the top bar and blocks its controls"
    );
    assert_eq!(overlay_rect.height, 900);
    assert_eq!(
        panel_rect.y,
        Scale(100).px(160.0_f32),
        "the panel sits at the mock's top offset, not below the top bar"
    );
    let point = PointF::new(
        panel_rect.x as f32 + 4.0,
        panel_rect.y as f32 + panel_rect.height as f32 - 4.0,
    );
    click_point(&mut ui, point);
    assert!(state.palette_open.get_untracked());
    assert_eq!(
        focused_node(),
        Some(input),
        "clicking the panel margin returns focus to the input"
    );
    type_text(&mut ui, "a b");
    assert_eq!(state.palette_query.get_untracked(), "a b");
    assert!(
        state.palette_open.get_untracked(),
        "Space while typing does not close the palette"
    );

    with_doc(|document| document.pending_focus = Some(Some(overlay)));
    ui.update();
    assert_eq!(focused_node(), Some(overlay));
    press_named(&mut ui, NamedKey::Space, Modifiers::default());
    assert!(
        state.palette_open.get_untracked(),
        "Space on the scrim does not activate its close click"
    );
}

#[test]
fn heading_jump_uses_the_edited_outline() {
    let source = FakeSource::new(&[("p1", "Page", "# Top\n\n## Old\n")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let edited = "# Top\n\n## New\n\n### Added\n";
    buffer.text.set(edited.to_owned());
    state.on_buffer_change("p1", edited);
    ui.update();

    shortcut_with(
        &mut ui,
        "o",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert!(state.palette_open.get_untracked());
    let items = state.palette_items.get_untracked();
    assert_eq!(
        items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Top", "New", "Added"]
    );
    let lines: Vec<usize> = items
        .iter()
        .filter_map(|item| match item.action {
            PaletteAction::Heading { line, .. } => Some(line),
            _ => None,
        })
        .collect();
    assert_eq!(lines, vec![1, 3, 5]);
    assert!(
        items.iter().all(|item| item.title != "Old"),
        "the removed heading is gone"
    );
}

#[test]
fn heading_jump_scrolls_to_the_heading_line() {
    let mut body = String::new();
    for index in 0..100 {
        body.push_str(&format!("line {index}\n"));
    }
    body.push_str("## Target\n");
    for index in 0..200 {
        body.push_str(&format!("after {index}\n"));
    }
    let target_line = harmion_wiki_core::outline(&body)
        .into_iter()
        .find(|item| item.title == "Target")
        .expect("target heading")
        .line;
    let source = FakeSource::new(&[("p1", "Page", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    for _ in 0..4 {
        ui.update();
    }
    state.jump_to_heading(target_line);
    for _ in 0..4 {
        ui.update();
    }
    let buffer = buffer_of(&state, "p1");
    let expected = line_start_offset(&body, target_line);
    assert_eq!(
        buffer.editor.with(|editor| editor.selection_range()),
        Some((expected, expected))
    );

    // The shell's editor is auto-height inside the scrolling document row,
    // so check the 0-based target against a fixed-height editor directly.
    let editor = editor_ref();
    let text = body.clone();
    let mut ui = Ui::new(move || {
        text_editor()
            .text(text)
            .editor_ref(editor)
            .w(500.0_f32)
            .h(300.0_f32)
            .overflow_y_scroll()
    });
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(100),
    });
    ui.handle_event(WindowEvent::Focused(true));
    ui.update();
    editor.scroll_to_line(heading_scroll_line(target_line));
    for _ in 0..3 {
        ui.update();
    }
    let top = editor.top_line().expect("editor is laid out");
    assert!(
        (top - (target_line - 1) as f64).abs() < 1.0,
        "the target heading is at the top: expected {}, got {top}",
        target_line - 1
    );
}

#[test]
fn palette_search_is_debounced_until_the_latest_query() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    type_text(&mut ui, "abc");
    assert!(
        source.search_calls.borrow().is_empty(),
        "typing does not call the search RPC synchronously"
    );
    advance_ui(&mut ui, 200);
    assert_eq!(source.search_calls.borrow().as_slice(), &["abc".to_owned()]);

    type_text(&mut ui, "d");
    advance_ui(&mut ui, 200);
    assert_eq!(
        source.search_calls.borrow().as_slice(),
        &["abc".to_owned(), "abcd".to_owned()],
        "only the latest query is searched after the debounce"
    );
}

#[test]
fn palette_empty_list_is_capped_in_frecency_order() {
    let pages: Vec<(String, String, String)> = (0..30)
        .map(|index| {
            (
                format!("p{index}"),
                format!("Page {index}"),
                format!("body {index}"),
            )
        })
        .collect();
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let now = unix_now();
    *source.frecency.borrow_mut() = vec![
        FrecencyEntry {
            id: "p29".to_owned(),
            count: 100,
            last_open: now,
        },
        FrecencyEntry {
            id: "p28".to_owned(),
            count: 50,
            last_open: now,
        },
    ];
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    let items = state.palette_items.get_untracked();
    assert_eq!(items[0].title, "Page 29");
    assert_eq!(items[1].title, "Page 28");
    let pages = items
        .iter()
        .filter(|item| matches!(item.action, PaletteAction::Page { .. }))
        .count();
    assert_eq!(pages, PALETTE_EMPTY_LIMIT);
    assert_eq!(items.len(), PALETTE_EMPTY_LIMIT + 1);
    assert!(matches!(
        items.last().expect("daily row").action,
        PaletteAction::Daily { .. }
    ));
}

#[test]
fn palette_empty_list_hides_the_daily_row_when_today_is_already_listed() {
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let iso = iso_date(today);
    let source = FakeSource::new(&[
        ("p1", iso.as_str(), "today's daily"),
        ("p2", "Other", "other"),
    ]);
    let (state, _) = state_with_today(source, true, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    let items = state.palette_items.get_untracked();
    assert_eq!(
        items.iter().filter(|item| item.title == iso).count(),
        1,
        "the date is listed once, not twice"
    );
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Daily { .. }))
    );
}

#[test]
fn palette_search_failure_still_lists_and_opens_the_exact_page() {
    let source = FakeSource::new(&[("p1", "Home", "h"), ("p2", "Alpha", "a")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    source.fail_search.set(true);
    state.set_palette_query("Alpha");
    advance_ui(&mut ui, 200);
    let items = state.palette_items.get_untracked();
    assert_eq!(items[0].title, "Alpha");
    assert!(matches!(
        &items[0].action,
        PaletteAction::Page { id, .. } if id == "p2"
    ));
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::Create { .. })),
        "an exact page suppresses the create row even when search fails"
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
}

#[test]
fn a_palette_body_hit_scrolls_to_the_first_match_and_highlights_it_briefly() {
    let mut body = String::new();
    for index in 0..60 {
        body.push_str(&format!("# H{index}\n"));
    }
    body.push_str("needle target\n");
    for index in 0..5 {
        body.push_str(&format!("tail {index}\n"));
    }
    let source = FakeSource::new(&[("p1", "Start", "short"), ("p2", "Body Page", &body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "k");
    type_text(&mut ui, "needle");
    advance_ui(&mut ui, 200);
    let items = state.palette_items.get_untracked();
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Page {
                id,
                search: Some(query),
                ..
            } if id == "p2" && query == "needle"
        )),
        "the body hit carries its query: {:?}",
        items.iter().map(|item| &item.title).collect::<Vec<_>>()
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    for _ in 0..4 {
        ui.update();
    }
    advance_ui(&mut ui, 10);

    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
    let buffer = buffer_of(&state, "p2");
    let (_, _, view) = state.active_view().expect("the opened page view");
    let top = view.scroll.scroll_offset().y;
    assert!(
        top > 0.0,
        "the first body hit is scrolled into view instead of the page top: {top}"
    );
    let start = body.find("needle").expect("the match");
    let range = start..start + "needle".len();
    assert_eq!(
        buffer.editor.with(|editor| editor.selection_range()),
        Some((start, start)),
        "the caret lands on the first body hit"
    );
    let highlights = state.find.highlights.get_untracked();
    assert_eq!(highlights.matches, vec![range.clone()]);
    assert_eq!(highlights.active, Some(range));

    advance_ui(&mut ui, 1_300);
    assert!(
        state.find.highlights.get_untracked().active.is_none(),
        "the transient highlight clears after its moment"
    );
}

#[test]
fn creation_failure_uses_context_neutral_copy() {
    let source = FakeSource::new(&[("p1", "Home", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    source.fail_create.set(true);

    shortcut(&mut ui, "k");
    type_text(&mut ui, "新規");
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(
        state.new_page_error.get_untracked().as_deref(),
        Some("作成できません")
    );

    shortcut(&mut ui, "k");
    state.set_palette_query("設定");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(state.settings.open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(
        state.new_page_error.get_untracked().as_deref(),
        Some("作成できません")
    );

    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(
        state.new_page_error.get_untracked().as_deref(),
        Some("作成できません")
    );
}

#[test]
fn daily_frecency_is_recorded_for_ctrl_d_and_calendar() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source.clone(), false, today);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "d");
    ui.update();
    let active = state.active_id_untracked().expect("active page");
    assert!(
        source
            .frecency
            .borrow()
            .iter()
            .any(|entry| entry.id == active && entry.count == 1),
        "Ctrl+D records the opened daily"
    );

    click_text_action(&mut ui, &jp_date(today));
    ui.update();
    click_text_action(&mut ui, "15");
    ui.update();
    let active = state.active_id_untracked().expect("active page");
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-15"
    );
    assert!(
        source
            .frecency
            .borrow()
            .iter()
            .any(|entry| entry.id == active && entry.count == 1),
        "the calendar day records the opened daily"
    );
}

#[test]
fn today_rolls_over_for_ctrl_d_palette_and_calendar() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let day1 = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, clock) = state_with_today(source, false, day1);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains(&jp_date(day1)));

    let day2 = Date::from_calendar_date(2026, Month::December, 22).expect("date");
    clock.set(day2);
    shortcut(&mut ui, "d");
    ui.update();
    assert_eq!(
        state.tabs.get_untracked()[state.active_index()].title,
        "2026-12-22"
    );
    assert!(visible_text().contains(&jp_date(day2)));

    let day3 = Date::from_calendar_date(2026, Month::December, 23).expect("date");
    clock.set(day3);
    shortcut(&mut ui, "k");
    let items = state.palette_items.get_untracked();
    let daily = items.last().expect("daily row");
    assert_eq!(daily.title, "2026-12-23");
    assert!(matches!(daily.action, PaletteAction::Daily { .. }));
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    let day4 = Date::from_calendar_date(2026, Month::December, 24).expect("date");
    clock.set(day4);
    click_text_action(&mut ui, &jp_date(day3));
    ui.update();
    assert!(state.calendar_open.get_untracked());
    assert_eq!(state.calendar_month.get_untracked(), first_of_month(day4));
    assert_eq!(state.calendar_selected.get_untracked(), day4);
    assert!(visible_text().contains(&jp_date(day4)));
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
}

#[test]
fn midnight_timer_refreshes_today_without_an_interaction() {
    let source = FakeSource::new(&[("p1", "Alpha", "a")]);
    let day1 = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, clock) = state_with_today(source, true, day1);
    let mut ui = mount(state.clone());
    let day2 = Date::from_calendar_date(2026, Month::December, 22).expect("date");
    clock.set(day2);
    advance_ui(&mut ui, 2 * 24 * 60 * 60 * 1000);
    assert_eq!(state.today.get_untracked(), day2);
    assert!(visible_text().contains(&jp_date(day2)));
}

#[test]
fn modal_scrims_block_the_top_bar_and_behind_keys() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body"), ("p2", "Beta", "beta body")]);
    let today = Date::from_calendar_date(2026, Month::December, 21).expect("date");
    let (state, _) = state_with_today(source, true, today);
    state.open("p2", "Beta", "page", true);
    let mut ui = mount(state.clone());
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    let beta_point = with_doc(|document| {
        let mut stack = vec![document.root.expect("root")];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == "Beta"
                && let Some(rect) = document.window_rect(id)
                && rect.y < 40
            {
                return PointF::new(
                    rect.x as f32 + rect.width as f32 / 2.0,
                    rect.y as f32 + rect.height as f32 / 2.0,
                );
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        panic!("the top bar tab is drawn");
    });

    shortcut(&mut ui, "k");
    click_point(&mut ui, beta_point);
    assert!(
        !state.palette_open.get_untracked(),
        "the scrim click dismisses the palette"
    );
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "the top bar tab behind the palette cannot be clicked"
    );

    shortcut(&mut ui, "k");
    buffer_of(&state, "p1").host.focus();
    ui.update();
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    press_named(&mut ui, NamedKey::Space, Modifiers::default());
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "alpha body",
        "Enter and Space do not reach the editor behind the palette"
    );
    assert!(state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    click_text_action(&mut ui, &jp_date(today));
    ui.update();
    assert!(state.calendar_open.get_untracked());
    let calendar_overlay = state.calendar_overlay.get().expect("calendar overlay");
    let calendar_rect = with_doc(|document| {
        document
            .window_rect(calendar_overlay)
            .expect("calendar laid out")
    });
    assert_eq!(calendar_rect.y, 0, "the calendar scrim covers the top bar");
    click_point(&mut ui, beta_point);
    assert!(!state.calendar_open.get_untracked());
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "the top bar tab behind the calendar cannot be clicked"
    );
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "alpha body");
}

#[test]
fn palette_selection_survives_debounced_results_for_the_same_query() {
    let source = FakeSource::new(&[("p1", "設定", "settings body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("設定");
    ui.update();
    assert_eq!(state.palette_items.get_untracked().len(), 2);
    assert_eq!(state.palette_selected.get_untracked(), 0);
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.palette_selected.get_untracked(), 1);
    advance_ui(&mut ui, 200);
    assert_eq!(
        state.palette_selected.get_untracked(),
        1,
        "the debounced results keep the highlighted row"
    );
    state.palette_selected.set(5);
    state.refresh_palette();
    assert_eq!(
        state.palette_selected.get_untracked(),
        1,
        "an out-of-range highlight clamps to the last row"
    );
}
#[test]
fn an_interpreter_embed_shows_the_provider_display_and_decoration_does_not_call_it() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    source.set_provider_result("wiki/links", "# Links\n\n- [[Two]]", "text/markdown");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    let calls = source.provider_calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].provider, "wiki/links");
    assert_eq!(calls[0].input, json!({"id": "p1"}));
    assert!(!calls[0].no_cache);
    assert_invocation_id(&calls[0].invocation_id);
    drop(calls);
    let text = visible_text();
    assert!(text.contains("Links"), "{text}");
    assert!(text.contains("Two"), "{text}");
    assert!(
        text.contains("wiki"),
        "the provider name is on the cap: {text}"
    );
    assert!(
        text.contains("links"),
        "the provider kind is on the cap: {text}"
    );

    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    for caret in 0..3 {
        buffer.editor.select(caret, caret);
        ui.update();
    }
    buffer.redecorate_all();
    ui.update();
    assert_eq!(
        source.provider_calls.borrow().len(),
        1,
        "decorating again must not call the provider"
    );
}

#[test]
fn an_interpreter_error_and_unavailable_provider_show_a_quiet_line_with_only_rerun() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/nope()]\n")]);
    source.fail_provider(InterpreterCallError::Provider {
        code: "not_found".to_owned(),
        message: "unknown Wiki provider \"wiki/nope\"".to_owned(),
    });
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("実行できませんでした"), "{text}");
    assert!(text.contains("wiki"), "{text}");
    assert!(
        text.contains("nope"),
        "the provider kind is split like the success cap: {text}"
    );
    assert!(
        text.contains("not_found"),
        "the error code is shown: {text}"
    );
    assert!(
        text.contains("unknown Wiki provider"),
        "the provider's short message is shown: {text}"
    );
    assert!(text.contains(&icons::REFRESH.ch.to_string()), "{text}");
    assert!(
        !text.contains(&icons::MORE_HORIZ.ch.to_string()),
        "an error line offers only rerun: {text}"
    );
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(node) = &document.nodes[id].kind
                && (node.text.contains("unknown Wiki provider")
                    || node.text.contains("実行できませんでした"))
            {
                let color = document.nodes[id].computed.color;
                assert_ne!(color, DANGER, "the error uses no danger color");
                assert!(
                    color == TEXT_MUTED || color == TEXT_FAINT,
                    "the error detail stays quiet: {color:?}"
                );
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
    });
    assert_eq!(source.provider_calls.borrow().len(), 1);
    ui.update();

    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    source.fail_provider(InterpreterCallError::Unavailable {
        code: Some(503),
        contract_code: "interpreter_unavailable".to_owned(),
        message: "not connected".to_owned(),
        transport: false,
    });
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("未接続"), "{text}");
    assert!(text.contains("wiki"), "{text}");
    assert!(text.contains("links"), "{text}");
    assert!(text.contains(&icons::REFRESH.ch.to_string()), "{text}");
    assert!(
        !text.contains(&icons::MORE_HORIZ.ch.to_string()),
        "an unavailable line offers only rerun: {text}"
    );
    ui.update();
}

#[test]
fn rerunning_an_interpreter_calls_the_provider_again_and_updates_the_display() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/outline()]\n")]);
    source.set_provider_result("wiki/outline", "old outline", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("old outline"), "{}", visible_text());
    assert_eq!(source.provider_calls.borrow().len(), 1);

    source.set_provider_result("wiki/outline", "new outline", "text/plain");
    click_icon_button(&mut ui, &icons::REFRESH.ch.to_string());
    ui.update();

    assert_eq!(
        source.provider_calls.borrow().len(),
        2,
        "the rerun icon calls the provider again"
    );
    assert!(
        !source.provider_calls.borrow()[0].no_cache,
        "the first call uses the provider cache"
    );
    assert!(
        source.provider_calls.borrow()[1].no_cache,
        "an explicit rerun passes no_cache: true"
    );
    let text = visible_text();
    assert!(text.contains("new outline"), "{text}");
    assert!(!text.contains("old outline"), "{text}");
}

#[test]
fn editing_the_host_body_waits_for_the_save_to_re_run_its_interpreter_and_cache_keys_include_args()
{
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links(limit: 2)]\n")]);
    source.set_provider_result("wiki/links", "result", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let calls = source.provider_calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].provider, "wiki/links");
    assert_eq!(calls[0].input, json!({"id": "p1", "limit": 2}));
    drop(calls);
    let buffer = buffer_of(&state, "p1");
    let body = buffer.text.get_untracked();
    let edited = format!("{body}more\n");
    buffer.text.set(edited.clone());
    state.on_buffer_change("p1", &edited);
    ui.update();
    assert_eq!(
        source.provider_calls.borrow().len(),
        1,
        "typing in the host body must not call the provider on every keystroke"
    );

    advance_ui(&mut ui, AUTOSAVE_DELAY_MS);
    assert_eq!(
        source.provider_calls.borrow().len(),
        2,
        "the save changes the page revision and re-runs the provider"
    );
    assert_eq!(
        source.provider_calls.borrow()[1].input,
        json!({"id": "p1", "limit": 2})
    );

    let first = EmbedRef::Interpreter {
        provider: "wiki/links".to_owned(),
        args: "limit: 2".to_owned(),
    };
    let second = EmbedRef::Interpreter {
        provider: "wiki/links".to_owned(),
        args: "limit: 3".to_owned(),
    };
    assert_ne!(
        embed_cache_key(&first),
        embed_cache_key(&second),
        "the cache key includes the provider and its args"
    );
    let keys = buffer.embeds.get_untracked();
    assert!(keys.contains_key(&embed_cache_key(&first)));
}

#[test]
fn interpreter_displays_render_text_markdown_and_images_in_order() {
    use base64::Engine as _;

    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAEElEQVR4nGP4z8AARww4OQD1MQv1NXv7ggAAAABJRU5ErkJggg==")
        .expect("fixture png");
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![demo/mixed()]\n\n![demo/data()]\n")]);
    source.set_provider_displays(
        "demo/mixed",
        vec![
            InterpreterDisplay::Text {
                media_type: "text/plain".to_owned(),
                text: "plain text".to_owned(),
            },
            InterpreterDisplay::Text {
                media_type: "text/markdown".to_owned(),
                text: "# heading\n\n- item".to_owned(),
            },
            InterpreterDisplay::Image {
                media_type: "image/png".to_owned(),
                bytes: Arc::from(png.into_boxed_slice()),
                alt: Some("graph".to_owned()),
            },
        ],
        json!({"pages": []}),
        true,
        Some("w1".to_owned()),
    );
    source.set_provider_displays("demo/data", Vec::new(), json!({"answer": 42}), false, None);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("plain text"), "{text}");
    assert!(text.contains("heading"), "{text}");
    assert!(text.contains("item"), "{text}");
    assert!(
        text.contains("\"answer\": 42"),
        "empty displays fall back to the pretty data JSON: {text}"
    );
    assert!(text.contains("一部"), "partial is marked: {text}");
    assert!(text.contains("w1"), "the watermark is shown: {text}");
    let images = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        let mut count = 0;
        while let Some(id) = stack.pop() {
            if matches!(document.nodes[id].kind, NodeKind::Image(_)) {
                count += 1;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        count
    });
    assert!(images >= 1, "the base64 image is drawn");
    ui.update();
}

#[test]
fn interpreter_data_is_only_pretty_printed_for_the_empty_displays_fallback() {
    let with_displays = interpreter_embed_state(Ok(InterpreterCallResult {
        invocation_id: "a".repeat(64),
        provider_id: "ab".repeat(32),
        manifest_digest: "cd".repeat(32),
        data: json!({"answer": 42}),
        displays: vec![InterpreterDisplay::Text {
            media_type: "text/plain".to_owned(),
            text: "shown".to_owned(),
        }],
        partial: false,
        watermark: None,
    }));
    let EmbedState::Resolved(content) = with_displays else {
        panic!("expected resolved content");
    };
    assert!(
        content.data_text.is_empty(),
        "non-empty displays skip formatting data JSON"
    );
    assert_eq!(content.displays.len(), 1);

    let empty_displays = interpreter_embed_state(Ok(InterpreterCallResult {
        invocation_id: "a".repeat(64),
        provider_id: "ab".repeat(32),
        manifest_digest: "cd".repeat(32),
        data: json!({"answer": 42}),
        displays: Vec::new(),
        partial: false,
        watermark: None,
    }));
    let EmbedState::Resolved(content) = empty_displays else {
        panic!("expected resolved content");
    };
    assert!(content.data_text.contains("\"answer\": 42"));

    let huge = interpreter_embed_state(Ok(InterpreterCallResult {
        invocation_id: "a".repeat(64),
        provider_id: "ab".repeat(32),
        manifest_digest: "cd".repeat(32),
        data: json!({"text": "x".repeat(MAX_INTERPRETER_DATA_TEXT_BYTES + 1)}),
        displays: Vec::new(),
        partial: false,
        watermark: None,
    }));
    let EmbedState::Resolved(content) = huge else {
        panic!("expected resolved content");
    };
    assert_eq!(content.data_text, "データが大きすぎます");
}

#[test]
fn an_interpreter_re_resolves_when_another_page_changes_or_is_removed() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![wiki/links()]\n"),
        ("p2", "Two", "other page"),
    ]);
    source.set_provider_result("wiki/links", "first", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(visible_text().contains("first"), "{}", visible_text());
    assert_eq!(source.provider_calls.borrow().len(), 1);

    source.set_provider_result("wiki/links", "second", "text/plain");
    source.external_save("p2", "changed elsewhere");
    state.refresh_summaries();
    ui.update();
    assert_eq!(
        source.provider_calls.borrow().len(),
        2,
        "another page's external update changes the revision list"
    );
    assert!(visible_text().contains("second"), "{}", visible_text());
    assert!(!visible_text().contains("first"), "{}", visible_text());

    source.set_provider_result("wiki/links", "third", "text/plain");
    source.remove_page("p2");
    state.refresh_summaries();
    ui.update();
    assert_eq!(
        source.provider_calls.borrow().len(),
        3,
        "another page's deletion changes the revision list"
    );
    assert!(visible_text().contains("third"), "{}", visible_text());
}

#[test]
fn an_interpreter_partial_answer_is_marked() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    source.set_provider_result_with_partial("wiki/links", "partial result", "text/plain", true);
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("partial result"), "{text}");
    assert!(text.contains("一部"), "a partial answer is marked: {text}");

    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    source.set_provider_result("wiki/links", "complete", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(
        !text.contains("一部"),
        "a complete answer is unmarked: {text}"
    );
    ui.update();
}

#[test]
fn a_limited_links_answer_marks_partial_and_renders_markdown() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links(limit: 1)]\n")]);
    source.set_provider_result_with_partial(
        "wiki/links",
        "# Links\n\n- [[Two]]",
        "text/markdown",
        true,
    );
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    let calls = source.provider_calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].input,
        json!({"id": "p1", "limit": 1}),
        "the parsed args are sent with the owner id"
    );
    drop(calls);
    let text = visible_text();
    assert!(text.contains("一部"), "partial is marked: {text}");
    assert!(
        text.contains("Links"),
        "the markdown heading is rendered: {text}"
    );
    assert!(
        text.contains("Two"),
        "the markdown wiki link is resolved: {text}"
    );
    assert!(
        !text.contains("# Links"),
        "markdown source is not shown raw: {text}"
    );
}

#[test]
fn malformed_interpreter_args_show_a_quiet_invalid_input_without_calling_the_provider() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links(limit:)]\n")]);
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    assert!(
        source.provider_calls.borrow().is_empty(),
        "malformed args never reach the provider"
    );
    let text = visible_text();
    assert!(text.contains("引数が不正です"), "{text}");
    assert!(text.contains("invalid_input"), "{text}");
    assert!(text.contains(&icons::REFRESH.ch.to_string()), "{text}");
    assert!(
        !text.contains(&icons::MORE_HORIZ.ch.to_string()),
        "an invalid args line offers only rerun: {text}"
    );
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(node) = &document.nodes[id].kind
                && node.text.contains("引数が不正です")
            {
                let color = document.nodes[id].computed.color;
                assert_ne!(color, DANGER, "the error uses no danger color");
                assert!(
                    color == TEXT_MUTED || color == TEXT_FAINT,
                    "the error stays quiet: {color:?}"
                );
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
    });
    assert_eq!(
        state.status.get_untracked(),
        Source::Server,
        "a local args error keeps the connection healthy"
    );
}

#[test]
fn an_interpreter_explicit_id_replaces_the_owner_id() {
    let source = FakeSource::new(&[(
        "p1",
        "One",
        "intro\n\n![wiki/links(id: p-explicit, limit: 2)]\n",
    )]);
    source.set_provider_result("wiki/links", "result", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    let calls = source.provider_calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].input,
        json!({"id": "p-explicit", "limit": 2}),
        "an explicit id is not overwritten by the owner page"
    );
}

#[test]
fn an_interpreter_block_shows_running_and_cancel_uses_interpreter_cancel() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    let runner = ManualInterpreterRunner::new();
    let state = FolioState::new_with_interpreter_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("実行中"), "{text}");
    assert!(
        text.contains(&icons::CLOSE.ch.to_string()),
        "the running block offers cancel: {text}"
    );
    assert_eq!(
        source.provider_calls.borrow().len(),
        0,
        "the UI thread does not block on the provider"
    );
    let request = runner.requests.borrow()[0].clone();
    assert_eq!(request.request.provider, "wiki/links");
    assert_eq!(request.request.input, json!({"id": "p1"}));
    assert!(!request.request.no_cache);
    assert_invocation_id(&request.request.invocation_id);
    let invocation_id = request.request.invocation_id.clone();
    click_icon_button(&mut ui, &icons::CLOSE.ch.to_string());
    assert_eq!(
        runner.cancels.borrow().as_slice(),
        std::slice::from_ref(&invocation_id)
    );
    runner.push_finished(&invocation_id, Err(InterpreterCallError::Cancelled));
    state.pump_interpreter_events();
    ui.update();
    let text = visible_text();
    assert!(text.contains("キャンセルしました"), "{text}");
    assert!(!text.contains("実行中"), "{text}");
    assert!(
        text.contains(&icons::REFRESH.ch.to_string()),
        "rerun remains available after cancel: {text}"
    );
}

#[test]
fn an_async_interpreter_result_and_mismatch_update_the_block() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    let runner = ManualInterpreterRunner::new();
    let state = FolioState::new_with_interpreter_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let invocation_id = runner.requests.borrow()[0].request.invocation_id.clone();
    runner.push_finished(
        &invocation_id,
        Ok(InterpreterCallResult {
            invocation_id: invocation_id.clone(),
            provider_id: "ab".repeat(32),
            manifest_digest: "cd".repeat(32),
            data: json!({"pages": []}),
            displays: vec![
                InterpreterDisplay::Text {
                    media_type: "text/plain".to_owned(),
                    text: "async result".to_owned(),
                },
                InterpreterDisplay::Fallback {
                    media_type: "image/png".to_owned(),
                    text: "画像を表示できません".to_owned(),
                },
            ],
            partial: true,
            watermark: Some("w9".to_owned()),
        }),
    );
    state.pump_interpreter_events();
    ui.update();
    let text = visible_text();
    assert!(text.contains("async result"), "{text}");
    assert!(text.contains("画像を表示できません"), "{text}");
    assert!(text.contains("一部"), "{text}");
    assert!(text.contains("w9"), "{text}");

    click_icon_button(&mut ui, &icons::REFRESH.ch.to_string());
    ui.update();
    assert_eq!(
        runner.requests.borrow().len(),
        2,
        "rerun submits another call"
    );
    let second = runner.requests.borrow()[1].clone();
    assert!(second.request.no_cache, "rerun passes no_cache: true");
    assert_invocation_id(&second.request.invocation_id);
    runner.push_finished(
        &second.request.invocation_id,
        Err(InterpreterCallError::Mismatch {
            code: Some(409),
            message: "manifest changed".to_owned(),
        }),
    );
    state.pump_interpreter_events();
    ui.update();
    let text = visible_text();
    assert!(text.contains("定義が更新されました"), "{text}");
    assert!(text.contains("再実行してください"), "{text}");
}

#[test]
fn closing_a_tab_cancels_its_inflight_interpreter_calls() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![wiki/links()]\n"),
        ("p2", "Two", "second"),
    ]);
    let runner = ManualInterpreterRunner::new();
    let state = FolioState::new_with_interpreter_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let invocation_id = runner.requests.borrow()[0].request.invocation_id.clone();
    assert!(
        state
            .interpreter_inflight
            .borrow()
            .contains_key(&invocation_id)
    );
    state.open_page("p2", "Two", "page");
    ui.update();
    state.close_tab_by_id("p1");
    ui.update();

    assert_eq!(
        runner.cancels.borrow().as_slice(),
        std::slice::from_ref(&invocation_id),
        "closing the tab sends interpreter-cancel for its in-flight call"
    );
    assert!(
        !state
            .interpreter_inflight
            .borrow()
            .contains_key(&invocation_id),
        "the cancelled invocation is forgotten so a late result is ignored"
    );
}

#[test]
fn closing_a_tab_prunes_its_interpreter_reruns() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![wiki/outline()]\n"),
        ("p2", "Two", "second"),
    ]);
    source.set_provider_result("wiki/outline", "outline", "text/plain");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    click_icon_button(&mut ui, &icons::REFRESH.ch.to_string());
    ui.update();
    assert!(
        state
            .interpreter_reruns
            .get_untracked()
            .keys()
            .any(|key| key.starts_with("p1\0")),
        "the rerun counter is recorded for its owner"
    );
    state.open_page("p2", "Two", "page");
    ui.update();
    state.close_tab_by_id("p1");
    ui.update();
    assert!(
        state
            .interpreter_reruns
            .get_untracked()
            .keys()
            .all(|key| !key.starts_with("p1\0")),
        "closing the tab drops its rerun counters"
    );
}

#[test]
fn ime_preedit_keeps_the_settled_decorations_until_it_ends() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[Two]]\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(
        visible_text().contains(icons::LINK_OFF.ch),
        "the unresolved embed starts as its quiet row: {}",
        visible_text()
    );
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: Some(("にほ".into(), None)),
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
    assert!(
        buffer_of(&state, "p1")
            .editor
            .with(|data| data.preedit.is_some())
            .unwrap_or(false),
        "the editor is composing"
    );

    source
        .create_page("Two", "referenced")
        .expect("the target page is created elsewhere");
    state.refresh_summaries();
    ui.update();
    assert!(
        visible_text().contains(icons::LINK_OFF.ch),
        "the composition keeps the previous decoration: {}",
        visible_text()
    );
    assert!(
        !visible_text().contains("referenced"),
        "no widget switch happens during composition: {}",
        visible_text()
    );

    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: None,
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
    assert!(
        visible_text().contains("referenced"),
        "the settled decoration reappears once composition ends: {}",
        visible_text()
    );
    assert!(!visible_text().contains(icons::LINK_OFF.ch));
}

#[test]
fn preedit_keys_are_not_taken_by_the_shell_or_embed_escape() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "referenced"),
        ("p3", "Three", "third"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p3", "Three", "page", true);
    ui.update();
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    let body_node = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("referenced")
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("the embedded body line is drawn");
    click_node(&mut ui, body_node);
    assert_eq!(focused_node(), view.host.get());
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: Some(("にほ".into(), None)),
        commit: None,
        delete_surrounding: None,
    }));
    ui.update();
    assert!(
        view.editor
            .with(|data| data.preedit.is_some())
            .unwrap_or(false),
        "the embedded editor is composing"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(
        focused_node(),
        view.host.get(),
        "Escape must not leave the embed while composing"
    );
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(
        state.tabs.get_untracked().len(),
        2,
        "Ctrl+W must not close a tab while composing"
    );
    ui.handle_event(WindowEvent::Ime(ImeUpdate {
        preedit: None,
        commit: Some("確定".into()),
        delete_surrounding: None,
    }));
    ui.update();
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(
        focused_node(),
        p1.host.get(),
        "Escape returns to the host once composition ends"
    );
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(state.tabs.get_untracked().len(), 1);
}

#[test]
fn deleting_a_page_confirms_then_closes_its_tab_and_saves_the_session() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "alpha body"),
        ("p2", "Beta", "beta body"),
        ("p3", "Gamma", "gamma body"),
    ]);
    let state = FolioState::new(source.clone(), false);
    state.open("p2", "Beta", "page", true);
    state.open("p3", "Gamma", "page", true);
    state.switch_to_id("p2");
    let mut ui = mount(state.clone());
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));

    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(!state.info_open.get_untracked());
    assert_eq!(focused_node(), state.delete_overlay.get());
    let text = visible_text();
    assert!(text.contains("ページを削除"), "{text}");
    assert!(
        text.contains("Beta"),
        "the target title is plain text: {text}"
    );
    assert!(text.contains("アプリ内では復元できません"), "{text}");
    assert!(text.contains("キャンセル"), "{text}");
    assert!(text.contains("削除"), "{text}");

    type_text(&mut ui, "X");
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(
        buffer_of(&state, "p2").text.get_untracked(),
        "beta body",
        "keys behind the dialog do not edit the body"
    );
    assert_eq!(
        state.tabs.get_untracked().len(),
        3,
        "keys behind the dialog do not close a tab"
    );
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(focused_node(), state.delete_overlay.get());

    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert_eq!(source.deletes.borrow().as_slice(), &[("p2".to_owned(), 1)]);
    let tabs: Vec<String> = state
        .tabs
        .get_untracked()
        .into_iter()
        .map(|tab| tab.id)
        .collect();
    assert_eq!(tabs, vec!["p1".to_owned(), "p3".to_owned()]);
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p3"),
        "the neighbour tab becomes active"
    );
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .all(|summary| summary.id != "p2"),
        "the deleted page leaves the summaries"
    );
    assert!(
        state.buffer("p2").is_none(),
        "the deleted buffer is released without flushing"
    );
    assert_eq!(focused_node(), buffer_of(&state, "p3").host.get());
    let session = source.session.borrow().clone().expect("session saved");
    let saved: Vec<String> = session.tabs.into_iter().map(|tab| tab.id).collect();
    assert_eq!(saved, vec!["p1".to_owned(), "p3".to_owned()]);
    assert_eq!(session.active, 1);
}

#[test]
fn cancelling_or_escaping_the_delete_dialog_keeps_the_page_and_restores_focus() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let editor = buffer_of(&state, "p1").host;

    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    click_text_action(&mut ui, "キャンセル");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert!(source.deletes.borrow().is_empty());
    assert_eq!(focused_node(), editor.get());

    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert!(source.deletes.borrow().is_empty());
    assert_eq!(focused_node(), editor.get());
    assert_eq!(state.tabs.get_untracked().len(), 1);

    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    click_point(&mut ui, PointF::new(4.0, 4.0));
    assert!(!state.delete_open.get_untracked());
    assert_eq!(focused_node(), editor.get());
}

#[test]
fn a_failed_delete_keeps_the_dialog_open_with_a_short_message() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();

    source.fail_delete.set(true);
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(visible_text().contains("削除できませんでした"));
    assert_eq!(
        state.status.get_untracked(),
        Source::Offline,
        "a transport failure reaches the shell's status signal"
    );
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1")
    );

    source.fail_delete.set(false);
    source.conflict_delete.set(true);
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(visible_text().contains("ページが更新されました"));
    assert_eq!(
        state.status.get_untracked(),
        Source::Server,
        "the server's 409 also updates the status signal"
    );
    assert_eq!(
        buffer_of(&state, "p1").rev.get(),
        2,
        "the conflict's current_rev is adopted for the retry"
    );
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert!(source.deletes.borrow().is_empty());

    source.conflict_delete.set(false);
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert_eq!(source.deletes.borrow().as_slice(), &[("p1".to_owned(), 2)]);
    assert_eq!(state.status.get_untracked(), Source::Server);
    assert!(state.tabs.get_untracked().is_empty());
    let session = source.session.borrow().clone().expect("session saved");
    assert!(
        session.tabs.is_empty(),
        "the deleted last tab is not restored"
    );
}

#[test]
fn an_interpreter_embed_stays_inside_the_editor_column() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/links()]\n")]);
    source.set_provider_result("wiki/links", "# Links\n\n- [[Two]]", "text/markdown");
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();

    let host = buffer_of(&state, "p1").host.get().expect("p1 editor");
    let column_left = with_doc(|document| document.window_rect(host).expect("laid out").x);
    let provider = find_text_node("wiki").expect("the provider title is drawn");
    let cap = with_doc(|document| {
        let mut id = provider;
        loop {
            if document.nodes[id].computed.background == SURFACE_RAISED {
                return document.window_rect(id).expect("laid out");
            }
            id = document.nodes[id]
                .parent
                .expect("the interpreter cap has a raised background");
        }
    });
    assert_eq!(
        cap.x, column_left,
        "the interpreter starts at the column left"
    );
    assert_eq!(
        cap.width, 800,
        "the interpreter stays within the 800px column"
    );
}

#[test]
fn tables_code_and_embeds_stay_inside_the_editor_column() {
    let body = "intro\n\n| cellA | cellB |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nfn x() {}\n```\n\n![[id:p2]]\n";
    let source = FakeSource::new(&[("p1", "One", body), ("p2", "Two", "referenced")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();

    let find = |wanted: &str| -> Option<NodeId> {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.trim_end() == wanted
                {
                    return Some(id);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        })
    };
    let text_rect = |wanted: &str| {
        let node = find(wanted).unwrap_or_else(|| panic!("missing {wanted:?}"));
        with_doc(|document| document.window_rect(node).expect("laid out"))
    };
    let ancestor_with_bg = |wanted: &str, color: Color| {
        let node = find(wanted).unwrap_or_else(|| panic!("missing {wanted:?}"));
        with_doc(|document| {
            let mut id = node;
            loop {
                if document.nodes[id].computed.background == color {
                    return document.window_rect(id).expect("laid out");
                }
                id = document.nodes[id]
                    .parent
                    .unwrap_or_else(|| panic!("no ancestor with {color:?}"));
            }
        })
    };

    let column_left = text_rect("intro").x;
    let code = ancestor_with_bg("fn x() {}", CODE_BG);
    let cell = buffer_of(&state, "p1")
        .cells
        .borrow()
        .first()
        .and_then(|reference| reference.get())
        .expect("the first table cell");
    let table = with_doc(|document| {
        let mut id = cell;
        loop {
            if document.nodes[id].computed.background == BG {
                return document.window_rect(id).expect("laid out");
            }
            id = document.nodes[id]
                .parent
                .expect("the table grid is an ancestor");
        }
    });
    let embed_title = find("Two").expect("the embed title is drawn");
    let embed_cap = with_doc(|document| {
        let mut id = embed_title;
        loop {
            let rect = document.window_rect(id).expect("laid out");
            if rect.height == 40 && rect.width == 800 {
                return rect;
            }
            id = document.nodes[id]
                .parent
                .expect("the page embed cap is an ancestor");
        }
    });
    for (name, rect) in [("code", code), ("table", table), ("embed", embed_cap)] {
        assert_eq!(
            rect.x, column_left,
            "{name} starts at the editor column's left edge"
        );
        assert_eq!(rect.width, 800, "{name} stays within the 800px column");
    }
    let code_text = find("fn x() {}").expect("the code line is drawn");
    let code_text_rect = with_doc(|document| document.window_rect(code_text).expect("laid out"));
    assert_eq!(
        code_text_rect.x,
        column_left + 16 + 12 + 14,
        "the code text sits after the block padding and the line-number gutter"
    );
    let cell_padding = with_doc(|document| document.nodes[cell].computed.padding_left);
    assert_eq!(
        cell_padding, 12.0,
        "the first table cell keeps its normal padding without a breakout"
    );
    assert_eq!(
        text_rect("Two").x,
        column_left + 34,
        "the flat page-embed title sits after the 28px fold button and 6px gap"
    );

    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(900, 900),
        scale: Scale(120),
    });
    ui.update();
    let column_left = text_rect("intro").x;
    let code = ancestor_with_bg("fn x() {}", CODE_BG);
    assert_eq!(
        code.x, column_left,
        "a narrower window keeps the block in the column"
    );
    assert_eq!(
        code.width, 800,
        "the code block keeps the 800px column width"
    );
    let code_text = find("fn x() {}").expect("the code line is drawn");
    let code_text_rect = with_doc(|document| document.window_rect(code_text).expect("laid out"));
    assert_eq!(
        code_text_rect.x,
        column_left + 16 + 12 + 14,
        "the code text still lines up with the column at a narrow width"
    );
}

#[test]
fn a_delete_conflict_adopts_the_current_rev_and_the_retry_succeeds() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();

    source.external_save("p1", "changed elsewhere");
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(visible_text().contains("ページが更新されました"));
    assert_eq!(
        buffer_of(&state, "p1").rev.get(),
        2,
        "the buffer adopts conflict.current_rev"
    );
    assert!(source.deletes.borrow().is_empty());

    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert_eq!(source.deletes.borrow().as_slice(), &[("p1".to_owned(), 2)]);
    assert!(state.tabs.get_untracked().is_empty());
}

#[test]
fn a_delete_conflict_without_current_rev_reloads_the_workspace_revision() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    source.conflict_shape.set(ConflictShape::NodeBare);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();

    source.external_save("p1", "changed elsewhere");
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(state.delete_open.get_untracked());
    assert!(visible_text().contains("ページが更新されました"));
    assert_eq!(
        buffer_of(&state, "p1").rev.get(),
        2,
        "without a current_rev the workspace read supplies it"
    );
    assert!(source.deletes.borrow().is_empty());

    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert_eq!(source.deletes.borrow().as_slice(), &[("p1".to_owned(), 2)]);
}

#[test]
fn deleting_a_dirty_page_cancels_its_pending_autosave() {
    let source = FakeSource::new(&[("p1", "Alpha", "alpha body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.text.set("edited".to_owned());
    state.on_buffer_change("p1", "edited");
    assert!(p1.dirty.get());

    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    click_text_action(&mut ui, "削除");
    ui.update();
    assert!(!state.delete_open.get_untracked());
    assert!(state.buffer("p1").is_none());
    assert_eq!(source.deletes.borrow().as_slice(), &[("p1".to_owned(), 1)]);

    advance_ui(&mut ui, AUTOSAVE_DELAY_MS * 2);
    assert!(source.saves.borrow().is_empty());
    assert_eq!(
        source.save_attempts.get(),
        0,
        "the deleted page's scheduled autosave never reaches the source"
    );
}

#[test]
fn deleting_a_page_redecorates_and_refreshes_other_open_pages() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n[[Two]]\n"),
        ("p2", "Two", "two body"),
        ("p3", "Three", "three body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    let link_color = || {
        let host = buffer_of(&state, "p1").host.get().expect("p1 editor");
        with_doc(|document| {
            let mut stack = vec![host];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.trim() == "Two"
                {
                    if let Some(rich) = &text.rich
                        && let Some(color) = rich.spans.iter().find_map(|span| span.style.color)
                    {
                        return color;
                    }
                    return document.nodes[id].computed.color;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            panic!("the body link text is drawn");
        })
    };
    assert_eq!(
        link_color(),
        ACCENT,
        "the link starts resolved against the summary titles"
    );

    state.switch_to_id("p2");
    ui.update();
    let p3 = source.summary("p3");
    source.set_links(
        "p1",
        Links {
            outgoing: vec![p3],
            ..Links::default()
        },
    );
    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    click_text_action(&mut ui, "削除");
    ui.update();

    assert_eq!(
        link_color(),
        MISSING_BODY,
        "the remaining tab redecorates after the title disappears"
    );
    let p1 = buffer_of(&state, "p1");
    let outgoing: Vec<String> = p1
        .links
        .get_untracked()
        .outgoing
        .into_iter()
        .map(|summary| summary.id)
        .collect();
    assert_eq!(outgoing, vec!["p3".to_owned()]);
    assert!(
        visible_text().contains("Three"),
        "the other page's link region refreshes: {}",
        visible_text()
    );
}

#[test]
fn deleting_a_page_removes_it_from_other_tabs_history() {
    let source = FakeSource::new(&[
        ("p1", "One", "one"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open_page("p2", "Two", "page");
    state.open_page("p3", "Three", "page");
    state.open("p2", "Two", "page", true);
    state.switch_to_id("p2");
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 2);

    shortcut(&mut ui, "i");
    click_text_action(&mut ui, "ページを削除");
    ui.update();
    click_text_action(&mut ui, "削除");
    ui.update();
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].id, "p3");
    assert_eq!(
        tabs[0].history,
        vec!["p1".to_owned(), "p3".to_owned()],
        "the deleted id is dropped from the surviving history"
    );
    assert_eq!(tabs[0].history_index, 1);

    state.back();
    ui.update();
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "back skips the deleted page"
    );
}

#[test]
fn preedit_in_a_table_cell_blocks_shell_shortcuts_and_escape() {
    let body = "| cellA | cellB |\n| --- | --- |\n| 1 | 2 |\n";
    let source = FakeSource::new(&[("p1", "One", body), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    let cell = buffer_of(&state, "p1").cells.borrow()[0]
        .get()
        .expect("the cell input is mounted");
    click_node(&mut ui, cell);
    assert_eq!(focused_node(), Some(cell));
    ime_preedit(&mut ui, Some("にほ"));
    assert!(
        with_doc(|document| matches!(
            &document.nodes[cell].kind,
            NodeKind::Edit(edit) if edit.preedit.is_some()
        )),
        "the table cell input is composing"
    );

    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(
        state.tabs.get_untracked().len(),
        2,
        "Ctrl+W must not close a tab while a cell is composing"
    );
    shortcut(&mut ui, "i");
    assert!(
        !state.info_open.get_untracked(),
        "Ctrl+I must not open info while a cell is composing"
    );
    shortcut(&mut ui, "k");
    assert!(
        !state.palette_open.get_untracked(),
        "Ctrl+K must not open the palette while a cell is composing"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(
        focused_node(),
        Some(cell),
        "Escape must not leave the cell while composing"
    );
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        body,
        "the unfinished cell composition is not committed"
    );

    ime_preedit(&mut ui, None);
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(state.tabs.get_untracked().len(), 1);
}

#[test]
fn preedit_in_the_title_field_blocks_shell_shortcuts() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    let title = find_edit_node("One").expect("the title input is drawn");
    with_doc(|document| document.pending_focus = Some(Some(title)));
    ui.update();
    assert_eq!(focused_node(), Some(title));
    ime_preedit(&mut ui, Some("にほ"));
    assert!(with_doc(|document| matches!(
        &document.nodes[title].kind,
        NodeKind::Edit(edit) if edit.preedit.is_some()
    )));

    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(state.tabs.get_untracked().len(), 2);
    shortcut(&mut ui, "i");
    assert!(!state.info_open.get_untracked());
    shortcut(&mut ui, "k");
    assert!(!state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(focused_node(), Some(title));
    assert_eq!(state.tabs.get_untracked().len(), 2);
}

#[test]
fn preedit_in_the_palette_blocks_escape_and_shell_shortcuts() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
    state.palette_input.focus();
    ui.update();
    let input = state.palette_input.get().expect("the palette input");
    assert_eq!(focused_node(), Some(input));
    ime_preedit(&mut ui, Some("にほ"));
    assert!(with_doc(|document| matches!(
        &document.nodes[input].kind,
        NodeKind::Edit(edit) if edit.preedit.is_some()
    )));

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(
        state.palette_open.get_untracked(),
        "Escape must not close the palette while composing"
    );
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(state.tabs.get_untracked().len(), 2);

    ime_preedit(&mut ui, None);
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.palette_open.get_untracked());
}

#[test]
fn an_external_workspace_update_waits_for_the_ime_composition() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "old body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    let mut ui = mount(state.clone());
    state.switch_to_id("p2");
    ui.update();
    let p2 = buffer_of(&state, "p2");
    p2.host.focus();
    ui.update();
    assert_eq!(focused_node(), p2.host.get());
    ime_preedit(&mut ui, Some("にほ"));
    assert!(p2.in_preedit(), "the target buffer is composing");

    source.external_save("p2", "new body");
    let workspace = source.workspace("p2").expect("the updated workspace");
    state.apply_workspace_to_buffer("p2", workspace);
    ui.update();
    assert_eq!(
        p2.text.get_untracked(),
        "old body",
        "the body is not replaced under the composition"
    );
    assert_eq!(p2.rev.get(), 1);

    ime_preedit(&mut ui, None);
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    assert_eq!(p2.text.get_untracked(), "new body");
    assert_eq!(p2.rev.get(), 2);
    assert!(!p2.dirty.get());
}

#[test]
fn a_conflict_reload_waits_for_the_ime_composition() {
    let source = FakeSource::new(&[("p1", "One", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.host.focus();
    ui.update();
    assert_eq!(focused_node(), p1.host.get());
    ime_preedit(&mut ui, Some("にほ"));
    assert!(p1.in_preedit());

    source.external_save("p1", "new body");
    p1.conflict_base_rev.set(1);
    state.reload_document("p1");
    ui.update();
    assert_eq!(
        p1.text.get_untracked(),
        "old body",
        "the reloaded body is not installed under the composition"
    );
    assert_eq!(p1.rev.get(), 1);

    ime_preedit(&mut ui, None);
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    assert_eq!(p1.text.get_untracked(), "new body");
    assert_eq!(p1.rev.get(), 2);
    assert_eq!(state.embed_revs.get_untracked().get("p1"), Some(&2));
}

#[test]
fn a_narrow_window_keeps_wide_blocks_in_the_column_and_cells_clickable() {
    let body = "intro\n\n| cellA | cellB |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nfn x() {}\n```\n\n![[id:p2]]\n";
    let source = FakeSource::new(&[("p1", "One", body), ("p2", "Two", "referenced")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(800, 900),
        scale: Scale(120),
    });
    ui.update();

    let find = |wanted: &str| -> Option<NodeId> {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.trim_end() == wanted
                {
                    return Some(id);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        })
    };
    let text_rect = |wanted: &str| {
        let node = find(wanted).unwrap_or_else(|| panic!("missing {wanted:?}"));
        with_doc(|document| document.window_rect(node).expect("laid out"))
    };
    let ancestor_with_bg = |wanted: &str, color: Color| {
        let node = find(wanted).unwrap_or_else(|| panic!("missing {wanted:?}"));
        with_doc(|document| {
            let mut id = node;
            loop {
                if document.nodes[id].computed.background == color {
                    return document.window_rect(id).expect("laid out");
                }
                id = document.nodes[id]
                    .parent
                    .unwrap_or_else(|| panic!("no ancestor with {color:?}"));
            }
        })
    };

    let column_left = text_rect("intro").x;
    let host = buffer_of(&state, "p1").host.get().expect("p1 editor");
    let column_width =
        with_doc(|document| document.window_rect(host).expect("editor laid out").width);
    let code = ancestor_with_bg("fn x() {}", CODE_BG);
    assert_eq!(code.x, column_left);
    assert_eq!(
        code.width, column_width,
        "no breakout room at 800px: the block stays inside the column"
    );
    let cell = buffer_of(&state, "p1").cells.borrow()[0]
        .get()
        .expect("the cell input is mounted");
    let table = with_doc(|document| {
        let mut id = cell;
        loop {
            if document.nodes[id].computed.background == BG {
                return document.window_rect(id).expect("laid out");
            }
            id = document.nodes[id]
                .parent
                .expect("the table grid is an ancestor");
        }
    });
    assert_eq!(table.x, column_left);
    assert_eq!(table.width, column_width);
    let embed_title = find("Two").expect("the embed title is drawn");
    let embed_cap = with_doc(|document| {
        let mut id = embed_title;
        loop {
            let rect = document.window_rect(id).expect("laid out");
            if rect.height == 40 && rect.width == column_width - 24 {
                return rect;
            }
            id = document.nodes[id]
                .parent
                .expect("the page embed cap is an ancestor");
        }
    });
    assert_eq!(
        embed_cap.x,
        column_left + 24,
        "a narrow window reserves the 24px bracket band at the column's left edge"
    );
    assert_eq!(
        embed_cap.width,
        column_width - 24,
        "the embed uses the rest of the column width"
    );

    let rect = with_doc(|document| document.window_rect(cell).expect("cell laid out"));
    click_point(
        &mut ui,
        PointF::new(
            rect.x as f32 + 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        ),
    );
    assert_eq!(
        focused_node(),
        Some(cell),
        "the first cell takes a click in its padding"
    );
    type_text(&mut ui, "x");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(
        buffer_of(&state, "p1")
            .text
            .get_untracked()
            .contains("| xcellA | cellB |"),
        "editing the clicked cell commits to the body"
    );
}

#[test]
fn a_wide_attachment_breaks_out_and_a_narrow_one_stays_in_the_column() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "wide.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment page").page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(2400),
                "height" => attribute.value = json!(800),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    let find_text = |wanted: &str| -> NodeId {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.trim_end() == wanted
                {
                    return id;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            panic!("missing {wanted:?}");
        })
    };
    let intro = find_text("intro");
    let column_left = with_doc(|document| document.window_rect(intro).expect("intro laid out").x);
    let image = find_image_node().expect("the wide image is drawn");
    let rect = with_doc(|document| document.window_rect(image).expect("image laid out"));
    assert_eq!(
        rect.x,
        column_left - 80,
        "a wide image breaks out 80px past the column (column {column_left}, rect {rect:?})"
    );
    assert_eq!(rect.width, 960, "a wide image is 800 + 2*80 wide");
    ui.update();
    click_point(
        &mut ui,
        PointF::new(
            rect.x as f32 + 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        ),
    );
    assert!(
        state.lightbox.get_untracked().is_some(),
        "clicking the wide image's breakout edge opens the lightbox"
    );

    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "narrow.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment page").page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(400),
                "height" => attribute.value = json!(300),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    let intro = find_text("intro");
    let column_left = with_doc(|document| document.window_rect(intro).expect("intro laid out").x);
    let image = find_image_node().expect("the narrow image is drawn");
    let rect = with_doc(|document| document.window_rect(image).expect("image laid out"));
    assert_eq!(
        rect.x, column_left,
        "an image that fits stays in the column"
    );
    assert_eq!(
        (rect.width, rect.height),
        (400, 300),
        "an image keeps its natural size instead of stretching to the column"
    );
    ui.update();
}

#[test]
fn an_image_is_never_upscaled_and_a_tall_one_is_height_capped() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "small.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment page").page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(120),
                "height" => attribute.value = json!(80),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    let image = find_image_node().expect("the small image is drawn");
    let rect = with_doc(|document| document.window_rect(image).expect("image laid out"));
    assert_eq!(
        (rect.width, rect.height),
        (120, 80),
        "a low-resolution image is not stretched past its natural size"
    );

    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "tall.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment page").page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(2000),
                "height" => attribute.value = json!(4000),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale(120),
    });
    ui.update();
    let image = find_image_node().expect("the tall image is drawn");
    let rect = with_doc(|document| document.window_rect(image).expect("image laid out"));
    assert!(
        rect.height <= 400,
        "the tall image is capped to a compact fraction of the viewport: {rect:?}"
    );
    assert!(
        (rect.width as f32 / rect.height as f32 - 0.5).abs() < 0.02,
        "the capped image keeps its aspect ratio: {rect:?}"
    );
}

#[test]
fn an_attachment_embed_renders_an_image_and_opens_a_lightbox() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "receipt.png", "image/png", Some(&tiny_png(4, 3)));
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    let image = find_image_node().expect("the inline image is drawn");
    assert!(
        !visible_text().contains("receipt.png"),
        "the filename is hidden before hover"
    );
    click_node(&mut ui, image);
    assert!(
        state.lightbox.get_untracked().is_some(),
        "click opens the viewer"
    );
    assert!(
        visible_text().contains("receipt.png"),
        "the viewer shows the filename"
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(
        state.lightbox.get_untracked().is_none(),
        "Escape closes the viewer"
    );
    assert_eq!(
        focused_node(),
        buffer_of(&state, "p1").host.get(),
        "closing the viewer returns focus to the editor"
    );

    let image = find_image_node().expect("the inline image is drawn");
    click_node(&mut ui, image);
    assert!(state.lightbox.get_untracked().is_some());
    click_point(&mut ui, PointF::new(8.0, 8.0));
    assert!(
        state.lightbox.get_untracked().is_none(),
        "clicking the scrim closes the viewer"
    );
    assert_eq!(
        focused_node(),
        buffer_of(&state, "p1").host.get(),
        "closing the viewer returns focus to the editor"
    );
}

#[test]
fn clicking_the_lightbox_image_or_filename_does_not_close_it() {
    use base64::Engine as _;
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAEElEQVR4nGP4z8AARww4OQD1MQv1NXv7ggAAAABJRU5ErkJggg==")
        .expect("valid 4x3 png");
    source.add_attachment("att-1", "receipt.png", "image/png", Some(&png));
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    let inline = find_image_node().expect("the inline image is drawn");
    click_node(&mut ui, inline);
    assert!(state.lightbox.get_untracked().is_some());
    // The viewer's own image and filename chip sit under the overlay
    // ancestor of the filename text.
    let filename = find_text_node("receipt.png").expect("the filename chip is drawn");
    let (lightbox_image, chip) = with_doc(|document| {
        let chip = document.nodes[filename]
            .parent
            .expect("the chip wraps the text");
        let overlay = document.nodes[chip]
            .parent
            .expect("the overlay holds the chip");
        let image = document.nodes[overlay]
            .children
            .iter()
            .copied()
            .find(|id| matches!(document.nodes[*id].kind, NodeKind::Image(_)))
            .expect("the viewer draws its own image");
        (image, chip)
    });
    click_node(&mut ui, lightbox_image);
    assert!(
        state.lightbox.get_untracked().is_some(),
        "clicking the enlarged image keeps the viewer open"
    );

    click_node(&mut ui, chip);
    assert!(
        state.lightbox.get_untracked().is_some(),
        "clicking the filename chip keeps the viewer open"
    );

    click_point(&mut ui, PointF::new(8.0, 8.0));
    assert!(
        state.lightbox.get_untracked().is_none(),
        "the scrim still closes the viewer"
    );
}

#[test]
fn pending_attachment_resolution_keeps_the_scroll_anchor() {
    let before = (0..18)
        .map(|index| format!("前の段落 {index} です。\n\n"))
        .collect::<String>();
    let after = (0..18)
        .map(|index| format!("後の段落 {index} です。\n\n"))
        .collect::<String>();
    let body = format!("{before}![[id:att-1]]\n\n{after}");
    let source = FakeSource::new(&[("p1", "One", &body)]);
    source.add_attachment("att-1", "receipt-2026-11-18.png", "image/png", None);
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces
            .get_mut("att-1")
            .expect("attachment workspace")
            .page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(800),
                "height" => attribute.value = json!(300),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = state.buffer("p1").expect("page buffer");
    let scroll = buffer.scroll;
    let pending_name = find_text_node("receipt-2026-11-18.png").expect("pending row");
    let pending_y = with_doc(|document| {
        document
            .window_rect(pending_name)
            .expect("pending laid out")
            .y
    });
    let target = pending_y as f32 + 300.0;
    scroll.scroll_to(0.0, target);
    ui.update();
    let scroll_before = scroll.scroll_offset().y;
    assert!(
        scroll_before > pending_y as f32,
        "the pending row starts above the viewport ({scroll_before} vs {pending_y})"
    );
    let find_after_paragraph = || {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.contains("後の段落 0 です。")
                {
                    return Some(document.window_rect(id)?.y);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        })
    };
    let after_y_before = find_after_paragraph().expect("after paragraph laid out");

    source
        .attachments
        .borrow_mut()
        .insert("att-1".to_owned(), tiny_png(4, 3));
    let rev = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == "att-1")
        .map_or(0, |summary| summary.rev);
    state.embed_revs.update(|revs| {
        let current = revs.get("att-1").copied().unwrap_or(0);
        revs.insert("att-1".to_owned(), current.max(rev).wrapping_add(1));
    });
    ui.update();

    assert!(
        find_image_node().is_some(),
        "the resolved image is drawn in place of the pending row"
    );
    let after_y_after = find_after_paragraph().expect("after paragraph still laid out");
    assert!(
        (after_y_after - after_y_before).abs() <= 2,
        "the content below keeps its viewport position: before {after_y_before}, after {after_y_after}"
    );
    assert!(
        scroll.scroll_offset().y > scroll_before,
        "the scroll offset was compensated for the taller image"
    );
}

#[test]
fn a_missing_attachment_original_shows_the_filename_and_retries() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "receipt.png", "image/png", None);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    assert!(find_image_node().is_none(), "no image without the original");
    let pending_text = visible_text();
    assert!(pending_text.contains("receipt.png"), "{pending_text}");
    assert!(pending_text.contains("同期待ち"), "{pending_text}");
    assert!(
        pending_text.contains(icons::PHOTO.ch) && pending_text.contains(icons::REFRESH.ch),
        "the compact row has the image and reload icons: {pending_text}"
    );
    source
        .attachments
        .borrow_mut()
        .insert("att-1".to_owned(), tiny_png(4, 3));
    let gets = source.attachment_gets.get();
    let refresh = icons::REFRESH.ch.to_string();
    click_icon_button(&mut ui, &refresh);
    ui.update();
    assert!(
        source.attachment_gets.get() > gets,
        "retry asks the source for the original again"
    );
    assert!(
        find_image_node().is_some(),
        "the image appears once the original has arrived"
    );
}

#[test]
fn dropping_an_image_inserts_an_embed_as_one_undoable_edit() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let body = buffer.text.get_untracked();
    let path = write_temp_png("receipt.png", &tiny_png(2, 2));

    state.insert_attachment_files(
        "p1",
        std::slice::from_ref(&path),
        Some(body.len()),
        buffer.primary.editor,
    );
    ui.update();
    assert_eq!(
        source.attachment_puts.borrow().as_slice()[0].0,
        "receipt.png"
    );
    assert_eq!(source.attachment_puts.borrow().as_slice()[0].1, "image/png");
    assert_eq!(buffer.text.get_untracked(), "intro\n\n![[id:att-0]]");
    assert!(buffer.dirty.get(), "the insertion is a dirty body edit");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "att-0"),
        "the new attachment is visible to embed resolution"
    );
    assert!(
        find_image_node().is_some(),
        "the dropped embed resolves and draws as an image"
    );

    buffer.host.focus();
    ui.update();
    shortcut(&mut ui, "z");
    assert_eq!(
        buffer.text.get_untracked(),
        "intro\n\n",
        "one undo removes the inserted embed"
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_file_drop_on_the_editor_uploads_and_inserts_the_embed() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let path = write_temp_png("dropped.png", &tiny_png(2, 2));
    let position = with_doc(|document| {
        let host = buffer.host.get().expect("editor node");
        let rect = document.window_rect(host).expect("editor laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 * 0.5,
            rect.y as f32 + rect.height as f32 * 0.5,
        )
    });

    ui.handle_event(WindowEvent::DragEntered {
        position,
        mimes: vec!["text/uri-list".to_owned()],
        modifiers: Modifiers::default(),
    });
    ui.update();
    ui.handle_event(WindowEvent::DragDropped {
        position,
        action: DragAction::Copy,
    });
    ui.update();
    ui.handle_event(WindowEvent::DropData {
        mime: "text/uri-list".to_owned(),
        bytes: format!("file://{}\r\n", path.display()).into_bytes(),
    });
    ui.update();

    assert_eq!(source.attachment_puts.borrow().len(), 1);
    assert_eq!(
        source.attachment_puts.borrow()[0].0,
        "dropped.png",
        "the dropped file is uploaded with its filename"
    );
    assert!(
        buffer.text.get_untracked().contains("![[id:att-0]]"),
        "the embed is inserted at the drop point: {:?}",
        buffer.text.get_untracked()
    );
    assert!(buffer.dirty.get());
    assert!(
        find_image_node().is_some(),
        "the dropped image is drawn after the upload"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_failed_attachment_drop_shows_a_short_error() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let body = buffer.text.get_untracked();

    // Over the 10 MiB limit: the size check rejects it before reading.
    let big = write_temp_png("big.png", &[]);
    let file = std::fs::OpenOptions::new().write(true).open(&big).unwrap();
    file.set_len(MAX_ATTACHMENT_BYTES as u64 + 1).unwrap();
    state.insert_attachment_files(
        "p1",
        std::slice::from_ref(&big),
        Some(body.len()),
        buffer.primary.editor,
    );
    ui.update();
    assert!(source.attachment_puts.borrow().is_empty());
    assert_eq!(
        state.attachment_error.get_untracked().as_deref(),
        Some("10 MiB を超えています")
    );
    assert!(visible_text().contains("10 MiB を超えています"));
    assert_eq!(buffer.text.get_untracked(), "intro\n\n");

    // Unsupported format.
    let text = write_temp_png("note.txt", b"hello");
    state.insert_attachment_files(
        "p1",
        std::slice::from_ref(&text),
        Some(body.len()),
        buffer.primary.editor,
    );
    ui.update();
    assert!(source.attachment_puts.borrow().is_empty());
    assert_eq!(
        state.attachment_error.get_untracked().as_deref(),
        Some("対応していないファイルです")
    );
    assert!(visible_text().contains("対応していないファイルです"));
    assert_eq!(buffer.text.get_untracked(), "intro\n\n");

    // Upload failure.
    source.fail_attachment_put.set(true);
    let png = write_temp_png("failed.png", &tiny_png(2, 2));
    state.insert_attachment_files(
        "p1",
        std::slice::from_ref(&png),
        Some(body.len()),
        buffer.primary.editor,
    );
    ui.update();
    assert_eq!(
        state.attachment_error.get_untracked().as_deref(),
        Some("添付を保存できません")
    );
    assert!(visible_text().contains("添付を保存できません"));
    assert_eq!(buffer.text.get_untracked(), "intro\n\n");
    assert!(!buffer.dirty.get(), "a failed drop leaves the body clean");

    let _ = std::fs::remove_dir_all(big.parent().unwrap());
    let _ = std::fs::remove_dir_all(text.parent().unwrap());
    let _ = std::fs::remove_dir_all(png.parent().unwrap());
}

#[test]
fn an_external_update_clears_undo_history() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    type_text(&mut ui, "x");
    let buffer = buffer_of(&state, "p1");
    assert_eq!(buffer.text.get_untracked(), "xfirst");
    state.save_active();
    ui.update();
    assert!(!buffer.dirty.get());

    source.external_save("p1", "server");
    state.refresh_summaries();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "server");

    shortcut(&mut ui, "z");
    ui.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "server",
        "undo must not bring back the pre-update body"
    );
}

#[test]
fn a_held_external_update_is_dropped_when_the_user_edits_during_preedit() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));

    let workspace = source.workspace("p1").expect("workspace");
    state.apply_workspace_to_buffer("p1", workspace);
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "old body");

    // The composition settles and the user keeps typing before the deferred
    // install runs: the old read must not overwrite the new text.
    ime_preedit(&mut ui, None);
    type_text(&mut ui, "x");
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    assert_eq!(buffer.text.get_untracked(), "xold body");
}

#[test]
fn editing_above_a_fold_keeps_the_fold_on_the_same_line() {
    let source = FakeSource::new(&[("p1", "Alpha", "intro\n- a\n  - b\n")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let folded = state.tabs.get_untracked()[0].folded;
    folded.set(vec![6]);
    let buffer = buffer_of(&state, "p1");
    buffer.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "X");
    assert_eq!(buffer.text.get_untracked(), "Xintro\n- a\n  - b\n");
    assert_eq!(
        folded.get_untracked(),
        vec![7],
        "the fold follows its line after an edit above it"
    );
}

#[test]
fn flush_all_saves_pinned_buffers_outside_any_tab() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "old")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = state.buffer_for("p2");
    *buffer.saved_body.borrow_mut() = "old".to_owned();
    buffer.loaded.set(true);
    buffer.rev.set(1);
    buffer.text.set("draft".to_owned());
    state.on_buffer_change("p2", "draft");
    assert!(buffer.dirty.get());

    assert!(state.flush_all());
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p2".to_owned(), 1, "draft".to_owned())],
        "window close flushes a buffer no tab reaches"
    );

    let buffer = state.buffer_for("p2");
    *buffer.saved_body.borrow_mut() = "draft".to_owned();
    buffer.loaded.set(true);
    buffer.rev.set(2);
    buffer.text.set("again".to_owned());
    state.on_buffer_change("p2", "again");
    source.fail_save.set(true);
    assert!(!state.flush_all(), "a failed save prevents close");
}

#[test]
fn a_temporary_embed_failure_is_retried_after_the_source_recovers() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    source.external_save("p2", "new body");
    source.fail_load.set(true);
    state.refresh_summaries();
    ui.update();
    let entry = p1
        .embeds
        .get_untracked()
        .get("page:id:p2")
        .cloned()
        .expect("the failed target is still cached");
    assert_eq!(entry.state, EmbedState::Unresolved);
    assert_eq!(entry.rev, None, "a failed read carries no revision");

    source.fail_load.set(false);
    state.refresh_summaries();
    ui.update();
    let entry = p1
        .embeds
        .get_untracked()
        .get("page:id:p2")
        .cloned()
        .expect("the recovered target is cached");
    assert!(
        matches!(entry.state, EmbedState::Resolved(_)),
        "the target resolves again after recovery"
    );
}

#[test]
fn closing_the_calendar_does_not_steal_focus_from_the_chooser() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Dup]]"),
        ("a", "Dup", "alpha"),
        ("b", "Dup", "beta"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    click_editor_text(&mut ui, &state, "p1", 0, "Dup", Modifiers::default());
    ui.update();
    assert!(state.chooser.get_untracked().is_some());
    let chooser_focus = focused_node();

    state.open_calendar();
    ui.update();
    state.close_calendar();
    ui.update();
    assert_eq!(
        focused_node(),
        chooser_focus,
        "the still-open chooser keeps focus"
    );
    assert_ne!(focused_node(), buffer_of(&state, "p1").host.get());
}

#[test]
fn save_and_close_flush_an_uncommitted_title_draft() {
    let source = FakeSource::new(&[("p1", "Alpha", "first"), ("p2", "Beta", "second")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.title_draft.set("New".to_owned());
    state.save_active();
    ui.update();
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 1, "New".to_owned())]
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "New");

    state.open("p2", "Beta", "page", true);
    ui.update();
    let p2 = buffer_of(&state, "p2");
    p2.title_draft.set("Renamed".to_owned());
    state.close_tab(1);
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(
        source.title_updates.borrow().last(),
        Some(&("p2".to_owned(), 1, "Renamed".to_owned()))
    );
}

#[test]
fn refresh_summaries_updates_a_clean_open_tab_body_but_keeps_a_draft() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.external_save("p1", "external body");
    state.refresh_summaries();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "external body");
    assert_eq!(buffer.rev.get(), 2);

    source.external_save("p1", "newer external");
    buffer.text.set("draft".to_owned());
    state.on_buffer_change("p1", "draft");
    state.refresh_summaries();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "draft");
}

#[test]
fn saving_updates_the_summary_excerpt_and_revision_and_keeps_counts() {
    let source = FakeSource::new(&[("p1", "Alpha", "old")]);
    let base = source.summary("p1");
    let linked = |id: &str| Summary {
        id: id.to_owned(),
        title: id.to_owned(),
        ..base.clone()
    };
    source.set_links(
        "p1",
        Links {
            outgoing: vec![linked("o1"), linked("o2"), linked("o3")],
            backlinks: vec![linked("i1"), linked("i2"), linked("i3"), linked("i4")],
            ..Links::default()
        },
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("fresh body text".to_owned());
    state.on_buffer_change("p1", "fresh body text");
    state.save_active();
    ui.update();
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == "p1")
        .expect("summary");
    assert_eq!(summary.rev, 2);
    assert!(summary.excerpt.contains("fresh body text"));
    assert_eq!(summary.outgoing_count, Some(3));
    assert_eq!(summary.backlinks_count, Some(4));
}

#[test]
fn an_embed_occurrence_survives_an_edit_above_and_is_pruned_when_removed() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n\n![[id:p2]]\n"),
        ("p2", "Two", "body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let keys_before: Vec<String> = p2.embed_views.borrow().keys().cloned().collect();
    assert_eq!(keys_before.len(), 2);

    p1.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "X");
    ui.update();
    let keys_after: Vec<String> = p2.embed_views.borrow().keys().cloned().collect();
    assert_eq!(
        keys_after, keys_before,
        "editing above keeps the occurrences"
    );

    p1.text.set("intro\n\n![[id:p2]]\n".to_owned());
    state.on_buffer_change("p1", "intro\n\n![[id:p2]]\n");
    ui.update();
    assert_eq!(
        p2.embed_views.borrow().len(),
        1,
        "a removed occurrence's view handles are pruned"
    );
}

#[test]
fn a_title_error_does_not_rebuild_the_title_input() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let input = find_edit_node("Alpha").expect("title input");
    with_doc(|document| document.pending_focus = Some(Some(input)));
    ui.update();
    buffer
        .title_error
        .set(Some("タイトルを変更できません".to_owned()));
    ui.update();
    assert_eq!(find_edit_node("Alpha"), Some(input));
    assert_eq!(focused_node(), Some(input));
}

#[test]
fn closing_a_modal_returns_focus_to_the_embed_editor() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    ui.update();
    assert_eq!(focused_node(), view.host.get());

    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(
        focused_node(),
        view.host.get(),
        "focus returns to the embed occurrence, not the tab body"
    );
}

#[test]
fn a_body_and_title_conflict_overwrites_the_title_even_when_unchanged() {
    let source = FakeSource::new(&[("p1", "Old", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.external_save("p1", "server body");
    *source.conflict_fields.borrow_mut() = vec!["body", "title"];
    source.conflict_save.set(true);
    state.save_document("p1");
    ui.update();
    assert!(buffer.conflict.get_untracked().is_some());

    source.conflict_save.set(false);
    state.resume_save("p1");
    ui.update();
    assert_eq!(buffer.conflict.get_untracked(), None);
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 3, "Old".to_owned())],
        "the title is written even when its draft equals the committed title"
    );
}

#[test]
fn link_titles_ignore_snippets_and_attachments() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let base = source.summary("p1");
    source.summaries.borrow_mut().push(Summary {
        id: "s1".to_owned(),
        content_type: "snippet".to_owned(),
        title: "SnippetTitle".to_owned(),
        aliases: vec!["SnippetAlias".to_owned()],
        ..base
    });
    let state = FolioState::new(source.clone(), true);
    assert!(state.titles.borrow().contains("One"));
    assert!(!state.titles.borrow().contains("SnippetTitle"));
    assert!(!state.titles.borrow().contains("SnippetAlias"));
}

#[test]
fn new_page_rebuilds_the_known_titles() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.new_page();
    ui.update();
    assert!(
        state.titles.borrow().contains("無題のページ"),
        "the new page's title is immediately known to link decoration"
    );
}

#[test]
fn shift_click_on_an_unresolved_link_opens_a_new_window_with_the_created_page() {
    let source = FakeSource::new(&[("p1", "One", "[[Missing]]")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    click_editor_text(
        &mut ui,
        &state,
        "p1",
        0,
        "Missing",
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    // The current window is unchanged; the link opened in a new window.
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.tabs.get_untracked()[0].id, "p1");
    assert_eq!(source.summaries.borrow().len(), 2);
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "Shift+click asks for one new window");
    assert_eq!(opens[0].options.title, "Folio");
    assert!(
        opens[0].options.top_level,
        "the new window outlives its opener"
    );
    let all_tabs = state.all_tabs();
    assert_eq!(all_tabs.len(), 2, "the new window has its own tab");
    assert!(all_tabs.iter().any(|tab| tab.id == "p1"));
    let created = source
        .summaries
        .borrow()
        .iter()
        .find(|summary| summary.title == "Missing")
        .cloned()
        .expect("the link created a page");
    let created_tab = all_tabs
        .iter()
        .find(|tab| tab.id == created.id)
        .expect("the new window shows the created page");
    assert_eq!(created_tab.title, "Missing");
    assert_eq!(created_tab.kind, "page");
    assert!(state.chooser.get_untracked().is_none());
}

#[test]
fn shift_click_on_a_resolved_link_opens_it_in_a_new_window_without_moving_the_current_one() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    click_editor_text(
        &mut ui,
        &state,
        "p1",
        0,
        "Two",
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1);
    let all = state.all_tabs();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|tab| tab.id == "p2"));
    assert!(
        all.iter().any(|tab| tab.id == "p1"),
        "the opener window keeps its own tab"
    );
}

#[test]
fn go_history_to_a_tab_already_open_still_advances_the_source_history_index() {
    let source = FakeSource::new(&[
        ("p1", "One", "one"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", false);
    state.open("p3", "Three", "page", false);
    state.open("p2", "Two", "page", true);
    state.switch_tab(0);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p3"));
    assert_eq!(state.tabs.get_untracked()[0].history_index, 2);

    state.go_history(0, 1);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
    assert_eq!(
        state.tabs.get_untracked()[0].history_index,
        1,
        "the tab the user came from advances its history index"
    );
}

#[test]
fn a_failed_metadata_refresh_syncs_the_connection_status() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    source.fail_load.set(true);
    state.refresh_buffer_meta("p1");
    assert_eq!(state.status.get_untracked(), Source::Offline);
}

#[test]
fn a_fragment_link_scrolls_to_the_named_heading() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Two#Sec]]"),
        ("p2", "Two", "# Top\n\ntext\n\n# Sec\n\nend"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    click_editor_text(&mut ui, &state, "p1", 0, "Two#Sec", Modifiers::default());
    ui.update();
    let p2 = buffer_of(&state, "p2");
    let focus = p2.editor.with(|editor| editor.focus).expect("editor");
    assert_eq!(
        focus, 13,
        "the caret lands on the start of the `# Sec` heading line"
    );
}

#[test]
fn modal_keys_work_even_when_focus_fell_outside_the_palette() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "other")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open_palette();
    ui.update();
    assert!(state.palette_items.get_untracked().len() > 1);
    buffer_of(&state, "p1").host.focus();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    ui.update();
    assert_eq!(
        focused_node(),
        state.palette_input.get(),
        "a key brings focus back into the open modal"
    );
}

#[test]
fn an_attachment_with_a_mismatched_binding_does_not_render() {
    let source = FakeSource::new(&[("p1", "One", "![[id:att-1]]\n")]);
    source.add_attachment("att-1", "pic.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment").page;
        let binding = page
            .attributes
            .iter_mut()
            .find(|attribute| attribute.namespace == "attachment" && attribute.key == "binding")
            .expect("binding attribute");
        binding.value = json!("00".repeat(32));
    }
    let state = FolioState::new(source.clone(), true);
    let _ui = mount(state.clone());
    assert!(
        find_image_node().is_none(),
        "bytes whose binding does not match the Content are rejected"
    );
}
#[test]
fn two_windows_share_one_document_buffer_and_edits_reach_both() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let b1 = buffer_of(&state1, "p1");
    let b2 = buffer_of(&state2, "p1");
    assert!(Rc::ptr_eq(&b1, &b2), "one DocumentBuffer per ContentId");
    assert_eq!(b1.views.borrow().len(), 2, "each window has its own view");
    assert_ne!(
        b1.primary.host,
        b2.views.borrow().values().last().unwrap().host,
        "the two windows use different editor nodes"
    );
    // Type in window 1 through its primary editor.
    b1.editor.select(0, 0);
    b1.host.focus();
    ui1.update();
    type_text(&mut ui1, "X");
    ui1.update();
    assert_eq!(b2.text.get_untracked(), "Xbody");
    ui2.update();
    let second = b2
        .views
        .borrow()
        .values()
        .find(|view| !Rc::ptr_eq(view, &b2.primary))
        .cloned()
        .expect("second view");
    assert_eq!(
        second
            .editor
            .with(|editor| (*editor.text).clone())
            .as_deref(),
        Some("Xbody"),
        "the other window's editor shows the shared edit immediately"
    );
}

#[test]
fn windows_keep_independent_tabs_history_and_modals() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let _ui2 = mount(state2.clone());
    state1.open("p2", "Two", "page", true);
    ui1.update();
    assert_eq!(state1.tabs.get_untracked().len(), 2);
    assert_eq!(
        state2.tabs.get_untracked().len(),
        1,
        "the other window's tabs are its own"
    );
    assert_eq!(state2.tabs.get_untracked()[0].id, "p1");
    state1.open("p2", "Two", "page", false);
    ui1.update();
    assert_eq!(state1.active_id_untracked().as_deref(), Some("p2"));
    assert_eq!(
        state2.active_id_untracked().as_deref(),
        Some("p1"),
        "switching tabs in one window does not move the other"
    );
    state1.open_palette();
    ui1.update();
    assert!(state1.palette_open.get_untracked());
    assert!(!state2.palette_open.get_untracked());
    state2.open_calendar();
    assert!(state2.calendar_open.get_untracked());
    assert!(!state1.calendar_open.get_untracked());
}

#[test]
fn ctrl_shift_t_restores_a_closed_tab_and_focuses_an_open_one() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    ui.update();
    let index = state.find_tab("p2").expect("p2 tab");
    state.close_tab(index);
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 1);
    shortcut_with(
        &mut ui,
        "t",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    let tabs = state.tabs.get_untracked();
    assert_eq!(tabs.len(), 2, "Ctrl+Shift+T restores the closed tab");
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
    // Restoring again while it is open focuses the existing tab instead.
    shortcut_with(
        &mut ui,
        "t",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
}

#[test]
fn closed_tabs_are_shared_across_windows() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source.clone(), true);
    let _ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let _ui2 = mount(state2.clone());
    state1.open("p2", "Two", "page", true);
    let index = state1.find_tab("p2").expect("p2 tab");
    state1.close_tab(index);
    assert_eq!(state2.tabs.get_untracked().len(), 1);
    state2.reopen_closed_tab();
    assert_eq!(
        state1.tabs.get_untracked().len(),
        2,
        "a tab closed in another window returns to that window"
    );
    assert_eq!(state1.active_id_untracked().as_deref(), Some("p2"));
    assert_eq!(
        state2.tabs.get_untracked().len(),
        1,
        "the window that pressed Ctrl+Shift+T does not keep the tab"
    );
}

#[test]
fn closing_one_window_keeps_the_other_windows_view_state() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state1 = FolioState::new(source.clone(), false);
    let _ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let second_view = buffer
        .views
        .borrow()
        .values()
        .find(|view| !Rc::ptr_eq(view, &buffer.primary))
        .cloned()
        .expect("second window's view");
    assert!(state1.close_window());
    assert_eq!(state1.core.windows.borrow().len(), 1);
    let session = source.session().expect("session after closing one window");
    assert_eq!(session.windows.len(), 1, "the surviving window is saved");
    assert_eq!(session.windows[0].tabs.len(), 1);
    assert_eq!(session.windows[0].tabs[0].id, "p1");
    assert_eq!(state2.tabs.get_untracked().len(), 1);
    assert!(Rc::ptr_eq(&buffer_of(&state2, "p1"), &buffer));
    assert!(
        buffer
            .views
            .borrow()
            .values()
            .any(|view| view.host == second_view.host),
        "the remaining window's editor handles stay attached"
    );
    let handles = buffer.all_view_handles();
    assert_eq!(handles.len(), 1);
    assert!(
        handles.iter().all(|(_, host)| *host != buffer.primary.host),
        "the disposed primary view is no longer handed out"
    );
    // The surviving window still edits through its own UI editor.
    second_view.editor.select(0, 0);
    second_view.host.focus();
    ui2.update();
    type_text(&mut ui2, "X");
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "Xbody");
    assert_eq!(
        second_view
            .editor
            .with(|editor| (*editor.text).clone())
            .as_deref(),
        Some("Xbody")
    );
    // Closing the last window leaves no windows registered (the app ends).
    assert!(state2.close_window());
    assert_eq!(state2.core.windows.borrow().len(), 0);
    let session = source
        .session()
        .expect("session after closing the last window");
    assert!(session.windows.is_empty());
    assert_eq!(
        session.tabs.len(),
        1,
        "the last window's tabs are kept as the session fallback"
    );
    assert_eq!(session.tabs[0].id, "p1");
    assert!(
        source
            .saves
            .borrow()
            .iter()
            .any(|(id, _, body)| id == "p1" && body == "Xbody"),
        "the last window close flushes its dirty edit"
    );
    let restored = FolioState::new(source.clone(), false);
    assert_eq!(restored.tabs.get_untracked().len(), 1);
    assert_eq!(restored.tabs.get_untracked()[0].id, "p1");
}

#[test]
fn an_edit_in_one_window_maps_the_other_windows_cursor() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let second_view = buffer
        .views
        .borrow()
        .values()
        .find(|view| !Rc::ptr_eq(view, &buffer.primary))
        .cloned()
        .expect("second view");
    // Select in window 2 while window 2 is the current document, then type
    // into window 1. The shared signal's bound editors map their own caret
    // per text-buffer §4.1 without stealing focus or scroll.
    second_view.editor.select(2, 2);
    assert_eq!(
        second_view
            .editor
            .with(|editor| (editor.anchor, editor.focus)),
        Some((2, 2))
    );
    buffer.host.focus();
    ui1.update();
    type_text(&mut ui1, "X");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "Xbody", "typed");
    let (anchor, focus) = second_view
        .editor
        .with(|editor| (editor.anchor, editor.focus))
        .expect("second editor");
    assert_eq!(
        (anchor, focus),
        (3, 3),
        "the other view's caret follows the insertion"
    );
    assert_eq!(
        focused_node(),
        buffer.primary.host.get(),
        "the other window's focus is not stolen"
    );
}

#[test]
fn session_restore_reopens_every_saved_window() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source.clone(), false);
    let _ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p2", "Two", "page");
    let _ui2 = mount(state2.clone());
    state1.persist_session();
    let _ = anti_webui::core::window::take_opens();
    let restored = FolioState::new(source.clone(), false);
    assert_eq!(restored.tabs.get_untracked().len(), 1);
    assert_eq!(restored.tabs.get_untracked()[0].id, "p1");
    let mut ui = mount(restored.clone());
    ui.update();
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "the second saved window is reopened");
    let all = restored.all_tabs();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|tab| tab.id == "p2"));
}

#[test]
fn a_second_window_focuses_and_jumps_with_its_own_view() {
    let source = FakeSource::new(&[
        ("p1", "One", "# Top\n\ntext\n\n# Sec\n\nend"),
        ("p2", "Two", "two body"),
    ]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    state1.open("p2", "Two", "page", true);
    ui1.update();
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    state2.open("p2", "Two", "page", true);
    ui2.update();

    let p1 = buffer_of(&state1, "p1");
    let p1_second = second_view(&p1);
    let p2 = buffer_of(&state1, "p2");
    let p2_second = second_view(&p2);
    assert_ne!(p1_second.host, p1.primary.host);
    assert_ne!(p2_second.host, p2.primary.host);
    let sec = p1.text.get_untracked().find("# Sec").expect("heading");

    state2.focus_active_editor();
    ui2.update();
    assert_eq!(focused_node(), p1_second.host.get());

    state2.jump_to_fragment("Sec");
    ui2.update();
    assert_eq!(
        p1_second.editor.with(|editor| editor.focus),
        Some(sec),
        "the heading jump selects in this window's editor"
    );
    assert_eq!(focused_node(), p1_second.host.get());

    // Switching the active tab in window 2 focuses window 2's view of p2,
    // not the view window 1 mounted first.
    let p2_index = state2.find_tab("p2").expect("p2 tab");
    state2.switch_tab(p2_index);
    ui2.update();
    assert_eq!(focused_node(), p2_second.host.get());
    let p1_index = state2.find_tab("p1").expect("p1 tab");
    state2.switch_tab(p1_index);
    ui2.update();
    assert_eq!(focused_node(), p1_second.host.get());

    // Closing window 1 disposes the primary handles; window 2 still focuses
    // and jumps through its own view.
    assert!(state1.close_window());
    assert!(
        !p1.views
            .borrow()
            .values()
            .any(|view| view.host == p1.primary.host),
        "the closed window's primary view is discarded"
    );
    state2.root.blur();
    ui2.update();
    state2.focus_active_editor();
    ui2.update();
    assert_eq!(focused_node(), p1_second.host.get());
    p1_second.editor.select(0, 0);
    state2.jump_to_fragment("Sec");
    ui2.update();
    assert_eq!(p1_second.editor.with(|editor| editor.focus), Some(sec));
    assert_eq!(focused_node(), p1_second.host.get());
}

#[test]
fn a_second_window_inserts_attachments_through_its_own_editor() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state1 = FolioState::new(source.clone(), true);
    let _ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let view = second_view(&buffer);
    let first = write_temp_png("first.png", &tiny_png(2, 2));
    state2.insert_attachment_files(
        "p1",
        std::slice::from_ref(&first),
        Some(buffer.text.get_untracked().len()),
        view.editor,
    );
    ui2.update();
    assert!(buffer.text.get_untracked().contains("![[id:att-0]]"));
    assert_eq!(
        view.editor.with(|editor| (*editor.text).clone()).as_deref(),
        Some(buffer.text.get_untracked().as_str())
    );

    assert!(state1.close_window());
    let second = write_temp_png("second.png", &tiny_png(2, 2));
    let end = view.editor.text().len();
    state2.insert_attachment_files("p1", std::slice::from_ref(&second), Some(end), view.editor);
    ui2.update();
    assert!(
        buffer.text.get_untracked().contains("![[id:att-1]]"),
        "the remaining window still inserts after the first closes"
    );
    assert_eq!(
        view.editor.with(|editor| (*editor.text).clone()).as_deref(),
        Some(buffer.text.get_untracked().as_str())
    );
    let _ = std::fs::remove_dir_all(first.parent().unwrap());
    let _ = std::fs::remove_dir_all(second.parent().unwrap());
}

#[test]
fn a_loaded_page_keeps_its_title_and_kind_in_a_new_window_and_restore() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    {
        let mut summaries = source.summaries.borrow_mut();
        summaries
            .iter_mut()
            .find(|summary| summary.id == "p1")
            .unwrap()
            .content_type = "note".to_owned();
    }
    source
        .workspaces
        .borrow_mut()
        .get_mut("p1")
        .unwrap()
        .page
        .content_type = "note".to_owned();
    let state1 = FolioState::new(source.clone(), true);
    let _ui1 = mount(state1.clone());
    assert!(buffer_of(&state1, "p1").loaded.get());

    let new_window = state1.window_opening("p1", "WRONG", "snippet");
    let tab = &new_window.tabs.get_untracked()[0];
    assert_eq!(tab.title, "One", "not the ContentId");
    assert_eq!(tab.kind, "note", "not the fallback page kind");

    let opened = FolioState::new_window_state(state1.core.clone());
    opened.open("p1", "WRONG", "snippet", false);
    let tab = &opened.tabs.get_untracked()[0];
    assert_eq!(tab.title, "One");
    assert_eq!(tab.kind, "note");

    let restored = FolioState::new_window_state(state1.core.clone());
    assert!(restored.restore_window(SessionWindow {
        id: 0,
        tabs: vec![SessionTab {
            id: "p1".to_owned(),
            title: "WRONG".to_owned(),
            kind: "snippet".to_owned(),
            scroll: 0.0,
            outline: 0,
        }],
        active: 0,
    }));
    let tab = &restored.tabs.get_untracked()[0];
    assert_eq!(tab.title, "One");
    assert_eq!(tab.kind, "note");
}

#[test]
fn deleting_a_page_removes_it_from_every_window_and_closed_tabs() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "other")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());

    // Window 2 has p2 with p1 in its history and another p1 tab active.
    state2.open("p2", "Two", "page", false);
    ui2.update();
    state2.open("p1", "One", "page", true);
    ui2.update();
    state2.switch_to_id("p1");
    ui2.update();
    assert_eq!(state2.active_id_untracked().as_deref(), Some("p1"));

    // Window 1 keeps p2 and records p1 as closed.
    state1.open("p2", "Two", "page", true);
    ui1.update();
    let p1_in_state1 = state1.find_tab("p1").expect("p1 tab");
    state1.close_tab(p1_in_state1);
    ui1.update();
    assert!(
        state1
            .closed_tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1")
    );

    state2.open_delete();
    state2.confirm_delete();
    ui2.update();

    assert_eq!(source.deletes.borrow().as_slice()[0].0, "p1");
    assert!(state1.find_tab("p1").is_none());
    assert!(state2.find_tab("p1").is_none());
    assert_eq!(state2.active_id_untracked().as_deref(), Some("p2"));
    assert!(
        state2
            .tabs
            .get_untracked()
            .iter()
            .all(|tab| !tab.history.iter().any(|entry| entry == "p1")),
        "no window's history keeps the deleted id"
    );
    assert!(
        state1
            .tabs
            .get_untracked()
            .iter()
            .all(|tab| !tab.history.iter().any(|entry| entry == "p1"))
    );
    assert!(
        !state1
            .closed_tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1"),
        "closed-tab history drops the deleted page"
    );
    assert!(state1.buffer("p1").is_none());
    assert!(state2.buffer("p1").is_none());
    assert!(state1.buffer("p2").is_some());
    assert!(state2.buffer("p2").is_some());
}

#[test]
fn discarding_a_view_cleans_embed_handles_in_other_buffers() {
    let source = FakeSource::new(&[
        ("p1", "Host One", "intro\n\n![[id:p2]]\n"),
        ("p3", "Host Three", "intro\n\n![[id:p2]]\n"),
        ("p2", "Target", "target body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p3", "Host Three", "page", true);
    ui.update();
    let p2 = buffer_of(&state, "p2");
    let view1 = state
        .tabs
        .get_untracked()
        .iter()
        .find(|tab| tab.id == "p1")
        .expect("p1 tab")
        .view_id
        .clone();
    let view3 = state
        .tabs
        .get_untracked()
        .iter()
        .find(|tab| tab.id == "p3")
        .expect("p3 tab")
        .view_id
        .clone();
    assert_eq!(
        p2.embed_views.borrow().len(),
        2,
        "each host tab's view has its own embed handles"
    );
    assert!(
        p2.embed_views
            .borrow()
            .keys()
            .any(|path| path.contains(&format!("@{view1}/")))
    );

    let p1_index = state.find_tab("p1").expect("p1 tab");
    state.close_tab(p1_index);
    ui.update();
    let paths: Vec<String> = p2.embed_views.borrow().keys().cloned().collect();
    assert!(
        paths
            .iter()
            .all(|path| !path.contains(&format!("@{view1}/"))),
        "the closed tab's embed handles are removed from the target buffer"
    );
    assert!(
        paths
            .iter()
            .any(|path| path.contains(&format!("@{view3}/"))),
        "the surviving tab's embed handles stay"
    );
}

#[test]
fn foreign_sync_is_ignored_for_on_change_but_stays_in_undo() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let view = second_view(&buffer);

    buffer.primary.host.focus();
    ui1.update();
    type_text(&mut ui1, "X");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "Xbody");
    assert_eq!(
        buffer.save_generation.get(),
        1,
        "the synced view's duplicate on_change does not advance the generation again"
    );

    // anti-webui's bound-signal effect calls set_text on the other editor,
    // which records an undo step there. Undo in the untouched window
    // therefore reverts the edit made in the first window.
    view.host.focus();
    ui2.update();
    shortcut(&mut ui2, "z");
    ui2.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "body",
        "the programmatic sync is recorded in the other view's undo history"
    );
}

#[test]
fn cursor_mapping_covers_deletions_replacements_and_appends() {
    let source = FakeSource::new(&[("p1", "One", "abcdef")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let view = second_view(&buffer);

    view.editor.select(3, 3);
    buffer.primary.editor.replace(1..2, "");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "acdef");
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((2, 2)),
        "a caret after a deletion shifts left"
    );

    view.editor.select(2, 2);
    buffer.primary.editor.replace(1..2, "");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "adef");
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((1, 1)),
        "a caret at the end of a deleted range lands at the deletion point"
    );

    view.editor.select(2, 2);
    buffer.primary.editor.replace(1..3, "XY");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "aXYf");
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((3, 3)),
        "a caret inside a replaced range moves to the insertion end"
    );

    view.editor.select(4, 4);
    buffer.primary.editor.replace(4..4, "Z");
    ui1.update();
    ui2.update();
    assert_eq!(buffer.text.get_untracked(), "aXYfZ");
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((5, 5)),
        "a caret at the end follows an append"
    );
}

#[test]
fn cursor_mapping_rounds_to_grapheme_cluster_boundaries() {
    let source = FakeSource::new(&[("p1", "One", "e\u{301}x")]);
    let state1 = FolioState::new(source.clone(), true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let mut ui2 = mount(state2.clone());
    let buffer = buffer_of(&state1, "p1");
    let view = second_view(&buffer);

    view.editor.select(1, 1);
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 0)),
        "a caret inside a combining sequence snaps to the grapheme start"
    );
    buffer.text.set("e\u{302}x".to_owned());
    ui1.update();
    ui2.update();
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 0)),
        "the mapped caret stays on a grapheme boundary"
    );

    buffer.text.set("👍🏽x".to_owned());
    ui1.update();
    ui2.update();
    view.editor.select(4, 4);
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 0)),
        "a caret inside an emoji sequence snaps to the grapheme start"
    );
    buffer.text.set("😁🏽x".to_owned());
    ui1.update();
    ui2.update();
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 0)),
        "the mapped caret never enters the middle of a grapheme cluster"
    );
}

#[test]
fn closed_tabs_survive_restart_and_reopen_with_ctrl_shift_t() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), false);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    ui.update();
    let index = state.find_tab("p2").expect("p2 tab");
    state.close_tab(index);
    ui.update();
    assert_eq!(state.closed_tabs.get_untracked().len(), 1);

    let restored = FolioState::new(source.clone(), false);
    let mut ui2 = mount(restored.clone());
    ui2.update();
    assert_eq!(
        restored.closed_tabs.get_untracked().len(),
        1,
        "closed-tab history is restored from the session"
    );
    shortcut_with(
        &mut ui2,
        "t",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui2.update();
    assert_eq!(restored.tabs.get_untracked().len(), 2);
    assert_eq!(restored.active_id_untracked().as_deref(), Some("p2"));
}

#[test]
fn ctrl_shift_t_restores_the_closed_tabs_history_for_alt_left_and_right() {
    let source = FakeSource::new(&[
        ("p1", "One", "one"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), false);
    let _ui = mount(state.clone());
    state.open_page("p2", "Two", "page");
    state.open_page("p3", "Three", "page");
    assert_eq!(state.active_id().as_deref(), Some("p3"));
    // A second tab is needed so the tab holding this history can be closed.
    state.open("p1", "One", "page", true);
    let index = state.find_tab("p3").expect("p3 tab");
    state.close_tab(index);
    assert!(state.find_tab("p3").is_none());

    let restored = FolioState::new(source.clone(), false);
    let mut ui = mount(restored.clone());
    shortcut_with(
        &mut ui,
        "t",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(restored.active_id().as_deref(), Some("p3"));
    let tab = restored
        .tabs
        .get_untracked()
        .into_iter()
        .find(|tab| tab.id == "p3")
        .expect("restored p3 tab");
    assert_eq!(tab.history, vec!["p1", "p2", "p3"]);
    assert_eq!(tab.history_index, 2);
    assert_eq!(tab.history_scroll.len(), 3);

    press_named(
        &mut ui,
        NamedKey::ArrowLeft,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(
        restored.active_id().as_deref(),
        Some("p2"),
        "Alt+Left walks the restored back history"
    );
    press_named(
        &mut ui,
        NamedKey::ArrowRight,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(
        restored.active_id().as_deref(),
        Some("p3"),
        "Alt+Right walks the restored forward history"
    );
}

#[test]
fn closed_tab_history_is_capped() {
    let source = FakeSource::new(&[("p1", "One", "one")]);
    let state = FolioState::new(source, true);
    for index in 0..MAX_CLOSED_TABS + 5 {
        state.push_closed_tab(ClosedTab {
            id: format!("p{index}"),
            title: format!("Page {index}"),
            kind: "page".to_owned(),
            window_id: None,
            history: Vec::new(),
            history_scroll: Vec::new(),
            history_index: 0,
        });
    }
    let tabs = state.closed_tabs.get_untracked();
    assert_eq!(tabs.len(), MAX_CLOSED_TABS);
    assert_eq!(tabs.first().unwrap().id, "p5");
    assert_eq!(tabs.last().unwrap().id, format!("p{}", MAX_CLOSED_TABS + 4));
}

#[test]
fn closing_one_window_ignores_another_windows_save_failure() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source.clone(), true);
    let _ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let _ui2 = mount(state2.clone());
    state2.open("p2", "Two", "page", true);
    let p2 = buffer_of(&state2, "p2");
    p2.text.set("draft".to_owned());
    state2.on_buffer_change("p2", "draft");
    source.fail_save.set(true);

    assert!(
        state1.close_window(),
        "a failing save in another window does not block this window"
    );
    assert_eq!(state1.core.windows.borrow().len(), 1);
    assert!(p2.dirty.get());
    assert!(
        !state2.close_window(),
        "the last window still flushes every buffer before closing"
    );
    assert_eq!(state2.core.windows.borrow().len(), 1);
    source.fail_save.set(false);
    assert!(state2.close_window());
}

#[test]
fn ctrl_shift_t_reopens_a_closed_tab_in_its_original_window() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source, true);
    let state2 = state1.window_opening("p1", "One", "page");
    state1.open("p2", "Two", "page", true);
    assert!(state1.find_tab("p2").is_some());
    state1.close_tab_by_id("p2");
    assert!(state1.find_tab("p2").is_none());

    state2.reopen_closed_tab();

    assert!(
        state1.find_tab("p2").is_some(),
        "the tab returns to the window it was closed in"
    );
    assert!(
        state2.find_tab("p2").is_none(),
        "another window does not take the tab"
    );
}

#[test]
fn ctrl_shift_t_creates_a_window_when_the_origin_window_is_gone() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state1 = FolioState::new(source, true);
    let state2 = state1.window_opening("p1", "One", "page");
    let origin = state1.window_id;
    state1.open("p2", "Two", "page", true);
    state1.close_tab_by_id("p2");
    assert!(state1.close_window());
    assert!(
        !state1
            .core
            .windows
            .borrow()
            .iter()
            .any(|window| window.id == origin)
    );

    state2.reopen_closed_tab();

    let windows = state2.core.windows.borrow();
    let reopened = windows
        .iter()
        .find(|window| window.id == origin)
        .expect("the origin window id is recreated");
    assert!(
        reopened
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1"),
        "the closed tab opens in the recreated window"
    );
}

#[test]
fn minute_label_formats_microseconds_and_ignores_legacy_zero() {
    let utc = ResolvedSettings {
        timezone: Some("UTC".to_owned()),
        ..ResolvedSettings::default()
    };
    let tokyo = ResolvedSettings {
        timezone: Some("Asia/Tokyo".to_owned()),
        ..ResolvedSettings::default()
    };
    assert_eq!(minute_label(0, &utc), None);
    assert_eq!(minute_label(202611221431, &utc), None);
    let formatted = minute_label(1_766_000_000_000_000, &utc).expect("formatted");
    assert_eq!(formatted.len(), 16, "{formatted}");
    assert_eq!(&formatted[4..5], "-");
    assert_eq!(&formatted[10..11], " ");
    assert_eq!(&formatted[13..14], ":");
    assert_eq!(
        minute_label(1_766_000_000_000_000, &tokyo).as_deref(),
        Some("2025-12-18 04:33"),
        "the resolved time zone selects the displayed wall clock"
    );
}

#[test]
fn shift_click_keeps_the_heading_fragment_for_the_new_window() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "## Section\n\nbody")]);
    let state = FolioState::new(source, true);
    let window = state.new_window_for("p2", "Two", "page", Some("Section"));
    assert_eq!(
        window.pending_fragment.borrow().clone(),
        Some(("p2".to_owned(), "Section".to_owned())),
        "a new window waits for its editor before jumping to the heading"
    );
    window.unregister_window(window.window_id);
}

#[test]
fn nested_page_embeds_are_flat_and_only_the_editing_level_bracket_is_accent() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "level two\n\n![[id:p3]]\n"),
        ("p3", "Three", "level three\n\n![[id:p4]]\n"),
        ("p4", "Four", "level four\n\n![[id:p5]]\n"),
        ("p5", "Five", "deep"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.update();

    let find_trimmed = |wanted: &str| -> NodeId {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text.trim_end() == wanted
                {
                    return id;
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            panic!("{wanted:?} drawn in {:?}", visible_text());
        })
    };
    let text_x = |wanted: &str| {
        let node = find_trimmed(wanted);
        with_doc(|document| document.window_rect(node).expect("laid out").x)
    };
    assert_eq!(text_x("Two"), text_x("Three"));
    assert_eq!(text_x("Three"), text_x("Four"));
    assert_eq!(text_x("level two"), text_x("level three"));
    assert_eq!(text_x("level three"), text_x("level four"));

    let brackets = embed_brackets();
    assert_eq!(
        brackets.len(),
        3,
        "three expanded page embeds: {brackets:?}"
    );
    assert!(brackets[0].0 < brackets[1].0 && brackets[1].0 < brackets[2].0);
    assert!(brackets.iter().all(|(_, color)| *color == EMBED_BRACKET));
    let cap_background = |title: &str| {
        let node = find_trimmed(title);
        with_doc(|document| {
            let mut id = node;
            loop {
                let computed = &document.nodes[id].computed;
                if computed.height == Length::Px(40.0) || computed.height == Length::Px(36.0) {
                    return computed.background;
                }
                id = document.nodes[id]
                    .parent
                    .expect("the page embed cap is an ancestor");
            }
        })
    };
    assert_eq!(
        cap_background("Two"),
        Color::TRANSPARENT,
        "the page embed cap has no background"
    );
    assert_eq!(cap_background("Four"), Color::TRANSPARENT);

    // Editing the depth-2 embed lights only its own bracket.
    let level_three = find_trimmed("level three");
    click_node(&mut ui, level_three);
    ui.update();
    let brackets = embed_brackets();
    assert_eq!(brackets.len(), 3);
    assert_eq!(brackets[0].1, EMBED_BRACKET);
    assert_eq!(
        brackets[1].1, EMBED_BRACKET_FOCUS,
        "the depth-2 bracket alone turns accent while depth 2 is edited"
    );
    assert_eq!(brackets[2].1, EMBED_BRACKET);

    // A narrow window reserves a 24px band at the column's left edge and
    // keeps the three brackets on an 8px pitch inside it.
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(720, 900),
        scale: Scale(120),
    });
    ui.update();
    let column_left = text_x("intro");
    let brackets = embed_brackets();
    assert_eq!(brackets.len(), 3);
    assert_eq!(brackets[0].0, column_left);
    assert_eq!(brackets[1].0, column_left + 8);
    assert_eq!(brackets[2].0, column_left + 16);
    assert_eq!(text_x("Two"), column_left + 24 + 34);
    assert_eq!(text_x("Three"), column_left + 24 + 34);
    assert_eq!(text_x("Four"), column_left + 24 + 34);
}

#[test]
fn input_during_a_save_is_kept_for_the_next_plan() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("one".to_owned());
    state.on_buffer_change("p1", "one");

    let callback_state = state.clone();
    let callback_buffer = buffer.clone();
    *source.during_save.borrow_mut() = Some(Box::new(move || {
        callback_buffer.text.set("two".to_owned());
        callback_state.on_buffer_change("p1", "two");
    }));
    state.save_active();

    assert_eq!(buffer.text.get_untracked(), "two");
    assert!(buffer.dirty.get());
    assert_eq!(buffer.saved_body.borrow().as_str(), "one");
    assert!(buffer.pending_write.borrow().is_none());
    assert_eq!(source.save_plans.borrow().len(), 1);
    assert_eq!(source.save_plans.borrow()[0].operations[0].body, "one");
    let first_id = source.save_plans.borrow()[0].request_id.clone();

    state.save_active();
    assert_eq!(source.save_plans.borrow().len(), 2);
    assert_eq!(source.save_plans.borrow()[1].operations[0].body, "two");
    assert_ne!(source.save_plans.borrow()[1].request_id, first_id);
    assert!(!buffer.dirty.get());
}

#[test]
fn an_unknown_save_is_retried_with_the_same_plan_before_new_input() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("one".to_owned());
    state.on_buffer_change("p1", "one");
    source.drop_receipt_once.set(true);
    state.save_active();

    assert_eq!(source.save_attempts.get(), 1);
    assert_eq!(source.save_plans.borrow().len(), 1);
    let first_id = source.save_plans.borrow()[0].request_id.clone();
    assert_eq!(
        buffer.pending_write.borrow().as_deref(),
        Some(first_id.as_str())
    );
    assert!(buffer.dirty.get());

    // The user types while the first outcome is unknown. The new text must
    // not replace the plan that still has to be recovered.
    buffer.text.set("two".to_owned());
    state.on_buffer_change("p1", "two");
    state.save_active();
    assert_eq!(source.save_attempts.get(), 2);
    assert_eq!(source.save_plans.borrow().len(), 2);
    assert_eq!(source.save_plans.borrow()[1].request_id, first_id);
    assert_eq!(source.save_plans.borrow()[1].operations[0].body, "one");
    assert_eq!(buffer.text.get_untracked(), "two");

    // Once the recovered receipt is applied, the newer text becomes its
    // own plan with a new request id.
    state.save_active();
    assert_eq!(source.save_plans.borrow().len(), 3);
    assert_ne!(source.save_plans.borrow()[2].request_id, first_id);
    assert_eq!(source.save_plans.borrow()[2].operations[0].body, "two");
    assert!(!buffer.dirty.get());
}

#[test]
fn a_token_expiry_rebuilds_from_a_fresh_basis_and_can_still_conflict() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("mine".to_owned());
    state.on_buffer_change("p1", "mine");
    source.expire_once.set(true);
    state.save_active();

    assert_eq!(source.save_plans.borrow().len(), 2);
    assert_ne!(
        source.save_plans.borrow()[0].request_id,
        source.save_plans.borrow()[1].request_id
    );
    assert_eq!(source.save_plans.borrow()[1].operations[0].body, "mine");
    assert!(!buffer.dirty.get());
    assert_eq!(source.save_attempts.get(), 2);

    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("mine".to_owned());
    state.on_buffer_change("p1", "mine");
    source.expire_once.set(true);
    source.external_save("p1", "other writer");
    state.save_active();

    assert_eq!(
        source.save_attempts.get(),
        1,
        "a detected conflict is not sent again"
    );
    assert!(buffer.conflict.get_untracked().is_some());
    assert!(buffer.dirty.get());
    assert!(source.save_plans.borrow().len() == 1);
}

#[test]
fn a_cached_basis_is_checked_before_the_first_write() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    source.external_save("p1", "other writer");
    buffer.text.set("mine".to_owned());
    state.on_buffer_change("p1", "mine");
    buffer.basis_needs_check.set(true);
    state.save_active();

    assert_eq!(source.save_attempts.get(), 0, "no write with a stale basis");
    assert!(buffer.conflict.get_untracked().is_some());
    assert!(buffer.dirty.get());
}

#[test]
fn a_cached_basis_matching_the_sent_body_is_already_stored() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let buffer = buffer_of(&state, "p1");
    source.external_save("p1", "mine");
    buffer.text.set("mine".to_owned());
    state.on_buffer_change("p1", "mine");
    buffer.basis_needs_check.set(true);
    state.save_active();

    assert_eq!(source.save_attempts.get(), 0);
    assert!(!buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());
}

#[test]
fn an_accepted_conflict_or_omitted_conflict_is_not_a_plain_success() {
    for omitted in [false, true] {
        let source = FakeSource::new(&[("p1", "One", "first")]);
        let state = FolioState::new(source.clone(), true);
        let buffer = buffer_of(&state, "p1");
        buffer.text.set("mine".to_owned());
        state.on_buffer_change("p1", "mine");
        source.conflicted_accept.set(true);
        source.conflicts_omitted.set(omitted);
        state.save_active();

        assert_eq!(source.save_attempts.get(), 1);
        assert!(
            source.saves.borrow().is_empty(),
            "the conflict candidate is not normal"
        );
        assert!(buffer.conflict.get_untracked().is_some());
        assert!(buffer.dirty.get());
        assert_eq!(buffer.save_error.get_untracked(), None);
        assert_eq!(
            buffer.conflict.get_untracked().unwrap().fields,
            vec![ConflictField::Body]
        );
        assert!(buffer.pending_write.borrow().is_none());
    }
}

#[test]
fn an_own_write_keeps_undo_while_an_external_install_clears_it() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "x");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "xfirst");
    state.save_active();
    ui.update();
    assert!(!buffer.dirty.get());

    // A workspace read carrying this GUI's own version takes the
    // confirmation path, not the external-update path.
    let own = source.workspace("p1").unwrap();
    state.install_workspace("p1", own, false);
    ui.update();
    shortcut(&mut ui, "z");
    ui.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "first",
        "confirming our own write keeps the edit in undo history"
    );

    source.external_save("p1", "server");
    let external = source.workspace("p1").unwrap();
    state.install_workspace("p1", external, false);
    ui.update();
    shortcut(&mut ui, "z");
    ui.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "server",
        "an external install clears undo history"
    );
}

#[test]
fn two_windows_share_one_pending_plan_and_a_failed_close_keeps_the_window() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let state1 = FolioState::new(source.clone(), true);
    let state2 = state1.window_opening("p1", "One", "page");
    let buffer = buffer_of(&state1, "p1");
    buffer.text.set("draft".to_owned());
    state1.on_buffer_change("p1", "draft");
    source.fail_save.set(true);
    assert!(
        !state1.close_window(),
        "an unknown save keeps the window open"
    );
    assert_eq!(source.save_attempts.get(), 1);
    assert_eq!(source.save_plans.borrow().len(), 1);
    let request_id = source.save_plans.borrow()[0].request_id.clone();
    assert_eq!(
        buffer.pending_write.borrow().as_deref(),
        Some(request_id.as_str())
    );

    // The other window sharing this DocumentBuffer retries the pending
    // plan; it must not construct a second plan for the same body.
    source.fail_save.set(false);
    assert!(state2.close_window());
    assert_eq!(source.save_attempts.get(), 2);
    assert_eq!(source.save_plans.borrow().len(), 2);
    assert_eq!(source.save_plans.borrow()[1].request_id, request_id);
    assert_eq!(source.save_plans.borrow()[1].operations[0].body, "draft");
    assert!(
        source
            .saves
            .borrow()
            .iter()
            .any(|(id, _, body)| id == "p1" && body == "draft")
    );
}

struct ManualRunner {
    plans: RefCell<Vec<WritePlan>>,
    bases: RefCell<Vec<(String, u64)>>,
    events: RefCell<VecDeque<SaveEvent>>,
    cancelled: RefCell<Vec<String>>,
    async_mode: bool,
}

impl ManualRunner {
    fn new(async_mode: bool) -> Rc<Self> {
        Rc::new(Self {
            plans: RefCell::new(Vec::new()),
            bases: RefCell::new(Vec::new()),
            events: RefCell::new(VecDeque::new()),
            cancelled: RefCell::new(Vec::new()),
            async_mode,
        })
    }

    fn push(&self, event: SaveEvent) {
        self.events.borrow_mut().push_back(event);
    }
}

impl SaveRunner for ManualRunner {
    fn submit_plan(&self, plan: WritePlan) {
        self.plans.borrow_mut().push(plan);
    }

    fn submit_basis(&self, id: String, check_id: u64) {
        self.bases.borrow_mut().push((id, check_id));
    }

    fn cancel_plan(&self, request_id: &str) {
        self.cancelled.borrow_mut().push(request_id.to_owned());
    }

    fn try_take(&self) -> Option<SaveEvent> {
        self.events.borrow_mut().pop_front()
    }

    fn is_async(&self) -> bool {
        self.async_mode
    }

    fn wait_take(&self, _timeout: Duration) -> Option<SaveEvent> {
        self.try_take()
    }
}

fn saved_receipt(plan: &WritePlan, rev: u64, tag: &str) -> WriteReceipt {
    WriteReceipt {
        request_id: plan.request_id.clone(),
        sequence: rev,
        operations: plan
            .operations
            .iter()
            .map(|operation| OperationReceipt {
                id: operation.id.clone(),
                status: WriteStatus::Saved,
                rev,
                update_id: format!("{tag}-{}:u{rev}", operation.id),
                body_update_id: Some(format!("{tag}-{}:u{rev}", operation.id)),
                edit_token: format!("{tag}-{}:t{rev}", operation.id),
                updated_at: rev as i64,
                conflicts: Vec::new(),
                conflicts_omitted: false,
                deletion_conflict: false,
                stored_body: Some(operation.body.clone()),
            })
            .collect(),
    }
}

fn edit_buffer(state: &FolioState, id: &str, text: &str) -> Rc<DocumentBuffer> {
    if state.buffer(id).is_none_or(|buffer| !buffer.loaded.get()) {
        let _ = state.ensure_buffer_loaded(id);
    }
    let buffer = state.buffer_for(id);
    buffer.text.set(text.to_owned());
    state.on_buffer_change(id, text);
    buffer
}

#[test]
fn channel_results_apply_out_of_order_and_duplicates_are_ignored() {
    let source = FakeSource::new(&[("p1", "One", "first"), ("p2", "Two", "second")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let p1 = edit_buffer(&state, "p1", "one");
    let p2 = edit_buffer(&state, "p2", "two");
    state.save_document("p1");
    state.save_document("p2");
    assert_eq!(runner.plans.borrow().len(), 2);
    let plan1 = runner
        .plans
        .borrow()
        .iter()
        .find(|plan| plan.operations[0].id == "p1")
        .cloned()
        .unwrap();
    let plan2 = runner
        .plans
        .borrow()
        .iter()
        .find(|plan| plan.operations[0].id == "p2")
        .cloned()
        .unwrap();

    runner.push(SaveEvent::Plan {
        request_id: plan2.request_id.clone(),
        result: Ok(saved_receipt(&plan2, 2, "s")),
    });
    state.pump_save_events();
    assert!(!p2.dirty.get());
    assert!(p1.dirty.get(), "the slow Content is still independent");
    assert!(runner.plans.borrow().len() == 2);

    // The same result arriving again must be ignored after the pending
    // plan was completed.
    runner.push(SaveEvent::Plan {
        request_id: plan2.request_id.clone(),
        result: Ok(saved_receipt(&plan2, 2, "s")),
    });
    state.pump_save_events();
    assert_eq!(runner.plans.borrow().len(), 2);
    assert!(!p2.dirty.get());

    runner.push(SaveEvent::Plan {
        request_id: plan1.request_id.clone(),
        result: Ok(saved_receipt(&plan1, 2, "s")),
    });
    state.pump_save_events();
    assert!(!p1.dirty.get());
    assert_eq!(p1.saved_body.borrow().as_str(), "one");
}

#[test]
fn input_while_a_worker_plan_is_pending_becomes_the_next_plan() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let buffer = edit_buffer(&state, "p1", "one");
    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 1);
    let first = runner.plans.borrow()[0].clone();
    assert!(buffer.pending_write.borrow().is_some());

    buffer.text.set("two".to_owned());
    state.on_buffer_change("p1", "two");
    state.save_document("p1");
    assert_eq!(
        runner.plans.borrow().len(),
        1,
        "a newer body cannot overtake the pending plan"
    );
    runner.push(SaveEvent::Plan {
        request_id: first.request_id.clone(),
        result: Ok(saved_receipt(&first, 2, "s")),
    });
    state.pump_save_events();
    assert_eq!(buffer.text.get_untracked(), "two");
    assert_eq!(buffer.saved_body.borrow().as_str(), "one");
    assert!(buffer.dirty.get());

    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 2);
    assert_ne!(runner.plans.borrow()[1].request_id, first.request_id);
    assert_eq!(runner.plans.borrow()[1].operations[0].body, "two");
    assert!(!buffer.conflict.get_untracked().is_some());
}

#[test]
fn a_worker_retry_keeps_the_plan_and_the_ui_stays_responsive() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let buffer = edit_buffer(&state, "p1", "one");
    state.save_document("p1");
    let plan = runner.plans.borrow()[0].clone();
    assert_eq!(runner.plans.borrow().len(), 1);

    runner.push(SaveEvent::PlanRetry {
        request_id: plan.request_id.clone(),
        error: SourceError::plain("response lost"),
    });
    state.pump_save_events();
    assert_eq!(
        buffer.save_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(buffer.pending_write.borrow().is_some());
    assert!(runner.plans.borrow().len() == 1);

    buffer.text.set("two".to_owned());
    state.on_buffer_change("p1", "two");
    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 1);

    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(saved_receipt(&plan, 2, "s")),
    });
    state.pump_save_events();
    assert_eq!(buffer.text.get_untracked(), "two");
    assert!(buffer.dirty.get());
    assert!(buffer.pending_write.borrow().is_none());
    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 2);
    assert_eq!(runner.plans.borrow()[1].operations[0].body, "two");
}

#[test]
fn reverting_to_the_saved_body_during_a_save_is_kept_for_the_next_plan() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let buffer = edit_buffer(&state, "p1", "draft");
    state.save_document("p1");
    let plan = runner.plans.borrow()[0].clone();
    assert_eq!(plan.operations[0].body, "draft");

    // The user reverts to the committed text while "draft" is in flight.
    buffer.text.set("old".to_owned());
    state.on_buffer_change("p1", "old");

    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(saved_receipt(&plan, 2, "s")),
    });
    state.pump_save_events();
    assert_eq!(
        buffer.text.get_untracked(),
        "old",
        "the receipt must not replace the newer revert with the in-flight body"
    );
    assert!(
        buffer.dirty.get(),
        "the revert still has to be saved against the receipt's basis"
    );
    assert_eq!(buffer.saved_body.borrow().as_str(), "draft");

    state.save_document("p1");
    assert_eq!(runner.plans.borrow().len(), 2);
    assert_eq!(runner.plans.borrow()[1].operations[0].body, "old");
}

#[test]
fn a_basis_check_that_finishes_after_a_revert_adopts_the_clean_external_update() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let buffer = edit_buffer(&state, "p1", "draft");
    buffer.basis_needs_check.set(true);
    state.save_document("p1");
    assert_eq!(runner.bases.borrow().len(), 1);
    let check_id = runner.bases.borrow()[0].1;

    // The user goes back to the committed body while the basis read is in
    // flight, so the buffer is clean when the fresh view arrives.
    buffer.text.set("old".to_owned());
    state.on_buffer_change("p1", "old");
    assert!(!buffer.dirty.get());

    source.external_save("p1", "remote");
    let workspace = source.workspace("p1").expect("fresh workspace");
    runner.push(SaveEvent::Basis {
        id: "p1".to_owned(),
        check_id,
        result: Box::new(Ok(workspace)),
    });
    state.pump_save_events();
    assert_eq!(
        buffer.text.get_untracked(),
        "remote",
        "a clean buffer follows the server body instead of raising a conflict"
    );
    assert!(buffer.conflict.get_untracked().is_none());
    assert!(!buffer.dirty.get());
    assert_eq!(buffer.saved_body.borrow().as_str(), "remote");
}

#[test]
fn closing_a_window_waits_for_a_worker_result_and_leaves_the_other_window() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let runner = ManualRunner::new(true);
    let state1 = FolioState::new_with_runner(source, true, runner.clone());
    let state2 = state1.window_opening("p1", "One", "page");
    let buffer = edit_buffer(&state1, "p1", "draft");
    assert!(!state1.close_window());
    assert!(state1.close_pending.get());
    assert!(state1.windows.borrow().len() == 2, "the window stayed open");
    let plan = runner.plans.borrow()[0].clone();

    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(saved_receipt(&plan, 2, "s")),
    });
    state1.pump_save_events();
    assert!(!state1.close_pending.get());
    assert_eq!(state1.windows.borrow().len(), 1);
    assert!(!buffer.dirty.get());
    assert!(
        state2.buffer("p1").is_some(),
        "the other window keeps the shared buffer"
    );
}

#[test]
fn a_failed_save_does_not_close_a_pending_window() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let _buffer = edit_buffer(&state, "p1", "draft");
    assert!(!state.close_window());
    let plan = runner.plans.borrow()[0].clone();
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Err(SourceError::from_rpc_error(&json!({
            "code": 409,
            "message": "revision conflict",
            "data": {
                "type": "revision_conflict",
                "id": "p1",
                "current_rev": 2,
                "fields": [{"field": {"type": "body"}}],
            }
        }))),
    });
    state.pump_save_events();
    assert!(!state.close_pending.get());
    assert_eq!(state.windows.borrow().len(), 1);
    assert!(state.buffer("p1").is_some());
}

#[test]
fn a_result_for_a_released_buffer_still_updates_the_write_log() {
    let source = FakeSource::new(&[("p1", "One", "first")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source, true, runner.clone());
    let _buffer = edit_buffer(&state, "p1", "draft");
    state.save_document("p1");
    let plan = runner.plans.borrow()[0].clone();
    let view_id = state
        .find_tab("p1")
        .map(|index| state.tabs.get_untracked()[index].view_id.clone())
        .expect("the tab exists");
    state.tabs.update(|tabs| {
        tabs.retain(|tab| tab.id != "p1");
    });
    state.discard_view(&view_id);
    state.buffers.borrow_mut().remove("p1");
    let receipt = saved_receipt(&plan, 2, "s");
    let update_id = receipt.operations[0].update_id.clone();
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    let identity = state.source.identity();
    assert!(
        state
            .write_log
            .borrow()
            .is_own_version(&identity, "p1", &update_id, Some(&update_id),)
    );
    assert!(state.writes.borrow().is_empty());
}

struct ManualSubscriptionRunner {
    events: RefCell<VecDeque<SubscriptionEvent>>,
}

impl ManualSubscriptionRunner {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            events: RefCell::new(VecDeque::new()),
        })
    }

    fn push(&self, event: SubscriptionEvent) {
        self.events.borrow_mut().push_back(event);
    }
}

impl SubscriptionRunner for ManualSubscriptionRunner {
    fn try_take(&self) -> Option<SubscriptionEvent> {
        self.events.borrow_mut().pop_front()
    }
}

fn fake_content(source: &FakeSource, id: &str) -> Content {
    source
        .workspaces
        .borrow()
        .get(id)
        .expect("workspace")
        .page
        .clone()
}

fn sub_variant(base: &Content, body: &str, title: &str, rev: u64, tag: &str) -> Content {
    let mut content = base.clone();
    content.body = body.to_owned();
    content.title = title.to_owned();
    content.rev = rev;
    content.update_id = format!("{tag}-{}:u{rev}", content.id);
    content.edit_token = format!("{tag}-{}:t{rev}", content.id);
    content.body_update_id = Some(content.update_id.clone());
    content.updated_label = "たった今".to_owned();
    content
}

fn content_from_receipt(base: &Content, receipt: &WriteReceipt) -> Content {
    let operation = &receipt.operations[0];
    let mut content = base.clone();
    content.body = operation
        .stored_body
        .clone()
        .unwrap_or_else(|| base.body.clone());
    content.rev = operation.rev;
    content.update_id = operation.update_id.clone();
    content.edit_token = operation.edit_token.clone();
    content.body_update_id = operation.body_update_id.clone();
    content.updated_at = operation.updated_at;
    content.updated_label = "たった今".to_owned();
    content
}

fn sub_change(content: &Content) -> SubscriptionChange {
    SubscriptionChange {
        id: content.id.clone(),
        deleted: false,
        content: Some(content.clone()),
        summary: Some(Summary::from(content)),
        kinds: content.kinds.clone(),
    }
}

fn push_started(
    runner: &Rc<ManualSubscriptionRunner>,
    subscription: &str,
    cursor: &str,
    snapshot_required: bool,
    sequence: u64,
) {
    runner.push(SubscriptionEvent::Started {
        subscription: subscription.to_owned(),
        cursor: cursor.to_owned(),
        snapshot_required,
        sequence,
    });
}

fn push_snapshot_events(
    runner: &Rc<ManualSubscriptionRunner>,
    subscription: &str,
    cursor: &str,
    sequence: u64,
    contents: Vec<Content>,
) {
    runner.push(SubscriptionEvent::SnapshotBegin {
        subscription: subscription.to_owned(),
        cursor: cursor.to_owned(),
        sequence,
    });
    let summaries = contents.iter().map(Summary::from).collect();
    runner.push(SubscriptionEvent::SnapshotChunk {
        subscription: subscription.to_owned(),
        cursor: cursor.to_owned(),
        items: contents,
        summaries,
    });
    runner.push(SubscriptionEvent::SnapshotEnd {
        subscription: subscription.to_owned(),
        cursor: cursor.to_owned(),
        sequence,
    });
}

fn push_changes(
    runner: &Rc<ManualSubscriptionRunner>,
    sequence: u64,
    changes: Vec<SubscriptionChange>,
    summaries: Vec<Summary>,
) {
    runner.push(SubscriptionEvent::Changes {
        subscription: "sub".to_owned(),
        cursor: format!("c{sequence}"),
        sequence,
        changes,
        summaries,
    });
}

#[test]
fn subscription_snapshot_is_only_published_at_end_then_changes_continue() {
    let source = FakeSource::new(&[("p1", "One", "old body"), ("p2", "Two", "second")]);
    let runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let base = fake_content(&source, "p1");
    let snapshot = sub_variant(&base, "snapshot\n", "One", 2, "snap");

    push_started(&runner, "sub", "c1", true, 1);
    runner.push(SubscriptionEvent::SnapshotBegin {
        subscription: "sub".to_owned(),
        cursor: "c1".to_owned(),
        sequence: 1,
    });
    runner.push(SubscriptionEvent::SnapshotChunk {
        subscription: "sub".to_owned(),
        cursor: "c1".to_owned(),
        items: vec![snapshot.clone()],
        summaries: vec![Summary::from(&snapshot)],
    });
    state.pump_subscription_events();
    ui.update();
    assert_eq!(p1.text.get_untracked(), "old body");
    assert!(state.summaries.get_untracked().iter().any(|s| s.id == "p2"));

    runner.push(SubscriptionEvent::SnapshotEnd {
        subscription: "sub".to_owned(),
        cursor: "c1".to_owned(),
        sequence: 1,
    });
    state.pump_subscription_events();
    ui.update();
    assert_eq!(p1.text.get_untracked(), "snapshot\n");
    assert_eq!(p1.saved_body.borrow().as_str(), "snapshot\n");
    assert!(state.summaries.get_untracked().iter().any(|s| s.id == "p1"));
    assert!(
        !state.summaries.get_untracked().iter().any(|s| s.id == "p2"),
        "the snapshot is the fixed set for the scope"
    );

    let after = sub_variant(&base, "after\n", "One", 3, "after");
    push_changes(
        &runner,
        2,
        vec![sub_change(&after)],
        vec![Summary::from(&after)],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(p1.text.get_untracked(), "after\n");
    assert_eq!(p1.rev.get(), 3);
    assert!(p1.conflict.get_untracked().is_none());
}

#[test]
fn a_snapshot_subscription_does_not_persist_its_cursor_before_snapshot_end() {
    let source = FakeSource::new(&[("p1", "One", "old body")]);
    let runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, runner.clone());
    push_started(&runner, "s1", "c1", true, 1);
    state.pump_subscription_events();
    assert!(
        source.subscription_checkpoint("wiki").is_none(),
        "a cursor saved during an unfinished snapshot makes the next process resume into the remaining chunks only"
    );

    let base = fake_content(&source, "p1");
    let snapshot = sub_variant(&base, "snapshot\n", "One", 2, "snap");
    push_snapshot_events(&runner, "s1", "end1", 1, vec![snapshot]);
    state.pump_subscription_events();
    assert_eq!(
        source.subscription_checkpoint("wiki"),
        Some(SubscriptionCheckpoint {
            subscription: "s1".to_owned(),
            cursor: "end1".to_owned(),
        }),
        "a completed snapshot persists its cursor"
    );
}

#[test]
fn a_save_echo_before_its_receipt_waits_for_the_receipt() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "draft");
    let old_basis = buffer.basis.borrow().clone();
    state.save_document("p1");
    let plan = save_runner.plans.borrow()[0].clone();
    let receipt = saved_receipt(&plan, 2, "s");
    let base = fake_content(&source, "p1");
    let echo = content_from_receipt(&base, &receipt);

    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&echo)],
        vec![Summary::from(&echo)],
    );
    state.pump_subscription_events();
    assert_eq!(buffer.text.get_untracked(), "draft");
    assert_eq!(buffer.saved_body.borrow().as_str(), "old");
    assert_eq!(buffer.basis.borrow().edit_token, old_basis.edit_token);
    assert!(buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());

    save_runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt.clone()),
    });
    state.pump_save_events();
    assert_eq!(buffer.text.get_untracked(), "draft");
    assert_eq!(buffer.saved_body.borrow().as_str(), "draft");
    assert_eq!(
        buffer.basis.borrow().edit_token,
        receipt.operations[0].edit_token
    );
    assert!(!buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());
}

#[test]
fn an_old_own_echo_after_a_receipt_does_not_roll_back() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "one");
    state.save_document("p1");
    let first = save_runner.plans.borrow()[0].clone();
    let first_receipt = saved_receipt(&first, 2, "first");
    save_runner.push(SaveEvent::Plan {
        request_id: first.request_id.clone(),
        result: Ok(first_receipt.clone()),
    });
    state.pump_save_events();
    let base = fake_content(&source, "p1");
    let first_echo = content_from_receipt(&base, &first_receipt);

    edit_buffer(&state, "p1", "two");
    state.save_document("p1");
    let second = save_runner.plans.borrow()[1].clone();
    let second_receipt = saved_receipt(&second, 3, "second");
    save_runner.push(SaveEvent::Plan {
        request_id: second.request_id.clone(),
        result: Ok(second_receipt.clone()),
    });
    state.pump_save_events();
    assert_eq!(buffer.text.get_untracked(), "two");
    assert_eq!(
        buffer.basis.borrow().edit_token,
        second_receipt.operations[0].edit_token
    );

    push_changes(
        &sub_runner,
        4,
        vec![sub_change(&first_echo)],
        vec![Summary::from(&first_echo)],
    );
    state.pump_subscription_events();
    assert_eq!(buffer.text.get_untracked(), "two");
    assert_eq!(buffer.saved_body.borrow().as_str(), "two");
    assert_eq!(
        buffer.basis.borrow().edit_token,
        second_receipt.operations[0].edit_token
    );
    assert!(!buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());
}

#[test]
fn a_conflict_receipt_does_not_make_the_other_writers_body_version_an_own_echo() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let _buffer = edit_buffer(&state, "p1", "draft");
    source.conflicted_accept.set(true);
    state.save_document("p1");
    let buffer = buffer_of(&state, "p1");
    assert!(buffer.conflict.get_untracked().is_some());

    // Another device renames the page. Its selected body version is the
    // one the node reported as `body_update_id` in our conflict receipt;
    // that version belongs to the other writer, not to this process.
    let base = fake_content(&source, "p1");
    let mut renamed = base.clone();
    renamed.title = "Renamed".to_owned();
    renamed.rev += 1;
    renamed.update_id = "foreign:rename:u".to_owned();
    renamed.edit_token = "foreign:rename:t".to_owned();
    push_changes(
        &sub_runner,
        3,
        vec![sub_change(&renamed)],
        vec![Summary::from(&renamed)],
    );
    state.pump_subscription_events();
    assert_eq!(
        buffer.saved_title.borrow().as_str(),
        "Renamed",
        "the other writer's title update must not be mistaken for an own echo"
    );
    assert_eq!(buffer.title_draft.get_untracked(), "Renamed");
}

#[test]
fn a_change_deferred_for_a_pending_save_keeps_the_persisted_cursor_behind() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c1")
    );

    let buffer = edit_buffer(&state, "p1", "draft");
    state.save_document("p1");
    let plan = save_runner.plans.borrow()[0].clone();
    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "remote\n", "One", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    assert_eq!(buffer.text.get_untracked(), "draft");
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c1"),
        "a change held for a pending save is not applied and must not be persisted past"
    );

    let receipt = saved_receipt(&plan, 3, "s");
    save_runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    assert_eq!(buffer.saved_body.borrow().as_str(), "draft");
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c2"),
        "once the deferred change is superseded, the cursor catches up"
    );
}

#[test]
fn an_external_update_during_a_lost_reply_recovery_is_applied_after_the_receipt() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "draft");
    state.save_document("p1");
    let plan = save_runner.plans.borrow()[0].clone();
    save_runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Err(SourceError::plain("response lost")),
    });
    state.pump_save_events();
    assert!(buffer.pending_write.borrow().is_some());
    assert!(buffer.dirty.get(), "the draft remains pending");
    assert_eq!(buffer.text.get_untracked(), "draft");

    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "remote\n", "One", 3, "ext");
    push_changes(
        &sub_runner,
        3,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    assert_eq!(buffer.text.get_untracked(), "draft");
    assert_eq!(buffer.saved_body.borrow().as_str(), "old");
    assert!(buffer.conflict.get_untracked().is_none());

    // The same request is retried, and its receipt names the earlier
    // accepted server sequence. The newer external change comes after it.
    state.save_document("p1");
    assert_eq!(save_runner.plans.borrow().len(), 2);
    assert_eq!(save_runner.plans.borrow()[1].request_id, plan.request_id);
    let receipt = saved_receipt(&plan, 2, "s");
    save_runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    assert_eq!(buffer.text.get_untracked(), "remote\n");
    assert_eq!(buffer.saved_body.borrow().as_str(), "remote\n");
    assert_eq!(buffer.basis.borrow().edit_token, external.edit_token);
    assert!(!buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());
}

#[test]
fn a_clean_external_update_clears_undo_and_updates_every_shared_view() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    let state2 = state.window_opening("p1", "Alpha", "page");
    let mut ui = mount(state.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    type_text(&mut ui, "x");
    assert_eq!(buffer.text.get_untracked(), "xold body");
    state.save_active();
    ui.update();
    assert!(!buffer.dirty.get());

    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "server body", "Alpha2", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "server body");
    assert_eq!(buffer.rev.get(), 2);
    let other = state2.buffer("p1").expect("the other window's buffer");
    assert!(Rc::ptr_eq(&buffer, &other));
    assert_eq!(other.text.get_untracked(), "server body");
    assert!(
        state
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1" && tab.title == "Alpha2")
    );
    assert!(
        state2
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1" && tab.title == "Alpha2")
    );
    // A clean external install is a new document, so the old saved text
    // cannot come back through Undo.
    shortcut(&mut ui, "z");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "server body");
}

#[test]
fn a_dirty_external_update_keeps_the_draft_and_enters_conflict() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    let mut ui = mount(state.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    type_text(&mut ui, "x");
    assert!(buffer.dirty.get());

    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "remote body", "Alpha", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "xold body");
    assert!(buffer.dirty.get());
    assert_eq!(buffer.saved_body.borrow().as_str(), "old body");
    let conflict = buffer.conflict.get_untracked().expect("conflict");
    assert_eq!(conflict.fields, vec![ConflictField::Body]);
    assert_eq!(conflict.current_rev, 2);
    assert_eq!(buffer.save_error.get_untracked(), None);

    advance_ui(&mut ui, 1000);
    assert_eq!(
        source.save_attempts.get(),
        0,
        "autosave stays stopped while the conflict is open"
    );
    state.save_document("p1");
    assert_eq!(source.save_attempts.get(), 0);
}

#[test]
fn preedit_holds_only_the_newest_external_change_and_preserves_later_input() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    let mut ui = mount(state.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));

    let base = fake_content(&source, "p1");
    let second = sub_variant(&base, "second body", "Alpha", 2, "two");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&second)],
        vec![Summary::from(&second)],
    );
    state.pump_subscription_events();
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "old body");
    assert_eq!(state.subscription_preedit.borrow().len(), 1);

    let third = sub_variant(&base, "third body", "Alpha", 3, "three");
    push_changes(
        &sub_runner,
        3,
        vec![sub_change(&third)],
        vec![Summary::from(&third)],
    );
    state.pump_subscription_events();
    assert_eq!(state.subscription_preedit.borrow().len(), 1);
    assert_eq!(
        state
            .subscription_preedit
            .borrow()
            .get("p1")
            .and_then(|pending| pending.change.content.as_ref())
            .map(|content| content.body.as_str()),
        Some("third body")
    );
    ime_preedit(&mut ui, None);
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "third body");
    assert_eq!(buffer.rev.get(), 3);
    assert!(!buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_none());

    // A new external change held across another composition must not
    // overwrite text the user enters after the composition settles.
    buffer.host.focus();
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));
    let fourth = sub_variant(&base, "fourth body", "Alpha", 4, "four");
    push_changes(
        &sub_runner,
        4,
        vec![sub_change(&fourth)],
        vec![Summary::from(&fourth)],
    );
    state.pump_subscription_events();
    ime_preedit(&mut ui, None);
    type_text(&mut ui, "x");
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    ui.update();
    assert!(buffer.text.get_untracked().starts_with('x'));
    assert!(buffer.dirty.get());
    assert!(buffer.conflict.get_untracked().is_some());
}

#[test]
fn two_windows_share_an_external_conflict_and_cannot_flush_the_draft() {
    let source = FakeSource::new(&[("p1", "Alpha", "old body")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    let state2 = state.window_opening("p1", "Alpha", "page");
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "local draft");
    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "remote body", "Renamed", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    let other = state2.buffer("p1").expect("shared buffer");
    assert!(Rc::ptr_eq(&buffer, &other));
    assert_eq!(other.text.get_untracked(), "local draft");
    assert!(other.dirty.get());
    assert!(other.conflict.get_untracked().is_some());
    assert!(
        state
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1" && tab.title == "Renamed")
    );
    assert!(
        state2
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| tab.id == "p1" && tab.title == "Renamed")
    );
    assert!(!state.flush_all());
    assert_eq!(source.save_attempts.get(), 0);
    assert_eq!(buffer.text.get_untracked(), "local draft");
}

#[test]
fn a_same_sequence_batch_and_a_deletion_apply_together_and_keep_a_dirty_tab() {
    let source = FakeSource::new(&[
        ("p1", "One", "one"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    state.open("p2", "Two", "page", true);
    let p1 = buffer_of(&state, "p1");
    let p2 = state.buffer_for("p2");
    let base1 = fake_content(&source, "p1");
    let base2 = fake_content(&source, "p2");
    let next1 = sub_variant(&base1, "one new", "One", 2, "batch-a");
    let next2 = sub_variant(&base2, "two new", "Two", 2, "batch-b");
    let mut count_only = Summary::from(&fake_content(&source, "p3"));
    count_only.backlinks_count = Some(7);
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&next1), sub_change(&next2)],
        vec![Summary::from(&next1), Summary::from(&next2), count_only],
    );
    state.pump_subscription_events();
    assert_eq!(p1.text.get_untracked(), "one new");
    assert_eq!(p2.text.get_untracked(), "two new");
    assert!(!p1.dirty.get());
    assert!(!p2.dirty.get());
    assert_eq!(
        state
            .summaries
            .get_untracked()
            .iter()
            .find(|summary| summary.id == "p3")
            .and_then(|summary| summary.backlinks_count),
        Some(7),
        "link-count-only summaries ride the same batch"
    );

    let draft = edit_buffer(&state, "p2", "local draft");
    assert!(draft.dirty.get());
    push_changes(
        &sub_runner,
        3,
        vec![SubscriptionChange {
            id: "p2".to_owned(),
            deleted: true,
            content: None,
            summary: None,
            kinds: vec!["wiki".to_owned()],
        }],
        Vec::new(),
    );
    state.pump_subscription_events();
    assert_eq!(draft.text.get_untracked(), "local draft");
    assert!(draft.dirty.get());
    assert!(draft.deleted.get());
    assert_eq!(
        draft.save_error.get_untracked().as_deref(),
        Some("削除されました")
    );
    assert!(draft.conflict.get_untracked().is_none());
    assert!(
        !state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p2"),
        "the deleted Content leaves the list"
    );
    assert!(!state.titles.borrow().contains("Two"));
    assert!(
        state.find_tab("p2").is_some(),
        "the open tab survives so the draft is not lost"
    );
    let attempts = source.save_attempts.get();
    state.save_document("p2");
    assert_eq!(
        source.save_attempts.get(),
        attempts,
        "a deleted Content no longer autosaves"
    );
}

#[test]
fn a_deleted_dirty_draft_does_not_block_closing_the_window() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "local draft");

    push_changes(
        &sub_runner,
        2,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: true,
            content: None,
            summary: None,
            kinds: vec!["wiki".to_owned()],
        }],
        Vec::new(),
    );
    state.pump_subscription_events();
    assert!(buffer.deleted.get());
    assert!(buffer.dirty.get(), "the draft stays readable");

    assert!(
        state.close_window(),
        "a deleted Content can never be saved, so its draft must not hold the window open"
    );
    assert_eq!(state.windows.borrow().len(), 0);
}

#[test]
fn a_save_to_a_deleted_content_stops_autosave_and_keeps_the_draft() {
    for not_found in [false, true] {
        let source = FakeSource::new(&[("p1", "One", "old")]);
        source.save_missing_as_not_found.set(not_found);
        let state = FolioState::new(source.clone(), true);
        let buffer = edit_buffer(&state, "p1", "draft");
        source.remove_page("p1");
        state.save_document("p1");
        assert!(buffer.deleted.get(), "not_found={not_found}");
        assert_eq!(buffer.text.get_untracked(), "draft");
        assert_eq!(
            buffer.save_error.get_untracked().as_deref(),
            Some("削除されました")
        );
        assert!(buffer.conflict.get_untracked().is_none());
        assert!(
            !state
                .summaries
                .get_untracked()
                .iter()
                .any(|summary| summary.id == "p1"),
            "the deleted Content leaves the list"
        );
        let attempts = source.save_attempts.get();
        state.save_document("p1");
        assert_eq!(
            source.save_attempts.get(),
            attempts,
            "a deleted Content is not retried forever"
        );
        assert!(
            state.close_window(),
            "the deleted draft must not block closing the window"
        );
    }
}

#[test]
fn subscription_applied_state_and_removal_reach_the_source_cache() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let base = fake_content(&source, "p1");
    let updated = sub_variant(&base, "fresh body\n", "Renamed", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&updated)],
        vec![Summary::from(&updated)],
    );
    state.pump_subscription_events();
    assert_eq!(
        source
            .summaries
            .borrow()
            .iter()
            .find(|summary| summary.id == "p1")
            .map(|summary| summary.title.as_str()),
        Some("Renamed")
    );
    assert_eq!(
        source.workspaces.borrow()["p1"].page.body,
        "fresh body\n",
        "the applied body is written to the cache"
    );
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c2")
    );

    // A restart from the same cache shows the applied title and body.
    let restarted = FolioState::new_with_subscription_runner(
        source.clone(),
        true,
        ManualSubscriptionRunner::new(),
    );
    assert!(
        restarted
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1" && summary.title == "Renamed")
    );
    let _ = restarted.ensure_buffer_loaded("p1");
    assert_eq!(
        buffer_of(&restarted, "p1").text.get_untracked(),
        "fresh body\n"
    );

    push_changes(
        &sub_runner,
        3,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: true,
            content: None,
            summary: None,
            kinds: vec!["wiki".to_owned()],
        }],
        Vec::new(),
    );
    state.pump_subscription_events();
    assert!(!source.workspaces.borrow().contains_key("p1"));
    assert!(
        !source
            .summaries
            .borrow()
            .iter()
            .any(|summary| summary.id == "p1")
    );
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c3")
    );
}

#[test]
fn reset_required_discards_the_cursor_and_replays_a_fresh_snapshot() {
    let source = FakeSource::new(&[("p1", "One", "old body")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    let base = fake_content(&source, "p1");
    let first = sub_variant(&base, "first snapshot", "One", 2, "first");
    push_started(&sub_runner, "s1", "c1", true, 1);
    push_snapshot_events(&sub_runner, "s1", "c1", 1, vec![first.clone()]);
    state.pump_subscription_events();
    let buffer = buffer_of(&state, "p1");
    assert_eq!(buffer.text.get_untracked(), "first snapshot");
    assert_eq!(
        source.subscription_checkpoint("wiki"),
        Some(SubscriptionCheckpoint {
            subscription: "s1".to_owned(),
            cursor: "c1".to_owned(),
        })
    );

    sub_runner.push(SubscriptionEvent::Reset {
        reason: "grant changed".to_owned(),
    });
    state.pump_subscription_events();
    assert!(source.subscription_checkpoint("wiki").is_none());
    assert!(state.subscription_checkpoint.borrow().is_none());
    assert!(buffer.basis.borrow().edit_token.is_empty());
    assert!(buffer.basis_needs_check.get());
    assert_eq!(buffer.text.get_untracked(), "first snapshot");
    assert!(
        state
            .summaries
            .get_untracked()
            .iter()
            .any(|summary| summary.id == "p1"),
        "the old published set stays until the new snapshot ends"
    );

    let replays = sub_variant(&base, "replayed", "One", 5, "five");
    push_started(&sub_runner, "s2", "c5", true, 5);
    push_snapshot_events(&sub_runner, "s2", "end5", 5, vec![replays.clone()]);
    state.pump_subscription_events();
    assert_eq!(buffer.text.get_untracked(), "replayed");
    assert_eq!(buffer.basis.borrow().edit_token, replays.edit_token);
    assert_eq!(buffer.rev.get(), 5);
    assert_eq!(
        source.subscription_checkpoint("wiki"),
        Some(SubscriptionCheckpoint {
            subscription: "s2".to_owned(),
            cursor: "end5".to_owned(),
        })
    );
}

#[test]
fn an_unsupported_subscription_falls_back_without_blocking_edits() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    sub_runner.push(SubscriptionEvent::Unsupported);
    state.pump_subscription_events();
    assert!(state.subscription_fallback.get());
    assert!(source.subscription_checkpoint("wiki").is_none());

    let buffer = edit_buffer(&state, "p1", "edited after fallback");
    state.save_active();
    assert!(source.save_attempts.get() > 0);
    assert_eq!(buffer.saved_body.borrow().as_str(), "edited after fallback");
    assert!(!buffer.dirty.get());
    state.refresh_summaries();
    assert_eq!(state.refresh_error.get_untracked(), None);
}

#[test]
fn a_source_without_a_subscription_transport_uses_the_fallback_from_start() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let state = FolioState::new(source.clone(), true);
    assert!(state.subscription_fallback.get());
    let buffer = edit_buffer(&state, "p1", "still editable");
    state.save_active();
    assert!(source.save_attempts.get() > 0);
    assert_eq!(buffer.saved_body.borrow().as_str(), "still editable");
}

#[test]
fn title_gutter_copy_icon_appears_on_hover_and_copies_the_content_id() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let title = find_edit_node("Alpha").expect("title input");
    let before = with_doc(|document| document.window_rect(title).expect("laid out"));
    let copy_glyph = icons::CONTENT_COPY.ch.to_string();
    assert!(
        find_text_node(&copy_glyph).is_none(),
        "the gutter copy control is hidden before the title row is hovered"
    );

    // Entering the row from its 24px left gutter also shows the control.
    ui.handle_event(WindowEvent::PointerMoved {
        position: PointF::new(
            before.x as f32 - 12.0,
            before.y as f32 + before.height as f32 / 2.0,
        ),
        modifiers: Modifiers::default(),
    });
    ui.update();
    assert!(
        find_text_node(&copy_glyph).is_some(),
        "hovering the left gutter shows the copy control"
    );

    hover_node(&mut ui, title);
    let hovered = with_doc(|document| document.window_rect(title).expect("laid out"));
    assert_eq!(
        before, hovered,
        "showing the gutter control must not shift the title or body"
    );
    assert!(find_text_node(&copy_glyph).is_some());

    ui.take_requests();
    click_icon_button(&mut ui, &copy_glyph);
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == "p1"
        )),
        "the full ContentId is copied: {requests:?}"
    );
    assert!(
        find_text_node(&icons::CHECK.ch.to_string()).is_some(),
        "the copy control shows a check after copying"
    );
    advance_ui(&mut ui, 1_300);
    assert!(
        find_text_node(&copy_glyph).is_some(),
        "the copy icon returns after the brief feedback"
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
}

#[test]
fn ctrl_i_shows_the_content_id_and_copies_it_from_the_inspector() {
    let id = "0123456789abcdef0123456789abcdef";
    let source = FakeSource::new(&[(id, "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    ui.update();
    assert!(state.info_open.get_untracked());

    let text = visible_text();
    assert!(text.contains("ID"), "{text}");
    let short = short_content_id(id);
    assert_eq!(short, "01234567…cdef");
    assert!(
        text.contains(&short),
        "the inspector shows the shortened ContentId: {text}"
    );
    assert!(
        !text.contains(id),
        "the full 64-character id is elided in the inspector: {text}"
    );
    let value = find_text_node(&short).expect("the shortened ContentId value is drawn");
    assert_eq!(
        with_doc(|document| document.nodes[value].computed.user_select),
        UserSelect::Text,
        "the inspector's ContentId value can be selected and copied"
    );

    ui.take_requests();
    let copy_glyph = icons::CONTENT_COPY.ch.to_string();
    click_icon_button(&mut ui, &copy_glyph);
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == id
        )),
        "the inspector copies the full ContentId: {requests:?}"
    );
    assert!(
        find_text_node(&icons::CHECK.ch.to_string()).is_some(),
        "the inspector shows the copied feedback"
    );
}

#[test]
fn palette_id_copy_command_is_search_only_and_copies_the_content_id() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::CopyId)),
        "the ID command is hidden on empty input"
    );

    for query in ["ID", "id", "content id", "コンテンツID", "IDをコピー"] {
        state.set_palette_query(query);
        ui.update();
        let items = state.palette_items.get_untracked();
        let item = items
            .iter()
            .find(|item| matches!(item.action, PaletteAction::CopyId))
            .unwrap_or_else(|| panic!("missing ID copy command for {query}"));
        assert_eq!(item.title, "ID をコピー");
        assert!(
            items.iter().any(|item| matches!(
                &item.action,
                PaletteAction::Create { title } if title == query
            )),
            "the create row is not suppressed for {query}"
        );
    }

    state.set_palette_query("コピー");
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::CopyId))
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::CopyPlain))
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::CopyExpanded))
    );
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "コピー"
        )),
        "the create row remains next to the copy commands"
    );

    state.set_palette_query("Alpha");
    ui.update();
    assert!(
        state
            .palette_items
            .get_untracked()
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::CopyId)),
        "a normal page search does not show the ID command"
    );

    state.set_palette_query("id");
    ui.update();
    ui.take_requests();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == "p1"
        )),
        "the ID command copies the active ContentId: {requests:?}"
    );

    state.open_home();
    shortcut(&mut ui, "k");
    state.set_palette_query("id");
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .all(|item| !matches!(item.action, PaletteAction::CopyId)),
        "the home tab has no ContentId to copy"
    );
    assert!(
        items.iter().any(|item| matches!(
            &item.action,
            PaletteAction::Create { title } if title == "id"
        )),
        "the create row remains usable on the home tab"
    );
}

#[test]
fn selection_is_opt_in_and_body_and_title_keep_select_all_copy_and_edit() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let root = state.root.get().expect("root");
    assert_eq!(
        with_doc(|document| document.nodes[root].computed.user_select),
        UserSelect::None,
        "the app root turns selection off"
    );
    let title = find_edit_node("Alpha").expect("title input");
    assert_eq!(
        with_doc(|document| document.nodes[title].computed.user_select),
        UserSelect::Text,
        "the title input opts back into selection"
    );
    let p1 = buffer_of(&state, "p1");
    let body = p1.host.get().expect("body editor");
    assert_eq!(
        with_doc(|document| document.nodes[body].computed.user_select),
        UserSelect::Text,
        "the body editor opts back into selection"
    );

    p1.host.focus();
    p1.editor.select(0, 0);
    ui.update();
    shortcut_with(
        &mut ui,
        "a",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        p1.editor.with(|editor| (editor.anchor, editor.focus)),
        Some((0, 4)),
        "Ctrl+A selects the whole body"
    );
    ui.take_requests();
    shortcut_with(
        &mut ui,
        "c",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == "body"
        )),
        "Ctrl+C copies the selected body text: {requests:?}"
    );
    type_text(&mut ui, "X");
    assert_eq!(p1.text.get_untracked(), "X", "typing still edits the body");

    with_doc(|document| document.pending_focus = Some(Some(title)));
    ui.update();
    shortcut_with(
        &mut ui,
        "a",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    ui.take_requests();
    shortcut_with(
        &mut ui,
        "c",
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    let requests = ui.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::SetClipboard {
                kind: anti_webui::core::event::ClipboardKind::Clipboard,
                text,
            } if text == "Alpha"
        )),
        "Ctrl+A and Ctrl+C also work in the title input: {requests:?}"
    );

    shortcut(&mut ui, "k");
    let palette_input = state.palette_input.get().expect("palette input");
    assert_eq!(
        with_doc(|document| document.nodes[palette_input].computed.user_select),
        UserSelect::Text,
        "the command palette input opts back into selection"
    );
}

#[test]
fn hovering_and_activating_tabs_keeps_every_tab_width_and_position() {
    let long_title = "とても長いタイトルのページでタブの幅を確かめる";
    let source = FakeSource::new(&[
        ("p1", "Alpha", "first"),
        ("p2", "Beta", "second"),
        ("p3", long_title, "third"),
    ]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    state.open("p3", long_title, "page", true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();
    let short_long = fit_chars(long_title, 124.0, TYPE_SMALL);
    let geometry = || {
        ["Alpha", "Beta", short_long.as_str()]
            .into_iter()
            .map(|label| {
                let text = find_text_node(label).expect("tab title");
                with_doc(|document| {
                    let tab = document.nodes[text].parent.expect("tab entry");
                    (
                        document.window_rect(tab).expect("tab laid out"),
                        document.window_rect(text).expect("title laid out"),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let before = geometry();

    let beta = find_text_node("Beta").expect("Beta tab");
    hover_node(&mut ui, beta);
    assert_eq!(geometry(), before, "hovering an inactive tab moves nothing");
    let long = find_text_node(&short_long).expect("long tab");
    hover_node(&mut ui, long);
    assert_eq!(geometry(), before, "hovering the long tab moves nothing");

    click_text_with(&mut ui, "Beta", Modifiers::default());
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    assert_eq!(
        geometry(),
        before,
        "activating a tab changes only its surface, never its geometry"
    );
}

#[test]
fn browser_tab_shortcuts_switch_tabs_and_close_them_safely() {
    let source = FakeSource::new(&[
        ("p1", "One", "one"),
        ("p2", "Two", "two"),
        ("p3", "Three", "three"),
    ]);
    let state = FolioState::new(source.clone(), true);
    state.open("p2", "Two", "page", true);
    state.open("p3", "Three", "page", true);
    let mut ui = mount(state.clone());
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };

    shortcut_with(&mut ui, "2", ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    shortcut_with(&mut ui, "9", ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p3"));
    shortcut_with(&mut ui, "1", ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    shortcut_with(&mut ui, "4", ctrl);
    assert_eq!(
        state.active_id().as_deref(),
        Some("p1"),
        "a missing numbered tab is ignored"
    );

    press_named(&mut ui, NamedKey::Tab, ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    press_named(
        &mut ui,
        NamedKey::Tab,
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    press_named(&mut ui, NamedKey::PageDown, ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p2"));
    press_named(&mut ui, NamedKey::PageUp, ctrl);
    assert_eq!(state.active_id().as_deref(), Some("p1"));

    let p1 = buffer_of(&state, "p1");
    p1.text.set("edited one".to_owned());
    state.on_buffer_change("p1", "edited one");
    assert!(p1.dirty.get());
    shortcut_with(&mut ui, "w", ctrl);
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, "edited one".to_owned())],
        "Ctrl+W flushes the dirty tab before closing it"
    );
    assert_eq!(state.active_id().as_deref(), Some("p2"));

    shortcut_with(&mut ui, "w", ctrl);
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some("p3"));
    assert_eq!(state.tabs.get_untracked().len(), 1);
    let p3 = buffer_of(&state, "p3");
    p3.text.set("dirty last".to_owned());
    state.on_buffer_change("p3", "dirty last");
    source.fail_save.set(true);
    shortcut_with(&mut ui, "w", ctrl);
    ui.update();
    assert_eq!(
        state.tabs.get_untracked().len(),
        1,
        "Ctrl+W keeps the last tab open"
    );
    assert!(p3.dirty.get(), "a failed flush keeps the edit and the tab");
    source.fail_save.set(false);
}

#[test]
fn alt_and_mouse_history_shortcuts_work_from_editors_and_title_inputs() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    state.open("p2", "Two", "page", false);
    let mut ui = mount(state.clone());
    let p2 = buffer_of(&state, "p2");
    p2.host.focus();
    p2.editor.select(0, 0);
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some("p2"));

    press_named(
        &mut ui,
        NamedKey::ArrowLeft,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        state.active_id().as_deref(),
        Some("p2"),
        "Ctrl+Left stays a text motion instead of navigating history"
    );
    press_named(
        &mut ui,
        NamedKey::ArrowLeft,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state.active_id().as_deref(), Some("p1"));
    press_named(
        &mut ui,
        NamedKey::ArrowRight,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state.active_id().as_deref(), Some("p2"));

    let title = find_edit_node("Two").expect("title input");
    with_doc(|document| document.pending_focus = Some(Some(title)));
    ui.update();
    press_named(
        &mut ui,
        NamedKey::ArrowLeft,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        state.active_id().as_deref(),
        Some("p1"),
        "Alt+Left works while the title input owns the keyboard"
    );
    press_named(
        &mut ui,
        NamedKey::ArrowRight,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state.active_id().as_deref(), Some("p2"));

    let point = PointF::new(600.0, 400.0);
    click_other_button(&mut ui, point, PointerButton::Other(0x113));
    assert_eq!(
        state.active_id().as_deref(),
        Some("p1"),
        "the back side button uses the same history"
    );
    click_other_button(&mut ui, point, PointerButton::Other(0x114));
    assert_eq!(
        state.active_id().as_deref(),
        Some("p2"),
        "the forward side button uses the same history"
    );
}
#[test]
fn table_cell_selection_clears_when_clicking_outside_the_table() {
    let source = FakeSource::new(&[(
        "p1",
        "One",
        "alpha\n\n| A | B |\n| --- | --- |\n| one | two |\n",
    )]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    ui.update();
    let cell = buffer.cells.borrow()[2].get().expect("table cell mounted");
    click_node(&mut ui, cell);
    ui.update();
    assert_eq!(focused_node(), Some(cell));
    with_doc(|document| {
        if let NodeKind::Edit(edit) = &mut document.nodes[cell].kind {
            edit.anchor = 0;
            edit.focus = 3;
        }
    });
    ui.update();
    let has_selection = || {
        with_doc(|document| match &document.nodes[cell].kind {
            NodeKind::Edit(edit) => edit.has_selection(),
            _ => false,
        })
    };
    assert!(has_selection(), "the cell text is selected");

    click_editor_text(&mut ui, &state, "p1", 0, "alpha", Modifiers::default());
    ui.update();
    assert_eq!(focused_node(), buffer.host.get());
    assert!(
        !has_selection(),
        "clicking outside the table clears the cell selection"
    );
}

#[test]
fn ctrl_f_opens_the_find_bar_and_enter_cycles_matches() {
    let source = FakeSource::new(&[("p1", "One", "alpha beta alpha gamma alpha")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();

    shortcut(&mut ui, "f");
    ui.update();
    assert!(state.find.open.get_untracked());
    assert_eq!(focused_node(), state.find.query_input.get());
    let bar = visible_text();
    assert!(bar.contains("1件置換"), "{bar}");
    assert!(bar.contains("一括置換"), "{bar}");
    assert!(bar.contains("Aa"), "{bar}");
    assert!(bar.contains(".*"), "{bar}");

    type_text(&mut ui, "alpha");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);
    assert_eq!(state.find.index.get_untracked(), 0);
    assert!(visible_text().contains("1/3"), "{}", visible_text());
    let highlighted = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && let Some(rich) = text.rich.as_ref()
                && rich.spans.iter().any(|span| {
                    span.style.background == Some(FIND_MATCH)
                        || span.style.background == Some(FIND_ACTIVE)
                })
            {
                return true;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        false
    });
    assert!(highlighted, "the matches are highlighted in the editor");

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(state.find.index.get_untracked(), 1);
    assert!(visible_text().contains("2/3"));
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.find.index.get_untracked(), 2);
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(state.find.index.get_untracked(), 1);
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(state.find.index.get_untracked(), 0);

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.find.open.get_untracked());
    assert_eq!(focused_node(), buffer.host.get());
}

#[test]
fn escaping_the_find_bar_keeps_the_caret_and_scroll_when_nothing_matched() {
    let body: String = (0..80)
        .map(|line| format!("line {line} alpha beta"))
        .collect::<Vec<_>>()
        .join("\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let (_, _, view) = state.active_view().expect("active view");
    buffer.host.focus();
    let caret = body.find("line 40").unwrap() + 2;
    view.editor.select(caret, caret);
    ui.update();
    view.scroll.scroll_to(0.0, 300.0);
    ui.update();
    let scroll_before = view.scroll.scroll_offset().y;
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((caret, caret))
    );
    assert!(scroll_before > 0.0, "the body is scrolled before find");

    shortcut(&mut ui, "f");
    ui.update();
    assert!(state.find.open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();

    assert!(!state.find.open.get_untracked());
    assert_eq!(focused_node(), buffer.host.get());
    let (_, _, view) = state.active_view().expect("active view");
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((caret, caret)),
        "Esc with an empty query keeps the pre-find caret"
    );
    assert_eq!(
        view.scroll.scroll_offset().y,
        scroll_before,
        "Esc with an empty query keeps the pre-find scroll position"
    );

    // A query with no hits must restore the same caret and scroll too.
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "no-such-text");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 0);
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    let (_, _, view) = state.active_view().expect("active view");
    assert_eq!(focused_node(), buffer.host.get());
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((caret, caret)),
        "Esc with zero hits keeps the pre-find caret"
    );
    assert_eq!(
        view.scroll.scroll_offset().y,
        scroll_before,
        "Esc with zero hits keeps the pre-find scroll position"
    );
}

#[test]
fn escaping_the_find_bar_keeps_the_active_match_selected() {
    let source = FakeSource::new(&[("p1", "One", "alpha beta alpha gamma alpha")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "alpha");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 1);

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.find.open.get_untracked());
    assert_eq!(focused_node(), buffer.host.get());
    let (_, _, view) = state.active_view().expect("active view");
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((11, 16)),
        "Esc keeps the active match selected for immediate editing"
    );
}

#[test]
fn find_toggles_handle_case_regex_and_invalid_patterns_safely() {
    let source = FakeSource::new(&[("p1", "One", "Foo foo FOO a1 b22 c333")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "foo");
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);

    click_text_action(&mut ui, "Aa");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 1);
    click_text_action(&mut ui, "Aa");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);

    state.set_find_query(r"\d+".to_owned());
    ui.update();
    click_text_action(&mut ui, ".*");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);
    assert_eq!(state.find.error.get_untracked(), None);

    state.set_find_query("(".to_owned());
    ui.update();
    assert!(
        state.find.error.get_untracked().is_some(),
        "an invalid regex is shown as an error"
    );
    assert!(state.find.highlights.get_untracked().matches.is_empty());
    assert!(
        visible_text().contains(FIND_REGEX_ERROR),
        "the short error text is displayed safely: {}",
        visible_text()
    );
    assert!(
        !visible_text().contains("unclosed"),
        "the regex engine's raw diagnostic is not shown: {}",
        visible_text()
    );

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.find.open.get_untracked());
}

#[test]
fn find_replace_one_and_all_are_one_undo_step_each() {
    let source = FakeSource::new(&[("p1", "One", "foo bar foo baz foo")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    shortcut(&mut ui, "h");
    ui.update();
    assert!(state.find.open.get_untracked());
    assert_eq!(focused_node(), state.find.replace_input.get());
    state.set_find_query("foo".to_owned());
    state.set_find_replace("X".to_owned());
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);

    click_text_action(&mut ui, "1件置換");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "X bar foo baz foo");
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 2);

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert_eq!(focused_node(), buffer.host.get());
    shortcut(&mut ui, "z");
    assert_eq!(
        buffer.text.get_untracked(),
        "foo bar foo baz foo",
        "one undo restores the single replacement"
    );

    shortcut(&mut ui, "f");
    ui.update();
    state.set_find_query("foo".to_owned());
    state.set_find_replace("X".to_owned());
    ui.update();
    click_text_action(&mut ui, "一括置換");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "X bar X baz X");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    shortcut(&mut ui, "z");
    assert_eq!(
        buffer.text.get_untracked(),
        "foo bar foo baz foo",
        "one undo restores the bulk replacement"
    );
}

#[test]
fn find_controls_keep_focus_and_undo_working() {
    let source = FakeSource::new(&[("p1", "One", "alpha beta alpha gamma alpha")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();

    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "alpha");
    ui.update();
    assert_eq!(focused_node(), state.find.query_input.get());
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 3);

    click_text_action(&mut ui, "Aa");
    ui.update();
    assert_eq!(
        focused_node(),
        state.find.query_input.get(),
        "clicking a toggle restores the search input"
    );
    click_text_action(&mut ui, ".*");
    ui.update();
    assert_eq!(
        focused_node(),
        state.find.query_input.get(),
        "clicking the regex toggle restores the search input"
    );
    click_text_action(&mut ui, ".*");
    ui.update();
    click_text_action(&mut ui, "Aa");
    ui.update();
    type_text(&mut ui, "x");
    ui.update();
    assert_eq!(
        state.find.query.get_untracked(),
        "alphax",
        "typing after the toggle still reaches the search input"
    );
    state.set_find_query("alpha".to_owned());
    ui.update();

    click_icon_button(&mut ui, &icons::EXPAND_MORE.ch.to_string());
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 1);
    assert_eq!(
        focused_node(),
        state.find.query_input.get(),
        "the next-match button keeps focus in the search input"
    );
    click_icon_button(&mut ui, &icons::CHEVRON_UP.ch.to_string());
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 0);
    assert_eq!(focused_node(), state.find.query_input.get());

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.find.open.get_untracked());
    buffer.host.focus();
    ui.update();
    let (_, _, view) = state.active_view().expect("the active view");
    view.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "X");
    ui.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "Xalpha beta alpha gamma alpha",
        "the editor edit is new"
    );
    shortcut(&mut ui, "f");
    ui.update();
    buffer.host.focus();
    ui.update();
    click_text_action(&mut ui, "Aa");
    ui.update();
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "a control clicked while the editor was focused returns to the editor"
    );
    shortcut(&mut ui, "z");
    ui.update();
    assert_eq!(
        buffer.text.get_untracked(),
        "alpha beta alpha gamma alpha",
        "Ctrl+Z still undoes the editor edit after clicking a bar control"
    );
}

#[test]
fn replace_buttons_keep_focus_in_the_replace_field() {
    let source = FakeSource::new(&[("p1", "One", "foo foo")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    shortcut(&mut ui, "h");
    ui.update();
    state.set_find_query("foo".to_owned());
    ui.update();
    type_text(&mut ui, "X");
    ui.update();
    assert_eq!(state.find.replace.get_untracked(), "X");
    assert_eq!(focused_node(), state.find.replace_input.get());

    click_text_action(&mut ui, "1件置換");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "X foo");
    assert_eq!(
        focused_node(),
        state.find.replace_input.get(),
        "replacing one match restores the replace input"
    );
    type_text(&mut ui, "Y");
    ui.update();
    assert_ne!(
        state.find.replace.get_untracked(),
        "X",
        "typing after the replace button reaches the replace input"
    );

    click_text_action(&mut ui, "一括置換");
    ui.update();
    assert_eq!(
        focused_node(),
        state.find.replace_input.get(),
        "bulk replace restores the replace input"
    );
}

#[test]
fn find_and_replace_inputs_ignore_preedit_keys() {
    let source = FakeSource::new(&[("p1", "One", "foo foo")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "foo");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 2);
    assert_eq!(focused_node(), state.find.query_input.get());

    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(
        state.find.index.get_untracked(),
        0,
        "Enter during preedit does not step the search"
    );
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        state.find.index.get_untracked(),
        0,
        "arrows during preedit do not step the search"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(
        state.find.open.get_untracked(),
        "Escape during preedit keeps the find bar"
    );
    ime_preedit(&mut ui, None);
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(state.find.index.get_untracked(), 1);

    state.set_find_replace("X".to_owned());
    ui.update();
    shortcut(&mut ui, "h");
    ui.update();
    assert_eq!(focused_node(), state.find.replace_input.get());
    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(
        buffer.text.get_untracked(),
        "foo foo",
        "Enter during preedit does not replace"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(
        state.find.open.get_untracked(),
        "Escape during preedit keeps the replace bar"
    );
    ime_preedit(&mut ui, None);
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.find.open.get_untracked());
}

#[test]
fn switching_tabs_and_home_hides_the_find_bar() {
    let source = FakeSource::new(&[("p1", "One", "foo foo"), ("p2", "Two", "foo bar")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "foo");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 2);

    state.open("p2", "Two", "page", true);
    state.switch_tab(1);
    ui.update();
    assert!(
        !state.find.open.get_untracked(),
        "switching tabs closes the find bar"
    );
    assert!(
        state.find.highlights.get_untracked().matches.is_empty(),
        "the old page's highlights are dropped"
    );
    assert_eq!(
        state.find.query.get_untracked(),
        "",
        "closing the bar clears the query for the next open"
    );
    assert!(!visible_text().contains("1件置換"));

    shortcut(&mut ui, "f");
    ui.update();
    assert!(state.find.open.get_untracked());
    type_text(&mut ui, "foo");
    ui.update();
    assert_eq!(
        state.find.highlights.get_untracked().matches.len(),
        1,
        "reopening on the new tab searches the new page"
    );

    shortcut(&mut ui, "t");
    ui.update();
    assert!(
        state.active_id().is_some_and(|id| is_home_id(&id)),
        "Ctrl+T opens the home tab"
    );
    assert!(
        !state.find.open.get_untracked(),
        "going home closes the find bar"
    );
    assert!(state.find.highlights.get_untracked().matches.is_empty());
    shortcut(&mut ui, "f");
    ui.update();
    assert!(
        !state.find.open.get_untracked(),
        "Ctrl+F does nothing on the home tab"
    );
    assert!(!visible_text().contains("1件置換"));
}

#[test]
fn find_bar_sits_above_the_daily_button_and_fits_narrow_windows() {
    let source = FakeSource::new(&[("p1", "One", "foo foo")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();
    shortcut(&mut ui, "f");
    ui.update();
    let bar = find_bar_root(&state).expect("the find bar");
    let rect = with_doc(|document| document.window_rect(bar).expect("the bar is laid out"));
    assert_eq!(rect.x, 20);
    assert_eq!(rect.width, 460);
    assert_eq!(
        rect.y + rect.height,
        900 - 60,
        "the bar ends 60px above the window bottom"
    );
    assert!(
        rect.y + rect.height <= 900 - 18 - 30 - 12,
        "the bar clears the daily button by 12px"
    );

    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(400, 900),
        scale: Scale::ONE,
    });
    ui.update();
    let bar = find_bar_root(&state).expect("the find bar");
    let rect = with_doc(|document| document.window_rect(bar).expect("the bar is laid out"));
    assert_eq!(rect.x, 20);
    assert_eq!(rect.width, 360, "narrow windows keep 20px gutters");
}

#[test]
fn j_and_k_scroll_the_unfocused_page_without_stealing_typing() {
    let body: String = (0..60)
        .map(|index| format!("paragraph {index} text\n\n"))
        .collect();
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let scroll = state.view_for_id("p1").expect("view").1.scroll;

    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    type_text(&mut ui, "j");
    assert!(
        buffer.text.get_untracked().starts_with("jparagraph 0"),
        "typing in the editor still inserts j"
    );
    assert_eq!(
        scroll.scroll_offset().y,
        0.0,
        "the focused editor does not page-scroll on j"
    );

    state.root.focus();
    ui.update();
    type_text(&mut ui, "j");
    assert!(
        scroll.scroll_offset().y > 0.0,
        "j scrolls the unfocused page"
    );
    let down = scroll.scroll_offset().y;
    type_text(&mut ui, "k");
    assert!(
        scroll.scroll_offset().y < down,
        "k scrolls the page back up"
    );
}

#[test]
fn j_and_k_scroll_the_home_tab() {
    let ids: Vec<String> = (0..80).map(|index| format!("p{index}")).collect();
    let titles: Vec<String> = (0..80).map(|index| format!("Page {index}")).collect();
    let pages: Vec<(&str, &str, &str)> = ids
        .iter()
        .zip(titles.iter())
        .map(|(id, title)| (id.as_str(), title.as_str(), "body"))
        .collect();
    let source = FakeSource::new(&pages);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    state.open_home();
    ui.update();
    state.root.focus();
    ui.update();
    type_text(&mut ui, "j");
    let home_id = state.active_id().expect("home active");
    let scroll = state
        .home_scrolls
        .borrow()
        .get(&home_id)
        .copied()
        .expect("home scroll node");
    assert!(
        scroll.scroll_offset().y > 0.0,
        "j scrolls the home tab when it has no focused input"
    );
}

#[test]
fn ctrl_k_reaches_the_palette_after_tab_switches_closes_and_clicks() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    ui.update();
    state.switch_tab(1);
    ui.update();
    assert!(focused_node().is_some(), "tab switch leaves focus mounted");
    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    state.close_tab(1);
    ui.update();
    ui.update();
    assert!(
        focused_node().is_some(),
        "closing a tab leaves focus mounted"
    );
    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());

    shortcut(&mut ui, "t");
    ui.update();
    assert!(focused_node().is_some(), "home tab leaves focus mounted");
    shortcut(&mut ui, "k");
    ui.update();
    assert!(state.palette_open.get_untracked());
}
#[test]
fn find_scrolls_to_the_active_match() {
    let mut body = String::from("first\n");
    for index in 0..80 {
        body.push_str(&format!("line {index}\n"));
    }
    body.push_str("target line\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    shortcut(&mut ui, "f");
    ui.update();
    assert_eq!(
        focused_node(),
        state.find.query_input.get(),
        "the body is unfocused while the find field drives scrolling"
    );
    state.set_find_query("target".to_owned());
    ui.update();
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 1);
    let scroll = state.view_for_id("p1").expect("view").1.scroll;
    assert!(
        scroll.scroll_offset().y > 0.0,
        "the page follows the active match near the end: {}",
        scroll.scroll_offset().y
    );
}

#[test]
fn enter_and_shift_enter_step_between_matches_and_scroll_to_the_active_one() {
    let mut body = String::from("needle at the top\n");
    for index in 0..80 {
        body.push_str(&format!("line {index}\n"));
    }
    body.push_str("needle near the end\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "needle");
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 2);
    assert_eq!(state.find.index.get_untracked(), 0);
    let scroll = state.view_for_id("p1").expect("view").1.scroll;
    let top = scroll.scroll_offset().y;
    assert!(top < 5.0, "the first match starts at the top: {top}");

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 1);
    let at_end = scroll.scroll_offset().y;
    assert!(
        at_end > top,
        "Enter scrolls the off-screen next match into view: {at_end} vs {top}"
    );
    assert_eq!(
        focused_node(),
        state.find.query_input.get(),
        "stepping keeps focus in the search input"
    );

    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 0);
    assert!(
        scroll.scroll_offset().y < at_end,
        "Shift+Enter scrolls back to the previous match: {} (was {at_end})",
        scroll.scroll_offset().y
    );

    // Even if focus fell outside the inputs, the open find bar still steps
    // on Enter and returns focus to the search field.
    state.root.focus();
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(state.find.index.get_untracked(), 1);
    assert_eq!(focused_node(), state.find.query_input.get());
}

#[test]
fn closing_the_find_bar_clears_the_query_and_replacement() {
    let source = FakeSource::new(&[("p1", "One", "alpha beta alpha")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    ui.update();
    shortcut(&mut ui, "f");
    ui.update();
    type_text(&mut ui, "alpha");
    state.set_find_replace("X".to_owned());
    ui.update();
    assert_eq!(state.find.query.get_untracked(), "alpha");
    assert_eq!(state.find.replace.get_untracked(), "X");

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.find.open.get_untracked());
    assert_eq!(state.find.query.get_untracked(), "");
    assert_eq!(state.find.replace.get_untracked(), "");
    assert!(state.find.highlights.get_untracked().matches.is_empty());

    shortcut(&mut ui, "f");
    ui.update();
    assert!(state.find.open.get_untracked());
    assert_eq!(state.find.query.get_untracked(), "");
    assert_eq!(state.find.replace.get_untracked(), "");
    assert!(state.find.highlights.get_untracked().matches.is_empty());
}

#[test]
fn home_is_a_history_step_so_back_returns_to_it_in_one_go() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    ui.update();
    let home_id = state.active_id().expect("home active");
    assert!(is_home_id(&home_id));

    state.open_page("p2", "Two", "page");
    ui.update();
    let tab = state.tabs.get_untracked()[state.active_index()].clone();
    assert_eq!(tab.id, "p2");
    assert_eq!(
        tab.history,
        vec![home_id.clone(), "p2".to_owned()],
        "the home view is kept one step back"
    );
    assert_eq!(tab.history_index, 1);

    state.back();
    ui.update();
    ui.update();
    assert_eq!(
        state.active_id().as_deref(),
        Some(home_id.as_str()),
        "Back returns to home in one step"
    );

    state.forward();
    ui.update();
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some("p2"));
}

#[test]
fn going_back_to_home_restores_the_home_scroll_position() {
    let pages: Vec<(String, String, String)> = (0..80)
        .map(|index| {
            (
                format!("p{index}"),
                format!("Page {index}"),
                "body".to_owned(),
            )
        })
        .collect();
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    ui.update();
    let home_id = state.active_id().expect("home active");
    let scroll = state
        .home_scrolls
        .borrow()
        .get(&home_id)
        .copied()
        .expect("home scroll node");
    scroll.scroll_to(0.0, 300.0);
    ui.update();
    let before = scroll.scroll_offset().y;
    assert!(before > 0.0, "the home can scroll: {before}");

    state.open_page("p2", "Page 2", "page");
    ui.update();
    state.back();
    ui.update();
    ui.update();
    assert_eq!(state.active_id().as_deref(), Some(home_id.as_str()));
    let restored = state
        .home_scrolls
        .borrow()
        .get(&home_id)
        .copied()
        .expect("home scroll node after back")
        .scroll_offset()
        .y;
    assert!(
        (restored - before).abs() < 2.0,
        "back restores the home scroll: {restored} vs {before}"
    );
}

#[test]
fn home_cards_draw_the_real_thumbnail_original() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let bytes = tiny_png(4, 3);
    let attachment = source.add_attachment("att-1", "thumb.png", "image/png", Some(&bytes));
    source
        .summaries
        .borrow_mut()
        .iter_mut()
        .find(|summary| summary.id == "p1")
        .expect("p1 summary")
        .thumbnail = Some(attachment.id.clone());
    source
        .summaries
        .borrow_mut()
        .iter_mut()
        .find(|summary| summary.id == "p1")
        .expect("p1 summary")
        .excerpt = "最初の行\n次の行".to_owned();
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    state.close_tab_by_id("p1");
    ui.update();
    let image = find_image_node()
        .expect("the home card draws the attachment image instead of only the placeholder");
    with_doc(|document| {
        assert_eq!(
            document.nodes[image].computed.object_fit,
            ObjectFit::Contain,
            "the home thumbnail shows the whole image"
        );
    });
    let text = visible_text();
    assert!(
        text.contains("最初の行") && text.contains("次の行"),
        "a multi-line summary excerpt is shown on the thumbnail card: {text}"
    );
}

#[test]
fn a_transient_attachment_failure_is_not_cached_as_settled_and_recovers() {
    let bytes = tiny_png(4, 3);
    let hash = crate::source::sha256_hex(&bytes);
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "pic.png", "image/png", Some(&bytes));
    source.attachment_failures.borrow_mut().insert(
        ("att-1".to_owned(), hash),
        AttachmentFailure::Unavailable("temporary".to_owned()),
    );
    source.fail_attachment_get.set(true);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert!(find_image_node().is_none());
    let buffer = buffer_of(&state, "p1");
    assert!(
        buffer
            .embeds
            .get_untracked()
            .values()
            .any(|entry| entry.rev.is_none()),
        "a transient failure keeps no settled revision"
    );

    source.fail_attachment_get.set(false);
    let body = "intro\n\n![[id:att-1]]\n ".to_owned();
    buffer.text.set(body.clone());
    state.on_buffer_change("p1", &body);
    ui.update();
    assert!(
        find_image_node().is_some(),
        "the attachment resolves after the temporary failure clears"
    );
}

#[test]
fn a_missing_attachment_original_is_not_fetched_again_on_every_edit() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "missing.png", "image/png", None);
    source.attachment_failures.borrow_mut().insert(
        ("att-1".to_owned(), String::new()),
        AttachmentFailure::Missing("添付の原本が見つかりません".to_owned()),
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let text = visible_text();
    assert!(text.contains("missing.png"), "{text}");
    assert!(text.contains("見つかりません"), "{text}");
    let gets = source.attachment_gets.get();

    let buffer = buffer_of(&state, "p1");
    let body = "intro\n\n![[id:att-1]]\nchanged".to_owned();
    buffer.text.set(body.clone());
    state.on_buffer_change("p1", &body);
    ui.update();
    assert_eq!(
        source.attachment_gets.get(),
        gets,
        "a settled missing original is not re-fetched for an edit"
    );
}

#[test]
fn replacing_one_match_with_the_query_text_advances_past_the_inserted_match() {
    let source = FakeSource::new(&[("p1", "One", "foo foo")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    shortcut(&mut ui, "h");
    ui.update();
    state.set_find_query("foo".to_owned());
    state.set_find_replace("foofoo".to_owned());
    ui.update();
    assert_eq!(state.find.highlights.get_untracked().matches.len(), 2);

    click_text_action(&mut ui, "1件置換");
    ui.update();
    assert_eq!(buffer.text.get_untracked(), "foofoo foo");
    let matches = state.find.highlights.get_untracked().matches;
    let index = state.find.index.get_untracked();
    assert_eq!(
        matches.get(index).map(|range| range.start),
        Some(7),
        "the active match moves past the inserted search text: {matches:?} index {index}"
    );
}

#[test]
fn the_lightbox_keeps_the_image_aspect_ratio_with_contain_sizing() {
    let source = FakeSource::new(&[("p1", "One", "intro\n\n![[id:att-1]]\n")]);
    source.add_attachment("att-1", "wide.png", "image/png", Some(&tiny_png(4, 3)));
    {
        let mut workspaces = source.workspaces.borrow_mut();
        let page = &mut workspaces.get_mut("att-1").expect("attachment page").page;
        for attribute in &mut page.attributes {
            match attribute.key.as_str() {
                "width" => attribute.value = json!(1200),
                "height" => attribute.value = json!(800),
                _ => {}
            }
        }
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();
    let image = find_image_node().expect("the inline image is drawn");
    click_node(&mut ui, image);
    assert!(state.lightbox.get_untracked().is_some());

    let filename = find_text_node("wide.png").expect("the viewer filename");
    let viewer_image = with_doc(|document| {
        let chip = document.nodes[filename].parent.expect("chip");
        let overlay = document.nodes[chip].parent.expect("overlay");
        document.nodes[overlay]
            .children
            .iter()
            .copied()
            .find(|id| matches!(document.nodes[*id].kind, NodeKind::Image(_)))
            .expect("viewer image")
    });
    let rect = with_doc(|document| {
        document
            .window_rect(viewer_image)
            .expect("viewer image laid out")
    });
    assert!(rect.width <= 1000, "{rect:?}");
    assert!(rect.height <= 580, "{rect:?}");
    assert!(
        (rect.width as f32 / rect.height as f32 - 1.5).abs() < 0.02,
        "the viewer preserves the 3:2 aspect ratio: {rect:?}"
    );
}

#[test]
fn ctrl_v_with_a_clipboard_image_uploads_an_attachment_embed() {
    let source = FakeSource::new(&[("p1", "One", "hello world")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(5, 5);
    ui.update();
    let calls = Rc::new(Cell::new(0));
    let counter = calls.clone();
    *state.clipboard_image_reader.borrow_mut() = Box::new(move || {
        counter.set(counter.get() + 1);
        ClipboardImage::Image {
            name: "clipboard.png".to_owned(),
            media_type: "image/png".to_owned(),
            bytes: tiny_png(2, 2),
        }
    });

    shortcut_with(&mut ui, "v", Modifiers::PRIMARY);
    ui.update();

    assert_eq!(calls.get(), 1, "the clipboard is probed once per Ctrl+V");
    let puts = source.attachment_puts.borrow();
    assert_eq!(
        puts.len(),
        1,
        "the image is uploaded through attachment_put"
    );
    assert_eq!(puts[0].0, "clipboard.png");
    assert_eq!(puts[0].1, "image/png");
    assert_eq!(puts[0].2, tiny_png(2, 2));
    let body = buffer.text.get_untracked();
    assert!(body.contains("![[id:att-0]]"), "{body}");
    assert!(buffer.dirty.get(), "the insertion is an editor edit");
}

#[test]
fn ctrl_v_without_an_image_keeps_the_normal_text_paste_path() {
    let source = FakeSource::new(&[("p1", "One", "hello world")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    *state.clipboard_image_reader.borrow_mut() = Box::new(|| ClipboardImage::None);
    ui.take_requests();

    shortcut_with(&mut ui, "v", Modifiers::PRIMARY);

    assert!(
        ui.take_requests().iter().any(|request| matches!(
            request,
            anti_webui::core::platform::PlatformRequest::Paste(
                anti_webui::core::event::ClipboardKind::Clipboard
            )
        )),
        "no image leaves Ctrl+V to the framework's text paste"
    );
    assert!(source.attachment_puts.borrow().is_empty());
    assert_eq!(buffer.text.get_untracked(), "hello world");
}

#[test]
fn ctrl_v_in_an_embedded_editor_pastes_into_that_target_buffer() {
    let source = FakeSource::new(&[
        ("p1", "Host", "intro\n\n![[id:p2]]\n"),
        ("p2", "Target", "target body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.host.focus();
    view.editor.select(0, 0);
    ui.update();
    *state.clipboard_image_reader.borrow_mut() = Box::new(|| ClipboardImage::Image {
        name: "clipboard.png".to_owned(),
        media_type: "image/png".to_owned(),
        bytes: tiny_png(2, 2),
    });

    shortcut_with(&mut ui, "v", Modifiers::PRIMARY);
    ui.update();

    assert_eq!(source.attachment_puts.borrow().len(), 1);
    assert!(
        p2.text.get_untracked().contains("![[id:att-0]]"),
        "the embed target receives the attachment embed: {}",
        p2.text.get_untracked()
    );
    assert_eq!(
        buffer_of(&state, "p1").text.get_untracked(),
        "intro\n\n![[id:p2]]\n",
        "the host body is not rewritten"
    );
}

#[test]
fn ctrl_v_clipboard_image_failures_notify_without_touching_the_document() {
    let source = FakeSource::new(&[("p1", "One", "hello world")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    *state.clipboard_image_reader.borrow_mut() =
        Box::new(|| ClipboardImage::Error("画像をクリップボードから取得できません".to_owned()));

    shortcut_with(&mut ui, "v", Modifiers::PRIMARY);
    ui.update();
    assert_eq!(
        state.attachment_error.get_untracked().as_deref(),
        Some("画像をクリップボードから取得できません")
    );
    assert!(source.attachment_puts.borrow().is_empty());
    assert_eq!(buffer.text.get_untracked(), "hello world");

    source.fail_attachment_put.set(true);
    *state.clipboard_image_reader.borrow_mut() = Box::new(|| ClipboardImage::Image {
        name: "clipboard.png".to_owned(),
        media_type: "image/png".to_owned(),
        bytes: tiny_png(2, 2),
    });
    shortcut_with(&mut ui, "v", Modifiers::PRIMARY);
    ui.update();
    assert_eq!(
        state.attachment_error.get_untracked().as_deref(),
        Some("添付を保存できません")
    );
    assert_eq!(buffer.text.get_untracked(), "hello world");
}

#[test]
fn clipboard_image_type_selection_prefers_common_image_types() {
    assert_eq!(
        select_clipboard_image_type("text/plain\nimage/png\n"),
        Some("image/png".to_owned())
    );
    assert_eq!(
        select_clipboard_image_type("image/jpeg\nimage/png\n"),
        Some("image/png".to_owned())
    );
    assert_eq!(
        select_clipboard_image_type("text/plain\nimage/webp\n"),
        Some("image/webp".to_owned())
    );
    assert_eq!(select_clipboard_image_type("text/plain\n"), None);
    assert_eq!(clipboard_image_name("image/png"), "clipboard.png");
    assert_eq!(clipboard_image_name("image/jpeg"), "clipboard.jpg");
}

#[test]
fn ctrl_shift_n_opens_a_new_window_with_home() {
    let source = FakeSource::new(&[("p1", "One", "one")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();

    shortcut_with(
        &mut ui,
        "n",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "Ctrl+Shift+N asks for one new window");
    assert!(opens[0].options.top_level);
    assert_eq!(state.windows.borrow().len(), 2);
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    let all = state.all_tabs();
    assert!(all.iter().any(|tab| tab.id == "p1"));
    assert!(
        all.iter().any(|tab| is_home_id(&tab.id)),
        "the new window opens on the temporary home tab"
    );
}

#[test]
fn ctrl_alt_n_moves_the_active_tab_to_a_new_window() {
    let source = FakeSource::new(&[("p1", "One", "one"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    state.switch_tab(1);
    ui.update();
    assert_eq!(state.active_id_untracked().as_deref(), Some("p2"));
    let _ = anti_webui::core::window::take_opens();

    shortcut_with(
        &mut ui,
        "n",
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "the tab is detached into one new window");
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    assert_eq!(state.windows.borrow().len(), 2);
    let all = state.all_tabs();
    assert_eq!(all.iter().filter(|tab| tab.id == "p2").count(), 1);
    assert!(
        state.closed_tabs.get_untracked().is_empty(),
        "moving a tab is not closing it"
    );
    assert!(
        state.buffer("p2").is_some(),
        "the shared buffer stays alive"
    );
}

#[test]
fn detaching_the_only_tab_closes_the_empty_source_window_safely() {
    let source = FakeSource::new(&[("p1", "One", "one")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();

    shortcut_with(
        &mut ui,
        "n",
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        },
    );
    ui.update();

    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1);
    assert_eq!(state.tabs.get_untracked().len(), 0);
    let windows = state.windows.borrow();
    assert_eq!(
        windows.len(),
        1,
        "the source window is unregistered after its only tab moves"
    );
    let destination_tabs = windows[0].tabs.get_untracked();
    assert_eq!(destination_tabs.len(), 1);
    assert_eq!(destination_tabs[0].id, "p1");
}

#[test]
fn attachment_and_embed_menus_close_on_outside_interaction() {
    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:att-1]]\n\n![[id:p2]]\n"),
        ("p2", "Two", "two"),
    ]);
    source.add_attachment("att-1", "wide.png", "image/png", Some(&tiny_png(4, 3)));
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 900),
        scale: Scale::ONE,
    });
    ui.update();
    let image = find_image_node().expect("the inline image is drawn");
    let center = with_doc(|document| {
        let rect = document.window_rect(image).expect("image laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    let outside = PointF::new(4.0, 4.0);

    // Outside click.
    click_other_button(&mut ui, center, PointerButton::Secondary);
    assert!(visible_text().contains("画像をコピー"));
    click_point(&mut ui, outside);
    assert!(!visible_text().contains("画像をコピー"));

    // Escape.
    click_other_button(&mut ui, center, PointerButton::Secondary);
    assert!(visible_text().contains("画像をコピー"));
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!visible_text().contains("画像をコピー"));

    // Scrolling.
    click_other_button(&mut ui, center, PointerButton::Secondary);
    assert!(visible_text().contains("画像をコピー"));
    ui.handle_event(WindowEvent::Scroll {
        position: center,
        delta_x: 0.0,
        delta_y: 32.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Wheel,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    assert!(!visible_text().contains("画像をコピー"));

    // Another interaction: a key press closes the embed menu too.
    click_embed_menu_for_title(&mut ui, "Two");
    assert!(visible_text().contains("リンク解除"));
    type_text(&mut ui, "x");
    assert!(!visible_text().contains("リンク解除"));
}

#[test]
fn home_updated_sort_orders_by_timestamp_and_reorders_after_save() {
    let source = FakeSource::new(&[
        ("a", "Alpha", "alpha body"),
        ("b", "Beta", "beta body"),
        ("c", "Gamma", "gamma body"),
    ]);
    {
        let mut summaries = source.summaries.borrow_mut();
        for summary in summaries.iter_mut() {
            summary.updated_at = match summary.id.as_str() {
                "b" => 1,
                _ => 0,
            };
        }
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    ui.update();
    // Close the initial page tab so only home cards supply the titles.
    state.close_tab_by_id("a");
    ui.update();
    let text = visible_text();
    assert_eq!(
        order_of(&text, &["Alpha", "Beta", "Gamma"]),
        vec!["Beta", "Alpha", "Gamma"],
        "updated order follows updated_at, not the incoming vector order: {text}"
    );

    // Editing Alpha makes it the newest page and re-sorts the home cards.
    state.open("a", "Alpha", "page", true);
    ui.update();
    state.switch_tab(1);
    ui.update();
    let buffer = buffer_of(&state, "a");
    buffer.text.set("alpha edited".to_owned());
    state.on_buffer_change("a", "alpha edited");
    state.save_active();
    ui.update();
    state.switch_tab(0);
    ui.update();
    let text = visible_text();
    assert_eq!(
        order_of(&text, &["Alpha", "Beta", "Gamma"]),
        vec!["Alpha", "Beta", "Gamma"],
        "saving updates the summary timestamp and re-sorts home: {text}"
    );
}
#[test]
fn link_completion_shows_candidates_and_commits_without_double_brackets() {
    let source = FakeSource::new(&[
        ("p1", "One", "start\n"),
        ("p2", "Alpha", "alpha body"),
        ("p3", "Alpine", "alpine body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let end = buffer.text.get_untracked().len();
    buffer.host.focus();
    buffer.editor.select(end, end);
    ui.update();
    type_text(&mut ui, "[[Al");
    assert_eq!(buffer.text.get_untracked(), "start\n[[Al]]");
    let opened = state
        .completion
        .open
        .get_untracked()
        .expect("completion open");
    assert_eq!(opened.candidates.len(), 2, "{:?}", opened.candidates);
    assert_eq!(opened.candidates[0].title, "Alpha");
    assert_eq!(opened.create_title.as_deref(), Some("Al"));
    let text = visible_text();
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Alpine"), "{text}");
    assert!(text.contains("『Al』を作成"), "{text}");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(buffer.text.get_untracked(), "start\n[[Alpha]]");
    assert!(state.completion.open.get_untracked().is_none());
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), "start\n[[Al]]");
}

fn focus_body_end(ui: &mut Ui, state: &FolioState, id: &str) {
    let buffer = buffer_of(state, id);
    let end = buffer.text.get_untracked().len();
    buffer.host.focus();
    buffer.editor.select(end, end);
    ui.update();
}

#[test]
fn link_completion_arrow_keys_escape_ime_and_click() {
    let source = FakeSource::new(&[
        ("p1", "One", "start"),
        ("p2", "Alpha", "alpha body"),
        ("p3", "Alpine", "alpine body"),
        ("p4", "Beta", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    focus_body_end(&mut ui, &state, "p1");
    type_text(&mut ui, "[[Al");
    assert!(state.completion.open.get_untracked().is_some());
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 1);
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 0);

    // IME preedit closes the popup and leaves the text alone.
    ime_preedit(&mut ui, Some("にほ"));
    assert!(state.completion.open.get_untracked().is_none());
    assert_eq!(buffer.text.get_untracked(), "start[[Al]]");
    ime_preedit(&mut ui, None);

    // Escape closes without editing; typing the next character reopens.
    type_text(&mut ui, "p");
    assert!(state.completion.open.get_untracked().is_some());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(state.completion.open.get_untracked().is_none());
    assert_eq!(buffer.text.get_untracked(), "start[[Alp]]");

    // Click commits the only candidate and returns focus to the editor.
    type_text(&mut ui, "i");
    let popup = state.completion.open.get_untracked().expect("reopened");
    assert_eq!(popup.candidates[0].title, "Alpine");
    let text = find_text_node("Alpine").expect("candidate row");
    click_node(&mut ui, text);
    assert_eq!(buffer.text.get_untracked(), "start[[Alpine]]");
    assert!(state.completion.open.get_untracked().is_none());
    assert_eq!(focused_node(), buffer.host.get());

    // A second completion session closes when focus leaves for the palette.
    let end = buffer.text.get_untracked().len();
    buffer.editor.select(end, end);
    ui.update();
    type_text(&mut ui, "[[B");
    assert!(state.completion.open.get_untracked().is_some());
    shortcut(&mut ui, "k");
    assert!(state.completion.open.get_untracked().is_none());
    assert!(state.palette_open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
}

#[test]
fn link_completion_ctrl_e_cancels_without_committing() {
    let source = FakeSource::new(&[
        ("p1", "One", "start"),
        ("p2", "Alpha", "alpha body"),
        ("p3", "Alpine", "alpine body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    focus_body_end(&mut ui, &state, "p1");
    type_text(&mut ui, "[[Al");
    assert!(state.completion.open.get_untracked().is_some());
    // Select a non-default candidate first so a wrong commit is visible.
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 1);

    shortcut(&mut ui, "e");
    assert!(
        state.completion.open.get_untracked().is_none(),
        "Ctrl+E closes the completion popup"
    );
    assert_eq!(
        buffer.text.get_untracked(),
        "start[[Al]]",
        "Ctrl+E cancels without accepting the selected candidate"
    );
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "Ctrl+E returns focus to the editor like Escape"
    );

    // Without an open popup Ctrl+E keeps its normal behavior and does not
    // reopen completion or edit the document.
    shortcut(&mut ui, "e");
    assert!(state.completion.open.get_untracked().is_none());
    assert_eq!(buffer.text.get_untracked(), "start[[Al]]");
    assert_eq!(focused_node(), buffer.host.get());
}

#[test]
fn link_completion_exact_match_has_no_create_row_and_scrolls_twenty() {
    let mut pages: Vec<(String, String, String)> = (0..12)
        .map(|i| (format!("p{i}"), format!("Page{i:02}"), format!("body {i}")))
        .collect();
    pages.insert(
        0,
        ("main".to_owned(), "Main".to_owned(), "start".to_owned()),
    );
    let refs: Vec<(&str, &str, &str)> = pages
        .iter()
        .map(|(id, title, body)| (id.as_str(), title.as_str(), body.as_str()))
        .collect();
    let source = FakeSource::new(&refs);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "main");
    focus_body_end(&mut ui, &state, "main");
    type_text(&mut ui, "[[Page");
    let popup = state.completion.open.get_untracked().expect("popup");
    assert_eq!(popup.candidates.len(), 12);
    assert_eq!(popup.create_title.as_deref(), Some("Page"));
    let text = visible_text();
    assert!(text.contains("『Page』を作成"), "{text}");
    // The list viewport is capped at 8 rows (240px) and overflows.
    let viewport_height = with_doc(|document| {
        let mut stack = vec![state.completion.root.get().expect("popup root")];
        let mut found = None;
        while let Some(id) = stack.pop() {
            let node = &document.nodes[id];
            if node.computed.overflow_y == Overflow::Scroll {
                found = Some(document.scale.to_logical(node.abs.height as f32));
            }
            stack.extend(node.children.iter().copied());
        }
        found
    })
    .expect("scrollable candidate viewport");
    assert_eq!(viewport_height, 240.0);
    for _ in 0..9 {
        press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    }
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 9);
    assert!(state.completion.list_scroll.get_untracked() > 0.0);
    assert_eq!(buffer.text.get_untracked(), "start[[Page]]");

    // Exact title: no create row.
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    let end = buffer.text.get_untracked().len();
    buffer.editor.select(end, end);
    ui.update();
    buffer.text.set("start[[Page0]]".to_owned());
    buffer
        .editor
        .select("start[[Page0".len(), "start[[Page0".len());
    ui.update();
    type_text(&mut ui, "1");
    let popup = state.completion.open.get_untracked().expect("exact popup");
    assert_eq!(popup.candidates.len(), 1);
    assert_eq!(popup.candidates[0].title, "Page01");
    assert_eq!(popup.create_title, None);
    assert!(!visible_text().contains("を作成"));
}

#[test]
fn link_completion_create_row_uses_new_page_template_and_opens_new_tab() {
    let source = FakeSource::new(&[]);
    source.seed_page(
        "tpl",
        "Template",
        "---\nuser.status: active\n---\n# {title}\n",
        &["wiki", "template"],
        &[],
    );
    source.seed_settings(&[(FOLIO_NEW_PAGE_TEMPLATE, "tpl")]);
    source.seed_page("p1", "One", "start", &["wiki"], &[]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    focus_body_end(&mut ui, &state, "p1");
    type_text(&mut ui, "[[BrandNew");
    let popup = state.completion.open.get_untracked().expect("create popup");
    assert!(popup.candidates.is_empty());
    assert_eq!(popup.create_title.as_deref(), Some("BrandNew"));
    assert!(visible_text().contains("『BrandNew』を作成"));
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(p1.text.get_untracked(), "start[[BrandNew]]");
    let active = state.active_id_untracked().expect("new tab active");
    assert_ne!(active, "p1");
    let created = buffer_of(&state, &active);
    assert_eq!(created.text.get_untracked(), "# BrandNew\n");
    let workspace = source
        .workspaces
        .borrow()
        .get(&active)
        .cloned()
        .expect("created workspace");
    assert!(
        workspace.info.attributes.iter().any(|attribute| {
            is_visible_property(&attribute.namespace, &attribute.key)
                && attribute.key == "status"
                && attribute.value == serde_json::json!("active")
        }),
        "template frontmatter user.* is copied: {:?}",
        workspace.info.attributes
    );
}

#[test]
fn link_completion_popup_anchors_below_caret_at_360px() {
    let source = FakeSource::new(&[
        ("p1", "One", "start"),
        ("p2", "Alpha", "alpha body"),
        ("p3", "Alpine", "alpine body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    focus_body_end(&mut ui, &state, "p1");
    // Use a line long enough to keep the caret away from the window edge.
    buffer.text.set("intro line\nprefix text ".to_owned());
    let caret_offset = "intro line\nprefix text ".len();
    buffer.editor.select(caret_offset, caret_offset);
    ui.update();
    type_text(&mut ui, "[[Al");
    ui.update();
    let popup = state.completion.open.get_untracked().expect("popup open");
    let caret = popup.caret;
    let root = state.completion.root.get().expect("popup mounted");
    let rect = with_doc(|document| document.window_rect(root).expect("popup laid out"));
    let (x, y, width) = with_doc(|document| {
        (
            document.scale.to_logical(rect.x as f32),
            document.scale.to_logical(rect.y as f32),
            document.scale.to_logical(rect.width as f32),
        )
    });
    assert!((width - 360.0).abs() < 1.0, "popup width {width}");
    assert!(
        (x - caret.x).abs() < 2.0,
        "popup left {x} caret {}",
        caret.x
    );
    assert!(
        (y - (caret.y + caret.height + 4.0)).abs() < 2.0,
        "popup top {y} caret bottom {}",
        caret.y + caret.height
    );
}

const TABLE_ROW_ADD: char = '\u{e000}';
const TABLE_ROW_DELETE: char = '\u{e001}';
const TABLE_COLUMN_ADD: char = '\u{e002}';
const TABLE_COLUMN_DELETE: char = '\u{e003}';

fn table_button(glyph: char) -> NodeId {
    if glyph != icons::SOURCE.ch {
        let order = if glyph == TABLE_ROW_ADD {
            0
        } else if glyph == TABLE_ROW_DELETE {
            1
        } else if glyph == TABLE_COLUMN_ADD {
            2
        } else if glyph == TABLE_COLUMN_DELETE {
            3
        } else {
            panic!("unknown table control icon {glyph:?}");
        };
        let svgs = with_doc(|document| {
            let mut found: Vec<(NodeId, i32)> = Vec::new();
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                let node = &document.nodes[id];
                if node.visible
                    && matches!(node.kind, NodeKind::Svg(_))
                    && let Some(rect) = document.window_rect(id)
                {
                    found.push((id, rect.x));
                }
                stack.extend(node.children.iter().copied());
            }
            found.sort_by_key(|(_, x)| *x);
            found
        });
        let svg = svgs.get(order).unwrap_or_else(|| {
            panic!("table control icon {glyph:?} drawn: {svgs:?}");
        });
        return with_doc(|document| {
            document.nodes[svg.0]
                .parent
                .expect("svg icon has its button parent")
        });
    }
    let icon_node = find_text_node(&glyph.to_string()).expect("table control icon drawn");
    with_doc(|document| {
        let icon = document.nodes[icon_node].parent.expect("icon wrapper");
        document.nodes[icon].parent.expect("icon button")
    })
}

fn click_table_control(ui: &mut Ui, glyph: char) {
    let button = table_button(glyph);
    click_node(ui, button);
}

fn table_source_editor_node(buffer: &Rc<DocumentBuffer>) -> Option<NodeId> {
    let host = buffer.host.get()?;
    with_doc(|document| {
        document
            .nodes
            .iter()
            .find_map(|(id, node)| match &node.kind {
                NodeKind::Editor(_) if id != host => Some(id),
                _ => None,
            })
    })
}

fn source_editor_text(id: NodeId) -> String {
    with_doc(|document| match &document.nodes[id].kind {
        NodeKind::Editor(editor) => editor.text.to_string(),
        _ => panic!("node {id:?} is not an editor"),
    })
}

fn set_source_editor_selection(ui: &mut Ui, id: NodeId, anchor: usize, focus: usize) {
    with_doc(|document| {
        let NodeKind::Editor(editor) = &mut document.nodes[id].kind else {
            panic!("node {id:?} is not an editor");
        };
        editor.select(anchor, focus);
        document.mark_paint();
    });
    ui.update();
}

/// Places a collapsed caret and then moves it off and back so the editor
/// syncs its laid-out caret row, as real key movement does.
fn place_source_editor_caret(ui: &mut Ui, id: NodeId, offset: usize) {
    let len = source_editor_text(id).len();
    set_source_editor_selection(ui, id, offset, offset);
    if offset == 0 && len > 1 {
        press_named(ui, NamedKey::ArrowRight, Modifiers::default());
        press_named(ui, NamedKey::ArrowLeft, Modifiers::default());
    } else if offset > 0 && len > 1 {
        press_named(ui, NamedKey::ArrowLeft, Modifiers::default());
        press_named(ui, NamedKey::ArrowRight, Modifiers::default());
    }
}

fn establish_auto_source_table(ui: &mut Ui, buffer: &Rc<DocumentBuffer>, offset: usize) -> NodeId {
    buffer.host.focus();
    buffer.editor.select(offset, offset);
    ui.update();
    type_text(ui, "| A | B |");
    press_named(ui, NamedKey::Enter, Modifiers::default());
    type_text(ui, "| --- | --- |");
    ui.update();
    let source = table_source_editor_node(buffer).expect("the established table opened its source");
    assert_eq!(
        focused_node(),
        Some(source),
        "the automatic source editor owns focus"
    );
    source
}

fn establish_auto_source_table_from_text(
    ui: &mut Ui,
    buffer: &Rc<DocumentBuffer>,
    offset: usize,
    table: &str,
) -> NodeId {
    buffer.host.focus();
    buffer.editor.select(offset, offset);
    ui.update();
    insert_text_at_once(ui, table);
    ui.update();
    let source = table_source_editor_node(buffer).expect("the inserted table opened its source");
    assert_eq!(
        focused_node(),
        Some(source),
        "the automatic source editor owns focus"
    );
    source
}

fn open_manual_source_table(ui: &mut Ui, buffer: &Rc<DocumentBuffer>) -> NodeId {
    let cell = buffer.cells.borrow()[0].get().expect("header cell");
    click_node(ui, cell);
    click_table_control(ui, icons::SOURCE.ch);
    ui.update();
    ui.update();
    let source = table_source_editor_node(buffer).expect("the manual source editor is mounted");
    assert_eq!(
        focused_node(),
        Some(source),
        "the manual source editor owns focus"
    );
    source
}

fn table_cells_live(buffer: &Rc<DocumentBuffer>) -> bool {
    let cells = buffer.cells.borrow();
    !cells.is_empty() && cells.iter().all(|reference| reference.get().is_some())
}

fn append_source_row(ui: &mut Ui, source: NodeId, row: &str) {
    let len = source_editor_text(source).len();
    set_source_editor_selection(ui, source, len, len);
    press_named(ui, NamedKey::Enter, Modifiers::default());
    type_text(ui, row);
}

fn source_editor_focus(source: NodeId) -> usize {
    with_doc(|document| match &document.nodes[source].kind {
        NodeKind::Editor(editor) => editor.focus,
        _ => panic!("node {source:?} is not an editor"),
    })
}

fn source_editor_text_node(source: NodeId, needle: &str) -> NodeId {
    with_doc(|document| {
        let mut stack = document.nodes[source].children.clone();
        while let Some(id) = stack.pop() {
            let node = document.get(id).expect("source child node");
            if let NodeKind::Text(text) = &node.kind
                && text.row.as_ref().is_some_and(|row| row.host == source)
                && text.text.contains(needle)
            {
                return id;
            }
            stack.extend(node.children.iter().copied());
        }
        panic!("source row containing {needle:?} is laid out");
    })
}

fn source_editor_point_at(source: NodeId, needle: &str, offset_in_line: usize) -> PointF {
    let node_id = source_editor_text_node(source, needle);
    with_doc(|document| {
        let node = document.get(node_id).expect("source row text");
        let NodeKind::Text(text) = &node.kind else {
            panic!("node {node_id:?} is not text");
        };
        let row = text.row.as_ref().expect("source row link");
        let display = row.to_display(offset_in_line);
        let local =
            text.layout
                .caret_rect(display, anti_webui::core::text::Affinity::Downstream, 1);
        let abs = local.translate(node.abs.x, node.abs.y);
        let row_node = node.parent.unwrap_or(node_id);
        let row = document.get(row_node).expect("source row parent");
        let rect = document.rect_to_window(row, abs);
        PointF::new(
            rect.x as f32 + 2.0,
            rect.y as f32 + rect.height as f32 * 0.5,
        )
    })
}

fn source_editor_caret_and_end_y(
    source: NodeId,
    needle: &str,
    line_start: usize,
    line_len: usize,
) -> (i32, i32) {
    let node_id = source_editor_text_node(source, needle);
    with_doc(|document| {
        let focus = match &document.nodes[source].kind {
            NodeKind::Editor(editor) => editor.focus,
            _ => panic!("node {source:?} is not an editor"),
        };
        let offset = focus
            .checked_sub(line_start)
            .expect("caret is not before the wrapped source row");
        assert!(
            offset <= line_len,
            "caret {offset} is outside the wrapped source row of {line_len} bytes"
        );
        let node = document.get(node_id).expect("source row text");
        let NodeKind::Text(text) = &node.kind else {
            panic!("node {node_id:?} is not text");
        };
        let row = text.row.as_ref().expect("source row link");
        let current = text
            .layout
            .caret_rect(
                row.to_display(offset),
                anti_webui::core::text::Affinity::Downstream,
                1,
            )
            .y;
        let end = text
            .layout
            .caret_rect(
                row.to_display(line_len),
                anti_webui::core::text::Affinity::Downstream,
                1,
            )
            .y;
        (current, end)
    })
}

fn char_offset_near(text: &str, fraction: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let target = ((chars.len() as f32 * fraction) as usize).clamp(1, chars.len());
    chars.get(target).map_or(text.len(), |(offset, _)| *offset)
}

fn logical_rect(node: NodeId) -> (f32, f32, f32, f32) {
    with_doc(|document| {
        let rect = document.window_rect(node).expect("node laid out");
        (
            document.scale.to_logical(rect.x as f32),
            document.scale.to_logical(rect.y as f32),
            document.scale.to_logical(rect.width as f32),
            document.scale.to_logical(rect.height as f32),
        )
    })
}

fn table_viewport_from(cell: NodeId) -> NodeId {
    with_doc(|document| {
        let mut id = cell;
        loop {
            let node = &document.nodes[id];
            if node.computed.overflow_x == Overflow::Scroll {
                return id;
            }
            id = node.parent.expect("table viewport is an ancestor");
        }
    })
}

#[test]
fn table_cells_wrap_allocate_column_widths_and_scroll_horizontally() {
    let body = "| 名前 | 説明 | 期日 | 担当 | 状態 | メモ |\n\
| --- | --- | --- | --- | --- | --- |\n\
| 通信費の見直し | 現在の契約と乗り換え先を並べ、違約金の有無と切り替え時期を確認する **強調** [[Alpha]] | 2027-01-15 | 佐藤 | 進行中 | 毎月見直す |\n\
| 保険の更新 | 火災保険と自動車保険の補償範囲を前年と比較する。 | 2027-02-01 | 鈴木 | 待機 | 更新月に確認 |\n";
    let source = FakeSource::new(&[("p1", "One", body), ("a", "Alpha", "alpha")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cells: Vec<NodeId> = buffer
        .cells
        .borrow()
        .iter()
        .map(|cell| cell.get().expect("cell mounted"))
        .collect();
    assert_eq!(cells.len(), 18, "3 rows x 6 columns");

    let widths: Vec<f32> = cells[..6]
        .iter()
        .map(|&cell| logical_rect(cell).2)
        .collect();
    let total: f32 = widths.iter().sum();
    assert!(total > 800.0, "wide table keeps natural widths: {widths:?}");
    assert!(
        widths[1] > widths[0] && widths[1] >= 300.0,
        "the long description column gets the widest share: {widths:?}"
    );

    // The description cell wraps onto multiple lines.
    let description = cells.get(7).copied().expect("description cell");
    let (_, _, _, height) = logical_rect(description);
    let (_, _, _, single_height) = logical_rect(cells[0]);
    assert!(
        height > single_height + 10.0,
        "wrapped cell grows: {height} vs single row {single_height}"
    );
    assert_eq!(
        logical_rect(cells[6]).3,
        height,
        "the short cell in the same row stretches to the wrapped row height"
    );

    // Inline decoration is rendered on the non-editing cell overlay.
    let rich = with_doc(|document| {
        let mut stack = vec![document.root.expect("root")];
        let mut found = false;
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("強調")
                && let Some(rich) = &text.rich
            {
                found = rich
                    .spans
                    .iter()
                    .any(|span| span.style.font_weight.is_some());
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        found
    });
    assert!(rich, "bold inline decoration is painted in the cell");

    // The viewport clips at the 800px column and shows its visual 4px bar.
    let viewport = table_viewport_from(cells[0]);
    let (vx, _, vw, _) = logical_rect(viewport);
    assert!((vw - 800.0).abs() < 1.5, "viewport width {vw}");
    assert!(vx > 0.0);
    assert!(
        visible_table_scrollbars() > 0,
        "horizontal scrollbar track and thumb are drawn under the table"
    );

    // Focusing the rightmost cell scrolls it into view.
    buffer.cells.borrow()[5].focus();
    ui.update();
    ui.update();
    let scrolled = with_doc(|document| document.nodes[viewport].scroll.x);
    assert!(scrolled > 0, "focusing the right cell scrolls horizontally");
    let (cx, _, cw, _) = logical_rect(cells[5]);
    let vp_scroll = with_doc(|document| {
        document
            .scale
            .to_logical(document.nodes[viewport].scroll.x as f32)
    });
    assert!(
        cx - vp_scroll + cw <= vx + vw + 2.0,
        "the focused cell is visible after scrolling"
    );
}

#[test]
fn hidden_wide_tables_measure_scrollbars_when_activated_at_scale_one() {
    let table = wide_table(1);
    let body = format!("intro\n\n{table}\n\nbetween\n\n{table}");
    let source = FakeSource::new(&[("p2", "Two", "two body"), ("p1", "One", body.as_str())]);
    let state = FolioState::new(source, false);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    state.open("p1", "One", "page", true);
    ui.update();
    for _ in 0..3 {
        ui.update();
    }
    assert_eq!(
        visible_table_scrollbars(),
        0,
        "the hidden tab does not lay out or show the table bars"
    );

    state.switch_tab(1);
    ui.update();

    assert_eq!(
        visible_table_scrollbars(),
        2,
        "both tables measure their overflow as soon as the tab is visible"
    );
}

#[test]
fn background_long_page_shows_both_table_scrollbars_after_activation_and_scroll() {
    let table = wide_table(1);
    let filler = (0..80)
        .map(|i| format!("段落{i}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let body = format!("intro\n\n{table}\n\nbetween\n\n{table}\n\n{filler}");
    let source = FakeSource::new(&[("p2", "Two", "two body"), ("p1", "One", body.as_str())]);
    let state = FolioState::new(source, false);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    state.open("p1", "One", "page", true);
    ui.update();
    for _ in 0..3 {
        ui.update();
    }

    state.switch_tab(1);
    ui.update();
    assert_eq!(
        visible_table_scrollbars(),
        2,
        "both tables built in the background receive bars after activation"
    );

    let buffer = buffer_of(&state, "p1");
    let first_cell = buffer.cells.borrow()[0].get().expect("first table cell");
    let table_view = table_viewport_from(first_cell);
    let page_scroll = with_doc(|document| {
        let mut current = document.nodes[table_view].parent;
        while let Some(id) = current {
            if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                return Some(id);
            }
            current = document.nodes[id].parent;
        }
        None
    })
    .expect("page body vertical scroll");
    ui.handle_event(WindowEvent::Scroll {
        position: PointF::new(350.0, 500.0),
        delta_x: 0.0,
        delta_y: 120.0,
        modifiers: Modifiers::default(),
        source: ScrollSource::Touchpad,
        phase: ScrollPhase::Single,
        time: 0,
    });
    ui.update();
    assert!(
        with_doc(|document| document.nodes[page_scroll].scroll.y) > 0,
        "the long page scrolls down"
    );
    assert_eq!(
        visible_table_scrollbars(),
        2,
        "both tables keep their bars after scrolling down the long page"
    );
}

#[test]
fn ctrl_k_switching_to_a_background_page_measures_its_table_scrollbars() {
    let table = wide_table(1);
    let body = format!("intro\n\n{table}\n\nbetween\n\n{table}");
    let source = FakeSource::new(&[("p2", "Two", "two body"), ("p1", "One", body.as_str())]);
    let state = FolioState::new(source, false);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    state.open("p1", "One", "page", true);
    ui.update();
    for _ in 0..3 {
        ui.update();
    }
    assert_eq!(visible_table_scrollbars(), 0);

    shortcut(&mut ui, "k");
    click_text_action(&mut ui, "One");
    ui.update();
    ui.update();

    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    assert_eq!(
        visible_table_scrollbars(),
        2,
        "switching to the existing background tab measures both table bars"
    );
}

#[test]
fn table_toolbar_tooltips_disable_and_row_column_edits_undo() {
    let body = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[2].get().expect("row 1 col 0");
    click_node(&mut ui, cell);
    assert!(with_doc(|document| document.nodes[cell]
        .computed
        .outline_width
        > 0.0));

    // Every icon button has a single-line tooltip on hover.
    for (glyph, label) in [
        (TABLE_ROW_ADD, "行を追加"),
        (TABLE_ROW_DELETE, "行を削除"),
        (TABLE_COLUMN_ADD, "列を追加"),
        (TABLE_COLUMN_DELETE, "列を削除"),
        (icons::SOURCE.ch, "Markdown ソース"),
    ] {
        let button = table_button(glyph);
        hover_node(&mut ui, button);
        let tip = find_text_node(label).unwrap_or_else(|| panic!("tooltip {label}"));
        with_doc(|document| {
            assert_eq!(
                document.nodes[tip].computed.white_space,
                WhiteSpace::Pre,
                "{label} tooltip stays on one line"
            );
        });
    }

    // Add a row below the active data row and focus the new cell.
    click_table_control(&mut ui, TABLE_ROW_ADD);
    assert_eq!(
        buffer.text.get_untracked(),
        "| A | B |\n| --- | --- |\n| 1 | 2 |\n|  |  |\n| 3 | 4 |\n"
    );
    assert_eq!(
        focused_node(),
        buffer.cells.borrow()[4].get(),
        "focus moves to the inserted row's same column"
    );

    // Undo via the focused cell delegates to the body editor history.
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), body);

    // Add then delete a column.
    let cell = buffer.cells.borrow()[2].get().expect("row 1 col 0");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, TABLE_COLUMN_ADD);
    let after_add = buffer.text.get_untracked();
    assert!(after_add.contains("| A |  | B |"), "{after_add}");
    click_table_control(&mut ui, TABLE_COLUMN_DELETE);
    // The inserted column keeps focus, so deleting removes that column again.
    assert_eq!(buffer.text.get_untracked(), body);
    shortcut(&mut ui, "z");
    assert_eq!(
        buffer.text.get_untracked(),
        "| A |  | B |\n| --- | --- | --- |\n| 1 |  | 2 |\n| 3 |  | 4 |\n"
    );
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), body);

    // Delete a data row; deleting the last data row leaves header only.
    let cell = buffer.cells.borrow()[2].get().expect("row 1 col 0");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, TABLE_ROW_DELETE);
    assert_eq!(
        buffer.text.get_untracked(),
        "| A | B |\n| --- | --- |\n| 3 | 4 |\n"
    );
    let remaining = buffer.cells.borrow()[2].get().expect("last data row");
    click_node(&mut ui, remaining);
    let delete_button = table_button(TABLE_ROW_DELETE);
    assert!(
        with_doc(|document| document.nodes[delete_button].computed.opacity) > 0.9,
        "a data row delete stays enabled even when it is the last data row"
    );
    click_table_control(&mut ui, TABLE_ROW_DELETE);
    assert_eq!(buffer.text.get_untracked(), "| A | B |\n| --- | --- |\n");
    assert_eq!(
        focused_node(),
        buffer.cells.borrow()[0].get(),
        "header-only table focuses the previous row (the header)"
    );

    // Header row delete is disabled.
    let header = buffer.cells.borrow()[0].get().expect("header");
    click_node(&mut ui, header);
    let delete_button = table_button(TABLE_ROW_DELETE);
    let opacity = with_doc(|document| document.nodes[delete_button].computed.opacity);
    assert!(opacity <= 0.46, "header row delete is disabled: {opacity}");
    click_table_control(&mut ui, TABLE_ROW_DELETE);
    assert_eq!(buffer.text.get_untracked(), "| A | B |\n| --- | --- |\n");
}

#[test]
fn table_single_column_delete_is_disabled_and_tab_at_last_cell_adds_row() {
    let body = "| A | B |\n| --- | --- |\n| 1 | 2 |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let last = buffer.cells.borrow()[3].get().expect("last cell");
    click_node(&mut ui, last);
    type_text(&mut ui, "注");
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert!(
        buffer.text.get_untracked().contains("| 1 | 2注 |"),
        "{}",
        buffer.text.get_untracked()
    );
    assert_eq!(buffer.text.get_untracked().lines().count(), 4);
    assert_eq!(
        focused_node(),
        buffer.cells.borrow()[4].get(),
        "the new row's first cell takes focus"
    );
    // One undo reverts both the cell edit and the appended row.
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), body);

    // Shift+Tab moves back from a cell; the sole column cannot be deleted.
    buffer.text.set("| A |\n| --- |\n| 1 |\n| 2 |\n".to_owned());
    state.on_buffer_change("p1", &buffer.text.get_untracked());
    ui.update();
    let single = buffer.cells.borrow()[1].get().expect("single column cell");
    click_node(&mut ui, single);
    let delete_column = table_button(TABLE_COLUMN_DELETE);
    let opacity = with_doc(|document| document.nodes[delete_column].computed.opacity);
    assert!(opacity <= 0.46, "single column delete disabled: {opacity}");
    click_table_control(&mut ui, TABLE_COLUMN_DELETE);
    assert_eq!(
        buffer.text.get_untracked(),
        "| A |\n| --- |\n| 1 |\n| 2 |\n"
    );
    let last = buffer.cells.borrow()[2].get().expect("last row");
    click_node(&mut ui, last);
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    let after_tab = buffer.text.get_untracked();
    assert_eq!(after_tab.lines().count(), 5, "{after_tab}");
    assert_eq!(
        focused_node(),
        buffer.cells.borrow()[3].get(),
        "new row first cell after Tab from last cell"
    );
}

#[test]
fn table_source_toggle_shows_monospace_source_disables_controls_and_applies_edits() {
    let body = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[2].get().expect("data cell");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, icons::SOURCE.ch);
    ui.update();

    // Source editor is a monospace editor on the code background.
    let (_, mono_family) = crate::fonts();
    let (source_editor, panel_bg, font) = with_doc(|document| {
        let mut stack = vec![document.root.expect("root")];
        let mut editor = None;
        let mut bg = None;
        let mut font = None;
        while let Some(id) = stack.pop() {
            if let NodeKind::Editor(editor_data) = &document.nodes[id].kind
                && editor_data.text.contains("| A | B |")
                && document.nodes[id].computed.font_family.0.to_string() == mono_family.as_str()
            {
                editor = Some(id);
                let mut ancestor = document.nodes[id].parent;
                while let Some(a) = ancestor {
                    if document.nodes[a].computed.background == CODE_BG {
                        bg = Some(document.nodes[a].computed.background);
                        break;
                    }
                    ancestor = document.nodes[a].parent;
                }
                font = Some(document.nodes[id].computed.font_family.0.to_string());
                break;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        (editor, bg, font)
    });
    assert!(source_editor.is_some(), "markdown source editor is mounted");
    assert_eq!(panel_bg, Some(CODE_BG));
    let (_, mono) = crate::fonts();
    assert_eq!(font.as_deref(), Some(mono.as_str()));

    // Source button is active; row/column buttons are disabled.
    let source_button = table_button(icons::SOURCE.ch);
    with_doc(|document| {
        assert_eq!(
            document.nodes[source_button].computed.background,
            ACCENT_QUIET
        );
        assert_eq!(document.nodes[source_button].computed.border_color, ACCENT);
    });
    for glyph in [
        TABLE_ROW_ADD,
        TABLE_ROW_DELETE,
        TABLE_COLUMN_ADD,
        TABLE_COLUMN_DELETE,
    ] {
        let button = table_button(glyph);
        let opacity = with_doc(|document| document.nodes[button].computed.opacity);
        assert!(opacity <= 0.46, "source mode disables {glyph}: {opacity}");
    }
    // Pressing a disabled control neither edits the source nor keeps focus
    // away from the source editor.
    click_table_control(&mut ui, TABLE_ROW_ADD);
    assert_eq!(focused_node(), source_editor);
    assert!(buffer.text.get_untracked().contains("| 3 | 4 |"));

    // Edit the markdown source directly, then toggle off to re-render.
    shortcut(&mut ui, "a");
    type_text(&mut ui, "| A | B |");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "| --- | --- |");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "| X | Y |");
    click_table_control(&mut ui, icons::SOURCE.ch);
    ui.update();
    let after = buffer.text.get_untracked();
    assert!(after.contains("| X | Y |"), "{after}");
    assert!(!after.contains("| 3 | 4 |"), "{after}");
    assert!(
        buffer.cells.borrow().len() >= 4,
        "table cells are rendered again after source mode"
    );
    // Focus leaves the table with source OFF, so the toolbar hides until a
    // cell is focused again; then the source toggle is inactive.
    assert!(find_text_node(&icons::SOURCE.ch.to_string()).is_none());
    let cell = buffer.cells.borrow()[0].get().expect("table cell");
    click_node(&mut ui, cell);
    let source_button_inactive = table_button(icons::SOURCE.ch);
    with_doc(|document| {
        assert_eq!(
            document.nodes[source_button_inactive].computed.background,
            Color::TRANSPARENT
        );
    });
}

#[test]
fn body_arrows_do_not_enter_a_table_in_source_mode() {
    let body = "before\n| A | B |\n| --- | --- |\n| 1 | 2 |\nafter\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[0].get().expect("table cell");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, icons::SOURCE.ch);
    ui.update();
    assert!(
        buffer
            .cells
            .borrow()
            .iter()
            .all(|reference| reference.get().is_none()),
        "source mode replaces the table cells"
    );

    let after = buffer
        .text
        .get_untracked()
        .find("after")
        .expect("line below");
    buffer.host.focus();
    buffer.editor.select(after, after);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    ui.update();
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "Up from below a source-mode table stays in the body"
    );

    let before_end = "before".len();
    buffer.host.focus();
    buffer.editor.select(before_end, before_end);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    ui.update();
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "Down from above a source-mode table stays in the body"
    );

    buffer.host.focus();
    buffer.editor.select(after, after);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "Left at the line after a source-mode table stays in the body"
    );
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some((after - 1, after - 1)),
        "Left keeps the normal body caret motion across the newline"
    );

    buffer.host.focus();
    buffer.editor.select(before_end, before_end);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "Right at the line before a source-mode table stays in the body"
    );
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some((before_end + 1, before_end + 1)),
        "Right keeps the normal body caret motion across the newline"
    );
    assert_eq!(buffer.text.get_untracked(), body);
}

#[test]
fn folio_table_entry_requests_redraw_and_enters_through_the_event_loop() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let source = format!("before\n{table}after\n");
    let before_end = "before".len();
    let after_start = "before\n".len() + table.len();
    let cases = [
        (
            "down",
            before_end,
            NamedKey::ArrowDown,
            0usize,
            (0usize, 0usize),
        ),
        ("up", after_start, NamedKey::ArrowUp, 2, (0, 0)),
        ("left", after_start, NamedKey::ArrowLeft, 3, (1, 1)),
        ("right", before_end, NamedKey::ArrowRight, 0, (0, 0)),
    ];
    for (label, offset, key, expected_cell, expected_caret) in cases {
        let source_object = FakeSource::new(&[("p1", "One", source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        buffer.editor.select(offset, offset);
        settle_redraw_frames(&mut ui);
        assert!(
            !ui.needs_redraw(),
            "{label}: setup is settled before the key press"
        );
        let requested = press_named_through_redraw_loop(&mut ui, key, Modifiers::default());
        assert!(
            requested,
            "{label}: the key press requests a frame without mouse movement"
        );
        assert_eq!(
            focused_buffer_cell(&buffer),
            Some(expected_cell),
            "{label}: the cell takes focus in that frame"
        );
        settle_redraw_frames(&mut ui);
        assert!(
            !ui.needs_redraw(),
            "{label}: consuming the pending focus settles without another redraw"
        );
        let cell = buffer.cells.borrow()[expected_cell]
            .get()
            .expect("focused cell node");
        with_doc(|document| match &document.nodes[cell].kind {
            NodeKind::Edit(edit) => assert_eq!(
                (edit.anchor, edit.focus),
                expected_caret,
                "{label}: caret lands at the entered edge"
            ),
            _ => panic!("{label}: cell is an edit"),
        });
        assert_eq!(buffer.text.get_untracked(), source);
    }
}

#[test]
fn folio_up_from_below_a_tall_offscreen_table_reveals_its_last_row() {
    let tall = format!(
        "| A | B |\n| --- | --- |\n{}",
        (0..30)
            .map(|i| format!("| row{i} | value{i} |"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    );
    let filler = (0..80)
        .map(|i| format!("段落{i}の本文"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let below = format!("{tall}次の行\n\n{filler}");
    let source_object = FakeSource::new(&[("p1", "One", below.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = below.find("次の行").expect("line below the table");
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    let page_scroll = with_doc(|document| {
        let host = buffer.host.get().expect("host");
        let mut current = document.nodes[host].parent;
        while let Some(id) = current {
            if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                return Some(id);
            }
            current = document.nodes[id].parent;
        }
        None
    })
    .expect("page scroll");
    let cells = buffer.cells.borrow().clone();
    let header = cells[0].get().expect("header cell");
    let last_row_first = cells[cells.len() - 2].get().expect("last row cell");
    let (header_content_y, last_row_content_y) = with_doc(|document| {
        let scroll = document.nodes[page_scroll].scroll.y as i64;
        (
            document.window_rect(header).expect("header laid out").y as i64 + scroll,
            document
                .window_rect(last_row_first)
                .expect("last row laid out")
                .y as i64
                + scroll,
        )
    });
    assert!(
        last_row_content_y > header_content_y,
        "the tall table laid out its final row below its header"
    );

    // Move the page far below the table so its row nodes are unbuilt.
    with_doc(|document| {
        let node = &document.nodes[page_scroll];
        let max = node.content_size.height - node.padding_abs().height;
        document.nodes[page_scroll].scroll.y = max;
    });
    ui.update();
    ui.update();
    assert!(
        buffer.cells.borrow().iter().all(|reference| {
            reference
                .get()
                .is_none_or(|id| with_doc(|document| document.get(id).is_none()))
        }),
        "the off-screen table is unbuilt before the move"
    );
    let before_scroll = with_doc(|document| document.nodes[page_scroll].scroll.y);

    ui.handle_event(WindowEvent::Key(KeyEvent {
        key: Key::Named(NamedKey::ArrowUp),
        text: None,
        modifiers: Modifiers::default(),
        pressed: true,
        repeat: false,
    }));
    let requested = ui.needs_redraw();
    let revealed_scroll = with_doc(|document| document.nodes[page_scroll].scroll.y);
    assert!(requested, "entering the off-screen table requests a frame");
    assert!(
        revealed_scroll < before_scroll,
        "the page scrolls back to the off-screen table: before={before_scroll}, revealed={revealed_scroll}"
    );
    assert!(
        revealed_scroll as i64 > header_content_y,
        "the reveal targets the entered last row, not the table header: revealed={revealed_scroll}, header={header_content_y}, last_row={last_row_content_y}"
    );
    settle_redraw_frames(&mut ui);
    let focused = focused_node().expect("entered cell");
    let text = with_doc(|document| match &document.nodes[focused].kind {
        NodeKind::Edit(edit) => edit.text.clone(),
        _ => panic!("the focused node is a table cell edit"),
    });
    assert_eq!(text, "row29", "up enters the tall table's last row");
}

#[test]
fn folio_body_horizontal_arrows_enter_adjacent_tables_and_scroll() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let table2 = "| C | D |\n| --- | --- |\n| c | d |\n";
    let focused_edit = || {
        focused_node().and_then(|id| {
            with_doc(|document| match &document.nodes[id].kind {
                NodeKind::Edit(edit) => Some((edit.text.clone(), edit.anchor, edit.focus)),
                _ => None,
            })
        })
    };

    let above = format!("{table}after\n");
    let source = FakeSource::new(&[("p1", "One", above.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(table.len(), table.len());
    ui.update();
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_edit(),
        Some(("b".to_owned(), 1, 1)),
        "Left at the start of the line after a table enters its last cell at the end"
    );
    assert_eq!(buffer.text.get_untracked(), above);
    assert!(
        !buffer.dirty.get(),
        "moving into a cell does not dirty the buffer"
    );
    assert!(
        !buffer.editor.undo(),
        "moving into a cell adds no undo step"
    );

    let below = format!("before\n{table}");
    let source = FakeSource::new(&[("p1", "One", below.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select("before".len(), "before".len());
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_edit(),
        Some(("A".to_owned(), 0, 0)),
        "Right at the end of the line before a table enters its header cell at the start"
    );
    assert_eq!(buffer.text.get_untracked(), below);
    assert!(!buffer.dirty.get());
    assert!(!buffer.editor.undo());

    let between = format!("{table}あいだ\n{table2}");
    let source = FakeSource::new(&[("p1", "One", between.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let line = between.find("あいだ").expect("line between two tables");
    buffer.host.focus();
    buffer.editor.select(line, line);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_edit(),
        Some(("b".to_owned(), 1, 1)),
        "Left enters the table above across the shared body line"
    );
    buffer.host.focus();
    let line_end = line + "あいだ".len();
    buffer.editor.select(line_end, line_end);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_edit(),
        Some(("C".to_owned(), 0, 0)),
        "Right enters the next table across the shared body line"
    );
    assert_eq!(buffer.text.get_untracked(), between);

    let folded_above = format!("- 親\n  - 子1\n  - 子2\n{table}");
    let source = FakeSource::new(&[("p1", "One", folded_above.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let folded = state.tabs.get_untracked()[0].folded;
    folded.set(vec![0]);
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = "- 親".len();
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_edit(),
        Some(("A".to_owned(), 0, 0)),
        "Right across a folded list's hidden children enters the table below"
    );
    assert_eq!(buffer.text.get_untracked(), folded_above);

    let wide = wide_table(3);
    let source = format!("{wide}次の行\n");
    let source = FakeSource::new(&[("p1", "One", source.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(wide.len(), wide.len());
    ui.update();
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    ui.update();
    ui.update();
    let focused = focused_node().expect("last cell focused");
    let last_cell = buffer
        .cells
        .borrow()
        .last()
        .and_then(|reference| reference.get());
    assert_eq!(
        Some(focused),
        last_cell,
        "Left enters the last row's final column even when the table is wide"
    );
    let (text, anchor, caret) = focused_edit().expect("focused cell edit");
    assert!(text.starts_with("長い列のテキスト"));
    assert_eq!((anchor, caret), (text.len(), text.len()));
    let viewport = table_viewport_from(focused);
    let (vx, _, vw, _) = logical_rect(viewport);
    let (cx, _, cw, _) = logical_rect(focused);
    let scroll = with_doc(|document| {
        document
            .scale
            .to_logical(document.nodes[viewport].scroll.x as f32)
    });
    assert!(
        scroll > 0.0,
        "the wide table scrolls right to reveal the last cell"
    );
    assert!(
        cx >= vx - 2.0 && cx + cw <= vx + vw + 2.0,
        "the last cell is visible inside the table viewport: scroll={scroll}, cell={cx}..{}, viewport={vx}..{}",
        cx + cw,
        vx + vw
    );

    let wide = wide_table(1);
    let source = format!("前の行\n{wide}");
    let source = FakeSource::new(&[("p1", "One", source.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    let last = buffer.cells.borrow().last().copied().expect("last cell");
    last.focus();
    ui.update();
    ui.update();
    let first = buffer.cells.borrow()[0].get().expect("header cell");
    let viewport = table_viewport_from(first);
    assert!(
        with_doc(|document| document.nodes[viewport].scroll.x) > 0,
        "the wide table was scrolled to the right before the body move"
    );
    buffer.host.focus();
    let before = "前の行".len();
    buffer.editor.select(before, before);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    ui.update();
    ui.update();
    assert_eq!(
        focused_node(),
        Some(first),
        "Right enters the first header cell and scrolls back to it"
    );
    assert_eq!(focused_edit(), Some(("A".to_owned(), 0, 0)));
    let (vx, _, _, _) = logical_rect(viewport);
    let (cx, _, _, _) = logical_rect(first);
    let scroll = with_doc(|document| {
        document
            .scale
            .to_logical(document.nodes[viewport].scroll.x as f32)
    });
    assert_eq!(
        scroll, 0.0,
        "the first header cell scrolls the table back left"
    );
    assert!(
        (cx - vx).abs() <= 2.0,
        "the first header cell sits at the viewport's left edge: cell={cx}, viewport={vx}"
    );
}

#[test]
fn folio_body_horizontal_arrows_respect_selection_modifiers_and_preedit() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let after_table = format!("{table}after\n");
    let source = FakeSource::new(&[("p1", "One", after_table.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let line = table.len();

    buffer.host.focus();
    buffer.editor.select(line, line + 2);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "a selection at the line start keeps ArrowLeft in the body"
    );
    assert_eq!(focused_buffer_cell(&buffer), None);

    for modifiers in [
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    ] {
        buffer.host.focus();
        buffer.editor.select(line, line);
        ui.update();
        press_named(&mut ui, NamedKey::ArrowLeft, modifiers);
        assert_eq!(
            focused_node(),
            buffer.host.get(),
            "a modified ArrowLeft does not enter the table: {modifiers:?}"
        );
        assert_eq!(focused_buffer_cell(&buffer), None);
    }

    buffer.host.focus();
    buffer.editor.select(line, line);
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::ArrowLeft, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "ArrowLeft during IME preedit stays in the body"
    );
    assert_eq!(focused_buffer_cell(&buffer), None);
    ime_preedit(&mut ui, None);

    let before_table = format!("before\n{table}");
    let source = FakeSource::new(&[("p1", "One", before_table.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let end = "before".len();

    buffer.host.focus();
    buffer.editor.select(end - 1, end);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "a selection at the line end keeps ArrowRight in the body"
    );
    assert_eq!(focused_buffer_cell(&buffer), None);

    for modifiers in [
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    ] {
        buffer.host.focus();
        buffer.editor.select(end, end);
        ui.update();
        press_named(&mut ui, NamedKey::ArrowRight, modifiers);
        assert_eq!(
            focused_node(),
            buffer.host.get(),
            "a modified ArrowRight does not enter the table: {modifiers:?}"
        );
        assert_eq!(focused_buffer_cell(&buffer), None);
    }

    buffer.host.focus();
    buffer.editor.select(end, end);
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::ArrowRight, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "ArrowRight during IME preedit stays in the body"
    );
    assert_eq!(focused_buffer_cell(&buffer), None);
    ime_preedit(&mut ui, None);
    assert_eq!(buffer.text.get_untracked(), before_table);
    assert!(!buffer.dirty.get());
    assert!(!buffer.editor.undo());
}

#[test]
fn folio_new_table_stays_in_auto_source_mode_and_releases_on_focus_exit() {
    let body = "前\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("editor host");
    let source_editor = |fragment: &str| {
        with_doc(|document| {
            let mut stack: Vec<NodeId> = document.root.into_iter().collect();
            while let Some(id) = stack.pop() {
                if id != host
                    && let NodeKind::Editor(editor) = &document.nodes[id].kind
                    && editor.text.contains(fragment)
                {
                    return Some(id);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        })
    };
    let editor_count = || {
        with_doc(|document| {
            document
                .nodes
                .values()
                .filter(|node| matches!(node.kind, NodeKind::Editor(_)))
                .count()
        })
    };

    buffer.host.focus();
    buffer.editor.select(body.len(), body.len());
    ui.update();
    type_text(&mut ui, "| a | b |");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "| - | - |");

    let source_id = source_editor("| a | b |\n| - | - |")
        .expect("the newly established table opened its Markdown source");
    assert_eq!(
        focused_node(),
        Some(source_id),
        "the automatic source view owns keyboard focus"
    );
    assert!(
        buffer
            .text
            .get_untracked()
            .starts_with("前\n| a | b |\n| -")
            && !buffer.text.get_untracked().contains("| 1 | 2 |"),
        "the body keeps the established table while the source draft is edited"
    );
    let button = table_button(icons::SOURCE.ch);
    with_doc(|document| {
        assert_eq!(
            document.nodes[button].computed.background, ACCENT_QUIET,
            "the Markdown source button is ON"
        );
        assert_eq!(
            document.nodes[button].computed.border_color, ACCENT,
            "the automatic source mode uses the active toggle styling"
        );
    });
    with_doc(|document| {
        let NodeKind::Editor(editor) = &document.nodes[source_id].kind else {
            panic!("source editor");
        };
        assert_eq!(
            editor.text.as_str(),
            "| a | b |\n| - | - |",
            "the draft starts with the established table"
        );
        assert_eq!(
            (editor.anchor, editor.focus),
            (editor.text.len(), editor.text.len()),
            "the caret keeps its place at the end of the table"
        );
    });

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "| 1 | 2 |");
    assert_eq!(
        focused_node(),
        Some(source_id),
        "typing Markdown rows stays in the source editor"
    );
    with_doc(|document| {
        let NodeKind::Editor(editor) = &document.nodes[source_id].kind else {
            panic!("source editor");
        };
        assert_eq!(editor.text.as_str(), "| a | b |\n| - | - |\n| 1 | 2 |");
    });
    assert!(
        !buffer.text.get_untracked().contains("| 1 | 2 |"),
        "the body is only replaced when the source view closes"
    );

    shortcut(&mut ui, "z");
    assert_eq!(
        focused_node(),
        Some(source_id),
        "Ctrl+Z during automatic source editing keeps the source editor focused"
    );
    assert_eq!(
        editor_count(),
        2,
        "the source view stays mounted across undo"
    );
    type_text(&mut ui, "|");

    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "壊れ");
    assert_eq!(
        focused_node(),
        Some(source_id),
        "temporarily broken table syntax does not close the source view"
    );
    for _ in 0..2 {
        press_named(&mut ui, NamedKey::Backspace, Modifiers::default());
    }
    press_named(&mut ui, NamedKey::Backspace, Modifiers::default());
    assert_eq!(
        focused_node(),
        Some(source_id),
        "restoring the table syntax keeps editing in place"
    );

    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    assert_eq!(
        focused_node(),
        Some(host),
        "moving out leaves focus on the body line that was chosen"
    );
    assert_eq!(
        buffer.text.get_untracked(),
        "前\n| a | b |\n| - | - |\n| 1 | 2 |",
        "leaving the table commits the source draft"
    );
    assert!(
        buffer
            .cells
            .borrow()
            .iter()
            .all(|cell| cell.get().is_some()),
        "the committed table renders its regular cell UI"
    );
    assert_eq!(buffer.cells.borrow().len(), 4, "two columns and two rows");
    assert_eq!(editor_count(), 1, "the source editor is removed");
    assert!(
        find_text_node(&icons::SOURCE.ch.to_string()).is_none(),
        "the table toolbar hides when focus leaves the table"
    );
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some((0, 0))
    );
}

#[test]
fn folio_existing_and_other_tables_keep_their_table_ui() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let source = FakeSource::new(&[("p1", "One", table)]);
    let state = FolioState::new(source, true);
    let _ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    assert_eq!(
        buffer.cells.borrow().len(),
        4,
        "a table from an opened page renders as the regular table UI"
    );
    assert!(
        buffer
            .cells
            .borrow()
            .iter()
            .all(|cell| cell.get().is_some()),
        "all existing table cells are live"
    );
    assert!(
        with_doc(|document| {
            document.nodes.iter().all(|(id, node)| {
                !matches!(node.kind, NodeKind::Editor(_)) || Some(id) == buffer.host.get()
            })
        }),
        "opening an existing table mounts no source editor"
    );

    let body = format!("{table}\n作成\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("editor host");
    let source_editors = || {
        with_doc(|document| {
            document
                .nodes
                .iter()
                .filter_map(|(id, node)| match &node.kind {
                    NodeKind::Editor(editor) if id != host => Some(editor.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    buffer.host.focus();
    buffer.editor.select(body.len(), body.len());
    ui.update();
    type_text(&mut ui, "| c | d |");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "| - | - |");
    let sources = source_editors();
    assert_eq!(
        sources.len(),
        1,
        "only the newly established table enters source mode"
    );
    assert_eq!(sources[0].as_str(), "| c | d |\n| - | - |");
    assert!(
        find_edit_node("a").is_some() && find_edit_node("b").is_some(),
        "the other table keeps its editable cell UI"
    );
    assert!(
        buffer
            .text
            .get_untracked()
            .starts_with(&format!("{body}| c | d |"))
    );
}

#[test]
fn folio_manual_source_mode_stays_open_when_focus_leaves() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let body = format!("before\n{table}after\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[0].get().expect("header cell");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, icons::SOURCE.ch);
    ui.update();
    assert!(
        buffer
            .cells
            .borrow()
            .iter()
            .all(|reference| reference.get().is_none()),
        "manual source mode replaces the table cells"
    );

    buffer.host.focus();
    buffer.editor.select(0, 0);
    ui.update();
    assert_eq!(focused_node(), buffer.host.get());
    assert!(
        buffer
            .cells
            .borrow()
            .iter()
            .all(|reference| reference.get().is_none()),
        "leaving focus does not close a manually opened source view"
    );
    let button = table_button(icons::SOURCE.ch);
    with_doc(|document| {
        assert_eq!(
            document.nodes[button].computed.background, ACCENT_QUIET,
            "the manual source toggle stays ON without table focus"
        );
    });
    assert_eq!(buffer.text.get_untracked(), body);
}

#[test]
fn folio_source_arrows_leave_to_body_and_restore_table_ui_in_both_modes() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        for (label, key, before) in [
            ("up", NamedKey::ArrowUp, true),
            ("down", NamedKey::ArrowDown, false),
            ("left", NamedKey::ArrowLeft, true),
            ("right", NamedKey::ArrowRight, false),
        ] {
            let body = if auto {
                "before\n\nafter\n".to_owned()
            } else {
                format!("before\n{table}after\n")
            };
            let source = FakeSource::new(&[("p1", "One", body.as_str())]);
            let state = FolioState::new(source, true);
            let mut ui = mount(state.clone());
            let buffer = buffer_of(&state, "p1");
            let host = buffer.host.get().expect("editor host");
            let source_id = if auto {
                let offset = body.find("\n\n").expect("blank line") + 1;
                establish_auto_source_table(&mut ui, &buffer, offset)
            } else {
                open_manual_source_table(&mut ui, &buffer)
            };
            append_source_row(&mut ui, source_id, "| c | d |");
            let text = source_editor_text(source_id);
            assert!(
                text.contains("| c | d |"),
                "{mode} {label}: row appended to the source draft"
            );
            let caret = match key {
                NamedKey::ArrowUp => 2,
                NamedKey::ArrowDown | NamedKey::ArrowRight => text.len(),
                NamedKey::ArrowLeft => 0,
                _ => unreachable!(),
            };
            place_source_editor_caret(&mut ui, source_id, caret);
            press_named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_node(),
                Some(host),
                "{mode} {label}: the body owns focus"
            );
            assert!(
                table_source_editor_node(&buffer).is_none(),
                "{mode} {label}: the source view closes"
            );
            assert!(
                table_cells_live(&buffer),
                "{mode} {label}: the table UI returns"
            );
            let committed = buffer.text.get_untracked();
            assert!(
                committed.contains("| c | d |"),
                "{mode} {label}: the draft is committed: {committed}"
            );
            let expected = if before {
                committed.find("before").expect("before line") + "before".len()
            } else {
                committed.find("after").expect("after line")
            };
            assert_eq!(
                buffer.editor.with(|edit| (edit.anchor, edit.focus)),
                Some((expected, expected)),
                "{mode} {label}: the caret lands on the adjacent body line"
            );
        }
    }
}

#[test]
fn folio_source_edges_insert_an_empty_body_line_in_both_modes() {
    let table = "| A | B |\n| --- | --- |\n| a | b |";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        for (label, key) in [("up", NamedKey::ArrowUp), ("left", NamedKey::ArrowLeft)] {
            let body = if auto { "" } else { table };
            let source = FakeSource::new(&[("p1", "One", body)]);
            let state = FolioState::new(source, true);
            let mut ui = mount(state.clone());
            let buffer = buffer_of(&state, "p1");
            let host = buffer.host.get().expect("editor host");
            let source_id = if auto {
                establish_auto_source_table(&mut ui, &buffer, 0)
            } else {
                open_manual_source_table(&mut ui, &buffer)
            };
            append_source_row(&mut ui, source_id, "| c | d |");
            let text = source_editor_text(source_id);
            place_source_editor_caret(&mut ui, source_id, 0);
            press_named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_node(),
                Some(host),
                "{mode} {label}: the body owns focus"
            );
            assert!(
                table_source_editor_node(&buffer).is_none(),
                "{mode} {label}: the source view closes"
            );
            assert!(
                table_cells_live(&buffer),
                "{mode} {label}: the table UI returns"
            );
            let expected = format!("\n{text}");
            assert_eq!(
                buffer.text.get_untracked(),
                expected,
                "{mode} {label}: one empty line is inserted before a document-start table"
            );
            assert_eq!(
                buffer.editor.with(|edit| (edit.anchor, edit.focus)),
                Some((0, 0)),
                "{mode} {label}: the caret is on the new leading line"
            );
        }
        for (label, key) in [
            ("down", NamedKey::ArrowDown),
            ("right", NamedKey::ArrowRight),
        ] {
            let body = if auto {
                "before\n".to_owned()
            } else {
                format!("before\n{table}")
            };
            let source = FakeSource::new(&[("p1", "One", body.as_str())]);
            let state = FolioState::new(source, true);
            let mut ui = mount(state.clone());
            let buffer = buffer_of(&state, "p1");
            let host = buffer.host.get().expect("editor host");
            let source_id = if auto {
                let offset = body.len();
                establish_auto_source_table(&mut ui, &buffer, offset)
            } else {
                open_manual_source_table(&mut ui, &buffer)
            };
            append_source_row(&mut ui, source_id, "| c | d |");
            let text = source_editor_text(source_id);
            place_source_editor_caret(&mut ui, source_id, text.len());
            press_named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_node(),
                Some(host),
                "{mode} {label}: the body owns focus"
            );
            assert!(
                table_source_editor_node(&buffer).is_none(),
                "{mode} {label}: the source view closes"
            );
            assert!(
                table_cells_live(&buffer),
                "{mode} {label}: the table UI returns"
            );
            let expected = format!("before\n{text}\n");
            assert_eq!(
                buffer.text.get_untracked(),
                expected,
                "{mode} {label}: one empty line is inserted after a document-end table"
            );
            let end = expected.len();
            assert_eq!(
                buffer.editor.with(|edit| (edit.anchor, edit.focus)),
                Some((end, end)),
                "{mode} {label}: the caret is on the new trailing line"
            );
        }
    }
}

#[test]
fn folio_source_down_at_eof_without_trailing_newline_escapes_without_prior_motion() {
    let table = "| A | B |\n| --- | --- |\n| a | b |";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        let initial = if auto {
            "before\n".to_owned()
        } else {
            format!("before\n{table}")
        };
        let before = format!("before\n{table}");
        let source = FakeSource::new(&[("p1", "One", initial.as_str())]);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        let host = buffer.host.get().expect("editor host");
        let source_id = if auto {
            establish_auto_source_table_from_text(&mut ui, &buffer, initial.len(), table)
        } else {
            let source_id = open_manual_source_table(&mut ui, &buffer);
            let len = source_editor_text(source_id).len();
            set_source_editor_selection(&mut ui, source_id, len, len);
            source_id
        };
        assert_eq!(
            buffer.text.get_untracked(),
            before,
            "{mode}: the setup ends at the table without a newline"
        );
        assert_eq!(
            source_editor_text(source_id),
            table,
            "{mode}: the source draft is unedited and has no trailing newline"
        );
        settle_redraw_frames(&mut ui);
        assert_eq!(
            focused_node(),
            Some(source_id),
            "{mode}: the source editor owns focus before the key"
        );
        assert!(
            !ui.needs_redraw(),
            "{mode}: the setup is settled before the key"
        );

        let requested =
            press_named_through_redraw_loop(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert!(
            requested,
            "{mode}: Down requests a frame without any mouse movement"
        );
        assert_eq!(
            focused_node(),
            Some(host),
            "{mode}: the body owns focus after Down"
        );
        assert!(
            table_source_editor_node(&buffer).is_none(),
            "{mode}: the source view closes"
        );
        assert!(
            table_cells_live(&buffer),
            "{mode}: the table cell UI returns"
        );
        let expected = format!("{before}\n");
        assert_eq!(
            buffer.text.get_untracked(),
            expected,
            "{mode}: exactly one trailing newline is inserted"
        );
        let end = expected.len();
        assert_eq!(
            buffer.editor.with(|edit| (edit.anchor, edit.focus)),
            Some((end, end)),
            "{mode}: the caret lands on the new trailing line"
        );
        settle_redraw_frames(&mut ui);
        assert!(
            !ui.needs_redraw(),
            "{mode}: consuming the pending focus and caret scroll settles"
        );
    }
}

#[test]
fn folio_source_down_at_eof_with_one_trailing_newline_reuses_the_empty_last_line() {
    let table = "| A | B |\n| --- | --- |\n| a | b |";
    let expected = format!("before\n{table}\n");
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        let initial = if auto {
            "before\n\n".to_owned()
        } else {
            expected.clone()
        };
        let source = FakeSource::new(&[("p1", "One", initial.as_str())]);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        let host = buffer.host.get().expect("editor host");
        let source_id = if auto {
            establish_auto_source_table_from_text(&mut ui, &buffer, "before\n".len(), table)
        } else {
            let source_id = open_manual_source_table(&mut ui, &buffer);
            let len = source_editor_text(source_id).len();
            set_source_editor_selection(&mut ui, source_id, len, len);
            source_id
        };
        assert_eq!(
            buffer.text.get_untracked(),
            expected,
            "{mode}: the setup ends with one newline after the table"
        );
        assert_eq!(
            source_editor_text(source_id),
            table,
            "{mode}: the source draft omits the hidden final newline"
        );
        settle_redraw_frames(&mut ui);
        assert_eq!(
            focused_node(),
            Some(source_id),
            "{mode}: the source editor owns focus before the key"
        );
        assert!(!ui.needs_redraw(), "{mode}: setup is settled");

        let requested =
            press_named_through_redraw_loop(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert!(requested, "{mode}: Down requests a frame");
        assert_eq!(
            focused_node(),
            Some(host),
            "{mode}: the body owns focus after Down"
        );
        assert!(
            table_source_editor_node(&buffer).is_none(),
            "{mode}: the source view closes"
        );
        assert!(
            table_cells_live(&buffer),
            "{mode}: the table cell UI returns"
        );
        assert_eq!(
            buffer.text.get_untracked(),
            expected,
            "{mode}: Down reuses the existing empty last line without adding a newline"
        );
        let end = expected.len();
        assert_eq!(
            buffer.editor.with(|edit| (edit.anchor, edit.focus)),
            Some((end, end)),
            "{mode}: the caret lands on the existing empty last line"
        );
        settle_redraw_frames(&mut ui);
        assert!(
            !ui.needs_redraw(),
            "{mode}: the escape settles without another frame"
        );
    }
}

#[test]
fn folio_source_down_escapes_only_from_the_last_visual_line_of_a_wrapped_row() {
    let long = "長い列のテキスト".repeat(80);
    let needle = "長い列のテキスト";
    let table = format!("| H |\n| --- |\n| {long} |");
    let body = format!("before\n{table}");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("editor host");
    let source_id = open_manual_source_table(&mut ui, &buffer);
    let text = source_editor_text(source_id);
    let line_start = text.rfind('\n').expect("data row") + 1;
    let line_len = text.len() - line_start;
    assert!(
        text[line_start..].contains(needle),
        "the last source row is the long row"
    );

    let point = source_editor_point_at(source_id, needle, 0);
    click_point(&mut ui, point);
    assert_eq!(focused_node(), Some(source_id));
    assert_eq!(
        source_editor_focus(source_id),
        line_start,
        "the click lands at the start of the wrapped data row"
    );
    let (start_y, end_y) = source_editor_caret_and_end_y(source_id, needle, line_start, line_len);
    assert!(
        end_y > start_y,
        "the data row wraps onto multiple visual lines: start={start_y} end={end_y}"
    );

    let mut stayed = 0usize;
    let mut escaped = false;
    for _ in 0..256 {
        let (current_y, end_y) =
            source_editor_caret_and_end_y(source_id, needle, line_start, line_len);
        assert!(current_y <= end_y, "caret stays inside the wrapped row");
        let on_last_visual_line = current_y == end_y;
        press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        if on_last_visual_line {
            assert_eq!(
                focused_node(),
                Some(host),
                "Down on the final visual line leaves the source view"
            );
            assert!(
                table_source_editor_node(&buffer).is_none(),
                "the source editor is removed"
            );
            assert!(table_cells_live(&buffer), "the table cell UI returns");
            let expected = format!("{body}\n");
            assert_eq!(
                buffer.text.get_untracked(),
                expected,
                "Down on the final visual line inserts exactly one trailing newline"
            );
            let end = expected.len();
            assert_eq!(
                buffer.editor.with(|edit| (edit.anchor, edit.focus)),
                Some((end, end)),
                "the caret lands on the new trailing line"
            );
            escaped = true;
            break;
        }
        assert_eq!(
            focused_node(),
            Some(source_id),
            "Down on an intermediate visual line keeps source focus"
        );
        assert!(
            table_source_editor_node(&buffer).is_some(),
            "the source editor stays mounted on an intermediate visual line"
        );
        assert_eq!(
            buffer.text.get_untracked(),
            body,
            "an intermediate visual line does not edit the body"
        );
        stayed += 1;
    }
    assert!(escaped, "the final visual line is reached");
    assert!(
        stayed >= 2,
        "the wrapped row crossed multiple visual lines before escaping: stayed={stayed}"
    );

    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("editor host");
    let source_id = open_manual_source_table(&mut ui, &buffer);
    let text = source_editor_text(source_id);
    let line_start = text.rfind('\n').expect("data row") + 1;
    let point = source_editor_point_at(source_id, needle, 0);
    click_point(&mut ui, point);
    assert_eq!(
        source_editor_focus(source_id),
        line_start,
        "the click lands on the wrapped data row"
    );
    press_named(
        &mut ui,
        NamedKey::End,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(
        source_editor_focus(source_id),
        text.len(),
        "Ctrl+End puts the caret at the end of the wrapped source"
    );
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_node(),
        Some(host),
        "Down from the source end leaves the table"
    );
    assert!(
        table_source_editor_node(&buffer).is_none(),
        "the source editor is removed at the end"
    );
    let expected = format!("{body}\n");
    assert_eq!(buffer.text.get_untracked(), expected);
    let end = expected.len();
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some((end, end))
    );
}

#[test]
fn folio_source_arrows_stay_inside_wrapped_lines_until_the_visual_edge() {
    let long = "長い列のテキスト".repeat(30);
    let table = format!("| {long} |\n| --- |\n| {long} |\n");
    let body = format!("before\n{table}after\n");
    let source = FakeSource::new(&[("p1", "One", body.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let source_id = open_manual_source_table(&mut ui, &buffer);
    let text = source_editor_text(source_id);
    let header_end = text.find('\n').expect("header line");
    let header_mid = char_offset_near(&text[..header_end], 0.5);
    let last_start = text.rfind('\n').expect("row line") + 1;
    let last_mid = last_start + char_offset_near(&text[last_start..], 0.5);
    let middle_line = header_end + 1;
    for (label, offset, key) in [
        ("up on a middle visual line", header_mid, NamedKey::ArrowUp),
        (
            "down on a middle visual line",
            last_mid,
            NamedKey::ArrowDown,
        ),
        ("left at a middle offset", header_mid, NamedKey::ArrowLeft),
        ("right at a middle offset", header_mid, NamedKey::ArrowRight),
        (
            "up on a middle logical line",
            middle_line,
            NamedKey::ArrowUp,
        ),
        (
            "down on a middle logical line",
            middle_line,
            NamedKey::ArrowDown,
        ),
    ] {
        place_source_editor_caret(&mut ui, source_id, offset);
        press_named(&mut ui, key, Modifiers::default());
        assert_eq!(
            focused_node(),
            Some(source_id),
            "{label}: the source editor keeps focus"
        );
        assert!(
            table_source_editor_node(&buffer).is_some(),
            "{label}: the source view stays mounted"
        );
        assert_eq!(
            buffer.text.get_untracked(),
            body,
            "{label}: the body is untouched"
        );
        assert_eq!(
            source_editor_text(source_id),
            text,
            "{label}: the source draft is untouched"
        );
    }
    place_source_editor_caret(&mut ui, source_id, 0);
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "up from the first visual line still escapes"
    );
    assert_eq!(buffer.text.get_untracked(), body);
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some(("before".len(), "before".len())),
        "the wrapped table still escapes to the previous line's end"
    );
}

#[test]
fn folio_source_arrow_escape_respects_preedit_modifiers_and_selection() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        for key in [
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
        ] {
            let body = if auto {
                "before\n\nafter\n".to_owned()
            } else {
                format!("before\n{table}after\n")
            };
            let source = FakeSource::new(&[("p1", "One", body.as_str())]);
            let state = FolioState::new(source, true);
            let mut ui = mount(state.clone());
            let buffer = buffer_of(&state, "p1");
            let source_id = if auto {
                let offset = body.find("\n\n").expect("blank line") + 1;
                establish_auto_source_table(&mut ui, &buffer, offset)
            } else {
                open_manual_source_table(&mut ui, &buffer)
            };
            let body_before = buffer.text.get_untracked();
            let draft = source_editor_text(source_id);
            let len = draft.len();
            let boundary = match key {
                NamedKey::ArrowUp | NamedKey::ArrowLeft => 0,
                _ => len,
            };
            let label = format!("{mode} {key:?}");

            place_source_editor_caret(&mut ui, source_id, boundary);
            ime_preedit(&mut ui, Some("にほ"));
            press_named(&mut ui, key, Modifiers::default());
            ime_preedit(&mut ui, None);
            assert_eq!(
                focused_node(),
                Some(source_id),
                "{label}: preedit keeps the source editor focused"
            );
            assert!(
                table_source_editor_node(&buffer).is_some(),
                "{label}: preedit keeps the source view mounted"
            );
            assert_eq!(
                buffer.text.get_untracked(),
                body_before,
                "{label}: preedit does not commit the source"
            );
            assert_eq!(
                source_editor_text(source_id),
                draft,
                "{label}: preedit keeps the draft"
            );

            for modifiers in [
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    logo: true,
                    ..Modifiers::default()
                },
            ] {
                place_source_editor_caret(&mut ui, source_id, boundary);
                press_named(&mut ui, key, modifiers);
                assert_eq!(
                    focused_node(),
                    Some(source_id),
                    "{label}: {modifiers:?} keeps the source editor focused"
                );
                assert!(
                    table_source_editor_node(&buffer).is_some(),
                    "{label}: {modifiers:?} keeps the source view mounted"
                );
                assert_eq!(
                    buffer.text.get_untracked(),
                    body_before,
                    "{label}: {modifiers:?} does not commit the source"
                );
                assert_eq!(
                    source_editor_text(source_id),
                    draft,
                    "{label}: {modifiers:?} keeps the draft"
                );
            }

            let (anchor, focus) = if boundary == 0 {
                (2, 0)
            } else {
                (len - 2, len)
            };
            set_source_editor_selection(&mut ui, source_id, anchor, focus);
            press_named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_node(),
                Some(source_id),
                "{label}: a non-empty selection keeps the source editor focused"
            );
            assert!(
                table_source_editor_node(&buffer).is_some(),
                "{label}: a non-empty selection keeps the source view mounted"
            );
            assert_eq!(
                buffer.text.get_untracked(),
                body_before,
                "{label}: a non-empty selection does not commit the source"
            );
            assert_eq!(
                source_editor_text(source_id),
                draft,
                "{label}: a non-empty selection keeps the draft"
            );
        }
    }
}

#[test]
fn folio_source_arrow_escape_after_broken_table_syntax_is_safe() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        for (label, key, before) in [
            ("up", NamedKey::ArrowUp, true),
            ("down", NamedKey::ArrowDown, false),
        ] {
            let body = if auto {
                "before\n\nafter\n".to_owned()
            } else {
                format!("before\n{table}after\n")
            };
            let source = FakeSource::new(&[("p1", "One", body.as_str())]);
            let state = FolioState::new(source, true);
            let mut ui = mount(state.clone());
            let buffer = buffer_of(&state, "p1");
            let host = buffer.host.get().expect("editor host");
            if auto {
                let offset = body.find("\n\n").expect("blank line") + 1;
                establish_auto_source_table(&mut ui, &buffer, offset);
            } else {
                open_manual_source_table(&mut ui, &buffer);
            }
            shortcut(&mut ui, "a");
            type_text(&mut ui, "壊れたテキスト");
            let source_id = table_source_editor_node(&buffer).expect("broken source stays mounted");
            assert_eq!(
                focused_node(),
                Some(source_id),
                "{mode} {label}: the broken source owns focus"
            );
            assert_eq!(
                source_editor_text(source_id),
                "壊れたテキスト",
                "{mode} {label}: the draft is no longer a table"
            );
            let len = "壊れたテキスト".len();
            let caret = if before { 0 } else { len };
            place_source_editor_caret(&mut ui, source_id, caret);
            press_named(&mut ui, key, Modifiers::default());
            assert_eq!(
                focused_node(),
                Some(host),
                "{mode} {label}: the body owns focus after broken syntax"
            );
            assert!(
                table_source_editor_node(&buffer).is_none(),
                "{mode} {label}: the source view closes after broken syntax"
            );
            let expected = "before\n壊れたテキスト\nafter\n";
            assert_eq!(
                buffer.text.get_untracked(),
                expected,
                "{mode} {label}: the broken text commits without an extra blank line"
            );
            let expected_caret = if before {
                "before".len()
            } else {
                expected.find("after").expect("after line")
            };
            assert_eq!(
                buffer.editor.with(|edit| (edit.anchor, edit.focus)),
                Some((expected_caret, expected_caret)),
                "{mode} {label}: the caret lands safely in the body"
            );
        }
    }
}

#[test]
fn folio_source_arrow_escape_requests_redraw_and_keeps_focus() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    for auto in [false, true] {
        let mode = if auto { "auto" } else { "manual" };
        let body = if auto {
            "before\n\nafter\n".to_owned()
        } else {
            format!("before\n{table}after\n")
        };
        let source = FakeSource::new(&[("p1", "One", body.as_str())]);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        let host = buffer.host.get().expect("editor host");
        let source_id = if auto {
            let offset = body.find("\n\n").expect("blank line") + 1;
            establish_auto_source_table(&mut ui, &buffer, offset)
        } else {
            open_manual_source_table(&mut ui, &buffer)
        };
        let len = source_editor_text(source_id).len();
        place_source_editor_caret(&mut ui, source_id, len);
        settle_redraw_frames(&mut ui);
        assert!(!ui.needs_redraw(), "{mode}: setup is settled");
        let requested =
            press_named_through_redraw_loop(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert!(requested, "{mode}: the escape requests a frame");
        assert_eq!(
            focused_node(),
            Some(host),
            "{mode}: the body focus lands in that frame"
        );
        assert!(
            table_source_editor_node(&buffer).is_none(),
            "{mode}: the source editor is removed"
        );
        let committed = buffer.text.get_untracked();
        let after = committed.find("after").expect("after line");
        assert_eq!(
            buffer.editor.with(|edit| (edit.anchor, edit.focus)),
            Some((after, after)),
            "{mode}: the caret lands on the line after the table"
        );
        settle_redraw_frames(&mut ui);
        assert!(
            !ui.needs_redraw(),
            "{mode}: consuming the pending focus settles without another redraw"
        );
    }
}

#[test]
fn link_completion_embed_ctrl_n_p_tab_and_click_create() {
    let source = FakeSource::new(&[
        ("p1", "One", "start"),
        ("p2", "Alpha", "alpha body"),
        ("p3", "Alpine", "alpine body"),
        ("p4", "Beta", "beta body"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    focus_body_end(&mut ui, &state, "p1");
    type_text(&mut ui, "![[Al");
    assert_eq!(buffer.text.get_untracked(), "start![[Al]]");
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 0);
    let tabs_before = state.tabs.get_untracked().len();
    shortcut(&mut ui, "n");
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 1);
    assert_eq!(state.tabs.get_untracked().len(), tabs_before);
    shortcut(&mut ui, "p");
    assert_eq!(state.completion.open.get_untracked().unwrap().selected, 0);
    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert_eq!(buffer.text.get_untracked(), "start![[Alpha]]");
    assert!(state.completion.open.get_untracked().is_none());
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), "start![[Al]]");

    // Click the create row instead of pressing Enter.
    buffer.text.set("start![[".to_owned());
    buffer.editor.select("start![[".len(), "start![[".len());
    ui.update();
    type_text(&mut ui, "BrandNew");
    assert!(visible_text().contains("』を作成"), "{}", visible_text());
    let create_label = with_doc(|document| {
        let mut stack = vec![document.root.expect("root")];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("を作成")
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("create row label");
    click_node(&mut ui, create_label);
    assert_eq!(buffer.text.get_untracked(), "start![[BrandNew]]");
    assert_eq!(state.tabs.get_untracked().len(), 2);
}

#[test]
fn table_toolbar_button_after_typing_keeps_the_draft_and_undoes_together() {
    let body = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[2].get().expect("cell");
    click_node(&mut ui, cell);
    type_text(&mut ui, "改");
    click_table_control(&mut ui, TABLE_ROW_ADD);
    assert_eq!(
        buffer.text.get_untracked(),
        "| A | B |\n| --- | --- |\n| 1改 | 2 |\n|  |  |\n| 3 | 4 |\n"
    );
    shortcut(&mut ui, "z");
    assert_eq!(buffer.text.get_untracked(), body);
}

fn click_text_inside(ui: &mut Ui, root: NodeId, label: &str) {
    let candidates = with_doc(|document| {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == label
            {
                out.push(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        out
    });
    assert!(!candidates.is_empty(), "no text {label:?} under overlay");
    // Prefer the smallest clickable region (a 30px menu row over a 32px
    // select field) when the same label appears more than once.
    let mut best: Option<(NodeId, i64)> = None;
    for text in candidates {
        let clickable = with_doc(|document| {
            let mut at = text;
            while let Some(parent) = document.nodes[at].parent {
                if document.nodes[parent].listeners.click.is_some() {
                    let rect = document.window_rect(parent).unwrap_or_default();
                    return Some((text, rect.height as i64));
                }
                at = parent;
            }
            None
        });
        if let Some((text, height)) = clickable
            && best.is_none_or(|(_, best_height)| height < best_height)
        {
            best = Some((text, height));
        }
    }
    let (target, _) = best.unwrap_or_else(|| panic!("no clickable {label:?}"));
    click_node(ui, target);
    ui.update();
}

fn background_of_text_under(root: NodeId, label: &str) -> Color {
    with_doc(|document| {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == label
            {
                let parent = document.nodes[id].parent.expect("button parent");
                return document.nodes[parent].computed.background;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        panic!("no text {label:?} under root");
    })
}

fn seed_template(
    source: &FakeSource,
    id: &str,
    title: &str,
    body: &str,
    attributes: &[(&str, &str, &str)],
) {
    source.seed_page(id, title, body, &["wiki", "template"], attributes);
}

#[test]
fn settings_modal_edits_templates_saves_immediately_and_applies_to_creation() {
    let source = FakeSource::new(&[]);
    seed_template(
        &source,
        "tpl-daily",
        "Daily Tpl",
        "---\nuser.status: active\n---\n# {today}\n\ndaily {title}\n",
        &[("user", "status", "active")],
    );
    seed_template(
        &source,
        "tpl-page",
        "New Tpl",
        "---\nuser.status: draft\n---\n# {title}\n\nnew body\n",
        &[],
    );
    source.seed_page("p1", "One", "body", &["wiki"], &[]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    assert!(state.settings.open.get_untracked(), "Ctrl+, opens settings");
    assert_eq!(focused_node(), state.settings.overlay.get());
    let text = visible_text();
    for expected in [
        "設定",
        "テンプレート",
        "デイリー",
        "新規ページ",
        "日時",
        "タイムゾーン",
        "デイリーの開始時刻",
        "ホーム",
        "既定の並び順",
        "更新の新しい順",
        "よく開く順",
        "リンクが多い順",
        "孤立ページ",
        "なし",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }
    assert!(!text.contains("保存"), "settings save immediately: {text}");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.settings.open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());

    // Open from the palette command.
    shortcut(&mut ui, "k");
    state.set_palette_query("設定");
    ui.update();
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert!(state.settings.open.get_untracked());
    assert_eq!(focused_node(), state.settings.overlay.get());
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));

    // Select the daily template: the first save creates the settings Content.
    let daily_select = state.settings.daily_select.get().expect("daily select");
    click_node(&mut ui, daily_select);
    ui.update();
    assert!(state.settings.picker.get_untracked().is_some());
    let overlay = state.settings.overlay.get().expect("settings overlay");
    click_text_inside(&mut ui, overlay, "Daily Tpl");
    assert!(state.settings.picker.get_untracked().is_none());
    assert_eq!(
        source.settings.borrow().folio_daily_template.as_deref(),
        Some("tpl-daily")
    );
    assert!(state.settings.open.get_untracked());
    assert_eq!(state.settings.error.get_untracked(), None);

    // Select the new-page template.
    let new_page_select = state
        .settings
        .new_page_select
        .get()
        .expect("new page select");
    click_node(&mut ui, new_page_select);
    ui.update();
    let overlay = state.settings.overlay.get().expect("settings overlay");
    click_text_inside(&mut ui, overlay, "New Tpl");
    assert_eq!(
        source.settings.borrow().folio_new_page_template.as_deref(),
        Some("tpl-page")
    );

    // Choosing a home sort saves folio.home-sort and takes effect at once.
    click_text_inside(&mut ui, overlay, "孤立ページ");
    assert_eq!(
        source.settings.borrow().folio_home_sort.as_deref(),
        Some("orphan")
    );
    assert_eq!(state.settings.error.get_untracked(), None);

    // Close and verify the new-page template is used immediately.
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.settings.open.get_untracked());
    shortcut(&mut ui, "n");
    ui.update();
    let active = state.active_id_untracked().expect("new page");
    let created = source
        .workspaces
        .borrow()
        .get(&active)
        .expect("new page workspace")
        .page
        .clone();
    assert_eq!(created.body, "# 無題のページ\n\nnew body\n");
    assert!(created.attributes.iter().any(|attribute| {
        is_visible_property(&attribute.namespace, &attribute.key)
            && attribute.key == "status"
            && attribute.value == json!("draft")
    }));

    // Daily creation uses the saved daily template.
    let today = iso_date(state.today.get_untracked());
    shortcut(&mut ui, "d");
    ui.update();
    let daily_active = state.active_id_untracked().expect("daily page");
    let daily = source
        .workspaces
        .borrow()
        .get(&daily_active)
        .expect("daily workspace")
        .page
        .clone();
    assert_eq!(daily.body, format!("# {today}\n\ndaily {today}\n"));
    assert!(daily.attributes.iter().any(|attribute| {
        attribute.namespace == "wiki"
            && attribute.key == "template"
            && attribute.value == json!("tpl-daily")
    }));
    assert!(daily.attributes.iter().any(|attribute| {
        is_visible_property(&attribute.namespace, &attribute.key)
            && attribute.key == "status"
            && attribute.value == json!("active")
    }));
}

#[test]
fn settings_none_removes_a_key_preserves_others_and_reports_failure() {
    let source = FakeSource::new(&[]);
    seed_template(&source, "tpl-daily", "Daily Tpl", "{title}", &[]);
    source.seed_settings(&[
        (FOLIO_DAILY_TEMPLATE, "tpl-daily"),
        (FOLIO_HOME_SORT, "updated"),
        (FOLIO_NEW_PAGE_TEMPLATE, "keep"),
    ]);
    source.seed_page("p1", "One", "body", &["wiki"], &[]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    assert!(state.settings.open.get_untracked());
    assert_eq!(
        state.settings_value(FOLIO_DAILY_TEMPLATE).as_deref(),
        Some("tpl-daily")
    );
    assert_eq!(
        state.settings_value(FOLIO_HOME_SORT).as_deref(),
        Some("updated")
    );

    let daily_select = state.settings.daily_select.get().expect("daily select");
    click_node(&mut ui, daily_select);
    ui.update();
    let overlay = state.settings.overlay.get().expect("overlay");
    click_text_inside(&mut ui, overlay, "なし");
    let settings = source.settings.borrow().clone();
    assert_eq!(settings.folio_daily_template, None);
    assert_eq!(settings.folio_home_sort.as_deref(), Some("updated"));
    assert_eq!(settings.folio_new_page_template.as_deref(), Some("keep"));
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(FOLIO_DAILY_TEMPLATE.to_owned(), None)])
    );

    // Failure keeps the modal open, leaves the stored values untouched, and
    // shows the error inside the modal.
    source.fail_save.set(true);
    click_text_inside(&mut ui, overlay, "リンクが多い順");
    assert_eq!(
        state.settings.error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(visible_text().contains("保存できません"));
    assert_eq!(
        source.settings.borrow().folio_home_sort.as_deref(),
        Some("updated")
    );
    assert!(state.settings.open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    source.fail_save.set(false);
}

#[test]
fn desktop_settings_read_resolved_values_and_send_only_changed_keys() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    seed_template(&source, "tpl1", "Daily Tpl", "# {today}", &[]);
    source.seed_settings(&[
        (HARMION_TIMEZONE, "Asia/Tokyo"),
        (HARMION_DAY_START, "04:30"),
        (FOLIO_DAILY_TEMPLATE, "tpl1"),
        (FOLIO_NEW_PAGE_TEMPLATE, "tpl1"),
        (FOLIO_HOME_SORT, "linked"),
    ]);
    let state = FolioState::new(source.clone(), true);
    assert_eq!(
        state.settings_value(HARMION_TIMEZONE).as_deref(),
        Some("Asia/Tokyo")
    );
    assert_eq!(
        state.settings_value(HARMION_DAY_START).as_deref(),
        Some("04:30")
    );
    assert_eq!(
        state.settings_value(FOLIO_DAILY_TEMPLATE).as_deref(),
        Some("tpl1")
    );
    assert_eq!(
        state.settings_value(FOLIO_NEW_PAGE_TEMPLATE).as_deref(),
        Some("tpl1")
    );
    assert_eq!(
        state.settings_value(FOLIO_HOME_SORT).as_deref(),
        Some("linked")
    );

    state
        .update_setting(FOLIO_HOME_SORT, Some("orphan"))
        .expect("update only the home sort");
    assert_eq!(
        source.settings_updates(),
        vec![vec![(
            FOLIO_HOME_SORT.to_owned(),
            Some("orphan".to_owned())
        )]]
    );
    assert_eq!(
        source.settings.borrow().timezone.as_deref(),
        Some("Asia/Tokyo")
    );
    assert_eq!(
        source.settings.borrow().folio_daily_template.as_deref(),
        Some("tpl1")
    );
    assert_eq!(state.home_sort.get_untracked(), HomeSort::Orphan);

    state
        .update_setting(FOLIO_NEW_PAGE_TEMPLATE, None)
        .expect("clear one key");
    assert_eq!(source.settings.borrow().folio_new_page_template, None);
    assert_eq!(
        source.settings.borrow().folio_daily_template.as_deref(),
        Some("tpl1")
    );
    assert_eq!(
        source.settings.borrow().folio_home_sort.as_deref(),
        Some("orphan")
    );
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(FOLIO_NEW_PAGE_TEMPLATE.to_owned(), None)])
    );

    // The server schema is validated locally before an RPC is sent.
    let before = source.settings_updates().len();
    let error = state
        .update_setting(HARMION_TIMEZONE, Some("Not/AZone"))
        .unwrap_err();
    assert!(error.contains("タイムゾーン"), "{error}");
    let error = state
        .update_setting(HARMION_DAY_START, Some("12:00"))
        .unwrap_err();
    assert!(error.contains("HH:MM"), "{error}");
    assert_eq!(source.settings_updates().len(), before);

    state
        .update_setting(HARMION_DAY_START, Some("11:59"))
        .expect("valid upper bound");
    assert_eq!(
        source.settings.borrow().day_start,
        Some(harmion_wiki_core::harmion_settings::DayStart {
            hour: 11,
            minute: 59
        })
    );
    state
        .update_setting(HARMION_TIMEZONE, None)
        .expect("empty timezone falls back to the device zone");
    assert_eq!(source.settings.borrow().timezone, None);
}

#[test]
fn settings_timezone_and_day_start_inputs_validate_and_save() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC"), (HARMION_DAY_START, "04:30")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let text = visible_text();
    assert!(text.contains("UTC") && text.contains("04:30"), "{text}");

    // An invalid IANA name is rejected inside the modal and never sent.
    let timezone_input = state.settings.timezone_input.get().expect("timezone input");
    click_node(&mut ui, timezone_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "Not/AZone");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let error = state.settings.error.get_untracked().unwrap_or_default();
    assert!(error.contains("タイムゾーン"), "{error}");
    assert!(visible_text().contains(&error));
    assert!(source.settings_updates().is_empty());
    assert_eq!(source.settings.borrow().timezone.as_deref(), Some("UTC"));

    // A valid IANA name saves immediately and only sends that key.
    click_node(&mut ui, timezone_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "Europe/Paris");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(
        source.settings.borrow().timezone.as_deref(),
        Some("Europe/Paris")
    );
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(
            HARMION_TIMEZONE.to_owned(),
            Some("Europe/Paris".to_owned())
        )])
    );
    assert_eq!(state.settings.error.get_untracked(), None);

    // The day-start field rejects out-of-range or unpadded values.
    let day_start_input = state
        .settings
        .day_start_input
        .get()
        .expect("day-start input");
    click_node(&mut ui, day_start_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "12:00");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let error = state.settings.error.get_untracked().unwrap_or_default();
    assert!(error.contains("HH:MM"), "{error}");
    assert_eq!(
        source.settings.borrow().day_start,
        Some(harmion_wiki_core::harmion_settings::DayStart {
            hour: 4,
            minute: 30
        })
    );
}

#[test]
fn settings_text_fields_save_on_focus_out_and_modal_close() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC"), (HARMION_DAY_START, "04:30")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();

    let timezone_input = state.settings.timezone_input.get().expect("timezone input");
    click_node(&mut ui, timezone_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "Europe/Paris");
    // Moving focus to another field commits the timezone draft without Enter.
    let day_start_input = state
        .settings
        .day_start_input
        .get()
        .expect("day-start input");
    click_node(&mut ui, day_start_input);
    ui.update();
    assert_eq!(
        source.settings.borrow().timezone.as_deref(),
        Some("Europe/Paris")
    );
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(
            HARMION_TIMEZONE.to_owned(),
            Some("Europe/Paris".to_owned())
        )])
    );

    // Esc on the remaining draft commits it before the modal closes.
    shortcut(&mut ui, "a");
    type_text(&mut ui, "05:00");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(
        source.settings.borrow().day_start,
        Some(harmion_wiki_core::harmion_settings::DayStart { hour: 5, minute: 0 })
    );
    assert_eq!(
        source.settings_updates().last().cloned(),
        Some(vec![(
            HARMION_DAY_START.to_owned(),
            Some("05:00".to_owned())
        )])
    );
    assert!(!state.settings.open.get_untracked());
}

#[test]
fn settings_text_enter_then_focus_out_and_close_do_not_resend() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC"), (HARMION_DAY_START, "04:30")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let timezone_input = state.settings.timezone_input.get().expect("timezone input");
    click_node(&mut ui, timezone_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "Europe/Paris");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(source.settings_updates().len(), 1);

    let day_start_input = state
        .settings
        .day_start_input
        .get()
        .expect("day-start input");
    click_node(&mut ui, day_start_input);
    ui.update();
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(
        source.settings_updates().len(),
        1,
        "focus-out and close skip the value Enter already saved"
    );
    assert!(!state.settings.open.get_untracked());
}

#[test]
fn settings_close_keeps_an_invalid_text_draft_and_error_visible() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.seed_settings(&[(HARMION_TIMEZONE, "UTC")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let timezone_input = state.settings.timezone_input.get().expect("timezone input");
    click_node(&mut ui, timezone_input);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "Not/AZone");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(state.settings.open.get_untracked(), "the modal stays open");
    let error = state.settings.error.get_untracked().unwrap_or_default();
    assert!(error.contains("タイムゾーン"), "{error}");
    assert!(visible_text().contains(&error));
    assert!(source.settings_updates().is_empty());
    assert_eq!(source.settings.borrow().timezone.as_deref(), Some("UTC"));

    // A later successful save of a different setting does not hide the
    // still-invalid timezone draft.
    let overlay = state.settings.overlay.get().expect("settings overlay");
    click_text_inside(&mut ui, overlay, "リンクが多い順");
    assert_eq!(
        source.settings.borrow().folio_home_sort.as_deref(),
        Some("linked")
    );
    let error = state.settings.error.get_untracked().unwrap_or_default();
    assert!(error.contains("タイムゾーン"), "{error}");
    assert!(visible_text().contains(&error));
}

#[test]
fn settings_template_label_and_home_sort_update_without_closing_modal() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    seed_template(&source, "tpl-old", "Old Tpl", "{title}", &[]);
    seed_template(&source, "tpl-new", "New Tpl", "{title}", &[]);
    source.seed_settings(&[
        (FOLIO_DAILY_TEMPLATE, "tpl-old"),
        (FOLIO_HOME_SORT, "updated"),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let overlay = state.settings.overlay.get().expect("settings overlay");
    assert!(visible_text().contains("Old Tpl"));

    let daily_select = state.settings.daily_select.get().expect("daily select");
    click_node(&mut ui, daily_select);
    ui.update();
    click_text_inside(&mut ui, overlay, "New Tpl");
    assert!(state.settings.open.get_untracked());
    let text = visible_text();
    assert!(text.contains("New Tpl"), "template label updates: {text}");
    assert!(
        !text.contains("Old Tpl"),
        "the previous label is gone: {text}"
    );

    assert_eq!(
        background_of_text_under(overlay, "更新の新しい順"),
        SURFACE_HOVER
    );
    click_text_inside(&mut ui, overlay, "リンクが多い順");
    assert_eq!(state.home_sort.get_untracked(), HomeSort::Linked);
    assert!(state.settings.open.get_untracked());
    assert_eq!(
        background_of_text_under(overlay, "リンクが多い順"),
        SURFACE_HOVER
    );
    assert_ne!(
        background_of_text_under(overlay, "更新の新しい順"),
        SURFACE_HOVER
    );
}

#[test]
fn opening_settings_loads_referenced_templates_first() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    source.seed_page(
        "tpl-late",
        "Late Tpl",
        "{title}",
        &["wiki", "template"],
        &[],
    );
    source.seed_settings(&[
        (FOLIO_DAILY_TEMPLATE, "tpl-late"),
        (FOLIO_HOME_SORT, "orphan"),
    ]);
    // Model a stale startup list: the referenced template is not in the list.
    source
        .summaries
        .borrow_mut()
        .retain(|summary| summary.id != "tpl-late");
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    assert_eq!(
        state.settings_value(FOLIO_DAILY_TEMPLATE).as_deref(),
        Some("tpl-late"),
        "settings come from the resolved server response"
    );

    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();

    assert_eq!(
        state.settings_value(FOLIO_HOME_SORT).as_deref(),
        Some("orphan")
    );
    assert!(
        state
            .settings_template_options()
            .iter()
            .any(|(id, title)| id == "tpl-late" && title == "Late Tpl"),
        "the referenced template is loaded into the picker before labels resolve"
    );
    let text = visible_text();
    assert!(
        text.contains("Late Tpl"),
        "the saved template shows its title, not なし: {text}"
    );
}

fn property_attributes(source: &FakeSource, id: &str) -> Vec<Attribute> {
    source
        .workspaces
        .borrow()
        .get(id)
        .expect("workspace")
        .page
        .attributes
        .clone()
}

fn find_delete_button_for(root: NodeId, key: &str) -> NodeId {
    with_doc(|document| {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == key
            {
                let row = document.nodes[id].parent.expect("row");
                let mut descendants = vec![row];
                let mut clickable = Vec::new();
                while let Some(desc) = descendants.pop() {
                    if document.nodes[desc].listeners.click.is_some() {
                        clickable.push(desc);
                    }
                    descendants.extend(document.nodes[desc].children.iter().copied());
                }
                clickable.sort_by_key(|id| std::cmp::Reverse(document.nodes[*id].rect.x));
                if let Some(&button) = clickable.first() {
                    return button;
                }
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        panic!("no delete button for {key}");
    })
}

#[test]
fn inspector_edits_adds_deletes_user_properties_and_shows_errors() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let seeded = vec![
        Attribute {
            namespace: "user".to_owned(),
            key: "status".to_owned(),
            value: json!("進行中"),
            ..Default::default()
        },
        Attribute {
            namespace: "user".to_owned(),
            key: "due".to_owned(),
            value: json!("12/20"),
            ..Default::default()
        },
        Attribute {
            namespace: "wiki".to_owned(),
            key: "period".to_owned(),
            value: json!("daily"),
            ..Default::default()
        },
        Attribute {
            namespace: "other".to_owned(),
            key: "hidden".to_owned(),
            value: json!("nope"),
            ..Default::default()
        },
    ];
    {
        let mut summaries = source.summaries.borrow_mut();
        summaries[0].attributes = seeded.clone();
        let mut workspaces = source.workspaces.borrow_mut();
        let workspace = workspaces.get_mut("p1").expect("p1");
        workspace.page.attributes = seeded.clone();
        workspace.info.attributes = seeded;
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    ui.update();
    let text = visible_text();
    for expected in ["status", "進行中", "due", "12/20", "プロパティ", "追加"] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }
    assert!(!text.contains("period"));
    assert!(!text.contains("hidden"));

    // Inline edit: Enter saves one attribute and keeps the rest.
    let value = find_text_node("進行中").expect("status value");
    click_node(&mut ui, value);
    ui.update();
    assert_eq!(
        state.property_edit_key.get_untracked().as_deref(),
        Some("status")
    );
    assert_eq!(focused_node(), state.property_edit_input.get());
    shortcut(&mut ui, "a");
    type_text(&mut ui, "完了");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let attrs = property_attributes(&source, "p1");
    assert_eq!(
        attribute_string(&attrs, "user", "status").as_deref(),
        Some("完了")
    );
    assert_eq!(
        attribute_string(&attrs, "wiki", "period").as_deref(),
        Some("daily")
    );
    assert_eq!(
        attribute_string(&attrs, "other", "hidden").as_deref(),
        Some("nope")
    );
    assert_eq!(state.property_edit_key.get_untracked(), None);
    let buffer = buffer_of(&state, "p1");
    assert_eq!(
        attribute_string(&buffer.info.get_untracked().attributes, "user", "status").as_deref(),
        Some("完了")
    );
    assert!(
        source.summaries.borrow()[0]
            .attributes
            .iter()
            .any(|attribute| {
                is_visible_property(&attribute.namespace, &attribute.key)
                    && attribute.key == "status"
                    && attribute.value == json!("完了")
            })
    );

    // Escape cancels an inline edit without saving.
    let due = find_text_node("12/20").expect("due value");
    click_node(&mut ui, due);
    ui.update();
    type_text(&mut ui, "XX");
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(state.property_edit_key.get_untracked(), None);
    let attrs = property_attributes(&source, "p1");
    assert_eq!(
        attribute_string(&attrs, "user", "due").as_deref(),
        Some("12/20")
    );
    assert!(state.info_open.get_untracked());

    // Add form normalizes a leading user. and an Enter in the value saves.
    let key_input = state.property_new_key_input.get().expect("key input");
    click_node(&mut ui, key_input);
    type_text(&mut ui, " user.new_key ");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    assert_eq!(focused_node(), state.property_new_value_input.get());
    type_text(&mut ui, "値");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    let attrs = property_attributes(&source, "p1");
    assert_eq!(
        attribute_string(&attrs, "user", "new_key").as_deref(),
        Some("値")
    );
    assert_eq!(state.property_new_key.get_untracked(), "");
    assert_eq!(state.property_new_value.get_untracked(), "");
    assert_eq!(focused_node(), state.property_new_key_input.get());

    // An empty name is rejected (the button is dimmed and does nothing).
    click_node(
        &mut ui,
        state.property_new_key_input.get().expect("key input"),
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    type_text(&mut ui, "値2");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(property_attributes(&source, "p1"), attrs);

    // Delete a row's property.
    let overlay = state.info_overlay.get().expect("info overlay");
    let delete_button = find_delete_button_for(overlay, "status");
    click_node(&mut ui, delete_button);
    ui.update();
    let attrs = property_attributes(&source, "p1");
    assert_eq!(attribute_string(&attrs, "user", "status"), None);
    assert_eq!(
        attribute_string(&attrs, "user", "due").as_deref(),
        Some("12/20")
    );
    assert!(state.info_open.get_untracked());

    // A save failure shows a short error inside the inspector and keeps
    // the previous attributes.
    source.fail_save.set(true);
    let due = find_text_node("12/20").expect("due value");
    click_node(&mut ui, due);
    ui.update();
    type_text(&mut ui, "!");
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert_eq!(
        state.property_error.get_untracked().as_deref(),
        Some("保存できません")
    );
    assert!(visible_text().contains("保存できません"));
    assert_eq!(
        attribute_string(&property_attributes(&source, "p1"), "user", "due").as_deref(),
        Some("12/20")
    );
    assert!(state.info_open.get_untracked());
    source.fail_save.set(false);
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert_eq!(state.property_edit_key.get_untracked(), None);
    assert!(
        state.info_open.get_untracked(),
        "Escape first cancels the inline edit"
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.info_open.get_untracked());
}

#[test]
fn home_cards_render_scrapbox_bullets_and_resolved_links_from_server_excerpt() {
    let source = FakeSource::new(&[
        ("a", "Alpha", "alpha body"),
        (
            "p1",
            "Notes",
            "- 親\n  - 子\n- [[id:a|表示名]]\n通常の段落\n- [[Alpha]]",
        ),
    ]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "t");
    ui.update();
    let text = visible_text();
    assert!(text.contains("親") && text.contains("子") && text.contains("表示名"));
    assert!(text.contains("Alpha"));
    assert!(text.contains("通常の段落"));
    assert!(!text.contains("id:a"));

    // Nested bullet rows are indented ~9px per depth; plain lines have no
    // bullet column.
    let bullet_x = |label: &str| {
        let label_node = find_text_node(label).expect(label);
        let bullet = with_doc(|document| {
            let mut stack = vec![document.root.expect("root")];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text == "•"
                    && let Some(rect) = document.window_rect(id)
                    && rect.y <= document.window_rect(label_node).unwrap().y
                {
                    return Some(rect);
                }
                stack.extend(document.nodes[id].children.iter().copied());
            }
            None
        });
        (with_doc(|d| d.window_rect(label_node).unwrap().x), bullet)
    };
    let (x_top, _) = bullet_x("親");
    let (x_child, _) = bullet_x("子");
    let indent = with_doc(|document| document.scale.to_logical((x_child - x_top) as f32));
    assert!(
        (indent - 9.0).abs() < 1.0,
        "nested indent is ~9px: {indent}"
    );
    let plain = find_text_node("通常の段落").expect("plain");
    let plain_x = with_doc(|d| d.window_rect(plain).unwrap().x);
    assert!(
        plain_x < x_top,
        "plain lines are not indented under the bullet column"
    );
}

#[test]
fn settings_home_sort_default_is_read_when_home_opens() {
    let source = FakeSource::new(&[("p1", "Alpha", "body"), ("p2", "Beta", "body")]);
    source.seed_settings(&[(FOLIO_HOME_SORT, "linked")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    // Make p1 linked and p2 otherwise, with the default updated order
    // preferring p2 if timestamps tie? Both tie; linked sort must pull p1
    // ahead via link_count.
    {
        let p2 = source
            .workspaces
            .borrow()
            .get("p2")
            .expect("p2")
            .page
            .clone();
        let mut workspaces = source.workspaces.borrow_mut();
        workspaces
            .get_mut("p1")
            .expect("p1")
            .links
            .outgoing
            .push(Summary::from(&p2));
    }
    // Update the cached summaries' counts as the server's list would.
    {
        let mut summaries = source.summaries.borrow_mut();
        for summary in summaries.iter_mut() {
            if summary.id == "p1" {
                summary.outgoing_count = Some(1);
            } else {
                summary.outgoing_count = Some(0);
            }
        }
    }
    state.summaries.set(source.summaries.borrow().clone());
    ui.update();
    shortcut(&mut ui, "t");
    ui.update();
    assert_eq!(state.home_sort.get_untracked(), HomeSort::Linked);
    let text = visible_text();
    assert_eq!(order_of(&text, &["Alpha", "Beta"]), vec!["Alpha", "Beta"]);

    // Saving a new default while the home tab is open takes effect at once.
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    let overlay = state.settings.overlay.get().expect("settings overlay");
    click_text_inside(&mut ui, overlay, "孤立ページ");
    assert_eq!(state.home_sort.get_untracked(), HomeSort::Orphan);
    assert_eq!(
        source.settings.borrow().folio_home_sort.as_deref(),
        Some("orphan")
    );
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.settings.open.get_untracked());
    assert_eq!(state.home_sort.get_untracked(), HomeSort::Orphan);
}

#[test]
fn settings_template_picker_sorts_limits_scrolls_and_modal_respects_window_height() {
    let source = FakeSource::new(&[]);
    for index in (1..=10).rev() {
        seed_template(
            &source,
            &format!("tpl-{index:02}"),
            &format!("T{index:02}"),
            "{title}",
            &[],
        );
    }
    source.seed_page("p1", "One", "body", &["wiki"], &[]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    // Shrink the window so the modal's max-height scrollable body is used.
    ui.handle_event(WindowEvent::Resized {
        size: SizeI::new(1280, 520),
        scale: Scale(100),
    });
    ui.update();
    shortcut_with(&mut ui, ",", Modifiers::PRIMARY);
    ui.update();
    assert!(state.settings.open.get_untracked());
    let overlay = state.settings.overlay.get().expect("overlay");
    // The panel is centered horizontally with width 640, top 180.
    let (panel_id, panel_rect) = with_doc(|document| {
        let node = document
            .nodes
            .get(overlay)
            .and_then(|overlay| overlay.children.first().copied())
            .expect("panel");
        (node, document.window_rect(node).expect("panel laid out"))
    });
    let (panel_width, panel_height, panel_top) = with_doc(|document| {
        (
            document.scale.to_logical(panel_rect.width as f32),
            document.scale.to_logical(panel_rect.height as f32),
            document.scale.to_logical(panel_rect.y as f32),
        )
    });
    assert!(
        (panel_width - 640.0).abs() < 1.5,
        "panel width {panel_width}"
    );
    assert!((panel_top - 180.0).abs() < 2.0, "panel top {panel_top}");
    let window_height = with_doc(|document| {
        document.scale.to_logical(
            document
                .window_rect(document.root.expect("root"))
                .unwrap()
                .height as f32,
        )
    });
    assert!(
        panel_height <= window_height - 180.0 + 2.0,
        "panel {panel_height} fits available {window_height} - 180"
    );
    let body_scrolls = with_doc(|document| {
        let mut stack = vec![panel_id];
        while let Some(id) = stack.pop() {
            if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                return true;
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        false
    });
    assert!(
        body_scrolls,
        "the modal body has a max-height scroll region"
    );

    let field = state
        .settings
        .new_page_select
        .get()
        .expect("new page select");
    let field_rect = with_doc(|document| {
        let rect = document.window_rect(field).expect("field laid out");
        (
            document.scale.to_logical(rect.x as f32),
            document.scale.to_logical(rect.y as f32),
            document.scale.to_logical(rect.width as f32),
            document.scale.to_logical(rect.height as f32),
        )
    });
    click_node(&mut ui, field);
    ui.update();
    // Find the picker menu from the first template's text node.
    let first_text = with_doc(|document| {
        let mut stack = vec![overlay];
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == "T01"
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("first template option");
    let (row, items, scroll, menu) = with_doc(|document| {
        let row = document.nodes[first_text].parent.expect("row");
        let items = document.nodes[row].parent.expect("items");
        let scroll = document.nodes[items].parent.expect("scroll");
        let menu = document.nodes[scroll].parent.expect("menu");
        (row, items, scroll, menu)
    });
    let _ = row;
    let check_glyph = icons::CHECK.ch.to_string();
    let option_labels: Vec<String> = with_doc(|document| {
        let mut labels = Vec::new();
        for child in document.nodes[items].children.iter().copied() {
            let mut stack = vec![child];
            while let Some(id) = stack.pop() {
                if let NodeKind::Text(text) = &document.nodes[id].kind
                    && text.text != check_glyph
                {
                    labels.push(text.text.clone());
                }
                stack.extend(document.nodes[id].children.iter().rev().copied());
            }
        }
        labels
    });
    let mut expected = vec!["なし".to_owned()];
    expected.extend((1..=10).map(|index| format!("T{index:02}")));
    assert_eq!(
        option_labels, expected,
        "none first, then templates by title"
    );

    let menu_rect = with_doc(|document| {
        let rect = document.window_rect(menu).expect("menu laid out");
        (
            document.scale.to_logical(rect.x as f32),
            document.scale.to_logical(rect.y as f32),
            document.scale.to_logical(rect.width as f32),
            document.scale.to_logical(rect.height as f32),
        )
    });
    assert!(
        (menu_rect.2 - 260.0).abs() < 1.5,
        "menu width {}",
        menu_rect.2
    );
    assert!(
        (menu_rect.0 - (field_rect.0 + field_rect.2 - 260.0)).abs() < 2.0,
        "menu right aligns with field: {menu_rect:?} vs {field_rect:?}"
    );
    assert!(
        (menu_rect.1 - (field_rect.1 + field_rect.3 + 4.0)).abs() < 2.0,
        "menu sits 4px below field: {menu_rect:?} vs {field_rect:?}"
    );
    assert!(
        menu_rect.3 <= 251.0,
        "menu height stays bounded by eight rows plus padding: {}",
        menu_rect.3
    );
    let scroll_overflow = with_doc(|document| {
        let (overflow, height) = (
            document.nodes[scroll].computed.overflow_y,
            document.scale.to_logical(
                document
                    .window_rect(scroll)
                    .expect("scroll laid out")
                    .height as f32,
            ),
        );
        (overflow, height)
    });
    assert_eq!(scroll_overflow.0, Overflow::Scroll);
    assert!(
        scroll_overflow.1 <= 240.5,
        "scroll viewport {scroll_overflow:?}"
    );
    // Esc closes the picker first and the modal on the next press.
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(state.settings.picker.get_untracked().is_none());
    assert!(state.settings.open.get_untracked());
    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    ui.update();
    assert!(!state.settings.open.get_untracked());
}

#[test]
fn inspector_property_blur_saves_and_keeps_the_next_focus_target() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let seeded = vec![Attribute {
        namespace: "user".to_owned(),
        key: "note".to_owned(),
        value: json!("old"),
        ..Default::default()
    }];
    {
        let mut summaries = source.summaries.borrow_mut();
        summaries[0].attributes = seeded.clone();
        let mut workspaces = source.workspaces.borrow_mut();
        let workspace = workspaces.get_mut("p1").expect("p1");
        workspace.page.attributes = seeded.clone();
        workspace.info.attributes = seeded;
    }
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    ui.update();
    let value = find_text_node("old").expect("value");
    click_node(&mut ui, value);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "new");
    // Clicking the add form's name field blurs the inline editor: the
    // value saves and focus stays on the field that was clicked.
    let key_input = state.property_new_key_input.get().expect("key input");
    click_node(&mut ui, key_input);
    ui.update();
    assert_eq!(
        attribute_string(&property_attributes(&source, "p1"), "user", "note").as_deref(),
        Some("new")
    );
    assert_eq!(focused_node(), Some(key_input));
    assert!(state.info_open.get_untracked());
    assert_eq!(state.property_edit_key.get_untracked(), None);

    // A blur to the scrim also commits before the click closes the modal.
    let key_input = state.property_new_key_input.get().expect("key input");
    let _ = key_input;
    let value = find_text_node("new").expect("new value");
    click_node(&mut ui, value);
    ui.update();
    shortcut(&mut ui, "a");
    type_text(&mut ui, "closed");
    click_point(&mut ui, PointF::new(4.0, 4.0));
    ui.update();
    assert!(!state.info_open.get_untracked());
    assert_eq!(
        attribute_string(&property_attributes(&source, "p1"), "user", "note").as_deref(),
        Some("closed")
    );
}
#[test]
fn the_link_region_shows_missing_two_hop_anchors_and_children() {
    let source = FakeSource::new(&[
        ("p1", "One", "body"),
        ("p2", "Other", "other body"),
        ("p3", "Third", "third body"),
    ]);
    let p2 = source.summary("p2");
    let missing = |id: &str, title: &str| -> Summary {
        serde_json::from_value(json!({
            "id": id,
            "type": "page",
            "title": title,
        }))
        .expect("virtual summary")
    };
    source.set_links(
        "p1",
        Links {
            two_hop: vec![
                TwoHop {
                    via: missing("missing:Ghost", "Ghost"),
                    target: p2,
                    reason: String::new(),
                },
                TwoHop {
                    via: source.summary("p3"),
                    target: missing("missing:Fresh", "Fresh"),
                    reason: String::new(),
                },
            ],
            ..Links::default()
        },
    );
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());

    let text = visible_text();
    assert!(text.contains("Ghost"), "{text}");
    assert!(text.contains("Other"), "{text}");
    assert!(text.contains("Fresh"), "{text}");
    let ghost = find_text_node("Ghost").expect("missing anchor card");
    with_doc(|d| {
        assert_eq!(
            d.nodes[ghost].computed.color, MISSING,
            "a missing two-hop anchor uses the missing title colour"
        );
    });

    click_text_with(&mut ui, "Ghost", Modifiers::default());
    ui.update();
    let active = state.active_id().expect("active page");
    assert_ne!(active, "p1");
    let summary = state
        .summaries
        .get_untracked()
        .into_iter()
        .find(|summary| summary.id == active)
        .expect("created page summary");
    assert_eq!(summary.title, "Ghost");
}

#[test]
fn status_dot_is_hidden_while_the_window_is_not_focused() {
    let source = FakeSource::new(&[("p1", "One", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let dot = state.status_dot.get().expect("status dot node");
    assert!(with_doc(|d| d.nodes[dot].visible));

    ui.handle_event(WindowEvent::Focused(false));
    ui.update();
    assert!(
        !with_doc(|d| d.nodes[dot].visible),
        "an inactive window hides the status dot"
    );

    ui.handle_event(WindowEvent::Focused(true));
    ui.update();
    assert!(with_doc(|d| d.nodes[dot].visible));
}

#[test]
fn hiding_the_tab_bar_reclaims_the_top_scroll_space() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let scroll = buffer_of(&state, "p1").scroll;
    let top = |scroll: NodeRef| {
        with_doc(|d| {
            d.window_rect(scroll.get().expect("scroll container"))
                .expect("scroll laid out")
                .y
        })
    };
    assert_eq!(
        top(scroll),
        0,
        "with one tab the hidden tab bar leaves no top reservation"
    );

    state.open("p2", "Two", "page", true);
    ui.update();
    assert_eq!(
        top(scroll),
        Scale(100).px(TOP_BAR_HEIGHT),
        "multiple tabs restore the tab bar reservation"
    );
}

#[test]
fn palette_offers_new_window_and_detach_tab_commands() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();

    state.open_palette();
    state.set_palette_query("新しいウィンドウ");
    state.refresh_palette();
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .any(|item| item.title == "新しいウィンドウを開く"),
        "{:?}",
        items.iter().map(|i| &i.title).collect::<Vec<_>>()
    );
    state.palette_execute_selected();
    ui.update();
    let opens = anti_webui::core::window::take_opens();
    assert_eq!(opens.len(), 1, "the palette opens a new window");
    assert!(opens[0].options.top_level);
    assert_eq!(
        state.tabs.get_untracked().len(),
        1,
        "the original keeps its tab"
    );

    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let second = FolioState::new(source, true);
    let mut ui = mount(second.clone());
    second.open("p2", "Two", "page", true);
    second.switch_tab(1);
    ui.update();
    let _ = anti_webui::core::window::take_opens();
    second.open_palette();
    second.set_palette_query("現在のタブを別ウィンドウへ");
    second.refresh_palette();
    ui.update();
    let items = second.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .any(|item| item.title == "現在のタブを別ウィンドウへ"),
        "{:?}",
        items.iter().map(|i| &i.title).collect::<Vec<_>>()
    );
    second.palette_execute_selected();
    ui.update();
    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "the palette detaches the active tab into a new window"
    );
    assert_eq!(second.tabs.get_untracked().len(), 1);
    assert_eq!(second.active_id_untracked().as_deref(), Some("p1"));
}

#[test]
fn tab_right_click_menu_detaches_that_tab_into_a_new_window() {
    let source = FakeSource::new(&[("p1", "One", "body"), ("p2", "Two", "two")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    state.open("p2", "Two", "page", true);
    ui.update();
    let _ = anti_webui::core::window::take_opens();

    let beta = find_text_node("Two").expect("background tab title");
    let rect = with_doc(|d| d.window_rect(beta).expect("tab title laid out"));
    let point = PointF::new(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    );
    click_other_button(&mut ui, point, PointerButton::Secondary);
    assert!(
        visible_text().contains("別ウィンドウへ切り出す"),
        "the tab context menu opens: {}",
        visible_text()
    );
    click_text_with(&mut ui, "別ウィンドウへ切り出す", Modifiers::default());
    ui.update();

    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "the menu detaches the tab into a new window"
    );
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    let all = state.all_tabs();
    assert_eq!(all.iter().filter(|tab| tab.id == "p2").count(), 1);
    assert!(state.tab_menu.get_untracked().is_none());
}

#[test]
fn link_right_click_menu_opens_in_a_new_window() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let _ = anti_webui::core::window::take_opens();
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("editor node");
    let rect = with_doc(|d| {
        let row = d.nodes[host].children[0];
        let text = d.nodes[row].children[0];
        d.window_rect(text).expect("line text laid out")
    });
    let mut point = PointF::new(rect.x as f32, rect.y as f32 + rect.height as f32 * 0.5);
    for step in 0..=200 {
        let candidate = PointF::new(
            rect.x as f32 + rect.width as f32 * (step as f32 / 200.0),
            rect.y as f32 + rect.height as f32 * 0.5,
        );
        if buffer
            .editor
            .offset_at(candidate)
            .is_some_and(|at| (2..5).contains(&at))
        {
            point = candidate;
            break;
        }
    }
    click_other_button(&mut ui, point, PointerButton::Secondary);
    let text = visible_text();
    assert!(text.contains("新しいウィンドウで開く"), "{text}");
    assert!(
        anti_webui::core::window::take_opens().is_empty(),
        "opening the menu does not navigate yet"
    );
    click_text_with(&mut ui, "新しいウィンドウで開く", Modifiers::default());
    ui.update();
    assert_eq!(
        anti_webui::core::window::take_opens().len(),
        1,
        "the menu item opens a new window"
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    assert_eq!(state.tabs.get_untracked().len(), 1);
    assert!(state.link_menu.get_untracked().is_none());
}

#[test]
fn folio_body_arrows_enter_adjacent_tables_and_header_up_escapes() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let entry = |source: &str, offset: usize, key: NamedKey, expected: usize, label: &str| {
        let source_object = FakeSource::new(&[("p1", "One", source)]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        buffer.editor.select(offset, offset);
        ui.update();
        press_named(&mut ui, key, Modifiers::default());
        assert_eq!(focused_buffer_cell(&buffer), Some(expected), "{label}");
        let cell = buffer.cells.borrow()[expected].get().expect("cell");
        with_doc(|document| match &document.nodes[cell].kind {
            NodeKind::Edit(edit) => assert_eq!((edit.anchor, edit.focus), (0, 0), "{label}"),
            _ => panic!("cell is an edit"),
        });
        assert_eq!(buffer.text.get_untracked(), source, "source stays intact");
    };

    let above = format!("前の行\n{table}");
    entry(&above, "前の行".len(), NamedKey::ArrowDown, 0, "text above");
    let above_empty = format!("前の行\n\n{table}");
    entry(
        &above_empty,
        "前の行\n".len(),
        NamedKey::ArrowDown,
        0,
        "empty line above",
    );
    let below = format!("{table}次の行\n");
    entry(&below, table.len(), NamedKey::ArrowUp, 2, "text below");
    let below_empty = format!("{table}\n次の行\n");
    entry(
        &below_empty,
        table.len(),
        NamedKey::ArrowUp,
        2,
        "empty line below",
    );
    entry(table, table.len(), NamedKey::ArrowUp, 2, "trailing newline");

    let header_up = |source: &str, expected_offset: usize, label: &str| {
        let source_object = FakeSource::new(&[("p1", "One", source)]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        let cell = buffer.cells.borrow()[0].get().expect("header cell");
        click_node(&mut ui, cell);
        press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(focused_node(), buffer.host.get(), "{label}");
        assert_eq!(
            buffer.editor.with(|edit| (edit.anchor, edit.focus)),
            Some((expected_offset, expected_offset)),
            "{label}"
        );
        assert_eq!(buffer.text.get_untracked(), source, "{label}");
    };
    header_up(&above, "前の行".len(), "header up to text");
    header_up(&above_empty, "前の行\n".len(), "header up to an empty line");
}

#[test]
fn folio_body_arrows_enter_adjacent_tables_all_neighbor_kinds() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let table2 = "| C | D |\n| --- | --- |\n| c | d |\n";
    let long = "長い行のテキスト".repeat(40);

    let check = |label: &str,
                 source: &str,
                 offset: usize,
                 key: NamedKey,
                 expect_enter: bool,
                 expect_text: &str| {
        let source_object = FakeSource::new(&[("p1", "One", source)]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount_at_scale(state.clone(), Scale(120));
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        buffer.editor.select(offset, offset);
        ui.update();
        press_named(&mut ui, key, Modifiers::default());
        let entered = focused_node() != buffer.host.get();
        assert_eq!(entered, expect_enter, "{label}: entered={entered}");
        if expect_enter {
            let text = focused_node().and_then(|id| {
                with_doc(|document| match &document.nodes[id].kind {
                    NodeKind::Edit(edit) => Some(edit.text.clone()),
                    _ => None,
                })
            });
            assert_eq!(text.as_deref(), Some(expect_text), "{label}");
        }
        assert_eq!(buffer.text.get_untracked(), source, "{label}");
    };

    let above = format!("前の行\n{table}");
    check(
        "normal above",
        &above,
        "前の行".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_empty = format!("前の行\n\n{table}");
    check(
        "empty above",
        &above_empty,
        "前の行\n".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_two_empty = format!("前の行\n\n\n{table}");
    check(
        "two empty above",
        &above_two_empty,
        "前の行\n\n".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_wrapped = format!("{long}\n{table}");
    check(
        "wrapped above end",
        &above_wrapped,
        long.len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    check(
        "wrapped above start",
        &above_wrapped,
        0,
        NamedKey::ArrowDown,
        false,
        "",
    );
    let above_heading = format!("# 見出し\n{table}");
    check(
        "heading above",
        &above_heading,
        "# 見出し".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_bullet = format!("- 項目\n{table}");
    check(
        "bullet above",
        &above_bullet,
        "- 項目".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_task = format!("- [ ] タスク\n{table}");
    check(
        "task above",
        &above_task,
        "- [ ] タスク".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_link = format!("[[Folio]]\n{table}");
    check(
        "link above",
        &above_link,
        "[[Folio]]".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
    let above_decor = format!("**太字** `コード` {long}\n{table}");
    check(
        "decorated wrapped above end",
        &above_decor,
        "**太字** `コード` ".len() + long.len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );

    let below = format!("{table}次の行\n");
    check(
        "normal below",
        &below,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_empty = format!("{table}\n次の行\n");
    check(
        "empty below",
        &below_empty,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_wrapped = format!("{table}{long}\n");
    check(
        "wrapped below start",
        &below_wrapped,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    check(
        "wrapped below first line middle",
        &below_wrapped,
        table.len() + 5,
        NamedKey::ArrowUp,
        true,
        "a",
    );
    check(
        "wrapped below last line",
        &below_wrapped,
        below_wrapped.len() - 1,
        NamedKey::ArrowUp,
        false,
        "",
    );
    let below_heading = format!("{table}# 見出し\n");
    check(
        "heading below",
        &below_heading,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_bullet = format!("{table}- 項目\n");
    check(
        "bullet below",
        &below_bullet,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_task = format!("{table}- [ ] タスク\n");
    check(
        "task below",
        &below_task,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_link = format!("{table}[[Folio]]\n");
    check(
        "link below",
        &below_link,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let below_decor = format!("{table}**太字** `コード` {long}\n");
    check(
        "decorated wrapped below start",
        &below_decor,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );

    let between = format!("{table}\n{table2}");
    check(
        "blank between tables down",
        &between,
        table.len(),
        NamedKey::ArrowDown,
        true,
        "C",
    );
    check(
        "blank between tables up",
        &between,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let between_two = format!("{table}\n\n{table2}");
    check(
        "two blanks between tables down",
        &between_two,
        table.len() + 1,
        NamedKey::ArrowDown,
        true,
        "C",
    );

    // A saved trailing newline after the table is an empty line right
    // below it; the line after that blank is no longer adjacent.
    let trailing_blank = format!("{table}\n");
    check(
        "saved trailing blank line",
        &trailing_blank,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    check(
        "after the saved trailing blank line",
        &trailing_blank,
        trailing_blank.len(),
        NamedKey::ArrowUp,
        false,
        "",
    );
    let no_final_newline_below = format!("{table}次の行");
    check(
        "below line without trailing newline",
        &no_final_newline_below,
        table.len(),
        NamedKey::ArrowUp,
        true,
        "a",
    );
    let no_final_newline_above = format!("前の行\n{}", table.trim_end_matches('\n'));
    check(
        "above line into a table without final newline",
        &no_final_newline_above,
        "前の行".len(),
        NamedKey::ArrowDown,
        true,
        "A",
    );
}

#[test]
fn folio_body_arrow_table_entry_survives_interactions_and_folds() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let table2 = "| C | D |\n| --- | --- |\n| c | d |\n";
    let filler = (0..60)
        .map(|i| format!("段落{i}の本文"))
        .collect::<Vec<_>>()
        .join("\n\n");

    // Off-screen table below the caret line.
    let above = format!("{filler}\n\n前の行\n{table}");
    let source_object = FakeSource::new(&[("p1", "One", above.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = above.find("前の行").expect("line") + "前の行".len();
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    let focused = focused_node();
    assert_ne!(
        focused,
        buffer.host.get(),
        "down from a line above an off-screen table enters it"
    );

    // Off-screen table above the caret line.
    let below = format!("{table}次の行\n\n{filler}");
    let source_object = FakeSource::new(&[("p1", "One", below.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let end = below.len();
    buffer.editor.select(end, end);
    ui.update();
    ui.update();
    let offset = below.find("次の行").expect("line");
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    let focused = focused_node();
    assert_ne!(
        focused,
        buffer.host.get(),
        "up from a line below an off-screen table enters it"
    );

    // Leaving one table into the line between two tables, then entering
    // the other.
    let between = format!("{table}あいだ\n{table2}");
    let source_object = FakeSource::new(&[("p1", "One", between.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = between.find("あいだ").expect("line between tables");
    buffer.editor.select(offset, offset);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "up from the line between tables enters the first table"
    );
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "down from the last table row leaves to the body line"
    );
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "down from the line between tables enters the second table"
    );

    // Clicking the line above a table and pressing down.
    let above_click = format!("前の行\n{table}");
    let source_object = FakeSource::new(&[("p1", "One", above_click.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    let host = buffer.host.get().expect("host");
    let row = with_doc(|document| {
        document
            .window_rect(document.nodes[host].children[0])
            .expect("body row")
    });
    click_point(
        &mut ui,
        PointF::new(row.x as f32 + 30.0, row.y as f32 + row.height as f32 * 0.5),
    );
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_ne!(
        focused_node(),
        Some(host),
        "down right after clicking the line above enters the table"
    );

    // Switching to a background tab that has a table, then entering it
    // from the line above immediately.
    let body = format!("前の行\n{table}");
    let source = FakeSource::new(&[("p2", "Two", "two body"), ("p1", "One", body.as_str())]);
    let state = FolioState::new(source, false);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    state.open("p1", "One", "page", true);
    ui.update();
    for _ in 0..3 {
        ui.update();
    }
    state.switch_tab(1);
    ui.update();
    let buffer = buffer_of(&state, "p1");
    assert_eq!(
        focused_node(),
        buffer.host.get(),
        "switching to a page focuses its editor"
    );
    let offset = body.find("前の行").expect("line") + "前の行".len();
    buffer.editor.select(offset, offset);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "down right after switching to the table's tab enters the table"
    );

    // A folded list directly above the table (its children are hidden).
    let folded_above = format!("- 親\n  - 子1\n  - 子2\n{table}");
    let source_object = FakeSource::new(&[("p1", "One", folded_above.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let folded = state.tabs.get_untracked()[0].folded;
    folded.set(vec![0]);
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = "- 親".len();
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "down from a folded list directly above the table enters the table"
    );
}

#[test]
fn folio_body_arrow_table_entry_follows_visual_line_edges() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let long = "長い行のテキスト".repeat(12);
    let decorated = format!("**太字** `コード` [[Folio]] {long}");
    let boundaries = |text: &str| -> Vec<usize> {
        text.char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect()
    };

    // Wrapped line above: entry is a suffix of the offsets on the line.
    for (label, line) in [
        ("plain above", long.as_str()),
        ("decorated above", decorated.as_str()),
    ] {
        let source = format!("{line}\n{table}");
        let source_object = FakeSource::new(&[("p1", "One", source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount_at_scale(state.clone(), Scale(120));
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        let mut entered = Vec::new();
        for offset in boundaries(line) {
            buffer.editor.select(offset, offset);
            ui.update();
            press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
            let did = focused_node() != buffer.host.get();
            if did {
                // Leave the cell again so the next iteration starts in the body.
                press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
            }
            entered.push((offset, did));
        }
        let first = entered
            .iter()
            .position(|(_, did)| *did)
            .unwrap_or(entered.len());
        for (offset, did) in &entered[first..] {
            assert!(
                *did,
                "{label}: offset {offset} on the last visual line must enter (first={first})"
            );
        }
        assert!(
            entered.last().is_some_and(|(_, did)| *did),
            "{label}: the line end enters the table"
        );
    }

    // Wrapped line below: entry is a prefix of the offsets on the line.
    for (label, line) in [
        ("plain below", long.as_str()),
        ("decorated below", decorated.as_str()),
    ] {
        let source = format!("{table}{line}\n");
        let source_object = FakeSource::new(&[("p1", "One", source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount_at_scale(state.clone(), Scale(120));
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        let mut entered = Vec::new();
        for offset in boundaries(line) {
            let at = table.len() + offset;
            buffer.editor.select(at, at);
            ui.update();
            press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
            let did = focused_node() != buffer.host.get();
            if did {
                press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
            }
            entered.push((offset, did));
        }
        let first_false = entered
            .iter()
            .position(|(_, did)| !*did)
            .unwrap_or(entered.len());
        for (offset, did) in &entered[..first_false] {
            assert!(
                *did,
                "{label}: offset {offset} on the first visual line must enter"
            );
        }
        assert!(
            entered.first().is_some_and(|(_, did)| *did),
            "{label}: the line start enters the table"
        );
    }

    // Multi-line paragraph boundary.
    let para_above = format!("一行目\n二行目\n{table}");
    let source_object = FakeSource::new(&[("p1", "One", para_above.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let second = "一行目\n".len() + "二行目".len();
    buffer.editor.select(second, second);
    ui.update();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "paragraph last line enters"
    );

    let para_below = format!("{table}一行目\n二行目\n");
    let source_object = FakeSource::new(&[("p1", "One", para_below.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    buffer.editor.select(table.len(), table.len());
    ui.update();
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_ne!(
        focused_node(),
        buffer.host.get(),
        "paragraph first line enters"
    );

    // Blockquote and indented bullet adjacency.
    for (label, above, below) in [
        (
            "quote",
            format!("> 引用\n{table}").as_str(),
            format!("{table}> 引用\n"),
        ),
        (
            "indented bullet",
            format!("  - 項目\n{table}").as_str(),
            format!("{table}  - 項目\n"),
        ),
    ] {
        let above_source = above.to_owned();
        let source_object = FakeSource::new(&[("p1", "One", above_source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount_at_scale(state.clone(), Scale(120));
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        let end = above_source.find('\n').expect("line end");
        buffer.editor.select(end, end);
        ui.update();
        press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_ne!(focused_node(), buffer.host.get(), "{label} above enters");

        let below_source = below.to_owned();
        let source_object = FakeSource::new(&[("p1", "One", below_source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount_at_scale(state.clone(), Scale(120));
        let buffer = buffer_of(&state, "p1");
        buffer.host.focus();
        buffer.editor.select(table.len(), table.len());
        ui.update();
        press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_ne!(focused_node(), buffer.host.get(), "{label} below enters");
    }
}

#[test]
fn folio_body_arrow_table_entry_reveals_offscreen_table() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let filler = (0..80)
        .map(|i| format!("段落{i}の本文"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let source = format!("前の行\n{table}{filler}");
    let source_object = FakeSource::new(&[("p1", "One", source.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let offset = "前の行".len();
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    let table_live_before: Vec<bool> = buffer
        .cells
        .borrow()
        .iter()
        .map(|reference| reference.get().is_some())
        .collect();
    // Scroll the page far enough that both the caret line and the table
    // are out of view.
    let page_scroll = with_doc(|document| {
        let host = buffer.host.get().expect("host");
        let mut current = document.nodes[host].parent;
        while let Some(id) = current {
            if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                return Some(id);
            }
            current = document.nodes[id].parent;
        }
        None
    })
    .expect("page scroll");
    with_doc(|document| {
        let node = &document.nodes[page_scroll];
        let max = node.content_size.height - node.padding_abs().height;
        document.nodes[page_scroll].scroll.y = max;
    });
    ui.update();
    ui.update();
    let table_live_after: Vec<bool> = buffer
        .cells
        .borrow()
        .iter()
        .map(|reference| reference.get().is_some())
        .collect();
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    ui.update();
    let focused = focused_node();
    assert_ne!(
        focused,
        buffer.host.get(),
        "down from the line above the table enters it even after the page moved away (live before={table_live_before:?} after={table_live_after:?})"
    );
    assert!(
        with_doc(|document| {
            focused.is_some_and(|id| {
                document
                    .get(id)
                    .is_some_and(|node| matches!(node.kind, NodeKind::Edit(_)))
            })
        }),
        "the entered cell is a live edit node, not a stale reference (live before={table_live_before:?} after={table_live_after:?})"
    );
    let live = buffer
        .cells
        .borrow()
        .iter()
        .filter_map(|reference| reference.get())
        .filter(|&id| with_doc(|document| document.get(id).is_some()))
        .count();
    assert!(live > 0, "the table cells were rebuilt into view");

    // The same from below a tall table whose last row is the target.
    let tall = format!(
        "| A | B |\n| --- | --- |\n{}",
        (0..30)
            .map(|i| format!("| row{i} | value{i} |"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    );
    let below = format!("{tall}次の行\n\n{filler}");
    let source_object = FakeSource::new(&[("p1", "One", below.as_str())]);
    let state = FolioState::new(source_object, true);
    let mut ui = mount_at_scale(state.clone(), Scale(120));
    let buffer = buffer_of(&state, "p1");
    buffer.host.focus();
    let end = below.len();
    buffer.editor.select(end, end);
    ui.update();
    ui.update();
    let offset = below.find("次の行").expect("line below the table");
    buffer.editor.select(offset, offset);
    ui.update();
    ui.update();
    let page_scroll = with_doc(|document| {
        let host = buffer.host.get().expect("host");
        let mut current = document.nodes[host].parent;
        while let Some(id) = current {
            if document.nodes[id].computed.overflow_y == Overflow::Scroll {
                return Some(id);
            }
            current = document.nodes[id].parent;
        }
        None
    })
    .expect("page scroll");
    with_doc(|document| {
        let node = &document.nodes[page_scroll];
        let max = node.content_size.height - node.padding_abs().height;
        document.nodes[page_scroll].scroll.y = max;
    });
    ui.update();
    ui.update();
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    for _ in 0..3 {
        ui.update();
    }
    let focused = focused_node().expect("entered cell");
    assert_ne!(
        Some(focused),
        buffer.host.get(),
        "up from the line below a tall table enters its last row"
    );
    let (text, visible) = with_doc(|document| {
        let text = match &document.nodes[focused].kind {
            NodeKind::Edit(edit) => edit.text.clone(),
            _ => panic!("the focused node is a table cell edit"),
        };
        let rect = document.window_rect(focused).expect("cell laid out");
        let window = RectI::new(0, 0, 1280, 900);
        (text, !rect.intersect(&window).is_empty())
    });
    assert_eq!(text, "row29", "the last row's first cell is focused");
    assert!(visible, "focusing the off-screen cell scrolls it into view");
}

#[test]
fn folio_clicking_a_body_line_after_a_cell_draft_commit_keeps_arrow_entry() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let cases = [
        (
            "text above",
            format!("前の行\n{table}"),
            0usize,
            NamedKey::ArrowDown,
            0usize,
        ),
        (
            "empty above",
            format!("前の行\n\n{table}"),
            1,
            NamedKey::ArrowDown,
            0,
        ),
        (
            "text below",
            format!("{table}後の行\n"),
            1,
            NamedKey::ArrowUp,
            2,
        ),
        (
            "empty below",
            format!("{table}\n後の行\n"),
            1,
            NamedKey::ArrowUp,
            2,
        ),
    ];
    for (label, source, body_row, key, expected) in cases {
        let source_object = FakeSource::new(&[("p1", "One", source.as_str())]);
        let state = FolioState::new(source_object, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        let cell = buffer.cells.borrow()[2].get().expect("body cell");
        click_node(&mut ui, cell);
        type_text(&mut ui, "!");
        let host = buffer.host.get().expect("editor host");
        let row = with_doc(|document| {
            document
                .window_rect(document.nodes[host].children[body_row])
                .expect("body row")
        });
        click_point(
            &mut ui,
            PointF::new(row.x as f32 + 40.0, row.y as f32 + row.height as f32 * 0.5),
        );
        press_named(&mut ui, key, Modifiers::default());
        assert_eq!(
            focused_buffer_cell(&buffer),
            Some(expected),
            "{label}: clicking the adjacent line keeps the caret on that line"
        );
        assert!(
            buffer.text.get_untracked().contains("| a! | b |"),
            "{label}: cell draft was committed"
        );
    }
}

#[test]
fn folio_table_entry_and_header_escape_respect_ime_preedit() {
    let table = "| A | B |\n| --- | --- |\n| a | b |\n";
    let above = format!("前の行\n{table}");
    let source = FakeSource::new(&[("p1", "One", above.as_str())]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");

    buffer.host.focus();
    buffer.editor.select("前の行".len(), "前の行".len());
    ui.update();
    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    assert_eq!(focused_node(), buffer.host.get());
    assert_eq!(focused_buffer_cell(&buffer), None);
    assert_eq!(buffer.text.get_untracked(), above);
    ime_preedit(&mut ui, None);

    let cell = buffer.cells.borrow()[0].get().expect("header cell");
    click_node(&mut ui, cell);
    ime_preedit(&mut ui, Some("にほ"));
    press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
    assert_eq!(focused_buffer_cell(&buffer), Some(0));
    assert_eq!(buffer.text.get_untracked(), above);
    ime_preedit(&mut ui, None);
}

#[test]
fn folio_leading_table_margin_commits_draft_hides_toolbar_and_autosaves() {
    let body = "| A | B |\n| --- | --- |\n| a | b |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    assert_eq!(buffer.text.get_untracked(), body);
    assert!(!buffer.dirty.get());

    let cell = buffer.cells.borrow()[2].get().expect("body cell");
    click_node(&mut ui, cell);
    type_text(&mut ui, "!");
    let host = buffer.host.get().expect("editor host");
    let rect = with_doc(|document| {
        document
            .window_rect(document.nodes[host].children[0])
            .expect("table row")
    });
    click_point(
        &mut ui,
        PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
    );

    let expected = "\n| A | B |\n| --- | --- |\n| a! | b |\n";
    assert_eq!(buffer.text.get_untracked(), expected);
    assert_eq!(
        buffer.editor.with(|edit| (edit.anchor, edit.focus)),
        Some((0, 0))
    );
    assert_eq!(focused_node(), buffer.host.get());
    assert!(
        !with_doc(|document| {
            document
                .nodes
                .values()
                .any(|node| node.visible && matches!(node.kind, NodeKind::Svg(_)))
        }),
        "the table toolbar hides after moving to the inserted leading line"
    );
    assert!(buffer.dirty.get());

    advance_ui(&mut ui, AUTOSAVE_DELAY_MS);
    assert_eq!(
        source.saves.borrow().as_slice(),
        &[("p1".to_owned(), 1, expected.to_owned())]
    );
}

#[test]
fn folio_document_start_table_has_no_leading_margin_in_source_mode() {
    let body = "| A | B |\n| --- | --- |\n| a | b |\n";
    let source = FakeSource::new(&[("p1", "One", body)]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    let cell = buffer.cells.borrow()[2].get().expect("body cell");
    click_node(&mut ui, cell);
    click_table_control(&mut ui, icons::SOURCE.ch);
    ui.update();

    let host = buffer.host.get().expect("editor host");
    let rect = with_doc(|document| {
        document
            .window_rect(document.nodes[host].children[0])
            .expect("source row")
    });
    click_point(
        &mut ui,
        PointF::new(rect.x as f32 + 80.0, rect.y as f32 + 6.0),
    );
    assert_eq!(buffer.text.get_untracked(), body);
    assert!(!buffer.text.get_untracked().starts_with('\n'));
}
#[test]
fn ctrl_shift_page_keys_reorder_tabs_and_normal_keys_switch() {
    let source = FakeSource::new(&[
        ("p1", "Alpha", "a"),
        ("p2", "Beta", "b"),
        ("p3", "Gamma", "c"),
    ]);
    let state = FolioState::new(source, true);
    state.open("p2", "Beta", "page", true);
    state.open("p3", "Gamma", "page", true);
    let mut ui = mount(state.clone());
    let ids = |state: &FolioState| {
        state
            .tabs
            .get_untracked()
            .into_iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&state), vec!["p1", "p2", "p3"]);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));

    let reorder = Modifiers::PRIMARY.with_shift();
    press_named(&mut ui, NamedKey::PageDown, reorder);
    assert_eq!(ids(&state), vec!["p2", "p1", "p3"]);
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p1"),
        "the moved tab stays active"
    );
    assert_eq!(state.active_index(), 1);

    press_named(&mut ui, NamedKey::PageUp, reorder);
    assert_eq!(ids(&state), vec!["p1", "p2", "p3"]);
    assert_eq!(state.active_index(), 0);
    press_named(&mut ui, NamedKey::PageUp, reorder);
    assert_eq!(
        ids(&state),
        vec!["p1", "p2", "p3"],
        "the first tab cannot move left"
    );

    press_named(&mut ui, NamedKey::PageDown, reorder);
    press_named(&mut ui, NamedKey::PageDown, reorder);
    assert_eq!(ids(&state), vec!["p2", "p3", "p1"]);
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
    press_named(&mut ui, NamedKey::PageDown, reorder);
    assert_eq!(
        ids(&state),
        vec!["p2", "p3", "p1"],
        "the last tab cannot move right"
    );

    state.switch_tab(0);
    press_named(&mut ui, NamedKey::PageDown, Modifiers::PRIMARY);
    assert_eq!(
        state.active_index(),
        1,
        "Ctrl+PageDown selects the next tab"
    );
    press_named(&mut ui, NamedKey::PageUp, Modifiers::PRIMARY);
    assert_eq!(
        state.active_index(),
        0,
        "Ctrl+PageUp selects the previous tab"
    );
    press_named(&mut ui, NamedKey::Tab, Modifiers::PRIMARY.with_shift());
    assert_eq!(
        state.active_index(),
        2,
        "Ctrl+Shift+Tab wraps to the previous tab"
    );
}

#[test]
fn primary_shift_click_opens_a_foreground_tab_and_middle_click_a_background_tab() {
    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    click_editor_text(
        &mut ui,
        &state,
        "p1",
        0,
        "Two",
        Modifiers::PRIMARY.with_shift(),
    );
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"]
    );
    assert_eq!(
        state.active_id_untracked().as_deref(),
        Some("p2"),
        "Ctrl+Shift+click opens the new tab in the foreground"
    );

    let source = FakeSource::new(&[("p1", "One", "[[Two]]"), ("p2", "Two", "two body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    click_editor_text_with_button(
        &mut ui,
        &state,
        "p1",
        0,
        "Two",
        Modifiers::default(),
        PointerButton::Middle,
    );
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"],
        "a middle click (or three-finger tap) opens a background tab"
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
}

#[test]
fn middle_clicking_a_body_link_keeps_caret_selection_body_and_focus() {
    use anti_webui::core::platform::PlatformRequest;

    let paste_requests = |ui: &mut Ui| -> usize {
        ui.take_requests()
            .iter()
            .filter(|request| matches!(request, PlatformRequest::Paste(_)))
            .count()
    };

    // Unfocused editor: a middle click must not steal focus, move the
    // caret or paste, but still opens the target in a background tab.
    let source = FakeSource::new(&[
        ("p1", "One", "intro [[Two]] tail"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.editor.select(1, 3);
    state.root.focus();
    ui.update();
    assert_eq!(focused_node(), state.root.get());
    let selection_before = p1.editor.with(|editor| (editor.anchor, editor.focus));
    let body_before = p1.text.get_untracked();
    let _ = ui.take_requests();
    let point = editor_text_point(&state, "p1", 0, "Two");
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.update();
    assert_eq!(
        p1.editor.with(|editor| (editor.anchor, editor.focus)),
        selection_before,
        "pointer_down keeps the selection"
    );
    assert_eq!(p1.text.get_untracked(), body_before);
    assert_eq!(focused_node(), state.root.get());
    assert_eq!(paste_requests(&mut ui), 0, "a middle press must not paste");
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 5,
    });
    ui.update();
    assert_eq!(
        p1.editor.with(|editor| (editor.anchor, editor.focus)),
        selection_before
    );
    assert_eq!(p1.text.get_untracked(), body_before);
    assert_eq!(focused_node(), state.root.get());
    assert_eq!(paste_requests(&mut ui), 0, "pointer_up must not paste");
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"],
        "the link opens in a background tab"
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));

    // Focused editor: selection, body and focus are also untouched.
    let source = FakeSource::new(&[
        ("p1", "One", "intro [[Two]] tail"),
        ("p2", "Two", "two body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.editor.select(1, 3);
    p1.host.focus();
    ui.update();
    assert_eq!(focused_node(), p1.host.get());
    let selection_before = p1.editor.with(|editor| (editor.anchor, editor.focus));
    let body_before = p1.text.get_untracked();
    let _ = ui.take_requests();
    let point = editor_text_point(&state, "p1", 0, "Two");
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.update();
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 5,
    });
    ui.update();
    assert_eq!(
        p1.editor.with(|editor| (editor.anchor, editor.focus)),
        selection_before
    );
    assert_eq!(p1.text.get_untracked(), body_before);
    assert_eq!(focused_node(), p1.host.get());
    assert_eq!(paste_requests(&mut ui), 0);
    assert_eq!(
        state
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"]
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
}

#[test]
fn middle_clicking_a_link_inside_an_embed_keeps_its_caret_and_focus_and_opens_a_background_tab() {
    use anti_webui::core::platform::PlatformRequest;

    let source = FakeSource::new(&[
        ("p1", "One", "intro\n\n![[id:p2]]\n"),
        ("p2", "Two", "[[Three]]"),
        ("p3", "Three", "three body"),
    ]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    let p2 = buffer_of(&state, "p2");
    let view = embed_view_of(&p2);
    view.editor.select(0, 0);
    ui.update();
    assert_eq!(focused_node(), p1.host.get());
    let selection_before = view.editor.with(|editor| (editor.anchor, editor.focus));
    let body_before = p2.text.get_untracked();
    let text_node = with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text.contains("Three")
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
    .expect("the embedded link line is drawn");
    let rect = with_doc(|document| {
        document
            .window_rect(text_node)
            .expect("embedded link line laid out")
    });
    let point = PointF::new(
        rect.x as f32 + 2.0,
        rect.y as f32 + rect.height as f32 * 0.5,
    );
    let _ = ui.take_requests();
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: true,
        modifiers: Modifiers::default(),
        time: 0,
    });
    ui.update();
    ui.handle_event(WindowEvent::PointerButton {
        position: point,
        button: PointerButton::Middle,
        pressed: false,
        modifiers: Modifiers::default(),
        time: 5,
    });
    ui.update();
    assert_eq!(
        view.editor.with(|editor| (editor.anchor, editor.focus)),
        selection_before,
        "the embedded editor caret and selection stay as they were"
    );
    assert_eq!(p2.text.get_untracked(), body_before);
    assert_eq!(focused_node(), p1.host.get(), "the host editor keeps focus");
    assert!(
        !ui.take_requests()
            .iter()
            .any(|request| matches!(request, PlatformRequest::Paste(_))),
        "a middle click on an embedded link must not paste"
    );
    assert!(
        state.tabs.get_untracked().iter().any(|tab| tab.id == "p3"),
        "the embedded link opens in a background tab"
    );
    assert_eq!(state.active_id_untracked().as_deref(), Some("p1"));
}

#[test]
fn shift_click_sends_the_page_to_the_mru_other_window() {
    let source = FakeSource::new(&[
        ("p1", "One", "[[Two]]"),
        ("p2", "Two", "two body"),
        ("p3", "Three", "three body"),
    ]);
    let state1 = FolioState::new(source, true);
    let mut ui1 = mount(state1.clone());
    let state2 = state1.window_opening("p3", "Three", "page");
    let mut ui2 = mount(state2.clone());
    focus_window(&mut ui2, false);
    focus_window(&mut ui1, false);
    focus_window(&mut ui1, true);
    let _ = anti_webui::core::window::take_opens();

    click_editor_text(
        &mut ui1,
        &state1,
        "p1",
        0,
        "Two",
        Modifiers::default().with_shift(),
    );
    assert_eq!(state1.tabs.get_untracked().len(), 1);
    assert_eq!(state1.active_id_untracked().as_deref(), Some("p1"));
    assert_eq!(state2.active_id_untracked().as_deref(), Some("p3"));
    assert!(
        state2.tabs.get_untracked().iter().any(|tab| tab.id == "p2"),
        "Shift+click adds a background tab to the other window"
    );
    assert!(
        anti_webui::core::window::take_opens().is_empty(),
        "an existing other window is reused instead of creating one"
    );
}

#[test]
fn ctrl_question_opens_the_cheat_sheet_blocks_background_and_toggles() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, "/", Modifiers::PRIMARY.with_shift());
    assert!(state.shortcuts_open.get_untracked());
    let text = visible_text();
    for expected in [
        "ショートカット",
        "パレット",
        "タブ",
        "ウィンドウ",
        "リンククリック",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }
    assert_eq!(focused_node(), state.shortcuts_overlay.get());

    // No shell shortcut or typing may pass through the modal.
    let tabs_before = state.tabs.get_untracked().len();
    shortcut_with(&mut ui, "w", Modifiers::PRIMARY);
    assert_eq!(state.tabs.get_untracked().len(), tabs_before);
    type_text(&mut ui, "X");
    shortcut_with(&mut ui, "k", Modifiers::PRIMARY);
    shortcut(&mut ui, "i");
    assert!(state.shortcuts_open.get_untracked());
    assert!(!state.palette_open.get_untracked());
    assert!(!state.info_open.get_untracked());
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "body");

    press_named(&mut ui, NamedKey::Escape, Modifiers::default());
    assert!(!state.shortcuts_open.get_untracked());
    assert_eq!(focused_node(), buffer_of(&state, "p1").host.get());

    // Ctrl+? works with either key representation and ignores repeats.
    shortcut_with(&mut ui, "?", Modifiers::PRIMARY);
    assert!(state.shortcuts_open.get_untracked());
    shortcut_with_repeat(&mut ui, "?", Modifiers::PRIMARY, true);
    assert!(state.shortcuts_open.get_untracked());
    shortcut_with(&mut ui, "?", Modifiers::PRIMARY);
    assert!(!state.shortcuts_open.get_untracked());
}

#[test]
fn palette_shortcut_command_opens_the_cheat_sheet() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "k");
    state.set_palette_query("ショートカット");
    ui.update();
    let items = state.palette_items.get_untracked();
    assert!(
        items
            .iter()
            .any(|item| matches!(item.action, PaletteAction::Shortcuts)),
        "the palette offers the shortcut list command"
    );
    press_named(&mut ui, NamedKey::Enter, Modifiers::default());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert!(state.shortcuts_open.get_untracked());
    shortcut_with(&mut ui, "?", Modifiers::PRIMARY);
    assert!(!state.shortcuts_open.get_untracked());
}

#[test]
fn ctrl_i_comma_and_question_ignore_repeat_while_toggling() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    shortcut(&mut ui, "i");
    assert!(state.info_open.get_untracked());
    shortcut_with_repeat(&mut ui, "i", Modifiers::PRIMARY, true);
    assert!(
        state.info_open.get_untracked(),
        "a repeated Ctrl+I must not close the info modal"
    );
    shortcut(&mut ui, "i");
    assert!(!state.info_open.get_untracked());

    shortcut(&mut ui, ",");
    assert!(state.settings.open.get_untracked());
    shortcut_with_repeat(&mut ui, ",", Modifiers::PRIMARY, true);
    assert!(
        state.settings.open.get_untracked(),
        "a repeated Ctrl+, must not close settings"
    );
    shortcut(&mut ui, ",");
    assert!(!state.settings.open.get_untracked());
}

#[test]
fn info_modal_inputs_trap_tab() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    {
        let mut summaries = source.summaries.borrow_mut();
        summaries[0].attributes = vec![Attribute {
            namespace: "user".to_owned(),
            key: "status".to_owned(),
            value: json!("進行中"),
            ..Default::default()
        }];
        let mut workspaces = source.workspaces.borrow_mut();
        let workspace = workspaces.get_mut("p1").expect("p1");
        workspace.info.attributes = summaries[0].attributes.clone();
        workspace.page.attributes = summaries[0].attributes.clone();
    }
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut(&mut ui, "i");
    ui.update();
    let value = find_text_node("進行中").expect("status value");
    click_node(&mut ui, value);
    ui.update();
    assert_eq!(focused_node(), state.property_edit_input.get());

    press_named(&mut ui, NamedKey::Tab, Modifiers::default());
    assert!(
        state.info_open.get_untracked(),
        "Tab keeps the information modal open"
    );
    assert_eq!(
        focused_node(),
        state.property_edit_input.get(),
        "Tab stays in the modal input instead of escaping behind it"
    );
    press_named(
        &mut ui,
        NamedKey::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(focused_node(), state.property_edit_input.get());
}

#[test]
fn palette_heading_jump_opens_another_tab_at_the_heading() {
    let body = "# Top\n\nintro\n\n## Section\n\ntext\n";
    let source = FakeSource::new(&[("p1", "Page", body)]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, "o", Modifiers::PRIMARY.with_shift());
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(&mut ui, NamedKey::Enter, Modifiers::PRIMARY.with_shift());
    ui.update();
    assert!(!state.palette_open.get_untracked());
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_index(), 1);
    assert_eq!(state.tabs.get_untracked()[1].id, "p1");
    let expected = line_start_offset(body, 5);
    let (_, _, view) = state.active_view().expect("active view");
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((expected, expected)),
        "the new tab lands on the chosen heading"
    );
}

#[test]
fn palette_heading_shift_enter_opens_a_background_tab_at_the_heading() {
    let body = "# Top\n\nintro\n\n## Section\n\ntext\n";
    let source = FakeSource::new(&[("p1", "Page", body)]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());
    shortcut_with(&mut ui, "o", Modifiers::PRIMARY.with_shift());
    press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
    press_named(
        &mut ui,
        NamedKey::Enter,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    ui.update();
    assert!(state.palette_open.get_untracked());
    assert_eq!(state.tabs.get_untracked().len(), 2);
    assert_eq!(state.active_index(), 0);

    state.switch_tab(1);
    ui.update();
    let expected = line_start_offset(body, 5);
    let (_, _, view) = state.active_view().expect("active view");
    assert_eq!(
        view.editor.with(|editor| editor.selection_range()),
        Some((expected, expected)),
        "activating the background tab lands on the heading"
    );
}

#[test]
fn focus_active_editor_falls_back_to_the_root_when_no_editor_is_available() {
    let source = FakeSource::new(&[("p1", "Alpha", "body")]);
    let state = FolioState::new(source, true);
    let mut ui = mount(state.clone());

    buffer_of(&state, "p1")
        .load_error
        .set(Some("failed".to_owned()));
    ui.update();
    state.root.blur();
    ui.update();
    state.focus_active_editor();
    ui.update();
    assert_eq!(
        focused_node(),
        state.root.get(),
        "a load error returns focus to the shell root"
    );

    let empty = FakeSource::new(&[]);
    let empty_state = FolioState::new(empty, true);
    let mut empty_ui = mount(empty_state.clone());
    empty_state.root.blur();
    empty_ui.update();
    empty_state.focus_active_editor();
    empty_ui.update();
    assert_eq!(
        focused_node(),
        empty_state.root.get(),
        "no active tab still reserves a focus target"
    );
}

#[test]
fn reloading_after_a_conflicted_receipt_accepts_the_current_server_revision() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    source.conflicted_accept.set(true);
    state.save_active();
    ui.update();
    assert!(p1.conflict.get_untracked().is_some());
    assert_eq!(p1.rev.get(), 1, "the draft keeps its base revision");
    assert_eq!(p1.conflict.get_untracked().unwrap().current_rev, 2);

    source.conflicted_accept.set(false);
    source.external_save("p1", "server body");
    state.reload_document("p1");
    ui.update();
    assert!(p1.conflict.get_untracked().is_none());
    assert!(!p1.dirty.get());
    assert_eq!(p1.text.get_untracked(), "server body");
    assert_eq!(p1.rev.get(), 3);
}

#[test]
fn reloading_a_conflict_at_the_current_revision_installs_a_changed_server_copy() {
    let source = FakeSource::new(&[("p1", "Alpha", "first")]);
    let state = FolioState::new(source.clone(), true);
    let p1 = buffer_of(&state, "p1");
    source.external_save("p1", "server body");
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    p1.basis_needs_check.set(true);
    state.save_active();
    assert!(p1.conflict.get_untracked().is_some());
    assert_eq!(p1.rev.get(), 2);

    state.reload_document("p1");
    assert!(p1.conflict.get_untracked().is_none());
    assert_eq!(p1.text.get_untracked(), "server body");
    assert_eq!(p1.rev.get(), 2);
}

#[test]
fn a_conflicted_receipt_does_not_dirty_a_reverted_body_or_force_it_on_title_resume() {
    let source = FakeSource::new(&[("p1", "Old", "old body")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    state.save_document("p1");
    let plan = runner.plans.borrow()[0].clone();
    // The user reverts to the committed body while the plan is in flight.
    buffer.text.set("old body".to_owned());
    buffer.restoring_text.set(true);
    state.on_buffer_change("p1", "old body");
    buffer.restoring_text.set(false);
    assert!(!buffer.dirty.get());

    source.conflicted_accept.set(true);
    source.conflicted_fields.replace(vec!["title"]);
    let receipt = source.save_plan(&plan).expect("conflicted receipt");
    runner.push(SaveEvent::Plan {
        request_id: plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    assert!(buffer.conflict.get_untracked().is_some());
    assert!(
        !buffer.dirty.get(),
        "a conflicted receipt must not dirty a body that matches the committed one"
    );
    assert_eq!(buffer.rev.get(), 1, "the base revision is kept");

    buffer.title_draft.set("New".to_owned());
    source.conflicted_accept.set(false);
    state.resume_save("p1");
    assert!(
        source.saves.borrow().is_empty(),
        "a title-only conflict must not force the body to be written"
    );
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "New".to_owned())]
    );
    assert_eq!(buffer.conflict.get_untracked(), None);
}

#[test]
fn an_async_body_overwrite_continues_the_title_retry_after_the_receipt() {
    let source = FakeSource::new(&[("p1", "Old", "old body")]);
    let runner = ManualRunner::new(true);
    let state = FolioState::new_with_runner(source.clone(), true, runner.clone());
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    buffer.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    state.save_document("p1");
    let first = runner.plans.borrow()[0].clone();
    let conflict = source.conflict_error("p1", &["body", "title"]);
    runner.push(SaveEvent::Plan {
        request_id: first.request_id.clone(),
        result: Err(conflict),
    });
    state.pump_save_events();
    assert_eq!(
        buffer.conflict.get_untracked().unwrap().fields,
        vec![ConflictField::Body, ConflictField::Title]
    );
    buffer.title_draft.set("New".to_owned());
    ui.update();

    state.resume_save("p1");
    assert_eq!(runner.bases.borrow().len(), 1);
    let check_id = runner.bases.borrow()[0].1;
    let workspace = source.workspace("p1").expect("fresh workspace");
    runner.push(SaveEvent::Basis {
        id: "p1".to_owned(),
        check_id,
        result: Box::new(Ok(workspace)),
    });
    state.pump_save_events();
    assert_eq!(runner.plans.borrow().len(), 2);
    let body_plan = runner.plans.borrow()[1].clone();
    assert!(
        source.title_updates.borrow().is_empty(),
        "the title waits for the asynchronous body receipt"
    );
    let receipt = source.save_plan(&body_plan).expect("body save accepted");
    runner.push(SaveEvent::Plan {
        request_id: body_plan.request_id.clone(),
        result: Ok(receipt),
    });
    state.pump_save_events();
    assert_eq!(buffer.conflict.get_untracked(), None);
    assert_eq!(
        source.title_updates.borrow().as_slice(),
        &[("p1".to_owned(), 2, "New".to_owned())]
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "New");
}

#[test]
fn a_title_conflict_rolls_back_the_heading_and_reload_reconciles_the_server() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.conflict_title.set(true);
    submit_title(&mut ui, &state, "p1", "New");
    assert!(buffer.conflict.get_untracked().is_some());
    assert_eq!(
        buffer.text.get_untracked(),
        "# Old\n\nbody",
        "the failed title's heading is rolled back"
    );
    assert!(buffer.dirty.get(), "the rollback is a pending local edit");
    assert_eq!(
        source.workspaces.borrow()["p1"].page.body,
        "# New\n\nbody",
        "the heading had already been saved before the title failed"
    );

    source.conflict_title.set(false);
    state.reload_document("p1");
    ui.update();
    assert_eq!(buffer.conflict.get_untracked(), None);
    assert_eq!(buffer.text.get_untracked(), "# Old\n\nbody");
    assert!(!buffer.dirty.get());
    assert_eq!(
        source.workspaces.borrow()["p1"].page.body,
        "# Old\n\nbody",
        "the reload reconciliation saves the committed heading back"
    );
    assert_eq!(state.tabs.get_untracked()[0].title, "Old");
}

#[test]
fn a_failed_title_update_restores_and_saves_the_old_heading() {
    let source = FakeSource::new(&[("p1", "Old", "# Old\n\nbody")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let buffer = buffer_of(&state, "p1");
    source.fail_title.set(true);
    submit_title(&mut ui, &state, "p1", "New");
    assert_eq!(
        buffer.title_error.get_untracked().as_deref(),
        Some("タイトルを変更できません")
    );
    assert_eq!(buffer.text.get_untracked(), "# Old\n\nbody");
    assert!(
        !buffer.dirty.get(),
        "the rollback heading was saved back to the server"
    );
    assert_eq!(source.workspaces.borrow()["p1"].page.body, "# Old\n\nbody");
    assert_eq!(source.workspaces.borrow()["p1"].page.title, "Old");
    assert!(source.title_updates.borrow().is_empty());
}

#[test]
fn stopping_retries_applies_a_deferred_subscription_change_and_advances_the_cursor() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let save_runner = ManualRunner::new(true);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_runners(
        source.clone(),
        true,
        save_runner.clone(),
        sub_runner.clone(),
    );
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "draft");
    state.save_document("p1");
    assert!(save_runner.plans.borrow().len() == 1);
    // Revert to the committed body while the plan is pending, so the buffer
    // is clean when the deferred change is applied.
    buffer.text.set("old".to_owned());
    buffer.restoring_text.set(true);
    state.on_buffer_change("p1", "old");
    buffer.restoring_text.set(false);
    assert!(!buffer.dirty.get());
    let base = fake_content(&source, "p1");
    let external = sub_variant(&base, "remote\n", "One", 2, "ext");
    push_changes(
        &sub_runner,
        2,
        vec![sub_change(&external)],
        vec![Summary::from(&external)],
    );
    state.pump_subscription_events();
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c1"),
        "the deferred change keeps the persisted cursor behind"
    );

    state.stop_retrying();
    assert_eq!(buffer.text.get_untracked(), "remote\n");
    assert_eq!(
        source
            .subscription_checkpoint("wiki")
            .map(|checkpoint| checkpoint.cursor)
            .as_deref(),
        Some("c2"),
        "cancelling the pending write applies the deferred change and advances the cursor"
    );
    assert!(state.subscription_deferred.borrow().is_empty());
}

#[test]
fn a_conflict_reload_under_ime_is_not_dropped_by_a_pre_existing_dirty_draft() {
    let source = FakeSource::new(&[("p1", "One", "old body")]);
    let state = FolioState::new(source.clone(), true);
    let mut ui = mount(state.clone());
    let p1 = buffer_of(&state, "p1");
    p1.host.focus();
    ui.update();
    assert_eq!(focused_node(), p1.host.get());
    p1.text.set("local draft".to_owned());
    state.on_buffer_change("p1", "local draft");
    assert!(p1.dirty.get());
    ime_preedit(&mut ui, Some("にほ"));
    assert!(p1.in_preedit());

    source.external_save("p1", "new body");
    p1.conflict_base_rev.set(1);
    state.reload_document("p1");
    ui.update();
    assert_eq!(
        p1.text.get_untracked(),
        "local draft",
        "the reload waits for the composition"
    );

    ime_preedit(&mut ui, None);
    advance_ui(&mut ui, PREEDIT_SETTLE_MS);
    assert_eq!(p1.text.get_untracked(), "new body");
    assert_eq!(p1.rev.get(), 2);
    assert!(!p1.dirty.get());
    assert!(p1.conflict.get_untracked().is_none());
}

#[test]
fn a_foreign_tag_or_alias_change_without_an_update_id_is_not_an_own_echo() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "mine");
    state.save_document("p1");
    assert!(!buffer.dirty.get());

    let base = fake_content(&source, "p1");
    let mut changed = sub_variant(&base, "mine", "One", 3, "ext");
    changed.update_id.clear();
    changed.tags = vec!["remote".to_owned()];
    changed.aliases = vec!["Alias".to_owned()];
    changed.format = Some("hledger".to_owned());
    changed.language = Some("ledger".to_owned());
    changed.extra.insert("future".to_owned(), json!(1));
    push_changes(
        &sub_runner,
        3,
        vec![sub_change(&changed)],
        vec![Summary::from(&changed)],
    );
    state.pump_subscription_events();
    assert_eq!(*buffer.saved_tags.borrow(), vec!["remote".to_owned()]);
    assert_eq!(*buffer.saved_aliases.borrow(), vec!["Alias".to_owned()]);
    assert_eq!(*buffer.saved_format.borrow(), Some("hledger".to_owned()));
    assert_eq!(*buffer.saved_language.borrow(), Some("ledger".to_owned()));
    assert_eq!(buffer.saved_extra.borrow().get("future"), Some(&json!(1)));
}

#[test]
fn closing_a_deleted_dirty_tab_keeps_its_draft_for_reopen() {
    let source = FakeSource::new(&[("p1", "One", "old"), ("p2", "Two", "two")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "local draft");
    push_changes(
        &sub_runner,
        2,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: true,
            content: None,
            summary: None,
            kinds: vec!["wiki".to_owned()],
        }],
        Vec::new(),
    );
    state.pump_subscription_events();
    assert!(buffer.deleted.get());
    assert!(buffer.dirty.get());

    state.open("p2", "Two", "page", true);
    let index = state.find_tab("p1").expect("p1 tab");
    state.close_tab(index);
    assert!(state.find_tab("p1").is_none());
    assert!(
        state.buffer("p1").is_some(),
        "a deleted dirty draft is retained instead of silently discarded"
    );
    assert_eq!(
        state.buffer("p1").unwrap().text.get_untracked(),
        "local draft"
    );

    state.reopen_closed_tab();
    assert!(state.find_tab("p1").is_some(), "the closed tab restores");
    assert_eq!(buffer_of(&state, "p1").text.get_untracked(), "local draft");
    assert!(buffer_of(&state, "p1").dirty.get());
}

#[test]
fn closing_a_window_keeps_a_deleted_dirty_draft() {
    let source = FakeSource::new(&[("p1", "One", "old")]);
    let sub_runner = ManualSubscriptionRunner::new();
    let state = FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
    push_started(&sub_runner, "sub", "c1", false, 1);
    state.pump_subscription_events();
    let buffer = edit_buffer(&state, "p1", "local draft");
    push_changes(
        &sub_runner,
        2,
        vec![SubscriptionChange {
            id: "p1".to_owned(),
            deleted: true,
            content: None,
            summary: None,
            kinds: vec!["wiki".to_owned()],
        }],
        Vec::new(),
    );
    state.pump_subscription_events();
    assert!(buffer.deleted.get() && buffer.dirty.get());

    assert!(state.close_window());
    assert_eq!(state.windows.borrow().len(), 0);
    assert!(
        state.buffer("p1").is_some(),
        "the deleted dirty draft stays available instead of being dropped"
    );
    assert_eq!(
        state.buffer("p1").unwrap().text.get_untracked(),
        "local draft"
    );
}
