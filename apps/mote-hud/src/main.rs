//! Mote desktop HUD. P0 spike: a layer surface, keyboard focus, IME and a resident
//! process that is summoned through a Unix socket.

mod notifications;
mod photos;
mod session;
mod wiki_copy;
mod wiki_picker;

use anti_webui::core::geometry::RectI;
use anti_webui::core::text::{ShapeStyle, TextLayout, shape_glyphs, with_text};
use anti_webui::prelude::*;
use anti_webui::shell::{Shell, prelude::*};
use anti_webui_symbols_outlined as icons;
use mote::now_micros;
use mote::spool::{PendingCapture, Spool};
use mote_core::Capture;
use serde::{Deserialize, Serialize};
use serde_json::json;
use session::{Model, Session, Status};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};
use time::{OffsetDateTime, UtcOffset, Weekday};

// ---------------------------------------------------------------------------
// Design tokens (OpenPencil "mote-desktop", v2 Quick Panel)
// ---------------------------------------------------------------------------

const PANEL_W: f32 = 640.0;
const PANEL_H: f32 = 680.0;
const DETAIL_W: f32 = PANEL_W;
const DETAIL_H: f32 = PANEL_H;
const CAPTURE_W: f32 = 600.0;
const CAPTURE_H: f32 = 420.0;
/// Room for the drop shadow. The surface is transparent here and takes no input.
const SHADOW_PAD: f32 = 96.0;
const SURFACE_W: i32 = (PANEL_W + SHADOW_PAD * 2.0) as i32;
const SURFACE_H: i32 = (PANEL_H + SHADOW_PAD * 2.0) as i32;

const PANEL: u32 = 0x17141f;
const RAISED: u32 = 0x1d1927;
const ACTION_BAR: u32 = 0x191520;
const STATUS_BAR: u32 = 0x14111b;
const SELECTED: u32 = 0x2a2338;
const BORDER: u32 = 0x2a2436;
const TEXT: u32 = 0xfaf6ff;
const TEXT_SECONDARY: u32 = 0xc9bedb;
const TEXT_MUTED: u32 = 0x8f84a1;
const ACCENT: u32 = 0xd9c0ff;
const ON_ACCENT: u32 = 0x241a33;
const WARNING: u32 = 0xffcf70;
const SUCCESS: u32 = 0x5be38a;

const SANS: &str = "IBM Plex Sans JP";
const MONO: &str = "JetBrains Mono";

/// The list font and line box. These values also drive the row height, so the
/// wrapping measured here is the wrapping the row draws.
const BODY_SIZE: f32 = 13.5;
const BODY_LINE_HEIGHT: f32 = 19.0;
const ROW_MAX_LINES: usize = 3;
/// Enough characters to decide a three-line preview even when the text is very
/// narrow. Longer captures are never shaped whole.
const PREVIEW_PROBE_CHARS: usize = ROW_MAX_LINES * 512;
/// A list row is the panel width minus the panel border, the list padding,
/// the accent bar, the time gutter and the three gaps between the row parts.
const ROW_TEXT_BASE_WIDTH: f32 = PANEL_W - 2.0 - 2.0 * 16.0 - 2.0 - 44.0 - 3.0 * 10.0;
const ROW_TRAILER_GAP: f32 = 6.0;
/// Room the selection check box takes from a row (the box and its gap).
const ROW_MARK_WIDTH: f32 = 26.0 + 10.0;

const CURSOR_FILE: &str = "hud-cursor.json";
const CURSOR_VERSION: u8 = 1;
/// A cursor older than this is not worth restoring: after a night or a day the
/// user has lost the thread, and opening at the top is less surprising.
const CURSOR_RESTORE_MICROS: i64 = 8 * 60 * 60 * 1_000_000;

const DRAFT_FILE: &str = "hud-draft.json";
const DRAFT_VERSION: u8 = 1;

fn icon(symbol: &'static icons::Symbol, size: f32) -> Div {
    use std::collections::HashSet;
    thread_local! {
        static FONTS: RefCell<HashSet<*const u8>> = RefCell::new(HashSet::new());
    }
    if FONTS.with(|fonts| fonts.borrow_mut().insert(symbol.font.as_ptr())) {
        register_font_as(symbol.font, symbol.family).expect("the font of an icon");
    }
    div()
        .size(size)
        .flex_none()
        .font_family(symbol.family)
        .text_size(size)
        .line_height(LineHeight::Relative(1.0))
        .text_align(TextAlign::Center)
        .select_none()
        .child(text(symbol.ch.to_string()))
}

fn ui_text(label: impl Into<String>, size: f32, color: u32) -> Text {
    text(label.into())
        .font_family(SANS)
        .text_size(size)
        .text_color(rgb(color))
}

fn mono_text(label: impl Into<String>, size: f32, color: u32) -> Text {
    text(label.into())
        .font_family(MONO)
        .text_size(size)
        .text_color(rgb(color))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    Capture,
}

impl Mode {
    fn size(self) -> (i32, i32) {
        (SURFACE_W, SURFACE_H)
    }

    fn input(self) -> Vec<RectI> {
        let (w, h) = match self {
            Mode::List => (PANEL_W, PANEL_H),
            Mode::Capture => (CAPTURE_W, CAPTURE_H),
        };
        vec![RectI::new(
            ((SURFACE_W as f32 - w) / 2.0) as i32,
            ((SURFACE_H as f32 - h) / 2.0) as i32,
            w as i32,
            h as i32,
        )]
    }
}

/// The archive axis. Snoozed sits before Inbox so the middle view is the
/// default and `H` / `L` step away from it in either direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveView {
    Snoozed,
    Inbox,
    Archived,
}

impl ArchiveView {
    const ORDER: [Self; 3] = [Self::Snoozed, Self::Inbox, Self::Archived];

    const fn index(self) -> usize {
        match self {
            Self::Snoozed => 0,
            Self::Inbox => 1,
            Self::Archived => 2,
        }
    }

    fn next(self) -> Self {
        Self::ORDER[(self.index() + 1) % Self::ORDER.len()]
    }

    fn previous(self) -> Self {
        Self::ORDER[(self.index() + Self::ORDER.len() - 1) % Self::ORDER.len()]
    }

    fn label(self) -> &'static str {
        match self {
            Self::Snoozed => "Snoozed",
            Self::Inbox => "Inbox",
            Self::Archived => "Archived",
        }
    }
}

/// The archive view and the pin filter are independent: a pinned capture is
/// pinned in any view. Same pairing as the Android filter and `mote-core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListFilter {
    view: ArchiveView,
    pinned: bool,
}

impl ListFilter {
    const fn inbox() -> Self {
        Self {
            view: ArchiveView::Inbox,
            pinned: false,
        }
    }

    fn matches(self, capture: &Capture, now: i64) -> bool {
        let view_matches = match self.view {
            ArchiveView::Snoozed => capture.is_snoozed(now),
            ArchiveView::Inbox => !capture.archived && !capture.is_snoozed(now),
            ArchiveView::Archived => capture.archived,
        };
        view_matches && (!self.pinned || capture.pinned)
    }

    /// The time this view uses for the row and its day header. Snoozed rows
    /// show their deadline; Inbox rows that came back show their return time.
    fn time_of(self, capture: &Capture, now: i64) -> i64 {
        match self.view {
            ArchiveView::Snoozed => capture
                .snoozed_until_micros
                .unwrap_or_else(|| capture.created_at()),
            ArchiveView::Inbox | ArchiveView::Archived => capture.inbox_time(now),
        }
    }

    /// Pending captures are neither archived nor pinned, so they only appear
    /// in the unfiltered Inbox.
    fn keeps_pending(self) -> bool {
        self.view == ArchiveView::Inbox && !self.pinned
    }

    fn label(self) -> &'static str {
        if !self.pinned {
            return self.view.label();
        }
        match self.view {
            ArchiveView::Snoozed => "Snoozed・Pinned",
            ArchiveView::Inbox => "Inbox・Pinned",
            ArchiveView::Archived => "Archived・Pinned",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LastCursor {
    id: String,
    used_at_micros: i64,
}

/// One unfinished reply, kept with the capture it answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ReplyDraft {
    reply_to: String,
    body: String,
}

/// The sheet that was open when the HUD was last closed. It is only resumed
/// for a plain summon, so opening a specific capture keeps its detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DraftResume {
    Capture,
    Reply { reply_to: String },
}

/// The text of the sheets that were closed before they were saved. It is
/// written after every change, so closing the HUD (or the daemon) does not lose
/// what was typed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Drafts {
    #[serde(default)]
    capture: String,
    /// One unfinished reply for each capture. A reply is only restored on the
    /// capture it answers.
    #[serde(default)]
    replies: Vec<ReplyDraft>,
    /// Set while a compose sheet holds unsent text, so the next summon can
    /// show the same sheet instead of only restoring its text.
    #[serde(default)]
    resume: Option<DraftResume>,
}

impl Drafts {
    fn capture_body(&self) -> String {
        self.capture.clone()
    }

    fn reply_body(&self, reply_to: &str) -> String {
        self.replies
            .iter()
            .find(|draft| draft.reply_to == reply_to)
            .map(|draft| draft.body.clone())
            .unwrap_or_default()
    }

    fn resume(&self) -> Option<DraftResume> {
        self.resume.clone()
    }

    fn set_resume(&mut self, resume: Option<DraftResume>) {
        self.resume = resume;
        self.drop_stale_resume();
    }

    /// Stores the text of a sheet. Whitespace alone is not a draft; clearing
    /// the input is how the user discards one.
    fn record(&mut self, reply_to: Option<&str>, body: &str) {
        if body.trim().is_empty() {
            self.clear(reply_to);
            return;
        }
        match reply_to {
            Some(id) if is_hex_id(id) => {
                if let Some(draft) = self.replies.iter_mut().find(|draft| draft.reply_to == id) {
                    draft.body = body.to_owned();
                } else {
                    self.replies.push(ReplyDraft {
                        reply_to: id.to_owned(),
                        body: body.to_owned(),
                    });
                }
            }
            Some(_) => {}
            None => self.capture = body.to_owned(),
        }
        self.resume = match reply_to {
            Some(id) if is_hex_id(id) => Some(DraftResume::Reply {
                reply_to: id.to_owned(),
            }),
            None => Some(DraftResume::Capture),
            Some(_) => None,
        };
    }

    /// Drops a saved draft after it was sent, or after its text was erased.
    fn clear(&mut self, reply_to: Option<&str>) {
        match reply_to {
            Some(id) => {
                self.clear_reply(id);
                if matches!(&self.resume, Some(DraftResume::Reply { reply_to }) if reply_to == id) {
                    self.resume = None;
                }
            }
            None => {
                self.capture.clear();
                if matches!(self.resume, Some(DraftResume::Capture)) {
                    self.resume = None;
                }
            }
        }
    }

    fn clear_reply(&mut self, id: &str) {
        self.replies.retain(|draft| draft.reply_to != id);
    }

    fn is_empty(&self) -> bool {
        self.capture.is_empty() && self.replies.is_empty() && self.resume.is_none()
    }

    /// A resume marker that points at text which is no longer there would open
    /// an empty sheet.
    fn drop_stale_resume(&mut self) {
        let valid = match &self.resume {
            Some(DraftResume::Capture) => !self.capture.is_empty(),
            Some(DraftResume::Reply { reply_to }) => {
                self.replies.iter().any(|draft| draft.reply_to == *reply_to)
            }
            None => return,
        };
        if !valid {
            self.resume = None;
        }
    }

    fn normalize(&mut self) {
        if self.capture.trim().is_empty() {
            self.capture.clear();
        }
        self.replies
            .retain(|draft| !draft.body.trim().is_empty() && is_hex_id(&draft.reply_to));
        // A file written by an older build may hold two drafts for one capture.
        let mut seen = std::collections::HashSet::new();
        let mut deduped = Vec::with_capacity(self.replies.len());
        for draft in self.replies.drain(..).rev() {
            if seen.insert(draft.reply_to.clone()) {
                deduped.push(draft);
            }
        }
        deduped.reverse();
        self.replies = deduped;
        self.drop_stale_resume();
    }
}

/// The daemon's draft state, shared by every surface it opens.
#[derive(Clone, Copy)]
struct DraftStore {
    drafts: Signal<Drafts>,
    persist: bool,
}

impl DraftStore {
    fn empty(persist: bool) -> Self {
        Self {
            drafts: signal(Drafts::default()),
            persist,
        }
    }

    fn capture_body(self) -> String {
        self.drafts.get_untracked().capture_body()
    }

    fn reply_body(self, reply_to: &str) -> String {
        self.drafts.get_untracked().reply_body(reply_to)
    }

    fn resume(self) -> Option<DraftResume> {
        self.drafts.get_untracked().resume()
    }

    fn set_resume(self, resume: Option<DraftResume>) {
        let mut drafts = self.drafts.get_untracked();
        drafts.set_resume(resume);
        self.drafts.set(drafts);
        self.save();
    }

    fn record(self, reply_to: Option<&str>, body: &str) {
        let mut drafts = self.drafts.get_untracked();
        drafts.record(reply_to, body);
        self.drafts.set(drafts);
        self.save();
    }

    fn clear(self, reply_to: Option<&str>) {
        let mut drafts = self.drafts.get_untracked();
        drafts.clear(reply_to);
        self.drafts.set(drafts);
        self.save();
    }

    fn save(self) {
        if self.persist {
            save_drafts(&self.drafts.get_untracked());
        }
    }
}

#[derive(Clone, Copy)]
struct UiState {
    query: Signal<String>,
    selected: Signal<usize>,
    selected_id: Signal<Option<String>>,
    /// The cursor of the previous summon. It outlives the surface (and the
    /// process, through `hud-cursor.json`), so the list opens on the last
    /// capture instead of the top while the cursor is still fresh.
    last_cursor: Signal<Option<LastCursor>>,
    /// Whether this state belongs to the daemon and may write the cursor file.
    persist_cursor: bool,
    /// The text of closed, unsaved sheets. It outlives the surface so the next
    /// summon can continue where the last one stopped.
    drafts: DraftStore,
    search: NodeRef,
    search_focused: Signal<bool>,
    root: NodeRef,
    list: NodeRef,
    detail: Signal<Option<String>>,
    command: Signal<bool>,
    command_query: Signal<String>,
    command_selected: Signal<usize>,
    command_search: NodeRef,
    confirm: Signal<Option<String>>,
    confirm_delete: Signal<bool>,
    reply: Signal<Option<String>>,
    snooze: Signal<Option<String>>,
    snooze_input: Signal<String>,
    snooze_input_ref: NodeRef,
    snooze_focused: Signal<bool>,
    snooze_error: Signal<Option<String>>,
    capture_open: Signal<bool>,
    help: Signal<bool>,
    filter: Signal<ListFilter>,
    process: Signal<Option<String>>,
    process_selected: Signal<usize>,
    scroll_y: Signal<f32>,
    detail_scroll: NodeRef,
    wiki_selection: Signal<Vec<String>>,
    wiki_sources: Signal<Vec<Capture>>,
    wiki_open: Signal<bool>,
    wiki_month: Signal<Option<time::Date>>,
    wiki_date: Signal<Option<time::Date>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionBarMode {
    Capture,
    Selection,
    Overlay,
}

impl UiState {
    fn new() -> Self {
        Self::with_last_cursor(signal(None), DraftStore::empty(false), false)
    }

    fn with_last_cursor(
        last_cursor: Signal<Option<LastCursor>>,
        drafts: DraftStore,
        persist_cursor: bool,
    ) -> Self {
        Self {
            query: signal(String::new()),
            selected: signal(0usize),
            selected_id: signal(None),
            last_cursor,
            persist_cursor,
            drafts,
            search: node_ref(),
            search_focused: signal(false),
            root: node_ref(),
            list: node_ref(),
            detail: signal(None),
            command: signal(false),
            command_query: signal(String::new()),
            command_selected: signal(0usize),
            command_search: node_ref(),
            confirm: signal(None),
            confirm_delete: signal(false),
            reply: signal(None),
            snooze: signal(None),
            snooze_input: signal(String::new()),
            snooze_input_ref: node_ref(),
            snooze_focused: signal(false),
            snooze_error: signal(None),
            capture_open: signal(false),
            help: signal(false),
            filter: signal(ListFilter::inbox()),
            process: signal(None),
            process_selected: signal(0usize),
            scroll_y: signal(0.0f32),
            detail_scroll: node_ref(),
            wiki_selection: signal(Vec::new()),
            wiki_sources: signal(Vec::new()),
            wiki_open: signal(false),
            wiki_month: signal(None),
            wiki_date: signal(None),
        }
    }

    fn has_overlay(self) -> bool {
        self.command.get()
            || self.confirm.get().is_some()
            || self.reply.get().is_some()
            || self.snooze.get().is_some()
            || self.wiki_open.get()
            || self.capture_open.get()
            || self.help.get()
            || self.process.get().is_some()
    }

