//! Node-local connection code and token lifecycle. The transport lives in the host (HTTP over UDS).

use crate::{
    Error,
    access::{App, Credential, Filter, Grants},
    application::Host,
    storage::{Store, Transaction},
};
use harmion_protocol::AppId;
use sha2::{Digest, Sha256};

const SECOND: i64 = 1_000_000;
const CODE_TTL: i64 = 60 * SECOND;
pub const ACCESS_TTL_SECONDS: i64 = 10 * 60;
const FAMILY_TTL: i64 = 30 * 24 * 60 * 60 * SECOND;
/// A client can lose a refresh response (timeout, suspend, node restart) and
/// retry with the token it still has. The retry must not look like theft, so a
/// token consumed this recently may be replayed once more for the same family.
/// The window is shorter than the access-token lifetime and only covers the
/// rotation the client just missed.
pub const REFRESH_REPLAY_GRACE: i64 = 120 * SECOND;

#[derive(Clone, PartialEq, Eq)]
pub struct Client {
    pub id: AppId,
    pub name: String,
    pub redirect: String,
}

pub struct Code {
    pub client: AppId,
    pub redirect: String,
    pub challenge: [u8; 32],
    pub generation: u64,
    pub expires_at: i64,
    pub family: Option<[u8; 32]>,
}

pub struct Access {
    pub app: AppId,
    pub expires_at: i64,
}

pub struct Refresh {
    pub family: [u8; 32],
    pub app: AppId,
    pub expires_at: i64,
    pub used: bool,
    /// When the token was consumed, in UTC microseconds; 0 if it never was.
    pub used_at: i64,
}

pub struct Tokens {
    pub access: Credential,
    pub refresh: [u8; 32],
    pub expires_in: i64,
    pub grants: Grants,
}

/// Persisted state belongs to the issuing node and is excluded from replication.
pub trait Storage {
    fn oauth_client(&mut self, id: AppId) -> Result<Option<Client>, Error>;
    fn put_oauth_client(&mut self, client: &Client) -> Result<(), Error>;
    fn oauth_code(&mut self, digest: [u8; 32]) -> Result<Option<Code>, Error>;
    fn put_oauth_code(&mut self, digest: [u8; 32], code: &Code) -> Result<(), Error>;
    fn consume_oauth_code(&mut self, digest: [u8; 32], family: [u8; 32]) -> Result<(), Error>;
    fn oauth_access(&mut self, verifier: [u8; 32]) -> Result<Option<Access>, Error>;
    fn put_oauth_access(
        &mut self,
        verifier: [u8; 32],
        family: [u8; 32],
        expires_at: i64,
    ) -> Result<(), Error>;
    fn oauth_refresh(&mut self, digest: [u8; 32]) -> Result<Option<Refresh>, Error>;
    fn put_oauth_refresh(&mut self, digest: [u8; 32], family: [u8; 32]) -> Result<(), Error>;
    fn consume_oauth_refresh(&mut self, digest: [u8; 32], now: i64) -> Result<(), Error>;
    fn put_oauth_family(
        &mut self,
        family: [u8; 32],
        app: AppId,
        expires_at: i64,
    ) -> Result<(), Error>;
    /// Whether the app still has an OAuth family. A completed connection that
    /// lost its family is stale: the app remains registered, but no token for it
    /// can refresh.
    fn oauth_app_has_family(&mut self, app: AppId, now: i64) -> Result<bool, Error>;
    fn revoke_oauth_family(&mut self, family: [u8; 32]) -> Result<(), Error>;
    fn revoke_oauth_app(&mut self, app: AppId) -> Result<(), Error>;
    fn prune_oauth(&mut self, now: i64) -> Result<(), Error>;
}

pub(crate) fn register_client_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    name: String,
) -> Result<Client, Error> {
    if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(Error::InvalidRequest);
    }
    let client = Client {
        id: AppId(host.random_bytes()?),
        name,
        // Integrated connections do not use a browser redirect.
        redirect: String::new(),
    };
    // A registered public client has no direct bearer credential.
    tx.insert_app(&App {
        id: client.id,
        verifier: host.random_bytes()?,
        expires_at: i64::MAX,
        revoked: false,
        grants: Grants::default(),
    })?;
    tx.put_oauth_client(&client)?;
    Ok(client)
}

pub fn refresh(
    store: &mut impl Store,
    host: &mut impl Host,
    client: AppId,
    refresh: [u8; 32],
) -> Result<Tokens, Error> {
    let result = store.transaction(|tx| {
        let now = host.now_micros();
        let digest = digest(b"refresh", refresh);
        let token = tx.oauth_refresh(digest)?.ok_or(Error::OAuthInvalidGrant)?;
        if token.app != client || token.expires_at <= now {
            return Err(Error::OAuthInvalidGrant);
        }
        let app = active_app(tx, client, now)?;
        if token.used {
            // The refresh token rotates on every use. Presenting a consumed
            // token again is normally reuse and revokes the family, but a
            // client that lost the response keeps the old token and retries:
            // treat a second presentation inside the grace window as that
            // retry and issue a fresh pair for the same family.
            let replayed =
                token.used_at > 0 && now.saturating_sub(token.used_at) <= REFRESH_REPLAY_GRACE;
            if !replayed {
                tx.revoke_oauth_family(token.family)?;
                return Ok(None);
            }
        } else {
            tx.consume_oauth_refresh(digest, now)?;
        }
        tx.prune_oauth(now)?;
        Ok(Some(issue_tokens(
            tx,
            host,
            token.family,
            now,
            token.expires_at.min(app.expires_at),
            app.grants,
        )?))
    })?;
    result.ok_or(Error::OAuthInvalidGrant)
}

