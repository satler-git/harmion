use super::*;

pub(super) fn parse_markdown(body: &str, title: &str) -> Vec<MdBlock> {
    let lines = body.lines().collect::<Vec<_>>();
    let calls = parse_interpreter_calls(body);
    let mut blocks = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let raw = lines[index].trim_end_matches('\r');
        let line = raw.trim();
        if line.is_empty() {
            index += 1;
            continue;
        }
        if let Some(info) = line.strip_prefix("!```") {
            let id = info.split("||").nth(1).map(str::trim).unwrap_or_default();
            index += 1;
            while index < lines.len() && !lines[index].trim_start().starts_with("```") {
                index += 1;
            }
            index += 1;
            if !id.is_empty() {
                blocks.push(MdBlock::Embed(id.to_owned()));
            }
            continue;
        }
        if let Some(info) = line.strip_prefix("```") {
            let language = info.split('|').next().unwrap_or("text").trim().to_owned();
            index += 1;
            let mut code = Vec::new();
            while index < lines.len() && !lines[index].trim_start().starts_with("```") {
                code.push(lines[index].trim_end_matches('\r').to_owned());
                index += 1;
            }
            index += 1;
            blocks.push(MdBlock::Code(language, code));
            continue;
        }
        if let Some(call) = calls.iter().find(|call| call.line == index + 1) {
            blocks.push(MdBlock::Interpreter(
                call.provider.clone(),
                call.args.clone(),
            ));
            index += 1;
            continue;
        }
        if let Some((level, text)) = markdown_heading(line) {
            index += 1;
            if level == 1 && text == title {
                continue;
            }
            blocks.push(MdBlock::Heading(level, text.to_owned()));
            continue;
        }
        if line.starts_with('>') {
            let mut quote = Vec::new();
            while index < lines.len() {
                let candidate = lines[index].trim();
                let Some(text) = candidate.strip_prefix('>') else {
                    break;
                };
                quote.push(text.trim_start().to_owned());
                index += 1;
            }
            blocks.push(MdBlock::Quote(quote));
            continue;
        }
        if let Some((ordered, items)) = list_block(&lines, index) {
            let consumed = items.len();
            index += consumed;
            blocks.push(MdBlock::List(ordered, items));
            continue;
        }
        if line.contains('|') && index + 1 < lines.len() && is_table_separator(lines[index + 1]) {
            let mut rows = Vec::new();
            while index < lines.len() && lines[index].contains('|') {
                let cells = table_cells(lines[index]);
                if !is_table_separator(lines[index]) {
                    rows.push(cells);
                }
                index += 1;
            }
            blocks.push(MdBlock::Table(rows));
            continue;
        }
        if matches!(line, "---" | "***" | "___") {
            index += 1;
            blocks.push(MdBlock::Rule);
            continue;
        }
        if let Some(target) = line.strip_prefix("![[")
            && let Some(target) = target.strip_suffix("]]")
        {
            index += 1;
            blocks.push(MdBlock::Transclude(target.to_owned()));
            continue;
        }
        let mut paragraph = Vec::new();
        while index < lines.len() {
            let candidate = lines[index].trim();
            if candidate.is_empty()
                || candidate.starts_with('#')
                || candidate.starts_with("```")
                || candidate.starts_with("!```")
                || candidate.starts_with('>')
                || markdown_heading(candidate).is_some()
                || list_block(&lines, index).is_some()
            {
                break;
            }
            paragraph.push(candidate.to_owned());
            index += 1;
        }
        if paragraph.is_empty() {
            index += 1;
        } else {
            blocks.push(MdBlock::Paragraph(paragraph.join(" ")));
        }
    }
    blocks
}

pub(super) fn markdown_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

pub(super) fn list_block(lines: &[&str], start: usize) -> Option<(bool, Vec<String>)> {
    let first = lines.get(start)?.trim();
    let ordered = first.split_once('.').is_some_and(|(number, rest)| {
        !number.is_empty()
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && rest.starts_with(' ')
    });
    let bullet = first.starts_with("- ") || first.starts_with("* ") || ordered;
    if !bullet {
        return None;
    }
    let mut items = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let line = lines[index].trim();
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            items.push(item.to_owned());
            index += 1;
            continue;
        }
        if let Some((number, rest)) = line.split_once('.')
            && !number.is_empty()
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && let Some(item) = rest.strip_prefix(' ')
        {
            items.push(item.to_owned());
            index += 1;
            continue;
        }
        break;
    }
    (!items.is_empty()).then_some((ordered, items))
}

