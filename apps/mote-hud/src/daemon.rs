use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) fn socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MOTE_HUD_SOCKET") {
        return PathBuf::from(path);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("mote-hud.sock")
}

/// The longest request the daemon reads. Commands are a word plus, at most, one
/// 64-byte capture ID, so anything longer is not a command.
pub(super) const MAX_REQUEST_BYTES: u64 = 4 * 1024;
/// A client writes its command at once. Waiting longer only lets a connection
/// that will never send a newline hold a handler.
const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a caller waits for the daemon's answer to `ping`.
const PING_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether a process behind the socket is answering, not merely accepting
/// connections. A daemon whose IPC is wedged still accepts, and a command sent
/// there would be lost, so liveness is the `pong`, not the connect.
fn reachable(path: &std::path::Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(PING_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PING_TIMEOUT));
    if stream.write_all(b"ping\n").is_err() {
        return false;
    }
    let mut response = String::new();
    BufReader::new(&mut stream)
        .read_line(&mut response)
        .is_ok_and(|read| read > 0 && response.trim() == "pong")
}

pub(super) fn connect_or_start() -> bool {
    let path = socket_path();
    if reachable(&path) {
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
        if reachable(&path) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("mote-hud: the daemon did not start");
    false
}

pub(super) fn send(command: &str) -> bool {
    let path = socket_path();
    match UnixStream::connect(&path) {
        Ok(mut stream) => {
            let sent =
                stream.write_all(command.as_bytes()).is_ok() && stream.write_all(b"\n").is_ok();
            if !sent {
                eprintln!("mote-hud: cannot send `{command}` to the daemon");
            }
            sent
        }
        Err(error) => {
            eprintln!("mote-hud: cannot reach the daemon: {error}");
            false
        }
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
        let dispatch = move |message: Message| sender.send(message);
        std::thread::spawn(move || serve(listener, dispatch));
    });
    // The layer surface is gone. Remove the endpoint so the next `mote-hud
    // toggle` starts a fresh daemon instead of finding this dead one.
    let _ = std::fs::remove_file(&path);
    if let Err(error) = result {
        eprintln!("mote-hud: {error}");
        std::process::exit(1);
    }
}

/// How many connections can be handled at once. The socket is private to the
/// user, so this only bounds a runaway client: past the limit a connection is
/// closed without being read, and the accept loop keeps serving.
pub(super) const MAX_CONNECTIONS: usize = 16;

/// Accepts connections forever, handing each one its own thread, up to
/// `MAX_CONNECTIONS` at a time. A single client that never sends a newline must
/// not stop the next `toggle` from arriving, so the accept loop never reads
/// from a connection itself.
pub(super) fn serve<S>(listener: UnixListener, dispatch: S)
where
    S: Fn(Message) + Clone + Send + 'static,
{
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < MAX_CONNECTIONS).then_some(active + 1)
            })
            .is_err()
        {
            // Over the limit: drop the connection without reading it. The
            // accept loop keeps running, and a handler that finishes releases
            // its slot.
            continue;
        }
        let guard = ConnectionGuard(active.clone());
        let dispatch = dispatch.clone();
        std::thread::spawn(move || {
            let _guard = guard;
            handle_connection(stream, &dispatch);
        });
    }
}

/// Releases one connection slot when its handler ends, a panic included.
struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Reads one bounded command from one connection. `ping` is answered here, on
/// this connection's thread, so liveness does not depend on the UI thread.
pub(super) fn handle_connection<S>(mut stream: UnixStream, dispatch: &S)
where
    S: Fn(Message),
{
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let mut line = String::new();
    // `take` stops at the limit, so a client that sends no newline cannot grow
    // the buffer past `MAX_REQUEST_BYTES`, nor hold the connection open.
    let read = BufReader::new((&stream).take(MAX_REQUEST_BYTES)).read_line(&mut line);
    // Only a line that ended in a newline is a complete command. A client that
    // sent part of one and stopped must not trigger it (AM-12).
    if !matches!(read, Ok(count) if count > 0 && line.ends_with('\n')) {
        return;
    }
    let command = line.trim();
    if command == "ping" {
        let _ = stream.write_all(b"pong\n");
        return;
    }
    let message = match command {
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
        dispatch(message);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    fn run_with(input: &[u8]) -> usize {
        let (server, mut client) = UnixStream::pair().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let handle = std::thread::spawn(move || {
            handle_connection(server, &|message| sink.lock().unwrap().push(message));
        });
        client.write_all(input).unwrap();
        drop(client);
        handle.join().unwrap();
        seen.lock().unwrap().len()
    }

    #[test]
    fn a_command_without_a_trailing_newline_is_not_dispatched() {
        assert_eq!(run_with(b"toggle"), 0);
    }

    #[test]
    fn a_complete_command_is_dispatched_once() {
        assert_eq!(run_with(b"toggle\n"), 1);
        assert_eq!(run_with(b"ping\n"), 0, "ping is answered without dispatch");
    }
}
