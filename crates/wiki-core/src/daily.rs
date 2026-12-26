//! Daily pages and template variables. Dates cross the FFI as ISO strings;
//! Kotlin keeps the `LocalDate` arithmetic for display.
//!
//! A daily page is identified by `wiki.period=daily` and `wiki.date` (the
//! period identifier, `YYYY-MM-DD` for dailies), plus `wiki.template` holding
//! the template Content id it was generated from. Older pages carry
//! `wiki.template=daily` without `wiki.period`, and pages from before the
//! attributes existed are found by their ISO date title. Imported notes may
//! still be title-only; lookups keep them usable without treating every
//! date-titled page as a daily.

use std::fmt;

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Strictly parse an ISO `YYYY-MM-DD` date.
fn parse_iso_date(date: &str) -> Option<(i32, u32, u32)> {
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
    let year: i32 = date[0..4].parse().ok()?;
    let month: u32 = date[5..7].parse().ok()?;
    let day: u32 = date[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    Some((year, month, day))
}

fn format_iso(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// Days since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

fn add_days(date: &str, offset: i64) -> Option<String> {
    let (year, month, day) = parse_iso_date(date)?;
    let days = days_from_civil(year, month, day).checked_add(offset)?;
    let (year, month, day) = civil_from_days(days);
    Some(format_iso(year, month, day))
}

/// 0 = Sunday, ..., 6 = Saturday.
fn weekday_sunday_based(year: i32, month: u32, day: u32) -> u32 {
    let days = days_from_civil(year, month, day);
    (days.rem_euclid(7) as u32 + 4) % 7
}

fn day_of_year(year: i32, month: u32, day: u32) -> u32 {
    let mut total = 0;
    for earlier in 1..month {
        total += days_in_month(year, earlier);
    }
    total + day
}

fn iso_week(year: i32, month: u32, day: u32) -> (i32, u32) {
    // The ISO week belongs to the year of its Thursday.
    let weekday_monday_based = (weekday_sunday_based(year, month, day) + 6) % 7;
    let thursday = days_from_civil(year, month, day) + i64::from(3 - weekday_monday_based);
    let (thursday_year, thursday_month, thursday_day) = civil_from_days(thursday);
    let ordinal = day_of_year(thursday_year, thursday_month, thursday_day);
    (thursday_year, (ordinal - 1) / 7 + 1)
}

const WEEKDAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const WEEKDAYS_LONG: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// One template problem. The lenient renderer keeps a placeholder or falls
/// back to the default format; checked callers stop generation instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    UnknownVariable { name: String },
    InvalidFilter { variable: String, filter: String },
    InvalidFormatSpecifier { specifier: char },
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownVariable { name } => write!(f, "unknown template variable {{{name}}}"),
            Self::InvalidFilter { variable, filter } => {
                write!(f, "invalid template filter for {variable}: {filter:?}")
            }
            Self::InvalidFormatSpecifier { specifier } => {
                write!(f, "unsupported date format specifier %{specifier}")
            }
        }
    }
}

impl std::error::Error for TemplateError {}

pub const DEFAULT_DATE_FORMAT: &str = "%Y-%m-%d";
const DEFAULT_NOW_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Values a template substitutes. Dates are ISO strings (`YYYY-MM-DD`); `now`
/// may carry a time (`YYYY-MM-DD HH:MM:SS` or with `T`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateVars {
    pub title: String,
    pub today: String,
    pub yesterday: String,
    pub tomorrow: String,
    pub now: String,
}

impl TemplateVars {
    /// Builds the day's variables. `today` drives yesterday/tomorrow (the
    /// explicit `yesterday` argument of [`render_template`] still wins when a
    /// caller supplies a different one).
    pub fn for_day(title: &str, today: &str) -> Self {
        let yesterday = add_days(today, -1).unwrap_or_else(|| today.to_owned());
        let tomorrow = add_days(today, 1).unwrap_or_else(|| today.to_owned());
        let now = if parse_iso_date(today).is_some() {
            format!("{today} 00:00:00")
        } else {
            today.to_owned()
        };
        Self {
            title: title.to_owned(),
            today: today.to_owned(),
            yesterday,
            tomorrow,
            now,
        }
    }

