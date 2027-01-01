//! Mote's integrated connection and local credential store.
//!
//! Tokens live only in `<node>/mote-credentials.json` (mode 0600, owner-only
//! node directory). Access tokens are short lived; the refresh token rotates on
//! every use, so a refresh is persisted before the new access token is used.

use harmion_client::{
    Client, Error as ClientError, ProtectedDir, StoredCredential, encode_reauth_marker,
    protocol::{
        ConnectionInfo, FilterSpec, GrantSpec,
        connect::{
            ConnectionCompleteRequest, ConnectionOffer, ConnectionStatusRequest, validate_offer,
        },
    },
    reauth_marker_matches,
};
use serde::{Deserialize, Serialize};
use std::{fmt, path::Path};

use crate::{Error, Result};

pub const CREDENTIALS_FILE: &str = "mote-credentials.json";
const CREDENTIALS_LOCK: &str = "mote-credentials.lock";
const CREDENTIALS_REAUTH_FILE: &str = "mote-credentials.reauth";
const CREDENTIALS_VERSION: u32 = 1;
const MAX_CREDENTIALS_BYTES: usize = 64 * 1024;
const REFRESH_SKEW_SECONDS: i64 = 60;

#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub version: u32,
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds, as reported by the node's `expires_in`.
    pub expires_at: i64,
    pub scope: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .finish()
    }
}

