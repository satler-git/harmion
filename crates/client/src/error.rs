//! Structured App API failures. The node's response body is kept so callers
//! can distinguish codes that share a status and inspect batch indices.

use crate::protocol;
use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    InvalidDiscovery,
    InvalidRequest,
    InvalidResponse,
    Transport,
    Timeout,
    /// The token endpoint was not reached before any request bytes were sent
    /// (for example a missing or refusing Unix socket, or a failed connection
    /// setup). The refresh token is still safe to retry.
    Unreachable,
    /// The token request may have reached the node, but its response was lost,
    /// timed out, or was malformed. The refresh token may already be consumed.
    ResponseLost,
    /// Stored credentials cannot be rotated automatically; the app must
    /// reconnect instead of presenting the old refresh token again.
    ReauthenticationRequired,
    /// A concurrent connection replacement changed the stored `client_id` or
    /// consumed refresh token before a rotation could be saved.
    CredentialReplaced,
    /// A non-200 App API response, with its status, error code, optional batch
    /// index, and raw response body preserved.
    Api(ApiError),
    /// OAuth token endpoint rejection code (for example `invalid_grant`).
    OAuth(String),
    ProviderAttachRejected {
        code: i64,
    },
    Signer(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // The App API error is the one diagnostic the CLI/TUI shows to the
            // owner. Keep the structured Debug form for variant-level errors,
            // but render API bodies as text instead of a byte array.
            Self::Api(error) => error.fmt(formatter),
            Self::Unreachable => {
                write!(formatter, "the node token endpoint is unreachable")
            }
            Self::ResponseLost => {
                write!(formatter, "the node token endpoint response was lost")
            }
            Self::ReauthenticationRequired => {
                write!(
                    formatter,
                    "the stored credentials require re-authentication"
                )
            }
            Self::CredentialReplaced => {
                write!(formatter, "the stored credentials were replaced")
            }
            other => write!(formatter, "{other:?}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl Error {
    /// Build a status-only App API error for local policy failures.
    pub fn api_status(status: u16) -> Self {
        Self::Api(ApiError {
            status,
            code: None,
            index: None,
            body: Vec::new(),
        })
    }

    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error),
            _ => None,
        }
    }

    pub fn status(&self) -> Option<u16> {
        self.api().map(|error| error.status)
    }

    pub fn api_code(&self) -> Option<&ApiErrorCode> {
        self.api().and_then(|error| error.code.as_ref())
    }

    pub fn is_status(&self, status: u16) -> bool {
        self.status() == Some(status)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub code: Option<ApiErrorCode>,
    /// Zero-based operation index from a batch error body when present.
    pub index: Option<usize>,
    /// Raw response bytes, even when the body is not valid JSON.
    pub body: Vec<u8>,
}

impl ApiError {
    pub fn json(&self) -> Option<serde_json::Value> {
        protocol::decode_app_json(&self.body).ok()
    }

