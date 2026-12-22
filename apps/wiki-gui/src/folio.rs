//! The reworked Folio Desktop shell.
//!
//! The permanent chrome is gone: a 44px top reservation holds tabs only when
//! more than one tab is open, the page lives in an 800px central column, and
//! the data access goes through [`WikiSource`] instead of the legacy shell's
//! state.
//!
//! Each open document owns a [`DocumentBuffer`] (text signal, editor handles,
//! revision, saved body, dirty flag and save state) keyed by `ContentId`.
//! Tabs only hold view metadata (title, kind and history). Every open
//! document's editor stays mounted while its tab is open and is hidden with
//! `display: none` when inactive, so undo history and editor state never leak
//! between pages. The full W-12 multi-window `ViewState` / shared
//! `DocumentBuffer` split comes later.

use super::*;
use crate::editor_proof::{
    EmbedContent, EmbedRef, EmbedResolver, EmbedState, TitleSet, editor_view, embed_cache_key,
    embeds_in, intrinsic_embed_state, title_set,
};
use crate::folio_theme::*;
use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};

const TOP_BAR_HEIGHT: f32 = 44.0;
const BODY_WIDTH: f32 = 800.0;
const BODY_PADDING: f32 = 24.0;
const AUTOSAVE_DELAY_MS: u64 = 800;
const MAX_RETRY_DELAY_MS: u64 = 8_000;

/// The view metadata for one tab. The text and its save state live in the
/// [`DocumentBuffer`] for [`FolioTab::id`].
#[derive(Clone)]
struct FolioTab {
    id: String,
    title: String,
    kind: String,
    history: Vec<String>,
    history_index: usize,
}

/// The editing state of one open `ContentId`.
///
/// The `Signal<String>` is bound to a dedicated `text_editor` node so that
/// undo history, the bound text and the save state belong to the document,
/// not to whichever tab happens to be active.
struct DocumentBuffer {
    text: Signal<String>,
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    /// Resolved embed targets, filled by the prefetch effect so the decorator
    /// never starts an RPC. Keyed by [`embed_cache_key`]; each entry carries the
    /// source revision it was read at so an edit or a deletion is noticed
    /// without asking the source on every decorate.
    embeds: Signal<BTreeMap<String, EmbedEntry>>,
    /// Titles for the depth-4 link fallback, keyed like `embeds`. Filled from
    /// the summary list (or one page read) so an id-only reference shows its
    /// title instead of `id:<hex>`.
    embed_titles: Signal<BTreeMap<String, String>>,
    saved_body: RefCell<String>,
    rev: Cell<u64>,
    dirty: Cell<bool>,
    loaded: Cell<bool>,
    load_error: Signal<Option<String>>,
    save_error: Signal<Option<String>>,
    /// Bumped on every edit. A save applies its result only when this still
    /// matches the value captured before the request, so an older response
    /// never overwrites newer edits.
    save_generation: Cell<u64>,
    /// Invalidates earlier debounce/retry timers.
    schedule_token: Cell<u64>,
    retry_delay_ms: Cell<u64>,
}

impl DocumentBuffer {
    fn new() -> Self {
        Self {
            text: signal(String::new()),
            editor: editor_ref(),
            host: node_ref(),
            cells: Rc::new(RefCell::new(Vec::new())),
            embeds: signal(BTreeMap::new()),
            embed_titles: signal(BTreeMap::new()),
            saved_body: RefCell::new(String::new()),
            rev: Cell::new(0),
            dirty: Cell::new(false),
            loaded: Cell::new(false),
            load_error: signal(None),
            save_error: signal(None),
            save_generation: Cell::new(0),
            schedule_token: Cell::new(0),
            retry_delay_ms: Cell::new(AUTOSAVE_DELAY_MS),
        }
    }
}

#[derive(Clone)]
pub(crate) struct FolioState {
    source: Rc<dyn WikiSource>,
    snapshot: bool,
    summaries: Signal<Vec<Summary>>,
    status: Signal<Source>,
    tabs: Signal<Vec<FolioTab>>,
    active: Signal<usize>,
    buffers: Rc<RefCell<BTreeMap<String, Rc<DocumentBuffer>>>>,
    /// The newest revision this session wrote for a `ContentId`. An in-app save
    /// bumps it so embeds of that page re-resolve before the next list refresh.
    embed_revs: Signal<BTreeMap<String, u64>>,
    titles: TitleSet,
    /// A failed `list` refresh. Kept separate from a document's save error.
    refresh_error: Signal<Option<String>>,
    /// A failed `create_page`. Kept separate from a document's save error.
    new_page_error: Signal<Option<String>>,
    top_hover: Signal<bool>,
    hover_generation: Rc<Cell<u64>>,
    status_dot: NodeRef,
    root: NodeRef,
    add_button: NodeRef,
    /// The active document whose editor already received focus from the
    /// focus effect. Used so tab title changes do not steal focus again.
    focused_document: Rc<RefCell<Option<String>>>,
}

impl FolioState {
    pub(crate) fn new(source: Rc<dyn WikiSource>, snapshot: bool) -> Self {
        let summaries = source.summaries();
        let titles = title_set(summaries.iter().map(|summary| summary.title.clone()));
        let state = Self {
            source,
            snapshot,
            summaries: signal(summaries),
            status: signal(Source::Empty),
            tabs: signal(Vec::new()),
            active: signal(0),
            buffers: Rc::new(RefCell::new(BTreeMap::new())),
            embed_revs: signal(BTreeMap::new()),
            titles,
            refresh_error: signal(None),
            new_page_error: signal(None),
            top_hover: signal(false),
            hover_generation: Rc::new(Cell::new(0)),
            status_dot: node_ref(),
            root: node_ref(),
            add_button: node_ref(),
            focused_document: Rc::new(RefCell::new(None)),
        };
        state.status.set(state.source.status());
        state.restore_initial();
        state
    }

