use harmion_protocol::CodecError;
use harmion_protocol::interpreter::*;
use serde_json::{Value, json};

fn manifest_json(name: &str) -> Value {
    json!({
        "contract_version": 2,
        "name": name,
        "title": "2-hop Related Pages",
        "description": "Returns pages reachable in one or two hops",
        "reads": ["wiki"],
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"}
    })
}

fn decode_value(value: &Value) -> Result<(ProviderManifest, String), CodecError> {
    decode_manifest(&serde_json::to_vec(value).unwrap())
}

fn digest_of(value: &Value) -> String {
    decode_value(value).unwrap().1
}

#[test]
fn hierarchical_names_and_patterns_follow_the_contract_grammar() {
    for name in [
        "wiki/2hop",
        "wiki/graph/2hop",
        "mote/threads",
        "a_b.c-d/e_f.g-h",
        "ledger/balance",
    ] {
        assert!(validate_provider_name(name).is_ok(), "{name}");
        assert!(validate_interpreter_name(name).is_ok(), "{name}");
    }

    let too_long = format!("wiki/{}", "a".repeat(124));
    assert_eq!(too_long.len(), 129);
    for name in [
        "",
        "wiki",
        "/wiki/a",
        "wiki/a/",
        "wiki//a",
        "wiki/./a",
        "wiki/../a",
        "wiki/.",
        "wiki/..",
        "wiki/*",
        "wiki/a*",
        "Wiki/a",
        "wiki/A",
        "wiki/a b",
        too_long.as_str(),
    ] {
        assert!(validate_provider_name(name).is_err(), "{name:?}");
    }

    for pattern in ["*", "wiki/*", "wiki/graph/*", "wiki/2hop", "ledger/balance"] {
        assert!(validate_pattern(pattern).is_ok(), "{pattern}");
    }
    let too_long_pattern = format!("wiki/{}/*", "a".repeat(122));
    assert_eq!(too_long_pattern.len(), 129);
    for pattern in [
        "",
        "wiki",
        "*/foo",
        "wiki/a*",
        "wiki//*",
        "/*",
        "wiki/graph**",
        "wiki/*/*",
        "Wiki/*",
        "wiki/a/b*",
        too_long_pattern.as_str(),
    ] {
        assert!(validate_pattern(pattern).is_err(), "{pattern:?}");
    }

    assert!(pattern_matches("wiki/*", "wiki/2hop"));
    assert!(pattern_matches("wiki/*", "wiki/graph/2hop"));
    assert!(!pattern_matches("wiki/*", "ledger/balance"));
    assert!(!pattern_matches("wiki/*", "wiki2/2hop"));
    assert!(pattern_matches("wiki/graph/*", "wiki/graph/2hop"));
    assert!(!pattern_matches("wiki/graph/*", "wiki/2hop"));
    assert!(pattern_matches("wiki/2hop", "wiki/2hop"));
    assert!(!pattern_matches("wiki/2hop", "wiki/3hop"));
    assert!(pattern_matches("*", "anything/valid"));
    assert!(!pattern_matches("*", "invalid"));
    assert!(!pattern_matches("bad*", "wiki/2hop"));

    assert!(!patterns_match(&[], "wiki/2hop"));
    assert!(patterns_match(
        &["ledger/balance".into(), "wiki/*".into()],
        "wiki/2hop"
    ));

    let empty: Vec<String> = Vec::new();
    assert!(patterns_is_subset(&empty, &empty));
    assert!(patterns_is_subset(&empty, &["wiki/*".into()]));
    assert!(!patterns_is_subset(&["wiki/*".into()], &empty));
    assert!(patterns_is_subset(
        &["wiki/2hop".into()],
        &["wiki/*".into()]
    ));
    assert!(patterns_is_subset(&["wiki/*".into()], &["*".into()]));
    assert!(!patterns_is_subset(&["*".into()], &["wiki/*".into()]));
    assert!(patterns_is_subset(
        &["wiki/graph/*".into()],
        &["wiki/*".into()]
    ));
    assert!(patterns_is_subset(&["wiki/a/*".into()], &["wiki/*".into()]));
    assert!(!patterns_is_subset(
        &["wiki/*".into()],
        &["wiki/graph/*".into()]
    ));
    assert!(!patterns_is_subset(
        &["wiki/graph/*".into()],
        &["wiki/graphx/*".into()]
    ));
    assert!(patterns_is_subset(
        &["wiki/2hop".into(), "ledger/balance".into()],
        &["wiki/*".into(), "ledger/balance".into()]
    ));
}

