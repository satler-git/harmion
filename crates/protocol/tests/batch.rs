use harmion_protocol::{CodecError, Command, RequestId, batch::*, domain::ContentId};

#[test]
fn batch_frames_one_identity_and_preserves_order() {
    let mut batch = SaveBatch {
        request_id: RequestId([9; 32]),
        operations: vec![
            BatchOperation {
                content_id: ContentId([1; 32]),
                command: Command::Create {
                    fields: Default::default(),
                },
            },
            BatchOperation {
                content_id: ContentId([2; 32]),
                command: Command::Delete {
                    token: [8; 32].into(),
                },
            },
        ],
    };
    let mut bytes = encode_save_batch(&batch).unwrap();
    assert_eq!(&bytes[..8], b"HBS\0\0\0\0\x01");
    assert_eq!(&bytes[44..52], &[0, 0, 0, 41, 0, 0, 0, 1]);
    assert_eq!(decode_save_batch(&bytes).unwrap(), batch);
    bytes.push(0);
    assert_eq!(decode_save_batch(&bytes), Err(CodecError::TrailingBytes));
    batch.operations[1].content_id = batch.operations[0].content_id;
    assert_eq!(encode_save_batch(&batch), Err(CodecError::Duplicate));
}

#[test]
fn batch_limits_and_item_positions() {
    use harmion_protocol::MAX_RECORD_BYTES;
    let mut batch = SaveBatch {
        request_id: RequestId([1; 32]),
        operations: (0..128)
            .map(|i| BatchOperation {
                content_id: ContentId([i; 32]),
                command: Command::Delete {
                    token: [7; 32].into(),
                },
            })
            .collect(),
    };
    let bytes = encode_save_batch(&batch).unwrap();
    assert_eq!(decode_save_batch(&bytes).unwrap(), batch);
    batch.operations.push(batch.operations[0].clone());
    assert_eq!(encode_save_batch(&batch), Err(CodecError::TooManyItems));
    let mut truncated = bytes;
    truncated.pop();
    assert_eq!(
        decode_save_batch_indexed(&truncated).unwrap_err().index,
        Some(127)
    );
    assert_eq!(
        decode_save_batch(&vec![0; MAX_RECORD_BYTES + 1]),
        Err(CodecError::TooLarge)
    );
}

#[test]
fn batch_client_interoperability_fixture() {
    use harmion_protocol::domain::{Field, Value};
    let hex = include_str!("../../../contracts/fixtures/save-batch-v1.hex").trim();
    let expected = SaveBatch {
        request_id: RequestId([9; 32]),
        operations: [(1, "A"), (2, "B")]
            .map(|(id, text)| BatchOperation {
                content_id: ContentId([id; 32]),
                command: Command::Create {
                    fields: [(Field::Body, Value::Body(text.into()))].into(),
                },
            })
            .into(),
    };
    assert_eq!(
        harmion_protocol::hex(&encode_save_batch(&expected).unwrap()),
        hex
    );
    assert_eq!(
        decode_save_batch(&harmion_protocol::unhex_bytes(hex, 1024).unwrap()).unwrap(),
        expected
    );
}
