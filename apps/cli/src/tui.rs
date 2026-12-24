//! Interactive terminal management UI over the same UDS/SSH management
//! channel and owner authority as the CLI. Every write goes through the
//! management protocol, never the App API or a management credential.
use crate::{Cli, ManagementClient, OwnerCli, Result, SshSigner, read_owner_only_file};
use harmion_client::{
    OwnerSigner,
    protocol::{
        self, Command, ConflictView, ReadView, RequestId, SaveRequest,
        connect::ConnectionApproval,
        domain::{Change, ContentId, Field, Value},
        hex,
        query::{Condition, QueryCursor},
    },
};
use rustix::termios::{
    OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcgetwinsize, tcsetattr,
};
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    io::{IsTerminal as _, Read as _, Write as _},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

static EDIT_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Approvals,
    Nodes,
    Apps,
    Owner,
    Export,
    Content,
}
impl Screen {
    const ALL: [Screen; 6] = [
        Screen::Approvals,
        Screen::Nodes,
        Screen::Apps,
        Screen::Owner,
        Screen::Export,
        Screen::Content,
    ];
    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
    fn key(self) -> &'static str {
        match self {
            Self::Approvals => "1 承認",
            Self::Nodes => "2 ノード",
            Self::Apps => "3 アプリ",
            Self::Owner => "4 所有者",
            Self::Export => "5 Export",
            Self::Content => "6 Content",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Approvals => "承認受信箱",
            Self::Nodes => "ノードとピア",
            Self::Apps => "アプリとProvider",
            Self::Owner => "所有者",
            Self::Export => "Export",
            Self::Content => "Content",
        }
    }
    fn help(self) -> &'static str {
        match self {
            Self::Approvals => "Enter 承認/拒否  j/k 移動  Tab 切替  q 終了",
            Self::Nodes => "Enter 保留証明を確定/却下  r 退役  j/k 移動  q 終了",
            Self::Apps => "Enter グラントを編集  j/k 移動  Tab 切替  q 終了",
            Self::Owner => "k 鍵追加  d 失効  e enforce 切替  r 回復コード再発行  c 回復  q 終了",
            Self::Export => "Enter Export先を入力  q 終了",
            Self::Content => "Enter 表示  e 編集  c 競合解決  n 次ページ  r 更新  j/k 移動  q 終了",
        }
    }
    fn parse(name: &str) -> Option<Screen> {
        match name.to_ascii_lowercase().as_str() {
            "approvals" | "approval" | "1" => Some(Self::Approvals),
            "nodes" | "node" | "peers" | "2" => Some(Self::Nodes),
            "apps" | "app" | "providers" | "3" => Some(Self::Apps),
            "owner" | "4" => Some(Self::Owner),
            "export" | "5" => Some(Self::Export),
            "content" | "contents" | "6" => Some(Self::Content),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum RowAction {
    Connection {
        connection_id: String,
        name: String,
        status: String,
    },
    Provider {
        provider_id: String,
        name: String,
        status: String,
    },
    Member {
        node_id: String,
        state: String,
    },
    PendingRetirement {
        certificate_id: String,
        target: String,
        issuer: String,
    },
    App {
        app_id: String,
        app: Json,
    },
    Credential {
        credential_id: String,
        label: String,
    },
    Content {
        content: ContentId,
    },
}

struct Row {
    title: String,
    subtitle: String,
    action: RowAction,
}

enum TextPurpose {
    EnrollKey,
    RecoverCode,
    RecoverKey { code_path: String },
    ExportPath,
}

enum Pending {
    ConnectDecide { connection_id: String, allow: bool },
    ApproveProvider { provider_id: String },
    RetireNode { node_id: String },
    ResolveRetirement { id: String, confirm: bool },
    ChangeGrants { body: Vec<u8> },
    ToggleEnforce { enforce: bool },
    EnrollOwner { key_path: String },
    RevokeOwner { credential_id: String },
    RotateRecovery,
    RecoverOwner { code_path: String, key_path: String },
    Export { path: String },
    SaveRequest { request: SaveRequest },
}

#[allow(clippy::large_enum_variant)]
enum Mode {
    Normal,
    Text {
        title: String,
        buffer: String,
        purpose: TextPurpose,
    },
    Confirm {
        title: String,
        summary: String,
        yes_label: &'static str,
        no_label: Option<&'static str>,
        yes: Pending,
        no: Option<Pending>,
    },
}

struct App {
    cli_label: String,
    management: ManagementClient,
    owner: OwnerCli,
    screen: Screen,
    rows: Vec<Row>,
    selected: usize,
    detail: String,
    mode: Mode,
    message: String,
    error: Option<String>,
    owner_status: Json,
    export_result: String,
    content_views: Vec<ReadView>,
    content_next: Option<QueryCursor>,
}

enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Up,
    Down,
    Escape,
    CtrlC,
}

struct Terminal {
    original: Termios,
    raw: Termios,
}

impl Terminal {
    fn enter() -> Result<Self> {
        let original = tcgetattr(std::io::stdin())?;
        let mut raw = original.clone();
        raw.make_raw();
        raw.special_codes[SpecialCodeIndex::VMIN] = 0;
        raw.special_codes[SpecialCodeIndex::VTIME] = 1;
        tcsetattr(std::io::stdin(), OptionalActions::Now, &raw)?;
        let mut out = std::io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        out.flush()?;
        Ok(Self { original, raw })
    }
    fn suspend(&mut self) -> Result<()> {
        tcsetattr(std::io::stdin(), OptionalActions::Now, &self.original)?;
        let mut out = std::io::stdout();
        out.write_all(b"\x1b[?25h\x1b[?1049l")?;
        out.flush()?;
        Ok(())
    }
    fn resume(&mut self) -> Result<()> {
        let mut out = std::io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        out.flush()?;
        tcsetattr(std::io::stdin(), OptionalActions::Now, &self.raw)?;
        Ok(())
    }
    fn size(&self) -> (usize, usize) {
        match tcgetwinsize(std::io::stdin()) {
            Ok(size) if size.ws_col > 0 && size.ws_row > 0 => {
                (size.ws_row as usize, size.ws_col as usize)
            }
            _ => (24, 80),
        }
    }
    fn draw(&mut self, lines: &[String]) -> Result<()> {
        let (rows, cols) = self.size();
        let mut out = String::from("\x1b[H");
        for (index, line) in lines.iter().take(rows).enumerate() {
            out.push_str("\x1b[2K");
            out.push_str(&fit(line, cols.saturating_sub(1)));
            if index + 1 < rows {
                out.push_str("\r\n");
            }
        }
        let mut stdout = std::io::stdout();
        stdout.write_all(out.as_bytes())?;
        stdout.flush()?;
        Ok(())
    }
    fn restore(&mut self) {
        let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, &self.original);
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.restore();
    }
}

