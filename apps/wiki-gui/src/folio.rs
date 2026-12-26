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
    AttachmentContent, CollectionContent, CollectionItem, EditorOptions, EmbedContent, EmbedEdit,
    EmbedRef, EmbedResolver, EmbedState, FindHighlights, LinkActivation, LinkClick, LinkGesture,
    LinkOpener, TitleSet, editor_view, embed_cache_key, embed_has_fragment, embeds_in, hash_of,
    intrinsic_embed_state, title_set,
};
use crate::folio_cards::{
    LinkRows, PageCard, TwoHopRow, card_grid_with_gesture, column_count, dedupe_links, grid_width,
    link_region,
};
use crate::folio_theme::*;
use crate::save_worker::{SaveEvent, SaveRunner};
use crate::source::{
    Attribute, ConflictField, attribute as source_attribute, attribute_string, excerpt_of,
};
use crate::subscribe_worker::{
    EmptySubscriptionRunner, SubscriptionChange, SubscriptionCheckpoint, SubscriptionEvent,
    SubscriptionRunner, ThreadedSubscriptionRunner,
};
use crate::write::{
    OperationReceipt, PendingWrite, WriteBasis, WriteLog, WriteOperation, WritePlan, WriteReceipt,
    WriteStatus,
};
use harmion_wiki_core::{
    SearchOptions, find_matches as find_page_matches, replace_all as replace_page_all,
    replacement_for as replace_page_match,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Deref;
use std::time::{SystemTime, UNIX_EPOCH};
use time::{Date, Month, OffsetDateTime, UtcOffset, Weekday};

const TOP_BAR_HEIGHT: f32 = 42.0;
/// One `j` / `k` page scroll step in logical pixels.
const KEY_SCROLL_STEP: f32 = 72.0;
const BODY_WIDTH: f32 = 800.0;
const BODY_PADDING: f32 = 24.0;
/// The widest a breakout block grows past the column on each side. The mockup
/// (`attachments.elyx`) puts a 960px block in the 800px column of a 1440px
/// window, so 80px per side; a narrower window shrinks it to the free margin.
const BREAKOUT_MAX: f32 = 80.0;
const AUTOSAVE_DELAY_MS: u64 = 800;
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const MAX_RETRY_DELAY_MS: u64 = 8_000;
/// How often a deferred external update checks whether the IME composition
/// that postponed it has ended.
const PREEDIT_SETTLE_MS: u64 = 50;
/// The temporary home tab (design §6). The colon makes it impossible to
/// collide with a ContentId (canonical ids are hex; fixtures use `p-...`).
const HOME_TAB_ID: &str = "folio:home";
const HOME_TAB_TITLE: &str = "ホーム";
/// How many home cards are built up front. A real node has over a thousand
/// pages; building every card (and its excerpt widgets) at once stalls the
/// home tab, so the rest load on demand.
const HOME_PAGE_LIMIT: usize = 60;
/// How many closed tabs are kept for `Ctrl+Shift+T`. Oldest entries fall off.
const MAX_CLOSED_TABS: usize = 50;

/// The home's sort mode. The three buttons are icons only (design §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeSort {
    Frecency,
    Linked,
    Orphan,
}

/// Why the last save attempt failed, as far as the status popover reports it.
///
/// The save layer classifies a transport failure and a server failure with an
/// unknown outcome into the same `SourceError` kind (`Unknown`), so the raw
/// message is the only place to tell them apart without changing the source
/// boundary. Unreachable stays an offline dot; a server-side failure is the
/// needs-intervention dot; an unknown outcome that the worker is resending is
/// the retry-waiting dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveProblemKind {
    Unreachable,
    Retrying,
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SaveProblem {
    kind: SaveProblemKind,
    /// Human-readable short reason.
    summary: String,
    /// The raw error body kept for the detail view and the copy action.
    raw: String,
    http_status: Option<u16>,
    attempts: u32,
    last_attempt: Option<OffsetDateTime>,
    /// Set when 「再試行を中止（ローカル下書きを保持）」 stopped automatic retries.
    stopped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    Normal,
    Saving,
    Retrying,
    Error,
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StatusSnapshot {
    kind: StatusKind,
    header: &'static str,
    badge: &'static str,
    target: &'static str,
    pending: usize,
    error_summary: Option<String>,
    problem: Option<SaveProblem>,
    can_retry: bool,
    can_stop: bool,
}

/// Result of checking a cached basis before building a write plan.
enum BasisOutcome {
    Proceed,
    AlreadyStored,
    Conflict,
    Unverified,
}

#[derive(Clone, Copy, Debug)]
enum BasisIntent {
    /// A cached basis must be checked before a new plan.
    BeforePlan,
    /// A `410` proved the previous plan was not accepted; rebuild it.
    AfterExpired {
        allow_conflicted: bool,
        allow_basis_retry: bool,
    },
    /// The explicit overwrite uses the current basis even if the body differs.
    Overwrite,
}

#[derive(Clone)]
struct PendingBasis {
    check_id: u64,
    intent: BasisIntent,
}

const PALETTE_SEARCH_DEBOUNCE_MS: u64 = 120;
const PALETTE_EMPTY_LIMIT: usize = 20;

type TodayClock = Rc<dyn Fn() -> Date>;

/// Opens a Content in the external editor. The default goes through
/// [`neovide::Manager`] (Neovide / Neovim); tests replace it with a probe.
type EditorOpen = dyn Fn(&str, &str) -> Result<neovide::OpenOutcome, String>;

/// Truncate to `max` characters and append an ellipsis only when something
/// was removed. Character-based so Japanese titles and excerpts are not cut
/// in the middle of a code point.
/// Conservative wide-glyph test for fitting UI text (CJK, kana, hangul,
/// full-width forms and emoji take a full em).
fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd
    )
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let out = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

/// Fits one line of UI text into `max_width` with an ellipsis. Wide (CJK)
/// glyphs are measured at a full em and narrow ones conservatively at 58%;
/// this keeps a long tab title from running under the close button.
fn fit_chars(text: &str, max_width: f32, size: f32) -> String {
    let mut used = 0.0f32;
    let mut out = String::new();
    for ch in text.chars() {
        let width = if is_wide_char(ch) { size } else { size * 0.58 };
        if used + width > max_width {
            out.push('…');
            return out;
        }
        used += width;
        out.push(ch);
    }
    out
}

/// The view metadata for one tab. The text and its save state live in the
/// [`DocumentBuffer`] for [`FolioTab::id`].
#[derive(Clone)]
struct FolioTab {
    id: String,
    title: String,
    kind: String,
    history: Vec<String>,
    /// One scroll offset per history entry, captured just before leaving it.
    history_scroll: Vec<f32>,
    history_index: usize,
    /// This tab's view identity. The shared `DocumentBuffer` keys the tab
    /// body's editor handles by it, so two windows showing the same page have
    /// separate editors over one text signal.
    view_id: String,
    /// Folded list-item line starts for this tab's view of the document.
    /// Folding is view state: it is not persisted and not part of undo.
    folded: Signal<Vec<usize>>,
}

/// A link whose title matches more than one page, waiting for the user to
/// choose (design.md §9). `candidates` is ordered deterministically.
#[derive(Clone)]
struct TitleChooser {
    gesture: LinkGesture,
    /// The linked page name shown as the dialog title.
    title: String,
    /// Heading fragment of the clicked link, applied after the chosen page opens.
    fragment: Option<String>,
    candidates: Vec<Summary>,
    /// The host body document the clicked link came from.
    source_id: String,
    /// The clicked link's location, for the "open this page from now on" edit.
    link: Option<LinkClick>,
}

/// The page waiting for delete confirmation.
#[derive(Clone)]
struct DeleteTarget {
    id: String,
    title: String,
}

/// A workspace read that arrived while the buffer's editor was composing. Its
/// body replacement waits until the composition settles.
struct PendingWorkspace {
    workspace: Workspace,
    reload: bool,
    /// The buffer's edit generation when the read was held. Any edit while it
    /// waits invalidates the held body so a late install cannot erase what the
    /// user typed after the composition settled.
    generation: u64,
}

/// One subscription change held back until a pending write settles or an IME
/// composition ends. Only the newest event per Content is kept.
#[derive(Clone)]
struct DeferredSubscription {
    sequence: u64,
    change: SubscriptionChange,
    summary: Option<Summary>,
}

/// Chunks accumulated between snapshot_begin and snapshot_end. Nothing here is
/// published to the visible list or buffers until the end event arrives.
#[derive(Clone, Default)]
struct SubscriptionSnapshot {
    items: Vec<(Content, Option<Summary>)>,
}
/// One attachment opened in the full-screen viewer.
#[derive(Clone, Debug)]
struct LightboxImage {
    name: String,
    bytes: Arc<[u8]>,
    width: Option<u32>,
    height: Option<u32>,
}

/// The editor handles of one embedded occurrence of a target. Each embed
/// place gets its own handles; only the target's text signal is shared.
#[derive(Clone)]
struct EmbedView {
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
}

/// The view-local editor handles of one surface (a tab body or an embed
/// occurrence) showing a document. The text, revision and save state stay in
/// the shared [`DocumentBuffer`]; these handles are per surface.
#[derive(Clone)]
struct BufferView {
    editor: EditorRef,
    host: NodeRef,
    cells: Rc<RefCell<Vec<NodeRef>>>,
    /// The scrolling body container, used to anchor scroll when pending
    /// attachments resolve.
    scroll: NodeRef,
}

impl BufferView {
    fn new() -> Self {
        Self {
            editor: editor_ref(),
            host: node_ref(),
            cells: Rc::new(RefCell::new(Vec::new())),
            scroll: node_ref(),
        }
    }
}

/// The editing state of one open `ContentId`.
///
/// The `Signal<String>` is bound to a dedicated `text_editor` node so that
/// undo history, the bound text and the save state belong to the document,
/// not to whichever tab happens to be active. The body's editor handles are
/// per tab/window view (`ViewState`); the first view registered for a buffer
/// is also exposed through `Deref` as the buffer's primary handles so a single
/// window keeps its existing shape.
struct DocumentBuffer {
    text: Signal<String>,
    /// The handles of the first view that mounted this buffer. Every other
    /// window/tab showing the same document gets its own [`BufferView`].
    primary: Rc<BufferView>,
    /// View handles keyed by the tab's view id.
    views: RefCell<BTreeMap<String, Rc<BufferView>>>,
    /// Whether the primary handles have been given to the first mounting view.
    /// After that, a buffer with no views left (e.g. a pinned dirty buffer)
    /// gives the next view fresh handles instead of reusing disposed ones.
    primary_assigned: Cell<bool>,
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
    /// The committed content type of this Content, used to restore a tab's kind
    /// when a loaded buffer is opened in a window that has no tab for it yet.
    saved_kind: RefCell<String>,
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
    /// The last basis confirmed by a receipt or a live read. A plan captures
    /// this token; newer edits never change a plan already sent.
    basis: RefCell<WriteBasis>,
    /// The request id of the plan managing this Content, when one is pending.
    pending_write: RefCell<Option<String>>,
    /// Set when the basis came from a cache or an expired token and must be
    /// checked against a fresh read before a new plan is built.
    basis_needs_check: Cell<bool>,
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
    /// An external workspace update held back while this buffer's editor is in
    /// an IME composition.
    pending_workspace: RefCell<Option<PendingWorkspace>>,
    /// The last text passed to `on_buffer_change`. A programmatic sync from
    /// another view re-fires the editor's `on_change` with the same text; the
    /// duplicate callback is ignored so one edit advances the save generation
    /// once. (The anti-webui bound-signal effect still records an undo step in
    /// the other editor; see the cursor/undo tests.)
    last_change: RefCell<Option<String>>,
    /// Set while a failed heading rewrite is cancelled: the committed body is
    /// restored programmatically, not as new user input.
    restoring_text: Cell<bool>,
    /// The latest save failure shown in the status popover. Cleared on success
    /// or when the buffer is installed from the server.
    save_problem: Signal<Option<SaveProblem>>,
    /// Total failed attempts for the current draft since the last success.
    save_attempts: Cell<u32>,
    /// Set by 「再試行を中止（ローカル下書きを保持）」. Automatic retries,
    /// worker retries and background flushes stay stopped until an explicit
    /// retry (the popover button or Ctrl+S).
    retry_stopped: Cell<bool>,
    /// A subscription delete removed this Content from the list. The draft and
    /// view stay readable, but no autosave or close flush may write it.
    deleted: Cell<bool>,
}

impl Deref for DocumentBuffer {
    type Target = BufferView;

    fn deref(&self) -> &BufferView {
        &self.primary
    }
}

impl DocumentBuffer {
    fn new() -> Self {
        Self {
            text: signal(String::new()),
            primary: Rc::new(BufferView::new()),
            views: RefCell::new(BTreeMap::new()),
            primary_assigned: Cell::new(false),
            embeds: signal(BTreeMap::new()),
            embed_titles: signal(BTreeMap::new()),
            links: signal(Links::default()),
            outline: signal(Vec::new()),
            info: signal(PageInfo::default()),
            saved_body: RefCell::new(String::new()),
            saved_title: RefCell::new(String::new()),
            saved_kind: RefCell::new(String::new()),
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
            basis: RefCell::new(WriteBasis::default()),
            pending_write: RefCell::new(None),
            basis_needs_check: Cell::new(false),
            schedule_token: Cell::new(0),
            prefetch_token: Cell::new(0),
            retry_delay_ms: Cell::new(AUTOSAVE_DELAY_MS),
            meta_stale: Cell::new(false),
            embed_views: RefCell::new(BTreeMap::new()),
            direct_embeds: RefCell::new(BTreeSet::new()),
            owner: Cell::new(None),
            pending_workspace: RefCell::new(None),
            last_change: RefCell::new(None),
            restoring_text: Cell::new(false),
            save_problem: signal(None),
            save_attempts: Cell::new(0),
            retry_stopped: Cell::new(false),
            deleted: Cell::new(false),
        }
    }

    /// Whether this buffer's reactive owner is still alive. Timers and
    /// effects that outlive a release must check this before reading a signal.
    fn is_alive(&self) -> bool {
        self.owner.get().is_some_and(|owner| owner.is_alive())
    }

    /// The editor handles for one tab/window view of this document. The first
    /// view registered uses the primary handles; every further view gets its
    /// own so two windows never share an editor node.
    fn view(&self, view_id: &str) -> Rc<BufferView> {
        let mut views = self.views.borrow_mut();
        if let Some(view) = views.get(view_id) {
            return view.clone();
        }
        let view = if !self.primary_assigned.get() {
            self.primary_assigned.set(true);
            self.primary.clone()
        } else {
            // The view's NodeRef/EditorRef signals must belong to the buffer's
            // own owner, not to whichever effect happened to ask for them
            // (the focus effect, a jump, a drop handler). Otherwise a rerun of
            // that effect disposes the editor handles while the tab stays open.
            let create = || Rc::new(BufferView::new());
            match self.owner.get() {
                Some(owner) => owner.with(create),
                None => create(),
            }
        };
        views.insert(view_id.to_owned(), view.clone());
        view
    }

    /// Every live view's editor handles. Only views still registered in
    /// `views` are included: a disposed primary view must not be handed out
    /// again after its window closed.
    fn all_view_handles(&self) -> Vec<(EditorRef, NodeRef)> {
        self.views
            .borrow()
            .values()
            .map(|view| (view.editor, view.host))
            .collect()
    }

    /// The view handles for one embedded occurrence. The same occurrence keeps
    /// its handles across decorations so focus and selection survive. The
    /// occurrence path includes the view id, so occurrences in different
    /// windows do not collide.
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

    /// Asks every view's body editor and every embedded occurrence to decorate
    /// again. The handles are collected first and the borrow is dropped before
    /// any decorate runs: a self or cyclic embed re-enters `embed_view` from
    /// `decorate_rows`, which would otherwise panic on `borrow_mut`.
    fn redecorate_all(&self) {
        self.prune_embed_views();
        let mut editors: Vec<EditorRef> = self
            .all_view_handles()
            .into_iter()
            .map(|(editor, _)| editor)
            .collect();
        {
            let views = self.embed_views.borrow();
            editors.extend(views.values().map(|view| view.editor));
        }
        for editor in editors {
            editor.redecorate();
        }
    }

    /// Whether any editor bound to this buffer's text is composing.
    fn in_preedit(&self) -> bool {
        let mut editors: Vec<EditorRef> = self
            .all_view_handles()
            .into_iter()
            .map(|(editor, _)| editor)
            .collect();
        {
            let views = self.embed_views.borrow();
            editors.extend(views.values().map(|view| view.editor));
        }
        editors
            .into_iter()
            .any(|editor| editor.with(|data| data.preedit.is_some()).unwrap_or(false))
    }

    /// Forgets every editor handle's undo/redo history. A clean install from an
    /// external update or a conflict reload must not leave the previous body
    /// one Ctrl+Z away, and `EditorRef` has no clear method, so this reaches the
    /// editor data through the host node.
    fn clear_history(&self) {
        anti_webui::core::reactive::untrack(|| {
            let mut hosts: Vec<NodeRef> = self
                .all_view_handles()
                .into_iter()
                .map(|(_, host)| host)
                .collect();
            {
                let views = self.embed_views.borrow();
                hosts.extend(views.values().map(|view| view.host));
            }
            for host in hosts {
                let Some(node) = host.get() else {
                    continue;
                };
                anti_webui::core::tree::with_doc(|document| {
                    if let Some(editor) = document.get_mut(node).and_then(|node| node.editor_mut())
                    {
                        editor.clear_history();
                    }
                });
            }
        });
    }

    /// Drops embed occurrence handles whose editor node no longer exists, so an
    /// embed removed from the body does not leak handles or stale history.
    fn prune_embed_views(&self) {
        self.embed_views
            .borrow_mut()
            .retain(|_, view| view.editor.with(|_| ()).is_some());
    }

    /// Drops the view-local handles of one tab/window view. Called when a tab
    /// or window closes: the shared document buffer stays for any other view.
    fn discard_view(&self, view_id: &str) {
        self.views.borrow_mut().remove(view_id);
        let marker = format!("@{view_id}/");
        self.embed_views
            .borrow_mut()
            .retain(|path, _| !path.contains(&marker));
    }
}

fn session_tab(tab: &FolioTab) -> SessionTab {
    SessionTab {
        id: tab.id.clone(),
        title: tab.title.clone(),
        kind: tab.kind.clone(),
        scroll: 0.0,
        outline: 0,
    }
}

/// Removes a deleted page's id from one tab's history and keeps the history
/// cursor on the same neighbour. Returns whether the history changed.
fn purge_history(tab: &mut FolioTab, id: &str) -> bool {
    if !tab.history.iter().any(|entry| entry == id) {
        return false;
    }
    let old_index = tab.history_index.min(tab.history.len().saturating_sub(1));
    let removed_before = tab.history[..old_index]
        .iter()
        .filter(|entry| *entry == id)
        .count();
    let scrolls = std::mem::take(&mut tab.history_scroll);
    let kept: Vec<(String, f32)> = tab
        .history
        .drain(..)
        .enumerate()
        .filter(|(_, entry)| entry != id)
        .map(|(index, entry)| (entry, scrolls.get(index).copied().unwrap_or(0.0)))
        .collect();
    for (entry, scroll) in kept {
        tab.history.push(entry);
        tab.history_scroll.push(scroll);
    }
    if tab.history.is_empty() {
        tab.history.push(tab.id.clone());
        tab.history_scroll.push(0.0);
        tab.history_index = 0;
    } else {
        tab.history_index = old_index
            .saturating_sub(removed_before)
            .min(tab.history.len() - 1);
    }
    true
}

/// Whether a tab id belongs to a home tab. The first home tab keeps the
/// historical `folio:home` id; additional home tabs use `folio:home:<view>`.
fn is_home_id(id: &str) -> bool {
    id == HOME_TAB_ID
        || id
            .strip_prefix(HOME_TAB_ID)
            .is_some_and(|rest| rest.starts_with(':'))
}

fn home_tab(id: String, view_id: String) -> FolioTab {
    FolioTab {
        id: id.clone(),
        title: HOME_TAB_TITLE.to_owned(),
        kind: "home".to_owned(),
        history: vec![id],
        history_scroll: vec![0.0],
        history_index: 0,
        view_id,
        folded: signal(Vec::new()),
    }
}

/// One row of the `Ctrl+K` palette (D-54). The palette is one list: a row
/// either opens a page, creates one, opens today's daily, opens settings,
/// opens the home tab, opens the active page in Neovim, copies the active
/// page, or jumps to a heading of the current page.
#[derive(Clone)]
enum PaletteAction {
    Page {
        id: String,
        title: String,
        kind: String,
    },
    Daily {
        date: String,
    },
    Create {
        title: String,
    },
    Settings,
    Home,
    /// Opens the active page in the external editor (D-51 side route).
    Neovim,
    /// Copies the active buffer's Markdown source verbatim.
    CopyPlain,
    /// Copies the active page with embeds expanded and wiki links resolved.
    CopyExpanded,
    /// Copies the active page's `ContentId`.
    CopyId,
    Heading {
        line: usize,
        level: usize,
    },
}

#[derive(Clone)]
struct PaletteItem {
    title: String,
    excerpt: String,
    action: PaletteAction,
    shortcut: Option<&'static str>,
    /// Headings below the top level are indented and muted (palette.elyx).
    nested: bool,
}

/// External-editor command triggers. Like the settings/home commands, only an
/// exact query shows the command row (ASCII case-insensitive).
fn is_neovim_query(query: &str) -> bool {
    matches!(
        query.trim().to_ascii_lowercase().as_str(),
        "neovim" | "nvim" | "neovide" | "ネオビム" | "ネオヴィム"
    )
}

/// Keywords that reveal the pair of copy commands. Both commands are shown
/// together so the user can choose raw or expanded without knowing two
/// different search words.
const COPY_QUERIES: &[&str] = &[
    "コピー",
    "copy",
    "展開",
    "expand",
    "plain",
    "markdown",
    "md",
    "raw",
    "そのまま",
    "そのままコピー",
    "展開して",
    "展開してコピー",
    "expanded",
    "ソース",
    "source",
];

fn is_copy_query(query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    COPY_QUERIES.contains(&query.as_str())
}

/// Keywords that reveal the ContentId copy command. Like the other shell
/// commands it only appears while searching, and the create row stays.
fn is_id_copy_query(query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    matches!(
        query.as_str(),
        "id" | "content id" | "contentid" | "idをコピー" | "コンテンツid" | "コンテンツ id"
    )
}

/// Rewrites wiki links in expanded copy text into their visible names.
/// Internal `[[id:<hex>]]` links use the current Content title; a stored label
/// wins so `[[id:<hex>|表示名]]` becomes `表示名`. Title links become their
/// label or written title. Links inside code fences are already skipped by
/// `parse_links`. Unresolvable internal IDs without a label stay untouched
/// rather than inventing a name.
fn rewrite_copy_links(body: &str, titles: &BTreeMap<String, String>) -> String {
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    for link in harmion_wiki_core::parse_links(body)
        .into_iter()
        .filter(|link| !link.embed)
    {
        let label = link
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty());
        let display = if let Some(id) = link.target.strip_prefix("id:") {
            let id = id.split('#').next().unwrap_or(id).trim();
            if let Some(label) = label {
                Some(label.to_owned())
            } else {
                titles.get(id).cloned()
            }
        } else if let Some(label) = label {
            Some(label.to_owned())
        } else {
            let title = link
                .target
                .split('#')
                .next()
                .unwrap_or(link.target.as_str())
                .trim();
            (!title.is_empty()).then(|| title.to_owned())
        };
        let Some(display) = display else {
            continue;
        };
        replacements.push((link.start, link.end, display));
    }
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    for (start, end, display) in replacements {
        if start < cursor || end > body.len() || start > end {
            continue;
        }
        out.push_str(&body[cursor..start]);
        out.push_str(&display);
        cursor = end;
    }
    out.push_str(&body[cursor..]);
    out
}

/// A tab that was closed in any window, kept for `Ctrl+Shift+T` (design §3,
/// text-buffer §8). Shared by every window and persisted with the session.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ClosedTab {
    id: String,
    title: String,
    kind: String,
    /// The window it was closed in, so Ctrl+Shift+T reopens it there.
    window_id: Option<u64>,
}

/// One open window's reactive tab state, registered with the shared core so
/// buffer reachability is process-wide.
#[derive(Clone)]
struct WindowRegistry {
    id: u64,
    tabs: Signal<Vec<FolioTab>>,
    active: Signal<usize>,
}

/// The state shared by every window in the process: the data source, the
/// document buffers (the single source of truth per `ContentId`), and the
/// caches derived from them (design §3, text-buffer §2). A window never owns
/// any of this; it only points at a `ContentId`.
#[derive(Clone)]
pub(crate) struct FolioCore {
    source: Rc<dyn WikiSource>,
    snapshot: bool,
    summaries: Signal<Vec<Summary>>,
    status: Signal<Source>,
    buffers: Rc<RefCell<BTreeMap<String, Rc<DocumentBuffer>>>>,
    /// The newest revision this session wrote for a `ContentId`. An in-app save
    /// bumps it so embeds of that page re-resolve before the next list refresh.
    embed_revs: Signal<BTreeMap<String, u64>>,
    /// Bumped when a prefetch pass stops at its fetch budget so the effect runs
    /// another pass until every target is resolved.
    prefetch_pass: Signal<u64>,
    /// Per-(owner page, embed key) rerun counters. The prefetch effect tracks
    /// this map; a rerun bumps its key so the interpreter is called again.
    interpreter_reruns: Signal<BTreeMap<String, u64>>,
    titles: TitleSet,
    /// Frecency per `ContentId` (D-54), kept in memory and written to the cache.
    frecency: Signal<Vec<FrecencyEntry>>,
    /// Local date for "today", refreshed at use and at local midnight. A signal
    /// so tests can pin it through the injected clock.
    today: Signal<Date>,
    clock: TodayClock,
    /// Closed-tab history shared by every window (`Ctrl+Shift+T`).
    closed_tabs: Signal<Vec<ClosedTab>>,
    /// The tabs signals of every open window, used to decide whether a buffer
    /// is still reachable (and therefore whether its `ViewState` can be freed).
    windows: RefCell<Vec<WindowRegistry>>,
    next_window_id: Cell<u64>,
    next_view_id: Cell<u64>,
    /// Prevents recursive buffer release while a release pass is flushing or
    /// disposing buffers.
    releasing: Cell<bool>,
    /// Shared external-editor opener. The palette command uses this for the
    /// active Content; tests install a probe.
    editor_opener: Rc<RefCell<Box<EditorOpen>>>,
    /// At most one pending logical write per Content. The plan is the exact
    /// request that may be retried; it is shared by every window viewing the
    /// same DocumentBuffer.
    writes: Rc<RefCell<BTreeMap<String, PendingWrite>>>,
    /// This GUI's own sent bodies and versions, scoped by source identity.
    write_log: Rc<RefCell<WriteLog>>,
    /// Blocking save I/O and its result channel. The runner never touches UI
    /// state; the UI thread drains results and interprets them.
    save_runner: Rc<dyn SaveRunner>,
    /// A basis read is in progress for a Content, with the intent to resume.
    pending_basis: Rc<RefCell<BTreeMap<String, PendingBasis>>>,
    next_basis_check: Cell<u64>,
    /// Pacing for draining worker results without busy-looping on the UI thread.
    save_pump_scheduled: Cell<bool>,
    save_pump_active: Cell<bool>,
    /// Background subscribe/resume worker and its plain event channel.
    subscription_runner: Rc<dyn SubscriptionRunner>,
    subscription_condition: String,
    subscription_checkpoint: RefCell<Option<SubscriptionCheckpoint>>,
    /// True when the connected server has no subscribe/resume and the explicit
    /// refresh fallback is in use.
    subscription_fallback: Cell<bool>,
    subscription_pump_scheduled: Cell<bool>,
    subscription_pump_active: Cell<bool>,
    /// The last sequence applied from the subscription stream. Receipts do not
    /// advance this; per-Content positions do, so an unrelated save cannot
    /// skip older events for another Content.
    subscription_sequence: Cell<u64>,
    /// Bumped whenever a buffer's save state, pending count or error changes
    /// so the top-right status dot and popover recompute.
    status_version: Signal<u64>,
    subscription_positions: RefCell<BTreeMap<String, u64>>,
    subscription_snapshot: RefCell<Option<SubscriptionSnapshot>>,
    subscription_deferred: RefCell<BTreeMap<String, DeferredSubscription>>,
    subscription_preedit: RefCell<BTreeMap<String, DeferredSubscription>>,
    fallback_refresh_scheduled: Cell<bool>,
}

impl FolioCore {
    fn register_window(&self, id: u64, tabs: Signal<Vec<FolioTab>>, active: Signal<usize>) {
        self.windows
            .borrow_mut()
            .push(WindowRegistry { id, tabs, active });
    }

    fn unregister_window(&self, id: u64) {
        self.windows.borrow_mut().retain(|window| window.id != id);
    }

    /// The tabs of every open window, in window creation order.
    fn all_tabs(&self) -> Vec<FolioTab> {
        let signals: Vec<Signal<Vec<FolioTab>>> = self
            .windows
            .borrow()
            .iter()
            .map(|window| window.tabs)
            .collect();
        signals
            .into_iter()
            .flat_map(|tabs| tabs.get_untracked())
            .collect()
    }

    fn next_window_id(&self) -> u64 {
        let id = self.next_window_id.get();
        self.next_window_id.set(id + 1);
        id
    }

    /// Reuses a saved window id after a restart and keeps new ids above it.
    fn reserve_window_id(&self, id: u64) {
        if self.next_window_id.get() <= id {
            self.next_window_id.set(id + 1);
        }
    }

    /// A fresh view identity for a tab or an embed occurrence. Keeping the view
    /// id in the editor path lets the same document be mounted in several
    /// places without their editor handles colliding.
    fn next_view_id(&self) -> String {
        let id = self.next_view_id.get();
        self.next_view_id.set(id + 1);
        format!("v{id}")
    }

    fn bump_status(&self) {
        self.status_version
            .update(|version| *version = version.wrapping_add(1));
    }

    /// Records a failed save attempt and bumps the status version so the
    /// top-right dot and popover recompute. Attempts are counted per failed
    /// attempt; a success clears them.
    fn record_save_problem(&self, id: &str, kind: SaveProblemKind, raw: &str) {
        let Some(buffer) = self.buffers.borrow().get(id).cloned() else {
            return;
        };
        let attempts = buffer.save_attempts.get().wrapping_add(1);
        buffer.save_attempts.set(attempts);
        let http_status = match kind {
            SaveProblemKind::Server => parse_http_status(raw).or(Some(500)),
            SaveProblemKind::Unreachable | SaveProblemKind::Retrying => parse_http_status(raw),
        };
        buffer.save_problem.set(Some(SaveProblem {
            kind,
            summary: save_problem_summary(kind).to_owned(),
            raw: raw.to_owned(),
            http_status,
            attempts,
            last_attempt: Some(local_now()),
            stopped: false,
        }));
        self.bump_status();
    }

    fn clear_save_problem(&self, id: &str) {
        let Some(buffer) = self.buffers.borrow().get(id).cloned() else {
            return;
        };
        buffer.save_attempts.set(0);
        buffer.retry_stopped.set(false);
        if buffer.save_problem.get_untracked().is_some() {
            buffer.save_problem.set(None);
        }
        self.bump_status();
    }
}

#[derive(Clone)]
pub(crate) struct FolioState {
    core: Rc<FolioCore>,
    window_id: u64,
    tabs: Signal<Vec<FolioTab>>,
    active: Signal<usize>,
    /// A failed `list` refresh. Kept separate from a document's save error.
    refresh_error: Signal<Option<String>>,
    /// A failed `create_page`. Kept separate from a document's save error.
    new_page_error: Signal<Option<String>>,
    /// A failed image drop (unsupported file, over 10 MiB, upload failure).
    attachment_error: Signal<Option<String>>,
    /// The same-title chooser (composition.md §4 / D-58): a link whose title
    /// matches several pages must not silently pick one.
    chooser: Signal<Option<TitleChooser>>,
    chooser_overlay: NodeRef,
    home_sort: Signal<HomeSort>,
    /// The highlighted row of the open `chooser`; reset when it opens.
    chooser_selected: Signal<usize>,
    /// The chooser's "open this page from now on" checkbox.
    chooser_always: Signal<bool>,
    /// `Ctrl+I`: the page info popover is open and owns the keyboard.
    info_open: Signal<bool>,
    info_overlay: NodeRef,
    /// The delete confirmation dialog and its target.
    delete_open: Signal<bool>,
    delete_target: Signal<Option<DeleteTarget>>,
    delete_error: Signal<Option<String>>,
    delete_overlay: NodeRef,
    /// `Ctrl+K`: the palette is open and owns the keyboard.
    palette_open: Signal<bool>,
    palette_query: Signal<String>,
    palette_headings: Signal<bool>,
    palette_items: Signal<Vec<PaletteItem>>,
    palette_selected: Signal<usize>,
    palette_notice: Signal<Option<String>>,
    palette_input: NodeRef,
    /// Invalidates an earlier debounced palette search.
    palette_search_token: Rc<Cell<u64>>,
    /// The calendar overlay under the date display.
    calendar_open: Signal<bool>,
    calendar_month: Signal<Date>,
    calendar_selected: Signal<Date>,
    calendar_overlay: NodeRef,
    /// The attachment shown in the full-screen viewer, if any.
    lightbox: Signal<Option<LightboxImage>>,
    top_hover: Signal<bool>,
    hover_generation: Rc<Cell<u64>>,
    status_dot: NodeRef,
    /// The top-right connection status popover is open. It is a non-modal
    /// disclosure: click, outside click and Esc close it without stopping the
    /// page behind it.
    status_open: Signal<bool>,
    /// The error detail section inside the status popover is expanded.
    status_detail_open: Signal<bool>,
    /// The error log was just copied (the copy button shows a check briefly).
    status_copied: Signal<bool>,
    /// `Ctrl+F` in-page find bar: open, query/replacement, toggles, matches and
    /// the active match index. Non-modal; focus returns to the editor on close.
    find_open: Signal<bool>,
    find_query: Signal<String>,
    find_query_input: NodeRef,
    find_replace: Signal<String>,
    find_replace_input: NodeRef,
    find_focus_replace: Signal<bool>,
    find_case_sensitive: Signal<bool>,
    find_regex: Signal<bool>,
    find_index: Signal<usize>,
    find_error: Signal<Option<String>>,
    find_matches: Signal<Vec<std::ops::Range<usize>>>,
    find_highlights: Signal<FindHighlights>,
    /// Scroll containers of home tabs, keyed by tab id, for `j`/`k` paging.
    home_scrolls: Rc<RefCell<BTreeMap<String, NodeRef>>>,
    root: NodeRef,
    add_button: NodeRef,
    /// The active document whose editor already received focus from the
    /// focus effect. Used so tab title changes do not steal focus again.
    focused_document: Rc<RefCell<Option<String>>>,
    /// The editor handle (tab body or an in-place embed occurrence) that last
    /// held focus, so closing a modal returns to it instead of always jumping to
    /// the tab body.
    last_editor_focus: Rc<RefCell<Option<(String, EditorRef, NodeRef)>>>,
    /// A link fragment waiting for its target tab's editor to mount.
    pending_fragment: Rc<RefCell<Option<(String, String)>>>,
    /// A history entry's scroll offset waiting for its page row to mount.
    pending_scroll: Rc<RefCell<Option<(String, f32)>>>,
    /// Additional windows saved in the session, opened once the first
    /// window's root is built.
    pending_windows: Rc<RefCell<Vec<SessionWindow>>>,
    /// Embed occurrence paths currently showing a pending attachment row.
    pending_attachments: Rc<RefCell<BTreeSet<String>>>,
    /// A close request is waiting for this window's pending saves to settle.
    close_pending: Rc<Cell<bool>>,
    /// Prevents the completion check from recursively flushing while it checks.
    close_checking: Rc<Cell<bool>>,
    /// The window handle captured by the close request, used only when the
    /// close has to be completed after an asynchronous save.
    close_handle: Rc<RefCell<Option<WindowHandle>>>,
}

impl Deref for FolioState {
    type Target = FolioCore;

    fn deref(&self) -> &FolioCore {
        &self.core
    }
}

impl FolioState {
    pub(crate) fn new(source: Rc<dyn WikiSource>, snapshot: bool) -> Self {
        Self::new_with_clock(source, snapshot, Rc::new(local_today))
    }

    #[cfg(test)]
    pub(crate) fn new_with_runner(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        runner: Rc<dyn SaveRunner>,
    ) -> Self {
        Self::new_with_clock_and_runners(source, snapshot, Rc::new(local_today), Some(runner), None)
    }

