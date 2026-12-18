use super::*;

pub(super) fn read_stdin_capture() -> Result<String> {
    let mut body = String::new();
    io::stdin()
        .take(MAX_CAPTURE_BYTES as u64 + 1)
        .read_to_string(&mut body)?;
    Ok(body)
}

pub(super) fn trim_body(mut body: String) -> String {
    if body.ends_with("\r\n") {
        body.truncate(body.len() - 2);
    } else if body.ends_with('\n') {
        body.pop();
    }
    body
}

pub(super) fn prepare_body(raw: String) -> Result<String> {
    let overlength = raw.len() > MAX_CAPTURE_BYTES;
    let body = trim_body(raw);
    if body.trim().is_empty() {
        return Err(Error::Message("empty capture".into()));
    }
    if overlength || body.len() > MAX_CAPTURE_BYTES {
        return Err(Error::Message(format!(
            "capture exceeds {MAX_CAPTURE_BYTES} bytes"
        )));
    }
    Ok(body)
}

pub(super) fn print_captures(
    captures: &mut [Capture],
    output: Output,
    clock: &Clock,
) -> Result<()> {
    if output.json {
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(captures)?)?;
        return Ok(());
    }
    if output.tsv {
        for capture in captures {
            print_tsv(capture)?;
        }
        return Ok(());
    }
    let prefixes = shortest_prefixes(captures);
    for (capture, prefix) in captures.iter().zip(prefixes) {
        let time = clock.format(capture.created_at_micros);
        let id = paint(output.color, "36", &prefix);
        let flags = flags(capture);
        let flags = if output.color && !flags.trim().is_empty() {
            paint(output.color, "33", &flags)
        } else {
            flags
        };
        let preview = capture.preview(72);
        writeln!(io::stdout(), "{time}  {id}  {flags:<5}  {preview}")?;
    }
    Ok(())
}

pub(super) fn shortest_prefixes(captures: &[Capture]) -> Vec<String> {
    captures
        .iter()
        .map(|capture| {
            for length in 1..=capture.id.len() {
                let prefix = &capture.id[..length];
                if captures
                    .iter()
                    .filter(|other| other.id.starts_with(prefix))
                    .count()
                    == 1
                {
                    return prefix.to_owned();
                }
            }
            capture.id.clone()
        })
        .collect()
}
pub(super) fn print_tsv(capture: &Capture) -> Result<()> {
    writeln!(
        io::stdout(),
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        capture.id,
        capture
            .created_at_micros
            .map(|value| value.to_string())
            .unwrap_or_default(),
        u8::from(capture.archived),
        capture
            .archived_at_micros
            .map(|value| value.to_string())
            .unwrap_or_default(),
        u8::from(capture.pinned),
        u8::from(capture.session_open),
        one_line(capture.reply_to.as_deref().unwrap_or("")),
        one_line(&capture.body),
    )?;
    Ok(())
}

pub(super) fn print_meta(capture: &Capture, clock: &Clock) -> Result<()> {
    writeln!(io::stdout(), "ID: {}", capture.id)?;
    writeln!(
        io::stdout(),
        "Created: {}",
        clock.format(capture.created_at_micros)
    )?;
    writeln!(
        io::stdout(),
        "Archived: {}{}",
        if capture.archived { "yes" } else { "no" },
        capture
            .archived_at_micros
            .map(|time| format!(" ({})", clock.format(Some(time))))
            .unwrap_or_default()
    )?;
    writeln!(
        io::stdout(),
        "Pinned: {}",
        if capture.pinned { "yes" } else { "no" }
    )?;
    writeln!(
        io::stdout(),
        "Long: {}",
        if capture.long { "yes" } else { "no" }
    )?;
    writeln!(
        io::stdout(),
        "Session: {}",
        if capture.session_open {
            "open"
        } else {
            "closed"
        }
    )?;
    if let Some(reply_to) = &capture.reply_to {
        writeln!(io::stdout(), "Reply to: {}", one_line(reply_to))?;
    }
    writeln!(
        io::stdout(),
        "Kinds: {}",
        one_line(&capture.kinds.join(", "))
    )?;
    if capture.conflicted || capture.deletion_conflict {
        writeln!(
            io::stdout(),
            "Conflicts: {}{}",
            if capture.conflicted { "field" } else { "" },
            if capture.deletion_conflict {
                if capture.conflicted {
                    ", deletion"
                } else {
                    "deletion"
                }
            } else {
                ""
            }
        )?;
    }
    writeln!(io::stdout())?;
    Ok(())
}

pub(super) fn flags(capture: &Capture) -> String {
    format!(
        "{}{}{}{}{}",
        if capture.archived { 'A' } else { ' ' },
        if capture.pinned { 'P' } else { ' ' },
        if capture.long { 'L' } else { ' ' },
        if capture.session_open { 'D' } else { ' ' },
        if capture.conflicted || capture.deletion_conflict {
            '!'
        } else {
            ' '
        }
    )
}

pub(super) fn one_line(body: &str) -> String {
    body.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

pub(super) fn terminal_text(body: &str) -> String {
    body.chars()
        .map(|character| {
            if character == '\n' {
                '\n'
            } else if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

pub(super) fn paint(enabled: bool, code: &str, text: &str) -> String {
    if enabled {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}
