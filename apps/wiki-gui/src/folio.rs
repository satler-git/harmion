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
    EditorOptions, EmbedContent, EmbedEdit, EmbedRef, EmbedResolver, EmbedState, LinkGesture,
    LinkOpener, TitleSet, editor_view, embed_cache_key, embed_has_fragment, embeds_in,
    intrinsic_embed_state, title_set,
};
use crate::folio_cards::{
    LinkRows, PageCard, TwoHopRow, card_grid_with_gesture, dedupe_links, link_region,
};
use crate::folio_theme::*;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const TOP_BAR_HEIGHT: f32 = 44.0;
const BODY_WIDTH: f32 = 800.0;
const BODY_PADDING: f32 = 24.0;
const AUTOSAVE_DELAY_MS: u64 = 800;
const MAX_RETRY_DELAY_MS: u64 = 8_000;
/// The temporary home tab (design §6). The colon makes it impossible to
/// collide with a ContentId (canonical ids are hex; fixtures use `p-...`).
const HOME_TAB_ID: &str = "folio:home";
const HOME_TAB_TITLE: &str = "ホーム";

/// The home's sort mode. The three buttons are icons only (design §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeSort {
    Updated,
    Linked,
    Orphan,
}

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

/// A link whose title matches more than one page, waiting for the user to
/// choose (design.md §9). `candidates` is ordered deterministically.
#[derive(Clone)]
struct TitleChooser {
    gesture: LinkGesture,
    candidates: Vec<Summary>,
}

/// The editor handles of one embedded occurrence of a target. Each embed
/// place gets its own handles; only the target's text signal is shared.
#[derive(Clone)]
struct EmbedView {
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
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
    /// Workspace metadata for the body's link / 2-hop region. Refreshed after
    /// saves and list refreshes without touching the editing buffer.
    links: Signal<Links>,
    outline: Signal<Vec<OutlineItem>>,
    info: Signal<PageInfo>,
    saved_body: RefCell<String>,
    /// The committed title of this Content. Unlike a tab's title it exists for
    /// an embed-only buffer too, so conflict overwrite compares against the
    /// real committed title instead of an empty tab lookup.
    saved_title: RefCell<String>,
    rev: Cell<u64>,
    dirty: Cell<bool>,
    loaded: Cell<bool>,
    load_error: Signal<Option<String>>,
    save_error: Signal<Option<String>>,
    /// Set when the server answered 409 `revision_conflict`. It stops autosave
    /// for this Content (D-42/C-11) and drives the quiet conflict notice; Folio
    /// never resolves the conflict itself.
    conflict: Signal<Option<Conflict>>,
    /// The revision the draft was based on when the conflict was recorded. A
    /// reload only drops the draft when the server hands back something newer
    /// than this, so a stale snapshot or the offline cache cannot discard it.
    conflict_base_rev: Cell<u64>,
    /// The page title as edited in place above the body (FR-09). It holds the
    /// typed value across a failed commit; `title_error` reports the failure.
    title_draft: Signal<String>,
    title_error: Signal<Option<String>>,
    /// Bumped on every edit. A save applies its result only when this still
    /// matches the value captured before the request, so an older response
    /// never overwrites newer edits.
    save_generation: Cell<u64>,
    /// Invalidates earlier debounce/retry timers.
    schedule_token: Cell<u64>,
    /// Invalidates earlier deferred embed prefetch passes.
    prefetch_token: Cell<u64>,
    retry_delay_ms: Cell<u64>,
    /// Set when another page's save/rename may have changed this page's links.
    /// The workspace metadata is re-read the next time the tab is shown.
    meta_stale: Cell<bool>,
    /// Editor handles for each in-place embed occurrence of this document,
    /// keyed by the occurrence path the decorator built.
    embed_views: RefCell<BTreeMap<String, EmbedView>>,
    /// Direct resolved embed targets of this document's body, independent of
    /// the root that prefetched it. Whether a target is bufferized or editable
    /// is decided by the host-relative depth, never by rewriting this set.
    direct_embeds: RefCell<BTreeSet<String>>,
    /// The reactive owner for this buffer's nodes, disposed when the buffer is
    /// released so a closed embed target does not leak signals and editors.
    owner: Cell<Option<Owner>>,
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
            links: signal(Links::default()),
            outline: signal(Vec::new()),
            info: signal(PageInfo::default()),
            saved_body: RefCell::new(String::new()),
            saved_title: RefCell::new(String::new()),
            rev: Cell::new(0),
            dirty: Cell::new(false),
            loaded: Cell::new(false),
            load_error: signal(None),
            save_error: signal(None),
            conflict: signal(None),
            conflict_base_rev: Cell::new(0),
            title_draft: signal(String::new()),
            title_error: signal(None),
            save_generation: Cell::new(0),
            schedule_token: Cell::new(0),
            prefetch_token: Cell::new(0),
            retry_delay_ms: Cell::new(AUTOSAVE_DELAY_MS),
            meta_stale: Cell::new(false),
            embed_views: RefCell::new(BTreeMap::new()),
            direct_embeds: RefCell::new(BTreeSet::new()),
            owner: Cell::new(None),
        }
    }

    /// Whether this buffer's reactive owner is still alive. Timers and
    /// effects that outlive a release must check this before reading a signal.
    fn is_alive(&self) -> bool {
        self.owner.get().is_some_and(|owner| owner.is_alive())
    }

    /// The view handles for one embedded occurrence. The same occurrence keeps
    /// its handles across decorations so focus and selection survive.
    fn embed_view(&self, path: &str) -> EmbedView {
        self.embed_views
            .borrow_mut()
            .entry(path.to_owned())
            .or_insert_with(|| EmbedView {
                editor: editor_ref(),
                host: node_ref(),
                cells: Rc::new(RefCell::new(Vec::new())),
            })
            .clone()
    }

    /// Asks the tab editor and every embedded occurrence to decorate again.
    /// The handles are collected first and the borrow is dropped before any
    /// decorate runs: a self or cyclic embed re-enters `embed_view` from
    /// `decorate_rows`, which would otherwise panic on `borrow_mut`.
    fn redecorate_all(&self) {
        let mut editors = vec![self.editor];
        {
            let views = self.embed_views.borrow();
            editors.extend(views.values().map(|view| view.editor));
        }
        for editor in editors {
            editor.redecorate();
        }
    }
}