    pub fn with_title(mut self, title: &str) -> Self {
        self.title = title.to_owned();
        self
    }

    pub fn with_now(mut self, now: &str) -> Self {
        self.now = now.to_owned();
        self
    }
}

struct ParsedDateTime {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

fn parse_time(value: &str) -> Option<(u32, u32, u32)> {
    let value = value.trim();
    let mut parts = value.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.parse().ok()?;
    let second: u32 = match parts.next() {
        Some(second) => second.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some((hour, minute, second))
}

fn parse_datetime(date: &str, time: Option<&str>) -> Option<ParsedDateTime> {
    let (year, month, day) = parse_iso_date(date)?;
    let (hour, minute, second) = time.and_then(parse_time).unwrap_or((0, 0, 0));
    Some(ParsedDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    })
}

fn parse_now(value: &str) -> Option<(String, (u32, u32, u32))> {
    let trimmed = value.trim();
    let (date, time) = match trimmed.find([' ', 'T', 't']) {
        Some(index) => (&trimmed[..index], Some(&trimmed[index + 1..])),
        None => (trimmed, None),
    };
    parse_iso_date(date)?;
    let time = match time {
        Some(time) => parse_time(time)?,
        None => (0, 0, 0),
    };
    Some((date.to_owned(), time))
}

fn validate_format(format: &str) -> Result<(), TemplateError> {
    let mut chars = format.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            continue;
        }
        match chars.next() {
            Some('Y' | 'm' | 'd' | 'H' | 'M' | 'S' | 'j' | 'a' | 'A' | 'b' | 'B' | '%') => {}
            Some(specifier) => {
                return Err(TemplateError::InvalidFormatSpecifier { specifier });
            }
            None => {
                return Err(TemplateError::InvalidFormatSpecifier { specifier: '%' });
            }
        }
    }
    Ok(())
}

fn format_datetime(value: &ParsedDateTime, format: &str) -> Result<String, TemplateError> {
    validate_format(format)?;
    let mut out = String::with_capacity(format.len() + 8);
    let mut chars = format.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let Some(specifier) = chars.next() else {
            return Err(TemplateError::InvalidFormatSpecifier { specifier: '%' });
        };
        let weekday = weekday_sunday_based(value.year, value.month, value.day) as usize;
        match specifier {
            'Y' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:04}", value.year);
            }
            'm' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:02}", value.month);
            }
            'd' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:02}", value.day);
            }
            'H' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:02}", value.hour);
            }
            'M' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:02}", value.minute);
            }
            'S' => {
                use std::fmt::Write as _;
                let _ = write!(out, "{:02}", value.second);
            }
            'j' => {
                use std::fmt::Write as _;
                let _ = write!(
                    out,
                    "{:03}",
                    day_of_year(value.year, value.month, value.day)
                );
            }
            'a' => out.push_str(WEEKDAYS_SHORT[weekday]),
            'A' => out.push_str(WEEKDAYS_LONG[weekday]),
            'b' => out.push_str(MONTHS_SHORT[(value.month - 1) as usize]),
            'B' => out.push_str(MONTHS_LONG[(value.month - 1) as usize]),
            '%' => out.push('%'),
            other => {
                return Err(TemplateError::InvalidFormatSpecifier { specifier: other });
            }
        }
    }
    Ok(out)
}

fn format_date_value(
    date: &str,
    time: Option<&str>,
    format: &str,
) -> Result<String, TemplateError> {
    validate_format(format)?;
    let Some(value) = parse_datetime(date, time) else {
        // An invalid caller-supplied date never corrupts the output or stops
        // the page; keep it as written instead.
        return Ok(date.to_owned());
    };
    format_datetime(&value, format)
}

