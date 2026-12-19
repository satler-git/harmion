use super::*;
use serde_json::json;

fn capture() -> Capture {
    Capture::from_view(&json!({
        "content": {
            "id": "11".repeat(32),
            "body": "one\ntwo\tthree",
            "kinds": ["capture"],
            "attributes": [
                {"namespace":"capture","key":"created_at_micros","value":1_700_000_000_000_000i64},
                {"namespace":"capture","key":"pinned","value":true}
            ]
        },
        "edit_token": "22".repeat(32),
        "conflicts": [],
        "deletion_conflict": false
    }))
    .unwrap()
}

#[test]
fn body_trim_removes_only_one_line_ending() {
    assert_eq!(trim_body("text \n\n".into()), "text \n");
    assert_eq!(trim_body("text\r\n".into()), "text");
    assert_eq!(trim_body("text".into()), "text");
}

#[test]
fn tsv_collapses_control_separators() {
    assert_eq!(one_line("one\ntwo\tthree"), "one two three");
}

#[test]
fn terminal_text_keeps_newlines_but_drops_escapes() {
    assert_eq!(terminal_text("a\x1b[31m\nb"), "a [31m\nb");
}

#[test]
fn token_validation_rejects_empty_and_short_values() {
    assert!(validate_token(&"a".repeat(64)).is_ok());
    assert!(validate_token("").is_err());
    assert!(validate_token("abc").is_err());
    assert!(validate_token(&"z".repeat(64)).is_err());
}

#[test]
fn maps_http_failures_to_exit_codes() {
    assert_eq!(
        exit_code(&Error::Client(harmion_client::Error::api_status(404))),
        3
    );
    assert_eq!(
        exit_code(&Error::Client(harmion_client::Error::api_status(401))),
        5
    );
    assert!(
        render_error(&Error::Client(harmion_client::Error::api_status(410))).contains("expired")
    );
}

#[test]
fn capture_body_at_limit_with_a_newline_is_rejected() {
    let mut raw = "a".repeat(MAX_CAPTURE_BYTES);
    raw.push('\n');
    assert!(prepare_body(raw).is_err());
    assert_eq!(
        prepare_body("a".repeat(MAX_CAPTURE_BYTES)).unwrap().len(),
        MAX_CAPTURE_BYTES
    );
}

#[test]
fn flags_include_state() {
    let mut capture = capture();
    capture.archived = true;
    capture.long = true;
    capture.session_open = true;
    assert_eq!(flags(&capture), "APLD ");
}

#[test]
fn prefix_and_full_id_are_normalized() {
    assert_eq!(normalize_id("  AABB  ").unwrap(), "aabb");
    assert_eq!(normalize_id("c").unwrap(), "c");
    assert!(normalize_id("").is_err());
    assert!(normalize_id("not-hex").is_err());
}

#[test]
fn list_prefixes_are_the_shortest_unique_prefixes() {
    let mut first = capture();
    first.id = "ca".repeat(32);
    let mut second = capture();
    second.id = "ce".repeat(32);
    let mut third = capture();
    third.id = "5b".repeat(32);
    assert_eq!(
        shortest_prefixes(&[first.clone(), second.clone(), third.clone()]),
        vec!["ca", "ce", "5"]
    );
    assert_eq!(
        shortest_prefixes(&[third.clone(), first.clone()]),
        vec!["5", "c"]
    );
}
