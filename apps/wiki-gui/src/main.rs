//! Harmion Wiki GUI.
//!
//! The Folio shell is the default: a reworked reading workspace with tabs,
//! per-Content buffers, in-place editing, and an 800px central column. The
//! editor proof starts with `--line-look-proof`. External Neovim / Neovide
//! integration lives in [`neovide`].
//!
//! Data goes through [`source::WikiSource`], which reads the local JSON-RPC server over
//! `WIKI_SOCKET` and falls back to the cached snapshot or built-in fixtures.

mod editor_proof;
mod fixtures;
mod folio;
mod folio_cards;
mod folio_theme;
mod highlight;
mod icons;
// The manager is retained for the external-editor path and is wired to the
// command palette in the following change.
#[allow(dead_code)]
mod neovide;
mod source;
mod syntax;
mod ui;

use anti_webui::prelude::*;
use serde_json::Value;
use source::*;
use ui::{icon, mono_text, ui_text};

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

const WINDOW_WIDTH: u32 = 1600;
const WINDOW_HEIGHT: u32 = 1000;

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/fonts.rs"));
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

fn fonts() -> &'static (String, String) {
    static FONTS: OnceLock<(String, String)> = OnceLock::new();
    FONTS.get_or_init(|| {
        // The design language is IBM Plex Sans JP for body/UI and Monaspace Argon for code
        // (D-59). The fonts are installed with the Nix devShell, and the bundled font wins
        // when set.
        let sans = "IBM Plex Sans JP".to_owned();
        let mut mono = "Monaspace Argon".to_owned();
        if !bundled::SANS.is_empty() {
            match register_font_as(bundled::SANS, "IBM Plex Sans JP") {
                Ok(_) => {}
                Err(error) => eprintln!("wiki-gui: sans font failed: {error}"),
            }
        }
        if !bundled::SANS_SEMIBOLD.is_empty()
            && let Err(error) = register_font_as(bundled::SANS_SEMIBOLD, "IBM Plex Sans JP")
        {
            eprintln!("wiki-gui: sans semibold font failed: {error}");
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

fn main() {
    let mut args = std::env::args().skip(1);
    let mut snapshot_path = None;
    let mut page = None;
    let mut width = WINDOW_WIDTH;
    let mut height = WINDOW_HEIGHT;
    let mut line_look_proof = false;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--snapshot" => snapshot_path = Some(args.next().expect("--snapshot requires a path")),
            "--page" => page = Some(args.next().expect("--page requires a title")),
            // Accepted for older scripts; the Folio shell has been the default
            // since 2026-12-24 and the flag has no effect.
            "--folio-shell" => {}
            "--line-look-proof" => line_look_proof = true,
            "--licenses" => {
                print!(
                    "{}",
                    include_str!("../../../licenses/wiki-gui/THIRD-PARTY-NOTICES.txt")
                );
                return;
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
    set_theme(folio_theme::theme());
    if line_look_proof {
        let proof = editor_proof::Proof::new();
        if let Some(out) = snapshot_path {
            let snapshot_proof = proof.clone();
            anti_webui::app::headless::render_png(out, width, height, 1.0, move || {
                editor_proof::proof_layout(snapshot_proof)
            })
            .unwrap();
            return;
        }
        App::new()
            .title("Folio Editor Proof")
            .size(width as i32, height as i32)
            .run(move || editor_proof::proof_layout(proof))
            .unwrap();
        return;
    }
    let source: Rc<dyn WikiSource> = Rc::new(LocalSource::connect(snapshot));
    let state = folio::FolioState::new(source, snapshot);
    if let Some(title) = page {
        state.open_title(&title);
    }
    if let Some(out) = snapshot_path {
        anti_webui::app::headless::render_png(out, width, height, 1.0, move || {
            folio::layout(&state)
        })
        .unwrap();
        return;
    }
    App::new()
        .title("Folio")
        .size(width as i32, height as i32)
        .run(move || folio::layout(&state))
        .unwrap();
}
