use crate::tui::render;
use crate::tui::state::{Key, UiState};
use crossterm::{
    ExecutableCommand as _,
    cursor::{Hide, Show},
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    style::ResetColor,
    terminal::{
        Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
        enable_raw_mode,
    },
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, Write as _},
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
};

static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK: Once = Once::new();

/// Restore raw mode, the cursor and the alternate screen. This is idempotent
/// and safe to call from both the panic hook and `Drop`.
fn restore_terminal_state() {
    if !TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = stdout.execute(LeaveAlternateScreen);
    let _ = stdout.execute(Show);
    let _ = stdout.execute(ResetColor);
    let _ = stdout.flush();
}

fn enter_terminal_state() -> io::Result<()> {
    enable_raw_mode()?;
    TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
    let mut stdout = io::stdout();
    let result = (|| -> io::Result<()> {
        stdout.execute(EnterAlternateScreen)?;
        stdout.execute(Hide)?;
        stdout.execute(Clear(ClearType::All))?;
        stdout.flush()
    })();
    if let Err(error) = result {
        restore_terminal_state();
        return Err(error);
    }
    Ok(())
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal_state();
            previous(info);
        }));
    });
}

pub(crate) struct ScreenTerminal {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}

impl ScreenTerminal {
    pub(crate) fn enter() -> crate::Result<Self> {
        install_panic_hook();
        enter_terminal_state()?;
        let terminal = match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => terminal,
            Err(error) => {
                restore_terminal_state();
                return Err(error.into());
            }
        };
        Ok(Self { terminal })
    }

    pub(crate) fn size(&self) -> crate::Result<(u16, u16)> {
        let size = self.terminal.size()?;
        Ok((size.width, size.height))
    }

    pub(crate) fn draw(&mut self, state: &mut UiState) -> crate::Result<()> {
        self.terminal.draw(|frame| render::draw(frame, state))?;
        Ok(())
    }

    /// Leave raw mode and the alternate screen while an external `$EDITOR`
    /// owns the terminal.
    pub(crate) fn suspend(&mut self) -> crate::Result<()> {
        restore_terminal_state();
        Ok(())
    }

    pub(crate) fn resume(&mut self) -> crate::Result<()> {
        enter_terminal_state()?;
        if let Err(error) = self.terminal.clear() {
            restore_terminal_state();
            return Err(error.into());
        }
        Ok(())
    }
}

impl Drop for ScreenTerminal {
    fn drop(&mut self) {
        restore_terminal_state();
    }
}

fn key_from_event(key: KeyEvent) -> Option<Key> {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
            .then_some(Key::CtrlC);
    }
    match key.code {
        KeyCode::Char(ch) => Some(Key::Char(ch)),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::Tab => {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                Some(Key::BackTab)
            } else {
                Some(Key::Tab)
            }
        }
        KeyCode::BackTab => Some(Key::BackTab),
        KeyCode::Up => Some(Key::Up),
        KeyCode::Down => Some(Key::Down),
        KeyCode::PageUp => Some(Key::PageUp),
        KeyCode::PageDown => Some(Key::PageDown),
        KeyCode::Home => Some(Key::Home),
        KeyCode::End => Some(Key::End),
        KeyCode::Esc => Some(Key::Escape),
        _ => None,
    }
}

/// Read the next key press. Resize (and other non-key) events return `None`
/// so the event loop redraws at the new size.
pub(crate) fn read_key() -> crate::Result<Option<Key>> {
    loop {
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if let Some(key) = key_from_event(key) {
                    return Ok(Some(key));
                }
            }
            Event::Resize(_, _) => return Ok(None),
            _ => {}
        }
    }
}