/// Lowercase alphanumerics (Unicode preserved), collapse other runs to `-`.
/// Mirrors the server's deterministic file-stem helper.
pub fn slugify(value: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for character in value.chars() {
        if character.is_alphanumeric() {
            for lower in character.to_lowercase() {
                out.push(lower);
            }
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "untitled".to_owned()
    } else {
        out
    }
}

fn period_value(date: &str, kind: &str) -> Option<String> {
    let (year, month, day) = parse_iso_date(date)?;
    Some(match kind {
        "week" => {
            let (week_year, week) = iso_week(year, month, day);
            format!("{week_year:04}-W{week:02}")
        }
        "month" => format!("{year:04}-{month:02}"),
        "year" => format!("{year:04}"),
        _ => return None,
    })
}

fn is_template_name(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
}

fn render_placeholder(
    name: &str,
    filter: Option<&str>,
    raw: &str,
    vars: &TemplateVars,
    strict: bool,
    out: &mut String,
) -> Result<(), TemplateError> {
    let filter = filter.filter(|value| !value.is_empty());
    match name {
        "title" => {
            match filter {
                None => out.push_str(&vars.title),
                Some("slug") => out.push_str(&slugify(&vars.title)),
                Some(other) => {
                    if strict {
                        return Err(TemplateError::InvalidFilter {
                            variable: name.to_owned(),
                            filter: other.to_owned(),
                        });
                    }
                    // Safe fallback: the unfiltered title.
                    out.push_str(&vars.title);
                }
            }
            Ok(())
        }
        "today" | "yesterday" | "tomorrow" | "now" => {
            let (date, time, default_format) = match name {
                "today" => (vars.today.as_str(), None, DEFAULT_DATE_FORMAT),
                "yesterday" => (vars.yesterday.as_str(), None, DEFAULT_DATE_FORMAT),
                "tomorrow" => (vars.tomorrow.as_str(), None, DEFAULT_DATE_FORMAT),
                _ => {
                    let (date, time) =
                        parse_now(&vars.now).unwrap_or_else(|| (vars.today.clone(), (0, 0, 0)));
                    let time = format!("{:02}:{:02}:{:02}", time.0, time.1, time.2);
                    let formatted = match filter {
                        Some(format) => match format_date_value(&date, Some(&time), format) {
                            Ok(value) => value,
                            Err(error) if strict => return Err(error),
                            Err(_) => format_date_value(&date, Some(&time), DEFAULT_NOW_FORMAT)?,
                        },
                        None => format_date_value(&date, Some(&time), DEFAULT_NOW_FORMAT)?,
                    };
                    out.push_str(&formatted);
                    return Ok(());
                }
            };
            let formatted = match filter {
                Some(format) => match format_date_value(date, time, format) {
                    Ok(value) => value,
                    Err(error) if strict => return Err(error),
                    Err(_) => format_date_value(date, time, default_format)?,
                },
                None => format_date_value(date, time, default_format)?,
            };
            out.push_str(&formatted);
            Ok(())
        }
        "week" | "month" | "year" => {
            let Some(default_period) = period_value(&vars.today, name) else {
                // An invalid date cannot be formatted; keep the supplied value.
                out.push_str(&vars.today);
                return Ok(());
            };
            match filter {
                None => out.push_str(&default_period),
                Some(format) => match format_date_value(&vars.today, None, format) {
                    Ok(value) => out.push_str(&value),
                    Err(error) if strict => return Err(error),
                    Err(_) => out.push_str(&default_period),
                },
            }
            Ok(())
        }
        _ => {
            if strict {
                Err(TemplateError::UnknownVariable {
                    name: name.to_owned(),
                })
            } else {
                out.push_str(raw);
                Ok(())
            }
        }
    }
}

/// Parses `{name|filter}` starting at `start` (which must point at `{`).
fn placeholder_at(body: &str, start: usize) -> Option<(usize, &str, Option<&str>)> {
    let rest = &body[start..];
    if !rest.starts_with('{') {
        return None;
    }
    let close_offset = rest.find('}')?;
    if close_offset == 0 {
        return None;
    }
    let inner = &rest[1..close_offset];
    if inner.contains('{') {
        return None;
    }
    let (name, filter) = match inner.split_once('|') {
        Some((name, filter)) => (name, Some(filter)),
        None => (inner, None),
    };
    if !is_template_name(name) {
        return None;
    }
    Some((start + close_offset + 1, name, filter))
}

fn render_inline(
    line: &str,
    vars: &TemplateVars,
    strict: bool,
    out: &mut String,
) -> Result<(), TemplateError> {
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' && bytes.get(index + 1) == Some(&b'{') {
            out.push('{');
            index += 2;
            continue;
        }
        if byte == b'`' {
            let run = bytes[index..]
                .iter()
                .take_while(|byte| **byte == b'`')
                .count();
            let after_open = index + run;
            // Look for a closing run of the same length.
            let mut cursor = after_open;
            let mut closed = None;
            while cursor < bytes.len() {
                if bytes[cursor] == b'`' {
                    let closing = bytes[cursor..]
                        .iter()
                        .take_while(|byte| **byte == b'`')
                        .count();
                    if closing == run {
                        closed = Some(cursor + closing);
                        break;
                    }
                    cursor += closing;
                } else {
                    cursor += 1;
                }
            }
            if let Some(end) = closed {
                out.push_str(&line[index..end]);
                index = end;
            } else {
                out.push_str(&line[index..after_open]);
                index = after_open;
            }
            continue;
        }
        if byte == b'{'
            && let Some((end, name, filter)) = placeholder_at(line, index)
        {
            let raw = &line[index..end];
            render_placeholder(name, filter, raw, vars, strict, out)?;
            index = end;
            continue;
        }
        let character = line[index..].chars().next().expect("valid utf-8");
        out.push(character);
        index += character.len_utf8();
    }
    Ok(())
}