    #[cfg(test)]
    pub(crate) fn new_with_subscription_runner(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        subscription: Rc<dyn SubscriptionRunner>,
    ) -> Self {
        Self::new_with_clock_and_runners(
            source,
            snapshot,
            Rc::new(local_today),
            None,
            Some(subscription),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_runners(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        save: Rc<dyn SaveRunner>,
        subscription: Rc<dyn SubscriptionRunner>,
    ) -> Self {
        Self::new_with_clock_and_runners(
            source,
            snapshot,
            Rc::new(local_today),
            Some(save),
            Some(subscription),
        )
    }

    fn new_with_clock(source: Rc<dyn WikiSource>, snapshot: bool, clock: TodayClock) -> Self {
        Self::new_with_clock_and_runners(source, snapshot, clock, None, None)
    }

    fn new_with_clock_and_runners(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        clock: TodayClock,
        runner: Option<Rc<dyn SaveRunner>>,
        subscription_runner: Option<Rc<dyn SubscriptionRunner>>,
    ) -> Self {
        let summaries = source.summaries();
        let frecency = source.frecency();
        let today = clock();
        let titles = title_set(
            summaries
                .iter()
                .filter(|summary| summary.is_page())
                .flat_map(|summary| {
                    std::iter::once(summary.title.clone()).chain(summary.aliases.iter().cloned())
                }),
        );
        let closed_tabs = if snapshot {
            Vec::new()
        } else {
            let mut loaded: Vec<ClosedTab> = source
                .session()
                .map(|session| {
                    session
                        .closed_tabs
                        .into_iter()
                        .map(|tab| ClosedTab {
                            id: tab.id,
                            title: tab.title,
                            kind: tab.kind,
                            window_id: tab.window_id,
                        })
                        .collect()
                })
                .unwrap_or_default();
            if loaded.len() > MAX_CLOSED_TABS {
                loaded.drain(0..loaded.len() - MAX_CLOSED_TABS);
            }
            loaded
        };
        let saved_first_id =
            if snapshot {
                None
            } else {
                source
                    .session()
                    .and_then(|session| {
                        session.windows.first().map(|window| window.id).or(
                            if session.tabs.is_empty() {
                                None
                            } else {
                                Some(0)
                            },
                        )
                    })
                    .filter(|id| *id != 0)
            };
        let manager = Rc::new(RefCell::new(neovide::Manager::detect()));
        let editor_opener: Rc<RefCell<Box<EditorOpen>>> =
            Rc::new(RefCell::new(Box::new(move |id: &str, title: &str| {
                manager.borrow_mut().open(id, title)
            })));
        let save_runner: Rc<dyn SaveRunner> =
            runner.unwrap_or_else(|| match source.save_transport() {
                Some(transport) => Rc::new(crate::save_worker::ThreadedSaveRunner::new(
                    transport,
                    Duration::from_millis(AUTOSAVE_DELAY_MS),
                    Duration::from_millis(MAX_RETRY_DELAY_MS),
                )),
                None => Rc::new(crate::save_worker::ImmediateSaveRunner::new(source.clone())),
            });
        let condition = source.subscription_condition();
        let initial_checkpoint = source.subscription_checkpoint(&condition);
        let (subscription_runner, subscription_fallback): (Rc<dyn SubscriptionRunner>, bool) =
            if let Some(runner) = subscription_runner {
                (runner, false)
            } else if let Some(transport) = source.subscription_transport() {
                (
                    Rc::new(ThreadedSubscriptionRunner::new(
                        transport,
                        condition.clone(),
                        initial_checkpoint.clone(),
                        Duration::from_millis(AUTOSAVE_DELAY_MS),
                        Duration::from_millis(MAX_RETRY_DELAY_MS),
                        1000,
                    )),
                    false,
                )
            } else {
                (Rc::new(EmptySubscriptionRunner), true)
            };
        let core = Rc::new(FolioCore {
            source,
            snapshot,
            summaries: signal(summaries),
            status: signal(Source::Empty),
            buffers: Rc::new(RefCell::new(BTreeMap::new())),
            embed_revs: signal(BTreeMap::new()),
            prefetch_pass: signal(0),
            interpreter_reruns: signal(BTreeMap::new()),
            titles,
            frecency: signal(frecency),
            today: signal(today),
            clock,
            closed_tabs: signal(closed_tabs),
            windows: RefCell::new(Vec::new()),
            next_window_id: Cell::new(0),
            next_view_id: Cell::new(0),
            releasing: Cell::new(false),
            editor_opener,
            writes: Rc::new(RefCell::new(BTreeMap::new())),
            write_log: Rc::new(RefCell::new(WriteLog::default())),
            save_runner,
            pending_basis: Rc::new(RefCell::new(BTreeMap::new())),
            next_basis_check: Cell::new(0),
            save_pump_scheduled: Cell::new(false),
            save_pump_active: Cell::new(false),
            subscription_runner,
            subscription_condition: condition,
            subscription_checkpoint: RefCell::new(initial_checkpoint),
            subscription_fallback: Cell::new(subscription_fallback),
            subscription_pump_scheduled: Cell::new(false),
            subscription_pump_active: Cell::new(false),
            subscription_sequence: Cell::new(0),
            status_version: signal(0),
            subscription_positions: RefCell::new(BTreeMap::new()),
            subscription_snapshot: RefCell::new(None),
            subscription_deferred: RefCell::new(BTreeMap::new()),
            subscription_preedit: RefCell::new(BTreeMap::new()),
            fallback_refresh_scheduled: Cell::new(false),
        });
        core.status.set(core.source.status());
        let state = Self::new_window_state_with_id(core, saved_first_id);
        state.restore_initial();
        state.schedule_midnight_refresh();
        if state.subscription_fallback.get() {
            state.schedule_fallback_refresh();
        } else {
            state.ensure_subscription_pump();
        }
        state
    }

    /// Builds the per-window state for a fresh window attached to the shared
    /// core. Its tabs, history, modals and focus are its own.
    fn new_window_state(core: Rc<FolioCore>) -> Self {
        Self::new_window_state_with_id(core, None)
    }

    fn new_window_state_with_id(core: Rc<FolioCore>, saved_id: Option<u64>) -> Self {
        let window_id = match saved_id {
            Some(id) => {
                core.reserve_window_id(id);
                id
            }
            None => core.next_window_id(),
        };
        let today = core.today.get_untracked();
        let tabs = signal(Vec::new());
        let active = signal(0);
        core.register_window(window_id, tabs, active);
        Self {
            core,
            window_id,
            tabs,
            active,
            refresh_error: signal(None),
            new_page_error: signal(None),
            attachment_error: signal(None),
            chooser: signal(None),
            chooser_overlay: node_ref(),
            chooser_selected: signal(0),
            chooser_always: signal(false),
            info_open: signal(false),
            info_overlay: node_ref(),
            delete_open: signal(false),
            delete_target: signal(None),
            delete_error: signal(None),
            delete_overlay: node_ref(),
            home_sort: signal(HomeSort::Frecency),
            palette_open: signal(false),
            palette_query: signal(String::new()),
            palette_headings: signal(false),
            palette_items: signal(Vec::new()),
            palette_selected: signal(0),
            palette_notice: signal(None),
            palette_input: node_ref(),
            palette_search_token: Rc::new(Cell::new(0)),
            calendar_open: signal(false),
            calendar_month: signal(first_of_month(today)),
            calendar_selected: signal(today),
            calendar_overlay: node_ref(),
            lightbox: signal(None),
            top_hover: signal(false),
            hover_generation: Rc::new(Cell::new(0)),
            status_dot: node_ref(),
            status_open: signal(false),
            status_detail_open: signal(false),
            status_copied: signal(false),
            find_open: signal(false),
            find_query: signal(String::new()),
            find_query_input: node_ref(),
            find_replace: signal(String::new()),
            find_replace_input: node_ref(),
            find_focus_replace: signal(false),
            find_case_sensitive: signal(false),
            find_regex: signal(false),
            find_index: signal(0),
            find_error: signal(None),
            find_matches: signal(Vec::new()),
            find_highlights: signal(FindHighlights::default()),
            home_scrolls: Rc::new(RefCell::new(BTreeMap::new())),
            root: node_ref(),
            add_button: node_ref(),
            focused_document: Rc::new(RefCell::new(None)),
            last_editor_focus: Rc::new(RefCell::new(None)),
            pending_fragment: Rc::new(RefCell::new(None)),
            pending_scroll: Rc::new(RefCell::new(None)),
            pending_windows: Rc::new(RefCell::new(Vec::new())),
            pending_attachments: Rc::new(RefCell::new(BTreeSet::new())),
            close_pending: Rc::new(Cell::new(false)),
            close_checking: Rc::new(Cell::new(false)),
            close_handle: Rc::new(RefCell::new(None)),
        }
    }

    /// Recomputes today from the injected clock. Called whenever a date-based
    /// action is used so a long-lived window does not stay on yesterday.
    fn refresh_today(&self) {
        let today = (self.clock)();
        if self.today.get_untracked() != today {
            self.today.set(today);
        }
    }

    fn schedule_midnight_refresh(&self) {
        let state = self.clone();
        set_timeout(
            Duration::from_millis(millis_until_next_local_midnight()),
            move || {
                state.refresh_today();
                state.schedule_midnight_refresh();
            },
        );
    }

    fn restore_initial(&self) {
        // Snapshot mode is deterministic: it must not depend on whatever session
        // was left behind in the user's cache.
        if !self.snapshot
            && let Some(session) = self.source.session()
        {
            let mut windows = session.windows;
            if windows.is_empty() && !session.tabs.is_empty() {
                windows.push(SessionWindow {
                    id: 0,
                    tabs: session.tabs,
                    active: session.active,
                });
            }
            let mut pending = windows.into_iter();
            while let Some(window) = pending.next() {
                if self.restore_window(window) {
                    *self.pending_windows.borrow_mut() = pending.collect();
                    return;
                }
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
                history_scroll: vec![0.0],
                history_index: 0,
                view_id: self.next_view_id(),
                folded: signal(Vec::new()),
            };
            self.tabs.set(vec![tab]);
            self.active.set(0);
            self.persist_session();
        }
    }

    /// Restores one saved window's tabs into this window. Returns false when
    /// the saved window had no tabs.
    fn restore_window(&self, window: SessionWindow) -> bool {
        let mut tabs: Vec<FolioTab> = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for saved in window.tabs {
            if !seen.insert(saved.id.clone()) {
                continue;
            }
            if is_home_id(&saved.id) {
                tabs.push(home_tab(saved.id, self.next_view_id()));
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
                history_scroll: vec![0.0],
                history_index: 0,
                view_id: self.next_view_id(),
                folded: signal(Vec::new()),
            });
        }
        if tabs.is_empty() {
            return false;
        }
        let active = window.active.min(tabs.len() - 1);
        self.tabs.set(tabs);
        self.active.set(active);
        true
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

    /// The tab in this window showing `id`, if any.
    fn tab_for(&self, id: &str) -> Option<FolioTab> {
        self.tabs
            .get_untracked()
            .into_iter()
            .find(|tab| tab.id == id)
    }

    /// The buffer and the editor handles of this window's view of `id`.
    /// Window-specific actions must use these instead of the buffer's primary
    /// view, which belongs to whichever window mounted it first.
    fn view_for_id(&self, id: &str) -> Option<(Rc<DocumentBuffer>, Rc<BufferView>)> {
        let tab = self.tab_for(id)?;
        let buffer = self.buffer(id)?;
        let view = buffer.view(&tab.view_id);
        Some((buffer, view))
    }

    /// The buffer and view handles of this window's active tab.
    fn active_view(&self) -> Option<(String, Rc<DocumentBuffer>, Rc<BufferView>)> {
        let id = self.active_id_untracked()?;
        let (buffer, view) = self.view_for_id(&id)?;
        Some((id, buffer, view))
    }

    /// Drops a tab/window view's handles from every buffer. Embed occurrences
    /// are keyed by the owner tab's view id, so a view's embed handles can live
    /// in a buffer other than the one the tab itself shows.
    fn discard_view(&self, view_id: &str) {
        for buffer in self.buffers.borrow().values() {
            buffer.discard_view(view_id);
        }
    }

    fn buffer(&self, id: &str) -> Option<Rc<DocumentBuffer>> {
        self.buffers.borrow().get(id).cloned()
    }

    fn buffer_for(&self, id: &str) -> Rc<DocumentBuffer> {
        let mut buffers = self.buffers.borrow_mut();
        let mut created = false;
        let buffer = buffers
            .entry(id.to_owned())
            .or_insert_with(|| {
                // A buffer can be created from the embed prefetch effect, whose
                // own owner re-runs and disposes what it created. Give the
                // buffer a dedicated owner that lives until the buffer is
                // released.
                created = true;
                let ((), owner) = create_root(|| ());
                owner.with(|| {
                    let buffer = DocumentBuffer::new();
                    buffer.owner.set(Some(owner));
                    Rc::new(buffer)
                })
            })
            .clone();
        drop(buffers);
        if created {
            self.bump_status();
        }
        buffer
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
        // Reachability is process-wide: a buffer open in another window is
        // still in use even when this window closes its last reference.
        self.reachable_buffers(self.all_tabs().into_iter().map(|tab| tab.id))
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
            .all_tabs()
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
        let mut released = Vec::new();
        for id in remove {
            if let Some(buffer) = self.buffers.borrow_mut().remove(&id) {
                released.push(id);
                if let Some(owner) = buffer.owner.take() {
                    disposed.push(owner);
                }
            }
        }
        for owner in disposed {
            owner.dispose();
        }
        if !released.is_empty() {
            self.bump_status();
        }
        if self
            .last_editor_focus
            .borrow()
            .as_ref()
            .is_some_and(|(id, _, _)| released.contains(id))
        {
            *self.last_editor_focus.borrow_mut() = None;
        }
        self.prune_interpreter_reruns(&released);
        self.releasing.set(false);
    }

    fn update_tab_meta(&self, id: &str, title: &str, kind: &str) {
        let windows: Vec<WindowRegistry> = self.windows.borrow().clone();
        for window in windows {
            window.tabs.update(|tabs| {
                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.title = title.to_owned();
                    tab.kind = kind.to_owned();
                }
            });
        }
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
                self.status.set(self.source.status());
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

    /// Invalidates one Interpreter cache entry so the prefetch effect calls the
    /// provider again. The key includes the page whose body owns the embed, so
    /// the same provider/args in another page is not re-run by accident.
    fn rerun_interpreter(&self, owner_id: &str, embed: &EmbedRef) {
        let key = interpreter_rerun_key(owner_id, embed);
        self.interpreter_reruns.update(|reruns| {
            *reruns.entry(key).or_insert(0) += 1;
        });
    }

    /// Drops the rerun counters owned by pages that are no longer open so the
    /// map does not grow without bound.
    fn prune_interpreter_reruns(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        self.interpreter_reruns.update(|reruns| {
            reruns.retain(|key, _| !ids.iter().any(|id| key.starts_with(&format!("{id}\0"))));
        });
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
            // Loaded already but not shown in this window (a new window, a
            // restored window, or a background open): take the metadata from
            // the summary list, then the buffer's committed metadata, instead
            // of reporting the ContentId as the title and `page` as the kind.
            if let Some(summary) = self
                .summaries
                .get_untracked()
                .into_iter()
                .find(|summary| summary.id == id)
            {
                return Some((summary.title, summary.content_type));
            }
            let title = buffer.saved_title.borrow().clone();
            let kind = buffer.saved_kind.borrow().clone();
            return Some((
                if title.is_empty() {
                    id.to_owned()
                } else {
                    title
                },
                if kind.is_empty() {
                    "page".to_owned()
                } else {
                    kind
                },
            ));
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
        if buffer.in_preedit() {
            // Replacing the bound text would tear down the IME composition in
            // progress. Hold the whole read and install it once it settles.
            let result = (
                workspace.page.title.clone(),
                workspace.page.content_type.clone(),
            );
            *buffer.pending_workspace.borrow_mut() = Some(PendingWorkspace {
                workspace,
                reload: false,
                generation: buffer.save_generation.get(),
            });
            self.schedule_pending_workspace(id);
            return result;
        }
        self.install_workspace(id, workspace, false)
    }

    /// Installs one workspace read into its buffer. `reload` runs the extra
    /// follow-up a conflict reload needs (embeds, summaries and other tabs).
    fn install_workspace(&self, id: &str, workspace: Workspace, reload: bool) -> (String, String) {
        self.install_workspace_with_summary(id, workspace, reload, true)
    }

    /// Subscription changes already carry the authoritative Summary. Do not
    /// recompute counts from the old `buffer.links` while installing them.
    fn install_workspace_with_summary(
        &self,
        id: &str,
        workspace: Workspace,
        reload: bool,
        update_summary_counts: bool,
    ) -> (String, String) {
        let buffer = self.buffer_for(id);
        let Workspace {
            page,
            links,
            outline,
            info,
            ..
        } = workspace;
        let identity = self.source.identity();
        let own = {
            let log = self.write_log.borrow();
            log.is_own_body(&identity, id, &page.body)
                || log.is_own_version(
                    &identity,
                    id,
                    &page.update_id,
                    page.body_update_id.as_deref(),
                )
        };
        *buffer.basis.borrow_mut() = WriteBasis {
            edit_token: page.edit_token.clone(),
            update_id: page.update_id.clone(),
            body_update_id: page.body_update_id.clone(),
        };
        buffer
            .basis_needs_check
            .set(self.source.status() != Source::Server || page.edit_token.is_empty());
        *buffer.saved_body.borrow_mut() = page.body.clone();
        *buffer.saved_title.borrow_mut() = page.title.clone();
        *buffer.saved_kind.borrow_mut() = page.content_type.clone();
        buffer.rev.set(page.rev);
        buffer.dirty.set(false);
        buffer.deleted.set(false);
        buffer.save_error.set(None);
        buffer.conflict.set(None);
        buffer.load_error.set(None);
        buffer.title_error.set(None);
        buffer.title_draft.set(page.title.clone());
        self.clear_save_problem(id);
        if update_summary_counts {
            self.update_summary_counts(id, &links);
        }
        buffer.links.set(links);
        buffer.outline.set(outline);
        buffer.info.set(info);
        buffer.loaded.set(true);
        buffer.meta_stale.set(false);
        // The saved body and clean flag are set first: if an editor is
        // already mounted, its on_change sees a clean buffer whose text
        // equals the saved body and does not dirty it.
        buffer.text.set(page.body.clone());
        // A clean external install replaces the document; the previous text
        // must not be one Ctrl+Z away. This covers loads, external updates,
        // embed refreshes and conflict reloads. A workspace view of this GUI's
        // own accepted write takes the confirmation path and keeps the history.
        if !own {
            buffer.clear_history();
        }
        self.update_tab_meta(id, &page.title, &page.content_type);
        if reload {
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
        }
        self.status.set(self.source.status());
        (page.title, page.content_type)
    }

    /// Waits for the composition to end, then installs the held workspace
    /// read. Timers that outlive a released buffer stop quietly.
    fn schedule_pending_workspace(&self, id: &str) {
        let state = self.clone();
        let id = id.to_owned();
        set_timeout(Duration::from_millis(PREEDIT_SETTLE_MS), move || {
            let Some(buffer) = state.buffer(&id) else {
                return;
            };
            if buffer.in_preedit() {
                state.schedule_pending_workspace(&id);
                return;
            }
            let Some(pending) = buffer.pending_workspace.borrow_mut().take() else {
                return;
            };
            // Any edit or save generation advance while the read waited means
            // the user kept typing after the composition settled. Installing
            // the old read would erase that text, so drop the held update.
            if buffer.dirty.get() || buffer.save_generation.get() != pending.generation {
                return;
            }
            state.install_workspace(&id, pending.workspace, pending.reload);
            if pending.reload {
                state.release_buffer_if_unused(&id);
            }
        });
    }

    /// Inserts `![[id]]` references for dropped image files at the cursor (or
    /// at the drop point). Each upload creates/reuses its attachment Content;
    /// the insertion is one undoable editor edit and marks the body dirty.
    fn insert_attachment_files(
        &self,
        id: &str,
        paths: &[std::path::PathBuf],
        offset: Option<usize>,
        editor: EditorRef,
    ) {
        if self.buffer(id).is_none() {
            return;
        }
        self.attachment_error.set(None);
        let mut offset =
            offset.unwrap_or_else(|| editor.with(|editor| editor.focus).unwrap_or_default());
        for path in paths {
            let (name, media_type, bytes) = match read_image_attachment(path) {
                Ok(read) => read,
                Err(error) => {
                    self.attachment_error.set(Some(error.message().to_owned()));
                    continue;
                }
            };
            let content = match self.source.attachment_put(&name, media_type, &bytes) {
                Ok(content) => content,
                Err(_) => {
                    self.attachment_error
                        .set(Some("添付を保存できません".to_owned()));
                    continue;
                }
            };
            self.replace_summary(&content);
            self.status.set(self.source.status());
            let body = editor.text();
            let at = clamp_offset(&body, offset);
            let (range, insertion) = attachment_markup(&body, at, &content.id);
            editor.replace(range.clone(), &insertion);
            offset = range.start + insertion.len();
        }
    }

    fn on_buffer_change(&self, id: &str, text: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if buffer.last_change.borrow().as_deref() == Some(text) {
            return;
        }
        *buffer.last_change.borrow_mut() = Some(text.to_owned());
        let matches_saved = *buffer.saved_body.borrow() == text;
        if matches_saved {
            // Either the user reverted the buffer to its saved text or this is
            // the editor echoing a programmatic sync from a load/save result.
            if buffer.dirty.get() {
                let pending = self.pending_write(id).is_some();
                if pending && !buffer.restoring_text.get() {
                    // The revert landed while another body is in flight. It is
                    // new input: give it its own generation so the receipt
                    // cannot replace it, and save it once the plan settles.
                    let generation = buffer.save_generation.get().wrapping_add(1);
                    buffer.save_generation.set(generation);
                    self.schedule_save(id, AUTOSAVE_DELAY_MS);
                } else {
                    if pending {
                        // A programmatic restore of the committed body (the
                        // cancelled heading rewrite) invalidates the pending
                        // plan's generation, but is not a new draft to save.
                        let generation = buffer.save_generation.get().wrapping_add(1);
                        buffer.save_generation.set(generation);
                    }
                    buffer.dirty.set(false);
                    buffer.save_error.set(None);
                    self.clear_save_problem(id);
                }
            }
            self.redecorate_embed_hosts_of(id);
            self.prune_stale_embed_views();
            return;
        }
        buffer.dirty.set(true);
        // An edit invalidates an external read held across an IME composition.
        buffer.pending_workspace.borrow_mut().take();
        buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
        let generation = buffer.save_generation.get().wrapping_add(1);
        buffer.save_generation.set(generation);
        if buffer.deleted.get() {
            buffer.save_error.set(Some("削除されました".to_owned()));
        } else {
            self.schedule_save(id, AUTOSAVE_DELAY_MS);
        }
        self.bump_status();
        self.redecorate_embed_hosts_of(id);
        self.prune_stale_embed_views();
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
        self.prune_stale_embed_views();
    }

    /// Drops embed occurrence handles whose editor node disappeared after a
    /// host body edit removed or moved the occurrence.
    fn prune_stale_embed_views(&self) {
        for buffer in self.buffers.borrow().values() {
            buffer.prune_embed_views();
        }
    }

    fn schedule_save(&self, id: &str, delay_ms: u64) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        // A conflicted Content does not autosave: retrying would either loop on
        // the same 409 or overwrite the other device. Only the explicit
        // 「この端末の下書きで上書き」 action retries. A stopped retry keeps
        // the local draft without sending again until the user retries.
        if buffer.conflict.get_untracked().is_some()
            || buffer.deleted.get()
            || buffer.retry_stopped.get()
        {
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
            if buffer.schedule_token.get() != token
                || !buffer.dirty.get()
                || buffer.retry_stopped.get()
            {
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
        self.save_document_attempt(id, allow_conflicted, true);
        self.pump_save_events();
    }

    fn save_document_attempt(&self, id: &str, allow_conflicted: bool, allow_basis_retry: bool) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if !buffer.dirty.get() && !allow_conflicted {
            return;
        }
        if buffer.deleted.get() {
            buffer.save_error.set(Some("削除されました".to_owned()));
            self.status.set(self.source.status());
            return;
        }
        if !allow_conflicted && buffer.conflict.get_untracked().is_some() {
            return;
        }
        if buffer.retry_stopped.get() && !allow_conflicted {
            return;
        }
        // A plan whose result is unknown is retried before any new body is
        // sent. Its snapshot was fixed when it was created. A worker-owned plan
        // must not be submitted twice while it is still running.
        if let Some(pending) = self.pending_write(id) {
            if !pending.in_flight {
                self.submit_plan(id, pending.plan, allow_conflicted, allow_basis_retry);
            }
            return;
        }
        if self.pending_basis(id) {
            // A basis read is already deciding which token this Content can
            // safely use. A second plan here would use the stale token.
            return;
        }
        let body = buffer.text.get_untracked();
        if *buffer.saved_body.borrow() == body && !allow_conflicted {
            buffer.dirty.set(false);
            buffer.save_error.set(None);
            self.clear_save_problem(id);
            return;
        }
        if allow_conflicted {
            // The explicit overwrite must use the node's current basis even
            // though its body differs from the local draft.
            self.submit_basis(id, BasisIntent::Overwrite);
            return;
        }
        let needs_check =
            buffer.basis_needs_check.get() || buffer.basis.borrow().edit_token.is_empty();
        if needs_check {
            self.submit_basis(id, BasisIntent::BeforePlan);
            return;
        }
        self.start_plan(id, allow_conflicted, allow_basis_retry);
    }

    /// Builds and submits a plan from an already verified basis. This is also
    /// the resume point after a basis request, so an overwrite never asks for
    /// the same basis again in a loop.
    fn start_plan(&self, id: &str, allow_conflicted: bool, allow_basis_retry: bool) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let body = buffer.text.get_untracked();
        if *buffer.saved_body.borrow() == body && !allow_conflicted {
            buffer.dirty.set(false);
            buffer.save_error.set(None);
            self.clear_save_problem(id);
            return;
        }
        let basis = buffer.basis.borrow().clone();
        if basis.edit_token.is_empty() {
            buffer.save_error.set(Some("保存できません".to_owned()));
            self.record_save_problem(id, SaveProblemKind::Server, "保存できません");
            self.status.set(self.source.status());
            return;
        }
        let operation = WriteOperation {
            id: id.to_owned(),
            basis,
            body,
            revision: buffer.rev.get(),
        };
        let plan = WritePlan::new(vec![operation]);
        let generation = buffer.save_generation.get();
        self.begin_write(id, &plan, generation, allow_conflicted, allow_basis_retry);
        self.submit_plan(id, plan, allow_conflicted, allow_basis_retry);
    }

    fn pending_write(&self, id: &str) -> Option<PendingWrite> {
        self.writes.borrow().get(id).cloned()
    }

    fn pending_basis(&self, id: &str) -> bool {
        self.pending_basis.borrow().contains_key(id)
    }

    fn begin_write(
        &self,
        id: &str,
        plan: &WritePlan,
        generation: u64,
        allow_conflicted: bool,
        allow_basis_retry: bool,
    ) {
        self.writes.borrow_mut().insert(
            id.to_owned(),
            PendingWrite {
                plan: plan.clone(),
                generation,
                in_flight: false,
                allow_conflicted,
                allow_basis_retry,
            },
        );
        if let Some(buffer) = self.buffer(id) {
            *buffer.pending_write.borrow_mut() = Some(plan.request_id.clone());
        }
        self.bump_status();
    }

    fn finish_write(&self, plan: &WritePlan) {
        for operation in &plan.operations {
            self.writes.borrow_mut().remove(&operation.id);
            if let Some(buffer) = self.buffer(&operation.id) {
                let mut pending = buffer.pending_write.borrow_mut();
                if pending.as_deref() == Some(plan.request_id.as_str()) {
                    *pending = None;
                }
            }
        }
        self.bump_status();
    }

    fn submit_plan(
        &self,
        id: &str,
        plan: WritePlan,
        allow_conflicted: bool,
        allow_basis_retry: bool,
    ) {
        if let Some(pending) = self.writes.borrow_mut().get_mut(id) {
            if pending.plan.request_id != plan.request_id {
                return;
            }
            pending.in_flight = true;
            pending.allow_conflicted = allow_conflicted;
            pending.allow_basis_retry = allow_basis_retry;
        }
        if let Some(buffer) = self.buffer(id) {
            // A retry is in flight again; do not keep showing the previous
            // failure while the new attempt is running. The attempt count is
            // kept until a success clears it.
            if buffer.save_problem.get_untracked().is_some() {
                buffer.save_problem.set(None);
            }
            buffer.retry_stopped.set(false);
        }
        self.save_runner.submit_plan(plan);
        self.bump_status();
        self.ensure_save_pump();
    }

    fn submit_basis(&self, id: &str, intent: BasisIntent) {
        if self.pending_basis.borrow().contains_key(id) {
            return;
        }
        let check_id = self.next_basis_check.get() + 1;
        self.next_basis_check.set(check_id);
        self.pending_basis
            .borrow_mut()
            .insert(id.to_owned(), PendingBasis { check_id, intent });
        self.save_runner.submit_basis(id.to_owned(), check_id);
        self.ensure_save_pump();
    }

    fn ensure_save_pump(&self) {
        if self.save_pump_scheduled.get() {
            return;
        }
        self.save_pump_scheduled.set(true);
        let state = self.clone();
        set_timeout(Duration::from_millis(20), move || {
            state.save_pump_scheduled.set(false);
            state.pump_save_events();
        });
    }

    /// Drains every worker result on the UI thread. Tests call this directly so
    /// no real-time wait is needed; production schedules it after each request.
    pub(crate) fn pump_save_events(&self) {
        if self.save_pump_active.replace(true) {
            return;
        }
        while let Some(event) = self.save_runner.try_take() {
            self.handle_save_event(event);
        }
        self.save_pump_active.set(false);
        self.try_complete_pending_close();
        if self.has_active_save_work() {
            self.ensure_save_pump();
        }
    }

    fn has_active_save_work(&self) -> bool {
        self.writes
            .borrow()
            .values()
            .any(|pending| pending.in_flight)
            || !self.pending_basis.borrow().is_empty()
    }

    // ------------------------------------------------------------------
    // Subscription worker: plain events on the UI thread
    // ------------------------------------------------------------------

    fn ensure_subscription_pump(&self) {
        if self.subscription_fallback.get() || self.subscription_pump_scheduled.get() {
            return;
        }
        self.subscription_pump_scheduled.set(true);
        let state = self.clone();
        set_timeout(Duration::from_millis(100), move || {
            state.subscription_pump_scheduled.set(false);
            state.pump_subscription_events();
        });
    }

    /// Drains subscription worker events. Tests call this directly, just like
    /// `pump_save_events`, so no real-time wait is required.
    pub(crate) fn pump_subscription_events(&self) {
        if self.subscription_pump_active.replace(true) {
            return;
        }
        while let Some(event) = self.subscription_runner.try_take() {
            self.handle_subscription_event(event);
        }
        self.subscription_pump_active.set(false);
        if !self.subscription_fallback.get() {
            self.ensure_subscription_pump();
        }
    }

    fn handle_subscription_event(&self, event: SubscriptionEvent) {
        match event {
            SubscriptionEvent::Started {
                subscription,
                cursor,
                snapshot_required,
                sequence,
            } => self.handle_subscription_started(
                &subscription,
                &cursor,
                snapshot_required,
                sequence,
            ),
            SubscriptionEvent::SnapshotBegin {
                subscription,
                cursor,
                sequence,
            } => {
                self.remember_subscription_cursor(Some(&subscription), &cursor, false);
                let _ = sequence;
                *self.subscription_snapshot.borrow_mut() =
                    Some(SubscriptionSnapshot { items: Vec::new() });
            }
            SubscriptionEvent::SnapshotChunk {
                subscription,
                cursor,
                items,
                summaries,
            } => {
                self.remember_subscription_cursor(Some(&subscription), &cursor, false);
                let mut snapshot = self.subscription_snapshot.borrow_mut();
                let snapshot = snapshot.get_or_insert_with(SubscriptionSnapshot::default);
                for (index, content) in items.into_iter().enumerate() {
                    let summary = summaries.get(index).cloned();
                    snapshot.items.push((content, summary));
                }
            }
            SubscriptionEvent::SnapshotEnd {
                subscription,
                cursor,
                sequence,
            } => self.publish_subscription_snapshot(&subscription, &cursor, sequence),
            SubscriptionEvent::Changes {
                subscription,
                cursor,
                sequence,
                changes,
                summaries,
            } => {
                self.remember_subscription_cursor(Some(&subscription), &cursor, false);
                self.handle_subscription_changes(sequence, changes, summaries);
                self.remember_subscription_cursor(Some(&subscription), &cursor, true);
            }
            SubscriptionEvent::Heartbeat { cursor, sequence } => {
                if !cursor.is_empty() {
                    self.remember_subscription_cursor(None, &cursor, false);
                }
                if sequence > self.subscription_sequence.get() {
                    self.subscription_sequence.set(sequence);
                }
            }
            SubscriptionEvent::Reset { .. } => self.handle_subscription_reset(),
            SubscriptionEvent::Unsupported => self.handle_subscription_unsupported(),
        }
    }

    fn handle_subscription_started(
        &self,
        subscription: &str,
        cursor: &str,
        snapshot_required: bool,
        sequence: u64,
    ) {
        self.subscription_positions.borrow_mut().clear();
        self.subscription_deferred.borrow_mut().clear();
        self.subscription_preedit.borrow_mut().clear();
        self.subscription_sequence.set(sequence);
        self.subscription_fallback.set(false);
        if snapshot_required {
            let _ = sequence;
            *self.subscription_snapshot.borrow_mut() =
                Some(SubscriptionSnapshot { items: Vec::new() });
        } else {
            self.subscription_snapshot.borrow_mut().take();
        }
        // The cursor of a subscription with a fixed snapshot is only safe to
        // persist after `snapshot_end` has published the whole set. A cursor
        // saved at `started` lets the next process resume into the remaining
        // chunks and publish an incomplete snapshot.
        self.remember_subscription_cursor(Some(subscription), cursor, !snapshot_required);
        if snapshot_required {
            self.source
                .store_subscription_checkpoint(&self.subscription_condition, None);
        }
    }

    fn remember_subscription_cursor(
        &self,
        subscription: Option<&str>,
        cursor: &str,
        persist: bool,
    ) {
        {
            let mut guard = self.subscription_checkpoint.borrow_mut();
            let checkpoint = guard.get_or_insert_with(SubscriptionCheckpoint::default);
            if let Some(subscription) = subscription {
                checkpoint.subscription = subscription.to_owned();
            }
            checkpoint.cursor = cursor.to_owned();
        }
        if persist {
            self.persist_subscription_checkpoint_if_settled();
        }
    }

    /// Stores the current cursor only once every notification it covers has
    /// been applied. A deferred change (pending save or IME composition) is
    /// not applied yet; a cursor saved past it would never be re-delivered
    /// after a restart.
    fn persist_subscription_checkpoint_if_settled(&self) {
        if self.subscription_snapshot.borrow().is_some()
            || !self.subscription_deferred.borrow().is_empty()
            || !self.subscription_preedit.borrow().is_empty()
        {
            return;
        }
        let Some(checkpoint) = self.subscription_checkpoint.borrow().clone() else {
            return;
        };
        self.source
            .store_subscription_checkpoint(&self.subscription_condition, Some(checkpoint));
    }

    fn clear_subscription_checkpoint(&self) {
        self.subscription_checkpoint.borrow_mut().take();
        self.source
            .store_subscription_checkpoint(&self.subscription_condition, None);
    }

    fn handle_subscription_reset(&self) {
        self.subscription_snapshot.borrow_mut().take();
        self.subscription_deferred.borrow_mut().clear();
        self.subscription_preedit.borrow_mut().clear();
        self.subscription_positions.borrow_mut().clear();
        self.subscription_sequence.set(0);
        self.clear_subscription_checkpoint();
        for buffer in self.buffers.borrow().values() {
            *buffer.basis.borrow_mut() = WriteBasis::default();
            buffer.basis_needs_check.set(true);
        }
    }

    fn handle_subscription_unsupported(&self) {
        self.subscription_fallback.set(true);
        self.subscription_snapshot.borrow_mut().take();
        self.clear_subscription_checkpoint();
        self.schedule_fallback_refresh();
    }

    fn schedule_fallback_refresh(&self) {
        if !self.subscription_fallback.get() {
            return;
        }
        let Some(interval) = self.source.subscription_fallback_interval() else {
            return;
        };
        if self.fallback_refresh_scheduled.get() {
            return;
        }
        self.fallback_refresh_scheduled.set(true);
        let state = self.clone();
        set_timeout(interval, move || {
            state.fallback_refresh_scheduled.set(false);
            if state.subscription_fallback.get() {
                state.refresh_summaries();
                state.schedule_fallback_refresh();
            }
        });
    }

    fn subscription_position(&self, id: &str) -> u64 {
        self.subscription_positions
            .borrow()
            .get(id)
            .copied()
            .unwrap_or(0)
    }

    fn set_subscription_position(&self, id: &str, sequence: u64) {
        let mut positions = self.subscription_positions.borrow_mut();
        let entry = positions.entry(id.to_owned()).or_insert(0);
        if sequence > *entry {
            *entry = sequence;
        }
    }

    fn own_subscription_change(&self, change: &SubscriptionChange) -> bool {
        let Some(content) = &change.content else {
            return false;
        };
        let identity = self.source.identity();
        let log = self.write_log.borrow();
        log.is_own_version(
            &identity,
            &change.id,
            &content.update_id,
            content.body_update_id.as_deref(),
        ) || log.is_own_body(&identity, &change.id, &content.body)
    }

    fn handle_subscription_changes(
        &self,
        sequence: u64,
        changes: Vec<SubscriptionChange>,
        summaries: Vec<Summary>,
    ) {
        if sequence <= self.subscription_sequence.get() {
            return;
        }
        let positions = self.subscription_positions.borrow().clone();
        let pending_ids: BTreeSet<String> = changes
            .iter()
            .filter(|change| {
                self.pending_write(&change.id).is_some() || self.pending_basis(&change.id)
            })
            .map(|change| change.id.clone())
            .collect();
        let stale_ids: BTreeSet<String> = changes
            .iter()
            .filter(|change| positions.get(&change.id).is_some_and(|p| *p >= sequence))
            .map(|change| change.id.clone())
            .collect();
        let own_ids: BTreeSet<String> = changes
            .iter()
            .filter(|change| {
                !stale_ids.contains(&change.id)
                    && !pending_ids.contains(&change.id)
                    && self.own_subscription_change(change)
            })
            .map(|change| change.id.clone())
            .collect();

        let mut summary_map: BTreeMap<String, Summary> = summaries
            .into_iter()
            .map(|summary| (summary.id.clone(), summary))
            .collect();
        for change in &changes {
            if let Some(summary) = change.summary.clone() {
                summary_map.entry(change.id.clone()).or_insert(summary);
            }
        }
        let summary_by_id = summary_map.clone();
        let mut cached_contents: Vec<Content> = Vec::new();
        let mut cached_summaries: Vec<Summary> = Vec::new();
        let mut cached_removed: Vec<String> = Vec::new();

        // Apply summaries before touching buffers. Deleted ids disappear from
        // the list and the title/link indices together.
        for change in &changes {
            if stale_ids.contains(&change.id)
                || pending_ids.contains(&change.id)
                || own_ids.contains(&change.id)
            {
                continue;
            }
            if change.deleted {
                self.remove_summary(&change.id);
                summary_map.remove(&change.id);
                cached_removed.push(change.id.clone());
            } else if let Some(summary) = summary_map.remove(&change.id) {
                cached_summaries.push(summary.clone());
                self.upsert_summary(summary);
            }
        }
        let changed_ids: BTreeSet<String> =
            changes.iter().map(|change| change.id.clone()).collect();
        for (id, summary) in summary_map {
            if changed_ids.contains(&id)
                || pending_ids.contains(&id)
                || stale_ids.contains(&id)
                || own_ids.contains(&id)
            {
                continue;
            }
            if positions.get(&id).is_some_and(|p| *p >= sequence) {
                continue;
            }
            cached_summaries.push(summary.clone());
            self.upsert_summary(summary);
        }
        self.rebuild_titles();
        self.sync_link_indexes();
        for id in &changed_ids {
            if let Some(summary) = self
                .summaries
                .get_untracked()
                .iter()
                .find(|summary| summary.id == *id)
                .cloned()
            {
                self.update_tab_meta(&summary.id, &summary.title, &summary.content_type);
            }
        }

        for change in changes {
            if stale_ids.contains(&change.id) {
                continue;
            }
            if pending_ids.contains(&change.id) {
                let summary = summary_by_id.get(&change.id).cloned();
                self.defer_subscription(sequence, change, summary);
                continue;
            }
            if own_ids.contains(&change.id) {
                // Our receipt already applied this version. Skip it rather
                // than moving a basis or body back to an older save.
                self.set_subscription_position(&change.id, sequence);
                continue;
            }
            if change.deleted {
                self.mark_content_deleted(&change.id);
                self.set_subscription_position(&change.id, sequence);
                continue;
            }
            let Some(content) = change.content.clone() else {
                self.set_subscription_position(&change.id, sequence);
                continue;
            };
            if self
                .buffer(&change.id)
                .is_some_and(|buffer| buffer.in_preedit())
            {
                self.defer_subscription_preedit(
                    sequence,
                    SubscriptionChange {
                        id: change.id,
                        deleted: false,
                        content: Some(content),
                        summary: None,
                        kinds: change.kinds,
                    },
                    None,
                );
                continue;
            }
            cached_contents.push(content.clone());
            self.apply_external_content(&change.id, &content);
            self.set_subscription_position(&change.id, sequence);
        }
        self.source
            .record_subscription_state(&cached_contents, &cached_summaries, &cached_removed);
        self.subscription_sequence
            .set(self.subscription_sequence.get().max(sequence));
    }

    fn publish_subscription_snapshot(&self, subscription: &str, cursor: &str, sequence: u64) {
        let Some(snapshot) = self.subscription_snapshot.borrow_mut().take() else {
            return;
        };
        let positions = self.subscription_positions.borrow().clone();
        let current_summaries: BTreeMap<String, Summary> = self
            .summaries
            .get_untracked()
            .into_iter()
            .map(|summary| (summary.id.clone(), summary))
            .collect();
        let mut summary_by_id = BTreeMap::new();
        let mut contents = BTreeMap::new();
        let mut ordered_summaries = Vec::with_capacity(snapshot.items.len());
        for (content, summary) in snapshot.items {
            let id = content.id.clone();
            let summary = if positions.get(&id).is_some_and(|p| *p > sequence) {
                current_summaries
                    .get(&id)
                    .cloned()
                    .or(summary)
                    .unwrap_or_else(|| Summary::from(&content))
            } else {
                summary.unwrap_or_else(|| Summary::from(&content))
            };
            summary_by_id.insert(id.clone(), summary.clone());
            contents.insert(id, content);
            ordered_summaries.push(summary);
        }
        self.summaries.set(ordered_summaries);
        self.rebuild_titles();
        for summary in self.summaries.get_untracked() {
            self.update_tab_meta(&summary.id, &summary.title, &summary.content_type);
        }
        self.sync_link_indexes();

        let buffer_ids: Vec<String> = self.buffers.borrow().keys().cloned().collect();
        for id in buffer_ids {
            if self.subscription_position(&id) > sequence {
                continue;
            }
            if let Some(content) = contents.get(&id).cloned() {
                if self.pending_write(&id).is_some() || self.pending_basis(&id) {
                    let change = SubscriptionChange {
                        id: id.clone(),
                        deleted: false,
                        content: Some(content),
                        summary: summary_by_id.get(&id).cloned(),
                        kinds: Vec::new(),
                    };
                    self.defer_subscription(sequence, change, summary_by_id.get(&id).cloned());
                    continue;
                }
                if self.buffer(&id).is_some_and(|buffer| buffer.in_preedit()) {
                    let change = SubscriptionChange {
                        id: id.clone(),
                        deleted: false,
                        content: Some(content),
                        summary: None,
                        kinds: Vec::new(),
                    };
                    self.defer_subscription_preedit(sequence, change, None);
                    continue;
                }
                self.apply_external_content(&id, &content);
            } else {
                if self.pending_write(&id).is_some() || self.pending_basis(&id) {
                    let change = SubscriptionChange {
                        id: id.clone(),
                        deleted: true,
                        content: None,
                        summary: None,
                        kinds: Vec::new(),
                    };
                    self.defer_subscription(sequence, change, None);
                    continue;
                }
                self.mark_content_deleted(&id);
            }
        }
        let cached_contents: Vec<Content> = contents.values().cloned().collect();
        let cached_summaries = self.summaries.get_untracked();
        self.source
            .replace_subscription_snapshot(&cached_contents, &cached_summaries);
        self.subscription_positions
            .borrow_mut()
            .retain(|_, position| *position > sequence);
        self.subscription_sequence.set(sequence);
        self.remember_subscription_cursor(Some(subscription), cursor, true);
    }

    fn apply_external_content(&self, id: &str, content: &Content) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        buffer.deleted.set(false);
        if buffer.dirty.get() {
            let title_draft = buffer.title_draft.get_untracked();
            let old_title = buffer.saved_title.borrow().clone();
            if title_draft == old_title {
                *buffer.saved_title.borrow_mut() = content.title.clone();
                buffer.title_draft.set(content.title.clone());
            }
            *buffer.saved_kind.borrow_mut() = content.content_type.clone();
            let conflict = Conflict {
                fields: vec![ConflictField::Body],
                current_rev: content.rev,
                updated_label: content.updated_label.clone(),
            };
            buffer
                .schedule_token
                .set(buffer.schedule_token.get().wrapping_add(1));
            self.note_conflict(id, &conflict);
            self.update_tab_meta(id, &content.title, &content.content_type);
            return;
        }
        let workspace = Workspace {
            page: content.clone(),
            before: Vec::new(),
            after: Vec::new(),
            snippet: None,
            embeds: Vec::new(),
            outline: buffer.outline.get_untracked(),
            links: buffer.links.get_untracked(),
            related: Vec::new(),
            recent: Vec::new(),
            info: buffer.info.get_untracked(),
        };
        self.install_workspace_with_summary(id, workspace, false, false);
        self.update_tab_meta(id, &content.title, &content.content_type);
        self.embed_revs
            .update(|revs| revs.insert(id.to_owned(), content.rev));
        self.mark_other_buffers_stale(id);
        self.redecorate_embed_hosts_of(id);
    }