fn fit(text: &str, cols: usize) -> String {
    let single = text.replace('\n', " / ").replace('\t', " ");
    if cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    for (count, ch) in single.chars().enumerate() {
        if count >= cols {
            break;
        }
        out.push(ch);
    }
    if single.chars().count() > cols && cols > 1 {
        out.pop();
        out.push('…');
    }
    out
}

fn wrap(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(8);
    let mut lines = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut count = 0;
        for ch in raw.chars() {
            if count >= cols {
                lines.push(std::mem::take(&mut current));
                count = 0;
            }
            current.push(ch);
            count += 1;
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn read_byte() -> Result<Option<u8>> {
    let mut byte = [0u8; 1];
    loop {
        match std::io::stdin().read(&mut byte) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(byte[0])),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

fn read_key() -> Result<Option<Key>> {
    let Some(byte) = read_byte()? else {
        return Ok(None);
    };
    let key = match byte {
        0x03 => Key::CtrlC,
        b'\r' | b'\n' => Key::Enter,
        0x7f | 0x08 => Key::Backspace,
        b'\t' => Key::Tab,
        0x1b => match read_byte()? {
            Some(b'[') => match read_byte()? {
                Some(b'A') => Key::Up,
                Some(b'B') => Key::Down,
                Some(other) => {
                    let _ = other;
                    Key::Escape
                }
                None => Key::Escape,
            },
            _ => Key::Escape,
        },
        0x20..=0x7e => Key::Char(byte as char),
        _ if byte >= 0x80 => {
            let len = if byte & 0xe0 == 0xc0 {
                2
            } else if byte & 0xf0 == 0xe0 {
                3
            } else {
                4
            };
            let mut bytes = vec![byte];
            for _ in 1..len {
                if let Some(next) = read_byte()? {
                    bytes.push(next);
                }
            }
            String::from_utf8(bytes)
                .ok()
                .and_then(|s| s.chars().next())
                .map(Key::Char)
                .unwrap_or(Key::Escape)
        }
        _ => Key::Escape,
    };
    Ok(Some(key))
}

struct TempFile(std::path::PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp_file_path() -> Result<std::path::PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("harmion-tui");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!(
        "edit-{}-{}.txt",
        std::process::id(),
        EDIT_SEQ.fetch_add(1, Ordering::Relaxed)
    )))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, bytes)?;
    Ok(())
}

impl App {
    async fn new(cli: &Cli, directory: Option<&Path>) -> Result<Self> {
        let management = match &cli.ssh {
            Some(host) => ManagementClient::ssh(
                host.clone(),
                cli.node.clone().unwrap_or_else(|| "main".to_owned()),
            ),
            None => {
                ManagementClient::from_directory(directory.ok_or("node directory is unavailable")?)?
            }
        };
        let owner = OwnerCli::new(&management, cli.owner_key.as_deref()).await?;
        let initial_screen = match &cli.command {
            crate::cli::Command::Tui { screen } => screen
                .as_deref()
                .and_then(Screen::parse)
                .unwrap_or(Screen::Approvals),
            _ => Screen::Approvals,
        };
        let cli_label = cli
            .ssh
            .as_ref()
            .map(|host| {
                format!(
                    "ssh {host}:{}",
                    cli.node.clone().unwrap_or_else(|| "main".into())
                )
            })
            .unwrap_or_else(|| "local".to_owned());
        Ok(Self {
            cli_label,
            management,
            owner,
            screen: initial_screen,
            rows: Vec::new(),
            selected: 0,
            detail: String::new(),
            mode: Mode::Normal,
            message: String::new(),
            error: None,
            owner_status: Json::Null,
            export_result: String::new(),
            content_views: Vec::new(),
            content_next: None,
        })
    }

    fn set_error(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
    }
    fn signer(&self) -> Result<SshSigner> {
        self.owner
            .signer
            .clone()
            .or_else(harmion_client::ssh_agent_signer)
            .ok_or_else(|| {
                "所有者署名鍵が見つかりません（--owner-key / HARMION_OWNER_SSH_KEY / ssh-agent）"
                    .into()
            })
    }
    async fn owner_call(
        &self,
        operation: &str,
        body: &[u8],
        target: Option<[u8; 32]>,
    ) -> Result<Json> {
        if self.owner.enforce && protocol::owner::requires_assertion(operation) {
            let signer = self.signer()?;
            Ok(self
                .management
                .call_owner(operation, body, target, None, &signer)
                .await?)
        } else {
            Ok(self.management.call(operation, body).await?)
        }
    }

