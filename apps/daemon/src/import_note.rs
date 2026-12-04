//! Owner-side import of one vault-relative note into a real node database.
use super::{Result, SystemHost};
use harmion_domain::{AttributeValue, ContentId, Field, Value};
use harmion_node::{
    access::Credential,
    application::{self, Host},
    attachments,
};
use harmion_protocol::{Command, RequestId, SaveRequest, hex};
use harmion_runtime::storage;
use harmion_store_sqlite::SqliteStore;
use harmion_wiki_core::{BlockKind, Embed, parse_document};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

fn id(source: &str, relative: &str) -> ContentId {
    let mut hash = Sha256::new();
    hash.update(b"harmion/vault-import/v1\0");
    hash.update(source.as_bytes());
    hash.update([0]);
    hash.update(relative.as_bytes());
    ContentId(hash.finalize().into())
}

fn file_bytes(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(format!("expected regular file: {}", path.display()).into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(format!("file too large: {}", path.display()).into());
    }
    Ok(bytes)
}

fn attr(key: &str, value: AttributeValue) -> (Field, Value) {
    let (namespace, key) = key.split_once('.').expect("static qualified attribute");
    (
        Field::Attribute {
            namespace: namespace.into(),
            key: key.into(),
        },
        Value::Attribute(value),
    )
}

fn save(
    store: &mut SqliteStore,
    credential: &Credential,
    content_id: ContentId,
    fields: BTreeMap<Field, Value>,
) -> Result<()> {
    // Reuse matching objects without overwriting local edits.
    match application::get(store, &mut SystemHost, credential, content_id) {
        Ok(view) => {
            if view.deletion_conflict || !view.conflicts.is_empty() {
                return Err(
                    format!("existing Content is conflicted: {}", hex(&content_id.0)).into(),
                );
            }
            let image = fields.contains_key(&Field::Kind("attachment".into()));
            let mut missing = BTreeMap::new();
            for (field, value) in &fields {
                let matches = match (field, value) {
                    (Field::Kind(kind), Value::Kind(true)) => view.content.kinds.contains(kind),
                    (Field::Body, Value::Body(body)) => &view.content.body == body,
                    (Field::Attribute { namespace, key }, Value::Attribute(v)) => {
                        view.content.attributes.get(&harmion_domain::AttributeKey {
                            namespace: namespace.clone(),
                            key: key.clone(),
                        }) == Some(v)
                    }
                    _ => false,
                };
                if matches {
                    continue;
                }
                // Earlier imports predate the Folio wiki scope and the possession
                // proof. Only fill missing fields after verifying all other data.
                if image
                    && (field == &Field::Kind("wiki".into())
                        || matches!(field,
                        Field::Attribute { namespace, key } if namespace == "attachment" && key == "binding"
                        && !view.content.attributes.contains_key(&harmion_domain::AttributeKey {
                            namespace: namespace.clone(), key: key.clone()
                        })))
                {
                    missing.insert(field.clone(), value.clone());
                } else {
                    return Err(format!("existing Content differs: {}", hex(&content_id.0)).into());
                }
            }
            if !missing.is_empty() {
                application::save(
                    store,
                    &mut SystemHost,
                    credential,
                    &SaveRequest {
                        request_id: RequestId(SystemHost.random_bytes()?),
                        content_id,
                        command: Command::Edit {
                            token: view.edit_token,
                            fields: missing,
                        },
                    },
                )?;
            }
            return Ok(());
        }
        Err(harmion_node::Error::NotFound) => (),
        Err(error) => return Err(error.into()),
    }
    application::save(
        store,
        &mut SystemHost,
        credential,
        &SaveRequest {
            request_id: RequestId(SystemHost.random_bytes()?),
            content_id,
            command: Command::Create { fields },
        },
    )?;
    Ok(())
}