    fn mark_content_deleted(&self, id: &str) {
        self.subscription_preedit.borrow_mut().remove(id);
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        buffer.deleted.set(true);
        buffer.pending_workspace.borrow_mut().take();
        buffer.conflict.set(None);
        buffer.save_error.set(Some("削除されました".to_owned()));
        buffer.title_error.set(None);
        buffer
            .schedule_token
            .set(buffer.schedule_token.get().wrapping_add(1));
        buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
    }

    /// A save was answered with a deletion conflict: the server no longer has
    /// the Content. Keep the draft readable, stop autosaving, and let a close
    /// complete because this draft can never be saved again.
    fn mark_content_deleted_from_save(&self, id: &str) {
        self.subscription_deferred.borrow_mut().remove(id);
        self.remove_summary(id);
        self.rebuild_titles();
        self.sync_link_indexes();
        self.mark_content_deleted(id);
        let removed = [id.to_owned()];
        self.source.record_subscription_state(&[], &[], &removed);
        self.persist_subscription_checkpoint_if_settled();
    }

    fn upsert_summary(&self, incoming: Summary) {
        self.summaries.update(|items| {
            if let Some(existing) = items.iter_mut().find(|summary| summary.id == incoming.id) {
                let mut next = incoming;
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
                items.insert(0, incoming);
            }
        });
    }

    fn remove_summary(&self, id: &str) {
        self.summaries
            .update(|items| items.retain(|summary| summary.id != id));
    }

    fn sync_link_indexes(&self) {
        let summaries: BTreeMap<String, Summary> = self
            .summaries
            .get_untracked()
            .into_iter()
            .map(|summary| (summary.id.clone(), summary))
            .collect();
        for buffer in self.buffers.borrow().values() {
            let mut links = buffer.links.get_untracked();
            let before = links.clone();
            links
                .outgoing
                .retain(|entry| summaries.contains_key(&entry.id));
            links
                .backlinks
                .retain(|entry| summaries.contains_key(&entry.id));
            for entry in &mut links.outgoing {
                if let Some(new) = summaries.get(&entry.id)
                    && entry != new
                {
                    *entry = new.clone();
                }
            }
            for entry in &mut links.backlinks {
                if let Some(new) = summaries.get(&entry.id)
                    && entry != new
                {
                    *entry = new.clone();
                }
            }
            links.two_hop.retain(|row| {
                summaries.contains_key(&row.via.id) && summaries.contains_key(&row.target.id)
            });
            for row in &mut links.two_hop {
                if let Some(new) = summaries.get(&row.via.id)
                    && row.via != *new
                {
                    row.via = new.clone();
                }
                if let Some(new) = summaries.get(&row.target.id)
                    && row.target != *new
                {
                    row.target = new.clone();
                }
            }
            let changed = serde_json::to_value(&before).ok() != serde_json::to_value(&links).ok();
            if changed {
                buffer.links.set(links);
                buffer.redecorate_all();
            }
        }
    }

    fn defer_subscription(
        &self,
        sequence: u64,
        change: SubscriptionChange,
        summary: Option<Summary>,
    ) {
        let id = change.id.clone();
        let deferred = DeferredSubscription {
            sequence,
            change,
            summary,
        };
        let mut map = self.subscription_deferred.borrow_mut();
        match map.get(&id) {
            Some(existing) if existing.sequence > sequence => {}
            _ => {
                map.insert(id, deferred);
            }
        }
    }

    fn defer_subscription_preedit(
        &self,
        sequence: u64,
        change: SubscriptionChange,
        summary: Option<Summary>,
    ) {
        let id = change.id.clone();
        let deferred = DeferredSubscription {
            sequence,
            change,
            summary,
        };
        let mut map = self.subscription_preedit.borrow_mut();
        let insert = map
            .get(&id)
            .is_none_or(|existing| existing.sequence <= sequence);
        if insert {
            map.insert(id.clone(), deferred);
        }
        drop(map);
        self.schedule_pending_subscription(&id);
    }

    fn schedule_pending_subscription(&self, id: &str) {
        let state = self.clone();
        let id = id.to_owned();
        set_timeout(Duration::from_millis(PREEDIT_SETTLE_MS), move || {
            let Some(buffer) = state.buffer(&id) else {
                state.subscription_preedit.borrow_mut().remove(&id);
                state.persist_subscription_checkpoint_if_settled();
                return;
            };
            if buffer.in_preedit() {
                state.schedule_pending_subscription(&id);
                return;
            }
            let pending = state.subscription_preedit.borrow_mut().remove(&id);
            if let Some(pending) = pending {
                state.apply_deferred_subscription(pending);
            }
            state.persist_subscription_checkpoint_if_settled();
        });
    }

    fn apply_deferred_after_write(&self, id: &str) {
        if self.pending_write(id).is_some() || self.pending_basis(id) {
            return;
        }
        let deferred = self.subscription_deferred.borrow_mut().remove(id);
        if let Some(deferred) = deferred {
            self.apply_deferred_subscription(deferred);
        }
        self.persist_subscription_checkpoint_if_settled();
    }

    fn apply_deferred_subscription(&self, deferred: DeferredSubscription) {
        let id = deferred.change.id.clone();
        if self.pending_write(&id).is_some() || self.pending_basis(&id) {
            self.defer_subscription(deferred.sequence, deferred.change, deferred.summary);
            return;
        }
        let position = self.subscription_position(&id);
        if deferred.sequence < position {
            return;
        }
        if self.own_subscription_change(&deferred.change) && deferred.sequence > position {
            // An own echo whose sequence is not the receipt sequence has no
            // causal ordering to apply safely. Keep the newer local state.
            self.set_subscription_position(&id, deferred.sequence);
            return;
        }
        if deferred.change.deleted {
            self.remove_summary(&id);
            self.rebuild_titles();
            self.sync_link_indexes();
            self.mark_content_deleted(&id);
            self.source
                .record_subscription_state(&[], &[], std::slice::from_ref(&id));
            self.set_subscription_position(&id, deferred.sequence);
            return;
        }
        if let Some(summary) = deferred.summary.clone()
            && deferred.sequence >= position
        {
            self.update_tab_meta(&summary.id, &summary.title, &summary.content_type);
            self.upsert_summary(summary.clone());
            self.rebuild_titles();
            self.sync_link_indexes();
            self.source.record_subscription_state(&[], &[summary], &[]);
        }
        if deferred.sequence <= position {
            self.set_subscription_position(&id, deferred.sequence.max(position));
            return;
        }
        let Some(content) = deferred.change.content else {
            self.set_subscription_position(&id, deferred.sequence);
            return;
        };
        if self.buffer(&id).is_some_and(|buffer| buffer.in_preedit()) {
            self.defer_subscription_preedit(
                deferred.sequence,
                SubscriptionChange {
                    id,
                    deleted: false,
                    content: Some(content),
                    summary: None,
                    kinds: deferred.change.kinds,
                },
                None,
            );
            return;
        }
        self.apply_external_content(&id, &content);
        self.source.record_subscription_state(&[content], &[], &[]);
        self.set_subscription_position(&id, deferred.sequence);
    }

    fn handle_save_event(&self, event: SaveEvent) {
        match event {
            SaveEvent::Plan { request_id, result } => self.handle_plan_event(&request_id, result),
            SaveEvent::PlanRetry { request_id, error } => {
                eprintln!("wiki-gui: save retry for {request_id}: {error}");
                let Some((id, pending)) = self
                    .writes
                    .borrow()
                    .iter()
                    .find(|(_, pending)| pending.plan.request_id == request_id)
                    .map(|(id, pending)| (id.clone(), pending.clone()))
                else {
                    return;
                };
                if let Some(operation) = pending.plan.operation(&id) {
                    let identity = self.source.identity();
                    self.write_log.borrow_mut().record_body(
                        &identity,
                        &id,
                        &harmion_wiki_core::normalize_body(&operation.body),
                    );
                }
                if let Some(buffer) = self.buffer(&id) {
                    buffer.save_error.set(Some("保存できません".to_owned()));
                }
                self.record_save_problem(&id, SaveProblemKind::Retrying, &error.to_string());
                self.status.set(self.source.status());
            }
            SaveEvent::Basis {
                id,
                check_id,
                result,
            } => self.handle_basis_event(&id, check_id, *result),
        }
    }

    fn handle_plan_event(&self, request_id: &str, result: Result<WriteReceipt, SourceError>) {
        let Some((id, pending)) = self
            .writes
            .borrow()
            .iter()
            .find(|(_, pending)| pending.plan.request_id == request_id)
            .map(|(id, pending)| (id.clone(), pending.clone()))
        else {
            // A duplicate, stale, or already-recovered result must not apply
            // twice or revive a buffer that was released while the worker ran.
            return;
        };
        self.source.record_save_outcome(&pending.plan, &result);
        match result {
            Ok(receipt) => {
                let sequence = receipt.sequence;
                self.apply_receipt(&id, &pending.plan, pending.generation, receipt);
                for operation in &pending.plan.operations {
                    self.set_subscription_position(&operation.id, sequence);
                }
                for operation in &pending.plan.operations {
                    self.apply_deferred_after_write(&operation.id);
                }
            }
            Err(error) => {
                if error.is_unknown() {
                    let identity = self.source.identity();
                    if let Some(operation) = pending.plan.operation(&id) {
                        self.write_log.borrow_mut().record_body(
                            &identity,
                            &id,
                            &harmion_wiki_core::normalize_body(&operation.body),
                        );
                    }
                    if let Some(pending) = self.writes.borrow_mut().get_mut(&id) {
                        pending.in_flight = false;
                    }
                    eprintln!("wiki-gui: save outcome unknown for {id}: {error}");
                    self.note_save_failure_with(
                        &id,
                        &error.to_string(),
                        classify_save_error(
                            &error.to_string(),
                            self.source.status() == Source::Server,
                        ),
                    );
                    self.status.set(self.source.status());
                    return;
                }
                self.finish_write(&pending.plan);
                if error.is_deletion_conflict() {
                    eprintln!("wiki-gui: save target deleted for {id}: {error}");
                    self.mark_content_deleted_from_save(&id);
                    self.status.set(self.source.status());
                    return;
                }
                if error.is_token_expired() {
                    eprintln!("wiki-gui: save token expired for {id}: {error}");
                    let intent = if pending.allow_conflicted {
                        BasisIntent::Overwrite
                    } else {
                        BasisIntent::AfterExpired {
                            allow_conflicted: pending.allow_conflicted,
                            allow_basis_retry: pending.allow_basis_retry,
                        }
                    };
                    self.submit_basis(&id, intent);
                    self.status.set(self.source.status());
                    return;
                }
                if let Some(conflict) = error.conflict() {
                    eprintln!("wiki-gui: save conflict for {id}: {error}");
                    self.note_conflict(&id, conflict);
                    self.apply_deferred_after_write(&id);
                    self.status.set(self.source.status());
                    return;
                }
                eprintln!("wiki-gui: save failed for {id}: {error}");
                self.note_save_failure_with(&id, &error.to_string(), SaveProblemKind::Server);
                self.apply_deferred_after_write(&id);
                self.status.set(self.source.status());
            }
        }
    }

    fn apply_receipt(&self, id: &str, plan: &WritePlan, generation: u64, receipt: WriteReceipt) {
        let Some(operation) = receipt.operation(id).cloned() else {
            if let Some(pending) = self.writes.borrow_mut().get_mut(id) {
                pending.in_flight = false;
            }
            self.note_save_failure(id);
            self.status.set(self.source.status());
            return;
        };
        let identity = self.source.identity();
        if operation.status == WriteStatus::Saved && !operation.is_conflicted() {
            let stored = operation.stored_body.clone().unwrap_or_else(|| {
                plan.operation(id)
                    .map(|plan_operation| plan_operation.body.clone())
                    .unwrap_or_default()
            });
            {
                let mut log = self.write_log.borrow_mut();
                log.record_body(&identity, id, &stored);
                log.record_version(&identity, id, &operation.update_id);
            }
            self.finish_write(plan);
            let Some(buffer) = self.buffer(id) else {
                // The tab/window may close while the worker is still running.
                // The receipt still updates the write log above and does not
                // need a buffer to be safe.
                self.status.set(self.source.status());
                return;
            };
            *buffer.basis.borrow_mut() = WriteBasis {
                edit_token: operation.edit_token.clone(),
                update_id: operation.update_id.clone(),
                body_update_id: operation.body_update_id.clone(),
            };
            buffer.basis_needs_check.set(false);
            buffer.rev.set(operation.rev);
            buffer.conflict.set(None);
            *buffer.saved_body.borrow_mut() = stored.clone();
            buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
            self.update_summary_after_save(id, &stored, &operation);
            self.embed_revs
                .update(|revs| revs.insert(id.to_owned(), operation.rev));
            self.clear_save_problem(id);
            if generation == buffer.save_generation.get() {
                buffer.dirty.set(false);
                buffer.save_error.set(None);
                if buffer.text.get_untracked() != stored {
                    buffer.text.set(stored);
                }
            } else {
                // New input arrived while this plan was being confirmed. It is
                // the next plan's draft, never a reason to replace the plan
                // that was just committed.
                buffer.dirty.set(true);
                buffer.save_error.set(None);
                self.schedule_save(id, AUTOSAVE_DELAY_MS);
            }
            self.refresh_buffer_meta(id);
            self.mark_other_buffers_stale(id);
            self.status.set(self.source.status());
            self.release_buffer_if_unused(id);
        } else {
            {
                let mut log = self.write_log.borrow_mut();
                log.record_version(&identity, id, &operation.update_id);
            }
            self.finish_write(plan);
            let Some(buffer) = self.buffer(id) else {
                self.status.set(self.source.status());
                return;
            };
            *buffer.basis.borrow_mut() = WriteBasis {
                edit_token: operation.edit_token.clone(),
                update_id: operation.update_id.clone(),
                body_update_id: operation.body_update_id.clone(),
            };
            buffer.basis_needs_check.set(false);
            buffer.rev.set(operation.rev);
            buffer.dirty.set(true);
            self.note_conflict(id, &operation.conflict());
            self.status.set(self.source.status());
        }
    }

    fn handle_basis_event(
        &self,
        id: &str,
        check_id: u64,
        result: Result<Workspace, crate::source::BasisFailure>,
    ) {
        let Some(pending) = self.pending_basis.borrow().get(id).cloned() else {
            return;
        };
        if pending.check_id != check_id {
            // A stale basis result cannot resume the current intent.
            return;
        }
        self.pending_basis.borrow_mut().remove(id);
        self.source.record_basis_result(id, &result);
        let Some(buffer) = self.buffer(id) else {
            self.status.set(self.source.status());
            return;
        };
        let workspace = match result {
            Ok(workspace) => workspace,
            Err(error) => {
                eprintln!("wiki-gui: basis read failed for {id}: {error}");
                buffer.basis_needs_check.set(true);
                let kind = if error.affects_status {
                    SaveProblemKind::Unreachable
                } else {
                    SaveProblemKind::Server
                };
                self.note_save_failure_with(id, &error.message, kind);
                self.status.set(self.source.status());
                return;
            }
        };
        match pending.intent {
            BasisIntent::Overwrite => {
                if !self.adopt_workspace_basis(id, &workspace) {
                    buffer.basis_needs_check.set(true);
                    self.note_save_failure(id);
                    self.status.set(self.source.status());
                    return;
                }
                self.start_plan(id, true, false);
            }
            BasisIntent::BeforePlan => match self.apply_basis_workspace(id, &workspace) {
                BasisOutcome::Proceed => {
                    self.start_plan(id, false, true);
                }
                BasisOutcome::AlreadyStored | BasisOutcome::Conflict => {}
                BasisOutcome::Unverified => self.note_save_failure(id),
            },
            BasisIntent::AfterExpired {
                allow_conflicted,
                allow_basis_retry,
            } => match self.apply_basis_workspace(id, &workspace) {
                BasisOutcome::Proceed => {
                    if allow_basis_retry {
                        self.start_plan(id, allow_conflicted, false);
                    } else {
                        self.note_save_failure(id);
                    }
                }
                BasisOutcome::AlreadyStored | BasisOutcome::Conflict => {}
                BasisOutcome::Unverified => self.note_save_failure(id),
            },
        }
        self.apply_deferred_after_write(id);
        self.status.set(self.source.status());
    }

    fn adopt_workspace_basis(&self, id: &str, workspace: &Workspace) -> bool {
        let Some(buffer) = self.buffer(id) else {
            return false;
        };
        if workspace.page.edit_token.is_empty() {
            return false;
        }
        *buffer.basis.borrow_mut() = WriteBasis {
            edit_token: workspace.page.edit_token.clone(),
            update_id: workspace.page.update_id.clone(),
            body_update_id: workspace.page.body_update_id.clone(),
        };
        buffer.basis_needs_check.set(false);
        buffer.rev.set(workspace.page.rev);
        true
    }

    /// Applies a live workspace read to the basis and decides whether the
    /// local draft can be sent without overwriting an external change. The
    /// dirty draft itself is never replaced here.
    fn apply_basis_workspace(&self, id: &str, workspace: &Workspace) -> BasisOutcome {
        let Some(buffer) = self.buffer(id) else {
            return BasisOutcome::Unverified;
        };
        if !self.adopt_workspace_basis(id, workspace) {
            buffer.basis_needs_check.set(true);
            return BasisOutcome::Unverified;
        }
        let page = &workspace.page;
        let current = harmion_wiki_core::normalize_body(&buffer.text.get_untracked());
        let remote_body = harmion_wiki_core::normalize_body(&page.body);
        if remote_body == current {
            *buffer.saved_body.borrow_mut() = page.body.clone();
            buffer.dirty.set(false);
            buffer.save_error.set(None);
            buffer.conflict.set(None);
            self.update_summary_from_page(id, page);
            self.embed_revs
                .update(|revs| revs.insert(id.to_owned(), page.rev));
            return BasisOutcome::AlreadyStored;
        }
        if !buffer.dirty.get() {
            // The draft was reverted to the committed body while the basis
            // check was in flight. A clean buffer simply follows the server's
            // current body; this is an external update, not a conflict.
            self.install_workspace_with_summary(id, workspace.clone(), false, true);
            self.update_summary_from_page(id, page);
            self.embed_revs
                .update(|revs| revs.insert(id.to_owned(), page.rev));
            self.mark_other_buffers_stale(id);
            self.redecorate_embed_hosts_of(id);
            self.status.set(self.source.status());
            return BasisOutcome::AlreadyStored;
        }
        if remote_body != harmion_wiki_core::normalize_body(&buffer.saved_body.borrow()) {
            self.note_conflict(
                id,
                &Conflict {
                    fields: vec![ConflictField::Body],
                    current_rev: page.rev,
                    updated_label: page.updated_label.clone(),
                },
            );
            return BasisOutcome::Conflict;
        }
        BasisOutcome::Proceed
    }

    fn note_save_failure(&self, id: &str) {
        let raw = self
            .buffer(id)
            .and_then(|buffer| buffer.save_problem.get_untracked())
            .map(|problem| problem.raw)
            .unwrap_or_else(|| "保存できません".to_owned());
        let connected = self.source.status() == Source::Server;
        let kind = classify_save_error(&raw, connected);
        self.note_save_failure_with(id, &raw, kind);
    }

