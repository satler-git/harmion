use crate::{Error, storage::Transaction};
use harmion_domain::{Content, ContentSnapshot};
use harmion_protocol::interpreter::{
    MAX_KIND_BYTES, contains_unsafe_text, patterns_match, validate_patterns,
};
use harmion_protocol::{AppId, FilterSpec, GrantSpec};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Kinds(BTreeSet<String>),
}
impl Filter {
    pub fn matches(&self, content: &Content) -> bool {
        match self {
            Self::All => true,
            Self::Kinds(kinds) => !kinds.is_disjoint(&content.kinds),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Grants {
    pub read: Option<Filter>,
    pub write: Option<Filter>,
    /// Namespace patterns this app may register and provide.
    pub provide_patterns: Vec<String>,
    /// Namespace patterns of Interpreter providers this app may call.
    pub call_patterns: Vec<String>,
}
impl Grants {
    pub fn administrator() -> Self {
        Self {
            read: Some(Filter::All),
            write: Some(Filter::All),
            provide_patterns: vec!["*".to_owned()],
            call_patterns: vec!["*".to_owned()],
        }
    }
    pub fn is_administrator(&self) -> bool {
        // Full read/write plus full provide/call namespace grant. This is a
        // legacy Content-visibility predicate only: it is not a management
        // privilege and does not identify a retired bootstrap admin row
        // (contract §2.2). Management operations are owner-only, and migrated
        // bootstrap admin rows are revoked by the v26 migration itself.
        self.read == Some(Filter::All)
            && self.write == Some(Filter::All)
            && self.provide_patterns.iter().any(|pattern| pattern == "*")
            && self.call_patterns.iter().any(|pattern| pattern == "*")
    }
    pub fn can_read(&self, content: &Content) -> bool {
        self.read.as_ref().is_some_and(|f| f.matches(content))
    }
    pub(crate) fn can_read_snapshot(&self, snapshot: &ContentSnapshot) -> bool {
        snapshot
            .visible_content()
            .is_some_and(|content| self.can_read(content))
    }
    pub fn can_write(&self, content: &Content) -> bool {
        self.write.as_ref().is_some_and(|f| f.matches(content))
    }
    /// May this app call an Interpreter with this name?
    pub fn can_call_name(&self, name: &str) -> bool {
        patterns_match(&self.call_patterns, name)
    }
    /// May this app register/provide an Interpreter with this name?
    pub fn can_provide_name(&self, name: &str) -> bool {
        patterns_match(&self.provide_patterns, name)
    }
    /// Are the manifest's declared `reads` a subset of this app's Read<Filter>?
    pub fn reads_within_read(&self, reads: &[String]) -> bool {
        if reads.is_empty() {
            return true;
        }
        match &self.read {
            None => false,
            Some(Filter::All) => true,
            Some(Filter::Kinds(kinds)) => {
                reads.iter().all(|kind| kind != "*" && kinds.contains(kind))
            }
        }
    }
}

impl From<GrantSpec> for Grants {
    fn from(spec: GrantSpec) -> Self {
        let filter = |value| match value {
            FilterSpec::All => Filter::All,
            FilterSpec::Kinds { kinds } => Filter::Kinds(kinds.into_iter().collect()),
        };
        Self {
            read: spec.read.map(filter),
            write: spec.write.map(filter),
            provide_patterns: spec.provide_patterns,
            call_patterns: spec.call_patterns,
        }
    }
}

impl From<Grants> for GrantSpec {
    fn from(grants: Grants) -> Self {
        let filter = |value| match value {
            Filter::All => FilterSpec::All,
            Filter::Kinds(kinds) => FilterSpec::Kinds {
                kinds: kinds.into_iter().collect(),
            },
        };
        Self {
            read: grants.read.map(filter),
            write: grants.write.map(filter),
            provide_patterns: grants.provide_patterns,
            call_patterns: grants.call_patterns,
        }
    }
}

/// High-entropy bearer secret supplied only by an authenticated transport.
/// Redacted Debug prevents accidental inclusion in diagnostic messages.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential([u8; 32]);

/// Who is making the request: an app credential authenticated by the App API,
/// or the owner acting through the OS/SSH-authenticated management channel.
/// The owner variant is never constructed from request data.
#[derive(Clone)]
pub enum Actor {
    App(Credential),
    Owner,
}

impl From<&Credential> for Actor {
    fn from(credential: &Credential) -> Self {
        Self::App(credential.clone())
    }
}

impl From<Credential> for Actor {
    fn from(credential: Credential) -> Self {
        Self::App(credential)
    }
}

/// The internal id recorded for management-plane requests. Owner receipts and
/// tokens are keyed here; no app row uses this id.
pub const OWNER_APP_ID: AppId = AppId([0; 32]);
impl Credential {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    pub fn expose_bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub fn verifier(&self) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"harmion:app-credential:v1\0")
            .chain_update(self.0)
            .finalize()
            .into()
    }
}
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: AppId,
    pub verifier: [u8; 32],
    pub expires_at: i64,
    pub revoked: bool,
    pub grants: Grants,
}

