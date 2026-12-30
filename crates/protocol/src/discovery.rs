use crate::CodecError;
use serde::{Deserialize, Serialize};

pub const MAX_APP_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub const TLS_NAME: &str = "harmion.local";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerRegistration {
    pub version: u32,
    pub cluster_id: String,
    pub node_id: String,
    pub binding: PeerBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_root: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum PeerBinding {
    Https {
        certificate: String,
        endpoint: String,
    },
    Iroh {
        endpoint_id: String,
        relay_url: Option<String>,
    },
    /// Registration v4. The node signing key is the top-level `signing_key`;
    /// `origin` is the owner-approved canonical HTTPS base origin.
    SignedHttps { origin: String },
}

/// Owner-protected discovery file for the local App API Unix socket.
/// The app credential is stored separately as raw bytes or OAuth tokens.
pub const CONNECTION_INFO_VERSION: u32 = 2;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionInfo {
    pub version: u32,
    pub cluster_id: String,
    pub node_id: String,
    /// Local Unix socket path reaching the node's App API (desktop/native).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
    /// Android SDK transport: loopback endpoint and pinned leaf certificate.
    /// Cross-app file sockets are unavailable there, so the SDK keeps the
    /// pinned loopback HTTPS data plane until a Binder FD bridge replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilterSpec {
    All,
    Kinds { kinds: Vec<String> },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantSpec {
    #[serde(default)]
    pub read: Option<FilterSpec>,
    #[serde(default)]
    pub write: Option<FilterSpec>,
    /// Namespace patterns this app may register and provide.
    #[serde(default)]
    pub provide_patterns: Vec<String>,
    /// Namespace patterns of Interpreter providers this app may call.
    #[serde(default)]
    pub call_patterns: Vec<String>,
}

pub fn validate_grant_spec(grants: &GrantSpec) -> Result<(), CodecError> {
    validate_filter(&grants.read)?;
    validate_filter(&grants.write)?;
    crate::interpreter::validate_patterns(&grants.provide_patterns)?;
    crate::interpreter::validate_patterns(&grants.call_patterns)?;
    Ok(())
}

fn validate_filter(filter: &Option<FilterSpec>) -> Result<(), CodecError> {
    let Some(FilterSpec::Kinds { kinds }) = filter else {
        return Ok(());
    };
    if kinds.len() > crate::interpreter::MAX_READS {
        return Err(CodecError::TooManyItems);
    }
    for kind in kinds {
        if kind.is_empty()
            || kind.len() > crate::interpreter::MAX_KIND_BYTES
            || crate::interpreter::contains_unsafe_text(kind)
        {
            return Err(CodecError::InvalidFieldValue);
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueAppRequest {
    pub grants: GrantSpec,
    pub expires_at: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeGrantsRequest {
    pub app_id: String,
    pub grants: GrantSpec,
    pub revoked: bool,
    /// Optional new authorization deadline (unix micros). Omit to keep it.
    #[serde(default)]
    pub expires_at: Option<String>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn unhex_bytes(text: &str, max_bytes: usize) -> Result<Vec<u8>, CodecError> {
    if !text.len().is_multiple_of(2) || text.len() / 2 > max_bytes {
        return Err(CodecError::InvalidHex);
    }
    let digit = |b| match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(CodecError::InvalidHex),
    };
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| Ok(digit(p[0])? * 16 + digit(p[1])?))
        .collect()
}
pub fn unhex<const N: usize>(text: &str) -> Result<[u8; N], CodecError> {
    unhex_bytes(text, N)?
        .try_into()
        .map_err(|_| CodecError::InvalidHex)
}
