//! Original-byte API for trusted host and peer adapters. Authorize callers before
//! serving bytes; a digest alone is not an application credential.
use crate::{Error, storage::Store};
use sha2::{Digest, Sha256};

pub use harmion_protocol::MAX_ORIGINAL_BYTES;

fn digest(bytes: &[u8]) -> Result<[u8; 32], Error> {
    if bytes.len() > MAX_ORIGINAL_BYTES {
        return Err(Error::InvalidRequest);
    }
    Ok(Sha256::digest(bytes).into())
}

/// Register a local original, or verify received bytes against a peer descriptor.
pub fn register(
    store: &mut impl Store,
    bytes: &[u8],
    expected: Option<[u8; 32]>,
) -> Result<[u8; 32], Error> {
    let hash = digest(bytes)?;
    if expected.is_some_and(|expected| expected != hash) {
        return Err(Error::InvalidRequest);
    }
    store.transaction(|tx| tx.insert_original(&hash, bytes))?;
    Ok(hash)
}

/// Return verified bytes, or None when the original has not arrived here.
pub fn read(store: &mut impl Store, hash: &[u8; 32]) -> Result<Option<Vec<u8>>, Error> {
    let bytes = store.transaction(|tx| tx.original(hash))?;
    if let Some(bytes) = &bytes
        && digest(bytes)? != *hash
    {
        return Err(Error::Storage("invalid attachment original".into()));
    }
    Ok(bytes)
}

/// Verify received bytes and publish in the same transaction as the caller's peer check.
pub fn register_verified(
    tx: &mut dyn crate::storage::Transaction,
    bytes: &[u8],
    hash: [u8; 32],
) -> Result<(), Error> {
    if digest(bytes)? != hash {
        return Err(Error::InvalidRequest);
    }
    tx.insert_original(&hash, bytes)
}

/// Stage a contiguous, resumable transfer. A false result discards the corrupt
/// prefix in the same transaction instead of retrying its last chunk forever.
pub fn receive_chunk(
    tx: &mut dyn crate::storage::Transaction,
    stream: crate::storage::OriginalStream,
    hash: [u8; 32],
    size: u32,
    part: u32,
    bytes: &[u8],
) -> Result<bool, Error> {
    let chunk = harmion_protocol::ORIGINAL_CHUNK_BYTES;
    let size = size as usize;
    let count = size.div_ceil(chunk).max(1);
    if size > MAX_ORIGINAL_BYTES
        || part as usize >= count
        || bytes.len() != (size - part as usize * chunk).min(chunk)
    {
        return Err(Error::InvalidRequest);
    }
    if tx.has_original(&hash)? {
        return Ok(true);
    }
    if part != 0 && tx.original_next_part(stream, &hash)? != part {
        return Err(Error::InvalidRequest);
    }
    let last = part as usize + 1 == count;
    if let Some(original) = tx.stage_original_chunk(stream, &hash, part, bytes, last)? {
        if original.len() != size || digest(&original)? != hash {
            return Ok(false);
        }
        tx.insert_original(&hash, &original)?;
    } else if last {
        return Err(Error::InvalidRequest);
    }
    Ok(true)
}

/// Accept only a strictly ordered subset of the page offered to this peer.
pub fn requested_originals(
    offered: &[([u8; 32], u32)],
    needed: Vec<([u8; 32], u32)>,
) -> Result<Vec<([u8; 32], u32, u32)>, Error> {
    let mut items = offered.iter();
    needed
        .into_iter()
        .map(|(hash, next)| {
            let (_, size) = items
                .find(|(id, _)| *id == hash)
                .ok_or(Error::InvalidRequest)?;
            if next as usize
                >= (*size as usize)
                    .div_ceil(harmion_protocol::ORIGINAL_CHUNK_BYTES)
                    .max(1)
            {
                return Err(Error::InvalidRequest);
            }
            Ok((hash, *size, next))
        })
        .collect()
}

/// Domain-separated proof that the creator of this reference possessed the bytes.
/// Copying a digest from another Content cannot authorize opening its original.
pub fn binding(id: harmion_domain::ContentId, bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"harmion/original-reference/v1\0");
    digest.update(id.0);
    digest.update(bytes);
    harmion_protocol::hex(&digest.finalize())
}

