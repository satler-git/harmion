//! Self-describing edit tokens.
//!
//! A v2 token carries the fixed basis and is sealed with a key held in the
//! node's database. The node therefore stores no per-read token row while the
//! client still hands back an opaque value. Legacy 32-byte tokens keep using
//! the `edit_tokens` table during the retention window.

use crate::{
    Error,
    application::{TokenFormat, TokenPurpose},
};
use harmion_domain::{ContentId, UpdateId};
use harmion_protocol::EditToken;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const VERSION: u8 = 2;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const HEADER_BYTES: usize = 32 + 1 + 1 + 8;
pub(crate) const MAX_BASIS: usize = 125;
/// Tokens older than the retention window are rejected like reclaimed rows.
const MAX_AGE_MICROS: i64 = 30 * 24 * 60 * 60 * 1_000_000;
/// Reject a clock that is clearly ahead rather than accepting an unexpiring token.
const MAX_SKEW_MICROS: i64 = 60 * 60 * 1_000_000;

pub(crate) fn purpose_byte(purpose: TokenPurpose) -> u8 {
    match purpose {
        TokenPurpose::Edit => 0,
        TokenPurpose::Resolve => 1,
        TokenPurpose::Manage => 2,
    }
}

fn purpose_from_byte(byte: u8) -> Result<TokenPurpose, Error> {
    match byte {
        0 => Ok(TokenPurpose::Edit),
        1 => Ok(TokenPurpose::Resolve),
        2 => Ok(TokenPurpose::Manage),
        _ => Err(Error::InvalidToken),
    }
}

fn cipher(key: &[u8; 32]) -> Result<LessSafeKey, Error> {
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key)
        .map_err(|_| Error::Storage("invalid edit token key".into()))?;
    Ok(LessSafeKey::new(unbound))
}

fn seal(
    key: &[u8; 32],
    content: ContentId,
    purpose: TokenPurpose,
    basis: &BTreeSet<UpdateId>,
    issued_at: i64,
    nonce: [u8; NONCE_BYTES],
) -> Result<EditToken, Error> {
    if basis.len() > MAX_BASIS {
        return Err(Error::InvalidRequest);
    }
    let mut plain = Vec::with_capacity(HEADER_BYTES + basis.len() * 32);
    plain.extend(content.0);
    plain.push(purpose_byte(purpose));
    plain.push(basis.len() as u8);
    for update in basis {
        plain.extend(update.0);
    }
    plain.extend(issued_at.to_be_bytes());
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut plain,
        )
        .map_err(|_| Error::Storage("edit token seal failed".into()))?;
    let mut token = Vec::with_capacity(1 + NONCE_BYTES + plain.len());
    token.push(VERSION);
    token.extend(nonce);
    token.extend(plain);
    Ok(EditToken(token))
}

/// Seals a token. The caller supplies the random nonce so `Host` remains the
/// single entropy source.
pub(crate) fn mint(
    key: &[u8; 32],
    content: ContentId,
    purpose: TokenPurpose,
    basis: &BTreeSet<UpdateId>,
    issued_at: i64,
    entropy: [u8; 32],
) -> Result<EditToken, Error> {
    // Derive the nonce from the whole entropy value so a host that exposes
    // structure in a prefix cannot reuse a nonce under one key.
    let nonce: [u8; NONCE_BYTES] = Sha256::digest(entropy)[..NONCE_BYTES]
        .try_into()
        .expect("12-byte nonce");
    seal(key, content, purpose, basis, issued_at, nonce)
}

/// Opens a v2 token. `None` means the value is not a v2 token (legacy 32-byte).
pub(crate) fn open(
    key: &[u8; 32],
    token: &EditToken,
    now: i64,
) -> Result<Option<(ContentId, TokenPurpose, BTreeSet<UpdateId>)>, Error> {
    let bytes = token.as_bytes();
    if bytes.len() == 32 {
        return Ok(None);
    }
    if bytes.len() < 1 + NONCE_BYTES + HEADER_BYTES + TAG_BYTES || bytes[0] != VERSION {
        return Err(Error::InvalidToken);
    }
    let mut nonce = [0u8; NONCE_BYTES];
    nonce.copy_from_slice(&bytes[1..1 + NONCE_BYTES]);
    let mut sealed = bytes[1 + NONCE_BYTES..].to_vec();
    let plain = cipher(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut sealed,
        )
        .map_err(|_| Error::InvalidToken)?;
    if plain.len() < HEADER_BYTES {
        return Err(Error::InvalidToken);
    }
    let content = ContentId(plain[..32].try_into().map_err(|_| Error::InvalidToken)?);
    let purpose = purpose_from_byte(plain[32])?;
    let count = plain[33] as usize;
    if count > MAX_BASIS || plain.len() != HEADER_BYTES + count * 32 {
        return Err(Error::InvalidToken);
    }
    let mut basis = BTreeSet::new();
    for index in 0..count {
        let start = 34 + index * 32;
        basis.insert(UpdateId(
            plain[start..start + 32]
                .try_into()
                .map_err(|_| Error::InvalidToken)?,
        ));
    }
    let issued_at = i64::from_be_bytes(
        plain[HEADER_BYTES + count * 32 - 8..]
            .try_into()
            .map_err(|_| Error::InvalidToken)?,
    );
    if issued_at > now.saturating_add(MAX_SKEW_MICROS)
        || now.saturating_sub(issued_at) > MAX_AGE_MICROS
    {
        return Err(Error::TokenExpired);
    }
    Ok(Some((content, purpose, basis)))
}

/// Wire length in bytes of a token for this format and basis size, mirroring
/// `mint` (including the V1 fallback for an oversized basis).
pub(crate) fn token_bytes(format: TokenFormat, basis_len: usize) -> usize {
    match format {
        TokenFormat::V1 => 32,
        TokenFormat::V2 if basis_len <= MAX_BASIS => 71 + 32 * basis_len,
        TokenFormat::V2 => 32,
    }
}
