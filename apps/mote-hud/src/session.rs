//! The data behind the HUD: credentials, the node read, the local outbox and the
//! snapshot shown before the node answers.

use crate::{notifications, wiki_copy};
use anti_webui::prelude::{SharedSignal, shared_signal};
use harmion_client::protocol::{
    Command as SaveCommand, EditToken, MAX_EDIT_TOKEN_BYTES, RequestId, SaveRequest,
    domain::ContentId, hex, search::SearchField, unhex, unhex_bytes,
};
use harmion_client::{Client, random_id};
use mote::auth::Credentials;
use mote::spool::{PendingCapture, Spool};
use mote_core::harmion_settings::ResolvedSettings;
use mote_core::settings::{
    fallback_settings, query_condition as settings_query_condition, resolve_settings_views,
};
use mote_core::{ArchiveFilter, Capture, Filter};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::Duration,
};

const SNAPSHOT_VERSION: u8 = 1;
const SNAPSHOT_FILE: &str = "hud-snapshot.json";
const REFRESH_INTERVAL: Duration = Duration::from_secs(20);
const PAGE: u32 = 32;
const MAX_CAPTURES: usize = 20_000;
const MAX_SETTINGS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    Offline,
    NoCredentials,
}

#[derive(Clone, Default)]
pub struct SearchState {
    pub query: String,
    pub ids: Vec<String>,
    pub loading: bool,
    pub failed: bool,
}

#[derive(Clone)]
pub struct Model {
    pub gallery: Option<Arc<crate::photos::Gallery>>,
    pub photo_commands: std::sync::Weak<Sender<Command>>,
    /// Newest first, archived included so filters stay local.
    pub captures: Vec<Capture>,
    pub pending: Vec<PendingCapture>,
    pub status: Status,
    pub last_sync: Option<i64>,
    pub error: Option<String>,
    /// Bumped whenever a new error is published, even if the message repeats.
    pub error_seq: u64,
    /// Local UTC microseconds of the last published error, for the detail view.
    pub error_at: Option<i64>,
    /// Consecutive publications of the same error since the last success.
    pub error_attempts: u32,
    pub from_cache: bool,
    pub wiki_pending: bool,
    pub wiki_granted: bool,
    /// Resolved `harmion-settings`; falls back to device-local midnight defaults.
    pub settings: ResolvedSettings,
    pub wiki_message: Option<String>,
    /// Bumped whenever a new Wiki message is recorded, even if the text repeats.
    pub wiki_message_seq: u64,
    pub search: SearchState,
}

impl Model {
    fn loading() -> Self {
        Self {
            gallery: None,
            photo_commands: Default::default(),
            captures: Vec::new(),
            pending: Vec::new(),
            status: Status::Connecting,
            last_sync: None,
            error: None,
            error_seq: 0,
            error_at: None,
            error_attempts: 0,
            from_cache: false,
            wiki_pending: false,
            wiki_granted: false,
            settings: fallback_settings(),
            wiki_message: None,
            wiki_message_seq: 0,
            search: SearchState::default(),
        }
    }
}

pub enum Command {
    Photo(String),
    CopyPhoto(String),
    Refresh,
    Archive(String),
    Unarchive(String),
    Pin(String, bool),
    Snooze(String, Option<i64>),
    Delete(String),
    Retry,
    WikiCopy(Vec<Capture>, time::Date),
    ResumeWikiCopy,
    Search(String),
    RefreshSettings,
}

#[derive(Clone)]
pub struct Session {
    model: SharedSignal<Arc<Model>>,
    commands: Arc<Sender<Command>>,
}

impl Session {
    #[cfg(test)]
    pub(super) fn test_session(model: Model) -> Self {
        let (commands, _receiver) = mpsc::channel();
        Self {
            model: shared_signal(Arc::new(model)),
            commands: Arc::new(commands),
        }
    }

