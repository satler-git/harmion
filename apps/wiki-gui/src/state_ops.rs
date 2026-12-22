use super::*;

impl AppState {
    pub(super) fn active_tab(&self) -> Option<Tab> {
        let tabs = self.tabs.get();
        tabs.get(self.active.get().min(tabs.len().saturating_sub(1)))
            .cloned()
    }

    pub(super) fn active_index(&self) -> usize {
        let tabs = self.tabs.get();
        self.active.get().min(tabs.len().saturating_sub(1))
    }

    pub(super) fn active_workspace(&self) -> Option<Workspace> {
        self.active_tab().and_then(|tab| tab.workspace)
    }

    pub(super) fn ensure_workspace(&self, index: usize) {
        let Some(tab) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        if tab.workspace.is_some() || tab.error.is_some() {
            return;
        }
        let result = match (&tab.id, self.source.get_untracked()) {
            (None, _) => Err("このページの Content ID はまだ解決できていません。".to_owned()),
            (Some(id), Source::Offline) => self
                .cache
                .borrow()
                .workspaces
                .get(id)
                .cloned()
                .ok_or_else(|| "オフラインキャッシュにこのページがありません。".to_owned()),
            (Some(id), Source::Fallback) => fixture_workspace(id, &tab.title)
                .ok_or_else(|| "フォールバックにこのページのデータがありません。".to_owned()),
            (Some(_), Source::Empty) => Err("ページがありません。".to_owned()),
            (Some(id), Source::Server) => rpc("workspace", json!({ "id": id }))
                .and_then(|value| {
                    serde_json::from_value::<Workspace>(value)
                        .map_err(|error| format!("workspace の解釈に失敗: {error}"))
                })
                .map_err(|error| format!("workspace を取得できません: {error}")),
        };
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                match result {
                    Ok(workspace) => {
                        if matches!(self.source.get_untracked(), Source::Server) {
                            self.cache
                                .borrow_mut()
                                .workspaces
                                .insert(workspace.page.id.clone(), workspace.clone());
                            let _ = write_cache(&self.cache.borrow());
                        }
                        tab.title = workspace.page.title.clone();
                        tab.kind = workspace.page.content_type.clone();
                        tab.workspace = Some(workspace);
                        tab.error = None;
                    }
                    Err(error) => tab.error = Some(error),
                }
            }
        });
    }

    pub(super) fn save_active_reading_state(&self) {
        let index = self.active_index();
        let scroll = self.article_ref.scroll_offset().y;
        let outline = self.outline_active.get_untracked();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.scroll = scroll;
                tab.outline = outline;
            }
        });
    }

    pub(super) fn apply_reading_state(&self, scroll: f32, outline: usize) {
        self.outline_active.set(outline);
        let article = self.article_ref;
        let y = scroll.max(0.0).round() as i32;
        request_frame(move |_| article.scroll_to_after_layout(0, y));
    }

    pub(super) fn save_session(&self) {
        if self.snapshot {
            return;
        }
        let tabs = self
            .tabs
            .get_untracked()
            .iter()
            .filter_map(|tab| {
                tab.id.as_ref().map(|id| SessionTab {
                    id: id.clone(),
                    title: tab.title.clone(),
                    kind: tab.kind.clone(),
                    scroll: tab.scroll,
                    outline: tab.outline,
                })
            })
            .collect::<Vec<_>>();
        if tabs.is_empty() {
            return;
        }
        // The old shell only owns one window's tabs. Keep the multi-window
        // layout and closed-tab history written by the new shell instead of
        // overwriting them with empty defaults.
        let (mut windows, closed_tabs) = self
            .cache
            .borrow()
            .session
            .as_ref()
            .map(|session| (session.windows.clone(), session.closed_tabs.clone()))
            .unwrap_or_default();
        let active = self.active_index();
        if let Some(first) = windows.first_mut() {
            // The old shell is one window: write its tabs into the first saved
            // window so the new shell restores what the old shell last showed.
            first.tabs = tabs.clone();
            first.active = active;
        } else {
            windows.push(SessionWindow {
                id: 0,
                tabs: tabs.clone(),
                active,
            });
        }
        let session = SessionFile {
            tabs,
            active,
            windows,
            closed_tabs,
        };
        let mut cache = self.cache.borrow_mut();
        cache.session = Some(session);
        let _ = write_cache(&cache);
    }

    pub(super) fn restore_active_reading_state(&self) {
        if let Some(tab) = self.active_tab() {
            self.apply_reading_state(tab.scroll, tab.outline);
        }
    }

    pub(super) fn switch_tab(&self, index: usize) {
        let length = self.tabs.get_untracked().len();
        if index >= length || index == self.active_index() {
            return;
        }
        self.save_active_reading_state();
        self.tab_focus.set(false);
        let Some(target) = self.tabs.get_untracked().get(index).cloned() else {
            return;
        };
        self.active.set(index);
        self.outline_active.set(target.outline);
        self.outline_open.set(false);
        self.delete_armed.set(false);
        self.ensure_workspace(index);
        self.apply_reading_state(target.scroll, target.outline);
        self.save_session();
    }

    pub(super) fn open_summary(&self, summary: &Summary) {
        self.open_id(&summary.id, &summary.title, &summary.content_type);
    }

    pub(super) fn new_page(&self) {
        if !matches!(self.source.get_untracked(), Source::Server) {
            self.editor.update(|editor| {
                editor.error = Some("新規ページ: wiki-server に接続していません".to_owned());
            });
            return;
        }
        let value = match rpc(
            "create_page",
            json!({
                "title": "無題のページ",
                "body": "# 無題のページ\n\n",
                "tags": [],
                "aliases": [],
            }),
        ) {
            Ok(value) => value,
            Err(error) => {
                self.editor
                    .update(|editor| editor.error = Some(format!("新規ページ: {error}")));
                return;
            }
        };
        let content = match serde_json::from_value::<Content>(value) {
            Ok(content) => content,
            Err(error) => {
                self.editor.update(|editor| {
                    editor.error = Some(format!("新規ページの解釈に失敗: {error}"));
                });
                return;
            }
        };
        let summary = Summary {
            id: content.id.clone(),
            content_type: content.content_type.clone(),
            title: content.title.clone(),
            format: content.format.clone(),
            language: content.language.clone(),
            kinds: content.kinds.clone(),
            tags: content.tags.clone(),
            aliases: content.aliases.clone(),
            attributes: content.attributes.clone(),
            rev: content.rev,
            created: content.created.clone(),
            updated_label: "たった今".to_owned(),
            excerpt: "# 無題のページ".to_owned(),
            outgoing_count: Some(0),
            backlinks_count: Some(0),
            refs: 0,
        };
        self.summaries.update(|items| {
            if !items.iter().any(|item| item.id == summary.id) {
                items.insert(0, summary);
            }
        });
        self.editor.update(|editor| editor.error = None);
        self.open_id(&content.id, &content.title, &content.content_type);
    }

    pub(super) fn rename_active(&self, title: &str) {
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        let id = workspace.page.id.clone();
        let rev = workspace.page.rev;
        match rpc(
            "update_meta",
            json!({ "id": id, "rev": rev, "title": title.trim() }),
        ) {
            Ok(value) => match serde_json::from_value::<Content>(value) {
                Ok(content) => {
                    self.tabs.update(|tabs| {
                        if let Some(tab) = tabs
                            .iter_mut()
                            .find(|tab| tab.id.as_deref() == Some(id.as_str()))
                        {
                            tab.title = content.title.clone();
                            if let Some(workspace) = tab.workspace.as_mut() {
                                workspace.page = content.clone();
                                workspace.info.updated = content.updated_label.clone();
                            }
                        }
                    });
                    self.summaries.update(|items| {
                        if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                            summary.title = content.title.clone();
                            summary.rev = content.rev;
                        }
                    });
                    self.close_palette();
                }
                Err(error) => self.palette_error.set(Some(format!("解釈に失敗: {error}"))),
            },
            Err(error) => self
                .palette_error
                .set(Some(format!("変更できません: {error}"))),
        }
    }

    pub(super) fn set_tags(&self, tags: &str) {
        let Some(workspace) = self.active_workspace() else {
            return;
        };
        let id = workspace.page.id.clone();
        let rev = workspace.page.rev;
        let values = tags
            .split([',', '、'])
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        match rpc(
            "update_meta",
            json!({ "id": id, "rev": rev, "tags": values }),
        ) {
            Ok(value) => match serde_json::from_value::<Content>(value) {
                Ok(content) => {
                    self.tabs.update(|tabs| {
                        if let Some(tab) = tabs
                            .iter_mut()
                            .find(|tab| tab.id.as_deref() == Some(id.as_str()))
                            && let Some(workspace) = tab.workspace.as_mut()
                        {
                            workspace.page = content.clone();
                            workspace.info.tags = content.tags.join(", ");
                        }
                    });
                    self.summaries.update(|items| {
                        if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                            summary.tags = content.tags.clone();
                            summary.rev = content.rev;
                        }
                    });
                    self.close_palette();
                }
                Err(error) => self.palette_error.set(Some(format!("解釈に失敗: {error}"))),
            },
            Err(error) => self
                .palette_error
                .set(Some(format!("変更できません: {error}"))),
        }
    }

    pub(super) fn open_id(&self, id: &str, title: &str, kind: &str) {
        self.outline_open.set(false);
        if let Some(index) = self
            .tabs
            .get_untracked()
            .iter()
            .position(|tab| tab.id.as_deref() == Some(id))
        {
            self.switch_tab(index);
        } else {
            self.save_active_reading_state();
            let tab = Tab {
                id: Some(id.to_owned()),
                title: title.to_owned(),
                kind: kind.to_owned(),
                workspace: None,
                error: None,
                scroll: 0.0,
                outline: 0,
            };
            let index = self.tabs.get_untracked().len();
            self.tabs.update(|tabs| tabs.push(tab));
            self.active.set(index);
            self.ensure_workspace(index);
            self.apply_reading_state(0.0, 0);
        }
        self.delete_armed.set(false);
        self.push_history(Some(id.to_owned()));
        self.palette.set(None);
        self.palette_error.set(None);
        self.save_session();
    }

    pub(super) fn close_tab(&self, index: usize) {
        let mut tabs = self.tabs.get_untracked();
        if tabs.len() <= 1 || index >= tabs.len() {
            return;
        }
        self.save_active_reading_state();
        tabs.remove(index);
        let new_active = self.active.get_untracked().min(tabs.len() - 1);
        let target = tabs.get(new_active).cloned();
        self.tabs.set(tabs);
        self.active.set(new_active);
        self.delete_armed.set(false);
        self.ensure_workspace(new_active);
        if let Some(target) = target {
            self.apply_reading_state(target.scroll, target.outline);
        }
        self.save_session();
    }

    pub(super) fn close_other_tabs(&self, keep: usize) {
        let tabs = self.tabs.get_untracked();
        let Some(tab) = tabs.get(keep).cloned() else {
            return;
        };
        self.save_active_reading_state();
        self.tabs.set(vec![tab.clone()]);
        self.active.set(0);
        self.ensure_workspace(0);
        self.apply_reading_state(tab.scroll, tab.outline);
        self.save_session();
    }

    pub(super) fn close_tabs_to_right(&self, index: usize) {
        let tabs = self.tabs.get_untracked();
        if index + 1 >= tabs.len() {
            return;
        }
        self.save_active_reading_state();
        self.tabs.update(|tabs| tabs.truncate(index + 1));
        let active = self.active.get_untracked().min(index);
        self.active.set(active);
        let target = self.tabs.get_untracked().get(active).cloned();
        self.ensure_workspace(active);
        if let Some(target) = target {
            self.apply_reading_state(target.scroll, target.outline);
        }
        self.save_session();
    }

    pub(super) fn push_history(&self, id: Option<String>) {
        let Some(id) = id else { return };
        let current = self.history.get_untracked();
        let index = self.history_index.get_untracked();
        if current.get(index).is_some_and(|entry| *entry == id) {
            return;
        }
        let end = if current.is_empty() {
            0
        } else {
            (index + 1).min(current.len())
        };
        let mut next = current[..end].to_vec();
        next.push(id);
        self.history_index.set(next.len() - 1);
        self.history.set(next);
    }

    pub(super) fn back(&self) {
        let index = self.history_index.get_untracked();
        if index == 0 {
            return;
        }
        self.history_index.set(index - 1);
        self.open_history_entry();
    }

    pub(super) fn forward(&self) {
        let index = self.history_index.get_untracked();
        if index + 1 >= self.history.get_untracked().len() {
            return;
        }
        self.history_index.set(index + 1);
        self.open_history_entry();
    }

    pub(super) fn open_history_entry(&self) {
        let index = self.history_index.get_untracked();
        let Some(id) = self.history.get_untracked().get(index).cloned() else {
            return;
        };
        if let Some(tab_index) = self
            .tabs
            .get_untracked()
            .iter()
            .position(|tab| tab.id.as_deref() == Some(id.as_str()))
        {
            self.switch_tab(tab_index);
            return;
        }
        let summary = self
            .summaries
            .get_untracked()
            .into_iter()
            .find(|summary| summary.id == id);
        if let Some(summary) = summary {
            self.open_id(&summary.id, &summary.title, &summary.content_type);
        }
    }

    pub(super) fn open_palette(&self, mode: PaletteMode) {
        self.palette.set(Some(mode));
        self.palette_selected.set(0);
        self.palette_needs_focus.set(true);
        let prefill = match mode {
            PaletteMode::Rename => self.active_tab().map(|tab| tab.title).unwrap_or_default(),
            PaletteMode::Tags => self
                .active_workspace()
                .map(|workspace| workspace.page.tags.join(", "))
                .unwrap_or_default(),
            PaletteMode::Search | PaletteMode::QuickOpen => String::new(),
        };
        self.query.set(prefill);
        self.palette_error.set(None);
        self.refresh_results();
    }

    pub(super) fn close_palette(&self) {
        self.palette.set(None);
        self.palette_error.set(None);
        self.request_root_focus();
    }

    pub(super) fn on_query(&self, text: &str) {
        self.query.set(text.to_owned());
        self.palette_selected.set(0);
        self.refresh_results();
    }

    pub(super) fn refresh_results(&self) {
        let query = self.query.get_untracked();
        let mode = self.palette.get_untracked();
        match mode {
            Some(PaletteMode::QuickOpen) => {
                let needle = query.to_lowercase();
                let mut results = self
                    .summaries
                    .get_untracked()
                    .into_iter()
                    .filter(|summary| summary.is_page())
                    .filter(|summary| {
                        needle.is_empty() || summary.title.to_lowercase().contains(&needle)
                    })
                    .collect::<Vec<_>>();
                results.truncate(20);
                self.results.set(results);
                self.palette_error.set(None);
            }
            Some(PaletteMode::Search) => {
                if query.trim().is_empty() {
                    let mut results = self
                        .summaries
                        .get_untracked()
                        .into_iter()
                        .filter(|summary| summary.is_page())
                        .collect::<Vec<_>>();
                    results.truncate(20);
                    self.results.set(results);
                    self.palette_error.set(None);
                    return;
                }
                if self.source.get_untracked() == Source::Server {
                    match rpc("search", json!({ "query": query })) {
                        Ok(value) => match value.get("items").cloned() {
                            Some(items) => match serde_json::from_value::<Vec<Summary>>(items) {
                                Ok(mut results) => {
                                    results.truncate(20);
                                    self.results.set(results);
                                    self.palette_error.set(None);
                                }
                                Err(error) => {
                                    self.results.set(Vec::new());
                                    self.palette_error
                                        .set(Some(format!("検索結果の解釈に失敗: {error}")));
                                }
                            },
                            None => {
                                self.results.set(Vec::new());
                                self.palette_error
                                    .set(Some("検索結果に items がありません。".to_owned()));
                            }
                        },
                        Err(error) => {
                            self.results.set(Vec::new());
                            self.palette_error
                                .set(Some(format!("検索サーバーに接続できません: {error}")));
                        }
                    }
                } else {
                    self.results.set(Vec::new());
                    self.palette_error
                        .set(Some("検索サーバーに接続できません".to_owned()));
                }
            }
            Some(PaletteMode::Rename | PaletteMode::Tags) => {
                self.results.set(Vec::new());
                self.palette_error.set(None);
            }
            None => {}
        }
    }

    pub(super) fn open_editor(&self) {
        let Some(tab) = self.active_tab() else { return };
        let Some(id) = tab.id else {
            self.set_editor_error("Content ID がないため Neovide で開けません。".to_owned());
            return;
        };
        self.open_editor_for(&id, &tab.title);
    }

    pub(super) fn open_editor_for(&self, id: &str, title: &str) {
        let outcome = self.manager.borrow_mut().open(id, title);
        match outcome {
            Ok(outcome) => {
                self.editor.set(EditorState {
                    attached: true,
                    follow: true,
                    detail: outcome.message,
                    warning: outcome.warning,
                    error: None,
                });
                self.start_editor_watch();
            }
            Err(error) => {
                eprintln!("wiki-gui: neovide: {error}");
                self.set_editor_error(error);
            }
        }
    }

    pub(super) fn start_editor_watch(&self) {
        if self.editor_watch.get_untracked() {
            return;
        }
        self.editor_watch.set(true);
        let state = self.clone();
        set_timeout(Duration::from_secs(2), move || editor_watch_tick(&state));
    }

    pub(super) fn sync_editor_page(&self) {
        if !matches!(self.source.get_untracked(), Source::Server) {
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        let Some(id) = tab.id else { return };
        let Some(current) = tab.workspace else { return };
        let Ok(value) = rpc("workspace", json!({ "id": id })) else {
            return;
        };
        let Ok(next) = serde_json::from_value::<Workspace>(value) else {
            return;
        };
        if next.page.rev == current.page.rev {
            return;
        }
        let scroll = self.article_ref.scroll_offset().y;
        let outline = self
            .outline_active
            .get_untracked()
            .min(next.outline.len().saturating_sub(1));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs
                .iter_mut()
                .find(|tab| tab.id.as_deref() == Some(id.as_str()))
            {
                tab.title = next.page.title.clone();
                tab.kind = next.page.content_type.clone();
                tab.workspace = Some(next.clone());
                tab.error = None;
            }
        });
        self.cache
            .borrow_mut()
            .workspaces
            .insert(id.clone(), next.clone());
        let _ = write_cache(&self.cache.borrow());
        self.summaries.update(|items| {
            if let Some(summary) = items.iter_mut().find(|summary| summary.id == id) {
                summary.title = next.page.title.clone();
                summary.rev = next.page.rev;
            }
        });
        self.apply_reading_state(scroll, outline);
        notify(self, "エディタの変更を取り込みました");
    }

    pub(super) fn set_editor_error(&self, error: String) {
        let mut editor = self.editor.get_untracked();
        editor.attached = self.manager.borrow().has_server();
        editor.error = Some(error);
        editor.detail = self.manager.borrow().status_label();
        self.editor.set(editor);
    }

    pub(super) fn follow_editor(&self) {
        let editor = self.editor.get_untracked();
        if !editor.follow {
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        let Some(id) = tab.id else { return };
        let outcome = self.manager.borrow_mut().open(&id, &tab.title);
        match outcome {
            Ok(outcome) => {
                let mut editor = self.editor.get_untracked();
                editor.attached = true;
                editor.detail = outcome.message;
                editor.warning = outcome.warning;
                editor.error = None;
                self.editor.set(editor);
            }
            Err(error) => {
                let mut editor = self.editor.get_untracked();
                editor.attached = self.manager.borrow().has_server();
                editor.detail = self.manager.borrow().status_label();
                editor.error = Some(error);
                self.editor.set(editor);
            }
        }
    }

    pub(super) fn delete_content(&self, id: &str, rev: u64) {
        if !matches!(self.source.get_untracked(), Source::Server) {
            self.delete_armed.set(false);
            self.set_editor_error("削除: wiki-server に接続していません".to_owned());
            return;
        }
        if let Err(error) = rpc("delete", json!({ "id": id, "rev": rev })) {
            self.delete_armed.set(false);
            self.set_editor_error(format!("削除できません: {error}"));
            return;
        }
        self.summaries
            .update(|items| items.retain(|item| item.id != id));
        self.tabs
            .update(|tabs| tabs.retain(|tab| tab.id.as_deref() != Some(id)));
        self.delete_armed.set(false);
        notify(self, "ページを削除しました");
        if self.tabs.get_untracked().is_empty() {
            self.editor.update(|editor| {
                editor.error = Some("削除しました。タブがありません。".to_owned())
            });
        } else {
            let index = self
                .active
                .get_untracked()
                .min(self.tabs.get_untracked().len() - 1);
            self.active.set(index);
            let target = self.tabs.get_untracked().get(index).cloned();
            self.ensure_workspace(index);
            if let Some(target) = target {
                self.apply_reading_state(target.scroll, target.outline);
            }
        }
    }

    pub(super) fn refresh(&self) {
        if matches!(self.source.get_untracked(), Source::Server) {
            match load_summaries() {
                Ok(items) => self.summaries.set(items),
                Err(error) => {
                    self.editor
                        .update(|editor| editor.error = Some(format!("再読み込み: {error}")));
                }
            }
        }
        let index = self.active_index();
        let scroll = self.article_ref.scroll_offset().y;
        let outline = self.outline_active.get_untracked();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.get_mut(index) {
                tab.workspace = None;
                tab.error = None;
            }
        });
        self.ensure_workspace(index);
        self.apply_reading_state(scroll, outline);
    }

    pub(super) fn scroll_to_outline(&self, index: usize, line: usize) {
        if let Some(anchor) = self.heading_refs.borrow().get(index).copied() {
            let article = self.article_ref;
            request_frame(move |_| {
                let (Some(top), Some(heading)) = (
                    article.logical_rect().map(|rect| rect.y),
                    anchor.logical_rect().map(|rect| rect.y),
                ) else {
                    return;
                };
                // Put the heading just below the top edge instead of letting
                // `scroll_into_view` align its bottom with the viewport bottom.
                let y = (article.scroll_offset().y + heading - top - 24.0).max(0.0);
                article.scroll_to(0.0, y);
            });
            if let Some(id) = self.active_tab().and_then(|tab| tab.id)
                && let Err(error) = self.manager.borrow().goto_line(&id, line)
            {
                self.editor.update(|editor| editor.warning = Some(error));
            }
            return;
        }
        self.scroll_to_line(line);
    }

    pub(super) fn scroll_to_line(&self, line: usize) {
        let y = (line.saturating_sub(1) as f32 * 27.0) as i32;
        let article = self.article_ref;
        request_frame(move |_| article.scroll_to_after_layout(0, y));
    }

    pub(super) fn request_root_focus(&self) {
        let root = self.root;
        request_frame(move |_| root.focus());
    }
}
