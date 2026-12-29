//! Transport-agnostic signed-HTTPS peer v2 entry for a Worker/DO host.
//!
//! The host supplies the already-read request, a wall-clock reading that its
//! runtime advances monotonically, randomness, and the durable KV boundary. The
//! same node-store and challenge-store semantics as native apply; this module
//! performs no network I/O and does not implement TLS or routing policy.

use harmion_node::{
    Error as NodeError,
    https_peer::{self, ChallengeStore, Config, ConsumedExchange, ExchangeOutcome, request_class},
    membership::{self, PeerKey},
    membership_state::{self, MembershipSigner},
    storage::{Identity, Store},
};
use harmion_protocol::{
    PeerCommand, encode_peer_response,
    https_peer::{
        Body, CHALLENGE_PATH, EXCHANGE_PATH, ErrorCode, Frame, MAX_FRAME_BYTES, PayloadClass,
        ResponseContext, ResponseResult,
    },
};

pub const CONTENT_TYPE: &str = "application/vnd.harmion.https-peer-v2";

#[derive(Clone, Copy)]
enum ActiveMember {
    Active,
    Denied,
    Unavailable,
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub host: Option<&'a str>,
    /// Whether an Origin header was present. Native clients never send one.
    pub has_origin: bool,
    pub body: &'a [u8],
}

/// Authenticated host context. The wall clock must be advanced by the host's
/// monotonic source; this module never reads a clock or entropy itself.
pub struct HostContext<'a> {
    pub signer: &'a MembershipSigner,
    pub config: &'a Config,
    pub local: Identity,
    pub now: i64,
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// True when the exchange carried a data-class command, so the host can
    /// distinguish data receipt from membership-only control traffic.
    pub data: bool,
    /// True when the node handler ran a mutating command and succeeded, so the
    /// host must flush the node transaction before releasing the ACK.
    pub wrote: bool,
}

impl Response {
    fn empty(status: u16) -> Self {
        Self {
            status,
            body: Vec::new(),
            data: false,
            wrote: false,
        }
    }
    fn frame(outcome: &harmion_node::https_peer::PeerV2Response, data: bool, wrote: bool) -> Self {
        match outcome.encode() {
            Ok(body) => Self {
                status: outcome.http_status(),
                body,
                data,
                wrote,
            },
            Err(_) => Self {
                status: 500,
                body: Vec::new(),
                data: false,
                wrote,
            },
        }
    }
}

fn mutates_node(command: &PeerCommand) -> bool {
    match command {
        PeerCommand::Accept(_)
        | PeerCommand::MembershipAccept(_)
        | PeerCommand::OriginalPut { .. } => true,
        PeerCommand::OriginalOffer(_)
        | PeerCommand::OriginalList { .. }
        | PeerCommand::OriginalChunk { .. }
        | PeerCommand::Status
        | PeerCommand::Cursor { .. }
        | PeerCommand::Page { .. }
        | PeerCommand::MembershipStatus
        | PeerCommand::MembershipCursor { .. }
        | PeerCommand::MembershipPage { .. } => false,
    }
}