    fn restore_initial(&self) {
        // Snapshot mode is deterministic: it must not depend on whatever session
        // was left behind in the user's cache.
        if !self.snapshot
            && let Some(session) = self.source.session()
        {
            let mut tabs: Vec<FolioTab> = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for saved in session.tabs {
                if !seen.insert(saved.id.clone()) {
                    continue;
                }
                let summary = self
                    .summaries
                    .get_untracked()
                    .into_iter()
                    .find(|summary| summary.id == saved.id);
                let fallback_title = summary
                    .as_ref()
                    .map(|summary| summary.title.clone())
                    .unwrap_or(saved.title);
                let fallback_kind = summary
                    .as_ref()
                    .map(|summary| summary.content_type.clone())
                    .unwrap_or(saved.kind);
                let (title, kind) = self
                    .ensure_buffer_loaded(&saved.id)
                    .unwrap_or((fallback_title, fallback_kind));
                tabs.push(FolioTab {
                    id: saved.id.clone(),
                    title,
                    kind,
                    history: vec![saved.id],
                    history_index: 0,
                });
            }
            if !tabs.is_empty() {
                let active = session.active.min(tabs.len() - 1);
                self.tabs.set(tabs);
                self.active.set(active);
                return;
            }
        }
        let first = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(Summary::is_page)
            .or_else(|| self.summaries.get_untracked().into_iter().next());
        if let Some(summary) = first {
            let (title, kind) = self
                .ensure_buffer_loaded(&summary.id)
                .unwrap_or((summary.title.clone(), summary.content_type.clone()));
            let tab = FolioTab {
                id: summary.id.clone(),
                title,
                kind,
                history: vec![summary.id],
                history_index: 0,
            };
            self.tabs.set(vec![tab]);
            self.active.set(0);
            self.persist_session();
        }
    }

    fn active_index(&self) -> usize {
        let tabs = self.tabs.get_untracked();
        self.active
            .get_untracked()
            .min(tabs.len().saturating_sub(1))
    }

    fn active_id(&self) -> Option<String> {
        let tabs = self.tabs.get();
        let active = self.active.get();
        tabs.get(active.min(tabs.len().saturating_sub(1)))
            .map(|tab| tab.id.clone())
    }

    fn active_id_untracked(&self) -> Option<String> {
        let tabs = self.tabs.get_untracked();
        tabs.get(self.active_index()).map(|tab| tab.id.clone())
    }

    fn find_tab(&self, id: &str) -> Option<usize> {
        self.tabs
            .get_untracked()
            .iter()
            .position(|tab| tab.id == id)
    }

    fn buffer(&self, id: &str) -> Option<Rc<DocumentBuffer>> {
        self.buffers.borrow().get(id).cloned()
    }

    fn buffer_for(&self, id: &str) -> Rc<DocumentBuffer> {
        let mut buffers = self.buffers.borrow_mut();
        buffers
            .entry(id.to_owned())
            .or_insert_with(|| Rc::new(DocumentBuffer::new()))
            .clone()
    }

    fn release_buffer_if_unused(&self, id: &str) {
        let in_use = self.tabs.get_untracked().iter().any(|tab| tab.id == id);
        if !in_use {
            self.buffers.borrow_mut().remove(id);
        }
    }

