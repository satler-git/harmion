//! `harmion-settings` Content parsing and resolution for Mote clients.
//!
//! Settings are merged by the shared pure rule in [`harmion_settings`]. This
//! module only turns App API read views into candidates and supplies the
//! fallback used when no settings Content is visible or readable.

use harmion_protocol::query::Condition;
use harmion_settings::{
    HARMION_SETTINGS_KIND, ResolvedSettings, SettingsAttribute, SettingsContent, resolve_settings,
};
use serde_json::Value as Json;
use std::collections::BTreeSet;

/// Query condition selecting every `harmion-settings` Content.
pub fn query_condition() -> Condition {
    Condition::Kind(HARMION_SETTINGS_KIND.to_owned())
}

/// Settings used when no `harmion-settings` Content is present or readable.
///
/// An unset time zone resolves to the device zone and an unset day start to
/// midnight.
pub fn fallback_settings() -> ResolvedSettings {
    ResolvedSettings::default()
}

/// Resolve every visible `harmion-settings` Content candidate in `views`.
///
/// Views whose kinds are not exactly `harmion-settings` (including a legacy
/// `wiki` combination) are ignored. Attributes are keyed by `namespace.key`
/// and resolved key by key by [`harmion_settings::resolve_settings`].
pub fn resolve_settings_views(views: &[Json]) -> ResolvedSettings {
    let candidates: Vec<Candidate> = views.iter().filter_map(candidate_from_view).collect();
    let attributes: Vec<Vec<SettingsAttribute<'_>>> = candidates
        .iter()
        .map(|candidate| {
            candidate
                .attributes
                .iter()
                .map(|(key, value)| SettingsAttribute::new(key, value))
                .collect()
        })
        .collect();
    let contents: Vec<SettingsContent<'_>> = candidates
        .iter()
        .zip(&attributes)
        .map(|(candidate, attributes)| {
            SettingsContent::new(&candidate.id, candidate.updated_at, attributes)
        })
        .collect();
    resolve_settings(&contents)
}

struct Candidate {
    id: String,
    updated_at: i64,
    attributes: Vec<(String, String)>,
}

fn candidate_from_view(view: &Json) -> Option<Candidate> {
    let content = view.get("content").and_then(Json::as_object)?;
    let id = content
        .get("id")
        .and_then(Json::as_str)
        .filter(|id| !id.is_empty())?
        .to_owned();
    let kinds = content.get("kinds").and_then(Json::as_array)?;
    let mut parsed_kinds = BTreeSet::new();
    for kind in kinds {
        parsed_kinds.insert(kind.as_str()?);
    }
    if parsed_kinds != BTreeSet::from([HARMION_SETTINGS_KIND]) {
        return None;
    }
    let attributes = content
        .get("attributes")
        .and_then(Json::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let namespace = entry.get("namespace").and_then(Json::as_str)?;
                    let key = entry.get("key").and_then(Json::as_str)?;
                    if namespace.is_empty() || key.is_empty() {
                        return None;
                    }
                    let value = match entry.get("value") {
                        None | Some(Json::Null) => String::new(),
                        Some(Json::String(value)) => value.clone(),
                        Some(other) => other.to_string(),
                    };
                    Some((format!("{namespace}.{key}"), value))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Candidate {
        id,
        updated_at: updated_at(view),
        attributes,
    })
}