fn authority(origin: &str) -> Option<String> {
    let parsed = url::Url::parse(origin).ok()?;
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn status_for(error: &harmion_node::Error) -> u16 {
    match error {
        harmion_node::Error::ClockReversal => 503,
        harmion_node::Error::Storage(_) | harmion_node::Error::CorruptLog => 503,
        _ => 400,
    }
}

/// The outcome of the authentication and authorization phase.
///
/// An exchange that consumed its challenge proof must not reach the node handler
/// until the host has completed its physical durability flush, so `begin` returns
/// the consumed proof's pin instead of dispatching. `handle` composes both phases
/// for hosts that can await the gate inline.
pub enum Outcome {
    /// A complete response; nothing may be dispatched.
    Response(Response),
    /// The challenge was consumed. After the host's durability gate, call
    /// `dispatch` with the same request and this authenticated pin.
    Pending { signing_key: [u8; 32] },
}

/// Decode, authenticate, authorize at the transport class level, then issue a
/// challenge or consume the exchange proof. Signed errors are bounded codes;
/// unsigned errors carry no detail.
///
/// Ordering gate: when this returns `Pending`, the host must complete its
/// physical durability flush after the challenge-store transaction committed and
/// before calling `dispatch`. This function cannot await that gate.
pub fn begin<S: Store, C: ChallengeStore + ?Sized>(
    node: &mut S,
    challenges: &mut C,
    host: &HostContext<'_>,
    request: Request<'_>,
    random: &mut dyn FnMut() -> Result<[u8; 32], NodeError>,
) -> Outcome {
    let signer = host.signer;
    let config = host.config;
    let local = host.local;
    let now = host.now;
    if request.method != "POST"
        || (request.path != CHALLENGE_PATH && request.path != EXCHANGE_PATH)
        || request.has_origin
        || request.host != authority(&config.origin).as_deref()
    {
        return Outcome::Response(Response::empty(400));
    }
    let limit = if request.path == CHALLENGE_PATH {
        harmion_protocol::https_peer::MAX_METADATA_BYTES
    } else {
        MAX_FRAME_BYTES
    };
    if request.body.len() > limit {
        return Outcome::Response(Response::empty(413));
    }
    let Ok(frame) = Frame::decode(request.body) else {
        return Outcome::Response(Response::empty(400));
    };
    let is_data = matches!(request_class(&frame), Ok(PayloadClass::Data));
    if https_peer::check_common(&frame, local, &config.origin).is_err() {
        return Outcome::Response(Response::empty(400));
    }
    let requester = frame.common.sender;
    // Resolve the durable pin before trusting anything in the frame, and
    // verify the signature before evaluating membership state so an
    // unauthenticated Data frame cannot drive a full membership evaluation.
    let pin = match node.transaction(|tx| tx.known_peer_identity(requester)) {
        Ok(pin) => pin,
        Err(_) => return Outcome::Response(Response::empty(503)),
    };
    let Some(pin) = pin else {
        return Outcome::Response(Response::empty(403));
    };
    if https_peer::verify_frame(&frame, &pin.signing_key).is_err() {
        return Outcome::Response(Response::empty(403));
    }
    let active = if is_data {
        Some(
            match node.transaction(|tx| membership_state::active_member(tx, requester)) {
                Ok(_) => ActiveMember::Active,
                Err(harmion_node::Error::Storage(_) | harmion_node::Error::CorruptLog) => {
                    ActiveMember::Unavailable
                }
                Err(_) => ActiveMember::Denied,
            },
        )
    } else {
        None
    };
    match active {
        None | Some(ActiveMember::Active) => {}
        Some(ActiveMember::Unavailable) => return Outcome::Response(Response::empty(503)),
        Some(ActiveMember::Denied) => return Outcome::Response(Response::empty(403)),
    }
    let session = https_peer::Session {
        signer,
        config,
        local,
        requester,
        now,
    };
    if request.path == CHALLENGE_PATH {
        return Outcome::Response(
            match https_peer::issue_challenge(challenges, &session, &frame, random) {
                Ok(outcome) => Response::frame(&outcome, false, false),
                Err(error) => Response::empty(status_for(&error)),
            },
        );
    }
    match https_peer::begin_exchange(challenges, &session, &frame, random) {
        Ok(ExchangeOutcome::Consumed(_)) => Outcome::Pending {
            signing_key: pin.signing_key,
        },
        Ok(ExchangeOutcome::Rejected(rejected)) => {
            Outcome::Response(Response::frame(&rejected, false, false))
        }
        Err(error) => Outcome::Response(Response::empty(status_for(&error))),
    }
}

/// Run the node handler for an exchange whose challenge `begin` consumed, then
/// sign the response bound to that exact exchange. The request and pin are
/// re-validated so this cannot be driven by an unauthenticated frame.
pub fn dispatch<S: Store>(
    node: &mut S,
    host: &HostContext<'_>,
    request: Request<'_>,
    signing_key: [u8; 32],
) -> Response {
    let config = host.config;
    let local = host.local;
    if request.method != "POST"
        || request.path != EXCHANGE_PATH
        || request.has_origin
        || request.host != authority(&config.origin).as_deref()
    {
        return Response::empty(400);
    }
    if request.body.len() > MAX_FRAME_BYTES {
        return Response::empty(413);
    }
    let Ok(frame) = Frame::decode(request.body) else {
        return Response::empty(400);
    };
    if https_peer::check_common(&frame, local, &config.origin).is_err() {
        return Response::empty(400);
    }
    if https_peer::verify_frame(&frame, &signing_key).is_err() {
        return Response::empty(403);
    }
    let Body::Exchange {
        context,
        request: inner_bytes,
        ..
    } = &frame.body
    else {
        return Response::empty(400);
    };
    let Ok(exchange_hash) = frame.hash() else {
        return Response::empty(500);
    };
    let Ok(inner) = harmion_protocol::decode_peer_request(inner_bytes) else {
        return Response::empty(400);
    };
    let mutates = mutates_node(&inner.command);
    let consumed = ConsumedExchange {
        context: ResponseContext {
            exchange_hash,
            challenge_hash: context.challenge_hash,
            client_nonce: context.client_nonce,
            generation: context.generation,
            challenge_nonce: context.challenge_nonce,
        },
        exchange_hash,
        request: inner,
    };
    let is_data = matches!(request_class(&frame), Ok(PayloadClass::Data));
    let session = https_peer::Session {
        signer: host.signer,
        config,
        local,
        requester: frame.common.sender,
        now: host.now,
    };
    let key = PeerKey::SignedHttps(signing_key);
    // The node handler owns its own transaction; the challenge was already consumed.
    let handled = membership::handle(node, &key, &consumed.request);
    let wrote = mutates && handled.is_ok();
    let dispatched = handled.and_then(|reply| Ok(encode_peer_response(&reply)?));
    let data = is_data && dispatched.is_ok();
    match https_peer::complete_exchange(&session, &consumed, dispatched) {
        Ok(outcome) => Response::frame(&outcome, data, wrote),
        Err(_) => Response {
            status: 500,
            body: Vec::new(),
            data: false,
            wrote,
        },
    }
}

/// Convenience composition for hosts that can await the durability gate inline
/// (and for the in-process tests): consume, then dispatch immediately.
pub fn handle<S: Store, C: ChallengeStore + ?Sized>(
    node: &mut S,
    challenges: &mut C,
    host: &HostContext<'_>,
    request: Request<'_>,
    random: &mut dyn FnMut() -> Result<[u8; 32], NodeError>,
) -> Response {
    match begin(node, challenges, host, request, random) {
        Outcome::Response(response) => response,
        Outcome::Pending { signing_key } => dispatch(node, host, request, signing_key),
    }
}

/// A signed transport error carries no message, payload or key material.
pub fn is_signed_error(body: &[u8]) -> Option<ErrorCode> {
    let frame = Frame::decode(body).ok()?;
    match &frame.body {
        Body::Response {
            result: ResponseResult::Error(error),
            ..
        }
        | Body::ChallengeError { error, .. } => Some(error.code),
        _ => None,
    }
}