    pub fn start(node: Option<String>) -> Self {
        let (commands, receiver) = mpsc::channel();
        let commands = Arc::new(commands);
        let model = shared_signal(Arc::new(Model {
            photo_commands: Arc::downgrade(&commands),
            ..Model::loading()
        }));
        let worker = model.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the Mote session runtime");
            runtime.block_on(async move {
                if let Some((views, saved_at)) = load_snapshot() {
                    let mut next = (*worker.get()).clone();
                    next.captures = parse_views(&views);
                    next.from_cache = true;
                    next.status = Status::Offline;
                    next.last_sync = Some(saved_at);
                    next.pending = pending_now();
                    worker.set(Arc::new(next));
                }
                announce_due(&worker);
                refresh(&worker, &node).await;
                announce_due(&worker);
                let mut resumed_wiki = resume_wiki_on_connect(&worker, &node).await;
                let mut search_query = String::new();
                loop {
                    let wait =
                        next_snooze_wait(&worker.get().captures, mote::now_micros().unwrap_or(0));
                    let mut rerun_search = false;
                    match receiver.recv_timeout(wait) {
                        Ok(Command::Search(query)) => {
                            search_query = query;
                            search_captures(&worker, &node, &search_query).await;
                        }
                        Ok(Command::RefreshSettings) => {
                            refresh_settings_only(&worker, &node).await;
                        }
                        Ok(Command::Refresh) | Err(RecvTimeoutError::Timeout) => {
                            announce_due(&worker);
                            refresh(&worker, &node).await;
                            if !resumed_wiki {
                                resumed_wiki = resume_wiki_on_connect(&worker, &node).await;
                            }
                            announce_due(&worker);
                            if !worker.get().pending.is_empty() {
                                retry_pending(&worker, &node).await;
                            }
                            rerun_search = true;
                        }
                        Ok(Command::Photo(id)) => {
                            let current = worker.get();
                            if let Some(gallery) = &current.gallery {
                                gallery.load(id).await;
                                worker.set(current);
                            }
                        }
                        Ok(Command::CopyPhoto(id)) => {
                            let current = worker.get();
                            if let Some(gallery) = &current.gallery
                                && !gallery.copy_original(&id).await
                            {
                                tracing::warn!(
                                    photo = crate::photos::safe_id(&id),
                                    stage = "copy",
                                    "cannot copy the original photo"
                                );
                            }
                        }
                        Ok(Command::Archive(id)) => {
                            mutate(&worker, &node, &id, Change::Archive).await;
                            rerun_search = true;
                        }
                        Ok(Command::Unarchive(id)) => {
                            mutate(&worker, &node, &id, Change::Unarchive).await;
                            rerun_search = true;
                        }
                        Ok(Command::Pin(id, pinned)) => {
                            mutate(&worker, &node, &id, Change::Pin(pinned)).await;
                            rerun_search = true;
                        }
                        Ok(Command::Snooze(id, until)) => {
                            mutate(&worker, &node, &id, Change::Snooze(until)).await;
                            rerun_search = true;
                        }
                        Ok(Command::Delete(id)) => {
                            delete_capture(&worker, &node, &id).await;
                            rerun_search = true;
                        }
                        Ok(Command::Retry) => {
                            retry_pending(&worker, &node).await;
                        }
                        Ok(Command::WikiCopy(captures, date)) => {
                            send_wiki(&worker, &node, Some((&captures, date)), false).await;
                        }
                        Ok(Command::ResumeWikiCopy) => {
                            send_wiki(&worker, &node, None, false).await;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    if rerun_search && !search_query.trim().is_empty() {
                        search_captures(&worker, &node, &search_query).await;
                    }
                }
            });
        });
        Self { model, commands }
    }

    pub fn model(&self) -> SharedSignal<Arc<Model>> {
        self.model.clone()
    }

