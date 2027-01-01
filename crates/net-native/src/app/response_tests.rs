use super::*;
use std::io::Write as _;

fn info() -> RequestInfo {
    RequestInfo {
        method: hyper::Method::POST,
        operation: "test".to_owned(),
    }
}

#[test]
fn bounded_encoding_preserves_json_and_exact_boundary() {
    let value = json!({"body": "quoted\"\\\n\u{1}日本語", "nested": [null, true, 1]});
    let bytes = serde_json::to_vec(&value).unwrap();
    assert_eq!(encode_response(&value, bytes.len()), Some(bytes.clone()));
    assert!(encode_response(&value, bytes.len() - 1).is_none());
    assert!(encode_response(&value, 0).is_none());
}

#[tokio::test]
async fn preflight_error_preserves_the_existing_http_error_contract() {
    let indexed = failure(
        harmion_node::Error::BatchOperation {
            index: 1,
            source: Box::new(harmion_node::Error::BatchConflict),
        }
        .into(),
        &info(),
    );
    assert_eq!(indexed.status(), StatusCode::CONFLICT);
    let body = indexed.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Json>(&body).unwrap(),
        json!({"error":"batch_conflict","index":1})
    );
    let rejected = failure(harmion_node::Error::ResponseTooLarge.into(), &info());
    assert_eq!(rejected.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let bytes = rejected.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), br#"{"error":"response_too_large"}"#);
    let oversized = success(
        &info(),
        json!("a".repeat(MAX_APP_RESPONSE_BYTES)),
        MAX_APP_RESPONSE_BYTES,
    );
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let bytes = oversized.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), br#"{"error":"response_too_large"}"#);
}

#[tokio::test]
async fn search_errors_map_to_their_documented_http_status() {
    for (error, status, code) in [
        (
            harmion_node::Error::SearchExpired,
            StatusCode::GONE,
            "search_expired",
        ),
        (
            harmion_node::Error::SearchCapacity,
            StatusCode::TOO_MANY_REQUESTS,
            "search_capacity",
        ),
        (
            harmion_node::Error::SearchTooBroad,
            StatusCode::TOO_MANY_REQUESTS,
            "search_too_broad",
        ),
        (
            harmion_node::Error::SearchUnavailable,
            StatusCode::SERVICE_UNAVAILABLE,
            "search_unavailable",
        ),
        (
            harmion_node::Error::ResponseTooLarge,
            StatusCode::PAYLOAD_TOO_LARGE,
            "response_too_large",
        ),
    ] {
        let response = failure(error.into(), &info());
        assert_eq!(response.status(), status);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: Json = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({"error": code}));
    }
}

#[tokio::test]
async fn capacity_is_reported_as_a_retryable_peer_error() {
    let response = failure(
        Error::Capacity {
            retry_after_ms: 1_000,
        },
        &info(),
    );
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), br#"{"error":"peer_capacity"}"#);
}

/// The local `connect-start` throttle and the node's pending-request capacity
/// are the same client-facing condition on both entry points.
#[tokio::test]
async fn connect_start_capacity_is_reported_as_a_connection_capacity() {
    for error in [
        Error::ConnectionCapacity,
        harmion_node::Error::ConnectionCapacity.into(),
    ] {
        let response = failure(error, &info());
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), br#"{"error":"connection_capacity"}"#);
    }
}

#[test]
fn oversized_write_does_not_extend_the_encoded_buffer() {
    let mut output = BoundedJson {
        bytes: Vec::new(),
        limit: 5,
    };
    output.write_all(b"abc").unwrap();
    assert!(output.write_all(b"def").is_err());
    assert_eq!(output.bytes, b"abc");
    output.write_all(b"de").unwrap();
    assert_eq!(output.bytes, b"abcde");
    assert!(output.write_all(b"f").is_err());
    assert_eq!(output.bytes.len(), output.limit);
}
