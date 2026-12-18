#![allow(dead_code)]

//! Harmion Wiki GUI — the frozen v5 shell.
//!
//! The GUI is a reading surface: a four-column workspace (library, article, outline,
//! inspector) plus a non-modal two-hop shelf and a global palette. Editing stays in an
//! external Neovide attached to the active Content through `wiki-server`.
//!
//! Data comes from the local JSON-RPC server over `WIKI_SOCKET` (`list`, `open`,
//! `workspace`, `search`, `save`). When the server is unavailable the GUI uses a
//! built-in fixture and says so in the toolbar and the status bar.

mod fixtures;
#[cfg(test)]
mod gui_markdown_tests;
mod highlight;
mod inspector;
mod markdown;
mod markdown_render;
mod neovide;
mod outline;
mod overlays;
mod palette;
mod runtime;
mod shelf;
mod shell;
mod sidebar;
mod state_ops;
mod text;
mod toolbar;
mod ui;
mod workspace_view;

use fixtures::*;
use inspector::*;
use markdown::*;
use markdown_render::*;
use outline::*;
use overlays::*;
use palette::palette;
use runtime::*;
use shelf::shelf;
use shell::*;
use sidebar::*;
use text::*;
use toolbar::toolbar;
use ui::{
    chip, divider, dot, icon, icon_button, icon_text_button, kbd, mono_text, nav_row,
    section_label, ui_text, vdiv,
};
use workspace_view::*;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::ops::Range;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anti_webui::prelude::*;
use anti_webui_markdown::{MarkdownTheme, markdown_view};
use anti_webui_symbols_outlined as icons;
use harmion_wiki_core::parse_interpreter_calls;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DEFAULT_SOCKET: &str = "/tmp/harmion-wiki-m0.sock";
const JOURNAL_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000001";
const BUDGET_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000002";
const MONTHLY_ID: &str = "3f2a9c1e00000000000000000000000000000000000000000000000000000003";
const HOME_ID: &str = "p-home";
const READING_ID: &str = "p-reading";
const RUST_ID: &str = "p-rust";
const WINDOW_WIDTH: u32 = 1600;
const WINDOW_HEIGHT: u32 = 1000;
const SHELF_HEIGHT: f32 = 404.0;
const SHELF_HANDLE: f32 = 36.0;

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/fonts.rs"));
}

// ---------------------------------------------------------------------------
// Fonts and theme
// ---------------------------------------------------------------------------

fn fonts() -> &'static (String, String) {
    static FONTS: OnceLock<(String, String)> = OnceLock::new();
    FONTS.get_or_init(|| {
        // The design language is IBM Plex Sans for chrome and Noto Serif for the reading
        // surface. Both are installed with the Nix devShell; the bundled font wins when set.
        let mut sans = "IBM Plex Sans JP".to_owned();
        let mut mono = "JetBrains Mono".to_owned();
        if !bundled::SANS.is_empty() {
            match register_font(bundled::SANS) {
                Ok(names) => {
                    if let Some(name) = names
                        .iter()
                        .find(|name| name.contains("JP"))
                        .or_else(|| names.first())
                    {
                        sans = name.clone();
                    }
                }
                Err(error) => eprintln!("wiki-gui: sans font failed: {error}"),
            }
        }
        if !bundled::MONO.is_empty() {
            match register_font(bundled::MONO) {
                Ok(names) => {
                    if let Some(name) = names.first() {
                        mono = name.clone();
                    }
                }
                Err(error) => eprintln!("wiki-gui: mono font failed: {error}"),
            }
        }
        (sans, mono)
    })
}

fn sans() -> &'static str {
    &fonts().0
}

fn mono() -> &'static str {
    &fonts().1
}

/// The display face: page titles and section headings. Kept separate from the UI face so the
/// reading surface has an editorial voice without making every control serif.
fn display() -> &'static str {
    "Noto Serif CJK JP"
}

fn app_theme() -> Theme {
    Theme {
        // A warm-neutral graphite rather than pure black: long reading sessions are easier on
        // the eye and the article surface separates from the chrome without hard lines.
        page: rgb(0x1b1c1f),
        surface: rgb(0x202126),
        surface_muted: rgb(0x292a30),
        overlay: rgb(0x24252a),
        hover: rgb(0x2e3037),
        pressed: rgb(0x383a42),
        selected: rgb(0x3b7df0),
        text: rgb(0xf2f2f5),
        text_muted: rgb(0xa4a6ae),
        text_disabled: rgb(0x72747d),
        on_accent: rgb(0xffffff),
        border: rgb(0x2f3138),
        border_strong: rgb(0x3e4048),
        accent: rgb(0x4c8dff),
        accent_hover: rgb(0x6ba1ff),
        accent_pressed: rgb(0x3574dd),
        accent_text: rgb(0x7db0ff),
        accent_muted: rgb(0x1d3350),
        success: rgb(0x3ecf72),
        success_muted: rgb(0x17351f),
        success_text: rgb(0x3ecf72),
        ..Theme::dark()
    }
}