    fn send_command(&self, name: &'static str, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::warn!(
                command = name,
                "cannot send the session command: the worker has stopped"
            );
        }
    }

    pub fn copy_photo(&self, id: &str) {
        self.send_command("copy_photo", Command::CopyPhoto(id.to_owned()));
    }

    pub fn refresh(&self) {
        self.send_command("refresh", Command::Refresh);
    }

    pub fn archive(&self, id: &str) {
        self.send_command("archive", Command::Archive(id.to_owned()));
    }

    pub fn unarchive(&self, id: &str) {
        self.send_command("unarchive", Command::Unarchive(id.to_owned()));
    }

    pub fn pin(&self, id: &str, pinned: bool) {
        self.send_command("pin", Command::Pin(id.to_owned(), pinned));
    }

    pub fn snooze(&self, id: &str, until: Option<i64>) {
        self.send_command("snooze", Command::Snooze(id.to_owned(), until));
    }

    pub fn delete(&self, id: &str) {
        self.send_command("delete", Command::Delete(id.to_owned()));
    }

    pub fn retry(&self) {
        self.send_command("retry", Command::Retry);
    }

    pub fn copy_to_wiki(&self, captures: Vec<Capture>, date: time::Date) {
        self.send_command("wiki_copy", Command::WikiCopy(captures, date));
    }

    pub fn resume_wiki(&self) {
        self.send_command("resume_wiki_copy", Command::ResumeWikiCopy);
    }

    pub fn search(&self, query: &str) {
        self.send_command("search", Command::Search(query.to_owned()));
    }

    pub fn refresh_settings(&self) {
        self.send_command("refresh_settings", Command::RefreshSettings);
    }
}

async fn search_capture_ids(client: &Client, query: &str) -> Result<Vec<String>, String> {
    let condition = mote_core::query_condition(&Filter {
        archive: ArchiveFilter::All,
        pinned_only: false,
    });
    let fields = [SearchField::Body];
    let mut restarted = false;
    'search: loop {
        let mut page = client
            .search(query, Some(&fields), condition.clone(), PAGE)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let mut ids = Vec::new();
        loop {
            for item in &page.items {
                ids.push(hex(&item.id.0));
                if ids.len() > MAX_CAPTURES {
                    return Err(format!("{MAX_CAPTURES} 件を超えています"));
                }
            }
            match page.next {
                Some(cursor) => match client.search_next(cursor, PAGE).await {
                    Ok(next) => page = next,
                    Err(harmion_client::Error::Api(api)) if api.status == 410 && !restarted => {
                        restarted = true;
                        continue 'search;
                    }
                    Err(error) => return Err(format!("{error:?}")),
                },
                None => return Ok(ids),
            }
        }
    }
}

async fn search_captures(model: &SharedSignal<Arc<Model>>, node: &Option<String>, query: &str) {
    let query = query.trim();
    let mut next = (*model.get()).clone();
    next.search = SearchState {
        query: query.to_owned(),
        ids: Vec::new(),
        loading: !query.is_empty(),
        failed: false,
    };
    model.set(Arc::new(next));
    if query.is_empty() {
        return;
    }
    let result = async {
        let directory = node_dir(node)?;
        let (client, _credentials) = client_and_credentials(&directory).await?;
        search_capture_ids(&client, query).await
    }
    .await;
    let mut next = (*model.get()).clone();
    next.search = match result {
        Ok(ids) => SearchState {
            query: query.to_owned(),
            ids,
            loading: false,
            failed: false,
        },
        Err(error) => {
            eprintln!("mote-hud: search: {error}");
            SearchState {
                query: query.to_owned(),
                ids: Vec::new(),
                loading: false,
                failed: true,
            }
        }
    };
    model.set(Arc::new(next));
}

async fn resume_wiki_on_connect(model: &SharedSignal<Arc<Model>>, node: &Option<String>) -> bool {
    let current = model.get();
    if current.status != Status::Connected {
        return false;
    }
    if current.wiki_pending {
        send_wiki(model, node, None, true).await;
    }
    true
}

async fn send_wiki(
    model: &SharedSignal<Arc<Model>>,
    node: &Option<String>,
    selected: Option<(&[Capture], time::Date)>,
    automatic: bool,
) {
    let result = async {
        let directory = node_dir(node)?;
        let (client, credentials) = client_and_credentials(&directory).await?;
        let settings = read_settings(&client).await;
        wiki_copy::send(
            &directory,
            &client,
            &credentials.client_id,
            selected,
            automatic,
            &settings,
        )
        .await
    }
    .await;
    refresh(model, node).await;
    let mut next = (*model.get()).clone();
    if let Ok(directory) = node_dir(node) {
        next.wiki_pending = wiki_copy::pending(&directory);
    }
    next.wiki_message = match result {
        Ok(Some(0)) => Some("Wiki に送りました".into()),
        Ok(Some(n)) => Some(format!(
            "Wiki に送りました。変更された{n}件はアーカイブしていません。"
        )),
        Ok(None) => None,
        Err(error) => Some(error),
    };
    if next.wiki_message.is_some() {
        next.wiki_message_seq = next.wiki_message_seq.wrapping_add(1);
    }
    model.set(Arc::new(next));
}

