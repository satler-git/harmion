use crate::display;
use crate::tui::util::{popup_inner_height, popup_inner_width, wrap_text};
use harmion_client::protocol::{SaveRequest, domain::ContentId};
use serde_json::Value as Json;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    Approvals,
    Nodes,
    Apps,
    Owner,
    Export,
    Content,
}

impl Screen {
    pub(crate) const ALL: [Screen; 6] = [
        Screen::Approvals,
        Screen::Nodes,
        Screen::Apps,
        Screen::Owner,
        Screen::Export,
        Screen::Content,
    ];

    pub(crate) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|screen| *screen == self)
            .unwrap_or(0)
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Approvals => "1 承認",
            Self::Nodes => "2 ノード",
            Self::Apps => "3 アプリ",
            Self::Owner => "4 所有者",
            Self::Export => "5 Export",
            Self::Content => "6 Content",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Approvals => "承認受信箱",
            Self::Nodes => "ノードとピア",
            Self::Apps => "アプリとProvider",
            Self::Owner => "所有者",
            Self::Export => "Export",
            Self::Content => "Content",
        }
    }

    pub(crate) fn help(self) -> &'static str {
        match self {
            Self::Approvals => "Enter 承認/拒否  j/k 移動  Tab 切替  q 終了",
            Self::Nodes => "Enter 保留退役  r 退役  j/k 移動  r 再読込  q 終了",
            Self::Apps => "Enter グラント編集/承認  j/k 移動  Tab 切替  q 終了",
            Self::Owner => {
                "Enter 監査詳細  k 鍵追加  d 失効  e enforce 切替  r 回復コード  c 回復  q 終了"
            }
            Self::Export => "Enter Export先を入力  r 再読込  q 終了",
            Self::Content => {
                "Enter 表示  / 検索  i ID復元  e 本文  a 属性  c 競合  m マージ  d 削除  h 保持  u 復元  n 次  r 更新  j/k 移動  q 終了"
            }
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Screen> {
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
pub(crate) enum RowAction {
    Connection {
        connection_id: String,
        name: String,
        status: String,
        replace: bool,
        offer_display: String,
        expected_manifest_digests: BTreeMap<String, String>,
        tombstoned: bool,
    },
    Provider {
        provider_id: String,
        name: String,
        status: String,
        replace: bool,
        manifest_digest: String,
        tombstoned: bool,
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

pub(crate) struct Row {
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) detail: String,
    pub(crate) action: RowAction,
}

pub(crate) enum TextPurpose {
    EnrollKey,
    RecoverCode,
    RecoverKey { code_path: String },
    ExportPath,
    ContentSearch,
    RestoreContentId,
}

pub(crate) enum Pending {
    ConnectDecide {
        connection_id: String,
        allow: bool,
        replace: bool,
        expected_manifest_digests: BTreeMap<String, String>,
    },
    ApproveProvider {
        provider_id: String,
        name: String,
        expected_manifest_digest: String,
        replace: bool,
        tombstoned: bool,
    },
    RevokeProvider {
        provider_id: String,
        name: String,
    },
    RetireNode {
        node_id: String,
    },
    ResolveRetirement {
        id: String,
        confirm: bool,
    },
    ChangeGrants {
        body: Vec<u8>,
    },
    ToggleEnforce {
        enforce: bool,
    },
    EnrollOwner {
        key_path: String,
    },
    RevokeOwner {
        credential_id: String,
    },
    RotateRecovery,
    RecoverOwner {
        code_path: String,
        key_path: String,
    },
    Export {
        path: String,
    },
    SaveRequest {
        request: SaveRequest,
    },
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum Mode {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    BackTab,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Escape,
    CtrlC,
}

pub(crate) enum Outcome {
    Unhandled,
    Handled,
    Quit,
    ScreenChanged,
    Reload,
    SubmitText { purpose: TextPurpose, value: String },
    ConfirmYes(Pending),
    ConfirmNo(Pending),
}

pub(crate) struct UiState {
    pub(crate) cli_label: String,
    pub(crate) screen: Screen,
    pub(crate) rows: Vec<Row>,
    pub(crate) selected: usize,
    pub(crate) detail: String,
    pub(crate) detail_scroll: usize,
    pub(crate) mode: Mode,
    pub(crate) message: String,
    pub(crate) error: Option<String>,
    pub(crate) error_open: bool,
    pub(crate) error_scroll: usize,
    pub(crate) help_open: bool,
    pub(crate) help_scroll: usize,
    pub(crate) enforce: bool,
    pub(crate) content_search: Option<String>,
    pub(crate) export_result: String,
    pub(crate) viewport_width: u16,
    pub(crate) viewport_height: u16,
}

impl UiState {
    pub(crate) fn new(cli_label: String, screen: Screen, enforce: bool) -> Self {
        Self {
            cli_label,
            screen,
            rows: Vec::new(),
            selected: 0,
            detail: String::new(),
            detail_scroll: 0,
            mode: Mode::Normal,
            message: String::new(),
            error: None,
            error_open: false,
            error_scroll: 0,
            help_open: false,
            help_scroll: 0,
            enforce,
            content_search: None,
            export_result: String::new(),
            viewport_width: 80,
            viewport_height: 24,
        }
    }

    pub(crate) fn set_error(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
        self.error_open = false;
        self.error_scroll = 0;
    }

    pub(crate) fn set_confirm(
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

    fn switch_screen(&mut self, screen: Screen) {
        self.screen = screen;
        self.selected = 0;
        self.detail.clear();
        self.detail_scroll = 0;
        self.message.clear();
        self.error = None;
        self.error_open = false;
        self.error_scroll = 0;
        self.help_open = false;
        self.help_scroll = 0;
        self.content_search = None;
    }

    pub(crate) fn selected_action(&self) -> Option<RowAction> {
        self.rows.get(self.selected).map(|row| row.action.clone())
    }

    pub(crate) fn selected_content(&self) -> Option<ContentId> {
        match self.selected_action() {
            Some(RowAction::Content { content }) => Some(content),
            _ => None,
        }
    }

    fn confirm_provider_approve(
        &mut self,
        provider_id: String,
        name: String,
        status: &str,
        replace: bool,
        manifest_digest: String,
        tombstoned: bool,
    ) -> Outcome {
        if status != "pending" {
            self.message = format!(
                "Provider は既に {} です",
                display::sanitize_untrusted(status)
            );
            return Outcome::Handled;
        }
        let display_name = display::sanitize_untrusted(&name);
        let display_provider_id = display::sanitize_untrusted(&provider_id);
        let display_digest = display::sanitize_untrusted(&manifest_digest);
        let mut summary = format!(
            "Provider「{display_name}」({display_provider_id}) を承認しますか?\nexpected_manifest_digest: {display_digest}"
        );
        if replace {
            summary.push_str("\n既存の承認済み Provider を置き換えます");
        }
        if tombstoned {
            summary.push('\n');
            summary.push_str(display::APPROVE_TOMBSTONE_NOTICE);
        }
        self.set_confirm(
            format!("Provider 承認: {display_name}"),
            summary,
            "承認",
            None,
            Pending::ApproveProvider {
                provider_id,
                name,
                expected_manifest_digest: manifest_digest,
                replace,
                tombstoned,
            },
            None,
        );
        Outcome::Handled
    }

    fn confirm_provider_revoke(
        &mut self,
        provider_id: String,
        name: String,
        status: &str,
    ) -> Outcome {
        if !matches!(status, "approved" | "pending") {
            self.message = format!(
                "Provider は {} のため revoke できません",
                display::sanitize_untrusted(status)
            );
            return Outcome::Handled;
        }
        let summary = display::interpreter_revoke_summary(&provider_id, Some(&name));
        let display_name = display::sanitize_untrusted(&name);
        self.set_confirm(
            format!("Provider revoke: {display_name}"),
            summary,
            "Revoke",
            None,
            Pending::RevokeProvider { provider_id, name },
            None,
        );
        Outcome::Handled
    }

    fn confirm_connection_approve(&mut self, action: RowAction) -> Outcome {
        let RowAction::Connection {
            connection_id,
            name,
            status,
            replace,
            offer_display,
            expected_manifest_digests,
            tombstoned,
        } = action
        else {
            return Outcome::Handled;
        };
        if status != "pending" {
            self.message = format!("接続は既に {} です", display::sanitize_untrusted(&status));
            return Outcome::Handled;
        }
        let display_name = display::sanitize_untrusted(&name);
        let display_connection_id = display::sanitize_untrusted(&connection_id);
        let mut summary =
            format!("アプリ「{display_name}」({display_connection_id}) の接続要求を承認しますか?");
        if !offer_display.is_empty() {
            summary.push('\n');
            summary.push_str(&offer_display);
        }
        if replace {
            summary.push_str("\n既存の承認済み Provider を置き換えます");
        }
        if tombstoned {
            summary.push('\n');
            summary.push_str(display::APPROVE_TOMBSTONE_NOTICE);
        }
        if !expected_manifest_digests.is_empty() {
            let pairs = expected_manifest_digests
                .iter()
                .map(|(name, digest)| {
                    format!(
                        "{}={}",
                        display::sanitize_untrusted(name),
                        display::sanitize_untrusted(digest)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            summary.push_str(&format!("\nexpected_manifest_digests: {pairs}"));
        }
        self.set_confirm(
            format!("接続要求: {display_name}"),
            summary,
            "承認",
            Some("拒否"),
            Pending::ConnectDecide {
                connection_id: connection_id.clone(),
                allow: true,
                replace,
                expected_manifest_digests,
            },
            Some(Pending::ConnectDecide {
                connection_id,
                allow: false,
                replace: false,
                expected_manifest_digests: BTreeMap::new(),
            }),
        );
        Outcome::Handled
    }

    fn select_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.message.clear();
        self.detail_scroll = 0;
    }

    fn select_down(&mut self) {
        if !self.rows.is_empty() {
            self.selected = (self.selected + 1).min(self.rows.len() - 1);
        }
        self.message.clear();
        self.detail_scroll = 0;
    }

    fn popup_max_scroll(&self, text: &str) -> usize {
        let width = popup_inner_width(self.viewport_width) as usize;
        let height = popup_inner_height(self.viewport_height) as usize;
        wrap_text(text, width).len().saturating_sub(height)
    }

    fn error_max_scroll(&self) -> usize {
        self.error
            .as_deref()
            .map(|error| self.popup_max_scroll(error))
            .unwrap_or(0)
    }

    fn help_max_scroll(&self) -> usize {
        self.popup_max_scroll(&help_text(self.screen))
    }

    fn close_popups_on_enter(&mut self, key: Key) -> Option<bool> {
        // Returns Some(true) when the key closed an open error popup, Some(false)
        // when it closed help, and None when neither popup is open.
        if self.error_open {
            match key {
                Key::Escape | Key::Enter | Key::Char('q') | Key::Char('E') => {
                    self.error_open = false;
                    return Some(true);
                }
                Key::Down | Key::Char('j') => {
                    let max = self.error_max_scroll();
                    self.error_scroll = (self.error_scroll + 1).min(max);
                    return Some(true);
                }
                Key::Up | Key::Char('k') => {
                    self.error_scroll = self.error_scroll.saturating_sub(1);
                    return Some(true);
                }
                Key::PageDown => {
                    let max = self.error_max_scroll();
                    self.error_scroll = (self.error_scroll + 10).min(max);
                    return Some(true);
                }
                Key::PageUp => {
                    self.error_scroll = self.error_scroll.saturating_sub(10);
                    return Some(true);
                }
                Key::Home => {
                    self.error_scroll = 0;
                    return Some(true);
                }
                Key::End => {
                    self.error_scroll = self.error_max_scroll();
                    return Some(true);
                }
                _ => return Some(true),
            }
        }
        if self.help_open {
            match key {
                Key::Escape | Key::Enter | Key::Char('q') | Key::Char('?') => {
                    self.help_open = false;
                    return Some(false);
                }
                Key::Down | Key::Char('j') => {
                    let max = self.help_max_scroll();
                    self.help_scroll = (self.help_scroll + 1).min(max);
                    return Some(false);
                }
                Key::Up | Key::Char('k') => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                    return Some(false);
                }
                Key::PageDown => {
                    let max = self.help_max_scroll();
                    self.help_scroll = (self.help_scroll + 10).min(max);
                    return Some(false);
                }
                Key::PageUp => {
                    self.help_scroll = self.help_scroll.saturating_sub(10);
                    return Some(false);
                }
                Key::Home => {
                    self.help_scroll = 0;
                    return Some(false);
                }
                Key::End => {
                    self.help_scroll = self.help_max_scroll();
                    return Some(false);
                }
                _ => return Some(false),
            }
        }
        None
    }

    pub(crate) fn handle_key(&mut self, key: Key) -> Outcome {
        if key == Key::CtrlC {
            return Outcome::Quit;
        }
        if self.close_popups_on_enter(key).is_some() {
            return Outcome::Handled;
        }
        if matches!(self.mode, Mode::Text { .. }) {
            match key {
                Key::Escape => {
                    self.mode = Mode::Normal;
                    return Outcome::Handled;
                }
                Key::Enter => {
                    let Mode::Text {
                        buffer, purpose, ..
                    } = std::mem::replace(&mut self.mode, Mode::Normal)
                    else {
                        unreachable!()
                    };
                    let value = buffer.trim().to_owned();
                    if value.is_empty() {
                        self.set_error("入力が空です");
                        return Outcome::Handled;
                    }
                    return Outcome::SubmitText { purpose, value };
                }
                Key::Backspace => {
                    if let Mode::Text { buffer, .. } = &mut self.mode {
                        buffer.pop();
                    }
                    return Outcome::Handled;
                }
                Key::Char(ch) if !ch.is_control() => {
                    if let Mode::Text { buffer, .. } = &mut self.mode
                        && buffer.len() < 1024
                    {
                        buffer.push(ch);
                    }
                    return Outcome::Handled;
                }
                _ => return Outcome::Handled,
            }
        }
        if matches!(self.mode, Mode::Confirm { .. }) {
            match key {
                Key::Escape => {
                    self.mode = Mode::Normal;
                    return Outcome::Handled;
                }
                Key::Char('y') | Key::Char('Y') => {
                    let Mode::Confirm { yes, .. } = std::mem::replace(&mut self.mode, Mode::Normal)
                    else {
                        unreachable!()
                    };
                    return Outcome::ConfirmYes(yes);
                }
                Key::Char('n') | Key::Char('N') => {
                    let Mode::Confirm { no, .. } = std::mem::replace(&mut self.mode, Mode::Normal)
                    else {
                        unreachable!()
                    };
                    if let Some(no) = no {
                        return Outcome::ConfirmNo(no);
                    }
                    self.message = "キャンセルしました".into();
                    return Outcome::Handled;
                }
                _ => return Outcome::Handled,
            }
        }

        match key {
            Key::Char('q') => return Outcome::Quit,
            Key::Char('?') => {
                self.help_open = true;
                self.help_scroll = 0;
                return Outcome::Handled;
            }
            Key::Char('E') if self.error.is_some() => {
                self.error_open = true;
                self.error_scroll = 0;
                return Outcome::Handled;
            }
            Key::Tab => {
                let index = (self.screen.index() + 1) % Screen::ALL.len();
                self.switch_screen(Screen::ALL[index]);
                return Outcome::ScreenChanged;
            }
            Key::BackTab => {
                let index = (self.screen.index() + Screen::ALL.len() - 1) % Screen::ALL.len();
                self.switch_screen(Screen::ALL[index]);
                return Outcome::ScreenChanged;
            }
            Key::Char(ch) if ('1'..='6').contains(&ch) => {
                let index = (ch as u8 - b'1') as usize;
                self.switch_screen(Screen::ALL[index]);
                return Outcome::ScreenChanged;
            }
            Key::Escape => {
                if self.screen == Screen::Content && self.content_search.is_some() {
                    self.content_search = None;
                    self.message.clear();
                    return Outcome::Reload;
                }
                return Outcome::Quit;
            }
            Key::Down => {
                self.select_down();
                return Outcome::Handled;
            }
            Key::Up => {
                self.select_up();
                return Outcome::Handled;
            }
            Key::Char('j') => {
                self.select_down();
                return Outcome::Handled;
            }
            Key::Char('k') if self.screen != Screen::Owner => {
                self.select_up();
                return Outcome::Handled;
            }
            Key::PageUp => {
                self.detail_scroll = self.detail_scroll.saturating_sub(10);
                return Outcome::Handled;
            }
            Key::PageDown => {
                self.detail_scroll = self.detail_scroll.saturating_add(10);
                return Outcome::Handled;
            }
            Key::Home => {
                self.detail_scroll = 0;
                return Outcome::Handled;
            }
            Key::End => {
                self.detail_scroll = usize::MAX;
                return Outcome::Handled;
            }
            _ => {}
        }

        match self.screen {
            Screen::Approvals => match key {
                Key::Char('r') => Outcome::Reload,
                Key::Char('i') => Outcome::Unhandled,
                Key::Char('v') => match self.selected_action() {
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                        ..
                    }) => self.confirm_provider_revoke(provider_id, name, &status),
                    _ => {
                        self.message = "revoke する Provider を選択してください".into();
                        Outcome::Handled
                    }
                },
                Key::Enter => match self.selected_action() {
                    Some(action @ RowAction::Connection { .. }) => {
                        self.confirm_connection_approve(action)
                    }
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                        replace,
                        manifest_digest,
                        tombstoned,
                    }) => self.confirm_provider_approve(
                        provider_id,
                        name,
                        &status,
                        replace,
                        manifest_digest,
                        tombstoned,
                    ),
                    _ => Outcome::Handled,
                },
                _ => Outcome::Handled,
            },
            Screen::Nodes => match key {
                Key::Char('r') => {
                    match self.selected_action() {
                        Some(RowAction::Member { node_id, state }) => {
                            if state == "retired" {
                                self.message = "既に退役しています".into();
                            } else {
                                self.set_confirm(
                                    "ノード退役",
                                    format!(
                                        "ノード {} を退役させます。",
                                        display::sanitize_untrusted(&node_id)
                                    ),
                                    "退役",
                                    None,
                                    Pending::RetireNode { node_id },
                                    None,
                                );
                            }
                        }
                        _ => self.message = "メンバーを選択してください".into(),
                    }
                    Outcome::Handled
                }
                Key::Enter => {
                    if let Some(RowAction::PendingRetirement {
                        certificate_id,
                        target,
                        issuer,
                    }) = self.selected_action()
                    {
                        self.set_confirm(
                            "保留退役の確定/却下",
                            format!(
                                "証明書 {} の対象 {} (発行者 {}) を確定しますか? n で却下します。",
                                display::sanitize_untrusted(&certificate_id),
                                display::sanitize_untrusted(&target),
                                display::sanitize_untrusted(&issuer),
                            ),
                            "確定",
                            Some("却下"),
                            Pending::ResolveRetirement {
                                id: certificate_id.clone(),
                                confirm: true,
                            },
                            Some(Pending::ResolveRetirement {
                                id: certificate_id,
                                confirm: false,
                            }),
                        );
                    }
                    Outcome::Handled
                }
                _ => Outcome::Handled,
            },
            Screen::Apps => match key {
                Key::Char('r') => Outcome::Reload,
                Key::Char('i') => Outcome::Unhandled,
                Key::Char('v') => match self.selected_action() {
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                        ..
                    }) => self.confirm_provider_revoke(provider_id, name, &status),
                    _ => {
                        self.message = "revoke する Provider を選択してください".into();
                        Outcome::Handled
                    }
                },
                Key::Enter => match self.selected_action() {
                    Some(RowAction::App { .. }) => Outcome::Unhandled,
                    Some(RowAction::Provider {
                        provider_id,
                        name,
                        status,
                        replace,
                        manifest_digest,
                        tombstoned,
                    }) => self.confirm_provider_approve(
                        provider_id,
                        name,
                        &status,
                        replace,
                        manifest_digest,
                        tombstoned,
                    ),
                    _ => Outcome::Handled,
                },
                _ => Outcome::Handled,
            },
            Screen::Owner => match key {
                Key::Char('r') => {
                    self.set_confirm(
                        "回復コード再発行",
                        "回復コードを再発行し、旧コードを失効させます。".into(),
                        "再発行",
                        None,
                        Pending::RotateRecovery,
                        None,
                    );
                    Outcome::Handled
                }
                Key::Char('e') => {
                    let enable = !self.enforce;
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
                    Outcome::Handled
                }
                Key::Char('k') => {
                    self.mode = Mode::Text {
                        title: "追加する所有者公開鍵ファイル".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::EnrollKey,
                    };
                    Outcome::Handled
                }
                Key::Char('d') => {
                    if let Some(RowAction::Credential {
                        credential_id,
                        label,
                    }) = self.selected_action()
                    {
                        self.set_confirm(
                            "所有者鍵失効",
                            format!(
                                "所有者鍵「{}」({}) を失効させます。",
                                display::sanitize_untrusted(&label),
                                display::sanitize_untrusted(&credential_id),
                            ),
                            "失効",
                            None,
                            Pending::RevokeOwner { credential_id },
                            None,
                        );
                    } else {
                        self.message = "失効する所有者鍵を選択してください".into();
                    }
                    Outcome::Handled
                }
                Key::Char('c') => {
                    self.mode = Mode::Text {
                        title: "回復コードファイル (0600)".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::RecoverCode,
                    };
                    Outcome::Handled
                }
                Key::Enter => {
                    if let Some(RowAction::Audit { details }) = self.selected_action() {
                        self.detail = details;
                        self.detail_scroll = 0;
                        self.message.clear();
                    }
                    Outcome::Handled
                }
                _ => Outcome::Handled,
            },
            Screen::Export => match key {
                Key::Char('r') => Outcome::Reload,
                Key::Enter => {
                    self.mode = Mode::Text {
                        title: "Export 先ディレクトリ".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::ExportPath,
                    };
                    Outcome::Handled
                }
                _ => Outcome::Handled,
            },
            Screen::Content => match key {
                Key::Char('r') => Outcome::Reload,
                Key::Char('/') | Key::Char('s') => {
                    self.mode = Mode::Text {
                        title: "検索".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::ContentSearch,
                    };
                    self.message.clear();
                    Outcome::Handled
                }
                Key::Char('i') => {
                    self.mode = Mode::Text {
                        title: "復元する Content ID (64桁の16進)".into(),
                        buffer: String::new(),
                        purpose: TextPurpose::RestoreContentId,
                    };
                    self.message.clear();
                    Outcome::Handled
                }
                Key::Char('n')
                | Key::Char('e')
                | Key::Enter
                | Key::Char('a')
                | Key::Char('c')
                | Key::Char('m')
                | Key::Char('d')
                | Key::Char('h')
                | Key::Char('u') => Outcome::Unhandled,
                _ => Outcome::Handled,
            },
        }
    }
}