    fn action_bar_mode(self) -> ActionBarMode {
        if self.has_overlay() {
            ActionBarMode::Overlay
        } else if self.wiki_selection.get().is_empty() {
            ActionBarMode::Capture
        } else {
            ActionBarMode::Selection
        }
    }
}

fn set_view(ui: UiState, view: ArchiveView) {
    let filter = ui.filter.get();
    if filter.view == view {
        return;
    }
    ui.filter.set(ListFilter { view, ..filter });
    reset_selection(ui);
}

fn step_view(ui: UiState, forward: bool) {
    let filter = ui.filter.get();
    let view = if forward {
        filter.view.next()
    } else {
        filter.view.previous()
    };
    ui.filter.set(ListFilter { view, ..filter });
    reset_selection(ui);
}

fn toggle_pin_filter(ui: UiState) {
    let filter = ui.filter.get();
    ui.filter.set(ListFilter {
        pinned: !filter.pinned,
        ..filter
    });
    reset_selection(ui);
}

fn reset_selection(ui: UiState) {
    ui.selected.set(0);
    ui.selected_id.set(None);
    ui.wiki_selection.set(Vec::new());
    reset_scroll(ui);
}

/// Opens the capture sheet and remembers it for the next summon. A sheet with
/// no text yet is not resumed, so leaving an empty input does not reopen it.
fn open_capture(ui: UiState) {
    let drafts = ui.drafts;
    let has_text = !drafts.capture_body().trim().is_empty();
    drafts.set_resume(has_text.then_some(DraftResume::Capture));
    ui.capture_open.set(true);
}

fn close_capture(ui: UiState) {
    ui.capture_open.set(false);
    ui.drafts.set_resume(None);
    ui.root.focus();
}

/// Opens the reply sheet for one capture with its own draft.
fn open_reply(ui: UiState, id: String) {
    let drafts = ui.drafts;
    let has_text = !drafts.reply_body(&id).trim().is_empty();
    drafts.set_resume(has_text.then(|| DraftResume::Reply {
        reply_to: id.clone(),
    }));
    ui.reply.set(Some(id));
}

fn close_reply(ui: UiState) {
    ui.reply.set(None);
    ui.drafts.set_resume(None);
    ui.root.focus();
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(index) = args.iter().position(|arg| arg == "--snapshot") {
        let out = args
            .get(index + 1)
            .filter(|value| !value.starts_with("--"))
            .cloned()
            .unwrap_or_else(|| "target/mote-hud-panel.png".into());
        let filter = args
            .iter()
            .position(|arg| arg == "--snapshot-filter")
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
            .map(snapshot_filter)
            .unwrap_or_else(ListFilter::inbox);
        snapshot(&out, filter);
        return;
    }
    if let Some(index) = args.iter().position(|arg| arg == "--bench-list") {
        let count = args
            .get(index + 1)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1000);
        bench_list(count);
        return;
    }
    if args.iter().any(|arg| arg == "--daemon") {
        daemon();
        return;
    }
    let command = match args.first().map(String::as_str) {
        Some("capture") => "capture",
        Some("open") => {
            if let Some(id) = args.get(1) {
                if !connect_or_start() {
                    std::process::exit(1);
                }
                send(&format!("open {id}"));
                return;
            }
            "open"
        }
        Some("close") => "close",
        Some("quit") => "quit",
        Some("toggle") | None => "toggle",
        Some(other) => {
            eprintln!("mote-hud: unknown command `{other}`");
            std::process::exit(2);
        }
    };
    if !connect_or_start() {
        std::process::exit(1);
    }
    send(command);
}

fn snapshot(out: &str, filter: ListFilter) {
    let scale = 1.5;
    let width = (SURFACE_W as f64 * scale) as u32;
    let height = (SURFACE_H as f64 * scale) as u32;
    let ui = UiState::new();
    ui.filter.set(filter);
    let model = snapshot_model(filter);
    anti_webui::app::headless::render_png(out, width, height, scale, || {
        surface(static_panel(&model, ui))
    })
    .expect("the snapshot");
    println!("wrote {out} ({width}x{height})");
}

fn snapshot_model(filter: ListFilter) -> Model {
    let mut model = fixture_model();
    if filter.view == ArchiveView::Snoozed {
        let now = now();
        let mut deadline = now + 2 * 3_600_000_000;
        for capture in model
            .captures
            .iter_mut()
            .filter(|capture| !capture.archived)
            .take(2)
        {
            capture.snoozed_until_micros = Some(deadline);
            deadline += 3_600_000_000;
        }
    }
    model
}

fn snapshot_filter(value: &str) -> ListFilter {
    match value {
        "snoozed" => ListFilter {
            view: ArchiveView::Snoozed,
            pinned: false,
        },
        "archived" => ListFilter {
            view: ArchiveView::Archived,
            pinned: false,
        },
        "pinned" => ListFilter {
            view: ArchiveView::Inbox,
            pinned: true,
        },
        "snoozed-pinned" => ListFilter {
            view: ArchiveView::Snoozed,
            pinned: true,
        },
        "archived-pinned" => ListFilter {
            view: ArchiveView::Archived,
            pinned: true,
        },
        _ => ListFilter::inbox(),
    }
}

// ---------------------------------------------------------------------------
// IPC
// ---------------------------------------------------------------------------

fn socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MOTE_HUD_SOCKET") {
        return PathBuf::from(path);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("mote-hud.sock")
}

fn connect_or_start() -> bool {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        return true;
    }
    let exe = std::env::current_exe().expect("the current binary");
    let _ = Command::new(exe)
        .arg("--daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        if UnixStream::connect(&path).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("mote-hud: the daemon did not start");
    false
}

fn send(command: &str) {
    let path = socket_path();
    match UnixStream::connect(&path) {
        Ok(mut stream) => {
            let _ = stream.write_all(command.as_bytes());
            let _ = stream.write_all(b"\n");
        }
        Err(error) => eprintln!("mote-hud: cannot reach the daemon: {error}"),
    }
}

#[derive(Clone, Debug)]
enum Message {
    Toggle,
    Open,
    OpenCapture(String),
    Capture,
    Close,
    Quit,
}

/// Content IDs are 32-byte hex strings on the wire; anything else is not a
/// capture to open.
fn is_hex_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Daemon and surface
// ---------------------------------------------------------------------------

fn daemon() {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        eprintln!("mote-hud: already running");
        return;
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap_or_else(|error| {
        eprintln!("mote-hud: cannot bind {}: {error}", path.display());
        std::process::exit(1);
    });
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));

    let session = Session::start(None);
    spawn_signal_quit();
    let result = Shell::new().namespace("mote-hud").run(move || {
        let last_cursor: Signal<Option<LastCursor>> = signal(load_last_cursor());
        let drafts = DraftStore::load(true);
        let layer: Rc<RefCell<Option<LayerHandle>>> = Rc::new(RefCell::new(None));
        let layer_for_channel = layer.clone();
        let session = session.clone();
        let sender = ui_channel(move |message: Message| {
            let open = layer_for_channel
                .borrow()
                .as_ref()
                .is_some_and(|handle| handle.is_open());
            if open {
                if let Some(handle) = layer_for_channel.borrow().as_ref() {
                    handle.close();
                }
                if matches!(&message, Message::Toggle | Message::Close | Message::Quit) {
                    if matches!(&message, Message::Quit) {
                        quit();
                    }
                    return;
                }
            }
            if matches!(&message, Message::Quit) {
                quit();
                return;
            }
            let mode = match &message {
                Message::Capture => Mode::Capture,
                Message::Toggle
                | Message::Open
                | Message::OpenCapture(_)
                | Message::Close
                | Message::Quit => Mode::List,
            };
            let resume_sheet = matches!(&message, Message::Toggle | Message::Open);
            let open_id = match message {
                Message::OpenCapture(id) => Some(id),
                _ => None,
            };
            session.refresh();
            let view_session = session.clone();
            let view_layer = layer.clone();
            let handle = open_layer(options(mode), move || {
                let ui = UiState::with_last_cursor(last_cursor, drafts, true);
                if matches!(mode, Mode::Capture) {
                    let has_text = !drafts.capture_body().trim().is_empty();
                    drafts.set_resume(has_text.then_some(DraftResume::Capture));
                } else if resume_sheet {
                    match drafts.resume() {
                        Some(DraftResume::Capture) => ui.capture_open.set(true),
                        Some(DraftResume::Reply { reply_to }) => ui.reply.set(Some(reply_to)),
                        None => {}
                    }
                }
                if let Some(id) = open_id.clone() {
                    if let Some(capture) = view_session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                    {
                        let view = if capture.archived {
                            ArchiveView::Archived
                        } else if capture.is_snoozed(now()) {
                            ArchiveView::Snoozed
                        } else {
                            ArchiveView::Inbox
                        };
                        ui.filter.set(ListFilter {
                            view,
                            pinned: false,
                        });
                    }
                    ui.selected_id.set(Some(id.clone()));
                    ui.detail.set(Some(id.clone()));
                    remember_cursor(ui, &id);
                } else {
                    restore_cursor(ui);
                }
                layer_view(mode, view_session, ui, view_layer)
            });
            *layer_for_channel.borrow_mut() = Some(handle);
        });
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut line = String::new();
                let _ = BufReader::new(&mut stream).read_line(&mut line);
                let message = match line.trim() {
                    "capture" => Some(Message::Capture),
                    "open" => Some(Message::Open),
                    "close" => Some(Message::Close),
                    "quit" => Some(Message::Quit),
                    "toggle" => Some(Message::Toggle),
                    other => other
                        .strip_prefix("open ")
                        .map(str::trim)
                        .filter(|id| is_hex_id(id))
                        .map(|id| Message::OpenCapture(id.to_owned())),
                };
                if let Some(message) = message {
                    sender.send(message);
                }
            }
        });
    });
    // The layer surface is gone. Remove the endpoint so the next `mote-hud
    // toggle` starts a fresh daemon instead of finding this dead one.
    let _ = std::fs::remove_file(&path);
    if let Err(error) = result {
        eprintln!("mote-hud: {error}");
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// Cursor memory
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct CursorFile {
    version: u8,
    id: String,
    used_at_micros: i64,
}

fn state_path(file: &str) -> Result<PathBuf, String> {
    let mut directory = mote::state_dir().map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
    }
    directory.push(file);
    Ok(directory)
}

fn cursor_state_path() -> Result<PathBuf, String> {
    state_path(CURSOR_FILE)
}

/// Writes through a temporary file so a crash never leaves half a document.
fn write_private_file(path: &std::path::Path, bytes: &[u8]) {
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
        let Ok(mut file) = options
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)
        else {
            return;
        };
        if file.write_all(bytes).is_err() {
            return;
        }
    }
    let _ = std::fs::rename(&temporary, path);
}

fn load_last_cursor() -> Option<LastCursor> {
    let path = cursor_state_path().ok()?;
    let bytes = std::fs::read(&path).ok()?;
    let cursor = serde_json::from_slice::<CursorFile>(&bytes).ok()?;
    (cursor.version == CURSOR_VERSION && cursor.used_at_micros > 0 && is_hex_id(&cursor.id))
        .then_some(LastCursor {
            id: cursor.id,
            used_at_micros: cursor.used_at_micros,
        })
}

fn save_last_cursor(cursor: Option<&LastCursor>) {
    let Ok(path) = cursor_state_path() else {
        return;
    };
    let Some(cursor) = cursor.filter(|cursor| is_hex_id(&cursor.id)) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let Ok(bytes) = serde_json::to_vec(&CursorFile {
        version: CURSOR_VERSION,
        id: cursor.id.clone(),
        used_at_micros: cursor.used_at_micros,
    }) else {
        return;
    };
    write_private_file(&path, &bytes);
}

fn cursor_is_fresh(cursor: &LastCursor, now: i64) -> bool {
    now.saturating_sub(cursor.used_at_micros) <= CURSOR_RESTORE_MICROS
}

/// Opens the list at the remembered capture while it is fresh. A cursor that
/// is old is dropped here so the list opens at the newest row instead.
fn restore_cursor(ui: UiState) {
    let now = now();
    match ui.last_cursor.get_untracked() {
        Some(cursor) if cursor_is_fresh(&cursor, now) => {
            ui.selected_id.set(Some(cursor.id.clone()));
            let cursor = LastCursor {
                id: cursor.id,
                used_at_micros: now,
            };
            ui.last_cursor.set(Some(cursor.clone()));
            if ui.persist_cursor {
                save_last_cursor(Some(&cursor));
            }
        }
        Some(_) => {
            ui.last_cursor.set(None);
            if ui.persist_cursor {
                save_last_cursor(None);
            }
        }
        None => {}
    }
}

/// Records the row the list is on. Every move through the list refreshes
/// `used_at_micros`, so the cursor stays restorable while the HUD is in use.
fn remember_cursor(ui: UiState, id: &str) {
    let cursor = LastCursor {
        id: id.to_owned(),
        used_at_micros: now(),
    };
    ui.last_cursor.set(Some(cursor.clone()));
    if ui.persist_cursor && is_hex_id(id) {
        save_last_cursor(Some(&cursor));
    }
}

// ---------------------------------------------------------------------------
// Draft memory
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct DraftFile {
    version: u8,
    #[serde(default)]
    capture: String,
    #[serde(default)]
    replies: Vec<ReplyDraft>,
    #[serde(default)]
    resume: Option<DraftResume>,
}

impl DraftStore {
    /// Reads the unfinished text once per daemon. The file belongs to this
    /// user and holds no credential, so a corrupt or older file is simply
    /// ignored.
    fn load(persist: bool) -> Self {
        Self {
            drafts: signal(load_drafts()),
            persist,
        }
    }
}

fn load_drafts() -> Drafts {
    let Ok(path) = state_path(DRAFT_FILE) else {
        return Drafts::default();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Drafts::default();
    };
    let Ok(file) = serde_json::from_slice::<DraftFile>(&bytes) else {
        return Drafts::default();
    };
    if file.version != DRAFT_VERSION {
        return Drafts::default();
    }
    let mut drafts = Drafts {
        capture: file.capture,
        replies: file.replies,
        resume: file.resume,
    };
    drafts.normalize();
    drafts
}

fn save_drafts(drafts: &Drafts) {
    let Ok(path) = state_path(DRAFT_FILE) else {
        return;
    };
    if drafts.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let Ok(bytes) = serde_json::to_vec(&DraftFile {
        version: DRAFT_VERSION,
        capture: drafts.capture.clone(),
        replies: drafts.replies.clone(),
        resume: drafts.resume.clone(),
    }) else {
        return;
    };
    write_private_file(&path, &bytes);
}

/// Close the HUD the same way the `quit` command does when a session manager
/// asks the daemon to stop with SIGINT or SIGTERM.
fn spawn_signal_quit() {
    std::thread::spawn(|| {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("mote-hud: cannot build the signal runtime: {error}");
                return;
            }
        };
        runtime.block_on(async {
            #[cfg(unix)]
            {
                let mut terminate =
                    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    {
                        Ok(terminate) => terminate,
                        Err(error) => {
                            eprintln!("mote-hud: cannot watch SIGTERM: {error}");
                            return;
                        }
                    };
                tokio::select! {
                    result = tokio::signal::ctrl_c() => {
                        if let Err(error) = result {
                            eprintln!("mote-hud: cannot watch SIGINT: {error}");
                        }
                    }
                    _ = terminate.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                if let Err(error) = tokio::signal::ctrl_c().await {
                    eprintln!("mote-hud: cannot watch SIGINT: {error}");
                    return;
                }
            }
        });
        quit();
    });
}

fn options(mode: Mode) -> LayerOptions {
    let (w, h) = mode.size();
    LayerOptions::new()
        .layer(Layer::Overlay)
        .anchor(Anchor::NONE)
        .size(w, h)
        .keyboard(Keyboard::Exclusive)
        .exclusive(Exclusive::Ignore)
        .input_region(InputRegion::Rects(mode.input()))
        .namespace("mote-hud")
}