pub fn prepare_image(
    store: &mut impl Store,
    host: &mut impl crate::application::Host,
    actor: impl Into<crate::access::Actor>,
    body: &[u8],
) -> Result<Vec<u8>, Error> {
    let actor = actor.into();
    use harmion_domain::ContentId;
    let header = body.get(..36).ok_or(Error::InvalidRequest)?;
    let id = ContentId(header[..32].try_into().unwrap());
    let names = u16::from_be_bytes([header[32], header[33]]) as usize;
    let types = u16::from_be_bytes([header[34], header[35]]) as usize;
    if !(1..=1024).contains(&names) || !(1..=128).contains(&types) {
        return Err(Error::InvalidRequest);
    }
    let data = body
        .get(36 + names + types..)
        .ok_or(Error::InvalidRequest)?;
    let name = std::str::from_utf8(&body[36..36 + names]).map_err(|_| Error::InvalidRequest)?;
    let media = std::str::from_utf8(&body[36 + names..36 + names + types])
        .map_err(|_| Error::InvalidRequest)?;
    let hash = digest(data)?;
    let descriptor = image_request(id, name, media, hash, data)?;
    store.transaction(|tx| {
        let principal = crate::access::authenticate(tx, actor, host.now_micros())?;
        let content = harmion_domain::Content {
            id,
            body: String::new(),
            attributes: Default::default(),
            kinds: ["attachment".to_string(), "wiki".to_string()].into(),
        };
        if !principal.app.grants.can_write(&content) {
            return Err(Error::Forbidden);
        }
        tx.insert_original(&hash, data)?;
        Ok(harmion_protocol::encode_save_request(&descriptor)?)
    })
}

fn image_request(
    id: harmion_domain::ContentId,
    name: &str,
    media: &str,
    hash: [u8; 32],
    data: &[u8],
) -> Result<harmion_protocol::SaveRequest, Error> {
    use harmion_domain::{AttributeValue, Field, Value};
    use harmion_protocol::{Command, RequestId, SaveRequest, hex};
    if !(1..=1024).contains(&name.len()) || media.len() > 128 || !media.starts_with("image/") {
        return Err(Error::InvalidRequest);
    }
    let attr = |key: &str, value: AttributeValue| {
        (
            Field::Attribute {
                namespace: "attachment".into(),
                key: key.into(),
            },
            Value::Attribute(value),
        )
    };
    let fields = std::collections::BTreeMap::from([
        (Field::Body, Value::Body(String::new())),
        (Field::Kind("attachment".into()), Value::Kind(true)),
        (Field::Kind("wiki".into()), Value::Kind(true)),
        attr("name", AttributeValue::String(name.into())),
        attr("media_type", AttributeValue::String(media.into())),
        attr("hash", AttributeValue::String(hex(&hash))),
        attr("size", AttributeValue::Number((data.len() as u64).into())),
        attr("binding", AttributeValue::String(binding(id, data))),
    ]);
    Ok(SaveRequest {
        request_id: RequestId(id.0),
        content_id: id,
        command: Command::Create { fields },
    })
}

fn verify_descriptor(
    tx: &mut dyn crate::storage::Transaction,
    image: &harmion_protocol::SaveRequest,
) -> Result<(), Error> {
    use harmion_domain::{AttributeValue, Field, Value};
    let harmion_protocol::Command::Create { fields } = &image.command else {
        return Err(Error::InvalidRequest);
    };
    let string = |key: &str| match fields.get(&Field::Attribute {
        namespace: "attachment".into(),
        key: key.into(),
    }) {
        Some(Value::Attribute(AttributeValue::String(s))) => Ok(s.as_str()),
        _ => Err(Error::InvalidRequest),
    };
    let hash = harmion_protocol::unhex(string("hash")?).map_err(|_| Error::InvalidRequest)?;
    let data = tx.original(&hash)?.ok_or(Error::InvalidRequest)?;
    if digest(&data)? != hash
        || image_request(
            image.content_id,
            string("name")?,
            string("media_type")?,
            hash,
            &data,
        )? != *image
    {
        return Err(Error::InvalidRequest);
    }
    Ok(())
}

