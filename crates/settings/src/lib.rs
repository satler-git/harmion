//! Shared Harmion settings schema and time-zone / logical-day arithmetic.
//!
//! Every client reads settings from Content with the single `harmion-settings`
//! kind. Multiple settings Contents are merged key by key in a deterministic
//! order, and the time-zone functions share one wall-clock rule across Rust and
//! Android.

use std::fmt;

use jiff::{
    Timestamp,
    civil::Date,
    tz::{AmbiguousOffset, TimeZone},
};

/// The only kind carried by a settings Content (`wiki` is not part of it).
pub const HARMION_SETTINGS_KIND: &str = "harmion-settings";

/// IANA time-zone identifier, e.g. `Asia/Tokyo`.
pub const HARMION_TIMEZONE: &str = "harmion.timezone";
/// Zero-padded 24-hour local start of the logical day, `00:00`..=`11:59`.
pub const HARMION_DAY_START: &str = "harmion.day-start";
/// Template Content ID for generated daily notes.
pub const FOLIO_DAILY_TEMPLATE: &str = "folio.daily-template";
/// Template Content ID for generated new pages.
pub const FOLIO_NEW_PAGE_TEMPLATE: &str = "folio.new-page-template";
/// Default home order key interpreted by Folio.
pub const FOLIO_HOME_SORT: &str = "folio.home-sort";

/// A validated local start of the logical day (`00:00`..=`11:59`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DayStart {
    pub hour: u8,
    pub minute: u8,
}

impl DayStart {
    /// Midnight, the default when no valid `harmion.day-start` is present.
    pub const MIDNIGHT: DayStart = DayStart { hour: 0, minute: 0 };

    /// Strictly parse a zero-padded `HH:MM` value.
    ///
    /// Only `00:00`..=`11:59` is accepted; no whitespace trimming is done here.
    pub fn parse(value: &str) -> Option<DayStart> {
        let bytes = value.as_bytes();
        if bytes.len() != 5 || bytes[2] != b':' {
            return None;
        }
        if !bytes[0].is_ascii_digit()
            || !bytes[1].is_ascii_digit()
            || !bytes[3].is_ascii_digit()
            || !bytes[4].is_ascii_digit()
        {
            return None;
        }
        let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
        let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
        if hour > 11 || minute > 59 {
            return None;
        }
        Some(DayStart { hour, minute })
    }

    /// Format as zero-padded `HH:MM`.
    pub fn format(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

impl fmt::Display for DayStart {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// Strictly parse a `HH:MM` start-of-day value (`00:00`..=`11:59`).
pub fn parse_day_start(value: &str) -> Option<DayStart> {
    DayStart::parse(value)
}

/// Format a start-of-day value as zero-padded `HH:MM`.
pub fn format_day_start(day_start: DayStart) -> String {
    day_start.format()
}

/// One attribute of a settings Content candidate, keyed by its full
/// `namespace.key` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsAttribute<'a> {
    pub key: &'a str,
    pub value: &'a str,
}

impl<'a> SettingsAttribute<'a> {
    pub const fn new(key: &'a str, value: &'a str) -> Self {
        Self { key, value }
    }
}

/// One `harmion-settings` Content candidate for deterministic resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsContent<'a> {
    pub id: &'a str,
    /// UTC Unix microseconds of the latest selected field version.
    pub updated_at: i64,
    pub attributes: &'a [SettingsAttribute<'a>],
}

impl<'a> SettingsContent<'a> {
    pub const fn new(
        id: &'a str,
        updated_at: i64,
        attributes: &'a [SettingsAttribute<'a>],
    ) -> Self {
        Self {
            id,
            updated_at,
            attributes,
        }
    }
}

/// Settings after key-wise merging over every `harmion-settings` candidate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedSettings {
    pub timezone: Option<String>,
    pub day_start: Option<DayStart>,
    pub folio_daily_template: Option<String>,
    pub folio_new_page_template: Option<String>,
    pub folio_home_sort: Option<String>,
}

impl ResolvedSettings {
    /// The resolved start of day, defaulting to midnight when unset.
    pub fn day_start_or_midnight(&self) -> DayStart {
        self.day_start.unwrap_or(DayStart::MIDNIGHT)
    }

    /// Resolve the configured time zone, falling back to the system local zone.
    pub fn resolve_timezone(&self) -> TimeZone {
        resolve_timezone(self.timezone.as_deref())
    }
}

