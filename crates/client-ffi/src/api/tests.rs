use super::*;

#[test]
fn unknown_handles_and_bad_inputs_are_json_errors() {
    assert_eq!(
        serde_json::from_str::<Value>(&call_raw(9999, "get", "")).unwrap()["error"]["code"],
        "unknown_handle"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&get(9999, "zz")).unwrap()["error"]["code"],
        "invalid_content_id"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&connect("{}", "00")).unwrap()["error"]["code"],
        "invalid_connection"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&oauth_refresh("https://example.com", "00", "aa", "bb"))
            .unwrap()["error"]["code"],
        "invalid_discovery"
    );
    assert!(random_hex(32).contains("\"hex\""));
}

#[test]
fn search_bridge_parses_fields_and_validates_before_network() {
    assert_eq!(search_fields("").unwrap(), None);
    assert_eq!(search_fields("[]").unwrap(), None);
    assert_eq!(
        search_fields(r#"[{"type":"body"}]"#).unwrap(),
        Some(vec![SearchField::Body])
    );
    assert!(search_fields(r#"[{"type":"unknown"}]"#).is_err());
    let condition = r#"{"type":"and","conditions":[]}"#;
    assert_eq!(
        serde_json::from_str::<Value>(&search(9999, "x", "", condition, 0)).unwrap()["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&search(9999, "x", "", condition, 33)).unwrap()["error"]
            ["code"],
        "invalid_request"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&search(9999, "x", "[]", condition, 32)).unwrap()["error"]
            ["code"],
        "unknown_handle"
    );
    let cursor = "00".repeat(32);
    assert_eq!(
        serde_json::from_str::<Value>(&search_next(9999, &cursor, 0)).unwrap()["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&search_next(9999, "zz", 32)).unwrap()["error"]["code"],
        "invalid_cursor"
    );
}

#[test]
fn query_limits_are_clamped_before_authentication() {
    // The condition parses, then the handle lookup fails: clamp happens first
    // so a bad limit never reaches the network.
    let reply = query(9999, r#"{"type":"and","conditions":[]}"#, 999);
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["error"]["code"],
        "unknown_handle"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&query(9999, "nope", 1)).unwrap()["error"]["code"],
        "invalid_condition"
    );
}
