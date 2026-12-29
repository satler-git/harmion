use harmion_protocol::CodecError;
use harmion_protocol::connect::*;
use harmion_protocol::interpreter::{CONTRACT_VERSION, ProviderManifest, decode_manifest};
use harmion_protocol::{FilterSpec, GrantSpec};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn manifest_with_reads(name: &str, reads: &[&str]) -> ProviderManifest {
    let value = json!({
        "contract_version": CONTRACT_VERSION,
        "name": name,
        "title": "Provider title",
        "description": "Provider description",
        "reads": reads,
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"}
    });
    decode_manifest(&serde_json::to_vec(&value).unwrap())
        .unwrap()
        .0
}

fn manifest(name: &str) -> ProviderManifest {
    manifest_with_reads(name, &["wiki"])
}

fn offer() -> ConnectionOffer {
    ConnectionOffer {
        version: CONNECTION_VERSION,
        name: "AntiWebUI".into(),
        client_id: None,
        grants: GrantSpec {
            read: Some(FilterSpec::All),
            write: None,
            provide_patterns: vec!["wiki/*".into()],
            call_patterns: vec!["wiki/*".into()],
        },
        providers: vec![manifest("wiki/2hop")],
        provider_replace: false,
    }
}

fn offer_with(read: Option<FilterSpec>, reads: &[&str]) -> ConnectionOffer {
    let mut offer = offer();
    offer.grants.read = read;
    offer.grants.provide_patterns = vec!["wiki/*".into()];
    offer.providers = vec![manifest_with_reads("wiki/2hop", reads)];
    offer
}

fn offer_ok(offer: &ConnectionOffer) -> bool {
    decode_offer(&serde_json::to_vec(offer).unwrap()).is_ok()
}