    fn update_tab_meta(&self, id: &str, title: &str, kind: &str) {
        let Some(index) = self.find_tab(id) else {
            return;
        };
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.title = title.to_owned();
                tab.kind = kind.to_owned();
            }
        });
    }

    /// Creates and loads the buffer for `id` if it isn't loaded yet. Returns the
    /// content title and kind on success; a load failure is recorded in the
    /// buffer's own `load_error` channel.
    fn ensure_buffer_loaded(&self, id: &str) -> Option<(String, String)> {
        let buffer = self.buffer_for(id);
        if buffer.loaded.get() && buffer.load_error.get_untracked().is_none() {
            if let Some(index) = self.find_tab(id) {
                let tabs = self.tabs.get_untracked();
                let tab = &tabs[index];
                return Some((tab.title.clone(), tab.kind.clone()));
            }
            return Some((id.to_owned(), "page".to_owned()));
        }
        match self.source.workspace(id) {
            Ok(workspace) => {
                let page = workspace.page;
                *buffer.saved_body.borrow_mut() = page.body.clone();
                buffer.rev.set(page.rev);
                buffer.dirty.set(false);
                buffer.save_error.set(None);
                buffer.load_error.set(None);
                buffer.loaded.set(true);
                // The saved body and clean flag are set first: if an editor is
                // already mounted, its on_change sees a clean buffer whose text
                // equals the saved body and does not dirty it.
                buffer.text.set(page.body.clone());
                self.update_tab_meta(id, &page.title, &page.content_type);
                self.status.set(self.source.status());
                Some((page.title, page.content_type))
            }
            Err(error) => {
                eprintln!("wiki-gui: page load failed for {id}: {error}");
                buffer.loaded.set(true);
                buffer
                    .load_error
                    .set(Some("ページを読み込めません".to_owned()));
                self.status.set(self.source.status());
                None
            }
        }
    }

    fn on_buffer_change(&self, id: &str, text: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let matches_saved = *buffer.saved_body.borrow() == text;
        if matches_saved {
            // Either the user reverted the buffer to its saved text or this is
            // the editor echoing a programmatic sync from a load/save result.
            if buffer.dirty.get() {
                buffer.dirty.set(false);
                buffer.save_error.set(None);
            }
            return;
        }
        buffer.dirty.set(true);
        buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
        let generation = buffer.save_generation.get().wrapping_add(1);
        buffer.save_generation.set(generation);
        self.schedule_save(id, AUTOSAVE_DELAY_MS);
    }

    fn schedule_save(&self, id: &str, delay_ms: u64) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let token = buffer.schedule_token.get().wrapping_add(1);
        buffer.schedule_token.set(token);
        let state = self.clone();
        let id = id.to_owned();
        set_timeout(Duration::from_millis(delay_ms), move || {
            let Some(buffer) = state.buffer(&id) else {
                return;
            };
            if buffer.schedule_token.get() != token || !buffer.dirty.get() {
                return;
            }
            state.save_document(&id);
        });
    }

    fn save_document(&self, id: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if !buffer.dirty.get() {
            return;
        }
        let body = buffer.text.get_untracked();
        let rev = buffer.rev.get();
        let generation = buffer.save_generation.get();
        if *buffer.saved_body.borrow() == body {
            buffer.dirty.set(false);
            buffer.save_error.set(None);
            return;
        }
        match self.source.save(id, rev, &body) {
            Ok(content) => {
                buffer.rev.set(content.rev);
                *buffer.saved_body.borrow_mut() = content.body.clone();
                // Embeds of this page re-resolve at the new revision, so the
                // other views of the same Content update after a save.
                self.embed_revs
                    .update(|revs| revs.insert(id.to_owned(), content.rev));
                self.update_tab_meta(id, &content.title, &content.content_type);
                buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
                if buffer.save_generation.get() == generation {
                    buffer.dirty.set(false);
                    buffer.save_error.set(None);
                    // M2: if the server normalized the body, reconcile the
                    // editor. The clean flag and saved body are already
                    // updated, so the resulting on_change is ignored.
                    if buffer.text.get_untracked() != content.body {
                        buffer.text.set(content.body);
                    }
                } else {
                    // New edits arrived while the save was in flight. Keep
                    // them and send them with the new revision.
                    buffer.dirty.set(true);
                    self.schedule_save(id, AUTOSAVE_DELAY_MS);
                }
                self.status.set(self.source.status());
            }
            Err(error) => {
                eprintln!("wiki-gui: save failed for {id}: {error}");
                buffer.save_error.set(Some("保存できません".to_owned()));
                // Dirty and the edited body stay; retry with backoff.
                let delay = buffer
                    .retry_delay_ms
                    .get()
                    .clamp(AUTOSAVE_DELAY_MS, MAX_RETRY_DELAY_MS);
                buffer
                    .retry_delay_ms
                    .set((delay.saturating_mul(2)).min(MAX_RETRY_DELAY_MS));
                self.schedule_save(id, delay);
                self.status.set(self.source.status());
            }
        }
    }

    /// Saves `id` synchronously when it is dirty. Returns whether the buffer is
    /// clean afterwards; callers that would discard the view must keep it when
    /// this returns false.
    fn flush_buffer(&self, id: &str) -> bool {
        let Some(buffer) = self.buffer(id) else {
            return true;
        };
        if buffer.dirty.get() {
            self.save_document(id);
        }
        !buffer.dirty.get()
    }

    pub(crate) fn save_active(&self) {
        if let Some(id) = self.active_id_untracked() {
            let _ = self.flush_buffer(&id);
        }
    }

    fn flush_all(&self) -> bool {
        let tabs = self.tabs.get_untracked();
        let mut all_ok = true;
        for (index, tab) in tabs.iter().enumerate() {
            if !self.flush_buffer(&tab.id) {
                all_ok = false;
                // Bring the failing buffer into view so its error is visible.
                self.active.set(index);
            }
        }
        all_ok
    }

    fn switch_tab(&self, index: usize) {
        let tabs = self.tabs.get_untracked();
        if index >= tabs.len() || index == self.active_index() {
            return;
        }
        if let Some(current) = tabs.get(self.active_index()) {
            // Best effort: on failure the buffer stays dirty and mounted.
            let _ = self.flush_buffer(&current.id);
        }
        let target_id = tabs[index].id.clone();
        let _ = self.ensure_buffer_loaded(&target_id);
        self.active.set(index);
        self.persist_session();
    }

    fn switch_to_id(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.switch_tab(index);
        }
    }

    fn close_tab(&self, index: usize) {
        let mut tabs = self.tabs.get_untracked();
        if tabs.len() <= 1 || index >= tabs.len() {
            return;
        }
        let id = tabs[index].id.clone();
        if !self.flush_buffer(&id) {
            // Keep the tab (and its buffer) so the edits are not dropped.
            return;
        }
        let active = self.active_index();
        tabs.remove(index);
        let new_active = if index < active {
            active - 1
        } else {
            active.min(tabs.len() - 1)
        };
        self.tabs.set(tabs);
        self.active.set(new_active);
        self.release_buffer_if_unused(&id);
        self.persist_session();
    }

    fn close_tab_by_id(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.close_tab(index);
        }
    }

    pub(crate) fn open_page(&self, id: &str, title: &str, kind: &str) {
        self.open(id, title, kind, false);
    }

    fn open(&self, id: &str, title: &str, kind: &str, background: bool) {
        if let Some(index) = self.find_tab(id) {
            if !background {
                self.switch_tab(index);
            }
            return;
        }
        let summary = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id);
        let fallback_title = summary
            .as_ref()
            .map(|summary| summary.title.clone())
            .unwrap_or_else(|| title.to_owned());
        let fallback_kind = summary
            .as_ref()
            .map(|summary| summary.content_type.clone())
            .unwrap_or_else(|| kind.to_owned());
        if background {
            let (title, kind) = self
                .ensure_buffer_loaded(id)
                .unwrap_or((fallback_title, fallback_kind));
            let tab = FolioTab {
                id: id.to_owned(),
                title,
                kind,
                history: vec![id.to_owned()],
                history_index: 0,
            };
            self.tabs.update(|tabs| tabs.push(tab));
            self.persist_session();
            return;
        }
        if self.tabs.get_untracked().is_empty() {
            let (title, kind) = self
                .ensure_buffer_loaded(id)
                .unwrap_or((fallback_title, fallback_kind));
            let tab = FolioTab {
                id: id.to_owned(),
                title,
                kind,
                history: vec![id.to_owned()],
                history_index: 0,
            };
            self.tabs.set(vec![tab]);
            self.active.set(0);
            self.persist_session();
            return;
        }
        let index = self.active_index();
        let current_id = self
            .tabs
            .get_untracked()
            .get(index)
            .map(|tab| tab.id.clone());
        if current_id.as_deref() == Some(id) {
            return;
        }
        if let Some(current) = current_id.as_deref()
            && !self.flush_buffer(current)
        {
            // Abort navigation rather than orphaning unsaved edits.
            return;
        }
        let (title, kind) = self
            .ensure_buffer_loaded(id)
            .unwrap_or((fallback_title, fallback_kind));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                let mut history = tab.history
                    [..=tab.history_index.min(tab.history.len().saturating_sub(1))]
                    .to_vec();
                history.push(id.to_owned());
                tab.id = id.to_owned();
                tab.title = title;
                tab.kind = kind;
                tab.history_index = history.len() - 1;
                tab.history = history;
            }
        });
        if let Some(old) = current_id {
            self.release_buffer_if_unused(&old);
        }
        self.persist_session();
    }

    fn back(&self) {
        let index = self.active_index();
        let Some(tab) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        if tab.history_index == 0 {
            return;
        }
        self.go_history(index, tab.history_index - 1);
    }

    fn forward(&self) {
        let index = self.active_index();
        let Some(tab) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        if tab.history_index + 1 >= tab.history.len() {
            return;
        }
        self.go_history(index, tab.history_index + 1);
    }

    fn go_history(&self, index: usize, position: usize) {
        let Some(tab) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        let Some(id) = tab.history.get(position).cloned() else {
            return;
        };
        if id == tab.id {
            self.tabs.update(|tabs| {
                if let Some(tab) = tabs.get_mut(index) {
                    tab.history_index = position;
                }
            });
            return;
        }
        if let Some(other) = self.find_tab(&id) {
            if other != index {
                // Keep the one-tab-per-ContentId invariant: focus the existing tab.
                self.switch_tab(other);
            }
            return;
        }
        if !self.flush_buffer(&tab.id) {
            return;
        }
        let summary = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id);
        let fallback_title = summary
            .as_ref()
            .map(|summary| summary.title.clone())
            .unwrap_or_else(|| id.clone());
        let fallback_kind = summary
            .as_ref()
            .map(|summary| summary.content_type.clone())
            .unwrap_or_else(|| "page".to_owned());
        let (title, kind) = self
            .ensure_buffer_loaded(&id)
            .unwrap_or((fallback_title, fallback_kind));
        let old_id = tab.id.clone();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.id = id.clone();
                tab.title = title;
                tab.kind = kind;
                tab.history_index = position;
            }
        });
        self.release_buffer_if_unused(&old_id);
        self.persist_session();
    }

    fn new_page(&self) {
        if let Some(active) = self.active_id_untracked() {
            // Best effort; the current tab stays open either way.
            let _ = self.flush_buffer(&active);
        }
        match self
            .source
            .create_page("無題のページ", "# 無題のページ\n\n")
        {
            Ok(content) => {
                self.new_page_error.set(None);
                let summary = Summary::from(&content);
                self.summaries.update(|items| {
                    items.retain(|item| item.id != summary.id);
                    items.insert(0, summary);
                });
                self.titles.borrow_mut().insert(content.title.clone());
                let buffer = self.buffer_for(&content.id);
                *buffer.saved_body.borrow_mut() = content.body.clone();
                buffer.rev.set(content.rev);
                buffer.dirty.set(false);
                buffer.save_error.set(None);
                buffer.load_error.set(None);
                buffer.loaded.set(true);
                buffer.text.set(content.body.clone());
                let tab = FolioTab {
                    id: content.id.clone(),
                    title: content.title.clone(),
                    kind: content.content_type.clone(),
                    history: vec![content.id.clone()],
                    history_index: 0,
                };
                let index = self.tabs.get_untracked().len();
                self.tabs.update(|tabs| tabs.push(tab));
                self.active.set(index);
                self.status.set(self.source.status());
                self.persist_session();
            }
            Err(error) => {
                eprintln!("wiki-gui: create page failed: {error}");
                self.new_page_error
                    .set(Some("新規ページを作成できません".to_owned()));
                self.status.set(self.source.status());
            }
        }
    }

    fn persist_session(&self) {
        if self.snapshot {
            return;
        }
        let tabs: Vec<SessionTab> = self
            .tabs
            .get_untracked()
            .iter()
            .map(|tab| SessionTab {
                id: tab.id.clone(),
                title: tab.title.clone(),
                kind: tab.kind.clone(),
                scroll: 0.0,
                outline: 0,
            })
            .collect();
        if tabs.is_empty() {
            return;
        }
        self.source.store_session(SessionFile {
            tabs,
            active: self.active_index(),
        });
    }

    pub(crate) fn open_title(&self, title: &str) {
        if let Some(summary) = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.title == title)
        {
            self.open_page(&summary.id, &summary.title, &summary.content_type);
        }
    }

    fn refresh_summaries(&self) {
        match self.source.refresh() {
            Ok(summaries) => {
                self.titles.borrow_mut().clear();
                self.titles
                    .borrow_mut()
                    .extend(summaries.iter().map(|summary| summary.title.clone()));
                self.summaries.set(summaries);
                for buffer in self.buffers.borrow().values() {
                    buffer.editor.redecorate();
                }
                let retry: Vec<String> = self
                    .tabs
                    .get_untracked()
                    .into_iter()
                    .filter(|tab| {
                        self.buffer(&tab.id)
                            .is_some_and(|buffer| buffer.load_error.get_untracked().is_some())
                    })
                    .map(|tab| tab.id)
                    .collect();
                for id in retry {
                    let _ = self.ensure_buffer_loaded(&id);
                }
                self.refresh_error.set(None);
                self.status.set(self.source.status());
            }
            Err(error) => {
                eprintln!("wiki-gui: refresh failed: {error}");
                // Refresh failures use their own channel and never look like a
                // document save failure.
                self.refresh_error.set(Some("更新できません".to_owned()));
                self.status.set(self.source.status());
            }
        }
    }
}