pub fn open(
    store: &mut impl Store,
    actor: impl Into<crate::access::Actor>,
    now: i64,
    id: harmion_domain::ContentId,
) -> Result<Vec<u8>, Error> {
    let actor = actor.into();
    use harmion_domain::{AttributeKey, AttributeValue};
    store.transaction(|tx| {
        let principal = crate::access::authenticate(tx, actor, now)?;
        if principal.app.grants.read.is_none() {
            return Err(Error::NotFound);
        }
        if tx.content_history_bytes(id)? > crate::application::MAX_CONTENT_HISTORY_BYTES {
            return Err(Error::ResponseTooLarge);
        }
        let snapshot = crate::storage::read_content_graph(tx, id)?
            .snapshot(id)
            .ok_or(Error::NotFound)?;
        if !principal.app.grants.can_read_snapshot(&snapshot) {
            return Err(Error::NotFound);
        }
        let attr = |key: &str| {
            snapshot.content.attributes.get(&AttributeKey {
                namespace: "attachment".into(),
                key: key.into(),
            })
        };
        let Some(AttributeValue::String(hash)) = attr("hash") else {
            return Err(Error::NotFound);
        };
        let hash = harmion_protocol::unhex::<32>(hash).map_err(|_| Error::NotFound)?;
        let bytes = tx.original(&hash)?.ok_or(Error::NotFound)?;
        if digest(&bytes)? != hash
            || attr("binding") != Some(&AttributeValue::String(binding(id, &bytes)))
        {
            return Err(Error::NotFound);
        }
        Ok(bytes)
    })
}

/// Publish prepared image Contents and their referencing page together. A conflict
/// rolls back all Content changes. The immutable originals remain reusable.
pub fn commit(
    store: &mut impl Store,
    host: &mut impl crate::application::Host,
    actor: impl Into<crate::access::Actor>,
    mut body: &[u8],
    format: crate::application::TokenFormat,
) -> Result<(crate::application::SaveResult, bool), Error> {
    let actor = actor.into();
    use harmion_protocol::{Command, decode_save_request};
    fn take<'a>(buf: &mut &'a [u8], count: usize) -> Result<&'a [u8], Error> {
        let (head, tail) = buf.split_at_checked(count).ok_or(Error::InvalidRequest)?;
        *buf = tail;
        Ok(head)
    }
    let count = u16::from_be_bytes(take(&mut body, 2)?.try_into().unwrap());
    if !(1..=128).contains(&count) {
        return Err(Error::InvalidRequest);
    }
    let mut images = std::collections::BTreeMap::new();
    for _ in 0..count {
        let len = u32::from_be_bytes(take(&mut body, 4)?.try_into().unwrap()) as usize;
        let descriptor = take(&mut body, len)?;
        let image = decode_save_request(descriptor)?;
        if images
            .insert(image.content_id, (image, descriptor))
            .is_some()
        {
            return Err(Error::InvalidRequest);
        }
    }
    let page = decode_save_request(body)?;
    if !matches!(page.command, Command::Create { .. } | Command::Edit { .. })
        || images.contains_key(&page.content_id)
    {
        return Err(Error::InvalidRequest);
    }
    // Stable across directory enumeration order on the retrying device. Normal
    // HRQ receipts store the full HRQ, which is always longer than this digest.
    let mut identity = Sha256::new_with_prefix(b"harmion/original-commit/v1\0");
    identity.update(Sha256::digest(body));
    for (_, descriptor) in images.values() {
        identity.update(Sha256::digest(descriptor));
    }
    store.transaction(|tx| {
        use crate::application::{SaveMode, save_in_transaction};
        let (result, inserted) = save_in_transaction(
            tx,
            host,
            actor.clone(),
            &page,
            SaveMode::AttachmentPage(identity.finalize().into()),
            format,
        )?;
        if inserted {
            for (image, _) in images.into_values() {
                verify_descriptor(tx, &image)?;
                let (_, created) = save_in_transaction(tx, host, actor.clone(), &image, SaveMode::Content, format)?;
                if !created {
                    // A new page edit may reuse an already committed image after
                    // an acknowledgement was lost. Its reference must still be live.
                    let current = crate::storage::read_content_graph(tx, image.content_id)?
                        .snapshot(image.content_id).ok_or(Error::InvalidRequest)?;
                    let harmion_protocol::Command::Create { fields } = &image.command else {
                        return Err(Error::InvalidRequest);
                    };
                    if current.life != harmion_domain::Life::Live || fields.iter().any(|(field, expected)| {
                        matches!(field, harmion_domain::Field::Attribute { namespace, .. } if namespace == "attachment")
                            && current.fields.get(field).is_none_or(|state| state.is_conflicted() || &state.selected_candidate().value != expected)
                    }) {
                        return Err(Error::InvalidRequest);
                    }
                }
            }
        }
        Ok((result, inserted))
    })
}
