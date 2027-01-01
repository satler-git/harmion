//! Mote desktop HUD. P0 spike: a layer surface, keyboard focus, IME and a resident
//! process that is summoned through a Unix socket.

mod actions;
mod chrome;
mod daemon;
mod detail;
mod dialogs;
mod fixtures;
mod layout;
mod link_preview;
mod list;
mod menu;
mod notifications;
mod panel;
mod persistence;
mod photos;
mod process;
mod rows;
mod session;
mod snapshot;
mod state;
mod status;
#[cfg(test)]
mod tests;
mod ui;
mod wiki_copy;
mod wiki_picker;

pub(crate) use actions::*;
use anti_webui::core::geometry::RectI;
use anti_webui::core::text::{ShapeStyle, TextLayout, shape_glyphs, with_text};
use anti_webui::prelude::*;
use anti_webui::shell::{Shell, prelude::*};
use anti_webui_symbols_outlined as icons;
pub(crate) use chrome::*;
pub(crate) use daemon::*;
pub(crate) use detail::*;
pub(crate) use dialogs::*;
pub(crate) use fixtures::*;
pub(crate) use layout::*;
pub(crate) use link_preview::*;
pub(crate) use list::*;
pub(crate) use menu::*;
use mote::now_micros;
use mote::spool::{PendingCapture, Spool};
use mote_core::Capture;
pub(crate) use panel::*;
pub(crate) use persistence::*;
pub(crate) use process::*;
pub(crate) use rows::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use session::{Model, Session, Status};
pub(crate) use snapshot::*;
pub(crate) use state::*;
pub(crate) use status::*;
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
use std::sync::Arc;
use std::time::{Duration, Instant};
use time::{OffsetDateTime, UtcOffset, Weekday};
pub(crate) use ui::*;

// ---------------------------------------------------------------------------
// Design tokens (OpenPencil "mote-desktop", v2 Quick Panel)
// ---------------------------------------------------------------------------

const PANEL_W: f32 = 640.0;
const PANEL_H: f32 = 680.0;
const HEADER_H: f32 = 64.0;
const ACTION_BAR_H: f32 = 48.0;
const LIST_H: f32 = PANEL_H - HEADER_H - ACTION_BAR_H;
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
const SELECTED: u32 = 0x2a2338;
const BORDER: u32 = 0x2a2436;
const TEXT: u32 = 0xfaf6ff;
const TEXT_SECONDARY: u32 = 0xc9bedb;
const TEXT_MUTED: u32 = 0x8f84a1;
const ACCENT: u32 = 0xd9c0ff;
const ON_ACCENT: u32 = 0x241a33;
const WARNING: u32 = 0xffcf70;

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

fn main() {
    harmion_logging::init("mote_hud=warn");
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
                if !send(&format!("open {id}")) {
                    std::process::exit(1);
                }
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
    if !send(command) {
        std::process::exit(1);
    }
}
