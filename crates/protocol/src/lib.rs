//! Versioned, canonical update records. Does not authenticate or accept updates.
mod app;
mod app_view;
pub mod batch;
pub mod connect;
pub mod https_peer;
pub mod interpreter;
mod json;
pub mod management;
pub mod membership;
pub mod metrics;
pub mod owner;
pub mod websocket;
pub use json::{decode_app_json, decode_app_json_strict};
mod discovery;
pub mod export;
pub mod frontier;
pub use app_view::{
    ConflictView, ReadView, SaveResult, conflict_view_json, conflict_view_size,
    decode_conflict_view, decode_read_view, decode_save_result, read_view_json, read_view_size,
    save_result_json, snapshot_conflict_view_size, snapshot_read_view_size,
};
pub use discovery::{
    CONNECTION_INFO_VERSION, ChangeGrantsRequest, ConnectionInfo, FilterSpec, GrantSpec,
    IssueAppRequest, MAX_APP_RESPONSE_BYTES, PeerBinding, PeerRegistration, TLS_NAME, hex, unhex,
    unhex_bytes, validate_grant_spec,
};
pub use harmion_domain as domain;
mod peer;
pub use app::{
    AppId, Command, EditToken, FieldSelection, MAX_EDIT_TOKEN_BYTES, RequestId, SaveRequest,
    TokenFormat, decode_save_request, encode_save_request,
};
pub mod query;
mod record;
pub mod resolution;
pub mod search;
pub mod subscription;
pub mod sync_status;
pub use peer::{
    LogEntry, LogEpoch, MAX_PAGE_ENTRIES, MAX_PAGE_RECORD_BYTES, MAX_PEER_BYTES,
    ORIGINAL_CHUNK_BYTES, Page, PeerCommand, PeerReply, PeerRequest, PeerResponse, Rejection,
    decode_peer_request, decode_peer_response, encode_peer_request, encode_peer_response,
};
pub use record::{CodecError, MAX_DEPTH, MAX_ITEMS, MAX_RECORD_BYTES, Record, decode, encode};

/// App transport limits for a binary original and its bounded upload descriptor.
pub const MAX_ORIGINAL_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_ORIGINAL_UPLOAD: usize = MAX_ORIGINAL_BYTES + 36 + 1024 + 128;

/// App request header that selects display-only reads. Absent or `edit` keeps
/// the default (mint an edit token); `none` omits it from get/query responses.
pub const EDIT_TOKENS_HEADER: &str = "x-harmion-edit-tokens";

/// App request header that selects the edit-token format: absent or `1` is
/// the stored V1 token, `2` requests the self-describing V2 token.
pub const EDIT_TOKEN_FORMAT_HEADER: &str = "x-harmion-edit-token-format";