fn layer_view(
    mode: Mode,
    session: Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let root = ui.root;
    request_frame(move |_| root.focus());
    surface(match mode {
        Mode::List => live_surface(&session, ui, layer.clone()),
        Mode::Capture => capture_panel(&session, ui),
    })
    .node_ref(root)
    .focusable()
    .on_key_down(move |event| {
        if matches!(mode, Mode::Capture) {
            if event.key == Key::Named(NamedKey::Escape) {
                close_window();
            }
            return;
        }
        if ui.confirm.get().is_some() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.confirm.set(None);
                    ui.confirm_delete.set(false);
                }
                Key::Named(NamedKey::Tab)
                | Key::Named(NamedKey::ArrowLeft)
                | Key::Named(NamedKey::ArrowRight) => {
                    ui.confirm_delete.set(!ui.confirm_delete.get());
                }
                Key::Named(NamedKey::Enter) => {
                    if ui.confirm_delete.get()
                        && let Some(id) = ui.confirm.get()
                    {
                        session.delete(&id);
                        ui.detail.set(None);
                    }
                    ui.confirm.set(None);
                    ui.confirm_delete.set(false);
                }
                _ => {}
            }
            return;
        }
        if let Some(id) = ui.process.get() {
            let capture = capture_by_id(&session, &id);
            let actions = process_actions(&session, ui, capture.as_ref());
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.process.set(None);
                    ui.root.focus();
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let next = (ui.process_selected.get() + 1).min(actions.len() - 1);
                    ui.process_selected.set(next);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    let next = ui.process_selected.get().saturating_sub(1);
                    ui.process_selected.set(next);
                }
                Key::Named(NamedKey::Enter) => {
                    let action = actions[ui.process_selected.get().min(actions.len() - 1)];
                    activate_process(action, &session, ui, &layer);
                }
                Key::Character(text) => {
                    if let Some(action) = actions.into_iter().find(|action| action.shortcut() == text) {
                        activate_process(action, &session, ui, &layer);
                    }
                }
                _ => {}
            }
            return;
        }
        if ui.help.get() {
            if event.key == Key::Named(NamedKey::Escape)
                || matches!(&event.key, Key::Character(text) if text == "?")
            {
                ui.help.set(false);
                root.focus();
            }
            return;
        }
        if ui.capture_open.get() {
            if event.key == Key::Named(NamedKey::Escape) {
                close_capture(ui);
            }
            return;
        }
        if ui.reply.get().is_some() {
            if event.key == Key::Named(NamedKey::Escape) {
                close_reply(ui);
            }
            return;
        }
        if ui.snooze.get().is_some() {
            if ui.snooze_focused.get() {
                if event.key == Key::Named(NamedKey::Escape) {
                    ui.snooze.set(None);
                    ui.snooze_focused.set(false);
                    root.focus();
                }
                return;
            }
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.snooze.set(None);
                    root.focus();
                }
                Key::Named(NamedKey::Tab) => {
                    let input = ui.snooze_input_ref;
                    request_frame(move |_| input.focus());
                }
                Key::Character(text) => match text.as_str() {
                    "1" | "2" | "3" | "4" => {
                        apply_snooze_preset(&session, ui, text.as_bytes()[0] - b'1');
                    }
                    "0" => apply_snooze(&session, ui, None),
                    _ => {}
                },
                _ => {}
            }
            return;
        }
        if ui.wiki_open.get() {
            wiki_picker::key(&session, ui, &event.key);
            return;
        }
        if ui.action_bar_mode() == ActionBarMode::Selection
            && (event.modifiers.ctrl
                || !matches!(
                    &event.key,
                    Key::Named(NamedKey::Escape | NamedKey::ArrowDown | NamedKey::ArrowUp)
                ) && !matches!(
                    &event.key,
                    Key::Character(text) if matches!(text.as_str(), "j" | "k" | "J" | "K" | "x" | "w")
                ))
        {
            return;
        }
        if event.modifiers.ctrl
            && matches!(&event.key, Key::Character(text) if text.eq_ignore_ascii_case("k"))
        {
            let opening = !ui.command.get();
            ui.command.set(opening);
            if opening {
                ui.command_query.set(String::new());
                ui.command_selected.set(0);
                let search = ui.command_search;
                request_frame(move |_| search.focus());
            } else {
                root.focus();
            }
            return;
        }
        if ui.command.get() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.command.set(false);
                    root.focus();
                }
                Key::Named(NamedKey::ArrowDown) => move_command(session.clone(), ui, 1),
                Key::Named(NamedKey::ArrowUp) => move_command(session.clone(), ui, -1),
                Key::Named(NamedKey::Enter) => {
                    if let Some(action) = command_at(&session, ui) {
                        ui.command.set(false);
                        run_command(action, &session, ui, &layer);
                        ui.root.focus();
                    }
                }
                _ => {}
            }
            return;
        }
        if ui.search_focused.get() {
            match &event.key {
                Key::Named(NamedKey::Escape) => {
                    ui.query.set(String::new());
                    session.search("");
                    ui.search_focused.set(false);
                    reset_scroll(ui);
                    root.focus();
                }
                Key::Named(NamedKey::Tab) | Key::Named(NamedKey::ArrowDown) => {
                    ui.search_focused.set(false);
                    root.focus();
                }
                Key::Named(NamedKey::Enter) => {
                    ui.search_focused.set(false);
                    root.focus();
                    if ui.detail.get().is_none()
                        && let Some(id) = selected_capture(&session, ui)
                    {
                        ui.detail.set(Some(id));
                    }
                }
                _ => {}
            }
            return;
        }
        match &event.key {
            Key::Named(NamedKey::Escape) => {
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                    set_surface(&layer, false);
                } else if !ui.wiki_selection.get().is_empty() {
                    ui.wiki_selection.set(Vec::new());
                } else if !ui.query.get().is_empty() {
                    ui.query.set(String::new());
                    session.search("");
                    reset_scroll(ui);
                } else {
                    close_window();
                }
            }
            Key::Named(NamedKey::Enter) => {
                if ui.detail.get().is_none()
                    && let Some(id) = selected_capture(&session, ui)
                {
                    ui.detail.set(Some(id));
                    set_surface(&layer, true);
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 60.0);
                } else {
                    move_selection(&session, ui, 1);
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -60.0);
                } else {
                    move_selection(&session, ui, -1);
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 400.0);
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -400.0);
                }
            }
            Key::Named(NamedKey::Space) => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 400.0);
                }
            }
            Key::Character(text)
                if (text == "J" || (text.eq_ignore_ascii_case("j") && event.modifiers.shift)) =>
            {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 300.0);
                } else {
                    move_selection(&session, ui, 5);
                }
            }
            Key::Character(text)
                if (text == "K" || (text.eq_ignore_ascii_case("k") && event.modifiers.shift)) =>
            {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -300.0);
                } else {
                    move_selection(&session, ui, -5);
                }
            }
            Key::Character(text) if text == "j" => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, 60.0);
                } else {
                    move_selection(&session, ui, 1);
                }
            }
            Key::Character(text) if text == "x" && ui.detail.get().is_none() => {
                wiki_picker::toggle_current(&session, ui);
            }
            Key::Character(text) if text == "w" && ui.detail.get().is_none() => {
                wiki_picker::open(&session, ui);
            }
            Key::Character(text) if text == "k" => {
                if ui.detail.get().is_some() {
                    scroll_detail(ui, -60.0);
                } else {
                    move_selection(&session, ui, -1);
                }
            }
            Key::Character(text)
                if (text == "L" || (text.eq_ignore_ascii_case("l") && event.modifiers.shift))
                    && ui.detail.get().is_none() =>
            {
                step_view(ui, true);
            }
            Key::Character(text)
                if (text == "H" || (text.eq_ignore_ascii_case("h") && event.modifiers.shift))
                    && ui.detail.get().is_none() =>
            {
                step_view(ui, false);
            }
            Key::Character(text) if text == "l" && !event.modifiers.shift => {
                if ui.detail.get().is_none()
                    && let Some(id) = selected_capture(&session, ui)
                {
                    ui.detail.set(Some(id));
                }
            }
            Key::Character(text) if text == "h" && !event.modifiers.shift => {
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                }
            }
            Key::Character(text) if text == "u" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                        .is_some_and(|capture| capture.archived)
                {
                    session.unarchive(&id);
                }
            }
            Key::Character(text) if text == "a" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    let archived = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                        .is_some_and(|capture| capture.archived);
                    if archived {
                        session.unarchive(&id);
                    } else {
                        session.archive(&id);
                    }
                    if ui.detail.get().is_some() {
                        ui.detail.set(None);
                        set_surface(&layer, false);
                    }
                }
            }
            Key::Character(text) if text == "p" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && let Some(capture) = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                {
                    session.pin(&id, !capture.pinned);
                }
            }
            Key::Character(text) if text == "P" && ui.detail.get().is_none() => {
                toggle_pin_filter(ui);
            }
            Key::Character(text) if text == "R" => {
                session.retry();
            }
            Key::Character(text) if text == "r" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    open_reply(ui, id);
                }
            }
            Key::Character(text) if text == "s" => {
                open_snooze(&session, ui);
            }
            Key::Character(text) if text == "d" => {
                if let Some(id) = current_capture_id(&session, ui) {
                    ui.confirm_delete.set(false);
                    ui.confirm.set(Some(id));
                }
            }
            Key::Character(text)
                if text == "C" || (text.eq_ignore_ascii_case("c") && event.modifiers.shift) =>
            {
                if let Some(capture) = current_capture(&session, ui) {
                    copy_after_clipboard(copy_body(&capture));
                }
            }
            Key::Character(text) if text == "c" => {
                if let Some(id) = current_capture_id(&session, ui)
                    && let Some(capture) = session
                        .model()
                        .get()
                        .captures
                        .iter()
                        .find(|capture| capture.id == id)
                {
                    copy_text(copy_body(capture));
                }
            }
            Key::Character(text) if text == "y" => {
                if let Some(capture) = current_capture(&session, ui)
                    && let Some(photo_id) = capture.photo_id
                {
                    session.copy_photo(&photo_id);
                }
            }
            Key::Character(text) if text == "f" && ui.detail.get().is_none() => {
                step_view(ui, true);
            }
            Key::Character(text) if text == "1" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Snoozed);
            }
            Key::Character(text) if text == "2" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Inbox);
            }
            Key::Character(text) if text == "3" && ui.detail.get().is_none() => {
                set_view(ui, ArchiveView::Archived);
            }
            Key::Character(text) if text == "i" => {
                open_capture(ui);
            }
            Key::Character(text) if text == "?" => {
                ui.help.set(true);
            }
            Key::Character(text) if text == "m" => {
                open_process(&session, ui);
            }
            Key::Character(text) if text == "/" => {
                let search = ui.search;
                request_frame(move |_| search.focus());
            }
            _ => {}
        }
    })
}

fn current_capture_id(session: &Session, ui: UiState) -> Option<String> {
    ui.detail.get().or_else(|| selected_capture(session, ui))
}

fn selected_capture(session: &Session, ui: UiState) -> Option<String> {
    let model = session.model().get();
    let entries = filtered_entries(&model, &ui.query.get(), ui.filter.get(), now());
    let cursor = selected_index(&entries, ui.selected.get(), ui.selected_id.get().as_deref());
    match entries.get(cursor).map(|entry| entry.kind) {
        Some(EntryKind::Capture(capture)) => Some(capture.id.clone()),
        _ => None,
    }
}

fn set_surface(_layer: &Rc<RefCell<Option<LayerHandle>>>, _detail: bool) {
    // The list and detail share one panel size. Resizing the layer mid-view
    // flickers on niri, so the surface never changes size.
}
fn scroll_detail(ui: UiState, delta: f32) {
    let at = ui.detail_scroll.scroll_offset().y;
    ui.detail_scroll.scroll_to(0.0, (at + delta).max(0.0));
}

fn reset_scroll(ui: UiState) {
    ui.scroll_y.set(0.0);
    ui.list.scroll_to(0.0, 0.0);
}

fn move_selection(session: &Session, ui: UiState, delta: isize) {
    let model = session.model().get();
    let query = ui.query.get();
    let entries = filtered_entries(&model, &query, ui.filter.get(), now());
    let count = entries.len();
    if count == 0 {
        ui.selected.set(0);
        ui.selected_id.set(None);
        return;
    }
    let current = ui.selected.get().min(count - 1);
    let next = (current as isize + delta).clamp(0, count as isize - 1) as usize;
    ui.selected.set(next);
    ui.selected_id.set(entries.get(next).map(entry_key));
}

fn surface(child: Div) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(child)
}

// ---------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------

fn live_surface(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let list_session = session.clone();
    let detail_session = session.clone();
    let list_layer = layer.clone();
    let detail_layer = layer.clone();
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(show(
            move || ui.detail.get().is_none(),
            move || live_panel(&list_session, ui, list_layer.clone()),
        ))
        .child(show(
            move || ui.detail.get().is_some(),
            move || detail_panel(&detail_session, ui, detail_layer.clone()),
        ))
}

/// A scrim and one sheet, clipped to the rounded panel so the transparent
/// shadow margin stays transparent.
fn hud_overlays(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> impl IntoView {
    let session = session.clone();
    show(
        move || ui.has_overlay(),
        move || {
            div()
                .absolute()
                .inset(0.0_f32)
                .z_index(20)
                .child(show(move || ui.wiki_open.get(), {
                    let session = session.clone();
                    move || wiki_picker::overlay(&session, ui)
                }))
                .child(show(move || ui.process.get().is_some(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(process_sheet(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.command.get(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(command_menu(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.capture_open.get(), {
                    let session = session.clone();
                    move || {
                        let drafts = ui.drafts;
                        let initial = drafts.capture_body();
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(compose_sheet(
                                "新しいCapture",
                                None,
                                None,
                                &session,
                                drafts,
                                initial,
                                {
                                    let ui = ui;
                                    move || close_capture(ui)
                                },
                            ))
                    }
                }))
                .child(show(move || ui.reply.get().is_some(), {
                    let session = session.clone();
                    move || {
                        let id = ui.reply.get();
                        let quote = id.as_ref().and_then(|id| {
                            session
                                .model()
                                .get()
                                .captures
                                .iter()
                                .find(|capture| capture.id == *id)
                                .map(|capture| preview(&capture.body, 46, 1).0)
                        });
                        let drafts = ui.drafts;
                        let initial = id
                            .as_deref()
                            .map(|id| drafts.reply_body(id))
                            .unwrap_or_default();
                        let reply_to = id.clone();
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(compose_sheet(
                                "返信",
                                quote,
                                reply_to,
                                &session,
                                drafts,
                                initial,
                                {
                                    let ui = ui;
                                    move || close_reply(ui)
                                },
                            ))
                    }
                }))
                .child(show(move || ui.snooze.get().is_some(), {
                    let session = session.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(snooze_sheet(&session, ui))
                    }
                }))
                .child(show(move || ui.confirm.get().is_some(), {
                    let session = session.clone();
                    let layer = layer.clone();
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000099))
                            .child(confirm_sheet(&session, ui, layer.clone()))
                    }
                }))
                .child(show(move || ui.help.get(), {
                    move || {
                        div()
                            .absolute()
                            .inset(0.0_f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(Color::from_rgba(0x00000080))
                            .child(help_sheet(ui))
                    }
                }))
        },
    )
}

/// Everything between the status bar and the action bar. Data changes rebuild
/// only the list and the status line, so the search field keeps its text.
fn live_panel(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let model = session.model();
    panel_frame(
        header(ui, Some(session.clone())),
        scroll_list(
            ui,
            dyn_view({
                let model = model.clone();
                move || list(&model.get(), ui)
            }),
        ),
        action_bar_live(session, ui, layer.clone()),
        dyn_view({
            let model = model.clone();
            move || status_bar(&model.get(), ui.action_bar_mode())
        }),
        hud_overlays(session, ui, layer),
    )
}

fn panel_frame(
    header: Div,
    list: impl IntoView,
    actions: Div,
    status: impl IntoView,
    overlay: impl IntoView,
) -> Div {
    div()
        .w(PANEL_W)
        .h(PANEL_H)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .relative()
        .child(header)
        .child(list)
        .child(actions)
        .child(status)
        .child(overlay)
}

fn static_panel(model: &Model, ui: UiState) -> Div {
    panel_frame(
        header(ui, None),
        scroll_list(ui, list(model, ui)),
        action_bar(),
        status_bar(model, ActionBarMode::Capture),
        div(),
    )
}

fn header(ui: UiState, session: Option<Session>) -> Div {
    div()
        .h(64.0_f32)
        .w_full()
        .flex_none()
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child(mark())
        .child(
            div()
                .flex_1()
                .h(40.0_f32)
                .min_w(0.0_f32)
                .rounded(9.0_f32)
                .bg(rgb(RAISED))
                .border(1.0_f32)
                .border_color(rgb(BORDER))
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .px(12.0_f32)
                .child(icon(icons::SEARCH, 15.0_f32).text_color(rgb(TEXT_MUTED)))
                .child(
                    text_input()
                        .placeholder("検索")
                        .value(ui.query)
                        .on_input(move |text| {
                            ui.query.set(text.to_owned());
                            ui.selected.set(0);
                            ui.selected_id.set(None);
                            if let Some(session) = &session {
                                session.search(text);
                            }
                        })
                        .on_focus_change(move |focused| ui.search_focused.set(focused))
                        .node_ref(ui.search)
                        .font_family(SANS)
                        .text_size(13.5_f32)
                        .flex_1()
                        .min_w(0.0_f32)
                        .text_color(rgb(TEXT)),
                )
                .child(
                    div()
                        .w(20.0_f32)
                        .h(20.0_f32)
                        .rounded(4.0_f32)
                        .bg(rgb(BORDER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            text(move || {
                                if ui.search_focused.get() {
                                    "Tab".to_owned()
                                } else {
                                    "/".to_owned()
                                }
                            })
                            .font_family(MONO)
                            .text_size(9.0_f32)
                            .text_color(rgb(TEXT_SECONDARY)),
                        ),
                ),
        )
        .child(dyn_view(move || filter_controls(ui)))
        .child(
            div()
                .w(40.0_f32)
                .h(40.0_f32)
                .rounded(9.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_capture(ui))
                .child(icon(icons::ADD, 16.0_f32).text_color(rgb(ACCENT))),
        )
}

/// The three archive views and the pin toggle sit side by side, as on Android:
/// the pin filter narrows whichever view is selected.
fn filter_controls(ui: UiState) -> Div {
    let filter = ui.filter.get();
    let mut views = div()
        .h(40.0_f32)
        .flex()
        .flex_row()
        .rounded(9.0_f32)
        .bg(rgb(RAISED))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .overflow_hidden();
    for (index, view) in ArchiveView::ORDER.into_iter().enumerate() {
        if index > 0 {
            views = views.child(div().w(1.0_f32).h(22.0_f32).flex_none().bg(rgb(BORDER)));
        }
        let active = filter.view == view;
        views = views.child(
            filter_button(view_icon(view), active)
                .bg(if active {
                    rgb(ACCENT)
                } else {
                    Color::TRANSPARENT
                })
                .on_click(move |_| set_view(ui, view)),
        );
    }
    div()
        .h(40.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(views)
        .child(
            filter_button(icons::BOOKMARK, filter.pinned)
                .rounded(9.0_f32)
                .bg(rgb(if filter.pinned { ACCENT } else { RAISED }))
                .border(1.0_f32)
                .border_color(rgb(if filter.pinned { ACCENT } else { BORDER }))
                .on_click(move |_| toggle_pin_filter(ui)),
        )
}

fn view_icon(view: ArchiveView) -> &'static icons::Symbol {
    match view {
        ArchiveView::Snoozed => icons::SNOOZE,
        ArchiveView::Inbox => icons::INBOX,
        ArchiveView::Archived => icons::ARCHIVE,
    }
}

fn filter_button(symbol: &'static icons::Symbol, active: bool) -> Div {
    div()
        .w(40.0_f32)
        .h(40.0_f32)
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorIcon::Pointer)
        .child(icon(symbol, 15.0_f32).text_color(rgb(if active { ON_ACCENT } else { TEXT_MUTED })))
}

fn keycap(label: &str) -> Div {
    div()
        .h(16.0_f32)
        .px(4.0_f32)
        .rounded(4.0_f32)
        .bg(rgb(BORDER))
        .flex()
        .items_center()
        .justify_center()
        .child(mono_text(label.to_owned(), 8.5, TEXT_SECONDARY))
}

fn mark() -> Div {
    div()
        .w(18.0_f32)
        .h(18.0_f32)
        .relative()
        .flex_none()
        .child(
            div()
                .absolute()
                .left(2.0_f32)
                .top(9.0_f32)
                .w(4.0_f32)
                .h(4.0_f32)
                .rounded(2.0_f32)
                .bg(rgb(ACCENT)),
        )
        .child(
            div()
                .absolute()
                .left(7.0_f32)
                .top(3.0_f32)
                .w(6.0_f32)
                .h(6.0_f32)
                .rounded(3.0_f32)
                .bg(Color::from_rgba(0xd9c0ffe6)),
        )
        .child(
            div()
                .absolute()
                .left(13.0_f32)
                .top(12.0_f32)
                .w(3.0_f32)
                .h(3.0_f32)
                .rounded(2.0_f32)
                .bg(Color::from_rgba(0xd9c0ffa6)),
        )
}

struct Row {
    time: String,
    body: String,
    body_width: f32,
    height: f32,
    cursor: bool,
    trailer: Option<String>,
    pin: bool,
    pending: bool,
    archived: bool,
    reply_parent: Option<String>,
    wiki_eligible: bool,
    mark: Option<bool>,
}

struct Entry<'a> {
    micros: i64,
    body: &'a str,
    kind: EntryKind<'a>,
}

#[derive(Clone, Copy)]
enum EntryKind<'a> {
    Capture(&'a Capture),
    Pending,
}

fn entry_key(entry: &Entry<'_>) -> String {
    match entry.kind {
        EntryKind::Capture(capture) => capture.id.clone(),
        EntryKind::Pending => format!("pending:{}:{}", entry.micros, entry.body),
    }
}

/// Current time in UTC microseconds. Snooze deadlines are compared against it,
/// so a missing clock falls back to the epoch instead of panicking.
fn now() -> i64 {
    now_micros().unwrap_or(0)
}

fn entries<'a>(model: &'a Model, filter: ListFilter, now: i64) -> Vec<Entry<'a>> {
    let mut entries: Vec<Entry<'a>> = Vec::new();
    if filter.keeps_pending() {
        entries.extend(model.pending.iter().map(|pending| Entry {
            micros: pending.created_at_micros,
            body: &pending.body,
            kind: EntryKind::Pending,
        }));
    }
    entries.extend(
        model
            .captures
            .iter()
            .filter(|capture| filter.matches(capture, now))
            .map(|capture| Entry {
                micros: filter.time_of(capture, now),
                body: &capture.body,
                kind: EntryKind::Capture(capture),
            }),
    );
    entries.sort_by_key(|left| std::cmp::Reverse(left.micros));
    entries
}

fn filtered_entries<'a>(
    model: &'a Model,
    query: &str,
    filter: ListFilter,
    now: i64,
) -> Vec<Entry<'a>> {
    let query = query.trim();
    if query.is_empty() {
        return entries(model, filter, now);
    }
    let search = &model.search;
    if search.query != query || search.loading || search.failed {
        return Vec::new();
    }
    let by_id: HashMap<&str, &Capture> = model
        .captures
        .iter()
        .map(|capture| (capture.id.as_str(), capture))
        .collect();
    search
        .ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|capture| filter.matches(capture, now))
        .map(|capture| Entry {
            micros: filter.time_of(capture, now),
            body: &capture.body,
            kind: EntryKind::Capture(capture),
        })
        .collect()
}

