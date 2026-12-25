//! Interactive terminal management UI over the same UDS/SSH management
//! channel and owner authority as the CLI. Every write goes through the
//! management protocol, never the App API or a management credential.
use crate::{Cli, ManagementClient, OwnerCli, Result, SshSigner, read_owner_only_file};
use harmion_client::{
    OwnerSigner,
    protocol::{
        self, Command, ConflictView, ReadView, RequestId, SaveRequest,
        connect::ConnectionApproval,
        domain::{AttributeKey, AttributeValue, Change, ContentId, Field, Number, UpdateId, Value},
        hex,
        query::{Condition, QueryCursor},
        resolution::{MergeInputRequest, MergePart, MergePlan},
        search::{SearchCursor, SearchField},
    },
};
use rustix::termios::{
    OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcgetwinsize, tcsetattr,
};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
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
            Self::Owner => {
                "Enter 監査詳細  k 鍵追加  d 失効  e enforce 切替  r 回復コード  c 回復  q 終了"
            }
            Self::Export => "Enter Export先を入力  q 終了",
            Self::Content => {
                "Enter 表示  / 検索  i ID復元  e 本文  a 属性  c 競合  m マージ  d 削除  h 保持  u 復元  n 次  r 更新  j/k 移動  q 終了"
            }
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
    Audit {
        details: String,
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
    ContentSearch,
    RestoreContentId,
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
    content_next: Option<QueryCursor>,
    content_search: Option<String>,
    content_search_next: Option<SearchCursor>,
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

fn temp_file_path(extension: &str) -> Result<std::path::PathBuf> {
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
        "edit-{}-{}.{}",
        std::process::id(),
        EDIT_SEQ.fetch_add(1, Ordering::Relaxed),
        extension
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

/// Split `$EDITOR` into a program and arguments using shell-like quoting.
fn parse_editor_command(input: &str) -> std::result::Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            ch if ch.is_whitespace() => {
                if token {
                    args.push(std::mem::take(&mut current));
                    token = false;
                }
            }
            '\'' => {
                token = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => current.push(ch),
                        None => return Err("単一引用符が閉じていません".into()),
                    }
                }
            }
            '"' => {
                token = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(ch @ ('"' | '\\' | '$' | '`' | '\n')) => current.push(ch),
                            Some(ch) => {
                                current.push('\\');
                                current.push(ch);
                            }
                            None => return Err("二重引用符が閉じていません".into()),
                        },
                        Some(ch) => current.push(ch),
                        None => return Err("二重引用符が閉じていません".into()),
                    }
                }
            }
            '\\' => {
                token = true;
                match chars.next() {
                    Some(ch) => current.push(ch),
                    None => return Err("末尾にバックスラッシュがあります".into()),
                }
            }
            ch => {
                token = true;
                current.push(ch);
            }
        }
    }
    if token {
        args.push(current);
    }
    Ok(args)
}

fn attribute_json(value: &AttributeValue) -> std::result::Result<Json, String> {
    Ok(match value {
        AttributeValue::Null => Json::Null,
        AttributeValue::Bool(value) => Json::Bool(*value),
        AttributeValue::Number(number) => Json::Number(
            number
                .to_string()
                .parse()
                .map_err(|_| "属性の数値を表現できません".to_owned())?,
        ),
        AttributeValue::String(text) => Json::String(text.clone()),
        AttributeValue::Array(values) => Json::Array(
            values
                .iter()
                .map(attribute_json)
                .collect::<std::result::Result<_, _>>()?,
        ),
        AttributeValue::Object(entries) => Json::Object(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), attribute_json(value)?)))
                .collect::<std::result::Result<_, String>>()?,
        ),
    })
}

