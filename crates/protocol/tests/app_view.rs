use harmion_protocol::{domain::*, *};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn json_view_keeps_arbitrary_object_keys_and_exact_numbers() {
    let value = AttributeValue::Object(BTreeMap::from([(
        "$serde_json::private::Number".into(),
        AttributeValue::String("123".into()),
    )]));
    let view = ReadView {
        content: Content {
            id: ContentId([1; 32]),
            body: "body".into(),
            attributes: BTreeMap::from([
                (
                    AttributeKey {
                        namespace: "test".into(),
                        key: "object".into(),
                    },
                    value,
                ),
                (
                    AttributeKey {
                        namespace: "test".into(),
                        key: "number".into(),
                    },
                    AttributeValue::Number("9007199254740993123456789".parse().unwrap()),
                ),
            ]),
            kinds: BTreeSet::new(),
        },
        edit_token: EditToken::from([2; 32]),
        created_at: -1,
        updated_at: -1,
        body_update_id: Some(UpdateId([3; 32])),
        conflicts: BTreeSet::new(),
        deletion_conflict: false,
    };
    let response = read_view_json(&view, true);
    let encoded = serde_json::to_vec(&response).unwrap();
    assert_eq!(read_view_size(&view, encoded.len()), Some(encoded.len()));
    assert_eq!(read_view_size(&view, encoded.len() - 1), None);
    let decoded = decode_app_json(&encoded).unwrap();
    assert_eq!(decoded["body_update_id"], hex(&[3; 32]));
    let values = decoded["content"]["attributes"].as_array().unwrap();
    let object = &values.iter().find(|v| v["key"] == "object").unwrap()["value"];
    assert!(object.is_object(), "attribute object became {object}");
    assert_eq!(object["$serde_json::private::Number"], "123");
    assert_eq!(
        values.iter().find(|v| v["key"] == "number").unwrap()["value"].to_string(),
        "9007199254740993123456789"
    );
}

#[test]
fn export_preserves_attribute_types_and_kind_membership() {
    let cluster = ClusterId([1; 32]);
    let content = ContentId([2; 32]);
    let update = UpdateId([3; 32]);
    let fields = [
        (Field::Body, Value::Body("normal\r\n".into())),
        (Field::Kind("wiki".into()), Value::Kind(true)),
        (
            Field::Attribute {
                namespace: "app".into(),
                key: "count".into(),
            },
            Value::Attribute(AttributeValue::Number("9007199254740993".parse().unwrap())),
        ),
        (
            Field::Attribute {
                namespace: "app".into(),
                key: "present".into(),
            },
            Value::Attribute(AttributeValue::Null),
        ),
    ];
    let mut graph = Graph::new(cluster);
    graph
        .accept(Update {
            format_version: 1,
            cluster_id: cluster,
            content_id: content,
            root_id: update,
            update_id: update,
            author_node_id: NodeId([4; 32]),
            edited_at: -1,
            action: Action::Create,
            basis: BTreeSet::new(),
            changes: fields
                .into_iter()
                .map(|(field, value)| {
                    (
                        field,
                        Change {
                            value,
                            replaces: BTreeSet::new(),
                        },
                    )
                })
                .collect(),
        })
        .unwrap();
    let mut buffer = Vec::new();
    let mut writer = export::ExportWriter::start(&mut buffer).unwrap();
    writer.content(&graph, content).unwrap();
    writer.finish().unwrap();
    let records: Vec<_> = buffer
        .strip_suffix(b"\n")
        .unwrap()
        .split(|byte| *byte == b'\n')
        .map(|line| decode_app_json(line).unwrap())
        .collect();
    let field = |label: &str, key: &str| {
        records
            .iter()
            .find(|line| line["type"] == "field" && line["field"][label] == key)
            .unwrap()
    };
    assert_eq!(
        field("key", "count")["value"]["value"].to_string(),
        "9007199254740993"
    );
    assert!(field("key", "present")["value"]["value"].is_null());
    assert_eq!(field("name", "wiki")["value"]["value"], true);
    assert_eq!(
        records.last().unwrap()["records"].as_u64(),
        Some(records.len() as u64 - 2)
    );
}

