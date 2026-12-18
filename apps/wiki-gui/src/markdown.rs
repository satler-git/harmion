use super::*;

#[derive(Debug)]
pub(super) enum MdBlock {
    Heading(u8, String),
    Paragraph(String),
    List(bool, Vec<String>),
    Quote(Vec<String>),
    Code(String, Vec<String>),
    Table(Vec<Vec<String>>),
    Rule,
    Embed(String),
    Transclude(String),
    Interpreter(String, String),
}

pub(super) enum BodySegment {
    Heading(u8, String),
    Markdown(String),
    Code(String, Vec<String>),
    Embed(String),
    Transclude(String),
    Interpreter(String, String),
}

pub(super) fn flush_markdown(markdown: &mut String, segments: &mut Vec<BodySegment>) {
    if !markdown.trim().is_empty() {
        segments.push(BodySegment::Markdown(std::mem::take(markdown)));
    } else {
        markdown.clear();
    }
}

/// Splits a page at the things `markdown_view` cannot own: wiki embeds, transclusions,
/// interpreter panels and fenced code that keeps the app's copy button. Headings start a new
/// segment too, so each heading gets a `NodeRef` for the outline and scroll spy.
pub(super) fn split_segments(body: &str, title: &str) -> Vec<BodySegment> {
    let lines = body.lines().collect::<Vec<_>>();
    let calls = parse_interpreter_calls(body);
    let mut segments = Vec::new();
    let mut markdown = String::new();
    let mut index = 0usize;
    while index < lines.len() {
        let raw = lines[index].trim_end_matches('\r');
        let line = raw.trim();
        if line.is_empty() {
            markdown.push('\n');
            index += 1;
            continue;
        }
        if let Some(info) = line.strip_prefix("!```") {
            flush_markdown(&mut markdown, &mut segments);
            let preset = info.split("||").next().unwrap_or("text").trim().to_owned();
            let id = info.split("||").nth(1).map(str::trim).unwrap_or_default();
            index += 1;
            let mut code = Vec::new();
            while index < lines.len() && !lines[index].trim_start().starts_with("```") {
                code.push(lines[index].trim_end_matches('\r').to_owned());
                index += 1;
            }
            index += 1;
            if id.is_empty() {
                // A loose fence has no canonical id yet. Showing it as code is better than
                // dropping the content; the Neovim side can convert it later.
                segments.push(BodySegment::Code(preset, code));
            } else {
                segments.push(BodySegment::Embed(id.to_owned()));
            }
            continue;
        }
        if let Some(info) = line.strip_prefix("```") {
            flush_markdown(&mut markdown, &mut segments);
            let language = info.split('|').next().unwrap_or("text").trim().to_owned();
            index += 1;
            let mut code = Vec::new();
            while index < lines.len() && !lines[index].trim_start().starts_with("```") {
                code.push(lines[index].trim_end_matches('\r').to_owned());
                index += 1;
            }
            index += 1;
            segments.push(BodySegment::Code(language, code));
            continue;
        }
        if let Some(call) = calls.iter().find(|call| call.line == index + 1) {
            flush_markdown(&mut markdown, &mut segments);
            segments.push(BodySegment::Interpreter(
                call.provider.clone(),
                call.args.clone(),
            ));
            index += 1;
            continue;
        }
        if let Some((level, text)) = markdown_heading(line) {
            flush_markdown(&mut markdown, &mut segments);
            index += 1;
            if level == 1 && text == title {
                continue;
            }
            segments.push(BodySegment::Heading(level, text.to_owned()));
            continue;
        }
        if let Some(target) = line.strip_prefix("![[")
            && let Some(target) = target.strip_suffix("]]")
        {
            flush_markdown(&mut markdown, &mut segments);
            segments.push(BodySegment::Transclude(target.trim().to_owned()));
            index += 1;
            continue;
        }
        markdown.push_str(raw);
        markdown.push('\n');
        index += 1;
    }
    flush_markdown(&mut markdown, &mut segments);
    segments
}

/// `markdown_view` understands `[label](target)` but not `[[target|label]]`; turning one into the
/// other keeps wiki links clickable while the standard Markdown renderer does the paragraph work.
pub(super) fn wiki_links_to_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let (target, label) = inner.rsplit_once('|').unwrap_or((inner, inner));
        out.push('[');
        out.push_str(label);
        out.push_str("](wiki:");
        out.push_str(target.trim());
        out.push(')');
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