#[test]
fn grant_spec_uses_symmetric_pattern_lists() {
    let old: harmion_protocol::GrantSpec =
        serde_json::from_str(r#"{"read":{"type":"all"},"write":null}"#).unwrap();
    assert!(old.provide_patterns.is_empty());
    assert!(old.call_patterns.is_empty());
    assert!(old.write.is_none());

    let omitted: harmion_protocol::GrantSpec =
        serde_json::from_str(r#"{"read":{"type":"all"}}"#).unwrap();
    assert!(omitted.write.is_none());

    let spec = harmion_protocol::GrantSpec {
        read: Some(harmion_protocol::FilterSpec::All),
        write: None,
        provide_patterns: vec!["wiki/*".into()],
        call_patterns: vec!["*".into()],
    };
    harmion_protocol::validate_grant_spec(&spec).unwrap();
    let encoded = serde_json::to_value(&spec).unwrap();
    assert_eq!(encoded["provide_patterns"], json!(["wiki/*"]));
    assert_eq!(encoded["call_patterns"], json!(["*"]));
    assert!(encoded.get("call").is_none());
    assert!(encoded.get("provide").is_none());
    assert!(encoded.get("provide_names").is_none());

    let invalid_pattern = harmion_protocol::GrantSpec {
        read: None,
        write: None,
        provide_patterns: vec!["wiki/a*".into()],
        call_patterns: Vec::new(),
    };
    assert!(harmion_protocol::validate_grant_spec(&invalid_pattern).is_err());
    let duplicate = harmion_protocol::GrantSpec {
        read: None,
        write: None,
        provide_patterns: vec!["wiki/*".into(), "wiki/*".into()],
        call_patterns: Vec::new(),
    };
    assert!(harmion_protocol::validate_grant_spec(&duplicate).is_err());
    let too_many = harmion_protocol::GrantSpec {
        read: None,
        write: None,
        provide_patterns: (0..=MAX_PATTERNS)
            .map(|index| format!("wiki/p{index}"))
            .collect(),
        call_patterns: Vec::new(),
    };
    assert!(harmion_protocol::validate_grant_spec(&too_many).is_err());
}

#[test]
fn manifest_digest_is_canonical_and_deterministic() {
    let first = br#"{
        "contract_version": 2,
        "name": "wiki/2hop",
        "title": "T",
        "description": "D",
        "reads": ["wiki"],
        "input_schema": {
            "type": "object",
            "properties": {
                "z": {"type": "string"},
                "a": {"type": "integer"}
            }
        },
        "output_schema": {"type": "object", "properties": {"b": {"type": "string"}, "a": {"type": "string"}}}
    }"#;
    let reordered = br#"{
        "output_schema": {"properties": {"a": {"type": "string"}, "b": {"type": "string"}}, "type": "object"},
        "input_schema": {"properties": {"a": {"type": "integer"}, "z": {"type": "string"}}, "type": "object"},
        "reads": ["wiki"],
        "description": "D",
        "title": "T",
        "name": "wiki/2hop",
        "contract_version": 2
    }"#;
    let (_, digest_a) = decode_manifest(first).unwrap();
    let (_, digest_b) = decode_manifest(reordered).unwrap();
    assert_eq!(digest_a, digest_b);
    assert_eq!(digest_a.len(), 64);
    assert!(
        digest_a
            .bytes()
            .all(|byte| { byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) })
    );

    let omitted = manifest_json("wiki/2hop");
    let mut explicit = omitted.clone();
    explicit["max_concurrency"] = json!(DEFAULT_MAX_CONCURRENCY);
    assert_ne!(digest_of(&omitted), digest_of(&explicit));

    let mut explicit_examples = omitted.clone();
    explicit_examples["examples"] = json!([]);
    assert_ne!(digest_of(&omitted), digest_of(&explicit_examples));

    // Non-ASCII keys are ordered by UTF-8 bytes (a < z < ä < あ) and the
    // canonical bytes are exactly this expected SHA-256 input.
    let raw = r#"{"contract_version":2,"name":"wiki/2hop","title":"T","description":"D","reads":[],"input_schema":{"type":"object","properties":{"z":{"type":"string"},"ä":{"type":"string"},"あ":{"type":"string"},"a":{"type":"string"}}},"output_schema":{"type":"object"}}"#;
    let (_, digest) = decode_manifest(raw.as_bytes()).unwrap();
    assert_eq!(
        digest,
        "2bf2fba36d31eb38cf50ecf21a2107aec70879d4029a7123dc3b41ec224edc44"
    );
    let reordered_raw = r#"{"output_schema":{"type":"object"},"input_schema":{"properties":{"a":{"type":"string"},"あ":{"type":"string"},"z":{"type":"string"},"ä":{"type":"string"}},"type":"object"},"reads":[],"description":"D","title":"T","name":"wiki/2hop","contract_version":2}"#;
    assert_eq!(decode_manifest(reordered_raw.as_bytes()).unwrap().1, digest);
}

