use crate::{
    CodecError, MAX_RECORD_BYTES, Record,
    record::{Decoder, Encoder},
};
use harmion_domain::{ClusterId, NodeId, UpdateId};

pub const MAX_PAGE_ENTRIES: usize = 128;
pub const MAX_PAGE_RECORD_BYTES: usize = 4 * 1024 * 1024;
pub const ORIGINAL_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_PEER_BYTES: usize = MAX_PAGE_RECORD_BYTES + 8192;

/// Persisted log numbering generation; distinct from a node or update ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogEpoch(pub [u8; 32]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry<T = Record> {
    pub seq: u64,
    pub record: T,
}

/// Internal Peer DTO. Authentication is supplied separately by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T = Record> {
    pub epoch: LogEpoch,
    pub after: u64,
    pub through: u64,
    pub high: u64,
    pub entries: Vec<LogEntry<T>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerCommand {
    OriginalOffer(Vec<[u8; 32]>),
    OriginalPut {
        hash: [u8; 32],
        size: u32,
        part: u32,
        bytes: Vec<u8>,
    },
    OriginalList {
        after: Option<[u8; 32]>,
    },
    OriginalChunk {
        hash: [u8; 32],
        part: u32,
    },
    Status,
    Cursor {
        epoch: LogEpoch,
    },
    Page {
        epoch: LogEpoch,
        after: u64,
        high: u64,
    },
    Accept(Page),
    MembershipStatus,
    MembershipCursor {
        epoch: LogEpoch,
    },
    MembershipPage {
        epoch: LogEpoch,
        after: u64,
        high: u64,
    },
    MembershipAccept(Page<crate::membership::Certificate>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerRequest {
    pub cluster: ClusterId,
    pub node: NodeId,
    pub command: PeerCommand,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerReply {
    OriginalNeeded(Vec<([u8; 32], u32)>),
    OriginalRejected,
    OriginalAccepted,
    OriginalList(Vec<([u8; 32], u32)>),
    OriginalChunk(Vec<u8>),
    OriginalMissing,
    MembershipPage(Page<crate::membership::Certificate>),
    Status {
        epoch: LogEpoch,
        high: u64,
    },
    Cursor {
        epoch: LogEpoch,
        through: u64,
    },
    Page(Page),
    Ack {
        epoch: LogEpoch,
        through: u64,
    },
    CursorMismatch {
        epoch: LogEpoch,
        current: u64,
    },
    Rejected {
        update_id: UpdateId,
        reason: Rejection,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    MissingDependency,
    IdMismatch,
    InvalidUpdate,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerResponse {
    pub cluster: ClusterId,
    pub node: NodeId,
    pub reply: PeerReply,
}

fn header(magic: &[u8], cluster: ClusterId, node: NodeId) -> Result<Encoder, CodecError> {
    let mut e = Encoder::with_limit(MAX_PEER_BYTES);
    e.raw(magic)?;
    e.raw(&1u32.to_be_bytes())?;
    e.raw(&cluster.0)?;
    e.raw(&node.0)?;
    Ok(e)
}
fn parse_header<'a>(
    bytes: &'a [u8],
    magic: &[u8],
) -> Result<(Decoder<'a>, ClusterId, NodeId), CodecError> {
    let mut d = Decoder::with_limit(bytes, MAX_PEER_BYTES)?;
    if d.raw(4)? != magic {
        return Err(CodecError::BadMagic);
    }
    let version = d.u32()?;
    if version != 1 {
        return Err(CodecError::UnsupportedVersion(version));
    }
    let cluster = ClusterId(d.fixed()?);
    let node = NodeId(d.fixed()?);
    Ok((d, cluster, node))
}
fn put_page<T>(e: &mut Encoder, page: &Page<T>, bytes: fn(&T) -> &[u8]) -> Result<(), CodecError> {
    if page.entries.len() > MAX_PAGE_ENTRIES {
        return Err(CodecError::TooManyItems);
    }
    if page
        .entries
        .iter()
        .map(|entry| bytes(&entry.record).len())
        .sum::<usize>()
        > MAX_PAGE_RECORD_BYTES
    {
        return Err(CodecError::TooLarge);
    }
    e.raw(&page.epoch.0)?;
    for n in [page.after, page.through, page.high] {
        e.raw(&n.to_be_bytes())?;
    }
    e.count(page.entries.len())?;
    for entry in &page.entries {
        e.raw(&entry.seq.to_be_bytes())?;
        e.raw(&(bytes(&entry.record).len() as u32).to_be_bytes())?;
        e.raw(bytes(&entry.record))?;
    }
    Ok(())
}
fn get_page<T>(
    d: &mut Decoder<'_>,
    parse: fn(&[u8]) -> Result<T, CodecError>,
) -> Result<Page<T>, CodecError> {
    let epoch = LogEpoch(d.fixed()?);
    let after = u64::from_be_bytes(d.fixed()?);
    let through = u64::from_be_bytes(d.fixed()?);
    let high = u64::from_be_bytes(d.fixed()?);
    let count = d.count()?;
    if count > MAX_PAGE_ENTRIES {
        return Err(CodecError::TooManyItems);
    }
    let mut entries = Vec::new();
    let mut total = 0;
    for _ in 0..count {
        let seq = u64::from_be_bytes(d.fixed()?);
        let len = d.u32()? as usize;
        if len > MAX_RECORD_BYTES || len > MAX_PAGE_RECORD_BYTES - total {
            return Err(CodecError::TooLarge);
        }
        total += len;
        let record = parse(d.raw(len)?)?;
        entries.push(LogEntry { seq, record });
    }
    Ok(Page {
        epoch,
        after,
        through,
        high,
        entries,
    })
}
fn put_hashes(e: &mut Encoder, hashes: &[[u8; 32]]) -> Result<(), CodecError> {
    if hashes.len() > MAX_PAGE_ENTRIES {
        return Err(CodecError::TooManyItems);
    }
    e.count(hashes.len())?;
    for hash in hashes {
        e.raw(hash)?;
    }
    Ok(())
}
fn get_hashes(d: &mut Decoder) -> Result<Vec<[u8; 32]>, CodecError> {
    let count = d.count()?;
    if count > MAX_PAGE_ENTRIES {
        return Err(CodecError::TooManyItems);
    }
    (0..count).map(|_| d.fixed()).collect()
}
pub fn encode_peer_request(request: &PeerRequest) -> Result<Vec<u8>, CodecError> {
    let mut e = header(b"HPQ\0", request.cluster, request.node)?;
    match &request.command {
        PeerCommand::OriginalOffer(hashes) => {
            e.tag(10)?;
            put_hashes(&mut e, hashes)?;
        }
        PeerCommand::OriginalPut {
            hash,
            size,
            part,
            bytes,
        } => {
            if bytes.len() > ORIGINAL_CHUNK_BYTES {
                return Err(CodecError::TooLarge);
            }
            e.tag(11)?;
            e.raw(hash)?;
            e.raw(&size.to_be_bytes())?;
            e.raw(&part.to_be_bytes())?;
            e.raw(&(bytes.len() as u32).to_be_bytes())?;
            e.raw(bytes)?;
        }
        PeerCommand::OriginalList { after } => {
            e.tag(9)?;
            e.tag(u8::from(after.is_some()))?;
            if let Some(hash) = after {
                e.raw(hash)?;
            }
        }
        PeerCommand::OriginalChunk { hash, part } => {
            e.tag(8)?;
            e.raw(hash)?;
            e.raw(&part.to_be_bytes())?;
        }
        PeerCommand::Status => e.tag(0)?,
        PeerCommand::Cursor { epoch } => {
            e.tag(1)?;
            e.raw(&epoch.0)?;
        }
        PeerCommand::Page { epoch, after, high } => {
            e.tag(2)?;
            e.raw(&epoch.0)?;
            e.raw(&after.to_be_bytes())?;
            e.raw(&high.to_be_bytes())?;
        }
        PeerCommand::Accept(page) => {
            e.tag(3)?;
            put_page(&mut e, page, Record::bytes)?;
        }
        PeerCommand::MembershipStatus => e.tag(4)?,
        PeerCommand::MembershipCursor { epoch } => {
            e.tag(5)?;
            e.raw(&epoch.0)?;
        }
        PeerCommand::MembershipPage { epoch, after, high } => {
            e.tag(6)?;
            e.raw(&epoch.0)?;
            e.raw(&after.to_be_bytes())?;
            e.raw(&high.to_be_bytes())?;
        }
        PeerCommand::MembershipAccept(page) => {
            e.tag(7)?;
            put_page(&mut e, page, crate::membership::Certificate::bytes)?;
        }
    }
    Ok(e.finish())
}
pub fn decode_peer_request(bytes: &[u8]) -> Result<PeerRequest, CodecError> {
    let (mut d, cluster, node) = parse_header(bytes, b"HPQ\0")?;
    let command = match d.tag()? {
        10 => PeerCommand::OriginalOffer(get_hashes(&mut d)?),
        11 => {
            let hash = d.fixed()?;
            let size = d.u32()?;
            let part = d.u32()?;
            let len = d.u32()? as usize;
            if len > ORIGINAL_CHUNK_BYTES {
                return Err(CodecError::TooLarge);
            }
            PeerCommand::OriginalPut {
                hash,
                size,
                part,
                bytes: d.raw(len)?.to_vec(),
            }
        }
        9 => PeerCommand::OriginalList {
            after: match d.tag()? {
                0 => None,
                1 => Some(d.fixed()?),
                _ => return Err(CodecError::InvalidTag),
            },
        },
        8 => PeerCommand::OriginalChunk {
            hash: d.fixed()?,
            part: d.u32()?,
        },
        0 => PeerCommand::Status,
        1 => PeerCommand::Cursor {
            epoch: LogEpoch(d.fixed()?),
        },
        2 => PeerCommand::Page {
            epoch: LogEpoch(d.fixed()?),
            after: u64::from_be_bytes(d.fixed()?),
            high: u64::from_be_bytes(d.fixed()?),
        },
        3 => PeerCommand::Accept(get_page(&mut d, Record::from_bytes)?),
        4 => PeerCommand::MembershipStatus,
        5 => PeerCommand::MembershipCursor {
            epoch: LogEpoch(d.fixed()?),
        },
        6 => PeerCommand::MembershipPage {
            epoch: LogEpoch(d.fixed()?),
            after: u64::from_be_bytes(d.fixed()?),
            high: u64::from_be_bytes(d.fixed()?),
        },
        7 => PeerCommand::MembershipAccept(get_page(
            &mut d,
            crate::membership::Certificate::from_bytes,
        )?),
        _ => return Err(CodecError::InvalidTag),
    };
    d.finish()?;
    Ok(PeerRequest {
        cluster,
        node,
        command,
    })
}
pub fn encode_peer_response(response: &PeerResponse) -> Result<Vec<u8>, CodecError> {
    let mut e = header(b"HPS\0", response.cluster, response.node)?;
    match &response.reply {
        PeerReply::OriginalRejected => e.tag(12)?,
        PeerReply::OriginalAccepted => e.tag(11)?,
        PeerReply::OriginalList(items) | PeerReply::OriginalNeeded(items) => {
            if items.len() > MAX_PAGE_ENTRIES {
                return Err(CodecError::TooManyItems);
            }
            e.tag(if matches!(&response.reply, PeerReply::OriginalList(_)) {
                9
            } else {
                10
            })?;
            e.count(items.len())?;
            for (hash, size) in items {
                e.raw(hash)?;
                e.raw(&size.to_be_bytes())?;
            }
        }
        PeerReply::OriginalMissing => e.tag(8)?,
        PeerReply::OriginalChunk(bytes) => {
            if bytes.len() > ORIGINAL_CHUNK_BYTES {
                return Err(CodecError::TooLarge);
            }
            e.tag(7)?;
            e.raw(&(bytes.len() as u32).to_be_bytes())?;
            e.raw(bytes)?;
        }
        PeerReply::MembershipPage(page) => {
            e.tag(6)?;
            put_page(&mut e, page, crate::membership::Certificate::bytes)?;
        }
        PeerReply::Status { epoch, high } => {
            e.tag(0)?;
            e.raw(&epoch.0)?;
            e.raw(&high.to_be_bytes())?;
            for n in [
                1,
                MAX_RECORD_BYTES as u32,
                MAX_PAGE_RECORD_BYTES as u32,
                MAX_PAGE_ENTRIES as u32,
            ] {
                e.raw(&n.to_be_bytes())?;
            }
        }
        PeerReply::Cursor { epoch, through } | PeerReply::Ack { epoch, through } => {
            e.tag(if matches!(response.reply, PeerReply::Cursor { .. }) {
                1
            } else {
                3
            })?;
            e.raw(&epoch.0)?;
            e.raw(&through.to_be_bytes())?;
        }
        PeerReply::Page(page) => {
            e.tag(2)?;
            put_page(&mut e, page, Record::bytes)?;
        }
        PeerReply::CursorMismatch { epoch, current } => {
            e.tag(4)?;
            e.raw(&epoch.0)?;
            e.raw(&current.to_be_bytes())?;
        }
        PeerReply::Rejected { update_id, reason } => {
            e.tag(5)?;
            e.raw(&update_id.0)?;
            e.tag(match reason {
                Rejection::MissingDependency => 0,
                Rejection::IdMismatch => 1,
                Rejection::InvalidUpdate => 2,
            })?;
        }
    }
    Ok(e.finish())
}
pub fn decode_peer_response(bytes: &[u8]) -> Result<PeerResponse, CodecError> {
    let (mut d, cluster, node) = parse_header(bytes, b"HPS\0")?;
    let reply = match d.tag()? {
        12 => PeerReply::OriginalRejected,
        11 => PeerReply::OriginalAccepted,
        tag @ (9 | 10) => {
            let n = d.count()?;
            if n > MAX_PAGE_ENTRIES {
                return Err(CodecError::TooManyItems);
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push((d.fixed()?, d.u32()?));
            }
            if tag == 9 {
                PeerReply::OriginalList(items)
            } else {
                PeerReply::OriginalNeeded(items)
            }
        }
        8 => PeerReply::OriginalMissing,
        7 => {
            let len = d.u32()? as usize;
            if len > ORIGINAL_CHUNK_BYTES {
                return Err(CodecError::TooLarge);
            }
            PeerReply::OriginalChunk(d.raw(len)?.to_vec())
        }
        0 => {
            let epoch = LogEpoch(d.fixed()?);
            let high = u64::from_be_bytes(d.fixed()?);
            let version = d.u32()?;
            if version != 1 {
                return Err(CodecError::UnsupportedVersion(version));
            }
            if d.u32()? != MAX_RECORD_BYTES as u32
                || d.u32()? != MAX_PAGE_RECORD_BYTES as u32
                || d.u32()? != MAX_PAGE_ENTRIES as u32
            {
                return Err(CodecError::NonCanonical);
            }
            PeerReply::Status { epoch, high }
        }
        1 => PeerReply::Cursor {
            epoch: LogEpoch(d.fixed()?),
            through: u64::from_be_bytes(d.fixed()?),
        },
        2 => PeerReply::Page(get_page(&mut d, Record::from_bytes)?),
        3 => PeerReply::Ack {
            epoch: LogEpoch(d.fixed()?),
            through: u64::from_be_bytes(d.fixed()?),
        },
        4 => PeerReply::CursorMismatch {
            epoch: LogEpoch(d.fixed()?),
            current: u64::from_be_bytes(d.fixed()?),
        },
        6 => PeerReply::MembershipPage(get_page(
            &mut d,
            crate::membership::Certificate::from_bytes,
        )?),
        5 => PeerReply::Rejected {
            update_id: UpdateId(d.fixed()?),
            reason: match d.tag()? {
                0 => Rejection::MissingDependency,
                1 => Rejection::IdMismatch,
                2 => Rejection::InvalidUpdate,
                _ => return Err(CodecError::InvalidTag),
            },
        },
        _ => return Err(CodecError::InvalidTag),
    };
    d.finish()?;
    Ok(PeerResponse {
        cluster,
        node,
        reply,
    })
}