fn media_type(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "svg" => Some("image/svg+xml"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

pub(super) fn run(dir: &str, vault: &Path, note: &Path, source: &str) -> Result<()> {
    let directory = storage::open_node(dir)?;
    let _lock = directory.lock()?;
    storage::verify_database_files(&directory)?;
    let mut store = SqliteStore::open(
        directory.path().join(storage::DATABASE_FILE),
        storage::read_config(&directory)?.identity()?,
    )?;
    let credential = Credential::from_bytes(storage::admin_secret(&directory)?);
    if !harmion_node::access::permissions(&mut store, &credential, SystemHost.now_micros())?
        .is_administrator()
    {
        return Err("administrator required".into());
    }
    let (page, images) = import(&mut store, &credential, vault, note, source)?;
    println!(
        "{}",
        serde_json::json!({"page":hex(&page.0),"image_embeds":images})
    );
    Ok(())
}

fn import(
    store: &mut SqliteStore,
    credential: &Credential,
    vault: &Path,
    note: &Path,
    source: &str,
) -> Result<(ContentId, usize)> {
    let vault = vault.canonicalize()?;
    let note = vault.join(note).canonicalize()?;
    let relative = note
        .strip_prefix(&vault)?
        .to_str()
        .ok_or("non UTF-8 note path")?;
    if source.is_empty() || !relative.to_ascii_lowercase().ends_with(".md") {
        return Err("expected a vault name and Markdown note".into());
    }
    let mut body = String::from_utf8(file_bytes(&note, harmion_protocol::MAX_RECORD_BYTES)?)?;
    let document = parse_document(&body).map_err(|err| format!("invalid document: {err:?}"))?;
    let mut images = 0;
    for block in document.blocks.into_iter().rev() {
        let BlockKind::Embed(Embed::Page(link)) = block.kind else {
            continue;
        };
        let Some(name) = link.title else { continue };
        let Some(media) = media_type(Path::new(&name)) else {
            continue;
        };
        if name.contains("://") {
            continue;
        }
        let mut candidates = Vec::new();
        for candidate in [
            note.parent().unwrap().join(&name),
            vault.join(&name),
            vault.join("Attachment").join(&name),
        ] {
            match candidate.canonicalize() {
                Ok(path) => {
                    path.strip_prefix(&vault)?;
                    if !candidates.contains(&path) {
                        candidates.push(path);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(err.into()),
            }
        }
        let [path] = candidates.as_slice() else {
            return Err(format!(
                "expected one local image for {name}, found {}",
                candidates.len()
            )
            .into());
        };
        let bytes = file_bytes(path, attachments::MAX_ORIGINAL_BYTES)?;
        let hash = attachments::register(store, &bytes, None)?;
        let image = id(
            source,
            path.strip_prefix(&vault)?
                .to_str()
                .ok_or("non UTF-8 image path")?,
        );
        save(
            store,
            credential,
            image,
            BTreeMap::from([
                (Field::Kind("attachment".into()), Value::Kind(true)),
                (Field::Kind("wiki".into()), Value::Kind(true)),
                attr(
                    "attachment.binding",
                    AttributeValue::String(attachments::binding(image, &bytes)),
                ),
                (Field::Body, Value::Body(String::new())),
                attr(
                    "attachment.name",
                    AttributeValue::String(path.file_name().unwrap().to_str().unwrap().into()),
                ),
                attr("attachment.hash", AttributeValue::String(hex(&hash))),
                attr(
                    "attachment.media_type",
                    AttributeValue::String(media.into()),
                ),
                attr(
                    "attachment.size",
                    AttributeValue::Number((bytes.len() as i64).into()),
                ),
            ]),
        )?;
        let line = &body[block.start..block.end];
        let start = block.start + line.find("![[").ok_or("invalid embed span")? + 3;
        let target = &body[start..block.end];
        let end = start + target.find(['|', '#', ']']).ok_or("invalid embed target")?;
        body.replace_range(start..end, &format!("id:{}", hex(&image.0)));
        images += 1;
    }
    let page = id(source, relative);
    save(
        store,
        credential,
        page,
        BTreeMap::from([
            (Field::Kind("wiki".into()), Value::Kind(true)),
            attr("wiki.schema", AttributeValue::Number(1_i64.into())),
            attr("wiki.type", AttributeValue::String("page".into())),
            (Field::Body, Value::Body(body)),
            attr(
                "wiki.title",
                AttributeValue::String(note.file_stem().unwrap().to_str().unwrap().into()),
            ),
        ]),
    )?;
    Ok((page, images))
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_domain::{ClusterId, NodeId};
    use harmion_node::storage::{Identity, Store};
    use harmion_protocol::LogEpoch;
    #[test]
    fn import_keeps_source_order_and_reuses_existing_content_on_retry() -> Result<()> {
        let vault = tempfile::tempdir()?;
        std::fs::create_dir(vault.path().join("Attachment"))?;
        std::fs::write(vault.path().join("Attachment/image.svg"), "<svg/>")?;
        let body = "First\n![[image.svg|figure]]\n```\n![[missing.png]]\n```\n![[document.pdf]]\n![[image.svg]]\n";
        std::fs::write(vault.path().join("Note.md"), body)?;
        let mut store = SqliteStore::open(
            ":memory:",
            Identity {
                cluster: ClusterId([1; 32]),
                node: NodeId([2; 32]),
                epoch: LogEpoch([3; 32]),
            },
        )?;
        let (_, credential) = application::bootstrap_admin(&mut store, &mut SystemHost, i64::MAX)?;
        let image = id("vault", "Attachment/image.svg");
        let (page, count) = import(
            &mut store,
            &credential,
            vault.path(),
            Path::new("Note.md"),
            "vault",
        )?;
        assert_eq!(count, 2);
        let expected = body.replace("image.svg", &format!("id:{}", hex(&image.0)));
        assert_eq!(
            application::get(&mut store, &mut SystemHost, &credential, page)?
                .content
                .body,
            expected
        );
        let hash: [u8; 32] = Sha256::digest(b"<svg/>").into();
        assert_eq!(
            attachments::read(&mut store, &hash)?,
            Some(b"<svg/>".to_vec())
        );
        let high = store.transaction(|tx| tx.accepted_high())?;
        import(
            &mut store,
            &credential,
            vault.path(),
            Path::new("Note.md"),
            "vault",
        )?;
        assert_eq!(store.transaction(|tx| tx.accepted_high())?, high);
        std::fs::write(vault.path().join("Note.md"), "different")?;
        assert!(
            import(
                &mut store,
                &credential,
                vault.path(),
                Path::new("Note.md"),
                "vault"
            )
            .is_err()
        );
        Ok(())
    }
}