    fn note_save_failure_with(&self, id: &str, raw: &str, kind: SaveProblemKind) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        buffer.save_error.set(Some("保存できません".to_owned()));
        if buffer.conflict.get_untracked().is_some() {
            return;
        }
        self.record_save_problem(id, kind, raw);
        if buffer.retry_stopped.get() {
            return;
        }
        let delay = buffer
            .retry_delay_ms
            .get()
            .clamp(AUTOSAVE_DELAY_MS, MAX_RETRY_DELAY_MS);
        buffer
            .retry_delay_ms
            .set((delay.saturating_mul(2)).min(MAX_RETRY_DELAY_MS));
        self.schedule_save(id, delay);
    }

    fn update_summary_after_save(&self, id: &str, body: &str, receipt: &OperationReceipt) {
        let excerpt = excerpt_of(body);
        self.summaries.update(|items| {
            if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                summary.rev = receipt.rev;
                summary.updated_label = "たった今".to_owned();
                summary.excerpt = excerpt.clone();
            }
        });
    }

    fn update_summary_from_page(&self, id: &str, page: &Content) {
        let mut summary = Summary::from(page);
        self.summaries.update(|items| {
            if let Some(existing) = items.iter_mut().find(|summary| summary.id == id) {
                summary.outgoing_count = existing.outgoing_count;
                summary.backlinks_count = existing.backlinks_count;
                *existing = summary;
            }
        });
    }

    /// Saves `id` synchronously when it is dirty. Returns whether the buffer is
    /// clean afterwards; callers that would discard the view must keep it when
    /// this returns false.
    fn flush_buffer(&self, id: &str) -> bool {
        let Some(buffer) = self.buffer(id) else {
            return true;
        };
        // A Content removed by a subscription has no writable target anymore.
        // Its draft stays readable while the tab is open, but it must not
        // look like a save that can still succeed and pin the window forever.
        if buffer.deleted.get() {
            return true;
        }
        if buffer.retry_stopped.get() {
            // 「ローカル下書きを保持」 deliberately keeps the draft without
            // sending. Closing must not silently retry or discard it.
            return !buffer.dirty.get();
        }
        if buffer.dirty.get() {
            self.save_document(id);
        }
        !buffer.dirty.get()
    }

    /// Commits an uncommitted title draft before a save, close or window close
    /// flushes the body. An empty title follows the existing rule (the field
    /// returns to the committed title); a failed commit keeps the draft and
    /// returns false so the caller can keep the tab open.
    fn flush_title_draft(&self, id: &str) -> bool {
        let Some(buffer) = self.buffer(id) else {
            return true;
        };
        if buffer.deleted.get() {
            return true;
        }
        let draft = buffer.title_draft.get_untracked();
        let committed = buffer.saved_title.borrow().clone();
        if draft == committed {
            return true;
        }
        if draft.trim().is_empty() {
            self.commit_title_inner(id, &draft, false);
            return true;
        }
        self.commit_title_inner(id, &draft, false);
        let Some(buffer) = self.buffer(id) else {
            return true;
        };
        buffer.title_draft.get_untracked() == *buffer.saved_title.borrow()
    }

    pub(crate) fn save_active(&self) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let _ = self.flush_title_draft(&id);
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

    /// 「今すぐ再試行」 in the status popover: resume every stopped or failed
    /// draft now instead of waiting for the next backoff.
    fn retry_status(&self) {
        let ids: Vec<String> = self
            .buffers
            .borrow()
            .iter()
            .filter(|(_, buffer)| {
                buffer.dirty.get()
                    || buffer.save_problem.get_untracked().is_some()
                    || buffer.pending_write.borrow().is_some()
            })
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            // Offline with no pending draft: the explicit retry is a
            // connection refresh rather than a save.
            self.refresh_summaries();
            return;
        }
        for id in ids {
            let Some(buffer) = self.buffer(&id) else {
                continue;
            };
            buffer.retry_stopped.set(false);
            buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
            if buffer.save_problem.get_untracked().is_some() {
                buffer.save_problem.set(None);
            }
            self.bump_status();
            self.save_document_inner(&id, false);
        }
    }

    /// 「再試行を中止（ローカル下書きを保持）」: cancel the worker's retry
    /// loop and the UI retry timer, keep the dirty draft, and stop automatic
    /// sending until an explicit retry.
    fn stop_retrying(&self) {
        let ids: Vec<String> = self
            .buffers
            .borrow()
            .iter()
            .filter(|(_, buffer)| {
                buffer.dirty.get()
                    || buffer.save_problem.get_untracked().is_some()
                    || buffer.pending_write.borrow().is_some()
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut changed = false;
        for id in ids {
            let Some(buffer) = self.buffer(&id) else {
                continue;
            };
            let token = buffer.schedule_token.get().wrapping_add(1);
            buffer.schedule_token.set(token);
            buffer.retry_stopped.set(true);
            buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
            if let Some(pending) = self.writes.borrow_mut().remove(&id) {
                self.save_runner.cancel_plan(&pending.plan.request_id);
            }
            *buffer.pending_write.borrow_mut() = None;
            self.pending_basis.borrow_mut().remove(&id);
            if let Some(mut problem) = buffer.save_problem.get_untracked() {
                problem.stopped = true;
                buffer.save_problem.set(Some(problem));
            } else if buffer.dirty.get() {
                let raw = buffer
                    .save_error
                    .get_untracked()
                    .unwrap_or_else(|| "保存できません".to_owned());
                let kind = classify_save_error(&raw, self.source.status() == Source::Server);
                let http_status = match kind {
                    SaveProblemKind::Server => parse_http_status(&raw).or(Some(500)),
                    SaveProblemKind::Unreachable | SaveProblemKind::Retrying => {
                        parse_http_status(&raw)
                    }
                };
                buffer.save_problem.set(Some(SaveProblem {
                    kind,
                    summary: save_problem_summary(kind).to_owned(),
                    raw,
                    http_status,
                    attempts: buffer.save_attempts.get().max(1),
                    last_attempt: Some(local_now()),
                    stopped: true,
                }));
            }
            if buffer.dirty.get() && buffer.save_error.get_untracked().is_none() {
                buffer.save_error.set(Some("保存できません".to_owned()));
            }
            changed = true;
        }
        if changed {
            self.bump_status();
        }
    }

    fn toggle_status(&self) {
        let open = !self.status_open.get_untracked();
        self.status_open.set(open);
        self.status_detail_open.set(false);
        self.status_copied.set(false);
    }

    fn close_status(&self) {
        self.status_open.set(false);
        self.status_detail_open.set(false);
        self.status_copied.set(false);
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
            if let Some(buffer) = self.buffer(&id)
                && buffer.retry_stopped.get()
            {
                // An explicit save (Ctrl+S or the Neovim command) resumes a
                // stopped retry.
                buffer.retry_stopped.set(false);
                if buffer.save_problem.get_untracked().is_some() {
                    buffer.save_problem.set(None);
                }
                self.bump_status();
            }
            if !self.flush_buffer(&id) {
                all_ok = false;
                self.show_save_failure(&id);
            }
        }
        all_ok
    }

    fn flush_all(&self) -> bool {
        // Flush every buffer, not only those reachable from a tab: a pinned
        // embed target (dirty or conflicted) has no tab of its own, and closing
        // the window must not drop its edits or hide its conflict.
        let buffers: Vec<(String, Rc<DocumentBuffer>)> = self
            .buffers
            .borrow()
            .iter()
            .map(|(id, buffer)| (id.clone(), buffer.clone()))
            .collect();
        let mut all_ok = true;
        for (id, buffer) in buffers {
            if !self.flush_title_draft(&id) {
                all_ok = false;
                self.show_save_failure(&id);
            }
            if buffer.dirty.get() && !self.flush_buffer(&id) {
                all_ok = false;
                self.show_save_failure(&id);
            }
        }
        all_ok
    }

    /// Flushes this window's tabs and the editable embeds reachable from them.
    /// Used when closing one window while another stays open: a failed save in
    /// another window's document must not keep this window from closing.
    fn flush_window_tabs(&self) -> bool {
        let roots = self
            .tabs
            .get_untracked()
            .into_iter()
            .filter(|tab| !is_home_id(&tab.id))
            .map(|tab| tab.id);
        let ids = self.reachable_buffers(roots);
        let mut all_ok = true;
        for id in ids {
            if !self.flush_title_draft(&id) {
                all_ok = false;
                self.show_save_failure(&id);
            }
            if self.buffer(&id).is_some_and(|buffer| buffer.dirty.get()) && !self.flush_buffer(&id)
            {
                all_ok = false;
                self.show_save_failure(&id);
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
        self.clear_save_problem(id);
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
                let rev = workspace.page.rev;
                if rev <= base {
                    eprintln!(
                        "wiki-gui: reload after conflict for {id} returned revision {} (not newer than {base})",
                        rev
                    );
                    buffer
                        .save_error
                        .set(Some("新しい版が見つかりません".to_owned()));
                    self.status.set(self.source.status());
                    return;
                }
                buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
                if buffer.in_preedit() {
                    // Do not rewrite the body under an active composition; the
                    // reloaded copy goes in once it settles.
                    *buffer.pending_workspace.borrow_mut() = Some(PendingWorkspace {
                        workspace,
                        reload: true,
                        generation: buffer.save_generation.get(),
                    });
                    self.schedule_pending_workspace(id);
                    self.status.set(self.source.status());
                    return;
                }
                // Embeds of this page and the summary list must follow the
                // reloaded revision; otherwise another tab keeps rendering the
                // pre-conflict revision.
                self.install_workspace(id, workspace, true);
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
        // Capture the conflict fields before the body save clears the conflict:
        // a simultaneous body+title conflict must still retry the title even
        // when its draft happens to equal the old committed title.
        let conflict_fields = conflict.fields.clone();
        // Write the body when it is a draft, or when a body conflict is being
        // overwritten with the text the user reverted to. A title-only conflict
        // must not clobber the body the other device may have changed.
        let body_overwritten = buffer.dirty.get() || conflict_fields.contains(&ConflictField::Body);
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
        let title_conflict = conflict_fields.contains(&ConflictField::Title);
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
        if !is_home_id(&target_id) {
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

    /// `Ctrl+1`..`Ctrl+8` select that tab, and `Ctrl+9` selects the last one.
    fn switch_to_numbered_tab(&self, number: usize) {
        let tabs = self.tabs.get_untracked();
        if tabs.is_empty() || number == 0 {
            return;
        }
        let index = if number >= 9 {
            tabs.len() - 1
        } else {
            number - 1
        };
        if index < tabs.len() {
            self.switch_tab(index);
        }
    }

    fn close_tab(&self, index: usize) {
        let mut tabs = self.tabs.get_untracked();
        if tabs.len() <= 1 || index >= tabs.len() {
            return;
        }
        let id = tabs[index].id.clone();
        if !self.flush_title_draft(&id) || !self.flush_buffer(&id) {
            // Keep the tab (and its buffer) so the edits are not dropped.
            return;
        }
        let active = self.active_index();
        let closed = tabs.remove(index);
        let new_active = if index < active {
            active - 1
        } else {
            active.min(tabs.len() - 1)
        };
        if !is_home_id(&closed.id) {
            self.push_closed_tab(ClosedTab {
                id: closed.id.clone(),
                title: closed.title.clone(),
                kind: closed.kind.clone(),
                window_id: Some(self.window_id),
            });
        }
        self.discard_view(&closed.view_id);
        self.home_scrolls.borrow_mut().remove(&closed.id);
        self.tabs.set(tabs);
        self.active.set(new_active);
        self.release_buffer_if_unused(&id);
        self.prune_interpreter_reruns(&[id]);
        self.persist_session();
    }

    fn close_tab_by_id(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.close_tab(index);
        }
    }

    /// Records a closed tab for `Ctrl+Shift+T` (design §3). The newest closed
    /// tab is restored first; a repeat entry moves to the end.
    fn push_closed_tab(&self, tab: ClosedTab) {
        let id = tab.id.clone();
        self.closed_tabs.update(|tabs| {
            tabs.retain(|entry| entry.id != id);
            tabs.push(tab);
            if tabs.len() > MAX_CLOSED_TABS {
                tabs.drain(0..tabs.len() - MAX_CLOSED_TABS);
            }
        });
    }

    /// `Ctrl+Shift+T`: reopen the most recently closed tab, or focus it when
    /// this window already shows it.
    fn reopen_closed_tab(&self) {
        let Some(entry) = self.closed_tabs.get_untracked().last().cloned() else {
            return;
        };
        self.closed_tabs.update(|tabs| {
            tabs.pop();
        });
        // Reopen in the window it was closed in. If that window is gone, a new
        // window takes its id and receives the tab.
        let origin = entry.window_id;
        let target =
            origin.filter(|id| self.windows.borrow().iter().any(|window| window.id == *id));
        if let Some(window_id) = target {
            if window_id == self.window_id {
                self.open(&entry.id, &entry.title, &entry.kind, true);
                if let Some(index) = self.find_tab(&entry.id) {
                    self.switch_tab(index);
                }
            } else {
                self.open_tab_in_window(window_id, &entry);
            }
            self.persist_session();
            return;
        }
        if let Some(window_id) = origin {
            let state = Self::new_window_state_with_id(self.core.clone(), Some(window_id));
            state.open(&entry.id, &entry.title, &entry.kind, false);
            open_window(
                WindowOptions::new()
                    .title("Folio")
                    .size(1600, 1000)
                    .top_level(),
                move || layout(&state),
            );
            self.persist_session();
            return;
        }
        // Older cache entries carry no window id: use this window.
        if let Some(index) = self.find_tab(&entry.id) {
            self.switch_tab(index);
            self.persist_session();
            return;
        }
        self.open(&entry.id, &entry.title, &entry.kind, true);
        if let Some(index) = self.find_tab(&entry.id) {
            self.switch_tab(index);
        }
        self.persist_session();
    }

    /// Adds a tab for `entry` to another open window's tab list and focuses it.
    /// The document buffer is shared through the core, so the other window's
    /// layout mounts the same text.
    fn open_tab_in_window(&self, window_id: u64, entry: &ClosedTab) -> bool {
        let registry = self
            .windows
            .borrow()
            .iter()
            .find(|window| window.id == window_id)
            .cloned();
        let Some(registry) = registry else {
            return false;
        };
        let mut tabs = registry.tabs.get_untracked();
        if let Some(index) = tabs.iter().position(|tab| tab.id == entry.id) {
            registry.active.set(index);
            return true;
        }
        let (title, kind) = self
            .ensure_buffer_loaded(&entry.id)
            .unwrap_or((entry.title.clone(), entry.kind.clone()));
        tabs.push(FolioTab {
            id: entry.id.clone(),
            title,
            kind,
            history: vec![entry.id.clone()],
            history_scroll: vec![0.0],
            history_index: 0,
            view_id: self.next_view_id(),
            folded: signal(Vec::new()),
        });
        let index = tabs.len() - 1;
        registry.tabs.set(tabs);
        registry.active.set(index);
        true
    }
    /// Flushes this window's dirty documents and discards only its own
    /// `ViewState`. Returns false when a save failed, so the window stays open
    /// (the same rule as `on_close_request`'s flush). Buffers still reachable
    /// from another window keep their shared `DocumentBuffer`.
    fn close_window(&self) -> bool {
        if self.close_pending.get() {
            return false;
        }
        let is_last = self.windows.borrow().len() <= 1;
        // Closing one of several windows flushes only this window's tabs and
        // their embeds. Closing the last window ends the process (the runner
        // closes the remaining windows with it), so every buffer is flushed
        // then, including a pinned embed target with no tab of its own.
        let flushed = if is_last {
            self.flush_all()
        } else {
            self.flush_window_tabs()
        };
        if !flushed {
            if self.save_runner.is_async() && self.has_pending_reachable(is_last) {
                // Do not wait on the UI thread. The worker result will call
                // try_complete_pending_close after it has been applied.
                self.close_pending.set(true);
                self.ensure_save_pump();
            }
            return false;
        }
        self.finish_window_close(is_last);
        true
    }

    fn has_pending_reachable(&self, is_last: bool) -> bool {
        let ids: BTreeSet<String> = if is_last {
            self.buffers.borrow().keys().cloned().collect()
        } else {
            let roots = self
                .tabs
                .get_untracked()
                .into_iter()
                .filter(|tab| !is_home_id(&tab.id))
                .map(|tab| tab.id);
            self.reachable_buffers(roots)
        };
        ids.iter().any(|id| {
            self.writes
                .borrow()
                .get(id)
                .is_some_and(|pending| pending.in_flight)
                || self.pending_basis.borrow().contains_key(id)
        })
    }

    /// Called after save events are applied. A pending close can only finish
    /// once every reachable save is clean; a definitive failure clears the
    /// pending close and leaves the window open.
    fn try_complete_pending_close(&self) {
        if !self.close_pending.get() || self.close_checking.replace(true) {
            return;
        }
        let is_last = self.windows.borrow().len() <= 1;
        if self.has_pending_reachable(is_last) {
            // A basis read or a worker retry is still active. Starting another
            // plan here would race it.
            self.ensure_save_pump();
            self.close_checking.set(false);
            return;
        }
        let flushed = if is_last {
            self.flush_all()
        } else {
            self.flush_window_tabs()
        };
        if flushed {
            self.close_pending.set(false);
            let handle = self.close_handle.borrow_mut().take();
            self.finish_window_close(is_last);
            if let Some(handle) = handle {
                handle.close();
            }
        } else if self.has_pending_reachable(is_last) {
            self.ensure_save_pump();
        } else {
            // The save failed or conflicted: keep the window open.
            self.close_pending.set(false);
        }
        self.close_checking.set(false);
    }

    fn finish_window_close(&self, is_last: bool) {
        let tabs = self.tabs.get_untracked();
        let fallback = (
            tabs.iter().map(session_tab).collect::<Vec<_>>(),
            self.active_index(),
        );
        for tab in &tabs {
            if !is_home_id(&tab.id) {
                self.push_closed_tab(ClosedTab {
                    id: tab.id.clone(),
                    title: tab.title.clone(),
                    kind: tab.kind.clone(),
                    window_id: Some(self.window_id),
                });
            }
        }
        for tab in &tabs {
            self.discard_view(&tab.view_id);
        }
        self.unregister_window(self.window_id);
        self.release_unreachable_buffers();
        if is_last {
            // No window remains registered, so `windows` would be empty and the
            // next launch would restore nothing. Save this window's tabs as the
            // SessionFile fallback.
            self.persist_session_with(Some(fallback));
        } else {
            self.persist_session();
        }
    }

    fn open_in_new_window_with_fragment(
        &self,
        id: &str,
        title: &str,
        kind: &str,
        fragment: Option<&str>,
    ) {
        let state = self.new_window_for(id, title, kind, fragment);
        open_window(
            WindowOptions::new()
                .title("Folio")
                .size(1600, 1000)
                .top_level(),
            move || layout(&state),
        );
    }

    /// Builds a window state with one page open and a pending heading fragment.
    fn new_window_for(&self, id: &str, title: &str, kind: &str, fragment: Option<&str>) -> Self {
        let state = self.window_opening(id, title, kind);
        if let Some(fragment) = fragment {
            state.apply_fragment(id, fragment);
        }
        state
    }

    /// Builds a fresh window state over the shared core with one page open.
    fn window_opening(&self, id: &str, title: &str, kind: &str) -> Self {
        let state = Self::new_window_state(self.core.clone());
        state.open(id, title, kind, false);
        state
    }

    pub(crate) fn open_page(&self, id: &str, title: &str, kind: &str) {
        self.open(id, title, kind, false);
    }

    /// `Ctrl+T` and the tab bar's `+`: open a new temporary home tab. Existing
    /// home tabs stay open, so several can be used at once (design §6).
    fn open_home(&self) {
        *self.pending_scroll.borrow_mut() = None;
        if let Some(active) = self.active_id_untracked() {
            let _ = self.flush_buffer(&active);
        }
        let index = self.tabs.get_untracked().len();
        let view_id = self.next_view_id();
        let has_home = self
            .tabs
            .get_untracked()
            .iter()
            .any(|tab| is_home_id(&tab.id));
        let id = if has_home {
            format!("{HOME_TAB_ID}:{view_id}")
        } else {
            HOME_TAB_ID.to_owned()
        };
        self.tabs.update(|tabs| tabs.push(home_tab(id, view_id)));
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
                history_scroll: vec![0.0],
                history_index: 0,
                view_id: self.next_view_id(),
                folded: signal(Vec::new()),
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
                history_scroll: vec![0.0],
                history_index: 0,
                view_id: self.next_view_id(),
                folded: signal(Vec::new()),
            };
            self.tabs.set(vec![tab]);
            self.active.set(0);
            self.persist_session();
            return;
        }
        let index = self.active_index();
        let current = self.tabs.get_untracked().get(index).cloned();
        let current_id = current.as_ref().map(|tab| tab.id.clone());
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
        let from_home = current_id.as_deref().is_some_and(is_home_id);
        if from_home && let Some(current) = current_id.as_deref() {
            self.home_scrolls.borrow_mut().remove(current);
        }
        let current_scroll = current_id
            .as_deref()
            .map(|current| self.current_scroll_for(current))
            .unwrap_or(0.0);
        // A plain navigation starts a new history entry; an older history
        // scroll restoration must not fire on the page being opened now.
        *self.pending_scroll.borrow_mut() = None;
        // Drop the old view's handles before the tab swaps documents: the
        // reactive row effect may mount the new document inside `tabs.update`
        // and must be able to register the same view id cleanly.
        if let Some(old) = current_id.as_deref()
            && old != id
            && let Some(view_id) = current.as_ref().map(|tab| tab.view_id.as_str())
        {
            self.discard_view(view_id);
        }
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.id = id.to_owned();
                tab.title = title;
                tab.kind = kind;
                tab.folded.set(Vec::new());
                if from_home {
                    // The temporary home tab is overwritten, not kept in
                    // history.
                    tab.history = vec![id.to_owned()];
                    tab.history_scroll = vec![0.0];
                    tab.history_index = 0;
                } else {
                    let upto = tab.history_index.min(tab.history.len().saturating_sub(1));
                    let mut history = tab.history[..=upto].to_vec();
                    let mut scrolls = tab.history_scroll[..=upto].to_vec();
                    if let Some(slot) = scrolls.get_mut(upto) {
                        *slot = current_scroll;
                    }
                    history.push(id.to_owned());
                    scrolls.push(0.0);
                    tab.history_index = history.len() - 1;
                    tab.history = history;
                    tab.history_scroll = scrolls;
                }
            }
        });
        if let Some(old) = current_id
            && old != id
        {
            self.release_buffer_if_unused(&old);
        }
        self.persist_session();
    }

    /// The scroll offset of the window's view of `id`, in logical pixels.
    fn current_scroll_for(&self, id: &str) -> f32 {
        let Some((_, view)) = self.view_for_id(id) else {
            return 0.0;
        };
        view.scroll.scroll_offset().y
    }

    /// Applies a history entry's saved scroll once its row has mounted. The
    /// scroll is scheduled after layout so the content height is final.
    fn apply_pending_scroll(&self, id: &str) {
        let pending = self.pending_scroll.borrow().clone();
        let Some((pending_id, y)) = pending else {
            return;
        };
        if pending_id != id {
            return;
        }
        let Some((_, _, view)) = self.active_view() else {
            return;
        };
        if view.host.get().is_none() {
            return;
        }
        self.pending_scroll.borrow_mut().take();
        let physical = anti_webui::core::tree::with_doc(|document| document.scale.px(y));
        view.scroll.scroll_to_after_layout(0, physical);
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
        let current_scroll = self.current_scroll_for(&tab.id);
        let target_scroll = tab.history_scroll.get(position).copied().unwrap_or(0.0);
        // Remember where this entry was before leaving it.
        let save_scroll = move |tab: &mut FolioTab| {
            let current = tab
                .history_index
                .min(tab.history_scroll.len().saturating_sub(1));
            if let Some(slot) = tab.history_scroll.get_mut(current) {
                *slot = current_scroll;
            }
            tab.history_index = position;
        };
        if id == tab.id {
            self.tabs.update(|tabs| {
                if let Some(tab) = tabs.get_mut(index) {
                    save_scroll(tab);
                }
            });
            *self.pending_scroll.borrow_mut() = Some((id.clone(), target_scroll));
            self.apply_pending_scroll(&id);
            return;
        }
        if let Some(other) = self.find_tab(&id) {
            if other != index {
                // The history position still advances in the tab the user came
                // from, then the existing tab is focused.
                self.tabs.update(|tabs| {
                    if let Some(tab) = tabs.get_mut(index) {
                        save_scroll(tab);
                    }
                });
                *self.pending_scroll.borrow_mut() = Some((id, target_scroll));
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
        // Drop the old view's handles before the tab swaps documents so the
        // reactive row effect can register the new view with the same id.
        // The pending scroll is in place before the swap too: the focus effect
        // may run synchronously inside the signal update.
        self.discard_view(&tab.view_id);
        *self.pending_scroll.borrow_mut() = Some((id.clone(), target_scroll));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                save_scroll(tab);
                tab.id = id.clone();
                tab.title = title;
                tab.kind = kind;
                tab.history_index = position;
                tab.folded.set(Vec::new());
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
        match self.source.create_page("無題のページ", "") {
            Ok(content) => {
                self.new_page_error.set(None);
                let mut summary = Summary::from(&content);
                summary.outgoing_count = Some(0);
                summary.backlinks_count = Some(0);
                self.summaries.update(|items| {
                    items.retain(|item| item.id != summary.id);
                    items.insert(0, summary);
                });
                let buffer = self.buffer_for(&content.id);
                *buffer.saved_body.borrow_mut() = content.body.clone();
                *buffer.saved_title.borrow_mut() = content.title.clone();
                *buffer.saved_kind.borrow_mut() = content.content_type.clone();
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
                    history_scroll: vec![0.0],
                    history_index: 0,
                    view_id: self.next_view_id(),
                    folded: signal(Vec::new()),
                };
                let active_index = self.active_index();
                let from_home = self
                    .tabs
                    .get_untracked()
                    .get(active_index)
                    .is_some_and(|current| is_home_id(&current.id));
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
                self.rebuild_titles();
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for buffer in buffers {
                    buffer.redecorate_all();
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
        self.persist_session_with(None);
    }

    fn persist_session_with(&self, fallback: Option<(Vec<SessionTab>, usize)>) {
        if self.snapshot {
            return;
        }
        let windows_state: Vec<(u64, Signal<Vec<FolioTab>>, Signal<usize>)> = self
            .windows
            .borrow()
            .iter()
            .map(|window| (window.id, window.tabs, window.active))
            .collect();
        let mut windows: Vec<SessionWindow> = Vec::new();
        for (window_id, tabs_signal, active_signal) in windows_state {
            let tabs = tabs_signal.get_untracked();
            let active = active_signal
                .get_untracked()
                .min(tabs.len().saturating_sub(1));
            windows.push(SessionWindow {
                id: window_id,
                tabs: tabs.iter().map(session_tab).collect(),
                active,
            });
        }
        let closed_tabs: Vec<SessionClosedTab> = self
            .closed_tabs
            .get_untracked()
            .into_iter()
            .map(|tab| SessionClosedTab {
                id: tab.id,
                title: tab.title,
                kind: tab.kind,
                window_id: tab.window_id,
            })
            .collect();
        let (tabs, active) = windows
            .first()
            .map(|window| (window.tabs.clone(), window.active))
            .or(fallback)
            .unwrap_or_default();
        self.source.store_session(SessionFile {
            tabs,
            active,
            windows,
            closed_tabs,
        });
    }

    pub(crate) fn open_title(&self, title: &str) {
        if let Some(summary) = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.title == title)
        {
            self.record_frecency(&summary.id);
            self.open_page(&summary.id, &summary.title, &summary.content_type);
        }
    }

    /// Opens a body link (FR-10, D-52). `raw` is the `[[...]]` target, the part
    /// before `|`: an `id:` reference uses the id, anything else resolves through
    /// the summaries by title or alias, and a title with no page is created and
    /// opened (requirements §5.2: 書けば作る).
    fn activate_link(&self, activation: &LinkActivation) {
        let raw = activation.target.as_str();
        let gesture = activation.gesture;
        let source_id = activation.source_id.as_str();
        let target = raw.trim();
        if target.is_empty() {
            return;
        }
        let fragment = target
            .split_once('#')
            .map(|(_, fragment)| fragment.trim())
            .filter(|fragment| !fragment.is_empty());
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
                Some(summary) => self.open_with_gesture_fragment(
                    &summary.id,
                    &summary.title,
                    &summary.content_type,
                    gesture,
                    fragment,
                ),
                None => self.open_with_gesture_fragment(id, "", "page", gesture, fragment),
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
            0 => {
                self.create_and_open(title, gesture);
            }
            1 => {
                let summary = candidates.remove(0);
                self.open_with_gesture_fragment(
                    &summary.id,
                    &summary.title,
                    &summary.content_type,
                    gesture,
                    fragment,
                );
            }
            _ => {
                // D-58: created-oldest first, ContentId ascending on a tie.
                candidates.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
                self.chooser_selected.set(0);
                self.chooser_always.set(false);
                self.chooser.set(Some(TitleChooser {
                    gesture,
                    title: title.to_owned(),
                    fragment: fragment.map(str::to_owned),
                    candidates,
                    source_id: source_id.to_owned(),
                    link: activation.click.clone(),
                }));
            }
        }
    }

    /// Opens one chooser candidate. When the "open this page from now on"
    /// checkbox is on, the clicked host-body link is first normalized to
    /// `[[id:<hex>|<label>]]` as one undoable edit; a missing or stale link
    /// range leaves the body alone.
    fn choose_candidate(&self, index: usize) {
        let Some(chooser) = self.chooser.get_untracked() else {
            return;
        };
        let Some(summary) = chooser.candidates.get(index).cloned() else {
            return;
        };
        let always = self.chooser_always.get_untracked();
        self.chooser.set(None);
        self.chooser_always.set(false);
        if always {
            self.normalize_chooser_link(&chooser, &summary.id);
        }
        self.open_with_gesture_fragment(
            &summary.id,
            &summary.title,
            &summary.content_type,
            chooser.gesture,
            chooser.fragment.as_deref(),
        );
        self.focus_active_editor();
    }

    fn normalize_chooser_link(&self, chooser: &TitleChooser, target_id: &str) {
        let Some(link) = &chooser.link else {
            return;
        };
        if self.buffer(&chooser.source_id).is_none() {
            return;
        }
        // Edit the editor the link was clicked in: a tab body uses the buffer's
        // tab editor, while an in-place embed click carries the embed's own
        // editor handle (the target buffer's tab editor may not be attached).
        let Some(body) = link.editor.with(|editor| editor.text.clone()) else {
            return;
        };
        let range = link.range.clone();
        if range.start > range.end
            || range.end > body.len()
            || !body.is_char_boundary(range.start)
            || !body.is_char_boundary(range.end)
            || body.get(range.clone()) != Some(link.source.as_str())
        {
            return;
        }
        let Some(inner) = link
            .source
            .strip_prefix("[[")
            .and_then(|source| source.strip_suffix("]]"))
        else {
            return;
        };
        let target = inner.split('|').next().unwrap_or(inner).trim();
        if target.is_empty() || target.starts_with("id:") {
            return;
        }
        if let Ok(document) = harmion_wiki_core::parse_document(&body)
            && let Some(block) = document
                .blocks
                .iter()
                .find(|block| block.start <= range.start && range.start < block.end)
            && matches!(
                block.kind,
                harmion_wiki_core::BlockKind::Code(_) | harmion_wiki_core::BlockKind::Embed(_)
            )
        {
            // Only host-body prose links normalize; code and embeds are left alone.
            return;
        }
        // Preserve a heading fragment in the id reference so the normalized
        // link still lands on the same heading: `[[Dup#節]]` becomes
        // `[[id:<hex>#節|Dup#節]]`.
        let (title, fragment) = match target.split_once('#') {
            Some((title, fragment)) => (title.trim(), Some(fragment.trim())),
            None => (target, None),
        };
        if title.is_empty() {
            return;
        }
        let id_ref = match fragment.filter(|fragment| !fragment.is_empty()) {
            Some(fragment) => format!("id:{target_id}#{fragment}"),
            None => format!("id:{target_id}"),
        };
        let replacement = format!("[[{id_ref}|{}]]", link.label);
        if body.get(range.clone()) == Some(replacement.as_str()) {
            return;
        }
        link.editor.replace(range, &replacement);
    }

    /// Opens a resolved page with the gesture the click asked for.
    fn open_with_gesture(&self, id: &str, title: &str, kind: &str, gesture: LinkGesture) {
        self.open_with_gesture_fragment(id, title, kind, gesture, None);
    }

    /// Opens a resolved page with the click gesture and, for Current/NewWindow,
    /// lands on the heading named by a `#fragment`.
    fn open_with_gesture_fragment(
        &self,
        id: &str,
        title: &str,
        kind: &str,
        gesture: LinkGesture,
        fragment: Option<&str>,
    ) {
        // Home cards, body links, link cards, palette rows and daily opens all
        // pass through here, so every page transition is recorded once.
        self.record_frecency(id);
        match gesture {
            LinkGesture::Current => {
                self.open_page(id, title, kind);
                if let Some(fragment) = fragment {
                    self.jump_to_fragment(fragment);
                }
            }
            LinkGesture::Background => self.open(id, title, kind, true),
            LinkGesture::NewWindow => {
                self.open_in_new_window_with_fragment(id, title, kind, fragment)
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
        let _ = self.create_page_and_open(title, &format!("# {title}\n\n"), gesture);
    }

    /// Creates a page with an explicit body and opens it with `gesture`.
    /// Returns the new ContentId on success.
    fn create_page_and_open(
        &self,
        title: &str,
        body: &str,
        gesture: LinkGesture,
    ) -> Option<String> {
        self.create_page_and_open_with(title, body, &[], &[], gesture)
    }

    fn create_page_and_open_with(
        &self,
        title: &str,
        body: &str,
        attributes: &[Attribute],
        kinds: &[String],
        gesture: LinkGesture,
    ) -> Option<String> {
        match self.source.create_page_with(title, body, attributes, kinds) {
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
                Some(content.id)
            }
            Err(error) => {
                eprintln!("wiki-gui: link target creation failed for {title}: {error}");
                self.new_page_error.set(Some("作成できません".to_owned()));
                self.status.set(self.source.status());
                None
            }
        }
    }

    /// The configured daily template Content: a `folio-settings` Content (or
    /// the older 設定 page) carries `user.daily-template`, pointing at a
    /// template Content. Missing settings, a missing template or a failed read
    /// falls back to the default daily body.
    fn daily_template(&self) -> Option<(String, harmion_wiki_core::TemplateContent)> {
        let summaries = self.summaries.get_untracked();
        let settings = summaries
            .iter()
            .find(|summary| summary.kinds.iter().any(|kind| kind == "folio-settings"))
            .or_else(|| {
                summaries
                    .iter()
                    .find(|summary| summary.is_page() && summary.title == "設定")
            })?;
        let template_id = attribute_string(&settings.attributes, "user", "daily-template")
            .or_else(|| attribute_string(&settings.attributes, "wiki", "daily-template"))?;
        let template_id = template_id.trim().to_owned();
        if template_id.is_empty() || !summaries.iter().any(|summary| summary.id == template_id) {
            return None;
        }
        let workspace = self.source.workspace(&template_id).ok()?;
        Some((
            template_id,
            harmion_wiki_core::parse_template(&workspace.page.body),
        ))
    }

    /// The body and attributes for a newly created daily page. A valid
    /// template expands `{today}` / `{title}` and friends and copies its
    /// `user.*` frontmatter; a missing or invalid template yields the default
    /// heading so the page is still created safely.
    fn daily_page_draft(&self, date: &str) -> (String, Vec<Attribute>) {
        let date =
            harmion_wiki_core::normalize_daily_date(date).unwrap_or_else(|| date.trim().to_owned());
        let mut attributes = vec![
            attribute_string_value("wiki", "period", "daily"),
            attribute_string_value("wiki", "date", &date),
        ];
        let mut user_attributes = Vec::new();
        let body = match self.daily_template() {
            Some((template_id, parsed)) => {
                attributes.push(attribute_string_value("wiki", "template", &template_id));
                user_attributes = parsed.attributes;
                let now = self.daily_now_string(&date);
                let vars = harmion_wiki_core::TemplateVars::for_day(&date, &date).with_now(&now);
                match harmion_wiki_core::render_template_checked(&parsed.body, &vars) {
                    Ok(body) if !body.trim().is_empty() => body,
                    _ => default_daily_body(&date),
                }
            }
            None => default_daily_body(&date),
        };
        for attribute in user_attributes {
            attributes.push(attribute_string_value(
                "user",
                &attribute.key,
                &attribute.value,
            ));
        }
        (body, attributes)
    }

    fn daily_now_string(&self, date: &str) -> String {
        let today = iso_date(self.today.get_untracked());
        if date == today {
            let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
            format!(
                "{date} {:02}:{:02}:{:02}",
                now.hour(),
                now.minute(),
                now.second()
            )
        } else {
            format!("{date} 00:00:00")
        }
    }

    /// Opens the daily page for an ISO date, creating it from the configured
    /// template when no page represents that day. Attribute matches win over
    /// a legacy ISO title, and a page already holding that day is reused so a
    /// daily is never duplicated.
    fn open_daily_page(&self, date: &str, gesture: LinkGesture) -> Option<String> {
        let summaries = self.summaries.get_untracked();
        if let Some(summary) = find_daily_summary(&summaries, date) {
            self.open_with_gesture(&summary.id, &summary.title, &summary.content_type, gesture);
            Some(summary.id.clone())
        } else {
            let (body, attributes) = self.daily_page_draft(date);
            self.create_page_and_open_with(date, &body, &attributes, &[], gesture)
        }
    }

    /// Opens the settings page, creating it when it does not exist yet. The
    /// desktop shell has no separate settings screen (the Android app has its
    /// own `SettingsStore`), so the page is the minimal shared home for it.
    fn open_settings_page(&self, gesture: LinkGesture) -> Option<String> {
        if let Some(summary) = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.is_page() && summary.title == "設定")
        {
            self.open_with_gesture(&summary.id, &summary.title, &summary.content_type, gesture);
            return Some(summary.id);
        }
        self.create_page_and_open("設定", "# 設定\n\n", gesture)
    }

    fn record_frecency(&self, id: &str) {
        let now = unix_now();
        let mut entries = self.frecency.get_untracked();
        if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
            entry.count = entry.count.saturating_add(1);
            entry.last_open = now;
        } else {
            entries.push(FrecencyEntry {
                id: id.to_owned(),
                count: 1,
                last_open: now,
            });
        }
        self.frecency.set(entries.clone());
        if !self.snapshot {
            self.source.store_frecency(entries);
        }
    }

    /// The active tab's Content, or None for the temporary home tab and an
    /// empty window. The external-editor command only exists for a real page.
    fn active_page_content(&self) -> Option<(String, String)> {
        let tabs = self.tabs.get_untracked();
        let tab = tabs.get(self.active_index())?;
        if is_home_id(&tab.id) {
            return None;
        }
        Some((tab.id.clone(), tab.title.clone()))
    }

    /// Flushes the active page (title draft, body, and editable embeds) and
    /// opens its ContentId in the external editor. The palette stays open on a
    /// save or launch failure so the error is visible and no edit is dropped.
    fn open_active_in_neovim(&self) {
        let Some((id, title)) = self.active_page_content() else {
            self.palette_notice
                .set(Some("開いているページがありません".to_owned()));
            return;
        };
        let saved = self.flush_title_draft(&id) && self.flush_reachable_from(&id);
        if !saved {
            self.palette_notice.set(Some("保存できません".to_owned()));
            return;
        }
        let result = {
            let opener = self.editor_opener.borrow();
            opener(&id, &title)
        };
        match result {
            Ok(outcome) => {
                eprintln!("wiki-gui: {}", outcome.message);
                if let Some(warning) = outcome.warning {
                    eprintln!("wiki-gui: {warning}");
                }
                self.close_palette();
            }
            Err(error) => {
                eprintln!("wiki-gui: neovim open failed: {error}");
                self.palette_notice
                    .set(Some("エディタを開けません".to_owned()));
            }
        }
    }

    /// Titles used when rewriting internal links in expanded copy text. The
    /// summary list is authoritative for unopened pages; open buffers provide
    /// the latest saved title when they differ.
    fn current_display_titles(&self) -> BTreeMap<String, String> {
        let mut titles: BTreeMap<String, String> = self
            .summaries
            .get_untracked()
            .into_iter()
            .map(|summary| (summary.id.clone(), summary.title))
            .collect();
        for (id, buffer) in self.buffers.borrow().iter() {
            let title = buffer.saved_title.borrow().clone();
            if !title.is_empty() {
                titles.insert(id.clone(), title);
            }
        }
        titles
    }

    /// Copies the active buffer's Markdown source verbatim, including unsaved
    /// edits and wiki syntax.
    fn copy_active_page_raw(&self) {
        let Some((id, _)) = self.active_page_content() else {
            self.palette_notice
                .set(Some("開いているページがありません".to_owned()));
            return;
        };
        let Some(buffer) = self.buffer(&id) else {
            self.palette_notice
                .set(Some("ページを読み込めません".to_owned()));
            return;
        };
        set_clipboard(ClipboardKind::Clipboard, buffer.text.get_untracked());
        self.close_palette();
    }

    /// Copies the active page's full ContentId for handing the page to another
    /// tool or agent.
    fn copy_active_page_id(&self) {
        let Some((id, _)) = self.active_page_content() else {
            self.palette_notice
                .set(Some("開いているページがありません".to_owned()));
            return;
        };
        set_clipboard(ClipboardKind::Clipboard, id);
        self.close_palette();
    }

    /// Copies the active page after asking the server's `wiki/transclude`
    /// expansion (depth 3) to inline embeds and snippet fences. Missing
    /// references and cycles are left as the server's safe comments. Internal
    /// wiki links are then rewritten to their visible names.
    fn copy_active_page_expanded(&self) {
        let Some((id, _)) = self.active_page_content() else {
            self.palette_notice
                .set(Some("開いているページがありません".to_owned()));
            return;
        };
        let expanded = match self
            .source
            .provider_call("wiki/transclude", &id, "depth: 3")
        {
            Ok(result) => result.display,
            Err(error) => {
                eprintln!("wiki-gui: transclude copy failed: {error:?}");
                self.palette_notice.set(Some("展開できません".to_owned()));
                return;
            }
        };
        let text = rewrite_copy_links(&expanded, &self.current_display_titles());
        set_clipboard(ClipboardKind::Clipboard, text);
        self.close_palette();
    }

    fn open_palette(&self) {
        self.palette_search_token
            .set(self.palette_search_token.get().wrapping_add(1));
        self.palette_headings.set(false);
        self.palette_query.set(String::new());
        self.palette_selected.set(0);
        self.palette_open.set(true);
        self.refresh_today();
        self.refresh_palette();
    }

    fn open_palette_headings(&self) {
        self.palette_search_token
            .set(self.palette_search_token.get().wrapping_add(1));
        self.palette_headings.set(true);
        self.palette_query.set(String::new());
        self.palette_selected.set(0);
        self.palette_open.set(true);
        self.refresh_today();
        self.refresh_palette();
    }

    fn close_palette(&self) {
        self.palette_search_token
            .set(self.palette_search_token.get().wrapping_add(1));
        self.palette_open.set(false);
        self.palette_query.set(String::new());
        self.palette_headings.set(false);
        self.palette_items.set(Vec::new());
        self.palette_notice.set(None);
        self.palette_selected.set(0);
        self.focus_active_editor();
    }

    fn set_palette_query(&self, query: &str) {
        let changed = self.palette_query.get_untracked() != query;
        self.palette_query.set(query.to_owned());
        if changed {
            self.palette_selected.set(0);
        }
        let token = self.palette_search_token.get().wrapping_add(1);
        self.palette_search_token.set(token);
        let headings = self.palette_headings.get_untracked() || query.trim_start().starts_with('#');
        if headings || query.trim().is_empty() {
            self.refresh_palette();
            return;
        }
        // Render the local rows (exact page, create, settings) at once and
        // debounce the synchronous search RPC so typing does not block the UI
        // or call the server for every keystroke.
        self.refresh_palette_inner(false);
        let state = self.clone();
        set_timeout(
            Duration::from_millis(PALETTE_SEARCH_DEBOUNCE_MS),
            move || {
                if state.palette_search_token.get() != token || !state.palette_open.get_untracked()
                {
                    return;
                }
                state.refresh_palette();
            },
        );
    }

    fn refresh_palette(&self) {
        self.refresh_palette_inner(true);
    }

    fn refresh_palette_inner(&self, search: bool) {
        let query = self.palette_query.get_untracked();
        let headings = self.palette_headings.get_untracked() || query.trim_start().starts_with('#');
        let titles = self.current_display_titles();
        let mut items = Vec::new();
        let mut notice = None;
        if headings {
            let needle = query
                .trim_start()
                .trim_start_matches('#')
                .trim()
                .to_lowercase();
            let outline = self.active_outline();
            let min_level = outline.iter().map(|item| item.level).min().unwrap_or(1);
            for item in outline {
                if !needle.is_empty() && !item.title.to_lowercase().contains(&needle) {
                    continue;
                }
                items.push(PaletteItem {
                    title: item.title,
                    excerpt: String::new(),
                    action: PaletteAction::Heading {
                        line: item.line,
                        level: item.level as usize,
                    },
                    shortcut: None,
                    nested: item.level > min_level,
                });
            }
            if items.is_empty() {
                notice = Some("見出しがありません".to_owned());
            }
        } else {
            let needle = query.trim();
            let neovim_keyword = is_neovim_query(needle);
            let neovim = neovim_keyword && self.active_page_content().is_some();
            let has_page = self.active_page_content().is_some();
            let copy = is_copy_query(needle) && has_page;
            let copy_id = has_page && (copy || is_id_copy_query(needle));
            if needle.is_empty() {
                self.refresh_today();
                for summary in self.frecency_pages().into_iter().take(PALETTE_EMPTY_LIMIT) {
                    items.push(PaletteItem {
                        title: summary.title.clone(),
                        excerpt: display_excerpt(&summary.excerpt, &titles),
                        action: PaletteAction::Page {
                            id: summary.id,
                            title: summary.title,
                            kind: summary.content_type,
                        },
                        shortcut: None,
                        nested: false,
                    });
                }
                let date = iso_date(self.today.get_untracked());
                let daily = find_daily_summary(&self.summaries.get_untracked(), &date)
                    .map(|summary| summary.id.clone());
                let today_is_listed = items.iter().any(|item| match &item.action {
                    PaletteAction::Page { id, title, .. } => {
                        title == &date || daily.as_deref() == Some(id.as_str())
                    }
                    _ => false,
                });
                if !today_is_listed {
                    items.push(PaletteItem {
                        title: date.clone(),
                        excerpt: String::new(),
                        action: PaletteAction::Daily { date },
                        shortcut: Some("Ctrl+D"),
                        nested: false,
                    });
                }
            } else {
                let settings = needle == "設定";
                let home = needle == "ホーム" || needle.eq_ignore_ascii_case("home");
                let exact_page = self
                    .summaries
                    .get_untracked()
                    .into_iter()
                    .find(|summary| summary.is_page() && summary.title == needle);
                let mut seen_ids = std::collections::BTreeSet::new();
                if let Some(summary) = exact_page.clone() {
                    seen_ids.insert(summary.id.clone());
                    items.push(PaletteItem {
                        title: summary.title.clone(),
                        excerpt: display_excerpt(&summary.excerpt, &titles),
                        action: PaletteAction::Page {
                            id: summary.id,
                            title: summary.title,
                            kind: summary.content_type,
                        },
                        shortcut: None,
                        nested: false,
                    });
                }
                if settings {
                    items.push(PaletteItem {
                        title: "設定".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::Settings,
                        shortcut: None,
                        nested: false,
                    });
                }
                if home {
                    items.push(PaletteItem {
                        title: "ホーム".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::Home,
                        shortcut: Some("Ctrl+T"),
                        nested: false,
                    });
                }
                if neovim {
                    items.push(PaletteItem {
                        title: "Neovim で開く".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::Neovim,
                        shortcut: None,
                        nested: false,
                    });
                }
                if copy {
                    items.push(PaletteItem {
                        title: "そのままコピー".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::CopyPlain,
                        shortcut: None,
                        nested: false,
                    });
                    items.push(PaletteItem {
                        title: "展開してコピー".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::CopyExpanded,
                        shortcut: None,
                        nested: false,
                    });
                }
                if copy_id {
                    items.push(PaletteItem {
                        title: "ID をコピー".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::CopyId,
                        shortcut: None,
                        nested: false,
                    });
                }
                if search {
                    match self.source.search(needle) {
                        Ok(results) => {
                            if results.is_empty()
                                && !settings
                                && !home
                                && !neovim
                                && !copy
                                && !copy_id
                                && exact_page.is_none()
                            {
                                notice = Some("見つかりません".to_owned());
                            }
                            let needle_lower = needle.to_lowercase();
                            let mut results = results;
                            results.sort_by_key(|summary| {
                                let title_match =
                                    summary.title.to_lowercase().contains(&needle_lower);
                                if title_match { 0 } else { 1 }
                            });
                            for summary in results {
                                if !seen_ids.insert(summary.id.clone()) {
                                    continue;
                                }
                                items.push(PaletteItem {
                                    title: summary.title.clone(),
                                    excerpt: display_excerpt(&summary.excerpt, &titles),
                                    action: PaletteAction::Page {
                                        id: summary.id,
                                        title: summary.title,
                                        kind: summary.content_type,
                                    },
                                    shortcut: None,
                                    nested: false,
                                });
                            }
                        }
                        Err(_) => {
                            notice = Some("検索できません".to_owned());
                        }
                    }
                }
                if exact_page.is_none() {
                    items.push(PaletteItem {
                        title: format!("『{needle}』を作る"),
                        excerpt: String::new(),
                        action: PaletteAction::Create {
                            title: needle.to_owned(),
                        },
                        shortcut: Some("Ctrl+Enter"),
                        nested: false,
                    });
                }
            }
        }
        self.palette_items.set(items);
        self.palette_notice.set(notice);
        // A same-query refresh (such as a debounced search result arriving)
        // keeps the highlighted row, clamped to the new list length.
        let selected = self.palette_selected.get_untracked();
        self.palette_selected
            .set(selected.min(self.palette_items.get_untracked().len().saturating_sub(1)));
    }

    fn palette_execute_index(&self, index: usize, gesture: LinkGesture) {
        let Some(item) = self.palette_items.get_untracked().get(index).cloned() else {
            return;
        };
        self.execute_palette_action(item.action, gesture);
    }

    fn palette_execute_selected(&self) {
        let index = self.palette_selected.get_untracked();
        self.palette_execute_index(index, LinkGesture::Current);
    }

    fn palette_execute_create(&self) {
        let create = self
            .palette_items
            .get_untracked()
            .iter()
            .find(|item| matches!(item.action, PaletteAction::Create { .. }))
            .map(|item| item.action.clone());
        if let Some(action) = create {
            self.execute_palette_action(action, LinkGesture::Current);
        }
    }

    fn palette_execute_today(&self) {
        self.refresh_today();
        let date = iso_date(self.today.get_untracked());
        self.execute_palette_action(PaletteAction::Daily { date }, LinkGesture::Current);
    }

    fn execute_palette_action(&self, action: PaletteAction, gesture: LinkGesture) {
        match action {
            PaletteAction::Page { id, title, kind } => {
                self.close_palette();
                self.open_with_gesture(&id, &title, &kind, gesture);
            }
            PaletteAction::Daily { date } => {
                self.close_palette();
                self.open_daily_page(&date, gesture);
            }
            PaletteAction::Create { title } => {
                self.close_palette();
                let body = format!("# {title}\n\n");
                let _ = self.create_page_and_open(&title, &body, gesture);
            }
            PaletteAction::Settings => {
                self.close_palette();
                let _ = self.open_settings_page(gesture);
            }
            PaletteAction::Home => {
                self.close_palette();
                self.open_home();
            }
            PaletteAction::Neovim => {
                // Keep the palette open until the editor accepts the request,
                // so a save or launch failure can be shown in place.
                self.open_active_in_neovim();
            }
            PaletteAction::CopyPlain => self.copy_active_page_raw(),
            PaletteAction::CopyExpanded => self.copy_active_page_expanded(),
            PaletteAction::CopyId => self.copy_active_page_id(),
            PaletteAction::Heading { line, .. } => {
                self.close_palette();
                self.jump_to_heading(line);
            }
        }
    }

    fn active_outline(&self) -> Vec<OutlineItem> {
        let Some(id) = self.active_id_untracked() else {
            return Vec::new();
        };
        let Some(buffer) = self.buffer(&id) else {
            return Vec::new();
        };
        // Parse the live buffer rather than trusting a load-time snapshot:
        // headings added, renamed or deleted since the page was opened must
        // appear with their current line numbers.
        harmion_wiki_core::outline(&buffer.text.get_untracked())
            .into_iter()
            .map(|item| OutlineItem {
                level: item.level,
                title: item.title,
                line: item.line,
            })
            .collect()
    }

    /// Scrolls the active page to the heading named by a link's `#fragment`.
    /// A missing heading leaves the page at its current position.
    fn jump_to_fragment(&self, fragment: &str) {
        let Some((id, _buffer, view)) = self.active_view() else {
            return;
        };
        let fragment = fragment.trim().trim_start_matches('#');
        if fragment.is_empty() {
            return;
        }
        if view.host.get().is_none() {
            *self.pending_fragment.borrow_mut() = Some((id, fragment.to_owned()));
            return;
        }
        self.apply_fragment(&id, fragment);
    }

    fn apply_fragment(&self, id: &str, fragment: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let text = buffer.text.get_untracked();
        let Some(item) = harmion_wiki_core::outline(&text)
            .into_iter()
            .find(|item| item.title == fragment)
        else {
            return;
        };
        if let Some(index) = self.find_tab(id) {
            self.active.set(index);
        }
        let mounted = self
            .view_for_id(id)
            .map(|(_, view)| view)
            .is_some_and(|view| view.host.get().is_some());
        if !mounted {
            // A fresh window's editor mounts after its layout is built; keep
            // the target until then instead of dropping it.
            *self.pending_fragment.borrow_mut() = Some((id.to_owned(), fragment.to_owned()));
            return;
        }
        self.jump_to_heading(item.line);
    }

    fn apply_pending_fragment(&self, id: &str) {
        let pending = self.pending_fragment.borrow().clone();
        if let Some((pending_id, fragment)) = pending
            && pending_id == id
        {
            self.pending_fragment.borrow_mut().take();
            self.apply_fragment(id, &fragment);
        }
    }

    fn jump_to_heading(&self, line: usize) {
        let Some((id, buffer, view)) = self.active_view() else {
            return;
        };
        let text = buffer.text.get_untracked();
        let offset = line_start_offset(&text, line).min(text.len());
        view.editor.select(offset, offset);
        // `OutlineItem::line` is 1-based; the editor's top line is 0-based.
        view.editor.scroll_to_line(heading_scroll_line(line));
        if view.host.get().is_some() {
            view.host.focus();
            *self.focused_document.borrow_mut() = Some(id);
        }
    }

    fn frecency_pages(&self) -> Vec<Summary> {
        let now = unix_now();
        let entries = self.frecency.get_untracked();
        let mut pages: Vec<Summary> = self
            .summaries
            .get_untracked()
            .into_iter()
            .filter(Summary::is_page)
            .collect();
        // Stable sort: pages without an entry (score 0) keep the server's
        // newest-first order (see `FrecencyEntry`).
        pages.sort_by(|a, b| {
            let score = |summary: &Summary| {
                entries
                    .iter()
                    .find(|entry| entry.id == summary.id)
                    .map(|entry| frecency_score(entry, now))
                    .unwrap_or(0.0)
            };
            score(b)
                .partial_cmp(&score(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        pages
    }

    fn open_calendar(&self) {
        self.refresh_today();
        let today = self.today.get_untracked();
        self.calendar_month.set(first_of_month(today));
        self.calendar_selected.set(today);
        self.calendar_open.set(true);
    }

    fn toggle_info(&self) {
        if self.info_open.get_untracked() {
            self.close_info();
            return;
        }
        // There is no page info on the temporary home tab or with no tab at
        // all; opening an empty popup would leave the keyboard trapped for
        // nothing.
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        if is_home_id(&id) {
            return;
        }
        self.info_open.set(true);
    }

    fn close_info(&self) {
        self.info_open.set(false);
        self.focus_active_editor();
    }

    /// Opens the delete confirmation for the active page from the info popup.
    fn open_delete(&self) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        if is_home_id(&id) {
            return;
        }
        let title = self
            .tabs
            .get_untracked()
            .into_iter()
            .find(|tab| tab.id == id)
            .map(|tab| tab.title)
            .unwrap_or_default();
        self.info_open.set(false);
        self.delete_error.set(None);
        self.delete_target.set(Some(DeleteTarget { id, title }));
        self.delete_open.set(true);
    }

    fn close_delete(&self) {
        self.delete_open.set(false);
        self.delete_target.set(None);
        self.delete_error.set(None);
        self.focus_active_editor();
    }

    /// Confirms the delete: the server call decides, then the tab and the
    /// summary go away. A failure keeps the dialog open with a short message.
    fn confirm_delete(&self) {
        let Some(target) = self.delete_target.get_untracked() else {
            return;
        };
        let rev = self
            .buffer(&target.id)
            .map(|buffer| buffer.rev.get())
            .unwrap_or(0);
        match self.source.delete(&target.id, rev) {
            Ok(()) => {
                self.delete_open.set(false);
                self.delete_target.set(None);
                self.delete_error.set(None);
                self.summaries
                    .update(|items| items.retain(|item| item.id != target.id));
                self.rebuild_titles();
                // The page is gone: drop any pending autosave and never try to
                // flush the deleted buffer back to the server.
                if let Some(buffer) = self.buffer(&target.id) {
                    buffer.dirty.set(false);
                    buffer.conflict.set(None);
                    buffer.save_error.set(None);
                    buffer
                        .schedule_token
                        .set(buffer.schedule_token.get().wrapping_add(1));
                }
                self.remove_deleted_tab(&target.id);
                self.release_buffer_if_unused(&target.id);
                // Other open pages' link styling and link regions followed the
                // deleted page's title and link graph.
                self.mark_other_buffers_stale(&target.id);
                self.refresh_open_meta();
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for buffer in buffers {
                    buffer.redecorate_all();
                }
                self.persist_session();
                self.status.set(self.source.status());
                self.focus_active_editor();
            }
            Err(error) => {
                let message = if let Some(conflict) = error.conflict() {
                    // The server holds a newer revision: move the buffer to it
                    // so the next confirm is checked against the current page
                    // instead of repeating the same 409 forever.
                    if conflict.current_rev > 0 {
                        if let Some(buffer) = self.buffer(&target.id) {
                            buffer.rev.set(conflict.current_rev);
                        }
                    } else {
                        self.refresh_revision(&target.id);
                    }
                    "ページが更新されました".to_owned()
                } else {
                    "削除できませんでした".to_owned()
                };
                self.delete_error.set(Some(message));
                self.status.set(self.source.status());
            }
        }
    }

    /// Removes the deleted page from every window's tabs and history, from the
    /// shared closed-tab history, and drops every view showing it. A page open
    /// in another window must not survive a delete made from this one.
    fn remove_deleted_tab(&self, id: &str) {
        let windows: Vec<WindowRegistry> = self.windows.borrow().clone();
        let mut discarded_views = Vec::new();
        let mut ensure_ids = Vec::new();
        for window in windows {
            let mut tabs = window.tabs.get_untracked();
            let active = window
                .active
                .get_untracked()
                .min(tabs.len().saturating_sub(1));
            let mut changed = false;
            if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
                let removed = tabs.remove(index);
                discarded_views.push(removed.view_id);
                let new_active = if tabs.is_empty() {
                    0
                } else if index < active {
                    active - 1
                } else {
                    active.min(tabs.len() - 1)
                };
                window.active.set(new_active);
                if let Some(next) = tabs.get(new_active)
                    && !is_home_id(&next.id)
                {
                    ensure_ids.push(next.id.clone());
                }
                changed = true;
            }
            // A deleted page must not stay reachable through any tab's back /
            // forward history in any window.
            for tab in &mut tabs {
                if purge_history(tab, id) {
                    changed = true;
                }
            }
            if changed {
                window.tabs.set(tabs);
            }
        }
        self.closed_tabs
            .update(|tabs| tabs.retain(|entry| entry.id != id));
        for view_id in discarded_views {
            self.discard_view(&view_id);
        }
        for next_id in ensure_ids {
            let _ = self.ensure_buffer_loaded(&next_id);
        }
        self.prune_interpreter_reruns(&[id.to_owned()]);
    }

    fn close_calendar(&self) {
        self.calendar_open.set(false);
        self.focus_active_editor();
    }

    fn toggle_calendar(&self) {
        if self.calendar_open.get_untracked() {
            self.close_calendar();
        } else {
            self.open_calendar();
        }
    }

    fn calendar_shift_month(&self, delta: i32) {
        let month = self.calendar_month.get_untracked();
        let target = shift_month(month, delta);
        self.calendar_month.set(target);
        self.calendar_selected.set(target);
    }

    fn calendar_move_day(&self, delta: i32) {
        let selected = self.calendar_selected.get_untracked();
        let Some(target) = add_days(selected, delta) else {
            return;
        };
        self.calendar_selected.set(target);
        if target.year() != self.calendar_month.get_untracked().year()
            || target.month() != self.calendar_month.get_untracked().month()
        {
            self.calendar_month.set(first_of_month(target));
        }
    }

    fn calendar_open_selected(&self) {
        self.refresh_today();
        let date = iso_date(self.calendar_selected.get_untracked());
        self.close_calendar();
        self.open_daily_page(&date, LinkGesture::Current);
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
        let title = title.replace(['\r', '\n'], " ");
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
        // The explicit overwrite (`allow_conflicted`) may be retrying a title
        // whose draft equals the committed title after the body save already
        // cleared the conflict, so it must still write the title.
        if !title_changed && !allow_conflicted {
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
                    buffer.restoring_text.set(true);
                    buffer.text.set(body.clone());
                    self.on_buffer_change(id, &body);
                    buffer.restoring_text.set(false);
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
                *buffer.saved_kind.borrow_mut() = content.content_type.clone();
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

    /// Scrolls the active page (or home tab) by `delta` logical pixels for
    /// `j`/`k` while no text input or editor owns the keyboard.
    fn scroll_active_by(&self, delta: f32) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let scroll = if is_home_id(&id) {
            match self.home_scrolls.borrow().get(&id).copied() {
                Some(scroll) => scroll,
                None => return,
            }
        } else {
            match self.view_for_id(&id) {
                Some((_, view)) => view.scroll,
                None => return,
            }
        };
        let offset = scroll.scroll_offset();
        scroll.scroll_to(offset.x, (offset.y + delta).max(0.0));
    }

    fn find_options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.find_case_sensitive.get_untracked(),
            regex: self.find_regex.get_untracked(),
        }
    }

    /// Opens the in-page find bar and focuses the search input (or the
    /// replacement input with `Ctrl+H`). Does nothing on the home tab.
    fn open_find(&self, replace_focus: bool) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        if is_home_id(&id) {
            return;
        }
        self.find_focus_replace.set(replace_focus);
        self.find_open.set(true);
        self.recompute_find();
        let node = if replace_focus {
            self.find_replace_input
        } else {
            self.find_query_input
        };
        if node.get().is_some() {
            node.focus();
        }
    }

    /// Closes the find bar, clears its highlights and returns focus to the
    /// editor so typing and undo work again immediately.
    fn close_find(&self) {
        self.find_open.set(false);
        self.find_error.set(None);
        self.find_matches.set_if_changed(Vec::new());
        self.find_highlights
            .set_if_changed(FindHighlights::default());
        self.focus_active_editor();
    }

    fn set_find_query(&self, query: String) {
        self.find_query.set(query);
        self.find_index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    fn set_find_replace(&self, text: String) {
        self.find_replace.set(text);
    }

    fn toggle_find_case(&self) {
        self.find_case_sensitive.update(|on| *on = !*on);
        self.find_index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    fn toggle_find_regex(&self) {
        self.find_regex.update(|on| *on = !*on);
        self.find_index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    /// Recomputes the matches for the active page and publishes highlights.
    /// An invalid regex becomes an error string, never a panic.
    fn recompute_find(&self) {
        if !self.find_open.get_untracked() {
            self.find_error.set_if_changed(None);
            self.find_matches.set_if_changed(Vec::new());
            self.find_highlights
                .set_if_changed(FindHighlights::default());
            return;
        }
        let query = self.find_query.get_untracked();
        let options = self.find_options();
        let text = self
            .active_id_untracked()
            .and_then(|id| self.buffer(&id))
            .map(|buffer| buffer.text.get_untracked())
            .unwrap_or_default();
        let (matches, error) = match find_page_matches(&text, &query, options) {
            Ok(matches) => (matches, None),
            Err(message) => (Vec::new(), Some(message)),
        };
        let len = matches.len();
        let index = if len == 0 {
            0
        } else {
            self.find_index.get_untracked().min(len - 1)
        };
        self.find_index.set_if_changed(index);
        self.find_error.set_if_changed(error);
        let active = matches.get(index).cloned();
        let highlights = FindHighlights {
            matches: matches.clone(),
            active,
        };
        self.find_matches.set_if_changed(matches);
        self.find_highlights.set_if_changed(highlights);
    }

    /// Steps to the next (or previous) match, wrapping around, and scrolls
    /// the active page to it.
    fn find_step(&self, forward: bool) {
        self.recompute_find();
        let len = self.find_matches.get_untracked().len();
        if len == 0 {
            return;
        }
        let current = self.find_index.get_untracked().min(len - 1);
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.find_index.set(next);
        let matches = self.find_matches.get_untracked();
        let active = matches.get(next).cloned();
        self.find_highlights
            .set_if_changed(FindHighlights { matches, active });
        self.scroll_to_active_find_match();
    }

    fn scroll_to_active_find_match(&self) {
        let Some((_, _, view)) = self.active_view() else {
            return;
        };
        let matches = self.find_matches.get_untracked();
        let Some(range) = matches.get(self.find_index.get_untracked()) else {
            return;
        };
        // Selecting the active match moves the editor caret to it, and the
        // text editor scrolls its scrolling ancestor (the page row in Folio)
        // to keep the caret visible.
        view.editor.select(range.start, range.end);
    }

    /// Replaces the active match as one undoable edit, keeping the find bar
    /// open so the next match can be reviewed.
    fn find_replace_one(&self) {
        self.recompute_find();
        let Some((_, buffer, view)) = self.active_view() else {
            return;
        };
        let matches = self.find_matches.get_untracked();
        let Some(range) = matches.get(self.find_index.get_untracked()).cloned() else {
            return;
        };
        let text = buffer.text.get_untracked();
        let query = self.find_query.get_untracked();
        let options = self.find_options();
        let replacement = self.find_replace.get_untracked();
        match replace_page_match(&text, range.clone(), &query, options, &replacement) {
            Ok(inserted) => {
                if inserted != text[range.clone()] {
                    view.editor.replace(range, &inserted);
                    self.recompute_find();
                    self.scroll_to_active_find_match();
                }
            }
            Err(message) => self.find_error.set(Some(message)),
        }
    }

    /// Replaces every match as one undoable edit.
    fn find_replace_all(&self) {
        self.recompute_find();
        let Some((_, buffer, view)) = self.active_view() else {
            return;
        };
        let text = buffer.text.get_untracked();
        let query = self.find_query.get_untracked();
        let options = self.find_options();
        let replacement = self.find_replace.get_untracked();
        match replace_page_all(&text, &query, options, &replacement) {
            Ok(Some(next)) => {
                view.editor.replace(0..text.len(), &next);
                self.find_index.set(0);
                self.recompute_find();
                self.scroll_to_active_find_match();
            }
            Ok(None) => {}
            Err(message) => self.find_error.set(Some(message)),
        }
    }

    /// Returns keyboard focus after a modal closes. The modal stack is checked
    /// first so closing one surface never focuses an editor behind another
    /// still-open modal; otherwise focus returns to the last editor handle
    /// (tab body or an in-place embed occurrence) and falls back to the active
    /// document's body editor.
    fn focus_active_editor(&self) {
        if self.palette_open.get_untracked() {
            if self.palette_input.get().is_some() {
                self.palette_input.focus();
            }
            return;
        }
        if self.calendar_open.get_untracked() {
            if self.calendar_overlay.get().is_some() {
                self.calendar_overlay.focus();
            }
            return;
        }
        if self.chooser.get_untracked().is_some() {
            if self.chooser_overlay.get().is_some() {
                self.chooser_overlay.focus();
            }
            return;
        }
        if self.info_open.get_untracked() {
            if self.info_overlay.get().is_some() {
                self.info_overlay.focus();
            }
            return;
        }
        if self.delete_open.get_untracked() {
            if self.delete_overlay.get().is_some() {
                self.delete_overlay.focus();
            }
            return;
        }
        if self.lightbox.get_untracked().is_some() {
            return;
        }
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let Some((buffer, view)) = self.view_for_id(&id) else {
            // A home tab (or a page without a view) has no editor of its own.
            // Focus must land on the shell root (not a removed modal input),
            // or Ctrl+K and the other shell shortcuts stop reaching
            // `handle_key` after a modal closes.
            if self.root.get().is_some() {
                self.root.focus();
                *self.focused_document.borrow_mut() = None;
            }
            return;
        };
        let last = self.last_editor_focus.borrow().clone();
        if let Some((last_id, editor, host)) = last
            && self.buffer(&last_id).is_some()
            && editor.with(|_| ()).is_some()
            && host.get().is_some()
            && let Some(active_host) = view.host.get()
            && anti_webui::core::tree::with_doc(|document| {
                let mut current = host.get();
                while let Some(node) = current {
                    if node == active_host {
                        return true;
                    }
                    current = document.get(node).and_then(|node| node.parent);
                }
                false
            })
        {
            host.focus();
            *self.focused_document.borrow_mut() = Some(id);
            return;
        }
        if buffer.load_error.get_untracked().is_some() {
            return;
        }
        if view.host.get().is_some() {
            view.host.focus();
            *self.focused_document.borrow_mut() = Some(id);
        }
    }

    /// Closes the full-screen attachment viewer and returns focus to the
    /// active document's editor (the overlay is about to be removed).
    fn close_lightbox(&self) {
        if self.lightbox.get_untracked().is_some() {
            self.lightbox.set(None);
            self.focus_active_editor();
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
        titles.extend(
            summaries
                .iter()
                .filter(|summary| summary.is_page())
                .flat_map(|summary| {
                    std::iter::once(summary.title.clone()).chain(summary.aliases.iter().cloned())
                }),
        );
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
                            *buffer.saved_kind.borrow_mut() = summary.content_type.clone();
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
                // Ctrl+R follows external body changes in the open tabs too.
                // A dirty draft, an unresolved conflict or an active IME
                // composition keeps its text; only a clean buffer is installed.
                let open_ids: Vec<String> = self
                    .tabs
                    .get_untracked()
                    .into_iter()
                    .map(|tab| tab.id)
                    .filter(|id| !is_home_id(id))
                    .collect();
                for id in open_ids {
                    let Some(buffer) = self.buffer(&id) else {
                        continue;
                    };
                    if !buffer.loaded.get()
                        || buffer.load_error.get_untracked().is_some()
                        || buffer.dirty.get()
                        || buffer.conflict.get_untracked().is_some()
                        || buffer.in_preedit()
                    {
                        continue;
                    }
                    // The list carries each page's revision. When it matches
                    // the buffer, the body is already current and no extra
                    // workspace read is needed.
                    let Some(summary) = self
                        .summaries
                        .get_untracked()
                        .into_iter()
                        .find(|summary| summary.id == id)
                    else {
                        continue;
                    };
                    if summary.rev == buffer.rev.get() {
                        continue;
                    }
                    let Ok(workspace) = self.source.workspace(&id) else {
                        self.status.set(self.source.status());
                        continue;
                    };
                    if workspace.page.rev == buffer.rev.get()
                        && workspace.page.body == *buffer.saved_body.borrow()
                    {
                        continue;
                    }
                    let draft = buffer.title_draft.get_untracked();
                    let title_dirty = draft != *buffer.saved_title.borrow();
                    self.install_workspace(&id, workspace, true);
                    if title_dirty && let Some(buffer) = self.buffer(&id) {
                        buffer.title_draft.set(draft);
                    }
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

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn local_today() -> Date {
    OffsetDateTime::now_local()
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .date()
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

fn clock_label(at: OffsetDateTime) -> String {
    format!("{:02}:{:02}:{:02}", at.hour(), at.minute(), at.second())
}

fn save_problem_summary(kind: SaveProblemKind) -> &'static str {
    match kind {
        // Unreachable, resend-unknown and server-side failures all read to the
        // user as "the server did not answer"; the badge separates offline
        // from needs-intervention.
        SaveProblemKind::Unreachable | SaveProblemKind::Retrying | SaveProblemKind::Server => {
            "サーバーが応答しません"
        }
    }
}

/// Pulls an HTTP status out of the raw error text when the transport included
/// one (`HTTP 500`, `500: ...`). The local wiki RPC reports its code only in
/// the JSON-RPC error, which the source boundary drops; a server-side failure
/// without a printed code is reported as the generic 500.
fn parse_http_status(raw: &str) -> Option<u16> {
    let lower = raw.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(index) = rest.find("http") {
        let after = &rest[index + 4..];
        let after = after.trim_start_matches(['/', ' ', ':', '-', '_']);
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if digits.len() == 3
            && let Ok(code) = digits.parse::<u16>()
            && (400..600).contains(&code)
        {
            return Some(code);
        }
        rest = &rest[index + 4..];
    }
    for code in 400u16..600 {
        let text = code.to_string();
        if lower.contains(&format!("status {text}"))
            || lower.contains(&format!("code {text}"))
            || lower.contains(&format!("code: {text}"))
            || lower.contains(&format!("code:{text}"))
        {
            return Some(code);
        }
    }
    None
}

/// Classifies a save failure using the raw message because the source
/// boundary folds transport failures and 5xx responses into the same kind.
fn classify_save_error(raw: &str, source_connected: bool) -> SaveProblemKind {
    if parse_http_status(raw).is_some_and(|status| status >= 500) {
        return SaveProblemKind::Server;
    }
    let lower = raw.to_ascii_lowercase();
    let unreachable = lower.contains("connect ")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("connection closed")
        || lower.contains("server closed")
        || lower.contains("no such file")
        || lower.contains("broken pipe")
        || lower.contains("timed out")
        || lower.contains("i/o error")
        || lower.contains("io(")
        || lower.contains("offline")
        || lower.contains("unreachable")
        || lower.contains("network")
        || lower.contains("応答しません")
        || lower.contains("接続できません");
    if unreachable {
        return SaveProblemKind::Unreachable;
    }
    if lower.contains("internal")
        || lower.contains("server error")
        || lower.contains("node disconnected")
        || lower.contains("http 5")
        || lower == "500"
        || lower.contains(" 500")
        || lower.contains("500 ")
    {
        return SaveProblemKind::Server;
    }
    if source_connected {
        SaveProblemKind::Retrying
    } else {
        SaveProblemKind::Unreachable
    }
}

/// `YYYY-MM-DD HH:MM` in the local zone for a UTC microsecond timestamp.
fn minute_label(micros: i64) -> Option<String> {
    if micros < 1_000_000_000_000_000 {
        return None;
    }
    let utc = OffsetDateTime::from_unix_timestamp(micros.div_euclid(1_000_000)).ok()?;
    let offset = OffsetDateTime::now_local()
        .map(|now| now.offset())
        .unwrap_or(UtcOffset::UTC);
    let local = utc.to_offset(offset);
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute()
    ))
}

fn millis_until_next_local_midnight() -> u64 {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    let tomorrow = now.date().next_day().unwrap_or_else(|| now.date());
    let next = tomorrow.midnight().assume_offset(now.offset());
    let millis = (next - now).whole_milliseconds();
    millis.clamp(1, i64::MAX as i128) as u64
}

/// Frequency × recency: a page opened once today beats one opened ten times a
/// month ago, while repeated use still raises a page above one open today.
fn frecency_score(entry: &FrecencyEntry, now: i64) -> f64 {
    let age = (now - entry.last_open).max(0) as f64;
    entry.count as f64 / (1.0 + age / 86_400.0)
}

fn first_of_month(date: Date) -> Date {
    let month = Month::try_from(u8::from(date.month())).unwrap_or(Month::January);
    Date::from_calendar_date(date.year(), month, 1).unwrap_or(date)
}

fn shift_month(date: Date, delta: i32) -> Date {
    let mut year = date.year();
    let mut month = u8::from(date.month()) as i32 + delta;
    while month < 1 {
        month += 12;
        year -= 1;
    }
    while month > 12 {
        month -= 12;
        year += 1;
    }
    let month = Month::try_from(month as u8).unwrap_or(Month::January);
    Date::from_calendar_date(year, month, 1).unwrap_or(date)
}

fn add_days(date: Date, delta: i32) -> Option<Date> {
    let mut current = date;
    for _ in 0..delta.unsigned_abs() {
        current = if delta >= 0 {
            current.next_day()?
        } else {
            current.previous_day()?
        };
    }
    Some(current)
}

fn attribute_string_value(namespace: &str, key: &str, value: &str) -> Attribute {
    Attribute {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
        value: serde_json::Value::String(value.to_owned()),
        extra: BTreeMap::new(),
    }
}

fn default_daily_body(date: &str) -> String {
    format!("# {date}\n\n")
}

/// Priority of a Summary as the daily page for `date`; see
/// [`harmion_wiki_core::daily_priority_match`].
fn summary_daily_priority(summary: &Summary, date: &str) -> u8 {
    if !summary.is_page() {
        return 0;
    }
    let period = attribute_string(&summary.attributes, "wiki", "period");
    let date_attribute = attribute_string(&summary.attributes, "wiki", "date");
    let template = attribute_string(&summary.attributes, "wiki", "template");
    harmion_wiki_core::daily_priority_match(
        period.as_deref(),
        date_attribute.as_deref(),
        template.as_deref(),
        &summary.title,
        date,
    )
}

/// The page representing `date`, preferring `wiki.period`/`wiki.date` matches
/// and falling back to a legacy ISO title. Ties keep list order, like the
/// server's summary order.
fn find_daily_summary<'a>(summaries: &'a [Summary], date: &str) -> Option<&'a Summary> {
    let mut best: Option<(u8, &Summary)> = None;
    for summary in summaries {
        let priority = summary_daily_priority(summary, date);
        if priority > 0 && best.is_none_or(|(best_priority, _)| priority > best_priority) {
            best = Some((priority, summary));
        }
    }
    best.map(|(_, summary)| summary)
}

fn iso_date(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

fn weekday_label(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "月",
        Weekday::Tuesday => "火",
        Weekday::Wednesday => "水",
        Weekday::Thursday => "木",
        Weekday::Friday => "金",
        Weekday::Saturday => "土",
        Weekday::Sunday => "日",
    }
}

fn jp_date(date: Date) -> String {
    format!(
        "{}月{}日 ({})",
        u8::from(date.month()),
        date.day(),
        weekday_label(date.weekday())
    )
}

fn jp_month(date: Date) -> String {
    format!("{}年{}月", date.year(), u8::from(date.month()))
}

/// The editor's `top_line` is 0-based while `OutlineItem::line` is 1-based.
fn heading_scroll_line(line: usize) -> f64 {
    line.saturating_sub(1) as f64
}

fn line_start_offset(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.split_inclusive('\n')
        .take(line - 1)
        .map(str::len)
        .sum()
}

/// One highlighted run list for the palette: matches take the accent color
/// without changing the row's weight (design.md §7).
fn palette_highlight(
    text: &str,
    query: &str,
    size: f32,
    base: Color,
    weight: FontWeight,
) -> RichText {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return rich_text(vec![
            span(text)
                .text_color(base)
                .text_size(size)
                .font_weight(weight),
        ])
        .font_family(sans());
    }
    let lower = text.to_lowercase();
    let mut runs = Vec::new();
    let mut cursor = 0;
    for (start, _) in lower.match_indices(&needle) {
        if start < cursor || !text.is_char_boundary(start) {
            continue;
        }
        let end = (start + needle.len()).min(text.len());
        if !text.is_char_boundary(end) {
            continue;
        }
        if start > cursor {
            runs.push(
                span(&text[cursor..start])
                    .text_color(base)
                    .text_size(size)
                    .font_weight(weight),
            );
        }
        runs.push(
            span(&text[start..end])
                .text_color(ACCENT)
                .text_size(size)
                .font_weight(weight),
        );
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(
            span(&text[cursor..])
                .text_color(base)
                .text_size(size)
                .font_weight(weight),
        );
    }
    rich_text(runs).font_family(sans())
}

pub(crate) fn layout(state: &FolioState) -> Div {
    let (sans, _mono) = super::fonts();
    let key_state = state.clone();
    let mouse_state = state.clone();
    let close_state = state.clone();
    let status_click_state = state.clone();
    on_close_request(move |request| {
        // Flush this window's dirty documents and discard only its ViewState.
        // If a save is still pending the window is kept open and the close is
        // completed after the worker result is applied. A failed save keeps it
        // open.
        if !close_state.close_window() {
            request.prevent();
            if close_state.close_pending.get() {
                *close_state.close_handle.borrow_mut() = Some(current_window());
            }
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
        // A focusable root receives shell shortcuts when the active tab has no
        // editor of its own (a home tab, for example).
        .focusable()
        // Selection is opt-in: chrome uses the default Text inheritance from
        // AntiWebUI, so the root turns it off and each user-selectable surface
        // (editors, text inputs, inspector values) turns it back on.
        .select_none()
        .bg(BG)
        .text_color(TEXT)
        .font_family(sans.as_str())
        .on_key_down(move |event| handle_key(&key_state, event))
        .on_click(move |_event| {
            // An outside click closes the non-modal status popover without
            // preventing the click that landed on the page behind it.
            if status_click_state.status_open.get_untracked() {
                status_click_state.close_status();
            }
        })
        // Mouse side buttons use the same navigation history as Alt+Left/Right
        // (X11/Wayland report BTN_SIDE and BTN_EXTRA as Other(0x113/0x114)).
        .on_aux_click(move |event| match event.button {
            Some(PointerButton::Other(0x113)) => {
                event.stop_propagation();
                mouse_state.back();
            }
            Some(PointerButton::Other(0x114)) => {
                event.stop_propagation();
                mouse_state.forward();
            }
            _ => {}
        })
        .child(top_bar(state))
        .child(body_area(state))
        .child(dyn_view({
            let state = state.clone();
            move || find_bar(&state)
        }))
        .child(status_trigger(state))
        .child(dyn_view({
            let state = state.clone();
            move || chooser_view(&state)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || calendar_view(&state)
        }))
        // The date chip stays above the calendar scrim while the calendar is
        // open, and is hidden behind the other modal surfaces.
        .child(date_overlay(state))
        .child(dyn_view({
            let state = state.clone();
            move || palette_view(&state)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || info_view(&state)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || delete_view(&state)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || lightbox_view(&state)
        }));
    // Focus follows the active document. This is an effect rather than a
    // direct call in the switching event: a new tab's row and editor are
    // mounted by the `for_each` effect at the end of the same reactive batch.
    // Waiting on the host NodeRef also guarantees the old, hidden editor loses
    // focus before the new one is mounted.
    let focus_state = state.clone();
    effect(move || {
        let Some(id) = focus_state.active_id() else {
            // No tab owns focus. Keep the shell root focused so `Ctrl+K` and
            // the other shell shortcuts still reach `handle_key`; leaving
            // focus on `None` would route keys to the unhandled Ui wrapper.
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            return;
        };
        if focus_state.focused_document.borrow().as_deref() == Some(id.as_str()) {
            return;
        }
        let Some((buffer, view)) = focus_state.view_for_id(&id) else {
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            *focus_state.focused_document.borrow_mut() = None;
            return;
        };
        if buffer.load_error.get().is_some() {
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            *focus_state.focused_document.borrow_mut() = None;
            return;
        }
        if view.host.get().is_some() {
            view.host.focus();
            focus_state.apply_pending_fragment(&id);
            focus_state.apply_pending_scroll(&id);
            *focus_state.focused_document.borrow_mut() = Some(id);
        } else {
            // The row is not mounted yet; move focus to the shell root while
            // waiting for the host signal, so shortcuts keep working.
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            *focus_state.focused_document.borrow_mut() = None;
        }
    });
    // The palette input is mounted by the palette's own view; wait on its
    // NodeRef so focus lands once the node exists, and only while it is open.
    let palette_focus_state = state.clone();
    effect(move || {
        if palette_focus_state.palette_open.get()
            && palette_focus_state.palette_input.get().is_some()
        {
            palette_focus_state.palette_input.focus();
        }
    });
    let find_focus_state = state.clone();
    effect(move || {
        if !find_focus_state.find_open.get() {
            return;
        }
        let replace = find_focus_state.find_focus_replace.get();
        let node = if replace {
            find_focus_state.find_replace_input
        } else {
            find_focus_state.find_query_input
        };
        if node.get().is_some() {
            node.focus();
        }
    });
    let find_refresh_state = state.clone();
    effect(move || {
        let _ = find_refresh_state.find_open.get();
        let _ = find_refresh_state.active_index();
        if let Some(id) = find_refresh_state.active_id_untracked()
            && let Some(buffer) = find_refresh_state.buffer(&id)
        {
            let _ = buffer.text.get();
        }
        find_refresh_state.recompute_find();
    });
    let calendar_focus_state = state.clone();
    effect(move || {
        if calendar_focus_state.calendar_open.get()
            && calendar_focus_state.calendar_overlay.get().is_some()
        {
            calendar_focus_state.calendar_overlay.focus();
        }
    });
    let info_focus_state = state.clone();
    effect(move || {
        if info_focus_state.info_open.get() && info_focus_state.info_overlay.get().is_some() {
            info_focus_state.info_overlay.focus();
        }
    });
    let delete_focus_state = state.clone();
    effect(move || {
        if delete_focus_state.delete_open.get() && delete_focus_state.delete_overlay.get().is_some()
        {
            delete_focus_state.delete_overlay.focus();
        }
    });
    // Restore the other saved windows (design §3). Each opens with its own
    // window state over the shared core; the document buffers are created on
    // demand when their tabs mount.
    let pending: Vec<SessionWindow> = std::mem::take(&mut *state.pending_windows.borrow_mut());
    if !pending.is_empty() {
        for window in pending {
            let saved_id = (window.id != 0).then_some(window.id);
            let new_state = FolioState::new_window_state_with_id(state.core.clone(), saved_id);
            if new_state.restore_window(window) {
                open_window(
                    WindowOptions::new()
                        .title("Folio")
                        .size(1600, 1000)
                        .top_level(),
                    move || layout(&new_state),
                );
            } else {
                new_state.unregister_window(new_state.window_id);
            }
        }
        state.persist_session();
    }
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
    let add_state = state.clone();
    let add = dyn_view(move || {
        if add_state.tabs.get().len() > 1 {
            icon_button(icons::ADD, true, {
                let state = add_state.clone();
                move || state.open_home()
            })
            .node_ref(add_state.add_button)
            .into_view()
        } else {
            div().into_view()
        }
    });
    let tab_items = state.clone();
    let tabs = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(4.0_f32)
        .flex_1()
        .min_w(0.0_f32)
        .overflow_x_scroll()
        .child(for_each(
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
        ))
        .child(add);
    let notice_state = state.clone();
    let notices = dyn_view(move || {
        let refresh = notice_state.refresh_error.get();
        let create = notice_state.new_page_error.get();
        let attachment = notice_state.attachment_error.get();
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
                    .text_size(TYPE_CAPTION)
                    .text_color(DANGER),
            );
        }
        if let Some(message) = create {
            row = row.child(
                text(message)
                    .font_family(sans())
                    .text_size(TYPE_CAPTION)
                    .text_color(DANGER),
            );
        }
        if let Some(message) = attachment {
            row = row.child(
                text(message)
                    .font_family(sans())
                    .text_size(TYPE_CAPTION)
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
        .px(16.0_f32)
        .pt(2.0_f32)
        .gap(8.0_f32)
        // The tab bar is chrome: its titles, notices and button glyphs must
        // never start a document text selection while dragging or clicking.
        // `user_select` inherits, so the whole bar is covered.
        .select_none()
        .on_hover(move |inside| hover_changed(&hover_state, inside))
        .child(nav)
        .child(tabs)
        .child(notices)
}

fn tab_entry(state: &FolioState, id: &str) -> Div {
    let hovered = signal(false);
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
        // Tab inner width: 180 max - 12 left/right padding - 28 close - 6 gap.
        fit_chars(&title, 124.0, TYPE_SMALL)
    })
    .flex_1()
    .min_w(0.0_f32)
    .overflow_clip()
    .font_family(sans())
    .text_size(TYPE_SMALL)
    .font_weight(FontWeight::SEMIBOLD)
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
    let close_visible_state = state.clone();
    let close_visible_id = id.to_owned();
    let close_inner = show(
        move || {
            close_visible_state.active_id().as_deref() == Some(close_visible_id.as_str())
                || hovered.get()
        },
        move || {
            let close_state = close_state.clone();
            let close_id = close_id.clone();
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .on_click(move |event| {
                    event.stop_propagation();
                    close_state.close_tab_by_id(&close_id);
                })
                .child(icon(icons::CLOSE, 15.0_f32).text_color(TEXT_FAINT))
                .into_view()
        },
    );
    // Reserve the close button's 28px on every tab. Only the button inside is
    // shown on hover/active, so tab width and neighbour positions never move.
    let close = div()
        .size(HIT_TARGET)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(close_inner);
    let click_state = state.clone();
    let click_id = id.to_owned();
    div()
        .h(36.0_f32)
        .min_w(100.0_f32)
        .max_w(180.0_f32)
        .pl(12.0_f32)
        .pr(10.0_f32)
        .rounded(RADIUS_TILE)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE))
        .on_hover(move |inside| hovered.set(inside))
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

fn icon_button(symbol: &'static icons::Symbol, enabled: bool, click: impl Fn() + 'static) -> Div {
    div()
        .size(ICON_BUTTON)
        .rounded(RADIUS_CONTROL)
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
        .child(icon(symbol, 18.0_f32).text_color(if enabled { TEXT_MUTED } else { TEXT_FAINT }))
}

/// Git-style short display for a ContentId: keep a recognizable head and tail
/// and elide the middle. The copy button still copies the full id.
fn short_content_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 16 {
        return id.to_owned();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Copies a page's full ContentId and briefly shows a check mark. The caller
/// supplies the surrounding row or gutter; this is only the button itself.
fn id_copy_button(id: String, copied: Signal<bool>, size: f32) -> Div {
    let click_id = id;
    div()
        .size(size)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("ID をコピー"))
        .on_click(move |event| {
            event.stop_propagation();
            set_clipboard(ClipboardKind::Clipboard, click_id.clone());
            copied.set(true);
            let copied = copied;
            set_timeout(Duration::from_millis(1_200), move || copied.set(false));
        })
        .child(dyn_view(move || {
            if copied.get() {
                icon(icons::CHECK, 14.0_f32).text_color(SUCCESS).into_view()
            } else {
                icon(icons::CONTENT_COPY, 14.0_f32)
                    .text_color(TEXT_MUTED)
                    .into_view()
            }
        }))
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

/// Aggregates every open buffer into the top-right status dot, popover and
/// action state. It subscribes to each buffer's save problem so the popover
/// updates while it stays open.
fn status_snapshot(state: &FolioState) -> StatusSnapshot {
    // The version is bumped for non-signal changes (dirty flags, pending
    // writes, released buffers), so reading it here ties the view to them.
    let _version = state.status_version.get();
    let source_status = state.status.get();
    let mut pending = 0usize;
    let mut most_recent: Option<SaveProblem> = None;
    let mut any_server = false;
    let mut any_unreachable = false;
    let mut any_retrying = false;
    let mut any_stopped = false;
    for buffer in state.buffers.borrow().values() {
        // A revision conflict is a separate notice with its own actions, not
        // an automatic save in progress. Do not turn the status dot into a
        // saving or error state for it.
        if buffer.conflict.get_untracked().is_some() {
            continue;
        }
        let dirty = buffer.dirty.get();
        let pending_write = buffer.pending_write.borrow().is_some();
        if dirty || pending_write {
            pending += 1;
        }
        if let Some(problem) = buffer.save_problem.get() {
            match problem.kind {
                SaveProblemKind::Server => any_server = true,
                SaveProblemKind::Unreachable => any_unreachable = true,
                SaveProblemKind::Retrying => any_retrying = true,
            }
            if problem.stopped {
                any_stopped = true;
            }
            let newer = most_recent
                .as_ref()
                .is_none_or(|current| problem.last_attempt >= current.last_attempt);
            if newer {
                most_recent = Some(problem);
            }
        }
    }
    let in_flight = !state.writes.borrow().is_empty() || !state.pending_basis.borrow().is_empty();
    let kind = if any_server {
        StatusKind::Error
    } else if any_unreachable {
        StatusKind::Offline
    } else if any_retrying {
        if any_stopped {
            StatusKind::Error
        } else {
            StatusKind::Retrying
        }
    } else if any_stopped {
        StatusKind::Error
    } else if in_flight || (pending > 0 && source_status == Source::Server) {
        StatusKind::Saving
    } else if source_status != Source::Server {
        StatusKind::Offline
    } else {
        StatusKind::Normal
    };
    let (header, badge) = match kind {
        StatusKind::Normal => ("同期済み", "接続済み"),
        StatusKind::Saving => ("保存中", "保存中"),
        StatusKind::Retrying => ("再試行中", "再試行中"),
        StatusKind::Error => ("保存できません", "応答なし"),
        StatusKind::Offline => ("オフライン", "オフライン"),
    };
    let error_summary = most_recent
        .as_ref()
        .map(|problem| problem.summary.clone())
        .or_else(|| match kind {
            StatusKind::Offline | StatusKind::Error | StatusKind::Retrying => {
                Some("サーバーが応答しません".to_owned())
            }
            StatusKind::Normal | StatusKind::Saving => None,
        });
    let can_retry = matches!(
        kind,
        StatusKind::Retrying | StatusKind::Error | StatusKind::Offline
    );
    let can_stop = most_recent
        .as_ref()
        .is_some_and(|problem| !problem.stopped && (pending > 0 || problem.attempts > 0));
    StatusSnapshot {
        kind,
        header,
        badge,
        target: "接続先 ローカル",
        pending,
        error_summary,
        problem: most_recent,
        can_retry,
        can_stop,
    }
}

fn status_dot_color(kind: StatusKind) -> Color {
    match kind {
        StatusKind::Normal => HAIRLINE_STRONG,
        StatusKind::Saving => ACCENT,
        StatusKind::Retrying => WARNING,
        StatusKind::Error => DANGER,
        StatusKind::Offline => MISSING,
    }
}

fn status_badge_color(kind: StatusKind) -> Color {
    match kind {
        StatusKind::Normal => TEXT_MUTED,
        StatusKind::Saving => ACCENT,
        StatusKind::Retrying => WARNING,
        StatusKind::Error => DANGER,
        StatusKind::Offline => MISSING,
    }
}

fn status_dot_view(state: &FolioState, snapshot: &StatusSnapshot) -> Div {
    let color = status_dot_color(snapshot.kind);
    let mut root = div().relative().size(HIT_TARGET);
    match snapshot.kind {
        StatusKind::Saving => {
            root = root.child(
                div()
                    .absolute()
                    .left(8.0_f32)
                    .top(8.0_f32)
                    .size(12.0_f32)
                    .rounded(RADIUS_ICON)
                    .border(1.5_f32)
                    .border_color(ACCENT),
            );
        }
        StatusKind::Retrying => {
            root = root.child(
                div()
                    .absolute()
                    .left(7.0_f32)
                    .top(7.0_f32)
                    .size(14.0_f32)
                    .rounded(RADIUS_ROUND)
                    .bg(Color::from_rgba(0xe7bc812e)),
            );
        }
        StatusKind::Error => {
            root = root.child(
                div()
                    .absolute()
                    .left(7.0_f32)
                    .top(7.0_f32)
                    .size(14.0_f32)
                    .rounded(RADIUS_ROUND)
                    .bg(Color::from_rgba(0xd8838338)),
            );
        }
        StatusKind::Normal | StatusKind::Offline => {}
    }
    root.child(
        div()
            .node_ref(state.status_dot)
            .absolute()
            .left(11.0_f32)
            .top(11.0_f32)
            .size(6.0_f32)
            .rounded(RADIUS_ROUND)
            .bg(color),
    )
}

fn status_badge(label: &str, color: Color) -> Div {
    div()
        .h(18.0_f32)
        .px(6.0_f32)
        .rounded(RADIUS_TINY)
        .bg(SURFACE_RAISED)
        .flex()
        .items_center()
        .justify_center()
        .child(
            text(label.to_owned())
                .font_family(sans())
                .text_size(TYPE_LABEL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color),
        )
}

fn status_action(label: &'static str, primary: bool, click: impl Fn() + 'static) -> Div {
    div()
        .h(30.0_f32)
        .px(12.0_f32)
        .rounded(RADIUS_ICON)
        .bg(if primary { ACCENT } else { SURFACE })
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(move |style| {
            if primary {
                style
            } else {
                style.bg(SURFACE_HOVER)
            }
        })
        .access(move |access| access.role(Role::Button).label(label.to_owned()))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(
            text(label.to_owned())
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .font_weight(if primary {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if primary { BG } else { TEXT_MUTED }),
        )
}

/// Plain-text diagnostic copied by the detail row's copy button.
fn diagnostic_text(snapshot: &StatusSnapshot) -> String {
    let mut out = String::new();
    out.push_str(snapshot.target);
    out.push('\n');
    out.push_str("状態 ");
    out.push_str(snapshot.header);
    out.push(' ');
    out.push_str(snapshot.badge);
    out.push('\n');
    if let Some(summary) = &snapshot.error_summary {
        out.push_str("エラー ");
        out.push_str(summary);
        out.push('\n');
    }
    if let Some(problem) = &snapshot.problem {
        let attempt = match problem.http_status {
            Some(status) => format!("HTTP {status} · {}回試行", problem.attempts),
            None => format!("{}回試行", problem.attempts),
        };
        out.push_str(&attempt);
        out.push('\n');
        if let Some(at) = problem.last_attempt {
            out.push_str(&format!("最終試行 {}", clock_label(at)));
            out.push('\n');
        }
        out.push_str(&problem.raw);
        if !problem.raw.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn status_popover_view(state: &FolioState, snapshot: &StatusSnapshot) -> Div {
    let close_state = state.clone();
    let mark_color = status_dot_color(snapshot.kind);
    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(div().size(8.0_f32).rounded(RADIUS_ROUND).bg(mark_color))
                .child(
                    text(snapshot.header)
                        .font_family(sans())
                        .text_size(TYPE_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(TEXT),
                ),
        )
        .child(
            div()
                .size(HIT_TARGET)
                .flex_none()
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.role(Role::Button).label("閉じる"))
                .on_click(move |event| {
                    event.stop_propagation();
                    close_state.close_status();
                })
                .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT)),
        );
    let target = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(snapshot.target)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        )
        .child(status_badge(
            snapshot.badge,
            status_badge_color(snapshot.kind),
        ));
    let mut card = div()
        .absolute()
        .right(0.0_f32)
        .top(36.0_f32)
        .w(340.0_f32)
        .rounded(RADIUS_PANEL)
        .bg(ELEVATED)
        .border(1.0_f32)
        .border_color(HAIRLINE)
        .shadow_lg()
        .p(16.0_f32)
        .flex()
        .flex_col()
        .gap(12.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(target);
    if snapshot.kind != StatusKind::Normal && snapshot.pending > 0 {
        card = card.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("未回収の保存")
                        .font_family(sans())
                        .text_size(TYPE_CAPTION)
                        .text_color(TEXT_MUTED),
                )
                .child(
                    text(format!("{}件", snapshot.pending))
                        .font_family(sans())
                        .text_size(TYPE_CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(WARNING),
                ),
        );
    }
    if let Some(summary) = &snapshot.error_summary {
        let expanded = state.status_detail_open.get();
        let copied = state.status_copied.get();
        let toggle_state = state.clone();
        let toggle = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(4.0_f32)
            .cursor(CursorIcon::Pointer)
            .hover(|style| style.bg(SURFACE_HOVER))
            .on_click(move |event| {
                event.stop_propagation();
                toggle_state
                    .status_detail_open
                    .update(|open| *open = !*open);
            })
            .child(
                icon(
                    if expanded {
                        icons::CHEVRON_UP
                    } else {
                        icons::EXPAND_MORE
                    },
                    12.0_f32,
                )
                .text_color(TEXT_FAINT),
            )
            .child(
                text("詳細")
                    .font_family(sans())
                    .text_size(TYPE_CAPTION)
                    .text_color(TEXT_FAINT),
            );
        let copy = if expanded && snapshot.problem.is_some() {
            let copy_state = state.clone();
            let log = diagnostic_text(snapshot);
            div()
                .size(24.0_f32)
                .rounded(RADIUS_ICON)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .hover(|style| style.bg(SURFACE_HOVER))
                .access(|access| access.role(Role::Button).label("エラーログをコピー"))
                .on_click(move |event| {
                    event.stop_propagation();
                    set_clipboard(ClipboardKind::Clipboard, log.clone());
                    copy_state.status_copied.set(true);
                    let reset_state = copy_state.clone();
                    set_timeout(Duration::from_millis(1_200), move || {
                        reset_state.status_copied.set(false);
                    });
                })
                .child(
                    icon(
                        if copied {
                            icons::CHECK
                        } else {
                            icons::CONTENT_COPY
                        },
                        14.0_f32,
                    )
                    .text_color(if copied { SUCCESS } else { TEXT_MUTED }),
                )
        } else {
            div()
        };
        let toggle_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(toggle)
            .child(copy);
        let mut block = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(6.0_f32)
            .child(
                text(summary.clone())
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .line_height(LineHeight::Relative(1.5))
                    .text_color(TEXT)
                    .w_full(),
            )
            .child(toggle_row);
        if expanded && let Some(problem) = &snapshot.problem {
            let attempt = match problem.http_status {
                Some(status) => format!("HTTP {status} · {}回試行", problem.attempts),
                None => format!("{}回試行", problem.attempts),
            };
            let time = problem
                .last_attempt
                .map(|at| format!("最終試行 {}", clock_label(at)))
                .unwrap_or_else(|| "最終試行 —".to_owned());
            block = block.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(2.0_f32)
                    .select_text()
                    .child(
                        text(attempt)
                            .font_family(mono())
                            .text_size(TYPE_CAPTION)
                            .text_color(TEXT_MUTED)
                            .select_text()
                            .w_full(),
                    )
                    .child(
                        text(time)
                            .font_family(sans())
                            .text_size(TYPE_CAPTION)
                            .text_color(TEXT_MUTED)
                            .select_text()
                            .w_full(),
                    )
                    .child(
                        text(problem.raw.clone())
                            .font_family(mono())
                            .text_size(TYPE_CAPTION)
                            .text_color(TEXT_MUTED)
                            .select_text()
                            .w_full(),
                    ),
            );
        }
        card = card.child(block);
    }
    if snapshot.kind != StatusKind::Normal && (snapshot.can_stop || snapshot.can_retry) {
        let mut actions = div().w_full().flex().flex_col().items_end().gap(8.0_f32);
        if snapshot.can_stop {
            let stop_state = state.clone();
            actions = actions.child(status_action(
                "再試行を中止（ローカル下書きを保持）",
                false,
                move || stop_state.stop_retrying(),
            ));
        }
        if snapshot.can_retry {
            let retry_state = state.clone();
            actions = actions.child(status_action("今すぐ再試行", true, move || {
                retry_state.retry_status()
            }));
        }
        card = card.child(actions);
    }
    card
}

fn status_trigger(state: &FolioState) -> Div {
    let click_state = state.clone();
    div()
        .absolute()
        .right(15.0_f32)
        .top(8.0_f32)
        .size(HIT_TARGET)
        .on_click(move |event| {
            event.stop_propagation();
            click_state.toggle_status();
        })
        .child(dyn_view({
            let state = state.clone();
            move || {
                let snapshot = status_snapshot(&state);
                status_dot_view(&state, &snapshot).into_view()
            }
        }))
        .child(dyn_view({
            let state = state.clone();
            move || {
                if !state.status_open.get() {
                    return div().into_view();
                }
                let snapshot = status_snapshot(&state);
                status_popover_view(&state, &snapshot).into_view()
            }
        }))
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
    if is_home_id(id) {
        return home_row(state, id);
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
    let breakout = signal(0.0_f32);
    let resize_breakout = breakout;
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .on_resized(move |width, _| {
            let available = ((width - BODY_WIDTH) / 2.0 - BODY_PADDING).max(0.0);
            let amount = available.min(BREAKOUT_MAX);
            if (amount - resize_breakout.get_untracked()).abs() > 0.01 {
                resize_breakout.set(amount);
            }
        });
    let Some(tab) = state
        .tabs
        .get_untracked()
        .into_iter()
        .find(|tab| tab.id == id)
    else {
        // The row outlived its tab for one reactive batch. Do not mint a view
        // id or register handles for a row that is about to disappear.
        return div().hidden();
    };
    let folded = tab.folded;
    let view_id = tab.view_id;
    let view = buffer.view(&view_id);
    let row = row.node_ref(view.scroll);
    let editor = editor_area(state, id, buffer.clone(), view, view_id, breakout, folded);
    let links = link_section(state, buffer);
    row.child(
        content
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
                            .pt(56.0_f32)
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
    let rows_state = state.clone();
    link_region(
        move || {
            let links = buffer.links.get();
            let body = buffer.text.get();
            let summaries = rows_state.summaries.get();
            let titles = rows_state.current_display_titles();
            let own_title = buffer.saved_title.borrow().clone();
            link_rows(&links, &body, &summaries, &titles, &own_title)
        },
        move |target: &str, gesture: LinkGesture| {
            if let Some(title) = target.strip_prefix("missing:") {
                open_state.create_and_open(title, gesture);
            } else {
                open_state.open_card(target, gesture);
            }
        },
    )
}

/// The media type for a dropped image file, or `None` for other files.
fn image_media_type(path: &std::path::Path) -> Option<&'static str> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

enum AttachmentFileError {
    Unsupported,
    TooLarge,
    Unreadable,
}

impl AttachmentFileError {
    fn message(&self) -> &'static str {
        match self {
            Self::Unsupported => "対応していないファイルです",
            Self::TooLarge => "10 MiB を超えています",
            Self::Unreadable => "ファイルを読み込めません",
        }
    }
}

fn read_image_attachment(
    path: &std::path::Path,
) -> Result<(String, &'static str, Vec<u8>), AttachmentFileError> {
    let media_type = image_media_type(path).ok_or(AttachmentFileError::Unsupported)?;
    // Check the size before reading so an oversized file is never loaded whole.
    let metadata = std::fs::metadata(path).map_err(|_| AttachmentFileError::Unreadable)?;
    if metadata.len() > MAX_ATTACHMENT_BYTES as u64 {
        return Err(AttachmentFileError::TooLarge);
    }
    let bytes = std::fs::read(path).map_err(|_| AttachmentFileError::Unreadable)?;
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentFileError::TooLarge);
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image")
        .to_owned();
    Ok((name, media_type, bytes))
}

fn clamp_offset(body: &str, offset: usize) -> usize {
    let mut offset = offset.min(body.len());
    while offset > 0 && !body.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// The edit that inserts the canonical `![[id:<id>]]` embed. When the cursor is
/// in the middle of a text line, newlines are added around the embed so the
/// parser sees it as its own block; on an empty line the embed alone is
/// inserted.
fn attachment_markup(body: &str, offset: usize, id: &str) -> (std::ops::Range<usize>, String) {
    let line_start = body[..offset].rfind('\n').map_or(0, |at| at + 1);
    let line_end = body[offset..]
        .find('\n')
        .map_or(body.len(), |at| offset + at);
    let before = &body[line_start..offset];
    let after = &body[offset..line_end];
    let mut insertion = String::new();
    if !before.trim().is_empty() {
        insertion.push('\n');
    }
    insertion.push_str(&format!("![[id:{id}]]"));
    if !after.trim().is_empty() {
        insertion.push('\n');
    }
    (offset..offset, insertion)
}

/// Plain, resolved excerpt text for a card or palette row: wiki links and
/// embeds become display names, Markdown becomes prose, and raw ids never leak.
fn display_excerpt(raw: &str, titles: &BTreeMap<String, String>) -> String {
    harmion_wiki_core::plain_excerpt_with(raw, &|id| titles.get(id).cloned())
}

fn page_card(summary: &Summary, titles: &BTreeMap<String, String>) -> PageCard {
    PageCard {
        id: summary.id.clone(),
        title: summary.title.clone(),
        excerpt: display_excerpt(&summary.excerpt, titles),
        image: summary
            .thumbnail
            .as_ref()
            .map(|id| crate::folio_cards::CardImage {
                id: Some(id.clone()),
            }),
        missing: false,
    }
}

/// Builds the deduplicated link rows from one page's workspace links, plus
/// unresolved `[[title]]` links from the live body. 2-hop targets are grouped
/// by the page they were reached through, keeping the server's order.
fn link_rows(
    links: &Links,
    body: &str,
    summaries: &[Summary],
    titles: &BTreeMap<String, String>,
    own_title: &str,
) -> LinkRows {
    let direct: Vec<PageCard> = links
        .outgoing
        .iter()
        .map(|summary| page_card(summary, titles))
        .collect();
    let backlinks: Vec<PageCard> = links
        .backlinks
        .iter()
        .map(|summary| page_card(summary, titles))
        .collect();
    let mut direct = direct;
    let mut seen_ids: BTreeSet<String> = direct.iter().map(|card| card.id.clone()).collect();
    let mut seen_titles: BTreeSet<String> = direct.iter().map(|card| card.title.clone()).collect();
    for link in harmion_wiki_core::parse_links(body) {
        if link.embed {
            continue;
        }
        let target = link.target.trim();
        if target.starts_with("id:") {
            continue;
        }
        let title = target.split('#').next().unwrap_or(target).trim();
        if title.is_empty() || title == own_title || !seen_titles.insert(title.to_owned()) {
            continue;
        }
        let exists = summaries.iter().any(|summary| {
            summary.is_page()
                && (summary.title == title || summary.aliases.iter().any(|alias| alias == title))
        });
        if exists {
            continue;
        }
        let id = format!("missing:{title}");
        if seen_ids.insert(id.clone()) {
            direct.push(PageCard {
                id,
                title: title.to_owned(),
                excerpt: String::new(),
                image: None,
                missing: true,
            });
        }
    }
    let mut rows: Vec<TwoHopRow> = Vec::new();
    for hop in &links.two_hop {
        if let Some(row) = rows.iter_mut().find(|row| row.anchor.id == hop.via.id) {
            row.children.push(page_card(&hop.target, titles));
        } else {
            rows.push(TwoHopRow {
                anchor: page_card(&hop.via, titles),
                children: vec![page_card(&hop.target, titles)],
            });
        }
    }
    dedupe_links(&direct, &backlinks, &rows)
}

fn home_row(state: &FolioState, id: &str) -> Div {
    let active_state = state.clone();
    let active_id = id.to_owned();
    // A fresh ref each build belongs to this row's owner, so a home tab that
    // was overwritten by a page can never leave a disposed ref in the map.
    let scroll = node_ref();
    state
        .home_scrolls
        .borrow_mut()
        .insert(id.to_owned(), scroll);
    let row = div()
        .node_ref(scroll)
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
    let visible = signal(HOME_PAGE_LIMIT);
    let page_ids = Rc::new(RefCell::new(Vec::<String>::new()));
    let cards_state = state.clone();
    let cards_ids = page_ids.clone();
    let cards_visible = visible;
    let cards = move || {
        let pages = home_pages(&cards_state);
        let limit = cards_visible.get();
        let titles = cards_state.current_display_titles();
        let shown: Vec<&Summary> = pages.iter().take(limit).collect();
        *cards_ids.borrow_mut() = shown.iter().map(|summary| summary.id.clone()).collect();
        shown
            .into_iter()
            .map(|summary| page_card(summary, &titles).card())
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
    let more_state = state.clone();
    let more = dyn_view(move || {
        let total = home_pages(&more_state).len();
        let count = visible.get();
        if count >= total {
            return div().into_view();
        }
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .h(36.0_f32)
                    .px(16.0_f32)
                    .rounded(RADIUS_CONTROL)
                    .bg(SURFACE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorIcon::Pointer)
                    .hover(|style| style.bg(SURFACE_HOVER))
                    .access(|access| access.role(Role::Button).label("さらに表示"))
                    .on_click(move |_| {
                        visible.update(|value| *value = value.saturating_add(HOME_PAGE_LIMIT));
                    })
                    .child(
                        text("さらに表示")
                            .font_family(sans())
                            .text_size(TYPE_SMALL)
                            .text_color(TEXT_MUTED),
                    ),
            )
            .into_view()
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
            .child(grid)
            .child(more),
    )
}

fn home_header(state: &FolioState) -> View {
    let width = signal(0.0_f32);
    let state = state.clone();
    div()
        .w_full()
        .on_resized(move |w, _| width.set_if_changed(w))
        .child(dyn_view(move || {
            let columns = column_count(width.get());
            div()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(grid_width(columns))
                        .child(home_header_inner(&state)),
                )
                .into_view()
        }))
        .into_view()
}

fn home_header_inner(state: &FolioState) -> Div {
    let sort_group = div()
        .h(36.0_f32)
        .p(2.0_f32)
        .bg(SURFACE)
        .rounded(RADIUS_CONTROL)
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .child(home_sort_button(
            state,
            HomeSort::Frecency,
            icons::SORT,
            "よく開く順",
        ))
        .child(home_sort_button(
            state,
            HomeSort::Linked,
            icons::LINK,
            "リンクが多い順",
        ))
        .child(home_sort_button(
            state,
            HomeSort::Orphan,
            icons::BLOCK,
            "孤立ページ",
        ));
    let period_state = state.clone();
    let new_state = state.clone();
    let palette_state = state.clone();
    let actions = div()
        .h(36.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .child(icon_action_button(
            icons::SCHEDULE,
            "定期ノート",
            move || {
                period_state.refresh_today();
                let date = iso_date(period_state.today.get_untracked());
                period_state.open_daily_page(&date, LinkGesture::Current);
            },
        ))
        .child(icon_action_button(
            icons::ADD,
            "新しいページ",
            move || new_state.new_page(),
        ))
        .child(icon_action_button(
            icons::SEARCH,
            "コマンドパレット",
            move || palette_state.open_palette(),
        ));
    div()
        .w_full()
        .h(36.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(sort_group)
        .child(actions)
}

fn hover_tooltip(label: &'static str, hovered: Signal<bool>) -> View {
    dyn_view(move || {
        if !hovered.get() {
            return div().into_view();
        }
        div()
            .absolute()
            .top(38.0_f32)
            .left(0.0_f32)
            .z_index(40)
            .flex_none()
            .px(8.0_f32)
            .py(4.0_f32)
            .rounded(RADIUS_ICON)
            .bg(ELEVATED)
            .border(1.0_f32)
            .border_color(HAIRLINE)
            .child(
                text(label)
                    .font_family(sans())
                    .text_size(TYPE_CAPTION)
                    .text_color(TEXT),
            )
            .into_view()
    })
}

fn icon_action_button(
    symbol: &'static icons::Symbol,
    label: &'static str,
    click: impl Fn() + 'static,
) -> Div {
    let hovered = signal(false);
    div()
        .relative()
        .flex_none()
        .size(ICON_BUTTON)
        .rounded(RADIUS_CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.role(Role::Button).label(label))
        .on_hover(move |inside| hovered.set(inside))
        .on_click(move |_| click())
        .child(icon(symbol, 15.0_f32).text_color(TEXT_MUTED))
        .child(hover_tooltip(label, hovered))
}

fn home_sort_button(
    state: &FolioState,
    sort: HomeSort,
    symbol: &'static icons::Symbol,
    label: &'static str,
) -> Div {
    let click_state = state.clone();
    let style_state = state.clone();
    let icon_state = state.clone();
    let hovered = signal(false);
    div()
        .relative()
        .flex_none()
        .w(38.0_f32)
        .h(32.0_f32)
        .rounded(RADIUS_TILE)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .on_hover(move |inside| hovered.set(inside))
        .dyn_style(move |style| {
            if style_state.home_sort.get() == sort {
                style.bg(SURFACE_RAISED)
            } else if hovered.get() {
                style.bg(SURFACE_HOVER)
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
        .child(hover_tooltip(label, hovered))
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
        HomeSort::Frecency => return state.frecency_pages(),
        HomeSort::Linked => pages.sort_by_key(|summary| std::cmp::Reverse(summary.link_count())),
        HomeSort::Orphan => pages.retain(|summary| summary.is_orphan()),
    }
    pages
}

#[allow(clippy::too_many_arguments)]
fn editor_area(
    state: &FolioState,
    id: &str,
    buffer: Rc<DocumentBuffer>,
    view: Rc<BufferView>,
    view_id: String,
    breakout: Signal<f32>,
    folded: Signal<Vec<usize>>,
) -> Div {
    let change_state = state.clone();
    let change_id = id.to_owned();
    let resolver: Rc<dyn EmbedResolver> = Rc::new(FolioEmbedResolver {
        state: state.clone(),
        owner_id: id.to_owned(),
        embeds: buffer.embeds,
        titles: buffer.embed_titles,
    });
    let link_state = state.clone();
    let opener: LinkOpener = Rc::new(move |activation: &LinkActivation| {
        link_state.activate_link(activation);
    });
    let focus_state = state.clone();
    let focus_editor = view.editor;
    let focus_host = view.host;
    let focus_id = id.to_owned();
    let on_focus: Rc<dyn Fn()> = Rc::new(move || {
        *focus_state.last_editor_focus.borrow_mut() =
            Some((focus_id.clone(), focus_editor, focus_host));
    });
    // The occurrence path starts at this view, not just the ContentId, so two
    // windows showing the same page keep separate embed editor handles.
    let view_path = format!("{id}@{view_id}");
    let editor = editor_view(
        buffer.text,
        view.editor,
        view.host,
        view.cells.clone(),
        state.titles.clone(),
        resolver,
        opener,
        id,
        sans(),
        EditorOptions {
            base_depth: 1,
            path: view_path,
            code: false,
            code_language: None,
            return_focus: None,
            caret_source_needs_focus: false,
            breakout: Some(breakout),
            focus: None,
            direct_focus: None,
            bracket_margin: Some(breakout),
            body_size: None,
            body_line_height: None,
            folded: Some(folded),
            on_focus: Some(on_focus),
            scroll: Some(view.scroll),
            find_highlights: Some(state.find_highlights),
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
    let drop_state = state.clone();
    let drop_id = id.to_owned();
    let drop_editor = view.editor;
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
        .on_drop_files(move |paths, event| {
            let offset = drop_editor.offset_at(event.position);
            drop_state.insert_attachment_files(&drop_id, paths, offset, drop_editor);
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
        if depth >= 4 && matches!(embed, EmbedRef::Query { .. }) {
            // The depth fallback renders a quiet non-clickable state itself.
            return EmbedState::Unresolved;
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
        match &mut state {
            // A loaded buffer is the live copy of the target. A read-only
            // preview (depth 3, fragment, or a cycle) follows edits made in the
            // same buffer without waiting for the target's next saved revision.
            EmbedState::Resolved(content) => {
                if !content.id.is_empty()
                    && let Some(buffer) = self.state.buffer(&content.id)
                    && buffer.loaded.get()
                    && buffer.load_error.get_untracked().is_none()
                {
                    let text = buffer.text.get_untracked();
                    if content.body != text {
                        content.body = text;
                    }
                }
            }
            // A collection never lists its own host page (self-reference), and
            // a matched page open in a buffer follows that buffer's live text.
            EmbedState::Collection(collection) => {
                collection.items.retain(|item| item.id != self.owner_id);
                for item in &mut collection.items {
                    if item.unreadable {
                        continue;
                    }
                    if let Some(buffer) = self.state.buffer(&item.id)
                        && buffer.loaded.get()
                        && buffer.load_error.get_untracked().is_none()
                    {
                        item.body = buffer.text.get_untracked();
                        let title = buffer.saved_title.borrow().clone();
                        if !title.is_empty() {
                            item.title = title;
                        }
                    }
                }
            }
            _ => {}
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
        let links: LinkOpener = Rc::new(move |activation: &LinkActivation| {
            link_state.activate_link(activation);
        });
        let change_state = self.state.clone();
        let change_id = id.to_owned();
        let reload_state = self.state.clone();
        let reload_id = id.to_owned();
        let resume_state = self.state.clone();
        let resume_id = id.to_owned();
        let focus_state = self.state.clone();
        let focus_editor = view.editor;
        let focus_host = view.host;
        let focus_id = id.to_owned();
        let on_focus: Rc<dyn Fn()> = Rc::new(move || {
            *focus_state.last_editor_focus.borrow_mut() =
                Some((focus_id.clone(), focus_editor, focus_host));
        });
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
            on_focus: Some(on_focus),
        })
    }

    fn rerun(&self, embed: &EmbedRef) {
        self.state.rerun_interpreter(&self.owner_id, embed);
    }

    fn open_attachment(
        &self,
        name: &str,
        bytes: &Arc<[u8]>,
        width: Option<u32>,
        height: Option<u32>,
    ) {
        self.state.lightbox.set(Some(LightboxImage {
            name: name.to_owned(),
            bytes: bytes.clone(),
            width,
            height,
        }));
    }

    fn retry_attachment(&self, embed: &EmbedRef) {
        let Some(id) = embed_target_id(embed) else {
            return;
        };
        let id = id.to_owned();
        let summary_rev = self
            .state
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id)
            .map_or(0, |summary| summary.rev);
        self.state.embed_revs.update(|revs| {
            let current = revs.get(&id).copied().unwrap_or(0);
            let next = current.max(summary_rev).wrapping_add(1);
            revs.insert(id, next);
        });
    }

    fn note_pending_attachment(&self, path: &str) {
        self.state
            .pending_attachments
            .borrow_mut()
            .insert(path.to_owned());
    }

    fn take_pending_attachment(&self, path: &str) -> bool {
        self.state.pending_attachments.borrow_mut().remove(path)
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
    } else {
        // A host edit can drop or move an occurrence without changing this
        // target's own cache; prune handles whose editor node is gone.
        buffer.prune_embed_views();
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
    // Track the connection state so a target that failed while offline is
    // retried once the source recovers, without waiting for a body edit.
    let _connection = state.status.get();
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
        if let EmbedRef::Interpreter { provider, args } = &embed {
            // Depth 4+ falls back to a link; its title is the provider name.
            if title_only {
                continue;
            }
            // The provider reads the page's ContentId. The fingerprint is the
            // rerun nonce plus the saved revisions of every page, never the
            // owner's draft body: typing re-runs this effect (to find embeds)
            // but reuses the cache, while a save, an external list update, a
            // deletion, or a manual rerun changes the fingerprint and calls
            // the provider again.
            let nonce = state
                .interpreter_reruns
                .with(|reruns| {
                    reruns
                        .get(&interpreter_rerun_key(owner_id, &embed))
                        .copied()
                })
                .unwrap_or(0);
            let fingerprint = state.embed_revs.with(|in_app| {
                interpreter_fingerprint(nonce, buffer.rev.get(), &summaries, in_app)
            });
            let reuse = buffer
                .embeds
                .with_untracked(|old| old.get(&key).cloned())
                .filter(|entry| entry.rev == Some(fingerprint))
                .map(|entry| entry.state);
            let resolved = match reuse {
                Some(resolved) => resolved,
                None => {
                    if *budget == 0 {
                        deferred = true;
                        if let Some(entry) =
                            buffer.embeds.with_untracked(|old| old.get(&key).cloned())
                        {
                            cache.insert(key.clone(), entry);
                        }
                        continue;
                    }
                    *budget -= 1;
                    resolve_interpreter(state, owner_id, provider, args)
                }
            };
            cache.insert(
                key,
                EmbedEntry {
                    state: resolved,
                    rev: Some(fingerprint),
                },
            );
            continue;
        }
        if let EmbedRef::Query { text } = &embed {
            if title_only {
                continue;
            }
            let Some(terms) = harmion_wiki_core::parse_collection_query(text) else {
                cache.insert(
                    key,
                    EmbedEntry {
                        state: EmbedState::QueryInvalid,
                        rev: Some(0),
                    },
                );
                continue;
            };
            let candidates: Vec<&Summary> = summaries
                .iter()
                .filter(|summary| !summary.kinds.iter().any(|kind| kind == "folio-settings"))
                .collect();
            // Self-reference: a query never expands its own host page. Nested
            // item cycles are filtered by the renderer's seen set.
            let excluded = [owner_id.to_owned()];
            let (selected, hidden) = harmion_wiki_core::select_collection(
                &terms,
                &candidates,
                &excluded,
                harmion_wiki_core::COLLECTION_MAX_ITEMS,
            );
            let mut fingerprint_material = format!("{text}\0{hidden}");
            for summary in &selected {
                let rev = state
                    .embed_revs
                    .with(|in_app| in_app.get(&summary.id).copied())
                    .map_or(summary.rev, |rev| rev.max(summary.rev));
                fingerprint_material.push_str(&format!(
                    "\0{}:{}:{}:{}",
                    summary.id, rev, summary.title, summary.content_type
                ));
            }
            let fingerprint = hash_of(&fingerprint_material);
            if let Some(state) = buffer
                .embeds
                .with_untracked(|old| old.get(&key).cloned())
                .filter(|entry| entry.rev == Some(fingerprint))
                .map(|entry| entry.state)
            {
                cache.insert(
                    key,
                    EmbedEntry {
                        state,
                        rev: Some(fingerprint),
                    },
                );
                continue;
            }
            let mut items = Vec::with_capacity(selected.len());
            let mut nested = Vec::new();
            let mut failed_body = false;
            for summary in &selected {
                let from_buffer = state.buffers.borrow().get(&summary.id).and_then(|buffer| {
                    (buffer.loaded.get() && buffer.load_error.get_untracked().is_none()).then(
                        || {
                            let title = buffer.saved_title.borrow().clone();
                            (buffer.text.get_untracked(), title)
                        },
                    )
                });
                let (body, title, kind, unreadable) = match from_buffer {
                    Some((body, saved_title)) => (
                        body,
                        if saved_title.is_empty() {
                            summary.title.clone()
                        } else {
                            saved_title
                        },
                        summary.content_type.clone(),
                        false,
                    ),
                    None => match state.source.workspace(&summary.id) {
                        Ok(workspace) => (
                            workspace.page.body,
                            workspace.page.title,
                            workspace.page.content_type,
                            false,
                        ),
                        Err(_) => {
                            failed_body = true;
                            (
                                String::new(),
                                summary.title.clone(),
                                summary.content_type.clone(),
                                true,
                            )
                        }
                    },
                };
                if !unreadable {
                    nested.extend(embeds_in(&body).into_iter().map(|embed| (embed, depth + 2)));
                }
                items.push(CollectionItem {
                    id: summary.id.clone(),
                    title,
                    kind,
                    body,
                    unreadable,
                });
            }
            cache.insert(
                key,
                EmbedEntry {
                    state: EmbedState::Collection(CollectionContent {
                        query: text.clone(),
                        items,
                        hidden,
                    }),
                    rev: if failed_body { None } else { Some(fingerprint) },
                },
            );
            queue.extend(nested);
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
            } else if deferred
                && let Some(old_title) =
                    buffer.embed_titles.with_untracked(|t| t.get(&key).cloned())
            {
                titles.insert(key, old_title);
            }
            continue;
        }
        let rev = summary.map(|summary| {
            state
                .embed_revs
                .with(|in_app| in_app.get(&summary.id).copied())
                .map_or(summary.rev, |rev| rev.max(summary.rev))
        });
        // A fragment embed is read-only, and a target that is an ancestor (self
        // or cyclic embed) would make an in-place editor recursive. Neither is
        // bufferized or marked editable.
        let fragment = embed_has_fragment(&embed);
        let cycle = summary.is_some_and(|summary| ancestors.iter().any(|a| a == &summary.id));
        let is_attachment = summary.is_some_and(|summary| {
            summary.kinds.iter().any(|kind| kind == "attachment")
                || summary.content_type == "attachment"
        });
        let editable = depth <= 2 && !fragment && !cycle && !is_attachment;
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
            buffer
                .embeds
                .with_untracked(|old| old.get(&key).cloned())
                .filter(|entry| entry.rev == rev)
                .map(|entry| entry.state)
        };
        let mut failed_read = false;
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
                    if let Some(entry) = buffer.embeds.with_untracked(|old| old.get(&key).cloned())
                    {
                        cache.insert(key, entry);
                    }
                    continue;
                }
                *budget -= 1;
                let (resolved, resolved_ok) = resolve_embed(state, &embed, &id, editable);
                // A temporary read failure is not a resolution: cache it with
                // no revision so the next pass (or reconnection) retries it.
                if !resolved_ok {
                    failed_read = true;
                }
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
            if depth == direct_depth
                && !fragment
                && !content.id.is_empty()
                && content.kind != "attachment"
            {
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
                rev: if failed_read { None } else { rev },
            },
        );
    }
    // Rebuilding from scratch also prunes targets that are no longer referenced.
    let mut changed = editability_changed;
    if buffer.embeds.with_untracked(|old| *old != cache) {
        buffer.embeds.set_if_changed(cache);
        changed = true;
    }
    if buffer.embed_titles.with_untracked(|old| *old != titles) {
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

fn interpreter_rerun_key(owner_id: &str, embed: &EmbedRef) -> String {
    format!("{owner_id}\0{}", embed_cache_key(embed))
}

/// The cache fingerprint for one Interpreter embed: the manual rerun nonce,
/// the owner page's saved revision, and the revision of every page in the
/// list (merged with the in-app saves). It deliberately excludes the owner's
/// draft body so typing does not call the provider on each keystroke.
fn interpreter_fingerprint(
    nonce: u64,
    owner_rev: u64,
    summaries: &[Summary],
    in_app: &BTreeMap<String, u64>,
) -> u64 {
    let mut revisions: BTreeMap<&str, u64> = summaries
        .iter()
        .map(|summary| (summary.id.as_str(), summary.rev))
        .collect();
    for (id, rev) in in_app {
        let entry = revisions.entry(id.as_str()).or_insert(*rev);
        *entry = (*entry).max(*rev);
    }
    let mut material = format!("{nonce}:{owner_rev}");
    for (id, rev) in revisions {
        material.push('|');
        material.push_str(id);
        material.push('=');
        material.push_str(&rev.to_string());
    }
    hash_of(&material)
}

/// Calls one Interpreter provider for `owner_id` and turns its result into the
/// embed cache state. Runs from the prefetch effect only; the decorator reads
/// the cache.
fn resolve_interpreter(
    state: &FolioState,
    owner_id: &str,
    provider: &str,
    args: &str,
) -> EmbedState {
    let result = state.source.provider_call(provider, owner_id, args);
    // A provider call can reconnect the source (mark_connected on success) or
    // leave it untouched on a transport failure; keep the shell's status
    // signal in step with whatever the source now reports.
    state.status.set(state.source.status());
    match result {
        Ok(result) => EmbedState::Resolved(EmbedContent {
            id: String::new(),
            title: provider.to_owned(),
            kind: "interpreter".to_owned(),
            language: result.media_type,
            body: result.display,
            partial: result.partial,
            attachment: None,
        }),
        Err(ProviderCallError::Unavailable(_)) => EmbedState::InterpreterUnavailable,
        Err(ProviderCallError::Failed { code, message }) => {
            EmbedState::InterpreterError { code, message }
        }
    }
}

/// Reads one embed through the source. Runs from the prefetch effect only.
/// Only an editable depth 1–2 target installs or refreshes a buffer; a
/// read-only preview stays in the cache.
fn resolve_embed(
    state: &FolioState,
    embed: &EmbedRef,
    id: &str,
    editable: bool,
) -> (EmbedState, bool) {
    match state.source.workspace(id) {
        Ok(workspace) => {
            let mut content = embed_content(&workspace.page);
            if content.kind == "attachment" {
                let hash = content
                    .attachment
                    .as_ref()
                    .map(|attachment| attachment.hash.clone())
                    .unwrap_or_default();
                let binding = content
                    .attachment
                    .as_ref()
                    .map(|attachment| attachment.binding.clone())
                    .unwrap_or_default();
                let mut bytes = state.source.attachment_get(id, &hash).ok();
                if let Some(data) = &bytes {
                    let hash_ok = hash.is_empty() || crate::source::sha256_hex(data) == hash;
                    let binding_ok = binding.is_empty()
                        || crate::source::attachment_binding(id, data) == binding;
                    if !hash_ok || !binding_ok {
                        bytes = None;
                    }
                }
                if let Some(attachment) = content.attachment.as_mut() {
                    attachment.bytes = bytes.map(Arc::from);
                }
            }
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
            (EmbedState::Resolved(content), true)
        }
        Err(_) => (EmbedState::Unresolved, false),
    }
}

fn embed_content(page: &Content) -> EmbedContent {
    let is_attachment =
        page.kinds.iter().any(|kind| kind == "attachment") || page.content_type == "attachment";
    let attachment = is_attachment.then(|| AttachmentContent {
        name: attribute_string(&page.attributes, "attachment", "name")
            .unwrap_or_else(|| page.title.clone()),
        media_type: attribute_string(&page.attributes, "attachment", "media_type")
            .unwrap_or_default(),
        hash: attribute_string(&page.attributes, "attachment", "hash").unwrap_or_default(),
        binding: attribute_string(&page.attributes, "attachment", "binding").unwrap_or_default(),
        width: source_attribute(&page.attributes, "attachment", "width")
            .and_then(Value::as_u64)
            .map(|value| value as u32),
        height: source_attribute(&page.attributes, "attachment", "height")
            .and_then(Value::as_u64)
            .map(|value| value as u32),
        bytes: None,
    });
    EmbedContent {
        id: page.id.clone(),
        title: page.title.clone(),
        kind: if is_attachment {
            "attachment".to_owned()
        } else {
            page.content_type.clone()
        },
        language: page
            .language
            .clone()
            .or_else(|| page.format.clone())
            .unwrap_or_default(),
        body: page.body.clone(),
        partial: false,
        attachment,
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
                .text_size(TYPE_CAPTION)
                .text_color(DANGER)
                .mb(12.0_f32)
                .into_view()
        } else {
            div().into_view()
        }
    });
    let title_state = state.clone();
    let title_id = id.to_owned();
    // The copy affordance lives in the left gutter and is only drawn while the
    // title row is hovered. It is absolutely positioned, so the title and body
    // keep the same left edge at all times.
    let title_hover = signal(false);
    let title_copied = signal(false);
    let title_view = dyn_view(move || {
        let Some(buffer) = title_state.buffer(&title_id) else {
            return div().into_view();
        };
        if buffer.load_error.get().is_some() {
            return div().into_view();
        }
        let draft = buffer.title_draft;
        let commit_state = title_state.clone();
        let commit_id = title_id.clone();
        let blur_state = title_state.clone();
        let blur_id = title_id.clone();
        // Editing again clears the previous failure.
        let clear_error = buffer.title_error;
        // A multi-line input wraps long titles and long ID strings instead of
        // letting them run off the right edge. Enter commits (so a title never
        // takes a newline), while blur and Ctrl+Enter keep their old behavior.
        let enter_state = commit_state.clone();
        let enter_id = commit_id.clone();
        let input = text_area()
            .value(draft)
            .rows(1)
            .w_full()
            .select_text()
            .px(0.0_f32)
            .py(2.0_f32)
            .bg(BG)
            .font_family(sans())
            // The mockup's `display` step (design.md §12, typeScale.display).
            .text_size(TYPE_DISPLAY)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .line_height(LineHeight::Relative(1.3))
            .on_key_down(move |event| {
                if event.key == Key::Named(NamedKey::Enter)
                    && !event.modifiers.shift
                    && !event.modifiers.ctrl
                    && !event.modifiers.alt
                    && !focused_editor_in_preedit()
                {
                    event.prevent_default();
                    let text = draft.get_untracked();
                    enter_state.commit_title(&enter_id, &text);
                }
            })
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
        let hover_button = {
            let title_id = title_id.clone();
            let hover = title_hover;
            let copied = title_copied;
            let state = title_state.clone();
            dyn_view(move || {
                if !hover.get() || state.buffer(&title_id).is_none() {
                    return div().into_view();
                }
                div()
                    .absolute()
                    .left(-24.0_f32)
                    .top(0.0_f32)
                    .bottom(0.0_f32)
                    .flex()
                    .items_center()
                    .child(id_copy_button(title_id.clone(), copied, 24.0_f32))
                    .into_view()
            })
        };
        let input_row = div()
            .relative()
            .w_full()
            .on_hover(move |inside| title_hover.set(inside))
            // The copy affordance sits in the 24px left gutter. This
            // transparent strip extends the row's hover band over that gutter
            // so entering from the left shows the button as well.
            .child(
                div()
                    .absolute()
                    .left(-24.0_f32)
                    .top(0.0_f32)
                    .bottom(0.0_f32)
                    .w(24.0_f32),
            )
            .child(input)
            .child(hover_button);
        // Only the error row is reactive: a title error appearing or clearing
        // must not rebuild the input and steal its focus.
        let error_state = title_state.clone();
        let error_id = title_id.clone();
        let error_view = dyn_view(move || {
            let Some(buffer) = error_state.buffer(&error_id) else {
                return div().into_view();
            };
            let Some(message) = buffer.title_error.get() else {
                return div().into_view();
            };
            text(message)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER)
                .mt(6.0_f32)
                .into_view()
        });
        div()
            .flex()
            .flex_col()
            .w_full()
            .mb(18.0_f32)
            .child(input_row)
            .child(error_view)
            .into_view()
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
        .rounded(RADIUS_ICON)
        .bg(SURFACE)
        .child(
            text("別の端末で更新されました（解決はノードアプリ）")
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    if !fields.is_empty() {
        row = row.child(
            text(format!("競合: {fields}"))
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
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
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |_| click())
        .child(
            text(label.to_owned())
                .font_family(sans())
                .text_size(TYPE_CAPTION)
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
                .text_size(TYPE_H1)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        )
        .child(
            text(error.to_owned())
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        )
}

fn empty_view() -> Div {
    div().pt(64.0_f32).child(
        text("ページがありません")
            .font_family(sans())
            .text_size(TYPE_BODY)
            .text_color(TEXT_MUTED),
    )
}

/// The same-title chooser (design.md §9). Candidates are told apart by their
/// excerpt, not by repeating the page name, and a row opens the page directly.
/// The overlay takes focus while it is open, so the editor behind it receives
/// no keys; Up/Down move the highlight, Space toggles the checkbox, Enter opens
/// the highlighted row and Esc dismisses. The checkbox normalizes the clicked
/// host-body link to `[[id:<hex>|<label>]]` as one undoable edit.
fn chooser_view(state: &FolioState) -> View {
    let Some(chooser) = state.chooser.get() else {
        return div().into_view();
    };
    let (sans_family, mono_family) = super::fonts();
    let selected = state.chooser_selected.get();
    let always = state.chooser_always.get();
    let mut rows = div().flex().flex_col().w_full().gap(8.0_f32);
    for (index, summary) in chooser.candidates.iter().enumerate() {
        let open_state = state.clone();
        let is_selected = index == selected;
        let excerpt = if summary.excerpt.trim().is_empty() {
            "（空のページ）".to_owned()
        } else {
            summary.excerpt.clone()
        };
        // Snippet/code candidates use the mono face with tight line boxes;
        // prose pages use the body face with the mockup's taller line boxes.
        let is_code = summary.is_snippet()
            || summary.content_type == "code"
            || summary
                .kinds
                .iter()
                .any(|kind| kind == "snippet" || kind == "code")
            || summary
                .format
                .as_deref()
                .is_some_and(|format| !format.trim().is_empty())
            || summary
                .language
                .as_deref()
                .is_some_and(|language| !language.trim().is_empty());
        let (family, line_height) = if is_code {
            (mono_family.as_str(), LineHeight::Px(CHOOSER_LINE_CODE))
        } else {
            (sans_family.as_str(), LineHeight::Px(CHOOSER_LINE_PROSE))
        };
        let mut preview = div().flex().flex_col().w_full().gap(3.0_f32);
        for (line_index, line) in excerpt.lines().take(3).enumerate() {
            preview = preview.child(
                text(line.to_owned())
                    .font_family(family)
                    .text_size(TYPE_CAPTION)
                    .line_height(line_height)
                    .text_color(if line_index == 0 { TEXT } else { TEXT_MUTED }),
            );
        }
        rows = rows.child(
            div()
                .w_full()
                .px(12.0_f32)
                .py(12.0_f32)
                .rounded(RADIUS_CONTROL)
                .bg(if is_selected { SURFACE_HOVER } else { SURFACE })
                .cursor(CursorIcon::Pointer)
                .hover(move |style| {
                    if is_selected {
                        style.bg(SURFACE_HOVER)
                    } else {
                        style.bg(SURFACE_RAISED)
                    }
                })
                .on_click(move |event| {
                    event.stop_propagation();
                    open_state.choose_candidate(index);
                })
                .child(preview),
        );
    }
    let dismiss_close = state.clone();
    let close = div()
        .size(HIT_TARGET)
        .flex_none()
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            dismiss_close.chooser.set(None);
            dismiss_close.chooser_always.set(false);
            dismiss_close.focus_active_editor();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let head = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(6.0_f32)
        .child(
            div()
                .w_full()
                .h(28.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text("同名のページがあります")
                        .font_family(sans_family.as_str())
                        .text_size(TYPE_CAPTION)
                        .text_color(TEXT_MUTED),
                )
                .child(close),
        )
        .child(
            text(chooser.title.clone())
                .font_family(sans_family.as_str())
                .text_size(TYPE_H2)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        );
    let toggle_state = state.clone();
    let checkbox = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .h(28.0_f32)
        .px(6.0_f32)
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| {
            access
                .role(Role::Checkbox)
                .label("今後もこのページを開く")
                .checked(always)
        })
        .on_click(move |event| {
            event.stop_propagation();
            let next = !toggle_state.chooser_always.get_untracked();
            toggle_state.chooser_always.set(next);
        })
        .child(
            icon(
                if always {
                    icons::CHECK_BOX
                } else {
                    icons::CHECK_BOX_OUTLINE_BLANK
                },
                16.0_f32,
            )
            .text_color(if always { ACCENT } else { TEXT_MUTED }),
        )
        .child(
            text("今後もこのページを開く")
                .font_family(sans_family.as_str())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        );
    let footer = div().w_full().flex().flex_row().child(checkbox);
    let dismiss = state.clone();
    let key_state = state.clone();
    let overlay = state.chooser_overlay;
    let count = chooser.candidates.len();
    let view = div()
        .absolute()
        .left(0.0_f32)
        .top(0.0_f32)
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(SCRIM_FAINT)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.chooser.set(None);
            dismiss.chooser_always.set(false);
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
                    key_state.chooser_always.set(false);
                    key_state.focus_active_editor();
                }
                Key::Named(NamedKey::Enter) => {
                    let index = key_state
                        .chooser_selected
                        .get_untracked()
                        .min(count.saturating_sub(1));
                    key_state.choose_candidate(index);
                }
                Key::Named(NamedKey::Space) => {
                    let next = !key_state.chooser_always.get_untracked();
                    key_state.chooser_always.set(next);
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
                .w(PANEL_WIDTH_CHOOSER)
                .bg(ELEVATED)
                .rounded(RADIUS_PANEL)
                .p(PANEL_PADDING)
                .flex()
                .flex_col()
                .gap(16.0_f32)
                .on_click(|event| event.stop_propagation())
                .child(head)
                .child(rows)
                .child(footer),
        )
        .into_view();
    // `into_view` has bound the ref; focus now so the overlay is the key target
    // from the next update on.
    overlay.focus();
    view
}

/// The full-screen attachment viewer (design.md §5.4): a scrim with the image
/// centered, the filename below it and a close button. Escape or a click on
/// the scrim closes it.
fn lightbox_view(state: &FolioState) -> View {
    let Some(image) = state.lightbox.get() else {
        return div().into_view();
    };
    let (_sans, mono) = super::fonts();
    let close_state = state.clone();
    let click_state = state.clone();
    let key_state = state.clone();
    let overlay = node_ref();
    let close_button = div()
        .absolute()
        .right(24.0_f32)
        .top(40.0_f32)
        .size(LIGHTBOX_CLOSE)
        .rounded(RADIUS_CONTROL)
        .flex()
        .items_center()
        .justify_center()
        .bg(SURFACE_RAISED)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_lightbox();
        })
        .child(icon(icons::CLOSE, 15.0_f32).text_color(TEXT_MUTED));
    let mut picture = img(ImageSource::Bytes(image.bytes))
        .w_full()
        .max_w(1000.0_f32)
        .max_h(580.0_f32)
        .rounded(RADIUS_CONTROL)
        .on_click(|event| event.stop_propagation());
    if let (Some(width), Some(height)) = (image.width, image.height)
        && width > 0
        && height > 0
    {
        picture = picture.aspect_ratio(width as f32 / height as f32);
    }
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(16.0_f32)
        .bg(SCRIM_LIGHTBOX)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            click_state.close_lightbox();
        })
        .on_key_down(move |event| {
            event.stop_propagation();
            event.prevent_default();
            if event.key == Key::Named(NamedKey::Escape) {
                key_state.close_lightbox();
            }
        })
        .child(picture)
        .child(
            div()
                .h(30.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .px(12.0_f32)
                .rounded(RADIUS_CONTROL)
                .bg(SURFACE)
                .on_click(|event| event.stop_propagation())
                .child(
                    text(image.name)
                        .font_family(mono.as_str())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_FAINT),
                ),
        )
        .child(close_button)
        .into_view();
    overlay.focus();
    view
}

/// Handles Escape / Enter / arrows for one find-bar input without stopping
/// ordinary typing, which still reaches the input's own editor.
fn find_input_key(state: &FolioState, event: &KeyboardEvent, replace_field: bool) {
    match &event.key {
        Key::Named(NamedKey::Escape) => {
            event.prevent_default();
            event.stop_propagation();
            state.close_find();
        }
        Key::Named(NamedKey::Enter) => {
            event.prevent_default();
            event.stop_propagation();
            if replace_field {
                state.find_replace_one();
            } else if event.modifiers.shift {
                state.find_step(false);
            } else {
                state.find_step(true);
            }
        }
        Key::Named(NamedKey::ArrowDown) if !replace_field => {
            event.prevent_default();
            event.stop_propagation();
            state.find_step(true);
        }
        Key::Named(NamedKey::ArrowUp) if !replace_field => {
            event.prevent_default();
            event.stop_propagation();
            state.find_step(false);
        }
        _ => {}
    }
}

fn find_icon_action(
    symbol: &'static icons::Symbol,
    label: &'static str,
    click: impl Fn() + 'static,
) -> Div {
    div()
        .size(26.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(icon(symbol, 14.0_f32).text_color(TEXT_MUTED))
}

fn find_text_action(label: &'static str, click: impl Fn() + 'static) -> Div {
    div()
        .h(26.0_f32)
        .px(8.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(
            text(label)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT_MUTED),
        )
}

fn find_toggle(label: &'static str, active: Signal<bool>, click: impl Fn() + 'static) -> Div {
    div()
        .h(24.0_f32)
        .px(6.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .dyn_style(move |style| {
            if active.get() {
                style.bg(ACCENT_QUIET)
            } else {
                style
            }
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(dyn_view(move || {
            text(label)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(if active.get() { ACCENT } else { TEXT_MUTED })
                .into_view()
        }))
}

/// The `Ctrl+F` in-page find/replace bar: a compact two-row floating panel at
/// the editor's top right. Escape or the close button dismisses it and returns
/// focus to the editor.
fn find_bar(state: &FolioState) -> View {
    if !state.find_open.get() {
        return div().into_view();
    }
    let close_state = state.clone();
    let query_state = state.clone();
    let search_key_state = state.clone();
    let search_input = text_input()
        .value(state.find_query)
        .node_ref(state.find_query_input)
        .select_text()
        .w_full()
        .h(28.0_f32)
        .px(0.0_f32)
        .bg(ELEVATED)
        .font_family(sans())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .on_input(move |text| query_state.set_find_query(text.to_owned()))
        .on_key_down(move |event| find_input_key(&search_key_state, event, false));
    let replace_state = state.clone();
    let replace_key_state = state.clone();
    let replace_input = text_input()
        .value(state.find_replace)
        .node_ref(state.find_replace_input)
        .select_text()
        .w_full()
        .h(28.0_f32)
        .px(0.0_f32)
        .bg(ELEVATED)
        .font_family(sans())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .on_input(move |text| replace_state.set_find_replace(text.to_owned()))
        .on_key_down(move |event| find_input_key(&replace_key_state, event, true));
    let count_state = state.clone();
    let count = dyn_view(move || {
        let total = count_state.find_matches.get().len();
        let index = count_state.find_index.get();
        let label = if total == 0 {
            "0/0".to_owned()
        } else {
            format!("{}/{}", index + 1, total)
        };
        text(label)
            .font_family(mono())
            .text_size(TYPE_CAPTION)
            .text_color(TEXT_MUTED)
            .into_view()
    });
    let next_state = state.clone();
    let prev_state = state.clone();
    let case_state = state.clone();
    let regex_state = state.clone();
    let top = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(4.0_f32)
        .child(icon(icons::SEARCH, 14.0_f32).text_color(TEXT_FAINT))
        .child(div().flex_1().min_w(0.0_f32).child(search_input))
        .child(count)
        .child(find_icon_action(icons::CHEVRON_UP, "前へ", move || {
            prev_state.find_step(false)
        }))
        .child(find_icon_action(icons::EXPAND_MORE, "次へ", move || {
            next_state.find_step(true)
        }))
        .child(find_toggle("Aa", state.find_case_sensitive, move || {
            case_state.toggle_find_case()
        }))
        .child(find_toggle(".*", state.find_regex, move || {
            regex_state.toggle_find_regex()
        }))
        .child(find_icon_action(icons::CLOSE, "閉じる", move || {
            close_state.close_find()
        }));
    let replace_one_state = state.clone();
    let replace_all_state = state.clone();
    let bottom = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(4.0_f32)
        .child(div().flex_1().min_w(0.0_f32).child(replace_input))
        .child(find_text_action("1件置換", move || {
            replace_one_state.find_replace_one()
        }))
        .child(find_text_action("一括置換", move || {
            replace_all_state.find_replace_all()
        }));
    let retain_state = state.clone();
    let error_state = state.clone();
    let error = dyn_view(move || match error_state.find_error.get() {
        Some(message) => text(message)
            .font_family(sans())
            .text_size(TYPE_LABEL)
            .text_color(DANGER)
            .overflow_clip()
            .w_full()
            .into_view(),
        None => div().into_view(),
    });
    div()
        .absolute()
        .top(TOP_BAR_HEIGHT + 12.0_f32)
        .right(24.0_f32)
        .w(460.0_f32)
        .bg(ELEVATED)
        .rounded(RADIUS_CONTROL)
        .border(1.0_f32)
        .border_color(HAIRLINE_STRONG)
        .shadow_lg()
        .p(8.0_f32)
        .flex()
        .flex_col()
        .gap(6.0_f32)
        .on_click(move |event| {
            event.stop_propagation();
            // Buttons in the bar are not focusable, so a click would leave
            // focus on the shell root. Keep the find inputs as the key target.
            let focused = anti_webui::core::tree::with_doc(|document| document.state.focused);
            let query = retain_state.find_query_input.get();
            let replace = retain_state.find_replace_input.get();
            if focused != query && focused != replace && query.is_some() {
                retain_state.find_query_input.focus();
            }
        })
        .child(top)
        .child(bottom)
        .child(error)
        .into_view()
}

/// The `Ctrl+I` page info popup (design.md §4, requirements §8.1). It is
/// read-only and shows the workspace metadata plus the `user.*` properties.
fn info_view(state: &FolioState) -> View {
    if !state.info_open.get() {
        return div().into_view();
    }
    let dismiss = state.clone();
    let key_state = state.clone();
    let close_state = state.clone();
    let overlay = state.info_overlay;
    let content_state = state.clone();
    let id_copied = signal(false);
    let content = dyn_view(move || {
        let Some(id) = content_state.active_id() else {
            return div().into_view();
        };
        let Some(buffer) = content_state.buffer(&id) else {
            return div().into_view();
        };
        let info = buffer.info.get();
        let properties: Vec<_> = info
            .attributes
            .iter()
            .filter(|attribute| attribute.namespace == "user")
            .collect();
        let id_row = div()
            .w_full()
            .min_h(28.0_f32)
            .flex()
            .flex_row()
            .items_center()
            .gap(12.0_f32)
            .child(
                text("ID")
                    .font_family(mono())
                    .text_size(TYPE_DETAIL)
                    .text_color(TEXT_MUTED)
                    .w(120.0_f32),
            )
            .child(
                text(short_content_id(&id))
                    .font_family(mono())
                    .text_size(TYPE_DETAIL)
                    .text_color(TEXT)
                    .select_text()
                    .overflow_clip()
                    .flex_1()
                    .min_w(0.0_f32),
            )
            .child(id_copy_button(id, id_copied, HIT_TARGET));
        let mut rows = div().w_full().flex().flex_col().gap(6.0_f32).child(id_row);
        if !properties.is_empty() {
            rows = rows.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(10.0_f32)
                    .child(
                        text("プロパティ")
                            .font_family(sans())
                            .text_size(TYPE_CAPTION)
                            .text_color(TEXT_MUTED),
                    )
                    .child(div().w_full().flex().flex_col().gap(8.0_f32).children(
                        properties.iter().map(|attribute| {
                            info_property_field(
                                &attribute.key,
                                &info_attribute_value(&attribute.value),
                            )
                        }),
                    )),
            );
        }
        rows.into_view()
    });
    let close_button = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_info();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let title_state = state.clone();
    let title = dyn_view(move || {
        let title = title_state
            .active_id()
            .and_then(|id| {
                title_state
                    .tabs
                    .get()
                    .into_iter()
                    .find(|tab| tab.id == id)
                    .map(|tab| tab.title)
            })
            .unwrap_or_default();
        text(title)
            .font_family(sans())
            .text_size(TYPE_H1)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .into_view()
    });
    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(title)
        .child(close_button);
    let delete_state = state.clone();
    let delete_action = div()
        .h(28.0_f32)
        .px(8.0_f32)
        .rounded(RADIUS_ACTION)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("ページを削除"))
        .on_click(move |event| {
            event.stop_propagation();
            delete_state.open_delete();
        })
        .child(icon(icons::DELETE, 15.0_f32).text_color(DANGER))
        .child(
            text("ページを削除")
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(DANGER),
        );
    let meta_state = state.clone();
    let meta = dyn_view(move || {
        let Some(id) = meta_state.active_id() else {
            return div().into_view();
        };
        let Some(buffer) = meta_state.buffer(&id) else {
            return div().into_view();
        };
        let info = buffer.info.get();
        let updated = minute_label(info.updated_at).unwrap_or_else(|| {
            if info.updated.trim().is_empty() {
                "—".to_owned()
            } else {
                info.updated.clone()
            }
        });
        let created = minute_label(info.created_at).unwrap_or_else(|| {
            if info.created.trim().is_empty() {
                "—".to_owned()
            } else {
                info.created.clone()
            }
        });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(14.0_f32)
            .child(info_meta_item("更新", &updated))
            .child(info_meta_item("作成", &created))
            .into_view()
    });
    let footer = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(meta)
        .child(delete_action);
    let panel = div()
        .w(PANEL_WIDTH_INFO)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .p(PANEL_PADDING)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(content)
        .child(footer);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_start()
        .justify_center()
        .pt(180.0_f32)
        .bg(SCRIM)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_info();
        })
        .on_key_down(move |event| {
            // A modal popup owns the keyboard: stop and prevent every key so
            // nothing leaks to the editor, the shell or the host defaults.
            event.stop_propagation();
            event.prevent_default();
            let primary = event.modifiers.primary();
            match &event.key {
                Key::Named(NamedKey::Escape) => key_state.close_info(),
                key if primary && key.is_char('i') => key_state.close_info(),
                _ => {}
            }
        })
        .child(panel)
        .into_view();
    overlay.focus();
    view
}

fn info_meta_item(label: &str, value: &str) -> Div {
    div().flex().flex_row().items_center().child(
        text(format!("{label} {value}"))
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(TEXT_MUTED),
    )
}

/// One read-only `user.*` property row: monospace key and plain value, no
/// input box while editing is unavailable. The namespace is not shown.
fn info_property_field(key: &str, value: &str) -> Div {
    div()
        .w_full()
        .min_h(28.0_f32)
        .flex()
        .flex_row()
        .items_start()
        .gap(12.0_f32)
        .child(
            text(key.to_owned())
                .font_family(mono())
                .text_size(TYPE_DETAIL)
                .text_color(TEXT_MUTED)
                .w(120.0_f32),
        )
        .child(
            text(value.to_owned())
                .font_family(sans())
                .text_size(TYPE_DETAIL)
                .text_color(TEXT)
                .select_text()
                .flex_1()
                .min_w(0.0_f32),
        )
}

fn info_attribute_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) if text.is_empty() => "—".to_owned(),
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => "—".to_owned(),
        other => other.to_string(),
    }
}