pub(crate) fn layout(state: &FolioState) -> Div {
    let (sans, _mono) = super::fonts();
    let key_state = state.clone();
    let close_state = state.clone();
    on_close_request(move |request| {
        // Flush every dirty document before the window goes away. If any save
        // fails the window stays open and that document's error is shown.
        if !close_state.flush_all() {
            request.prevent();
        }
    });
    let root = div()
        .w_full()
        .h_full()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_col()
        .node_ref(state.root)
        .bg(BG)
        .text_color(TEXT)
        .font_family(sans.as_str())
        .on_key_down(move |event| handle_key(&key_state, event))
        .child(top_bar(state))
        .child(body_area(state))
        .child(dyn_view({
            let state = state.clone();
            move || connection_dot(&state)
        }));
    // Focus follows the active document. This is an effect rather than a
    // direct call in the switching event: a new tab's row and editor are
    // mounted by the `for_each` effect at the end of the same reactive batch.
    // Waiting on the host NodeRef also guarantees the old, hidden editor loses
    // focus before the new one is mounted.
    let focus_state = state.clone();
    effect(move || {
        let Some(id) = focus_state.active_id() else {
            return;
        };
        if focus_state.focused_document.borrow().as_deref() == Some(id.as_str()) {
            return;
        }
        let Some(buffer) = focus_state.buffer(&id) else {
            if focus_state.root.get().is_some() {
                focus_state.root.blur();
            }
            *focus_state.focused_document.borrow_mut() = None;
            return;
        };
        if buffer.load_error.get().is_some() {
            if focus_state.root.get().is_some() {
                focus_state.root.blur();
            }
            *focus_state.focused_document.borrow_mut() = None;
            return;
        }
        if buffer.host.get().is_some() {
            buffer.host.focus();
            *focus_state.focused_document.borrow_mut() = Some(id);
        } else {
            // The row is not mounted yet; clear the previous hidden editor's
            // focus and wait for the host signal to bring this effect back.
            if focus_state.root.get().is_some() {
                focus_state.root.blur();
            }
            *focus_state.focused_document.borrow_mut() = None;
        }
    });
    root
}