fn render_inner(body: &str, vars: &TemplateVars, strict: bool) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(body.len());
    let mut fence: Option<(char, usize)> = None;
    for line in body.split_inclusive('\n') {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let without_newline = without_newline
            .strip_suffix('\r')
            .unwrap_or(without_newline);
        let trimmed = without_newline.trim_start_matches([' ', '\t']);
        if let Some((character, length)) = fence {
            out.push_str(line);
            let closing = trimmed.chars().take_while(|c| *c == character).count();
            if closing >= length && trimmed[closing..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        let opening_char = trimmed.chars().next().filter(|c| *c == '`' || *c == '~');
        if let Some(character) = opening_char {
            let count = trimmed.chars().take_while(|c| *c == character).count();
            if count >= 3 {
                fence = Some((character, count));
                out.push_str(line);
                continue;
            }
        }
        let (content, newline) = match line.find('\n') {
            Some(index) => (&line[..index], &line[index..]),
            None => (line, ""),
        };
        let content = content.strip_suffix('\r').unwrap_or(content);
        render_inline(content, vars, strict, &mut out)?;
        out.push_str(newline);
    }
    Ok(out)
}

/// Fill template variables; unknown variables stay as written and an invalid
/// date format falls back to the default format instead of corrupting the
/// output. Template variables inside code fences and inline code are left
/// alone, and `\{` renders a literal `{`.
pub fn render_template_with(body: &str, vars: &TemplateVars) -> String {
    render_inner(body, vars, false).unwrap_or_default()
}

/// Strict rendering: unknown variables and unsupported filters/specifiers
/// stop generation with the part of the template that failed. Callers that
/// replace the page with a default body on error use this.
pub fn render_template_checked(body: &str, vars: &TemplateVars) -> Result<String, TemplateError> {
    render_inner(body, vars, true)
}

/// Validate a template at sample values, without generating a page.
pub fn validate_template(body: &str) -> Result<(), TemplateError> {
    let vars = TemplateVars::for_day("title", "2000-01-01");
    render_template_checked(body, &vars).map(|_| ())
}

/// Fill template variables for one day. `tomorrow` is derived from `today`;
/// the explicit `yesterday` argument is kept for callers that already computed
/// it. Unknown variables stay visible (Android's template contract).
pub fn render_template(body: &str, title: &str, today: &str, yesterday: &str) -> String {
    let mut vars = TemplateVars::for_day(title, today);
    vars.yesterday = yesterday.to_owned();
    render_template_with(body, &vars)
}

/// Normalized view of the daily-note attributes. Empty strings are treated as
/// absent; an invalid `wiki.date` is dropped instead of being treated as a day.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DailyAttributes {
    pub period: Option<String>,
    pub date: Option<String>,
    pub template: Option<String>,
}