fn updated_at(view: &Json) -> i64 {
    match view.get("updated_at") {
        Some(Json::String(value)) => value.parse().unwrap_or(0),
        Some(Json::Number(value)) => value.as_i64().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_settings::{
        DayStart, HARMION_DAY_START, HARMION_TIMEZONE, format_local_hhmm, logical_date,
        parse_day_start, resolve_timezone,
    };
    use serde_json::json;

    fn settings_view(id: &str, updated_at: i64, kinds: &[&str], attributes: Json) -> Json {
        json!({
            "content": {
                "id": id,
                "body": "",
                "kinds": kinds,
                "attributes": attributes,
            },
            "updated_at": updated_at.to_string(),
            "conflicts": [],
            "deletion_conflict": false,
        })
    }

    fn attribute(namespace: &str, key: &str, value: Json) -> Json {
        json!({"namespace": namespace, "key": key, "value": value})
    }

    #[test]
    fn missing_or_non_settings_views_fall_back_to_defaults() {
        let resolved = resolve_settings_views(&[]);
        assert_eq!(resolved, fallback_settings());
        assert_eq!(resolved.timezone, None);
        assert_eq!(resolved.day_start, None);
        assert_eq!(resolved.day_start_or_midnight(), DayStart::MIDNIGHT);
        assert_eq!(
            resolve_timezone(resolved.timezone.as_deref()).iana_name(),
            resolve_timezone(None).iana_name()
        );

        let ignored = resolve_settings_views(&[
            settings_view("wiki-only", 999, &["wiki"], json!([])),
            settings_view(
                "mixed",
                999,
                &["wiki", HARMION_SETTINGS_KIND],
                json!([attribute("harmion", "timezone", json!("Asia/Tokyo"))]),
            ),
            settings_view("legacy", 999, &["folio-settings"], json!([])),
        ]);
        assert_eq!(ignored, fallback_settings());
    }

    #[test]
    fn settings_views_resolve_keys_across_contents_deterministically() {
        let older = settings_view(
            "id-older",
            100,
            &[HARMION_SETTINGS_KIND],
            json!([
                attribute("harmion", "timezone", json!("UTC")),
                attribute("harmion", "day-start", json!("01:00")),
            ]),
        );
        let newer_b = settings_view(
            "id-b",
            200,
            &[HARMION_SETTINGS_KIND],
            json!([attribute("harmion", "timezone", json!("Asia/Tokyo"))]),
        );
        let newer_a = settings_view(
            "id-a",
            200,
            &[HARMION_SETTINGS_KIND],
            json!([attribute(
                "harmion",
                "timezone",
                json!("America/Los_Angeles")
            )]),
        );
        let resolved = resolve_settings_views(&[older, newer_b, newer_a]);
        assert_eq!(resolved.timezone.as_deref(), Some("America/Los_Angeles"));
        assert_eq!(resolved.day_start, parse_day_start("01:00"));

        let invalid_high = settings_view(
            "high",
            300,
            &[HARMION_SETTINGS_KIND],
            json!([
                attribute("harmion", "timezone", json!("Not/AZone")),
                attribute("harmion", "day-start", json!("12:00")),
            ]),
        );
        let valid_low = settings_view(
            "low",
            100,
            &[HARMION_SETTINGS_KIND],
            json!([
                attribute("harmion", "timezone", json!("UTC")),
                attribute("harmion", "day-start", json!("04:00")),
            ]),
        );
        let resolved = resolve_settings_views(&[invalid_high, valid_low]);
        assert_eq!(resolved.timezone.as_deref(), Some("UTC"));
        assert_eq!(resolved.day_start, parse_day_start("04:00"));
    }

    #[test]
    fn settings_views_accept_empty_and_null_attribute_values() {
        let view = settings_view(
            "id",
            10,
            &[HARMION_SETTINGS_KIND],
            json!([
                {"namespace": "harmion", "key": "timezone", "value": null},
                attribute("harmion", "day-start", json!(" 04:00 ")),
                {"namespace": "", "key": "ignored", "value": "x"},
            ]),
        );
        let resolved = resolve_settings_views(&[view]);
        assert_eq!(resolved.timezone, None);
        assert_eq!(resolved.day_start, parse_day_start("04:00"));
    }

    #[test]
    fn settings_views_use_the_shared_attribute_keys() {
        assert_eq!(HARMION_TIMEZONE, "harmion.timezone");
        assert_eq!(HARMION_DAY_START, "harmion.day-start");
        let view = settings_view(
            "id",
            10,
            &[HARMION_SETTINGS_KIND],
            json!([
                attribute("harmion", "timezone", json!("Asia/Tokyo")),
                attribute("harmion", "day-start", json!("04:00")),
            ]),
        );
        let resolved = resolve_settings_views(&[view]);
        assert_eq!(resolved.timezone.as_deref(), Some("Asia/Tokyo"));
        assert_eq!(resolved.day_start, parse_day_start("04:00"));
    }

    #[test]
    fn resolved_settings_drive_logical_dates_and_wall_clock_labels() {
        let cases = [
            (
                "Asia/Tokyo",
                [
                    ("2027-01-01", 1_798_828_200_000_000i64),
                    ("2027-01-02", 1_798_830_000_000_000i64),
                ],
                "09:00",
            ),
            (
                "America/Los_Angeles",
                [
                    ("2024-01-01", 1_704_195_000_000_000i64),
                    ("2024-01-02", 1_704_196_800_000_000i64),
                ],
                "16:00",
            ),
            (
                "UTC",
                [
                    ("2024-01-01", 1_704_166_200_000_000i64),
                    ("2024-01-02", 1_704_168_000_000_000i64),
                ],
                "00:00",
            ),
        ];
        for (timezone, [(before_date, before), (at_date, at)], label) in cases {
            let view = settings_view(
                "id",
                10,
                &[HARMION_SETTINGS_KIND],
                json!([
                    attribute("harmion", "timezone", json!(timezone)),
                    attribute("harmion", "day-start", json!("04:00")),
                ]),
            );
            let resolved = resolve_settings_views(&[view]);
            let zone = resolved.resolve_timezone();
            let day_start = resolved.day_start_or_midnight();
            assert_eq!(day_start, parse_day_start("04:00").unwrap(), "{timezone}");
            assert_eq!(
                logical_date(before, &zone, day_start),
                before_date,
                "{timezone}"
            );
            assert_eq!(logical_date(at, &zone, day_start), at_date, "{timezone}");
            assert_eq!(
                format_local_hhmm(1_704_067_200_000_000, &zone),
                label,
                "{timezone}"
            );
        }
    }
}
