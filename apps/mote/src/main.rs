mod cli;
mod commands;
mod connect;
mod presentation;
#[cfg(test)]
mod tests;
pub(crate) use commands::*;
pub(crate) use connect::*;
pub(crate) use presentation::*;

use clap::Parser;
use cli::{AuthCommand, Cli, Command, ConnectArgs, ListArgs, QArgs, SearchArgs, ShowArgs};
use harmion_client::{
    Client, protocol,
    protocol::{
        Command as SaveCommand, EditToken, MAX_EDIT_TOKEN_BYTES, RequestId, SaveRequest,
        domain::ContentId, search::SearchField, unhex, unhex_bytes,
    },
    random_id,
};
use mote::auth::{self, Credentials};
use mote::spool::{PendingCapture, Spool};
use mote::{Error, MAX_CAPTURE_BYTES, Result, now_micros};
use mote_core::{Capture, Filter, Sort};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use time::{OffsetDateTime, UtcOffset, macros::format_description};

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => {}
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe => {}
        Err(error) => {
            eprintln!("mote: {}", render_error(&error));
            std::process::exit(exit_code(&error));
        }
    }
}

fn render_error(error: &Error) -> String {
    match error {
        Error::Client(harmion_client::Error::Api(api)) if api.status == 401 => {
            "authentication failed; refresh the Mote token or run `mote connect`".into()
        }
        Error::Client(harmion_client::Error::Api(api)) if api.status == 403 => {
            "permission denied for this capture operation".into()
        }
        Error::Client(harmion_client::Error::Api(api)) if api.status == 404 => {
            "capture not found".into()
        }
        Error::Client(harmion_client::Error::Api(api)) if api.status == 410 => {
            "query or edit token expired; retry the command".into()
        }
        Error::Client(harmion_client::Error::Api(api)) if api.status == 413 => {
            "capture is too large for the node".into()
        }
        Error::Client(harmion_client::Error::Api(api)) => {
            format!("node returned HTTP {}", api.status)
        }
        Error::Client(harmion_client::Error::Transport) => {
            "cannot reach the node; is harmiond running?".into()
        }
        Error::Client(harmion_client::Error::Unreachable) => {
            "cannot reach the node token endpoint; check harmiond".into()
        }
        Error::Client(harmion_client::Error::ResponseLost) => {
            "the node token response was lost; reconnect the app".into()
        }
        Error::Client(harmion_client::Error::ReauthenticationRequired) => {
            "the saved connection requires re-authentication; run `mote connect`".into()
        }
        Error::Client(harmion_client::Error::CredentialReplaced) => {
            "the saved connection was replaced; run `mote connect`".into()
        }
        Error::Client(harmion_client::Error::Timeout) => "the node did not answer in time".into(),
        Error::Client(harmion_client::Error::InvalidDiscovery) => {
            "node directory has an invalid connection.json".into()
        }
        Error::Client(harmion_client::Error::InvalidRequest) => {
            "the node rejected the request; check the token and IDs".into()
        }
        Error::Client(harmion_client::Error::InvalidResponse) => {
            "the node returned an invalid response".into()
        }
        Error::Client(harmion_client::Error::Io(error)) => error.to_string(),
        Error::Client(harmion_client::Error::OAuth(code)) => {
            format!("token refresh was rejected ({code})")
        }
        Error::Client(harmion_client::Error::ProviderAttachRejected { code }) => {
            format!("provider rejected the attach ({code})")
        }
        Error::Client(harmion_client::Error::Signer(error)) => error.clone(),
        Error::Interrupted => "interrupted".into(),
        _ => error.to_string(),
    }
}

fn exit_code(error: &Error) -> i32 {
    match error {
        Error::Client(harmion_client::Error::Api(api)) if matches!(api.status, 401 | 403) => 5,
        Error::Client(harmion_client::Error::Api(api)) if api.status == 404 => 3,
        Error::Client(harmion_client::Error::Api(api)) if api.status == 409 => 7,
        Error::Client(harmion_client::Error::Transport | harmion_client::Error::Timeout) => 6,
        Error::Interrupted => 130,
        _ => 1,
    }
}

async fn run(cli: Cli) -> Result<()> {
    let tsv = match &cli.command {
        Command::List(args) => args.tsv,
        Command::Search(args) => args.tsv,
        Command::Show(args) => args.tsv,
        _ => false,
    };
    if tsv && cli.json {
        return Err(Error::Message(
            "--tsv cannot be combined with --json".into(),
        ));
    }
    let output = Output {
        json: cli.json,
        tsv,
        color: !cli.no_color
            && io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none(),
    };
    let clock = Clock::new();
    if matches!(&cli.command, Command::Pending) {
        return pending_cmd(output, &clock);
    }
    if let Command::Forget { id } = &cli.command {
        return forget_cmd(id, output);
    }
    let command = cli.command;
    if let Command::Connect(args) = command {
        return connect_cmd(args, cli.node, output).await;
    }
    if let Command::Auth { command } = command {
        return auth_cmd(command, cli.node, output).await;
    }
    // Capture must spool before touching the node or credentials, so a down
    // daemon or an auth error cannot lose the body.
    if let Command::Q(args) = command {
        return capture(args, cli.node, cli.token_file, output).await;
    }
    let client = open_client(cli.node, cli.token_file).await?;
    match command {
        Command::List(args) => list(&client, args, output, &clock).await,
        Command::Search(args) => search(&client, args, output, &clock).await,
        Command::Show(args) => show(&client, args, output, &clock).await,
        Command::Archive { ids } => mutate(&client, ids, Mutation::Archive, output).await,
        Command::Unarchive { ids } => mutate(&client, ids, Mutation::Unarchive, output).await,
        Command::Pin { ids } => mutate(&client, ids, Mutation::Pin, output).await,
        Command::Unpin { ids } => mutate(&client, ids, Mutation::Unpin, output).await,
        Command::Retry { id } => retry(&client, id, output).await,
        Command::Q(_) => unreachable!("capture is handled before client construction"),
        Command::Pending => unreachable!("pending is handled before auth"),
        Command::Forget { .. } => unreachable!("forget is handled before auth"),
        Command::Connect(_) => unreachable!("connect is handled before client construction"),
        Command::Auth { .. } => unreachable!("auth is handled before client construction"),
    }
}

#[derive(Clone, Copy)]
struct Output {
    json: bool,
    tsv: bool,
    color: bool,
}

struct Clock {
    offset: UtcOffset,
}

impl Clock {
    fn new() -> Self {
        let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
        Self { offset }
    }

    fn format(&self, micros: Option<i64>) -> String {
        const FORMAT: &[time::format_description::FormatItem<'static>] =
            format_description!("[year]-[month]-[day] [hour]:[minute]");
        let Some(micros) = micros else {
            return "-".into();
        };
        let seconds = micros.div_euclid(1_000_000);
        OffsetDateTime::from_unix_timestamp(seconds)
            .ok()
            .map(|time| time.to_offset(self.offset))
            .and_then(|time| time.format(FORMAT).ok())
            .unwrap_or_else(|| micros.to_string())
    }
}
