//! Map node errors to wire codes shared by the App API and management plane.
use crate::Error;
use harmion_node::Error as N;
use hyper::StatusCode;

fn node_parts(error: &N) -> (StatusCode, &'static str) {
    match error {
        N::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
        N::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        N::PeerRetired => (StatusCode::FORBIDDEN, "peer_retired"),
        N::MembershipConflict => (StatusCode::CONFLICT, "membership_conflict"),
        N::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        N::BatchConflict => (StatusCode::CONFLICT, "batch_conflict"),
        N::RequestIdReuse => (StatusCode::CONFLICT, "request_id_reuse"),
        N::TokenExpired => (StatusCode::GONE, "token_expired"),
        N::QueryExpired => (StatusCode::GONE, "query_expired"),
        N::QueryCapacity => (StatusCode::TOO_MANY_REQUESTS, "query_capacity"),
        N::SearchExpired => (StatusCode::GONE, "search_expired"),
        N::SearchCapacity => (StatusCode::TOO_MANY_REQUESTS, "search_capacity"),
        N::SearchTooBroad => (StatusCode::TOO_MANY_REQUESTS, "search_too_broad"),
        N::SearchUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "search_unavailable"),
        N::ExportBusy => (StatusCode::TOO_MANY_REQUESTS, "export_busy"),
        N::OAuthCapacity => (StatusCode::TOO_MANY_REQUESTS, "oauth_capacity"),
        N::SubscriptionCapacity => (StatusCode::TOO_MANY_REQUESTS, "subscription_capacity"),
        N::ResponseTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "response_too_large"),
        N::QueryItemTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "query_item_too_large"),
        N::InterpreterNameConflict => (StatusCode::CONFLICT, "interpreter_name_conflict"),
        N::InterpreterNotApproved => (StatusCode::CONFLICT, "interpreter_not_approved"),
        N::InterpreterProviderMismatch => (StatusCode::FORBIDDEN, "forbidden"),
        N::InterpreterUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "interpreter_unavailable"),
        N::InterpreterCapacity => (StatusCode::TOO_MANY_REQUESTS, "interpreter_capacity"),
        N::InterpreterCancelled => (StatusCode::CONFLICT, "interpreter_cancelled"),
        N::InterpreterMismatch => (StatusCode::CONFLICT, "interpreter_mismatch"),
        N::InvocationIdConflict => (StatusCode::CONFLICT, "invocation_id_conflict"),
        N::InterpreterInputTooLarge => {
            (StatusCode::PAYLOAD_TOO_LARGE, "interpreter_input_too_large")
        }
        N::InterpreterInvalidResponse => (StatusCode::BAD_GATEWAY, "interpreter_invalid_response"),
        N::InterpreterBufferExhausted => (
            StatusCode::SERVICE_UNAVAILABLE,
            "interpreter_buffer_exhausted",
        ),
        N::InterpreterTimeout => (StatusCode::GATEWAY_TIMEOUT, "interpreter_timeout"),
        N::Unsupported => (StatusCode::NOT_IMPLEMENTED, "unsupported"),
        N::OwnerAssertionRequired => (StatusCode::FORBIDDEN, "owner_assertion_required"),
        N::OwnerAssertionInvalid => (StatusCode::FORBIDDEN, "owner_assertion_invalid"),
        N::OwnerChallengeExpired => (StatusCode::GONE, "owner_challenge_expired"),
        N::OwnerChallengeUsed => (StatusCode::CONFLICT, "owner_challenge_used"),
        N::OwnerRecoveryInvalid => (StatusCode::FORBIDDEN, "owner_recovery_invalid"),
        N::OwnerCapacity => (StatusCode::TOO_MANY_REQUESTS, "owner_capacity"),
        N::OwnerVerifierUnavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "owner_verifier_unavailable",
        ),
        N::ConnectionNotFound => (StatusCode::NOT_FOUND, "connection_not_found"),
        N::ConnectionExpired => (StatusCode::GONE, "connection_expired"),
        N::ConnectionCompleted => (StatusCode::CONFLICT, "connection_completed"),
        N::ConnectionPending => (StatusCode::CONFLICT, "connection_pending"),
        N::ConnectionDenied => (StatusCode::FORBIDDEN, "connection_denied"),
        N::ConnectionCapacity => (StatusCode::TOO_MANY_REQUESTS, "connection_capacity"),
        N::FrontierEpochMismatch => (StatusCode::CONFLICT, "frontier_epoch_mismatch"),
        N::FrontierCapacity => (StatusCode::TOO_MANY_REQUESTS, "frontier_capacity"),
        N::Storage(_) | N::CorruptLog | N::Entropy(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
        }
        N::BatchOperation { source, .. } => node_parts(source),
        N::RecordRejected { .. } => (StatusCode::CONFLICT, "record_rejected"),
        N::ClockReversal => (StatusCode::CONFLICT, "clock_reversal"),
        N::InvalidSignature => (StatusCode::FORBIDDEN, "invalid_signature"),
        N::AlreadyBootstrapped => (StatusCode::CONFLICT, "already_bootstrapped"),
        N::IdentityMismatch => (StatusCode::CONFLICT, "identity_mismatch"),
        N::OAuthInvalidGrant => (StatusCode::BAD_REQUEST, "invalid_grant"),
        N::InvalidPage
        | N::InvalidToken
        | N::CursorMismatch { .. }
        | N::InvalidRequest
        | N::Codec(_)
        | N::Domain(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
    }
}