async fn delete_capture(model: &SharedSignal<Arc<Model>>, node: &Option<String>, id: &str) {
    if model.get().status != Status::Connected {
        publish_error(
            model,
            Status::Offline,
            "接続してから操作してください".into(),
        );
        return;
    }
    let Some(before) = model
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .cloned()
    else {
        return;
    };
    let mut next = (*model.get()).clone();
    next.captures.retain(|capture| capture.id != id);
    model.set(Arc::new(next));

    let result = async {
        let directory = node_dir(node)?;
        let client = client_for(&directory).await?;
        let token = edit_token(&client, id).await?;
        let request = SaveRequest {
            request_id: RequestId(random_id().map_err(|error| format!("{error:?}"))?),
            content_id: ContentId(unhex::<32>(id).map_err(|_| "invalid content ID".to_owned())?),
            command: SaveCommand::Delete { token },
        };
        let result = client
            .save(&request)
            .await
            .map_err(|error| format!("{error:?}"))?;
        if !result
            .get("saved")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err("ノードが削除を確認しませんでした".to_owned());
        }
        Ok(())
    }
    .await;

    match result {
        Ok(()) => refresh(model, node).await,
        Err(error) => {
            let mut rollback = (*model.get()).clone();
            rollback.captures.push(before);
            rollback.captures.sort_by(|left, right| {
                right
                    .created_at()
                    .cmp(&left.created_at())
                    .then_with(|| right.id.cmp(&left.id))
            });
            model.set(Arc::new(rollback));
            publish_error(model, Status::Connected, error);
        }
    }
}

async fn retry_pending(model: &SharedSignal<Arc<Model>>, node: &Option<String>) {
    let directory = match node_dir(node) {
        Ok(directory) => directory,
        Err(error) => {
            tracing::warn!(%error, stage = "node", "cannot retry pending captures");
            return;
        }
    };
    let client = match client_for(&directory).await {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, stage = "credentials", "cannot retry pending captures");
            return;
        }
    };
    let spool = match Spool::open() {
        Ok(spool) => spool,
        Err(error) => {
            tracing::warn!(
                %error,
                stage = "spool-open",
                "cannot retry pending captures"
            );
            return;
        }
    };
    let _lock = match spool.lock() {
        Ok(lock) => lock,
        Err(error) => {
            tracing::warn!(
                %error,
                stage = "spool-lock",
                "cannot retry pending captures"
            );
            return;
        }
    };
    let records = match spool.list() {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(
                %error,
                stage = "spool-list",
                "cannot retry pending captures"
            );
            return;
        }
    };
    for record in records {
        match send_pending(&client, &record).await {
            Ok(()) => {
                if let Err(error) = spool.remove(&record) {
                    tracing::warn!(
                        pending = record.short_id(),
                        %error,
                        stage = "remove",
                        "cannot remove the pending capture after sending it"
                    );
                }
            }
            Err(error) => tracing::warn!(
                pending = record.short_id(),
                stage = "send",
                %error,
                "cannot send the pending capture"
            ),
        }
    }
    refresh(model, node).await;
}

