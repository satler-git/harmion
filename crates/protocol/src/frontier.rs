//! Sync frontier wire format. The value is an opaque 72-byte committed
//! acceptance-log position, never a Content projection or authorization token.
use crate::{CodecError, LogEpoch, decode_app_json, hex, unhex};
use harmion_domain::NodeId;
use serde_json::{Map, Value as Json};

pub const TOKEN_BYTES: usize = 72;
pub const TOKEN_HEX_BYTES: usize = TOKEN_BYTES * 2;
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const MAX_WAITERS: usize = 64;
pub const MAX_WAITERS_PER_APP: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frontier {
    pub node: NodeId,
    pub epoch: LogEpoch,
    pub high: u64,
}

impl Frontier {
    pub fn new(node: NodeId, epoch: LogEpoch, high: u64) -> Self {
        Self { node, epoch, high }
    }

    pub fn encode_hex(&self) -> String {
        let mut bytes = [0_u8; TOKEN_BYTES];
        bytes[..32].copy_from_slice(&self.node.0);
        bytes[32..64].copy_from_slice(&self.epoch.0);
        bytes[64..].copy_from_slice(&self.high.to_be_bytes());
        hex(&bytes)
    }

    /// Strictly accepts exactly 144 lowercase hexadecimal characters.
    pub fn parse_hex(text: &str) -> Result<Self, CodecError> {
        if text.len() != TOKEN_HEX_BYTES || !text.is_ascii() {
            return Err(CodecError::InvalidHex);
        }
        let bytes = unhex::<TOKEN_BYTES>(text)?;
        let mut node = [0_u8; 32];
        let mut epoch = [0_u8; 32];
        node.copy_from_slice(&bytes[..32]);
        epoch.copy_from_slice(&bytes[32..64]);
        let high = u64::from_be_bytes(bytes[64..].try_into().expect("eight bytes"));
        Ok(Self {
            node: NodeId(node),
            epoch: LogEpoch(epoch),
            high,
        })
    }
}

/// Request for `POST /app/v1/frontier-wait`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrontierWaitRequest {
    pub frontier: Frontier,
    /// `None` omits `timeout_ms` and uses the node default (10 seconds).
    pub timeout_ms: Option<u64>,
}

impl FrontierWaitRequest {
    pub fn encode_json(&self) -> Result<Vec<u8>, CodecError> {
        if self
            .timeout_ms
            .is_some_and(|timeout| timeout > MAX_TIMEOUT_MS)
        {
            return Err(CodecError::InvalidFieldValue);
        }
        let mut object = Map::new();
        object.insert("frontier".into(), Json::String(self.frontier.encode_hex()));
        if let Some(timeout_ms) = self.timeout_ms {
            object.insert("timeout_ms".into(), Json::from(timeout_ms));
        }
        serde_json::to_vec(&Json::Object(object)).map_err(|_| CodecError::InvalidJson)
    }

    /// Strictly rejects unknown fields, non-integer timeouts, and invalid
    /// frontier encodings. The node maps any failure to 400 `invalid_request`.
    pub fn decode_json(bytes: &[u8]) -> Result<Self, CodecError> {
        let value = decode_app_json(bytes)?;
        let object = value.as_object().ok_or(CodecError::InvalidJson)?;
        if object
            .keys()
            .any(|key| key != "frontier" && key != "timeout_ms")
        {
            return Err(CodecError::InvalidFieldValue);
        }
        let frontier = object
            .get("frontier")
            .and_then(Json::as_str)
            .ok_or(CodecError::InvalidFieldValue)?;
        let frontier = Frontier::parse_hex(frontier)?;
        let timeout_ms = match object.get("timeout_ms") {
            None => None,
            Some(Json::Number(number)) => {
                let timeout = number.as_u64().ok_or(CodecError::InvalidFieldValue)?;
                if timeout > MAX_TIMEOUT_MS {
                    return Err(CodecError::InvalidFieldValue);
                }
                Some(timeout)
            }
            Some(_) => return Err(CodecError::InvalidFieldValue),
        };
        Ok(Self {
            frontier,
            timeout_ms,
        })
    }
}

/// Response of `POST /app/v1/frontier-wait`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrontierWait {
    pub accepted: bool,
    pub timed_out: bool,
}

impl FrontierWait {
    pub const ACCEPTED: Self = Self {
        accepted: true,
        timed_out: false,
    };
    pub const TIMED_OUT: Self = Self {
        accepted: false,
        timed_out: true,
    };

    pub fn encode_json(self) -> Json {
        serde_json::json!({
            "accepted": self.accepted,
            "timed_out": self.timed_out,
        })
    }
}

