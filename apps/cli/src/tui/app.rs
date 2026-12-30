use crate::display;
use crate::tui::state::{
    Key, Mode, Outcome, Pending, Row, RowAction, Screen, TextPurpose, UiState,
};
use crate::tui::terminal::ScreenTerminal;
use crate::tui::util::{
    TempFile, attribute_document, attribute_edit_fields, change_summary, contains_conflict_markers,
    parse_editor_command, parse_screen, restore_fields, search_row, temp_file_path, write_private,
};
use crate::{Cli, ManagementClient, OwnerCli, Result, SshSigner, read_owner_only_file};
use harmion_client::{
    OwnerSigner,
    protocol::{
        self, Command, ConflictView, ReadView, RequestId, SaveRequest,
        connect::ConnectionApproval,
        domain::{ContentId, Field, UpdateId, Value},
        hex,
        query::{Condition, QueryCursor},
        resolution::{MergeInputRequest, MergePart, MergePlan},
        search::SearchCursor,
    },
};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) struct App {
    management: ManagementClient,
    owner: OwnerCli,
    pub(crate) state: UiState,
    content_next: Option<QueryCursor>,
    content_search_next: Option<SearchCursor>,
}

impl App {
    pub(crate) async fn new(cli: &Cli, directory: Option<&Path>) -> Result<Self> {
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
            crate::cli::Command::Tui { screen } => parse_screen(screen.as_deref()),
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
        let mut state = UiState::new(cli_label, initial_screen, owner.enforce);
        if let Ok(size) = crossterm::terminal::size() {
            state.viewport_width = size.0;
            state.viewport_height = size.1;
        }
        Ok(Self {
            management,
            owner,
            state,
            content_next: None,
            content_search_next: None,
        })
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

    pub(crate) async fn load(&mut self) {
        self.state.error = None;
        self.state.error_open = false;
        self.state.error_scroll = 0;
        self.state.rows.clear();
        self.state.detail.clear();
        self.state.detail_scroll = 0;
        match self.load_rows().await {
            Ok((rows, detail)) => {
                self.state.rows = rows;
                self.state.detail = detail;
                if self.state.selected >= self.state.rows.len() {
                    self.state.selected = self.state.rows.len().saturating_sub(1);
                }
            }
            Err(error) => {
                self.state.set_error(display::format_error(error.as_ref()));
                self.state.selected = 0;
            }
        }
    }

    async fn load_rows(&mut self) -> Result<(Vec<Row>, String)> {
        match self.state.screen {
            Screen::Approvals => {
                let connections = self.management.call("connect-list", &[]).await?;
                let providers = self.management.call("interpreter-list", &[]).await?;
                let approved_names = approved_provider_names(&providers);
                let tombstoned_names = display::tombstones(&providers);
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
                        let name =
                            display::sanitize_untrusted(connection["name"].as_str().unwrap_or("?"));
                        let provider_names = display::connection_provider_names(connection);
                        let display_provider_names = provider_names
                            .iter()
                            .map(|name| display::sanitize_untrusted(name))
                            .collect::<Vec<_>>();
                        let expected_manifest_digests =
                            display::expected_manifest_digests(&provider_names, &providers);
                        let replace = provider_names
                            .iter()
                            .any(|name| approved_names.contains(name))
                            || !expected_manifest_digests.is_empty();
                        let tombstoned = provider_names
                            .iter()
                            .any(|name| tombstoned_names.contains(name));
                        let offer_display = display::format_connection_offer(connection);
                        let detail = connection_detail(offer_display.clone(), tombstoned);
                        let status = display::sanitize_untrusted(&status);
                        rows.push(Row {
                            title: format!("[接続] {}  {status}", name),
                            subtitle: format!(
                                "{}…  provider: {}",
                                display::sanitize_untrusted(&id)
                                    .chars()
                                    .take(16)
                                    .collect::<String>(),
                                if display_provider_names.is_empty() {
                                    "-".into()
                                } else {
                                    display_provider_names.join(", ")
                                }
                            ),
                            detail,
                            action: RowAction::Connection {
                                connection_id: id,
                                name,
                                status,
                                replace,
                                offer_display,
                                expected_manifest_digests,
                                tombstoned,
                            },
                        });
                    }
                }
                if let Some(list) = providers["providers"].as_array() {
                    for provider in list {
                        let status = provider["status"].as_str().unwrap_or("").to_owned();
                        if status != "pending" {
                            continue;
                        }
                        let id = provider["provider_id"].as_str().unwrap_or("").to_owned();
                        let raw_name = provider["name"].as_str().unwrap_or("?");
                        let name = display::sanitize_untrusted(raw_name);
                        let replace = approved_names.contains(raw_name);
                        let manifest_digest = provider["manifest_digest"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned();
                        let tombstoned =
                            provider["tombstone"] == true || tombstoned_names.contains(raw_name);
                        let mut detail = display::format_provider_summary(provider);
                        if tombstoned {
                            detail.push('\n');
                            detail.push_str(display::APPROVE_TOMBSTONE_NOTICE);
                        }
                        let status = display::sanitize_untrusted(&status);
                        rows.push(Row {
                            title: format!("[Provider] {}  {status}", name),
                            subtitle: format!(
                                "{}…  owner={} digest={}…{}",
                                display::sanitize_untrusted(&id)
                                    .chars()
                                    .take(16)
                                    .collect::<String>(),
                                display::owner_display(provider),
                                display::short_id(&manifest_digest),
                                if tombstoned { "  [tombstone]" } else { "" }
                            ),
                            detail,
                            action: RowAction::Provider {
                                provider_id: id,
                                name,
                                status,
                                replace,
                                manifest_digest,
                                tombstoned,
                            },
                        });
                    }
                }
                Ok((
                    rows,
                    "承認待ちの接続とProvider。Enter で承認/拒否、v で revoke、i で詳細。".into(),
                ))
            }
            Screen::Nodes => {
                let members = self.management.call("members", &[]).await?;
                let mut rows = Vec::new();
                if let Some(list) = members["members"].as_array() {
                    for member in list {
                        let node = member["node_id"].as_str().unwrap_or("").to_owned();
                        let state =
                            display::sanitize_untrusted(member["state"].as_str().unwrap_or(""));
                        let node_display = display::sanitize_untrusted(&node);
                        rows.push(Row {
                            title: format!(
                                "ノード {}…  [{state}]",
                                node_display.chars().take(16).collect::<String>()
                            ),
                            subtitle: node_display,
                            detail: String::new(),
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
                        let id_display = display::sanitize_untrusted(&id);
                        let issuer_display = display::sanitize_untrusted(&issuer);
                        let target_display = display::sanitize_untrusted(&target);
                        rows.push(Row {
                            title: format!(
                                "[保留退役] 対象 {}…",
                                target_display.chars().take(16).collect::<String>()
                            ),
                            subtitle: format!(
                                "証明 {}… 発行者 {}…",
                                id_display.chars().take(12).collect::<String>(),
                                issuer_display.chars().take(12).collect::<String>()
                            ),
                            detail: String::new(),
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
                let tombstoned_names = display::tombstones(&providers);
                let approved_names = approved_provider_names(&providers);
                let mut rows = Vec::new();
                if let Some(list) = apps["apps"].as_array() {
                    for app in list {
                        if app["internal"] == true {
                            continue;
                        }
                        let id = app["app_id"].as_str().unwrap_or("").to_owned();
                        let name = display::sanitize_untrusted(app["name"].as_str().unwrap_or("-"));
                        let id_display = display::sanitize_untrusted(&id);
                        let revoked = app["revoked"] == true;
                        let grants_display = display::format_grant_json(&app["grants"]);
                        let grants_brief = display::format_grant_brief(&app["grants"]);
                        rows.push(Row {
                            title: format!(
                                "アプリ {}  {}  {}",
                                id_display.chars().take(16).collect::<String>(),
                                name,
                                if revoked { "失効" } else { "有効" }
                            ),
                            subtitle: format!("grants: {grants_brief}"),
                            detail: format!("grants:\n{grants_display}"),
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
                        let raw_name = provider["name"].as_str().unwrap_or("?");
                        let raw_status = provider["status"].as_str().unwrap_or("");
                        let name = display::sanitize_untrusted(raw_name);
                        let status = display::sanitize_untrusted(raw_status);
                        let replace = raw_status == "pending" && approved_names.contains(raw_name);
                        let manifest_digest = provider["manifest_digest"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned();
                        let tombstoned =
                            provider["tombstone"] == true || tombstoned_names.contains(raw_name);
                        let reads = provider["reads"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Json::as_str)
                                    .map(display::sanitize_untrusted)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .filter(|reads| !reads.is_empty())
                            .unwrap_or_else(|| "なし".into());
                        let mut detail = display::format_provider_summary(provider);
                        if tombstoned {
                            detail.push('\n');
                            detail.push_str(display::APPROVE_TOMBSTONE_NOTICE);
                        }
                        rows.push(Row {
                            title: format!("[Provider] {}  {status}", name),
                            subtitle: format!(
                                "owner={} digest={}… reads={} max_concurrency={} connected={}{}",
                                display::owner_display(provider),
                                display::short_id(&manifest_digest),
                                reads,
                                provider["max_concurrency"].as_u64().unwrap_or(0),
                                provider["connected"] == true,
                                if tombstoned { "  [tombstone]" } else { "" }
                            ),
                            detail,
                            action: RowAction::Provider {
                                provider_id: id,
                                name,
                                status,
                                replace,
                                manifest_digest,
                                tombstoned,
                            },
                        });
                    }
                }
                Ok((
                    rows,
                    "アプリを選んで Enter すると grants JSON を $EDITOR で編集できます。Provider は Enter で承認、v で revoke、i で詳細。".into(),
                ))
            }
            Screen::Owner => {
                let status = self.management.owner_status().await?;
                self.owner.set_status(&status);
                self.state.enforce = self.owner.enforce;
                let mut rows = Vec::new();
                if let Some(list) = status["credentials"].as_array() {
                    for credential in list {
                        let id = credential["id"].as_str().unwrap_or("").to_owned();
                        let label =
                            display::sanitize_untrusted(credential["label"].as_str().unwrap_or(""));
                        let revoked = credential["revoked"] == true;
                        let last = display::sanitize_untrusted(
                            credential["last_used_at"].as_str().unwrap_or("-"),
                        );
                        let id_display = display::sanitize_untrusted(&id);
                        let fingerprint = display::sanitize_untrusted(
                            credential["fingerprint"].as_str().unwrap_or(""),
                        );
                        rows.push(Row {
                            title: format!(
                                "{}の鍵 {}  {}  {}",
                                label,
                                id_display.chars().take(16).collect::<String>(),
                                fingerprint,
                                if revoked { "失効" } else { "有効" }
                            ),
                            subtitle: format!("最終使用: {last}"),
                            detail: String::new(),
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
                        let seq = display::sanitize_untrusted(entry["seq"].as_str().unwrap_or(""));
                        let operation =
                            display::sanitize_untrusted(entry["operation"].as_str().unwrap_or(""));
                        let result =
                            display::sanitize_untrusted(entry["result"].as_str().unwrap_or(""));
                        let at = display::sanitize_untrusted(entry["at"].as_str().unwrap_or(""));
                        let actor =
                            display::sanitize_untrusted(entry["actor"].as_str().unwrap_or(""));
                        let target =
                            display::sanitize_untrusted(entry["target"].as_str().unwrap_or("-"));
                        let details = format!(
                            "#{seq} {operation} -> {result}\n時刻: {at}\n実行者: {actor}\n対象: {target}\n引数: {}\ncredential: {}\nchallenge: {}\nsession: {}\nentry_hash: {}",
                            display::sanitize_untrusted(
                                entry["args_sha256"].as_str().unwrap_or("-")
                            ),
                            display::sanitize_untrusted(
                                entry["credential"].as_str().unwrap_or("-")
                            ),
                            display::sanitize_untrusted(entry["challenge"].as_str().unwrap_or("-")),
                            display::sanitize_untrusted(entry["session"].as_str().unwrap_or("-")),
                            display::sanitize_untrusted(
                                entry["entry_hash"].as_str().unwrap_or("-")
                            ),
                        );
                        rows.push(Row {
                            title: format!("[監査] #{seq} {operation} -> {result}"),
                            subtitle: format!("{at} {actor} 対象 {target}"),
                            detail: String::new(),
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
                    self.state.export_result
                ),
            )),
            Screen::Content => {
                if let Some(query) = self.state.content_search.clone() {
                    let page = self
                        .management
                        .search(&query, None, Condition::And(vec![]), 32)
                        .await?;
                    let page =
                        protocol::search::decode_page(&page).map_err(|_| "検索結果が不正です")?;
                    self.content_search_next = page.next;
                    self.content_next = None;
                    let rows = page.items.iter().map(search_row).collect();
                    return Ok((
                        rows,
                        format!("検索: {}", display::sanitize_untrusted(&query)),
                    ));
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
                        let preview = display::sanitize_untrusted(&preview);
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
                            detail: String::new(),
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
            self.state.message = "次のページはありません".into();
            return Ok(());
        };
        let page = self.management.query_next(cursor, 32).await?;
        let views = decode_page(&page)?;
        self.content_next = next_cursor(&page)?;
        let start = self.state.rows.len();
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
            let preview = display::sanitize_untrusted(&preview);
            self.state.rows.push(Row {
                title: format!(
                    "{}  {}",
                    hex(&id.0).chars().take(16).collect::<String>(),
                    preview
                ),
                subtitle: "続き".into(),
                detail: String::new(),
                action: RowAction::Content { content: id },
            });
        }
        self.state.selected = start.min(self.state.rows.len().saturating_sub(1));
        Ok(())
    }

    async fn load_content_search_next(&mut self) -> Result<()> {
        let Some(cursor) = self.content_search_next else {
            self.state.message = "次のページはありません".into();
            return Ok(());
        };
        let page = self.management.search_next(cursor, 32).await?;
        let page = protocol::search::decode_page(&page).map_err(|_| "検索結果が不正です")?;
        self.content_search_next = page.next;
        let start = self.state.rows.len();
        for item in &page.items {
            self.state.rows.push(search_row(item));
        }
        self.state.selected = start.min(self.state.rows.len().saturating_sub(1));
        Ok(())
    }

    async fn execute(&mut self, pending: Pending) -> Result<String> {
        match pending {
            Pending::ConnectDecide {
                connection_id,
                allow,
                replace,
                expected_manifest_digests,
            } => {
                let expected_manifest_digests = replace.then_some(expected_manifest_digests);
                let body = serde_json::to_vec(&ConnectionApproval {
                    connection_id,
                    allow,
                    replace,
                    expires_at: None,
                    expected_manifest_digests,
                })?;
                let _ = self.owner_call("connect-approve", &body, None).await?;
                Ok(if allow {
                    "接続要求を承認しました".into()
                } else {
                    "接続要求を拒否しました".into()
                })
            }
            Pending::ApproveProvider {
                provider_id,
                name,
                expected_manifest_digest,
                replace,
                tombstoned,
            } => {
                let provider = protocol::unhex::<32>(&provider_id)?;
                let request = protocol::interpreter::InterpreterApproveRequest {
                    provider_id: protocol::interpreter::ProviderId(provider),
                    expected_manifest_digest,
                    replace,
                };
                protocol::interpreter::validate_interpreter_approve_request(&request)
                    .map_err(|_| "Provider 承認要求が不正です")?;
                let body = serde_json::to_vec(&request)?;
                let _ = self
                    .owner_call("interpreter-approve", &body, Some(provider))
                    .await?;
                let name = display::sanitize_untrusted(&name);
                Ok(if tombstoned {
                    format!("Provider「{name}」を承認し、名前の tombstone を解除しました")
                } else {
                    format!("Provider「{name}」を承認しました")
                })
            }
            Pending::RevokeProvider { provider_id, name } => {
                let provider = protocol::unhex::<32>(&provider_id)?;
                let body = serde_json::to_vec(&protocol::interpreter::InterpreterRevokeRequest {
                    provider_id: protocol::interpreter::ProviderId(provider),
                })?;
                let _ = self
                    .owner_call("interpreter-revoke", &body, Some(provider))
                    .await?;
                let name = display::sanitize_untrusted(&name);
                Ok(format!(
                    "Provider「{name}」を revoke しました。名前「{name}」に tombstone が立ち、同名の再登録は承認待ち (pending) になります"
                ))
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
                self.state.enforce = enforce;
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
                        display::sanitize_untrusted(result["recovery_code"].as_str().unwrap_or(""))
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
                    display::sanitize_untrusted(result["recovery_code"].as_str().unwrap_or(""))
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
                    display::sanitize_untrusted(result["recovery_code"].as_str().unwrap_or(""))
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
                self.state.export_result = format!("Export 完了: {}", result);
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
                self.state.message = message;
                self.state.error = None;
                self.load().await;
            }
            Err(error) => {
                self.state.set_error(display::format_error(error.as_ref()));
            }
        }
    }

    async fn edit_text(
        &mut self,
        initial: &str,
        extension: &str,
        terminal: &mut ScreenTerminal,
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
                self.state.set_error(display::format_client_error(&error));
                return Ok(());
            }
        };
        if !conflict.deleted {
            self.state.message = "削除されていません".into();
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
        self.state.set_confirm(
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

    pub(crate) async fn handle_key(
        &mut self,
        key: Key,
        terminal: &mut ScreenTerminal,
    ) -> Result<bool> {
        let (width, height) = terminal.size()?;
        self.state.viewport_width = width;
        self.state.viewport_height = height;
        match self.state.handle_key(key) {
            Outcome::Handled => return Ok(true),
            Outcome::Quit => return Ok(false),
            Outcome::Unhandled => {}
            Outcome::ScreenChanged => {
                self.content_next = None;
                self.content_search_next = None;
                self.load().await;
                return Ok(true);
            }
            Outcome::Reload => {
                self.load().await;
                return Ok(true);
            }
            Outcome::SubmitText { purpose, value } => {
                self.finish_text(purpose, value).await;
                return Ok(true);
            }
            Outcome::ConfirmYes(pending) | Outcome::ConfirmNo(pending) => {
                self.run_pending(pending).await;
                return Ok(true);
            }
        }

        match key {
            Key::Char('i') if matches!(self.state.screen, Screen::Approvals | Screen::Apps) => {
                let Some(RowAction::Provider { provider_id, .. }) = self.state.selected_action()
                else {
                    self.state.message = "詳細を表示する Provider を選択してください".into();
                    return Ok(true);
                };
                let provider = protocol::unhex::<32>(&provider_id)?;
                let request = protocol::interpreter::DescribeRequest {
                    provider_id: Some(protocol::interpreter::ProviderId(provider)),
                    name: None,
                };
                match self.management.interpreter_describe(&request).await {
                    Ok(value) => {
                        self.state.detail = display::format_provider_description(&value);
                        self.state.detail_scroll = 0;
                        self.state.message.clear();
                    }
                    Err(error) => {
                        self.state.set_error(display::format_client_error(&error));
                    }
                }
            }
            Key::Char('n') if self.state.screen == Screen::Content => {
                let result = if self.state.content_search.is_some() {
                    self.load_content_search_next().await
                } else {
                    self.load_content_next().await
                };
                if let Err(error) = result {
                    self.state.set_error(display::format_error(error.as_ref()));
                }
            }
            Key::Char('e') | Key::Enter if self.state.screen == Screen::Content => {
                let Some(RowAction::Content { content }) = self.state.selected_action() else {
                    return Ok(true);
                };
                if matches!(key, Key::Enter) {
                    match self.fetch_view(content).await {
                        Ok(view) => {
                            self.state.detail = format!(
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
                            self.state.detail_scroll = 0;
                            self.state.message.clear();
                        }
                        Err(error) => self.state.set_error(display::format_error(error.as_ref())),
                    }
                    return Ok(true);
                }
                let view = match self.fetch_view(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                let text = match self.edit_text(&view.content.body, "txt", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                if text == view.content.body {
                    self.state.message = "変更がありません".into();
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
                self.state.set_confirm(
                    "Content 保存",
                    format!("Content {} の本文を保存します。", hex(&content.0)),
                    "保存",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('a') if self.state.screen == Screen::Content => {
                let Some(content) = self.state.selected_content() else {
                    return Ok(true);
                };
                let view = match self.fetch_view(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                let initial = match attribute_document(&view) {
                    Ok(document) => document,
                    Err(error) => {
                        self.state.set_error(error);
                        return Ok(true);
                    }
                };
                let edited = match self.edit_text(&initial, "json", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                let fields = match attribute_edit_fields(&view, &edited) {
                    Ok(fields) => fields,
                    Err(error) => {
                        self.state
                            .set_error(format!("属性/kind JSON が不正です: {error}"));
                        return Ok(true);
                    }
                };
                if fields.is_empty() {
                    self.state.message = "変更がありません".into();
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
                self.state.set_confirm(
                    "属性/kind 保存",
                    format!("Content {}: {summary}", hex(&content.0)),
                    "保存",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('c') if self.state.screen == Screen::Content => {
                let Some(RowAction::Content { content }) = self.state.selected_action() else {
                    return Ok(true);
                };
                let conflict: ConflictView = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_client_error(&error));
                        return Ok(true);
                    }
                };
                let Some(body_candidates) = conflict.candidates.get(&Field::Body) else {
                    self.state.message = "body の競合はありません".into();
                    return Ok(true);
                };
                if body_candidates.len() <= 1 {
                    self.state.message = "body の競合はありません".into();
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
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                let replaces = body_candidates
                    .iter()
                    .flat_map(|candidate| candidate.versions.iter().copied())
                    .collect();
                let changes = BTreeMap::from([(
                    Field::Body,
                    harmion_client::protocol::domain::Change {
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
                self.state.detail = format!("body 候補:\n{detail}");
                self.state.detail_scroll = 0;
                self.state.set_confirm(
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
            Key::Char('m') if self.state.screen == Screen::Content => {
                let Some(content) = self.state.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_client_error(&error));
                        return Ok(true);
                    }
                };
                let Some(candidates) = conflict.candidates.get(&Field::Body) else {
                    self.state.message = "body の競合はありません".into();
                    return Ok(true);
                };
                if candidates.len() < 2 {
                    self.state.message = "body の競合はありません".into();
                    return Ok(true);
                }
                if candidates.len() > 2 {
                    self.state.message = "body 候補が3件以上あります (c で解決)".into();
                    return Ok(true);
                }
                let (Some(left), Some(right)) = (
                    candidates[0].versions.iter().next().copied(),
                    candidates[1].versions.iter().next().copied(),
                ) else {
                    self.state.message = "body 候補の版がありません".into();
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
                        self.state.message = "共通祖先がありません (c で解決)".into();
                        return Ok(true);
                    }
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                let (merged_text, had_conflicts) = merged;
                let text = match self.edit_text(&merged_text, "txt", terminal).await {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(true),
                    Err(error) => {
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                if had_conflicts && contains_conflict_markers(&text) {
                    self.state.set_error("競合マーカーが残っています");
                    return Ok(true);
                }
                let changes = BTreeMap::from([(
                    Field::Body,
                    harmion_client::protocol::domain::Change {
                        value: Value::Body(text),
                        replaces,
                    },
                )]);
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Resolve { token, changes },
                };
                self.state.set_confirm(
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
            Key::Char('d') if self.state.screen == Screen::Content => {
                let Some(content) = self.state.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_client_error(&error));
                        return Ok(true);
                    }
                };
                if conflict.deleted && !conflict.view.deletion_conflict {
                    self.state.message = "既に削除されています".into();
                    return Ok(true);
                }
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Delete {
                        token: conflict.view.edit_token,
                    },
                };
                self.state.set_confirm(
                    "Content 削除",
                    format!("Content {} を削除します。", hex(&content.0)),
                    "削除",
                    None,
                    Pending::SaveRequest { request },
                    None,
                );
            }
            Key::Char('h') if self.state.screen == Screen::Content => {
                let Some(content) = self.state.selected_content() else {
                    return Ok(true);
                };
                let conflict = match self.management.inspect(content).await {
                    Ok(view) => view,
                    Err(error) => {
                        self.state.set_error(display::format_client_error(&error));
                        return Ok(true);
                    }
                };
                if !conflict.view.deletion_conflict {
                    self.state.message = "削除競合はありません".into();
                    return Ok(true);
                }
                let request = SaveRequest {
                    request_id: RequestId(harmion_client::random_id()?),
                    content_id: content,
                    command: Command::Keep {
                        token: conflict.view.edit_token,
                    },
                };
                self.state.set_confirm(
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
            Key::Char('u') if self.state.screen == Screen::Content => {
                let Some(content) = self.state.selected_content() else {
                    return Ok(true);
                };
                self.prepare_restore(content).await?;
            }
            Key::Enter if self.state.screen == Screen::Apps => {
                let Some(RowAction::App { app_id, app }) = self.state.selected_action() else {
                    return Ok(true);
                };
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
                        self.state.set_error(display::format_error(error.as_ref()));
                        return Ok(true);
                    }
                };
                match serde_json::from_str::<protocol::ChangeGrantsRequest>(&edited) {
                    Ok(request) => {
                        let body = serde_json::to_vec(&request)?;
                        self.state.set_confirm(
                            "グラント変更",
                            format!(
                                "app_id={} revoked={} expires_at={}\n{}",
                                request.app_id,
                                request.revoked,
                                request.expires_at.as_deref().unwrap_or("keep"),
                                display::format_grant_spec(&request.grants)
                            ),
                            "変更",
                            None,
                            Pending::ChangeGrants { body },
                            None,
                        );
                    }
                    Err(error) => self
                        .state
                        .set_error(format!("グラント JSON が不正です: {error}")),
                }
            }
            _ => {}
        }
        Ok(true)
    }

    async fn finish_text(&mut self, purpose: TextPurpose, value: String) {
        if value.is_empty() {
            self.state.set_error("入力が空です");
            return;
        }
        match purpose {
            TextPurpose::EnrollKey => {
                self.state.set_confirm(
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
                        self.state.set_error("回復コードファイルが空です");
                    } else {
                        self.state.mode = Mode::Text {
                            title: "新しい所有者公開鍵ファイル".into(),
                            buffer: String::new(),
                            purpose: TextPurpose::RecoverKey { code_path: value },
                        };
                    }
                }
                Err(error) => self.state.set_error(display::format_error(error.as_ref())),
            },
            TextPurpose::RecoverKey { code_path } => {
                self.state.set_confirm(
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
                self.state.set_confirm(
                    "Export",
                    format!("全データを {value} へ Export します。"),
                    "Export",
                    None,
                    Pending::Export { path: value },
                    None,
                );
            }
            TextPurpose::ContentSearch => {
                self.state.content_search = Some(value);
                self.content_search_next = None;
                self.content_next = None;
                self.load().await;
            }
            TextPurpose::RestoreContentId => {
                let id = match protocol::unhex::<32>(&value) {
                    Ok(id) => ContentId(id),
                    Err(_) => {
                        self.state.set_error("Content ID は64桁の16進です");
                        return;
                    }
                };
                if let Err(error) = self.prepare_restore(id).await {
                    self.state.set_error(display::format_error(error.as_ref()));
                }
            }
        }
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

/// Names that already have an approved Provider. Approving a request that
/// registers one of these names must explicitly replace the current Provider.
fn approved_provider_names(providers: &Json) -> BTreeSet<String> {
    providers["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|provider| provider["status"].as_str() == Some("approved"))
        .filter_map(|provider| provider["name"].as_str())
        .map(str::to_owned)
        .collect()
}

fn next_cursor(page: &Json) -> Result<Option<QueryCursor>> {
    match page.get("next").and_then(Json::as_str) {
        Some(text) if !text.is_empty() => Ok(Some(QueryCursor(protocol::unhex::<32>(text)?))),
        _ => Ok(None),
    }
}

/// Row detail shown in the Approvals list: the sanitized offer display plus a
/// tombstone warning when any offered Provider name was previously revoked.
fn connection_detail(mut offer_display: String, tombstoned: bool) -> String {
    if tombstoned {
        offer_display.push('\n');
        offer_display.push_str(display::APPROVE_TOMBSTONE_NOTICE);
    }
    offer_display
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_row_detail_appends_tombstone_notice_only_when_tombstoned() {
        let clean = connection_detail("connection_id: c".into(), false);
        assert_eq!(clean, "connection_id: c");
        assert!(!clean.contains(display::APPROVE_TOMBSTONE_NOTICE));

        let warned = connection_detail("connection_id: c".into(), true);
        assert!(warned.starts_with("connection_id: c\n"), "{warned}");
        assert!(
            warned.contains(display::APPROVE_TOMBSTONE_NOTICE),
            "{warned}"
        );
    }
}