async fn send_pending(client: &Client, pending: &PendingCapture) -> Result<(), String> {
    let request = SaveRequest {
        request_id: RequestId(
            unhex::<32>(&pending.request_id).map_err(|_| "invalid request ID".to_owned())?,
        ),
        content_id: ContentId(
            unhex::<32>(&pending.content_id).map_err(|_| "invalid content ID".to_owned())?,
        ),
        command: SaveCommand::Create {
            fields: mote_core::create_fields(
                &pending.body,
                pending.created_at_micros,
                pending.reply_to.as_deref(),
            )
            .map_err(|error| error.to_string())?,
        },
    };
    let result = client
        .save(&request)
        .await
        .map_err(|error| format!("{error:?}"))?;
    if !result
        .get("saved")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err("ノードが保存を確認しませんでした".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Change {
    Archive,
    Unarchive,
    Pin(bool),
    Snooze(Option<i64>),
}

async fn mutate(model: &SharedSignal<Arc<Model>>, node: &Option<String>, id: &str, change: Change) {
    if model.get().status != Status::Connected {
        publish_error(
            model,
            Status::Offline,
            "接続してから操作してください".into(),
        );
        return;
    }
    let Some(before) = model
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .cloned()
    else {
        return;
    };
    if before.session_open && matches!(change, Change::Archive) {
        publish_error(
            model,
            Status::Connected,
            "長文の進行中はアーカイブできません".into(),
        );
        return;
    }
    if before.archived && matches!(change, Change::Snooze(_)) {
        publish_error(
            model,
            Status::Connected,
            "アーカイブ済みの Capture はスヌーズできません".into(),
        );
        return;
    }
    let mut next = (*model.get()).clone();
    if let Some(capture) = next.captures.iter_mut().find(|capture| capture.id == id) {
        match change {
            Change::Archive => {
                capture.archived = true;
                capture.archived_at_micros = Some(mote::now_micros().unwrap_or(0));
                capture.snoozed_until_micros = None;
            }
            Change::Unarchive => {
                capture.archived = false;
                capture.archived_at_micros = None;
            }
            Change::Pin(pinned) => capture.pinned = pinned,
            Change::Snooze(until) => capture.snoozed_until_micros = until,
        }
    }
    model.set(Arc::new(next));

    match save_change(node, &before, change).await {
        Ok(()) => refresh(model, node).await,
        Err(error) => {
            let mut rollback = (*model.get()).clone();
            if let Some(capture) = rollback
                .captures
                .iter_mut()
                .find(|capture| capture.id == id)
            {
                *capture = before;
            }
            rollback.error = Some(error.clone());
            model.set(Arc::new(rollback));
            publish_error(model, Status::Connected, error);
        }
    }
}

async fn save_change(
    node: &Option<String>,
    capture: &Capture,
    change: Change,
) -> Result<(), String> {
    let directory = node_dir(node)?;
    let client = client_for(&directory).await?;
    let content = ContentId(unhex::<32>(&capture.id).map_err(|_| "invalid content ID".to_owned())?);
    let view = client.get(content).await.map_err(|error| match error {
        harmion_client::Error::Timeout | harmion_client::Error::Transport => {
            "接続してから操作してください".to_owned()
        }
        _ => "最新の状態を取得できません".to_owned(),
    })?;
    // Re-check the guards on the same view that supplies the token; the list
    // may be older than the node.
    let fresh = Capture::from_view(&view).map_err(|_| "最新の状態を取得できません".to_owned())?;
    if fresh.conflicted || fresh.deletion_conflict {
        return Err("競合があるため変更できません".to_owned());
    }
    if fresh.session_open && matches!(change, Change::Archive) {
        return Err("長文の進行中はアーカイブできません".to_owned());
    }
    if fresh.archived && matches!(change, Change::Snooze(_)) {
        return Err("アーカイブ済みの Capture はスヌーズできません".to_owned());
    }
    let token = view
        .get("edit_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "編集トークンを取得できません".to_owned())?;
    let token = EditToken(
        unhex_bytes(token, MAX_EDIT_TOKEN_BYTES).map_err(|_| "invalid edit token".to_owned())?,
    );
    let fields = match change {
        Change::Archive => {
            mote_core::archive_fields(true, Some(mote::now_micros().map_err(|e| e.to_string())?))
                .map_err(|error| error.to_string())?
        }
        Change::Unarchive => {
            mote_core::archive_fields(false, None).map_err(|error| error.to_string())?
        }
        Change::Pin(pinned) => mote_core::pin_fields(pinned),
        Change::Snooze(until) => {
            mote_core::snooze_fields(until).map_err(|error| error.to_string())?
        }
    };
    let request = SaveRequest {
        request_id: RequestId(random_id().map_err(|error| format!("{error:?}"))?),
        content_id: content,
        command: SaveCommand::Edit { token, fields },
    };
    let result = client
        .save(&request)
        .await
        .map_err(|error| format!("{error:?}"))?;
    if !result
        .get("saved")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err("ノードが変更を確認しませんでした".into());
    }
    Ok(())
}

async fn client_for(directory: &Path) -> Result<Client, String> {
    client_and_credentials(directory)
        .await
        .map(|(client, _)| client)
}

/// Fetch the current edit token only when the user acts. Display reads omit
/// tokens, so the list never pins a basis the node must retain.
async fn edit_token(client: &Client, id: &str) -> Result<EditToken, String> {
    let content = ContentId(unhex::<32>(id).map_err(|_| "invalid content ID".to_owned())?);
    let view = client.get(content).await.map_err(|error| match error {
        harmion_client::Error::Timeout | harmion_client::Error::Transport => {
            "接続してから操作してください".to_owned()
        }
        _ => "最新の状態を取得できません".to_owned(),
    })?;
    let token = view
        .get("edit_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "編集トークンを取得できません".to_owned())?;
    Ok(EditToken(
        unhex_bytes(token, MAX_EDIT_TOKEN_BYTES).map_err(|_| "invalid edit token".to_owned())?,
    ))
}

async fn client_and_credentials(directory: &Path) -> Result<(Client, Credentials), String> {
    let mut credentials = Credentials::load(directory)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Mote の認証がありません".to_owned())?;
    if credentials.needs_refresh()
        && credentials.refresh_available()
        && let Err(error) = credentials.refresh(directory).await
    {
        return Err(error.to_string());
    }
    let client = Client::from_directory_with_token(directory, credentials.token())
        .map_err(|error| error.to_string())?
        .with_token_format(harmion_client::protocol::TokenFormat::V2);
    Ok((client, credentials))
}

async fn refresh(model: &SharedSignal<Arc<Model>>, node: &Option<String>) {
    let directory = match node_dir(node) {
        Ok(directory) => directory,
        Err(error) => {
            publish_error(model, Status::Offline, error);
            return;
        }
    };
    let mut credentials = match Credentials::load(&directory) {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            publish_error(
                model,
                Status::NoCredentials,
                format!(
                    "Mote の認証がありません（{}）。`mote connect` で接続してください",
                    directory.display()
                ),
            );
            return;
        }
        Err(error) => {
            publish_error(model, Status::Offline, error.to_string());
            return;
        }
    };
    if credentials.needs_refresh()
        && credentials.refresh_available()
        && let Err(error) = credentials.refresh(&directory).await
    {
        publish_error(model, Status::Offline, error.to_string());
        return;
    }
    let client = match Client::from_directory_with_token(&directory, credentials.token()) {
        Ok(client) => client.with_token_format(harmion_client::protocol::TokenFormat::V2),
        Err(error) => {
            publish_error(model, Status::Offline, error.to_string());
            return;
        }
    };
    let grants = match client.permissions().await {
        Ok(grants) => grants,
        Err(harmion_client::Error::Api(api)) if matches!(api.status, 401 | 403) => {
            publish_error(model, Status::NoCredentials, "Mote の承認が必要です".into());
            return;
        }
        Err(error) => {
            publish_error(model, Status::Offline, format!("{error:?}"));
            return;
        }
    };
    let views = match fetch_views(&client).await {
        Ok(views) => views,
        Err(error) => {
            publish_error(model, Status::Offline, error);
            return;
        }
    };
    let captures = parse_views(&views);
    let pending = pending_now();
    let previous = model.get();
    let wiki_granted = wiki_copy::can_copy(&grants);
    let settings = read_settings(&client).await;
    let next = Model {
        gallery: Some(crate::photos::Gallery::new(
            client,
            credentials.client_id,
            previous.photo_commands.clone(),
            previous.gallery.as_ref(),
        )),
        photo_commands: previous.photo_commands.clone(),
        captures,
        pending,
        status: Status::Connected,
        last_sync: Some(mote::now_micros().unwrap_or(0)),
        error: None,
        error_seq: previous.error_seq,
        error_at: None,
        error_attempts: 0,
        from_cache: false,
        wiki_pending: wiki_copy::pending(&directory),
        wiki_granted,
        settings,
        wiki_message: previous.wiki_message.clone(),
        wiki_message_seq: previous.wiki_message_seq,
        search: previous.search.clone(),
    };
    model.set(Arc::new(next));
    if let Err(error) = save_snapshot(&views) {
        tracing::warn!(%error, stage = "save", "cannot save the snapshot");
    }
}

/// Notifications are announced from the session thread, so wake it at the next
/// deadline instead of waiting for the periodic refresh. A deadline that is
/// already due announces before the refresh, so a slow node cannot delay it.
fn next_snooze_wait(captures: &[Capture], now: i64) -> Duration {
    let next = captures
        .iter()
        .filter(|capture| !capture.archived)
        .filter_map(|capture| capture.snoozed_until_micros)
        .filter(|until| *until > now)
        .min();
    next.map(|until| Duration::from_micros((until - now).max(0) as u64))
        .unwrap_or(REFRESH_INTERVAL)
        .clamp(Duration::from_millis(100), REFRESH_INTERVAL)
}

/// Notifications are per device and independent of the node write; the capture
/// still returns to the Inbox even when this does nothing.
fn announce_due(model: &SharedSignal<Arc<Model>>) {
    let now = mote::now_micros().unwrap_or(0);
    notifications::notify_due(&model.get().captures, now);
}

fn pending_now() -> Vec<PendingCapture> {
    match Spool::open().and_then(|spool| spool.list()) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(
                %error,
                stage = "spool",
                "pending captures unavailable; using an empty list"
            );
            Vec::new()
        }
    }
}