#[test]
fn manifest_validation_enforces_fields_limits_and_strictness() {
    let valid = manifest_json("wiki/2hop");
    let (decoded, digest) = decode_value(&valid).unwrap();
    assert_eq!(decoded.name, "wiki/2hop");
    assert_eq!(decoded.contract_version, CONTRACT_VERSION);
    assert_eq!(digest, validate_manifest(&decoded).unwrap());
    assert_eq!(decoded.effective_max_concurrency(), DEFAULT_MAX_CONCURRENCY);

    for missing in [
        "contract_version",
        "name",
        "title",
        "description",
        "reads",
        "input_schema",
        "output_schema",
    ] {
        let mut value = valid.clone();
        value.as_object_mut().unwrap().remove(missing);
        assert!(decode_value(&value).is_err(), "missing {missing}");
    }

    let mut version_one = valid.clone();
    version_one["contract_version"] = json!(1);
    assert!(matches!(
        decode_value(&version_one),
        Err(CodecError::UnsupportedVersion(1))
    ));
    let mut version_three = valid.clone();
    version_three["contract_version"] = json!(3);
    assert!(matches!(
        decode_value(&version_three),
        Err(CodecError::UnsupportedVersion(3))
    ));

    for invalid_name in ["wiki", "Wiki/a", "wiki/*", "wiki/.."] {
        let mut value = valid.clone();
        value["name"] = json!(invalid_name);
        assert!(decode_value(&value).is_err(), "{invalid_name}");
    }

    let mut empty_title = valid.clone();
    empty_title["title"] = json!("");
    assert!(decode_value(&empty_title).is_err());
    let mut long_title = valid.clone();
    long_title["title"] = json!("x".repeat(MAX_TITLE_BYTES + 1));
    assert!(decode_value(&long_title).is_err());
    let mut control_title = valid.clone();
    control_title["title"] = json!("bad\u{7}title");
    assert!(decode_value(&control_title).is_err());
    let mut empty_description = valid.clone();
    empty_description["description"] = json!("");
    assert!(decode_value(&empty_description).is_err());
    let mut long_description = valid.clone();
    long_description["description"] = json!("x".repeat(MAX_DESCRIPTION_BYTES + 1));
    assert!(decode_value(&long_description).is_err());

    let mut empty_reads = valid.clone();
    empty_reads["reads"] = json!([]);
    assert!(decode_value(&empty_reads).is_ok());
    let mut wildcard_reads = valid.clone();
    wildcard_reads["reads"] = json!(["*"]);
    assert!(decode_value(&wildcard_reads).is_ok());
    let mut mixed_wildcard = valid.clone();
    mixed_wildcard["reads"] = json!(["*", "wiki"]);
    assert!(decode_value(&mixed_wildcard).is_err());
    let mut duplicate_reads = valid.clone();
    duplicate_reads["reads"] = json!(["wiki", "wiki"]);
    assert!(matches!(
        decode_value(&duplicate_reads),
        Err(CodecError::Duplicate)
    ));
    let mut too_many_reads = valid.clone();
    too_many_reads["reads"] = json!(
        (0..=MAX_READS)
            .map(|index| format!("kind{index}"))
            .collect::<Vec<_>>()
    );
    assert!(decode_value(&too_many_reads).is_err());
    let mut control_read = valid.clone();
    control_read["reads"] = json!(["wi\u{7}ki"]);
    assert!(decode_value(&control_read).is_err());

    let mut non_object_schema = valid.clone();
    non_object_schema["input_schema"] = json!([]);
    assert!(decode_value(&non_object_schema).is_err());
    let mut huge_schema = valid.clone();
    huge_schema["input_schema"] =
        json!({"type": "object", "description": "x".repeat(MAX_SCHEMA_BYTES)});
    assert!(decode_value(&huge_schema).is_err());

    let mut too_many_examples = valid.clone();
    too_many_examples["examples"] = json!(
        (0..=MAX_EXAMPLES)
            .map(|_| json!({"summary": "s", "input": {}}))
            .collect::<Vec<_>>()
    );
    assert!(decode_value(&too_many_examples).is_err());
    let mut empty_summary = valid.clone();
    empty_summary["examples"] = json!([{"summary": "", "input": {}}]);
    assert!(decode_value(&empty_summary).is_err());
    let mut long_summary = valid.clone();
    long_summary["examples"] =
        json!([{"summary": "x".repeat(MAX_EXAMPLE_SUMMARY_BYTES + 1), "input": {}}]);
    assert!(decode_value(&long_summary).is_err());
    let mut good_examples = valid.clone();
    good_examples["examples"] = json!([{"summary": "run", "input": {"limit": 1}}]);
    good_examples["max_concurrency"] = json!(MAX_PROVIDER_CONCURRENCY);
    good_examples["runtime"] = json!({"kind": "systemw_wasm", "instance_id": "inst-1"});
    assert!(decode_value(&good_examples).is_ok());

    for invalid in [0, MAX_PROVIDER_CONCURRENCY + 1] {
        let mut value = valid.clone();
        value["max_concurrency"] = json!(invalid);
        assert!(decode_value(&value).is_err(), "max_concurrency {invalid}");
    }

    let mut bad_runtime_kind = valid.clone();
    bad_runtime_kind["runtime"] = json!({"kind": "browser"});
    assert!(decode_value(&bad_runtime_kind).is_err());
    let mut empty_instance = valid.clone();
    empty_instance["runtime"] = json!({"kind": "external_process", "instance_id": ""});
    assert!(decode_value(&empty_instance).is_err());
    let mut long_instance = valid.clone();
    long_instance["runtime"] = json!({
        "kind": "external_process",
        "instance_id": "x".repeat(MAX_RUNTIME_INSTANCE_ID_BYTES + 1)
    });
    assert!(decode_value(&long_instance).is_err());
    let mut unknown_runtime_field = valid.clone();
    unknown_runtime_field["runtime"] = json!({"kind": "external_process", "extra": true});
    assert!(decode_value(&unknown_runtime_field).is_err());
    let mut unknown_example_field = valid.clone();
    unknown_example_field["examples"] = json!([{"summary": "run", "input": {}, "extra": true}]);
    assert!(decode_value(&unknown_example_field).is_err());

    let mut unknown_field = valid.clone();
    unknown_field["extra"] = json!(true);
    assert!(decode_value(&unknown_field).is_err());
    let mut default_query = valid.clone();
    default_query["default_query"] = json!({"kinds": ["wiki"]});
    assert!(decode_value(&default_query).is_err());

    let oversized = vec![b' '; MAX_MANIFEST_BYTES + 1];
    assert!(matches!(
        decode_manifest(&oversized),
        Err(CodecError::TooLarge)
    ));

    // Reserved serde_json private markers must be rejected, not reinterpreted.
    let marker = r#"{"$serde_json::private::Number":"123"}"#;
    let registration = format!(
        r#"{{"contract_version":2,"name":"ledger/balance","title":"T","description":"D","reads":[],"input_schema":{marker},"output_schema":{{}}}}"#
    );
    assert!(decode_manifest(registration.as_bytes()).is_err());
}