/// Merge `harmion-settings` Contents deterministically.
///
/// Candidates are ordered by `updated_at` descending, then Content ID
/// ascending. For every known key, the first valid non-empty value from the
/// head of that order wins; a missing, empty or invalid value falls through to
/// the next candidate. One candidate may supply one key while a lower-priority
/// candidate supplies another.
pub fn resolve_settings(contents: &[SettingsContent<'_>]) -> ResolvedSettings {
    let mut ordered: Vec<&SettingsContent<'_>> = contents.iter().collect();
    ordered.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(b.id)));

    let mut resolved = ResolvedSettings::default();
    for content in ordered {
        for attribute in content.attributes {
            let value = attribute.value.trim();
            if value.is_empty() {
                continue;
            }
            if attribute.key == HARMION_TIMEZONE && resolved.timezone.is_none() {
                if validate_timezone(value) {
                    resolved.timezone = Some(value.to_owned());
                }
            } else if attribute.key == HARMION_DAY_START && resolved.day_start.is_none() {
                if let Some(day_start) = parse_day_start(value) {
                    resolved.day_start = Some(day_start);
                }
            } else if attribute.key == FOLIO_DAILY_TEMPLATE
                && resolved.folio_daily_template.is_none()
            {
                resolved.folio_daily_template = Some(value.to_owned());
            } else if attribute.key == FOLIO_NEW_PAGE_TEMPLATE
                && resolved.folio_new_page_template.is_none()
            {
                resolved.folio_new_page_template = Some(value.to_owned());
            } else if attribute.key == FOLIO_HOME_SORT && resolved.folio_home_sort.is_none() {
                resolved.folio_home_sort = Some(value.to_owned());
            }
        }
    }
    resolved
}

fn timezone_from_name(name: &str) -> Option<TimeZone> {
    if name.is_empty() || name.trim() != name {
        return None;
    }
    let time_zone = TimeZone::get(name).ok()?;
    time_zone.iana_name().is_some().then_some(time_zone)
}

/// Whether `iana` is a valid IANA time-zone identifier in the bundled TZDB.
pub fn validate_timezone(iana: &str) -> bool {
    timezone_from_name(iana).is_some()
}

/// Use a valid configured IANA time zone, else the system local zone, else UTC.
pub fn resolve_timezone(iana: Option<&str>) -> TimeZone {
    iana.and_then(|name| timezone_from_name(name.trim()))
        .or_else(|| TimeZone::try_system().ok())
        .unwrap_or(TimeZone::UTC)
}

fn timestamp_from_micros(micros: i64) -> Timestamp {
    Timestamp::from_microsecond(micros).unwrap_or({
        if micros < 0 {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        }
    })
}

fn local_datetime(instant_micros: i64, time_zone: &TimeZone) -> jiff::civil::DateTime {
    time_zone.to_datetime(timestamp_from_micros(instant_micros))
}

fn format_date(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// The logical date (`YYYY-MM-DD`) of a UTC instant in `time_zone`.
///
/// The local wall-clock `(hour, minute)` below `day_start` belongs to the
/// previous calendar date; `day_start` itself belongs to the new date.
pub fn logical_date(instant_micros: i64, time_zone: &TimeZone, day_start: DayStart) -> String {
    let local = local_datetime(instant_micros, time_zone);
    let hour = i8::try_from(day_start.hour).expect("day start hour is 0..=11");
    let minute = i8::try_from(day_start.minute).expect("day start minute is 0..=59");
    let before_start = local.hour() < hour || (local.hour() == hour && local.minute() < minute);
    let date = if before_start {
        local.date().yesterday().unwrap_or_else(|_| local.date())
    } else {
        local.date()
    };
    format_date(date)
}

/// The local wall-clock `HH:MM` of a UTC instant.
pub fn format_local_hhmm(instant_micros: i64, time_zone: &TimeZone) -> String {
    let local = local_datetime(instant_micros, time_zone);
    format!("{:02}:{:02}", local.hour(), local.minute())
}

/// The local `YYYY-MM-DD HH:MM:SS` used by Folio's `{now}` template variable.
pub fn format_local_now(instant_micros: i64, time_zone: &TimeZone) -> String {
    let local = local_datetime(instant_micros, time_zone);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute(),
        local.second()
    )
}