fn top_bar(state: &FolioState) -> Div {
    let hover_state = state.clone();
    let nav_state = state.clone();
    let nav = dyn_view(move || {
        let tabs = nav_state.tabs.get();
        let active = nav_state.active_index();
        let hover = nav_state.top_hover.get();
        let multiple = tabs.len() > 1;
        let mut row = div().flex().flex_row().items_center().gap(4.0_f32);
        if multiple || hover {
            let can_back = tabs.get(active).is_some_and(|tab| tab.history_index > 0);
            let can_forward = tabs
                .get(active)
                .is_some_and(|tab| tab.history_index + 1 < tab.history.len());
            row = row
                .child(icon_button(icons::ARROW_BACK, can_back, {
                    let state = nav_state.clone();
                    move || {
                        if can_back {
                            state.back();
                        }
                    }
                }))
                .child(icon_button(icons::ARROW_FORWARD, can_forward, {
                    let state = nav_state.clone();
                    move || {
                        if can_forward {
                            state.forward();
                        }
                    }
                }));
        }
        row
    });
    let tab_items = state.clone();
    let tabs = for_each(
        move || -> Vec<String> {
            let tabs = tab_items.tabs.get();
            if tabs.len() > 1 {
                tabs.into_iter().map(|tab| tab.id).collect()
            } else {
                Vec::new()
            }
        },
        |id: &String| id.clone(),
        {
            let state = state.clone();
            move |id: String| tab_entry(&state, &id)
        },
    );
    let add_state = state.clone();
    let add = dyn_view(move || {
        if add_state.tabs.get().len() > 1 {
            icon_button(icons::ADD, true, {
                let state = add_state.clone();
                move || state.new_page()
            })
            .node_ref(add_state.add_button)
            .into_view()
        } else {
            div().into_view()
        }
    });
    let notice_state = state.clone();
    let notices = dyn_view(move || {
        let refresh = notice_state.refresh_error.get();
        let create = notice_state.new_page_error.get();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(8.0_f32)
            .mr(20.0_f32);
        if let Some(message) = refresh {
            row = row.child(
                text(message)
                    .font_family(sans())
                    .text_size(12.0_f32)
                    .text_color(DANGER),
            );
        }
        if let Some(message) = create {
            row = row.child(
                text(message)
                    .font_family(sans())
                    .text_size(12.0_f32)
                    .text_color(DANGER),
            );
        }
        row
    });
    div()
        .h(TOP_BAR_HEIGHT)
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .px(12.0_f32)
        .gap(4.0_f32)
        .on_hover(move |inside| hover_changed(&hover_state, inside))
        .child(nav)
        .child(tabs)
        .child(add)
        .child(div().flex_1())
        .child(notices)
}