/// HTTP-like parts used on both transports. The management plane only carries
/// the code and optional batch index; the App API also uses the status.
pub(crate) fn parts(error: &Error) -> (StatusCode, &'static str, Option<u32>) {
    match error {
        Error::Node(N::BatchOperation { index, source }) => {
            let (status, code) = if matches!(
                source.as_ref(),
                N::Codec(harmion_protocol::CodecError::TooLarge)
            ) {
                (StatusCode::PAYLOAD_TOO_LARGE, "record_too_large")
            } else {
                node_parts(source)
            };
            (status, code, Some(*index as u32))
        }
        Error::Node(error) => {
            let (status, code) = node_parts(error);
            (status, code, None)
        }
        Error::ConnectionCapacity => (StatusCode::TOO_MANY_REQUESTS, "connection_capacity", None),
        Error::Capacity { .. } => (StatusCode::TOO_MANY_REQUESTS, "peer_capacity", None),
        Error::Transport(_) | Error::Io(_) | Error::Timeout | Error::RemoteRejected { .. } => {
            (StatusCode::BAD_GATEWAY, "peer_unavailable", None)
        }
        Error::InvalidResponse => (StatusCode::BAD_GATEWAY, "invalid_response", None),
    }
}

/// Wire code and optional batch index for a transport/host error.
pub fn code(error: &Error) -> (String, Option<u32>) {
    let (_, code, index) = parts(error);
    (code.to_owned(), index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpreter_v2_contract_error_codes_match_statuses() {
        // Contract `interpreter-v2.md` §8.
        for (error, status, code) in [
            (
                harmion_node::Error::InvalidRequest,
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                harmion_node::Error::Unauthenticated,
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
            ),
            (
                harmion_node::Error::Forbidden,
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                harmion_node::Error::NotFound,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                harmion_node::Error::InterpreterNameConflict,
                StatusCode::CONFLICT,
                "interpreter_name_conflict",
            ),
            (
                harmion_node::Error::InterpreterMismatch,
                StatusCode::CONFLICT,
                "interpreter_mismatch",
            ),
            (
                harmion_node::Error::InterpreterNotApproved,
                StatusCode::CONFLICT,
                "interpreter_not_approved",
            ),
            (
                harmion_node::Error::InvocationIdConflict,
                StatusCode::CONFLICT,
                "invocation_id_conflict",
            ),
            (
                harmion_node::Error::InterpreterCancelled,
                StatusCode::CONFLICT,
                "interpreter_cancelled",
            ),
            (
                harmion_node::Error::InterpreterInputTooLarge,
                StatusCode::PAYLOAD_TOO_LARGE,
                "interpreter_input_too_large",
            ),
            (
                harmion_node::Error::InterpreterCapacity,
                StatusCode::TOO_MANY_REQUESTS,
                "interpreter_capacity",
            ),
            (
                harmion_node::Error::InterpreterInvalidResponse,
                StatusCode::BAD_GATEWAY,
                "interpreter_invalid_response",
            ),
            (
                harmion_node::Error::InterpreterUnavailable,
                StatusCode::SERVICE_UNAVAILABLE,
                "interpreter_unavailable",
            ),
            (
                harmion_node::Error::InterpreterBufferExhausted,
                StatusCode::SERVICE_UNAVAILABLE,
                "interpreter_buffer_exhausted",
            ),
            (
                harmion_node::Error::InterpreterTimeout,
                StatusCode::GATEWAY_TIMEOUT,
                "interpreter_timeout",
            ),
        ] {
            let (actual_status, actual_code, index) = parts(&Error::Node(error));
            assert_eq!(actual_status, status);
            assert_eq!(actual_code, code);
            assert_eq!(index, None);
        }
        // Provider mismatch is a 403 `forbidden` per contract §8; the removed
        // dead code `interpreter_provider_mismatch` must not reappear.
        let (status, code, _) = parts(&Error::Node(
            harmion_node::Error::InterpreterProviderMismatch,
        ));
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(code, "forbidden");
        assert_ne!(code, "interpreter_provider_mismatch");
    }
}