#[test]
fn save_receipt_carries_the_next_token_timestamps_and_conflicts_without_a_view() {
    let conflict = Field::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let result = SaveResult {
        update_id: UpdateId([7; 32]),
        edit_token: EditToken::from([8; 32]),
        created_at: -5,
        updated_at: 7,
        conflicts: BTreeSet::from([conflict]),
        deletion_conflict: true,
        view: None,
        view_error: None,
        conflicts_omitted: false,
    };
    let receipt = save_result_json(&result);
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["update_id"], hex(&[7; 32]));
    assert_eq!(receipt["edit_token"], hex(&[8; 32]));
    // Microseconds travel as strings so a JavaScript reader cannot round them.
    assert_eq!(receipt["created_at"], "-5");
    assert_eq!(receipt["updated_at"], "7");
    assert_eq!(receipt["conflicts"][0]["type"], "attribute");
    assert_eq!(receipt["conflicts"][0]["namespace"], "wiki");
    assert_eq!(receipt["conflicts"][0]["key"], "title");
    assert_eq!(receipt["deletion_conflict"], true);
    assert!(receipt["view"].is_null());
    // A receipt with a view repeats the same token, so either shape advances it.
    let mut with_view = result.clone();
    with_view.view = Some(ReadView {
        content: Content {
            id: ContentId([9; 32]),
            body: "body".into(),
            attributes: BTreeMap::new(),
            kinds: BTreeSet::new(),
        },
        edit_token: result.edit_token,
        created_at: result.created_at,
        updated_at: result.updated_at,
        body_update_id: Some(UpdateId([10; 32])),
        conflicts: BTreeSet::new(),
        deletion_conflict: false,
    });
    let receipt = save_result_json(&with_view);
    // Every read view carries the token; the receipt repeats it for a null view.
    assert_eq!(receipt["edit_token"], hex(&[8; 32]));
    assert_eq!(receipt["edit_token"], receipt["view"]["edit_token"]);
    assert_eq!(receipt["view"]["created_at"], "-5");
    assert_eq!(receipt["view"]["updated_at"], "7");
    assert_eq!(receipt["view"]["body_update_id"], hex(&[10; 32]));
}

#[test]
fn display_read_omits_the_edit_token() {
    let view = ReadView {
        content: Content {
            id: ContentId([1; 32]),
            body: "body".into(),
            attributes: BTreeMap::new(),
            kinds: BTreeSet::new(),
        },
        edit_token: EditToken::from([2; 32]),
        created_at: 0,
        updated_at: 0,
        body_update_id: Some(UpdateId([3; 32])),
        conflicts: BTreeSet::new(),
        deletion_conflict: false,
    };
    assert!(
        read_view_json(&view, false).get("edit_token").is_none(),
        "display-only views must not carry a token"
    );
    assert_eq!(
        read_view_json(&view, true)["edit_token"].as_str().unwrap(),
        "02".repeat(32)
    );
    assert_eq!(
        read_view_json(&view, true)["body_update_id"]
            .as_str()
            .unwrap(),
        hex(&[3; 32])
    );
}

#[test]
fn read_view_json_decodes_back_to_the_protocol_type() {
    let attribute = Field::Attribute {
        namespace: "app".into(),
        key: "data".into(),
    };
    let view = ReadView {
        content: Content {
            id: ContentId([1; 32]),
            body: "本文\r\n".into(),
            attributes: BTreeMap::from([
                (
                    AttributeKey {
                        namespace: "app".into(),
                        key: "number".into(),
                    },
                    AttributeValue::Number("9007199254740993123456789".parse().unwrap()),
                ),
                (
                    AttributeKey {
                        namespace: "app".into(),
                        key: "data".into(),
                    },
                    AttributeValue::Object(BTreeMap::from([(
                        "$serde_json::private::Number".into(),
                        AttributeValue::String("123".into()),
                    )])),
                ),
                (
                    AttributeKey {
                        namespace: "app".into(),
                        key: "empty".into(),
                    },
                    AttributeValue::Null,
                ),
            ]),
            kinds: BTreeSet::from(["wiki".into(), "capture".into()]),
        },
        edit_token: EditToken::from([2; 32]),
        created_at: -5,
        updated_at: 7,
        body_update_id: Some(UpdateId([3; 32])),
        conflicts: BTreeSet::from([attribute]),
        deletion_conflict: true,
    };
    let json = read_view_json(&view, true);
    assert_eq!(decode_read_view(&json).unwrap(), view);

    let display = read_view_json(&view, false);
    let decoded = decode_read_view(&display).unwrap();
    assert_eq!(decoded.edit_token, EditToken::none());
    assert_eq!(decoded.content, view.content);

    let mut old_node = json.clone();
    old_node.as_object_mut().unwrap().remove("body_update_id");
    assert_eq!(decode_read_view(&old_node).unwrap().body_update_id, None);

    let mut unknown = json;
    unknown["extra"] = json!(true);
    assert!(decode_read_view(&unknown).is_err());
}

