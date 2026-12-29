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
    AttachmentContent, CollectionContent, CollectionItem, CompletionBinding, CompletionUi,
    EditorOptions, EmbedContent, EmbedEdit, EmbedRef, EmbedResolver, EmbedState, FindHighlights,
    LinkActivation, LinkClick, LinkGesture, LinkOpener, TitleSet, completion_popup_view,
    contain_size, editor_view, embed_cache_key, embed_has_fragment, embeds_in, hash_of,
    intrinsic_embed_state, title_set,
};
use crate::folio_cards::{
    LinkRows, PageCard, TwoHopRow, card_grid_with_gesture, column_count, dedupe_links,
    encode_card_excerpt, grid_width, link_region,
};
use crate::folio_theme::*;
use crate::save_worker::{SaveEvent, SaveRunner};
use crate::source::{
    AttachmentFailure, Attribute, ConflictField, attribute as source_attribute, attribute_string,
    excerpt_of,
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
    LinkCompletionCandidate, LinkResolver, PageRef, SearchOptions, compare_same_title_candidates,
    daily_date_for_time, daily_start_hour, find_matches as find_page_matches, is_visible_property,
    replace_all as replace_page_all, replacement_for as replace_page_match,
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
/// The in-page find bar shows one short message for an invalid regular
/// expression instead of the regex engine's multi-line diagnostic.
const FIND_REGEX_ERROR: &str = "正規表現が正しくありません";
/// The in-page find bar's full width at ordinary window sizes; narrower
/// windows keep a 20px gutter on each side instead.
const FIND_BAR_WIDTH: f32 = 460.0;
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// Result of probing the system clipboard for an image at `Ctrl+V`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipboardImage {
    /// The clipboard holds no image type (or no clipboard tool is available);
    /// the normal text paste proceeds.
    None,
    Image {
        name: String,
        media_type: String,
        bytes: Vec<u8>,
    },
    /// An image type was found but its bytes could not be read.
    Error(String),
}

type ClipboardImageReader = Box<dyn Fn() -> ClipboardImage>;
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
pub(crate) enum HomeSort {
    /// Recent write: the server's newest-first list order.
    Updated,
    Frecency,
    Linked,
    Orphan,
}

impl HomeSort {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Frecency => "frecency",
            Self::Linked => "linked",
            Self::Orphan => "orphan",
        }
    }
}

fn home_sort_from_value(value: Option<&str>) -> HomeSort {
    match value.map(str::trim) {
        Some("frecency") => HomeSort::Frecency,
        Some("linked") => HomeSort::Linked,
        Some("orphan") => HomeSort::Orphan,
        _ => HomeSort::Updated,
    }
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

#[cfg(test)]
type TodayClock = Rc<dyn Fn() -> Date>;
/// The local wall clock the daily date is derived from. Tests inject it so the
/// start-hour boundary can be exercised at an exact minute.
type NowClock = Rc<dyn Fn() -> OffsetDateTime>;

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
    /// A title commit deferred until this Content's in-flight body write and
    /// basis refresh finish. Keeping it here serializes title and body writes
    /// against one revision instead of racing them into a self-conflict.
    pending_title: RefCell<Option<PendingTitle>>,
    /// Set while `update_meta` for the title is in flight. A title change that
    /// arrives during that call joins the same pending queue instead of using
    /// the revision the response is about to return.
    title_in_flight: Cell<bool>,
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
            pending_title: RefCell::new(None),
            title_in_flight: Cell::new(false),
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
        /// The body-search query when this row came from a body hit rather
        /// than a title match; the opened page jumps to its first match.
        search: Option<String>,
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
    /// Opens a fresh independent window over the shared core.
    NewWindow,
    /// Moves the active tab into a fresh window.
    DetachTab,
    /// Opens the built-in keyboard cheat sheet.
    Shortcuts,
    Heading {
        line: usize,
        level: usize,
    },
}

/// How the palette opens its highlighted item. Kept separate from
/// [`LinkGesture`] because some palette modes keep the palette open for
/// consecutive opens while link clicks always close it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteOpenMode {
    Current,
    /// A background tab in this window (row Ctrl+click); closes the palette.
    BackgroundClose,
    /// A background tab in this window; keeps the palette open for the next
    /// consecutive open.
    BackgroundKeep,
    /// A foreground tab in this window.
    NewTab,
    /// A new foreground window.
    NewWindow,
    /// Sends a background tab to the MRU other window, or opens a new window
    /// when no other window exists.
    SendToWindow,
}