/// The delete confirmation (design.md §9): one warning icon, the target as a
/// plain title (never an input), and a modal that owns the keyboard.
fn delete_view(state: &FolioState) -> View {
    if !state.delete_open.get() {
        return div().into_view();
    }
    let Some(target) = state.delete_target.get() else {
        return div().into_view();
    };
    let dismiss = state.clone();
    let scrim_dismiss = state.clone();
    let key_state = state.clone();
    let close_state = state.clone();
    let confirm_state = state.clone();
    let overlay = state.delete_overlay;
    let close_button = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_delete();
        })
        .child(icon(icons::CLOSE, 14.0_f32).text_color(TEXT_FAINT));
    let header = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(icon(icons::WARNING, 16.0_f32).text_color(DANGER))
                .child(
                    text("ページを削除")
                        .font_family(sans())
                        .text_size(TYPE_H3)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(TEXT),
                ),
        )
        .child(close_button);
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(header)
        .child(
            text(target.title)
                .font_family(sans())
                .text_size(TYPE_BODY)
                .text_color(TEXT),
        )
        .child(
            text("アプリ内では復元できません")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(DANGER),
        );
    if let Some(error) = state.delete_error.get() {
        content = content.child(
            text(error)
                .font_family(sans())
                .text_size(TYPE_DETAIL)
                .text_color(DANGER),
        );
    }
    let cancel = div()
        .h(30.0_f32)
        .px(14.0_f32)
        .rounded(RADIUS_ICON)
        .bg(SURFACE)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("キャンセル"))
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_delete();
        })
        .child(
            text("キャンセル")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        );
    let confirm = div()
        .h(30.0_f32)
        .px(14.0_f32)
        .rounded(RADIUS_ICON)
        .bg(DANGER)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .access(|access| access.role(Role::Button).label("削除"))
        .on_click(move |event| {
            event.stop_propagation();
            confirm_state.confirm_delete();
        })
        .child(
            text("削除")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(BG),
        );
    let buttons = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(8.0_f32)
        .child(cancel)
        .child(confirm);
    let panel = div()
        .w(PANEL_WIDTH_DELETE)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .p(PANEL_PADDING)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(content)
        .child(buttons);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .bg(SCRIM_SOFT)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            scrim_dismiss.close_delete();
        })
        .on_key_down(move |event| {
            event.stop_propagation();
            event.prevent_default();
            if event.key == Key::Named(NamedKey::Escape) {
                key_state.close_delete();
            }
        })
        .child(panel)
        .into_view();
    overlay.focus();
    view
}

