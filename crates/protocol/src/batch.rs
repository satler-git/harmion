//! HBS v1 groups canonical HRQ operations under one request identity.
use crate::domain::ContentId;
use crate::record::{Decoder, Encoder};
use crate::{
    CodecError, Command, RequestId, SaveRequest, decode_save_request, encode_save_request,
};
use std::collections::BTreeSet;

pub const MAX_BATCH_OPERATIONS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchOperation {
    pub content_id: ContentId,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveBatch {
    pub request_id: RequestId,
    pub operations: Vec<BatchOperation>,
}

fn check_count(count: usize) -> Result<(), CodecError> {
    match count {
        0 => Err(CodecError::InvalidFieldValue),
        1..=MAX_BATCH_OPERATIONS => Ok(()),
        _ => Err(CodecError::TooManyItems),
    }
}

fn check_operation(op: &BatchOperation, seen: &mut BTreeSet<ContentId>) -> Result<(), CodecError> {
    if !matches!(
        op.command,
        Command::Create { .. } | Command::Edit { .. } | Command::Delete { .. }
    ) {
        return Err(CodecError::InvalidTag);
    }
    if !seen.insert(op.content_id) {
        return Err(CodecError::Duplicate);
    }
    Ok(())
}

const HRQ_VERSION_START: usize = 4;
const HRQ_REQUEST_ID_START: usize = 8;
const HRQ_CONTENT_ID_START: usize = HRQ_REQUEST_ID_START + 32;

pub fn encode_save_batch(batch: &SaveBatch) -> Result<Vec<u8>, CodecError> {
    check_count(batch.operations.len())?;
    let mut out = Encoder::new();
    out.raw(b"HBS\0")?;
    out.raw(&1u32.to_be_bytes())?;
    out.raw(&batch.request_id.0)?;
    out.count(batch.operations.len())?;
    let mut seen = BTreeSet::new();
    for op in &batch.operations {
        check_operation(op, &mut seen)?;
        let hrq = encode_save_request(&SaveRequest {
            request_id: batch.request_id,
            content_id: op.content_id,
            command: op.command.clone(),
        })?;
        let version = &hrq[HRQ_VERSION_START..HRQ_REQUEST_ID_START];
        let body = &hrq[HRQ_CONTENT_ID_START..];
        out.raw(&((version.len() + body.len()) as u32).to_be_bytes())?;
        out.raw(version)?;
        out.raw(body)?;
    }
    Ok(out.finish())
}

pub fn decode_save_batch(bytes: &[u8]) -> Result<SaveBatch, CodecError> {
    decode_save_batch_indexed(bytes).map_err(|error| error.source)
}

#[derive(Debug)]
pub struct BatchDecodeError {
    pub index: Option<usize>,
    pub source: CodecError,
}

impl From<CodecError> for BatchDecodeError {
    fn from(source: CodecError) -> Self {
        Self {
            index: None,
            source,
        }
    }
}

pub fn decode_save_batch_indexed(bytes: &[u8]) -> Result<SaveBatch, BatchDecodeError> {
    let mut input = Decoder::new(bytes)?;
    if input.raw(4)? != b"HBS\0" {
        return Err(CodecError::BadMagic.into());
    }
    let version = input.u32()?;
    if version != 1 {
        return Err(CodecError::UnsupportedVersion(version).into());
    }
    let request_id = RequestId(input.fixed()?);
    let count = input.count()?;
    check_count(count)?;
    let mut operations = Vec::with_capacity(count);
    let mut seen = BTreeSet::new();
    for index in 0..count {
        let operation = decode_operation(&mut input, request_id, &mut seen).map_err(|source| {
            BatchDecodeError {
                index: Some(index),
                source,
            }
        })?;
        operations.push(operation);
    }
    input.finish()?;
    Ok(SaveBatch {
        request_id,
        operations,
    })
}

fn decode_operation(
    input: &mut Decoder<'_>,
    request_id: RequestId,
    seen: &mut BTreeSet<ContentId>,
) -> Result<BatchOperation, CodecError> {
    let len = input.u32()? as usize;
    let payload = input.raw(len)?;
    let (version, body) = payload.split_at_checked(4).ok_or(CodecError::Truncated)?;
    let mut hrq = Encoder::new();
    hrq.raw(b"HRQ\0")?;
    hrq.raw(version)?;
    hrq.raw(&request_id.0)?;
    hrq.raw(body)?;
    let request = decode_save_request(&hrq.finish())?;
    let operation = BatchOperation {
        content_id: request.content_id,
        command: request.command,
    };
    check_operation(&operation, seen)?;
    Ok(operation)
}