    async fn load(&mut self) {
        self.error = None;
        self.rows.clear();
        self.detail.clear();
        match self.load_rows().await {
            Ok((rows, detail)) => {
                self.rows = rows;
                self.detail = detail;
                if self.selected >= self.rows.len() {
                    self.selected = self.rows.len().saturating_sub(1);
                }
            }
            Err(error) => {
                self.set_error(error);
                self.selected = 0;
            }
        }
    }

    async fn load_rows(&mut self) -> Result<(Vec<Row>, String)> {
        match self.screen {
            Screen::Approvals => {
                let connections = self.management.call("connect-list", &[]).await?;
                let providers = self.management.call("interpreter-list", &[]).await?;
                let mut rows = Vec::new();
                if let Some(list) = connections["connections"].as_array() {
                    for connection in list {
                        let status = connection["status"].as_str().unwrap_or("").to_owned();
                        let id = connection["connection_id"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned();
                        let name = connection["name"].as_str().unwrap_or("?").to_owned();
                        let providers = connection["provider_names"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Json::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .unwrap_or_default();
                        rows.push(Row {
                            title: format!("[接続] {}  {status}", name),
                            subtitle: format!(
                                "{}…  provider: {}",
                                id.chars().take(16).collect::<String>(),
                                if providers.is_empty() {
                                    "-".into()
                                } else {
                                    providers
                                }
                            ),
                            action: RowAction::Connection {
                                connection_id: id,
                                name,
                                status,
                            },
                        });
                    }
                }
                if let Some(list) = providers["providers"].as_array() {
                    for provider in list {
                        let status = provider["status"].as_str().unwrap_or("").to_owned();
                        if status != "pending" && status != "superseded" {
                            continue;
                        }
                        let id = provider["provider_id"].as_str().unwrap_or("").to_owned();
                        let name = provider["name"].as_str().unwrap_or("?").to_owned();
                        rows.push(Row {
                            title: format!("[Provider] {}  {status}", name),
                            subtitle: format!(
                                "{}…  承認待ち",
                                id.chars().take(16).collect::<String>()
                            ),
                            action: RowAction::Provider {
                                provider_id: id,
                                name,
                                status,
                            },
                        });
                    }
                }
                Ok((rows, "承認待ちの接続とProvider。Enter で操作。".into()))
            }
            Screen::Nodes => {
                let members = self.management.call("members", &[]).await?;
                let mut rows = Vec::new();
                if let Some(list) = members["members"].as_array() {
                    for member in list {
                        let node = member["node_id"].as_str().unwrap_or("").to_owned();
                        let state = member["state"].as_str().unwrap_or("").to_owned();
                        rows.push(Row {
                            title: format!(
                                "ノード {}…  [{state}]",
                                node.chars().take(16).collect::<String>()
                            ),
                            subtitle: node.clone(),
                            action: RowAction::Member {
                                node_id: node,
                                state,
                            },
                        });
                    }
                }
                if let Some(list) = members["pending_retirements"].as_array() {
                    for item in list {
                        let id = item["certificate_id"].as_str().unwrap_or("").to_owned();
                        let issuer = item["issuer"].as_str().unwrap_or("").to_owned();
                        let target = item["target"].as_str().unwrap_or("").to_owned();
                        rows.push(Row {
                            title: format!(
                                "[保留退役] 対象 {}…",
                                target.chars().take(16).collect::<String>()
                            ),
                            subtitle: format!(
                                "証明 {}… 発行者 {}…",
                                id.chars().take(12).collect::<String>(),
                                issuer.chars().take(12).collect::<String>()
                            ),
                            action: RowAction::PendingRetirement {
                                certificate_id: id,
                                target,
                                issuer,
                            },
                        });
                    }
                }
                Ok((
                    rows,
                    "j/k は選択。メンバーで r を押すと退役、保留退役で Enter すると確定/却下を選べます。".into(),
                ))
            }
            Screen::Apps => {
                let apps = self.management.call("apps", &[]).await?;
                let providers = self.management.call("interpreter-list", &[]).await?;
                let mut rows = Vec::new();
                if let Some(list) = apps["apps"].as_array() {
                    for app in list {
                        if app["internal"] == true {
                            continue;
                        }
                        let id = app["app_id"].as_str().unwrap_or("").to_owned();
                        let name = app["name"].as_str().unwrap_or("-");
                        let revoked = app["revoked"] == true;
                        rows.push(Row {
                            title: format!(
                                "アプリ {}  {}  {}",
                                id.chars().take(16).collect::<String>(),
                                name,
                                if revoked { "失効" } else { "有効" }
                            ),
                            subtitle: format!("grants: {}", app["grants"]),
                            action: RowAction::App {
                                app_id: id,
                                app: app.clone(),
                            },
                        });
                    }
                }
                if let Some(list) = providers["providers"].as_array() {
                    for provider in list {
                        let id = provider["provider_id"].as_str().unwrap_or("").to_owned();
                        let name = provider["name"].as_str().unwrap_or("?");
                        let status = provider["status"].as_str().unwrap_or("");
                        rows.push(Row {
                            title: format!("[Provider] {}  {status}", name),
                            subtitle: format!("{}…", id.chars().take(16).collect::<String>()),
                            action: RowAction::Provider {
                                provider_id: id,
                                name: name.to_owned(),
                                status: status.to_owned(),
                            },
                        });
                    }
                }
                Ok((
                    rows,
                    "アプリを選んで Enter すると grants JSON を $EDITOR で編集できます。".into(),
                ))
            }
            Screen::Owner => {
                let status = self.management.owner_status().await?;
                self.owner_status = status.clone();
                self.owner.enforce = status["enforce"] == true;
                let mut rows = Vec::new();
                if let Some(list) = status["credentials"].as_array() {
                    for credential in list {
                        let id = credential["id"].as_str().unwrap_or("").to_owned();
                        let label = credential["label"].as_str().unwrap_or("").to_owned();
                        let revoked = credential["revoked"] == true;
                        let last = credential["last_used_at"].as_str().unwrap_or("-");
                        rows.push(Row {
                            title: format!(
                                "{}の鍵 {}  {}  {}",
                                label,
                                id.chars().take(16).collect::<String>(),
                                credential["fingerprint"].as_str().unwrap_or(""),
                                if revoked { "失効" } else { "有効" }
                            ),
                            subtitle: format!("最終使用: {last}"),
                            action: RowAction::Credential {
                                credential_id: id,
                                label,
                            },
                        });
                    }
                }
                let audit = status["audit"]
                    .as_array()
                    .map(|entries| {
                        entries
                            .iter()
                            .rev()
                            .take(6)
                            .map(|entry| {
                                format!(
                                    "{} {} {} -> {}",
                                    entry["at"].as_str().unwrap_or(""),
                                    entry["actor"].as_str().unwrap_or(""),
                                    entry["operation"].as_str().unwrap_or(""),
                                    entry["result"].as_str().unwrap_or("")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let detail = format!(
                    "enforce: {}\n回復コード: {}\n監査チェーン: {}\n==== 最近の操作 ====\n{}",
                    if self.owner.enforce {
                        "有効"
                    } else {
                        "無効"
                    },
                    if status["recovery_configured"] == true {
                        "設定済み"
                    } else {
                        "未設定"
                    },
                    if status["audit_valid"] == true {
                        "正常"
                    } else {
                        "破損"
                    },
                    if audit.is_empty() { "なし" } else { &audit }
                );
                Ok((rows, detail))
            }
            Screen::Export => Ok((
                Vec::new(),
                format!(
                    "Enter で Export 先ディレクトリを入力します。\n{}\nExport は新しい owner-only ディレクトリへ全データを書き出します。\n{}",
                    if self.owner.enforce {
                        "所有者署名（R2）が必要です。"
                    } else {
                        "enforce 無効のため署名は不要です。"
                    },
                    self.export_result
                ),
            )),
            Screen::Content => {
                let page = self.management.query(Condition::And(vec![]), 32).await?;
                let views = decode_page(&page)?;
                self.content_next = next_cursor(&page)?;
                self.content_views = views.iter().map(|(_, view)| view.clone()).collect();
                let rows = views
                    .into_iter()
                    .map(|(id, view)| {
                        let preview = view
                            .content
                            .body
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(48)
                            .collect::<String>();
                        Row {
                            title: format!(
                                "{}  {}",
                                hex(&id.0).chars().take(16).collect::<String>(),
                                preview
                            ),
                            subtitle: format!(
                                "リビジョン {}  {}",
                                view.updated_at,
                                if view.conflicts.is_empty() && !view.deletion_conflict {
                                    "競合なし"
                                } else {
                                    "競合あり"
                                }
                            ),
                            action: RowAction::Content { content: id },
                        }
                    })
                    .collect();
                Ok((
                    rows,
                    "Enter で本文表示、e で $EDITOR 編集、c で body 競合を解決、n で次ページ。"
                        .into(),
                ))
            }
        }
    }

    async fn load_content_next(&mut self) -> Result<()> {
        let Some(cursor) = self.content_next else {
            self.message = "次のページはありません".into();
            return Ok(());
        };
        let page = self.management.query_next(cursor, 32).await?;
        let views = decode_page(&page)?;
        self.content_next = next_cursor(&page)?;
        let start = self.rows.len();
        for (id, view) in views {
            let preview = view
                .content
                .body
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(48)
                .collect::<String>();
            self.content_views.push(view);
            self.rows.push(Row {
                title: format!(
                    "{}  {}",
                    hex(&id.0).chars().take(16).collect::<String>(),
                    preview
                ),
                subtitle: "続き".into(),
                action: RowAction::Content { content: id },
            });
        }
        self.selected = start.min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    async fn execute(&mut self, pending: Pending) -> Result<String> {
        match pending {
            Pending::ConnectDecide {
                connection_id,
                allow,
            } => {
                let body = serde_json::to_vec(&ConnectionApproval {
                    connection_id,
                    allow,
                    replace: false,
                    expires_at: None,
                })?;
                let _ = self.owner_call("connect-approve", &body, None).await?;
                Ok(if allow {
                    "接続要求を承認しました".into()
                } else {
                    "接続要求を拒否しました".into()
                })
            }
            Pending::ApproveProvider { provider_id } => {
                let body =
                    serde_json::to_vec(&json!({"provider_id": provider_id, "replace": false}))?;
                let target = protocol::unhex::<32>(&provider_id)?;
                let _ = self
                    .owner_call("interpreter-approve", &body, Some(target))
                    .await?;
                Ok("Providerを承認しました".into())
            }
            Pending::RetireNode { node_id } => {
                let id: [u8; 32] = protocol::unhex(&node_id)?;
                let _ = self.owner_call("retire", &id, Some(id)).await?;
                Ok("ノードを退役させました".into())
            }
            Pending::ResolveRetirement { id, confirm } => {
                let bytes: [u8; 32] = protocol::unhex(&id)?;
                let operation = if confirm {
                    "confirm-retirement"
                } else {
                    "dismiss-retirement"
                };
                let _ = self.owner_call(operation, &bytes, Some(bytes)).await?;
                Ok(if confirm {
                    "保留退役を確定しました".into()
                } else {
                    "保留退役を却下しました".into()
                })
            }
            Pending::ChangeGrants { body } => {
                let _ = self.owner_call("change-grants", &body, None).await?;
                Ok("グラントを更新しました".into())
            }
            Pending::ToggleEnforce { enforce } => {
                let body = serde_json::to_vec(&json!({"enforce": enforce}))?;
                let _ = self.owner_call("owner-enforce", &body, None).await?;
                self.owner.enforce = enforce;
                Ok(format!(
                    "enforce を{}にしました",
                    if enforce { "有効" } else { "無効" }
                ))
            }
            Pending::EnrollOwner { key_path } => {
                let public_key = String::from_utf8(crate::read(&key_path, 16 * 1024)?)?;
                let body =
                    serde_json::to_vec(&json!({"public_key": public_key, "label": "owner"}))?;
                let result = self.owner_call("owner-enroll", &body, None).await?;
                Ok(if result["recovery_code"].is_string() {
                    format!(
                        "所有者鍵を登録しました。回復コード: {}",
                        result["recovery_code"].as_str().unwrap_or("")
                    )
                } else {
                    "所有者鍵を登録しました".into()
                })
            }
            Pending::RevokeOwner { credential_id } => {
                let id: [u8; 32] = protocol::unhex(&credential_id)?;
                let body = serde_json::to_vec(&json!({"credential": credential_id}))?;
                let _ = self.owner_call("owner-revoke", &body, Some(id)).await?;
                Ok("所有者鍵を失効させました".into())
            }
            Pending::RotateRecovery => {
                let result = self.owner_call("owner-rotate-recovery", &[], None).await?;
                Ok(format!(
                    "新しい回復コード: {}",
                    result["recovery_code"].as_str().unwrap_or("")
                ))
            }
            Pending::RecoverOwner {
                code_path,
                key_path,
            } => {
                let code = String::from_utf8(read_owner_only_file(&code_path, 128)?)?;
                let code = code.trim();
                if code.is_empty() {
                    return Err("回復コードファイルが空です".into());
                }
                let public_key = String::from_utf8(crate::read(&key_path, 16 * 1024)?)?;
                let body = serde_json::to_vec(&json!({
                    "recovery_code": code,
                    "public_key": public_key,
                    "label": "owner",
                }))?;
                let result = self.management.call("owner-recover", &body).await?;
                Ok(format!(
                    "所有者を回復しました。新しい回復コード: {}",
                    result["recovery_code"].as_str().unwrap_or("")
                ))
            }
            Pending::Export { path } => {
                let result = if self.owner.enforce && protocol::owner::requires_assertion("export")
                {
                    let signer = self.signer()?;
                    let challenge = self
                        .management
                        .owner_challenge("export", None, &[], None)
                        .await?;
                    let statement =
                        protocol::unhex_bytes(&challenge.statement, protocol::MAX_RECORD_BYTES)?;
                    let id: [u8; 32] = protocol::unhex(&challenge.challenge)?;
                    let signature = signer.sign(&statement)?;
                    self.management
                        .export_directory_signed(&path, id, signature)
                        .await?
                } else {
                    self.management.export_directory(&path).await?
                };
                self.export_result = format!("Export 完了: {}", result);
                Ok("Export が完了しました".into())
            }
            Pending::SaveRequest { request } => {
                let _ = self.management.save(&request).await?;
                Ok("保存しました".into())
            }
        }
    }

    async fn run_pending(&mut self, pending: Pending) {
        match self.execute(pending).await {
            Ok(message) => {
                self.message = message;
                self.error = None;
                self.load().await;
            }
            Err(error) => {
                self.set_error(error);
            }
        }
    }

    async fn edit_text(
        &mut self,
        initial: &str,
        terminal: &mut Terminal,
    ) -> Result<Option<String>> {
        let path = temp_file_path()?;
        write_private(&path, initial.as_bytes())?;
        let _cleanup = TempFile(path.clone());
        terminal.suspend()?;
        let editor = std::env::var("EDITOR")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "vi".to_owned());
        let mut parts = editor.split_whitespace();
        let program = parts.next().unwrap_or("vi");
        let status = std::process::Command::new(program)
            .args(parts)
            .arg(&path)
            .status();
        let read_back = std::fs::read_to_string(&path);
        terminal.resume()?;
        match status {
            Ok(status) if status.success() => Ok(Some(read_back?)),
            Ok(status) => Err(format!("エディタが終了コード {} で終了しました", status).into()),
            Err(error) => Err(format!("エディタを起動できません: {error}").into()),
        }
    }

    fn selected_action(&self) -> Option<RowAction> {
        self.rows.get(self.selected).map(|row| row.action.clone())
    }

    async fn handle_key(&mut self, key: Key, terminal: &mut Terminal) -> Result<bool> {
        match &mut self.mode {
            Mode::Text { buffer, .. } => {
                match key {
                    Key::CtrlC => return Ok(false),
                    Key::Escape => self.mode = Mode::Normal,
                    Key::Enter => {
                        let Mode::Text {
                            title,
                            buffer,
                            purpose,
                        } = std::mem::replace(&mut self.mode, Mode::Normal)
                        else {
                            unreachable!()
                        };
                        let _ = title;
                        self.finish_text(purpose, buffer);
                    }
                    Key::Backspace => {
                        buffer.pop();
                    }
                    Key::Char(ch) if !ch.is_control() && buffer.len() < 1024 => buffer.push(ch),
                    _ => {}
                }
                return Ok(true);
            }
            Mode::Confirm { .. } => match key {
                Key::CtrlC => return Ok(false),
                Key::Escape => {
                    self.mode = Mode::Normal;
                    return Ok(true);
                }
                Key::Char('y') | Key::Char('Y') => {
                    if let Mode::Confirm { yes, .. } =
                        std::mem::replace(&mut self.mode, Mode::Normal)
                    {
                        self.run_pending(yes).await;
                    }
                    return Ok(true);
                }
                Key::Char('n') | Key::Char('N') => {
                    if let Mode::Confirm { no, .. } =
                        std::mem::replace(&mut self.mode, Mode::Normal)
                    {
                        if let Some(no) = no {
                            self.run_pending(no).await;
                        } else {
                            self.message = "キャンセルしました".into();
                        }
                    }
                    return Ok(true);
                }
                _ => return Ok(true),
            },
            Mode::Normal => {}
        }
        match key {
            Key::CtrlC => return Ok(false),
            Key::Char('q') => return Ok(false),
            Key::Char(ch) if ('1'..='6').contains(&ch) => {
                let index = (ch as u8 - b'1') as usize;
                self.screen = Screen::ALL[index];
                self.selected = 0;
                self.message.clear();
                self.load().await;
            }
            Key::Tab => {
                let index = (self.screen.index() + 1) % Screen::ALL.len();
                self.screen = Screen::ALL[index];
                self.selected = 0;
                self.message.clear();
                self.load().await;
            }
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.message.clear();
            }
            Key::Down | Key::Char('j') => {
                if !self.rows.is_empty() {
                    self.selected = (self.selected + 1).min(self.rows.len() - 1);
                }
                self.message.clear();
            }
            Key::Char('r') if self.screen != Screen::Content => {
                if self.screen == Screen::Owner {
                    self.set_confirm(
                        "回復コード再発行",
                        "回復コードを再発行し、旧コードを失効させます。".into(),
                        "再発行",
                        None,
                        Pending::RotateRecovery,
                        None,
                    );
                } else if self.screen == Screen::Nodes {
                    if let Some(RowAction::Member { node_id, state }) = self.selected_action() {
                        if state == "retired" {
                            self.message = "既に退役しています".into();
                        } else {
                            self.set_confirm(
                                "ノード退役",
                                format!("ノード {} を退役させます。", node_id),
                                "退役",
                                None,
                                Pending::RetireNode { node_id },
                                None,
                            );
                        }
                    } else {
                        self.message = "メンバーを選択してください".into();
                    }
                } else {
                    self.load().await;
                }
            }
            Key::Char('n') if self.screen == Screen::Content => {
                if let Err(error) = self.load_content_next().await {
                    self.set_error(error);
                }
            }
            Key::Char('e') if self.screen == Screen::Owner => {
                let enable = !self.owner.enforce;
                self.set_confirm(
                    "enforce 切替",
                    format!(
                        "所有者 enforcement を{}にします。",
                        if enable { "有効" } else { "無効" }
                    ),
                    "切替",
                    None,
                    Pending::ToggleEnforce { enforce: enable },
                    None,
                );
            }
            Key::Char('k') if self.screen == Screen::Owner => {
                self.mode = Mode::Text {
                    title: "追加する所有者公開鍵ファイル".into(),
                    buffer: String::new(),
                    purpose: TextPurpose::EnrollKey,
                };
            }
            Key::Char('d') if self.screen == Screen::Owner => {
                if let Some(RowAction::Credential {
                    credential_id,
                    label,
                }) = self.selected_action()
                {
                    self.set_confirm(
                        "所有者鍵失効",
                        format!("所有者鍵「{label}」({credential_id}) を失効させます。"),
                        "失効",
                        None,
                        Pending::RevokeOwner { credential_id },
                        None,
                    );
                } else {
                    self.message = "失効する所有者鍵を選択してください".into();
                }
            }
            Key::Char('c') if self.screen == Screen::Owner => {
                self.mode = Mode::Text {
                    title: "回復コードファイル (0600)".into(),
                    buffer: String::new(),
                    purpose: TextPurpose::RecoverCode,
                };
            }
            Key::Char('e') | Key::Enter if self.screen == Screen::Content => {
                let Some(RowAction::Content { content }) = self.selected_action() else {
                    return Ok(true);
                };
                if matches!(key, Key::Enter) && matches!(self.mode, Mode::Normal) {
                    match self.management.get(content).await.and_then(|value| {
                        protocol::decode_read_view(&value)
                            .map_err(|_| harmion_client::Error::InvalidResponse)
                    }) {
                        Ok(view) => {
                            self.detail = format!(
                                "id: {}\n更新: {}\n競合: {}\n---- body ----\n{}",
                                hex(&content.0),
                                view.updated_at,
                                if view.conflicts.is_empty() && !view.deletion_conflict {
                                    "なし"
                                } else {
                                    "あり"
                                },
                                view.content.body
                            );
                            self.message = "e: 編集  c: 競合解決".into();
                        }
                        Err(error) => self.set_error(error),
                    }
                    return Ok(true);
                }
                // `e` edit
                let view = match self.management.get(content).await.and_then(|value| {
                    protocol::decode_read_view(&value)
                        .map_err(|_| harmion_client::Error::InvalidResponse)
                }) {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let Some(text) = self.edit_text(&view.content.body, terminal).await? else {
                    return Ok(true);
                };
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Edit {
                        token: view.edit_token,
                        fields: [(Field::Body, Value::Body(text))].into(),
                    },
                };
                self.set_confirm(
                    "Content 保存",
                    format!("Content {} の本文を保存します。", hex(&content.0)),
                    "保存",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('c') if self.screen == Screen::Content => {
                let Some(RowAction::Content { content }) = self.selected_action() else {
                    return Ok(true);
                };
                let conflict: ConflictView = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let Some(body_candidates) = conflict.candidates.get(&Field::Body) else {
                    self.message = "body の競合はありません".into();
                    return Ok(true);
                };
                if body_candidates.len() <= 1 {
                    self.message = "body の競合はありません".into();
                    return Ok(true);
                }
                let initial = body_candidates
                    .iter()
                    .find_map(|candidate| match &candidate.value {
                        Value::Body(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .unwrap_or("");
                let detail = body_candidates
                    .iter()
                    .enumerate()
                    .map(|(index, candidate)| {
                        let text = match &candidate.value {
                            Value::Body(text) => text.lines().next().unwrap_or("").to_owned(),
                            other => format!("{other:?}"),
                        };
                        format!(
                            "{}. {} ({} versions)",
                            index + 1,
                            text,
                            candidate.versions.len()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let Some(text) = self.edit_text(initial, terminal).await? else {
                    return Ok(true);
                };
                let replaces = body_candidates
                    .iter()
                    .flat_map(|candidate| candidate.versions.iter().copied())
                    .collect();
                let changes = BTreeMap::from([(
                    Field::Body,
                    Change {
                        value: Value::Body(text),
                        replaces,
                    },
                )]);
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Resolve {
                        token: conflict.view.edit_token,
                        changes,
                    },
                };
                self.detail = format!("body 候補:\n{detail}");
                self.set_confirm(
                    "競合解決",
                    format!(
                        "Content {} の body を編集内容で解決します。",
                        hex(&content.0)
                    ),
                    "解決",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('r') if self.screen == Screen::Content => {
                self.load().await;
            }
            Key::Enter => match (self.screen, self.selected_action()) {
                (
                    Screen::Approvals,
                    Some(RowAction::Connection {
                        connection_id,
                        name,
                        status,
                    }),
                ) => {
                    if status != "pending" {
                        self.message = format!("接続は既に {status} です");
                    } else {
                        self.set_confirm(
                            format!("接続要求: {name}"),
                            format!("アプリ「{name}」({connection_id}) の接続要求を承認しますか?"),
                            "承認",
                            Some("拒否"),
                            Pending::ConnectDecide {
                                connection_id: connection_id.clone(),
                                allow: true,
                            },
                            Some(Pending::ConnectDecide {
                                connection_id,
                                allow: false,
                            }),
                        );
                    }
                }
                (
                    Screen::Approvals,
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                    }),
                ) => {
                    if status != "pending" && status != "superseded" {
                        self.message = format!("Provider は既に {status} です");
                    } else {
                        self.set_confirm(
                            format!("Provider 承認: {name}"),
                            format!("Provider「{name}」({provider_id}) を承認しますか?"),
                            "承認",
                            None,
                            Pending::ApproveProvider { provider_id },
                            None,
                        );
                    }
                }
                (
                    Screen::Nodes,
                    Some(RowAction::PendingRetirement {
                        certificate_id,
                        target,
                        issuer,
                    }),
                ) => {
                    self.set_confirm(
                            "保留退役の確定/却下",
                            format!("証明書 {certificate_id} の対象 {target} (発行者 {issuer}) を確定しますか? n で却下します。"),
                            "確定",
                            Some("却下"),
                            Pending::ResolveRetirement { id: certificate_id.clone(), confirm: true },
                            Some(Pending::ResolveRetirement { id: certificate_id, confirm: false }),
                        );
                }
                (Screen::Apps, Some(RowAction::App { app_id, app })) => {
                    let template = json!({
                        "app_id": app_id,
                        "grants": app["grants"],
                        "revoked": app["revoked"] == true,
                        "expires_at": Json::Null,
                    });
                    let initial = serde_json::to_string_pretty(&template)?;
                    let Some(edited) = self.edit_text(&initial, terminal).await? else {
                        return Ok(true);
                    };
                    match serde_json::from_str::<protocol::ChangeGrantsRequest>(&edited) {
                        Ok(request) => {
                            let body = serde_json::to_vec(&request)?;
                            self.set_confirm(
                                "グラント変更",
                                format!(
                                    "app_id={} revoked={} expires_at={} grants={}",
                                    request.app_id,
                                    request.revoked,
                                    request.expires_at.as_deref().unwrap_or("keep"),
                                    serde_json::to_string(&request.grants)?
                                ),
                                "変更",
                                None,
                                Pending::ChangeGrants { body },
                                None,
                            );
                        }
                        Err(error) => self.set_error(format!("グラント JSON が不正です: {error}")),
                    }
                }
                (
                    Screen::Apps,
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                    }),
                ) => {
                    if status == "pending" || status == "superseded" {
                        self.set_confirm(
                            format!("Provider 承認: {name}"),
                            format!("Provider「{name}」({provider_id}) を承認しますか?"),
                            "承認",
                            None,
                            Pending::ApproveProvider { provider_id },
                            None,
                        );
                    } else {
                        self.message = format!("Provider は既に {status} です");
                    }
                }
                (Screen::Export, _) => {
                    self.mode = Mode::Text {
                        title: "Export 先ディレクトリ".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::ExportPath,
                    };
                }
                (Screen::Content, Some(RowAction::Content { content })) => {
                    match self.management.get(content).await.and_then(|value| {
                        protocol::decode_read_view(&value)
                            .map_err(|_| harmion_client::Error::InvalidResponse)
                    }) {
                        Ok(view) => {
                            self.detail = format!(
                                "id: {}\n更新: {}\n競合: {}\n---- body ----\n{}",
                                hex(&content.0),
                                view.updated_at,
                                if view.conflicts.is_empty() && !view.deletion_conflict {
                                    "なし"
                                } else {
                                    "あり"
                                },
                                view.content.body
                            );
                            self.message = "e: 編集  c: 競合解決".into();
                        }
                        Err(error) => self.set_error(error),
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(true)
    }

    fn set_confirm(
        &mut self,
        title: impl Into<String>,
        summary: String,
        yes_label: &'static str,
        no_label: Option<&'static str>,
        yes: Pending,
        no: Option<Pending>,
    ) {
        self.mode = Mode::Confirm {
            title: title.into(),
            summary,
            yes_label,
            no_label,
            yes,
            no,
        };
    }

    fn finish_text(&mut self, purpose: TextPurpose, value: String) {
        let value = value.trim().to_owned();
        if value.is_empty() {
            self.set_error("入力が空です");
            return;
        }
        match purpose {
            TextPurpose::EnrollKey => {
                self.set_confirm(
                    "所有者鍵追加",
                    format!("公開鍵ファイル「{value}」を追加します。"),
                    "追加",
                    None,
                    Pending::EnrollOwner { key_path: value },
                    None,
                );
            }
            TextPurpose::RecoverCode => match read_owner_only_file(&value, 128) {
                Ok(bytes) => {
                    if String::from_utf8_lossy(&bytes).trim().is_empty() {
                        self.set_error("回復コードファイルが空です");
                    } else {
                        self.mode = Mode::Text {
                            title: "新しい所有者公開鍵ファイル".into(),
                            buffer: String::new(),
                            purpose: TextPurpose::RecoverKey { code_path: value },
                        };
                    }
                }
                Err(error) => self.set_error(error),
            },
            TextPurpose::RecoverKey { code_path } => {
                self.set_confirm(
                    "所有者回復",
                    format!("回復コード {code_path} と鍵 {value} で所有者を回復します。"),
                    "回復",
                    None,
                    Pending::RecoverOwner {
                        code_path,
                        key_path: value,
                    },
                    None,
                );
            }
            TextPurpose::ExportPath => {
                self.set_confirm(
                    "Export",
                    format!("全データを {value} へ Export します。"),
                    "Export",
                    None,
                    Pending::Export { path: value },
                    None,
                );
            }
        }
    }

    fn draw(&mut self, terminal: &mut Terminal) -> Result<()> {
        let (rows, cols) = terminal.size();
        let mut lines: Vec<String> = Vec::new();
        lines.push(format!(
            "Harmion 管理 ({})  —  {}  enforce={}",
            self.cli_label,
            self.screen.title(),
            if self.owner.enforce {
                "有効"
            } else {
                "無効"
            }
        ));
        let mut tabs = String::new();
        for screen in Screen::ALL {
            if screen == self.screen {
                tabs.push_str(&format!("[{}] ", screen.key()));
            } else {
                tabs.push_str(&format!(" {}  ", screen.key()));
            }
        }
        lines.push(tabs);

        let footer_lines = match &self.mode {
            Mode::Normal => 2,
            Mode::Text { .. } => 3,
            Mode::Confirm { summary, .. } => 3 + wrap(summary, cols.saturating_sub(4)).len(),
        };
        let body_lines = rows.saturating_sub(footer_lines + 2);
        let list_cap = if self.screen == Screen::Export {
            0
        } else {
            (body_lines / 2).clamp(1, 12).min(self.rows.len().max(1))
        };
        let start = self
            .selected
            .saturating_sub(list_cap / 2)
            .min(self.rows.len().saturating_sub(list_cap));
        for index in 0..list_cap {
            let Some(row) = self.rows.get(start + index) else {
                break;
            };
            let marker = if start + index == self.selected {
                ">"
            } else {
                " "
            };
            lines.push(format!(
                "{marker} {:<24}  {}",
                fit(&row.title, 24),
                row.subtitle
            ));
        }
        if self.screen != Screen::Export {
            if let Some(row) = self.rows.get(self.selected) {
                lines.push(format!("  {}", row.subtitle));
            }
            if !self.detail.is_empty() {
                lines.push("-".repeat(cols.saturating_sub(1).min(80)));
                for line in wrap(&self.detail, cols.saturating_sub(2)) {
                    if lines.len() + footer_lines + 2 >= rows {
                        break;
                    }
                    lines.push(line);
                }
            }
        }
        // Pad to keep the footer at the bottom.
        while lines.len() + footer_lines < rows {
            lines.push(String::new());
        }
        if let Some(error) = &self.error {
            lines.push(format!("ERR: {error}"));
        } else if !self.message.is_empty() {
            lines.push(format!("OK: {}", self.message));
        } else {
            lines.push(self.screen.help().to_owned());
        }
        match &self.mode {
            Mode::Normal => {
                lines.push(self.screen.help().to_owned());
            }
            Mode::Text { title, buffer, .. } => {
                lines.push(format!("{title}: {buffer}▌"));
                lines.push("Enter 決定  Esc キャンセル".into());
            }
            Mode::Confirm {
                title,
                summary,
                yes_label,
                no_label,
                ..
            } => {
                for line in wrap(&format!("{title}: {summary}"), cols.saturating_sub(2)) {
                    lines.push(line);
                }
                lines.push(format!(
                    "[y] {yes_label}  {}  [Esc] キャンセル",
                    no_label
                        .map(|label| format!("[n] {label}"))
                        .unwrap_or_default()
                ));
            }
        }
        terminal.draw(&lines)?;
        Ok(())
    }
}

fn decode_page(page: &Json) -> Result<Vec<(ContentId, ReadView)>> {
    let items = page["items"].as_array().ok_or("query items missing")?;
    let mut views = Vec::with_capacity(items.len());
    for item in items {
        let view =
            protocol::decode_read_view(item).map_err(|_| "query item is not a valid ReadView")?;
        views.push((view.content.id, view));
    }
    Ok(views)
}

fn next_cursor(page: &Json) -> Result<Option<QueryCursor>> {
    match page.get("next").and_then(Json::as_str) {
        Some(text) if !text.is_empty() => Ok(Some(QueryCursor(protocol::unhex::<32>(text)?))),
        _ => Ok(None),
    }
}

pub(crate) async fn run(cli: &Cli, directory: Option<&Path>) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("harmion tui は端末 (TTY) 上で実行してください".into());
    }
    let mut app = App::new(cli, directory).await?;
    let mut terminal = Terminal::enter()?;
    app.load().await;
    loop {
        app.draw(&mut terminal)?;
        let Some(key) = read_key()? else {
            continue;
        };
        if !app.handle_key(key, &mut terminal).await? {
            break;
        }
    }
    Ok(())
}