impl DailyAttributes {
    pub fn new(period: Option<&str>, date: Option<&str>, template: Option<&str>) -> Self {
        let clean = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Self {
            period: clean(period),
            date: clean(date).and_then(|value| normalize_daily_date(&value)),
            template: clean(template),
        }
    }

    /// `wiki.period=daily`, or the legacy `wiki.template=daily` when
    /// `wiki.period` is absent.
    pub fn is_daily(&self) -> bool {
        self.period.as_deref() == Some("daily")
            || (self.period.is_none() && self.template.as_deref() == Some("daily"))
    }

    /// The template Content id, if this page was generated from a template.
    pub fn template_id(&self) -> Option<&str> {
        self.template.as_deref().filter(|value| *value != "daily")
    }

    pub fn date(&self) -> Option<&str> {
        if self
            .period
            .as_deref()
            .is_some_and(|period| period != "daily")
        {
            return None;
        }
        self.date.as_deref()
    }

    /// Resolve the day this page stands for, using the title as a legacy
    /// fallback when the date attribute is absent.
    pub fn resolve_date(&self, title: &str) -> Option<String> {
        daily_date(
            self.date.as_deref(),
            self.period.as_deref(),
            self.template.as_deref(),
            title,
        )
    }
}

/// Trim and validate an ISO daily date (`YYYY-MM-DD`).
pub fn normalize_daily_date(value: &str) -> Option<String> {
    let trimmed = value.trim();
    parse_iso_date(trimmed).map(|_| trimmed.to_owned())
}

/// The maximum selectable start hour for a daily day (`6:00`).
pub const DAILY_DAY_START_HOUR_MAX: u8 = 6;

/// Parse the `user.daily-day-start-hour` setting. The value is the integer
/// `0..=6` (a user may still have an older string); anything missing, invalid
/// or out of range falls back to midnight (`0`).
pub fn daily_start_hour(value: Option<&str>) -> u8 {
    value
        .and_then(|value| value.trim().parse::<u8>().ok())
        .filter(|hour| *hour <= DAILY_DAY_START_HOUR_MAX)
        .unwrap_or(0)
}

/// The daily date for a local date and hour when a day starts at `start_hour`.
/// Hours before the start hour belong to the previous calendar day.
pub fn daily_date_for_time(local_date: &str, hour: u8, start_hour: u8) -> String {
    let start_hour = if start_hour <= DAILY_DAY_START_HOUR_MAX {
        start_hour
    } else {
        0
    };
    if hour < start_hour {
        add_days(local_date, -1).unwrap_or_else(|| local_date.to_owned())
    } else {
        local_date.to_owned()
    }
}

/// The date a daily page stands for. `period` wins over the legacy `template`;
/// a page with a non-daily period is not a daily even if it carries an ISO
/// `date`. A missing `period` with `wiki.date` still resolves for old data.
pub fn daily_date(
    date: Option<&str>,
    period: Option<&str>,
    template: Option<&str>,
    title: &str,
) -> Option<String> {
    let attributes = DailyAttributes::new(period, date, template);
    if let Some(period) = attributes.period.as_deref()
        && period != "daily"
    {
        return None;
    }
    if let Some(date) = attributes.date.as_deref() {
        return Some(date.to_owned());
    }
    let legacy_daily = attributes.period.as_deref() == Some("daily")
        || (attributes.period.is_none() && attributes.template.as_deref() == Some("daily"));
    if !legacy_daily {
        return None;
    }
    normalize_daily_date(title)
}