fn publish_error(model: &SharedSignal<Arc<Model>>, status: Status, error: String) {
    eprintln!("mote-hud: session: {error}");
    let mut next = (*model.get()).clone();
    next.gallery = None;
    next.status = status;
    if next.error.as_deref() == Some(error.as_str()) {
        next.error_attempts = next.error_attempts.saturating_add(1);
    } else {
        next.error_attempts = 1;
    }
    next.error = Some(error);
    next.error_seq = next.error_seq.wrapping_add(1);
    next.error_at = mote::now_micros().ok().or(next.error_at);
    next.pending = pending_now();
    model.set(Arc::new(next));
}

fn node_dir(node: &Option<String>) -> Result<PathBuf, String> {
    let spec = node
        .clone()
        .or_else(|| std::env::var("MOTE_NODE").ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "main".into());
    let path = Path::new(&spec);
    if path.is_absolute() || spec.contains('/') {
        return harmion_local::resolve_node(&spec).map_err(|error| error.to_string());
    }
    let named = harmion_local::node_root()
        .map_err(|error| error.to_string())?
        .join(&spec);
    if named.is_dir() {
        Ok(named)
    } else {
        Err(format!("node `{spec}` not found"))
    }
}

async fn fetch_views(client: &Client) -> Result<Vec<Value>, String> {
    let condition = mote_core::query_condition(&Filter {
        archive: ArchiveFilter::All,
        pinned_only: false,
    });
    let mut restarted = false;
    'pages: loop {
        let mut page = client
            .query_read_only(condition.clone(), PAGE)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let mut views = Vec::new();
        loop {
            views.extend(page.items);
            if views.len() > MAX_CAPTURES {
                return Err(format!("{MAX_CAPTURES} 件を超えています"));
            }
            match page.next {
                Some(cursor) => match client.query_next_read_only(cursor, PAGE).await {
                    Ok(next) => page = next,
                    Err(harmion_client::Error::Api(api)) if api.status == 410 && !restarted => {
                        restarted = true;
                        continue 'pages;
                    }
                    Err(error) => return Err(format!("{error:?}")),
                },
                None => return Ok(views),
            }
        }
    }
}

