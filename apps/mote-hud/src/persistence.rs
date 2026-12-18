use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct CursorFile {
    pub(super) version: u8,
    pub(super) id: String,
    pub(super) used_at_micros: i64,
}

pub(super) fn state_path(file: &str) -> Result<PathBuf, String> {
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

pub(super) fn cursor_state_path() -> Result<PathBuf, String> {
    state_path(CURSOR_FILE)
}

/// Writes through a unique temporary file so a crash never leaves half a
/// document and concurrent writers cannot share a temporary path.
pub(super) fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let Some(name) = path.file_name() else {
        return false;
    };
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = path.with_file_name(temp_name);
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
        let Ok(mut file) = options.write(true).create_new(true).open(&temporary) else {
            return false;
        };
        if file.write_all(bytes).is_err() {
            drop(file);
            let _ = std::fs::remove_file(&temporary);
            return false;
        }
    }
    if std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return false;
    }
    true
}

pub(super) fn load_last_cursor() -> Option<LastCursor> {
    let path = cursor_state_path().ok()?;
    let bytes = std::fs::read(&path).ok()?;
    let cursor = serde_json::from_slice::<CursorFile>(&bytes).ok()?;
    (cursor.version == CURSOR_VERSION && cursor.used_at_micros > 0 && is_hex_id(&cursor.id))
        .then_some(LastCursor {
            id: cursor.id,
            used_at_micros: cursor.used_at_micros,
        })
}

pub(super) fn save_last_cursor(cursor: Option<&LastCursor>) {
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
    let _ = write_private_file(&path, &bytes);
}

pub(super) fn cursor_is_fresh(cursor: &LastCursor, now: i64) -> bool {
    now.saturating_sub(cursor.used_at_micros) <= CURSOR_RESTORE_MICROS
}

/// Opens the list at the remembered capture while it is fresh. A cursor that
/// is old is dropped here so the list opens at the newest row instead.
pub(super) fn restore_cursor(ui: UiState) {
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
pub(super) fn remember_cursor(ui: UiState, id: &str) {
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
pub(super) struct DraftFile {
    pub(super) version: u8,
    #[serde(default)]
    pub(super) capture: String,
    #[serde(default)]
    pub(super) replies: Vec<ReplyDraft>,
    #[serde(default)]
    pub(super) resume: Option<DraftResume>,
}

impl DraftStore {
    /// Reads the unfinished text once per daemon. The file belongs to this
    /// user and holds no credential, so a corrupt or older file is simply
    /// ignored.
    pub(super) fn load(persist: bool) -> Self {
        Self {
            drafts: signal(load_drafts()),
            persist,
        }
    }
}

pub(super) fn load_drafts() -> Drafts {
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

pub(super) fn save_drafts(drafts: &Drafts) {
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
    let _ = write_private_file(&path, &bytes);
}

/// Close the HUD the same way the `quit` command does when a session manager
/// asks the daemon to stop with SIGINT or SIGTERM.
pub(super) fn spawn_signal_quit() {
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