fn boundary_instants(date: Date, time_zone: &TimeZone, day_start: DayStart) -> Vec<Timestamp> {
    let hour = i8::try_from(day_start.hour).expect("day start hour is 0..=11");
    let minute = i8::try_from(day_start.minute).expect("day start minute is 0..=59");
    let datetime = date.at(hour, minute, 0, 0);
    match time_zone.to_ambiguous_timestamp(datetime).offset() {
        AmbiguousOffset::Unambiguous { offset } => offset
            .to_timestamp(datetime)
            .map_or_else(|_| Vec::new(), |timestamp| vec![timestamp]),
        AmbiguousOffset::Fold { before, after } => {
            let mut instants: Vec<Timestamp> = [before, after]
                .into_iter()
                .filter_map(|offset| offset.to_timestamp(datetime).ok())
                .collect();
            instants.sort();
            instants.dedup();
            instants
        }
        AmbiguousOffset::Gap { before, after } => {
            // In a gap the boundary is the first instant after it: the
            // transition timestamp, whose local clock has jumped past the
            // configured start.
            let transition = after
                .to_timestamp(datetime)
                .ok()
                .and_then(|before_transition| time_zone.following(before_transition).next())
                .map(|transition| transition.timestamp())
                .or_else(|| {
                    before
                        .to_timestamp(datetime)
                        .ok()
                        .and_then(|after_transition| {
                            time_zone
                                .preceding(after_transition)
                                .next()
                                .map(|transition| transition.timestamp())
                        })
                });
            transition.into_iter().collect()
        }
    }
}

fn next_boundary_after(
    now: Timestamp,
    time_zone: &TimeZone,
    day_start: DayStart,
) -> Option<Timestamp> {
    let local = time_zone.to_datetime(now);
    let date = local.date();
    let tomorrow = date.tomorrow().ok()?;
    let mut next: Option<Timestamp> = None;
    for candidate_date in [date, tomorrow] {
        for boundary in boundary_instants(candidate_date, time_zone, day_start) {
            if boundary > now && next.is_none_or(|current| boundary < current) {
                next = Some(boundary);
            }
        }
    }
    next
}

