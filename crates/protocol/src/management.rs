//! Framed management-plane protocol.
//!
//! The management plane is reachable only through an OS-authenticated local
//! channel (a Unix domain socket with peer credentials, or an SSH stdio bridge
//! that reaches the same socket). Each frame is a 4-byte big-endian length
//! followed by a UTF-8 JSON value. Binary request bodies and stream chunks are
//! base64url (unpadded) inside JSON so the framing stays byte-exact.
use crate::CodecError;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub const VERSION: u32 = 1;
/// Largest single frame, including the 4-byte length prefix.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Largest management request body (content originals can be up to 10 MiB plus
/// the descriptor and the page that references them).
pub const MAX_BODY_BYTES: usize = crate::MAX_ORIGINAL_UPLOAD + crate::MAX_RECORD_BYTES;
/// Raw bytes per streaming chunk (before base64).
pub const MAX_CHUNK_BYTES: usize = 64 * 1024;

/// A management request frame. One connection may queue several requests; the
/// server runs normal operations in arrival order, handles `cancel`,
/// `subscribe` and `unsubscribe` concurrently, and emits `progress`, `chunk`,
/// `changes` and final `done`/`error` response frames tagged with the request
/// id. A request id is reopened for reuse when a new request frame arrives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestFrame {
    pub v: u32,
    pub id: u64,
    pub op: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl RequestFrame {
    pub fn new(id: u64, op: impl Into<String>, body: &[u8]) -> Self {
        Self {
            v: VERSION,
            id,
            op: op.into(),
            body: encode_bytes(body),
            challenge: None,
            signature: None,
        }
    }

    pub fn with_owner(mut self, challenge: [u8; 32], signature: &[u8]) -> Self {
        self.challenge = Some(crate::hex(&challenge));
        self.signature = Some(encode_bytes(signature));
        self
    }

    pub fn decode_body(&self) -> Result<Vec<u8>, CodecError> {
        decode_bytes(&self.body, MAX_BODY_BYTES)
    }

    pub fn decode_challenge(&self) -> Result<Option<[u8; 32]>, CodecError> {
        self.challenge.as_deref().map(crate::unhex).transpose()
    }

    pub fn decode_signature(&self) -> Result<Option<Vec<u8>>, CodecError> {
        self.signature
            .as_deref()
            .map(|value| decode_bytes(value, crate::owner::MAX_SSH_SIGNATURE_BYTES))
            .transpose()
    }
}

/// A server frame. `event=Some("chunk")` carries a raw streaming chunk in
/// `data`; otherwise `ok` is present and the response is complete.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseFrame {
    pub v: u32,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
}

impl ResponseFrame {
    pub fn done(id: u64, body: Json) -> Self {
        Self {
            v: VERSION,
            id,
            event: None,
            data: None,
            ok: Some(true),
            body: Some(body),
            error: None,
            index: None,
        }
    }

    pub fn error(id: u64, code: impl Into<String>, index: Option<u32>) -> Self {
        Self {
            v: VERSION,
            id,
            event: None,
            data: None,
            ok: Some(false),
            body: None,
            error: Some(code.into()),
            index,
        }
    }

    pub fn chunk(id: u64, bytes: &[u8]) -> Self {
        Self {
            v: VERSION,
            id,
            event: Some("chunk".to_owned()),
            data: Some(encode_bytes(bytes)),
            ok: None,
            body: None,
            error: None,
            index: None,
        }
    }

    /// A progress notification for a running request. The final `done` or
    /// `error` frame with the same id follows separately.
    pub fn progress(id: u64, body: Json) -> Self {
        Self {
            v: VERSION,
            id,
            event: Some("progress".to_owned()),
            data: None,
            ok: None,
            body: Some(body),
            error: None,
            index: None,
        }
    }

    /// An event from a subscription created with `subscribe`. The frame id is
    /// the subscribe request id.
    pub fn event(id: u64, event: &str, body: Json) -> Self {
        Self {
            v: VERSION,
            id,
            event: Some(event.to_owned()),
            data: None,
            ok: None,
            body: Some(body),
            error: None,
            index: None,
        }
    }

    pub fn is_chunk(&self) -> bool {
        self.event.as_deref() == Some("chunk")
    }

    pub fn is_progress(&self) -> bool {
        self.event.as_deref() == Some("progress")
    }

    pub fn is_event(&self) -> bool {
        self.event.is_some() && !self.is_chunk() && !self.is_progress()
    }

    pub fn decode_chunk(&self) -> Result<Vec<u8>, CodecError> {
        decode_bytes(
            self.data.as_deref().ok_or(CodecError::InvalidFieldValue)?,
            MAX_CHUNK_BYTES,
        )
    }
}

/// Encode bytes for a JSON field in this protocol.
pub fn encode_bytes(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Decode a JSON-encoded byte field, refusing values over `max` bytes before
/// allocating the decoded buffer.
pub fn decode_bytes(text: &str, max: usize) -> Result<Vec<u8>, CodecError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let capacity = text.len().checked_mul(3).and_then(|n| n.checked_div(4));
    if capacity.is_none_or(|n| n > max + 3) {
        return Err(CodecError::TooLarge);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| CodecError::InvalidFieldValue)?;
    if bytes.len() > max {
        return Err(CodecError::TooLarge);
    }
    Ok(bytes)
}

/// Validate an operation name before touching the node.
pub fn validate_operation(operation: &str) -> bool {
    crate::owner::valid_operation(operation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_round_trips_binary_body_and_owner_fields() {
        let body: Vec<u8> = (0..=255).collect();
        let frame = RequestFrame::new(7, "save", &body).with_owner([3; 32], b"sig");
        let encoded = serde_json::to_vec(&frame).unwrap();
        let decoded: RequestFrame = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded.decode_body().unwrap(), body);
        assert_eq!(decoded.decode_challenge().unwrap(), Some([3; 32]));
        assert_eq!(decoded.decode_signature().unwrap(), Some(b"sig".to_vec()));
    }

    #[test]
    fn response_frames_keep_chunks_and_errors_apart() {
        let chunk = ResponseFrame::chunk(1, b"abc");
        assert!(chunk.is_chunk());
        assert_eq!(chunk.decode_chunk().unwrap(), b"abc");
        let done = ResponseFrame::done(1, json!({"ok": true}));
        assert!(!done.is_chunk());
        assert_eq!(done.ok, Some(true));
        let error = ResponseFrame::error(2, "forbidden", Some(3));
        assert_eq!(error.error.as_deref(), Some("forbidden"));
        assert_eq!(error.index, Some(3));
    }

    #[test]
    fn progress_and_subscription_events_are_typed() {
        let progress = ResponseFrame::progress(4, json!({"phase": "started"}));
        assert!(progress.is_progress() && !progress.is_chunk() && !progress.is_event());
        assert_eq!(progress.body, Some(json!({"phase": "started"})));
        let event = ResponseFrame::event(9, "changes", json!({"sequence": 1}));
        assert!(event.is_event() && !event.is_progress() && !event.is_chunk());
        let chunk = ResponseFrame::chunk(1, b"abc");
        assert!(chunk.is_chunk() && !chunk.is_progress() && !chunk.is_event());
    }

    #[test]
    fn oversize_body_is_refused_without_allocating() {
        assert!(decode_bytes("AAAA", 1).is_err());
        assert!(
            RequestFrame::new(1, "get", &[0; 8])
                .decode_body()
                .unwrap()
                .len()
                == 8
        );
        assert!(!validate_operation("Bad/Op"));
        assert!(validate_operation("connect-approve"));
    }
}