/// Constructed only by authentication inside the same transaction as the use case.
pub(crate) struct Principal {
    pub app: App,
    /// True only for the owner management channel.
    pub owner: bool,
}

fn owner_principal() -> Principal {
    Principal {
        app: App {
            id: OWNER_APP_ID,
            verifier: [0; 32],
            expires_at: i64::MAX,
            revoked: false,
            grants: Grants::administrator(),
        },
        owner: true,
    }
}

pub(crate) fn authenticate(
    tx: &mut dyn Transaction,
    actor: impl Into<Actor>,
    now: i64,
) -> Result<Principal, Error> {
    authenticate_with_expiry(tx, actor, now).map(|(principal, _)| principal)
}

/// Authenticate and report when the presented credential itself expires.
/// Application credentials use the app's deadline; OAuth access tokens also
/// end at their own (shorter) deadline.
pub(crate) fn authenticate_with_expiry(
    tx: &mut dyn Transaction,
    actor: impl Into<Actor>,
    now: i64,
) -> Result<(Principal, i64), Error> {
    let credential = match actor.into() {
        Actor::Owner => {
            // Owner-scoped receipts and sessions reference `apps(app_id)`;
            // keep a revoked placeholder row for the reserved owner id. Its
            // verifier is all zeroes and it can never authenticate as an app.
            if tx.app_by_id(OWNER_APP_ID)?.is_none() {
                tx.insert_app(&App {
                    id: OWNER_APP_ID,
                    verifier: [0; 32],
                    expires_at: i64::MAX,
                    revoked: true,
                    grants: Grants::administrator(),
                })?;
            }
            return Ok((owner_principal(), i64::MAX));
        }
        Actor::App(credential) => credential,
    };
    let verifier = credential.verifier();
    let (app, expires_at) = match tx.app_by_verifier(verifier)? {
        Some(app) => {
            let expires_at = app.expires_at;
            (app, expires_at)
        }
        None => {
            let access = tx
                .oauth_access(verifier)?
                .filter(|access| access.expires_at > now)
                .ok_or(Error::Unauthenticated)?;
            let app = tx.app_by_id(access.app)?.ok_or(Error::Unauthenticated)?;
            let expires_at = access.expires_at.min(app.expires_at);
            (app, expires_at)
        }
    };
    if app.revoked || now >= app.expires_at {
        return Err(Error::Unauthenticated);
    }
    Ok((Principal { app, owner: false }, expires_at))
}

pub fn permissions(
    store: &mut impl crate::storage::Store,
    credential: impl Into<Actor>,
    now: i64,
) -> Result<Grants, Error> {
    store.transaction(|tx| Ok(authenticate(tx, credential, now)?.app.grants))
}

