use crate::interpreter::{ProviderRegistration, validate_provider_name};
use crate::{CodecError, GrantSpec, hex, unhex};
use serde::{Deserialize, Serialize};

pub const CONNECTION_VERSION: u32 = 2;
pub const MAX_OFFER_BYTES: usize = 192 * 1024;
pub const MAX_CONNECTION_NAME: usize = 128;
pub const CONNECTION_TTL_SECONDS: i64 = 15 * 60;
pub const MAX_PENDING_CONNECTIONS: usize = 32;
/// One connection offer may register at most this many Provider manifests.
pub const MAX_CONNECTION_PROVIDERS: usize = 8;
/// Authorization code lifetime after an approved connection completes.
pub const AUTHORIZATION_CODE_TTL_SECONDS: i64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConnectionId(pub [u8; 32]);

/// An app asks for local grants. There is no browser redirect or PKCE: the app
/// proves the one-time request secret and exchanges the issued code over the
/// local App API Unix socket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionOffer {
    pub version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    pub grants: GrantSpec,
    /// Legacy single-Provider manifest. New clients send `providers` instead;
    /// the two fields are mutually exclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderRegistration>,
    /// Provider manifests registered by one approved connection. Serialized only
    /// when non-empty; legacy `provider` remains accepted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderRegistration>,
    /// Applies to every manifest in the offer (`provider` or `providers`).
    #[serde(default)]
    pub provider_replace: bool,
}

impl ConnectionOffer {
    /// Every requested manifest, legacy singular first and then the vector.
    /// Validation rejects offers where both sources are non-empty.
    pub fn all_providers(&self) -> impl Iterator<Item = &ProviderRegistration> {
        self.provider.iter().chain(self.providers.iter())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Pending,
    Approved,
    Denied,
    Completed,
    Expired,
}
impl ConnectionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Completed => "completed",
            Self::Expired => "expired",
        }
    }
    pub fn from_storage(value: i64) -> Option<Self> {
        match value {
            0 => Some(Self::Pending),
            1 => Some(Self::Approved),
            2 => Some(Self::Denied),
            3 => Some(Self::Completed),
            4 => Some(Self::Expired),
            _ => None,
        }
    }
    pub fn storage(self) -> i64 {
        match self {
            Self::Pending => 0,
            Self::Approved => 1,
            Self::Denied => 2,
            Self::Completed => 3,
            Self::Expired => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConnectionStarted {
    pub connection_id: String,
    pub request_secret: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConnectionStatusView {
    pub connection_id: String,
    pub status: &'static str,
    pub name: String,
    /// First Provider name, retained for older clients.
    pub provider_name: Option<String>,
    /// Every Provider name requested by this connection, in offer order.
    pub provider_names: Vec<String>,
    pub expires_at: String,
}

pub fn validate_offer(offer: &ConnectionOffer) -> Result<(), CodecError> {
    if offer.version != CONNECTION_VERSION {
        return Err(CodecError::UnsupportedVersion(offer.version));
    }
    if offer.name.is_empty()
        || offer.name.len() > MAX_CONNECTION_NAME
        || offer.name.chars().any(char::is_control)
    {
        return Err(CodecError::InvalidFieldValue);
    }
    if let Some(client) = &offer.client_id {
        unhex::<32>(client)?;
    }
    let grants = &offer.grants;
    if grants.read.is_none() && grants.write.is_none() && !grants.call && !grants.provide {
        return Err(CodecError::InvalidFieldValue);
    }
    if grants.provide {
        if grants.provide_names.is_empty() || grants.provide_names.len() > 32 {
            return Err(CodecError::InvalidFieldValue);
        }
        let mut seen = std::collections::BTreeSet::new();
        for name in &grants.provide_names {
            validate_provider_name(name)?;
            if !seen.insert(name) {
                return Err(CodecError::Duplicate);
            }
        }
    } else if !grants.provide_names.is_empty() {
        return Err(CodecError::InvalidFieldValue);
    }
    if offer.provider.is_some() && !offer.providers.is_empty() {
        return Err(CodecError::InvalidFieldValue);
    }
    if offer.providers.len() > MAX_CONNECTION_PROVIDERS {
        return Err(CodecError::InvalidFieldValue);
    }
    let mut names = std::collections::BTreeSet::new();
    for provider in offer.all_providers() {
        crate::interpreter::validate_registration(provider)?;
        if !grants.provide_names.contains(&provider.name) {
            return Err(CodecError::InvalidFieldValue);
        }
        if !names.insert(provider.name.as_str()) {
            return Err(CodecError::Duplicate);
        }
    }
    Ok(())
}

pub fn decode_offer(bytes: &[u8]) -> Result<ConnectionOffer, CodecError> {
    if bytes.len() > MAX_OFFER_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = crate::decode_app_json_strict(bytes)?;
    let offer: ConnectionOffer =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    validate_offer(&offer)?;
    Ok(offer)
}

pub fn connection_id(text: &str) -> Result<ConnectionId, CodecError> {
    unhex(text).map(ConnectionId)
}
pub fn hex_connection_id(id: ConnectionId) -> String {
    hex(&id.0)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionStatusRequest {
    pub connection_id: String,
    pub request_secret: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionCompleteRequest {
    pub connection_id: String,
    pub request_secret: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderConnectionInfo {
    pub provider_id: String,
    pub name: String,
}

/// Result of completing an owner-approved connection. The app exchanges the
/// single-use code at the local token endpoint for access and refresh tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectionCompletion {
    pub code: String,
    pub expires_in: i64,
    pub client_id: String,
    /// First Provider connection, retained for compatibility.
    pub provider: Option<ProviderConnectionInfo>,
    /// Every Provider registered by the approval, in offer order.
    pub providers: Vec<ProviderConnectionInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionApproval {
    pub connection_id: String,
    pub allow: bool,
    #[serde(default)]
    pub replace: bool,
    /// Optional authorization deadline (unix micros) chosen by the owner.
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Local token endpoint request. Authorization codes are single-use and bound
/// to the client id; refresh tokens rotate on every use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "grant_type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TokenRequest {
    AuthorizationCode {
        client_id: String,
        code: String,
    },
    RefreshToken {
        client_id: String,
        refresh_token: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub token_type: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub scope: String,
    pub client_id: String,
}
