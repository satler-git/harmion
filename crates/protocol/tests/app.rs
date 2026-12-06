use harmion_domain::*;
use harmion_protocol::*;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn save_commands_roundtrip_without_losing_request_identity() {
    let fields = BTreeMap::from([(Field::Body, Value::Body("本文".into()))]);
    let token = EditToken::from([7; 32]);
    let commands = [
        Command::Create {
            fields: fields.clone(),
        },
        Command::Edit {
            token: token.clone(),
            fields: fields.clone(),
        },
        Command::Resolve {
            token: token.clone(),
            changes: BTreeMap::from([(
                Field::Body,
                Change {
                    value: Value::Body("resolved".into()),
                    replaces: BTreeSet::from([UpdateId([2; 32]), UpdateId([3; 32])]),
                },
            )]),
        },
        Command::Delete {
            token: token.clone(),
        },
        Command::Keep {
            token: token.clone(),
        },
        Command::Restore {
            token: token.clone(),
            fields: fields.clone(),
        },
    ];
    for command in commands {
        let request = SaveRequest {
            request_id: RequestId([1; 32]),
            content_id: ContentId([2; 32]),
            command,
        };
        let bytes = encode_save_request(&request).unwrap();
        assert_eq!(decode_save_request(&bytes).unwrap(), request);
        for len in 0..bytes.len() {
            assert!(decode_save_request(&bytes[..len]).is_err());
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(
            decode_save_request(&trailing),
            Err(CodecError::TrailingBytes)
        );
        let mut changed = request.clone();
        changed.request_id = RequestId([9; 32]);
        assert_ne!(encode_save_request(&changed).unwrap(), bytes);
    }
}

#[test]
fn wire_cannot_smuggle_duplicate_fields_or_unknown_actions() {
    let request = SaveRequest {
        request_id: RequestId([1; 32]),
        content_id: ContentId([2; 32]),
        command: Command::Create {
            fields: BTreeMap::from([(Field::Body, Value::Body("x".into()))]),
        },
    };
    let bytes = encode_save_request(&request).unwrap();
    let mut unknown = bytes.clone();
    unknown[72] = 255;
    assert_eq!(decode_save_request(&unknown), Err(CodecError::InvalidTag));
    let mut duplicate = bytes.clone();
    duplicate[76] = 2;
    duplicate.extend_from_slice(&bytes[77..]);
    assert_eq!(decode_save_request(&duplicate), Err(CodecError::Duplicate));
    assert_eq!(
        format!("{:?}", EditToken::from([1; 32])),
        "EditToken([redacted])"
    );
}

#[test]
fn self_describing_tokens_use_hrq_v2_and_fixed_tokens_stay_v1() {
    let fields = BTreeMap::from([(Field::Body, Value::Body("body".into()))]);
    let fixed = SaveRequest {
        request_id: RequestId([1; 32]),
        content_id: ContentId([2; 32]),
        command: Command::Edit {
            token: EditToken::from([7; 32]),
            fields: fields.clone(),
        },
    };
    let fixed_bytes = encode_save_request(&fixed).unwrap();
    assert_eq!(&fixed_bytes[4..8], &1u32.to_be_bytes());
    assert_eq!(decode_save_request(&fixed_bytes).unwrap(), fixed);

    let mut bytes = vec![2u8];
    bytes.extend([9u8; 130]);
    let long = SaveRequest {
        command: Command::Edit {
            token: EditToken(bytes.clone()),
            fields,
        },
        ..fixed
    };
    let encoded = encode_save_request(&long).unwrap();
    assert_eq!(&encoded[4..8], &2u32.to_be_bytes());
    let decoded = decode_save_request(&encoded).unwrap();
    assert_eq!(decoded, long);
    assert_eq!(
        decoded.command.token().unwrap().as_bytes(),
        bytes.as_slice()
    );
}