fn tab_entry(state: &FolioState, id: &str) -> Div {
    let title_state = state.clone();
    let title_id = id.to_owned();
    let title = text(move || {
        let title = title_state
            .tabs
            .get()
            .into_iter()
            .find(|tab| tab.id == title_id)
            .map(|tab| tab.title)
            .unwrap_or_default();
        truncate_chars(&title, 22)
    })
    .font_family(sans())
    .text_size(12.5_f32)
    .dyn_style({
        let state = state.clone();
        let id = id.to_owned();
        move |style| {
            let active = state.active_id().as_deref() == Some(id.as_str());
            style.text_color(if active { TEXT } else { TEXT_MUTED })
        }
    });
    let close_state = state.clone();
    let close_id = id.to_owned();
    let close = div()
        .size(28.0_f32)
        .rounded(5.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_tab_by_id(&close_id);
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let click_state = state.clone();
    let click_id = id.to_owned();
    div()
        .h(30.0_f32)
        .pl(9.0_f32)
        .pr(2.0_f32)
        .rounded(6.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(4.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE))
        .dyn_style({
            let state = state.clone();
            let id = id.to_owned();
            move |style| {
                let active = state.active_id().as_deref() == Some(id.as_str());
                style.bg(if active {
                    SURFACE_RAISED
                } else {
                    Color::TRANSPARENT
                })
            }
        })
        .on_click(move |_| click_state.switch_to_id(&click_id))
        .child(title)
        .child(close)
}

fn icon_button(
    symbol: &'static anti_webui_symbols_outlined::Symbol,
    enabled: bool,
    click: impl Fn() + 'static,
) -> Div {
    div()
        .size(28.0_f32)
        .rounded(6.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .cursor(if enabled {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        })
        .hover(move |style| {
            if enabled {
                style.bg(SURFACE_HOVER)
            } else {
                style
            }
        })
        .on_click(move |_| click())
        .child(icon(symbol, 17.0_f32).text_color(if enabled { TEXT_MUTED } else { TEXT_FAINT }))
}

fn hover_changed(state: &FolioState, inside: bool) {
    let generation = state.hover_generation.get().wrapping_add(1);
    state.hover_generation.set(generation);
    if inside {
        state.top_hover.set_if_changed(true);
    } else {
        let state = state.clone();
        set_timeout(Duration::from_millis(500), move || {
            if state.hover_generation.get() == generation {
                state.top_hover.set_if_changed(false);
            }
        });
    }
}

fn connection_dot(state: &FolioState) -> Div {
    let connected = state.status.get() == Source::Server;
    div()
        .node_ref(state.status_dot)
        .absolute()
        .right(16.0_f32)
        .top(15.0_f32)
        .size(6.0_f32)
        .rounded(3.0_f32)
        .bg(if connected { HAIRLINE_STRONG } else { DANGER })
}

fn body_area(state: &FolioState) -> Div {
    let items_state = state.clone();
    let rows = for_each(
        move || -> Vec<String> {
            items_state
                .tabs
                .get()
                .into_iter()
                .map(|tab| tab.id)
                .collect()
        },
        |id: &String| id.clone(),
        {
            let state = state.clone();
            move |id: String| document_row(&state, &id)
        },
    );
    let empty_state = state.clone();
    div()
        .flex_1()
        .min_h(0.0_f32)
        .w_full()
        .flex()
        .flex_col()
        .child(rows)
        .child(dyn_view(move || {
            if empty_state.tabs.get().is_empty() {
                empty_view().into_view()
            } else {
                div().into_view()
            }
        }))
}

fn document_row(state: &FolioState, id: &str) -> Div {
    let Some(buffer) = state.buffer(id) else {
        return div().hidden();
    };
    let active_state = state.clone();
    let active_id = id.to_owned();
    let row = div()
        .w_full()
        .flex_1()
        .min_h(0.0_f32)
        .overflow_y_scroll()
        .dyn_style(move |style| {
            if active_state.active_id().as_deref() == Some(active_id.as_str()) {
                style
            } else {
                let mut hidden = style;
                hidden.display = Some(Display::None);
                hidden
            }
        });
    let chrome = page_chrome(state, id);
    let editor = editor_area(state, id, buffer);
    row.child(
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(BODY_PADDING)
            .child(
                div()
                    .w_full()
                    .max_w(BODY_WIDTH)
                    .pt(12.0_f32)
                    .pb(120.0_f32)
                    .flex()
                    .flex_col()
                    .child(chrome)
                    .child(editor),
            ),
    )
}

fn editor_area(state: &FolioState, id: &str, buffer: Rc<DocumentBuffer>) -> Div {
    let change_state = state.clone();
    let change_id = id.to_owned();
    let resolver: Rc<dyn EmbedResolver> = Rc::new(FolioEmbedResolver {
        state: state.clone(),
        embeds: buffer.embeds,
        titles: buffer.embed_titles,
    });
    let editor = editor_view(
        buffer.text,
        buffer.editor,
        buffer.host,
        buffer.cells.clone(),
        state.titles.clone(),
        resolver,
        sans(),
    )
    .read_only(false)
    .on_change(move |text| change_state.on_buffer_change(&change_id, text));
    // Resolve embed targets when the body changes, so the decorator only reads
    // the cache. A newly resolved target asks the editor to decorate again.
    let prefetch_state = state.clone();
    let prefetch_buffer = buffer.clone();
    effect(move || {
        if prefetch_embeds(&prefetch_state, &prefetch_buffer) {
            prefetch_buffer.editor.redecorate();
        }
    });
    let visible_state = state.clone();
    let visible_id = id.to_owned();
    div()
        .dyn_style(move |style| {
            let hidden = visible_state
                .buffer(&visible_id)
                .is_none_or(|buffer| buffer.load_error.get().is_some());
            if hidden {
                let mut hidden = style;
                hidden.display = Some(Display::None);
                hidden
            } else {
                style
            }
        })
        .child(editor)
}

/// The shell's [`EmbedResolver`]: reads the prefetched cache, never the network.
#[derive(Clone)]
struct FolioEmbedResolver {
    state: FolioState,
    embeds: Signal<BTreeMap<String, EmbedEntry>>,
    titles: Signal<BTreeMap<String, String>>,
}

impl EmbedResolver for FolioEmbedResolver {
    fn resolve(&self, embed: &EmbedRef, depth: usize) -> EmbedState {
        if let Some(intrinsic) = intrinsic_embed_state(embed) {
            return intrinsic;
        }
        let key = embed_cache_key(embed);
        // Depth 4 falls back to a link, so a title is all it needs. The
        // prefetch keeps those titles here, away from the body cache.
        if depth >= 4
            && let Some(title) = self.titles.with(|titles| titles.get(&key).cloned())
        {
            return EmbedState::Resolved(EmbedContent {
                title,
                ..EmbedContent::default()
            });
        }
        self.embeds
            .with(|cache| cache.get(&key).map(|entry| entry.state.clone()))
            .unwrap_or(EmbedState::Unresolved)
    }

    fn open(&self, id: &str, title: &str, kind: &str) {
        self.state.open_page(id, title, kind);
    }
}

/// One resolved target plus the source revision it was read at. The revision is
/// what lets the next prefetch tell an unchanged target from an edited or
/// deleted one without reading it again.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EmbedEntry {
    state: EmbedState,
    /// `None` when the list no longer knows the target (deleted, or never
    /// created).
    rev: Option<u64>,
}

/// The most targets one prefetch may read from the source. It bounds the work a
/// single edit can trigger; whatever is left re-resolves on the next pass.
const MAX_PREFETCH_FETCHES: usize = 64;

/// Fills the embed cache for one document. A target is read only when the list
/// reports a revision the cache has not seen, so a decorate never costs an RPC
/// and an unchanged target is not read again. Nested embeds go to depth 3;
/// depth 4 gets a title for its link fallback. Returns whether the cache
/// changed.
fn prefetch_embeds(state: &FolioState, buffer: &Rc<DocumentBuffer>) -> bool {
    // Tracked reads: the effect re-runs on a body edit, a list refresh, or an
    // in-app save of an embedded page.
    let body = buffer.text.get();
    let summaries = state.summaries.get();
    let in_app = state.embed_revs.get();
    let old = buffer.embeds.get_untracked();
    let old_titles = buffer.embed_titles.get_untracked();
    let mut cache: BTreeMap<String, EmbedEntry> = BTreeMap::new();
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    let mut budget = MAX_PREFETCH_FETCHES;
    let mut seen = std::collections::BTreeSet::new();
    let mut queue: VecDeque<(EmbedRef, usize)> = embeds_in(&body)
        .into_iter()
        .map(|embed| (embed, 1usize))
        .collect();
    while let Some((embed, depth)) = queue.pop_front() {
        if depth > 4 || intrinsic_embed_state(&embed).is_some() {
            continue;
        }
        let key = embed_cache_key(&embed);
        let title_only = depth >= 4;
        if !seen.insert((key.clone(), title_only)) {
            continue;
        }
        let summary = embed_target(&summaries, &embed);
        if title_only {
            let title = match summary {
                Some(summary) => Some(summary.title.clone()),
                None => match embed_target_id(&embed) {
                    Some(id) if budget > 0 => {
                        budget -= 1;
                        state
                            .source
                            .workspace(id)
                            .ok()
                            .map(|workspace| workspace.page.title)
                    }
                    _ => None,
                },
            };
            if let Some(title) = title.filter(|title| !title.is_empty()) {
                titles.insert(key, title);
            }
            continue;
        }
        let rev = summary.map(|summary| {
            in_app
                .get(&summary.id)
                .copied()
                .map_or(summary.rev, |rev| rev.max(summary.rev))
        });
        let reuse = old
            .get(&key)
            .filter(|entry| entry.rev == rev)
            .map(|entry| entry.state.clone());
        let resolved = match reuse {
            Some(resolved) => resolved,
            None => {
                let Some(id) = summary.map(|summary| summary.id.clone()) else {
                    // The list does not know the target: a placeholder, no request.
                    cache.insert(
                        key,
                        EmbedEntry {
                            state: EmbedState::Unresolved,
                            rev: None,
                        },
                    );
                    continue;
                };
                if budget == 0 {
                    continue;
                }
                budget -= 1;
                resolve_embed(state, &embed, &id)
            }
        };
        if let EmbedState::Resolved(content) = &resolved {
            queue.extend(
                embeds_in(&content.body)
                    .into_iter()
                    .map(|embed| (embed, depth + 1)),
            );
        }
        cache.insert(
            key,
            EmbedEntry {
                state: resolved,
                rev,
            },
        );
    }
    // Rebuilding from scratch also prunes targets that are no longer referenced.
    let mut changed = false;
    if cache != old {
        buffer.embeds.set_if_changed(cache);
        changed = true;
    }
    if titles != old_titles {
        buffer.embed_titles.set_if_changed(titles);
        changed = true;
    }
    changed
}

/// The summary a page or snippet reference points at, when the list knows it.
fn embed_target<'a>(summaries: &'a [Summary], embed: &EmbedRef) -> Option<&'a Summary> {
    let id = match embed {
        EmbedRef::Page(target) => match &target.id {
            Some(id) => Some(id.as_str()),
            None => {
                let wanted = target.title.as_deref().unwrap_or(target.raw.as_str());
                return summaries.iter().find(|summary| {
                    summary.title == wanted || summary.aliases.iter().any(|alias| alias == wanted)
                });
            }
        },
        EmbedRef::Fence { spec, .. } => spec.id.as_deref(),
        _ => None,
    };
    id.and_then(|id| summaries.iter().find(|summary| summary.id == id))
}