/// Validate grant values constructed outside a typed OAuth scope.
pub fn validate_grants(grants: &Grants) -> Result<(), Error> {
    let spec = GrantSpec::from(grants.clone());
    // Large persisted read/write kind sets are supported (they are stored in
    // the `app_kinds` table instead of bound per query), so only the kinds
    // themselves are validated here, without the wire-level `MAX_READS` cap.
    for filter in [&spec.read, &spec.write] {
        if let Some(FilterSpec::Kinds { kinds }) = filter
            && kinds.iter().any(|kind| {
                kind.is_empty() || kind.len() > MAX_KIND_BYTES || contains_unsafe_text(kind)
            })
        {
            return Err(Error::InvalidRequest);
        }
    }
    validate_patterns(&spec.provide_patterns).map_err(|_| Error::InvalidRequest)?;
    validate_patterns(&spec.call_patterns).map_err(|_| Error::InvalidRequest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn administrator_is_full_read_write_and_full_patterns() {
        assert!(Grants::administrator().is_administrator());
        assert!(
            !Grants {
                provide_patterns: vec!["wiki/*".to_owned()],
                ..Grants::administrator()
            }
            .is_administrator()
        );
        assert!(
            !Grants {
                call_patterns: vec!["wiki/*".to_owned()],
                ..Grants::administrator()
            }
            .is_administrator()
        );
        assert!(
            !Grants {
                read: Some(Filter::Kinds(["wiki".into()].into())),
                ..Grants::administrator()
            }
            .is_administrator()
        );
        assert!(
            !Grants {
                write: None,
                ..Grants::administrator()
            }
            .is_administrator()
        );
        assert!(!Grants::default().is_administrator());
    }

    #[test]
    fn pattern_grants_are_symmetric_and_empty_means_denied() {
        let grants = Grants {
            provide_patterns: vec!["wiki/*".into(), "ledger/balance".into()],
            call_patterns: vec!["*".into()],
            ..Grants::default()
        };
        assert!(grants.can_provide_name("wiki/2hop"));
        assert!(grants.can_provide_name("ledger/balance"));
        assert!(!grants.can_provide_name("ledger/other"));
        assert!(grants.can_call_name("anything/valid"));
        assert!(!Grants::default().can_provide_name("wiki/2hop"));
        assert!(!Grants::default().can_call_name("wiki/2hop"));
    }

    #[test]
    fn reads_must_be_covered_by_the_current_read_filter() {
        let all = Grants {
            read: Some(Filter::All),
            ..Grants::default()
        };
        assert!(all.reads_within_read(&["wiki".into(), "mote".into()]));
        assert!(all.reads_within_read(&["*".into()]));
        assert!(all.reads_within_read(&[]));
        assert!(!Grants::default().reads_within_read(&["wiki".into()]));
        assert!(Grants::default().reads_within_read(&[]));
        let kinds = Grants {
            read: Some(Filter::Kinds(["wiki".into()].into())),
            ..Grants::default()
        };
        assert!(kinds.reads_within_read(&["wiki".into()]));
        assert!(!kinds.reads_within_read(&["mote".into()]));
        assert!(!kinds.reads_within_read(&["*".into()]));
    }

    #[test]
    fn validate_grants_enforces_the_pattern_grammar() {
        assert!(validate_grants(&Grants::administrator()).is_ok());
        let named = Grants {
            provide_patterns: vec!["ledger/balance".into()],
            ..Grants::default()
        };
        assert!(validate_grants(&named).is_ok());
        let invalid = Grants {
            provide_patterns: vec!["bad*".into()],
            ..Grants::default()
        };
        assert!(matches!(
            validate_grants(&invalid),
            Err(Error::InvalidRequest)
        ));
        let duplicate = Grants {
            call_patterns: vec!["wiki/*".into(), "wiki/*".into()],
            ..Grants::default()
        };
        assert!(matches!(
            validate_grants(&duplicate),
            Err(Error::InvalidRequest)
        ));
        let too_many = Grants {
            call_patterns: (0..65).map(|i| format!("ns{i}/name")).collect(),
            ..Grants::default()
        };
        assert!(matches!(
            validate_grants(&too_many),
            Err(Error::InvalidRequest)
        ));
    }
}