/// Decode `{"frontier":"<144 hex>"}` strictly.
pub fn decode_frontier(value: &Json) -> Result<Frontier, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidFieldValue)?;
    if object.len() != 1 {
        return Err(CodecError::InvalidFieldValue);
    }
    let text = object
        .get("frontier")
        .and_then(Json::as_str)
        .ok_or(CodecError::InvalidFieldValue)?;
    Frontier::parse_hex(text)
}

/// Decode `{"accepted":bool,"timed_out":bool}` strictly.
pub fn decode_frontier_wait(value: &Json) -> Result<FrontierWait, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidFieldValue)?;
    if object.len() != 2 {
        return Err(CodecError::InvalidFieldValue);
    }
    let accepted = object
        .get("accepted")
        .and_then(Json::as_bool)
        .ok_or(CodecError::InvalidFieldValue)?;
    let timed_out = object
        .get("timed_out")
        .and_then(Json::as_bool)
        .ok_or(CodecError::InvalidFieldValue)?;
    match (accepted, timed_out) {
        (true, false) => Ok(FrontierWait::ACCEPTED),
        (false, true) => Ok(FrontierWait::TIMED_OUT),
        _ => Err(CodecError::InvalidFieldValue),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_wire_format_is_exact_big_endian_lowercase_hex() {
        let frontier = Frontier::new(
            NodeId([0xab; 32]),
            LogEpoch([0xcd; 32]),
            0x0102_0304_0506_0708,
        );
        let text = frontier.encode_hex();
        assert_eq!(text.len(), TOKEN_HEX_BYTES);
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(text.ends_with("0102030405060708"));
        assert_eq!(Frontier::parse_hex(&text).unwrap(), frontier);

        for bad in [
            String::new(),
            text[..143].to_owned(),
            format!("{text}0"),
            text.to_uppercase(),
            text.replacen('a', "g", 1),
        ] {
            assert_eq!(Frontier::parse_hex(&bad), Err(CodecError::InvalidHex));
        }
    }

    #[test]
    fn wait_request_and_response_are_strict() {
        let frontier = Frontier::new(NodeId([1; 32]), LogEpoch([2; 32]), 1);
        let request = FrontierWaitRequest {
            frontier,
            timeout_ms: None,
        };
        let encoded = request.encode_json().unwrap();
        assert_eq!(
            serde_json::from_slice::<Json>(&encoded).unwrap(),
            serde_json::json!({"frontier": frontier.encode_hex()})
        );
        assert_eq!(FrontierWaitRequest::decode_json(&encoded).unwrap(), request);
        let immediate = FrontierWaitRequest {
            frontier,
            timeout_ms: Some(0),
        };
        assert_eq!(
            FrontierWaitRequest::decode_json(&immediate.encode_json().unwrap()).unwrap(),
            immediate
        );
        assert_eq!(
            FrontierWaitRequest {
                frontier,
                timeout_ms: Some(MAX_TIMEOUT_MS + 1),
            }
            .encode_json(),
            Err(CodecError::InvalidFieldValue)
        );
        for body in [
            r#"{}"#,
            r#"{"frontier":"00","timeout_ms":0}"#,
            r#"{"frontier":"000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000","timeout_ms":-1}"#,
            r#"{"frontier":"000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000","timeout_ms":null}"#,
            r#"{"frontier":"000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000","timeout_ms":0,"x":1}"#,
        ] {
            assert!(
                FrontierWaitRequest::decode_json(body.as_bytes()).is_err(),
                "{body}"
            );
        }
        let accepted = serde_json::json!({"accepted": true, "timed_out": false});
        assert_eq!(
            decode_frontier_wait(&accepted).unwrap(),
            FrontierWait::ACCEPTED
        );
        assert_eq!(FrontierWait::ACCEPTED.encode_json(), accepted);
        let timed_out = serde_json::json!({"accepted": false, "timed_out": true});
        assert_eq!(
            decode_frontier_wait(&timed_out).unwrap(),
            FrontierWait::TIMED_OUT
        );
        for invalid in [
            serde_json::json!({"accepted": true}),
            serde_json::json!({"accepted": true, "timed_out": true}),
            serde_json::json!({"accepted": false, "timed_out": false}),
            serde_json::json!({"accepted": "true", "timed_out": false}),
            serde_json::json!({"accepted": true, "timed_out": false, "x": 1}),
        ] {
            assert!(decode_frontier_wait(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn constants_match_the_contract() {
        assert_eq!(TOKEN_BYTES, 72);
        assert_eq!(TOKEN_HEX_BYTES, 144);
        assert_eq!(DEFAULT_TIMEOUT_MS, 10_000);
        assert_eq!(MAX_TIMEOUT_MS, 30_000);
        assert_eq!(MAX_WAITERS, 64);
        assert_eq!(MAX_WAITERS_PER_APP, 8);
    }
}