    fn body_message(&self) -> Option<String> {
        if let Some(json) = self.json() {
            for key in ["message", "detail", "error"] {
                if let Some(text) = json.get(key).and_then(serde_json::Value::as_str) {
                    let text = readable_line(text);
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            return None;
        }
        let text = readable_line(&String::from_utf8_lossy(&self.body));
        (!text.is_empty()).then_some(text)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HTTP {}", self.status)?;
        if let Some(code) = &self.code {
            write!(formatter, " {code}")?;
        }
        if let Some(message) = self.body_message() {
            let duplicate_code = self
                .code
                .as_ref()
                .is_some_and(|code| code.as_str() == message);
            if !duplicate_code {
                write!(formatter, ": {message}")?;
            }
        }
        if let Some(index) = self.index {
            write!(formatter, " (batch index {index})")?;
        }
        Ok(())
    }
}

fn readable_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiErrorCode {
    InvalidRequest,
    Unauthenticated,
    Forbidden,
    NotFound,
    PeerRetired,
    MembershipConflict,
    BatchConflict,
    RequestIdReuse,
    RecordTooLarge,
    ResponseTooLarge,
    TokenExpired,
    QueryExpired,
    QueryCapacity,
    QueryItemTooLarge,
    SearchExpired,
    SearchCapacity,
    SearchTooBroad,
    SearchUnavailable,
    ExportBusy,
    OAuthCapacity,
    SubscriptionCapacity,
    InterpreterNameConflict,
    InterpreterNotApproved,
    InterpreterMismatch,
    InvocationIdConflict,
    InterpreterUnavailable,
    InterpreterCapacity,
    InterpreterCancelled,
    InterpreterInputTooLarge,
    InterpreterInvalidResponse,
    InterpreterBufferExhausted,
    InterpreterTimeout,
    Unsupported,
    OwnerAssertionRequired,
    OwnerAssertionInvalid,
    OwnerChallengeExpired,
    OwnerChallengeUsed,
    OwnerRecoveryInvalid,
    OwnerCapacity,
    OwnerVerifierUnavailable,
    ConnectionNotFound,
    ConnectionExpired,
    ConnectionCompleted,
    ConnectionPending,
    ConnectionDenied,
    ConnectionCapacity,
    FrontierEpochMismatch,
    FrontierCapacity,
    InternalError,
    Capacity,
    PeerCapacity,
    PeerUnavailable,
    InvalidOwnerHeaders,
    InvalidReadMode,
    InvalidBody,
    InvalidWebsocketUpgrade,
    Other(String),
}

impl ApiErrorCode {
    pub fn from_code(code: &str) -> Self {
        match code {
            "invalid_request" => Self::InvalidRequest,
            "unauthenticated" => Self::Unauthenticated,
            "forbidden" => Self::Forbidden,
            "not_found" => Self::NotFound,
            "peer_retired" => Self::PeerRetired,
            "membership_conflict" => Self::MembershipConflict,
            "batch_conflict" => Self::BatchConflict,
            "request_id_reuse" => Self::RequestIdReuse,
            "record_too_large" => Self::RecordTooLarge,
            "response_too_large" => Self::ResponseTooLarge,
            "token_expired" => Self::TokenExpired,
            "query_expired" => Self::QueryExpired,
            "query_capacity" => Self::QueryCapacity,
            "query_item_too_large" => Self::QueryItemTooLarge,
            "search_expired" => Self::SearchExpired,
            "search_capacity" => Self::SearchCapacity,
            "search_too_broad" => Self::SearchTooBroad,
            "search_unavailable" => Self::SearchUnavailable,
            "export_busy" => Self::ExportBusy,
            "oauth_capacity" => Self::OAuthCapacity,
            "subscription_capacity" => Self::SubscriptionCapacity,
            "interpreter_name_conflict" => Self::InterpreterNameConflict,
            "interpreter_not_approved" => Self::InterpreterNotApproved,
            "interpreter_mismatch" => Self::InterpreterMismatch,
            "invocation_id_conflict" => Self::InvocationIdConflict,
            "interpreter_unavailable" => Self::InterpreterUnavailable,
            "interpreter_capacity" => Self::InterpreterCapacity,
            "interpreter_cancelled" => Self::InterpreterCancelled,
            "interpreter_input_too_large" => Self::InterpreterInputTooLarge,
            "interpreter_invalid_response" => Self::InterpreterInvalidResponse,
            "interpreter_buffer_exhausted" => Self::InterpreterBufferExhausted,
            "interpreter_timeout" => Self::InterpreterTimeout,
            "unsupported" => Self::Unsupported,
            "owner_assertion_required" => Self::OwnerAssertionRequired,
            "owner_assertion_invalid" => Self::OwnerAssertionInvalid,
            "owner_challenge_expired" => Self::OwnerChallengeExpired,
            "owner_challenge_used" => Self::OwnerChallengeUsed,
            "owner_recovery_invalid" => Self::OwnerRecoveryInvalid,
            "owner_capacity" => Self::OwnerCapacity,
            "owner_verifier_unavailable" => Self::OwnerVerifierUnavailable,
            "connection_not_found" => Self::ConnectionNotFound,
            "connection_expired" => Self::ConnectionExpired,
            "connection_completed" => Self::ConnectionCompleted,
            "connection_pending" => Self::ConnectionPending,
            "connection_denied" => Self::ConnectionDenied,
            "connection_capacity" => Self::ConnectionCapacity,
            "frontier_epoch_mismatch" => Self::FrontierEpochMismatch,
            "frontier_capacity" => Self::FrontierCapacity,
            "internal_error" => Self::InternalError,
            "capacity" => Self::Capacity,
            "peer_capacity" => Self::PeerCapacity,
            "peer_unavailable" => Self::PeerUnavailable,
            "invalid_owner_headers" => Self::InvalidOwnerHeaders,
            "invalid_read_mode" => Self::InvalidReadMode,
            "invalid_body" => Self::InvalidBody,
            "invalid_websocket_upgrade" => Self::InvalidWebsocketUpgrade,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::PeerRetired => "peer_retired",
            Self::MembershipConflict => "membership_conflict",
            Self::BatchConflict => "batch_conflict",
            Self::RequestIdReuse => "request_id_reuse",
            Self::RecordTooLarge => "record_too_large",
            Self::ResponseTooLarge => "response_too_large",
            Self::TokenExpired => "token_expired",
            Self::QueryExpired => "query_expired",
            Self::QueryCapacity => "query_capacity",
            Self::QueryItemTooLarge => "query_item_too_large",
            Self::SearchExpired => "search_expired",
            Self::SearchCapacity => "search_capacity",
            Self::SearchTooBroad => "search_too_broad",
            Self::SearchUnavailable => "search_unavailable",
            Self::ExportBusy => "export_busy",
            Self::OAuthCapacity => "oauth_capacity",
            Self::SubscriptionCapacity => "subscription_capacity",
            Self::InterpreterNameConflict => "interpreter_name_conflict",
            Self::InterpreterNotApproved => "interpreter_not_approved",
            Self::InterpreterMismatch => "interpreter_mismatch",
            Self::InvocationIdConflict => "invocation_id_conflict",
            Self::InterpreterUnavailable => "interpreter_unavailable",
            Self::InterpreterCapacity => "interpreter_capacity",
            Self::InterpreterCancelled => "interpreter_cancelled",
            Self::InterpreterInputTooLarge => "interpreter_input_too_large",
            Self::InterpreterInvalidResponse => "interpreter_invalid_response",
            Self::InterpreterBufferExhausted => "interpreter_buffer_exhausted",
            Self::InterpreterTimeout => "interpreter_timeout",
            Self::Unsupported => "unsupported",
            Self::OwnerAssertionRequired => "owner_assertion_required",
            Self::OwnerAssertionInvalid => "owner_assertion_invalid",
            Self::OwnerChallengeExpired => "owner_challenge_expired",
            Self::OwnerChallengeUsed => "owner_challenge_used",
            Self::OwnerRecoveryInvalid => "owner_recovery_invalid",
            Self::OwnerCapacity => "owner_capacity",
            Self::OwnerVerifierUnavailable => "owner_verifier_unavailable",
            Self::ConnectionNotFound => "connection_not_found",
            Self::ConnectionExpired => "connection_expired",
            Self::ConnectionCompleted => "connection_completed",
            Self::ConnectionPending => "connection_pending",
            Self::ConnectionDenied => "connection_denied",
            Self::ConnectionCapacity => "connection_capacity",
            Self::FrontierEpochMismatch => "frontier_epoch_mismatch",
            Self::FrontierCapacity => "frontier_capacity",
            Self::InternalError => "internal_error",
            Self::Capacity => "capacity",
            Self::PeerCapacity => "peer_capacity",
            Self::PeerUnavailable => "peer_unavailable",
            Self::InvalidOwnerHeaders => "invalid_owner_headers",
            Self::InvalidReadMode => "invalid_read_mode",
            Self::InvalidBody => "invalid_body",
            Self::InvalidWebsocketUpgrade => "invalid_websocket_upgrade",
            Self::Other(code) => code,
        }
    }
}

impl std::fmt::Display for ApiErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub(crate) fn parse_api_error(status: u16, body: Vec<u8>) -> Error {
    let json = protocol::decode_app_json(&body).ok();
    let code = json
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(serde_json::Value::as_str)
        .map(ApiErrorCode::from_code);
    let index = json
        .as_ref()
        .and_then(|value| value.get("index"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    Error::Api(ApiError {
        status,
        code,
        index,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_response_codes_and_body_are_preserved() {
        let error = parse_api_error(409, br#"{"error":"frontier_epoch_mismatch"}"#.to_vec());
        let api = error.api().unwrap();
        assert_eq!(api.status, 409);
        assert_eq!(api.code, Some(ApiErrorCode::FrontierEpochMismatch));
        assert_eq!(
            api.code.as_ref().unwrap().as_str(),
            "frontier_epoch_mismatch"
        );
        assert_eq!(api.index, None);
        assert_eq!(api.body, br#"{"error":"frontier_epoch_mismatch"}"#);
        assert_eq!(error.status(), Some(409));
        assert!(error.is_status(409));
        assert_eq!(api.json().unwrap()["error"], "frontier_epoch_mismatch");
    }

    #[test]
    fn batch_index_and_unknown_codes_are_kept() {
        let error = parse_api_error(413, br#"{"error":"new_code","index":2}"#.to_vec());
        let api = error.api().unwrap();
        assert_eq!(api.code, Some(ApiErrorCode::Other("new_code".into())));
        assert_eq!(api.index, Some(2));
        assert_eq!(api.code.as_ref().unwrap().as_str(), "new_code");
    }

    #[test]
    fn non_json_error_bodies_still_carry_the_status_and_bytes() {
        let error = parse_api_error(502, b"bad gateway".to_vec());
        let api = error.api().unwrap();
        assert_eq!(api.status, 502);
        assert_eq!(api.code, None);
        assert_eq!(api.body, b"bad gateway");
        assert!(api.json().is_none());
        assert_eq!(api.to_string(), "HTTP 502: bad gateway");
        assert_eq!(error.to_string(), "HTTP 502: bad gateway");
    }

    #[test]
    fn api_error_display_uses_utf8_json_message_not_byte_debug() {
        let error = parse_api_error(
            403,
            br#"{"error":"owner_assertion_invalid","message":"owner key not registered"}"#.to_vec(),
        );
        assert_eq!(
            error.to_string(),
            "HTTP 403 owner_assertion_invalid: owner key not registered"
        );
        let code_only = parse_api_error(403, br#"{"error":"owner_assertion_invalid"}"#.to_vec());
        assert_eq!(code_only.to_string(), "HTTP 403 owner_assertion_invalid");
        let invalid_utf8 = parse_api_error(502, vec![0xff, b'b', b'a', b'd', b'\n', b'x']);
        let text = invalid_utf8.to_string();
        assert!(text.starts_with("HTTP 502: "), "{text}");
        assert!(text.contains("bad x"), "{text}");
        assert!(!text.contains("[255"), "{text}");
    }

    #[test]
    fn api_error_codes_match_interpreter_v2_contract_codes() {
        // Contract `interpreter-v2.md` §8 plus the existing shared codes the
        // section references.
        for code in [
            "invalid_request",
            "unauthenticated",
            "forbidden",
            "not_found",
            "interpreter_name_conflict",
            "interpreter_mismatch",
            "interpreter_not_approved",
            "invocation_id_conflict",
            "interpreter_cancelled",
            "interpreter_input_too_large",
            "interpreter_capacity",
            "interpreter_invalid_response",
            "interpreter_unavailable",
            "interpreter_buffer_exhausted",
            "interpreter_timeout",
        ] {
            let parsed = ApiErrorCode::from_code(code);
            assert!(!matches!(parsed, ApiErrorCode::Other(_)), "{code}");
            assert_eq!(parsed.as_str(), code);
        }
        assert_eq!(
            ApiErrorCode::from_code("interpreter_not_approved"),
            ApiErrorCode::InterpreterNotApproved
        );
        // The dead v1/v2-mismatched wire code was removed; unknown codes stay
        // representable without gaining a named variant.
        assert!(matches!(
            ApiErrorCode::from_code("interpreter_provider_mismatch"),
            ApiErrorCode::Other(ref other) if other == "interpreter_provider_mismatch"
        ));
    }
}