#[allow(clippy::field_reassign_with_default)]
pub(super) fn wiki_markdown_theme() -> MarkdownTheme {
    let mut markdown = MarkdownTheme::default();
    markdown.root = Style::default()
        .font_family(sans())
        .text_size(15.5_f32)
        .text_color(theme().text)
        .line_height(LineHeight::Relative(1.78_f32));
    markdown.paragraph = Style::default().mb(15.0_f32);
    markdown.strong = Style::default()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme().text);
    markdown.emphasis = Style::default().italic();
    markdown.strikethrough = Style::default().strikethrough();
    markdown.code = Style::default()
        .font_family(mono())
        .text_size(13.0_f32)
        .bg(theme().surface_muted)
        .text_color(theme().accent_text)
        .rounded(4.0_f32)
        .px(4.0_f32);
    markdown.link = Style::default().text_color(theme().accent_text).underline();
    markdown.link_hover = Style::default()
        .text_color(theme().accent_hover)
        .underline();
    markdown.quote = Style::default()
        .border_l(3.0_f32)
        .border_color(theme().accent_muted)
        .px(16.0_f32)
        .py(10.0_f32)
        .bg(rgba(0xffffff06))
        .text_color(theme().text_muted)
        .mb(20.0_f32);
    markdown.list = Style::default().mb(14.0_f32);
    markdown.item_gap = 6.0_f32;
    markdown.indent = 22.0_f32;
    markdown.table = Style::default().mb(18.0_f32);
    markdown.table_head = Style::default()
        .bg(theme().surface_muted)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme().text);
    markdown.table_cell = Style::default()
        .px(12.0_f32)
        .py(7.0_f32)
        .border(1.0_f32)
        .border_color(theme().border)
        .text_size(13.0_f32);
    markdown.table_stripe = Color::TRANSPARENT;
    markdown.rule = Style::default().h(1.0_f32).my(26.0_f32).bg(theme().border);
    markdown.task_done = Style::default()
        .strikethrough()
        .text_color(theme().text_disabled);
    markdown
}

pub(super) fn handle_markdown_link(state: &AppState, target: &str) {
    if let Some(id) = target.strip_prefix("wiki:") {
        open_wiki_target(state, id);
    } else if target.starts_with("http://") || target.starts_with("https://") {
        set_clipboard(ClipboardKind::Clipboard, target.to_owned());
        notify(
            state,
            format!("URLをコピー · {}", truncate_chars(target, 40)),
        );
    }
}