impl Credentials {
    pub fn load(directory: &Path) -> Result<Option<Self>> {
        let protected = ProtectedDir::open(directory).map_err(|error| {
            Error::Message(format!(
                "cannot open node directory {}: {error}",
                directory.display()
            ))
        })?;
        let bytes = match protected.read(CREDENTIALS_FILE, MAX_CREDENTIALS_BYTES) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(Error::Message(format!(
                    "cannot read {}: {error}",
                    directory.join(CREDENTIALS_FILE).display()
                )));
            }
        };
        let credentials: Self = serde_json::from_slice(&bytes).map_err(|_| {
            Error::Message(format!(
                "{} is not valid Mote credentials JSON",
                directory.join(CREDENTIALS_FILE).display()
            ))
        })?;
        credentials.validate()?;
        Ok(Some(credentials))
    }

    /// Load credentials while rejecting a durable re-authentication marker.
    /// Raw `load` remains available for `connect`/`logout` recovery paths.
    pub fn load_checked(directory: &Path) -> Result<Option<Self>> {
        let Some(credentials) = Self::load(directory)? else {
            return Ok(None);
        };
        let protected = ProtectedDir::open(directory).map_err(|error| {
            Error::Message(format!(
                "cannot open node directory {}: {error}",
                directory.display()
            ))
        })?;
        match protected.read(CREDENTIALS_REAUTH_FILE, 4096) {
            Ok(marker) if reauth_marker_matches(&credentials.stored(), &marker) => {
                Err(Error::Message(format!(
                    "the saved Mote connection requires re-authentication; run `mote connect` again (state dir {})",
                    directory.display()
                )))
            }
            Ok(_) => Ok(Some(credentials)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Some(credentials)),
            Err(error) => Err(Error::Message(format!(
                "cannot read {}: {error}",
                directory.join(CREDENTIALS_REAUTH_FILE).display()
            ))),
        }
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        self.validate()?;
        let protected = ProtectedDir::open(directory).map_err(|error| {
            Error::Message(format!(
                "cannot open node directory {}: {error}",
                directory.display()
            ))
        })?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        protected
            .replace(CREDENTIALS_FILE, &bytes)
            .map_err(|error| {
                Error::Message(format!(
                    "cannot write {} (mode 0600): {error}",
                    directory.join(CREDENTIALS_FILE).display()
                ))
            })?;
        let _ = protected.remove(CREDENTIALS_REAUTH_FILE);
        Ok(())
    }

    pub fn clear(directory: &Path) -> Result<()> {
        let _lock = lock_credentials(directory)?;
        let protected = ProtectedDir::open(directory).map_err(|error| {
            Error::Message(format!(
                "cannot open node directory {}: {error}",
                directory.display()
            ))
        })?;
        let path = directory.join(CREDENTIALS_FILE);
        match protected.verify_file(CREDENTIALS_FILE) {
            Ok(()) => match std::fs::remove_file(&path) {
                Ok(()) => {
                    let _ = protected.remove(CREDENTIALS_REAUTH_FILE);
                    Ok(())
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(Error::Message(format!(
                    "cannot remove {}: {error}",
                    path.display()
                ))),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Message(format!(
                "refusing to remove {}: {error}",
                path.display()
            ))),
        }
    }

    fn stored(&self) -> StoredCredential {
        StoredCredential {
            client_id: self.client_id.clone(),
            access_token: self.access_token.clone(),
            refresh_token: self.refresh_token.clone(),
        }
    }

    fn mark_reauth_required(&self, directory: &Path) -> Result<()> {
        let protected = ProtectedDir::open(directory).map_err(|error| {
            Error::Message(format!(
                "cannot open node directory {}: {error}",
                directory.display()
            ))
        })?;
        protected
            .replace(
                CREDENTIALS_REAUTH_FILE,
                &encode_reauth_marker(&self.stored()),
            )
            .map_err(|error| {
                Error::Message(format!(
                    "cannot write {}: {error}",
                    directory.join(CREDENTIALS_REAUTH_FILE).display()
                ))
            })
    }

    pub fn needs_refresh(&self) -> bool {
        self.expires_at <= now_seconds().saturating_add(REFRESH_SKEW_SECONDS)
    }

    pub fn token(&self) -> &str {
        &self.access_token
    }

    pub fn refresh_available(&self) -> bool {
        true
    }

    pub async fn refresh(&mut self, directory: &Path) -> Result<()> {
        // Two Mote processes can refresh at the same time. The refresh token
        // rotates on every use, so the one that loses the race would otherwise
        // persist a dead token. Reload under the lock before refreshing.
        let _lock = lock_credentials(directory)?;
        if let Some(current) = Self::load_checked(directory)?
            && current.access_token != self.access_token
        {
            // Another process rotated the tokens. Adopt its state first: even an
            // expired `current` carries the refresh token that is still valid,
            // while `self.refresh_token` may already be dead (AC-6).
            *self = current;
            if self.expires_at > now_seconds().saturating_add(REFRESH_SKEW_SECONDS) {
                return Ok(());
            }
        }
        let info = connection_info(directory)?;
        let previous = self.clone();
        let client = Client::anonymous(info).map_err(|error| {
            Error::Message(format!(
                "cannot open the local token endpoint: {}",
                friendly_client(&error)
            ))
        })?;
        let tokens = match client
            .token_refresh(&self.client_id, &self.refresh_token)
            .await
        {
            Ok(tokens) => tokens,
            Err(error) => {
                if refresh_may_have_consumed(&error) {
                    let _ = previous.mark_reauth_required(directory);
                }
                return Err(Error::Message(format!(
                    "token refresh failed: {}; run `mote connect` again",
                    friendly_client(&error)
                )));
            }
        };
        if tokens.expires_in <= 0 {
            let _ = previous.mark_reauth_required(directory);
            return Err(Error::Message(
                "OAuth refresh returned no valid lifetime".into(),
            ));
        }
        self.access_token = tokens.access_token;
        self.refresh_token = tokens.refresh_token;
        self.expires_at = now_seconds().saturating_add(tokens.expires_in);
        if !tokens.scope.is_empty() {
            self.scope = tokens.scope;
        }
        self.validate()?;
        if let Err(error) = self.save(directory) {
            let _ = previous.mark_reauth_required(directory);
            return Err(Error::Message(format!(
                "the refreshed Mote credentials could not be saved: {error}; run `mote connect` again"
            )));
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        if self.version != CREDENTIALS_VERSION {
            return Err(Error::Message(format!(
                "unsupported Mote credentials version {}",
                self.version
            )));
        }
        if !is_hex_64(&self.client_id)
            || !is_hex_64(&self.access_token)
            || !is_hex_64(&self.refresh_token)
        {
            return Err(Error::Message(
                "Mote credentials contain an invalid token or client ID".into(),
            ));
        }
        if self.expires_at <= 0 || self.scope.trim().is_empty() {
            return Err(Error::Message(
                "Mote credentials have an invalid expiry or scope".into(),
            ));
        }
        Ok(())
    }
}

pub fn lock_credentials(directory: &Path) -> Result<std::fs::File> {
    let path = directory.join(CREDENTIALS_LOCK);
    harmion_client::open_credential_lock(&path)
        .map_err(|error| Error::Message(format!("cannot lock {}: {error}", path.display())))
}

fn is_hex_64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn friendly_client(error: &ClientError) -> String {
    match error {
        ClientError::OAuth(code) => format!("token endpoint rejected the request ({code})"),
        ClientError::Api(api) if api.status == 400 => "token endpoint rejected the request".into(),
        ClientError::Unreachable => "cannot reach the node token endpoint".into(),
        ClientError::ResponseLost => "the token endpoint response was lost".into(),
        ClientError::ReauthenticationRequired | ClientError::CredentialReplaced => {
            "the saved connection requires re-authentication".into()
        }
        ClientError::Transport => "cannot reach the node token endpoint".into(),
        ClientError::Timeout => "the node token endpoint timed out".into(),
        _ => "token endpoint returned an error".into(),
    }
}

fn refresh_may_have_consumed(error: &ClientError) -> bool {
    match error {
        ClientError::Unreachable | ClientError::InvalidRequest => false,
        ClientError::OAuth(code) => code == "invalid_grant",
        ClientError::Api(api) if api.status == 429 => false,
        ClientError::Api(api)
            if api.status == 503
                && matches!(
                    api.code.as_ref().map(harmion_client::ApiErrorCode::as_str),
                    Some("capacity" | "oauth_capacity")
                ) =>
        {
            false
        }
        ClientError::Api(api) if api.status >= 400 && api.status < 500 => api.status == 400,
        ClientError::Api(api) if api.status >= 500 => true,
        ClientError::Api(_) => false,
        _ => true,
    }
}

pub fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

pub fn connection_info(directory: &Path) -> Result<ConnectionInfo> {
    let protected = ProtectedDir::open(directory).map_err(|error| {
        Error::Message(format!(
            "cannot open node directory {}: {error}",
            directory.display()
        ))
    })?;
    let bytes = protected
        .read("connection.json", 150_000)
        .map_err(|error| {
            Error::Message(format!(
                "cannot read {}: {error}; is this an initialized Harmion node?",
                directory.join("connection.json").display()
            ))
        })?;
    let info: ConnectionInfo = serde_json::from_slice(&bytes).map_err(|_| {
        Error::Message(format!(
            "{} is not a valid Harmion connection file",
            directory.join("connection.json").display()
        ))
    })?;
    harmion_client::validate_connection(&info).map_err(|_| {
        Error::Message(format!(
            "{} contains an invalid connection",
            directory.join("connection.json").display()
        ))
    })?;
    Ok(info)
}

pub fn offer(name: &str) -> Result<ConnectionOffer> {
    let grants = GrantSpec {
        read: Some(FilterSpec::Kinds {
            kinds: vec![
                "attachment".into(),
                "capture".into(),
                "harmion-settings".into(),
            ],
        }),
        write: Some(FilterSpec::Kinds {
            kinds: vec!["capture".into(), "capture-copy".into()],
        }),
        provide_patterns: Vec::new(),
        call_patterns: Vec::new(),
    };
    let offer = ConnectionOffer {
        version: 3,
        name: name.to_owned(),
        client_id: None,
        grants,
        providers: Vec::new(),
        provider_replace: false,
    };
    validate_offer(&offer)
        .map_err(|error| Error::Message(format!("invalid connection offer: {error}")))?;
    Ok(offer)
}

pub fn status_request(connection_id: &str, request_secret: &str) -> ConnectionStatusRequest {
    ConnectionStatusRequest {
        connection_id: connection_id.to_owned(),
        request_secret: request_secret.to_owned(),
    }
}

pub fn complete_request(connection_id: &str, request_secret: &str) -> ConnectionCompleteRequest {
    ConnectionCompleteRequest {
        connection_id: connection_id.to_owned(),
        request_secret: request_secret.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::{protocol::FilterSpec, random_id};
    use std::path::PathBuf;

    fn temp_node() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mote-auth-test-{}",
            harmion_client::protocol::hex(&random_id().unwrap())
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn offer_is_v3_and_allows_reading_photos() {
        let offer = offer("Mote").unwrap();
        let capture = FilterSpec::Kinds {
            kinds: vec!["capture".into(), "capture-copy".into()],
        };
        assert_eq!(offer.version, 3);
        assert_eq!(
            offer.grants.read,
            Some(FilterSpec::Kinds {
                kinds: vec![
                    "attachment".into(),
                    "capture".into(),
                    "harmion-settings".into()
                ]
            })
        );
        assert_eq!(offer.grants.write, Some(capture));
        assert!(offer.grants.provide_patterns.is_empty());
        assert!(offer.grants.call_patterns.is_empty());
        assert!(offer.providers.is_empty());
        assert!(!offer.provider_replace);
        validate_offer(&offer).unwrap();
    }

    #[test]
    fn credentials_round_trip_without_leaking_tokens() {
        let dir = temp_node();
        let credentials = Credentials {
            version: 1,
            client_id: "11".repeat(32),
            access_token: "22".repeat(32),
            refresh_token: "33".repeat(32),
            expires_at: now_seconds() + 600,
            scope: "read:kind:Y2FwdHVyZQ write:kind:Y2FwdHVyZQ".into(),
        };
        credentials.save(&dir).unwrap();
        let debug = format!("{credentials:?}");
        assert!(!debug.contains(&"22".repeat(32)));
        assert!(!debug.contains(&"33".repeat(32)));
        let loaded = Credentials::load(&dir).unwrap().unwrap();
        assert_eq!(loaded.client_id, credentials.client_id);
        assert_eq!(loaded.access_token, credentials.access_token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(dir.join(CREDENTIALS_FILE))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        Credentials::clear(&dir).unwrap();
        assert!(Credentials::load(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