// ---------------------------------------------------------------------------
// Wire model (mirrors apps/wiki-server/src/model.rs)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Summary {
    id: String,
    #[serde(rename = "type")]
    content_type: String,
    title: String,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    updated_label: String,
    #[serde(default)]
    excerpt: String,
    /// Not on the wire; the fixture uses it for the shelf's reference count.
    #[serde(default)]
    refs: usize,
}

impl Summary {
    fn is_page(&self) -> bool {
        self.content_type == "page"
    }

    fn is_snippet(&self) -> bool {
        self.content_type == "snippet"
    }

    fn kind_label(&self) -> String {
        summary_kind(self)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Content {
    id: String,
    #[serde(rename = "type")]
    content_type: String,
    title: String,
    body: String,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    created: String,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    updated_label: String,
}

impl From<&Content> for Summary {
    fn from(content: &Content) -> Self {
        Self {
            id: content.id.clone(),
            content_type: content.content_type.clone(),
            title: content.title.clone(),
            format: content.format.clone(),
            language: content.language.clone(),
            kinds: content.kinds.clone(),
            tags: content.tags.clone(),
            aliases: content.aliases.clone(),
            rev: content.rev,
            updated_label: content.updated_label.clone(),
            excerpt: excerpt(&content.body),
            refs: 0,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct OutlineItem {
    #[serde(default)]
    level: u8,
    title: String,
    #[serde(default)]
    line: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct TwoHop {
    via: Summary,
    target: Summary,
    #[serde(default)]
    reason: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct EmbedView {
    #[serde(default)]
    before: Vec<String>,
    snippet: Content,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Links {
    #[serde(default)]
    outgoing: Vec<Summary>,
    #[serde(default)]
    backlinks: Vec<Summary>,
    #[serde(default)]
    two_hop: Vec<TwoHop>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct PageInfo {
    #[serde(default)]
    created: String,
    #[serde(default)]
    updated: String,
    #[serde(default)]
    word_count: usize,
    #[serde(default)]
    tags: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Workspace {
    page: Content,
    #[serde(default)]
    before: Vec<String>,
    #[serde(default)]
    after: Vec<String>,
    #[serde(default)]
    snippet: Option<Content>,
    #[serde(default)]
    embeds: Vec<EmbedView>,
    #[serde(default)]
    outline: Vec<OutlineItem>,
    #[serde(default)]
    links: Links,
    #[serde(default)]
    related: Vec<Summary>,
    #[serde(default)]
    recent: Vec<Summary>,
    #[serde(default)]
    info: PageInfo,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    summaries: Vec<Summary>,
    workspaces: BTreeMap<String, Workspace>,
    #[serde(default)]
    session: Option<SessionFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SessionFile {
    tabs: Vec<SessionTab>,
    active: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SessionTab {
    id: String,
    title: String,
    kind: String,
    scroll: f32,
    outline: usize,
}

#[derive(Clone, Debug)]
struct Tab {
    id: Option<String>,
    title: String,
    kind: String,
    workspace: Option<Workspace>,
    error: Option<String>,
    scroll: f32,
    outline: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Server,
    Offline,
    Fallback,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarMode {
    All,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inspector {
    Links,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteMode {
    Search,
    QuickOpen,
    Rename,
    Tags,
}

#[derive(Clone, Debug, Default)]
struct EditorState {
    attached: bool,
    follow: bool,
    detail: String,
    warning: Option<String>,
    error: Option<String>,
}

#[derive(Clone)]
struct PollGuard(Arc<AtomicBool>);

impl Drop for PollGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

enum PollUpdate {
    Summaries(Vec<Summary>),
    Reconnected(Vec<Summary>),
    Disconnected,
    Ping,
}

#[derive(Clone)]
struct AppState {
    snapshot: bool,
    source: Signal<Source>,
    boot_error: Option<String>,
    socket: String,
    summaries: Signal<Vec<Summary>>,
    providers: Signal<Vec<String>>,
    cache: Rc<RefCell<CacheFile>>,
    poll_guard: Rc<PollGuard>,
    updates: Rc<RefCell<mpsc::Receiver<PollUpdate>>>,
    tag_filter: Signal<Option<String>>,
    sidebar_mode: Signal<SidebarMode>,
    sidebar_open: Signal<bool>,
    tabs: Signal<Vec<Tab>>,
    active: Signal<usize>,
    inspector: Signal<Inspector>,
    inspector_visible: Signal<bool>,
    shelf_pinned: Signal<bool>,
    shelf_hover: Signal<bool>,
    shelf_dismissed: Signal<bool>,
    palette: Signal<Option<PaletteMode>>,
    palette_selected: Signal<usize>,
    palette_needs_focus: Signal<bool>,
    query: Signal<String>,
    results: Signal<Vec<Summary>>,
    palette_error: Signal<Option<String>>,
    next_selected: Signal<usize>,
    editor: Signal<EditorState>,
    editor_watch: Signal<bool>,
    history: Signal<Vec<String>>,
    history_index: Signal<usize>,
    outline_active: Signal<usize>,
    /// Width of the window in logical pixels, updated from the root's resize listener. Used to
    /// drop the outline rail before it would overlap the article.
    viewport: Signal<f32>,
    delete_armed: Signal<bool>,
    toast: Signal<Option<String>>,
    shortcuts: Signal<bool>,
    outline_open: Signal<bool>,
    outline_collapsed: Signal<bool>,
    outline_keyboard: Signal<bool>,
    tab_focus: Signal<bool>,
    article_ref: NodeRef,
    heading_refs: Rc<RefCell<Vec<NodeRef>>>,
    root: NodeRef,
    manager: Rc<RefCell<neovide::Manager>>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut snapshot_path = None;
    let mut page = None;
    let mut search = false;
    let mut edit = false;
    let mut shelf = false;
    let mut inspector = None;
    let mut tab = None;
    let mut shortcuts = false;
    let mut query_text = None;
    let mut focus_outline = false;
    let mut focus_tabs = false;
    let mut outline = false;
    let mut empty = false;
    let mut width = WINDOW_WIDTH;
    let mut height = WINDOW_HEIGHT;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--snapshot" => snapshot_path = Some(args.next().expect("--snapshot requires a path")),
            "--page" => page = Some(args.next().expect("--page requires a title")),
            "--search" => search = true,
            "--edit" => edit = true,
            "--shelf" => shelf = true,
            "--links" => inspector = Some(Inspector::Links),
            "--info" => inspector = Some(Inspector::Info),
            "--empty" => empty = true,
            "--outline" => outline = true,
            "--query" => query_text = args.next(),
            "--focus-outline" => focus_outline = true,
            "--focus-tabs" => focus_tabs = true,
            "--shortcuts" => shortcuts = true,
            "--licenses" => {
                print!(
                    "{}",
                    include_str!("../../../licenses/wiki-gui/THIRD-PARTY-NOTICES.txt")
                );
                return;
            }
            "--tab" => {
                tab = Some(
                    args.next()
                        .expect("--tab requires a number")
                        .parse::<usize>()
                        .expect("--tab must be a number"),
                );
            }
            "--width" => {
                width = args
                    .next()
                    .expect("--width requires a number")
                    .parse()
                    .expect("--width must be a number");
            }
            "--height" => {
                height = args
                    .next()
                    .expect("--height requires a number")
                    .parse()
                    .expect("--height must be a number");
            }
            other => panic!("unknown argument: {other}"),
        }
    }
    let snapshot = snapshot_path.is_some();

    let _ = fonts();
    set_theme(app_theme());
    let state = boot(snapshot, shelf);
    if let Some(index) = tab {
        state.switch_tab(index);
    }
    if shortcuts {
        state.shortcuts.set(true);
    }
    if outline {
        state.outline_open.set(true);
    }
    if focus_outline {
        state.outline_keyboard.set(true);
    }
    if focus_tabs {
        state.switch_tab(1);
        state.tab_focus.set(true);
    }
    if empty {
        state.summaries.set(Vec::new());
        state.tabs.set(Vec::new());
        state.active.set(0);
        state.source.set(Source::Empty);
    }
    if let Some(title) = page
        && let Some(summary) = state
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.title == title)
    {
        state.open_summary(&summary);
    }
    if search {
        state.open_palette(PaletteMode::Search);
        if let Some(query) = query_text {
            state.query.set(query);
            state.refresh_results();
        }
    }
    if edit {
        state.open_editor();
    }
    if let Some(mode) = inspector {
        state.inspector.set(mode);
        state.inspector_visible.set(true);
    }

    if let Some(out) = snapshot_path {
        anti_webui::app::headless::render_png(out, width, height, 1.0, move || layout(&state))
            .unwrap();
        return;
    }

    App::new()
        .title("Harmion Wiki")
        .size(width as i32, height as i32)
        .run(move || layout(&state))
        .unwrap();
}