fn home_tab() -> FolioTab {
    FolioTab {
        id: HOME_TAB_ID.to_owned(),
        title: HOME_TAB_TITLE.to_owned(),
        kind: "home".to_owned(),
        history: vec![HOME_TAB_ID.to_owned()],
        history_index: 0,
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
    /// Bumped when a prefetch pass stops at its fetch budget so the effect runs
    /// another pass until every target is resolved.
    prefetch_pass: Signal<u64>,
    titles: TitleSet,
    /// A failed `list` refresh. Kept separate from a document's save error.
    refresh_error: Signal<Option<String>>,
    /// A failed `create_page`. Kept separate from a document's save error.
    new_page_error: Signal<Option<String>>,
    /// The same-title chooser (composition.md §4 / D-58): a link whose title
    /// matches several pages must not silently pick one.
    chooser: Signal<Option<TitleChooser>>,
    home_sort: Signal<HomeSort>,
    /// The highlighted row of the open `chooser`; reset when it opens.
    chooser_selected: Signal<usize>,
    top_hover: Signal<bool>,
    hover_generation: Rc<Cell<u64>>,
    status_dot: NodeRef,
    root: NodeRef,
    add_button: NodeRef,
    /// The active document whose editor already received focus from the
    /// focus effect. Used so tab title changes do not steal focus again.
    focused_document: Rc<RefCell<Option<String>>>,
    /// Prevents recursive buffer release while a release pass is flushing or
    /// disposing buffers.
    releasing: Cell<bool>,
}

impl FolioState {
    pub(crate) fn new(source: Rc<dyn WikiSource>, snapshot: bool) -> Self {
        let summaries = source.summaries();
        let titles = title_set(summaries.iter().flat_map(|summary| {
            std::iter::once(summary.title.clone()).chain(summary.aliases.iter().cloned())
        }));
        let state = Self {
            source,
            snapshot,
            summaries: signal(summaries),
            status: signal(Source::Empty),
            tabs: signal(Vec::new()),
            active: signal(0),
            buffers: Rc::new(RefCell::new(BTreeMap::new())),
            embed_revs: signal(BTreeMap::new()),
            prefetch_pass: signal(0),
            titles,
            refresh_error: signal(None),
            new_page_error: signal(None),
            chooser: signal(None),
            chooser_selected: signal(0),
            home_sort: signal(HomeSort::Updated),
            top_hover: signal(false),
            hover_generation: Rc::new(Cell::new(0)),
            status_dot: node_ref(),
            root: node_ref(),
            add_button: node_ref(),
            focused_document: Rc::new(RefCell::new(None)),
            releasing: Cell::new(false),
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
                if saved.id == HOME_TAB_ID {
                    tabs.push(home_tab());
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
            .or_insert_with(|| {
                // A buffer can be created from the embed prefetch effect, whose
                // own owner re-runs and disposes what it created. Give the
                // buffer a dedicated owner that lives until the buffer is
                // released.
                let ((), owner) = create_root(|| ());
                owner.with(|| {
                    let buffer = DocumentBuffer::new();
                    buffer.owner.set(Some(owner));
                    Rc::new(buffer)
                })
            })
            .clone()
    }

    /// Every buffer reachable from `roots` through editable embed edges,
    /// including the roots. Roots are at host depth 0; a target is followed
    /// only while its host depth is 1–2, so a buffer needed only at depth 3
    /// under one root is not kept alive by that root. Cycles terminate because
    /// a shallower depth already visited wins.
    fn reachable_buffers(&self, roots: impl IntoIterator<Item = String>) -> BTreeSet<String> {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let mut queue: VecDeque<(String, usize)> = roots.into_iter().map(|id| (id, 0)).collect();
        while let Some((id, depth)) = queue.pop_front() {
            if let Some(visited) = seen.get(&id)
                && *visited <= depth
            {
                continue;
            }
            seen.insert(id.clone(), depth);
            if depth >= 2 {
                continue;
            }
            if let Some(buffer) = self.buffer(&id) {
                let targets: Vec<String> = buffer.direct_embeds.borrow().iter().cloned().collect();
                for target in targets {
                    queue.push_back((target, depth + 1));
                }
            }
        }
        seen.into_keys().collect()
    }

    fn reachable_from_tabs(&self) -> BTreeSet<String> {
        self.reachable_buffers(self.tabs.get_untracked().into_iter().map(|tab| tab.id))
    }

    /// Finds the tab whose tree (the tab itself and its editable embeds)
    /// contains `id`.
    fn tab_reaching(&self, id: &str) -> Option<usize> {
        self.tabs
            .get_untracked()
            .iter()
            .position(|tab| self.reachable_buffers([tab.id.clone()]).contains(id))
    }

    /// Releases `id` and any other buffer that is no longer reachable from a
    /// tab. Reachability (not just direct references) lets cyclic embeds go
    /// away: closing every tab that reaches the cycle frees all of it.
    fn release_buffer_if_unused(&self, _id: &str) {
        self.release_unreachable_buffers();
    }

    fn release_unreachable_buffers(&self) {
        if self.releasing.get() {
            return;
        }
        self.releasing.set(true);
        let reachable = self.reachable_from_tabs();
        let unreachable: Vec<String> = self
            .buffers
            .borrow()
            .keys()
            .filter(|id| !reachable.contains(*id))
            .cloned()
            .collect();
        // Unsaved edits are flushed before a buffer is dropped; a failed save
        // or an unresolved conflict keeps it (and its editable targets) so the
        // retry can still run.
        let mut pinned = BTreeSet::new();
        for id in &unreachable {
            let Some(buffer) = self.buffer(id) else {
                continue;
            };
            if buffer.dirty.get() && !self.flush_buffer(id) {
                pinned.insert(id.clone());
                continue;
            }
            if buffer.conflict.get_untracked().is_some() {
                pinned.insert(id.clone());
            }
        }
        let roots: Vec<String> = self
            .tabs
            .get_untracked()
            .into_iter()
            .map(|tab| tab.id)
            .chain(pinned)
            .collect();
        let keep = self.reachable_buffers(roots);
        let remove: Vec<String> = self
            .buffers
            .borrow()
            .keys()
            .filter(|id| !keep.contains(*id))
            .cloned()
            .collect();
        let mut disposed = Vec::new();
        for id in remove {
            if let Some(buffer) = self.buffers.borrow_mut().remove(&id)
                && let Some(owner) = buffer.owner.take()
            {
                disposed.push(owner);
            }
        }
        for owner in disposed {
            owner.dispose();
        }
        self.releasing.set(false);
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

    /// Loads the workspace metadata for `id` without touching the editor
    /// buffer. Used after saves and list refreshes so the link region follows
    /// the server's current link graph while edits stay in place.
    fn refresh_buffer_meta(&self, id: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if !buffer.loaded.get() || buffer.load_error.get_untracked().is_some() {
            return;
        }
        match self.source.workspace(id) {
            Ok(workspace) => {
                self.update_summary_counts(id, &workspace.links);
                buffer.links.set(workspace.links);
                buffer.outline.set(workspace.outline);
                buffer.info.set(workspace.info);
                buffer.meta_stale.set(false);
            }
            Err(error) => {
                eprintln!("wiki-gui: metadata refresh failed for {id}: {error}");
            }
        }
    }

    /// Refreshes the link counts on one summary from that page's workspace
    /// links. The counts are distinct pages, matching the server's `list`.
    fn update_summary_counts(&self, id: &str, links: &Links) {
        let (outgoing, backlinks) = link_counts(links);
        self.summaries.update(|items| {
            if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                summary.outgoing_count = Some(outgoing);
                summary.backlinks_count = Some(backlinks);
            }
        });
    }

    /// Marks every other open buffer's link metadata stale. Saving one page can
    /// change backlinks elsewhere, but re-reading every open tab on each save
    /// costs one RPC per tab; the next tab switch refreshes only the one shown.
    fn mark_other_buffers_stale(&self, saved_id: &str) {
        for (id, buffer) in self.buffers.borrow().iter() {
            if id != saved_id {
                buffer.meta_stale.set(true);
            }
        }
    }

    fn refresh_open_meta(&self) {
        // Embed-only buffers are not shown as pages; refreshing them on a list
        // refresh or after a save would add one workspace RPC per embedded
        // target. Only buffers with a tab are re-read; an embed-only buffer
        // keeps its `meta_stale` flag and refreshes when it is opened as a tab.
        let tab_ids: BTreeSet<String> = self
            .tabs
            .get_untracked()
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        let ids: Vec<String> = self
            .buffers
            .borrow()
            .keys()
            .filter(|id| tab_ids.contains(*id))
            .cloned()
            .collect();
        for id in ids {
            self.refresh_buffer_meta(&id);
        }
    }

    /// Defers the metadata refresh to the next loop turn so a list refresh does
    /// not issue one extra workspace read per open page inside the refresh
    /// itself (the embed prefetch runs on its own effect and already reads the
    /// changed target once).
    fn schedule_meta_refresh(&self) {
        let state = self.clone();
        set_timeout(Duration::from_millis(0), move || {
            state.refresh_open_meta();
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
            Ok(workspace) => Some(self.apply_workspace_to_buffer(id, workspace)),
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

    /// Installs a workspace read from the source into the buffer for `id`.
    /// Also used by the embed prefetch so a clean target follows an external
    /// update without a second RPC.
    fn apply_workspace_to_buffer(&self, id: &str, workspace: Workspace) -> (String, String) {
        let buffer = self.buffer_for(id);
        let Workspace {
            page,
            links,
            outline,
            info,
            ..
        } = workspace;
        *buffer.saved_body.borrow_mut() = page.body.clone();
        *buffer.saved_title.borrow_mut() = page.title.clone();
        buffer.rev.set(page.rev);
        buffer.dirty.set(false);
        buffer.save_error.set(None);
        buffer.conflict.set(None);
        buffer.load_error.set(None);
        buffer.title_error.set(None);
        buffer.title_draft.set(page.title.clone());
        self.update_summary_counts(id, &links);
        buffer.links.set(links);
        buffer.outline.set(outline);
        buffer.info.set(info);
        buffer.loaded.set(true);
        buffer.meta_stale.set(false);
        // The saved body and clean flag are set first: if an editor is
        // already mounted, its on_change sees a clean buffer whose text
        // equals the saved body and does not dirty it.
        buffer.text.set(page.body.clone());
        self.update_tab_meta(id, &page.title, &page.content_type);
        self.status.set(self.source.status());
        (page.title, page.content_type)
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
            self.redecorate_embed_hosts_of(id);
            return;
        }
        buffer.dirty.set(true);
        buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
        let generation = buffer.save_generation.get().wrapping_add(1);
        buffer.save_generation.set(generation);
        self.schedule_save(id, AUTOSAVE_DELAY_MS);
        self.redecorate_embed_hosts_of(id);
    }

    /// A read-only preview renders the cached `EmbedContent.body`. When the
    /// same target is being edited in a loaded buffer (depth 1–2 or a tab),
    /// re-decorate the hosts that show it so the preview reflects the edit
    /// without waiting for the target's next saved revision.
    fn redecorate_embed_hosts_of(&self, id: &str) {
        let hosts: Vec<String> = self
            .buffers
            .borrow()
            .iter()
            .filter(|(_, buffer)| {
                buffer.embeds.get_untracked().values().any(|entry| {
                    matches!(
                        &entry.state,
                        EmbedState::Resolved(content) if content.id == id
                    )
                })
            })
            .map(|(host, _)| host.clone())
            .collect();
        for host in hosts {
            if let Some(buffer) = self.buffer(&host) {
                buffer.redecorate_all();
            }
        }
    }

    fn schedule_save(&self, id: &str, delay_ms: u64) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        // A conflicted Content does not autosave: retrying would either loop on
        // the same 409 or overwrite the other device. Only the explicit
        // 「この端末の下書きで上書き」 action retries.
        if buffer.conflict.get_untracked().is_some() {
            return;
        }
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
        self.save_document_inner(id, false);
    }

    /// Saves the buffer's draft. `allow_conflicted` is true only for the
    /// explicit overwrite action (and Ctrl+S on a conflicted buffer): autosave,
    /// close and every background path never write over a conflict.
    fn save_document_inner(&self, id: &str, allow_conflicted: bool) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if !buffer.dirty.get() && !allow_conflicted {
            return;
        }
        // Autosave is stopped for a conflicted Content; only the explicit
        // overwrite action calls through.
        if !allow_conflicted && buffer.conflict.get_untracked().is_some() {
            return;
        }
        let body = buffer.text.get_untracked();
        let rev = buffer.rev.get();
        let generation = buffer.save_generation.get();
        // A matching body is clean for every path except the explicit
        // overwrite, which writes even a body the user reverted to the saved
        // text: the server holds a newer revision, and the user asked for this
        // device's content to win.
        if *buffer.saved_body.borrow() == body && !allow_conflicted {
            buffer.dirty.set(false);
            buffer.save_error.set(None);
            return;
        }
        match self.source.save(id, rev, &body) {
            Ok(content) => {
                buffer.rev.set(content.rev);
                buffer.conflict.set(None);
                *buffer.saved_body.borrow_mut() = content.body.clone();
                *buffer.saved_title.borrow_mut() = content.title.clone();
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
                // The save changed this page's links; re-read only this
                // page's metadata. Other open tabs are refreshed on switch.
                self.refresh_buffer_meta(id);
                self.mark_other_buffers_stale(id);
                self.status.set(self.source.status());
                // A buffer kept only because its save failed or conflicted can
                // now be released if nothing references it anymore.
                self.release_buffer_if_unused(id);
            }
            Err(error) => {
                if let Some(conflict) = error.conflict() {
                    // The server answered: this is not a transport failure and
                    // must not become a generic 「保存できません」. Stop the
                    // retry loop, keep the draft, and show the conflict.
                    eprintln!("wiki-gui: save conflict for {id}: {error}");
                    self.note_conflict(id, conflict);
                    self.status.set(self.source.status());
                    return;
                }
                eprintln!("wiki-gui: save failed for {id}: {error}");
                buffer.save_error.set(Some("保存できません".to_owned()));
                // Dirty and the edited body stay; retry with backoff. A
                // conflicted Content must not re-arm the timer: the explicit
                // overwrite action is the only way past the conflict.
                if buffer.conflict.get_untracked().is_none() {
                    let delay = buffer
                        .retry_delay_ms
                        .get()
                        .clamp(AUTOSAVE_DELAY_MS, MAX_RETRY_DELAY_MS);
                    buffer
                        .retry_delay_ms
                        .set((delay.saturating_mul(2)).min(MAX_RETRY_DELAY_MS));
                    self.schedule_save(id, delay);
                }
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
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        // Ctrl+S on a conflicted buffer is an explicit save request, so it
        // routes through the overwrite path instead of silently doing
        // nothing (autosave stays stopped).
        if self
            .buffer(&id)
            .is_some_and(|buffer| buffer.conflict.get_untracked().is_some())
        {
            self.resume_save(&id);
        }
        let _ = self.flush_reachable_from(&id);
    }

    /// Brings the document that failed to save into view: its own tab when it
    /// has one, otherwise the tab that hosts the embed showing its error.
    fn show_save_failure(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.active.set(index);
        } else if let Some(index) = self.tab_reaching(id) {
            self.active.set(index);
        }
    }

    /// Flushes `root` and every editable embed reachable from it, recursively.
    fn flush_reachable_from(&self, root: &str) -> bool {
        let mut ids = vec![root.to_owned()];
        let mut seen = BTreeSet::new();
        seen.insert(root.to_owned());
        let mut index = 0;
        while index < ids.len() {
            let id = ids[index].clone();
            index += 1;
            if let Some(buffer) = self.buffer(&id) {
                let targets: Vec<String> = buffer.direct_embeds.borrow().iter().cloned().collect();
                for target in targets {
                    if seen.insert(target.clone()) {
                        ids.push(target);
                    }
                }
            }
        }
        let mut all_ok = true;
        for id in ids {
            if !self.flush_buffer(&id) {
                all_ok = false;
                self.show_save_failure(&id);
            }
        }
        all_ok
    }

    fn flush_all(&self) -> bool {
        let tabs = self.tabs.get_untracked();
        let mut all_ok = true;
        for (index, tab) in tabs.iter().enumerate() {
            if !self.flush_reachable_from(&tab.id) {
                all_ok = false;
                if self
                    .buffer(&tab.id)
                    .is_some_and(|buffer| buffer.dirty.get())
                {
                    self.active.set(index);
                }
            }
        }
        all_ok
    }

    /// Records a revision conflict on one Content: autosave stops (FR-25,
    /// requirements.md §238), the edited text and dirty flag stay, and the
    /// conflict carries the server's fields and current revision.
    ///
    /// `buffer.rev` stays at the draft's base revision. Only the explicit
    /// overwrite advances it, so while the conflict is set no autosave, close
    /// or background path can write against the server's current revision —
    /// otherwise reverting the text would silently overwrite the other device.
    fn note_conflict(&self, id: &str, conflict: &Conflict) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        buffer.conflict_base_rev.set(buffer.rev.get());
        // Not a save failure: the server answered, and Folio does not resolve.
        buffer.save_error.set(None);
        buffer.title_error.set(None);
        buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
        buffer.conflict.set(Some(conflict.clone()));
    }

    /// The "読み直す" action: replaces the local draft with the server's copy
    /// after an explicit click (never silently), then clears the conflict and
    /// lets autosave resume.
    ///
    /// The reloaded copy only wins when it is newer than the revision the
    /// conflict was raised against: the node backend's `workspace` returns its
    /// startup snapshot and `Offline` returns the cache, so a reload can hand
    /// back the same or an older revision. In that case the draft and the
    /// conflict stay and a short message says no newer version was found.
    fn reload_document(&self, id: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let base = buffer.conflict_base_rev.get();
        match self.source.workspace(id) {
            Ok(workspace) => {
                let page = workspace.page;
                if page.rev <= base {
                    eprintln!(
                        "wiki-gui: reload after conflict for {id} returned revision {} (not newer than {base})",
                        page.rev
                    );
                    buffer
                        .save_error
                        .set(Some("新しい版が見つかりません".to_owned()));
                    self.status.set(self.source.status());
                    return;
                }
                *buffer.saved_body.borrow_mut() = page.body.clone();
                *buffer.saved_title.borrow_mut() = page.title.clone();
                buffer.rev.set(page.rev);
                buffer.dirty.set(false);
                buffer.save_error.set(None);
                buffer.load_error.set(None);
                buffer.title_error.set(None);
                buffer.title_draft.set(page.title.clone());
                buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
                buffer.conflict.set(None);
                self.update_summary_counts(id, &workspace.links);
                buffer.links.set(workspace.links);
                buffer.outline.set(workspace.outline);
                buffer.info.set(workspace.info);
                buffer.loaded.set(true);
                buffer.meta_stale.set(false);
                // The saved body and clean flag are set first: the resulting
                // on_change sees a clean buffer and does not dirty it.
                buffer.text.set(page.body.clone());
                self.update_tab_meta(id, &page.title, &page.content_type);
                // Embeds of this page and the summary list must follow the
                // reloaded revision; otherwise another tab keeps rendering the
                // pre-conflict revision.
                self.embed_revs
                    .update(|revs| revs.insert(id.to_owned(), page.rev));
                self.replace_summary(&page);
                self.mark_other_buffers_stale(id);
                self.rebuild_titles();
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for other in buffers {
                    other.redecorate_all();
                }
                self.status.set(self.source.status());
                self.release_buffer_if_unused(id);
            }
            Err(error) => {
                eprintln!("wiki-gui: reload after conflict failed for {id}: {error}");
                // Keep the draft and the conflict; surface a short failure.
                buffer.save_error.set(Some("読み直せません".to_owned()));
                self.status.set(self.source.status());
            }
        }
    }

    /// The explicit overwrite action: retries the local draft against the
    /// server's current revision. It never runs on its own, so the other side is
    /// not overwritten silently; a second conflict re-arms the notice.
    ///
    /// The conflict is kept until a write actually succeeds: a transport
    /// failure must not hide the notice, and a later background save must not
    /// slip past a conflict that is still unresolved.
    fn resume_save(&self, id: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let Some(conflict) = buffer.conflict.get_untracked() else {
            return;
        };
        // The explicit overwrite is the only path that writes against the
        // server's current revision; every other path stays on the base rev.
        if conflict.current_rev > 0 {
            buffer.rev.set(conflict.current_rev);
        } else if !self.refresh_revision(id) {
            // Without a revision there is nothing safe to write against.
            buffer.save_error.set(Some("保存できません".to_owned()));
            self.status.set(self.source.status());
            return;
        }
        // Write the body when it is a draft, or when a body conflict is being
        // overwritten with the text the user reverted to. A title-only conflict
        // must not clobber the body the other device may have changed.
        let body_overwritten = buffer.dirty.get() || conflict.fields.contains(&ConflictField::Body);
        if body_overwritten {
            self.save_document_inner(id, true);
            if buffer.conflict.get_untracked().is_some() || buffer.dirty.get() {
                // The body did not go through; the conflict and the draft stay.
                return;
            }
        }
        // A conflicting title draft is committed through the same path. A
        // body-only conflict on an embed-only buffer has no tab, so compare
        // against the buffer's committed title and only retry the title when
        // the draft changed or the conflict actually names the title.
        let draft = buffer.title_draft.get_untracked();
        let committed = buffer.saved_title.borrow().clone();
        let title_conflict = buffer
            .conflict
            .get_untracked()
            .is_some_and(|conflict| conflict.fields.contains(&ConflictField::Title));
        if draft != committed || title_conflict {
            self.commit_title_inner(id, &draft, true);
        }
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
        if target_id != HOME_TAB_ID {
            let _ = self.ensure_buffer_loaded(&target_id);
            // Another tab's save/rename may have changed this page's links.
            // Refresh its metadata only when that tab is actually shown.
            if self
                .buffer(&target_id)
                .is_some_and(|buffer| buffer.meta_stale.get())
            {
                self.refresh_buffer_meta(&target_id);
            }
        }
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

    /// `Ctrl+T`: open the temporary home tab, or focus the existing one
    /// (design §6). No fixed home tab is kept.
    fn open_home(&self) {
        if let Some(index) = self.find_tab(HOME_TAB_ID) {
            self.switch_tab(index);
            return;
        }
        if let Some(active) = self.active_id_untracked() {
            let _ = self.flush_buffer(&active);
        }
        let index = self.tabs.get_untracked().len();
        self.tabs.update(|tabs| tabs.push(home_tab()));
        self.active.set(index);
        self.persist_session();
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
        let from_home = current_id.as_deref() == Some(HOME_TAB_ID);
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.id = id.to_owned();
                tab.title = title;
                tab.kind = kind;
                if from_home {
                    // The temporary home tab is overwritten, not kept in
                    // history.
                    tab.history = vec![id.to_owned()];
                    tab.history_index = 0;
                } else {
                    let mut history = tab.history
                        [..=tab.history_index.min(tab.history.len().saturating_sub(1))]
                        .to_vec();
                    history.push(id.to_owned());
                    tab.history_index = history.len() - 1;
                    tab.history = history;
                }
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
                let mut summary = Summary::from(&content);
                summary.outgoing_count = Some(0);
                summary.backlinks_count = Some(0);
                self.summaries.update(|items| {
                    items.retain(|item| item.id != summary.id);
                    items.insert(0, summary);
                });
                self.titles.borrow_mut().insert(content.title.clone());
                let buffer = self.buffer_for(&content.id);
                *buffer.saved_body.borrow_mut() = content.body.clone();
                *buffer.saved_title.borrow_mut() = content.title.clone();
                buffer.rev.set(content.rev);
                buffer.dirty.set(false);
                buffer.save_error.set(None);
                buffer.conflict.set(None);
                buffer.load_error.set(None);
                buffer.title_error.set(None);
                buffer.title_draft.set(content.title.clone());
                buffer.links.set(Links::default());
                buffer.outline.set(Vec::new());
                buffer.info.set(PageInfo::default());
                buffer.loaded.set(true);
                buffer.text.set(content.body.clone());
                let tab = FolioTab {
                    id: content.id.clone(),
                    title: content.title.clone(),
                    kind: content.content_type.clone(),
                    history: vec![content.id.clone()],
                    history_index: 0,
                };
                let active_index = self.active_index();
                let from_home = self
                    .tabs
                    .get_untracked()
                    .get(active_index)
                    .is_some_and(|current| current.id == HOME_TAB_ID);
                if from_home {
                    // Opening a new page from the temporary home overwrites it.
                    self.tabs.update(|tabs| {
                        if let Some(current) = tabs.get_mut(active_index) {
                            *current = tab;
                        }
                    });
                    self.active.set(active_index);
                } else {
                    let index = self.tabs.get_untracked().len();
                    self.tabs.update(|tabs| tabs.push(tab));
                    self.active.set(index);
                }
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

    /// Opens a body link (FR-10, D-52). `raw` is the `[[...]]` target, the part
    /// before `|`: an `id:` reference uses the id, anything else resolves through
    /// the summaries by title or alias, and a title with no page is created and
    /// opened (requirements §5.2: 書けば作る).
    fn activate_link(&self, raw: &str, gesture: LinkGesture) {
        let target = raw.trim();
        if target.is_empty() {
            return;
        }
        if let Some(id) = target.strip_prefix("id:") {
            // A heading fragment is not part of the id.
            let id = id.split('#').next().unwrap_or(id).trim();
            if id.is_empty() {
                return;
            }
            match self
                .summaries
                .get_untracked()
                .into_iter()
                .find(|summary| summary.id == id)
            {
                Some(summary) => self.open_with_gesture(
                    &summary.id,
                    &summary.title,
                    &summary.content_type,
                    gesture,
                ),
                None => self.open_with_gesture(id, "", "page", gesture),
            }
            return;
        }
        // A heading fragment is not part of the page title.
        let title = target.split('#').next().unwrap_or(target).trim();
        if title.is_empty() {
            return;
        }
        let mut candidates: Vec<Summary> = self
            .summaries
            .get_untracked()
            .into_iter()
            .filter(|summary| {
                // Only pages: a snippet that shares a title must not be
                // opened (or created) by a body link.
                summary.content_type == "page"
                    && (summary.title == title
                        || summary.aliases.iter().any(|alias| alias == title))
            })
            .collect();
        match candidates.len() {
            0 => self.create_and_open(title, gesture),
            1 => {
                let summary = candidates.remove(0);
                self.open_with_gesture(&summary.id, &summary.title, &summary.content_type, gesture);
            }
            _ => {
                // D-58: created-oldest first, ContentId ascending on a tie.
                candidates.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
                self.chooser_selected.set(0);
                self.chooser.set(Some(TitleChooser {
                    gesture,
                    candidates,
                }));
            }
        }
    }

    /// Opens a resolved page with the gesture the click asked for.
    fn open_with_gesture(&self, id: &str, title: &str, kind: &str, gesture: LinkGesture) {
        match gesture {
            LinkGesture::Current => self.open_page(id, title, kind),
            LinkGesture::Background => self.open(id, title, kind, true),
            LinkGesture::NewWindow => {
                // D-52's Shift+click window is deferred. One `App` owns one
                // `FolioState`, so a second window needs the per-window
                // `ViewState` split from the shared `DocumentBuffer` (W-12);
                // opening the page here instead would fake the gesture.
            }
        }
    }

    /// Opens a card's page with the gesture its click asked for. Home cards
    /// overwrite the temporary home tab for a plain click; link cards use the
    /// same rules as body links.
    fn open_card(&self, id: &str, gesture: LinkGesture) {
        let summary = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id);
        let (title, kind) = summary
            .map(|summary| (summary.title, summary.content_type))
            .unwrap_or_else(|| (String::new(), "page".to_owned()));
        self.open_with_gesture(id, &title, &kind, gesture);
    }

    /// Creates the page a title link points at and opens it. A failure keeps the
    /// body unchanged and surfaces a short error.
    fn create_and_open(&self, title: &str, gesture: LinkGesture) {
        match self.source.create_page(title, &format!("# {title}\n\n")) {
            Ok(content) => {
                self.new_page_error.set(None);
                let summary = Summary::from(&content);
                self.summaries.update(|items| {
                    items.retain(|item| item.id != summary.id);
                    items.insert(0, summary);
                });
                self.rebuild_titles();
                // Unresolved-link styling reads the title set: repaint every
                // open editor so the new page stops looking missing.
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for buffer in buffers {
                    buffer.redecorate_all();
                }
                self.open_with_gesture(&content.id, &content.title, &content.content_type, gesture);
                self.status.set(self.source.status());
            }
            Err(error) => {
                eprintln!("wiki-gui: link target creation failed for {title}: {error}");
                self.new_page_error
                    .set(Some("リンク先を作成できません".to_owned()));
                self.status.set(self.source.status());
            }
        }
    }

    /// Commits an in-place title edit (FR-09). An empty title is rejected; a
    /// failure keeps the previous title, the typed value and a short error.
    ///
    /// When the body opens with `# <old title>`, that heading is renamed too
    /// (B1): the rewrite goes through the buffer text, is saved first, and the
    /// metadata rename uses the revision that save returned. A body save
    /// failure leaves the title alone.
    fn commit_title(&self, id: &str, title: &str) {
        self.commit_title_inner(id, title, false);
    }

    /// Commits a title. `allow_conflicted` is true only for the explicit
    /// overwrite action, which retries a title that was left conflicted.
    fn commit_title_inner(&self, id: &str, title: &str, allow_conflicted: bool) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let title = title.trim();
        let current = buffer.saved_title.borrow().clone();
        if title.is_empty() {
            // Not a rename: put the field back to the committed title.
            buffer.title_draft.set(current);
            return;
        }
        if !allow_conflicted && buffer.conflict.get_untracked().is_some() {
            // The conflict is unresolved: keep the typed value without
            // committing. Only the explicit overwrite action retries it.
            buffer.title_draft.set(title.to_owned());
            return;
        }
        let title_changed = title != current;
        if !title_changed && !(allow_conflicted && buffer.conflict.get_untracked().is_some()) {
            buffer.title_draft.set(current);
            buffer.title_error.set(None);
            return;
        }

        if title_changed {
            let body = buffer.text.get_untracked();
            if let Some(renamed) = sync_title_heading(&body, &current, title) {
                // One undoable step: the signal feeds the editor's history, and
                // the normal save path owns the revision.
                buffer.text.set(renamed.clone());
                self.on_buffer_change(id, &renamed);
                self.save_document_inner(id, allow_conflicted);
                if buffer.conflict.get_untracked().is_some() {
                    // The body hit a revision conflict. `note_conflict` already
                    // cleared `title_error` and owns the notice, so do not report
                    // a generic title failure or refresh the revision a second
                    // time.
                    self.status.set(self.source.status());
                    return;
                }
                if buffer.dirty.get() {
                    // The body could not be saved. Cancel the autosave the
                    // heading rewrite scheduled and put the old heading back, so
                    // a later retry cannot save the new heading while the title
                    // metadata stays old. The revision is left alone: the retry
                    // must still see a concurrent update as a conflict.
                    let token = buffer.schedule_token.get().wrapping_add(1);
                    buffer.schedule_token.set(token);
                    buffer.text.set(body.clone());
                    self.on_buffer_change(id, &body);
                    buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
                    buffer
                        .title_error
                        .set(Some("本文を保存できないため変更できません".to_owned()));
                    self.status.set(self.source.status());
                    return;
                }
            }
        }

        let rev = buffer.rev.get();
        match self.source.update_title(id, rev, title) {
            Ok(content) => {
                // update_meta bumps the revision even though the body is unchanged.
                buffer.rev.set(content.rev);
                buffer.conflict.set(None);
                *buffer.saved_title.borrow_mut() = content.title.clone();
                buffer.title_draft.set(content.title.clone());
                buffer.title_error.set(None);
                self.update_tab_meta(id, &content.title, &content.content_type);
                self.replace_summary(&content);
                self.rebuild_titles();
                self.refresh_buffer_meta(id);
                self.mark_other_buffers_stale(id);
                // Link styling depends on the known titles.
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for other in buffers {
                    other.redecorate_all();
                }
                self.status.set(self.source.status());
                self.release_buffer_if_unused(id);
            }
            Err(error) => {
                if let Some(conflict) = error.conflict() {
                    // Same path as a body conflict: the title draft stays and
                    // the notice takes over from the inline title error.
                    eprintln!("wiki-gui: title conflict for {id}: {error}");
                    self.note_conflict(id, conflict);
                    self.status.set(self.source.status());
                    return;
                }
                eprintln!("wiki-gui: title update failed for {id}: {error}");
                buffer
                    .title_error
                    .set(Some("タイトルを変更できません".to_owned()));
                // The typed value stays in `title_draft` so nothing is lost.
                self.status.set(self.source.status());
            }
        }
    }

    /// Re-reads `buffer.rev` from the server after a conflict (M4) so the next
    /// commit is checked against the current revision. The body and the typed
    /// draft are left alone. Returns whether the revision was refreshed.
    fn refresh_revision(&self, id: &str) -> bool {
        let Some(buffer) = self.buffer(id) else {
            return false;
        };
        match self.source.workspace(id) {
            Ok(workspace) => {
                buffer.rev.set(workspace.page.rev);
                self.update_summary_counts(id, &workspace.links);
                buffer.links.set(workspace.links);
                buffer.outline.set(workspace.outline);
                buffer.info.set(workspace.info);
                buffer.meta_stale.set(false);
                true
            }
            Err(_) => false,
        }
    }

    /// Returns keyboard focus to the active document's editor. The chooser is
    /// removed when it closes, so focus must not stay on it.
    fn focus_active_editor(&self) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let Some(buffer) = self.buffer(&id) else {
            return;
        };
        if buffer.load_error.get_untracked().is_some() {
            return;
        }
        if buffer.host.get().is_some() {
            buffer.host.focus();
            *self.focused_document.borrow_mut() = Some(id);
        }
    }

    /// Replaces one summary in place, preserving the list order and the link
    /// counts. `Summary::from` has no counts; losing the existing ones would
    /// break the home's link sort and orphan filter until the next `list`.
    fn replace_summary(&self, content: &Content) {
        let mut summary = Summary::from(content);
        self.summaries.update(|items| {
            if let Some(existing) = items.iter_mut().find(|item| item.id == summary.id) {
                summary.outgoing_count = existing.outgoing_count;
                summary.backlinks_count = existing.backlinks_count;
                *existing = summary;
            } else {
                items.insert(0, summary);
            }
        });
    }

    /// Rebuilds the known-title set used to style unresolved links.
    fn rebuild_titles(&self) {
        let summaries = self.summaries.get_untracked();
        let mut titles = self.titles.borrow_mut();
        titles.clear();
        titles.extend(summaries.iter().flat_map(|summary| {
            std::iter::once(summary.title.clone()).chain(summary.aliases.iter().cloned())
        }));
    }

    fn refresh_summaries(&self) {
        match self.source.refresh() {
            Ok(summaries) => {
                self.summaries.set(summaries);
                self.rebuild_titles();
                // An external rename is reflected in the open tabs. A typed
                // title draft that differs from the old committed title is
                // never overwritten.
                let summaries = self.summaries.get_untracked();
                for tab in self.tabs.get_untracked() {
                    let Some(summary) = summaries.iter().find(|summary| summary.id == tab.id)
                    else {
                        continue;
                    };
                    if summary.title != tab.title || summary.content_type != tab.kind {
                        if let Some(buffer) = self.buffer(&tab.id)
                            && buffer.conflict.get_untracked().is_none()
                            && buffer.title_draft.get_untracked() == tab.title
                        {
                            *buffer.saved_title.borrow_mut() = summary.title.clone();
                            buffer.title_draft.set(summary.title.clone());
                            buffer.title_error.set(None);
                        }
                        self.update_tab_meta(&tab.id, &summary.title, &summary.content_type);
                    }
                }
                for buffer in self.buffers.borrow().values() {
                    buffer.redecorate_all();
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
                self.schedule_meta_refresh();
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

/// Rewrites the body's leading `# <old title>` heading to `# <new title>`
/// (B1), when the first non-empty line is exactly that heading. Returns `None`
/// when the body has no such line, so the rename stays metadata-only.
fn sync_title_heading(body: &str, old: &str, new: &str) -> Option<String> {
    let heading = format!("# {old}");
    let mut start = 0;
    for line in body.split_inclusive('\n') {
        let content = line.trim_end_matches('\n').trim_end_matches('\r');
        if content.trim().is_empty() {
            start += line.len();
            continue;
        }
        if content != heading {
            return None;
        }
        let mut out = String::with_capacity(body.len() + new.len());
        out.push_str(&body[..start]);
        out.push_str("# ");
        out.push_str(new);
        // Keep the line's own ending.
        out.push_str(&body[start + content.len()..]);
        return Some(out);
    }
    None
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
        }))
        .child(dyn_view({
            let state = state.clone();
            move || chooser_view(&state)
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
    if id == HOME_TAB_ID {
        return home_row(state);
    }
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
    let editor = editor_area(state, id, buffer.clone());
    let links = link_section(state, buffer);
    row.child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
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
                            .flex()
                            .flex_col()
                            .child(chrome)
                            .child(editor),
                    ),
            )
            .child(links)
            .child(div().w_full().h(120.0_f32).flex_none()),
    )
}

/// The links and 2-hop region under the body (design §8). The card click uses
/// the same gesture rules as body links.
fn link_section(state: &FolioState, buffer: Rc<DocumentBuffer>) -> View {
    let open_state = state.clone();
    link_region(
        move || link_rows(&buffer.links.get()),
        move |target: &str, gesture: LinkGesture| open_state.open_card(target, gesture),
    )
}

fn page_card(summary: &Summary) -> PageCard {
    PageCard {
        id: summary.id.clone(),
        title: summary.title.clone(),
        excerpt: summary.excerpt.clone(),
        // No image pipeline yet; cards with images are not known here.
        image: None,
    }
}

/// Builds the deduplicated link rows from one page's workspace links. 2-hop
/// targets are grouped by the page they were reached through, keeping the
/// server's order.
fn link_rows(links: &Links) -> LinkRows {
    let direct: Vec<PageCard> = links.outgoing.iter().map(page_card).collect();
    let backlinks: Vec<PageCard> = links.backlinks.iter().map(page_card).collect();
    let mut rows: Vec<TwoHopRow> = Vec::new();
    for hop in &links.two_hop {
        if let Some(row) = rows.iter_mut().find(|row| row.anchor.id == hop.via.id) {
            row.children.push(page_card(&hop.target));
        } else {
            rows.push(TwoHopRow {
                anchor: page_card(&hop.via),
                children: vec![page_card(&hop.target)],
            });
        }
    }
    dedupe_links(&direct, &backlinks, &rows)
}

fn home_row(state: &FolioState) -> Div {
    let active_state = state.clone();
    let active_id = HOME_TAB_ID.to_owned();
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
    let page_ids = Rc::new(RefCell::new(Vec::<String>::new()));
    let cards_state = state.clone();
    let cards_ids = page_ids.clone();
    let cards = move || {
        let pages = home_pages(&cards_state);
        *cards_ids.borrow_mut() = pages.iter().map(|summary| summary.id.clone()).collect();
        pages
            .iter()
            .map(|summary| page_card(summary).card())
            .collect::<Vec<_>>()
    };
    let open_state = state.clone();
    let open_ids = page_ids;
    let grid = card_grid_with_gesture(cards, move |index, gesture| {
        let id = open_ids.borrow().get(index).cloned();
        if let Some(id) = id {
            open_state.open_card(&id, gesture);
        }
    });
    row.child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .pt(16.0_f32)
            .pb(120.0_f32)
            .gap(16.0_f32)
            .child(home_header(state))
            .child(grid),
    )
}

fn home_header(state: &FolioState) -> Div {
    let sort_group = div()
        .h(28.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .child(home_sort_button(
            state,
            HomeSort::Updated,
            icons::SORT,
            "更新順",
        ))
        .child(home_sort_button(
            state,
            HomeSort::Linked,
            icons::LINK_2,
            "リンクが多い順",
        ))
        .child(home_sort_button(
            state,
            HomeSort::Orphan,
            icons::BLOCK,
            "孤立ページ",
        ));
    let new_state = state.clone();
    let actions = div()
        .h(28.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .child(
            div()
                .size(28.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.role(Role::Button).label("新しいページ"))
                .on_click(move |_| new_state.new_page())
                .child(icon(icons::ADD, 15.0_f32).text_color(TEXT_MUTED)),
        );
    div()
        .w_full()
        .h(28.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(20.0_f32)
        .child(sort_group)
        .child(actions)
}

fn home_sort_button(
    state: &FolioState,
    sort: HomeSort,
    symbol: &'static anti_webui_symbols_outlined::Symbol,
    label: &'static str,
) -> Div {
    let click_state = state.clone();
    let style_state = state.clone();
    let icon_state = state.clone();
    div()
        .size(28.0_f32)
        .rounded(7.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .dyn_style(move |style| {
            if style_state.home_sort.get() == sort {
                style.bg(SURFACE_RAISED)
            } else {
                style
            }
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |_| click_state.home_sort.set(sort))
        .child(icon(symbol, 16.0_f32).dyn_style(move |style| {
            style.text_color(if icon_state.home_sort.get() == sort {
                TEXT
            } else {
                TEXT_MUTED
            })
        }))
}

/// The home's pages in the selected order. Updated keeps the server's
/// newest-first list order; linked sorts by total link count; orphan keeps
/// only pages with no backlinks.
fn home_pages(state: &FolioState) -> Vec<Summary> {
    let mut pages: Vec<Summary> = state
        .summaries
        .get()
        .into_iter()
        .filter(|summary| summary.is_page())
        .collect();
    match state.home_sort.get() {
        HomeSort::Updated => {}
        HomeSort::Linked => pages.sort_by_key(|summary| std::cmp::Reverse(summary.link_count())),
        HomeSort::Orphan => pages.retain(|summary| summary.is_orphan()),
    }
    pages
}

fn editor_area(state: &FolioState, id: &str, buffer: Rc<DocumentBuffer>) -> Div {
    let change_state = state.clone();
    let change_id = id.to_owned();
    let resolver: Rc<dyn EmbedResolver> = Rc::new(FolioEmbedResolver {
        state: state.clone(),
        owner_id: id.to_owned(),
        embeds: buffer.embeds,
        titles: buffer.embed_titles,
    });
    let link_state = state.clone();
    let opener: LinkOpener = Rc::new(move |target: &str, gesture: LinkGesture| {
        link_state.activate_link(target, gesture);
    });
    let editor = editor_view(
        buffer.text,
        buffer.editor,
        buffer.host,
        buffer.cells.clone(),
        state.titles.clone(),
        resolver,
        opener,
        sans(),
        EditorOptions {
            base_depth: 1,
            path: id.to_owned(),
            code: false,
            return_focus: None,
            caret_source_needs_focus: false,
        },
    )
    .read_only(false)
    .on_change(move |text| change_state.on_buffer_change(&change_id, text));
    // Resolve embed targets when the body changes, so the decorator only reads
    // the cache. A newly resolved target asks the editor to decorate again.
    let prefetch_state = state.clone();
    let prefetch_buffer = buffer.clone();
    let prefetch_id = id.to_owned();
    effect(move || {
        if !prefetch_buffer.is_alive() {
            return;
        }
        let _pass = prefetch_state.prefetch_pass.get();
        let (_changed, deferred) = prefetch_embeds(&prefetch_state, &prefetch_id, &prefetch_buffer);
        if deferred {
            // The pass stopped at its fetch budget. Schedule another pass so a
            // document with more embeds than the budget still resolves them all.
            let token = prefetch_buffer.prefetch_token.get().wrapping_add(1);
            prefetch_buffer.prefetch_token.set(token);
            let state = prefetch_state.clone();
            let buffer = prefetch_buffer.clone();
            set_timeout(Duration::from_millis(0), move || {
                // The tab (and buffer) may have been closed and its owner
                // disposed before this timer runs; reading its signal then
                // would panic.
                if !buffer.is_alive() || buffer.prefetch_token.get() != token {
                    return;
                }
                state
                    .prefetch_pass
                    .update(|pass| *pass = pass.wrapping_add(1));
            });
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
    /// The document whose editor owns this resolver. A target that is this
    /// document itself, or that reaches it through editable embeds, would make
    /// the in-place view recursive, so it stays read-only.
    owner_id: String,
    embeds: Signal<BTreeMap<String, EmbedEntry>>,
    titles: Signal<BTreeMap<String, String>>,
}

impl FolioEmbedResolver {
    /// Whether `from` can reach `target` through editable embed edges.
    fn reaches_editable(&self, from: &str, target: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from.to_owned()];
        while let Some(id) = stack.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            if id == target {
                return true;
            }
            if let Some(buffer) = self.state.buffer(&id) {
                let targets: Vec<String> = buffer.direct_embeds.borrow().iter().cloned().collect();
                stack.extend(targets);
            }
        }
        false
    }

    fn can_edit(&self, embed: &EmbedRef, id: &str, depth: usize) -> bool {
        if depth == 0 || depth > 2 || embed_has_fragment(embed) {
            return false;
        }
        if id == self.owner_id || self.reaches_editable(id, &self.owner_id) {
            return false;
        }
        self.state.buffer(id).is_some_and(|buffer| {
            buffer.loaded.get() && buffer.load_error.get_untracked().is_none()
        })
    }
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
            let summaries = self.state.summaries.get_untracked();
            let summary = embed_target(&summaries, embed);
            let id = embed_target_id(embed)
                .map(str::to_owned)
                .or_else(|| summary.map(|summary| summary.id.clone()))
                .unwrap_or_default();
            let kind = summary
                .map(|summary| summary.content_type.clone())
                .unwrap_or_default();
            return EmbedState::Resolved(EmbedContent {
                id,
                title,
                kind,
                ..EmbedContent::default()
            });
        }
        let mut state = self
            .embeds
            .with(|cache| cache.get(&key).map(|entry| entry.state.clone()))
            .unwrap_or(EmbedState::Unresolved);
        // A loaded buffer is the live copy of the target. A read-only preview
        // (depth 3, fragment, or a cycle) follows edits made in the same
        // buffer without waiting for the target's next saved revision.
        if let EmbedState::Resolved(content) = &mut state
            && !content.id.is_empty()
            && let Some(buffer) = self.state.buffer(&content.id)
            && buffer.loaded.get()
            && buffer.load_error.get_untracked().is_none()
        {
            let text = buffer.text.get_untracked();
            if content.body != text {
                content.body = text;
            }
        }
        state
    }

    fn open(&self, id: &str, title: &str, kind: &str) {
        self.state.open_page(id, title, kind);
    }

    fn is_editable(&self, embed: &EmbedRef, id: &str, depth: usize) -> bool {
        self.can_edit(embed, id, depth)
    }

    fn edit(&self, embed: &EmbedRef, id: &str, depth: usize, path: &str) -> Option<EmbedEdit> {
        if !self.can_edit(embed, id, depth) {
            return None;
        }
        let buffer = self.state.buffer(id)?;
        let owner = buffer.owner.get()?;
        let view = owner.with(|| buffer.embed_view(path));
        let embeds: Rc<dyn EmbedResolver> = Rc::new(FolioEmbedResolver {
            state: self.state.clone(),
            owner_id: id.to_owned(),
            embeds: buffer.embeds,
            titles: buffer.embed_titles,
        });
        let link_state = self.state.clone();
        let links: LinkOpener = Rc::new(move |target: &str, gesture: LinkGesture| {
            link_state.activate_link(target, gesture);
        });
        let change_state = self.state.clone();
        let change_id = id.to_owned();
        let reload_state = self.state.clone();
        let reload_id = id.to_owned();
        let resume_state = self.state.clone();
        let resume_id = id.to_owned();
        Some(EmbedEdit {
            source: buffer.text,
            editor: view.editor,
            host: view.host,
            cells: view.cells,
            titles: self.state.titles.clone(),
            embeds,
            links,
            on_change: Rc::new(move |text| change_state.on_buffer_change(&change_id, text)),
            save_error: buffer.save_error,
            conflict: buffer.conflict,
            reload: Rc::new(move || reload_state.reload_document(&reload_id)),
            resume: Rc::new(move || resume_state.resume_save(&resume_id)),
        })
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

/// The most targets one prefetch pass may read from the source. It bounds the
/// work a single edit can trigger; whatever is left re-resolves on the next
/// pass. The budget is shared by the whole tree of one pass, so nested
/// targets cannot multiply it.
const MAX_PREFETCH_FETCHES: usize = 64;

/// Fills the embed cache for one document and, recursively, for its editable
/// depth 1–2 targets so their own nested embeds resolve too. A target is read
/// only when the list reports a revision the cache has not seen, so a decorate
/// never costs an RPC and an unchanged target is not read again. Nested embeds
/// go to depth 3 for their preview body; depth 4 only gets a title for its
/// link fallback, and its body is never read. Returns whether anything in the
/// tree changed and whether the fetch budget deferred more targets to a later
/// pass.
fn prefetch_embeds(state: &FolioState, id: &str, buffer: &Rc<DocumentBuffer>) -> (bool, bool) {
    let mut visited = BTreeMap::new();
    let mut ancestors = Vec::new();
    let mut budget = MAX_PREFETCH_FETCHES;
    prefetch_tree(
        state,
        id,
        buffer,
        0,
        &mut visited,
        &mut ancestors,
        &mut budget,
    )
}

/// `buffer_depth` is the host-relative depth of `buffer`: 0 for a tab's own
/// editor, 1 for a target embedded directly in it, and 2 for a target embedded
/// in that target. Only depth 1–2 targets are bufferized and recursed into.
#[allow(clippy::too_many_arguments)]
fn prefetch_tree(
    state: &FolioState,
    owner_id: &str,
    buffer: &Rc<DocumentBuffer>,
    buffer_depth: usize,
    visited: &mut BTreeMap<String, usize>,
    ancestors: &mut Vec<String>,
    budget: &mut usize,
) -> (bool, bool) {
    if let Some(seen) = visited.get(owner_id)
        && *seen <= buffer_depth
    {
        return (false, false);
    }
    visited.insert(owner_id.to_owned(), buffer_depth);
    ancestors.push(owner_id.to_owned());
    let (changed, mut deferred) =
        prefetch_one(state, owner_id, buffer, buffer_depth, ancestors, budget);
    if changed {
        buffer.redecorate_all();
    }
    let mut any = changed;
    // A target embedded at host depth 1–2 is editable and recursed into; a
    // deeper target is only a read-only preview in this root, so its own
    // buffer (if another root opened it) is left untouched.
    if buffer_depth < 2 {
        let targets: Vec<String> = buffer.direct_embeds.borrow().iter().cloned().collect();
        for target in targets {
            if ancestors.contains(&target) {
                continue;
            }
            let Some(target_buffer) = state.buffer(&target) else {
                continue;
            };
            let (target_changed, target_deferred) = prefetch_tree(
                state,
                &target,
                &target_buffer,
                buffer_depth + 1,
                visited,
                ancestors,
                budget,
            );
            any |= target_changed;
            deferred |= target_deferred;
        }
    }
    ancestors.pop();
    (any, deferred)
}

fn prefetch_one(
    state: &FolioState,
    owner_id: &str,
    buffer: &Rc<DocumentBuffer>,
    buffer_depth: usize,
    ancestors: &[String],
    budget: &mut usize,
) -> (bool, bool) {
    // Tracked reads: the effect re-runs on a body edit, a list refresh, or an
    // in-app save of an embedded page.
    let body = buffer.text.get();
    let summaries = state.summaries.get();
    let in_app = state.embed_revs.get();
    let old = buffer.embeds.get_untracked();
    let old_titles = buffer.embed_titles.get_untracked();
    let mut cache: BTreeMap<String, EmbedEntry> = BTreeMap::new();
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    let mut direct_targets = BTreeSet::new();
    let mut deferred = false;
    let mut editability_changed = false;
    let mut seen = BTreeSet::new();
    let direct_depth = buffer_depth + 1;
    let mut queue: VecDeque<(EmbedRef, usize)> = embeds_in(&body)
        .into_iter()
        .map(|embed| (embed, direct_depth))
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
                    Some(id) if *budget > 0 => {
                        *budget -= 1;
                        state
                            .source
                            .workspace(id)
                            .ok()
                            .map(|workspace| workspace.page.title)
                    }
                    Some(_) => {
                        deferred = true;
                        None
                    }
                    _ => None,
                },
            };
            if let Some(title) = title.filter(|title| !title.is_empty()) {
                titles.insert(key, title);
            } else if deferred && let Some(old_title) = old_titles.get(&key) {
                titles.insert(key, old_title.clone());
            }
            continue;
        }
        let rev = summary.map(|summary| {
            in_app
                .get(&summary.id)
                .copied()
                .map_or(summary.rev, |rev| rev.max(summary.rev))
        });
        // A fragment embed is read-only, and a target that is an ancestor (self
        // or cyclic embed) would make an in-place editor recursive. Neither is
        // bufferized or marked editable.
        let fragment = embed_has_fragment(&embed);
        let cycle = summary.is_some_and(|summary| ancestors.iter().any(|a| a == &summary.id));
        let editable = depth <= 2 && !fragment && !cycle;
        // An editable target needs its buffer loaded. If it is missing, do not
        // reuse the cached copy: fetch it and install the buffer in the same
        // read.
        let loaded_target = editable
            && summary.is_some_and(|summary| {
                state.buffer(&summary.id).is_some_and(|buffer| {
                    buffer.loaded.get() && buffer.load_error.get_untracked().is_none()
                })
            });
        let reuse = if editable && !loaded_target {
            None
        } else {
            old.get(&key)
                .filter(|entry| entry.rev == rev)
                .map(|entry| entry.state.clone())
        };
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
                if *budget == 0 {
                    deferred = true;
                    // Keep the previous resolution visible until the next pass
                    // replaces it with the newer revision.
                    if let Some(entry) = old.get(&key) {
                        cache.insert(key, entry.clone());
                    }
                    continue;
                }
                *budget -= 1;
                let resolved = resolve_embed(state, &embed, &id, editable);
                // A target that just became an editable buffer changes what
                // this editor can render even when the cached content is the
                // same, so ask the editor to decorate again.
                if editable && !loaded_target && matches!(resolved, EmbedState::Resolved(_)) {
                    editability_changed = true;
                }
                resolved
            }
        };
        if let EmbedState::Resolved(content) = &resolved {
            // The direct-reference set belongs to the document body, not to
            // the root that happened to prefetch it. Even at host depth 3+ the
            // target stays recorded so another root (a tab on this document)
            // can still find and keep its editable buffer.
            if depth == direct_depth && !fragment && !content.id.is_empty() {
                direct_targets.insert(content.id.clone());
            }
            // An editable target's own body is rendered by its buffer's editor
            // with that buffer's cache, which prefetch_tree fills when it
            // recurses into the target. Only read-only previews (depth 3,
            // fragments, cycles) need their nested links resolved in this
            // buffer's cache.
            if !editable && !cycle {
                // A fragment is shown like a depth-3 read-only preview, so its
                // own embeds fall back to depth-4 links.
                let nested_depth = if fragment {
                    depth.max(3) + 1
                } else {
                    depth + 1
                };
                queue.extend(
                    embeds_in(&content.body)
                        .into_iter()
                        .map(|embed| (embed, nested_depth)),
                );
            }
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
    let mut changed = editability_changed;
    if cache != old {
        buffer.embeds.set_if_changed(cache);
        changed = true;
    }
    if titles != old_titles {
        buffer.embed_titles.set_if_changed(titles);
        changed = true;
    }
    let old_editable = buffer.direct_embeds.borrow().clone();
    if direct_targets != old_editable {
        let removed: Vec<String> = old_editable.difference(&direct_targets).cloned().collect();
        *buffer.direct_embeds.borrow_mut() = direct_targets;
        for id in removed {
            if id == owner_id {
                continue;
            }
            state.release_buffer_if_unused(&id);
        }
    }
    (changed, deferred)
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
/// Only an editable depth 1–2 target installs or refreshes a buffer; a
/// read-only preview stays in the cache.
fn resolve_embed(state: &FolioState, embed: &EmbedRef, id: &str, editable: bool) -> EmbedState {
    match state.source.workspace(id) {
        Ok(workspace) => {
            let mut content = embed_content(&workspace.page);
            if let EmbedRef::Fence { spec, .. } = embed
                && content.language.trim().is_empty()
            {
                content.language = spec.language.clone();
            }
            // An editable target is edited in place, so its buffer follows the
            // workspace read: loaded on first sight, and refreshed from the
            // server while the buffer is clean. A dirty draft or an unresolved
            // conflict keeps its text and base revision.
            if editable {
                let buffer = state.buffer_for(id);
                let loaded = buffer.loaded.get() && buffer.load_error.get_untracked().is_none();
                let clean = !buffer.dirty.get() && buffer.conflict.get_untracked().is_none();
                if !loaded || (clean && buffer.rev.get() != workspace.page.rev) {
                    state.apply_workspace_to_buffer(id, workspace);
                }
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
    let title_view = dyn_view(move || {
        let Some(buffer) = title_state.buffer(&title_id) else {
            return div().into_view();
        };
        if buffer.load_error.get().is_some() {
            return div().into_view();
        }
        let draft = buffer.title_draft;
        let error = buffer.title_error;
        let commit_state = title_state.clone();
        let commit_id = title_id.clone();
        let blur_state = title_state.clone();
        let blur_id = title_id.clone();
        // Editing again clears the previous failure.
        let clear_error = buffer.title_error;
        let input = text_input()
            .value(draft)
            .w_full()
            .px(0.0_f32)
            .py(2.0_f32)
            .bg(BG)
            .font_family(sans())
            // The mockup's `display` step (design.md §12, typeScale.display).
            .text_size(30.0_f32)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .on_input(move |_| {
                if clear_error.get_untracked().is_some() {
                    clear_error.set(None);
                }
            })
            .on_submit(move |text| commit_state.commit_title(&commit_id, text))
            .on_focus_change(move |focused| {
                if !focused {
                    let text = draft.get_untracked();
                    blur_state.commit_title(&blur_id, &text);
                }
            });
        let mut column = div().flex().flex_col().w_full().mb(18.0_f32).child(input);
        if let Some(message) = error.get() {
            column = column.child(
                text(message)
                    .font_family(sans())
                    .text_size(12.0_f32)
                    .text_color(DANGER)
                    .mt(6.0_f32),
            );
        }
        column.into_view()
    });
    let conflict_state = state.clone();
    let conflict_id = id.to_owned();
    let conflict_view = dyn_view(move || {
        let Some(buffer) = conflict_state.buffer(&conflict_id) else {
            return div().into_view();
        };
        let Some(conflict) = buffer.conflict.get() else {
            return div().into_view();
        };
        conflict_notice(&conflict_state, &conflict_id, &conflict).into_view()
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(load_view)
        .child(save_view)
        .child(title_view)
        .child(conflict_view)
}

/// The quiet revision-conflict notice above the body (FR-25). It is not an
/// error: the server answered, so no danger color, and Folio does not resolve
/// the conflict (D-42/C-11) — it only lists the fields and offers the two
/// explicit actions.
fn conflict_notice(state: &FolioState, id: &str, conflict: &Conflict) -> Div {
    let reload_state = state.clone();
    let reload_id = id.to_owned();
    let resume_state = state.clone();
    let resume_id = id.to_owned();
    let fields = conflict
        .fields
        .iter()
        .map(|field| field.label())
        .collect::<Vec<_>>()
        .join("・");
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .px(12.0_f32)
        .py(7.0_f32)
        .mb(12.0_f32)
        .rounded(6.0_f32)
        .bg(SURFACE)
        .child(
            text("別の端末で更新されました（解決はノードアプリ）")
                .font_family(sans())
                .text_size(12.0_f32)
                .text_color(TEXT_MUTED),
        );
    if !fields.is_empty() {
        row = row.child(
            text(format!("競合: {fields}"))
                .font_family(sans())
                .text_size(12.0_f32)
                .text_color(TEXT_FAINT),
        );
    }
    // The safe action (take the server's copy) comes first; the destructive
    // one names its consequence instead of reading like a retry or a merge.
    row.child(div().flex_1())
        .child(conflict_action("読み直す", move || {
            reload_state.reload_document(&reload_id)
        }))
        .child(conflict_action(
            "この端末の下書きで上書き",
            move || resume_state.resume_save(&resume_id),
        ))
}

/// A quiet text action for the conflict notice; no danger color. The hit area
/// stays at the 28px minimum even though the label is small (design.md §10.3).
fn conflict_action(label: &str, click: impl Fn() + 'static) -> Div {
    div()
        .h(28.0_f32)
        .px(8.0_f32)
        .rounded(5.0_f32)
        .flex()
        .items_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |_| click())
        .child(
            text(label.to_owned())
                .font_family(sans())
                .text_size(12.0_f32)
                .text_color(TEXT_MUTED),
        )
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

/// The same-title chooser (design.md §9). Candidates are told apart by their
/// excerpt, not by repeating the page name, and a row opens the page directly.
/// The overlay takes focus while it is open, so the editor behind it receives
/// no keys; Up/Down move the highlight, Enter opens it and Esc dismisses.
///
/// Deferred: the "今後もこのページを開く" checkbox that would normalize the
/// clicked link to `[[id:<hex>|<label>]]` as one undoable edit. It needs the
/// clicked link's byte range carried from the editor through [`LinkOpener`],
/// which is a wider change than this fix.
fn chooser_view(state: &FolioState) -> View {
    let Some(chooser) = state.chooser.get() else {
        return div().into_view();
    };
    let selected = state.chooser_selected.get();
    let mut rows = div().flex().flex_col().w_full().p(6.0_f32).gap(2.0_f32);
    for (index, summary) in chooser.candidates.iter().enumerate() {
        let open_state = state.clone();
        let id = summary.id.clone();
        let title = summary.title.clone();
        let kind = summary.content_type.clone();
        let gesture = chooser.gesture;
        let is_selected = index == selected;
        let excerpt = if summary.excerpt.trim().is_empty() {
            "（空のページ）".to_owned()
        } else {
            summary.excerpt.clone()
        };
        rows = rows.child(
            div()
                .w_full()
                .px(12.0_f32)
                .py(10.0_f32)
                .rounded(6.0_f32)
                .bg(if is_selected {
                    SURFACE_HOVER
                } else {
                    rgba(0x00000000)
                })
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .on_click(move |event| {
                    event.stop_propagation();
                    open_state.chooser.set(None);
                    open_state.open_with_gesture(&id, &title, &kind, gesture);
                    open_state.focus_active_editor();
                })
                .child(
                    text(excerpt)
                        .font_family(sans())
                        .text_size(13.0_f32)
                        .text_color(TEXT_MUTED),
                ),
        );
    }
    let dismiss = state.clone();
    let key_state = state.clone();
    let overlay = node_ref();
    let count = chooser.candidates.len();
    let gesture = chooser.gesture;
    let candidates = chooser.candidates.clone();
    let view = div()
        .absolute()
        .left(0.0_f32)
        .top(0.0_f32)
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x08080acc))
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.chooser.set(None);
            dismiss.focus_active_editor();
        })
        .on_key_down(move |event| {
            // A modal chooser owns the keyboard: stopping the event here keeps
            // every key away from the editor and the shell behind it.
            event.stop_propagation();
            event.prevent_default();
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    key_state.chooser.set(None);
                    key_state.focus_active_editor();
                }
                Key::Named(NamedKey::Enter) => {
                    let index = key_state
                        .chooser_selected
                        .get_untracked()
                        .min(count.saturating_sub(1));
                    if let Some(summary) = candidates.get(index) {
                        key_state.chooser.set(None);
                        key_state.open_with_gesture(
                            &summary.id,
                            &summary.title,
                            &summary.content_type,
                            gesture,
                        );
                        key_state.focus_active_editor();
                    }
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let index = (key_state.chooser_selected.get_untracked() + 1)
                        .min(count.saturating_sub(1));
                    key_state.chooser_selected.set(index);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    let index = key_state.chooser_selected.get_untracked().saturating_sub(1);
                    key_state.chooser_selected.set(index);
                }
                _ => {}
            }
        })
        .child(
            div()
                .w(420.0_f32)
                .bg(ELEVATED)
                .rounded(10.0_f32)
                .child(rows),
        )
        .into_view();
    // `into_view` has bound the ref; focus now so the overlay is the key target
    // from the next update on.
    overlay.focus();
    view
}

fn handle_key(state: &FolioState, event: &KeyboardEvent) {
    let ctrl = event.modifiers.ctrl;
    let alt = event.modifiers.alt;
    if state.chooser.get_untracked().is_some() && event.key == Key::Named(NamedKey::Escape) {
        event.prevent_default();
        state.chooser.set(None);
        state.focus_active_editor();
    } else if ctrl && event.key.is_char('w') {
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
    } else if ctrl && event.key.is_char('t') {
        event.prevent_default();
        state.open_home();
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
    use serde_json::{Value, json};

    type Normalizer = Box<dyn Fn(&str) -> String>;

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
        save_attempts: Cell<usize>,
        workspace_calls: Cell<usize>,
        next_page: Cell<usize>,
        session: RefCell<Option<SessionFile>>,
        frecency: RefCell<Vec<FrecencyEntry>>,
        fail_save: Cell<bool>,
        fail_load: Cell<bool>,
        fail_refresh: Cell<bool>,
        fail_create: Cell<bool>,
        fail_title: Cell<bool>,
        conflict_title: Cell<bool>,
        /// A body save answers 409 `revision_conflict` with the fields below.
        conflict_save: Cell<bool>,
        conflict_fields: RefCell<Vec<&'static str>>,
        conflict_shape: Cell<ConflictShape>,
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
                title_updates: RefCell::new(Vec::new()),
                save_attempts: Cell::new(0),
                workspace_calls: Cell::new(0),
                next_page: Cell::new(0),
                session: RefCell::new(None),
                frecency: RefCell::new(Vec::new()),
                fail_save: Cell::new(false),
                fail_load: Cell::new(false),
                fail_refresh: Cell::new(false),
                fail_create: Cell::new(false),
                fail_title: Cell::new(false),
                conflict_title: Cell::new(false),
                conflict_save: Cell::new(false),
                conflict_fields: RefCell::new(vec!["body"]),
                conflict_shape: Cell::new(ConflictShape::Store),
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

        fn summary(&self, id: &str) -> Summary {
            self.summaries
                .borrow()
                .iter()
                .find(|summary| summary.id == id)
                .cloned()
                .unwrap_or_else(|| panic!("missing summary {id}"))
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

        fn save(&self, id: &str, rev: u64, body: &str) -> Result<Content, SourceError> {
            self.save_attempts.set(self.save_attempts.get() + 1);
            if self.fail_save.get() {
                self.status.set(Source::Offline);
                return Err(SourceError::plain("offline save"));
            }
            self.status.set(Source::Server);
            if self.conflict_save.get() {
                return Err(self.conflict_error(id, &self.conflict_fields.borrow()));
            }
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
            let workspace = workspaces
                .get_mut(id)
                .ok_or_else(|| SourceError::plain("missing"))?;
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
            self.title_updates
                .borrow_mut()
                .push((id.to_owned(), rev, title.to_owned()));
            let mut workspaces = self.workspaces.borrow_mut();
            let workspace = workspaces
                .get_mut(id)
                .ok_or_else(|| SourceError::plain("missing"))?;
            workspace.page.rev = rev + 1;
            workspace.page.title = title.to_owned();
            let content = workspace.page.clone();
            if let Some(existing) = self
                .summaries
                .borrow_mut()
                .iter_mut()
                .find(|summary| summary.id == id)
            {
                *existing = Summary::from(&content);
            }
            Ok(content)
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
        click_node(ui, button);
    }

    /// Clicks `needle` in one editor row of `id`'s body. The point is found by
    /// scanning the line so it lands on the glyphs, not on the row's empty width.
    fn click_editor_text(
        ui: &mut Ui,
        state: &FolioState,
        id: &str,
        row: usize,
        needle: &str,
        modifiers: Modifiers,
    ) {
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
        for pressed in [true, false] {
            ui.handle_event(WindowEvent::PointerButton {
                position: point,
                button: PointerButton::Primary,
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
            "# Fresh Page\n\n"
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
    fn a_page_created_by_new_page_can_be_renamed() {
        let source = FakeSource::new(&[]);
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        state.new_page();
        ui.update();
        let id = state.active_id().expect("the new page is active");
        let buffer = buffer_of(&state, &id);
        assert_eq!(buffer.text.get_untracked(), "# 無題のページ\n\n");

        submit_title(&mut ui, &state, &id, "Renamed");

        assert_eq!(state.tabs.get_untracked()[0].title, "Renamed");
        assert_eq!(buffer.text.get_untracked(), "# Renamed\n\n");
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
        assert_eq!(buffer_of(&state, &id).text.get_untracked(), "# Renamed\n\n");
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
            summary.created = match summary.id.as_str() {
                "b" => "2026-01-01",
                "a" | "c" => "2026-01-02",
                _ => "",
            }
            .to_owned();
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
            "# Dup\n\n",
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

        click_icon_button(&mut ui, &icons::LINK_2.ch.to_string());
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

        shortcut(&mut ui, "t");
        assert_eq!(
            state.tabs.get_untracked().len(),
            2,
            "Ctrl+T focuses the existing home tab"
        );
        assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));

        click_text_with(&mut ui, "Two", Modifiers::default());
        assert_eq!(state.active_id().as_deref(), Some("p2"));
        assert_eq!(state.tabs.get_untracked().len(), 2);
        assert!(
            state
                .tabs
                .get_untracked()
                .iter()
                .all(|tab| tab.id != HOME_TAB_ID),
            "opening a page overwrites the temporary home tab"
        );
        assert_eq!(state.tabs.get_untracked()[0].id, "p1");
    }

    #[test]
    fn home_sorts_by_updated_links_and_orphans_with_icon_only_buttons() {
        let source = FakeSource::new(&[
            ("a", "Alpha", "ex-alpha"),
            ("b", "Beta", "ex-beta"),
            ("c", "Gamma", "ex-gamma"),
        ]);
        source.set_summary_counts("a", 0, 0);
        source.set_summary_counts("b", 3, 1);
        source.set_summary_counts("c", 1, 2);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        shortcut(&mut ui, "t");
        state.close_tab_by_id("a");
        ui.update();

        let text = visible_text();
        assert_eq!(
            order_of(&text, &["Alpha", "Beta", "Gamma"]),
            vec!["Alpha", "Beta", "Gamma"],
            "updated keeps the server's newest-first order"
        );
        assert!(!text.contains("更新順"), "sort buttons carry no labels");

        click_icon_button(&mut ui, &icons::LINK_2.ch.to_string());
        ui.update();
        let text = visible_text();
        assert_eq!(
            order_of(&text, &["Alpha", "Beta", "Gamma"]),
            vec!["Beta", "Gamma", "Alpha"]
        );

        click_icon_button(&mut ui, &icons::BLOCK.ch.to_string());
        ui.update();
        let text = visible_text();
        assert!(text.contains("Alpha"), "{text}");
        assert!(!text.contains("Beta"), "{text}");
        assert!(!text.contains("Gamma"), "{text}");

        let selected = click_icon_button_node(&icons::BLOCK.ch.to_string());
        with_doc(|document| {
            assert_eq!(document.nodes[selected].computed.background, SURFACE_RAISED)
        });
        let other = click_icon_button_node(&icons::SORT.ch.to_string());
        with_doc(|document| assert_ne!(document.nodes[other].computed.background, SURFACE_RAISED));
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
        });
        let state = FolioState::new(source.clone(), false);
        let tabs = state.tabs.get_untracked();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, HOME_TAB_ID);
        assert_eq!(tabs[1].id, "p1");
        assert_eq!(source.workspace_calls.get(), 1, "only the page is loaded");
        assert_eq!(state.active_id().as_deref(), Some(HOME_TAB_ID));
    }
}
