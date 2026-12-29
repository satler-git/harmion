use super::*;

fn test_subscription() -> Subscription {
    Subscription::from_checkpoint(harmion_client::SubscriptionCheckpoint {
        id: harmion_protocol::subscription::SubscriptionId([0; 32]),
        cursor: harmion_protocol::subscription::ResumeCursor([0; 32]),
        sequence: 0,
        contents: BTreeMap::new(),
    })
    .expect("an empty checkpoint is a valid subscription")
}

#[test]
fn unsubscribe_during_a_blocking_next_is_not_resurrected() {
    let mut registry = SubscriptionRegistry::default();
    registry.subscriptions.insert(1, test_subscription());
    // `subscription_next` takes the state before it blocks.
    let state = registry.take(1).expect("subscription is live");
    // `unsubscribe` runs while the native call is still blocked.
    assert!(registry.take(1).is_none());
    registry.cancelled.insert(1);
    // The call returns: the tombstone wins and the state is handed back so the
    // caller can unsubscribe it instead of reinserting it.
    assert!(registry.put_back(1, state).is_some());
    assert!(registry.subscriptions.is_empty());
    assert!(registry.cancelled.is_empty());
}

#[test]
fn client_handle_table_has_a_limit() {
    assert!(!at_client_capacity(0));
    assert!(!at_client_capacity(MAX_CLIENTS - 1));
    assert!(at_client_capacity(MAX_CLIENTS));
}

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
        serde_json::from_str::<Value>(&token_refresh("{}", "aa", "bb")).unwrap()["error"]["code"],
        "invalid_connection"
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
        serde_json::from_str::<Value>(&search(9999, "x", "", condition, 33)).unwrap()["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&search(9999, "x", "[]", condition, 32)).unwrap()["error"]["code"],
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

#[test]
fn api_error_reply_keeps_http_code_and_exposes_v2_api_code() {
    let error = harmion_client::Error::Api(harmion_client::ApiError {
        status: 409,
        code: Some(harmion_client::ApiErrorCode::InterpreterMismatch),
        index: None,
        body: br#"{"error":"interpreter_mismatch"}"#.to_vec(),
    });
    let reply: Value = serde_json::from_str(&failure(&error)).unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], "http_409");
    assert_eq!(reply["error"]["api_code"], "interpreter_mismatch");
    assert_eq!(reply["error"]["http_status"], 409);
}