/// Whether a page represents the daily note for `wanted`. Attribute matches
/// come first (including a daily whose title differs); a page whose ISO title
/// matches still counts for data created before the attributes existed, unless
/// it already carries a daily date for another day.
pub fn daily_matches(
    period: Option<&str>,
    date: Option<&str>,
    template: Option<&str>,
    title: &str,
    wanted: &str,
) -> bool {
    daily_priority_match(period, date, template, title, wanted) > 0
}

/// Priority of a daily lookup match: 3 = `wiki.period=daily` with `wiki.date`,
/// 2 = legacy/date-only match, 1 = title-only fallback, 0 = no match. A page
/// that carries a daily date for another day is not reopened by title.
pub fn daily_priority_match(
    period: Option<&str>,
    date: Option<&str>,
    template: Option<&str>,
    title: &str,
    wanted: &str,
) -> u8 {
    let Some(wanted) = normalize_daily_date(wanted) else {
        return 0;
    };
    let attributes = DailyAttributes::new(period, date, template);
    if attributes
        .period
        .as_deref()
        .is_some_and(|period| period != "daily")
    {
        return 0;
    }
    let legacy_daily =
        attributes.period.is_none() && attributes.template.as_deref() == Some("daily");
    let is_daily = attributes.period.as_deref() == Some("daily") || legacy_daily;
    if let Some(date) = attributes.date.as_deref() {
        if date != wanted {
            // Attributed to another day: never reopen it by its ISO title.
            return 0;
        }
        return if attributes.period.as_deref() == Some("daily") {
            3
        } else {
            2
        };
    }
    if is_daily {
        return if title.trim() == wanted {
            if attributes.period.as_deref() == Some("daily") {
                3
            } else {
                2
            }
        } else {
            0
        };
    }
    if title.trim() == wanted { 1 } else { 0 }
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
    fn android_template_cases_match() {
        assert_eq!(
            render_template(
                "{today}\n{yesterday}\n{title}",
                "読書メモ",
                "2026-11-29",
                "2026-11-28"
            ),
            "2026-11-29\n2026-11-28\n読書メモ"
        );
        assert_eq!(
            render_template(
                "{today|%m/%d} {yesterday|%Y/%m/%d}",
                "",
                "2026-11-29",
                "2026-11-28"
            ),
            "11/29 2026/11/28"
        );
        assert_eq!(
            render_template("{author} {title}", "x", "2026-11-29", "2026-11-28"),
            "{author} x"
        );
        assert_eq!(
            render_template("{{ }} {title}", "x", "2026-11-29", "2026-11-28"),
            "{{ }} x"
        );
    }

    #[test]
    fn formats_dates_weekdays_months_and_day_of_year() {
        assert_eq!(
            render_template(
                "{today|%Y-%m-%d %H:%M:%S %j %a %A %b %B}",
                "",
                "2026-12-01",
                "2026-11-30"
            ),
            // 2026-12-01 is a Tuesday; day 335 of the year.
            "2026-12-01 00:00:00 335 Tue Tuesday Dec December"
        );
        assert_eq!(
            render_template("{today|%d/%m/%Y}", "", "2026-01-05", "2026-01-04"),
            "05/01/2026"
        );
        // Leap day and its weekday.
        assert_eq!(
            render_template("{today|%A %j}", "", "2024-02-29", "2024-02-28"),
            "Thursday 060"
        );
    }

    #[test]
    fn derives_tomorrow_and_now_and_period_values() {
        let mut vars = TemplateVars::for_day("T", "2026-12-31");
        vars.yesterday = "2026-12-30".to_owned();
        vars = vars.with_now("2026-12-31 23:59:58");
        assert_eq!(
            render_template_with(
                "{today} {yesterday} {tomorrow} {now} {now|%H:%M} {week} {month} {year}",
                &vars
            ),
            "2026-12-31 2026-12-30 2027-01-01 2026-12-31 23:59:58 23:59 2026-W53 2026-12 2026"
        );
        assert_eq!(
            render_template("{tomorrow}", "", "2026-12-01", "2026-11-30"),
            "2026-12-02"
        );
        assert_eq!(
            render_template("{week} {month} {year}", "", "2026-01-01", "2025-12-31"),
            "2026-W01 2026-01 2026"
        );
    }

    #[test]
    fn filter_slug_and_escaped_braces() {
        assert_eq!(
            render_template(
                "{title|slug}",
                "Hello, World / 2026",
                "2026-12-01",
                "2026-11-30"
            ),
            "hello-world-2026"
        );
        assert_eq!(
            render_template("{title|slug}", "  __  ", "2026-12-01", "2026-11-30"),
            "untitled"
        );
        assert_eq!(
            render_template("\\{today} {today}", "", "2026-12-01", "2026-11-30"),
            "{today} 2026-12-01"
        );
    }

    #[test]
    fn skips_code_fences_and_inline_code() {
        assert_eq!(
            render_template(
                "a `{today}` b\n```\n{today}\n```\n{today}",
                "",
                "2026-12-01",
                "2026-11-30"
            ),
            "a `{today}` b\n```\n{today}\n```\n2026-12-01"
        );
    }

    #[test]
    fn invalid_filters_fall_back_in_lenient_mode_and_fail_checked() {
        assert_eq!(
            render_template("{today|%Q}", "", "2026-12-01", "2026-11-30"),
            "2026-12-01"
        );
        assert_eq!(
            render_template("{title|bogus}", "T", "2026-12-01", "2026-11-30"),
            "T"
        );
        assert_eq!(
            render_template("{today|%Y-%Q}", "", "2026-12-01", "2026-11-30"),
            "2026-12-01"
        );
        let vars = TemplateVars::for_day("T", "2026-12-01");
        assert_eq!(
            render_template_checked("{today|%Q}", &vars),
            Err(TemplateError::InvalidFormatSpecifier { specifier: 'Q' })
        );
        assert_eq!(
            render_template_checked("{title|bogus}", &vars),
            Err(TemplateError::InvalidFilter {
                variable: "title".into(),
                filter: "bogus".into(),
            })
        );
        assert_eq!(
            render_template_checked("{author}", &vars),
            Err(TemplateError::UnknownVariable {
                name: "author".into()
            })
        );
        assert!(validate_template("{today|%Y-%m-%d} {title|slug}").is_ok());
        assert!(validate_template("{today|%Q}").is_err());
    }

    #[test]
    fn invalid_caller_dates_are_kept_without_corruption() {
        assert_eq!(
            render_template("{today} {today|%Y}", "", "not-a-date", "also-bad"),
            "not-a-date not-a-date"
        );
        assert_eq!(
            render_template("{week} {month} {year}", "", "not-a-date", ""),
            "not-a-date not-a-date not-a-date"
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

    #[test]
    fn daily_attributes_normalize_and_resolve() {
        let daily = DailyAttributes::new(
            Some(" daily "),
            Some(" 2026-12-01 "),
            Some(" 3f2a9c1e00000000000000000000000000000000000000000000000000000001 "),
        );
        assert!(daily.is_daily());
        assert_eq!(daily.date(), Some("2026-12-01"));
        assert_eq!(daily.resolve_date("other").as_deref(), Some("2026-12-01"));
        assert!(
            daily
                .template_id()
                .is_some_and(|id| id.starts_with("3f2a9c1e"))
        );

        let legacy = DailyAttributes::new(None, None, Some("daily"));
        assert!(legacy.is_daily());
        assert_eq!(legacy.template_id(), None);
        assert_eq!(
            legacy.resolve_date("2026-12-01").as_deref(),
            Some("2026-12-01")
        );
        // A plain ISO title is not a daily on its own for identity checks.
        assert_eq!(
            DailyAttributes::new(None, None, None).resolve_date("2026-12-01"),
            None
        );

        // Invalid dates are dropped instead of pretending to be a day.
        assert_eq!(normalize_daily_date("2026-02-30"), None);
        assert_eq!(
            normalize_daily_date("2024-02-29"),
            Some("2024-02-29".into())
        );
        let invalid = DailyAttributes::new(Some("daily"), Some("2026-02-30"), None);
        assert_eq!(invalid.date(), None);
        // The invalid date is dropped; the ISO title still identifies the day.
        assert_eq!(
            invalid.resolve_date("2026-12-01").as_deref(),
            Some("2026-12-01")
        );
        // A non-daily period is never a daily, even with an ISO date.
        assert_eq!(
            daily_date(Some("2026-12-01"), Some("weekly"), None, "2026-12-01"),
            None
        );
    }

    #[test]
    fn daily_matching_prefers_attributes_and_falls_back_to_iso_titles() {
        assert!(daily_matches(
            Some("daily"),
            Some("2026-12-01"),
            None,
            "Today",
            "2026-12-01"
        ));
        assert!(!daily_matches(
            Some("daily"),
            Some("2026-11-30"),
            None,
            "2026-12-01",
            "2026-12-01"
        ));
        // A page whose daily date points at another day is not reopened by title.
        assert!(!daily_matches(
            None,
            Some("2026-11-30"),
            Some("daily"),
            "2026-12-01",
            "2026-12-01"
        ));
        assert!(daily_matches(
            None,
            None,
            Some("daily"),
            "2026-12-01",
            "2026-12-01"
        ));
        // Title-only legacy page.
        assert!(daily_matches(None, None, None, "2026-12-01", "2026-12-01"));
        assert!(!daily_matches(None, None, None, "2026-12-01", "2026-12-02"));
        assert!(!daily_matches(
            Some("weekly"),
            Some("2026-12-01"),
            None,
            "2026-12-01",
            "2026-12-01"
        ));
        assert_eq!(
            daily_priority_match(
                Some("daily"),
                Some("2026-12-01"),
                None,
                "2026-12-01",
                "2026-12-01"
            ),
            3
        );
        assert_eq!(
            daily_priority_match(None, None, Some("daily"), "2026-12-01", "2026-12-01"),
            2
        );
        assert_eq!(
            daily_priority_match(None, None, None, "2026-12-01", "2026-12-01"),
            1
        );
        assert_eq!(
            daily_priority_match(Some("daily"), Some("2026-12-01"), None, "x", "bad"),
            0
        );
    }

    #[test]
    fn date_arithmetic_handles_year_boundaries() {
        assert_eq!(add_days("2026-12-31", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(add_days("2026-03-01", -1).as_deref(), Some("2026-02-28"));
        assert_eq!(add_days("2024-03-01", -1).as_deref(), Some("2024-02-29"));
        assert_eq!(add_days("2026-01-01", -1).as_deref(), Some("2025-12-31"));
    }

    #[test]
    fn daily_start_hour_shifts_early_morning_to_the_previous_day() {
        assert_eq!(daily_date_for_time("2026-12-22", 4, 5), "2026-12-21");
        assert_eq!(daily_date_for_time("2026-12-22", 5, 5), "2026-12-22");
        assert_eq!(daily_date_for_time("2026-01-01", 0, 5), "2025-12-31");
        assert_eq!(daily_date_for_time("2026-12-22", 0, 0), "2026-12-22");
        assert_eq!(daily_date_for_time("2026-12-22", 6, 5), "2026-12-22");
    }

    #[test]
    fn daily_start_hour_setting_accepts_only_zero_to_six() {
        assert_eq!(daily_start_hour(None), 0);
        assert_eq!(daily_start_hour(Some("")), 0);
        assert_eq!(daily_start_hour(Some("5")), 5);
        assert_eq!(daily_start_hour(Some(" 6 ")), 6);
        assert_eq!(daily_start_hour(Some("0")), 0);
        assert_eq!(daily_start_hour(Some("7")), 0);
        assert_eq!(daily_start_hour(Some("-1")), 0);
        assert_eq!(daily_start_hour(Some("five")), 0);
    }
}