async fn fetch_settings(client: &Client) -> Result<ResolvedSettings, String> {
    let condition = settings_query_condition();
    let mut restarted = false;
    'pages: loop {
        let mut page = client
            .query_read_only(condition.clone(), PAGE)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let mut views = Vec::new();
        loop {
            views.extend(page.items);
            if views.len() > MAX_SETTINGS {
                return Err(format!("{MAX_SETTINGS} 件を超えています"));
            }
            match page.next {
                Some(cursor) => match client.query_next_read_only(cursor, PAGE).await {
                    Ok(next) => page = next,
                    Err(harmion_client::Error::Api(api)) if api.status == 410 && !restarted => {
                        restarted = true;
                        continue 'pages;
                    }
                    Err(error) => return Err(format!("{error:?}")),
                },
                None => return Ok(resolve_settings_views(&views)),
            }
        }
    }
}

fn settings_or_fallback(result: Result<ResolvedSettings, String>) -> ResolvedSettings {
    match result {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, stage = "read", "cannot read settings; using device defaults");
            fallback_settings()
        }
    }
}

/// Read `harmion-settings` without failing the capture refresh. An old
/// approval has no read grant for this kind and answers 403; the transfer
/// dialog then keeps device-local midnight defaults.
async fn read_settings(client: &Client) -> ResolvedSettings {
    settings_or_fallback(fetch_settings(client).await)
}