pub(crate) fn help_text(screen: Screen) -> String {
    let specific = match screen {
        Screen::Approvals => {
            "Enter  接続要求を承認/拒否、Provider を承認\nv      Provider を revoke (tombstone)\ni      Provider 詳細 (describe)\nj / k   選択\nr       再読込"
        }
        Screen::Nodes => "Enter  保留退役を確定/却下\nr      選択メンバーを退役\nj / k  選択",
        Screen::Apps => {
            "Enter  グラントを編集、Provider を承認\nv      Provider を revoke (tombstone)\ni      Provider 詳細 (describe)\nj / k  選択"
        }
        Screen::Owner => {
            "Enter  監査詳細\nk      所有者公開鍵を追加\nd      選択鍵を失効\ne      enforce 切替\nr      回復コード再発行\nc      回復コードで回復"
        }
        Screen::Export => "Enter  Export 先ディレクトリを入力\nr      再読込",
        Screen::Content => {
            "Enter  詳細表示\n/ / s  検索\ni      復元する Content ID を入力\ne      本文編集\na      属性/kind 編集\nc      競合解決\nm      マージ\nd      削除\nh      保持\nu      復元\nn      次ページ\nr      再読込"
        }
    };
    format!(
        "{specific}\n\n共通:\nTab / Shift+Tab  画面切替\n1-6              画面を直接切替\nj/k / ↑/↓         選択移動\nPageUp/PageDown   詳細スクロール\nHome / End        詳細の先頭/末尾\nr                 再読込\n?                 ヘルプ\nE                 エラー全文 (エラー時)\nq / Esc           終了\n\nEsc はモーダルや検索を先に閉じます。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(action: RowAction) -> Row {
        Row {
            title: "row".into(),
            subtitle: "subtitle".into(),
            detail: String::new(),
            action,
        }
    }

    fn member(node: &str) -> Row {
        row(RowAction::Member {
            node_id: node.into(),
            state: "active".into(),
        })
    }

    #[test]
    fn tab_and_backtab_cycle_screens_and_reset_selection() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        state.rows = vec![member("a"), member("b")];
        state.selected = 1;
        state.detail = "old detail".into();
        state.message = "old message".into();
        state.content_search = Some("query".into());

        assert!(matches!(state.handle_key(Key::Tab), Outcome::ScreenChanged));
        assert_eq!(state.screen, Screen::Nodes);
        assert_eq!(state.selected, 0);
        assert!(state.detail.is_empty());
        assert!(state.message.is_empty());
        assert!(state.content_search.is_none());

        assert!(matches!(
            state.handle_key(Key::BackTab),
            Outcome::ScreenChanged
        ));
        assert_eq!(state.screen, Screen::Approvals);

        assert!(matches!(
            state.handle_key(Key::Char('6')),
            Outcome::ScreenChanged
        ));
        assert_eq!(state.screen, Screen::Content);
    }

    #[test]
    fn selection_moves_and_clamps() {
        let mut state = UiState::new("local".into(), Screen::Nodes, false);
        state.rows = vec![member("a"), member("b"), member("c")];
        state.handle_key(Key::Char('j'));
        assert_eq!(state.selected, 1);
        state.handle_key(Key::Down);
        assert_eq!(state.selected, 2);
        state.handle_key(Key::Char('j'));
        assert_eq!(state.selected, 2);
        state.handle_key(Key::Char('k'));
        assert_eq!(state.selected, 1);
        state.handle_key(Key::Up);
        assert_eq!(state.selected, 0);
        state.handle_key(Key::Up);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn owner_k_opens_enroll_input_instead_of_moving_selection() {
        let mut state = UiState::new("local".into(), Screen::Owner, false);
        state.rows = vec![member("a"), member("b")];
        state.selected = 1;
        assert!(matches!(state.handle_key(Key::Char('k')), Outcome::Handled));
        assert_eq!(state.selected, 1);
        assert!(matches!(
            state.mode,
            Mode::Text {
                purpose: TextPurpose::EnrollKey,
                ..
            }
        ));
    }

    #[test]
    fn help_overlay_opens_scrolls_and_closes() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        assert!(matches!(state.handle_key(Key::Char('?')), Outcome::Handled));
        assert!(state.help_open);
        state.handle_key(Key::PageDown);
        assert!(state.help_scroll > 0);
        let before = state.help_scroll;
        state.handle_key(Key::Char('k'));
        assert_eq!(state.help_scroll, before - 1);
        state.handle_key(Key::Escape);
        assert!(!state.help_open);
        state.handle_key(Key::Char('?'));
        assert!(matches!(state.handle_key(Key::Char('q')), Outcome::Handled));
        assert!(!state.help_open);
    }

    #[test]
    fn error_popup_shows_full_error_and_closes_before_quit() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        state.viewport_width = 40;
        state.viewport_height = 10;
        state.error = Some(
            "HTTP 400 invalid_request: long error text that needs wrapping and scrolling to the end"
                .repeat(3),
        );
        assert!(matches!(state.handle_key(Key::Char('E')), Outcome::Handled));
        assert!(state.error_open);
        state.handle_key(Key::PageDown);
        assert!(state.error_scroll > 0);
        state.handle_key(Key::Home);
        assert_eq!(state.error_scroll, 0);
        state.handle_key(Key::Escape);
        assert!(!state.error_open);
        assert!(matches!(state.handle_key(Key::Escape), Outcome::Quit));
    }

    #[test]
    fn text_input_submits_and_cancels() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        state.handle_key(Key::Char('/'));
        assert!(matches!(
            state.mode,
            Mode::Text {
                purpose: TextPurpose::ContentSearch,
                ..
            }
        ));
        state.handle_key(Key::Char('a'));
        state.handle_key(Key::Char('b'));
        state.handle_key(Key::Backspace);
        match state.handle_key(Key::Enter) {
            Outcome::SubmitText { purpose, value } => {
                assert!(matches!(purpose, TextPurpose::ContentSearch));
                assert_eq!(value, "a");
            }
            _ => panic!("expected text submission"),
        }
        assert!(matches!(state.mode, Mode::Normal));

        state.handle_key(Key::Char('/'));
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        assert_eq!(state.error.as_deref(), Some("入力が空です"));
        assert!(matches!(state.mode, Mode::Normal));

        state.handle_key(Key::Char('/'));
        state.handle_key(Key::Char('x'));
        assert!(matches!(state.handle_key(Key::Escape), Outcome::Handled));
        assert!(matches!(state.mode, Mode::Normal));
    }

    #[test]
    fn confirm_mode_reports_yes_and_no_and_handles_cancel() {
        let mut state = UiState::new("local".into(), Screen::Owner, false);
        state.handle_key(Key::Char('e'));
        assert!(matches!(state.mode, Mode::Confirm { .. }));
        match state.handle_key(Key::Char('y')) {
            Outcome::ConfirmYes(Pending::ToggleEnforce { enforce }) => assert!(enforce),
            _ => panic!("expected enforce confirmation"),
        }
        assert!(matches!(state.mode, Mode::Normal));

        state.handle_key(Key::Char('e'));
        assert!(matches!(state.handle_key(Key::Char('n')), Outcome::Handled));
        assert_eq!(state.message, "キャンセルしました");
        assert!(matches!(state.mode, Mode::Normal));

        state.mode = Mode::Confirm {
            title: "t".into(),
            summary: "s".into(),
            yes_label: "yes",
            no_label: Some("no"),
            yes: Pending::RotateRecovery,
            no: None,
        };
        assert!(matches!(state.handle_key(Key::Escape), Outcome::Handled));
        assert!(matches!(state.mode, Mode::Normal));
    }

    #[test]
    fn retirement_confirmation_no_runs_dismiss_pending() {
        let mut state = UiState::new("local".into(), Screen::Nodes, false);
        state.rows = vec![row(RowAction::PendingRetirement {
            certificate_id: "cert".into(),
            target: "target".into(),
            issuer: "issuer".into(),
        })];
        state.handle_key(Key::Enter);
        assert!(matches!(state.mode, Mode::Confirm { .. }));
        match state.handle_key(Key::Char('n')) {
            Outcome::ConfirmNo(Pending::ResolveRetirement { id, confirm }) => {
                assert_eq!(id, "cert");
                assert!(!confirm);
            }
            _ => panic!("expected dismiss retirement"),
        }
    }

    #[test]
    fn content_search_escape_clears_search_before_quitting() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        state.content_search = Some("needle".into());
        assert!(matches!(state.handle_key(Key::Escape), Outcome::Reload));
        assert!(state.content_search.is_none());
        assert!(matches!(state.handle_key(Key::Escape), Outcome::Quit));
    }

    #[test]
    fn content_and_app_actions_needing_network_are_left_to_app() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        for key in [
            Key::Char('n'),
            Key::Char('e'),
            Key::Char('a'),
            Key::Char('c'),
            Key::Char('m'),
            Key::Char('d'),
            Key::Char('h'),
            Key::Char('u'),
            Key::Enter,
        ] {
            assert!(
                matches!(state.handle_key(key), Outcome::Unhandled),
                "{key:?}"
            );
        }
        state.screen = Screen::Apps;
        state.rows = vec![row(RowAction::App {
            app_id: "a".into(),
            app: serde_json::json!({}),
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Unhandled));
    }

    #[test]
    fn superseded_provider_is_not_an_approval_target() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        state.rows = vec![row(RowAction::Provider {
            provider_id: "p".into(),
            name: "wiki/outline".into(),
            status: "superseded".into(),
            replace: false,
            manifest_digest: "ab".repeat(32),
            tombstoned: false,
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        assert!(matches!(state.mode, Mode::Normal));
        assert!(state.message.contains("superseded"));

        state.screen = Screen::Apps;
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        assert!(matches!(state.mode, Mode::Normal));
    }

    #[test]
    fn connection_approval_carries_the_explicit_replace_choice() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        let expected = BTreeMap::from([("wiki/outline".to_owned(), "cd".repeat(32))]);
        state.rows = vec![row(RowAction::Connection {
            connection_id: "c".into(),
            name: "Harmion Wiki".into(),
            status: "pending".into(),
            replace: true,
            offer_display: "grants:\n  call_patterns: wiki/*（ワイルドカード wiki/* は委譲: test）"
                .into(),
            expected_manifest_digests: expected.clone(),
            tombstoned: false,
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        match &state.mode {
            Mode::Confirm { summary, .. } => {
                assert!(summary.contains("置き換え"), "{summary}");
                assert!(summary.contains("call_patterns: wiki/*"), "{summary}");
                assert!(summary.contains("expected_manifest_digests"), "{summary}");
            }
            _ => panic!("expected confirmation"),
        }
        match state.handle_key(Key::Char('y')) {
            Outcome::ConfirmYes(Pending::ConnectDecide {
                allow,
                replace,
                expected_manifest_digests,
                ..
            }) => {
                assert!(allow);
                assert!(replace);
                assert_eq!(expected_manifest_digests, expected);
            }
            _ => panic!("expected connection approval"),
        }
    }

    #[test]
    fn connection_approval_warns_on_tombstoned_provider_and_keeps_pending() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        state.rows = vec![row(RowAction::Connection {
            connection_id: "c".into(),
            name: "Harmion Wiki".into(),
            status: "pending".into(),
            replace: false,
            offer_display: "connection_id: c".into(),
            expected_manifest_digests: Default::default(),
            tombstoned: true,
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        match &state.mode {
            Mode::Confirm { title, summary, .. } => {
                assert!(
                    summary.contains(display::APPROVE_TOMBSTONE_NOTICE),
                    "{summary}"
                );
                assert!(title.contains("Harmion Wiki"), "{title}");
            }
            _ => panic!("expected confirmation"),
        }
        match state.handle_key(Key::Char('y')) {
            Outcome::ConfirmYes(Pending::ConnectDecide {
                connection_id,
                allow,
                replace,
                expected_manifest_digests,
            }) => {
                assert_eq!(connection_id, "c");
                assert!(allow);
                assert!(!replace);
                assert!(expected_manifest_digests.is_empty());
            }
            _ => panic!("expected connection approval"),
        }
    }

    #[test]
    fn connection_confirmation_sanitizes_untrusted_names() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        let expected = BTreeMap::from([("wiki/\u{202e}bad\nname".to_owned(), "cd".repeat(32))]);
        state.rows = vec![row(RowAction::Connection {
            connection_id: "c\u{1b}[31m".into(),
            name: "Harmion\u{1b}[31m\u{202e}\nstatus: forged".into(),
            status: "pending".into(),
            replace: false,
            offer_display: "connection_id: c".into(),
            expected_manifest_digests: expected,
            tombstoned: true,
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        match &state.mode {
            Mode::Confirm { title, summary, .. } => {
                for text in [title, summary] {
                    assert!(!text.contains('\u{1b}'), "{text:?}");
                    assert!(!text.contains('\u{202e}'), "{text:?}");
                }
                assert!(
                    !summary.lines().any(|line| line == "status: forged"),
                    "{summary}"
                );
                assert!(
                    summary.contains(&display::sanitize_untrusted("wiki/\u{202e}bad\nname")),
                    "{summary}"
                );
            }
            _ => panic!("expected confirmation"),
        }
        assert!(matches!(
            state.handle_key(Key::Char('y')),
            Outcome::ConfirmYes(Pending::ConnectDecide { .. })
        ));
    }

    #[test]
    fn provider_approval_fixes_the_observed_digest_and_warns_on_tombstone() {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        let digest = "ef".repeat(32);
        state.rows = vec![row(RowAction::Provider {
            provider_id: "p".into(),
            name: "wiki/outline".into(),
            status: "pending".into(),
            replace: true,
            manifest_digest: digest.clone(),
            tombstoned: true,
        })];
        assert!(matches!(state.handle_key(Key::Enter), Outcome::Handled));
        match &state.mode {
            Mode::Confirm { summary, .. } => {
                assert!(summary.contains(&digest), "{summary}");
                assert!(summary.contains("tombstone"), "{summary}");
                assert!(summary.contains("置き換え"), "{summary}");
            }
            _ => panic!("expected confirmation"),
        }
        match state.handle_key(Key::Char('y')) {
            Outcome::ConfirmYes(Pending::ApproveProvider {
                provider_id,
                expected_manifest_digest,
                replace,
                tombstoned,
                ..
            }) => {
                assert_eq!(provider_id, "p");
                assert_eq!(expected_manifest_digest, digest);
                assert!(replace);
                assert!(tombstoned);
            }
            _ => panic!("expected provider approval"),
        }
    }

    #[test]
    fn provider_revoke_confirmation_explains_tombstone() {
        let mut state = UiState::new("local".into(), Screen::Apps, false);
        state.rows = vec![row(RowAction::Provider {
            provider_id: "p".into(),
            name: "wiki/outline".into(),
            status: "approved".into(),
            replace: false,
            manifest_digest: "ab".repeat(32),
            tombstoned: false,
        })];
        assert!(matches!(state.handle_key(Key::Char('v')), Outcome::Handled));
        match &state.mode {
            Mode::Confirm { summary, .. } => {
                assert!(summary.contains("tombstone"), "{summary}");
                assert!(summary.contains("pending"), "{summary}");
            }
            _ => panic!("expected revoke confirmation"),
        }
        match state.handle_key(Key::Char('y')) {
            Outcome::ConfirmYes(Pending::RevokeProvider { provider_id, name }) => {
                assert_eq!(provider_id, "p");
                assert_eq!(name, "wiki/outline");
            }
            _ => panic!("expected revoke"),
        }
    }
}