/// The explicit id of a reference, when it has one.
fn embed_target_id(embed: &EmbedRef) -> Option<&str> {
    match embed {
        EmbedRef::Page(target) => target.id.as_deref(),
        EmbedRef::Fence { spec, .. } => spec.id.as_deref(),
        _ => None,
    }
}

/// Reads one embed through the source. Runs from the prefetch effect only.
fn resolve_embed(state: &FolioState, embed: &EmbedRef, id: &str) -> EmbedState {
    match state.source.workspace(id) {
        Ok(workspace) => {
            let mut content = embed_content(&workspace.page);
            if let EmbedRef::Fence { spec, .. } = embed
                && content.language.trim().is_empty()
            {
                content.language = spec.language.clone();
            }
            EmbedState::Resolved(content)
        }
        Err(_) => EmbedState::Unresolved,
    }
}

fn embed_content(page: &Content) -> EmbedContent {
    EmbedContent {
        id: page.id.clone(),
        title: page.title.clone(),
        kind: page.content_type.clone(),
        language: page
            .language
            .clone()
            .or_else(|| page.format.clone())
            .unwrap_or_default(),
        body: page.body.clone(),
    }
}

fn page_chrome(state: &FolioState, id: &str) -> Div {
    let load_state = state.clone();
    let load_id = id.to_owned();
    let load_view = dyn_view(move || {
        let Some(buffer) = load_state.buffer(&load_id) else {
            return div().into_view();
        };
        if buffer.load_error.get().is_some() {
            let title = load_state
                .tabs
                .get()
                .into_iter()
                .find(|tab| tab.id == load_id)
                .map(|tab| tab.title)
                .unwrap_or_default();
            error_view(&title, "ページを読み込めません").into_view()
        } else {
            div().into_view()
        }
    });
    let save_state = state.clone();
    let save_id = id.to_owned();
    let save_view = dyn_view(move || {
        let error = save_state
            .buffer(&save_id)
            .and_then(|buffer| buffer.save_error.get());
        if let Some(message) = error {
            text(message)
                .font_family(sans())
                .text_size(12.0_f32)
                .text_color(DANGER)
                .mb(12.0_f32)
                .into_view()
        } else {
            div().into_view()
        }
    });
    let title_state = state.clone();
    let title_id = id.to_owned();
    let title_memo = memo(move || {
        let buffer = title_state.buffer(&title_id)?;
        if buffer.load_error.get().is_some() {
            return None;
        }
        let title = title_state
            .tabs
            .get()
            .into_iter()
            .find(|tab| tab.id == title_id)
            .map(|tab| tab.title)?;
        if title.is_empty() {
            return None;
        }
        let body = buffer.text.get();
        let in_body = body
            .lines()
            .next()
            .map(str::trim)
            .is_some_and(|line| line == format!("# {title}"));
        if in_body { None } else { Some(title) }
    });
    let title_view = dyn_view(move || match title_memo.get() {
        Some(title) => text(title)
            .font_family(sans())
            .text_size(24.0_f32)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .mb(18.0_f32)
            .into_view(),
        None => div().into_view(),
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(load_view)
        .child(save_view)
        .child(title_view)
}

fn error_view(title: &str, error: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(10.0_f32)
        .child(
            text(title.to_owned())
                .font_family(sans())
                .text_size(24.0_f32)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        )
        .child(
            text(error.to_owned())
                .font_family(sans())
                .text_size(13.0_f32)
                .text_color(TEXT_MUTED),
        )
}

fn empty_view() -> Div {
    div().pt(64.0_f32).child(
        text("ページがありません")
            .font_family(sans())
            .text_size(15.0_f32)
            .text_color(TEXT_FAINT),
    )
}

fn handle_key(state: &FolioState, event: &KeyboardEvent) {
    let ctrl = event.modifiers.ctrl;
    let alt = event.modifiers.alt;
    if ctrl && event.key.is_char('w') {
        event.prevent_default();
        state.close_tab(state.active_index());
    } else if ctrl && event.key == Key::Named(NamedKey::Tab) {
        event.prevent_default();
        let length = state.tabs.get_untracked().len();
        if length > 1 {
            let current = state.active_index();
            let next = if event.modifiers.shift {
                (current + length - 1) % length
            } else {
                (current + 1) % length
            };
            state.switch_tab(next);
        }
    } else if alt && event.key == Key::Named(NamedKey::ArrowLeft) {
        event.prevent_default();
        state.back();
    } else if alt && event.key == Key::Named(NamedKey::ArrowRight) {
        event.prevent_default();
        state.forward();
    } else if ctrl && event.key.is_char('s') {
        event.prevent_default();
        state.save_active();
    } else if ctrl && event.key.is_char('n') {
        event.prevent_default();
        state.new_page();
    } else if ctrl && event.key.is_char('r') {
        event.prevent_default();
        state.refresh_summaries();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anti_webui::core::Ui;
    use anti_webui::core::event::*;
    use anti_webui::core::geometry::{PointF, Scale, SizeI};
    use anti_webui::core::tree::{Document, NodeId, NodeKind, with_doc};

    type Normalizer = Box<dyn Fn(&str) -> String>;

    struct FakeSource {
        summaries: RefCell<Vec<Summary>>,
        workspaces: RefCell<BTreeMap<String, Workspace>>,
        saves: RefCell<Vec<(String, u64, String)>>,
        save_attempts: Cell<usize>,
        workspace_calls: Cell<usize>,
        next_page: Cell<usize>,
        session: RefCell<Option<SessionFile>>,
        fail_save: Cell<bool>,
        fail_load: Cell<bool>,
        fail_refresh: Cell<bool>,
        fail_create: Cell<bool>,
        status: Cell<Source>,
        normalize: RefCell<Option<Normalizer>>,
    }

    impl FakeSource {
        fn new(pages: &[(&str, &str, &str)]) -> Rc<Self> {
            let mut summaries = Vec::new();
            let mut workspaces = BTreeMap::new();
            for (id, title, body) in pages {
                let content = Content {
                    id: (*id).to_owned(),
                    content_type: "page".to_owned(),
                    title: (*title).to_owned(),
                    body: (*body).to_owned(),
                    format: None,
                    language: None,
                    kinds: vec!["wiki".to_owned()],
                    tags: Vec::new(),
                    aliases: Vec::new(),
                    rev: 1,
                    created: String::new(),
                    updated_at: 0,
                    updated_label: String::new(),
                };
                summaries.push(Summary::from(&content));
                workspaces.insert(
                    (*id).to_owned(),
                    Workspace {
                        page: content,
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
            }
            Rc::new(Self {
                summaries: RefCell::new(summaries),
                workspaces: RefCell::new(workspaces),
                saves: RefCell::new(Vec::new()),
                save_attempts: Cell::new(0),
                workspace_calls: Cell::new(0),
                next_page: Cell::new(0),
                session: RefCell::new(None),
                fail_save: Cell::new(false),
                fail_load: Cell::new(false),
                fail_refresh: Cell::new(false),
                fail_create: Cell::new(false),
                status: Cell::new(Source::Server),
                normalize: RefCell::new(None),
            })
        }

        /// Models another client editing a page: the workspace and the summary
        /// list both move to the new revision.
        fn external_save(&self, id: &str, body: &str) {
            let content = {
                let mut workspaces = self.workspaces.borrow_mut();
                let workspace = workspaces.get_mut(id).expect("the page exists");
                workspace.page.rev += 1;
                workspace.page.body = body.to_owned();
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
    }

    impl WikiSource for FakeSource {
        fn status(&self) -> Source {
            self.status.get()
        }

        fn boot_error(&self) -> Option<String> {
            None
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

        fn search(&self, _query: &str) -> Result<Vec<Summary>, String> {
            Ok(Vec::new())
        }

        fn save(&self, id: &str, rev: u64, body: &str) -> Result<Content, String> {
            self.save_attempts.set(self.save_attempts.get() + 1);
            if self.fail_save.get() {
                self.status.set(Source::Offline);
                return Err("offline save".to_owned());
            }
            self.status.set(Source::Server);
            self.saves
                .borrow_mut()
                .push((id.to_owned(), rev, body.to_owned()));
            let stored = self
                .normalize
                .borrow()
                .as_ref()
                .map(|normalize| normalize(body))
                .unwrap_or_else(|| body.to_owned());
            let mut workspaces = self.workspaces.borrow_mut();
            let workspace = workspaces.get_mut(id).ok_or_else(|| "missing".to_owned())?;
            workspace.page.rev = rev + 1;
            workspace.page.body = stored;
            Ok(workspace.page.clone())
        }

        fn create_page(&self, title: &str, body: &str) -> Result<Content, String> {
            if self.fail_create.get() {
                self.status.set(Source::Offline);
                return Err("offline create".to_owned());
            }
            self.status.set(Source::Server);
            let number = self.next_page.get();
            self.next_page.set(number + 1);
            let id = format!("new-{number}");
            let content = Content {
                id: id.clone(),
                content_type: "page".to_owned(),
                title: title.to_owned(),
                body: body.to_owned(),
                format: None,
                language: None,
                kinds: vec!["wiki".to_owned()],
                tags: Vec::new(),
                aliases: Vec::new(),
                rev: 1,
                created: String::new(),
                updated_at: 0,
                updated_label: String::new(),
            };
            self.summaries
                .borrow_mut()
                .insert(0, Summary::from(&content));
            self.workspaces.borrow_mut().insert(
                id,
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
            Ok(content)
        }

        fn session(&self) -> Option<SessionFile> {
            self.session.borrow().clone()
        }

        fn store_session(&self, session: SessionFile) {
            *self.session.borrow_mut() = Some(session);
        }
    }

    fn mount(state: FolioState) -> Ui {
        let mut ui = Ui::new(move || layout(&state));
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1280, 900),
            scale: Scale(100),
        });
        ui.handle_event(WindowEvent::Focused(true));
        ui.update();
        ui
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

    fn shortcut(ui: &mut Ui, ch: &str) {
        let key = Key::Character(ch.to_owned());
        for pressed in [true, false] {
            ui.handle_event(WindowEvent::Key(KeyEvent {
                key: key.clone(),
                text: None,
                modifiers: Modifiers::PRIMARY,
                pressed,
                repeat: false,
            }));
        }
        ui.update();
    }

    fn collect_node(document: &Document, id: NodeId, out: &mut String) {
        let Some(node) = document.get(id) else {
            return;
        };
        if !node.visible {
            return;
        }
        if let NodeKind::Text(text) = &node.kind
            && !text.text.trim().is_empty()
        {
            out.push_str(&text.text);
            out.push('\n');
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

    fn dot_color(state: &FolioState) -> Color {
        let id = state.status_dot.get().expect("status dot node");
        with_doc(|document| document.nodes[id].computed.background)
    }

    fn focused_node() -> Option<NodeId> {
        with_doc(|document| document.state.focused)
    }

    fn buffer_of(state: &FolioState, id: &str) -> Rc<DocumentBuffer> {
        state.buffer(id).expect("buffer")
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

    fn click_node(ui: &mut Ui, id: NodeId) {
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
                modifiers: Modifiers::default(),
                time: 0,
            });
        }
        ui.update();
    }

    fn click_icon_button(ui: &mut Ui, glyph: &str) {
        let icon = find_text_node(glyph).expect("the icon is drawn");
        let button = with_doc(|document| {
            let mut id = icon;
            while document.nodes[id].listeners.click.is_none() {
                id = document.nodes[id]
                    .parent
                    .expect("the icon sits in a button");
            }
            id
        });
        click_node(ui, button);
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

        assert!(visible_text().contains("参照不可"), "{}", visible_text());
        assert!(!visible_text().contains("referenced"), "{}", visible_text());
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
        assert!(visible_text().contains("参照不可"), "{}", visible_text());

        // The page is created elsewhere and appears in the next list refresh.
        source
            .create_page("Missing Page", "created body")
            .expect("the page is created");
        state.refresh_summaries();
        ui.update();

        assert!(
            visible_text().contains("created body"),
            "{}",
            visible_text()
        );
        assert!(!visible_text().contains("参照不可"), "{}", visible_text());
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
        let _ui = mount(state.clone());

        let text = visible_text();
        assert!(text.contains("Five"), "{text}");
        assert!(
            !text.contains("id:p5"),
            "the depth-4 link shows the title: {text}"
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
        assert_eq!(p1.text.get_untracked(), "xfirst\n");
        assert!(!p1.dirty.get());
        assert_eq!(p1.save_error.get_untracked(), None);
        assert_eq!(
            p1.editor.with(|editor| (*editor.text).clone()),
            Some("xfirst\n".to_owned())
        );

        state.save_active();
        assert_eq!(
            source.saves.borrow().len(),
            1,
            "reconciliation must not schedule another save"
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
        assert_eq!(dot_color(&state), DANGER);

        source.fail_save.set(false);
        state.save_active();
        ui.update();
        assert_eq!(state.status.get_untracked(), Source::Server);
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
    fn clicking_add_focuses_the_new_page_after_its_row_mounts() {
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
        let new_id = state.tabs.get_untracked()[2].id.clone();
        let new_page = buffer_of(&state, &new_id);
        assert_eq!(focused_node(), new_page.host.get());

        type_text(&mut ui, "X");
        assert!(new_page.text.get_untracked().starts_with('X'));
        assert_eq!(p1.text.get_untracked(), "Afirst");
    }
}