/// Milliseconds until the next `day_start` boundary in `time_zone`.
///
/// The result is always positive. A gap uses the transition instant that ends
/// the gap; a fold considers both occurrences and chooses the next one after
/// `now_micros`. The result is rounded up so a sub-millisecond remainder waits
/// at least one millisecond.
pub fn millis_until_next_day_boundary(
    now_micros: i64,
    time_zone: &TimeZone,
    day_start: DayStart,
) -> u64 {
    let now = timestamp_from_micros(now_micros);
    let Some(target) = next_boundary_after(now, time_zone, day_start) else {
        return 1;
    };
    let delta_micros = i128::from(target.as_microsecond()) - i128::from(now.as_microsecond());
    if delta_micros <= 0 {
        return 1;
    }
    let millis = (delta_micros + 999) / 1000;
    u64::try_from(millis).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn micros(rfc3339: &str) -> i64 {
        rfc3339
            .parse::<Timestamp>()
            .expect("valid RFC 3339 instant")
            .as_microsecond()
    }

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).expect("zone exists in the bundled TZDB")
    }

    #[test]
    fn day_start_parses_strict_zero_padded_values() {
        assert_eq!(
            parse_day_start("00:00"),
            Some(DayStart { hour: 0, minute: 0 })
        );
        assert_eq!(
            parse_day_start("11:59"),
            Some(DayStart {
                hour: 11,
                minute: 59
            })
        );
        assert_eq!(
            parse_day_start("04:30"),
            Some(DayStart {
                hour: 4,
                minute: 30
            })
        );
        assert_eq!(format_day_start(parse_day_start("04:30").unwrap()), "04:30");
    }

    #[test]
    fn day_start_rejects_unpadded_out_of_range_and_non_numeric_values() {
        for invalid in [
            "4:00", "12:00", "24:00", "04:60", "-1:00", "04:3", "04:300", "ab:cd",
        ] {
            assert_eq!(parse_day_start(invalid), None, "{invalid} must be rejected");
        }
    }

    #[test]
    fn timezone_validation_accepts_iana_names_and_rejects_garbage() {
        for valid in ["Asia/Tokyo", "UTC", "America/Los_Angeles"] {
            assert!(validate_timezone(valid), "{valid} must be valid");
        }
        for invalid in ["", "Not/AZone", " Asia/Tokyo", "Asia/Tokyo ", "Etc/Unknown"] {
            assert!(!validate_timezone(invalid), "{invalid} must be rejected");
        }
    }

    #[test]
    fn resolve_timezone_uses_valid_values_and_falls_back_for_invalid_ones() {
        assert_eq!(
            resolve_timezone(Some("Asia/Tokyo")).iana_name(),
            Some("Asia/Tokyo")
        );
        assert_eq!(
            resolve_timezone(Some("  Asia/Tokyo ")).iana_name(),
            Some("Asia/Tokyo")
        );
        let fallback = resolve_timezone(None);
        let invalid = resolve_timezone(Some("Not/AZone"));
        assert_eq!(invalid.iana_name(), fallback.iana_name());
    }

    #[test]
    fn day_start_boundary_switches_the_logical_date() {
        let tokyo = zone("Asia/Tokyo");
        let day_start = parse_day_start("04:30").unwrap();
        assert_eq!(
            logical_date(micros("2024-01-02T04:29:00+09:00"), &tokyo, day_start),
            "2024-01-01"
        );
        assert_eq!(
            logical_date(micros("2024-01-02T04:30:00+09:00"), &tokyo, day_start),
            "2024-01-02"
        );
        assert_eq!(
            logical_date(micros("2024-01-02T23:59:00+09:00"), &tokyo, day_start),
            "2024-01-02"
        );
    }

    #[test]
    fn midnight_day_start_keeps_the_calendar_date() {
        let tokyo = zone("Asia/Tokyo");
        let day_start = parse_day_start("00:00").unwrap();
        assert_eq!(
            logical_date(micros("2024-01-01T00:00:00+09:00"), &tokyo, day_start),
            "2024-01-01"
        );
        assert_eq!(
            logical_date(micros("2024-01-01T00:00:00Z"), &tokyo, day_start),
            "2024-01-01"
        );
    }

    #[test]
    fn same_instant_maps_to_each_zones_calendar_and_clock() {
        let instant = micros("2024-01-01T00:00:00Z");
        let day_start = parse_day_start("04:30").unwrap();
        let cases = [
            ("Asia/Tokyo", "2024-01-01", "09:00", "2024-01-01 09:00:00"),
            ("UTC", "2023-12-31", "00:00", "2024-01-01 00:00:00"),
            (
                "America/Los_Angeles",
                "2023-12-31",
                "16:00",
                "2023-12-31 16:00:00",
            ),
        ];
        for (name, date, hhmm, now) in cases {
            let time_zone = zone(name);
            assert_eq!(logical_date(instant, &time_zone, day_start), date, "{name}");
            assert_eq!(format_local_hhmm(instant, &time_zone), hhmm, "{name}");
            assert_eq!(format_local_now(instant, &time_zone), now, "{name}");
        }
    }

    #[test]
    fn dst_spring_gap_uses_the_transition_instant_as_the_boundary() {
        let los_angeles = zone("America/Los_Angeles");
        let day_start = parse_day_start("02:30").unwrap();
        // 2024-03-10 02:00 PST jumps to 03:00 PDT at 10:00Z.
        assert_eq!(
            logical_date(micros("2024-03-10T09:59:59Z"), &los_angeles, day_start),
            "2024-03-09"
        );
        assert_eq!(
            logical_date(micros("2024-03-10T10:00:00Z"), &los_angeles, day_start),
            "2024-03-10"
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-03-10T09:30:00Z"), &los_angeles, day_start),
            30 * 60 * 1000
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-03-10T10:00:00Z"), &los_angeles, day_start),
            23 * 60 * 60 * 1000 + 30 * 60 * 1000
        );
    }

    #[test]
    fn dst_fall_fold_handles_both_occurrences_of_day_start() {
        let los_angeles = zone("America/Los_Angeles");
        let day_start = parse_day_start("01:30").unwrap();
        // 2024-11-03 02:00 PDT falls back to 01:00 PST at 09:00Z.
        assert_eq!(
            logical_date(micros("2024-11-03T08:29:00Z"), &los_angeles, day_start),
            "2024-11-02"
        );
        assert_eq!(
            logical_date(micros("2024-11-03T08:30:00Z"), &los_angeles, day_start),
            "2024-11-03"
        );
        assert_eq!(
            logical_date(micros("2024-11-03T09:00:00Z"), &los_angeles, day_start),
            "2024-11-02"
        );
        assert_eq!(
            logical_date(micros("2024-11-03T09:30:00Z"), &los_angeles, day_start),
            "2024-11-03"
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-11-03T08:00:00Z"), &los_angeles, day_start),
            30 * 60 * 1000
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-11-03T08:45:00Z"), &los_angeles, day_start),
            45 * 60 * 1000
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-11-03T09:15:00Z"), &los_angeles, day_start),
            15 * 60 * 1000
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-11-03T09:30:00Z"), &los_angeles, day_start),
            24 * 60 * 60 * 1000
        );
    }

    #[test]
    fn next_boundary_is_positive_before_the_boundary_and_rounds_up() {
        let tokyo = zone("Asia/Tokyo");
        let day_start = parse_day_start("04:30").unwrap();
        assert_eq!(
            millis_until_next_day_boundary(
                micros("2024-01-02T04:29:59.999500+09:00"),
                &tokyo,
                day_start
            ),
            1
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-01-02T04:29:00+09:00"), &tokyo, day_start),
            60 * 1000
        );
        assert_eq!(
            millis_until_next_day_boundary(micros("2024-01-02T04:30:00+09:00"), &tokyo, day_start),
            24 * 60 * 60 * 1000
        );
    }

    #[test]
    fn settings_merge_orders_by_updated_at_desc_then_id_asc() {
        let older_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "UTC"),
            SettingsAttribute::new(FOLIO_DAILY_TEMPLATE, "old-daily"),
        ];
        let newer_b_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "Asia/Tokyo"),
            SettingsAttribute::new(FOLIO_HOME_SORT, "linked"),
        ];
        let newer_a_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "America/Los_Angeles"),
            SettingsAttribute::new(FOLIO_DAILY_TEMPLATE, "a-daily"),
        ];
        let older = SettingsContent::new("id-older", 100, &older_attributes);
        let newer_b = SettingsContent::new("id-b", 200, &newer_b_attributes);
        let newer_a = SettingsContent::new("id-a", 200, &newer_a_attributes);
        let resolved = resolve_settings(&[older, newer_b, newer_a]);
        assert_eq!(resolved.timezone.as_deref(), Some("America/Los_Angeles"));
        assert_eq!(resolved.folio_daily_template.as_deref(), Some("a-daily"));
        assert_eq!(resolved.folio_home_sort.as_deref(), Some("linked"));
        assert_eq!(resolved.folio_new_page_template, None);
    }

    #[test]
    fn settings_merge_skips_empty_invalid_and_untrimmed_values_per_key() {
        let high_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "   "),
            SettingsAttribute::new(HARMION_DAY_START, "12:00"),
            SettingsAttribute::new(FOLIO_NEW_PAGE_TEMPLATE, ""),
        ];
        let middle_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "Not/AZone"),
            SettingsAttribute::new(HARMION_DAY_START, " 04:30 "),
            SettingsAttribute::new(FOLIO_NEW_PAGE_TEMPLATE, " page-tpl "),
        ];
        let low_attributes = [
            SettingsAttribute::new(HARMION_TIMEZONE, "UTC"),
            SettingsAttribute::new(HARMION_DAY_START, "01:00"),
            SettingsAttribute::new(FOLIO_NEW_PAGE_TEMPLATE, "low-tpl"),
        ];
        let high = SettingsContent::new("high", 300, &high_attributes);
        let middle = SettingsContent::new("middle", 200, &middle_attributes);
        let low = SettingsContent::new("low", 100, &low_attributes);
        let resolved = resolve_settings(&[low, high, middle]);
        assert_eq!(resolved.timezone.as_deref(), Some("UTC"));
        assert_eq!(resolved.day_start, parse_day_start("04:30"));
        assert_eq!(
            resolved.folio_new_page_template.as_deref(),
            Some("page-tpl")
        );
    }

    #[test]
    fn resolved_settings_default_day_start_to_midnight_and_honor_timezone() {
        let resolved = ResolvedSettings {
            timezone: Some("Asia/Tokyo".to_owned()),
            ..ResolvedSettings::default()
        };
        assert_eq!(resolved.day_start_or_midnight(), DayStart::MIDNIGHT);
        assert_eq!(resolved.resolve_timezone().iana_name(), Some("Asia/Tokyo"));
    }
}
