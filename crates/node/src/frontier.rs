//! Committed acceptance-log frontier observation for trusted App API clients.
//!
//! A frontier is an opaque 72-byte value:
//! `node_id (32) || log_epoch (32) || accepted_high (u64 big-endian)`.
//! It never carries Content, attributes, kinds, update IDs or cursor numbers.
use crate::{
    Error,
    access::{Credential, authenticate_with_expiry},
    storage::{Store, Transaction},
};
use harmion_protocol::AppId;
pub use harmion_protocol::frontier::{
    DEFAULT_TIMEOUT_MS, Frontier, MAX_TIMEOUT_MS, MAX_WAITERS, MAX_WAITERS_PER_APP, TOKEN_BYTES,
    TOKEN_HEX_BYTES,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Accepted,
    Pending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub app: AppId,
    /// Effective credential expiry in UTC microseconds.
    pub expires_at: i64,
    pub status: Status,
}

/// Sample the local committed frontier. Requires an authenticated app with at
/// least one Read grant. All values come from one transaction.
pub fn current(
    store: &mut impl Store,
    credential: &Credential,
    now: i64,
) -> Result<Frontier, Error> {
    store.transaction(|tx| current_in_tx(tx, credential, now))
}

pub fn current_in_tx(
    tx: &mut dyn Transaction,
    credential: &Credential,
    now: i64,
) -> Result<Frontier, Error> {
    let (principal, _) = authenticate_with_expiry(tx, credential, now)?;
    require_read(&principal.app.grants)?;
    let identity = tx.identity();
    Ok(Frontier::new(
        identity.node,
        identity.epoch,
        tx.accepted_high()?,
    ))
}

/// Reauthenticate, reauthorize Read, validate the frontier and test whether the
/// local committed state has accepted it. Callers must invoke this again after
/// every wake and before sending either response.
pub fn evaluate(
    store: &mut impl Store,
    credential: &Credential,
    now: i64,
    frontier: &Frontier,
) -> Result<Evaluation, Error> {
    store.transaction(|tx| evaluate_in_tx(tx, credential, now, frontier))
}

pub fn evaluate_in_tx(
    tx: &mut dyn Transaction,
    credential: &Credential,
    now: i64,
    frontier: &Frontier,
) -> Result<Evaluation, Error> {
    let (principal, expires_at) = authenticate_with_expiry(tx, credential, now)?;
    require_read(&principal.app.grants)?;
    let status = if frontier.high == 0 {
        Status::Accepted
    } else if frontier.node == tx.identity().node {
        if frontier.epoch != tx.identity().epoch {
            return Err(Error::FrontierEpochMismatch);
        }
        if tx.accepted_high()? >= frontier.high {
            Status::Accepted
        } else {
            Status::Pending
        }
    } else {
        let peer = tx.peer(frontier.node)?.ok_or(Error::NotFound)?;
        if peer.retired {
            return Err(Error::NotFound);
        }
        if tx.cursor(frontier.node, frontier.epoch)? >= frontier.high {
            Status::Accepted
        } else {
            Status::Pending
        }
    };
    Ok(Evaluation {
        app: principal.app.id,
        expires_at,
        status,
    })
}

fn require_read(grants: &crate::access::Grants) -> Result<(), Error> {
    if grants.read.is_none() {
        return Err(Error::Forbidden);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_protocol::{LogEpoch, domain::NodeId};

    #[test]
    fn frontier_wire_format_is_exact_big_endian_lowercase_hex() {
        let frontier = Frontier::new(
            NodeId([0xab; 32]),
            LogEpoch([0xcd; 32]),
            0x0102_0304_0506_0708,
        );
        let text = frontier.encode_hex();
        assert_eq!(text.len(), TOKEN_HEX_BYTES);
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(text.ends_with("0102030405060708"));
        assert_eq!(Frontier::parse_hex(&text).unwrap(), frontier);

        for bad in [
            String::new(),
            text[..143].to_owned(),
            format!("{text}0"),
            text.to_uppercase(),
            text.replacen('a', "g", 1),
        ] {
            assert!(matches!(
                Frontier::parse_hex(&bad),
                Err(harmion_protocol::CodecError::InvalidHex)
            ));
        }
    }

    #[test]
    fn zero_high_is_accepted_without_peer_lookup() {
        let frontier = Frontier::new(NodeId([9; 32]), LogEpoch([8; 32]), 0);
        let decoded = Frontier::parse_hex(&frontier.encode_hex()).unwrap();
        assert_eq!(decoded, frontier);
    }

    #[test]
    fn constants_match_the_contract() {
        assert_eq!(TOKEN_BYTES, 72);
        assert_eq!(TOKEN_HEX_BYTES, 144);
        assert_eq!(DEFAULT_TIMEOUT_MS, 10_000);
        assert_eq!(MAX_TIMEOUT_MS, 30_000);
        assert_eq!(MAX_WAITERS, 64);
        assert_eq!(MAX_WAITERS_PER_APP, 8);
    }
}