#[allow(clippy::large_enum_variant)]
enum ListItem {
    Node(Div, f32),
    Entry(usize, f32),
}

/// The row to select on the next render. A remembered capture wins while it is
/// still in the filtered list; otherwise the current row stays, and a list
/// that contains neither opens at the top. At summon time the current row is
/// the top, so a capture that was archived or snoozed selects the newest Inbox
/// row.
fn selected_index(entries: &[Entry<'_>], current: usize, id: Option<&str>) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let selected = id
        .and_then(|id| entries.iter().position(|entry| entry_key(entry) == id))
        .unwrap_or(current);
    selected.min(entries.len() - 1)
}

fn list(model: &Model, ui: UiState) -> Div {
    let filter = ui.filter.get();
    let now = now();
    let query = ui.query.get();
    let searching = !query.trim().is_empty();
    let entries = filtered_entries(model, &query, filter, now);
    let selected = selected_index(&entries, ui.selected.get(), ui.selected_id.get().as_deref());
    let wiki_selection = ui.wiki_selection.get();
    // An empty list keeps `selected_id`: the model is still loading, and the id
    // it holds is where the list should open once the captures arrive.
    if !entries.is_empty() {
        let id = entry_key(&entries[selected]);
        if ui.selected_id.get().as_deref() != Some(id.as_str()) {
            ui.selected_id.set(Some(id.clone()));
        }
        if ui
            .last_cursor
            .get_untracked()
            .as_ref()
            .map(|cursor| cursor.id.as_str())
            != Some(id.as_str())
        {
            remember_cursor(ui, &id);
        }
    }
    ui.selected.set(selected);
    let scroll = ui.scroll_y.get();

    if entries.is_empty() {
        return empty_state(model, filter, &query);
    }

    let mut items: Vec<ListItem> = Vec::new();
    let mut rows: Vec<Row> = Vec::with_capacity(entries.len());
    let mut current_day: Option<(i32, u8, u8)> = None;
    let mut offset = 0.0_f32;
    let mut selected_offset = 0.0_f32;
    for (index, entry) in entries.iter().enumerate() {
        let time = local_at(entry.micros);
        let day = (time.year(), time.month() as u8, time.day());
        if !searching && current_day != Some(day) {
            items.push(ListItem::Node(date_header(&date_label(time)), 32.0));
            offset += 32.0;
            current_day = Some(day);
        }
        let (wiki_eligible, mark) = if wiki_selection.is_empty() {
            (false, None)
        } else {
            let wiki_eligible = match entry.kind {
                EntryKind::Capture(capture) => wiki_copy::eligible(capture, now),
                EntryKind::Pending => false,
            };
            let marked = match entry.kind {
                EntryKind::Capture(capture) => wiki_selection.contains(&capture.id),
                EntryKind::Pending => false,
            };
            (wiki_eligible, (wiki_eligible || marked).then_some(marked))
        };
        let mut item = row_of(
            entry,
            reply_parent_preview(model, entry),
            if mark.is_some() { ROW_MARK_WIDTH } else { 0.0 },
        );
        item.cursor = index == selected;
        item.wiki_eligible = wiki_eligible;
        item.mark = mark;
        if index == selected {
            selected_offset = offset;
        }
        let height = item.height;
        rows.push(item);
        items.push(ListItem::Entry(index, height));
        offset += height;
    }
    let total_height = offset;

    let view_start = (scroll - 200.0).max(0.0);
    let view_end = scroll + 520.0 + 200.0;
    let mut children: Vec<Div> = Vec::new();
    let mut at = 0.0_f32;
    let mut last_end = 0.0_f32;
    let mut top_added = false;
    for item in items {
        let height = match &item {
            ListItem::Node(_, h) | ListItem::Entry(_, h) => *h,
        };
        if at + height < view_start {
            at += height;
            continue;
        }
        if at > view_end {
            break;
        }
        let (child, height) = match item {
            ListItem::Node(child, height) => (child, height),
            ListItem::Entry(index, height) => {
                let item = &rows[index];
                let id = match entries[index].kind {
                    EntryKind::Capture(capture) => Some(capture.id.clone()),
                    EntryKind::Pending => None,
                };
                let wiki_eligible = item.wiki_eligible;
                let was_selected = index == selected;
                let key = entry_key(&entries[index]);
                let photo_id = match entries[index].kind {
                    EntryKind::Capture(c) => c.photo_id.as_deref(),
                    _ => None,
                };
                let row = row(
                    item,
                    photo_id.map(|id| photo_view(model, id, 128.0)),
                    item.mark,
                )
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    ui.selected.set(index);
                    ui.selected_id.set(Some(key.clone()));
                    if !ui.wiki_selection.get().is_empty() {
                        if let Some(id) = id.as_deref() {
                            wiki_picker::toggle(ui, id, wiki_eligible);
                        }
                    } else if was_selected && let Some(id) = id.clone() {
                        ui.detail.set(Some(id));
                    }
                });
                (row, height)
            }
        };
        let start = at;
        at += height;
        if !top_added {
            if start > 0.0 {
                children.push(div().h(start).flex_none());
            }
            top_added = true;
        }
        last_end = at;
        children.push(child);
    }
    if last_end < total_height {
        children.push(div().h(total_height - last_end).flex_none());
    }

    let list_ref = ui.list;
    let selected_height = rows.get(selected).map(|row| row.height).unwrap_or(44.0);
    request_frame(move |_| {
        let at = list_ref.scroll_offset().y;
        let shown = 520.0;
        if let Some(target) = scroll_target(selected_offset, selected_height, at, shown) {
            // The layout of this render is still ahead of the callback. Scrolling
            // after it keeps the restored row from being clamped by the old
            // content height, which used to leave the list at the top.
            let y = window_scale().px(target);
            list_ref.scroll_to_after_layout(0, y);
        }
    });
    div().w_full().flex().flex_col().children(children)
}

/// Where the list should scroll so the selected row shows, if it isn't already
/// in the viewport.
fn scroll_target(
    selected_offset: f32,
    selected_height: f32,
    view_top: f32,
    view_height: f32,
) -> Option<f32> {
    if selected_offset < view_top {
        Some(selected_offset.max(0.0))
    } else if selected_offset + selected_height > view_top + view_height {
        Some((selected_offset + selected_height - view_height).max(0.0))
    } else {
        None
    }
}

fn scroll_list(ui: UiState, content: impl IntoView) -> Div {
    div()
        .h(520.0_f32)
        .w_full()
        .flex_none()
        .px(16.0_f32)
        .node_ref(ui.list)
        .overflow_y_scroll()
        .on_scrolled(move |point| ui.scroll_y.set(point.y))
        .flex()
        .flex_col()
        .child(content)
}

fn empty_state(model: &Model, filter: ListFilter, query: &str) -> Div {
    let filter_message = if filter.pinned {
        "ピンはありません"
    } else {
        match filter.view {
            ArchiveView::Snoozed => "スヌーズはありません",
            ArchiveView::Inbox => "Inbox は空",
            ArchiveView::Archived => "アーカイブは空",
        }
    };
    let query = query.trim();
    let message = if !query.is_empty() {
        if model.search.failed {
            "検索できません".to_owned()
        } else if model.search.loading || model.search.query != query {
            "検索中".to_owned()
        } else {
            let mut short: String = query.chars().take(16).collect();
            if query.chars().count() > 16 {
                short.push('…');
            }
            format!("「{short}」に一致なし")
        }
    } else {
        match model.status {
            Status::Connecting if model.captures.is_empty() && model.pending.is_empty() => {
                "読み込み中"
            }
            Status::Connecting => filter_message,
            Status::NoCredentials if model.captures.is_empty() => "mote connect で接続",
            Status::NoCredentials => filter_message,
            Status::Offline if model.captures.is_empty() && model.pending.is_empty() => {
                if model.from_cache {
                    "前回の一覧（接続なし）"
                } else {
                    "接続なし"
                }
            }
            Status::Offline | Status::Connected => filter_message,
        }
        .to_owned()
    };
    let mut state = div()
        .h(520.0_f32)
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(6.0_f32)
        .child(ui_text(message, 11.5, TEXT_MUTED));
    if !query.is_empty() {
        state = state.child(mono_text("Esc で検索解除", 9.5, TEXT_MUTED));
    }
    state
}

fn reply_parent_preview(model: &Model, entry: &Entry<'_>) -> Option<String> {
    let capture = match entry.kind {
        EntryKind::Capture(capture) => capture,
        EntryKind::Pending => return None,
    };
    let parent_id = capture.reply_to.as_ref()?;
    Some(
        match model
            .captures
            .iter()
            .find(|candidate| candidate.id == *parent_id)
        {
            Some(parent) => preview(&parent.body, 36, 1).0,
            None => "返信先は見つかりません".to_owned(),
        },
    )
}

#[derive(Clone)]
struct RowText {
    preview: String,
    lines: usize,
    count: Option<String>,
    /// The width the preview was wrapped at. The row draws the text at this
    /// exact width so the painted wrapping matches the one used for the height.
    width: f32,
}

#[derive(Clone, Copy, Default)]
struct TrailerFlags {
    pin: bool,
    archived: bool,
    pending: bool,
}

thread_local! {
    static ROW_TEXT_CACHE: RefCell<HashMap<(u64, usize, u32, u32), RowText>> =
        RefCell::new(HashMap::new());
}

const ROW_TEXT_CACHE_LIMIT: usize = 4096;

fn body_text_style() -> Style {
    Style::default()
        .font_family(SANS)
        .text_size(BODY_SIZE)
        .line_height(LineHeight::Px(BODY_LINE_HEIGHT))
}

fn mono_text_style(size: f32) -> Style {
    Style::default().font_family(MONO).text_size(size)
}

fn text_width(text: &str, style: &Style) -> f32 {
    shape_glyphs(text, style).width
}

/// Wrapped line count for `text` at `width` logical pixels, measured with the
/// same text stack the row draws with. A character count can't stand in for
/// this: `あ` and `a` take very different widths and mixed text is the norm.
fn wrapped_lines(text: &str, width: f32) -> usize {
    if text.is_empty() {
        return 1;
    }
    let scale = window_scale();
    let physical = scale.px(width.max(1.0));
    let mut computed = ComputedStyle::default();
    body_text_style().apply_to(&mut computed);
    let shape = ShapeStyle::from_computed(&computed, scale);
    with_text(|ts| {
        let mut layout = TextLayout::default();
        layout.shape(ts, text, 1, &shape);
        layout.break_lines(Some(physical));
        layout.layout.lines().count().max(1)
    })
}

fn flatten_body(body: &str, max_chars: usize) -> (String, bool) {
    let mut flattened = String::with_capacity(max_chars.min(body.len()));
    let mut written = 0usize;
    let mut pending_space = false;
    let mut clipped = false;
    for character in body.chars() {
        if character.is_whitespace() {
            pending_space = written > 0;
            continue;
        }
        if pending_space {
            if written >= max_chars {
                clipped = true;
                break;
            }
            flattened.push(' ');
            written += 1;
            pending_space = false;
        }
        if written >= max_chars {
            clipped = true;
            break;
        }
        flattened.push(character);
        written += 1;
    }
    (flattened, clipped)
}

fn preview_candidate(characters: &[char], take: usize) -> String {
    let prefix: String = characters[..take.min(characters.len())].iter().collect();
    format!("{}…", prefix.trim_end())
}

/// The longest prefix of `text` that still fits in `max_lines` with an ellipsis.
/// `measure` is injected so the fitting can be tested without fonts, and the
/// text is probed with a bounded prefix so a very long capture never has to be
/// shaped whole.
fn fit_preview_with(
    text: &str,
    max_lines: usize,
    clipped: bool,
    measure: &dyn Fn(&str) -> usize,
) -> (String, usize, bool) {
    let total_chars = text.chars().count();
    if total_chars == 0 {
        return (String::new(), 1, false);
    }
    let probe_len = PREVIEW_PROBE_CHARS.min(total_chars);
    let characters: Vec<char> = text.chars().take(probe_len).collect();
    let probe: String = characters.iter().collect();
    let probe_lines = measure(&probe).max(1);
    let truncated = clipped || probe_lines > max_lines || probe_len < total_chars;
    if !truncated {
        return (text.to_owned(), probe_lines, false);
    }
    let mut low = 0usize;
    let mut upper = (max_lines * 256).min(probe_len).max(1);
    if measure(&preview_candidate(&characters, upper)) > max_lines {
        while low < upper {
            let mid = low + (upper - low).div_ceil(2);
            if measure(&preview_candidate(&characters, mid)) <= max_lines {
                low = mid;
            } else {
                upper = mid - 1;
            }
        }
    } else {
        // Even the bounded probe fits. Keep as much of it as the height allows.
        low = upper;
    }
    let preview = preview_candidate(&characters, low);
    let lines = measure(&preview).clamp(1, max_lines);
    (preview, lines, true)
}

fn fit_preview(text: &str, width: f32, clipped: bool) -> (String, usize, bool) {
    fit_preview_with(text, ROW_MAX_LINES, clipped, &|candidate| {
        wrapped_lines(candidate, width)
    })
}

fn row_text_key(entry: &Entry<'_>) -> (u64, usize) {
    let mut hasher = DefaultHasher::new();
    match entry.kind {
        EntryKind::Capture(capture) => capture.id.hash(&mut hasher),
        EntryKind::Pending => {
            entry.micros.hash(&mut hasher);
            entry.body.hash(&mut hasher);
        }
    }
    (hasher.finish(), entry.body.len())
}

fn trailer_flags(entry: &Entry<'_>) -> TrailerFlags {
    match entry.kind {
        EntryKind::Capture(capture) => TrailerFlags {
            pin: capture.pinned,
            archived: capture.archived,
            pending: false,
        },
        EntryKind::Pending => TrailerFlags {
            pin: false,
            archived: false,
            pending: true,
        },
    }
}

fn trailer_width(flags: TrailerFlags, count: Option<&str>) -> f32 {
    let mut parts: Vec<f32> = Vec::new();
    if let Some(count) = count {
        parts.push(text_width(count, &mono_text_style(10.5)));
    }
    if flags.pin {
        parts.push(14.0);
    }
    if flags.archived {
        parts.push(13.0);
    }
    if flags.pending {
        parts.push(text_width("未送信", &mono_text_style(9.5)));
    }
    parts.iter().sum::<f32>() + ROW_TRAILER_GAP * parts.len().saturating_sub(1) as f32
}

fn row_text_width(trailer_width: f32, extra_width: f32) -> f32 {
    (ROW_TEXT_BASE_WIDTH - trailer_width - extra_width.max(0.0)).max(1.0)
}