/// The `Ctrl+K` palette (design.md §7 / D-54): one list, no section headings.
fn palette_view(state: &FolioState) -> View {
    if !state.palette_open.get() {
        return div().into_view();
    }
    let dismiss = state.clone();
    let panel_state = state.clone();
    let key_state = state.clone();
    let icon_state = state.clone();
    let icon_view = dyn_view(move || {
        let query = icon_state.palette_query.get();
        let headings = icon_state.palette_headings.get() || query.trim_start().starts_with('#');
        if headings {
            text("#")
                .font_family(super::mono())
                .text_size(TYPE_BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ACCENT)
                .w(16.0_f32)
                .text_align(TextAlign::Center)
                .into_view()
        } else {
            icon(icons::SEARCH, 16.0_f32)
                .text_color(TEXT_FAINT)
                .into_view()
        }
    });
    let input_state = state.clone();
    let input_key_state = state.clone();
    let input = text_input()
        .value(state.palette_query)
        .node_ref(state.palette_input)
        .select_text()
        .w_full()
        .h(30.0_f32)
        .px(0.0_f32)
        .bg(ELEVATED)
        .font_family(sans())
        .text_size(TYPE_BODY)
        .text_color(TEXT)
        .on_input(move |text| input_state.set_palette_query(text))
        .on_key_down(move |event| palette_handle_key(&input_key_state, event));
    let results_state = state.clone();
    let results = dyn_view(move || {
        let query = results_state.palette_query.get();
        let headings = results_state.palette_headings.get() || query.trim_start().starts_with('#');
        let highlight = if headings {
            query.trim_start().trim_start_matches('#').trim()
        } else {
            query.trim()
        };
        let items = results_state.palette_items.get();
        let selected = results_state.palette_selected.get();
        let notice = results_state.palette_notice.get();
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .px(8.0_f32)
            .pt(8.0_f32)
            .pb(10.0_f32)
            .gap(2.0_f32)
            .max_h(512.0_f32)
            .overflow_y_scroll();
        if let Some(message) = notice {
            list = list.child(
                text(message)
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT_MUTED)
                    .px(10.0_f32)
                    .py(8.0_f32),
            );
        }
        let mut previous_compact = false;
        for (index, item) in items.iter().enumerate() {
            let compact = matches!(
                item.action,
                PaletteAction::Daily { .. }
                    | PaletteAction::Create { .. }
                    | PaletteAction::Settings
                    | PaletteAction::Home
                    | PaletteAction::Neovim
                    | PaletteAction::CopyPlain
                    | PaletteAction::CopyExpanded
                    | PaletteAction::CopyId
            );
            let mut row = palette_row(&results_state, index, item, index == selected, highlight);
            if index > 0 && (compact || previous_compact) {
                row = row.mt(10.0_f32);
            }
            list = list.child(row);
            previous_compact = compact;
        }
        list.into_view()
    });
    let panel = div()
        .w(PANEL_WIDTH_PALETTE)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_click(move |event| {
            event.stop_propagation();
            // Clicking the panel's empty space must not leave focus on the
            // focusable scrim, where typing would be dropped.
            panel_state.palette_input.focus();
        })
        .child(
            div()
                .w_full()
                .h(56.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .px(16.0_f32)
                .border_b(1.0_f32)
                .border_color(HAIRLINE_STRONG)
                .child(icon_view)
                .child(input),
        )
        .child(results);
    div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .flex_row()
        .justify_center()
        .items_start()
        .pt(160.0_f32)
        .bg(SCRIM)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_palette();
        })
        .on_key_down(move |event| {
            // The scrim itself has no action on Space; without this the built-in
            // activation click would close the palette while it owns focus.
            if event.key == Key::Named(NamedKey::Space) {
                event.prevent_default();
            }
            palette_handle_key(&key_state, event)
        })
        .child(panel)
        .into_view()
}

