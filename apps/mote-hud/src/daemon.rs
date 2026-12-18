use super::*;

pub(super) fn socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MOTE_HUD_SOCKET") {
        return PathBuf::from(path);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("mote-hud.sock")
}

pub(super) fn connect_or_start() -> bool {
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

pub(super) fn send(command: &str) {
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
pub(super) enum Message {
    Toggle,
    Open,
    OpenCapture(String),
    Capture,
    Close,
    Quit,
}

/// Content IDs are 32-byte hex strings on the wire; anything else is not a
/// capture to open.
pub(super) fn is_hex_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Daemon and surface
// ---------------------------------------------------------------------------

pub(super) fn daemon() {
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