/// The body preview, its wrapped line count and the character-count label.
/// Capture bodies never change, so the measurement can be cached by capture ID
/// and physical width; a pending capture has no ID yet and is keyed by its body.
fn row_text(entry: &Entry<'_>, extra_width: f32) -> RowText {
    let flags = trailer_flags(entry);
    let key = row_text_key(entry);
    let width = row_text_width(trailer_width(flags, None), extra_width);
    let scale = window_scale();
    let cache_key = (key.0, key.1, width.to_bits(), scale.0);
    if let Some(cached) = ROW_TEXT_CACHE.with(|cache| cache.borrow().get(&cache_key).cloned()) {
        return cached;
    }
    let (text, clipped) = flatten_body(entry.body, PREVIEW_PROBE_CHARS);
    let (mut preview, mut lines, truncated) = fit_preview(&text, width, clipped);
    let mut text_width = width;
    let mut count = truncated.then(|| format!("{}字", grouped(entry.body.chars().count())));
    if let Some(label) = count.as_deref() {
        // The character count takes room from the body, which can add a line.
        let narrow_width = row_text_width(trailer_width(flags, Some(label)), extra_width);
        let (narrow_preview, narrow_lines, narrow_truncated) =
            fit_preview(&text, narrow_width, clipped);
        preview = narrow_preview;
        lines = narrow_lines;
        text_width = narrow_width;
        if !narrow_truncated {
            // Narrower text can't need fewer lines, but keep the fitting
            // preview if word breaking ever surprises us.
            count = None;
        }
    }
    let row = RowText {
        preview,
        lines,
        count,
        width: text_width,
    };
    ROW_TEXT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= ROW_TEXT_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(cache_key, row.clone());
    });
    row
}

fn row_of(entry: &Entry<'_>, reply_parent: Option<String>, extra_width: f32) -> Row {
    let text = row_text(entry, extra_width);
    let capture = match entry.kind {
        EntryKind::Capture(capture) => Some(capture),
        EntryKind::Pending => None,
    };
    let parent_height = if reply_parent.is_some() { 16.0 } else { 0.0 };
    Row {
        time: hhmm(entry.micros),
        height: (21.0_f32
            + BODY_LINE_HEIGHT * text.lines as f32
            + parent_height
            + if capture.is_some_and(|c| c.photo_id.is_some()) {
                128.0
            } else {
                0.0
            })
        .max(44.0_f32),
        cursor: false,
        trailer: text.count,
        pin: capture.is_some_and(|capture| capture.pinned),
        pending: matches!(entry.kind, EntryKind::Pending),
        archived: capture.is_some_and(|capture| capture.archived),
        reply_parent,
        wiki_eligible: false,
        mark: None,
        body: text.preview,
        body_width: text.width,
    }
}

fn preview(body: &str, columns: usize, max_lines: usize) -> (String, usize, bool) {
    let flattened = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let characters: Vec<char> = flattened.chars().collect();
    let limit = columns * max_lines;
    let truncated = characters.len() > limit;
    let mut preview: String = characters.into_iter().take(limit).collect();
    if truncated {
        preview.push('…');
    }
    let lines = preview
        .chars()
        .count()
        .div_ceil(columns)
        .clamp(1, max_lines);
    (preview, lines, truncated)
}

fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(character);
    }
    grouped
}

fn date_header(date: &str) -> Div {
    div()
        .h(32.0_f32)
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .child(ui_text(date.to_owned(), 12.5, 0xece7f3).font_weight(FontWeight::SEMIBOLD))
}

fn photo_view(model: &Model, id: &str, size: f32) -> Div {
    let frame = div().h(size).flex_none().flex().justify_center();
    if let Some(photo) = model
        .gallery
        .as_ref()
        .and_then(|gallery| gallery.preview(id))
    {
        let scale = size / photo.width.max(photo.height) as f32;
        frame.child(
            img(photo.pixels)
                .w(photo.width as f32 * scale)
                .h(photo.height as f32 * scale)
                .flex_none(),
        )
    } else {
        frame.child(ui_text("写真", 12.0, TEXT_MUTED))
    }
}

fn row(item: &Row, photo: Option<Div>, mark: Option<bool>) -> Div {
    let mut content = div()
        .flex_1()
        .min_w(0.0_f32)
        .self_start()
        .pt(11.0_f32)
        .opacity(if item.archived { 0.62_f32 } else { 1.0_f32 })
        .flex()
        .flex_col()
        .overflow_hidden();
    if let Some(parent) = &item.reply_parent {
        content = content.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(5.0_f32)
                .child(icon(icons::REPLY, 11.0_f32).text_color(rgb(TEXT_MUTED)))
                .child(
                    ui_text(parent.clone(), 10.0, TEXT_MUTED).line_height(LineHeight::Px(16.0_f32)),
                ),
        );
    }
    // Draw at the measured width so the painted wrap matches `row_text`.
    content = content.child(
        ui_text(item.body.clone(), 13.5, TEXT)
            .line_height(LineHeight::Px(19.0_f32))
            .w(item.body_width),
    );
    if let Some(photo) = photo {
        content = content.child(photo);
    }

    let mut trailer = div()
        .flex_none()
        .self_start()
        .pt(11.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32);
    if let Some(words) = &item.trailer {
        trailer = trailer.child(mono_text(words.clone(), 10.5, TEXT_MUTED));
    }
    if item.pin {
        trailer = trailer.child(icon(icons::BOOKMARK, 14.0_f32).text_color(rgb(TEXT_SECONDARY)));
    }
    if item.archived {
        trailer = trailer.child(icon(icons::ARCHIVE, 13.0_f32).text_color(rgb(TEXT_MUTED)));
    }
    if item.pending {
        trailer = trailer.child(mono_text("未送信", 9.5, WARNING));
    }

    let row = div()
        .h(item.height)
        .w_full()
        .flex_none()
        .overflow_hidden()
        .rounded(8.0_f32)
        .bg(if item.cursor {
            rgb(SELECTED)
        } else {
            Color::TRANSPARENT
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child(
            div()
                .w(2.0_f32)
                .h(item.height - 20.0_f32)
                .flex_none()
                .rounded(1.0_f32)
                .bg(if item.cursor {
                    rgb(ACCENT)
                } else {
                    Color::TRANSPARENT
                }),
        )
        .child(
            div()
                .w(44.0_f32)
                .h(item.height)
                .flex_none()
                .flex()
                .items_center()
                .child(mono_text(item.time.clone(), 10.5, TEXT_SECONDARY)),
        )
        .child(content)
        .child(trailer);
    if let Some(marked) = mark {
        row.child(
            div()
                .w(26.0_f32)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icon(
                        if marked {
                            icons::CHECK_BOX
                        } else {
                            icons::CHECK_BOX_OUTLINE_BLANK
                        },
                        17.0_f32,
                    )
                    .text_color(rgb(if marked { ACCENT } else { TEXT_MUTED })),
                ),
        )
    } else {
        row
    }
}

fn action_bar_live(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let session = session.clone();
    div()
        .h(56.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(ACTION_BAR))
        .px(16.0_f32)
        .flex()
        .items_center()
        .child(dyn_view(move || match ui.action_bar_mode() {
            ActionBarMode::Capture => capture_actions(&session, ui, layer.clone()),
            ActionBarMode::Selection => wiki_picker::selection_actions(&session, ui),
            ActionBarMode::Overlay => div(),
        }))
}

fn capture_actions(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let process_session = session.clone();
    let open_session = session.clone();
    let open_layer = layer.clone();
    let archive_session = session.clone();
    let archive_label_session = archive_session.clone();
    let menu_ui = ui;
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(
            div()
                .h(30.0_f32)
                .px(20.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_process(&process_session, ui))
                .gap(6.0_f32)
                .child(ui_text("処理", 11.5, TEXT_SECONDARY))
                .child(keycap("m")),
        )
        .child(
            div()
                .h(30.0_f32)
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if let Some(id) = current_capture_id(&archive_session, ui) {
                        session_archive_or_unarchive(&archive_session, &id);
                    }
                })
                .gap(6.0_f32)
                .child(
                    text({
                        let session = archive_label_session;
                        move || {
                            let archived = current_capture_id(&session, ui)
                                .and_then(|id| {
                                    session
                                        .model()
                                        .get()
                                        .captures
                                        .iter()
                                        .find(|capture| capture.id == id)
                                        .map(|capture| capture.archived)
                                })
                                .unwrap_or(false);
                            if archived {
                                "戻す"
                            } else {
                                "アーカイブ"
                            }
                            .to_owned()
                        }
                    })
                    .font_family(SANS)
                    .text_size(11.5_f32)
                    .text_color(rgb(TEXT_SECONDARY)),
                )
                .child(keycap("a")),
        )
        .child(
            div()
                .h(30.0_f32)
                .w(28.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    menu_ui.command.set(true);
                    menu_ui.command_query.set(String::new());
                    menu_ui.command_selected.set(0);
                    let search = menu_ui.command_search;
                    request_frame(move |_| search.focus());
                })
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
        )
        .child(div().flex_1())
        .child(dyn_view({
            let session = session.clone();
            move || wiki_picker::entry_action(&session, ui)
        }))
        .child(
            div()
                .h(32.0_f32)
                .px(24.0_f32)
                .rounded(8.0_f32)
                .bg(rgb(ACCENT))
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if let Some(id) = current_capture_id(&open_session, ui) {
                        ui.detail.set(Some(id));
                        set_surface(&open_layer, true);
                    }
                })
                .gap(6.0_f32)
                .child(ui_text("開く", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .h(16.0_f32)
                        .px(4.0_f32)
                        .rounded(4.0_f32)
                        .bg(Color::from_rgba(0x17141f44))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mono_text("l", 8.5, ON_ACCENT)),
                ),
        )
}

fn session_archive_or_unarchive(session: &Session, id: &str) {
    let archived = session
        .model()
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .is_some_and(|capture| capture.archived);
    if archived {
        session.unarchive(id);
    } else {
        session.archive(id);
    }
}

fn action_bar() -> Div {
    div()
        .h(56.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(ACTION_BAR))
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(6.0_f32)
        .child(
            div()
                .h(30.0_f32)
                .px(20.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .flex()
                .items_center()
                .child(ui_text("処理", 11.5, TEXT_SECONDARY)),
        )
        .child(
            div()
                .h(30.0_f32)
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .child(ui_text("アーカイブ", 11.5, TEXT_SECONDARY)),
        )
        .child(
            div()
                .h(30.0_f32)
                .w(28.0_f32)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
        )
        .child(div().flex_1())
        .child(
            div()
                .h(32.0_f32)
                .px(24.0_f32)
                .rounded(8.0_f32)
                .bg(rgb(ACCENT))
                .flex()
                .items_center()
                .gap(6.0_f32)
                .child(ui_text("開く", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .h(16.0_f32)
                        .px(4.0_f32)
                        .rounded(4.0_f32)
                        .bg(Color::from_rgba(0x17141f44))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mono_text("l", 8.5, ON_ACCENT)),
                ),
        )
}

fn error_label(error: &str) -> &'static str {
    if error.contains("OAuth") || error.contains("authentication") || error.contains("認証") {
        "mote connect で再接続"
    } else if error.contains("Connection refused") || error.contains("Io(") {
        "ノードに接続できません"
    } else if error.contains("保存") || error.contains("削除") || error.contains("変更") {
        "操作を保存できませんでした"
    } else {
        "操作できませんでした"
    }
}

fn status_bar(model: &Model, mode: ActionBarMode) -> Div {
    let healthy =
        model.status == Status::Connected && model.pending.is_empty() && model.error.is_none();
    let (color, label) = match model.status {
        Status::Connected => (SUCCESS, "接続済み"),
        Status::Connecting => (TEXT_MUTED, "接続中"),
        Status::Offline if model.from_cache => (WARNING, "前回の一覧"),
        Status::Offline => (WARNING, "オフライン"),
        Status::NoCredentials => (WARNING, "未接続"),
    };
    let color = if !model.pending.is_empty() || model.error.is_some() {
        WARNING
    } else {
        color
    };
    let mut bar = div()
        .h(40.0_f32)
        .w_full()
        .flex_none()
        .bg(rgb(STATUS_BAR))
        .px(16.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(7.0_f32)
        .child(div().w(6.0_f32).h(6.0_f32).rounded(3.0_f32).bg(rgb(color)));
    if !healthy {
        if let Some(error) = model.error.as_deref() {
            bar = bar.child(ui_text(error_label(error), 10.5, TEXT_MUTED));
        } else {
            bar = bar.child(ui_text(label, 10.5, TEXT_MUTED));
        }
    }
    if !model.pending.is_empty() {
        bar = bar.child(ui_text(
            format!("未送信 {}", model.pending.len()),
            10.5,
            WARNING,
        ));
    }
    if model.status == Status::NoCredentials {
        bar = bar.child(ui_text("mote connect", 10.5, WARNING));
    }
    if mode == ActionBarMode::Capture
        && let Some(message) = model.wiki_message.as_deref()
    {
        return bar.child(ui_text(message, 10.5, TEXT_SECONDARY));
    }
    let shortcuts = match mode {
        ActionBarMode::Capture => {
            "j/k 移動   J/K 5件   H/L フィルタ   r 返信   i Capture   Ctrl+K   ?"
        }
        ActionBarMode::Selection => "j/k 移動   x 選択切替   Esc 解除",
        ActionBarMode::Overlay => return bar,
    };
    bar.child(div().flex_1())
        .child(mono_text(shortcuts, 10.5, TEXT_MUTED))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    Open,
    Reply,
    Archive,
    Unarchive,
    Pin,
    Snooze,
    Copy,
    CopyImage,
    Delete,
    Close,
}

impl MenuAction {
    fn label(self, pinned: bool) -> &'static str {
        match self {
            MenuAction::Open => "開く",
            MenuAction::Reply => "返信",
            MenuAction::Archive => "アーカイブ",
            MenuAction::Unarchive => "戻す",
            MenuAction::Pin => {
                if pinned {
                    "ピン解除"
                } else {
                    "ピン"
                }
            }
            MenuAction::Snooze => "スヌーズ",
            MenuAction::Copy => "コピー",
            MenuAction::CopyImage => "画像をコピー",
            MenuAction::Delete => "削除",
            MenuAction::Close => "閉じる",
        }
    }
}

fn current_capture(session: &Session, ui: UiState) -> Option<Capture> {
    let id = current_capture_id(session, ui)?;
    capture_by_id(session, &id)
}

fn capture_by_id(session: &Session, id: &str) -> Option<Capture> {
    session
        .model()
        .get()
        .captures
        .iter()
        .find(|capture| capture.id == id)
        .cloned()
}

fn open_snooze(session: &Session, ui: UiState) {
    let Some(capture) = current_capture(session, ui) else {
        return;
    };
    if capture.archived {
        return;
    }
    open_snooze_for(ui, capture.id);
}

fn open_snooze_for(ui: UiState, id: String) {
    ui.snooze_input.set(String::new());
    ui.snooze_error.set(None);
    ui.snooze_focused.set(false);
    ui.snooze.set(Some(id));
}

fn apply_snooze(session: &Session, ui: UiState, until: Option<i64>) {
    if let Some(id) = ui.snooze.get() {
        session.snooze(&id, until);
        ui.snooze.set(None);
        ui.snooze_focused.set(false);
        ui.snooze_error.set(None);
        ui.root.focus();
    }
}

fn apply_snooze_preset(session: &Session, ui: UiState, index: u8) {
    if let Some(preset) = snooze_presets(now()).get(usize::from(index)) {
        apply_snooze(session, ui, Some(preset.at));
    }
}

fn submit_snooze_input(session: &Session, ui: UiState) {
    match parse_snooze_until(&ui.snooze_input.get(), now()) {
        Ok(until) => apply_snooze(session, ui, Some(until)),
        Err(message) => ui.snooze_error.set(Some(message.to_owned())),
    }
}

struct SnoozePreset {
    label: &'static str,
    at: i64,
}

fn snooze_presets(now: i64) -> Vec<SnoozePreset> {
    let today = local_at(now).date();
    let morning = |days: i64| {
        local_naive(
            (today + time::Duration::days(days))
                .with_hms(9, 0, 0)
                .expect("09:00 is a valid time"),
        )
        .unix_timestamp()
            * 1_000_000
    };
    vec![
        SnoozePreset {
            label: "明日の朝",
            at: morning(1),
        },
        SnoozePreset {
            label: "3日後の朝",
            at: morning(3),
        },
        SnoozePreset {
            label: "1週間後の朝",
            at: morning(7),
        },
        SnoozePreset {
            label: "2週間後の朝",
            at: morning(14),
        },
    ]
}

fn parse_snooze_until(value: &str, now: i64) -> Result<i64, &'static str> {
    let parsed = time::PrimitiveDateTime::parse(
        value.trim(),
        time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]"),
    )
    .map_err(|_| "日時は 2026-12-02 09:00 の形式")?;
    let until = local_naive(parsed).unix_timestamp() * 1_000_000;
    if until <= now {
        return Err("未来の日時を指定");
    }
    Ok(until)
}

fn snooze_when(at: i64, now: i64) -> String {
    let when = local_at(at);
    let today = local_at(now).date();
    if when.date() == today {
        format!("今日 {}", hhmm(at))
    } else if when.date() == today + time::Duration::days(1) {
        format!("明日 {}", hhmm(at))
    } else {
        format!("{}月{}日 {}", when.month() as u8, when.day(), hhmm(at))
    }
}