pub(super) fn render_markdown_body(
    state: &AppState,
    workspace: &Workspace,
    collect: Option<&RefCell<Vec<NodeRef>>>,
) -> Div {
    let page = &workspace.page;
    let mut out = div().flex().flex_col();
    if page.content_type == "snippet" {
        let language = page
            .language
            .clone()
            .or_else(|| page.format.clone())
            .unwrap_or_else(|| "text".to_owned());
        let lines = page.body.lines().collect::<Vec<_>>();
        return out.child(code_panel(&language, &lines).mt(24.0_f32));
    }

    let mut rendered = false;
    for segment in split_segments(&page.body, &page.title) {
        rendered = true;
        match segment {
            BodySegment::Heading(level, text) => {
                let (size, top) = match level {
                    1 => (28.0_f32, 40.0_f32),
                    2 => (24.0_f32, 38.0_f32),
                    3 => (19.5_f32, 28.0_f32),
                    4 => (16.0_f32, 22.0_f32),
                    _ => (15.0_f32, 18.0_f32),
                };
                let heading = rich_text(inline_runs(&text, Some(state)))
                    .font_family(if level <= 3 { display() } else { sans() })
                    .text_size(size)
                    .text_color(theme().text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .letter_spacing(-0.2_f32)
                    .line_height(LineHeight::Relative(1.45_f32))
                    .mt(top)
                    .mb(10.0_f32);
                if level >= 2
                    && let Some(collect) = collect
                {
                    let anchor = node_ref();
                    collect.borrow_mut().push(anchor);
                    out = out.child(div().node_ref(anchor).child(heading));
                } else {
                    out = out.child(heading);
                }
            }
            BodySegment::Markdown(text) => {
                let link_state = state.clone();
                out = out.child(
                    markdown_view(wiki_links_to_markdown(&text))
                        .theme(wiki_markdown_theme())
                        .on_link(move |target| handle_markdown_link(&link_state, target)),
                );
            }
            BodySegment::Code(language, lines) => {
                let refs = lines.iter().map(String::as_str).collect::<Vec<_>>();
                out = out.child(code_panel(&language, &refs));
            }
            BodySegment::Embed(id) => {
                let snippet = workspace
                    .embeds
                    .iter()
                    .map(|embed| &embed.snippet)
                    .find(|snippet| snippet.id == id)
                    .or_else(|| {
                        workspace
                            .snippet
                            .as_ref()
                            .filter(|snippet| snippet.id == id)
                    })
                    .cloned();
                if let Some(snippet) = snippet {
                    out = out.child(embed(state, &snippet));
                } else {
                    out = out.child(
                        ui_text(
                            format!("埋め込みを表示できません: {id}"),
                            12.0,
                            theme().text_disabled,
                        )
                        .mt(16.0_f32),
                    );
                }
            }
            BodySegment::Transclude(target) => {
                let body = if matches!(state.source.get_untracked(), Source::Server) {
                    rpc("transclude", json!({ "id": target, "depth": 1 }))
                        .ok()
                        .and_then(|value| {
                            value.get("body").and_then(Value::as_str).map(str::to_owned)
                        })
                } else {
                    None
                };
                if let Some(body) = body {
                    let mut nested = workspace.clone();
                    nested.page.body = body;
                    nested.page.title.clear();
                    out = out.child(
                        div()
                            .mt(18.0_f32)
                            .p(12.0_f32)
                            .rounded(8.0_f32)
                            .bg(theme().surface_muted)
                            .border(1.0_f32)
                            .border_color(theme().border)
                            .child(render_markdown_body(state, &nested, None)),
                    );
                } else {
                    out = out.child(
                        ui_text(
                            format!("参照を解決できません: {target}"),
                            13.0,
                            theme().text_disabled,
                        )
                        .mt(14.0_f32),
                    );
                }
            }
            BodySegment::Interpreter(provider, args) => {
                out = out.child(render_interpreter(state, workspace, &provider, &args));
            }
        }
    }
    if !rendered {
        let edit = state.clone();
        out = out.child(
            div()
                .mt(28.0_f32)
                .p(20.0_f32)
                .rounded(10.0_f32)
                .bg(theme().surface_muted)
                .border(1.0_f32)
                .border_color(theme().border)
                .flex()
                .flex_col()
                .gap(8.0_f32)
                .child(ui_text("このページはまだ空です。", 13.0, theme().text))
                .child(ui_text(
                    "Ctrl+E で Neovide を開いて書き始められます。",
                    11.0,
                    theme().text_disabled,
                ))
                .child(
                    icon_text_button(
                        icons::EDIT,
                        "Neovide で書き始める",
                        11.5,
                        theme().accent_text,
                    )
                    .on_click(move |_| edit.open_editor()),
                ),
        );
    }
    out
}

pub(super) fn render_interpreter(
    state: &AppState,
    workspace: &Workspace,
    provider: &str,
    args: &str,
) -> Div {
    let mut params = json!({
        "name": provider,
        "id": workspace.page.id,
    });
    if let Some(depth) = args
        .split([',', ' '])
        .find_map(|part| part.strip_prefix("depth:"))
        && let Ok(depth) = depth.trim().parse::<u64>()
    {
        params["depth"] = json!(depth.min(3));
    }
    let display = if matches!(state.source.get_untracked(), Source::Server) {
        rpc("provider_call", params).ok().and_then(|value| {
            value
                .get("display")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    } else {
        None
    };
    let body = display.unwrap_or_else(|| format!("provider {provider} の結果は取得できません"));
    div()
        .mt(18.0_f32)
        .rounded(8.0_f32)
        .border(1.0_f32)
        .border_color(theme().border)
        .overflow_hidden()
        .child(
            div()
                .px(12.0_f32)
                .py(6.0_f32)
                .bg(theme().surface_muted)
                .child(mono_text(provider, 10.0, theme().text_disabled)),
        )
        .child(
            div()
                .p(12.0_f32)
                .child(ui_text(strip_inline(&body), 12.5, theme().text_muted)),
        )
}

pub(super) fn code_panel(language: &str, lines: &[&str]) -> Div {
    let plain = lines.join("\n");
    div()
        .mt(22.0_f32)
        .rounded(10.0_f32)
        .bg(theme().surface_muted)
        .border(1.0_f32)
        .border_color(theme().border)
        .overflow_hidden()
        .child(
            div()
                .px(14.0_f32)
                .py(7.0_f32)
                .flex()
                .flex_row()
                .items_center()
                .gap(10.0_f32)
                .border_b(1.0_f32)
                .border_color(rgba(0xffffff0d))
                .child(mono_text(language, 10.0, theme().text_disabled))
                .child(div().flex_1())
                .child(
                    div()
                        .h(22.0_f32)
                        .px(7.0_f32)
                        .rounded(4.0_f32)
                        .flex()
                        .items_center()
                        .hover(|style| style.bg(theme().hover))
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            set_clipboard(ClipboardKind::Clipboard, plain.clone());
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(4.0_f32)
                                .child(icon(icons::CONTENT_COPY, 13.0))
                                .child(ui_text("コピー", 10.0, theme().text_disabled)),
                        ),
                ),
        )
        .child(
            div()
                .px(14.0_f32)
                .py(11.0_f32)
                .child(code_block(lines, language)),
        )
}
