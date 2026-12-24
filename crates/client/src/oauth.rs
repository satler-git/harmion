//! Local token endpoint client. Uses the node's App API Unix socket; the
//! authorization code or refresh token is the proof. Token values never enter
//! diagnostics.

use crate::{Client, Error, protocol};
use protocol::connect::{TokenRequest, TokenResponse};
use std::fmt;

/// Rotated token pair returned by the local token endpoint.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub scope: String,
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("expires_in", &self.expires_in)
            .field("scope", &self.scope)
            .finish()
    }
}

impl Client {
    async fn token_request(&self, request: &TokenRequest) -> Result<OAuthTokens, Error> {
        let body = serde_json::to_vec(request).map_err(|_| Error::InvalidRequest)?;
        let value = match self.call("oauth-token", &body).await {
            Ok(value) => value,
            Err(Error::Api(api))
                if api.code.as_ref().map(|code| code.as_str()) == Some("invalid_grant") =>
            {
                return Err(Error::OAuth("invalid_grant".into()));
            }
            Err(error) => return Err(error),
        };
        let response: TokenResponse =
            serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        Ok(OAuthTokens {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_in: response.expires_in,
            scope: response.scope,
        })
    }

    /// Exchange a single-use connection code for access and refresh tokens.
    pub async fn token_exchange(&self, client_id: &str, code: &str) -> Result<OAuthTokens, Error> {
        validate_hex32(client_id)?;
        validate_hex32(code)?;
        self.token_request(&TokenRequest::AuthorizationCode {
            client_id: client_id.to_owned(),
            code: code.to_owned(),
        })
        .await
    }

    /// Refresh with rotation and theft detection. `Error::OAuth("invalid_grant")`
    /// means the family was consumed, expired, or revoked and the app must
    /// connect again.
    pub async fn token_refresh(
        &self,
        client_id: &str,
        refresh_token: &str,
    ) -> Result<OAuthTokens, Error> {
        validate_hex32(client_id)?;
        validate_hex32(refresh_token)?;
        self.token_request(&TokenRequest::RefreshToken {
            client_id: client_id.to_owned(),
            refresh_token: refresh_token.to_owned(),
        })
        .await
    }
}

fn validate_hex32(value: &str) -> Result<(), Error> {
    protocol::unhex::<32>(value)
        .map(|_| ())
        .map_err(|_| Error::InvalidRequest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_validation_rejects_bad_client_and_token_ids() {
        assert!(validate_hex32("zz").is_err());
        assert!(validate_hex32(&"00".repeat(32)).is_ok());
    }
}
