//! Daily pages and template variables. Dates cross the FFI as ISO strings;
//! Kotlin keeps the `LocalDate` arithmetic for display.

fn iso_parts(date: &str) -> Option<(&str, &str, &str)> {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return None;
    }
    Some((&date[0..4], &date[5..7], &date[8..10]))
}

fn format_date(date: &str, format: &str) -> String {
    let Some((year, month, day)) = iso_parts(date) else {
        return date.to_owned();
    };
    format
        .replace("%Y", year)
        .replace("%m", month)
        .replace("%d", day)
        .replace("%H", "00")
        .replace("%M", "00")
        .replace("%S", "00")
}

fn variable_at(body: &str, from: usize) -> Option<(usize, &str, &str, &str)> {
    let rest = &body[from..];
    let open = rest.find('{')? + from;
    if open != from && !rest[..open - from].is_empty() {
        // only a variable that starts here is considered by the caller
    }
    let close = body[open..].find('}')? + open;
    let inner = &body[open + 1..close];
    let (name, format) = inner
        .split_once('|')
        .map_or((inner, ""), |(name, format)| (name, format));
    if name.is_empty()
        || !name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
    {
        return None;
    }
    Some((open, name, format, &body[open..=close]))
}

/// Fill template variables; unknown variables stay as written.
pub fn render_template(body: &str, title: &str, today: &str, yesterday: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        if body.as_bytes()[i] == b'{'
            && let Some((open, name, format, raw)) = variable_at(body, i)
            && open == i
        {
            let format = if format.is_empty() {
                "%Y-%m-%d"
            } else {
                format
            };
            match name {
                "title" => out.push_str(title),
                "today" => out.push_str(&format_date(today, format)),
                "yesterday" => out.push_str(&format_date(yesterday, format)),
                _ => out.push_str(raw),
            }
            i = open + raw.len();
        } else {
            let ch = body[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// The date a daily page stands for. `period` wins over the legacy `template`.
pub fn daily_date(
    date: Option<&str>,
    period: Option<&str>,
    template: Option<&str>,
    title: &str,
) -> Option<String> {
    let attribute = date.map(str::trim).filter(|value| !value.is_empty());
    let period = period.map(str::trim).filter(|value| !value.is_empty());
    let template = template.map(str::trim).filter(|value| !value.is_empty());
    let candidate = attribute.or_else(|| {
        let is_daily = period == Some("daily") || (period.is_none() && template == Some("daily"));
        let trimmed = title.trim();
        (is_daily && iso_parts(trimmed).is_some()).then_some(trimmed)
    })?;
    iso_parts(candidate).map(|_| candidate.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_template_variables() {
        assert_eq!(
            render_template(
                "{title} {today|%Y/%m/%d} {missing}",
                "T",
                "2026-12-01",
                "2026-11-30"
            ),
            "T 2026/12/01 {missing}"
        );
    }

    #[test]
    fn daily_date_prefers_period_and_attribute() {
        assert_eq!(
            daily_date(Some("2026-12-01"), None, None, "x").as_deref(),
            Some("2026-12-01")
        );
        assert_eq!(
            daily_date(None, Some("daily"), Some("other"), "2026-12-01").as_deref(),
            Some("2026-12-01")
        );
        assert_eq!(daily_date(None, None, Some("daily"), "x"), None);
    }
}