impl PaletteOpenMode {
    fn link_gesture(self) -> LinkGesture {
        match self {
            Self::Current => LinkGesture::Current,
            Self::BackgroundClose => LinkGesture::Background,
            Self::BackgroundKeep => LinkGesture::BackgroundNew,
            Self::NewTab => LinkGesture::NewTab,
            Self::NewWindow => LinkGesture::NewWindow,
            Self::SendToWindow => LinkGesture::SendToWindow,
        }
    }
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

/// The query that reveals the built-in shortcut cheat sheet command.
fn is_shortcuts_query(query: &str) -> bool {
    matches!(
        query.trim().to_ascii_lowercase().as_str(),
        "ショートカット" | "ショートカット一覧" | "shortcut" | "shortcuts" | "キー" | "keys"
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

/// Palette command triggers for the new-window routes. A bare window query
/// shows both; a "new window" phrase shows opening one and a "detach tab"
/// phrase shows moving the current tab.
fn window_command_queries(query: &str) -> (bool, bool) {
    let query = query.trim().to_ascii_lowercase();
    if !(query.contains("ウィンドウ") || query.contains("window") || query.contains("窓")) {
        return (false, false);
    }
    let detach = ["別", "現在", "タブ", "切り出", "detach", "move", "tab"]
        .iter()
        .any(|word| query.contains(word));
    let open_new = ["新", "new", "開", "open", "add"]
        .iter()
        .any(|word| query.contains(word));
    match (open_new, detach) {
        (true, false) => (true, false),
        (false, true) => (false, true),
        (false, false) => (true, true),
        (true, true) => (true, true),
    }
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
#[derive(Clone, Debug, PartialEq)]
struct ClosedTab {
    id: String,
    title: String,
    kind: String,
    /// The window it was closed in, so Ctrl+Shift+T reopens it there.
    window_id: Option<u64>,
    /// The tab's back/forward history and current position. Restoring the
    /// closed tab keeps Alt+Left/Alt+Right working through the original pages.
    history: Vec<String>,
    history_scroll: Vec<f32>,
    history_index: usize,
}

impl ClosedTab {
    /// The history triple with the closed tab itself as the minimum entry.
    /// Older sessions and hand-built test entries carry no history.
    fn history_restore(&self) -> (Vec<String>, Vec<f32>, usize) {
        if self.history.is_empty() {
            return (vec![self.id.clone()], vec![0.0], 0);
        }
        let index = self.history_index.min(self.history.len().saturating_sub(1));
        let mut scroll = self.history_scroll.clone();
        scroll.resize(self.history.len(), 0.0);
        (self.history.clone(), scroll, index)
    }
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
    clock: NowClock,
    /// Closed-tab history shared by every window (`Ctrl+Shift+T`).
    closed_tabs: Signal<Vec<ClosedTab>>,
    /// The tabs signals of every open window, used to decide whether a buffer
    /// is still reachable (and therefore whether its `ViewState` can be freed).
    windows: RefCell<Vec<WindowRegistry>>,
    /// Window ids in most-recently-focused-first order. Used by the smart
    /// "send to another window" operations (MRU 2nd, else any other window).
    window_focus_order: RefCell<Vec<u64>>,
    /// Heading fragments waiting for a background tab's view to become active,
    /// keyed by `(window id, view id)`.
    pending_fragments: RefCell<BTreeMap<(u64, String), String>>,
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
        self.window_focus_order
            .borrow_mut()
            .retain(|other| *other != id);
        self.pending_fragments
            .borrow_mut()
            .retain(|(window_id, _), _| *window_id != id);
    }

    /// Records that `id` just received keyboard focus, moving it to the front
    /// of the MRU list.
    fn note_window_focus(&self, id: u64) {
        let mut order = self.window_focus_order.borrow_mut();
        order.retain(|other| *other != id);
        order.insert(0, id);
    }

    /// The window a smart "send to another window" targets: the most recently
    /// focused window other than `current`, falling back to any other open
    /// window when no focus history is available.
    fn other_window(&self, current: u64) -> Option<u64> {
        let windows = self.windows.borrow();
        let open = |id: u64| windows.iter().any(|window| window.id == id);
        let order = self.window_focus_order.borrow();
        if let Some(id) = order.iter().copied().find(|id| *id != current && open(*id)) {
            return Some(id);
        }
        windows
            .iter()
            .map(|window| window.id)
            .rev()
            .find(|id| *id != current)
    }

    fn set_pending_fragment_for_view(&self, window_id: u64, view_id: &str, fragment: &str) {
        self.pending_fragments
            .borrow_mut()
            .insert((window_id, view_id.to_owned()), fragment.to_owned());
    }

    fn take_pending_fragment_for_view(&self, window_id: u64, view_id: &str) -> Option<String> {
        self.pending_fragments
            .borrow_mut()
            .remove(&(window_id, view_id.to_owned()))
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

/// Which surface last had keyboard focus while the find bar was open. A
/// control click blurs the input before its click handler runs, so the bar
/// remembers the intended target and restores it explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FindFocus {
    Query,
    Replace,
    Editor,
}

/// The caret and page scroll from just before `Ctrl+F` opened the bar. When
/// the query matches nothing, closing the bar restores this instead of leaving
/// the caret at the last transient match (or at the file start).
#[derive(Clone)]
struct FindOrigin {
    id: String,
    selection: Option<(usize, usize)>,
    scroll: (f32, f32),
}

/// All in-page find/replace state. The match list lives only in
/// `highlights`; counts and stepping read it from there instead of keeping a
/// second copy in sync.
#[derive(Clone)]
struct FindState {
    open: Signal<bool>,
    query: Signal<String>,
    query_input: NodeRef,
    replace: Signal<String>,
    replace_input: NodeRef,
    /// Which input the next open focuses (`Ctrl+F` vs `Ctrl+H`).
    focus_replace: Signal<bool>,
    /// The surface a control click should return focus to.
    focus_target: Signal<FindFocus>,
    case_sensitive: Signal<bool>,
    regex: Signal<bool>,
    index: Signal<usize>,
    error: Signal<Option<String>>,
    /// Every match and the active one, in body bytes.
    highlights: Signal<FindHighlights>,
    /// The tab this bar was opened for. A different active tab hides it.
    tab: Rc<RefCell<Option<String>>>,
    /// Where the editor was before the bar opened, restored when no match is
    /// active on close.
    origin: Rc<RefCell<Option<FindOrigin>>>,
}

impl FindState {
    fn new() -> Self {
        Self {
            open: signal(false),
            query: signal(String::new()),
            query_input: node_ref(),
            replace: signal(String::new()),
            replace_input: node_ref(),
            focus_replace: signal(false),
            focus_target: signal(FindFocus::Query),
            case_sensitive: signal(false),
            regex: signal(false),
            index: signal(0),
            error: signal(None),
            highlights: signal(FindHighlights::default()),
            tab: Rc::new(RefCell::new(None)),
            origin: Rc::new(RefCell::new(None)),
        }
    }
}

/// The right-click menu anchored at a tab.
#[derive(Clone, Debug, PartialEq)]
struct TabMenu {
    view_id: String,
    x: f32,
    y: f32,
}

/// The body link's right-click menu anchored at the pointer.
#[derive(Clone, Debug, PartialEq)]
struct LinkMenu {
    activation: LinkActivation,
    x: f32,
    y: f32,
}

/// The quiet inline prompt shown right of the title after a rename when
/// other pages still reference the old title as text. `更新` rewrites and
/// saves those pages; the prompt closes itself on any other interaction.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RenamePrompt {
    source_id: String,
    old_title: String,
    new_title: String,
    pages: Vec<String>,
}

#[derive(Clone)]
struct RenamePending {
    prompt: RenamePrompt,
    remaining: Vec<(String, bool)>,
    failed: usize,
}

/// A title edit waiting for the Content's body write to settle. The title
/// metadata is checked against the same revision the body save returns, so an
/// in-flight body plan must not be raced by `update_meta`.
#[derive(Clone)]
struct PendingTitle {
    title: String,
    /// Old body before the first heading rewrite in this rename chain. A
    /// failed heading save restores it before reporting the failure.
    heading_old_body: Option<String>,
    /// The title the body's leading `# <title>` heading currently shows, when
    /// this chain has rewritten it. A newer queued title rewrites it again.
    heading_title: Option<String>,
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
    /// `Ctrl+?`: the built-in shortcut cheat sheet is open and owns the keyboard.
    shortcuts_open: Signal<bool>,
    shortcuts_overlay: NodeRef,
    /// `user.*` inline property editing in the inspector.
    property_edit_key: Signal<Option<String>>,
    property_edit_draft: Signal<String>,
    property_edit_input: NodeRef,
    property_new_key: Signal<String>,
    property_new_value: Signal<String>,
    property_new_key_input: NodeRef,
    property_new_value_input: NodeRef,
    property_error: Signal<Option<String>>,
    /// `Ctrl+K` → 「設定」 modal (design.md §4.3). Shared like `find` so state
    /// clones stay small.
    pub(crate) settings: Rc<crate::folio_settings::SettingsUi>,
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
    /// Each rendered palette row, so keyboard navigation can scroll the
    /// selected row into view.
    palette_rows: Rc<RefCell<BTreeMap<usize, NodeRef>>>,
    /// The inline prompt after a rename offering to update other pages that
    /// still reference the old title as text.
    rename_prompt: Signal<Option<RenamePrompt>>,
    /// A short failure notice keyed by the renamed page id.
    rename_notice: Signal<Option<(String, String)>>,
    /// While the backlink update is running: disables the prompt's button and
    /// switches its label to `更新中…`.
    rename_updating: Signal<bool>,
    /// A quiet transient status line after the backlink update finishes.
    rename_toast: Signal<Option<String>>,
    /// Pages whose backlink rewrite is still waiting for its save to settle.
    rename_pending: Rc<RefCell<Option<RenamePending>>>,
    /// The tab right-click menu, anchored at the pointer's window position.
    tab_menu: Signal<Option<TabMenu>>,
    /// The body link's right-click menu, anchored at the pointer.
    link_menu: Signal<Option<LinkMenu>>,
    /// Invalidates an earlier debounced palette search.
    palette_search_token: Rc<Cell<u64>>,
    /// The calendar overlay under the date display.
    calendar_open: Signal<bool>,
    calendar_month: Signal<Date>,
    calendar_selected: Signal<Date>,
    calendar_overlay: NodeRef,
    /// The attachment shown in the full-screen viewer, if any.
    lightbox: Signal<Option<LightboxImage>>,
    /// Fetched original bytes for card thumbnails, keyed by attachment id.
    thumbnail_cache: RefCell<BTreeMap<String, Option<Arc<[u8]>>>>,
    top_hover: Signal<bool>,
    hover_generation: Rc<Cell<u64>>,
    status_dot: NodeRef,
    /// The top-right connection status popover is open. It is a non-modal
    /// disclosure: click, outside click and Esc close it without stopping the
    /// page behind it.
    status_open: Signal<bool>,
    /// The error detail section inside the status popover is expanded.
    status_detail_open: Signal<bool>,
    /// The `[[...]]` link completion popup for the body editor.
    completion: CompletionUi,
    /// The error log was just copied (the copy button shows a check briefly).
    status_copied: Signal<bool>,
    /// `Ctrl+F` in-page find bar. Non-modal; focus returns to the editor on
    /// close. All of its signals live together in `FindState`. Shared by every
    /// clone of the state handle so copies stay small.
    find: Rc<FindState>,
    /// Shared generation for in-page menus (embed cap, attachment actions,
    /// Interpreter). Any interaction outside a menu advances it so every open
    /// menu closes; opening another menu advances it as well.
    menu_generation: Signal<u64>,
    /// Probes the system clipboard for an image when the editor gets Ctrl+V.
    /// Replaced by tests so the paste path does not touch the real clipboard.
    clipboard_image_reader: Rc<RefCell<ClipboardImageReader>>,
    /// Scroll containers of home tabs, keyed by tab id, for `j`/`k` paging.
    home_scrolls: Rc<RefCell<BTreeMap<String, NodeRef>>>,
    root: NodeRef,
    add_button: NodeRef,
    /// The active tab's view id whose editor already received focus from the
    /// focus effect. Keyed by the unique view id (not the page id) so two tabs
    /// showing the same page each get their own focus handoff, while a title
    /// change on the already-focused tab does not steal focus again.
    focused_document: Rc<RefCell<Option<String>>>,
    /// The editor handle (tab body or an in-place embed occurrence) that last
    /// held focus, so closing a modal returns to it instead of always jumping to
    /// the tab body.
    last_editor_focus: Rc<RefCell<Option<(String, EditorRef, NodeRef)>>>,
    /// A link fragment waiting for its target tab's editor to mount.
    pending_fragment: Rc<RefCell<Option<(String, String)>>>,
    /// A `Ctrl+K` body-search hit waiting for its target tab's editor to mount.
    pending_search_jump: Rc<RefCell<Option<(String, String)>>>,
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
        Self::new_with_now_clock_and_runners(source, snapshot, Rc::new(local_now), None, None)
    }

    #[cfg(test)]
    pub(crate) fn new_with_runner(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        runner: Rc<dyn SaveRunner>,
    ) -> Self {
        Self::new_with_now_clock_and_runners(
            source,
            snapshot,
            Rc::new(local_now),
            Some(runner),
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_subscription_runner(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        subscription: Rc<dyn SubscriptionRunner>,
    ) -> Self {
        Self::new_with_now_clock_and_runners(
            source,
            snapshot,
            Rc::new(local_now),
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
        Self::new_with_now_clock_and_runners(
            source,
            snapshot,
            Rc::new(local_now),
            Some(save),
            Some(subscription),
        )
    }

    #[cfg(test)]
    fn new_with_clock(source: Rc<dyn WikiSource>, snapshot: bool, clock: TodayClock) -> Self {
        let now_clock: NowClock = Rc::new(move || date_at_noon(clock()));
        Self::new_with_now_clock_and_runners(source, snapshot, now_clock, None, None)
    }

    fn new_with_now_clock_and_runners(
        source: Rc<dyn WikiSource>,
        snapshot: bool,
        clock: NowClock,
        runner: Option<Rc<dyn SaveRunner>>,
        subscription_runner: Option<Rc<dyn SubscriptionRunner>>,
    ) -> Self {
        let summaries = source.summaries();
        let frecency = source.frecency();
        let start_hour = daily_start_hour_for_summaries(&summaries);
        let today = daily_date_from_now(&clock(), start_hour);
        let titles = title_set(
            summaries
                .iter()
                .filter(|summary| is_normal_page(summary))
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
                            history: tab.history,
                            history_scroll: tab.history_scroll,
                            history_index: tab.history_index,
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
            window_focus_order: RefCell::new(Vec::new()),
            pending_fragments: RefCell::new(BTreeMap::new()),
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
            shortcuts_open: signal(false),
            shortcuts_overlay: node_ref(),
            property_edit_key: signal(None),
            property_edit_draft: signal(String::new()),
            property_edit_input: node_ref(),
            property_new_key: signal(String::new()),
            property_new_value: signal(String::new()),
            property_new_key_input: node_ref(),
            property_new_value_input: node_ref(),
            property_error: signal(None),
            settings: Rc::new(crate::folio_settings::SettingsUi::new()),
            delete_open: signal(false),
            delete_target: signal(None),
            delete_error: signal(None),
            delete_overlay: node_ref(),
            home_sort: signal(HomeSort::Updated),
            palette_open: signal(false),
            palette_query: signal(String::new()),
            palette_headings: signal(false),
            palette_items: signal(Vec::new()),
            palette_selected: signal(0),
            palette_notice: signal(None),
            palette_input: node_ref(),
            palette_rows: Rc::new(RefCell::new(BTreeMap::new())),
            rename_prompt: signal(None),
            rename_notice: signal(None),
            rename_updating: signal(false),
            rename_toast: signal(None),
            rename_pending: Rc::new(RefCell::new(None)),
            tab_menu: signal(None),
            link_menu: signal(None),
            palette_search_token: Rc::new(Cell::new(0)),
            calendar_open: signal(false),
            calendar_month: signal(first_of_month(today)),
            calendar_selected: signal(today),
            calendar_overlay: node_ref(),
            lightbox: signal(None),
            thumbnail_cache: RefCell::new(BTreeMap::new()),
            top_hover: signal(false),
            hover_generation: Rc::new(Cell::new(0)),
            status_dot: node_ref(),
            status_open: signal(false),
            status_detail_open: signal(false),
            status_copied: signal(false),
            completion: CompletionUi::new(),
            find: Rc::new(FindState::new()),
            menu_generation: signal(0),
            clipboard_image_reader: Rc::new(RefCell::new(Box::new(read_clipboard_image))),
            home_scrolls: Rc::new(RefCell::new(BTreeMap::new())),
            root: node_ref(),
            add_button: node_ref(),
            focused_document: Rc::new(RefCell::new(None)),
            last_editor_focus: Rc::new(RefCell::new(None)),
            pending_fragment: Rc::new(RefCell::new(None)),
            pending_search_jump: Rc::new(RefCell::new(None)),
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
        let start_hour = daily_start_hour_for_summaries(&self.summaries.get_untracked());
        let today = daily_date_from_now(&(self.clock)(), start_hour);
        if self.today.get_untracked() != today {
            self.today.set(today);
        }
    }

    /// The configured start hour for a daily day (`0..=6`, default midnight).
    pub(crate) fn daily_day_start_hour(&self) -> u8 {
        daily_start_hour(self.settings_value("daily-day-start-hour").as_deref())
    }

    fn schedule_midnight_refresh(&self) {
        let state = self.clone();
        set_timeout(
            Duration::from_millis(millis_until_next_daily_start(self.daily_day_start_hour())),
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
        let mut restored_home = false;
        for saved in window.tabs {
            if !seen.insert(saved.id.clone()) {
                continue;
            }
            if is_home_id(&saved.id) {
                restored_home = true;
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
        if restored_home {
            self.home_sort.set(self.default_home_sort());
        }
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

    /// The active tab's view identity. Unlike the page id, this is unique even
    /// when the same page is open in two tabs (e.g. a heading opened in a new
    /// tab), so it is the key for focus effects and tab-bar rows.
    fn active_view_id(&self) -> Option<String> {
        let tabs = self.tabs.get();
        let active = self.active.get();
        let index = active.min(tabs.len().saturating_sub(1));
        tabs.get(index).map(|tab| tab.view_id.clone())
    }

    /// The key the focus effect remembers: the page id plus the tab's unique
    /// view id. Navigating a tab changes the page id; two tabs showing the
    /// same page differ by view id.
    fn active_focus_key_untracked(&self) -> Option<String> {
        let tabs = self.tabs.get_untracked();
        tabs.get(self.active_index())
            .map(|tab| format!("{}@{}", tab.id, tab.view_id))
    }

    fn tab_by_view_id(&self, view_id: &str) -> Option<(usize, FolioTab)> {
        self.tabs
            .get_untracked()
            .into_iter()
            .enumerate()
            .find(|(_, tab)| tab.view_id == view_id)
    }

    fn find_tab(&self, id: &str) -> Option<usize> {
        self.tabs
            .get_untracked()
            .iter()
            .position(|tab| tab.id == id)
    }

    /// The tab in this window showing `id`, preferring the active tab when
    /// the same page is open more than once (e.g. a heading opened in a new
    /// tab).
    fn tab_for(&self, id: &str) -> Option<FolioTab> {
        let tabs = self.tabs.get_untracked();
        let active = self.active_index();
        tabs.get(active)
            .filter(|tab| tab.id == id)
            .or_else(|| tabs.iter().find(|tab| tab.id == id))
            .cloned()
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
        let rename_keep: BTreeSet<String> = self
            .rename_pending
            .borrow()
            .as_ref()
            .map(|pending| pending.remaining.iter().map(|(id, _)| id.clone()).collect())
            .unwrap_or_default();
        for id in &unreachable {
            if rename_keep.contains(id) {
                pinned.insert(id.clone());
                continue;
            }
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

    /// After the backlink batch has been saved, re-read the renamed page and
    /// every page it rewrote. The server's link graph moved when the referring
    /// bodies changed, so the current page's backlinks, 2-hop rows, summary
    /// cache and write basis must all come from the fresh workspace rather
    /// than the metadata cached before the batch ran.
    fn refresh_after_rename_backlinks(&self, source_id: &str, pages: &[String]) {
        let mut ids = Vec::with_capacity(pages.len() + 1);
        ids.push(source_id.to_owned());
        for id in pages {
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.clone());
            }
        }
        let mut touched = BTreeSet::new();
        for id in ids {
            let Some(buffer) = self.buffer(&id) else {
                continue;
            };
            if !buffer.loaded.get() || buffer.load_error.get_untracked().is_some() {
                continue;
            }
            let Ok(workspace) = self.source.workspace(&id) else {
                self.status.set(self.source.status());
                continue;
            };
            let title_clean = buffer.title_draft.get_untracked() == *buffer.saved_title.borrow();
            let free = self.pending_write(&id).is_none()
                && !self.pending_basis(&id)
                && !buffer.in_preedit()
                && buffer.conflict.get_untracked().is_none()
                && workspace.page.rev >= buffer.rev.get();
            if free
                && !buffer.dirty.get()
                && title_clean
                && workspace.page.rev > buffer.rev.get()
                && !bodies_match(&workspace.page.body, &buffer.text.get_untracked())
            {
                self.install_workspace_with_summary(&id, workspace.clone(), false, true);
                self.replace_summary(&workspace.page);
                touched.insert(id);
                continue;
            }
            self.update_summary_counts(&id, &workspace.links);
            self.replace_summary(&workspace.page);
            if let Some(buffer) = self.buffer(&id) {
                buffer.links.set(workspace.links);
                buffer.outline.set(workspace.outline);
                buffer.info.set(workspace.info);
                buffer.meta_stale.set(false);
                if free
                    && (!buffer.dirty.get()
                        || bodies_match(&workspace.page.body, &buffer.saved_body.borrow()))
                {
                    *buffer.basis.borrow_mut() = WriteBasis {
                        edit_token: workspace.page.edit_token.clone(),
                        update_id: workspace.page.update_id.clone(),
                        body_update_id: workspace.page.body_update_id.clone(),
                    };
                    buffer.basis_needs_check.set(
                        self.source.status() != Source::Server
                            || workspace.page.edit_token.is_empty(),
                    );
                    buffer.rev.set(workspace.page.rev);
                    if !buffer.dirty.get() {
                        *buffer.saved_body.borrow_mut() = workspace.page.body.clone();
                    }
                    if title_clean {
                        *buffer.saved_title.borrow_mut() = workspace.page.title.clone();
                        *buffer.saved_kind.borrow_mut() = workspace.page.content_type.clone();
                        buffer.title_draft.set(workspace.page.title.clone());
                    }
                }
            }
            touched.insert(id);
        }
        if !touched.is_empty() {
            self.rebuild_titles();
            self.sync_link_indexes();
            let buffers: Vec<Rc<DocumentBuffer>> =
                self.buffers.borrow().values().cloned().collect();
            for buffer in buffers {
                buffer.redecorate_all();
            }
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
        let own = self.is_own_saved_content(id, &page);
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
        buffer.pending_title.borrow_mut().take();
        buffer.title_in_flight.set(false);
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

    /// The focused editor and its ContentId, or `None` when focus is not in a
    /// body or in-place embed editor (the title, table cells and modal inputs
    /// are `Edit` nodes and keep the normal text paste).
    fn focused_editor_target(&self) -> Option<(String, EditorRef)> {
        let focused = anti_webui::core::tree::with_doc(|document| document.state.focused)?;
        let is_editor = anti_webui::core::tree::with_doc(|document| {
            matches!(
                document.get(focused).map(|node| &node.kind),
                Some(anti_webui::core::tree::NodeKind::Editor(_))
            )
        });
        if !is_editor {
            return None;
        }
        let (id, editor, host) = self.last_editor_focus.borrow().clone()?;
        let host_id = host.get()?;
        let within_host = anti_webui::core::tree::with_doc(|document| {
            let mut current = Some(focused);
            while let Some(node) = current {
                if node == host_id {
                    return true;
                }
                current = document.get(node).and_then(|node| node.parent);
            }
            false
        });
        within_host.then_some((id, editor))
    }

    /// Handles `Ctrl+V` in an editor. Returns true when the key is consumed:
    /// an image was uploaded and its embed inserted, or reading an image that
    /// the clipboard advertises failed and the short notice was shown. Returns
    /// false when the clipboard has no image so the framework performs the
    /// normal text paste.
    fn paste_clipboard_image(&self) -> bool {
        let Some((id, editor)) = self.focused_editor_target() else {
            return false;
        };
        if self.buffer(&id).is_none() {
            return false;
        }
        let image = (self.clipboard_image_reader.borrow())();
        match image {
            ClipboardImage::None => false,
            ClipboardImage::Error(message) => {
                self.attachment_error.set(Some(message));
                true
            }
            ClipboardImage::Image {
                name,
                media_type,
                bytes,
            } => {
                if bytes.len() > MAX_ATTACHMENT_BYTES {
                    self.attachment_error
                        .set(Some("10 MiB を超えています".to_owned()));
                    return true;
                }
                self.attachment_error.set(None);
                let content = match self.source.attachment_put(&name, &media_type, &bytes) {
                    Ok(content) => content,
                    Err(_) => {
                        self.attachment_error
                            .set(Some("添付を保存できません".to_owned()));
                        return true;
                    }
                };
                self.replace_summary(&content);
                self.status.set(self.source.status());
                let body = editor.text();
                let at = clamp_offset(
                    &body,
                    editor.with(|editor| editor.focus).unwrap_or_default(),
                );
                let (range, insertion) = attachment_markup(&body, at, &content.id);
                editor.replace(range, &insertion);
                true
            }
        }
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
        let matches_saved = bodies_match(&buffer.saved_body.borrow(), text);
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
        if bodies_match(&buffer.saved_body.borrow(), &body) && !allow_conflicted {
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
        if bodies_match(&buffer.saved_body.borrow(), &body) && !allow_conflicted {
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
        // Finish title commits that waited for the body plan just applied.
        // Keep the guard set while they run so a new plan they submit gets its
        // own pump pass instead of recursing into this one.
        self.continue_pending_titles();
        self.save_pump_active.set(false);
        self.poll_rename_update();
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
        self.is_own_saved_content(&change.id, content)
    }

    /// Whether a server Content is one of this GUI's own committed writes.
    /// A node subscription view has no whole-change `update_id`; its body
    /// version and body can still match ours after another writer changes the
    /// title or attributes, so the fallback also checks the local committed
    /// metadata before the write log can call it an own echo.
    fn is_own_saved_content(&self, id: &str, content: &Content) -> bool {
        if content.update_id.is_empty()
            && !self.buffer(id).is_none_or(|buffer| {
                content.title == *buffer.saved_title.borrow()
                    && content.content_type == *buffer.saved_kind.borrow()
                    && content.attributes == buffer.info.get_untracked().attributes
            })
        {
            return false;
        }
        let identity = self.source.identity();
        let log = self.write_log.borrow();
        log.is_own_content(
            &identity,
            id,
            &content.update_id,
            content.body_update_id.as_deref(),
            &content.body,
        )
    }

    /// If an own echo still carries a newer server revision than the local
    /// receipt (for example an older server without echo suppression), keep
    /// the revision so the next revision-checked write does not fail stale.
    fn keep_revision_from_own_echo(&self, id: &str, content: Option<&Content>) {
        let Some(content) = content else {
            return;
        };
        if let Some(buffer) = self.buffer(id)
            && content.rev > buffer.rev.get()
        {
            buffer.rev.set(content.rev);
        }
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
                self.keep_revision_from_own_echo(&change.id, change.content.as_ref());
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
            let newer_summary = current_summaries.get(&id).is_some_and(|current| {
                summary
                    .as_ref()
                    .is_some_and(|pending| current.rev > pending.rev)
            });
            let summary = if positions.get(&id).is_some_and(|p| *p > sequence) || newer_summary {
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
        // A delayed snapshot or re-ordered echo from before a local write
        // must not move the buffer's revision, edit token or saved body back
        // behind the server state this client already confirmed.
        if content.rev < buffer.rev.get() {
            return;
        }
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
        buffer.pending_title.borrow_mut().take();
        buffer.title_in_flight.set(false);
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
                // A late snapshot or re-ordered summary must not roll back a
                // revision the client already saw.
                if incoming.rev > 0 && existing.rev > incoming.rev {
                    return;
                }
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
            let known = |id: &str| id.starts_with("missing:") || summaries.contains_key(id);
            links
                .two_hop
                .retain(|row| known(&row.via.id) && known(&row.target.id));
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
            self.keep_revision_from_own_echo(&id, deferred.change.content.as_ref());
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
                if let Some(body_update_id) = &operation.body_update_id {
                    log.record_body_version(&identity, id, body_update_id);
                }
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
                if !bodies_match(&buffer.text.get_untracked(), &stored) {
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
        let updated_at = if receipt.updated_at > 0 {
            receipt.updated_at
        } else {
            unix_now_micros()
        };
        self.summaries.update(|items| {
            if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                summary.rev = receipt.rev;
                summary.updated_at = updated_at;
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
        buffer.pending_title.borrow_mut().take();
        buffer.conflict_base_rev.set(buffer.rev.get());
        // Not a save failure: the server answered, and Folio does not resolve.
        buffer.save_error.set(None);
        buffer.title_error.set(None);
        buffer.title_in_flight.set(false);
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
        *self.pending_search_jump.borrow_mut() = None;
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

    #[allow(dead_code)]
    fn switch_to_id(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.switch_tab(index);
        }
    }

    fn switch_to_view_id(&self, view_id: &str) {
        if let Some((index, _)) = self.tab_by_view_id(view_id) {
            self.switch_tab(index);
        }
    }

    /// `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown`: move the active tab one
    /// position left or right, keeping it active. The first/last tab does not
    /// move.
    fn move_active_tab(&self, delta: isize) {
        let length = self.tabs.get_untracked().len();
        if length < 2 {
            return;
        }
        let current = self.active_index();
        let target = if delta < 0 {
            let Some(target) = current.checked_sub(1) else {
                return;
            };
            target
        } else {
            let target = current + 1;
            if target >= length {
                return;
            }
            target
        };
        self.tabs.update(|tabs| tabs.swap(current, target));
        self.active.set(target);
        self.persist_session();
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
                history: closed.history.clone(),
                history_scroll: closed.history_scroll.clone(),
                history_index: closed.history_index,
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

    #[allow(dead_code)]
    fn close_tab_by_id(&self, id: &str) {
        if let Some(index) = self.find_tab(id) {
            self.close_tab(index);
        }
    }

    fn close_tab_by_view_id(&self, view_id: &str) {
        if let Some((index, _)) = self.tab_by_view_id(view_id) {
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
                self.restore_closed_tab_entry(&entry);
            } else {
                self.open_tab_in_window(window_id, &entry);
            }
            self.persist_session();
            return;
        }
        if let Some(window_id) = origin {
            let state = Self::new_window_state_with_id(self.core.clone(), Some(window_id));
            state.open(&entry.id, &entry.title, &entry.kind, false);
            state.apply_closed_tab_history(&entry);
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
        self.restore_closed_tab_entry(&entry);
        self.persist_session();
    }

    /// Reopens a closed tab in this window as a new tab with its saved
    /// history, then focuses it. An already open tab is only focused.
    fn restore_closed_tab_entry(&self, entry: &ClosedTab) {
        if let Some(index) = self.find_tab(&entry.id) {
            self.switch_tab(index);
            return;
        }
        self.open(&entry.id, &entry.title, &entry.kind, true);
        self.apply_closed_tab_history(entry);
        if let Some(index) = self.find_tab(&entry.id) {
            self.switch_tab(index);
        }
    }

    /// Copies the closed tab's saved history onto the tab that was just
    /// reopened for it. The tab is the newest one for that Content;
    /// `open` does not add a second tab for an existing Content.
    fn apply_closed_tab_history(&self, entry: &ClosedTab) {
        let Some(index) = self.find_tab(&entry.id) else {
            return;
        };
        let (history, scroll, history_index) = entry.history_restore();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index)
                && tab.id == entry.id
            {
                tab.history = history;
                tab.history_scroll = scroll;
                tab.history_index = history_index;
            }
        });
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
        let (history, history_scroll, history_index) = entry.history_restore();
        tabs.push(FolioTab {
            id: entry.id.clone(),
            title,
            kind,
            history,
            history_scroll,
            history_index,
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
                    history: tab.history.clone(),
                    history_scroll: tab.history_scroll.clone(),
                    history_index: tab.history_index,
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

    /// `Ctrl+Shift+N`: opens a fresh independent window over the shared core.
    /// It starts on the temporary home tab like `Ctrl+T`, so the new window
    /// has a usable surface immediately.
    fn open_new_window(&self) {
        let state = Self::new_window_state(self.core.clone());
        state.open_home();
        open_window(
            WindowOptions::new()
                .title("Folio")
                .size(1600, 1000)
                .top_level(),
            move || layout(&state),
        );
        self.persist_session();
    }

    /// Moves the active tab into a new window. A page is flushed first so the
    /// shared buffer has no unsaved title/body race; the new window gets a
    /// fresh view over the same ContentId. Moving the only tab closes the now
    /// empty source window (it is not the last window because the destination
    /// is registered before the source is unregistered).
    fn detach_active_tab(&self) {
        let index = self.active_index();
        self.detach_tab_at(index);
    }

    fn detach_tab_by_view_id(&self, view_id: &str) {
        if let Some((index, _)) = self.tab_by_view_id(view_id) {
            self.detach_tab_at(index);
        }
    }

    /// Moves the tab named `id` into a new window (the tab context menu can
    /// target a background tab too).
    #[allow(dead_code)]
    fn detach_tab(&self, id: &str) {
        let Some(index) = self
            .tabs
            .get_untracked()
            .iter()
            .position(|tab| tab.id == id)
        else {
            return;
        };
        self.detach_tab_at(index);
    }

    fn detach_tab_at(&self, index: usize) {
        let Some(source) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        let id = source.id.clone();
        let is_home = is_home_id(&id);
        if !is_home && (!self.flush_title_draft(&id) || !self.flush_buffer(&id)) {
            // Keep the tab in this window when its edits could not be saved.
            return;
        }
        let destination = Self::new_window_state(self.core.clone());
        if is_home {
            destination.open_home();
        } else {
            let moved = FolioTab {
                id: source.id.clone(),
                title: source.title.clone(),
                kind: source.kind.clone(),
                history: source.history.clone(),
                history_scroll: source.history_scroll.clone(),
                history_index: source.history_index,
                view_id: self.next_view_id(),
                folded: signal(Vec::new()),
            };
            destination.tabs.set(vec![moved]);
            destination.active.set(0);
        }
        open_window(
            WindowOptions::new()
                .title("Folio")
                .size(1600, 1000)
                .top_level(),
            move || layout(&destination),
        );
        let remaining: Vec<FolioTab> = self
            .tabs
            .get_untracked()
            .into_iter()
            .enumerate()
            .filter(|(position, _)| *position != index)
            .map(|(_, tab)| tab)
            .collect();
        let remaining_len = remaining.len();
        let active = self.active_index();
        self.discard_view(&source.view_id);
        self.home_scrolls.borrow_mut().remove(&source.id);
        self.tabs.set(remaining);
        if remaining_len == 0 {
            self.active.set(0);
            self.finish_window_close(false);
            current_window().close();
        } else {
            let new_active = if index < active {
                active - 1
            } else {
                active.min(remaining_len - 1)
            };
            self.active.set(new_active);
            if !is_home {
                self.release_buffer_if_unused(&id);
                self.prune_interpreter_reruns(&[id]);
            }
            self.persist_session();
        }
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

    /// Opens a page in a fresh tab without replacing the current tab, and
    /// activates the new tab. The command palette uses this for `Shift+Enter`.
    fn open_in_new_tab(&self, id: &str, title: &str, kind: &str) {
        *self.pending_search_jump.borrow_mut() = None;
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
        let index = self.tabs.get_untracked().len();
        *self.pending_scroll.borrow_mut() = None;
        self.tabs.update(|tabs| tabs.push(tab));
        self.active.set(index);
        self.persist_session();
    }

    /// `Ctrl+T` and the tab bar's `+`: open a new temporary home tab. Existing
    /// home tabs stay open, so several can be used at once (design §6).
    fn open_home(&self) {
        *self.pending_scroll.borrow_mut() = None;
        *self.pending_search_jump.borrow_mut() = None;
        if let Some(active) = self.active_id_untracked() {
            let _ = self.flush_buffer(&active);
        }
        self.home_sort.set(self.default_home_sort());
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
        *self.pending_search_jump.borrow_mut() = None;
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
        let home_from = current_id
            .as_deref()
            .filter(|current| is_home_id(current))
            .map(str::to_owned);
        let current_scroll = current_id
            .as_deref()
            .map(|current| self.current_scroll_for(current))
            .unwrap_or(0.0);
        if let Some(current) = home_from.as_deref() {
            self.home_scrolls.borrow_mut().remove(current);
        }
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
                if let Some(home) = &home_from {
                    // The home tab is overwritten by the page, but it stays
                    // one history step back so Back returns to the home view.
                    tab.history = vec![home.clone(), id.to_owned()];
                    tab.history_scroll = vec![current_scroll, 0.0];
                    tab.history_index = 1;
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
        if is_home_id(id) {
            return self
                .home_scrolls
                .borrow()
                .get(id)
                .map(|scroll| scroll.scroll_offset().y)
                .unwrap_or(0.0);
        }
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
        let scroll = if is_home_id(id) {
            let Some(scroll) = self.home_scrolls.borrow().get(id).copied() else {
                return;
            };
            if scroll.get().is_none() {
                return;
            }
            scroll
        } else {
            let Some((_, _, view)) = self.active_view() else {
                return;
            };
            if view.host.get().is_none() {
                return;
            }
            view.scroll
        };
        self.pending_scroll.borrow_mut().take();
        let physical = anti_webui::core::tree::with_doc(|document| document.scale.px(y));
        scroll.scroll_to_after_layout(0, physical);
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
        if is_home_id(&id) {
            if !self.flush_buffer(&tab.id) {
                return;
            }
            let old_id = tab.id.clone();
            self.discard_view(&tab.view_id);
            self.tabs.update(|tabs| {
                if let Some(tab) = tabs.get_mut(index) {
                    save_scroll(tab);
                    tab.id = id.clone();
                    tab.title = HOME_TAB_TITLE.to_owned();
                    tab.kind = "home".to_owned();
                    tab.history_index = position;
                    tab.folded.set(Vec::new());
                }
            });
            *self.pending_scroll.borrow_mut() = Some((id.clone(), target_scroll));
            self.apply_pending_scroll(&id);
            self.release_buffer_if_unused(&old_id);
            self.persist_session();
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
        let (body, attributes) = self.new_page_draft("無題のページ");
        match self
            .source
            .create_page_with("無題のページ", &body, &attributes, &[])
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
                let active_index = self.active_index();
                let active_tab = self.tabs.get_untracked().get(active_index).cloned();
                let home_from = active_tab
                    .as_ref()
                    .filter(|current| is_home_id(&current.id))
                    .map(|current| current.id.clone());
                let home_scroll = home_from
                    .as_deref()
                    .map(|home| self.current_scroll_for(home))
                    .unwrap_or(0.0);
                let mut tab = FolioTab {
                    id: content.id.clone(),
                    title: content.title.clone(),
                    kind: content.content_type.clone(),
                    history: vec![content.id.clone()],
                    history_scroll: vec![0.0],
                    history_index: 0,
                    view_id: self.next_view_id(),
                    folded: signal(Vec::new()),
                };
                if let Some(home) = &home_from {
                    // The home tab is overwritten, but it stays one history
                    // step back so Back returns to the home view.
                    self.home_scrolls.borrow_mut().remove(home);
                    tab.history = vec![home.clone(), content.id.clone()];
                    tab.history_scroll = vec![home_scroll, 0.0];
                    tab.history_index = 1;
                }
                if home_from.is_some() {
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
                history: tab.history,
                history_scroll: tab.history_scroll,
                history_index: tab.history_index,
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
        let title = target.split('#').next().unwrap_or(target).trim();
        if title.is_empty() {
            return;
        }
        let summaries = self.summaries.get_untracked();
        let resolver = LinkResolver::new(summaries.iter().map(|summary| PageRef {
            id: summary.id.clone(),
            title: summary.title.clone(),
            updated_at: summary.updated_at,
            aliases: summary.aliases.clone(),
            content_type: if summary.kinds.iter().any(|kind| kind == "folio-settings") {
                "folio-settings".to_owned()
            } else {
                summary.content_type.clone()
            },
            created_at: summary.created_at,
        }));
        if let Some(id) = resolver.resolve(target)
            && let Some(summary) = summaries.iter().find(|summary| summary.id == id)
        {
            self.open_with_gesture_fragment(
                &summary.id,
                &summary.title,
                &summary.content_type,
                gesture,
                fragment,
            );
            return;
        }
        // A missing bare Content ID is not a creatable page title.
        if target.len() == 64 && target.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return;
        }
        let mut candidates: Vec<Summary> = resolver
            .candidates(target)
            .into_iter()
            .filter_map(|id| summaries.iter().find(|summary| summary.id == id).cloned())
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
                candidates.sort_by(|left, right| {
                    compare_same_title_candidates(
                        left.created_at,
                        &left.id,
                        right.created_at,
                        &right.id,
                    )
                });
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
            LinkGesture::Background => {
                self.open(id, title, kind, true);
            }
            LinkGesture::BackgroundNew => {
                self.open_background_new_tab_with_fragment(id, title, kind, fragment);
            }
            LinkGesture::NewWindow => {
                self.open_in_new_window_with_fragment(id, title, kind, fragment)
            }
            LinkGesture::NewTab => {
                self.open_in_new_tab(id, title, kind);
                if let Some(fragment) = fragment {
                    self.jump_to_fragment(fragment);
                }
            }
            LinkGesture::SendToWindow => {
                if !self.send_background_to_other_window(id, title, kind, fragment) {
                    self.open_in_new_window_with_fragment(id, title, kind, fragment);
                }
            }
        }
    }

    /// Appends a new background tab in this window and leaves the active tab
    /// alone. Used by the palette's `Shift+Enter` continuous opens. A heading
    /// fragment waits until the tab is first activated.
    fn open_background_new_tab_with_fragment(
        &self,
        id: &str,
        title: &str,
        kind: &str,
        fragment: Option<&str>,
    ) {
        *self.pending_search_jump.borrow_mut() = None;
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
        let (title, kind) = self
            .ensure_buffer_loaded(id)
            .unwrap_or((fallback_title, fallback_kind));
        let view_id = self.next_view_id();
        let tab = FolioTab {
            id: id.to_owned(),
            title,
            kind,
            history: vec![id.to_owned()],
            history_scroll: vec![0.0],
            history_index: 0,
            view_id: view_id.clone(),
            folded: signal(Vec::new()),
        };
        self.tabs.update(|tabs| tabs.push(tab));
        if let Some(fragment) = fragment {
            self.core
                .set_pending_fragment_for_view(self.window_id, &view_id, fragment);
        }
        self.persist_session();
    }

    /// Smart "send to another window": appends a background tab to the most
    /// recently focused other window (MRU 2nd, else any other open window) and
    /// keeps this window's focus where it is. Returns false when no other
    /// window exists so the caller can create one.
    fn send_background_to_other_window(
        &self,
        id: &str,
        title: &str,
        kind: &str,
        fragment: Option<&str>,
    ) -> bool {
        let Some(target_id) = self.core.other_window(self.window_id) else {
            return false;
        };
        let registry = self
            .core
            .windows
            .borrow()
            .iter()
            .find(|window| window.id == target_id)
            .cloned();
        let Some(registry) = registry else {
            return false;
        };
        let existing_view = registry
            .tabs
            .get_untracked()
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| tab.view_id.clone());
        let view_id = if let Some(view_id) = existing_view {
            view_id
        } else {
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
            let (title, kind) = self
                .ensure_buffer_loaded(id)
                .unwrap_or((fallback_title, fallback_kind));
            let view_id = self.next_view_id();
            let tab = FolioTab {
                id: id.to_owned(),
                title,
                kind,
                history: vec![id.to_owned()],
                history_scroll: vec![0.0],
                history_index: 0,
                view_id: view_id.clone(),
                folded: signal(Vec::new()),
            };
            registry.tabs.update(|tabs| tabs.push(tab));
            view_id
        };
        if let Some(fragment) = fragment {
            self.core
                .set_pending_fragment_for_view(target_id, &view_id, fragment);
        }
        self.persist_session();
        true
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
    /// body unchanged and surfaces a short error. Every title-based creation
    /// path shares this empty-body start; the title is not duplicated into the
    /// body as a heading.
    fn create_and_open(&self, title: &str, gesture: LinkGesture) {
        let (body, attributes) = self.new_page_draft(title);
        let _ = self.create_page_and_open_with(title, &body, &attributes, &[], gesture);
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
        let template_id = settings_attribute_string(&summaries, "daily-template")?;
        if template_id.is_empty() || !summaries.iter().any(|summary| summary.id == template_id) {
            return None;
        }
        let workspace = self.source.workspace(&template_id).ok()?;
        Some((
            template_id,
            harmion_wiki_core::parse_template(&workspace.page.body),
        ))
    }

    /// The configured new-page default template (`user.new-page-template`).
    /// A missing setting, missing target or failed read yields `None`.
    fn new_page_template(&self) -> Option<harmion_wiki_core::TemplateContent> {
        let summaries = self.summaries.get_untracked();
        let template_id = settings_attribute_string(&summaries, "new-page-template")?;
        if template_id.is_empty() {
            return None;
        }
        if !summaries.iter().any(|summary| summary.id == template_id) {
            return None;
        }
        let workspace = self.source.workspace(&template_id).ok()?;
        Some(harmion_wiki_core::parse_template(&workspace.page.body))
    }

    /// The body and `user.*` attributes for a newly created page. The new-page
    /// default template expands `{title}` and the date variables; a missing,
    /// unreadable or invalid template falls back to an empty body. The
    /// template's leading `user.*` frontmatter is copied onto the new page.
    fn new_page_draft(&self, title: &str) -> (String, Vec<Attribute>) {
        let Some(parsed) = self.new_page_template() else {
            return (String::new(), Vec::new());
        };
        let mut attributes = Vec::new();
        for attribute in parsed.attributes {
            attributes.push(attribute_string_value(
                "user",
                &attribute.key,
                &attribute.value,
            ));
        }
        let today = iso_date(self.today.get_untracked());
        let now = self.daily_now_string(&today);
        let vars = harmion_wiki_core::TemplateVars::for_day(title, &today).with_now(&now);
        let body =
            harmion_wiki_core::render_template_checked(&parsed.body, &vars).unwrap_or_default();
        (body, attributes)
    }

    /// Applies the `[[...]]` completion's create row: creates a page from the
    /// new-page default template and opens it in a new tab, leaving the source
    /// tab open (design.md §5.8).
    fn completion_create_page(&self, title: &str) {
        let (body, attributes) = self.new_page_draft(title);
        match self.source.create_page_with(title, &body, &attributes, &[]) {
            Ok(content) => {
                self.new_page_error.set(None);
                let summary = Summary::from(&content);
                self.summaries.update(|items| {
                    items.retain(|item| item.id != summary.id);
                    items.insert(0, summary);
                });
                self.rebuild_titles();
                let buffers: Vec<Rc<DocumentBuffer>> =
                    self.buffers.borrow().values().cloned().collect();
                for buffer in buffers {
                    buffer.redecorate_all();
                }
                if let Some(active) = self.active_id_untracked() {
                    let _ = self.flush_buffer(&active);
                }
                let (title, kind) = self
                    .ensure_buffer_loaded(&content.id)
                    .unwrap_or((content.title.clone(), content.content_type.clone()));
                let tab = FolioTab {
                    id: content.id.clone(),
                    title,
                    kind,
                    history: vec![content.id.clone()],
                    history_scroll: vec![0.0],
                    history_index: 0,
                    view_id: self.next_view_id(),
                    folded: signal(Vec::new()),
                };
                let index = self.tabs.get_untracked().len();
                self.tabs.update(|tabs| tabs.push(tab));
                self.active.set(index);
                self.status.set(self.source.status());
                self.persist_session();
            }
            Err(error) => {
                eprintln!("wiki-gui: completion page creation failed for {title}: {error}");
                self.new_page_error.set(Some("作成できません".to_owned()));
                self.status.set(self.source.status());
            }
        }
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

    /// The home's default order from `user.home-sort`; unknown or missing
    /// values fall back to the newest-write order (design §4.3).
    fn default_home_sort(&self) -> HomeSort {
        home_sort_from_value(self.settings_value("home-sort").as_deref())
    }

    /// A trimmed `user.*` string from the settings Content. The legacy
    /// `wiki.daily-template` remains readable for the daily template.
    pub(crate) fn settings_value(&self, key: &str) -> Option<String> {
        let summaries = self.summaries.get();
        settings_attribute_string(&summaries, key)
    }

    /// Template pages (`kind=template`) in title order for the settings picker.
    pub(crate) fn settings_template_options(&self) -> Vec<(String, String)> {
        let mut templates: Vec<(String, String)> = self
            .summaries
            .get()
            .into_iter()
            .filter(|summary| {
                summary.is_page() && summary.kinds.iter().any(|kind| kind == "template")
            })
            .map(|summary| (summary.id, summary.title))
            .collect();
        templates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        templates
    }

    pub(crate) fn settings_home_sort_value(&self) -> &'static str {
        self.default_home_sort().key()
    }

    pub(crate) fn open_settings(&self) {
        self.refresh_settings_data();
        self.settings.close_picker();
        self.settings.error.set(None);
        self.settings.open.set(true);
    }

    /// Loads the latest settings list and attributes before the modal renders.
    /// The initial list may be an offline cache, and a template referenced by a
    /// saved value may be missing until its Content is read; resolving the
    /// picker's label before either arrives would show `なし` for a real value.
    fn refresh_settings_data(&self) {
        if let Ok(summaries) = self.source.refresh() {
            self.summaries.set(summaries);
            self.rebuild_titles();
        } else {
            self.status.set(self.source.status());
        }
        let candidates: Vec<String> = settings_summaries(&self.summaries.get_untracked())
            .into_iter()
            .map(|summary| summary.id.clone())
            .collect();
        for id in candidates {
            if let Ok(workspace) = self.source.workspace(&id) {
                self.upsert_summary(Summary::from(&workspace.page));
            }
        }
        for key in ["daily-template", "new-page-template"] {
            let summaries = self.summaries.get_untracked();
            let Some(template_id) = settings_attribute_string(&summaries, key) else {
                continue;
            };
            let known = summaries.iter().any(|summary| {
                summary.id == template_id
                    && summary.is_page()
                    && summary.kinds.iter().any(|kind| kind == "template")
            });
            if !known && let Ok(workspace) = self.source.workspace(&template_id) {
                self.upsert_summary(Summary::from(&workspace.page));
            }
        }
        self.rebuild_titles();
        self.status.set(self.source.status());
    }

    pub(crate) fn close_settings(&self) {
        self.settings.close_picker();
        self.settings.error.set(None);
        self.settings.open.set(false);
        self.focus_active_editor();
    }

    fn open_shortcuts(&self) {
        self.shortcuts_open.set(true);
    }

    fn close_shortcuts(&self) {
        self.shortcuts_open.set(false);
        self.focus_active_editor();
    }

    fn toggle_shortcuts(&self) {
        if self.shortcuts_open.get_untracked() {
            self.close_shortcuts();
        } else {
            self.open_shortcuts();
        }
    }

    /// Persist one `user.*` settings key immediately, creating the
    /// `folio-settings` Content on first use. Non-user attributes are kept.
    pub(crate) fn set_user_setting(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let candidates: Vec<Summary> = settings_summaries(&self.summaries.get_untracked())
            .into_iter()
            .cloned()
            .collect();
        let existing = candidates.first().cloned();
        let mut attributes = existing
            .as_ref()
            .map(|summary| summary.attributes.clone())
            .unwrap_or_default();
        ensure_settings_schema(&mut attributes);
        let value = value.map(str::trim).filter(|value| !value.is_empty());
        if let Some(value) = value {
            if let Some(attribute) = attributes.iter_mut().find(|attribute| {
                is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key
            }) {
                attribute.value = serde_json::Value::String(value.to_owned());
            } else {
                attributes.push(attribute_string_value("user", key, value));
            }
        } else {
            attributes.retain(|attribute| {
                !(is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key)
            });
        }
        if let Some(summary) = existing {
            if summary.attributes != attributes {
                self.save_page_attributes(&summary.id, summary.rev, &attributes)?;
            }
        } else {
            let content = match self.source.create_page_with(
                "Folio 設定",
                "",
                &attributes,
                &["wiki".to_owned(), "folio-settings".to_owned()],
            ) {
                Ok(content) => content,
                Err(error) => {
                    eprintln!("wiki-gui: settings create failed: {error}");
                    self.status.set(self.source.status());
                    return Err("保存できません".to_owned());
                }
            };
            self.upsert_summary(Summary::from(&content));
            self.rebuild_titles();
            self.status.set(self.source.status());
        }
        // Removing a setting must remove it from older duplicate settings
        // Contents too; otherwise the read merge would bring it back.
        if value.is_none() {
            for other in candidates.iter().skip(1) {
                if !other.attributes.iter().any(|attribute| {
                    is_visible_property(&attribute.namespace, &attribute.key)
                        && attribute.key == key
                }) {
                    continue;
                }
                let mut others = other.attributes.clone();
                others.retain(|attribute| {
                    !(is_visible_property(&attribute.namespace, &attribute.key)
                        && attribute.key == key)
                });
                self.save_page_attributes(&other.id, other.rev, &others)?;
            }
        }
        if key == "home-sort" {
            self.home_sort.set(home_sort_from_value(value));
        }
        if key == "daily-day-start-hour" {
            self.refresh_today();
        }
        Ok(())
    }

    /// Writes the complete attribute list through `update_meta` at `rev` and
    /// applies the returned Content to the summary and any open buffer.
    fn save_page_attributes(
        &self,
        id: &str,
        rev: u64,
        attributes: &[Attribute],
    ) -> Result<(), String> {
        match self.source.update_attributes(id, rev, attributes) {
            Ok(content) => {
                self.apply_metadata_content(&content);
                Ok(())
            }
            Err(error) => {
                eprintln!("wiki-gui: attribute update failed for {id}: {error}");
                self.status.set(self.source.status());
                Err("保存できません".to_owned())
            }
        }
    }

    fn apply_metadata_content(&self, content: &Content) {
        if let Some(buffer) = self.buffer(&content.id) {
            buffer.rev.set(content.rev);
            *buffer.basis.borrow_mut() = WriteBasis {
                edit_token: content.edit_token.clone(),
                update_id: content.update_id.clone(),
                body_update_id: content.body_update_id.clone(),
            };
            buffer
                .basis_needs_check
                .set(self.source.status() != Source::Server || content.edit_token.is_empty());
            buffer.conflict.set(None);
            buffer.info.update(|info| {
                info.attributes = content.attributes.clone();
                if content.updated_at != 0 {
                    info.updated_at = content.updated_at;
                }
                if !content.updated_label.is_empty() {
                    info.updated = content.updated_label.clone();
                }
            });
        }
        self.upsert_summary(Summary::from(content));
        self.status.set(self.source.status());
    }

    /// The original bytes for one card thumbnail, fetched through the source
    /// and cached per attachment id. A missing or permanently failed original
    /// stays as the quiet placeholder instead of retrying on every repaint.
    fn thumbnail_for(&self, id: &str) -> Option<Arc<[u8]>> {
        if let Some(cached) = self.thumbnail_cache.borrow().get(id) {
            return cached.clone();
        }
        let summary = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id)?;
        let hash = attribute_string(&summary.attributes, "attachment", "hash")?;
        if attribute_string(&summary.attributes, "attachment", "media_type")
            .is_some_and(|media| !media.starts_with("image/"))
        {
            self.thumbnail_cache
                .borrow_mut()
                .insert(id.to_owned(), None);
            return None;
        }
        if self
            .source
            .attachment_failure(id, &hash)
            .is_some_and(|failure| !failure.is_transient())
        {
            self.thumbnail_cache
                .borrow_mut()
                .insert(id.to_owned(), None);
            return None;
        }
        let bytes = self
            .source
            .attachment_get(id, &hash)
            .ok()
            .map(|bytes| Arc::from(bytes.into_boxed_slice()));
        if bytes.is_some() || self.source.attachment_failure(id, &hash).is_some() {
            self.thumbnail_cache
                .borrow_mut()
                .insert(id.to_owned(), bytes.clone());
        }
        bytes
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
        self.palette_rows.borrow_mut().clear();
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
        self.palette_rows.borrow_mut().clear();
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
        self.palette_rows.borrow_mut().clear();
        self.palette_open.set(false);
        self.palette_query.set(String::new());
        self.palette_headings.set(false);
        self.palette_items.set(Vec::new());
        self.palette_notice.set(None);
        self.palette_selected.set(0);
        self.focus_active_editor();
    }

    /// The stable node handle for one palette row, rebound each time the row
    /// is built.
    fn palette_row_ref(&self, index: usize) -> NodeRef {
        *self
            .palette_rows
            .borrow_mut()
            .entry(index)
            .or_insert_with(node_ref)
    }

    /// Moves the palette highlight by `delta`, wrapping at either end, and
    /// keeps the selected row inside the list's scrollable viewport.
    fn palette_move(&self, delta: isize) {
        let length = self.palette_items.get_untracked().len();
        if length == 0 {
            return;
        }
        let current = self
            .palette_selected
            .get_untracked()
            .min(length.saturating_sub(1));
        let next = if delta >= 0 {
            (current + 1) % length
        } else {
            (current + length - 1) % length
        };
        self.palette_selected.set(next);
        let state = self.clone();
        after_layout(move || {
            if !state.palette_open.get_untracked() {
                return;
            }
            let index = state.palette_selected.get_untracked();
            let reference = state.palette_rows.borrow().get(&index).copied();
            if let Some(reference) = reference {
                reference.scroll_into_view();
            }
        });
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
            let (new_window, detach_tab) = if needle.is_empty() {
                (false, false)
            } else {
                window_command_queries(needle)
            };
            let shortcuts = !needle.is_empty() && is_shortcuts_query(needle);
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
                            search: None,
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
                            search: None,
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
                if new_window {
                    items.push(PaletteItem {
                        title: "新しいウィンドウを開く".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::NewWindow,
                        shortcut: Some("Ctrl+Shift+N"),
                        nested: false,
                    });
                }
                if detach_tab {
                    items.push(PaletteItem {
                        title: "現在のタブを別ウィンドウへ".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::DetachTab,
                        shortcut: Some("Ctrl+Alt+N"),
                        nested: false,
                    });
                }
                if shortcuts {
                    items.push(PaletteItem {
                        title: "ショートカット一覧".to_owned(),
                        excerpt: String::new(),
                        action: PaletteAction::Shortcuts,
                        shortcut: Some("Ctrl+?"),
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
                                && !new_window
                                && !detach_tab
                                && !shortcuts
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
                                let title_match =
                                    summary.title.to_lowercase().contains(&needle_lower);
                                items.push(PaletteItem {
                                    title: summary.title.clone(),
                                    excerpt: display_excerpt(&summary.excerpt, &titles),
                                    action: PaletteAction::Page {
                                        id: summary.id,
                                        title: summary.title,
                                        kind: summary.content_type,
                                        search: (!title_match).then(|| needle.to_owned()),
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
        let mode = match gesture {
            LinkGesture::Current => PaletteOpenMode::Current,
            LinkGesture::Background => PaletteOpenMode::BackgroundClose,
            LinkGesture::BackgroundNew => PaletteOpenMode::BackgroundKeep,
            LinkGesture::NewTab => PaletteOpenMode::NewTab,
            LinkGesture::NewWindow => PaletteOpenMode::NewWindow,
            LinkGesture::SendToWindow => PaletteOpenMode::SendToWindow,
        };
        self.execute_palette_action(item.action, mode);
    }

    fn palette_execute_selected(&self) {
        let index = self.palette_selected.get_untracked();
        self.palette_execute_index(index, LinkGesture::Current);
    }

    fn palette_action_is_page_like(action: &PaletteAction) -> bool {
        matches!(
            action,
            PaletteAction::Page { .. }
                | PaletteAction::Daily { .. }
                | PaletteAction::Create { .. }
                | PaletteAction::Heading { .. }
        )
    }

    fn palette_execute_selected_mode(&self, mode: PaletteOpenMode) {
        let index = self.palette_selected.get_untracked();
        let action = self
            .palette_items
            .get_untracked()
            .get(index)
            .map(|item| item.action.clone());
        let Some(action) = action else {
            return;
        };
        let effective = if Self::palette_action_is_page_like(&action) {
            mode
        } else {
            PaletteOpenMode::Current
        };
        self.execute_palette_action(action, effective);
    }

    /// `Shift+Enter` in the palette: open the highlighted page-like row in a
    /// background tab without closing the palette or moving focus.
    fn palette_execute_selected_background(&self) {
        self.palette_execute_selected_mode(PaletteOpenMode::BackgroundKeep);
    }

    /// `Ctrl+Shift+Enter` in the palette: open in a foreground new tab.
    fn palette_execute_selected_new_tab(&self) {
        self.palette_execute_selected_mode(PaletteOpenMode::NewTab);
    }

    /// `Alt+Enter` in the palette: open in a new foreground window.
    fn palette_execute_selected_new_window(&self) {
        self.palette_execute_selected_mode(PaletteOpenMode::NewWindow);
    }

    /// `Ctrl+Alt+Enter` in the palette: send a background tab to the MRU other
    /// window (keeping the palette open), or open a new window when none exists.
    fn palette_execute_selected_send_to_window(&self) {
        self.palette_execute_selected_mode(PaletteOpenMode::SendToWindow);
    }

    fn palette_execute_create(&self) {
        let create = self
            .palette_items
            .get_untracked()
            .iter()
            .find(|item| matches!(item.action, PaletteAction::Create { .. }))
            .map(|item| item.action.clone());
        if let Some(action) = create {
            self.execute_palette_action(action, PaletteOpenMode::Current);
        }
    }

    fn palette_execute_today(&self) {
        self.refresh_today();
        let date = iso_date(self.today.get_untracked());
        self.execute_palette_action(PaletteAction::Daily { date }, PaletteOpenMode::Current);
    }

    /// Whether `mode` keeps the palette open for the next consecutive open.
    /// Sending to another window keeps it open even when no other window
    /// exists yet and a new one is created: the source window's palette state
    /// is not disturbed.
    fn palette_mode_keeps_open(&self, mode: PaletteOpenMode) -> bool {
        matches!(
            mode,
            PaletteOpenMode::BackgroundKeep | PaletteOpenMode::SendToWindow
        )
    }

    /// The active page's target plus the title of its heading at `line`, used
    /// to open a palette heading jump in another tab or window.
    fn active_heading_target(&self, line: usize) -> Option<(String, String, String, String)> {
        let id = self.active_id_untracked()?;
        let buffer = self.buffer(&id)?;
        let outline = harmion_wiki_core::outline(&buffer.text.get_untracked());
        let item = outline.into_iter().find(|item| item.line == line)?;
        let (title, kind) = self
            .tab_for(&id)
            .map(|tab| (tab.title, tab.kind))
            .unwrap_or_else(|| (id.clone(), "page".to_owned()));
        Some((id, title, kind, item.title))
    }

    fn execute_palette_action(&self, action: PaletteAction, mode: PaletteOpenMode) {
        match action {
            PaletteAction::Page {
                id,
                title,
                kind,
                search,
            } => {
                let keep = self.palette_mode_keeps_open(mode);
                if !keep {
                    self.close_palette();
                }
                self.open_with_gesture(&id, &title, &kind, mode.link_gesture());
                if let Some(query) = search {
                    self.open_search_hit(&id, &query);
                }
            }
            PaletteAction::Daily { date } => {
                let keep = self.palette_mode_keeps_open(mode);
                if !keep {
                    self.close_palette();
                }
                self.open_daily_page(&date, mode.link_gesture());
            }
            PaletteAction::Create { title } => {
                let keep = self.palette_mode_keeps_open(mode);
                if !keep {
                    self.close_palette();
                }
                self.create_and_open(&title, mode.link_gesture());
            }
            PaletteAction::Settings => {
                self.close_palette();
                self.open_settings();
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
            PaletteAction::NewWindow => {
                self.close_palette();
                self.open_new_window();
            }
            PaletteAction::DetachTab => {
                self.close_palette();
                self.detach_active_tab();
            }
            PaletteAction::Shortcuts => {
                self.close_palette();
                self.open_shortcuts();
            }
            PaletteAction::Heading { line, .. } => {
                if mode == PaletteOpenMode::Current {
                    self.close_palette();
                    self.jump_to_heading(line);
                    return;
                }
                let Some((id, title, kind, heading)) = self.active_heading_target(line) else {
                    if !self.palette_mode_keeps_open(mode) {
                        self.close_palette();
                    }
                    return;
                };
                let heading_gesture = match mode {
                    PaletteOpenMode::Current => LinkGesture::Current,
                    PaletteOpenMode::BackgroundClose | PaletteOpenMode::BackgroundKeep => {
                        LinkGesture::BackgroundNew
                    }
                    PaletteOpenMode::NewTab => LinkGesture::NewTab,
                    PaletteOpenMode::NewWindow => LinkGesture::NewWindow,
                    PaletteOpenMode::SendToWindow => LinkGesture::SendToWindow,
                };
                let keep = self.palette_mode_keeps_open(mode);
                if !keep {
                    self.close_palette();
                }
                self.open_with_gesture_fragment(
                    &id,
                    &title,
                    &kind,
                    heading_gesture,
                    Some(&heading),
                );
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
        if self.active_id_untracked().as_deref() != Some(id)
            && let Some(index) = self.find_tab(id)
        {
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
            return;
        }
        let view_id = self
            .tabs
            .get_untracked()
            .get(self.active_index())
            .filter(|tab| tab.id == id)
            .map(|tab| tab.view_id.clone());
        if let Some(view_id) = view_id
            && let Some(fragment) = self
                .core
                .take_pending_fragment_for_view(self.window_id, &view_id)
        {
            self.apply_fragment(id, &fragment);
        }
    }

    /// Opens a page from a `Ctrl+K` body-search hit at its first match and
    /// marks that span briefly. A hit whose tab is not mounted yet keeps the
    /// request until the focus effect sees its editor.
    fn open_search_hit(&self, id: &str, query: &str) {
        *self.pending_search_jump.borrow_mut() = Some((id.to_owned(), query.to_owned()));
        self.apply_pending_search_jump(id);
    }

    fn apply_pending_search_jump(&self, id: &str) {
        if self.active_id_untracked().as_deref() != Some(id) {
            return;
        }
        let Some((pending_id, query)) = self.pending_search_jump.borrow().clone() else {
            return;
        };
        if pending_id != id {
            return;
        }
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let Some((_, view)) = self.view_for_id(id) else {
            return;
        };
        if view.host.get().is_none() {
            return;
        }
        self.pending_search_jump.borrow_mut().take();
        let text = buffer.text.get_untracked();
        let ranges = harmion_wiki_core::search_highlight(&text, &query);
        let Some(first) = ranges.first().map(|(start, end)| *start..*end) else {
            return;
        };
        self.find.highlights.set_if_changed(FindHighlights {
            matches: vec![first.clone()],
            active: Some(first.clone()),
        });
        // Selecting the match makes the editor keep the caret visible in its
        // scrolling page, which lands the view on the hit after the next
        // layout. The transient find highlight marks the span itself.
        view.editor.select(first.start, first.start);
        let state = self.clone();
        set_timeout(Duration::from_millis(1_200), move || {
            let highlights = state.find.highlights.get_untracked();
            if highlights.matches.len() == 1
                && highlights.matches[0] == first
                && highlights.active.as_ref() == Some(&first)
            {
                state
                    .find
                    .highlights
                    .set_if_changed(FindHighlights::default());
            }
        });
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
            *self.focused_document.borrow_mut() = Some(
                self.active_focus_key_untracked()
                    .unwrap_or_else(|| id.clone()),
            );
        }
    }

    fn frecency_pages(&self) -> Vec<Summary> {
        let now = unix_now();
        let entries = self.frecency.get_untracked();
        let mut pages: Vec<Summary> = self
            .summaries
            .get_untracked()
            .into_iter()
            .filter(is_normal_page)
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
        self.reset_property_forms();
        self.info_open.set(true);
    }

    fn close_info(&self) {
        self.property_edit_key.set(None);
        self.property_edit_draft.set(String::new());
        self.property_new_key.set(String::new());
        self.property_new_value.set(String::new());
        self.property_error.set(None);
        self.info_open.set(false);
        self.focus_active_editor();
    }

    fn reset_property_forms(&self) {
        self.property_edit_key.set(None);
        self.property_edit_draft.set(String::new());
        self.property_new_key.set(String::new());
        self.property_new_value.set(String::new());
        self.property_error.set(None);
    }

    fn start_property_edit(&self, key: &str) {
        let Some((value, _)) = self.inspector_user_property(key) else {
            return;
        };
        self.property_error.set(None);
        self.property_edit_draft.set(value);
        self.property_edit_key.set(Some(key.to_owned()));
    }

    fn cancel_property_edit(&self) {
        self.property_edit_key.set(None);
        self.property_edit_draft.set(String::new());
        self.property_error.set(None);
        self.info_overlay.focus();
    }

    fn finish_property_edit(&self, restore_overlay: bool) {
        self.property_edit_key.set(None);
        self.property_edit_draft.set(String::new());
        if restore_overlay {
            self.info_overlay.focus();
        }
    }

    /// The active page's `user.*` property value as editable text.
    fn inspector_user_property(&self, key: &str) -> Option<(String, String)> {
        let id = self.active_id_untracked()?;
        let buffer = self.buffer(&id)?;
        let info = buffer.info.get_untracked();
        let attribute = info.attributes.iter().find(|attribute| {
            is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key
        })?;
        Some((
            user_attribute_edit_value(&attribute.value),
            info_attribute_value(&attribute.value),
        ))
    }

    fn commit_property_edit(&self, key: &str) {
        self.commit_property_edit_inner(key, true);
    }

    fn blur_property_edit(&self, key: &str) {
        self.commit_property_edit_inner(key, false);
    }

    fn commit_property_edit_inner(&self, key: &str, restore_overlay: bool) {
        if self.property_edit_key.get_untracked().as_deref() != Some(key) {
            return;
        }
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let Some(buffer) = self.buffer(&id) else {
            return;
        };
        let info = buffer.info.get_untracked();
        let Some(current) = info.attributes.iter().find(|attribute| {
            is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key
        }) else {
            self.finish_property_edit(restore_overlay);
            return;
        };
        let draft = self.property_edit_draft.get_untracked();
        if draft == user_attribute_edit_value(&current.value) {
            self.finish_property_edit(restore_overlay);
            return;
        }
        let mut attributes = info.attributes.clone();
        if let Some(attribute) = attributes.iter_mut().find(|attribute| {
            is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key
        }) {
            attribute.value = serde_json::Value::String(draft);
        }
        let rev = buffer.rev.get();
        match self.save_page_attributes(&id, rev, &attributes) {
            Ok(()) => {
                self.property_error.set(None);
                self.finish_property_edit(restore_overlay);
            }
            Err(message) => self.property_error.set(Some(message)),
        }
    }

    fn delete_user_property(&self, key: &str) {
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let Some(buffer) = self.buffer(&id) else {
            return;
        };
        let info = buffer.info.get_untracked();
        let mut attributes = info.attributes.clone();
        let before = attributes.len();
        attributes.retain(|attribute| {
            !(is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key)
        });
        if attributes.len() == before {
            return;
        }
        self.property_error.set(None);
        if self.property_edit_key.get_untracked().as_deref() == Some(key) {
            self.property_edit_key.set(None);
        }
        let rev = buffer.rev.get();
        match self.save_page_attributes(&id, rev, &attributes) {
            Ok(()) => {
                self.property_error.set(None);
                self.info_overlay.focus();
            }
            Err(message) => self.property_error.set(Some(message)),
        }
    }

    fn add_user_property(&self) {
        let Some(key) = normalize_user_property_key(&self.property_new_key.get_untracked()) else {
            return;
        };
        let value = self.property_new_value.get_untracked();
        let Some(id) = self.active_id_untracked() else {
            return;
        };
        let Some(buffer) = self.buffer(&id) else {
            return;
        };
        let info = buffer.info.get_untracked();
        let mut attributes = info.attributes.clone();
        if let Some(attribute) = attributes.iter_mut().find(|attribute| {
            is_visible_property(&attribute.namespace, &attribute.key) && attribute.key == key
        }) {
            attribute.value = serde_json::Value::String(value);
        } else {
            attributes.push(Attribute {
                namespace: "user".to_owned(),
                key: key.clone(),
                value: serde_json::Value::String(value),
                extra: BTreeMap::new(),
            });
        }
        self.property_error.set(None);
        let rev = buffer.rev.get();
        match self.save_page_attributes(&id, rev, &attributes) {
            Ok(()) => {
                self.property_new_key.set(String::new());
                self.property_new_value.set(String::new());
                self.property_error.set(None);
                self.property_new_key_input.focus();
            }
            Err(message) => self.property_error.set(Some(message)),
        }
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
        self.reset_property_forms();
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

    fn close_rename_prompt(&self) {
        if self.rename_prompt.get_untracked().is_some() {
            self.rename_prompt.set(None);
        }
    }

    /// Pages (other than `source_id`) whose live or stored body currently
    /// contains a text reference to `old_title` outside code. Open buffers
    /// read their live text; closed pages are read from the source.
    fn title_reference_pages(
        &self,
        source_id: &str,
        old_title: &str,
        new_title: &str,
    ) -> Vec<String> {
        let mut candidates: BTreeSet<String> = BTreeSet::new();
        for id in self.buffers.borrow().keys() {
            if id != source_id {
                candidates.insert(id.clone());
            }
        }
        if let Some(buffer) = self.buffer(source_id) {
            for summary in buffer.links.get_untracked().backlinks {
                if summary.id != source_id {
                    candidates.insert(summary.id);
                }
            }
        }
        for summary in self.summaries.get_untracked() {
            if summary.id != source_id
                && (summary.excerpt.contains(old_title) || summary.title.contains(old_title))
            {
                candidates.insert(summary.id);
            }
        }
        let mut pages = Vec::new();
        for candidate in candidates {
            let body = if let Some(buffer) = self.buffer(&candidate) {
                buffer.text.get_untracked()
            } else {
                match self.source.workspace(&candidate) {
                    Ok(workspace) => workspace.page.body,
                    Err(_) => continue,
                }
            };
            if harmion_wiki_core::rewrite_title_links(&body, old_title, new_title).is_some() {
                pages.push(candidate);
            }
        }
        pages
    }

    /// `更新` in the rename prompt: rewrite and save every referencing page.
    /// Each page goes through the shared buffer/save pipeline. Async saves
    /// keep the prompt open until the effect polls their completion; an
    /// immediate source closes it right away and reports any failures.
    fn update_rename_backlinks(&self) {
        let Some(prompt) = self.rename_prompt.get_untracked() else {
            return;
        };
        if self.rename_pending.borrow().is_some() {
            return;
        }
        self.rename_updating.set(true);
        // Keep the temporary buffers opened for this batch alive until the
        // pending poll inspects their save results; a clean receipt would
        // otherwise release an unreferenced buffer before it is checked.
        let was_releasing = self.releasing.replace(true);
        let mut remaining = Vec::new();
        for page_id in &prompt.pages {
            let was_open = self.buffer(page_id).is_some();
            if !was_open && self.ensure_buffer_loaded(page_id).is_none() {
                remaining.push((page_id.clone(), false));
                continue;
            }
            let Some(buffer) = self.buffer(page_id) else {
                remaining.push((page_id.clone(), !was_open));
                continue;
            };
            let text = buffer.text.get_untracked();
            let Some(rewritten) =
                harmion_wiki_core::rewrite_title_links(&text, &prompt.old_title, &prompt.new_title)
            else {
                // The page changed since the prompt was built; nothing to do.
                if !was_open {
                    self.release_buffer_if_unused(page_id);
                }
                continue;
            };
            buffer.text.set(rewritten.clone());
            self.on_buffer_change(page_id, &rewritten);
            self.save_document_inner(page_id, false);
            remaining.push((page_id.clone(), !was_open));
        }
        *self.rename_pending.borrow_mut() = Some(RenamePending {
            prompt,
            remaining,
            failed: 0,
        });
        self.releasing.set(was_releasing);
        self.poll_rename_update();
    }

    fn poll_rename_update(&self) {
        let mut pending = match self.rename_pending.borrow_mut().take() {
            Some(pending) => pending,
            None => return,
        };
        let mut still = Vec::new();
        let mut release = Vec::new();
        for (id, opened) in pending.remaining.drain(..) {
            let Some(buffer) = self.buffer(&id) else {
                pending.failed += 1;
                continue;
            };
            let waiting = (buffer.pending_write.borrow().is_some() || self.pending_basis(&id))
                && buffer.save_error.get_untracked().is_none()
                && buffer.conflict.get_untracked().is_none()
                && buffer.load_error.get_untracked().is_none();
            if waiting {
                still.push((id, opened));
                continue;
            }
            let failed = buffer.dirty.get()
                || buffer.save_error.get_untracked().is_some()
                || buffer.conflict.get_untracked().is_some()
                || buffer.deleted.get()
                || buffer.load_error.get_untracked().is_some();
            if failed {
                pending.failed += 1;
            }
            if opened {
                release.push(id);
            }
        }
        pending.remaining = still;
        if !pending.remaining.is_empty() {
            *self.rename_pending.borrow_mut() = Some(pending);
            self.rename_updating.set(true);
            return;
        }
        self.rename_updating.set(false);
        self.refresh_after_rename_backlinks(&pending.prompt.source_id, &pending.prompt.pages);
        for id in release {
            self.release_buffer_if_unused(&id);
        }
        let total = pending.prompt.pages.len();
        if self.rename_prompt.get_untracked().is_some_and(|prompt| {
            prompt.source_id == pending.prompt.source_id
                && prompt.old_title == pending.prompt.old_title
        }) {
            self.rename_prompt.set(None);
        }
        if pending.failed > 0 {
            self.rename_notice.set(Some((
                pending.prompt.source_id.clone(),
                format!("{} ページを更新できませんでした", pending.failed),
            )));
        } else if total > 0 {
            self.show_rename_toast(format!("他 {total} ページの参照を更新しました"));
        }
    }

    /// Shows the quiet status line after the backlink update finishes and
    /// clears it after a moment, unless a newer notice replaced it.
    fn show_rename_toast(&self, message: String) {
        self.rename_toast.set(Some(message.clone()));
        let state = self.clone();
        set_timeout(Duration::from_millis(2_500), move || {
            if state.rename_toast.get_untracked().as_deref() == Some(message.as_str()) {
                state.rename_toast.set(None);
            }
        });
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
        // A previous title commit is waiting for this Content's body write or
        // for its `update_meta` response. Keep the newest title and let the
        // queue finish it with the revision/basis that response carries.
        if buffer.pending_title.borrow().is_some() || buffer.title_in_flight.get() {
            if let Some(pending) = buffer.pending_title.borrow_mut().as_mut() {
                pending.title = title.to_owned();
            } else {
                *buffer.pending_title.borrow_mut() = Some(PendingTitle {
                    title: title.to_owned(),
                    heading_old_body: None,
                    heading_title: None,
                });
            }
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
                let body_in_flight = self
                    .pending_write(id)
                    .is_some_and(|pending| pending.in_flight)
                    || self.pending_basis(id);
                if body_in_flight {
                    // The body save is owned by the worker. Do not send the
                    // metadata rename against the revision this plan will
                    // advance; finish it when the receipt arrives.
                    *buffer.pending_title.borrow_mut() = Some(PendingTitle {
                        title: title.to_owned(),
                        heading_old_body: Some(body),
                        heading_title: Some(title.to_owned()),
                    });
                    return;
                }
                if buffer.dirty.get() || buffer.save_error.get_untracked().is_some() {
                    // The body could not be saved. Cancel the autosave the
                    // heading rewrite scheduled and put the old heading back, so
                    // a later retry cannot save the new heading while the title
                    // metadata stays old. The revision is left alone: the retry
                    // must still see a concurrent update as a conflict.
                    self.revert_heading_rewrite(id, Some(&body));
                    return;
                }
            }
        }

        if self.pending_write(id).is_some() || self.pending_basis(id) {
            // A body plan is in flight (for example from autosave). Sending
            // `update_meta` now would check the old revision and self-conflict
            // when the plan commits first.
            *buffer.pending_title.borrow_mut() = Some(PendingTitle {
                title: title.to_owned(),
                heading_old_body: None,
                heading_title: None,
            });
            return;
        }
        self.apply_title_update(id, title, current, title_changed);
    }

    /// Restores the body heading after a failed heading save, cancels the
    /// autosave that the rewrite scheduled, and reports the title failure.
    fn revert_heading_rewrite(&self, id: &str, old_body: Option<&str>) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        if let Some(old_body) = old_body {
            let token = buffer.schedule_token.get().wrapping_add(1);
            buffer.schedule_token.set(token);
            buffer.restoring_text.set(true);
            buffer.text.set(old_body.to_owned());
            self.on_buffer_change(id, old_body);
            buffer.restoring_text.set(false);
            buffer.retry_delay_ms.set(AUTOSAVE_DELAY_MS);
        }
        buffer
            .title_error
            .set(Some("本文を保存できないため変更できません".to_owned()));
        self.status.set(self.source.status());
    }

    /// Finishes deferred title commits once their Content has no in-flight
    /// body plan. Called after every save event batch and before close checks.
    fn continue_pending_titles(&self) {
        let ids: Vec<String> = self
            .buffers
            .borrow()
            .iter()
            .filter(|(_, buffer)| buffer.pending_title.borrow().is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.continue_pending_title(&id);
        }
    }

    fn continue_pending_title(&self, id: &str) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let Some(mut pending) = buffer.pending_title.borrow().clone() else {
            return;
        };
        if buffer.title_in_flight.get() {
            return;
        }
        if self.pending_write(id).is_some() || self.pending_basis(id) {
            return;
        }
        if buffer.conflict.get_untracked().is_some() {
            // The body write conflicted; the shared conflict notice owns the
            // draft and no metadata rename is sent over it.
            *buffer.pending_title.borrow_mut() = None;
            return;
        }
        if buffer.deleted.get()
            || buffer.load_error.get_untracked().is_some()
            || buffer.save_error.get_untracked().is_some()
        {
            *buffer.pending_title.borrow_mut() = None;
            self.revert_heading_rewrite(id, pending.heading_old_body.as_deref());
            return;
        }
        if buffer.dirty.get() {
            // Newer input arrived while the previous plan was running; the
            // heading must be on the server before `update_meta`.
            self.save_document_inner(id, false);
            if buffer
                .pending_title
                .borrow()
                .as_ref()
                .is_none_or(|current| {
                    current.title != pending.title || current.heading_title != pending.heading_title
                })
            {
                // The nested pump pass already finished (or replaced) this
                // pending title.
                return;
            }
            if buffer.conflict.get_untracked().is_some() {
                *buffer.pending_title.borrow_mut() = None;
                return;
            }
            if self.pending_write(id).is_some() || self.pending_basis(id) {
                return;
            }
            if buffer.save_error.get_untracked().is_some() {
                *buffer.pending_title.borrow_mut() = None;
                self.revert_heading_rewrite(id, pending.heading_old_body.as_deref());
                return;
            }
        }
        // Keep the leading `# <title>` heading in step with the newest queued
        // title. This also repairs a title change queued while an earlier
        // `update_meta` was in flight.
        let body_now = buffer.text.get_untracked();
        let saved_title = buffer.saved_title.borrow().clone();
        let heading_from = pending.heading_title.clone().or_else(|| {
            (leading_title_heading(&body_now).as_deref() == Some(saved_title.as_str()))
                .then(|| saved_title.clone())
        });
        if let Some(from) = heading_from {
            if from != pending.title {
                if let Some(rewritten) = sync_title_heading(&body_now, &from, &pending.title) {
                    if pending.heading_old_body.is_none() {
                        pending.heading_old_body = Some(body_now);
                    }
                    pending.heading_title = Some(pending.title.clone());
                    *buffer.pending_title.borrow_mut() = Some(pending.clone());
                    buffer.text.set(rewritten.clone());
                    self.on_buffer_change(id, &rewritten);
                    self.save_document_inner(id, false);
                    if buffer
                        .pending_title
                        .borrow()
                        .as_ref()
                        .is_none_or(|current| {
                            current.title != pending.title
                                || current.heading_title != pending.heading_title
                        })
                    {
                        // The nested pump pass already applied this title.
                        return;
                    }
                    if buffer.conflict.get_untracked().is_some() {
                        *buffer.pending_title.borrow_mut() = None;
                        return;
                    }
                    if self.pending_write(id).is_some() || self.pending_basis(id) {
                        return;
                    }
                    if buffer.save_error.get_untracked().is_some() {
                        *buffer.pending_title.borrow_mut() = None;
                        self.revert_heading_rewrite(id, pending.heading_old_body.as_deref());
                        return;
                    }
                } else {
                    pending.heading_title = None;
                    *buffer.pending_title.borrow_mut() = Some(pending.clone());
                }
            } else {
                pending.heading_title = Some(from);
                *buffer.pending_title.borrow_mut() = Some(pending.clone());
            }
        }
        *buffer.pending_title.borrow_mut() = None;
        let old_title = buffer.saved_title.borrow().clone();
        let title_changed = pending.title != old_title;
        self.apply_title_update(id, &pending.title, old_title, title_changed);
    }

    /// Sends the metadata rename against the buffer's current revision and
    /// adopts the returned basis, so the following body plan uses the new edit
    /// token instead of the pre-rename one.
    fn apply_title_update(&self, id: &str, title: &str, old_title: String, title_changed: bool) {
        let Some(buffer) = self.buffer(id) else {
            return;
        };
        let rev = buffer.rev.get();
        let reference_pages = if title_changed {
            self.title_reference_pages(id, &old_title, title)
        } else {
            Vec::new()
        };
        buffer.title_in_flight.set(true);
        let result = self.source.update_title(id, rev, title);
        buffer.title_in_flight.set(false);
        match result {
            Ok(content) => {
                {
                    let identity = self.source.identity();
                    let mut log = self.write_log.borrow_mut();
                    log.record_body(&identity, id, &content.body);
                    log.record_version(&identity, id, &content.update_id);
                    if let Some(body_update_id) = &content.body_update_id {
                        log.record_body_version(&identity, id, body_update_id);
                    }
                }
                // update_meta bumps the revision even though the body is unchanged.
                buffer.rev.set(content.rev);
                *buffer.basis.borrow_mut() = WriteBasis {
                    edit_token: content.edit_token.clone(),
                    update_id: content.update_id.clone(),
                    body_update_id: content.body_update_id.clone(),
                };
                buffer
                    .basis_needs_check
                    .set(self.source.status() != Source::Server || content.edit_token.is_empty());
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
                self.rename_notice.set(None);
                if !reference_pages.is_empty() {
                    self.rename_prompt.set(Some(RenamePrompt {
                        source_id: id.to_owned(),
                        old_title: old_title.clone(),
                        new_title: content.title.clone(),
                        pages: reference_pages,
                    }));
                } else if self
                    .rename_prompt
                    .get_untracked()
                    .is_some_and(|prompt| prompt.source_id == id)
                {
                    self.rename_prompt.set(None);
                }
                // A title change may have arrived while this `update_meta`
                // was in flight; it now runs against the response's basis.
                self.continue_pending_title(id);
                self.release_buffer_if_unused(id);
            }
            Err(error) => {
                if let Some(buffer) = self.buffer(id)
                    && let Some(pending) = buffer.pending_title.borrow_mut().take()
                {
                    // A newer title was typed while the failed update was in
                    // flight; keep it in the draft instead of reverting it.
                    buffer.title_draft.set(pending.title);
                }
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
            case_sensitive: self.find.case_sensitive.get_untracked(),
            regex: self.find.regex.get_untracked(),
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
        if !self.find.open.get_untracked() {
            *self.find.origin.borrow_mut() = self.active_view().map(|(_, _, view)| {
                let scroll = view.scroll.scroll_offset();
                FindOrigin {
                    id: id.clone(),
                    selection: view.editor.with(|editor| editor.selection_range()),
                    scroll: (scroll.x, scroll.y),
                }
            });
        }
        self.find.focus_replace.set(replace_focus);
        self.find.focus_target.set(if replace_focus {
            FindFocus::Replace
        } else {
            FindFocus::Query
        });
        *self.find.tab.borrow_mut() = Some(id);
        self.find.open.set(true);
        self.recompute_find();
        let node = if replace_focus {
            self.find.replace_input
        } else {
            self.find.query_input
        };
        if node.get().is_some() {
            node.focus();
        }
    }

    /// Closes the find bar, clears its highlights and returns focus to the
    /// editor. With an active match the match stays selected; otherwise the
    /// caret and scroll from before the bar opened are restored.
    fn close_find(&self) {
        let origin = self.find.origin.borrow().clone();
        let active = self.find.highlights.get_untracked().active;
        self.hide_find();
        self.focus_active_editor();
        if let Some(range) = active {
            if let Some((_, _, view)) = self.active_view() {
                view.editor.select(range.start, range.end);
            }
            return;
        }
        let Some(origin) = origin else {
            return;
        };
        if self.active_id_untracked().as_deref() != Some(origin.id.as_str()) {
            return;
        }
        let Some((_, _, view)) = self.active_view() else {
            return;
        };
        if let Some((anchor, focus)) = origin.selection
            && view.editor.with(|editor| editor.selection_range()) != Some((anchor, focus))
        {
            view.editor.select(anchor, focus);
        }
        let (x, y) = anti_webui::core::tree::with_doc(|document| {
            (
                document.scale.px(origin.scroll.0),
                document.scale.px(origin.scroll.1),
            )
        });
        view.scroll.scroll_to_after_layout(x, y);
    }

    /// Hides the bar and clears page-specific match state without moving
    /// focus. Tab switches rely on their own focus effect for the new tab.
    fn hide_find(&self) {
        self.find.open.set(false);
        self.find.error.set(None);
        self.find.index.set(0);
        // The query and replacement are not persisted across closes: opening
        // the bar again starts from a clean search instead of resurrecting
        // the previous one.
        self.find.query.set(String::new());
        self.find.replace.set(String::new());
        *self.find.tab.borrow_mut() = None;
        *self.find.origin.borrow_mut() = None;
        self.find
            .highlights
            .set_if_changed(FindHighlights::default());
    }

    /// Restores focus after a find-bar control click. The click has already
    /// moved focus to the shell root, so use the surface that was focused
    /// before the click instead of whatever is focused now.
    fn restore_find_focus(&self) {
        match self.find.focus_target.get_untracked() {
            FindFocus::Query => self.find.query_input.focus(),
            FindFocus::Replace => self.find.replace_input.focus(),
            FindFocus::Editor => self.focus_active_editor(),
        }
    }

    fn set_find_query(&self, query: String) {
        self.find.query.set(query);
        self.find.index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    fn set_find_replace(&self, text: String) {
        self.find.replace.set(text);
    }

    fn toggle_find_case(&self) {
        self.find.case_sensitive.update(|on| *on = !*on);
        self.find.index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    fn toggle_find_regex(&self) {
        self.find.regex.update(|on| *on = !*on);
        self.find.index.set(0);
        self.recompute_find();
        self.scroll_to_active_find_match();
    }

    /// Recomputes the matches for the active page and publishes highlights.
    /// An invalid regex becomes a short error string, never a panic.
    fn recompute_find(&self) {
        if !self.find.open.get_untracked() {
            self.find.error.set_if_changed(None);
            self.find
                .highlights
                .set_if_changed(FindHighlights::default());
            return;
        }
        let query = self.find.query.get_untracked();
        let options = self.find_options();
        let text = self
            .active_id_untracked()
            .and_then(|id| self.buffer(&id))
            .map(|buffer| buffer.text.get_untracked())
            .unwrap_or_default();
        let (matches, error) = match find_page_matches(&text, &query, options) {
            Ok(matches) => (matches, None),
            Err(_) => (Vec::new(), Some(FIND_REGEX_ERROR.to_owned())),
        };
        let len = matches.len();
        let index = if len == 0 {
            0
        } else {
            self.find.index.get_untracked().min(len - 1)
        };
        self.find.index.set_if_changed(index);
        self.find.error.set_if_changed(error);
        let active = matches.get(index).cloned();
        self.find
            .highlights
            .set_if_changed(FindHighlights { matches, active });
    }

    /// Steps to the next (or previous) match, wrapping around, and scrolls
    /// the active page to it.
    fn find_step(&self, forward: bool) {
        self.recompute_find();
        let highlights = self.find.highlights.get_untracked();
        let len = highlights.matches.len();
        if len == 0 {
            return;
        }
        let current = self.find.index.get_untracked().min(len - 1);
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.find.index.set(next);
        let active = highlights.matches.get(next).cloned();
        self.find.highlights.set_if_changed(FindHighlights {
            matches: highlights.matches,
            active,
        });
        self.scroll_to_active_find_match();
    }

    fn scroll_to_active_find_match(&self) {
        let Some((_, _, view)) = self.active_view() else {
            return;
        };
        let Some(range) = self.find.highlights.get_untracked().active else {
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
        let Some(range) = self.find.highlights.get_untracked().active else {
            return;
        };
        let text = buffer.text.get_untracked();
        let query = self.find.query.get_untracked();
        let options = self.find_options();
        let replacement = self.find.replace.get_untracked();
        match replace_page_match(&text, range.clone(), &query, options, &replacement) {
            Ok(inserted) => {
                if inserted != text[range.clone()] {
                    let next_start = range.start + inserted.len();
                    view.editor.replace(range, &inserted);
                    self.recompute_find();
                    let matches = self.find.highlights.get_untracked().matches;
                    let index = matches
                        .iter()
                        .position(|candidate| candidate.start >= next_start)
                        .unwrap_or(0);
                    self.find.index.set(index);
                    let active = matches.get(index).cloned();
                    self.find
                        .highlights
                        .set_if_changed(FindHighlights { matches, active });
                    self.scroll_to_active_find_match();
                }
            }
            Err(_) => self.find.error.set(Some(FIND_REGEX_ERROR.to_owned())),
        }
    }

    /// Replaces every match as one undoable edit.
    fn find_replace_all(&self) {
        self.recompute_find();
        let Some((_, buffer, view)) = self.active_view() else {
            return;
        };
        let text = buffer.text.get_untracked();
        let query = self.find.query.get_untracked();
        let options = self.find_options();
        let replacement = self.find.replace.get_untracked();
        match replace_page_all(&text, &query, options, &replacement) {
            Ok(Some(next)) => {
                view.editor.replace(0..text.len(), &next);
                self.find.index.set(0);
                self.recompute_find();
                self.scroll_to_active_find_match();
            }
            Ok(None) => {}
            Err(_) => self.find.error.set(Some(FIND_REGEX_ERROR.to_owned())),
        }
    }

    /// Returns keyboard focus after a modal closes. The modal stack is checked
    /// first so closing one surface never focuses an editor behind another
    /// still-open modal; otherwise focus returns to the last editor handle
    /// (tab body or an in-place embed occurrence) and falls back to the active
    /// document's body editor.
    fn focus_active_editor(&self) {
        if self.shortcuts_open.get_untracked() {
            if self.shortcuts_overlay.get().is_some() {
                self.shortcuts_overlay.focus();
            }
            return;
        }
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
            self.focus_root_fallback();
            return;
        };
        let Some((buffer, view)) = self.view_for_id(&id) else {
            // A home tab (or a page without a view) has no editor of its own.
            // Focus must land on the shell root (not a removed modal input),
            // or Ctrl+K and the other shell shortcuts stop reaching
            // `handle_key` after a modal closes.
            self.focus_root_fallback();
            return;
        };
        if buffer.load_error.get_untracked().is_some() {
            self.focus_root_fallback();
            return;
        }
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
            *self.focused_document.borrow_mut() = Some(
                self.active_focus_key_untracked()
                    .unwrap_or_else(|| id.clone()),
            );
            return;
        }
        if view.host.get().is_some() {
            view.host.focus();
            *self.focused_document.borrow_mut() = Some(
                self.active_focus_key_untracked()
                    .unwrap_or_else(|| id.clone()),
            );
        } else {
            // The editor host is not mounted yet (or was unmounted while a
            // modal was open). Keep a focus target reserved so keys do not
            // fall into the unhandled UI wrapper with `focused = None`.
            self.focus_root_fallback();
        }
    }

    /// Schedules focus for the shell root and clears the remembered editor so
    /// the focus effect focuses the editor again once it mounts.
    fn focus_root_fallback(&self) {
        if self.root.get().is_some() {
            self.root.focus();
        }
        *self.focused_document.borrow_mut() = None;
    }

    /// Closes the full-screen attachment viewer and returns focus to the
    /// active document's editor (the overlay is about to be removed).
    fn close_lightbox(&self) {
        if self.lightbox.get_untracked().is_some() {
            self.lightbox.set(None);
            self.focus_active_editor();
        }
    }

    /// Advances the in-page menu generation (closing any open embed or
    /// attachment menu) and returns the new value for the menu being opened.
    fn claim_menu(&self) -> u64 {
        let next = self.menu_generation.get_untracked().wrapping_add(1);
        self.menu_generation.set(next);
        next
    }

    /// Closes every open in-page menu. Called for interactions outside a
    /// menu: any other click, Escape or key input, scrolling and menu actions
    /// that stop propagation.
    fn dismiss_menus(&self) {
        let next = self.menu_generation.get_untracked().wrapping_add(1);
        self.menu_generation.set(next);
        if self.tab_menu.get_untracked().is_some() {
            self.tab_menu.set(None);
        }
        if self.link_menu.get_untracked().is_some() {
            self.link_menu.set(None);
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
                .filter(|summary| is_normal_page(summary))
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
                        && bodies_match(&workspace.page.body, &buffer.saved_body.borrow())
                    {
                        continue;
                    }
                    if workspace.page.rev < buffer.rev.get() {
                        // The offline cache or a lagging snapshot is older than
                        // the revision this client already confirmed.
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

/// The title in the body's leading `# <title>` heading, when the first
/// non-empty line is one.
fn leading_title_heading(body: &str) -> Option<String> {
    for line in body.split_inclusive('\n') {
        let content = line.trim_end_matches('\n').trim_end_matches('\r');
        if content.trim().is_empty() {
            continue;
        }
        return content.strip_prefix("# ").map(str::to_owned);
    }
    None
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn unix_now_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

/// A fixed calendar date at local noon for date-only test clocks: noon is
/// after every selectable daily start hour, so the date is used unchanged.
#[cfg(test)]
fn date_at_noon(date: Date) -> OffsetDateTime {
    let offset = local_now().offset();
    date.midnight().assume_offset(offset) + time::Duration::hours(12)
}

/// The effective daily date for a local clock and start hour.
fn daily_date_from_now(now: &OffsetDateTime, start_hour: u8) -> Date {
    let local = iso_date(now.date());
    let daily = daily_date_for_time(&local, now.hour(), start_hour);
    parse_iso_date(&daily).unwrap_or_else(|| now.date())
}

fn parse_iso_date(value: &str) -> Option<Date> {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = value[0..4].parse().ok()?;
    let month = Month::try_from(value[5..7].parse::<u8>().ok()?).ok()?;
    let day: u8 = value[8..10].parse().ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// `user.daily-day-start-hour` from the settings Content in `summaries`.
/// Every Content that can carry Folio settings, in read priority order:
/// `kind=folio-settings` first (newest write first, then Content ID), then the
/// older title-`設定` pages (newest first). Several of these can exist after a
/// migration or when both Android and Desktop created one; reads merge them
/// key by key in this order and writes go to the first one.
fn settings_summaries(summaries: &[Summary]) -> Vec<&Summary> {
    let mut tagged: Vec<&Summary> = summaries
        .iter()
        .filter(|summary| summary.kinds.iter().any(|kind| kind == "folio-settings"))
        .collect();
    tagged.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut legacy: Vec<&Summary> = summaries
        .iter()
        .filter(|summary| {
            !summary.kinds.iter().any(|kind| kind == "folio-settings")
                && summary.is_page()
                && summary.title == "設定"
        })
        .collect();
    legacy.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    tagged.extend(legacy);
    tagged
}

/// One `user.*` setting merged over every settings candidate. The legacy
/// `wiki.daily-template` is still accepted for the daily template.
fn settings_attribute_string(summaries: &[Summary], key: &str) -> Option<String> {
    for summary in settings_summaries(summaries) {
        let value = attribute_string(&summary.attributes, "user", key).or_else(|| {
            (key == "daily-template")
                .then(|| attribute_string(&summary.attributes, "wiki", key))
                .flatten()
        });
        if let Some(value) = value {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn daily_start_hour_for_summaries(summaries: &[Summary]) -> u8 {
    let value = settings_attribute_string(summaries, "daily-day-start-hour");
    daily_start_hour(value.as_deref())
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

/// Milliseconds until the next daily date boundary at `start_hour` local time.
fn millis_until_next_daily_start(start_hour: u8) -> u64 {
    let now = local_now();
    let boundary = now.date().midnight().assume_offset(now.offset())
        + time::Duration::hours(i64::from(start_hour.min(6)));
    let next = if boundary > now {
        boundary
    } else {
        boundary + time::Duration::days(1)
    };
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

/// The `folio-settings` Content carries the same `wiki.schema = 1` marker as
/// the Android app's created pages, so both apps read and write one format.
fn ensure_settings_schema(attributes: &mut Vec<Attribute>) {
    if !attributes
        .iter()
        .any(|attribute| attribute.namespace == "wiki" && attribute.key == "schema")
    {
        attributes.insert(
            0,
            Attribute {
                namespace: "wiki".to_owned(),
                key: "schema".to_owned(),
                value: serde_json::json!(1),
                extra: BTreeMap::new(),
            },
        );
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
    let scroll_state = state.clone();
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
    // Track the most-recently-focused window for the smart send-to-window
    // operations. Each window has its own activity signal; touching it while
    // active moves this window to the front of the shared MRU list.
    let focus_order_state = state.clone();
    effect(move || {
        if window_active() {
            focus_order_state
                .core
                .note_window_focus(focus_order_state.window_id);
        }
    });
    let window_width = signal(0.0_f32);
    let window_height = signal(0.0_f32);
    let find_width = window_width;
    let root = div()
        .w_full()
        .h_full()
        .on_resized(move |width, height| {
            window_width.set_if_changed(width);
            window_height.set_if_changed(height);
        })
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
            // preventing the click that landed on the page behind it. The
            // rename prompt stays until its explicit dismissals.
            status_click_state.dismiss_menus();
            if status_click_state.status_open.get_untracked() {
                status_click_state.close_status();
            }
        })
        .on_scroll(move |_| {
            // Any scroll under the pointer puts an open menu away with the
            // content it was anchored to.
            scroll_state.dismiss_menus();
        })
        // Mouse side buttons use the same navigation history as Alt+Left/Right
        // (X11/Wayland report BTN_SIDE and BTN_EXTRA as Other(0x113/0x114)).
        .on_aux_click(move |event| {
            mouse_state.dismiss_menus();
            match event.button {
                Some(PointerButton::Other(0x113)) => {
                    event.stop_propagation();
                    mouse_state.back();
                }
                Some(PointerButton::Other(0x114)) => {
                    event.stop_propagation();
                    mouse_state.forward();
                }
                _ => {}
            }
        })
        .child(top_bar(state))
        .child(body_area(state))
        .child(dyn_view({
            let state = state.clone();
            move || find_bar(&state, find_width)
        }))
        .child(status_trigger(state))
        .child(dyn_view({
            let state = state.clone();
            move || {
                let Some(message) = state.rename_toast.get() else {
                    return div().into_view();
                };
                div()
                    .absolute()
                    .left(0.0_f32)
                    .right(0.0_f32)
                    .bottom(24.0_f32)
                    .flex()
                    .justify_center()
                    .pointer_events_none()
                    .child(
                        div()
                            .px(14.0_f32)
                            .py(8.0_f32)
                            .rounded(RADIUS_CONTROL)
                            .bg(ELEVATED)
                            .border(1.0_f32)
                            .border_color(HAIRLINE)
                            .child(
                                text(message)
                                    .font_family(sans.as_str())
                                    .text_size(TYPE_CAPTION)
                                    .text_color(TEXT_MUTED),
                            ),
                    )
                    .into_view()
            }
        }))
        .child({
            let create_state = state.clone();
            let on_create: Rc<dyn Fn(&str)> =
                Rc::new(move |title| create_state.completion_create_page(title));
            completion_popup_view(
                state.completion.clone(),
                window_width,
                window_height,
                on_create,
            )
        })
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
            let height = window_height;
            let width = window_width;
            move || crate::folio_settings::settings_view(&state, height, width)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || shortcuts_view(&state)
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
        let tabs = focus_state.tabs.get();
        let active = focus_state.active.get();
        let Some(tab) = tabs.get(active.min(tabs.len().saturating_sub(1))) else {
            // No tab owns focus. Keep the shell root focused so `Ctrl+K` and
            // the other shell shortcuts still reach `handle_key`; leaving
            // focus on `None` would route keys to the unhandled Ui wrapper.
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            return;
        };
        let id = tab.id.clone();
        let view_key = format!("{}@{}", tab.id, tab.view_id);
        if focus_state.focused_document.borrow().as_deref() == Some(view_key.as_str()) {
            return;
        }
        let Some((buffer, view)) = focus_state.view_for_id(&id) else {
            if is_home_id(&id) {
                focus_state.apply_pending_scroll(&id);
            }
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
            focus_state.apply_pending_search_jump(&id);
            *focus_state.focused_document.borrow_mut() = Some(view_key);
        } else {
            // The row is not mounted yet; move focus to the shell root while
            // waiting for the host signal, so shortcuts keep working.
            if focus_state.root.get().is_some() {
                focus_state.root.focus();
            }
            *focus_state.focused_document.borrow_mut() = None;
        }
    });
    // The rename prompt belongs to one page and closes when its tab is left.
    let prompt_tab_state = state.clone();
    effect(move || {
        let active = prompt_tab_state.active_id();
        if let Some(prompt) = prompt_tab_state.rename_prompt.get()
            && active.as_deref() != Some(prompt.source_id.as_str())
        {
            prompt_tab_state.rename_prompt.set(None);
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
        if !find_focus_state.find.open.get() {
            return;
        }
        let replace = find_focus_state.find.focus_replace.get();
        let node = if replace {
            find_focus_state.find.replace_input
        } else {
            find_focus_state.find.query_input
        };
        if node.get().is_some() {
            node.focus();
        }
    });
    let find_refresh_state = state.clone();
    effect(move || {
        let open = find_refresh_state.find.open.get();
        let active = find_refresh_state.active_id();
        if !open {
            return;
        }
        // The find bar is per page. Switching tabs (or navigating the current
        // tab to another page, including home) hides it instead of leaving
        // old matches, counts or highlights attached to the new page.
        let opened_for = find_refresh_state.find.tab.borrow().clone();
        if opened_for.as_deref() != active.as_deref() {
            find_refresh_state.hide_find();
            return;
        }
        if let Some(id) = active.as_deref()
            && let Some(buffer) = find_refresh_state.buffer(id)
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
    let shortcuts_focus_state = state.clone();
    effect(move || {
        if shortcuts_focus_state.shortcuts_open.get()
            && shortcuts_focus_state.shortcuts_overlay.get().is_some()
        {
            shortcuts_focus_state.shortcuts_overlay.focus();
        }
    });
    let delete_focus_state = state.clone();
    effect(move || {
        if delete_focus_state.delete_open.get() && delete_focus_state.delete_overlay.get().is_some()
        {
            delete_focus_state.delete_overlay.focus();
        }
    });
    let settings_focus_state = state.clone();
    effect(move || {
        let _ = settings_focus_state.summaries.get();
        if settings_focus_state.settings.open.get()
            && settings_focus_state.settings.overlay.get().is_some()
        {
            let overlay = settings_focus_state.settings.overlay;
            let inside = anti_webui::core::tree::with_doc(|document| {
                let Some(root) = overlay.get() else {
                    return false;
                };
                let Some(focused) = document.state.focused else {
                    return false;
                };
                let mut current = Some(focused);
                while let Some(node) = current {
                    if node == root {
                        return true;
                    }
                    current = document.nodes.get(node).and_then(|node| node.parent);
                }
                false
            });
            if !inside {
                overlay.focus();
            }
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
                    tabs.into_iter().map(|tab| tab.view_id).collect()
                } else {
                    Vec::new()
                }
            },
            |view_id: &String| view_id.clone(),
            {
                let state = state.clone();
                move |view_id: String| tab_entry(&state, &view_id)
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
    let bar_visibility = state.clone();
    let chrome_visibility = state.clone();
    let chrome = div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .px(16.0_f32)
        .pt(2.0_f32)
        .gap(8.0_f32)
        .on_hover(move |inside| hover_changed(&hover_state, inside))
        .dyn_style(move |style| {
            let tabs = chrome_visibility.tabs.get().len();
            let notice = chrome_visibility.refresh_error.get().is_some()
                || chrome_visibility.new_page_error.get().is_some()
                || chrome_visibility.attachment_error.get().is_some();
            if tabs > 1 || notice {
                style
            } else {
                let mut hidden = style;
                hidden.display = Some(Display::None);
                hidden
            }
        })
        .child(nav)
        .child(tabs)
        .child(notices);
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        // The tab bar is chrome: its titles, notices and button glyphs must
        // never start a document text selection while dragging or clicking.
        .select_none()
        .dyn_style(move |style| {
            let tabs = bar_visibility.tabs.get().len();
            let notice = bar_visibility.refresh_error.get().is_some()
                || bar_visibility.new_page_error.get().is_some()
                || bar_visibility.attachment_error.get().is_some();
            let mut style = style;
            if tabs > 1 || notice {
                style.height = Some(Length::Px(TOP_BAR_HEIGHT));
            } else {
                // With one tab the hidden tab bar leaves no top reservation.
                style.height = Some(Length::Px(0.0));
            }
            style
        })
        .child(chrome)
        .child(dyn_view({
            let state = state.clone();
            move || tab_menu_view(&state)
        }))
        .child(dyn_view({
            let state = state.clone();
            move || link_menu_view(&state)
        }))
}

fn tab_entry(state: &FolioState, view_id: &str) -> Div {
    let hovered = signal(false);
    let title_state = state.clone();
    let title_view = view_id.to_owned();
    let title = text(move || {
        let title = title_state
            .tabs
            .get()
            .into_iter()
            .find(|tab| tab.view_id == title_view)
            .map(|tab| tab.title)
            .unwrap_or_default();
        // Tab inner width: 180 max - 12 left/right padding - 28 close - 6 gap.
        fit_chars(&title, 124.0, TYPE_SMALL)
    })
    .flex_1()
    .min_w(0.0_f32)
    .overflow_clip()
    .whitespace_nowrap()
    .font_family(sans())
    .text_size(TYPE_SMALL)
    .font_weight(FontWeight::SEMIBOLD)
    .dyn_style({
        let state = state.clone();
        let view_id = view_id.to_owned();
        move |style| {
            let active = state.active_view_id().as_deref() == Some(view_id.as_str());
            style.text_color(if active { TEXT } else { TEXT_MUTED })
        }
    });
    let close_state = state.clone();
    let close_view = view_id.to_owned();
    let close_visible_state = state.clone();
    let close_visible_view = view_id.to_owned();
    let close_inner = show(
        move || {
            close_visible_state.active_view_id().as_deref() == Some(close_visible_view.as_str())
                || hovered.get()
        },
        move || {
            let close_state = close_state.clone();
            let close_view = close_view.clone();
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
                    close_state.close_tab_by_view_id(&close_view);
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
    let click_view = view_id.to_owned();
    let menu_state = state.clone();
    let menu_view = view_id.to_owned();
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
            let view_id = view_id.to_owned();
            move |style| {
                let active = state.active_view_id().as_deref() == Some(view_id.as_str());
                style.bg(if active {
                    SURFACE_RAISED
                } else {
                    Color::TRANSPARENT
                })
            }
        })
        .on_click(move |_| click_state.switch_to_view_id(&click_view))
        .on_aux_click(move |event| {
            if matches!(event.button, Some(PointerButton::Secondary)) {
                event.stop_propagation();
                menu_state.dismiss_menus();
                menu_state.tab_menu.set(Some(TabMenu {
                    view_id: menu_view.clone(),
                    x: event.position.x,
                    y: event.position.y,
                }));
            }
        })
        .child(title)
        .child(close)
}

/// The body link's right-click menu: open this link in a fresh window.
fn link_menu_view(state: &FolioState) -> View {
    let Some(menu) = state.link_menu.get() else {
        return div().into_view();
    };
    let click_state = state.clone();
    let item = div()
        .h(30.0_f32)
        .px(10.0_f32)
        .flex()
        .items_center()
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Menu).label("リンクのメニュー"))
        .on_click(move |event| {
            event.stop_propagation();
            let Some(mut menu) = click_state.link_menu.get_untracked() else {
                return;
            };
            click_state.link_menu.set(None);
            menu.activation.gesture = LinkGesture::NewWindow;
            click_state.activate_link(&menu.activation);
        })
        .child(
            text("新しいウィンドウで開く")
                .font_family(sans())
                .text_size(TYPE_DETAIL)
                .text_color(TEXT),
        );
    div()
        .absolute()
        .left(menu.x)
        .top(menu.y + 2.0_f32)
        .z_index(50)
        .p(4.0_f32)
        .bg(ELEVATED)
        .border(1.0_f32)
        .border_color(HAIRLINE)
        .rounded(RADIUS_CONTROL)
        .shadow_lg()
        .on_click(|event| event.stop_propagation())
        .child(item)
        .into_view()
}

/// The tab's right-click menu: one action that moves this tab into a window
/// of its own.
fn tab_menu_view(state: &FolioState) -> View {
    let Some(menu) = state.tab_menu.get() else {
        return div().into_view();
    };
    let click_state = state.clone();
    let view_id = menu.view_id;
    let item = div()
        .h(30.0_f32)
        .px(10.0_f32)
        .flex()
        .items_center()
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Menu).label("タブのメニュー"))
        .on_click(move |event| {
            event.stop_propagation();
            click_state.tab_menu.set(None);
            click_state.detach_tab_by_view_id(&view_id);
        })
        .child(
            text("別ウィンドウへ切り出す")
                .font_family(sans())
                .text_size(TYPE_DETAIL)
                .text_color(TEXT),
        );
    div()
        .absolute()
        .left(menu.x)
        .top(menu.y + 2.0_f32)
        .z_index(50)
        .p(4.0_f32)
        .bg(ELEVATED)
        .border(1.0_f32)
        .border_color(HAIRLINE)
        .rounded(RADIUS_CONTROL)
        .shadow_lg()
        .on_click(|event| event.stop_propagation())
        .child(item)
        .into_view()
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
        .dyn_style(|style| {
            if window_active() {
                style
            } else {
                let mut hidden = style;
                hidden.display = Some(Display::None);
                hidden
            }
        })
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
        move || -> Vec<(String, String)> {
            items_state
                .tabs
                .get()
                .into_iter()
                .map(|tab| (tab.id, tab.view_id))
                .collect()
        },
        |(id, view_id): &(String, String)| format!("{id}@{view_id}"),
        {
            let state = state.clone();
            move |(id, view_id): (String, String)| document_row(&state, &id, &view_id)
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

fn document_row(state: &FolioState, id: &str, view_id: &str) -> Div {
    let Some(tab) = state
        .tabs
        .get_untracked()
        .into_iter()
        .find(|tab| tab.id == id && tab.view_id == view_id)
    else {
        // The row outlived its tab for one reactive batch.
        return div().hidden();
    };
    if is_home_id(id) {
        return home_row(state, id);
    }
    let Some(buffer) = state.buffer(id) else {
        return div().hidden();
    };
    let active_state = state.clone();
    let active_view = view_id.to_owned();
    let row = div()
        .w_full()
        .flex_1()
        .min_h(0.0_f32)
        .overflow_y_scroll()
        .dyn_style(move |style| {
            if active_state.active_view_id().as_deref() == Some(active_view.as_str()) {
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
    let folded = tab.folded;
    let view = buffer.view(view_id);
    let row = row.node_ref(view.scroll);
    let editor = editor_area(
        state,
        id,
        buffer.clone(),
        view,
        view_id.to_owned(),
        breakout,
        folded,
    );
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
            link_rows(&links, &body, &summaries, &titles, &own_title, &|id| {
                rows_state.thumbnail_for(id)
            })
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

/// Whether two bodies are the same stored body. The server normalizes the
/// trailing newline on save; a receipt must not rewrite the editor text just
/// because it added that canonical newline, which would make the layout jump
/// after every edit.
fn bodies_match(left: &str, right: &str) -> bool {
    harmion_wiki_core::normalize_body(left) == harmion_wiki_core::normalize_body(right)
}

/// A file name safe to use as one component under the download or temp
/// directory. Anything with a path component is reduced to its last name.
fn safe_attachment_name(name: &str) -> String {
    std::path::Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .map(str::to_owned)
        .unwrap_or_else(|| "attachment".to_owned())
}

/// A path under `dir` that does not overwrite an existing file.
fn unique_attachment_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let name = safe_attachment_name(name);
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }
    let path = std::path::Path::new(&name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("attachment");
    let extension = path.extension().and_then(|extension| extension.to_str());
    (1..)
        .map(|index| match extension {
            Some(extension) => dir.join(format!("{stem} ({index}).{extension}")),
            None => dir.join(format!("{stem} ({index})")),
        })
        .find(|candidate| !candidate.exists())
        .expect("a free file name exists")
}

fn write_unique_attachment(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("保存先を作成できません: {error}"))?;
    let path = unique_attachment_path(dir, name);
    std::fs::write(&path, bytes).map_err(|error| format!("画像を保存できません: {error}"))?;
    Ok(path)
}

fn downloads_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("XDG_DOWNLOAD_DIR")
        && !dir.trim().is_empty()
    {
        return std::path::PathBuf::from(dir);
    }
    std::env::var("HOME")
        .map(|home| std::path::PathBuf::from(home).join("Downloads"))
        .unwrap_or_else(|_| std::env::temp_dir())
}

fn copy_attachment_to_clipboard(bytes: &[u8], media_type: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    let mime = if media_type.starts_with("image/") {
        media_type
    } else {
        "image/png"
    };
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("画像をクリップボードへコピーできません: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(bytes)
            .map_err(|error| format!("画像をクリップボードへコピーできません: {error}"))?;
    }
    let _ = child.wait();
    Ok(())
}

/// The image MIME type to paste, preferring PNG/JPEG/WebP/GIF over any other
/// image type the clipboard advertises.
fn select_clipboard_image_type(list: &str) -> Option<String> {
    let types: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    for preferred in [
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/gif",
        "image/svg+xml",
    ] {
        if types
            .iter()
            .any(|media| media.eq_ignore_ascii_case(preferred))
        {
            return Some(preferred.to_owned());
        }
    }
    types
        .into_iter()
        .find(|media| media.to_ascii_lowercase().starts_with("image/"))
        .map(str::to_owned)
}

fn clipboard_image_name(media_type: &str) -> String {
    let extension = match media_type.to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "png",
    };
    format!("clipboard.{extension}")
}

/// Runs one clipboard command. `Ok(None)` means the program ran but reported
/// no usable clipboard (not an error the user needs to see); `Err` carries a
/// failure worth notifying about, including a missing clipboard tool only
/// when the caller asked for data after seeing an image type.
fn clipboard_command(
    program: &str,
    args: &[&str],
    missing_is_no_image: bool,
) -> Result<Option<Vec<u8>>, String> {
    use std::process::{Command, Stdio};
    match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => Ok(Some(output.stdout)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && missing_is_no_image => {
            Ok(None)
        }
        Err(error) => Err(format!("{program}: {error}")),
    }
}

/// Probes one clipboard backend (Wayland `wl-paste` or X11 `xclip`).
fn probe_clipboard_backend<F>(list: (&str, &[&str]), fetch: F) -> ClipboardImage
where
    F: Fn(&str) -> Result<Option<Vec<u8>>, String>,
{
    let (program, args) = list;
    let types = match clipboard_command(program, args, true) {
        Ok(Some(types)) => types,
        Ok(None) => return ClipboardImage::None,
        Err(error) => {
            eprintln!("wiki-gui: clipboard probe failed: {error}");
            return ClipboardImage::Error("画像をクリップボードから取得できません".to_owned());
        }
    };
    let Some(media_type) = select_clipboard_image_type(&String::from_utf8_lossy(&types)) else {
        return ClipboardImage::None;
    };
    let bytes = match fetch(&media_type) {
        Ok(Some(bytes)) if !bytes.is_empty() => bytes,
        Ok(Some(_)) => {
            return ClipboardImage::Error("画像をクリップボードから取得できません".to_owned());
        }
        Ok(None) => {
            return ClipboardImage::Error("画像をクリップボードから取得できません".to_owned());
        }
        Err(error) => {
            eprintln!("wiki-gui: clipboard image read failed: {error}");
            return ClipboardImage::Error("画像をクリップボードから取得できません".to_owned());
        }
    };
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return ClipboardImage::Error("10 MiB を超えています".to_owned());
    }
    ClipboardImage::Image {
        name: clipboard_image_name(&media_type),
        media_type,
        bytes,
    }
}

/// Reads an image from the system clipboard, compatible with the existing
/// `wl-copy` image copy path. Wayland is tried first when available, then
/// X11. No image (or no clipboard tool) leaves Ctrl+V on the normal text paste
/// path; a detected image that cannot be read becomes an error notice.
fn read_clipboard_image() -> ClipboardImage {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    let x11 = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
    let mut failure = None;
    if wayland {
        let image = probe_clipboard_backend(("wl-paste", &["--list-types"]), |media| {
            clipboard_command("wl-paste", &["--no-newline", "--type", media], false)
        });
        match image {
            ClipboardImage::Image { .. } => return image,
            ClipboardImage::Error(message) => failure = Some(message),
            ClipboardImage::None => {}
        }
    }
    if x11 {
        let image = probe_clipboard_backend(
            ("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"]),
            |media| {
                clipboard_command(
                    "xclip",
                    &["-selection", "clipboard", "-t", media, "-o"],
                    false,
                )
            },
        );
        match image {
            ClipboardImage::Image { .. } => return image,
            ClipboardImage::Error(message) => {
                if failure.is_none() {
                    failure = Some(message);
                }
            }
            ClipboardImage::None => {}
        }
    }
    match failure {
        Some(message) => ClipboardImage::Error(message),
        None => ClipboardImage::None,
    }
}

fn save_attachment_as(name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let name = safe_attachment_name(name);
    let downloads = downloads_dir();
    let default_path = unique_attachment_path(&downloads, &name);
    let dialogs: [(&str, Vec<String>); 2] = [
        (
            "zenity",
            vec![
                "--file-selection".to_owned(),
                "--save".to_owned(),
                "--confirm-overwrite".to_owned(),
                format!("--filename={}", default_path.display()),
            ],
        ),
        (
            "kdialog",
            vec![
                "--getsavefilename".to_owned(),
                default_path.display().to_string(),
            ],
        ),
    ];
    for (program, args) in dialogs {
        let Ok(child) = Command::new(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            let Ok(output) = child.wait_with_output() else {
                return;
            };
            if !output.status.success() {
                return;
            }
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if path.is_empty() {
                return;
            }
            if let Err(error) = std::fs::write(&path, bytes) {
                eprintln!("wiki-gui: 画像を保存できません: {error}");
            }
        });
        return Ok(());
    }
    write_unique_attachment(&downloads, &name, bytes).map(|_| ())
}

fn open_attachment_externally(name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let dir =
        std::env::temp_dir().join(format!("harmion-folio-attachments-{}", std::process::id()));
    let path = write_unique_attachment(&dir, name, bytes)?;
    Command::new("xdg-open")
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("外部アプリで開けません: {error}"))?;
    Ok(())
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

fn page_card(
    summary: &Summary,
    titles: &BTreeMap<String, String>,
    thumbnail: Option<Arc<[u8]>>,
) -> PageCard {
    let missing = summary.id.starts_with("missing:");
    PageCard {
        id: summary.id.clone(),
        title: summary.title.clone(),
        excerpt: if missing {
            String::new()
        } else {
            encode_card_excerpt(&summary.excerpt, &|id| titles.get(id).cloned())
        },
        image: summary
            .thumbnail
            .as_ref()
            .map(|id| crate::folio_cards::CardImage {
                id: Some(id.clone()),
                bytes: thumbnail,
            }),
        missing,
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
    thumbnail: &dyn Fn(&str) -> Option<Arc<[u8]>>,
) -> LinkRows {
    let direct: Vec<PageCard> = links
        .outgoing
        .iter()
        .map(|summary| {
            let bytes = summary.thumbnail.as_deref().and_then(thumbnail);
            page_card(summary, titles, bytes)
        })
        .collect();
    let backlinks: Vec<PageCard> = links
        .backlinks
        .iter()
        .map(|summary| {
            let bytes = summary.thumbnail.as_deref().and_then(thumbnail);
            page_card(summary, titles, bytes)
        })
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
            let bytes = hop.target.thumbnail.as_deref().and_then(thumbnail);
            row.children.push(page_card(&hop.target, titles, bytes));
        } else {
            let via_bytes = hop.via.thumbnail.as_deref().and_then(thumbnail);
            let target_bytes = hop.target.thumbnail.as_deref().and_then(thumbnail);
            rows.push(TwoHopRow {
                anchor: page_card(&hop.via, titles, via_bytes),
                children: vec![page_card(&hop.target, titles, target_bytes)],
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
    {
        let pending_state = state.clone();
        let pending_id = id.to_owned();
        effect(move || {
            let _ = scroll.get();
            pending_state.apply_pending_scroll(&pending_id);
        });
    }
    let visible = signal(HOME_PAGE_LIMIT);
    let content_height = signal(f32::INFINITY);
    let load_state = state.clone();
    let load_more: Rc<dyn Fn()> = Rc::new(move || {
        let total = home_pages(&load_state).len();
        if visible.get_untracked() < total {
            visible.update(|value| *value = value.saturating_add(HOME_PAGE_LIMIT));
        }
    });
    let scroll_load = load_more.clone();
    let scroll_node = scroll;
    let row_resize_load = load_more.clone();
    let row = div()
        .node_ref(scroll)
        .w_full()
        .flex_1()
        .min_h(0.0_f32)
        .overflow_y_scroll()
        .on_scrolled(move |point| {
            let near_bottom = scroll_node.get().is_some_and(|node| {
                anti_webui::core::tree::with_doc(|document| {
                    let Some(node) = document.nodes.get(node) else {
                        return false;
                    };
                    let pad = node.padding_abs();
                    let max_scroll = (node.content_size.height - pad.height).max(0);
                    let remaining = document.scale.to_logical(max_scroll as f32) - point.y;
                    let viewport = document.scale.to_logical(node.rect.height as f32);
                    remaining <= (viewport * 1.5).max(200.0)
                })
            });
            if near_bottom {
                scroll_load();
            }
        })
        .on_resized(move |_, viewport| {
            if content_height.get_untracked() <= viewport + 1.0 {
                row_resize_load();
            }
        })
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
    let cards_visible = visible;
    let cards = move || {
        let pages = home_pages(&cards_state);
        let limit = cards_visible.get();
        let titles = cards_state.current_display_titles();
        let shown: Vec<&Summary> = pages.iter().take(limit).collect();
        *cards_ids.borrow_mut() = shown.iter().map(|summary| summary.id.clone()).collect();
        shown
            .into_iter()
            .map(|summary| {
                let bytes = summary
                    .thumbnail
                    .as_deref()
                    .and_then(|id| cards_state.thumbnail_for(id));
                page_card(summary, &titles, bytes).card()
            })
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
    let fill_load = load_more.clone();
    row.child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .pt(16.0_f32)
            .pb(120.0_f32)
            .gap(16.0_f32)
            .on_resized(move |_, height| {
                content_height.set_if_changed(height);
                let viewport = scroll
                    .logical_rect()
                    .map(|rect| rect.height)
                    .unwrap_or(f32::INFINITY);
                if height <= viewport + 1.0 {
                    fill_load();
                }
            })
            .child(home_header(state))
            .child(grid),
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
            HomeSort::Updated,
            icons::SORT,
            "更新順",
        ))
        .child(home_sort_button(
            state,
            HomeSort::Frecency,
            icons::HISTORY,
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
                    .text_color(TEXT)
                    .whitespace_nowrap(),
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

/// The home's pages in the selected order. Updated orders by the last-write
/// timestamp while keeping the incoming order for ties (an older server that
/// omits `updated_at` leaves every value at zero, so the list order remains
/// the fallback); linked sorts by total link count; orphan keeps only pages
/// with no backlinks.
fn is_normal_page(summary: &Summary) -> bool {
    summary.is_page() && !summary.kinds.iter().any(|kind| kind == "folio-settings")
}

fn home_pages(state: &FolioState) -> Vec<Summary> {
    let mut pages: Vec<Summary> = state
        .summaries
        .get()
        .into_iter()
        .filter(is_normal_page)
        .collect();
    match state.home_sort.get() {
        HomeSort::Updated => pages.sort_by_key(|page| std::cmp::Reverse(page.updated_at)),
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
        focus_state.find.focus_target.set(FindFocus::Editor);
    });
    let candidate_state = state.clone();
    let candidates: Rc<dyn Fn() -> Vec<LinkCompletionCandidate>> = Rc::new(move || {
        candidate_state
            .summaries
            .get_untracked()
            .into_iter()
            .filter(|summary| {
                summary.is_page() && !summary.kinds.iter().any(|kind| kind == "folio-settings")
            })
            .map(|summary| {
                let link_count = summary.link_count();
                LinkCompletionCandidate {
                    id: summary.id,
                    title: summary.title,
                    updated_at: summary.updated_at,
                    link_count,
                }
            })
            .collect()
    });
    let create_state = state.clone();
    let create_callback: Rc<dyn Fn(&str)> =
        Rc::new(move |title| create_state.completion_create_page(title));
    let completion = Some(CompletionBinding {
        ui: state.completion.clone(),
        candidates,
        on_create: create_callback,
    });
    // The occurrence path starts at this view, not just the ContentId, so two
    // windows showing the same page keep separate embed editor handles.
    let view_path = format!("{id}@{view_id}");
    let link_menu_state = state.clone();
    let link_context: Rc<dyn Fn(LinkActivation, PointF)> =
        Rc::new(move |activation: LinkActivation, position: PointF| {
            link_menu_state.dismiss_menus();
            link_menu_state.link_menu.set(Some(LinkMenu {
                activation,
                x: position.x,
                y: position.y,
            }));
        });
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
            find_highlights: Some(state.find.highlights),
            completion,
            link_context: Some(link_context),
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

    fn titles(&self) -> TitleSet {
        self.state.titles.clone()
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
            focus_state.find.focus_target.set(FindFocus::Editor);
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

    fn copy_attachment(&self, name: &str, bytes: &Arc<[u8]>, media_type: &str) {
        if let Err(error) = copy_attachment_to_clipboard(bytes, media_type) {
            eprintln!("wiki-gui: {name}: {error}");
        }
    }

    fn save_attachment(&self, name: &str, bytes: &Arc<[u8]>) {
        if let Err(error) = save_attachment_as(name, bytes) {
            eprintln!("wiki-gui: {name}: {error}");
        }
    }

    fn open_attachment_external(&self, name: &str, bytes: &Arc<[u8]>, _media_type: &str) {
        if let Err(error) = open_attachment_externally(name, bytes) {
            eprintln!("wiki-gui: {name}: {error}");
        }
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

    fn menu_generation(&self) -> Option<Signal<u64>> {
        Some(self.state.menu_generation)
    }

    fn claim_menu(&self) -> u64 {
        self.state.claim_menu()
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
            let mut resolved_ok = true;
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
                let known = state.source.attachment_failure(id, &hash);
                let mut bytes: Option<Vec<u8>> = None;
                let mut failure = known.clone();
                // A settled missing/unsupported original is not fetched again
                // on every edit; an explicit retry bumps the revision and
                // comes back through here. A transient failure retries.
                let retry = failure
                    .as_ref()
                    .is_none_or(|failure| failure.is_transient());
                if retry {
                    match state.source.attachment_get(id, &hash) {
                        Ok(data) => {
                            let hash_ok =
                                hash.is_empty() || crate::source::sha256_hex(&data) == hash;
                            let binding_ok = binding.is_empty()
                                || crate::source::attachment_binding(id, &data) == binding;
                            if hash_ok && binding_ok {
                                bytes = Some(data);
                                failure = None;
                            } else {
                                failure = Some(AttachmentFailure::Rejected(
                                    "添付の hash が一致しません".to_owned(),
                                ));
                            }
                        }
                        Err(_) => {
                            failure = state.source.attachment_failure(id, &hash);
                            if failure
                                .as_ref()
                                .is_none_or(|failure| failure.is_transient())
                            {
                                // Not settled: cache with no revision so the
                                // next pass retries once the source recovers.
                                resolved_ok = false;
                            }
                        }
                    }
                }
                if let Some(attachment) = content.attachment.as_mut() {
                    attachment.bytes = bytes.map(Arc::from);
                    attachment.failure = failure;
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
            (EmbedState::Resolved(content), resolved_ok)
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
        failure: None,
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
        let edit_state = title_state.clone();
        let edit_id = title_id.clone();
        let input = text_area()
            .value(draft)
            .rows(1)
            .w_full()
            .select_text()
            .break_words()
            .px(0.0_f32)
            .py(2.0_f32)
            .bg(BG)
            .font_family(sans())
            // The mockup's `display` step (design.md §12, typeScale.display).
            .text_size(TYPE_DISPLAY)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .caret_color(CARET)
            .line_height(LineHeight::Relative(1.3))
            .on_key_down(move |event| {
                if event.key == Key::Named(NamedKey::Enter)
                    && !event.modifiers.shift
                    && !event.modifiers.primary()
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
                if edit_state
                    .rename_prompt
                    .get_untracked()
                    .is_some_and(|prompt| prompt.source_id == edit_id)
                {
                    edit_state.rename_prompt.set(None);
                }
                if edit_state
                    .rename_notice
                    .get_untracked()
                    .as_ref()
                    .is_some_and(|(id, _)| id == &edit_id)
                {
                    edit_state.rename_notice.set(None);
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
        let rename_view = {
            let prompt_state = title_state.clone();
            let prompt_id = title_id.clone();
            dyn_view(move || {
                let Some(prompt) = prompt_state.rename_prompt.get() else {
                    return div().into_view();
                };
                if prompt.source_id != prompt_id {
                    return div().into_view();
                }
                let updating = prompt_state.rename_updating.get();
                let update_state = prompt_state.clone();
                let close_state = prompt_state.clone();
                let update_label = text(if updating {
                    "更新中…".to_owned()
                } else {
                    "更新".to_owned()
                })
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if updating { TEXT_FAINT } else { ACCENT });
                div()
                    .absolute()
                    .right(0.0_f32)
                    .top(2.0_f32)
                    .h(30.0_f32)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(4.0_f32)
                    .px(8.0_f32)
                    .rounded(RADIUS_CONTROL)
                    .bg(ELEVATED)
                    .border(1.0_f32)
                    .border_color(HAIRLINE)
                    .on_click(|event| event.stop_propagation())
                    .child(
                        text(format!("他 {} ページの参照も更新", prompt.pages.len()))
                            .font_family(sans())
                            .text_size(TYPE_CAPTION)
                            .text_color(TEXT_MUTED),
                    )
                    .child(
                        div()
                            .h(24.0_f32)
                            .px(8.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_ICON)
                            .cursor(if updating {
                                CursorIcon::Default
                            } else {
                                CursorIcon::Pointer
                            })
                            .hover(move |style| {
                                if updating {
                                    style
                                } else {
                                    style.bg(SURFACE_HOVER)
                                }
                            })
                            .access(|access| access.role(Role::Button).label("更新"))
                            .on_click(move |event| {
                                event.stop_propagation();
                                if !updating {
                                    update_state.update_rename_backlinks();
                                }
                            })
                            .child(update_label),
                    )
                    .child(
                        div()
                            .size(24.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_ICON)
                            .cursor(CursorIcon::Pointer)
                            .hover(|style| style.bg(SURFACE_HOVER))
                            .access(|access| access.role(Role::Button).label("閉じる"))
                            .on_click(move |event| {
                                event.stop_propagation();
                                close_state.rename_prompt.set(None);
                            })
                            .child(icon(icons::CLOSE, 13.0_f32).text_color(TEXT_FAINT)),
                    )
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
            .child(hover_button)
            .child(rename_view);
        // Only the error row is reactive: a title error appearing or clearing
        // must not rebuild the input and steal its focus.
        let error_state = title_state.clone();
        let error_id = title_id.clone();
        let error_view = dyn_view(move || {
            let Some(buffer) = error_state.buffer(&error_id) else {
                return div().into_view();
            };
            let message = buffer.title_error.get().or_else(|| {
                error_state
                    .rename_notice
                    .get()
                    .and_then(|(id, message)| (id == error_id).then_some(message))
            });
            let Some(message) = message else {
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
    let viewport = anti_webui::core::tree::with_doc(|document| {
        (
            document.scale.to_logical(document.viewport.width as f32),
            document.scale.to_logical(document.viewport.height as f32),
        )
    });
    let available = signal(viewport);
    let natural = image
        .width
        .zip(image.height)
        .filter(|(width, height)| *width > 0 && *height > 0);
    let mut picture = img(ImageSource::Bytes(image.bytes.clone()))
        .rounded(RADIUS_CONTROL)
        .on_click(|event| event.stop_propagation());
    match natural {
        Some((width, height)) => {
            let width = width as f32;
            let height = height as f32;
            picture = picture.dyn_style(move |mut style| {
                let (viewport_width, viewport_height) = available.get();
                let max_width = (viewport_width - 96.0).clamp(120.0, 1000.0);
                let max_height = (viewport_height - 140.0).clamp(120.0, 580.0);
                let (shown_width, shown_height) =
                    contain_size(width, height, max_width, max_height, true);
                if shown_width > 0.0 && shown_height > 0.0 {
                    style.width = Some(Length::Px(shown_width));
                    style.height = Some(Length::Px(shown_height));
                }
                style.max_width = Some(Length::Px(max_width));
                style.max_height = Some(Length::Px(max_height));
                style.object_fit = Some(ObjectFit::Contain);
                style
            });
        }
        None => {
            picture = picture
                .w_full()
                .max_w(1000.0_f32)
                .max_h(580.0_f32)
                .object_fit(ObjectFit::Contain);
        }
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
        .on_resized(move |width, height| {
            available.set_if_changed((width, height));
        })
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
    // An IME composition owns its keys: Enter, Esc and the arrow keys belong
    // to the candidate window, not to find/replace actions.
    if focused_editor_in_preedit() {
        return;
    }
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

/// A framed pair of segments. Both the navigation arrows and the two
/// toggles sit in one of these, with a visible divider between the segments.
fn find_segment_group(children: Vec<Div>) -> Div {
    div()
        .w(54.0_f32)
        .h(28.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .bg(SURFACE_HOVER)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .overflow_hidden()
        .children(children)
}

fn find_nav_button(
    symbol: &'static icons::Symbol,
    label: &'static str,
    divider_right: bool,
    click: impl Fn() + 'static,
) -> Div {
    let mut button = div()
        .w(26.0_f32)
        .h(26.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(icon(symbol, 14.0_f32).text_color(TEXT));
    if divider_right {
        button = button.border_r(1.0_f32).border_color(CONTROL_BORDER);
    }
    button
}

fn find_toggle(
    label: &'static str,
    active: Signal<bool>,
    divider_right: bool,
    click: impl Fn() + 'static,
) -> Div {
    let mut segment = div()
        .w(26.0_f32)
        .h(26.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(5.0_f32)
        .cursor(CursorIcon::Pointer)
        .dyn_style(move |style| {
            if active.get() {
                style.bg(ACCENT_QUIET).border(1.0_f32).border_color(ACCENT)
            } else {
                style
            }
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(
            text(label)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .dyn_style(move |style| {
                    style.text_color(if active.get() { ACCENT } else { TEXT_MUTED })
                }),
        );
    if divider_right {
        segment = segment.border_r(1.0_f32).border_color(CONTROL_BORDER);
    }
    segment
}

fn find_icon_action(
    symbol: &'static icons::Symbol,
    label: &'static str,
    click: impl Fn() + 'static,
) -> Div {
    div()
        .size(26.0_f32)
        .flex_none()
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

fn find_text_action(
    state: &FolioState,
    label: &'static str,
    width: f32,
    click: impl Fn() + 'static,
) -> Div {
    let disabled_state = state.clone();
    div()
        .w(width)
        .h(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .bg(SURFACE_HOVER)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.border_color(TEXT_FAINT))
        .dyn_style(move |style| {
            if disabled_state.find.highlights.get().matches.is_empty() {
                style.opacity(0.45_f32)
            } else {
                style
            }
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            click();
        })
        .child(
            text(label)
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT),
        )
}

/// The `Ctrl+F` in-page find/replace bar: a compact two-row floating panel at
/// the lower left, above the daily button. Escape or the close button
/// dismisses it and returns focus to the editor.
fn find_bar(state: &FolioState, window_width: Signal<f32>) -> View {
    if !state.find.open.get() {
        return div().into_view();
    }
    let Some(active) = state.active_id() else {
        return div().into_view();
    };
    if is_home_id(&active) {
        return div().into_view();
    }
    if state.find.tab.borrow().as_deref() != Some(active.as_str()) {
        return div().into_view();
    }
    let query_state = state.clone();
    let search_key_state = state.clone();
    let query_focus_state = state.clone();
    let search_input = text_input()
        .value(state.find.query)
        .node_ref(state.find.query_input)
        .select_text()
        .w_full()
        .h_full()
        .px(0.0_f32)
        .py(0.0_f32)
        .bg(Color::TRANSPARENT)
        .font_family(sans())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("検索")
        .on_input(move |text| query_state.set_find_query(text.to_owned()))
        .on_key_down(move |event| find_input_key(&search_key_state, event, false))
        .on_focus_change(move |focused| {
            if focused {
                query_focus_state.find.focus_target.set(FindFocus::Query);
            }
        });
    let count_state = state.clone();
    let count = dyn_view(move || {
        let total = count_state.find.highlights.get().matches.len();
        let index = count_state.find.index.get();
        let label = if total == 0 {
            "0/0".to_owned()
        } else {
            format!("{}/{}", index + 1, total)
        };
        text(label)
            .flex_none()
            .w(36.0_f32)
            .text_align(TextAlign::Right)
            .font_family(mono())
            .text_size(TYPE_CAPTION)
            .text_color(TEXT_MUTED)
            .into_view()
    });
    let search_style_state = state.clone();
    let search_click_state = state.clone();
    let search_field = div()
        .flex_1()
        .min_w(0.0_f32)
        .h(30.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .px(8.0_f32)
        .rounded(6.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .dyn_style(move |style| {
            let focused = search_style_state.find.focus_target.get() == FindFocus::Query;
            let error = search_style_state.find.error.get().is_some();
            let style = style.border_color(if error {
                DANGER
            } else if focused {
                ACCENT
            } else {
                CONTROL_BORDER
            });
            if focused {
                style
                    .outline(2.0_f32)
                    .outline_offset(0.0_f32)
                    .outline_color(if error {
                        DANGER.with_alpha(0.24)
                    } else {
                        FIELD_FOCUS_RING
                    })
            } else {
                style
            }
        })
        .on_click(move |event| {
            event.stop_propagation();
            search_click_state.find.query_input.focus();
        })
        .child(icon(icons::SEARCH, 14.0_f32).text_color(TEXT_FAINT))
        .child(search_input.flex_1().min_w(0.0_f32))
        .child(count);
    let replace_state = state.clone();
    let replace_key_state = state.clone();
    let replace_focus_state = state.clone();
    let replace_input = text_input()
        .value(state.find.replace)
        .node_ref(state.find.replace_input)
        .select_text()
        .w_full()
        .h_full()
        .px(0.0_f32)
        .py(0.0_f32)
        .bg(Color::TRANSPARENT)
        .font_family(sans())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("置換")
        .on_input(move |text| replace_state.set_find_replace(text.to_owned()))
        .on_key_down(move |event| find_input_key(&replace_key_state, event, true))
        .on_focus_change(move |focused| {
            if focused {
                replace_focus_state
                    .find
                    .focus_target
                    .set(FindFocus::Replace);
            }
        });
    let replace_style_state = state.clone();
    let replace_click_state = state.clone();
    let replace_field = div()
        .flex_1()
        .min_w(0.0_f32)
        .h(30.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .px(8.0_f32)
        .rounded(6.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .dyn_style(move |style| {
            if replace_style_state.find.focus_target.get() == FindFocus::Replace {
                style
                    .border_color(ACCENT)
                    .outline(2.0_f32)
                    .outline_offset(0.0_f32)
                    .outline_color(FIELD_FOCUS_RING)
            } else {
                style.border_color(CONTROL_BORDER)
            }
        })
        .on_click(move |event| {
            event.stop_propagation();
            replace_click_state.find.replace_input.focus();
        })
        .child(replace_input.flex_1().min_w(0.0_f32));
    let prev_state = state.clone();
    let next_state = state.clone();
    let nav_disabled_state = state.clone();
    let nav_group = find_segment_group(vec![
        find_nav_button(icons::CHEVRON_UP, "前へ", true, move || {
            prev_state.find_step(false);
            prev_state.restore_find_focus();
        }),
        find_nav_button(icons::EXPAND_MORE, "次へ", false, move || {
            next_state.find_step(true);
            next_state.restore_find_focus();
        }),
    ])
    .dyn_style(move |style| {
        if nav_disabled_state.find.highlights.get().matches.is_empty() {
            style.opacity(0.45_f32)
        } else {
            style
        }
    });
    let case_state = state.clone();
    let regex_state = state.clone();
    let toggle_group = find_segment_group(vec![
        find_toggle("Aa", state.find.case_sensitive, true, move || {
            case_state.toggle_find_case();
            case_state.restore_find_focus();
        }),
        find_toggle(".*", state.find.regex, false, move || {
            regex_state.toggle_find_regex();
            regex_state.restore_find_focus();
        }),
    ]);
    let close_state = state.clone();
    let close_button =
        find_icon_action(icons::CLOSE, "閉じる", move || close_state.close_find());
    let top = div()
        .w_full()
        .h(34.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(search_field)
        .child(nav_group)
        .child(toggle_group)
        .child(close_button);
    let replace_one_state = state.clone();
    let replace_all_state = state.clone();
    let bottom = div()
        .w_full()
        .h(34.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(replace_field)
        .child(find_text_action(state, "1件置換", 64.0_f32, move || {
            replace_one_state.find_replace_one();
            replace_one_state.restore_find_focus();
        }))
        .child(find_text_action(
            state,
            "一括置換",
            68.0_f32,
            move || {
                replace_all_state.find_replace_all();
                replace_all_state.restore_find_focus();
            },
        ));
    let retain_state = state.clone();
    let error_state = state.clone();
    let error = dyn_view(move || match error_state.find.error.get() {
        Some(message) => text(message)
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(DANGER)
            .w_full()
            .into_view(),
        None => div().into_view(),
    });
    let bar_width = window_width;
    div()
        .absolute()
        .left(20.0_f32)
        .bottom(60.0_f32)
        .w(FIND_BAR_WIDTH)
        .dyn_style(move |mut style| {
            let window = bar_width.get();
            let width = if window > 0.0 {
                (window - 40.0_f32).clamp(0.0_f32, FIND_BAR_WIDTH)
            } else {
                FIND_BAR_WIDTH
            };
            style.width = Some(Length::Px(width));
            style
        })
        .bg(ELEVATED)
        .rounded(10.0_f32)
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
            let query = retain_state.find.query_input.get();
            let replace = retain_state.find.replace_input.get();
            if focused != query && focused != replace && query.is_some() {
                retain_state.find.query_input.focus();
            }
        })
        .child(top)
        .child(bottom)
        .child(error)
        .into_view()
}

/// The `Ctrl+I` page info popup (design.md §4.2 / inspector.elyx): title,
/// editable `user.*` properties, add form, metadata footer and delete entry.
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
    let id_view = dyn_view(move || {
        let Some(id) = content_state.active_id() else {
            return div().into_view();
        };
        let Some(_buffer) = content_state.buffer(&id) else {
            return div().into_view();
        };
        let id_copy_label = short_content_id(&id);
        let copy_button = id_copy_button(id.clone(), id_copied, 28.0_f32);
        div()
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
                text(id_copy_label)
                    .font_family(mono())
                    .text_size(TYPE_DETAIL)
                    .text_color(TEXT)
                    .select_text()
                    .overflow_clip()
                    .flex_1()
                    .min_w(0.0_f32),
            )
            .child(copy_button)
            .into_view()
    });

    let props_state = state.clone();
    let props_list = dyn_view(move || {
        let Some(id) = props_state.active_id() else {
            return div().into_view();
        };
        let Some(buffer) = props_state.buffer(&id) else {
            return div().into_view();
        };
        let info = buffer.info.get();
        let editing = props_state.property_edit_key.get();
        let attributes: Vec<Attribute> = info
            .attributes
            .iter()
            .filter(|attribute| is_visible_property(&attribute.namespace, &attribute.key))
            .cloned()
            .collect();
        let mut list = div().w_full().flex().flex_col().gap(2.0_f32);
        for attribute in attributes {
            let key = attribute.key.clone();
            let display_value = info_attribute_value(&attribute.value);
            let editing_this = editing.as_deref() == Some(key.as_str());
            let row_state = props_state.clone();
            let row_key = key.clone();
            let value_view = if editing_this {
                let input_state = props_state.clone();
                let input_key = key.clone();
                let focus_state = props_state.clone();
                let focus_key = key.clone();
                let key_input = text_input()
                    .value(props_state.property_edit_draft)
                    .node_ref(props_state.property_edit_input)
                    .select_text()
                    .w_full()
                    .h(28.0_f32)
                    .px(8.0_f32)
                    .bg(BG)
                    .border(1.0_f32)
                    .border_color(ACCENT)
                    .rounded(6.0_f32)
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT)
                    .caret_color(CARET)
                    .on_key_down(move |event| {
                        if focused_editor_in_preedit() {
                            return;
                        }
                        match event.key {
                            Key::Named(NamedKey::Enter) => {
                                event.prevent_default();
                                event.stop_propagation();
                                input_state.commit_property_edit(&input_key);
                            }
                            Key::Named(NamedKey::Escape) => {
                                event.prevent_default();
                                event.stop_propagation();
                                input_state.cancel_property_edit();
                            }
                            _ => {}
                        }
                    })
                    .on_input({
                        let error = props_state.property_error;
                        move |_| {
                            if error.get_untracked().is_some() {
                                error.set(None);
                            }
                        }
                    })
                    .on_focus_change(move |focused| {
                        if !focused {
                            focus_state.blur_property_edit(&focus_key);
                        }
                    });
                let input_ref = props_state.property_edit_input;
                let caret_state = props_state.clone();
                after_layout(move || {
                    if let Some(id) = input_ref.get() {
                        let key = caret_state.property_edit_key.get_untracked();
                        if key.is_some() {
                            anti_webui::core::tree::with_doc(|document| {
                                if let Some(edit) = document
                                    .get_mut(id)
                                    .and_then(anti_webui::core::tree::Node::edit_mut)
                                {
                                    let end = edit.text.len();
                                    edit.anchor = end;
                                    edit.focus = end;
                                    edit.scroll_to_caret = true;
                                }
                            });
                            input_ref.focus();
                        }
                    }
                });
                div()
                    .flex_1()
                    .min_w(0.0_f32)
                    .h(32.0_f32)
                    .p(2.0_f32)
                    .rounded(8.0_f32)
                    .bg(ACCENT.with_alpha(0.30_f32))
                    .child(key_input)
                    .into_view()
            } else {
                let click_state = props_state.clone();
                let click_key = key.clone();
                div()
                    .flex_1()
                    .min_w(0.0_f32)
                    .h(32.0_f32)
                    .flex()
                    .items_center()
                    .cursor(CursorIcon::Text)
                    .on_click(move |event| {
                        event.stop_propagation();
                        click_state.start_property_edit(&click_key);
                    })
                    .child(
                        text(display_value)
                            .font_family(sans())
                            .text_size(TYPE_SMALL)
                            .text_color(TEXT)
                            .select_text()
                            .w_full()
                            .overflow_clip(),
                    )
                    .into_view()
            };
            let delete_button = property_delete_button(&props_state, &key);
            let row = div()
                .w_full()
                .h(32.0_f32)
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .rounded(6.0_f32)
                .focusable()
                .hover(|style| style.bg(SURFACE_HOVER))
                .on_key_down(move |event| {
                    if focused_editor_in_preedit() {
                        return;
                    }
                    if event.key == Key::Named(NamedKey::Enter) {
                        event.prevent_default();
                        event.stop_propagation();
                        row_state.start_property_edit(&row_key);
                    }
                })
                .child(
                    text(key)
                        .font_family(mono())
                        .text_size(TYPE_DETAIL)
                        .text_color(TEXT_MUTED)
                        .w(112.0_f32)
                        .flex_none()
                        .overflow_clip(),
                )
                .child(value_view)
                .child(delete_button);
            list = list.child(row);
        }
        list.into_view()
    });

    let key_input_state = state.clone();
    let key_input_error = state.property_error;
    let key_input = text_input()
        .value(state.property_new_key)
        .node_ref(state.property_new_key_input)
        .select_text()
        .w(132.0_f32)
        .flex_none()
        .h(28.0_f32)
        .px(8.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .font_family(sans())
        .text_size(TYPE_DETAIL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("名前")
        .on_input(move |_| {
            if key_input_error.get_untracked().is_some() {
                key_input_error.set(None);
            }
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) {
                event.prevent_default();
                event.stop_propagation();
                key_input_state.property_new_value_input.focus();
            }
        });
    let value_input_state = state.clone();
    let value_input_error = state.property_error;
    let value_input = text_input()
        .value(state.property_new_value)
        .node_ref(state.property_new_value_input)
        .select_text()
        .flex_1()
        .min_w(0.0_f32)
        .h(28.0_f32)
        .px(8.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .font_family(sans())
        .text_size(TYPE_DETAIL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder("値")
        .on_input(move |_| {
            if value_input_error.get_untracked().is_some() {
                value_input_error.set(None);
            }
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) {
                event.prevent_default();
                event.stop_propagation();
                value_input_state.add_user_property();
            }
        });
    let add_state = state.clone();
    let add_enabled = state.property_new_key;
    let add_button = div()
        .w(64.0_f32)
        .h(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .bg(SURFACE_HOVER)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .cursor(CursorIcon::Pointer)
        .access(|access| access.role(Role::Button).label("追加"))
        .dyn_style(move |style| {
            let enabled = normalize_user_property_key(&add_enabled.get()).is_some();
            style.opacity(if enabled { 1.0_f32 } else { 0.45_f32 })
        })
        .on_click(move |event| {
            event.stop_propagation();
            add_state.add_user_property();
        })
        .child(
            text("追加")
                .font_family(sans())
                .text_size(TYPE_CAPTION)
                .text_color(TEXT),
        );
    let add_form = div()
        .w_full()
        .h(32.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .child(key_input)
        .child(value_input)
        .child(add_button);
    let error_state = state.clone();
    let error = dyn_view(move || match error_state.property_error.get() {
        Some(message) => text(message)
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(DANGER)
            .w_full()
            .into_view(),
        None => div().into_view(),
    });
    let props_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(8.0_f32)
        .child(
            text("プロパティ")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT_MUTED),
        )
        .child(props_list)
        .child(div().w_full().h(1.0_f32).flex_none().bg(HAIRLINE))
        .child(add_form)
        .child(error);
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(id_view)
        .child(props_section);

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
        .shadow(BoxShadow {
            offset_x: 0.0_f32,
            offset_y: 18.0_f32,
            blur: 44.0_f32,
            spread: 0.0_f32,
            color: Color::from_rgba(0x000000aa),
            inset: false,
        })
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
            if focused_editor_in_preedit() {
                return;
            }
            if focused_text_input() {
                if event.key == Key::Named(NamedKey::Tab) {
                    // Keep Tab inside the modal input instead of letting the
                    // shell's focus traversal move behind the popup.
                    event.prevent_default();
                    event.stop_propagation();
                    return;
                }
                if !event.repeat
                    && (event.key == Key::Named(NamedKey::Escape) || is_info_toggle_key(event))
                {
                    event.stop_propagation();
                    event.prevent_default();
                    key_state.close_info();
                }
                return;
            }
            // A modal popup owns the keyboard: stop and prevent every key so
            // nothing leaks to the editor, the shell or the host defaults.
            event.stop_propagation();
            event.prevent_default();
            if !event.repeat
                && (event.key == Key::Named(NamedKey::Escape) || is_info_toggle_key(event))
            {
                key_state.close_info();
            }
        })
        .child(panel)
        .into_view();
    overlay.focus();
    view
}

fn property_delete_button(state: &FolioState, key: &str) -> Div {
    let hovered = signal(false);
    let focused = signal(false);
    let click_state = state.clone();
    let click_key = key.to_owned();
    let hover_state = hovered;
    let focus_state = focused;
    div()
        .size(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .focusable()
        .access({
            let label = format!("{key} を削除");
            move |access| access.role(Role::Button).label(label.clone())
        })
        .on_hover(move |inside| hover_state.set(inside))
        .on_focus_change(move |is_focused| focus_state.set(is_focused))
        .dyn_style(move |style| {
            if hovered.get() || focused.get() {
                style.bg(SURFACE_HOVER)
            } else {
                style
            }
        })
        .on_click(move |event| {
            event.stop_propagation();
            click_state.delete_user_property(&click_key);
        })
        .child(
            icon(icons::DELETE, 13.0_f32)
                .dyn_style(move |style| {
                    style.text_color(if hovered.get() || focused.get() {
                        DANGER
                    } else {
                        TEXT_FAINT
                    })
                })
                .text_color(TEXT_FAINT),
        )
}

fn info_meta_item(label: &str, value: &str) -> Div {
    div().flex().flex_row().items_center().child(
        text(format!("{label} {value}"))
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(TEXT_MUTED),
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

/// The editable text form of a `user.*` value. Strings stay verbatim (an
/// empty string opens an empty field), Null is empty, other JSON is rendered.
fn user_attribute_edit_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Normalize the add form's name: trim, drop one leading `user.`, trim again.
/// Returns `None` for an empty or control-character name.
fn normalize_user_property_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("user.").unwrap_or(trimmed).trim();
    if stripped.is_empty() || stripped.chars().any(char::is_control) {
        None
    } else {
        Some(stripped.to_owned())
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

/// The built-in `Ctrl+?` shortcut cheat sheet: a quiet two-column card list
/// grouped by surface, matching the settings/info modal chrome.
fn shortcuts_view(state: &FolioState) -> View {
    if !state.shortcuts_open.get() {
        return div().into_view();
    }
    const SECTIONS: &[(&str, &[(&str, &str)])] = &[
        (
            "パレット",
            &[
                ("開く / 閉じる", "Ctrl+K"),
                ("見出しジャンプ", "Ctrl+Shift+O"),
                ("現在のタブで開く", "Enter"),
                ("背面の新タブで開く", "Shift+Enter"),
                ("前面の新タブで開く", "Ctrl+Shift+Enter"),
                ("別ウィンドウへ送る", "Ctrl+Alt+Enter"),
                ("別ウィンドウで開く", "Alt+Enter"),
                ("新しいページを作成", "Ctrl+Enter"),
            ],
        ),
        (
            "タブ",
            &[
                ("次のタブ", "Ctrl+Tab / Ctrl+PageDown"),
                ("前のタブ", "Ctrl+Shift+Tab / Ctrl+PageUp"),
                ("タブを左へ移動", "Ctrl+Shift+PageUp"),
                ("タブを右へ移動", "Ctrl+Shift+PageDown"),
                ("タブを閉じる", "Ctrl+W"),
                ("閉じたタブを戻す", "Ctrl+Shift+T"),
                ("新しいタブ（ホーム）", "Ctrl+T"),
                ("1〜9番目のタブ", "Ctrl+1…9"),
            ],
        ),
        (
            "ウィンドウ",
            &[
                ("新しいウィンドウ", "Ctrl+Shift+N"),
                ("タブを別ウィンドウへ", "Ctrl+Alt+N"),
            ],
        ),
        (
            "ページ / 履歴",
            &[
                ("新規ページ", "Ctrl+N"),
                ("今日のデイリー", "Ctrl+D"),
                ("戻る", "Alt+Left"),
                ("進む", "Alt+Right"),
                ("保存", "Ctrl+S"),
                ("再読み込み", "Ctrl+R"),
            ],
        ),
        (
            "エディタ",
            &[
                ("検索", "Ctrl+F"),
                ("置換", "Ctrl+H"),
                ("現在行のタスク切替", "Ctrl+Enter"),
                ("元に戻す / やり直す", "Ctrl+Z / Ctrl+Shift+Z"),
                ("ページ情報", "Ctrl+I"),
                ("設定", "Ctrl+,"),
                ("ショートカット一覧", "Ctrl+?"),
            ],
        ),
        (
            "リンククリック",
            &[
                ("現在のタブで開く", "クリック"),
                ("背面の新タブで開く", "Ctrl+クリック / 中クリック"),
                ("前面の新タブで開く", "Ctrl+Shift+クリック"),
                ("別ウィンドウへ送る", "Shift+クリック"),
            ],
        ),
    ];
    let overlay = state.shortcuts_overlay;
    let close_state = state.clone();
    let scrim_state = state.clone();
    let key_state = state.clone();
    let close_button = div()
        .size(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_shortcuts();
        })
        .child(icon(icons::CLOSE, 15.0_f32).text_color(TEXT_FAINT));
    let header = div()
        .w_full()
        .h(32.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text("ショートカット")
                .font_family(sans())
                .text_size(TYPE_H2)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        )
        .child(close_button);
    let card = |section: &str, rows: &[(&str, &str)]| -> Div {
        let mut card = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(8.0_f32)
            .p(14.0_f32)
            .bg(SURFACE)
            .rounded(RADIUS_PANEL)
            .border(1.0_f32)
            .border_color(HAIRLINE)
            .child(
                text(section.to_owned())
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT_MUTED),
            );
        for (label, keys) in rows {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(12.0_f32)
                    .child(
                        text((*label).to_owned())
                            .font_family(sans())
                            .text_size(TYPE_LABEL)
                            .text_color(TEXT),
                    )
                    .child(mono_text(*keys, TYPE_LABEL, TEXT_FAINT)),
            );
        }
        card
    };
    let mut left = div()
        .flex_1()
        .min_w(0.0_f32)
        .flex()
        .flex_col()
        .gap(16.0_f32);
    let mut right = div()
        .flex_1()
        .min_w(0.0_f32)
        .flex()
        .flex_col()
        .gap(16.0_f32);
    for (index, (section, rows)) in SECTIONS.iter().enumerate() {
        if index % 2 == 0 {
            left = left.child(card(section, rows));
        } else {
            right = right.child(card(section, rows));
        }
    }
    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .max_h(680.0_f32)
        .overflow_y_scroll()
        .scrollbar_color(Color::TRANSPARENT)
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_start()
                .gap(16.0_f32)
                .child(left)
                .child(right),
        );
    let panel = div()
        .w(760.0_f32)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow(BoxShadow {
            offset_x: 0.0_f32,
            offset_y: 18.0_f32,
            blur: 44.0_f32,
            spread: 0.0_f32,
            color: Color::from_rgba(0x000000aa),
            inset: false,
        })
        .p(20.0_f32)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(header)
        .child(body);
    div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_start()
        .justify_center()
        .pt(140.0_f32)
        .bg(SCRIM)
        .node_ref(overlay)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            scrim_state.close_shortcuts();
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            event.prevent_default();
            event.stop_propagation();
            if !event.repeat
                && (event.key == Key::Named(NamedKey::Escape) || is_shortcuts_toggle_key(event))
            {
                key_state.close_shortcuts();
            }
        })
        .child(panel)
        .into_view()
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
        .caret_color(CARET)
        .on_input(move |text| input_state.set_palette_query(text))
        .on_key_down(move |event| palette_handle_key(&input_key_state, event));
    let results_state = state.clone();
    let results = dyn_view(move || {
        // Every rebuild disposes the previous rows (and the NodeRefs bound to
        // them), so the row handles are recreated with this build.
        results_state.palette_rows.borrow_mut().clear();
        let query = results_state.palette_query.get();
        let headings = results_state.palette_headings.get() || query.trim_start().starts_with('#');
        let highlight = if headings {
            query.trim_start().trim_start_matches('#').trim()
        } else {
            query.trim()
        };
        let items = results_state.palette_items.get();
        let selected = results_state.palette_selected.get();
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
                    | PaletteAction::NewWindow
                    | PaletteAction::DetachTab
                    | PaletteAction::Shortcuts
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
        .child(results)
        .child(palette_footer(state));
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

const PALETTE_HINTS: &str = "Enter 開く · Shift+Enter 背面タブ · Ctrl+Shift+Enter 前面タブ · Ctrl+Alt+Enter 別窓 · Ctrl+Enter 作成";

/// The palette's bottom key-hint strip. The visible key hints match the
/// palette's actual Enter modifiers and normally occupy the only line;
/// consecutive opens add no confirmation notice. An empty-heading or failed
/// command notice gets its own quiet line above the hints so it never replaces
/// the shortcuts.
fn palette_footer(state: &FolioState) -> View {
    let state = state.clone();
    dyn_view(move || {
        let mut footer = div()
            .w_full()
            .flex_none()
            .flex()
            .px(16.0_f32)
            .py(8.0_f32)
            .border_t(1.0_f32)
            .border_color(HAIRLINE);
        if let Some(message) = state.palette_notice.get() {
            footer = footer.flex_col().gap(3.0_f32).child(
                div().w_full().flex().flex_row().justify_end().child(
                    text(message)
                        .font_family(sans())
                        .text_size(TYPE_LABEL)
                        .text_color(TEXT_MUTED)
                        .whitespace_nowrap(),
                ),
            );
        } else {
            footer = footer.flex_row().items_center();
        }
        footer = footer.child(
            div().w_full().flex().flex_row().child(
                text(PALETTE_HINTS)
                    .font_family(sans())
                    .text_size(TYPE_LABEL)
                    .text_color(TEXT_FAINT)
                    .whitespace_nowrap(),
            ),
        );
        footer.into_view()
    })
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
        let gesture = if event.modifiers.primary() && event.modifiers.shift {
            LinkGesture::NewTab
        } else if event.modifiers.primary() {
            LinkGesture::Background
        } else {
            LinkGesture::Current
        };
        click_state.palette_execute_index(click_index, gesture);
    };
    let row = match &item.action {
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
        | PaletteAction::CopyId
        | PaletteAction::NewWindow
        | PaletteAction::DetachTab
        | PaletteAction::Shortcuts => {
            let (symbol, icon_color, label_color, label_font) = match &item.action {
                PaletteAction::Create { .. } => (icons::ADD, ACCENT, ACCENT, sans()),
                PaletteAction::Daily { .. } => (icons::CALENDAR_TODAY, TEXT_FAINT, TEXT, mono()),
                PaletteAction::Home => (icons::HOME, TEXT_MUTED, TEXT, sans()),
                PaletteAction::Neovim => (icons::OPEN_IN_NEW, TEXT_MUTED, TEXT, sans()),
                PaletteAction::CopyPlain | PaletteAction::CopyExpanded | PaletteAction::CopyId => {
                    (icons::CONTENT_COPY, TEXT_MUTED, TEXT, sans())
                }
                PaletteAction::NewWindow | PaletteAction::DetachTab | PaletteAction::Shortcuts => {
                    (icons::OPEN_IN_NEW, TEXT_MUTED, TEXT, sans())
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
    };
    row.node_ref(state.palette_row_ref(index))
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

fn is_palette_open_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && !m.shift && event.key.is_char('k')
}

fn is_palette_headings_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && m.shift && event.key.is_char('o')
}

fn is_new_window_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && m.shift && event.key.is_char('n')
}

fn is_detach_tab_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.shift && m.alt && event.key.is_char('n')
}

fn is_settings_toggle_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && !m.shift && event.key.is_char(',')
}

fn is_info_toggle_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && !m.shift && event.key.is_char('i')
}

fn is_shortcuts_toggle_key(event: &KeyboardEvent) -> bool {
    let m = event.modifiers;
    m.primary() && !m.alt && ((m.shift && event.key.is_char('/')) || event.key.is_char('?'))
}

/// Shell shortcuts that stay active while the palette is open: its own toggle
/// keys and the window commands whose hints the palette shows. Returns true
/// when the event was consumed. Called before the palette's generic
/// `stop_propagation`, and also from the root fallback branch.
fn palette_modal_shortcut(state: &FolioState, event: &KeyboardEvent) -> bool {
    if is_palette_open_key(event) || is_palette_headings_key(event) {
        event.prevent_default();
        event.stop_propagation();
        if !event.repeat {
            state.close_palette();
        }
        return true;
    }
    if is_new_window_key(event) {
        event.prevent_default();
        event.stop_propagation();
        if !event.repeat {
            state.close_palette();
            state.open_new_window();
        }
        return true;
    }
    if is_detach_tab_key(event) {
        event.prevent_default();
        event.stop_propagation();
        if !event.repeat {
            state.close_palette();
            state.detach_active_tab();
        }
        return true;
    }
    false
}

fn palette_handle_key(state: &FolioState, event: &KeyboardEvent) {
    // The palette owns the keyboard while open; typing still reaches the
    // input because only handled keys call `prevent_default`.
    // An active IME composition owns Escape, Enter and the navigation keys;
    // the palette must not close or execute an item mid-composition.
    if focused_editor_in_preedit() {
        event.stop_propagation();
        return;
    }
    // Toggle and hinted window commands are handled before the palette's
    // blanket `stop_propagation`, so the input's handler can close the palette
    // (and the root branch does not reopen it).
    if palette_modal_shortcut(state, event) {
        return;
    }
    event.stop_propagation();
    let primary = event.modifiers.primary();
    let shift = event.modifiers.shift;
    let alt = event.modifiers.alt;
    match &event.key {
        Key::Named(NamedKey::Escape) => {
            event.prevent_default();
            state.close_palette();
        }
        Key::Named(NamedKey::ArrowDown) => {
            event.prevent_default();
            state.palette_move(1);
        }
        Key::Named(NamedKey::ArrowUp) => {
            event.prevent_default();
            state.palette_move(-1);
        }
        Key::Named(NamedKey::Enter) => {
            event.prevent_default();
            match (primary, shift, alt) {
                (false, false, false) => state.palette_execute_selected(),
                (false, true, false) => state.palette_execute_selected_background(),
                (true, true, false) => state.palette_execute_selected_new_tab(),
                (true, false, true) => state.palette_execute_selected_send_to_window(),
                (false, false, true) => state.palette_execute_selected_new_window(),
                (true, false, false) => state.palette_execute_create(),
                _ => {}
            }
        }
        key if primary && !alt && !shift && key.is_char('d') => {
            event.prevent_default();
            state.palette_execute_today();
        }
        key if primary && !alt && !shift && key.is_char('n') => {
            event.prevent_default();
            state.palette_move(1);
        }
        key if primary && !alt && !shift && key.is_char('p') => {
            event.prevent_default();
            state.palette_move(-1);
        }
        key if primary && !alt && !shift && key.is_char('t') => {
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
    // Any key is an interaction outside an in-page menu (embed cap,
    // attachment actions, Interpreter): put open menus away before handling
    // the key itself.
    state.dismiss_menus();
    // An IME composition owns its keys: Escape, Enter and the shell shortcuts
    // must not cancel or steal the unfinished input. This covers every focused
    // edit/editor (body, embed, table cell, title, palette input).
    if focused_editor_in_preedit() {
        return;
    }
    // The palette and the other surfaces are modal: while one is open it owns
    // the keyboard and no shell shortcut fires behind it.
    let primary = event.modifiers.primary();
    let alt = event.modifiers.alt;
    let shift = event.modifiers.shift;
    if state.lightbox.get_untracked().is_some() {
        event.prevent_default();
        event.stop_propagation();
        if event.key == Key::Named(NamedKey::Escape) && !event.repeat {
            state.close_lightbox();
        }
        return;
    }
    if state.shortcuts_open.get_untracked() {
        event.prevent_default();
        event.stop_propagation();
        if !event.repeat
            && (event.key == Key::Named(NamedKey::Escape) || is_shortcuts_toggle_key(event))
        {
            state.close_shortcuts();
        }
        return;
    }
    if state.palette_open.get_untracked() {
        // If focus fell outside the modal, keys bring focus back to its input
        // instead of being swallowed by the root branch.
        if state.palette_input.get().is_some() {
            state.palette_input.focus();
        }
        if palette_modal_shortcut(state, event) {
            return;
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
        // Defense in depth: if focus ever lands outside the palette input,
        // printable keys must not leak into the editor behind the modal.
        if matches!(event.key, Key::Character(_)) {
            event.prevent_default();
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
    if state.settings.open.get_untracked() {
        event.prevent_default();
        event.stop_propagation();
        if event.key == Key::Named(NamedKey::Escape)
            || (!event.repeat && is_settings_toggle_key(event))
        {
            if state.settings.picker.get_untracked().is_some() {
                state.settings.close_picker();
            } else {
                state.close_settings();
            }
        }
        return;
    }
    if state.info_open.get_untracked() {
        // Inline property inputs and the add form are real text fields inside
        // the modal: their own key handlers edit/commit/cancel, while the modal
        // still blocks every shell shortcut below.
        if focused_text_input() {
            if event.key == Key::Named(NamedKey::Tab) {
                // Trap Tab so focus cannot fall through to the shell behind
                // the information modal.
                event.prevent_default();
                event.stop_propagation();
            } else if !event.repeat && is_info_toggle_key(event) {
                event.prevent_default();
                event.stop_propagation();
                state.close_info();
            }
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        if !event.repeat && (event.key == Key::Named(NamedKey::Escape) || is_info_toggle_key(event))
        {
            state.close_info();
        }
        return;
    }
    if state.delete_open.get_untracked() {
        event.prevent_default();
        event.stop_propagation();
        if event.key == Key::Named(NamedKey::Escape) && !event.repeat {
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
        && !shift
        && !alt
        && !event.modifiers.logo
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
    if state.find.open.get_untracked() && event.key == Key::Named(NamedKey::Escape) {
        event.prevent_default();
        state.close_find();
        return;
    }
    // The rename prompt is dismissed explicitly: its × button, Escape, leaving
    // the tab/page, or editing the title again. Other interactions keep it.
    if event.key == Key::Named(NamedKey::Escape) && state.rename_prompt.get_untracked().is_some() {
        event.prevent_default();
        state.close_rename_prompt();
        return;
    }
    // If focus somehow fell out of the find inputs (for example onto the
    // shell root after a layout refresh), Enter still steps the open search
    // instead of being swallowed. Text inputs and editors keep their own
    // typing/Enter behavior.
    if state.find.open.get_untracked()
        && !focused_text_input()
        && !primary
        && !alt
        && event.key == Key::Named(NamedKey::Enter)
    {
        event.prevent_default();
        state.find_step(!shift);
        if state.find.query_input.get().is_some() {
            state.find.query_input.focus();
        }
        return;
    }
    if is_shortcuts_toggle_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.toggle_shortcuts();
        }
        return;
    }
    if primary && !alt && !shift && event.key.is_char('f') {
        event.prevent_default();
        state.open_find(false);
        return;
    }
    if primary && !alt && !shift && event.key.is_char('h') {
        event.prevent_default();
        state.open_find(true);
        return;
    }
    if primary && !alt && !shift && event.key.is_char('v') && state.paste_clipboard_image() {
        event.prevent_default();
        return;
    }
    if is_palette_open_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.open_palette();
        }
    } else if is_settings_toggle_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.open_settings();
        }
    } else if is_new_window_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.open_new_window();
        }
    } else if is_detach_tab_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.detach_active_tab();
        }
    } else if is_palette_headings_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.open_palette_headings();
        }
    } else if primary && !alt && !shift && event.key.is_char('d') {
        event.prevent_default();
        state.refresh_today();
        let date = iso_date(state.today.get_untracked());
        state.open_daily_page(&date, LinkGesture::Current);
    } else if is_info_toggle_key(event) {
        event.prevent_default();
        if !event.repeat {
            state.toggle_info();
        }
    } else if primary && !alt && !shift && event.key.is_char('w') {
        event.prevent_default();
        state.close_tab(state.active_index());
    } else if primary
        && !alt
        && shift
        && (event.key == Key::Named(NamedKey::PageUp)
            || event.key == Key::Named(NamedKey::PageDown))
    {
        event.prevent_default();
        let delta = if event.key == Key::Named(NamedKey::PageUp) {
            -1
        } else {
            1
        };
        state.move_active_tab(delta);
    } else if primary
        && !alt
        && (event.key == Key::Named(NamedKey::Tab)
            || event.key == Key::Named(NamedKey::PageDown)
            || event.key == Key::Named(NamedKey::PageUp))
    {
        event.prevent_default();
        let length = state.tabs.get_untracked().len();
        if length > 1 {
            let current = state.active_index();
            let reverse = event.key == Key::Named(NamedKey::PageUp)
                || (event.key == Key::Named(NamedKey::Tab) && shift);
            let next = if reverse {
                (current + length - 1) % length
            } else {
                (current + 1) % length
            };
            state.switch_tab(next);
        }
    } else if primary
        && !alt
        && !shift
        && let Some(number) = shortcut_digit(&event.key)
    {
        event.prevent_default();
        state.switch_to_numbered_tab(number);
    } else if alt && !primary && !shift && event.key == Key::Named(NamedKey::ArrowLeft) {
        event.prevent_default();
        state.back();
    } else if alt && !primary && !shift && event.key == Key::Named(NamedKey::ArrowRight) {
        event.prevent_default();
        state.forward();
    } else if primary && !alt && !shift && event.key.is_char('s') {
        event.prevent_default();
        state.save_active();
    } else if primary && !alt && !shift && event.key.is_char('n') {
        event.prevent_default();
        state.new_page();
    } else if primary && !alt && shift && event.key.is_char('t') {
        event.prevent_default();
        state.reopen_closed_tab();
    } else if primary && !alt && !shift && event.key.is_char('t') {
        event.prevent_default();
        state.open_home();
    } else if primary && !alt && !shift && event.key.is_char('r') {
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
pub(crate) fn focused_editor_in_preedit() -> bool {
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
mod tests;