#[test]
fn call_requests_use_input_and_pinning_fields() {
    let request = json!({
        "invocation_id": "11".repeat(32),
        "provider": "wiki/2hop",
        "provider_id": "22".repeat(32),
        "manifest_digest": "33".repeat(32),
        "input": {"content_id": "abc"},
        "timeout_ms": 5000,
        "no_cache": true
    });
    let decoded = decode_call_request(&serde_json::to_vec(&request).unwrap()).unwrap();
    assert_eq!(decoded.provider, "wiki/2hop");
    assert_eq!(
        decoded.invocation_id.as_deref(),
        Some("11".repeat(32).as_str())
    );
    assert_eq!(
        decoded.provider_id.as_deref(),
        Some("22".repeat(32).as_str())
    );
    assert_eq!(
        decoded.manifest_digest.as_deref(),
        Some("33".repeat(32).as_str())
    );
    assert_eq!(decoded.timeout_ms, 5000);
    assert!(decoded.no_cache);

    let minimal = json!({"provider": "wiki/2hop"});
    let decoded = decode_call_request(&serde_json::to_vec(&minimal).unwrap()).unwrap();
    assert_eq!(decoded.timeout_ms, DEFAULT_TIMEOUT_MS);
    assert!(!decoded.no_cache);
    assert!(decoded.invocation_id.is_none());
    // Omitted `input` is accepted as JSON null (contract §4.3).
    assert_eq!(decoded.input, Value::Null);

    let mut deep = json!([]);
    for _ in 0..=MAX_INPUT_DEPTH {
        deep = json!([deep]);
    }
    for invalid in [
        json!({"provider": "Wiki/2hop"}),
        json!({"provider": "wiki/2hop", "timeout_ms": MIN_TIMEOUT_MS - 1}),
        json!({"provider": "wiki/2hop", "timeout_ms": MAX_TIMEOUT_MS + 1}),
        json!({"provider": "wiki/2hop", "contents": []}),
        json!({"provider": "wiki/2hop", "extra": 1}),
        json!({"provider": "wiki/2hop", "invocation_id": "11"}),
        json!({"provider": "wiki/2hop", "provider_id": "22"}),
        json!({"provider": "wiki/2hop", "manifest_digest": "33"}),
        json!({"provider": "wiki/2hop", "input": {"n": "1".repeat(MAX_INPUT_BYTES + 1)}}),
        json!({"provider": "wiki/2hop", "input": deep}),
    ] {
        assert!(
            decode_call_request(&serde_json::to_vec(&invalid).unwrap()).is_err(),
            "{invalid}"
        );
    }

    let oversized = vec![b' '; MAX_CALL_BODY_BYTES + 1];
    assert!(matches!(
        decode_call_request(&oversized),
        Err(CodecError::TooLarge)
    ));

    let marker = r#"{"$serde_json::private::Number":"123"}"#;
    let call = format!(r#"{{"provider":"ledger/balance","input":{marker}}}"#);
    assert!(decode_call_request(call.as_bytes()).is_err());
}

#[test]
fn discovery_and_watch_requests_validate_their_shapes() {
    let describe = decode_describe_request(
        serde_json::to_vec(&json!({"provider_id": "ab".repeat(32)}))
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    assert!(describe.provider_id.is_some());
    assert!(describe.name.is_none());
    let by_name = decode_describe_request(
        serde_json::to_vec(&json!({"name": "wiki/2hop"}))
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    assert_eq!(by_name.name.as_deref(), Some("wiki/2hop"));
    for invalid in [
        json!({}),
        json!({"provider_id": "ab".repeat(32), "name": "wiki/2hop"}),
        json!({"name": "Wiki/2hop"}),
        json!({"provider_id": "ab".repeat(32), "extra": 1}),
    ] {
        assert!(
            decode_describe_request(&serde_json::to_vec(&invalid).unwrap()).is_err(),
            "{invalid}"
        );
    }

    let watch = decode_watch_request(
        serde_json::to_vec(&json!({
            "watch_epoch": "ab".repeat(32),
            "since_sequence": "42"
        }))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    assert_eq!(watch.wait_ms, MAX_WATCH_WAIT_MS);
    for invalid in [
        json!({"watch_epoch": "ab".repeat(32), "since_sequence": "42", "wait_ms": MAX_WATCH_WAIT_MS + 1}),
        json!({"watch_epoch": "ab", "since_sequence": "42"}),
        json!({"watch_epoch": "ab".repeat(32), "since_sequence": ""}),
        json!({"watch_epoch": "ab".repeat(32), "since_sequence": "4x"}),
        json!({"watch_epoch": "ab".repeat(32), "since_sequence": "42", "extra": 1}),
    ] {
        assert!(
            decode_watch_request(&serde_json::to_vec(&invalid).unwrap()).is_err(),
            "{invalid}"
        );
    }

    let cancel = decode_cancel_request(
        serde_json::to_vec(&json!({"invocation_id": "ab".repeat(32)}))
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    assert_eq!(cancel.invocation_id, "ab".repeat(32));
    assert!(decode_cancel_request(br#"{"invocation_id":"ab"}"#).is_err());

    let response = CancelResponse { cancelled: true };
    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        json!({"cancelled": true})
    );

    let unregister = UnregisterRequest {
        provider_id: ProviderId([1; 32]),
    };
    assert_eq!(
        serde_json::to_value(&unregister).unwrap(),
        json!({"provider_id": "01".repeat(32)})
    );
    let unregistered = UnregisterResponse {
        unregistered: true,
        provider_id: ProviderId([1; 32]),
    };
    assert_eq!(
        serde_json::to_value(&unregistered).unwrap(),
        json!({"unregistered": true, "provider_id": "01".repeat(32)})
    );

    let summary = ProviderSummary {
        provider_id: ProviderId([1; 32]),
        owner_app_id: "02".repeat(32),
        owner_app_name: None,
        name: "wiki/2hop".into(),
        contract_version: CONTRACT_VERSION,
        title: "T".into(),
        description: "D".into(),
        reads: vec!["wiki".into()],
        manifest_digest: "03".repeat(32),
        status: ProviderStatus::Approved,
        connected: true,
        max_concurrency: DEFAULT_MAX_CONCURRENCY,
    };
    let value = serde_json::to_value(&summary).unwrap();
    assert_eq!(value["owner_app_name"], Value::Null);
    assert_eq!(value["status"], "approved");
    assert_eq!(
        serde_json::from_value::<ProviderSummary>(value).unwrap(),
        summary
    );

    let list = ListResponse {
        watch_epoch: "ab".repeat(32),
        sequence: "42".into(),
        providers: vec![summary],
    };
    let value = serde_json::to_value(&list).unwrap();
    assert_eq!(value["providers"][0]["name"], "wiki/2hop");
    assert_eq!(serde_json::from_value::<ListResponse>(value).unwrap(), list);

    let watch_response = WatchResponse {
        reset_required: true,
        watch_epoch: "ab".repeat(32),
        sequence: "0".into(),
        changed: true,
    };
    assert_eq!(
        serde_json::to_value(&watch_response).unwrap(),
        json!({
            "reset_required": true,
            "watch_epoch": "ab".repeat(32),
            "sequence": "0",
            "changed": true
        })
    );
}

#[test]
fn displays_allowlist_is_strict_and_bounded() {
    let valid = json!({
        "status": "ok",
        "data": {"pages": []},
        "displays": [
            {"media_type": "text/plain", "text": "ok"},
            {"media_type": "text/markdown", "text": "# hi"},
            {"media_type": "image/png", "encoding": "base64", "data": "YWJj"},
            {"media_type": "image/jpeg", "encoding": "base64", "data": "YQ==", "alt": "alt"},
            {"media_type": "image/webp", "encoding": "base64", "data": "YWJj"}
        ],
        "partial": true,
        "watermark": "w"
    });
    match decode_provider_result(valid.clone()).unwrap() {
        ProviderOutcome::Success {
            data,
            displays,
            partial,
            watermark,
        } => {
            assert_eq!(data, json!({"pages": []}));
            assert_eq!(displays.len(), 5);
            assert!(partial);
            assert_eq!(watermark.as_deref(), Some("w"));
        }
        _ => panic!("success"),
    }
    assert_eq!(
        serde_json::to_value(ProviderOutcome::Success {
            data: json!({"pages": []}),
            displays: vec![DisplayItem {
                media_type: "text/plain".into(),
                text: Some("ok".into()),
                encoding: None,
                data: None,
                alt: None,
            }],
            partial: false,
            watermark: None,
        })
        .unwrap(),
        json!({
            "status": "ok",
            "data": {"pages": []},
            "displays": [{"media_type": "text/plain", "text": "ok"}],
            "partial": false,
            "watermark": null
        })
    );

    let failure = json!({
        "status": "error",
        "error": {"code": "not_found", "message": "missing", "details": {"x": 1}}
    });
    assert!(matches!(
        decode_provider_result(failure).unwrap(),
        ProviderOutcome::Error(ProviderFailure { ref code, .. }) if code == "not_found"
    ));

    let too_many: Vec<Value> = (0..=MAX_DISPLAYS)
        .map(|_| json!({"media_type": "text/plain", "text": "x"}))
        .collect();
    let invalid_outcomes = vec![
        json!({"status": "ok"}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "text/html", "text": "<b>x</b>"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/svg+xml", "encoding": "base64", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "application/pdf", "encoding": "base64", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "text/plain"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "text/plain", "text": "x", "alt": "a"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "abc", "text": "x"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "utf8", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "BASE64", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "abc"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "not-base64!"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "YWJj="}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "YW Jj"}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "image/png", "encoding": "base64", "data": "abc", "alt": "x".repeat(MAX_DISPLAY_ALT_BYTES + 1)}]}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "text/plain", "text": "x", "extra": 1}]}),
        json!({"status": "ok", "data": null, "displays": too_many}),
        json!({"status": "ok", "data": null, "displays": [{"media_type": "text/plain", "text": "x".repeat(MAX_RESPONSE_BYTES)}]}),
        json!({"status": "ok", "data": null, "extra": 1}),
        json!({"status": "ok", "data": null, "partial": "yes"}),
        json!({"status": "ok", "data": null, "watermark": "x".repeat(MAX_WATERMARK_BYTES + 1)}),
        json!({"status": "error", "error": {"code": "Bad", "message": "x"}}),
        json!({"status": "error", "error": {"code": "", "message": "x"}}),
        json!({"status": "error", "error": {"code": "bad!", "message": "x"}}),
        json!({"status": "error", "error": {"code": "a".repeat(MAX_PROVIDER_ERROR_CODE_BYTES + 1), "message": "x"}}),
        json!({"status": "error", "error": {"code": "bad", "message": "x".repeat(MAX_PROVIDER_ERROR_MESSAGE_BYTES + 1)}}),
        json!({"status": "error", "error": {"code": "bad", "message": "x", "details": "x".repeat(MAX_PROVIDER_DETAILS_BYTES + 1)}}),
        json!({"status": "error", "error": {"code": "bad", "message": "x", "extra": 1}}),
        json!({"status": "error"}),
        json!({"status": "error", "error": {"code": "bad", "message": "x"}, "extra": 1}),
        json!({"status": "other"}),
    ];
    for invalid in invalid_outcomes {
        assert!(
            decode_provider_result(invalid.clone()).is_err(),
            "{invalid}"
        );
    }

    let at_cap: Vec<Value> = (0..MAX_DISPLAYS)
        .map(|_| json!({"media_type": "text/plain", "text": "x"}))
        .collect();
    assert!(
        decode_provider_result(json!({"status": "ok", "data": null, "displays": at_cap})).is_ok()
    );
}

#[test]
fn provider_data_shape_limits_are_enforced() {
    let mut at_depth_cap = json!(0);
    for _ in 0..MAX_RESPONSE_DEPTH {
        at_depth_cap = json!([at_depth_cap]);
    }
    assert!(decode_provider_result(json!({"status": "ok", "data": at_depth_cap.clone()})).is_ok());
    let too_deep = json!([at_depth_cap]);
    assert_eq!(
        decode_provider_result(json!({"status": "ok", "data": too_deep})).unwrap_err(),
        CodecError::TooDeep
    );

    let at_item_cap = Value::Array(vec![Value::Null; MAX_RESPONSE_ITEMS - 1]);
    assert!(decode_provider_result(json!({"status": "ok", "data": at_item_cap.clone()})).is_ok());
    let too_many = Value::Array(vec![Value::Null; MAX_RESPONSE_ITEMS]);
    assert_eq!(
        decode_provider_result(json!({"status": "ok", "data": too_many})).unwrap_err(),
        CodecError::TooManyItems
    );
}

#[test]
fn call_responses_round_trip_and_validate_envelopes() {
    let success = CallResponse {
        invocation_id: "11".repeat(32),
        provider_id: "22".repeat(32),
        manifest_digest: "33".repeat(32),
        outcome: ProviderOutcome::Success {
            data: json!({"pages": []}),
            displays: vec![DisplayItem {
                media_type: "text/markdown".into(),
                text: Some("- [[A]]".into()),
                encoding: None,
                data: None,
                alt: None,
            }],
            partial: false,
            watermark: None,
        },
    };
    validate_call_response(&success).unwrap();
    let bytes = serde_json::to_vec(&success).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["status"], "ok");
    assert_eq!(value["invocation_id"], "11".repeat(32));
    assert_eq!(value["manifest_digest"], "33".repeat(32));
    assert_eq!(value["partial"], false);
    assert_eq!(value["watermark"], Value::Null);
    assert_eq!(decode_call_response(&bytes).unwrap(), success);
    assert_eq!(success.status(), "ok");

    let error = CallResponse {
        invocation_id: "11".repeat(32),
        provider_id: "22".repeat(32),
        manifest_digest: "33".repeat(32),
        outcome: ProviderOutcome::Error(ProviderFailure {
            code: "not_found".into(),
            message: "missing".into(),
            details: Some(json!({})),
        }),
    };
    validate_call_response(&error).unwrap();
    let bytes = serde_json::to_vec(&error).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["status"], "error");
    assert_eq!(value["error"]["code"], "not_found");
    assert_eq!(decode_call_response(&bytes).unwrap(), error);
    assert_eq!(error.status(), "error");

    for invalid in [
        json!({"status": "ok", "data": null}),
        json!({
            "invocation_id": "11".repeat(32),
            "provider_id": "22".repeat(32),
            "manifest_digest": "33".repeat(32),
            "status": "ok",
            "data": null,
            "extra": 1
        }),
        json!({
            "invocation_id": "zz",
            "provider_id": "22".repeat(32),
            "manifest_digest": "33".repeat(32),
            "status": "ok",
            "data": null
        }),
        json!({
            "invocation_id": "11".repeat(32),
            "provider_id": "22".repeat(32),
            "manifest_digest": "33".repeat(32),
            "status": "ok",
            "data": null,
            "displays": [{"media_type": "text/html", "text": "<b>x</b>"}]
        }),
    ] {
        assert!(
            decode_call_response(&serde_json::to_vec(&invalid).unwrap()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn json_rpc_shapes_and_methods_are_unambiguous() {
    assert_eq!(RPC_ATTACH, "interpreter.attach");
    assert_eq!(RPC_DETACH, "interpreter.detach");
    assert_eq!(RPC_DETACHED, "interpreter.detached");
    assert_eq!(RPC_INVOKE, "interpreter.invoke");
    assert_eq!(RPC_RESULT_START, "interpreter.result.start");
    assert_eq!(RPC_RESULT_CHUNK, "interpreter.result.chunk");
    assert_eq!(RPC_CANCEL, "interpreter.cancel");
    assert_eq!(RPC_NOT_APPROVED, -32010);
    assert_eq!(RPC_PROVIDER_MISMATCH, -32011);
    assert_eq!(RPC_ALREADY_ATTACHED, -32012);
    assert_eq!(RPC_DIGEST_MISMATCH, -32013);

    let request = rpc_request(
        &json!("1"),
        RPC_ATTACH,
        json!({"provider_id": "11".repeat(32), "manifest_digest": "22".repeat(32)}),
    );
    assert!(matches!(
        decode_rpc(&serde_json::to_vec(&request).unwrap()).unwrap(),
        RpcMessage::Request { ref method, .. } if method == RPC_ATTACH
    ));
    let notification = rpc_notification(RPC_CANCEL, json!({"call_id": "33".repeat(32)}));
    assert!(matches!(
        decode_rpc(&serde_json::to_vec(&notification).unwrap()).unwrap(),
        RpcMessage::Notification { ref method, .. } if method == RPC_CANCEL
    ));
    let response = rpc_result(&json!("1"), json!({"ok": true}));
    assert!(matches!(
        decode_rpc(&serde_json::to_vec(&response).unwrap()).unwrap(),
        RpcMessage::Response { result: Ok(_), .. }
    ));
    let error = rpc_error(&json!("1"), RPC_NOT_APPROVED, "not approved");
    assert!(matches!(
        decode_rpc(&serde_json::to_vec(&error).unwrap()).unwrap(),
        RpcMessage::Response { result: Err(RpcFailure { code, .. }), .. } if code == RPC_NOT_APPROVED
    ));

    for invalid in [
        r#"{"jsonrpc":"2.0","id":"1","method":"x","result":null}"#,
        r#"{"jsonrpc":"2.0","id":"1","method":"x","error":{"code":1,"message":"x"}}"#,
        r#"{"jsonrpc":"1.0","id":"1","method":"x"}"#,
        r#"{"jsonrpc":"2.0","method":""}"#,
        r#"{"jsonrpc":"2.0","id":{"x":1},"method":"x"}"#,
    ] {
        assert!(decode_rpc(invalid.as_bytes()).is_err(), "{invalid}");
    }
    let too_large = vec![b' '; MAX_WS_FRAME_BYTES + 1];
    assert!(decode_rpc(&too_large).is_err());
}

#[test]
fn provider_ws_v2_message_types_round_trip() {
    let provider_id = ProviderId([0xab; 32]);
    let digest = "cd".repeat(32);
    let attach = decode_attach_params(json!({
        "provider_id": "ab".repeat(32),
        "manifest_digest": digest,
    }))
    .unwrap();
    assert_eq!(attach.provider_id, provider_id);
    assert_eq!(attach.manifest_digest, digest);
    assert!(decode_attach_params(json!({"provider_id": "ab".repeat(32)})).is_err());
    assert!(
        decode_attach_params(json!({
            "provider_id": "ab".repeat(32),
            "manifest_digest": "cd",
        }))
        .is_err()
    );
    assert!(
        decode_attach_params(json!({
            "provider_id": "ab".repeat(32),
            "manifest_digest": digest,
            "extra": 1,
        }))
        .is_err()
    );

    let attach_result = AttachResult {
        attached: true,
        provider_id,
        manifest_digest: digest.clone(),
        name: "wiki/2hop".into(),
    };
    assert_eq!(
        serde_json::from_value::<AttachResult>(serde_json::to_value(&attach_result).unwrap())
            .unwrap(),
        attach_result
    );

    let detach = decode_detach_params(json!({"provider_id": "ab".repeat(32)})).unwrap();
    assert_eq!(detach.provider_id, provider_id);
    let detach_result = DetachResult {
        detached: true,
        provider_id,
    };
    assert_eq!(
        serde_json::from_value::<DetachResult>(serde_json::to_value(&detach_result).unwrap())
            .unwrap(),
        detach_result
    );

    let detached = DetachedParams {
        provider_id,
        manifest_digest: digest.clone(),
        reason: DetachReason::ManifestUpdated,
        draining: true,
    };
    let value = serde_json::to_value(&detached).unwrap();
    assert_eq!(value["reason"], "manifest_updated");
    assert_eq!(decode_detached_params(value).unwrap(), detached);
    for (reason, text) in [
        (DetachReason::Revoked, "revoked"),
        (DetachReason::Superseded, "superseded"),
        (DetachReason::ManifestUpdated, "manifest_updated"),
        (DetachReason::GrantNarrowed, "grant_narrowed"),
        (
            DetachReason::ReplacedByNewSession,
            "replaced_by_new_session",
        ),
        (DetachReason::Unregistered, "unregistered"),
    ] {
        assert_eq!(reason.as_str(), text);
        assert_eq!(
            serde_json::from_value::<DetachReason>(json!(text)).unwrap(),
            reason
        );
    }

    let call_id = CallId([0xef; 32]);
    let invoke = InvokeParams {
        call_id,
        provider_id,
        manifest_digest: digest.clone(),
        name: "wiki/2hop".into(),
        contract_version: CONTRACT_VERSION,
        input: json!({"content_id": "abc"}),
        no_cache: false,
        deadline_ms: DEFAULT_TIMEOUT_MS,
    };
    validate_invoke_params(&invoke).unwrap();
    let value = serde_json::to_value(&invoke).unwrap();
    assert_eq!(value["call_id"], "ef".repeat(32));
    assert_eq!(value["contract_version"], 2);
    assert_eq!(decode_invoke_params(value).unwrap(), invoke);

    let mut bad_invoke = invoke.clone();
    bad_invoke.contract_version = 1;
    assert!(validate_invoke_params(&bad_invoke).is_err());
    let mut bad_invoke = invoke.clone();
    bad_invoke.name = "wiki".into();
    assert!(validate_invoke_params(&bad_invoke).is_err());
    let mut bad_invoke = invoke.clone();
    bad_invoke.deadline_ms = MAX_TIMEOUT_MS + 1;
    assert!(validate_invoke_params(&bad_invoke).is_err());

    let start = ResultStartParams {
        call_id,
        total_bytes: 1234,
        chunks: 5,
    };
    validate_result_start(&start).unwrap();
    assert_eq!(
        serde_json::from_value::<ResultStartParams>(serde_json::to_value(&start).unwrap()).unwrap(),
        start
    );
    assert!(
        validate_result_start(&ResultStartParams {
            call_id,
            total_bytes: 1,
            chunks: 0,
        })
        .is_err()
    );
    assert!(
        validate_result_start(&ResultStartParams {
            call_id,
            total_bytes: 1,
            chunks: MAX_RESULT_CHUNKS as u64 + 1,
        })
        .is_err()
    );
    assert!(
        validate_result_start(&ResultStartParams {
            call_id,
            total_bytes: MAX_RESPONSE_BYTES as u64 + 1,
            chunks: 1,
        })
        .is_err()
    );

    let chunk = ResultChunkParams {
        call_id,
        seq: 0,
        payload: "日本語".into(),
    };
    validate_result_chunk(&chunk).unwrap();
    assert_eq!(
        serde_json::from_value::<ResultChunkParams>(serde_json::to_value(&chunk).unwrap()).unwrap(),
        chunk
    );
    assert!(
        validate_result_chunk(&ResultChunkParams {
            call_id,
            seq: MAX_RESULT_CHUNKS as u64,
            payload: String::new(),
        })
        .is_err()
    );
    assert!(
        validate_result_chunk(&ResultChunkParams {
            call_id,
            seq: 0,
            payload: "x".repeat(RECOMMENDED_CHUNK_BYTES + 1),
        })
        .is_err()
    );

    let chunked = ChunkedResult {
        chunked: true,
        total_bytes: 1234,
        sha256: "ab".repeat(32),
    };
    validate_chunked_result(&chunked).unwrap();
    assert_eq!(
        serde_json::from_value::<ChunkedResult>(serde_json::to_value(&chunked).unwrap()).unwrap(),
        chunked
    );
    assert!(
        validate_chunked_result(&ChunkedResult {
            chunked: false,
            total_bytes: 1,
            sha256: "ab".repeat(32),
        })
        .is_err()
    );
    assert!(
        validate_chunked_result(&ChunkedResult {
            chunked: true,
            total_bytes: 1,
            sha256: "zz".repeat(32),
        })
        .is_err()
    );

    let cancel = CancelNotification { call_id };
    assert_eq!(
        serde_json::from_value::<CancelNotification>(serde_json::to_value(&cancel).unwrap())
            .unwrap(),
        cancel
    );
}

#[test]
fn provider_status_has_five_states_with_storage_and_string_forms() {
    for (status, storage, text) in [
        (ProviderStatus::Pending, 0, "pending"),
        (ProviderStatus::Approved, 1, "approved"),
        (ProviderStatus::Superseded, 2, "superseded"),
        (ProviderStatus::Unregistered, 3, "unregistered"),
        (ProviderStatus::Revoked, 4, "revoked"),
    ] {
        assert_eq!(status.storage(), storage);
        assert_eq!(ProviderStatus::from_storage(storage), Some(status));
        assert_eq!(status.as_str(), text);
        assert_eq!(serde_json::to_value(status).unwrap(), json!(text));
        assert_eq!(
            serde_json::from_value::<ProviderStatus>(json!(text)).unwrap(),
            status
        );
    }
    assert_eq!(ProviderStatus::from_storage(-1), None);
    assert_eq!(ProviderStatus::from_storage(5), None);
}

#[test]
fn approve_request_requires_the_expected_manifest_digest() {
    let request = InterpreterApproveRequest {
        provider_id: ProviderId([1; 32]),
        expected_manifest_digest: "ab".repeat(32),
        replace: true,
    };
    validate_interpreter_approve_request(&request).unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["provider_id"], "01".repeat(32));
    assert_eq!(value["expected_manifest_digest"], "ab".repeat(32));
    assert_eq!(value["replace"], true);
    let invalid = InterpreterApproveRequest {
        provider_id: ProviderId([1; 32]),
        expected_manifest_digest: "zz".into(),
        replace: false,
    };
    assert!(validate_interpreter_approve_request(&invalid).is_err());
}

#[test]
fn utf8_chunks_split_on_character_boundaries_and_reassemble() {
    for text in [
        "",
        "plain ascii text with spaces",
        "日本語のテキストを文字境界で分割するテスト",
        "emoji 😀🎉🚀 mixed with 日本語 and ascii",
    ] {
        for max_chunk_bytes in [1usize, 2, 3, 4, 5, 7, 16, 64, RECOMMENDED_CHUNK_BYTES] {
            let chunks = match split_utf8_chunks(text, max_chunk_bytes) {
                Ok(chunks) => chunks,
                Err(_) => {
                    // Only acceptable when no character fits in the cap.
                    assert!(
                        text.chars().any(|ch| ch.len_utf8() > max_chunk_bytes),
                        "{text:?} max={max_chunk_bytes}"
                    );
                    continue;
                }
            };
            for chunk in &chunks {
                assert!(chunk.len() <= max_chunk_bytes);
                assert!(!chunk.is_empty());
            }
            assert_eq!(chunks.concat(), text);
        }
    }

    let japanese = "日本語".repeat(100_000);
    let chunks = split_result_chunks(&japanese).unwrap();
    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.len() <= RECOMMENDED_CHUNK_BYTES);
    }
    assert_eq!(chunks.concat(), japanese);

    assert!(split_utf8_chunks("日本語", 2).is_err());
    assert!(split_utf8_chunks("abc", 0).is_err());
    assert!(split_utf8_chunks("", 1).unwrap().is_empty());
}

#[test]
fn grant_kinds_reject_control_bidi_and_oversized_values() {
    let kinds = |values: Vec<&str>| harmion_protocol::GrantSpec {
        read: Some(harmion_protocol::FilterSpec::Kinds {
            kinds: values.into_iter().map(str::to_owned).collect(),
        }),
        write: None,
        provide_patterns: Vec::new(),
        call_patterns: Vec::new(),
    };
    assert!(harmion_protocol::validate_grant_spec(&kinds(vec!["wiki", "mote"])).is_ok());

    for unsafe_kind in [
        "wi\u{1b}[31mki",
        "wiki\nforged",
        "wiki\rforged",
        "wiki\u{0}forged",
        "wiki\u{85}forged",
        "wiki\u{202e}desrever",
        "wiki\u{2066}isolate",
        "wiki\u{200e}lrm",
        "wiki\u{200f}rlm",
        "wiki\u{061c}alm",
        "wiki\u{2028}line",
    ] {
        assert!(
            harmion_protocol::validate_grant_spec(&kinds(vec![unsafe_kind])).is_err(),
            "{unsafe_kind:?}"
        );
    }
    assert!(
        harmion_protocol::validate_grant_spec(&kinds(vec![""])).is_err(),
        "empty kind"
    );
    let oversized = "x".repeat(MAX_KIND_BYTES + 1);
    assert!(
        harmion_protocol::validate_grant_spec(&kinds(vec![oversized.as_str()])).is_err(),
        "oversized kind"
    );
    let too_many: Vec<String> = (0..=MAX_READS)
        .map(|index| format!("kind{index}"))
        .collect();
    assert!(
        harmion_protocol::validate_grant_spec(&harmion_protocol::GrantSpec {
            read: None,
            write: Some(harmion_protocol::FilterSpec::Kinds { kinds: too_many }),
            provide_patterns: Vec::new(),
            call_patterns: Vec::new(),
        })
        .is_err(),
        "too many kinds"
    );
}

#[test]
fn manifest_text_rejects_terminal_controls_and_bidi_controls() {
    for unsafe_text in [
        "safe\u{1b}[31mred",
        "line one\nline two",
        "line one\rline two",
        "tab\tseparated",
        "c1\u{9b}control",
        "bidi\u{202e}override",
        "isolate\u{2067}test",
        "lrm\u{200e}test",
        "rlm\u{200f}test",
        "alm\u{061c}test",
    ] {
        for field in ["title", "description"] {
            let mut value = manifest_json("wiki/2hop");
            value[field] = json!(unsafe_text);
            assert!(decode_value(&value).is_err(), "{field}: {unsafe_text:?}");
        }
        let mut summary = manifest_json("wiki/2hop");
        summary["examples"] = json!([{"summary": unsafe_text, "input": {}}]);
        assert!(decode_value(&summary).is_err(), "summary: {unsafe_text:?}");
    }
}
