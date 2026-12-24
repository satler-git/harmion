use super::*;

/// Encodes a save spec as canonical HRQ hex for the in-process management plane.
pub fn encode_save_request(request_json: &str) -> String {
    match spec::encode_save_request(request_json) {
        Ok(bytes) => ok(json!({"hex": hex(&bytes)})),
        Err(message) => error_reply("invalid_request", message),
    }
}

/// Encodes a query condition as canonical HQU start-request hex.
pub fn encode_query_request(condition_json: &str, limit: u32) -> String {
    match spec::encode_query_request(condition_json, limit) {
        Ok(bytes) => ok(json!({"hex": hex(&bytes)})),
        Err(message) => error_reply("invalid_condition", message),
    }
}

/// Encodes a query cursor as canonical HQU next-request hex.
pub fn encode_query_next_request(cursor_hex: &str, limit: u32) -> String {
    match spec::encode_query_next_request(cursor_hex, limit) {
        Ok(bytes) => ok(json!({"hex": hex(&bytes)})),
        Err(message) => error_reply("invalid_cursor", message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_protocol::query::{Condition, QueryCursor, QueryRequest, decode_request};

    fn hex_field(reply: &str) -> Vec<u8> {
        let value: Value = serde_json::from_str(reply).unwrap();
        assert_eq!(value["ok"], true, "{value}");
        unhex_bytes(value["hex"].as_str().unwrap(), 1024 * 1024).unwrap()
    }

    #[test]
    fn save_request_encoding_returns_hrq_hex() {
        let reply = encode_save_request(
            r#"{"request_id":"0101010101010101010101010101010101010101010101010101010101010101",
                "content_id":"0202020202020202020202020202020202020202020202020202020202020202",
                "command":{"type":"create","fields":[{"field":"body","text":"hello"}]}}"#,
        );
        assert_eq!(&hex_field(&reply)[..4], b"HRQ\0");
        let error: Value = serde_json::from_str(&encode_save_request("nope")).unwrap();
        assert_eq!(error["error"]["code"], "invalid_request");
    }

    #[test]
    fn query_encoders_validate_and_clamp_limits() {
        let start = encode_query_request(r#"{"type":"conflicted"}"#, 999);
        assert_eq!(
            decode_request(&hex_field(&start)).unwrap(),
            QueryRequest::Start {
                condition: Condition::Conflicted,
                limit: harmion_protocol::query::MAX_QUERY_PAGE_ITEMS,
            }
        );
        let error: Value = serde_json::from_str(&encode_query_request("nope", 32)).unwrap();
        assert_eq!(error["error"]["code"], "invalid_condition");

        let next = encode_query_next_request(&"04".repeat(32), 0);
        assert_eq!(
            decode_request(&hex_field(&next)).unwrap(),
            QueryRequest::Next {
                cursor: QueryCursor([4; 32]),
                limit: 1,
            }
        );
        let error: Value = serde_json::from_str(&encode_query_next_request("zz", 32)).unwrap();
        assert_eq!(error["error"]["code"], "invalid_cursor");
    }
}