pub(super) fn is_table_separator(line: &str) -> bool {
    let line = line.trim();
    line.contains('-')
        && line
            .chars()
            .all(|character| matches!(character, '-' | ':' | '|' | ' '))
}

pub(super) fn table_cells(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

pub(super) fn strip_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return out.replace("**", "").replace('`', "");
        };
        let inner = &after[..end];
        let label = inner
            .rsplit_once('|')
            .map(|(_, label)| label)
            .unwrap_or(inner);
        out.push_str(label);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}
/// Splits one line of Markdown into styled runs: `**bold**`, `*italic*`, `~~strike~~`,
/// `` `code` ``, `[label](url)` and `[[target|label]]`. Wiki links stay on the reading surface;
/// they open by title through the link index, not by navigating away from the page.
pub(super) fn inline_runs(text: &str, state: Option<&AppState>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("[[")
            && let Some(end) = after.find("]]")
        {
            let inner = &after[..end];
            let (target, label) = inner.rsplit_once('|').unwrap_or((inner, inner));
            flush_plain(&mut runs, &mut plain);
            let mut run = span(label).text_color(theme().accent_text).underline();
            if let Some(state) = state {
                let state = state.clone();
                let target = target.trim().to_owned();
                run = run.on_click(move || open_wiki_target(&state, &target));
            }
            runs.push(run.into());
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            flush_plain(&mut runs, &mut plain);
            runs.push(
                span(&after[..end])
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme().text)
                    .into(),
            );
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("~~")
            && let Some(end) = after.find("~~")
            && end > 0
        {
            flush_plain(&mut runs, &mut plain);
            runs.push(span(&after[..end]).strikethrough().into());
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
            && end > 0
        {
            flush_plain(&mut runs, &mut plain);
            runs.push(
                span(&after[..end])
                    .font_family(mono())
                    .text_size(13.0_f32)
                    .bg(theme().surface_muted)
                    .text_color(theme().accent_text)
                    .px(4.0_f32)
                    .rounded(4.0_f32)
                    .into(),
            );
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close) = after.find(']')
            && after[close + 1..].starts_with('(')
            && let Some(paren) = after[close + 1..].find(')')
        {
            let label = &after[..close];
            flush_plain(&mut runs, &mut plain);
            runs.push(
                span(label)
                    .text_color(theme().accent_text)
                    .underline()
                    .into(),
            );
            rest = &after[close + 1 + paren + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('*')
            && !after.starts_with('*')
            && let Some(end) = after.find('*')
            && end > 0
        {
            flush_plain(&mut runs, &mut plain);
            runs.push(span(&after[..end]).italic().into());
            rest = &after[end + 1..];
            continue;
        }
        let mut chars = rest.char_indices();
        let (_, first) = chars.next().expect("non-empty");
        plain.push(first);
        rest = &rest[first.len_utf8()..];
    }
    flush_plain(&mut runs, &mut plain);
    if runs.is_empty() {
        runs.push(Run::Text(String::new()));
    }
    runs
}

/// Resolves a `[[target|label]]` by title or Content ID against the summary list, then opens it
/// as a tab. The link parser stays free of navigation policy.
pub(super) fn open_wiki_target(state: &AppState, target: &str) {
    let (page, fragment) = match target.split_once('#') {
        Some((page, fragment)) => (page.trim(), Some(fragment.trim())),
        None => (target.trim(), None),
    };
    let page = page.strip_prefix("id:").unwrap_or(page).trim();
    let lower = page.to_lowercase();
    let summaries = state.summaries.get_untracked();
    let found = summaries.iter().find(|summary| {
        summary.id == page
            || summary.title == page
            || summary.title.to_lowercase() == lower
            || summary
                .aliases
                .iter()
                .any(|alias| alias == page || alias.to_lowercase() == lower)
    });
    let Some(summary) = found.cloned() else {
        return;
    };
    state.open_summary(&summary);
    if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) {
        let state = state.clone();
        let fragment = fragment.to_owned();
        request_frame(move |_| scroll_to_fragment(&state, &fragment));
    }
}

pub(super) fn scroll_to_fragment(state: &AppState, fragment: &str) {
    let Some(workspace) = state.active_workspace() else {
        return;
    };
    let items = workspace
        .outline
        .iter()
        .filter(|item| item.level >= 2)
        .collect::<Vec<_>>();
    let needle = fragment.to_lowercase();
    if let Some((index, item)) = items.iter().enumerate().find(|(_, item)| {
        let title = item.title.to_lowercase();
        title == needle || title.contains(&needle)
    }) {
        state.outline_active.set(index);
        state.scroll_to_outline(index, item.line);
    }
}

pub(super) fn flush_plain(runs: &mut Vec<Run>, plain: &mut String) {
    if !plain.is_empty() {
        runs.push(Run::Text(std::mem::take(plain)));
    }
}

pub(super) fn rich_paragraph(
    state: &AppState,
    text: &str,
    size: f32,
    color: Color,
    line_height: f32,
) -> RichText {
    rich_text(inline_runs(text, Some(state)))
        .font_family(sans())
        .text_size(size)
        .text_color(color)
        .line_height(LineHeight::Relative(line_height))
        .flex_shrink(0.0_f32)
}

pub(super) fn quote_for(workspace: &Workspace) -> Option<(String, String)> {
    for line in &workspace.before {
        if let Some(quote) = line.trim_start().strip_prefix('>') {
            let quote = quote.trim().to_owned();
            if !quote.is_empty() {
                return Some((quote, "引用".to_owned()));
            }
        }
    }
    None
}

pub(super) fn embed(state: &AppState, snippet: &Content) -> Div {
    let language = snippet
        .language
        .clone()
        .or_else(|| snippet.format.clone())
        .unwrap_or_else(|| "text".to_owned());
    let kinds = snippet
        .kinds
        .iter()
        .filter(|kind| kind.as_str() != "wiki")
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ");
    let lines = snippet.body.lines().collect::<Vec<_>>();
    let mut badges = Vec::new();
    if let Some(format) = snippet.format.as_deref()
        && !format.is_empty()
        && format != language
    {
        badges.push(format.to_owned());
    }
    if !kinds.is_empty() {
        badges.push(kinds);
    }
    let meta = badges.join(" · ");
    let id = snippet.id.clone();
    let title = snippet.title.clone();
    let body = snippet.body.clone();
    div()
        .mt(24.0_f32)
        .rounded(10.0_f32)
        .bg(theme().surface_muted)
        .overflow_hidden()
        .hover(|style| style.bg(theme().hover))
        .on_click({
            let state = state.clone();
            move |_| state.open_id(&id, &title, "snippet")
        })
        .child(
            div()
                .px(14.0_f32)
                .pt(11.0_f32)
                .pb(9.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .child(
                    ui_text(&snippet.title, 13.0, theme().text).font_weight(FontWeight::SEMIBOLD),
                )
                .child(mono_text(
                    meta.trim_matches(' ').trim_matches('·'),
                    10.0,
                    theme().text_disabled,
                ))
                .child(div().flex_1())
                .child(
                    legacy_icon_button(icons::CONTENT_COPY, "コードをコピー").on_click(
                        move |event| {
                            event.stop_propagation();
                            set_clipboard(ClipboardKind::Clipboard, body.clone());
                        },
                    ),
                ),
        )
        .child(
            div()
                .px(14.0_f32)
                .pb(11.0_f32)
                .child(code_block(&lines, &language)),
        )
}

pub(super) fn balance_section() -> Div {
    div()
        .mt(30.0_f32)
        .child(
            div()
                .pb(7.0_f32)
                .border_b(1.0_f32)
                .border_color(theme().border)
                .flex()
                .justify_between()
                .child(ui_text("今月の残高", 13.0, theme().text).font_weight(FontWeight::SEMIBOLD))
                .child(mono_text("ledger/balance", 11.0, theme().text_disabled)),
        )
        .child(
            div()
                .pt(13.0_f32)
                .flex()
                .flex_row()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            ui_text("—", 39.0, theme().text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .letter_spacing(-1.0_f32),
                        )
                        .child(ui_text("未取得", 12.0, theme().text_muted).mt(6.0_f32)),
                )
                .child(
                    div()
                        .pb(2.0_f32)
                        .flex()
                        .items_center()
                        .gap(6.0_f32)
                        .child(dot(theme().success))
                        .child(ui_text("未取得", 11.0, theme().text_muted)),
                ),
        )
}