fn issue_tokens(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    family: [u8; 32],
    now: i64,
    expires: i64,
    grants: Grants,
) -> Result<Tokens, Error> {
    let access = Credential::from_bytes(host.random_bytes()?);
    let refresh = host.random_bytes()?;
    let expires_at = now.saturating_add(ACCESS_TTL_SECONDS * SECOND).min(expires);
    tx.put_oauth_access(access.verifier(), family, expires_at)?;
    tx.put_oauth_refresh(digest(b"refresh", refresh), family)?;
    Ok(Tokens {
        access,
        refresh,
        expires_in: expires_at.saturating_sub(now) / SECOND,
        grants,
    })
}

fn digest(domain: &[u8], secret: [u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"harmion:oauth:v1\0")
        .chain_update(domain)
        .chain_update(secret)
        .finalize()
        .into()
}

fn active_app(tx: &mut dyn Transaction, id: AppId, now: i64) -> Result<App, Error> {
    tx.app_by_id(id)?
        .filter(|app| !app.revoked && app.expires_at > now)
        .ok_or(Error::OAuthInvalidGrant)
}

pub(crate) fn restrict_grant_update(previous: &Grants, new: &Grants) -> Result<(), Error> {
    let subset = |old: &Option<Filter>, new: &Option<Filter>| match (old, new) {
        (_, None) | (Some(Filter::All), _) => true,
        (Some(Filter::Kinds(old)), Some(Filter::Kinds(new))) => new.is_subset(old),
        _ => false,
    };
    let provide_ok = harmion_protocol::interpreter::patterns_is_subset(
        &new.provide_patterns,
        &previous.provide_patterns,
    );
    let call_ok = harmion_protocol::interpreter::patterns_is_subset(
        &new.call_patterns,
        &previous.call_patterns,
    );
    if !provide_ok
        || !call_ok
        || !subset(&previous.read, &new.read)
        || !subset(&previous.write, &new.write)
    {
        return Err(Error::Forbidden);
    }
    Ok(())
}

/// Issue a single-use authorization code for an owner-approved connection.
/// The one-time request secret proved the requesting app, and the code is
/// bound to that client id.
pub(crate) fn issue_connection_code_in_tx(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    app_id: AppId,
) -> Result<[u8; 32], Error> {
    let now = host.now_micros();
    let app = active_app(tx, app_id, now)?;
    let code = host.random_bytes()?;
    let generation = tx.grant_generation(app.id)?;
    tx.put_oauth_code(
        digest(b"code", code),
        &Code {
            client: app.id,
            redirect: String::new(),
            challenge: [0; 32],
            generation,
            expires_at: now.saturating_add(CODE_TTL),
            family: None,
        },
    )?;
    Ok(code)
}

/// Exchange a single-use connection code. Replaying a consumed code revokes
/// the family it created, the same way OAuth authorization codes behave.
pub fn exchange_connection_code(
    store: &mut impl Store,
    host: &mut impl Host,
    client: AppId,
    code: [u8; 32],
) -> Result<Tokens, Error> {
    let result = store.transaction(|tx| {
        let now = host.now_micros();
        let digest = digest(b"code", code);
        let stored = tx.oauth_code(digest)?.ok_or(Error::OAuthInvalidGrant)?;
        if stored.client != client
            || stored.expires_at <= now
            || stored.generation != tx.grant_generation(client)?
        {
            return Err(Error::OAuthInvalidGrant);
        }
        let app = active_app(tx, client, now)?;
        if let Some(family) = stored.family {
            tx.revoke_oauth_family(family)?;
            return Ok(None);
        }
        let family = host.random_bytes()?;
        let expires = now.saturating_add(FAMILY_TTL).min(app.expires_at);
        tx.prune_oauth(now)?;
        tx.put_oauth_family(family, client, expires)?;
        tx.consume_oauth_code(digest, family)?;
        Ok(Some(issue_tokens(
            tx, host, family, now, expires, app.grants,
        )?))
    })?;
    result.ok_or(Error::OAuthInvalidGrant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_updates_cannot_broaden_namespace_patterns() {
        let named = Grants {
            provide_patterns: vec!["a/b".into()],
            ..Grants::default()
        };
        let all = Grants {
            provide_patterns: vec!["*".into()],
            ..Grants::default()
        };
        assert!(restrict_grant_update(&named, &all).is_err());
        assert!(restrict_grant_update(&named, &named).is_ok());
        assert!(restrict_grant_update(&all, &named).is_ok());
        let namespace = Grants {
            provide_patterns: vec!["a/*".into()],
            ..Grants::default()
        };
        assert!(restrict_grant_update(&named, &namespace).is_err());
        assert!(restrict_grant_update(&all, &namespace).is_ok());
        assert!(
            restrict_grant_update(
                &named,
                &Grants {
                    provide_patterns: Vec::new(),
                    ..Grants::default()
                }
            )
            .is_ok()
        );
        let call_all = Grants {
            call_patterns: vec!["*".into()],
            ..Grants::default()
        };
        let call_narrow = Grants {
            call_patterns: vec!["wiki/*".into()],
            ..Grants::default()
        };
        assert!(restrict_grant_update(&call_narrow, &call_all).is_err());
        assert!(restrict_grant_update(&call_all, &call_narrow).is_ok());
        assert!(restrict_grant_update(&Grants::default(), &call_all).is_err());
    }
}
