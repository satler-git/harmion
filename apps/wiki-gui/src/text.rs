use super::*;

pub(super) fn meta_sep() -> Text {
    ui_text("·", 11.0, theme().text_disabled)
}

pub(super) fn tag_text(tags: &str) -> String {
    tags.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn short_date(date: &str) -> String {
    if date.len() == 10
        && date.as_bytes().get(4) == Some(&b'-')
        && date.as_bytes().get(7) == Some(&b'-')
    {
        format!("{}/{}", &date[5..7], &date[8..10])
    } else {
        date.to_owned()
    }
}

pub(super) fn short_id(id: &str) -> String {
    let prefix = id.chars().take(8).collect::<String>();
    format!("{prefix}…")
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let out = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

pub(super) fn excerpt_of(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("!```")
                && !line.starts_with("```")
                && !line.starts_with("関連:")
        })
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn class_color(class: highlight::Class) -> Color {
    match class {
        highlight::Class::Plain => rgb(0xc0caf5),
        highlight::Class::Date => rgb(0x7aa2f7),
        highlight::Class::Account => rgb(0x9ece6a),
        highlight::Class::Amount => rgb(0xe0af68),
        highlight::Class::Desc => rgb(0xc0caf5),
        highlight::Class::Comment => rgb(0x565f89),
        highlight::Class::Keyword => rgb(0xbb9af7),
        highlight::Class::Type => rgb(0x2ac3de),
        highlight::Class::Func => rgb(0x7aa2f7),
        highlight::Class::String => rgb(0x9ece6a),
        highlight::Class::Number => rgb(0xff9e64),
        highlight::Class::Bool => rgb(0xff9e64),
        highlight::Class::Key => rgb(0x7aa2f7),
        highlight::Class::Punct => rgb(0xa9b1d6),
    }
}

thread_local! {
    /// One tree-sitter highlighter for every fenced block. It compiles grammars lazily on a
    /// worker and bumps `ready`, which the block's `dyn_view` reads to colour itself again.
    static CODE_HIGHLIGHTER: CodeHighlighter = CodeHighlighter::new(CodeTheme::dark());
}

pub(super) fn code_line(line: &str, language: &str) -> RichText {
    let tokens = highlight::line(line, language);
    let runs = tokens
        .into_iter()
        .map(|token| span(token.text).text_color(class_color(token.class)))
        .collect::<Vec<_>>();
    rich_text(runs)
        .font_family(mono())
        .text_size(12.0_f32)
        .line_height(LineHeight::Relative(1.75_f32))
}

/// One line of a block already parsed by tree-sitter. `offset` is the line's byte offset in the
/// whole block, so styles crossing line boundaries are clipped correctly.
pub(super) fn code_line_colored(
    line: &str,
    language: &str,
    offset: usize,
    colors: &[(Range<usize>, Rc<Style>)],
) -> RichText {
    if colors.is_empty() {
        return code_line(line, language);
    }
    let line_end = offset + line.len();
    let mut runs: Vec<Run> = Vec::new();
    let mut cursor = offset;
    for (range, style) in colors {
        let start = range.start.max(offset);
        let end = range.end.min(line_end);
        if start >= end {
            continue;
        }
        if start > cursor
            && let Some(text) = line.get(cursor - offset..start - offset)
        {
            runs.push(span(text).text_color(theme().text).into());
        }
        if let Some(text) = line.get(start - offset..end - offset) {
            runs.push(span(text).shared_style(style.clone()).into());
        }
        cursor = end;
    }
    if cursor < line_end
        && let Some(text) = line.get(cursor - offset..)
    {
        runs.push(span(text).text_color(theme().text).into());
    }
    if runs.is_empty() {
        runs.push(Run::Text(line.to_owned()));
    }
    rich_text(runs)
        .font_family(mono())
        .text_size(12.0_f32)
        .line_height(LineHeight::Relative(1.75_f32))
}

pub(super) fn code_block(lines: &[&str], language: &str) -> View {
    let highlighter = CODE_HIGHLIGHTER.with(Clone::clone);
    let ready = highlighter.ready();
    let code = lines.join("\n");
    let language = language.to_owned();
    let lines = lines
        .iter()
        .map(|line| (*line).to_owned())
        .collect::<Vec<_>>();
    dyn_view(move || {
        // Grammar compilation happens off the UI thread; reading this signal repaints the
        // block once the highlighter can colour it.
        let _ = ready.get();
        let colors = highlighter.highlight(&language, &code);
        let mut offset = 0usize;
        let mut block = div().flex().flex_col();
        for line in &lines {
            if line.trim().is_empty() {
                block = block.child(div().h(7.0_f32));
            } else {
                block = block.child(code_line_colored(line, &language, offset, &colors));
            }
            offset += line.len() + 1;
        }
        block
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_of_keeps_the_first_prose_line_without_a_hard_cut() {
        let line =
            "長い行をカードのフェードで自然に処理するために、ハードカットと省略記号を付けない。";
        assert_eq!(excerpt_of(&format!("# 見出し\n\n{line}\n\n次の段落")), line);
    }
}