async fn refresh_settings_only(model: &SharedSignal<Arc<Model>>, node: &Option<String>) {
    let directory = match node_dir(node) {
        Ok(directory) => directory,
        Err(error) => {
            tracing::warn!(%error, stage = "node", "cannot refresh settings");
            return;
        }
    };
    let (client, _credentials) = match client_and_credentials(&directory).await {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, stage = "credentials", "cannot refresh settings");
            return;
        }
    };
    let settings = read_settings(&client).await;
    let mut next = (*model.get()).clone();
    next.settings = settings;
    model.set(Arc::new(next));
}

fn parse_views(views: &[Value]) -> Vec<Capture> {
    let mut captures: Vec<Capture> = views
        .iter()
        .filter_map(|view| Capture::from_view(view).ok())
        .collect();
    captures.sort_by(|left, right| {
        right
            .created_at()
            .cmp(&left.created_at())
            .then_with(|| right.id.cmp(&left.id))
    });
    captures
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    saved_at_micros: i64,
    views: Vec<Value>,
}

fn snapshot_path() -> Result<PathBuf, String> {
    let mut directory = mote::state_dir().map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
    }
    directory.push(SNAPSHOT_FILE);
    Ok(directory)
}

fn load_snapshot() -> Option<(Vec<Value>, i64)> {
    let path = snapshot_path().ok()?;
    let bytes = std::fs::read(&path).ok()?;
    let snapshot = serde_json::from_slice::<Snapshot>(&bytes).ok()?;
    (snapshot.version == SNAPSHOT_VERSION).then_some((snapshot.views, snapshot.saved_at_micros))
}

fn save_snapshot(views: &[Value]) -> Result<(), String> {
    let path = snapshot_path()?;
    // Edit tokens are capabilities. The snapshot is read-only until the next
    // successful query, so they never go to disk.
    let views = views
        .iter()
        .map(|view| {
            let mut view = view.clone();
            if let Some(object) = view.as_object_mut() {
                object.remove("edit_token");
            }
            view
        })
        .collect();
    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        saved_at_micros: mote::now_micros().unwrap_or(0),
        views,
    };
    let bytes = serde_json::to_vec(&snapshot)
        .map_err(|error| format!("cannot serialize the snapshot: {error}"))?;
    let temporary = path.with_extension("tmp");
    {
        use std::io::Write;
        #[cfg(unix)]
        let mut options = {
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options.mode(0o600);
            options
        };
        #[cfg(not(unix))]
        let mut options = std::fs::OpenOptions::new();
        let mut file = options
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)
            .map_err(|error| format!("cannot open {}: {error}", temporary.display()))?;
        file.write_all(&bytes)
            .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        file.sync_all()
            .map_err(|error| format!("cannot sync {}: {error}", temporary.display()))?;
    }
    std::fs::rename(&temporary, &path)
        .map_err(|error| format!("cannot replace {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forbidden_or_missing_settings_read_uses_device_defaults() {
        assert_eq!(
            settings_or_fallback(Err("HTTP 403 permission denied".into())),
            fallback_settings()
        );
        assert_eq!(
            settings_or_fallback(Err("timeout".into())),
            fallback_settings()
        );

        let configured = ResolvedSettings {
            timezone: Some("Asia/Tokyo".into()),
            day_start: Some(mote_core::harmion_settings::parse_day_start("04:00").unwrap()),
            ..ResolvedSettings::default()
        };
        assert_eq!(settings_or_fallback(Ok(configured.clone())), configured);
    }
}
