use crate::display;
use crate::tui::state::{Mode, Screen, UiState, help_text};
use crate::tui::util::wrap_text;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Tabs},
};

fn selected_title(state: &UiState) -> String {
    let selected = state.selected.min(state.rows.len().saturating_sub(1))
        + usize::from(!state.rows.is_empty());
    format!(
        "{}  ({}/{})",
        state.screen.title(),
        selected.min(state.rows.len()),
        state.rows.len()
    )
}

fn visible_start(selected: usize, len: usize, height: usize) -> usize {
    if len <= height || height == 0 {
        return 0;
    }
    let selected = selected.min(len - 1);
    selected
        .saturating_sub(height / 2)
        .min(len.saturating_sub(height))
}

fn detail_text(state: &UiState) -> String {
    if state.screen == Screen::Export {
        return state.detail.clone();
    }
    let mut text = String::new();
    if let Some(row) = state.rows.get(state.selected) {
        text.push_str(&row.subtitle);
        if !row.detail.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&row.detail);
        }
    }
    if !state.detail.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&state.detail);
    }
    text
}

fn status_height(state: &UiState, width: u16, height: u16) -> u16 {
    let available = height.saturating_sub(6).max(1);
    let desired = match &state.mode {
        Mode::Normal | Mode::Text { .. } => 4,
        Mode::Confirm { title, summary, .. } => {
            let text = format!("{title}: {summary}");
            let lines = wrap_text(&text, width.max(1) as usize).len();
            (lines + 3).clamp(4, 10) as u16
        }
    };
    desired.min(available)
}