#[test]
fn connection_offer_v3_round_trips_without_legacy_fields() {
    let offer = offer();
    assert_eq!(CONNECTION_VERSION, 3);
    let bytes = serde_json::to_vec(&offer).unwrap();
    assert_eq!(decode_offer(&bytes).unwrap(), offer);
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    for absent in [
        "redirect_uri",
        "web_origin",
        "challenge",
        "state",
        "provider",
    ] {
        assert!(value.get(absent).is_none(), "{absent}");
    }
    assert_eq!(value["grants"]["provide_patterns"], json!(["wiki/*"]));
    assert_eq!(value["grants"]["call_patterns"], json!(["wiki/*"]));
    assert!(value["grants"].get("call").is_none());
    assert!(value["grants"].get("provide").is_none());
    assert!(value["grants"].get("provide_names").is_none());

    for version in [1, 2] {
        let mut old = serde_json::to_value(&offer).unwrap();
        old["version"] = json!(version);
        assert!(matches!(
            decode_offer(old.to_string().as_bytes()),
            Err(CodecError::UnsupportedVersion(1 | 2))
        ));
    }

    let mut bad = offer.clone();
    bad.client_id = Some("zz".into());
    assert!(decode_offer(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut bad = offer.clone();
    bad.name = "bad\nname".into();
    assert!(decode_offer(&serde_json::to_vec(&bad).unwrap()).is_err());

    let mut legacy = serde_json::to_value(&offer).unwrap();
    legacy["provider"] = json!({"contract_version": 2});
    assert!(decode_offer(legacy.to_string().as_bytes()).is_err());

    // `grants.write` may be omitted; omission means no write permission.
    let mut omitted = serde_json::to_value(&offer).unwrap();
    omitted["grants"].as_object_mut().unwrap().remove("write");
    let decoded = decode_offer(omitted.to_string().as_bytes()).unwrap();
    assert!(decoded.grants.write.is_none());
    let mut with_write = serde_json::to_value(&offer).unwrap();
    with_write["grants"]["write"] = json!({"type": "all"});
    let decoded = decode_offer(with_write.to_string().as_bytes()).unwrap();
    assert_eq!(decoded.grants.write, Some(FilterSpec::All));

    let mut empty = offer.clone();
    empty.grants.read = None;
    empty.grants.write = None;
    empty.grants.provide_patterns.clear();
    empty.grants.call_patterns.clear();
    assert!(!offer_ok(&empty));
}

#[test]
fn connection_offer_enforces_body_and_provider_limits() {
    let oversized = vec![b' '; MAX_OFFER_BYTES + 1];
    assert!(matches!(
        decode_offer(&oversized),
        Err(CodecError::TooLarge)
    ));

    let names: Vec<String> = (0..MAX_OFFER_PROVIDERS)
        .map(|index| format!("wiki/p{index}"))
        .collect();
    let mut at_cap = offer();
    at_cap.providers = names
        .iter()
        .map(|name| manifest_with_reads(name, &["wiki"]))
        .collect();
    assert!(offer_ok(&at_cap));

    let mut over_cap = at_cap.clone();
    over_cap
        .providers
        .push(manifest_with_reads("wiki/p16", &["wiki"]));
    assert!(matches!(
        decode_offer(&serde_json::to_vec(&over_cap).unwrap()),
        Err(CodecError::InvalidFieldValue)
    ));

    let mut duplicate = offer();
    duplicate.providers = vec![manifest("wiki/2hop"), manifest("wiki/2hop")];
    assert!(matches!(
        decode_offer(&serde_json::to_vec(&duplicate).unwrap()),
        Err(CodecError::Duplicate)
    ));
}

#[test]
fn connection_offer_checks_reads_against_grants_read() {
    for reads in [&[][..], &["wiki"][..], &["*"][..]] {
        assert!(
            offer_ok(&offer_with(Some(FilterSpec::All), reads)),
            "{reads:?}"
        );
    }

    let kinds = Some(FilterSpec::Kinds {
        kinds: vec!["wiki".into(), "mote".into()],
    });
    for reads in [&[][..], &["wiki"][..], &["mote"][..]] {
        assert!(offer_ok(&offer_with(kinds.clone(), reads)), "{reads:?}");
    }
    for reads in [&["*"][..], &["ledger"][..], &["wiki", "ledger"][..]] {
        assert!(!offer_ok(&offer_with(kinds.clone(), reads)), "{reads:?}");
    }

    assert!(offer_ok(&offer_with(None, &[])));
    for reads in [&["wiki"][..], &["*"][..]] {
        assert!(!offer_ok(&offer_with(None, reads)), "{reads:?}");
    }
}

#[test]
fn connection_offer_checks_provide_patterns_and_grant_patterns() {
    let mut offer = offer();
    offer.grants.provide_patterns = vec!["ledger/*".into()];
    assert!(!offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns = vec!["wiki/2hop".into()];
    assert!(offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns = vec!["*".into()];
    assert!(offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns.clear();
    assert!(!offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns = vec!["wiki/a*".into()];
    assert!(!offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns = vec!["wiki/*".into(), "wiki/*".into()];
    assert!(!offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.provide_patterns = (0..=harmion_protocol::interpreter::MAX_PATTERNS)
        .map(|index| format!("wiki/p{index}"))
        .collect();
    assert!(!offer_ok(&offer));

    let mut offer = self::offer();
    offer.grants.call_patterns = vec!["*/x".into()];
    assert!(!offer_ok(&offer));
}

#[test]
fn connection_offer_validates_v2_manifests() {
    let mut bad_version = offer();
    bad_version.providers[0].contract_version = 1;
    assert!(matches!(
        decode_offer(&serde_json::to_vec(&bad_version).unwrap()),
        Err(CodecError::UnsupportedVersion(1))
    ));

    let mut bad_name = offer();
    bad_name.providers[0].name = "wiki".into();
    assert!(decode_offer(&serde_json::to_vec(&bad_name).unwrap()).is_err());

    let mut duplicate_reads = offer();
    duplicate_reads.providers[0].reads = vec!["wiki".into(), "wiki".into()];
    assert!(decode_offer(&serde_json::to_vec(&duplicate_reads).unwrap()).is_err());

    let mut unknown = serde_json::to_value(offer()).unwrap();
    unknown["providers"][0]["extra"] = json!(true);
    assert!(decode_offer(unknown.to_string().as_bytes()).is_err());

    let mut default_query = serde_json::to_value(offer()).unwrap();
    default_query["providers"][0]["default_query"] = json!({"kinds": ["wiki"]});
    assert!(decode_offer(default_query.to_string().as_bytes()).is_err());
}

#[test]
fn connection_approval_carries_expected_manifest_digests() {
    let approval = ConnectionApproval {
        connection_id: "11".repeat(32),
        allow: true,
        replace: true,
        expires_at: None,
        expected_manifest_digests: Some(BTreeMap::from([(
            "wiki/2hop".to_string(),
            "ab".repeat(32),
        )])),
    };
    validate_connection_approval(&approval).unwrap();
    let value = serde_json::to_value(&approval).unwrap();
    assert_eq!(
        value["expected_manifest_digests"]["wiki/2hop"],
        "ab".repeat(32)
    );
    assert_eq!(
        serde_json::from_value::<ConnectionApproval>(value).unwrap(),
        approval
    );

    let without = ConnectionApproval {
        expected_manifest_digests: None,
        ..approval.clone()
    };
    validate_connection_approval(&without).unwrap();
    assert!(
        serde_json::to_value(&without)
            .unwrap()
            .get("expected_manifest_digests")
            .is_none()
    );
    let decoded: ConnectionApproval =
        serde_json::from_value(json!({"connection_id": "11".repeat(32), "allow": true})).unwrap();
    assert!(decoded.expected_manifest_digests.is_none());

    for expected in [
        BTreeMap::from([("Wiki/2hop".to_string(), "ab".repeat(32))]),
        BTreeMap::from([("wiki/2hop".to_string(), "ab".to_string())]),
    ] {
        let invalid = ConnectionApproval {
            expected_manifest_digests: Some(expected),
            ..approval.clone()
        };
        assert!(validate_connection_approval(&invalid).is_err());
    }
    let too_many = ConnectionApproval {
        expected_manifest_digests: Some(
            (0..=MAX_OFFER_PROVIDERS)
                .map(|index| (format!("wiki/p{index}"), "ab".repeat(32)))
                .collect(),
        ),
        ..approval.clone()
    };
    assert!(validate_connection_approval(&too_many).is_err());

    let bad_connection = ConnectionApproval {
        connection_id: "zz".into(),
        ..approval
    };
    assert!(validate_connection_approval(&bad_connection).is_err());
}