fn palette_row(
    state: &FolioState,
    index: usize,
    item: &PaletteItem,
    selected: bool,
    highlight: &str,
) -> Div {
    let click_state = state.clone();
    let click_index = index;
    let background = if selected {
        SURFACE_HOVER
    } else {
        Color::TRANSPARENT
    };
    let click = move |event: &PointerEvent| {
        event.stop_propagation();
        let gesture = if event.modifiers.primary() {
            LinkGesture::Background
        } else {
            LinkGesture::Current
        };
        click_state.palette_execute_index(click_index, gesture);
    };
    match &item.action {
        PaletteAction::Page { .. } => {
            let mut row = div()
                .w_full()
                .flex()
                .flex_col()
                .items_start()
                .gap(3.0_f32)
                .rounded(RADIUS_CONTROL)
                .px(10.0_f32)
                .py(8.0_f32)
                .bg(background)
                .hover(|style| style.bg(SURFACE_HOVER))
                .cursor(CursorIcon::Pointer)
                .on_click(click)
                .child(palette_highlight(
                    &item.title,
                    highlight,
                    TYPE_BODY,
                    TEXT,
                    FontWeight::SEMIBOLD,
                ));
            if !item.excerpt.trim().is_empty() {
                let excerpt = truncate_chars(item.excerpt.trim(), 72);
                row = row.child(palette_highlight(
                    &excerpt,
                    highlight,
                    TYPE_CAPTION,
                    TEXT_MUTED,
                    FontWeight::NORMAL,
                ));
            }
            row
        }
        PaletteAction::Heading { level, .. } => {
            let color = if item.nested { TEXT_MUTED } else { TEXT };
            let size = if item.nested {
                TYPE_EMBED_BODY
            } else {
                TYPE_BODY
            };
            let weight = if item.nested {
                FontWeight::NORMAL
            } else {
                FontWeight::SEMIBOLD
            };
            div()
                .w_full()
                .h(40.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .rounded(RADIUS_CONTROL)
                .pl(if item.nested { 28.0_f32 } else { 10.0_f32 })
                .pr(10.0_f32)
                .bg(background)
                .hover(|style| style.bg(SURFACE_HOVER))
                .cursor(CursorIcon::Pointer)
                .on_click(click)
                .child(
                    text(format!("H{level}"))
                        .font_family(super::mono())
                        .text_size(TYPE_MICRO)
                        .text_color(TEXT_FAINT)
                        .w(18.0_f32),
                )
                .child(palette_highlight(
                    &item.title,
                    highlight,
                    size,
                    color,
                    weight,
                ))
        }
        PaletteAction::Daily { .. }
        | PaletteAction::Create { .. }
        | PaletteAction::Settings
        | PaletteAction::Home
        | PaletteAction::Neovim
        | PaletteAction::CopyPlain
        | PaletteAction::CopyExpanded
        | PaletteAction::CopyId => {
            let (symbol, icon_color, label_color, label_font) = match &item.action {
                PaletteAction::Create { .. } => (icons::ADD, ACCENT, ACCENT, sans()),
                PaletteAction::Daily { .. } => (icons::CALENDAR_TODAY, TEXT_FAINT, TEXT, mono()),
                PaletteAction::Home => (icons::HOME, TEXT_MUTED, TEXT, sans()),
                PaletteAction::Neovim => (icons::OPEN_IN_NEW, TEXT_MUTED, TEXT, sans()),
                PaletteAction::CopyPlain | PaletteAction::CopyExpanded | PaletteAction::CopyId => {
                    (icons::CONTENT_COPY, TEXT_MUTED, TEXT, sans())
                }
                _ => (icons::SETTINGS, TEXT_MUTED, TEXT, sans()),
            };
            let left = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .child(icon(symbol, 14.0_f32).text_color(icon_color))
                .child(
                    text(item.title.clone())
                        .font_family(label_font)
                        .text_size(TYPE_SMALL)
                        .text_color(label_color),
                );
            let mut row = div()
                .w_full()
                .h(34.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .rounded(RADIUS_CONTROL)
                .px(10.0_f32)
                .bg(background)
                .hover(|style| style.bg(SURFACE_HOVER))
                .cursor(CursorIcon::Pointer)
                .on_click(click)
                .child(left);
            if let Some(shortcut) = item.shortcut {
                row = row.child(mono_text(shortcut, TYPE_LABEL, TEXT_FAINT));
            }
            row
        }
    }
}

fn date_overlay(state: &FolioState) -> View {
    let state = state.clone();
    dyn_view(move || {
        if state.palette_open.get()
            || state.chooser.get().is_some()
            || state.info_open.get()
            || state.delete_open.get()
            || state.lightbox.get().is_some()
        {
            return div().into_view();
        }
        date_overlay_view(&state).into_view()
    })
    .into_view()
}

fn date_overlay_view(state: &FolioState) -> Div {
    let click_state = state.clone();
    let label_state = state.clone();
    let bg_state = state.clone();
    let icon_state = state.clone();
    let text_state = state.clone();
    let hovered = signal(false);
    div()
        .absolute()
        .left(20.0_f32)
        .bottom(18.0_f32)
        .h(30.0_f32)
        .px(10.0_f32)
        .rounded(RADIUS_CONTROL)
        .dyn_style(move |style| {
            style.bg(if bg_state.calendar_open.get() {
                SURFACE_RAISED
            } else if hovered.get() {
                SURFACE_HOVER
            } else {
                SURFACE
            })
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .cursor(CursorIcon::Pointer)
        .on_hover(move |inside| hovered.set(inside))
        .on_click(move |_| click_state.toggle_calendar())
        .child(
            icon(icons::CALENDAR_MONTH, 14.0_f32).dyn_style(move |style| {
                style.text_color(if icon_state.calendar_open.get() {
                    ACCENT
                } else {
                    TEXT_FAINT
                })
            }),
        )
        .child(
            text(move || jp_date(label_state.today.get()))
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .dyn_style(move |style| {
                    style.text_color(if text_state.calendar_open.get() {
                        TEXT
                    } else {
                        TEXT_MUTED
                    })
                }),
        )
}

fn calendar_view(state: &FolioState) -> View {
    if !state.calendar_open.get() {
        return div().into_view();
    }
    let dismiss = state.clone();
    let key_state = state.clone();
    let overlay = state.calendar_overlay;
    let label_state = state.clone();
    let month_label = text(move || jp_month(label_state.calendar_month.get()))
        .font_family(sans())
        .text_size(TYPE_H3)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TEXT);
    let prev_state = state.clone();
    let prev = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            prev_state.calendar_shift_month(-1);
        })
        .child(icon(icons::CHEVRON_LEFT, 14.0_f32).text_color(TEXT_MUTED));
    let next_state = state.clone();
    let next = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .on_click(move |event| {
            event.stop_propagation();
            next_state.calendar_shift_month(1);
        })
        .child(icon(icons::CHEVRON_RIGHT, 14.0_f32).text_color(TEXT_MUTED));
    let today_state = state.clone();
    let today_button = div()
        .size(HIT_TARGET)
        .rounded(RADIUS_ICON)
        .bg(SURFACE_RAISED)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("今日に戻る"))
        .on_click(move |event| {
            event.stop_propagation();
            today_state.refresh_today();
            let today = today_state.today.get_untracked();
            today_state.calendar_month.set(first_of_month(today));
            today_state.calendar_selected.set(today);
        })
        .child(icon(icons::LOCATE_FIXED, 15.0_f32).text_color(TEXT_MUTED));
    let month_now = state.calendar_month.get();
    let showing_current_month = month_now == first_of_month(state.today.get());
    let mut header = div()
        .w_full()
        .h(CALENDAR_HEADER_HEIGHT)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(CALENDAR_HEADER_GAP)
                .child(prev)
                .child(
                    month_label
                        .min_w(CALENDAR_MONTH_MIN_WIDTH)
                        .text_align(TextAlign::Center),
                )
                .child(next),
        );
    if !showing_current_month {
        header = header.child(today_button);
    }
    let mut weekdays = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between();
    for label in ["日", "月", "火", "水", "木", "金", "土"] {
        weekdays = weekdays.child(
            div()
                .w(CALENDAR_WEEKDAY_WIDTH)
                .h(CALENDAR_WEEKDAY_HEIGHT)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    text(label)
                        .font_family(sans())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_MUTED),
                ),
        );
    }
    let offset_now = month_now.weekday().number_from_sunday() as i32 - 1;
    let days_now = (shift_month(month_now, 1) - month_now).whole_days() as i32;
    let weeks = ((offset_now + days_now).max(1) as usize)
        .div_ceil(7)
        .clamp(5, 6);
    let grid_state = state.clone();
    let grid = dyn_view(move || {
        let month = grid_state.calendar_month.get();
        let selected = grid_state.calendar_selected.get();
        let today = grid_state.today.get();
        let summaries = grid_state.summaries.get();
        let offset = month.weekday().number_from_sunday() as i32 - 1;
        let days = (shift_month(month, 1) - month).whole_days() as i32;
        let weeks = ((offset + days).max(1) as usize).div_ceil(7).clamp(5, 6);
        let start = add_days(month, -offset).unwrap_or(month);
        let mut grid = div().w_full().flex().flex_col().gap(CALENDAR_WEEK_GAP);
        for week in 0..weeks {
            let mut row = div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between();
            for weekday in 0..7 {
                let Some(date) = add_days(start, (week * 7 + weekday) as i32) else {
                    continue;
                };
                let in_month = date.year() == month.year() && date.month() == month.month();
                let is_today = date == today;
                let is_selected = date == selected;
                let iso = iso_date(date);
                let has_daily = summaries
                    .iter()
                    .any(|summary| summary_daily_priority(summary, &iso) > 0);
                // Option D (design.md §4): today is accent text + SemiBold +
                // a 1px accent outline; selected is a neutral surface-hover
                // fill + text. When today is also selected both axes remain
                // (surface-hover + accent text + SemiBold + outline). The dot
                // is strictly the daily-note indicator, never the today or
                // selected marker.
                let num_color = if is_today {
                    ACCENT
                } else if is_selected {
                    TEXT
                } else if !in_month {
                    TEXT_FAINT
                } else {
                    TEXT_MUTED
                };
                let mark_color = if has_daily {
                    TEXT_FAINT
                } else {
                    Color::TRANSPARENT
                };
                let bg = if is_selected {
                    SURFACE_HOVER
                } else {
                    Color::TRANSPARENT
                };
                let click_state = grid_state.clone();
                let click_date = iso;
                let mut cell = div()
                    .w(CALENDAR_CELL_WIDTH)
                    .h(CALENDAR_CELL_HEIGHT)
                    .rounded(RADIUS_TILE)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(CALENDAR_CELL_GAP)
                    .bg(bg)
                    .cursor(CursorIcon::Pointer);
                if is_today {
                    cell = cell.border(1.0_f32).border_color(ACCENT);
                }
                // Hover only on non-selected days so hovering a selected day
                // does not replace its surface-hover selection with a
                // different background.
                if !is_selected {
                    cell = cell.hover(|style| style.bg(SURFACE_HOVER));
                }
                let cell = cell
                    .on_click(move |event| {
                        event.stop_propagation();
                        click_state.close_calendar();
                        click_state.open_daily_page(&click_date, LinkGesture::Current);
                    })
                    .child({
                        let mut number = text(date.day().to_string())
                            .font_family(sans())
                            .text_size(TYPE_SMALL)
                            .line_height(LineHeight::Relative(LINE_CALENDAR))
                            .text_color(num_color);
                        if is_today {
                            number = number.font_weight(FontWeight::SEMIBOLD);
                        }
                        number
                    })
                    .child(
                        div()
                            .size(CALENDAR_DOT_SIZE)
                            .rounded(RADIUS_DOT)
                            .bg(mark_color),
                    );
                row = row.child(cell);
            }
            grid = grid.child(row);
        }
        grid.into_view()
    });
    let panel_height = CALENDAR_PADDING * 2.0
        + CALENDAR_HEADER_HEIGHT
        + CALENDAR_WEEKDAY_HEIGHT
        + CALENDAR_PANEL_GAP * 2.0
        + weeks as f32 * CALENDAR_CELL_HEIGHT
        + weeks.saturating_sub(1) as f32 * CALENDAR_WEEK_GAP;
    let panel = div()
        .absolute()
        .left(20.0_f32)
        .bottom(62.0_f32)
        .w(CALENDAR_WIDTH)
        .h(panel_height)
        .flex()
        .flex_col()
        .gap(CALENDAR_PANEL_GAP)
        .p(CALENDAR_PADDING)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow_lg()
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(weekdays)
        .child(grid);
    let view = div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .bg(SCRIM)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            dismiss.close_calendar();
        })
        .on_key_down(move |event| calendar_handle_key(&key_state, event))
        .child(panel)
        .into_view();
    overlay.focus();
    view
}

