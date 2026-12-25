mod app;
mod render;
mod state;
mod terminal;
mod util;

use crate::{Cli, Result};
use app::App;
use std::{io::IsTerminal as _, path::Path};
use terminal::{ScreenTerminal, read_key};

pub(crate) async fn run(cli: &Cli, directory: Option<&Path>) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("harmion tui は端末 (TTY) 上で実行してください".into());
    }
    let mut app = App::new(cli, directory).await?;
    let mut terminal = ScreenTerminal::enter()?;
    app.load().await;
    loop {
        terminal.draw(&mut app.state)?;
        let Some(key) = read_key()? else {
            continue;
        };
        if !app.handle_key(key, &mut terminal).await? {
            break;
        }
    }
    Ok(())
}