fn snooze_sheet(session: &Session, ui: UiState) -> Div {
    let session = session.clone();
    let Some(capture) = ui.snooze.get().and_then(|id| {
        session
            .model()
            .get()
            .captures
            .iter()
            .find(|capture| capture.id == id)
            .cloned()
    }) else {
        return div();
    };
    let now = now();
    let presets = snooze_presets(now);
    let current = capture.snoozed_until_micros;

    let mut rows = div().flex().flex_col().gap(2.0_f32);
    for (index, preset) in presets.iter().enumerate() {
        let row_session = session.clone();
        let at = preset.at;
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .rounded(7.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .px(10.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| apply_snooze(&row_session, ui, Some(at)))
                .child(keycap(&(index + 1).to_string()))
                .child(ui_text(preset.label, 12.0, TEXT))
                .child(div().flex_1())
                .child(mono_text(snooze_when(preset.at, now), 10.5, TEXT_MUTED)),
        );
    }
    if let Some(until) = current {
        let row_session = session.clone();
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .rounded(7.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .px(10.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| apply_snooze(&row_session, ui, None))
                .child(keycap("0"))
                .child(ui_text("スヌーズ解除", 12.0, TEXT))
                .child(div().flex_1())
                .child(mono_text(snooze_when(until, now), 10.5, TEXT_MUTED)),
        );
    }

    let input_session = session.clone();
    let button_session = session.clone();
    div()
        .w(480.0_f32)
        .rounded(16.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 18.0,
            blur: 48.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .child(ui_text("スヌーズ", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.snooze.set(None);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(
            div()
                .px(20.0_f32)
                .pb(12.0_f32)
                .flex()
                .flex_col()
                .gap(10.0_f32)
                .child(
                    ui_text(preview(&capture.body, 44, 1).0, 11.5, TEXT_MUTED)
                        .line_height(LineHeight::Px(17.0_f32))
                        .w_full(),
                )
                .child(rows)
                .child(div().h(1.0_f32).w_full().bg(rgb(BORDER)))
                .child(
                    div()
                        .h(40.0_f32)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(8.0_f32)
                        .child(
                            div()
                                .flex_1()
                                .h(40.0_f32)
                                .rounded(9.0_f32)
                                .bg(rgb(RAISED))
                                .border(1.0_f32)
                                .border_color(rgb(BORDER))
                                .flex()
                                .items_center()
                                .px(12.0_f32)
                                .child(
                                    text_input()
                                        .node_ref(ui.snooze_input_ref)
                                        .value(ui.snooze_input)
                                        .placeholder("2026-12-02 09:00")
                                        .on_input(move |text| {
                                            ui.snooze_input.set(text.to_owned());
                                            ui.snooze_error.set(None);
                                        })
                                        .on_focus_change(move |focused| {
                                            ui.snooze_focused.set(focused)
                                        })
                                        .on_submit(move |_| submit_snooze_input(&input_session, ui))
                                        .font_family(MONO)
                                        .text_size(12.0_f32)
                                        .flex_1()
                                        .min_w(0.0_f32)
                                        .text_color(rgb(TEXT)),
                                ),
                        )
                        .child(
                            div()
                                .h(40.0_f32)
                                .px(16.0_f32)
                                .rounded(9.0_f32)
                                .bg(rgb(ACCENT))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor(CursorIcon::Pointer)
                                .on_click(move |_| submit_snooze_input(&button_session, ui))
                                .child(
                                    ui_text("設定", 11.5, ON_ACCENT)
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        ),
                )
                .child(dyn_view(move || match ui.snooze_error.get() {
                    Some(message) => ui_text(message, 10.5, WARNING),
                    None => ui_text("", 10.5, WARNING),
                })),
        )
}

fn command_actions(session: &Session, ui: UiState) -> Vec<MenuAction> {
    let mut actions = Vec::new();
    if current_capture_id(session, ui).is_some() {
        let archived = current_capture(session, ui).is_some_and(|capture| capture.archived);
        actions.extend([
            MenuAction::Open,
            MenuAction::Reply,
            if archived {
                MenuAction::Unarchive
            } else {
                MenuAction::Archive
            },
            MenuAction::Pin,
        ]);
        if !archived {
            actions.push(MenuAction::Snooze);
        }
        actions.push(MenuAction::Copy);
        if current_capture(session, ui).is_some_and(|capture| capture.photo_id.is_some()) {
            actions.push(MenuAction::CopyImage);
        }
        actions.push(MenuAction::Delete);
    }
    actions.push(MenuAction::Close);
    actions
}

fn filtered_actions(session: &Session, ui: UiState) -> Vec<MenuAction> {
    let query = ui.command_query.get().to_lowercase();
    let pinned = current_capture(session, ui).is_some_and(|capture| capture.pinned);
    command_actions(session, ui)
        .into_iter()
        .filter(|action| query.is_empty() || action.label(pinned).to_lowercase().contains(&query))
        .collect()
}

fn command_at(session: &Session, ui: UiState) -> Option<MenuAction> {
    let actions = filtered_actions(session, ui);
    actions
        .get(
            ui.command_selected
                .get()
                .min(actions.len().saturating_sub(1)),
        )
        .copied()
}

fn move_command(session: Session, ui: UiState, delta: isize) {
    let count = filtered_actions(&session, ui).len();
    if count == 0 {
        ui.command_selected.set(0);
        return;
    }
    let current = ui.command_selected.get().min(count - 1);
    let next = (current as isize + delta).clamp(0, count as isize - 1) as usize;
    ui.command_selected.set(next);
}

fn run_command(
    action: MenuAction,
    session: &Session,
    ui: UiState,
    layer: &Rc<RefCell<Option<LayerHandle>>>,
) {
    match action {
        MenuAction::Open => {
            if let Some(id) = current_capture_id(session, ui) {
                ui.detail.set(Some(id));
                set_surface(layer, true);
            }
        }
        MenuAction::Reply => {
            if let Some(id) = current_capture_id(session, ui) {
                open_reply(ui, id);
            }
        }
        MenuAction::Archive => {
            if let Some(id) = current_capture_id(session, ui) {
                session.archive(&id);
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                }
            }
        }
        MenuAction::Unarchive => {
            if let Some(id) = current_capture_id(session, ui) {
                session.unarchive(&id);
            }
        }
        MenuAction::Pin => {
            if let Some(capture) = current_capture(session, ui) {
                session.pin(&capture.id, !capture.pinned);
            }
        }
        MenuAction::Snooze => open_snooze(session, ui),
        MenuAction::Copy => {
            if let Some(capture) = current_capture(session, ui) {
                copy_text(copy_body(&capture));
            }
        }
        MenuAction::CopyImage => {
            if let Some(photo_id) =
                current_capture(session, ui).and_then(|capture| capture.photo_id)
            {
                session.copy_photo(&photo_id);
            }
        }
        MenuAction::Delete => {
            if let Some(id) = current_capture_id(session, ui) {
                ui.confirm_delete.set(false);
                ui.confirm.set(Some(id));
            }
        }
        MenuAction::Close => {
            ui.command.set(false);
            ui.root.focus();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessAction {
    Archive,
    Snooze,
    Copy,
    CopyImage,
    Reply,
    Select,
}

impl ProcessAction {
    fn label(self, archived: bool) -> &'static str {
        match self {
            Self::Archive if archived => "アーカイブ解除",
            Self::Archive => "アーカイブ",
            Self::Snooze => "スヌーズ",
            Self::Copy => "コピー",
            Self::CopyImage => "画像をコピー",
            Self::Reply => "返信",
            Self::Select => "選択",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::Archive => "a",
            Self::Snooze => "s",
            Self::Copy => "c",
            Self::CopyImage => "y",
            Self::Reply => "r",
            Self::Select => "x",
        }
    }
}

fn open_process(session: &Session, ui: UiState) {
    if let Some(id) = current_capture_id(session, ui) {
        ui.process_selected.set(0);
        ui.process.set(Some(id));
        ui.root.focus();
    }
}

fn process_actions(
    session: &Session,
    ui: UiState,
    capture: Option<&Capture>,
) -> Vec<ProcessAction> {
    let mut actions = vec![
        ProcessAction::Archive,
        ProcessAction::Snooze,
        ProcessAction::Copy,
        ProcessAction::Reply,
    ];
    if ui.filter.get().view == ArchiveView::Inbox
        && session.model().get().status == Status::Connected
        && capture.is_some_and(|capture| wiki_copy::eligible(capture, now()))
    {
        actions.push(ProcessAction::Select);
    }
    if capture.is_some_and(|capture| capture.photo_id.is_some()) {
        actions.push(ProcessAction::CopyImage);
    }
    actions
}

fn activate_process(
    action: ProcessAction,
    session: &Session,
    ui: UiState,
    layer: &Rc<RefCell<Option<LayerHandle>>>,
) {
    let Some(capture) = ui.process.get().and_then(|id| capture_by_id(session, &id)) else {
        ui.process.set(None);
        return;
    };
    if (action == ProcessAction::Snooze && capture.archived)
        || !process_actions(session, ui, Some(&capture)).contains(&action)
    {
        return;
    }
    ui.process.set(None);
    ui.root.focus();
    match action {
        ProcessAction::Archive => {
            if capture.archived {
                session.unarchive(&capture.id);
            } else {
                session.archive(&capture.id);
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                    set_surface(layer, false);
                }
            }
        }
        ProcessAction::Snooze => open_snooze_for(ui, capture.id),
        ProcessAction::Copy => copy_text(copy_body(&capture)),
        ProcessAction::CopyImage => {
            if let Some(photo_id) = capture.photo_id {
                session.copy_photo(&photo_id);
            }
        }
        ProcessAction::Reply => open_reply(ui, capture.id),
        ProcessAction::Select => {
            let model = session.model().get();
            let filter = ui.filter.get();
            let visible = filtered_entries(&model, &ui.query.get(), filter, now())
                .iter()
                .any(
                    |entry| matches!(entry.kind, EntryKind::Capture(item) if item.id == capture.id),
                );
            if !visible {
                ui.query.set(String::new());
                session.search("");
                ui.filter.set(ListFilter::inbox());
            }
            ui.detail.set(None);
            ui.selected_id.set(Some(capture.id.clone()));
            ui.wiki_selection.set(vec![capture.id]);
        }
    }
}

fn process_sheet(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let capture = ui.process.get().and_then(|id| capture_by_id(session, &id));
    let actions = process_actions(session, ui, capture.as_ref());
    let height = 248.0_f32 + 44.0_f32 * (actions.len() - 4) as f32;
    let selected = ui.process_selected.get().min(actions.len() - 1);
    let archived = capture.as_ref().is_some_and(|capture| capture.archived);
    let mut rows = div().w_full().flex().flex_col();
    for (index, action) in actions.into_iter().enumerate() {
        let enabled = capture.is_some() && (action != ProcessAction::Snooze || !archived);
        let session = session.clone();
        let layer = layer.clone();
        rows = rows.child(
            div()
                .h(44.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .bg(if index == selected {
                    rgb(SELECTED)
                } else {
                    Color::TRANSPARENT
                })
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_click(move |_| {
                    if !enabled {
                        return;
                    }
                    activate_process(action, &session, ui, &layer);
                })
                .child(ui_text(
                    action.label(archived),
                    12.0,
                    if enabled { TEXT } else { TEXT_MUTED },
                ))
                .child(div().flex_1())
                .child(mono_text(action.shortcut(), 10.5, TEXT_MUTED)),
        );
    }
    div()
        .w(600.0_f32)
        .h(height)
        .rounded(16.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 20.0,
            blur: 56.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .child(ui_text("処理", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.process.set(None);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(rows)
}

fn confirm_sheet(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let target = ui.confirm.get().and_then(|id| {
        session
            .model()
            .get()
            .captures
            .iter()
            .find(|capture| capture.id == id)
            .cloned()
    });
    let delete_selected = ui.confirm_delete.get();
    let mut body = div()
        .flex_1()
        .px(24.0_f32)
        .py(20.0_f32)
        .flex()
        .flex_col()
        .gap(8.0_f32)
        .child(ui_text("削除", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
        .child(ui_text("この Capture を削除しますか", 11.5, TEXT_MUTED));
    if let Some(capture) = &target {
        body = body.child(
            div()
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(10.0_f32)
                .py(7.0_f32)
                .flex()
                .flex_col()
                .gap(3.0_f32)
                .child(mono_text(hhmm(capture.created_at()), 9.5, TEXT_MUTED))
                .child(ui_text(
                    preview(&capture.body, 44, 1).0,
                    11.0,
                    TEXT_SECONDARY,
                )),
        );
    }
    body = body.child(mono_text("Tab 切り替え · Enter 決定", 9.5, TEXT_MUTED));

    div()
        .w(420.0_f32)
        .h(270.0_f32)
        .rounded(14.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 18.0,
            blur: 48.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(body)
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(div().flex_1())
                .child(
                    div()
                        .h(30.0_f32)
                        .px(14.0_f32)
                        .rounded(7.0_f32)
                        .bg(if delete_selected {
                            Color::TRANSPARENT
                        } else {
                            rgb(SELECTED)
                        })
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.confirm.set(None);
                            ui.confirm_delete.set(false);
                            ui.root.focus();
                        })
                        .child(ui_text("キャンセル", 11.5, TEXT_SECONDARY)),
                )
                .child({
                    let session = session.clone();
                    let layer = layer.clone();
                    div()
                        .h(30.0_f32)
                        .px(16.0_f32)
                        .rounded(7.0_f32)
                        .bg(if delete_selected {
                            rgb(WARNING)
                        } else {
                            rgb(0x241e31)
                        })
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            if let Some(id) = ui.confirm.get() {
                                session.delete(&id);
                                ui.confirm.set(None);
                                ui.confirm_delete.set(false);
                                ui.detail.set(None);
                                set_surface(&layer, false);
                                ui.root.focus();
                            }
                        })
                        .child(ui_text(
                            "削除",
                            11.5,
                            if delete_selected {
                                ON_ACCENT
                            } else {
                                TEXT_SECONDARY
                            },
                        ))
                }),
        )
}

fn help_sheet(ui: UiState) -> Div {
    let keys = [
        ("j / k", "移動"),
        ("J / K", "5件移動"),
        ("l / Enter", "詳細"),
        ("h", "詳細から戻る"),
        ("/", "検索"),
        ("Tab", "検索から一覧へ"),
        ("i", "Capture"),
        ("r", "返信"),
        ("R", "未送信を再送"),
        ("a", "アーカイブ / 戻す"),
        ("u", "アーカイブから戻す"),
        ("H / L / f", "フィルタ移動"),
        ("1 / 2 / 3", "Snoozed / Inbox / Archived"),
        ("p / P", "ピン / 絞り込み"),
        ("s", "スヌーズ"),
        ("c", "コピー"),
        ("y", "画像をコピー"),
        ("Shift+C", "コピーに追記"),
        ("d", "削除"),
        ("m", "処理"),
        ("x", "Wiki へ送るメモを選択"),
        ("w", "Wiki へ / 送信を再開"),
        ("Ctrl+K", "アクション"),
        ("Esc", "戻る / 閉じる"),
        ("?", "ヘルプ"),
    ];
    let mut columns = div()
        .flex_1()
        .min_h(0.0_f32)
        .w_full()
        .flex()
        .flex_row()
        .gap(16.0_f32)
        .px(20.0_f32)
        .py(8.0_f32);
    for chunk in keys.chunks(keys.len().div_ceil(2)) {
        let mut column = div().flex_1().flex().flex_col();
        for &(key, label) in chunk {
            column = column.child(
                div()
                    .h(32.0_f32)
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(mono_text(key, 11.0, TEXT_SECONDARY))
                    .child(div().flex_1())
                    .child(ui_text(label, 11.0, TEXT_MUTED)),
            );
        }
        columns = columns.child(column);
    }
    let body = columns;

    div()
        .w(560.0_f32)
        .h(520.0_f32)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .child(ui_text("キー", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.help.set(false);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(body)
}

fn command_menu(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let list_session = session.clone();
    div()
        .w(560.0_f32)
        .h(380.0_f32)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .relative()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .child(
                    div()
                        .h(36.0_f32)
                        .w_full()
                        .rounded(9.0_f32)
                        .bg(rgb(RAISED))
                        .border(1.0_f32)
                        .border_color(rgb(BORDER))
                        .flex()
                        .items_center()
                        .gap(8.0_f32)
                        .px(12.0_f32)
                        .child(icon(icons::SEARCH, 14.0_f32).text_color(rgb(TEXT_MUTED)))
                        .child(
                            text_input()
                                .placeholder("アクションを検索")
                                .value(ui.command_query)
                                .node_ref(ui.command_search)
                                .on_input(move |text| {
                                    ui.command_query.set(text.to_owned());
                                    ui.command_selected.set(0);
                                })
                                .font_family(SANS)
                                .text_size(13.0_f32)
                                .flex_1()
                                .min_w(0.0_f32)
                                .text_color(rgb(TEXT)),
                        ),
                ),
        )
        .child(dyn_view(move || {
            command_list(&list_session, ui, layer.clone())
        }))
}

fn command_list(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let actions = filtered_actions(session, ui);
    let pinned = current_capture(session, ui).is_some_and(|capture| capture.pinned);
    if actions.is_empty() {
        return div()
            .flex_1()
            .w_full()
            .flex()
            .justify_center()
            .py(20.0_f32)
            .child(ui_text("該当なし", 11.0, TEXT_MUTED));
    }
    let selected = ui.command_selected.get().min(actions.len() - 1);
    let mut rows = div()
        .flex_1()
        .min_h(0.0_f32)
        .w_full()
        .overflow_y_scroll()
        .scrollbar_color(Color::from_rgba(0x8f84a166))
        .flex()
        .flex_col()
        .child(
            div()
                .h(28.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .child(ui_text("この項目", 10.5, TEXT_MUTED).font_weight(FontWeight::SEMIBOLD)),
        );
    for (index, action) in actions.iter().enumerate() {
        let session = session.clone();
        let layer = layer.clone();
        let action = *action;
        rows = rows.child(
            div()
                .h(40.0_f32)
                .w_full()
                .flex_none()
                .px(16.0_f32)
                .flex()
                .items_center()
                .bg(if index == selected {
                    rgb(SELECTED)
                } else {
                    Color::TRANSPARENT
                })
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    ui.command.set(false);
                    run_command(action, &session, ui, &layer);
                    ui.root.focus();
                })
                .child(ui_text(action.label(pinned), 12.0, TEXT)),
        );
    }
    rows
}

fn detail_panel(session: &Session, ui: UiState, layer: Rc<RefCell<Option<LayerHandle>>>) -> Div {
    let Some(id) = ui.detail.get() else {
        return div();
    };
    let model = session.model().get();
    let Some(capture) = model.captures.iter().find(|capture| capture.id == id) else {
        return div()
            .w(DETAIL_W)
            .h(DETAIL_H)
            .rounded(18.0_f32)
            .bg(rgb(PANEL))
            .border(1.0_f32)
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .justify_center()
            .child(ui_text("見つかりません", 11.5, TEXT_MUTED));
    };
    let at = local_at(capture.created_at());
    let mut body = div()
        .flex_1()
        .min_h(0.0_f32)
        .node_ref(ui.detail_scroll)
        .overflow_y_scroll()
        .scrollbar_color(Color::from_rgba(0x8f84a166))
        .px(24.0_f32)
        .py(24.0_f32)
        .flex()
        .flex_col()
        .gap(16.0_f32)
        .child(ui_text(date_label(at), 10.5, TEXT_MUTED))
        .child(mono_text(hhmm(capture.created_at()), 20.0, TEXT).font_weight(FontWeight::SEMIBOLD))
        .child(ui_text(
            format!(
                "{}字{}",
                grouped(capture.body.chars().count()),
                if capture.long { "・長文" } else { "" }
            ),
            10.5,
            TEXT_MUTED,
        ));
    body = body.child(dyn_view({
        let session = session.clone();
        let id = capture.id.clone();
        move || {
            let model = session.model().get();
            let Some(current) = model.captures.iter().find(|candidate| candidate.id == id) else {
                return div();
            };
            match current.snoozed_until_micros {
                Some(until) if until > now() => div().child(ui_text(
                    format!("スヌーズ {}", snooze_when(until, now())),
                    10.5,
                    TEXT_MUTED,
                )),
                _ => div(),
            }
        }
    }));
    if let Some(parent_id) = capture.reply_to.as_ref() {
        let parent = model
            .captures
            .iter()
            .find(|candidate| candidate.id == *parent_id);
        body = body.child(
            div()
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(12.0_f32)
                .py(8.0_f32)
                .flex()
                .flex_col()
                .gap(4.0_f32)
                .child(mono_text(
                    match parent {
                        Some(parent) => format!("返信 · {}", hhmm(parent.created_at())),
                        None => "返信".to_owned(),
                    },
                    9.5,
                    TEXT_MUTED,
                ))
                .child(match parent {
                    Some(parent) => ui_text(preview(&parent.body, 48, 2).0, 11.5, TEXT_SECONDARY),
                    None => ui_text("返信先は見つかりません", 11.5, TEXT_MUTED),
                }),
        );
    }
    if capture.session_open {
        body = body.child(
            div()
                .h(32.0_f32)
                .w_full()
                .rounded(7.0_f32)
                .bg(rgb(0x241e31))
                .px(12.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(6.0_f32)
                .child(div().w(5.0_f32).h(5.0_f32).rounded(3.0_f32).bg(rgb(ACCENT)))
                .child(ui_text("進行中", 10.5, TEXT_SECONDARY)),
        );
    }
    for paragraph in capture.body.split("\n\n") {
        let paragraph = paragraph.trim().replace('\n', " ");
        if paragraph.is_empty() {
            continue;
        }
        body = body.child(
            ui_text(paragraph, 15.0, TEXT)
                .line_height(LineHeight::Px(26.0_f32))
                .w_full(),
        );
    }
    if let Some(id) = capture.photo_id.clone() {
        body = body.child(dyn_view({
            let session = session.clone();
            move || photo_view(&session.model().get(), &id, 384.0)
        }));
    }
    let meta = format!(
        "capture · {} · 作成 {}",
        capture.short_id(),
        hhmm(capture.created_at())
    );

    div()
        .w(DETAIL_W)
        .h(DETAIL_H)
        .rounded(18.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 24.0,
            blur: 64.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .relative()
        .child(
            div()
                .h(56.0_f32)
                .w_full()
                .flex_none()
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.detail.set(None);
                        })
                        .child(icon(icons::ARROW_BACK, 16.0_f32).text_color(rgb(TEXT_SECONDARY))),
                )
                .child(
                    text(move || ui.filter.get().label().to_owned())
                        .font_family(SANS)
                        .text_size(12.0_f32)
                        .text_color(rgb(TEXT_SECONDARY)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.command.set(true);
                            ui.command_query.set(String::new());
                            ui.command_selected.set(0);
                            let search = ui.command_search;
                            request_frame(move |_| search.focus());
                        })
                        .child(icon(icons::MORE_HORIZ, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(body)
        .child(div().h(1.0_f32).w_full().flex_none().bg(rgb(BORDER)))
        .child(
            div()
                .h(28.0_f32)
                .w_full()
                .flex_none()
                .px(24.0_f32)
                .flex()
                .items_center()
                .child(mono_text(meta, 10.5, TEXT_MUTED)),
        )
        .child(dyn_view({
            let session = session.clone();
            let id = capture.id.clone();
            move || detail_footer(&session, ui, &id)
        }))
        .child(hud_overlays(session, ui, layer.clone()))
}

fn detail_footer(session: &Session, ui: UiState, id: &str) -> Div {
    let model = session.model().get();
    let Some(capture) = model.captures.iter().find(|capture| capture.id == id) else {
        return div();
    };
    let archived = capture.archived;
    let mut footer = div()
        .h(64.0_f32)
        .w_full()
        .flex_none()
        .px(24.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(10.0_f32)
        .child({
            let id = capture.id.clone();
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .gap(6.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_reply(ui, id.clone()))
                .child(ui_text("返信", 11.5, TEXT_SECONDARY))
                .child(keycap("r"))
        })
        .child({
            let session = session.clone();
            let id = capture.id.clone();
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .gap(6.0_f32)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| {
                    if archived {
                        session.unarchive(&id);
                    } else {
                        session.archive(&id);
                        ui.detail.set(None);
                    }
                })
                .child(ui_text(
                    if archived {
                        "戻す"
                    } else {
                        "アーカイブ"
                    },
                    11.5,
                    TEXT_SECONDARY,
                ))
                .child(keycap(if archived { "u" } else { "a" }))
        })
        .child({
            let session = session.clone();
            let id = capture.id.clone();
            let pinned = capture.pinned;
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| session.pin(&id, !pinned))
                .gap(6.0_f32)
                .child(ui_text(
                    if pinned { "ピン解除" } else { "ピン" },
                    11.5,
                    TEXT_SECONDARY,
                ))
                .child(keycap("p"))
        });
    if !archived {
        let session = session.clone();
        footer = footer.child(
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| open_snooze(&session, ui))
                .gap(6.0_f32)
                .child(ui_text("スヌーズ", 11.5, TEXT_SECONDARY))
                .child(keycap("s")),
        );
    }
    let body_copy = copy_body(capture);
    footer = footer.child(
        div()
            .h(30.0_f32)
            .flex_none()
            .px(11.0_f32)
            .rounded(7.0_f32)
            .flex()
            .items_center()
            .cursor(CursorIcon::Pointer)
            .on_click(move |_| copy_text(body_copy.clone()))
            .gap(6.0_f32)
            .child(ui_text("コピー", 11.5, TEXT_SECONDARY))
            .child(keycap("c")),
    );
    if let Some(photo_id) = capture.photo_id.clone() {
        let session = session.clone();
        footer = footer.child(
            div()
                .h(30.0_f32)
                .flex_none()
                .px(11.0_f32)
                .rounded(7.0_f32)
                .flex()
                .items_center()
                .cursor(CursorIcon::Pointer)
                .on_click(move |_| session.copy_photo(&photo_id))
                .gap(6.0_f32)
                .child(ui_text("画像をコピー", 11.5, TEXT_SECONDARY))
                .child(keycap("y")),
        );
    }
    footer
        .child(div().flex_1())
        .child(ui_text("h / Esc", 10.5, TEXT_MUTED).flex_none())
}

/// Copy through `wl-copy` so the selection outlives the HUD layer. The
/// in-process data source dies when the surface closes, which made a copy
/// disappear unless the clipboard manager had already recorded it.
fn copy_text(text: String) {
    let copied = match Command::new("wl-copy")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            child.wait().map(|status| status.success()).unwrap_or(false)
        }
        Err(_) => false,
    };
    if !copied {
        set_clipboard(ClipboardKind::Clipboard, text);
    }
}

fn copy_body(capture: &Capture) -> String {
    capture.body.clone()
}

/// Shift+C: when the clipboard already holds text, the capture is copied after
/// it so several captures can be gathered into one block. A clipboard without
/// text just becomes the capture, like `c`.
fn copy_after_clipboard(body: String) {
    let clipboard = clipboard_text();
    copy_text(join_clipboard(clipboard.as_deref(), &body));
}

fn join_clipboard(clipboard: Option<&str>, body: &str) -> String {
    match clipboard {
        Some(clipboard) if !clipboard.is_empty() => {
            if clipboard.ends_with('\n') {
                format!("{clipboard}{body}")
            } else {
                format!("{clipboard}\n{body}")
            }
        }
        _ => body.to_owned(),
    }
}

/// The clipboard's text, if it offers one. Both calls are bounded so a
/// clipboard owner that stops answering cannot freeze the HUD.
fn clipboard_text() -> Option<String> {
    let types = wl_paste(&["--list-types"], 250)?;
    let mime = types
        .lines()
        .map(str::trim)
        .filter(|mime| mime.starts_with("text/") || matches!(*mime, "UTF8_STRING" | "STRING"))
        .min_by_key(|mime| match *mime {
            "text/plain;charset=utf-8" => 0,
            mime if mime.starts_with("text/") => 1,
            "UTF8_STRING" => 2,
            _ => 3,
        })?;
    wl_paste(&["--no-newline", "--type", mime], 500)
}

fn wl_paste(args: &[&str], timeout_ms: u64) -> Option<String> {
    let mut child = Command::new("wl-paste")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok()?;
    match status {
        Some(status) if status.success() => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn bench_model(count: usize) -> Model {
    let fixture = fixture_model();
    let base = fixture
        .captures
        .first()
        .cloned()
        .expect("the fixture has at least one capture");
    let now = now_micros().unwrap_or(0);
    let mut model = fixture;
    model.captures.clear();
    for index in 0..count {
        let mut capture = base.clone();
        capture.id = format!("{:064x}", index + 1);
        capture.body = format!(
            "bench capture {index} 本文は表示幅の確認用に少し長くしておく。二行目にもなる。"
        );
        capture.created_at_micros = Some(now - index as i64 * 60_000_000);
        model.captures.push(capture);
    }
    model
}

fn bench_list(count: usize) {
    let model = bench_model(count);
    let ui = UiState::new();
    ui.scroll_y.set(4000.0);
    let started = Instant::now();
    let width = SURFACE_W as u32;
    let height = SURFACE_H as u32;
    anti_webui::app::headless::render_png("target/hud-bench.png", width, height, 1.0, || {
        surface(static_panel(&model, ui))
    })
    .expect("the benchmark render");
    println!("{count} captures rendered in {:?}", started.elapsed());
}

// ---------------------------------------------------------------------------
// Fixture for `--snapshot`
// ---------------------------------------------------------------------------

fn fixture_model() -> Model {
    let views = [
        fixture_view(
            0x11,
            "明日の打ち合わせ、資料は共有済み。先方の希望で14時からに変更。",
            "2026-11-27 12:31",
            false,
            None,
            false,
        ),
        fixture_view(
            0x22,
            "購買リストの件、Wi-Fiルーターの型番を確認する。旧宅の回線はまだ生きているので、解約のタイミングも決める。候補は二つ。Aは6E対応、Bは7対応で少し高い。部屋の広さなら6Eで足りそうだが…",
            "2026-11-27 11:58",
            false,
            None,
            true,
        ),
        fixture_view(
            0x33,
            "購買リストのレビュー、木曜の午前に入れる。旧宅の鍵の返却、回線の解約、ルーターの設置場所を同じ日にまとめる。立ち会いが必要なら平日。月末は混むので避ける。候補は A: XX-6E / B: XX-7。",
            "2026-11-27 10:20",
            false,
            None,
            false,
        ),
        fixture_view(
            0x44,
            "429のときのリトライ間隔、指数バックオフでよさそう。",
            "2026-11-27 09:12",
            false,
            Some("11".repeat(32).as_str()),
            false,
        ),
        fixture_view(
            0x55,
            "Moteデスクトップの一覧性、吹き出しをやめて時刻を固定する案。",
            "2026-11-27 08:40",
            true,
            None,
            false,
        ),
        fixture_view(
            0x66,
            "Rustのnon_exhaustive、外部crateのenumに付けると…",
            "2026-11-26 23:40",
            false,
            None,
            false,
        ),
        fixture_view(
            0x77,
            "音声入力のテストメモ。静かな部屋では十分だけど、歩きながらだと固有名詞が弱い。…",
            "2026-11-26 22:10",
            false,
            None,
            false,
        ),
        fixture_view(
            0x88,
            "オフラインで書いたメモ。接続したら送る。",
            "2026-11-26 19:42",
            false,
            None,
            false,
        ),
    ];
    let captures = views
        .iter()
        .filter_map(|view| Capture::from_view(view).ok())
        .collect();
    Model {
        gallery: None,
        photo_commands: Default::default(),
        captures,
        pending: Vec::new(),
        status: Status::Connected,
        last_sync: Some(now_micros().unwrap_or(0)),
        error: None,
        from_cache: false,
        wiki_pending: false,
        wiki_granted: true,
        wiki_message: None,
        search: Default::default(),
    }
}

fn fixture_view(
    seed: u8,
    body: &str,
    at: &str,
    pinned: bool,
    reply_to: Option<&str>,
    session_open: bool,
) -> serde_json::Value {
    let at = fixture_time(at);
    let mut attributes = vec![json!({
        "namespace": "capture",
        "key": "created_at_micros",
        "value": at,
    })];
    if pinned {
        attributes.push(json!({"namespace": "capture", "key": "pinned", "value": true}));
    }
    if let Some(reply_to) = reply_to {
        attributes.push(json!({"namespace": "capture", "key": "reply_to", "value": reply_to}));
    }
    if session_open {
        attributes.push(json!({"namespace": "capture", "key": "session_open", "value": true}));
    }
    json!({
        "content": {
            "id": format!("{seed:02x}{:062x}", 0),
            "body": body,
            "kinds": ["capture"],
            "attributes": attributes,
        },
        "conflicts": [],
        "deletion_conflict": false,
    })
}

fn fixture_time(value: &str) -> i64 {
    let parsed = time::PrimitiveDateTime::parse(
        value,
        time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]"),
    )
    .expect("the fixture time");
    parsed
        .assume_offset(UtcOffset::from_hms(9, 0, 0).unwrap())
        .unix_timestamp()
        * 1_000_000
}

fn local_at(micros: i64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp(micros.div_euclid(1_000_000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

/// Resolve a local wall-clock time with the offset in force at that instant.
/// The first guess uses the offset at the same UTC time; the second pass lets
/// a date on the other side of a DST transition settle on the right offset.
fn local_naive(naive: time::PrimitiveDateTime) -> OffsetDateTime {
    let first = UtcOffset::local_offset_at(naive.assume_utc()).unwrap_or(UtcOffset::UTC);
    let second = UtcOffset::local_offset_at(naive.assume_offset(first)).unwrap_or(first);
    naive.assume_offset(second)
}

fn hhmm(micros: i64) -> String {
    let at = local_at(micros);
    format!("{:02}:{:02}", at.hour(), at.minute())
}

fn date_label(at: OffsetDateTime) -> String {
    let weekday = match at.weekday() {
        Weekday::Monday => "月",
        Weekday::Tuesday => "火",
        Weekday::Wednesday => "水",
        Weekday::Thursday => "木",
        Weekday::Friday => "金",
        Weekday::Saturday => "土",
        Weekday::Sunday => "日",
    };
    format!("{}月{}日（{weekday}）", at.month() as u8, at.day())
}

// ---------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------

fn capture_panel(session: &Session, ui: UiState) -> Div {
    let drafts = ui.drafts;
    let initial = drafts.capture_body();
    compose_sheet(
        "新しいCapture",
        None,
        None,
        session,
        drafts,
        initial,
        move || {
            drafts.set_resume(None);
            close_window();
        },
    )
}

fn compose_sheet(
    title: &'static str,
    quote: Option<String>,
    reply_to: Option<String>,
    session: &Session,
    drafts: DraftStore,
    initial: String,
    on_close: impl Fn() + 'static,
) -> Div {
    let area = node_ref();
    let text = signal(initial);
    let error = signal(Option::<String>::None);
    request_frame(move |_| area.focus());
    let on_close: Rc<dyn Fn()> = Rc::new(on_close);

    let save: Rc<dyn Fn()> = Rc::new({
        let session = session.clone();
        let reply_to = reply_to.clone();
        let on_close = on_close.clone();
        move || {
            let body = text.get();
            match spool_capture(&body, reply_to.as_deref()) {
                Ok(()) => {
                    drafts.clear(reply_to.as_deref());
                    session.retry();
                    on_close();
                }
                Err(message) => error.set(Some(message)),
            }
        }
    });
    let submit = save.clone();
    let click = save.clone();
    let close = on_close.clone();
    let input_reply_to = reply_to.clone();

    let mut panel = div()
        .w(CAPTURE_W)
        .h(CAPTURE_H)
        .rounded(16.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 18.0,
            blur: 48.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .flex_none()
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .child(ui_text(title, 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click({
                            let close = close.clone();
                            move |_| close()
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        );
    if let Some(quote) = quote {
        panel = panel.child(
            div()
                .mx(24.0_f32)
                .mb(8.0_f32)
                .rounded(7.0_f32)
                .bg(rgb(0x1d1927))
                .px(12.0_f32)
                .py(8.0_f32)
                .child(
                    ui_text(quote, 11.0, TEXT_MUTED)
                        .line_height(LineHeight::Px(17.0_f32))
                        .w_full(),
                ),
        );
    }
    panel
        .child(
            div()
                .flex_1()
                .min_h(0.0_f32)
                .px(24.0_f32)
                .py(12.0_f32)
                .child(
                    text_area()
                        .node_ref(area)
                        .value(text)
                        .rows(8)
                        .on_input(move |body| drafts.record(input_reply_to.as_deref(), body))
                        .on_submit(move |_| submit())
                        .font_family(SANS)
                        .text_size(15.0_f32)
                        .line_height(LineHeight::Px(26.0))
                        .text_color(rgb(TEXT))
                        .w_full()
                        .h_full(),
                ),
        )
        .child(
            div()
                .h(64.0_f32)
                .flex_none()
                .px(24.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .child(dyn_view(move || match error.get() {
                    Some(message) => ui_text(message, 10.5, WARNING),
                    None => ui_text("", 10.5, WARNING),
                }))
                .child(div().flex_1())
                .child(mono_text("Ctrl+Enter", 10.5, TEXT_MUTED))
                .child(
                    div()
                        .h(32.0_f32)
                        .px(20.0_f32)
                        .rounded(8.0_f32)
                        .bg(rgb(ACCENT))
                        .flex()
                        .items_center()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| click())
                        .child(ui_text("保存", 11.5, ON_ACCENT).font_weight(FontWeight::SEMIBOLD)),
                ),
        )
}

fn spool_capture(body: &str, reply_to: Option<&str>) -> Result<(), String> {
    let body = body.trim().to_owned();
    if body.is_empty() {
        return Err("本文が空です".into());
    }
    if body.len() > mote::MAX_CAPTURE_BYTES {
        return Err("長すぎます".into());
    }
    let spool = Spool::open().map_err(|error| error.to_string())?;
    let pending = PendingCapture::new(body, reply_to.map(str::to_owned))
        .map_err(|error| error.to_string())?;
    spool.save(&pending).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appending_to_the_clipboard_keeps_a_single_separator() {
        assert_eq!(join_clipboard(None, "二件目"), "二件目");
        assert_eq!(join_clipboard(Some(""), "二件目"), "二件目");
        assert_eq!(join_clipboard(Some("一件目"), "二件目"), "一件目\n二件目");
        assert_eq!(join_clipboard(Some("一件目\n"), "二件目"), "一件目\n二件目");
    }

    #[test]
    fn a_remembered_capture_outside_the_inbox_falls_back_to_the_newest_row() {
        let mut model = fixture_model();
        model.captures[1].archived = true;
        let archived = model.captures[1].id.clone();
        model.captures[2].snoozed_until_micros = Some(now() + 3_600_000_000);
        let snoozed = model.captures[2].id.clone();
        let inbox = entries(&model, ListFilter::inbox(), now());
        assert_eq!(selected_index(&inbox, 0, Some(&archived)), 0);
        assert_eq!(selected_index(&inbox, 0, Some(&snoozed)), 0);
        assert_eq!(selected_index(&inbox, 0, Some(&entry_key(&inbox[1]))), 1);
    }

    #[test]
    fn preview_wraps_but_does_not_mark_a_short_overflow_as_truncated() {
        let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
        let body = "あ".repeat(40);
        let (_, lines, truncated) = fit_preview_with(&body, 3, false, &measure);
        assert_eq!(lines, 2);
        assert!(!truncated);
    }

    #[test]
    fn preview_marks_three_line_clamp_as_truncated() {
        let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
        let body = "あ".repeat(110);
        let (preview, lines, truncated) = fit_preview_with(&body, 3, false, &measure);
        assert_eq!(lines, 3);
        assert!(truncated);
        assert!(preview.ends_with('…'));
        // The ellipsis itself is part of what has to fit.
        assert!(measure(&preview) <= 3);
    }

    #[test]
    fn fitting_uses_measured_width_not_character_count() {
        // Wide characters need more lines than the same number of narrow ones.
        let measure = |text: &str| {
            let width: usize = text
                .chars()
                .map(|character| if character.is_ascii() { 1 } else { 2 })
                .sum();
            width.div_ceil(68).max(1)
        };
        let narrow = fit_preview_with(&"a".repeat(120), 3, false, &measure);
        let wide = fit_preview_with(&"あ".repeat(120), 3, false, &measure);
        assert!(narrow.1 < wide.1);
        assert!(wide.2);
    }

    #[test]
    fn the_text_width_accounts_for_the_trailer_and_mark() {
        assert_eq!(ROW_TEXT_BASE_WIDTH, 530.0);
        assert_eq!(row_text_width(0.0, 0.0), 530.0);
        assert_eq!(row_text_width(30.0, 0.0), 500.0);
        assert_eq!(row_text_width(30.0, ROW_MARK_WIDTH), 464.0);
    }

    #[test]
    fn flattening_a_body_keeps_words_apart() {
        assert_eq!(
            flatten_body("  a\n b\tc  ", PREVIEW_PROBE_CHARS),
            ("a b c".to_owned(), false)
        );
    }

    #[test]
    fn flattening_clips_a_body_longer_than_the_probe() {
        let body = "あ".repeat(PREVIEW_PROBE_CHARS + 10);
        let (flat, clipped) = flatten_body(&body, PREVIEW_PROBE_CHARS);
        assert!(clipped);
        assert_eq!(flat.chars().count(), PREVIEW_PROBE_CHARS);
    }

    #[test]
    fn a_clipped_body_is_truncated_even_when_the_probe_fits() {
        let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
        let body = "あ".repeat(40);
        let (preview, lines, truncated) = fit_preview_with(&body, 3, true, &measure);
        assert!(truncated);
        assert!(preview.ends_with('…'));
        assert!(lines <= 3);
    }

    #[test]
    fn a_cursor_is_restored_only_within_eight_hours() {
        let now = 10 * CURSOR_RESTORE_MICROS;
        let fresh = LastCursor {
            id: "a".into(),
            used_at_micros: now - CURSOR_RESTORE_MICROS,
        };
        let stale = LastCursor {
            id: "a".into(),
            used_at_micros: now - CURSOR_RESTORE_MICROS - 1,
        };
        assert!(cursor_is_fresh(&fresh, now));
        assert!(!cursor_is_fresh(&stale, now));
    }

    #[test]
    fn scrolling_only_follows_a_row_that_is_out_of_view() {
        assert_eq!(scroll_target(0.0, 44.0, 0.0, 520.0), None);
        assert_eq!(scroll_target(100.0, 44.0, 200.0, 520.0), Some(100.0));
        assert_eq!(scroll_target(500.0, 44.0, 0.0, 520.0), Some(24.0));
        assert_eq!(scroll_target(600.0, 100.0, 0.0, 520.0), Some(180.0));
    }

    #[test]
    fn error_labels_name_the_next_step() {
        assert_eq!(
            error_label("OAuth refresh failed: invalid_grant"),
            "mote connect で再接続"
        );
        assert_eq!(
            error_label("Io(Os { code: 111, kind: ConnectionRefused })"),
            "ノードに接続できません"
        );
        assert_eq!(error_label("unexpected"), "操作できませんでした");
    }

    #[test]
    fn grouped_adds_thousands_separators() {
        assert_eq!(grouped(2340), "2,340");
        assert_eq!(grouped(248), "248");
        assert_eq!(grouped(0), "0");
    }

    #[test]
    fn views_stay_separate_and_the_pin_filter_narrows_them() {
        let now = now();
        let mut model = fixture_model();
        model.captures[0].archived = true;
        model.captures[0].pinned = true;
        model.captures[1].snoozed_until_micros = Some(now + 3_600_000_000);
        model.captures[1].pinned = true;
        model.captures[2].snoozed_until_micros = Some(now + 7_200_000_000);
        let inbox = ListFilter::inbox();
        let snoozed = ListFilter {
            view: ArchiveView::Snoozed,
            pinned: false,
        };
        let archived = ListFilter {
            view: ArchiveView::Archived,
            pinned: false,
        };
        let pinned_inbox = ListFilter {
            pinned: true,
            ..inbox
        };
        let pinned_archived = ListFilter {
            pinned: true,
            ..archived
        };

        assert!(
            filtered_entries(&model, "", inbox, now)
                .iter()
                .all(|entry| matches!(
                    entry.kind,
                    EntryKind::Capture(capture)
                        if !capture.archived && !capture.is_snoozed(now)
                ))
        );
        assert!(
            filtered_entries(&model, "", snoozed, now)
                .iter()
                .all(|entry| matches!(
                    entry.kind,
                    EntryKind::Capture(capture) if capture.is_snoozed(now)
                ))
        );
        assert_eq!(filtered_entries(&model, "", snoozed, now).len(), 2);
        assert!(
            filtered_entries(&model, "", archived, now)
                .iter()
                .all(|entry| matches!(entry.kind, EntryKind::Capture(capture) if capture.archived))
        );
        assert!(!filtered_entries(&model, "", archived, now).is_empty());
        assert!(
            filtered_entries(&model, "", pinned_inbox, now)
                .iter()
                .all(|entry| matches!(
                    entry.kind,
                    EntryKind::Capture(capture) if capture.pinned && !capture.archived
                ))
        );
        assert_eq!(filtered_entries(&model, "", pinned_archived, now).len(), 1);

        // Snoozed keeps the nearest deadline at the bottom.
        let snoozed = filtered_entries(&model, "", snoozed, now);
        assert_eq!(snoozed.first().unwrap().micros, now + 7_200_000_000);
        assert_eq!(snoozed.last().unwrap().micros, now + 3_600_000_000);
    }

    #[test]
    fn an_expired_snooze_returns_to_the_inbox_at_its_deadline() {
        let now = now();
        let mut model = fixture_model();
        let deadline = now - 60_000_000;
        model.captures[0].snoozed_until_micros = Some(deadline);
        let entries = filtered_entries(&model, "", ListFilter::inbox(), now);
        let returned = entries
            .iter()
            .find(|entry| matches!(entry.kind, EntryKind::Capture(capture) if capture.id == model.captures[0].id))
            .expect("the returned capture is back in the inbox");
        assert_eq!(returned.micros, deadline);
    }

    #[test]
    fn search_results_use_node_order_and_the_current_filter() {
        let now = now();
        let mut model = fixture_model();
        let older = model.captures[1].id.clone();
        let newer = model.captures[0].id.clone();
        model.search = session::SearchState {
            query: "mote".into(),
            ids: vec![older.clone(), newer.clone()],
            loading: false,
            failed: false,
        };
        let entries = filtered_entries(&model, " mote ", ListFilter::inbox(), now);
        assert_eq!(
            entries
                .iter()
                .filter_map(|entry| match entry.kind {
                    EntryKind::Capture(capture) => Some(capture.id.as_str()),
                    EntryKind::Pending => None,
                })
                .collect::<Vec<_>>(),
            vec![older.as_str(), newer.as_str()]
        );
        model.search.loading = true;
        assert!(filtered_entries(&model, "mote", ListFilter::inbox(), now).is_empty());
        model.search.loading = false;
        model.search.failed = true;
        assert!(filtered_entries(&model, "mote", ListFilter::inbox(), now).is_empty());
        model.search.failed = false;
        assert!(filtered_entries(&model, "different", ListFilter::inbox(), now).is_empty());
    }

    #[test]
    fn pending_captures_only_show_in_the_unfiltered_inbox() {
        assert!(ListFilter::inbox().keeps_pending());
        assert!(
            !ListFilter {
                view: ArchiveView::Snoozed,
                pinned: false
            }
            .keeps_pending()
        );
        assert!(
            !ListFilter {
                view: ArchiveView::Archived,
                pinned: false
            }
            .keeps_pending()
        );
        assert!(
            !ListFilter {
                view: ArchiveView::Inbox,
                pinned: true
            }
            .keeps_pending()
        );
    }

    #[test]
    fn filter_labels_name_the_view_and_the_pin() {
        assert_eq!(ListFilter::inbox().label(), "Inbox");
        assert_eq!(
            ListFilter {
                view: ArchiveView::Snoozed,
                pinned: false
            }
            .label(),
            "Snoozed"
        );
        assert_eq!(
            ListFilter {
                view: ArchiveView::Archived,
                pinned: true
            }
            .label(),
            "Archived・Pinned"
        );
    }

    #[test]
    fn snapshot_filters_cover_each_view_and_the_pin() {
        assert_eq!(snapshot_filter("snoozed").view, ArchiveView::Snoozed);
        assert_eq!(snapshot_filter("archived").view, ArchiveView::Archived);
        assert_eq!(snapshot_filter("pinned").view, ArchiveView::Inbox);
        assert!(snapshot_filter("pinned").pinned);
        assert_eq!(snapshot_filter("snoozed-pinned").view, ArchiveView::Snoozed);
        assert!(snapshot_filter("snoozed-pinned").pinned);
        assert_eq!(
            snapshot_filter("archived-pinned").view,
            ArchiveView::Archived
        );
        assert!(snapshot_filter("archived-pinned").pinned);
    }

    #[test]
    fn snooze_input_requires_a_future_local_time() {
        assert!(parse_snooze_until("2999-01-01 09:00", now()).is_ok());
        assert_eq!(
            parse_snooze_until("2000-01-01 09:00", now()),
            Err("未来の日時を指定")
        );
        assert!(parse_snooze_until("tomorrow", now()).is_err());
        let presets = snooze_presets(now());
        assert_eq!(presets.len(), 4);
        assert!(presets.iter().all(|preset| preset.at > now()));
        let today = local_at(now()).date();
        let offset = |preset: &SnoozePreset| (local_at(preset.at).date() - today).whole_days();
        assert_eq!(
            presets.iter().map(offset).collect::<Vec<_>>(),
            vec![1, 3, 7, 14]
        );
        assert!(presets.iter().all(|preset| hhmm(preset.at) == "09:00"));
    }

    #[test]
    fn a_draft_lives_until_it_is_sent_or_erased() {
        let mut drafts = Drafts::default();
        drafts.record(None, "書きかけ");
        assert_eq!(drafts.capture_body(), "書きかけ");
        assert_eq!(drafts.resume(), Some(DraftResume::Capture));
        drafts.clear(None);
        assert!(drafts.is_empty());
        assert_eq!(drafts.resume(), None);
        drafts.record(None, "  \n ");
        assert!(drafts.is_empty());
    }

    #[test]
    fn a_resume_marker_needs_the_text_it_points_at() {
        let mut drafts = Drafts::default();
        drafts.set_resume(Some(DraftResume::Capture));
        assert_eq!(drafts.resume(), None);
        drafts.record(None, "続き");
        assert_eq!(drafts.resume(), Some(DraftResume::Capture));
        let reply_to = "ef".repeat(32);
        drafts.set_resume(Some(DraftResume::Reply {
            reply_to: reply_to.clone(),
        }));
        assert_eq!(drafts.resume(), None);
        drafts.record(Some(&reply_to), "返信の続き");
        assert_eq!(
            drafts.resume(),
            Some(DraftResume::Reply {
                reply_to: reply_to.clone()
            })
        );
    }

    #[test]
    fn capture_and_reply_drafts_do_not_overwrite_each_other() {
        let mut drafts = Drafts::default();
        let reply_to = "ab".repeat(32);
        drafts.record(None, "本体");
        assert_eq!(drafts.resume(), Some(DraftResume::Capture));
        drafts.record(Some(&reply_to), "返信");
        assert_eq!(
            drafts.resume(),
            Some(DraftResume::Reply {
                reply_to: reply_to.clone()
            })
        );
        assert_eq!(drafts.capture_body(), "本体");
        assert_eq!(drafts.reply_body(&reply_to), "返信");
        drafts.clear(Some(&reply_to));
        assert_eq!(drafts.capture_body(), "本体");
        assert!(drafts.reply_body(&reply_to).is_empty());
        assert_eq!(drafts.resume(), None);
    }

    #[test]
    fn a_reply_draft_belongs_to_the_capture_it_answers() {
        let mut drafts = Drafts::default();
        let first = "aa".repeat(32);
        let second = "bb".repeat(32);
        drafts.record(Some(&first), "一つ目への返信");
        drafts.record(Some(&second), "二つ目への返信");
        assert_eq!(drafts.reply_body(&first), "一つ目への返信");
        assert_eq!(drafts.reply_body(&second), "二つ目への返信");
        drafts.clear(Some(&second));
        assert_eq!(drafts.reply_body(&first), "一つ目への返信");
        assert_eq!(drafts.reply_body(&second), "");
        assert_eq!(drafts.resume(), None);
    }

    #[test]
    fn a_draft_file_round_trips_and_drops_stale_entries() {
        let reply_to = "cd".repeat(32);
        let file = DraftFile {
            version: DRAFT_VERSION,
            capture: "続き".into(),
            replies: vec![
                ReplyDraft {
                    reply_to: reply_to.clone(),
                    body: "返信の続き".into(),
                },
                ReplyDraft {
                    reply_to: "not an id".into(),
                    body: "残骸".into(),
                },
                ReplyDraft {
                    reply_to: reply_to.clone(),
                    body: "新しい返信の続き".into(),
                },
            ],
            resume: Some(DraftResume::Reply {
                reply_to: reply_to.clone(),
            }),
        };
        let bytes = serde_json::to_vec(&file).expect("the draft file");
        let decoded = serde_json::from_slice::<DraftFile>(&bytes).expect("the draft file");
        let mut drafts = Drafts {
            capture: decoded.capture,
            replies: decoded.replies,
            resume: decoded.resume,
        };
        drafts.normalize();
        assert_eq!(drafts.capture_body(), "続き");
        assert_eq!(drafts.reply_body(&reply_to), "新しい返信の続き");
        assert_eq!(drafts.replies.len(), 1);
        assert_eq!(
            drafts.resume(),
            Some(DraftResume::Reply {
                reply_to: reply_to.clone()
            })
        );

        let mut stale = Drafts {
            capture: "  ".into(),
            replies: vec![ReplyDraft {
                reply_to: "not an id".into(),
                body: "残骸".into(),
            }],
            resume: Some(DraftResume::Capture),
        };
        stale.normalize();
        assert!(stale.is_empty());
        assert_eq!(stale.resume(), None);
    }
}