fn attribute_from_json(value: &Json) -> std::result::Result<AttributeValue, String> {
    Ok(match value {
        Json::Null => AttributeValue::Null,
        Json::Bool(value) => AttributeValue::Bool(*value),
        Json::Number(number) => AttributeValue::Number(
            number
                .to_string()
                .parse::<Number>()
                .map_err(|_| "属性の数値が不正です".to_owned())?,
        ),
        Json::String(text) => AttributeValue::String(text.clone()),
        Json::Array(values) => AttributeValue::Array(
            values
                .iter()
                .map(attribute_from_json)
                .collect::<std::result::Result<_, _>>()?,
        ),
        Json::Object(entries) => AttributeValue::Object(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), attribute_from_json(value)?)))
                .collect::<std::result::Result<_, String>>()?,
        ),
    })
}

fn attribute_document(view: &ReadView) -> std::result::Result<String, String> {
    let attributes = view
        .content
        .attributes
        .iter()
        .map(|(key, value)| {
            Ok(json!({
                "namespace": &key.namespace,
                "key": &key.key,
                "value": attribute_json(value)?,
            }))
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    let document = json!({
        "attributes": attributes,
        "kinds": view.content.kinds.iter().collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
}

/// Converts an edited attributes/kinds document to the minimal `Command::Edit`
/// field set. Removing an attribute means `Value::Absent`; removing a kind
/// means `Value::Kind(false)`.
fn attribute_edit_fields(
    view: &ReadView,
    text: &str,
) -> std::result::Result<BTreeMap<Field, Value>, String> {
    let document: Json =
        serde_json::from_str(text).map_err(|error| format!("JSON を解析できません: {error}"))?;
    let object = document
        .as_object()
        .ok_or_else(|| "ルートはオブジェクトにしてください".to_owned())?;
    if let Some(key) = object
        .keys()
        .find(|key| key.as_str() != "attributes" && key.as_str() != "kinds")
    {
        return Err(format!("未知のキーです: {key}"));
    }
    let attributes = object
        .get("attributes")
        .and_then(Json::as_array)
        .ok_or_else(|| "attributes は配列で指定してください".to_owned())?;
    let kinds = object
        .get("kinds")
        .and_then(Json::as_array)
        .ok_or_else(|| "kinds は配列で指定してください".to_owned())?;
    let mut next_attributes = BTreeMap::new();
    for item in attributes {
        let entry = item
            .as_object()
            .ok_or_else(|| "attributes の要素はオブジェクトにしてください".to_owned())?;
        if entry.len() != 3
            || ["namespace", "key", "value"]
                .iter()
                .any(|key| !entry.contains_key(*key))
        {
            return Err("属性は namespace・key・value だけを指定してください".to_owned());
        }
        let namespace = entry
            .get("namespace")
            .and_then(Json::as_str)
            .ok_or_else(|| "namespace は文字列で指定してください".to_owned())?;
        let key = entry
            .get("key")
            .and_then(Json::as_str)
            .ok_or_else(|| "key は文字列で指定してください".to_owned())?;
        let value = attribute_from_json(
            entry
                .get("value")
                .ok_or_else(|| "属性の value を指定してください".to_owned())?,
        )?;
        let attribute = AttributeKey {
            namespace: namespace.to_owned(),
            key: key.to_owned(),
        };
        if next_attributes.insert(attribute, value).is_some() {
            return Err(format!("属性キーが重複しています: {namespace}.{key}"));
        }
    }
    let mut next_kinds = BTreeSet::new();
    for item in kinds {
        let kind = item
            .as_str()
            .ok_or_else(|| "kinds の要素は文字列で指定してください".to_owned())?;
        if !next_kinds.insert(kind.to_owned()) {
            return Err(format!("kind が重複しています: {kind}"));
        }
    }
    let mut fields = BTreeMap::new();
    for (key, value) in &next_attributes {
        if view.content.attributes.get(key) != Some(value) {
            fields.insert(
                Field::Attribute {
                    namespace: key.namespace.clone(),
                    key: key.key.clone(),
                },
                Value::Attribute(value.clone()),
            );
        }
    }
    for key in view.content.attributes.keys() {
        if !next_attributes.contains_key(key) {
            fields.insert(
                Field::Attribute {
                    namespace: key.namespace.clone(),
                    key: key.key.clone(),
                },
                Value::Absent,
            );
        }
    }
    for kind in &next_kinds {
        if !view.content.kinds.contains(kind) {
            fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
        }
    }
    for kind in &view.content.kinds {
        if !next_kinds.contains(kind) {
            fields.insert(Field::Kind(kind.clone()), Value::Kind(false));
        }
    }
    Ok(fields)
}

fn change_summary(fields: &BTreeMap<Field, Value>) -> String {
    fields
        .iter()
        .map(|(field, value)| match field {
            Field::Body => match value {
                Value::Body(_) => "= body".to_owned(),
                _ => "body".to_owned(),
            },
            Field::Attribute { namespace, key } => match value {
                Value::Absent => format!("- {namespace}.{key}"),
                _ => format!("= {namespace}.{key}"),
            },
            Field::Kind(kind) => match value {
                Value::Kind(true) => format!("+ kind {kind}"),
                Value::Kind(false) => format!("- kind {kind}"),
                _ => format!("kind {kind}"),
            },
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A restore must supply every head field of the deleted snapshot, not only
/// the visible values: fields whose current head is absent (`Value::Absent` for
/// an attribute, `Kind(false)` for a kind) still exist in the update graph and
/// are required by `Command::Restore`. `ConflictView.candidates` lists those
/// head fields; combine them with the current readable values.
fn restore_fields(conflict: &ConflictView) -> BTreeMap<Field, Value> {
    let view = &conflict.view;
    let mut fields = BTreeMap::new();
    fields.insert(Field::Body, Value::Body(view.content.body.clone()));
    for (key, value) in &view.content.attributes {
        fields.insert(
            Field::Attribute {
                namespace: key.namespace.clone(),
                key: key.key.clone(),
            },
            Value::Attribute(value.clone()),
        );
    }
    for kind in &view.content.kinds {
        fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
    }
    for field in conflict.candidates.keys() {
        match field {
            Field::Body => {}
            Field::Attribute { namespace, key } => {
                fields.entry(field.clone()).or_insert_with(|| {
                    let key = AttributeKey {
                        namespace: namespace.clone(),
                        key: key.clone(),
                    };
                    view.content
                        .attributes
                        .get(&key)
                        .cloned()
                        .map(Value::Attribute)
                        .unwrap_or(Value::Absent)
                });
            }
            Field::Kind(kind) => {
                fields
                    .entry(field.clone())
                    .or_insert_with(|| Value::Kind(view.content.kinds.contains(kind)));
            }
        }
    }
    fields
}

fn search_row(item: &protocol::search::SearchItem) -> Row {
    let snippets = item
        .fields
        .iter()
        .filter_map(|entry| {
            let label = match &entry.field {
                SearchField::Body => "本文".to_owned(),
                SearchField::Attribute { namespace, key } => format!("{namespace}.{key}"),
            };
            let excerpt = entry.excerpt.as_deref().unwrap_or("");
            (!excerpt.is_empty()).then(|| format!("{label}: {excerpt}"))
        })
        .collect::<Vec<_>>()
        .join(" / ");
    Row {
        title: hex(&item.id.0).chars().take(16).collect(),
        subtitle: if snippets.is_empty() {
            "-".to_owned()
        } else {
            snippets
        },
        action: RowAction::Content { content: item.id },
    }
}

/// Detect unresolved two-way conflict markers from the merge tool. A plain
/// `=======` line can be legitimate Markdown/text, so only the left/right
/// conflict markers are rejected.
fn contains_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        line == "<<<<<<<"
            || line == ">>>>>>>"
            || line.starts_with("<<<<<<< ")
            || line.starts_with(">>>>>>> ")
    })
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
            content_next: None,
            content_search: None,
            content_search_next: None,
        })
    }

    fn set_error(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
    }
    fn signer(&self) -> Result<SshSigner> {
        self.owner.signer()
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
                        if status != "pending" {
                            continue;
                        }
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
                self.owner.set_status(&status);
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
                let audit_entries = status["audit"].as_array();
                if let Some(entries) = audit_entries {
                    for entry in entries.iter().rev() {
                        let seq = entry["seq"].as_str().unwrap_or("");
                        let operation = entry["operation"].as_str().unwrap_or("");
                        let result = entry["result"].as_str().unwrap_or("");
                        let at = entry["at"].as_str().unwrap_or("");
                        let actor = entry["actor"].as_str().unwrap_or("");
                        let target = entry["target"].as_str().unwrap_or("-");
                        let details = format!(
                            "#{seq} {operation} -> {result}\n時刻: {at}\n実行者: {actor}\n対象: {target}\n引数: {}\ncredential: {}\nchallenge: {}\nsession: {}\nentry_hash: {}",
                            entry["args_sha256"].as_str().unwrap_or("-"),
                            entry["credential"].as_str().unwrap_or("-"),
                            entry["challenge"].as_str().unwrap_or("-"),
                            entry["session"].as_str().unwrap_or("-"),
                            entry["entry_hash"].as_str().unwrap_or("-"),
                        );
                        rows.push(Row {
                            title: format!("[監査] #{seq} {operation} -> {result}"),
                            subtitle: format!("{at} {actor} 対象 {target}"),
                            action: RowAction::Audit { details },
                        });
                    }
                }
                let detail = format!(
                    "enforce: {}\n回復コード: {}\n監査チェーン: {}\n監査: {}件",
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
                    audit_entries.map(Vec::len).unwrap_or(0)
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
                if let Some(query) = self.content_search.clone() {
                    let page = self
                        .management
                        .search(&query, None, Condition::And(vec![]), 32)
                        .await?;
                    let page =
                        protocol::search::decode_page(&page).map_err(|_| "検索結果が不正です")?;
                    self.content_search_next = page.next;
                    self.content_next = None;
                    let rows = page.items.iter().map(search_row).collect();
                    return Ok((rows, format!("検索: {query}")));
                }
                let page = self.management.query(Condition::And(vec![]), 32).await?;
                let views = decode_page(&page)?;
                self.content_next = next_cursor(&page)?;
                self.content_search_next = None;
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
                Ok((rows, String::new()))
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

    async fn load_content_search_next(&mut self) -> Result<()> {
        let Some(cursor) = self.content_search_next else {
            self.message = "次のページはありません".into();
            return Ok(());
        };
        let page = self.management.search_next(cursor, 32).await?;
        let page = protocol::search::decode_page(&page).map_err(|_| "検索結果が不正です")?;
        self.content_search_next = page.next;
        let start = self.rows.len();
        for item in &page.items {
            self.rows.push(search_row(item));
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
        extension: &str,
        terminal: &mut Terminal,
    ) -> Result<Option<String>> {
        let editor = std::env::var("EDITOR")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "vi".to_owned());
        let args = parse_editor_command(&editor).map_err(|error| format!("EDITOR: {error}"))?;
        let program = args.first().ok_or("EDITOR が空です")?;
        let path = temp_file_path(extension)?;
        let _cleanup = TempFile(path.clone());
        write_private(&path, initial.as_bytes())?;
        terminal.suspend()?;
        let status = std::process::Command::new(program)
            .args(&args[1..])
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

    fn selected_content(&self) -> Option<ContentId> {
        match self.selected_action() {
            Some(RowAction::Content { content }) => Some(content),
            _ => None,
        }
    }

    async fn fetch_view(&self, content: ContentId) -> Result<ReadView> {
        let value = self.management.get(content).await?;
        Ok(protocol::decode_read_view(&value)
            .map_err(|_| harmion_client::Error::InvalidResponse)?)
    }

    async fn merge_proposal(
        &self,
        content: ContentId,
        token: protocol::EditToken,
        left: UpdateId,
        right: UpdateId,
    ) -> Result<Option<(String, bool)>> {
        let mut base = None;
        loop {
            let request = MergeInputRequest {
                content,
                token: token.clone(),
                left,
                right,
                part: MergePart::Base(base),
            };
            match self.management.merge_plan(request).await? {
                MergePlan::Proposed {
                    text,
                    has_conflicts,
                    ..
                } => {
                    return Ok(Some((text, has_conflicts)));
                }
                MergePlan::NoBase => return Ok(None),
                MergePlan::ChooseBase { versions } => {
                    let Some(version) = versions
                        .iter()
                        .find_map(|version| protocol::unhex::<32>(version).ok().map(UpdateId))
                    else {
                        return Ok(None);
                    };
                    if base == Some(version) {
                        return Ok(None);
                    }
                    base = Some(version);
                }
            }
        }
    }

    async fn prepare_restore(&mut self, content: ContentId) -> Result<()> {
        let conflict = match self.management.inspect(content).await {
            Ok(view) => view,
            Err(error) => {
                self.set_error(error);
                return Ok(());
            }
        };
        if !conflict.deleted {
            self.message = "削除されていません".into();
            return Ok(());
        }
        let fields = restore_fields(&conflict);
        let request = SaveRequest {
            request_id: RequestId(harmion_client::random_id()?),
            content_id: content,
            command: Command::Restore {
                token: conflict.view.edit_token,
                fields,
            },
        };
        self.set_confirm(
            "Content 復元",
            format!(
                "Content {} を削除済み field を含む本文・属性・kind で復元します。",
                hex(&content.0)
            ),
            "復元",
            None,
            Pending::SaveRequest { request },
            None,
        );
        Ok(())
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
                        self.finish_text(purpose, buffer).await;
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
                self.content_search = None;
                self.content_search_next = None;
                self.content_next = None;
                self.message.clear();
                self.load().await;
            }
            Key::Tab => {
                let index = (self.screen.index() + 1) % Screen::ALL.len();
                self.screen = Screen::ALL[index];
                self.selected = 0;
                self.content_search = None;
                self.content_search_next = None;
                self.content_next = None;
                self.message.clear();
                self.load().await;
            }
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.message.clear();
            }
            Key::Char('k') if self.screen != Screen::Owner => {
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
                let result = if self.content_search.is_some() {
                    self.load_content_search_next().await
                } else {
                    self.load_content_next().await
                };
                if let Err(error) = result {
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
                if matches!(key, Key::Enter) {
                    match self.fetch_view(content).await {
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
                            self.message.clear();
                        }
                        Err(error) => self.set_error(error),
                    }
                    return Ok(true);
                }
                // `e` edit
                let view = match self.fetch_view(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let text = match self.edit_text(&view.content.body, "txt", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                if text == view.content.body {
                    self.message = "変更がありません".into();
                    return Ok(true);
                }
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
            Key::Char('a') if self.screen == Screen::Content => {
                let Some(content) = self.selected_content() else {
                    return Ok(true);
                };
                let view = match self.fetch_view(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let initial = match attribute_document(&view) {
                    Ok(document) => document,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let edited = match self.edit_text(&initial, "json", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let fields = match attribute_edit_fields(&view, &edited) {
                    Ok(fields) => fields,
                    Err(error) => {
                        self.set_error(format!("属性/kind JSON が不正です: {error}"));
                        return Ok(true);
                    }
                };
                if fields.is_empty() {
                    self.message = "変更がありません".into();
                    return Ok(true);
                }
                let summary = change_summary(&fields);
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Edit {
                        token: view.edit_token,
                        fields,
                    },
                };
                self.set_confirm(
                    "属性/kind 保存",
                    format!("Content {}: {summary}", hex(&content.0)),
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
                let text = match self.edit_text(initial, "txt", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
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
            Key::Char('/') | Key::Char('s') if self.screen == Screen::Content => {
                self.mode = Mode::Text {
                    title: "検索".into(),
                    buffer: String::new(),
                    purpose: TextPurpose::ContentSearch,
                };
                self.message.clear();
            }
            Key::Escape if self.screen == Screen::Content => {
                if self.content_search.is_some() {
                    self.content_search = None;
                    self.content_search_next = None;
                    self.content_next = None;
                    self.message.clear();
                    self.load().await;
                }
            }
            Key::Char('m') if self.screen == Screen::Content => {
                let Some(content) = self.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let Some(candidates) = conflict.candidates.get(&Field::Body) else {
                    self.message = "body の競合はありません".into();
                    return Ok(true);
                };
                if candidates.len() < 2 {
                    self.message = "body の競合はありません".into();
                    return Ok(true);
                }
                if candidates.len() > 2 {
                    self.message = "body 候補が3件以上あります (c で解決)".into();
                    return Ok(true);
                }
                let (Some(left), Some(right)) = (
                    candidates[0].versions.iter().next().copied(),
                    candidates[1].versions.iter().next().copied(),
                ) else {
                    self.message = "body 候補の版がありません".into();
                    return Ok(true);
                };
                let replaces = candidates
                    .iter()
                    .flat_map(|candidate| candidate.versions.iter().copied())
                    .collect::<BTreeSet<_>>();
                let token = conflict.view.edit_token.clone();
                let merged = match self
                    .merge_proposal(content, token.clone(), left, right)
                    .await
                {
                    Ok(Some(text)) => text,
                    Ok(None) => {
                        self.message = "共通祖先がありません (c で解決)".into();
                        return Ok(true);
                    }
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                let (merged_text, had_conflicts) = merged;
                let text = match self.edit_text(&merged_text, "txt", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                if had_conflicts && contains_conflict_markers(&text) {
                    self.set_error("競合マーカーが残っています");
                    return Ok(true);
                }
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
                    command: Command::Resolve { token, changes },
                };
                self.set_confirm(
                    "body マージ",
                    format!(
                        "Content {} の body 候補2件をマージします。",
                        hex(&content.0)
                    ),
                    "解決",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('d') if self.screen == Screen::Content => {
                let Some(content) = self.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                if conflict.deleted && !conflict.view.deletion_conflict {
                    self.message = "既に削除されています".into();
                    return Ok(true);
                }
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Delete {
                        token: conflict.view.edit_token,
                    },
                };
                self.set_confirm(
                    "Content 削除",
                    format!("Content {} を削除します。", hex(&content.0)),
                    "削除",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('h') if self.screen == Screen::Content => {
                let Some(content) = self.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.set_error(error);
                        return Ok(true);
                    }
                };
                if !conflict.view.deletion_conflict {
                    self.message = "削除競合はありません".into();
                    return Ok(true);
                }
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Keep {
                        token: conflict.view.edit_token,
                    },
                };
                self.set_confirm(
                    "Content 保持",
                    format!(
                        "Content {} の削除競合で生存側を保持します。",
                        hex(&content.0)
                    ),
                    "保持",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('u') if self.screen == Screen::Content => {
                let Some(content) = self.selected_content() else {
                    return Ok(true);
                };
                self.prepare_restore(content).await?;
            }
            Key::Char('i') if self.screen == Screen::Content => {
                self.mode = Mode::Text {
                    title: "復元する Content ID (64桁の16進)".into(),
                    buffer: String::new(),
                    purpose: TextPurpose::RestoreContentId,
                };
                self.message.clear();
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
                    let edited = match self.edit_text(&initial, "json", terminal).await {
                        Ok(Some(edited)) => edited,
                        Ok(None) => return Ok(true),
                        Err(error) => {
                            self.set_error(error);
                            return Ok(true);
                        }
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
                (Screen::Owner, Some(RowAction::Audit { details })) => {
                    self.detail = details;
                    self.message.clear();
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

    async fn finish_text(&mut self, purpose: TextPurpose, value: String) {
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
            TextPurpose::ContentSearch => {
                self.content_search = Some(value);
                self.content_search_next = None;
                self.content_next = None;
                self.load().await;
            }
            TextPurpose::RestoreContentId => {
                let id = match protocol::unhex::<32>(&value) {
                    Ok(id) => ContentId(id),
                    Err(_) => {
                        self.set_error("Content ID は64桁の16進です");
                        return;
                    }
                };
                if let Err(error) = self.prepare_restore(id).await {
                    self.set_error(error);
                }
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

        let error_lines = self
            .error
            .as_deref()
            .map(|error| wrap(&format!("ERR: {error}"), cols.saturating_sub(2)))
            .unwrap_or_default();
        let message_lines = if error_lines.is_empty() && !self.message.is_empty() {
            wrap(&format!("OK: {}", self.message), cols.saturating_sub(2))
        } else {
            Vec::new()
        };
        let mut status_lines = if !error_lines.is_empty() {
            error_lines
        } else if !message_lines.is_empty() {
            message_lines
        } else {
            vec![String::new()]
        };
        // Do not let a long server message push the list and help line off
        // the terminal; keep the first lines visible and wrap the rest.
        status_lines.truncate(rows.saturating_sub(6).max(1));
        let footer_lines = status_lines.len()
            + match &self.mode {
                Mode::Normal => 1,
                Mode::Text { .. } => 2,
                Mode::Confirm { summary, .. } => 2 + wrap(summary, cols.saturating_sub(4)).len(),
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
        for line in status_lines {
            lines.push(line);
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

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::protocol::{
        EditToken,
        domain::Content,
        search::{SearchItem, SearchItemField},
    };

    fn sample_view() -> ReadView {
        let mut attributes = BTreeMap::new();
        attributes.insert(
            AttributeKey {
                namespace: "wiki".into(),
                key: "title".into(),
            },
            AttributeValue::String("Page".into()),
        );
        attributes.insert(
            AttributeKey {
                namespace: "wiki".into(),
                key: "tags".into(),
            },
            AttributeValue::Array(vec![AttributeValue::String("a".into())]),
        );
        ReadView {
            content: Content {
                id: ContentId([1; 32]),
                body: "body".into(),
                attributes,
                kinds: BTreeSet::from(["wiki".to_owned(), "draft".to_owned()]),
            },
            edit_token: EditToken::from([2; 32]),
            created_at: 1,
            updated_at: 2,
            body_update_id: None,
            conflicts: BTreeSet::new(),
            deletion_conflict: false,
        }
    }

    #[test]
    fn editor_command_splits_shell_style_arguments() {
        assert_eq!(
            parse_editor_command("nvim -u 'none dir' \"quoted arg\"").unwrap(),
            vec!["nvim", "-u", "none dir", "quoted arg"]
        );
        assert_eq!(
            parse_editor_command("  code   --wait  ").unwrap(),
            vec!["code", "--wait"]
        );
        assert_eq!(parse_editor_command("").unwrap(), Vec::<String>::new());
        assert_eq!(
            parse_editor_command(r#"sh -c 'printf "%s" "$1"'"#).unwrap(),
            vec!["sh", "-c", r#"printf "%s" "$1""#]
        );
        assert_eq!(parse_editor_command(r"a\ b c").unwrap(), vec!["a b", "c"]);
        assert!(parse_editor_command("vi 'open").is_err());
        assert!(parse_editor_command("vi \"open").is_err());
        assert!(parse_editor_command("vi \\").is_err());
    }

    #[test]
    fn attribute_document_roundtrip_is_minimal() {
        let view = sample_view();
        let document = attribute_document(&view).unwrap();
        assert!(attribute_edit_fields(&view, &document).unwrap().is_empty());
        let parsed: Json = serde_json::from_str(&document).unwrap();
        assert_eq!(parsed["attributes"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["kinds"], json!(["draft", "wiki"]));
    }

    #[test]
    fn attribute_document_edit_builds_minimal_edit_fields() {
        let view = sample_view();
        let edited = json!({
            "attributes": [
                {"namespace": "wiki", "key": "title", "value": "New"},
                {"namespace": "wiki", "key": "tags", "value": ["a"]},
                {"namespace": "user", "key": "flag", "value": true},
            ],
            "kinds": ["wiki", "note"],
        })
        .to_string();
        let fields = attribute_edit_fields(&view, &edited).unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Attribute(AttributeValue::String("New".into()))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "user".into(),
                key: "flag".into()
            }],
            Value::Attribute(AttributeValue::Bool(true))
        );
        assert_eq!(fields[&Field::Kind("draft".into())], Value::Kind(false));
        assert_eq!(fields[&Field::Kind("note".into())], Value::Kind(true));

        let removed = json!({"attributes": [], "kinds": []}).to_string();
        let fields = attribute_edit_fields(&view, &removed).unwrap();
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Absent
        );
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(false));
        assert_eq!(fields.len(), 4);
    }

    #[test]
    fn attribute_document_rejects_invalid_shapes() {
        let view = sample_view();
        for bad in [
            "[]",
            "{}",
            r#"{"attributes":[],"kinds":[],"extra":1}"#,
            r#"{"attributes":[{"namespace":"a","key":"b"}],"kinds":[]}"#,
            r#"{"attributes":[{"namespace":"a","key":"b","value":1,"x":2}],"kinds":[]}"#,
            r#"{"attributes":[{"namespace":"a","key":"b","value":1},{"namespace":"a","key":"b","value":2}],"kinds":[]}"#,
            r#"{"attributes":[],"kinds":["x","x"]}"#,
            r#"{"attributes":[],"kinds":[1]}"#,
            r#"{"attributes":[{"namespace":1,"key":"b","value":1}],"kinds":[]}"#,
        ] {
            assert!(attribute_edit_fields(&view, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn restore_fields_include_current_and_absent_head_fields() {
        let view = sample_view();
        let mut candidates = BTreeMap::new();
        candidates.insert(Field::Body, Vec::new());
        candidates.insert(
            Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into(),
            },
            Vec::new(),
        );
        candidates.insert(
            Field::Attribute {
                namespace: "old".into(),
                key: "removed".into(),
            },
            Vec::new(),
        );
        candidates.insert(Field::Kind("wiki".into()), Vec::new());
        candidates.insert(Field::Kind("retired".into()), Vec::new());
        let conflict = ConflictView {
            view,
            candidates,
            deleted: true,
        };
        let fields = restore_fields(&conflict);
        assert_eq!(fields.len(), 7);
        assert_eq!(fields[&Field::Body], Value::Body("body".into()));
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into()
            }],
            Value::Attribute(AttributeValue::String("Page".into()))
        );
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "old".into(),
                key: "removed".into()
            }],
            Value::Absent
        );
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(true));
        assert_eq!(fields[&Field::Kind("retired".into())], Value::Kind(false));
    }

    #[test]
    fn search_row_shows_id_and_excerpt() {
        let item = SearchItem {
            id: ContentId([0xab; 32]),
            fields: vec![SearchItemField {
                field: SearchField::Body,
                matched: true,
                excerpt: Some("hello world".into()),
            }],
        };
        let row = search_row(&item);
        assert_eq!(row.title, "ab".repeat(8));
        assert!(row.subtitle.contains("hello world"));
        assert!(matches!(
            row.action,
            RowAction::Content { content } if content == item.id
        ));
    }

    #[test]
    fn conflict_markers_are_detected() {
        assert!(contains_conflict_markers("a\n<<<<<<< left\nb"));
        assert!(contains_conflict_markers(">>>>>>> right"));
        assert!(!contains_conflict_markers("normal ===== text"));
        assert!(!contains_conflict_markers("Heading\n=======\nbody"));
        assert!(!contains_conflict_markers("normal ===== text"));
    }
}