fn render_header(frame: &mut Frame, area: Rect, state: &UiState) {
    let line = Line::from(vec![
        Span::styled(
            "Harmion 管理",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            " ({})  —  {}  enforce={}",
            display::sanitize_untrusted(&state.cli_label),
            state.screen.title(),
            if state.enforce { "有効" } else { "無効" }
        )),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn render_tabs(frame: &mut Frame, area: Rect, state: &UiState) {
    let titles = Screen::ALL
        .iter()
        .map(|screen| Line::from(screen.key()))
        .collect::<Vec<_>>();
    let tabs = Tabs::new(titles)
        .select(state.screen.index())
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .divider(" ");
    frame.render_widget(tabs, area);
}

fn render_list(frame: &mut Frame, area: Rect, state: &UiState) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(selected_title(state));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let height = inner.height as usize;
    let start = visible_start(state.selected, state.rows.len(), height);
    let lines = state
        .rows
        .iter()
        .enumerate()
        .skip(start)
        .take(height)
        .map(|(index, row)| {
            let marker = if index == state.selected { "> " } else { "  " };
            let text = format!(
                "{marker}{}  {}",
                display::sanitize_untrusted(&row.title),
                display::sanitize_untrusted(&row.subtitle)
            );
            if index == state.selected {
                Line::from(Span::styled(
                    text,
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                ))
            } else {
                Line::from(text)
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_detail(frame: &mut Frame, area: Rect, state: &mut UiState) {
    let title = if state.screen == Screen::Export {
        "Export"
    } else {
        "詳細"
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let text = detail_text(state);
    let lines = wrap_text(&text, inner.width as usize);
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    state.detail_scroll = state.detail_scroll.min(max_scroll);
    let rendered = lines.into_iter().map(Line::from).collect::<Vec<_>>();
    let paragraph =
        Paragraph::new(rendered).scroll((state.detail_scroll.min(u16::MAX as usize) as u16, 0));
    frame.render_widget(paragraph, inner);
}

fn render_status(frame: &mut Frame, area: Rect, state: &UiState) {
    let (text, color) = match &state.mode {
        Mode::Normal => {
            if let Some(error) = &state.error {
                (format!("エラー: {error}"), Color::Red)
            } else if !state.message.is_empty() {
                (format!("OK: {}", state.message), Color::Green)
            } else {
                (String::new(), Color::Reset)
            }
        }
        Mode::Text { title, buffer, .. } => (
            format!("{title}: {buffer}▌\nEnter 決定  Esc キャンセル"),
            Color::Cyan,
        ),
        Mode::Confirm {
            title,
            summary,
            yes_label,
            no_label,
            ..
        } => {
            let no = no_label
                .map(|label| format!("[n] {label}  "))
                .unwrap_or_default();
            (
                format!("{title}: {summary}\n[y] {yes_label}  {no}[Esc] キャンセル"),
                Color::Yellow,
            )
        }
    };
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(color));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let lines = wrap_text(&text, inner.width as usize)
        .into_iter()
        .map(Line::from)
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(color)),
        inner,
    );
}

fn footer_text(state: &UiState) -> String {
    let mut text = state.screen.help().to_owned();
    if state.error.is_some() {
        text.push_str("  E エラー全文");
    }
    text.push_str("  ? ヘルプ");
    text
}

fn popup_area(area: Rect, width_percent: u16, height_percent: u16) -> Rect {
    let width = (area.width.saturating_mul(width_percent) / 100)
        .max(1)
        .min(area.width);
    let height = (area.height.saturating_mul(height_percent) / 100)
        .max(1)
        .min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height - height) / 2;
    Rect::new(x, y, width, height)
}

fn render_popup(
    frame: &mut Frame,
    area: Rect,
    text: &str,
    title: &str,
    color: Color,
    scroll: &mut usize,
) {
    let popup = popup_area(area, 90, 70);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title.to_owned())
        .border_style(Style::default().fg(color));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let lines = wrap_text(text, inner.width as usize);
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    *scroll = (*scroll).min(max_scroll);
    let rendered = lines.into_iter().map(Line::from).collect::<Vec<_>>();
    let paragraph = Paragraph::new(rendered)
        .scroll(((*scroll).min(u16::MAX as usize) as u16, 0))
        .style(Style::default().fg(color));
    frame.render_widget(paragraph, inner);
}

pub(crate) fn draw(frame: &mut Frame, state: &mut UiState) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    if area.height < 6 {
        render_header(frame, area, state);
        return;
    }
    let status_height = status_height(state, area.width, area.height);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(status_height),
            Constraint::Length(1),
        ])
        .split(area);
    render_header(frame, chunks[0], state);
    render_tabs(frame, chunks[1], state);
    let body = chunks[2];
    if state.screen == Screen::Export {
        render_detail(frame, body, state);
    } else if body.width >= 76 {
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
            .split(body);
        render_list(frame, columns[0], state);
        render_detail(frame, columns[1], state);
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(body);
        render_list(frame, rows[0], state);
        render_detail(frame, rows[1], state);
    }
    render_status(frame, chunks[3], state);
    frame.render_widget(
        Paragraph::new(footer_text(state)).style(Style::default().fg(Color::DarkGray)),
        chunks[4],
    );

    if state.error_open
        && let Some(error) = state.error.clone()
    {
        render_popup(
            frame,
            area,
            &error,
            "エラー詳細 (j/k スクロール  Esc 閉じる)",
            Color::Red,
            &mut state.error_scroll,
        );
    }
    if state.help_open {
        let text = help_text(state.screen);
        render_popup(
            frame,
            area,
            &text,
            "ヘルプ (j/k スクロール  Esc/? 閉じる)",
            Color::Cyan,
            &mut state.help_scroll,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::RowAction;
    use crate::tui::util::wrap_text;
    use harmion_client::protocol::domain::ContentId;
    use ratatui::{Terminal, backend::TestBackend};

    fn render(state: &mut UiState, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw(frame, state))
            .expect("render to TestBackend");
        let buffer = terminal.backend_mut().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            let mut line = String::new();
            let mut x = 0;
            while x < buffer.area.width {
                let symbol = buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" ");
                line.push_str(symbol);
                x += crate::tui::util::display_width(symbol).max(1) as u16;
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    fn state_with_rows() -> UiState {
        let mut state = UiState::new("local".into(), Screen::Approvals, false);
        state.rows = vec![
            crate::tui::state::Row {
                title: "未承認の接続".into(),
                subtitle: "アプリ A".into(),
                detail: String::new(),
                action: RowAction::Connection {
                    connection_id: "c1".into(),
                    name: "app-a".into(),
                    status: "pending".into(),
                    replace: false,
                    offer_display: String::new(),
                    expected_manifest_digests: Default::default(),
                    tombstoned: false,
                },
            },
            crate::tui::state::Row {
                title: "未承認のProvider".into(),
                subtitle: "Provider B".into(),
                detail: String::new(),
                action: RowAction::Provider {
                    provider_id: "p1".into(),
                    name: "prov-b".into(),
                    status: "pending".into(),
                    replace: false,
                    manifest_digest: "ab".repeat(32),
                    tombstoned: false,
                },
            },
        ];
        state
    }

    #[test]
    fn draws_header_tabs_list_and_detail() {
        let mut state = state_with_rows();
        state.detail = "詳細の本文".into();
        let screen = render(&mut state, 100, 24);
        assert!(screen.contains("Harmion 管理"), "{screen}");
        assert!(screen.contains("1 承認"), "{screen}");
        assert!(screen.contains("5 Export"), "{screen}");
        assert!(screen.contains("承認受信箱"), "{screen}");
        assert!(screen.contains("> 未承認の接続"), "{screen}");
        assert!(screen.contains("詳細"), "{screen}");
        assert!(screen.contains("詳細の本文"), "{screen}");
    }

    #[test]
    fn wraps_long_error_in_banner_and_shows_full_text_in_popup() {
        let long = "HTTP 400 invalid_request: とても長いエラーの全文を表示できることを確認するための文字列です。";
        let mut state = state_with_rows();
        state.set_error(long);
        let banner = render(&mut state, 60, 20);
        // The banner is multi-line and wraps instead of clipping to one line.
        assert!(banner.contains("エラー:"), "{banner}");
        assert!(banner.contains("とても長い"), "{banner}");
        assert!(banner.contains("E エラー全文"), "{banner}");

        state.handle_key(crate::tui::state::Key::Char('E'));
        assert!(state.error_open);
        let popup = render(&mut state, 60, 20);
        assert!(popup.contains("エラー詳細"), "{popup}");
        assert!(popup.contains("とても長いエラー"), "{popup}");
        assert!(popup.contains("確認するため"), "{popup}");
        assert!(popup.contains("文字列です"), "{popup}");
    }

    #[test]
    fn selected_row_detail_is_rendered_in_the_detail_pane() {
        let mut state = state_with_rows();
        state.rows[0].detail =
            "grants:\n  call_patterns: wiki/*（ワイルドカード wiki/* は委譲: test）".into();
        let screen = render(&mut state, 100, 24);
        assert!(screen.contains("call_patterns: wiki/*"), "{screen}");
        assert!(screen.contains("ワイルドカード"), "{screen}");
    }

    #[test]
    fn help_overlay_lists_keys_and_can_be_closed() {
        let mut state = state_with_rows();
        assert!(matches!(
            state.handle_key(crate::tui::state::Key::Char('?')),
            crate::tui::state::Outcome::Handled
        ));
        let screen = render(&mut state, 80, 24);
        assert!(screen.contains("ヘルプ"), "{screen}");
        assert!(screen.contains("Tab / Shift+Tab"), "{screen}");
        assert!(screen.contains("PageUp/PageDown"), "{screen}");
        assert!(matches!(
            state.handle_key(crate::tui::state::Key::Escape),
            crate::tui::state::Outcome::Handled
        ));
        assert!(!state.help_open);
        let normal = render(&mut state, 80, 24);
        assert!(!normal.contains("Tab / Shift+Tab"), "{normal}");
    }

    #[test]
    fn narrow_terminals_stack_list_above_detail_and_follow_resize() {
        let mut state = state_with_rows();
        state.detail = "下に表示される詳細".into();
        let wide = render(&mut state, 100, 24);
        assert!(wide.contains("詳細"), "{wide}");
        let narrow = render(&mut state, 50, 20);
        assert!(narrow.contains("承認受信箱"), "{narrow}");
        assert!(narrow.contains("詳細"), "{narrow}");
        assert!(narrow.contains("未承認の接続"), "{narrow}");
        // Detail appears below the list when the panes are stacked.
        let list_y = narrow.find("未承認の接続").unwrap();
        let detail_y = narrow.find("下に表示される詳細").unwrap();
        assert!(list_y < detail_y, "{narrow}");
        // Resize back to a wide terminal and confirm the layout still renders.
        let wide_again = render(&mut state, 100, 24);
        assert!(wide_again.contains("下に表示される詳細"), "{wide_again}");
    }

    #[test]
    fn status_area_shows_confirmation_and_input_modes() {
        let mut state = state_with_rows();
        state.set_confirm(
            "ノード退役",
            "ノード node-a を退役させます。".into(),
            "退役",
            Some("却下"),
            crate::tui::state::Pending::RetireNode {
                node_id: "node-a".into(),
            },
            Some(crate::tui::state::Pending::RetireNode {
                node_id: "node-b".into(),
            }),
        );
        let screen = render(&mut state, 80, 24);
        assert!(screen.contains("ノード退役"), "{screen}");
        assert!(screen.contains("[y] 退役"), "{screen}");
        assert!(screen.contains("[n] 却下"), "{screen}");
        assert!(screen.contains("[Esc] キャンセル"), "{screen}");

        state.mode = Mode::Text {
            title: "検索".into(),
            buffer: "needle".into(),
            purpose: crate::tui::state::TextPurpose::ContentSearch,
        };
        let screen = render(&mut state, 80, 24);
        assert!(screen.contains("検索: needle▌"), "{screen}");
        assert!(screen.contains("Enter 決定"), "{screen}");
    }

    #[test]
    fn content_selection_and_scroll_are_rendered() {
        let mut state = UiState::new("local".into(), Screen::Content, false);
        state.rows = (0..20)
            .map(|index| crate::tui::state::Row {
                title: format!("content-{index}"),
                subtitle: format!("subtitle-{index}"),
                detail: String::new(),
                action: RowAction::Content {
                    content: ContentId([index as u8; 32]),
                },
            })
            .collect();
        state.detail = (0..30)
            .map(|index| format!("detail line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.selected = 10;
        let first = render(&mut state, 80, 20);
        assert!(first.contains("content-10"), "{first}");
        assert!(!first.contains("content-0 "), "list scrolled: {first}");
        assert!(first.contains("detail line 0"), "{first}");
        state.detail_scroll = 5;
        let scrolled = render(&mut state, 80, 20);
        assert!(scrolled.contains("detail line 5"), "{scrolled}");
        assert!(!scrolled.contains("detail line 0"), "{scrolled}");
    }

    #[test]
    fn wrapping_respects_display_width_and_newlines() {
        assert_eq!(wrap_text("ab\ncd", 10), vec!["ab", "cd"]);
        assert_eq!(wrap_text("abcdef", 3), vec!["abc", "def"]);
        assert_eq!(wrap_text("日本語", 4), vec!["日本", "語"]);
    }

    #[test]
    fn untrusted_terminal_controls_never_reach_the_buffer() {
        let mut state = state_with_rows();
        state.cli_label = "local\u{1b}[31m\u{202e}".into();
        state.rows[0].title = "row\u{1b}[31m\nforged\u{202e}".into();
        state.rows[0].subtitle = "subtitle\u{1b}]0;evil\u{7}\u{2066}".into();
        state.rows[0].detail = "detail\u{1b}[2J\nnext\u{200e}".into();
        state.detail = "banner\u{1b}[31m\u{061c}".into();
        state.message = "message\u{1b}[31m\u{2028}".into();
        let screen = render(&mut state, 100, 24);
        assert!(screen.contains("row"), "{screen}");
        assert!(!screen.contains('\u{1b}'), "{screen:?}");
        assert!(!screen.contains('\u{7}'), "{screen:?}");
        assert!(
            screen.chars().all(|ch| {
                ch == '\n'
                    || !(ch.is_control()
                        || matches!(
                            ch,
                            '\u{061C}'
                                | '\u{200E}'
                                | '\u{200F}'
                                | '\u{2028}'
                                | '\u{2029}'
                                | '\u{202A}'..='\u{202E}'
                                | '\u{2066}'..='\u{2069}'
                        ))
            }),
            "{screen:?}"
        );
        assert!(
            !screen.lines().any(|line| line == "forged"),
            "injected newline created a line: {screen:?}"
        );

        state.set_error("error\u{1b}[31m\u{202e}\nnext");
        let errored = render(&mut state, 80, 24);
        assert!(!errored.contains('\u{1b}'), "{errored:?}");
        assert!(!errored.contains('\u{202e}'), "{errored:?}");

        state.set_confirm(
            "title\u{1b}[31m",
            "summary\u{1b}[31m\u{202e}\nforged".into(),
            "yes",
            None,
            crate::tui::state::Pending::RotateRecovery,
            None,
        );
        let confirmed = render(&mut state, 80, 24);
        assert!(!confirmed.contains('\u{1b}'), "{confirmed:?}");
        assert!(!confirmed.contains('\u{202e}'), "{confirmed:?}");
    }
}