#[test]
fn save_receipts_and_omission_flags_round_trip() {
    let conflict = Field::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let view = ReadView {
        content: Content {
            id: ContentId([9; 32]),
            body: "saved".into(),
            attributes: BTreeMap::new(),
            kinds: BTreeSet::new(),
        },
        edit_token: EditToken::from([8; 32]),
        created_at: -5,
        updated_at: 7,
        body_update_id: Some(UpdateId([10; 32])),
        conflicts: BTreeSet::new(),
        deletion_conflict: false,
    };
    let result = SaveResult {
        update_id: UpdateId([7; 32]),
        edit_token: EditToken::from([8; 32]),
        created_at: -5,
        updated_at: 7,
        conflicts: BTreeSet::from([conflict]),
        deletion_conflict: true,
        view: Some(view),
        view_error: None,
        conflicts_omitted: false,
    };
    let json = save_result_json(&result);
    assert_eq!(decode_save_result(&json).unwrap(), result);

    let large = SaveResult {
        view: None,
        view_error: Some("response_too_large".into()),
        conflicts_omitted: true,
        conflicts: BTreeSet::new(),
        ..result
    };
    let json = save_result_json(&large);
    assert_eq!(json["conflicts"], json!([]));
    assert_eq!(json["conflicts_omitted"], true);
    assert!(json["view"].is_null());
    assert_eq!(json["view_error"], "response_too_large");
    assert_eq!(decode_save_result(&json).unwrap(), large);

    let mut invalid = save_result_json(&large);
    invalid["conflicts"] = json!([{"type": "body"}]);
    assert!(decode_save_result(&invalid).is_err());
    let mut invalid = save_result_json(&large);
    invalid["view"] = read_view_json(&large_view(), true);
    assert!(decode_save_result(&invalid).is_err());
}

fn large_view() -> ReadView {
    ReadView {
        content: Content {
            id: ContentId([9; 32]),
            body: "saved".into(),
            attributes: BTreeMap::new(),
            kinds: BTreeSet::new(),
        },
        edit_token: EditToken::from([8; 32]),
        created_at: 0,
        updated_at: 0,
        body_update_id: None,
        conflicts: BTreeSet::new(),
        deletion_conflict: false,
    }
}

#[test]
fn conflict_view_json_decodes_back_to_the_protocol_type() {
    let field = Field::Attribute {
        namespace: "app".into(),
        key: "absent".into(),
    };
    let view = ReadView {
        content: Content {
            id: ContentId([1; 32]),
            body: "current".into(),
            attributes: BTreeMap::new(),
            kinds: BTreeSet::new(),
        },
        edit_token: EditToken::from([2; 32]),
        created_at: 0,
        updated_at: 0,
        body_update_id: Some(UpdateId([3; 32])),
        conflicts: BTreeSet::from([field.clone()]),
        deletion_conflict: false,
    };
    let conflict = ConflictView {
        view,
        candidates: BTreeMap::from([
            (
                Field::Body,
                vec![Candidate {
                    value: Value::Body("one".into()),
                    versions: BTreeSet::from([UpdateId([4; 32])]),
                }],
            ),
            (
                field,
                vec![
                    Candidate {
                        value: Value::Attribute(AttributeValue::Number("12".parse().unwrap())),
                        versions: BTreeSet::from([UpdateId([5; 32]), UpdateId([6; 32])]),
                    },
                    Candidate {
                        value: Value::Absent,
                        versions: BTreeSet::from([UpdateId([7; 32])]),
                    },
                ],
            ),
            (
                Field::Kind("wiki".into()),
                vec![Candidate {
                    value: Value::Kind(false),
                    versions: BTreeSet::from([UpdateId([8; 32])]),
                }],
            ),
        ]),
        deleted: true,
    };
    let json = conflict_view_json(&conflict);
    assert_eq!(decode_conflict_view(&json).unwrap(), conflict);
}