fn palette_handle_key(state: &FolioState, event: &KeyboardEvent) {
    // The palette owns the keyboard while open; typing still reaches the
    // input because only handled keys call `prevent_default`.
    event.stop_propagation();
    // An active IME composition owns Escape, Enter and the navigation keys;
    // the palette must not close or execute an item mid-composition.
    if focused_editor_in_preedit() {
        return;
    }
    let primary = event.modifiers.primary();
    match &event.key {
        Key::Named(NamedKey::Escape) => {
            event.prevent_default();
            state.close_palette();
        }
        Key::Named(NamedKey::ArrowDown) => {
            event.prevent_default();
            let length = state.palette_items.get_untracked().len();
            if length > 0 {
                let index = (state.palette_selected.get_untracked() + 1).min(length - 1);
                state.palette_selected.set(index);
            }
        }
        Key::Named(NamedKey::ArrowUp) => {
            event.prevent_default();
            let length = state.palette_items.get_untracked().len();
            if length > 0 {
                let index = state.palette_selected.get_untracked().saturating_sub(1);
                state.palette_selected.set(index.min(length - 1));
            }
        }
        Key::Named(NamedKey::Enter) => {
            event.prevent_default();
            if primary {
                state.palette_execute_create();
            } else {
                state.palette_execute_selected();
            }
        }
        key if primary && key.is_char('d') => {
            event.prevent_default();
            state.palette_execute_today();
        }
        key if primary && key.is_char('t') => {
            event.prevent_default();
            state.close_palette();
            state.open_home();
        }
        // Keep focus inside the modal: the shell's built-in Tab navigation
        // must not move focus to the editor behind the palette.
        Key::Named(NamedKey::Tab) => {
            event.prevent_default();
        }
        _ => {}
    }
}

fn calendar_handle_key(state: &FolioState, event: &KeyboardEvent) {
    event.stop_propagation();
    match &event.key {
        Key::Named(NamedKey::Escape) => {
            event.prevent_default();
            state.close_calendar();
        }
        Key::Named(NamedKey::ArrowLeft) => {
            event.prevent_default();
            state.calendar_move_day(-1);
        }
        Key::Named(NamedKey::ArrowRight) => {
            event.prevent_default();
            state.calendar_move_day(1);
        }
        Key::Named(NamedKey::ArrowUp) => {
            event.prevent_default();
            state.calendar_move_day(-7);
        }
        Key::Named(NamedKey::ArrowDown) => {
            event.prevent_default();
            state.calendar_move_day(7);
        }
        Key::Named(NamedKey::PageUp) => {
            event.prevent_default();
            state.calendar_shift_month(-1);
        }
        Key::Named(NamedKey::PageDown) => {
            event.prevent_default();
            state.calendar_shift_month(1);
        }
        Key::Named(NamedKey::Enter) => {
            event.prevent_default();
            state.calendar_open_selected();
        }
        Key::Named(NamedKey::Tab) | Key::Named(NamedKey::Space) => {
            event.prevent_default();
        }
        _ => {}
    }
}

fn handle_key(state: &FolioState, event: &KeyboardEvent) {
    // An IME composition owns its keys: Escape, Enter and the shell shortcuts
    // must not cancel or steal the unfinished input. This covers every focused
    // edit/editor (body, embed, table cell, title, palette input).
    if focused_editor_in_preedit() {
        return;
    }
    // The palette and the calendar are modal: while either is open it owns the
    // keyboard and no shell shortcut fires behind it.
    let ctrl = event.modifiers.ctrl;
    let alt = event.modifiers.alt;
    let primary = event.modifiers.primary();
    if state.lightbox.get_untracked().is_some() {
        event.prevent_default();
        if event.key == Key::Named(NamedKey::Escape) {
            state.close_lightbox();
        }
        return;
    }
    if state.palette_open.get_untracked() {
        // If focus fell outside the modal, keys bring focus back to its input
        // instead of being swallowed by the root branch.
        if state.palette_input.get().is_some() {
            state.palette_input.focus();
        }
        if event.key == Key::Named(NamedKey::Tab)
            || event.key == Key::Named(NamedKey::Enter)
            || event.key == Key::Named(NamedKey::Space)
        {
            event.prevent_default();
        }
        if event.key == Key::Named(NamedKey::Escape) {
            event.prevent_default();
            state.close_palette();
        }
        return;
    }
    if state.calendar_open.get_untracked() {
        if state.calendar_overlay.get().is_some() {
            state.calendar_overlay.focus();
        }
        if event.key == Key::Named(NamedKey::Tab)
            || event.key == Key::Named(NamedKey::Enter)
            || event.key == Key::Named(NamedKey::Space)
        {
            event.prevent_default();
        }
        if event.key == Key::Named(NamedKey::Escape) {
            event.prevent_default();
            state.close_calendar();
        }
        return;
    }
    if state.chooser.get_untracked().is_some() {
        // Focus returns to the chooser overlay so its own handler takes over.
        if state.chooser_overlay.get().is_some() {
            state.chooser_overlay.focus();
        }
        if event.key == Key::Named(NamedKey::Tab)
            || event.key == Key::Named(NamedKey::Enter)
            || event.key == Key::Named(NamedKey::Space)
        {
            event.prevent_default();
        }
        if event.key == Key::Named(NamedKey::Escape) {
            event.prevent_default();
            state.chooser.set(None);
            state.chooser_always.set(false);
            state.focus_active_editor();
        }
        return;
    }
    if state.info_open.get_untracked() {
        event.prevent_default();
        if event.key == Key::Named(NamedKey::Escape) || (primary && event.key.is_char('i')) {
            state.close_info();
        }
        return;
    }
    if state.delete_open.get_untracked() {
        event.prevent_default();
        if event.key == Key::Named(NamedKey::Escape) {
            state.close_delete();
        }
        return;
    }
    if state.status_open.get_untracked() && event.key == Key::Named(NamedKey::Escape) {
        event.prevent_default();
        state.close_status();
        return;
    }
    if !primary
        && !event.modifiers.alt
        && !focused_text_input()
        && let Key::Character(text) = &event.key
        && (text == "j" || text == "k")
    {
        event.prevent_default();
        let delta = if text == "j" {
            KEY_SCROLL_STEP
        } else {
            -KEY_SCROLL_STEP
        };
        state.scroll_active_by(delta);
        return;
    }
    if state.find_open.get_untracked() && event.key == Key::Named(NamedKey::Escape) {
        event.prevent_default();
        state.close_find();
        return;
    }
    if primary && event.key.is_char('f') {
        event.prevent_default();
        state.open_find(false);
        return;
    }
    if primary && event.key.is_char('h') {
        event.prevent_default();
        state.open_find(true);
        return;
    }
    if primary && event.key.is_char('k') {
        event.prevent_default();
        state.open_palette();
    } else if primary && event.modifiers.shift && event.key.is_char('o') {
        event.prevent_default();
        state.open_palette_headings();
    } else if primary && event.key.is_char('d') {
        event.prevent_default();
        state.refresh_today();
        let date = iso_date(state.today.get_untracked());
        state.open_daily_page(&date, LinkGesture::Current);
    } else if primary && event.key.is_char('i') {
        event.prevent_default();
        state.toggle_info();
    } else if ctrl && event.key.is_char('w') {
        event.prevent_default();
        state.close_tab(state.active_index());
    } else if ctrl
        && (event.key == Key::Named(NamedKey::Tab)
            || event.key == Key::Named(NamedKey::PageDown)
            || event.key == Key::Named(NamedKey::PageUp))
    {
        event.prevent_default();
        let length = state.tabs.get_untracked().len();
        if length > 1 {
            let current = state.active_index();
            let reverse = event.modifiers.shift || event.key == Key::Named(NamedKey::PageUp);
            let next = if reverse {
                (current + length - 1) % length
            } else {
                (current + 1) % length
            };
            state.switch_tab(next);
        }
    } else if ctrl
        && !alt
        && let Some(number) = shortcut_digit(&event.key)
    {
        event.prevent_default();
        state.switch_to_numbered_tab(number);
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
    } else if ctrl && event.modifiers.shift && event.key.is_char('t') {
        event.prevent_default();
        state.reopen_closed_tab();
    } else if ctrl && event.key.is_char('t') {
        event.prevent_default();
        state.open_home();
    } else if ctrl && event.key.is_char('r') {
        event.prevent_default();
        state.refresh_summaries();
    }
}

/// The 1-9 digit of a keyboard shortcut, if the key is one.
fn shortcut_digit(key: &Key) -> Option<usize> {
    let Key::Character(text) = key else {
        return None;
    };
    let digit = text.as_bytes().first().copied()?.checked_sub(b'0')? as usize;
    ((1..=9).contains(&digit) && text.len() == 1).then_some(digit)
}

/// Whether the keyboard belongs to a text input or editor right now, so
/// single-letter shortcuts such as `j`/`k` must leave them to typing.
fn focused_text_input() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        document
            .state
            .focused
            .and_then(|id| document.nodes.get(id))
            .is_some_and(|node| node.is_edit() || node.is_editor())
    })
}

/// Whether the focused node is an edit/editor with an active IME composition.
/// Inspecting the focused node itself covers the main body, embeds, table
/// cells, the title field and the palette input alike.
fn focused_editor_in_preedit() -> bool {
    anti_webui::core::tree::with_doc(|document| {
        let Some(node) = document.state.focused.and_then(|id| document.nodes.get(id)) else {
            return false;
        };
        match &node.kind {
            anti_webui::core::tree::NodeKind::Edit(edit) => edit.preedit.is_some(),
            anti_webui::core::tree::NodeKind::Editor(editor) => editor.preedit.is_some(),
            _ => false,
        }
    })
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
    type EditorProbe = (Rc<RefCell<Vec<(String, String)>>>, Rc<Cell<bool>>);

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
        deletes: RefCell<Vec<(String, u64)>>,
        save_attempts: Cell<usize>,
        workspace_calls: Cell<usize>,
        search_calls: RefCell<Vec<String>>,
        provider_calls: RefCell<Vec<(String, String, String)>>,
        provider_results: RefCell<BTreeMap<String, ProviderCallResult>>,
        provider_failure: RefCell<Option<ProviderCallError>>,
        attachments: RefCell<BTreeMap<String, Vec<u8>>>,
        attachment_puts: RefCell<Vec<(String, String, Vec<u8>)>>,
        attachment_gets: Cell<usize>,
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
        /// Omit the conflict field list from that receipt.
        conflicts_omitted: Cell<bool>,
        /// Model a server that answers a missing save target with 404 instead
        /// of the local store's 409 deletion conflict.
        save_missing_as_not_found: Cell<bool>,
        /// Runs while save_plan is inside the "network" call, to model local
        /// input arriving before the receipt returns.
        during_save: RefCell<Option<Box<dyn FnOnce()>>>,
        subscription_checkpoints: RefCell<BTreeMap<String, SubscriptionCheckpoint>>,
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
                rev: 1,
                created: String::new(),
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
                    rev: 1,
                    created: String::new(),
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
                deletes: RefCell::new(Vec::new()),
                save_attempts: Cell::new(0),
                workspace_calls: Cell::new(0),
                search_calls: RefCell::new(Vec::new()),
                provider_calls: RefCell::new(Vec::new()),
                provider_results: RefCell::new(BTreeMap::new()),
                provider_failure: RefCell::new(None),
                attachments: RefCell::new(BTreeMap::new()),
                attachment_puts: RefCell::new(Vec::new()),
                attachment_gets: Cell::new(0),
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
                conflicts_omitted: Cell::new(false),
                save_missing_as_not_found: Cell::new(false),
                during_save: RefCell::new(None),
                subscription_checkpoints: RefCell::new(BTreeMap::new()),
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
            self.provider_results.borrow_mut().insert(
                provider.to_owned(),
                ProviderCallResult {
                    display: display.to_owned(),
                    media_type: media_type.to_owned(),
                    data: json!(null),
                    partial,
                },
            );
        }

        fn fail_provider(&self, error: ProviderCallError) {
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
                rev: 1,
                created: String::new(),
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
                if let Some(workspace) = workspaces.get_mut(&content.id) {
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
                if let Some(workspace) = workspaces.get_mut(&content.id) {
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
                return Err(
                    self.conflict_error(&plan.operations[0].id, &self.conflict_fields.borrow())
                );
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
                            vec![json!({"type": "body"})]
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
                rev: 1,
                created: String::new(),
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

        fn provider_call(
            &self,
            provider: &str,
            id: &str,
            args: &str,
        ) -> Result<ProviderCallResult, ProviderCallError> {
            self.provider_calls.borrow_mut().push((
                provider.to_owned(),
                id.to_owned(),
                args.to_owned(),
            ));
            if let Some(error) = self.provider_failure.borrow().clone() {
                return Err(error);
            }
            Ok(self
                .provider_results
                .borrow()
                .get(provider)
                .cloned()
                .unwrap_or_default())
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
        shortcut_with(ui, ch, Modifiers::PRIMARY);
    }

    fn shortcut_with(ui: &mut Ui, ch: &str, modifiers: Modifiers) {
        let key = Key::Character(ch.to_owned());
        for pressed in [true, false] {
            ui.handle_event(WindowEvent::Key(KeyEvent {
                key: key.clone(),
                text: None,
                modifiers,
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
        let long_title = "0123456789abcdef".repeat(4);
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
                if rect.width == 220 && rect.height == 176 {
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
        let code = find_text_node("2026-11-16 * 買い物").expect("the code preview is drawn");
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
            workspaces.get_mut("p1").expect("p1").info.attributes =
                vec![crate::source::Attribute {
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
            !text.contains("プロパティ"),
            "the section is omitted without user.* properties: {text}"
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
    fn missing_body_links_appear_as_cards_and_create_on_click() {
        let source = FakeSource::new(&[("p1", "One", "[[新しい項目]]")]);
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        let text = visible_text();
        assert!(text.contains("新しい項目"), "{text}");
        assert!(
            text.contains("未作成"),
            "the missing link card is marked quietly: {text}"
        );
        click_text_action(&mut ui, "未作成");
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
    fn home_defaults_to_frecency_sorts_and_shows_icon_tooltips() {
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
            vec!["Alpha", "Gamma", "Beta"],
            "the default home order is frecency"
        );
        assert!(
            !text.contains("よく開く順") && !text.contains("リンクが多い順"),
            "tooltips stay hidden until hovered: {text}"
        );

        let sort_icon = find_text_node(&icons::SORT.ch.to_string()).expect("sort icon");
        hover_node(&mut ui, sort_icon);
        assert!(
            visible_text().contains("よく開く順"),
            "the sort icon explains itself on hover"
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
        with_doc(|document| {
            assert_eq!(document.nodes[selected].computed.background, SURFACE_RAISED)
        });
        let other = click_icon_button_node(&icons::SORT.ch.to_string());
        with_doc(|document| assert_ne!(document.nodes[other].computed.background, SURFACE_RAISED));
    }

    #[test]
    fn home_limits_rendered_cards_and_loads_more_on_demand() {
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
        shortcut(&mut ui, "t");
        state.close_tab_by_id("p0");
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1280, 5000),
            scale: Scale::ONE,
        });
        ui.update();

        let text = visible_text();
        assert!(text.contains("Page 000"), "the first page is drawn");
        assert!(text.contains("Page 059"), "the first batch is drawn");
        assert!(
            !text.contains("Page 060"),
            "cards past the first batch are not built"
        );
        click_text_action(&mut ui, "さらに表示");
        ui.update();
        let text = visible_text();
        assert!(text.contains("Page 060"));
        assert!(text.contains("Page 119"));
        assert!(!text.contains("Page 120"));
        click_text_action(&mut ui, "さらに表示");
        ui.update();
        let text = visible_text();
        assert!(text.contains("Page 129"));
        assert!(
            !text.contains("さらに表示"),
            "the load-more action disappears at the end"
        );
    }

    #[test]
    fn home_palette_and_link_cards_show_formatted_excerpts() {
        let target_id = "a1".repeat(32);
        let raw_body =
            format!("- [[id:{target_id}]] [表示](https://example.com) **強調** 箇条書き\n");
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
        let rows = link_rows(&links, "", &summaries, &titles, "One");
        assert!(
            rows.top.iter().any(|card| card.id == "p2"),
            "a direct link stays in the top row even when it anchors a 2-hop row"
        );
        assert_eq!(rows.rows[0].anchor.id, "via");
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
        assert_eq!(
            source.provider_calls.borrow().as_slice(),
            &[(
                "wiki/transclude".to_owned(),
                "p1".to_owned(),
                "depth: 3".to_owned()
            )]
        );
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
        source.fail_provider(ProviderCallError::Unavailable("offline".to_owned()));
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
            "# 新規\n\n"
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
        let active = state.active_id_untracked().expect("active page");
        assert_eq!(
            state.tabs.get_untracked()[state.active_index()].title,
            "設定"
        );
        assert!(source.summaries.borrow().iter().any(|s| s.title == "設定"));
        assert!(
            source
                .frecency
                .borrow()
                .iter()
                .any(|entry| entry.id == active && entry.count == 1)
        );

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
            items.iter().any(
                |item| matches!(&item.action, PaletteAction::Page { title, .. } if title == "設定")
            ),
            "the exact page is listed as well"
        );
        assert!(
            items
                .iter()
                .all(|item| !matches!(item.action, PaletteAction::Create { .. })),
            "an existing exact page suppresses only the create row"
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
        source.seed_page(
            "set1",
            "設定",
            "",
            &["wiki", "folio-settings"],
            &[("user", "daily-template", "tpl1")],
        );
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
        source.seed_page(
            "set1",
            "設定",
            "",
            &["wiki", "folio-settings"],
            &[("user", "daily-template", "missing")],
        );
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
        invalid_source.seed_page(
            "set2",
            "設定",
            "",
            &["wiki", "folio-settings"],
            &[("user", "daily-template", "tpl-bad")],
        );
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
        let EmbedState::Collection(collection) = &embeds.get(&key).expect("query cache").state
        else {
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
        source.seed_page(
            "set1",
            "設定",
            "",
            &["wiki", "folio-settings"],
            &[("user", "daily-template", "tpl1")],
        );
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
        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks()]\n")]);
        source.set_provider_result("wiki/backlinks", "# Links\n\n- [[Two]]", "text/markdown");
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());

        assert_eq!(
            source.provider_calls.borrow().as_slice(),
            &[("wiki/backlinks".to_owned(), "p1".to_owned(), String::new())],
            "the page's ContentId and raw args are passed to the provider"
        );
        let text = visible_text();
        assert!(text.contains("# Links"), "{text}");
        assert!(text.contains("- [[Two]]"), "{text}");
        assert!(
            text.contains("wiki"),
            "the provider name is on the cap: {text}"
        );
        assert!(
            text.contains("backlinks"),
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
        source.fail_provider(ProviderCallError::Failed {
            code: Some(-32602),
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
        assert!(text.contains("-32602"), "the error code is shown: {text}");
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

        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks()]\n")]);
        source.fail_provider(ProviderCallError::Unavailable("not connected".to_owned()));
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        let text = visible_text();
        assert!(text.contains("未接続"), "{text}");
        assert!(text.contains("wiki"), "{text}");
        assert!(text.contains("backlinks"), "{text}");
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
        let text = visible_text();
        assert!(text.contains("new outline"), "{text}");
        assert!(!text.contains("old outline"), "{text}");
    }

    #[test]
    fn editing_the_host_body_waits_for_the_save_to_re_run_its_interpreter_and_cache_keys_include_args()
     {
        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks(a: 1)]\n")]);
        source.set_provider_result("wiki/backlinks", "result", "text/plain");
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        assert_eq!(
            source.provider_calls.borrow().as_slice(),
            &[(
                "wiki/backlinks".to_owned(),
                "p1".to_owned(),
                "a: 1".to_owned()
            )]
        );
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
        assert_eq!(source.provider_calls.borrow()[1].2, "a: 1");

        let first = EmbedRef::Interpreter {
            provider: "wiki/backlinks".to_owned(),
            args: "a: 1".to_owned(),
        };
        let second = EmbedRef::Interpreter {
            provider: "wiki/backlinks".to_owned(),
            args: "a: 2".to_owned(),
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
    fn interpreter_display_media_types_are_rendered_without_extra_chrome() {
        let source = FakeSource::new(&[(
            "p1",
            "One",
            "intro\n\n![demo/plain()]\n\n![demo/json()]\n\n![demo/blob()]\n",
        )]);
        source.set_provider_result("demo/plain", "plain text", "text/plain");
        source.set_provider_result("demo/json", "{\"a\":1}", "application/json");
        source.set_provider_result("demo/blob", "binary-ish", "application/x-demo");
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        let text = visible_text();
        assert!(text.contains("plain text"), "{text}");
        assert!(text.contains("{\"a\":1}"), "{text}");
        assert!(text.contains("binary-ish"), "{text}");
        assert!(
            text.contains("application/x-demo"),
            "an unknown media type is shown with its type name: {text}"
        );
        assert!(
            !text.contains("text/plain"),
            "no media type for plain: {text}"
        );
        assert!(
            !text.contains("application/json"),
            "no media type for json: {text}"
        );
        ui.update();
    }

    #[test]
    fn an_interpreter_re_resolves_when_another_page_changes_or_is_removed() {
        let source = FakeSource::new(&[
            ("p1", "One", "intro\n\n![wiki/backlinks()]\n"),
            ("p2", "Two", "other page"),
        ]);
        source.set_provider_result("wiki/backlinks", "first", "text/plain");
        let state = FolioState::new(source.clone(), true);
        let mut ui = mount(state.clone());
        assert!(visible_text().contains("first"), "{}", visible_text());
        assert_eq!(source.provider_calls.borrow().len(), 1);

        source.set_provider_result("wiki/backlinks", "second", "text/plain");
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

        source.set_provider_result("wiki/backlinks", "third", "text/plain");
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
        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks()]\n")]);
        source.set_provider_result_with_partial(
            "wiki/backlinks",
            "partial result",
            "text/plain",
            true,
        );
        let state = FolioState::new(source.clone(), true);
        let _ui = mount(state.clone());
        let text = visible_text();
        assert!(text.contains("partial result"), "{text}");
        assert!(text.contains("一部"), "a partial answer is marked: {text}");

        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks()]\n")]);
        source.set_provider_result("wiki/backlinks", "complete", "text/plain");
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
        let source = FakeSource::new(&[("p1", "One", "intro\n\n![wiki/backlinks()]\n")]);
        source.set_provider_result("wiki/backlinks", "# Links\n\n- [[Two]]", "text/markdown");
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
        let code_text_rect =
            with_doc(|document| document.window_rect(code_text).expect("laid out"));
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
        let code_text_rect =
            with_doc(|document| document.window_rect(code_text).expect("laid out"));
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
                    "height" => attribute.value = json!(1250),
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
        let column_left =
            with_doc(|document| document.window_rect(intro).expect("intro laid out").x);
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
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1280, 900),
            scale: Scale(120),
        });
        ui.update();
        let intro = find_text("intro");
        let column_left =
            with_doc(|document| document.window_rect(intro).expect("intro laid out").x);
        let image = find_image_node().expect("the narrow image is drawn");
        let rect = with_doc(|document| document.window_rect(image).expect("image laid out"));
        assert_eq!(
            rect.x, column_left,
            "an image that fits stays in the column"
        );
        assert_eq!(rect.width, 800, "an image that fits keeps the column width");
        ui.update();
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
    fn closed_tab_history_is_capped() {
        let source = FakeSource::new(&[("p1", "One", "one")]);
        let state = FolioState::new(source, true);
        for index in 0..MAX_CLOSED_TABS + 5 {
            state.push_closed_tab(ClosedTab {
                id: format!("p{index}"),
                title: format!("Page {index}"),
                kind: "page".to_owned(),
                window_id: None,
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
        assert_eq!(minute_label(0), None);
        assert_eq!(minute_label(202611221431), None);
        let formatted = minute_label(1_766_000_000_000_000).expect("formatted");
        assert_eq!(formatted.len(), 16, "{formatted}");
        assert_eq!(&formatted[4..5], "-");
        assert_eq!(&formatted[10..11], " ");
        assert_eq!(&formatted[13..14], ":");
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
        assert!(state.write_log.borrow().is_own_version(
            &identity,
            "p1",
            &update_id,
            Some(&update_id),
        ));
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        let state =
            FolioState::new_with_subscription_runner(source.clone(), true, sub_runner.clone());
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
        assert!(state.find_open.get_untracked());
        assert_eq!(focused_node(), state.find_query_input.get());
        let bar = visible_text();
        assert!(bar.contains("1件置換"), "{bar}");
        assert!(bar.contains("一括置換"), "{bar}");
        assert!(bar.contains("Aa"), "{bar}");
        assert!(bar.contains(".*"), "{bar}");

        type_text(&mut ui, "alpha");
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 3);
        assert_eq!(state.find_index.get_untracked(), 0);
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
        assert_eq!(state.find_index.get_untracked(), 1);
        assert!(visible_text().contains("2/3"));
        press_named(&mut ui, NamedKey::ArrowDown, Modifiers::default());
        assert_eq!(state.find_index.get_untracked(), 2);
        press_named(&mut ui, NamedKey::ArrowUp, Modifiers::default());
        assert_eq!(state.find_index.get_untracked(), 1);
        press_named(
            &mut ui,
            NamedKey::Enter,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        assert_eq!(state.find_index.get_untracked(), 0);

        press_named(&mut ui, NamedKey::Escape, Modifiers::default());
        assert!(!state.find_open.get_untracked());
        assert_eq!(focused_node(), buffer.host.get());
    }

    #[test]
    fn find_toggles_handle_case_regex_and_invalid_patterns_safely() {
        let source = FakeSource::new(&[("p1", "One", "Foo foo FOO a1 b22 c333")]);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        shortcut(&mut ui, "f");
        ui.update();
        type_text(&mut ui, "foo");
        assert_eq!(state.find_matches.get_untracked().len(), 3);

        click_text_action(&mut ui, "Aa");
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 1);
        click_text_action(&mut ui, "Aa");
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 3);

        state.set_find_query(r"\d+".to_owned());
        ui.update();
        click_text_action(&mut ui, ".*");
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 3);
        assert_eq!(state.find_error.get_untracked(), None);

        state.set_find_query("(".to_owned());
        ui.update();
        assert!(
            state.find_error.get_untracked().is_some(),
            "an invalid regex is shown as an error"
        );
        assert!(state.find_matches.get_untracked().is_empty());
        assert!(
            visible_text().contains("unclosed"),
            "the error text is displayed safely: {}",
            visible_text()
        );

        press_named(&mut ui, NamedKey::Escape, Modifiers::default());
        assert!(!state.find_open.get_untracked());
    }

    #[test]
    fn find_replace_one_and_all_are_one_undo_step_each() {
        let source = FakeSource::new(&[("p1", "One", "foo bar foo baz foo")]);
        let state = FolioState::new(source, true);
        let mut ui = mount(state.clone());
        let buffer = buffer_of(&state, "p1");
        shortcut(&mut ui, "h");
        ui.update();
        assert!(state.find_open.get_untracked());
        assert_eq!(focused_node(), state.find_replace_input.get());
        state.set_find_query("foo".to_owned());
        state.set_find_replace("X".to_owned());
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 3);

        click_text_action(&mut ui, "1件置換");
        ui.update();
        assert_eq!(buffer.text.get_untracked(), "X bar foo baz foo");
        assert_eq!(state.find_matches.get_untracked().len(), 2);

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
        state.set_find_query("target".to_owned());
        ui.update();
        ui.update();
        assert_eq!(state.find_matches.get_untracked().len(), 1);
        let scroll = state.view_for_id("p1").expect("view").1.scroll;
        assert!(
            scroll.scroll_offset().y > 0.0,
            "the page follows the active match near the end: {}",
            scroll.scroll_offset().y
        );
    }
}
