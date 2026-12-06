use harmion_client::{
    Client, ProtectedDir,
    protocol::{
        Command, EditToken, FilterSpec, GrantSpec, MAX_EDIT_TOKEN_BYTES, RequestId, SaveRequest,
        decode_save_request,
        domain::{AttributeValue, ContentId, Field, Value},
        encode_save_request, hex, unhex, unhex_bytes,
    },
    random_id,
};
use mote_core::Capture;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, io::ErrorKind, path::Path};
use time::{Date, OffsetDateTime, macros::format_description};

pub const KIND: &str = "capture-copy";
const JOURNAL: &str = "pending.json";
const MAX_JOURNAL_BYTES: usize = 4 * 1024 * 1024;

pub fn can_copy(grants: &GrantSpec) -> bool {
    can_write(grants, KIND) && can_write(grants, mote_core::CAPTURE_KIND)
}

fn can_write(grants: &GrantSpec, kind: &str) -> bool {
    match &grants.write {
        Some(FilterSpec::All) => true,
        Some(FilterSpec::Kinds { kinds }) => kinds.iter().any(|name| name == kind),
        None => false,
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    client_id: String,
    request: String,
    sources: Vec<String>,
    #[serde(default)]
    digests: BTreeMap<String, String>,
    #[serde(default)]
    skipped: usize,
    created: bool,
    archived: usize,
}

fn content_id(id: &str) -> Result<ContentId, String> {
    unhex::<32>(id)
        .map(ContentId)
        .map_err(|_| "Content ID が不正です".into())
}

pub fn eligible(capture: &Capture, now: i64) -> bool {
    !capture.long
        && !capture.archived
        && !capture
            .snoozed_until_micros
            .is_some_and(|until| until > now)
        && !capture.conflicted
        && !capture.deletion_conflict
        && (!capture.body.trim().is_empty() || capture.photo_id.is_some())
}

pub fn pending(directory: &Path) -> bool {
    directory.join(".mote-wiki-copy").join(JOURNAL).is_file()
        && !matches!(ProtectedDir::open(directory.join(".mote-wiki-copy")), Ok(dir) if matches!(load(&dir), Ok(None)))
}

fn load(directory: &ProtectedDir) -> Result<Option<Pending>, String> {
    match directory.read(JOURNAL, MAX_JOURNAL_BYTES) {
        Ok(bytes) => {
            let pending: Option<Pending> = serde_json::from_slice(&bytes)
                .map_err(|_| "Wiki 送信の記録を読み込めません".to_owned())?;
            if pending.as_ref().is_some_and(|pending| {
                pending.sources.is_empty()
                    || pending.archived > pending.sources.len()
                    || (!pending.created && pending.archived != 0)
            }) {
                return Err("Wiki 送信の進捗を読み込めません".into());
            }
            Ok(pending)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

fn record(directory: &ProtectedDir, pending: Option<&Pending>) -> Result<(), String> {
    let bytes = serde_json::to_vec(&pending).map_err(|err| err.to_string())?;
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err("選んだメモが長すぎます。件数を減らしてください".into());
    }
    directory
        .replace(JOURNAL, &bytes)
        .map_err(|err| err.to_string())
}

fn lock_journal(directory: &Path) -> Result<(ProtectedDir, File), String> {
    let path = directory.join(".mote-wiki-copy");
    let directory = match ProtectedDir::create(&path) {
        Err(err) if err.kind() == ErrorKind::AlreadyExists => ProtectedDir::open(path),
        result => result,
    }
    .map_err(|err| err.to_string())?;
    let lock = directory.lock().map_err(|err| err.to_string())?;
    Ok((directory, lock))
}

fn source_digest(capture: &Capture) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(capture.photo_id.as_deref().unwrap_or_default().as_bytes());
    hash.update([0]);
    hex(&hash.chain_update(capture.body.as_bytes()).finalize())
}

fn freeze(client_id: &str, captures: &[Capture], date: Date) -> Result<Pending, String> {
    let mut sources: Vec<_> = captures.iter().collect();
    sources.sort_by_key(|capture| (capture.created_at_micros, &capture.id));
    let mut parts = Vec::new();
    for capture in &sources {
        let label = capture
            .created_at_micros
            .and_then(|at| OffsetDateTime::from_unix_timestamp_nanos(i128::from(at) * 1_000).ok())
            .map(|utc| {
                let local = utc.to_offset(
                    time::UtcOffset::local_offset_at(utc).unwrap_or(time::UtcOffset::UTC),
                );
                format!("{:02}:{:02}", local.hour(), local.minute())
            })
            .unwrap_or_else(|| "時刻不明".into());
        let id = &capture.id;
        let mut part = format!("[[id:{id}|{label}]]");
        if !capture.body.is_empty() {
            part.push(' ');
            part.push_str(&capture.body);
        }
        if let Some(id) = &capture.photo_id {
            part.push_str(&format!("\n\n![[id:{id}]]"));
        }
        parts.push(part);
    }
    let date = date
        .format(format_description!("[year]-[month]-[day]"))
        .map_err(|err| err.to_string())?;
    let request = SaveRequest {
        request_id: RequestId(random_id().map_err(|err| format!("{err:?}"))?),
        content_id: ContentId(random_id().map_err(|err| format!("{err:?}"))?),
        command: Command::Create {
            fields: BTreeMap::from([
                (Field::Body, Value::Body(parts.join("\n\n"))),
                (Field::Kind("wiki".into()), Value::Kind(true)),
                (Field::Kind(KIND.into()), Value::Kind(true)),
                (
                    Field::Attribute {
                        namespace: "wiki".into(),
                        key: "daily-ext-date".into(),
                    },
                    Value::Attribute(AttributeValue::String(date)),
                ),
            ]),
        },
    };
    let encoded = encode_save_request(&request).map_err(|err| err.to_string())?;
    Ok(Pending {
        client_id: client_id.to_owned(),
        request: hex(&encoded),
        sources: sources.iter().map(|capture| capture.id.clone()).collect(),
        digests: sources
            .iter()
            .map(|c| (c.id.clone(), source_digest(c)))
            .collect(),
        skipped: 0,
        created: false,
        archived: 0,
    })
}

async fn current(client: &Client, id: &str) -> Result<Capture, String> {
    let view = client
        .get(content_id(id)?)
        .await
        .map_err(|err| format!("{err:?}"))?;
    Capture::from_view(&view).map_err(|err| err.to_string())
}

async fn confirmed_save(client: &Client, request: &SaveRequest) -> Result<(), String> {
    let receipt = client
        .save(request)
        .await
        .map_err(|err| format!("{err:?}"))?;
    if receipt.get("saved").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err("ノードが保存を確認しませんでした".into());
    }
    Ok(())
}

async fn archive(client: &Client, id: &str, digest: Option<&String>) -> Result<bool, String> {
    let capture = current(client, id).await?;
    if capture.conflicted || capture.deletion_conflict {
        return Err("元のメモに競合があります".into());
    }
    if capture.archived {
        return Ok(true);
    }
    if !eligible(&capture, mote::now_micros().map_err(|e| e.to_string())?)
        || digest != Some(&source_digest(&capture))
    {
        return Ok(false);
    }
    let content = content_id(id)?;
    let view = client
        .get(content)
        .await
        .map_err(|error| format!("{error:?}"))?;
    let token = view
        .get("edit_token")
        .and_then(|value| value.as_str())
        .ok_or("最新のメモを取得できません")?;
    let request = SaveRequest {
        request_id: RequestId(random_id().map_err(|err| format!("{err:?}"))?),
        content_id: content,
        command: Command::Edit {
            token: EditToken(
                unhex_bytes(token, MAX_EDIT_TOKEN_BYTES).map_err(|_| "編集トークンが不正です")?,
            ),
            fields: mote_core::archive_fields(
                true,
                Some(mote::now_micros().map_err(|err| err.to_string())?),
            )
            .map_err(|err| err.to_string())?,
        },
    };
    confirmed_save(client, &request).await?;
    let saved = current(client, id).await?;
    if !saved.archived || saved.conflicted || saved.deletion_conflict {
        return Err("アーカイブを確認できません".into());
    }
    Ok(true)
}

/// When resuming, the archive cursor advances only after the create receipt and
/// every confirmed archive are durable. The request is decoded from saved bytes.
pub async fn send(
    directory: &Path,
    client: &Client,
    client_id: &str,
    selected: Option<(&[Capture], Date)>,
) -> Result<Option<usize>, String> {
    let (journal, _lock) = lock_journal(directory)?;
    let grants = client
        .permissions()
        .await
        .map_err(|err| format!("{err:?}"))?;
    let mut pending = match (load(&journal)?, selected) {
        (Some(_), Some(_)) => return Err("保留中の Wiki 送信を再開してください".into()),
        (Some(pending), None) => pending,
        (None, None) => return Ok(None),
        (None, Some((captures, date))) => {
            if captures.is_empty() {
                return Ok(None);
            }
            if !can_copy(&grants) {
                return Err("Wiki へ送るには mote connect で再承認してください".into());
            }
            let now = mote::now_micros().map_err(|err| err.to_string())?;
            for capture in captures {
                let latest = current(client, &capture.id).await?;
                if !eligible(&latest, now)
                    || latest.body != capture.body
                    || latest.photo_id != capture.photo_id
                {
                    return Err("選んだメモの最新状態を確認してください".into());
                }
            }
            let pending = freeze(client_id, captures, date)?;
            record(&journal, Some(&pending))?;
            pending
        }
    };
    if pending.client_id != client_id {
        return Err("送信時と承認先が異なるため、Wiki への送信を再開できません".into());
    }
    if (!pending.created && !can_write(&grants, KIND))
        || (pending.archived < pending.sources.len()
            && !can_write(&grants, mote_core::CAPTURE_KIND))
    {
        return Err("Wiki 送信に必要な権限がありません".into());
    }
    if !pending.created {
        let bytes =
            unhex_bytes(&pending.request, MAX_JOURNAL_BYTES / 2).map_err(|err| err.to_string())?;
        let request = decode_save_request(&bytes).map_err(|err| err.to_string())?;
        confirmed_save(client, &request).await?;
        pending.created = true;
        record(&journal, Some(&pending))?;
    }
    for index in pending.archived..pending.sources.len() {
        let id = &pending.sources[index];
        if !archive(client, id, pending.digests.get(id)).await? {
            pending.skipped += 1;
        }
        pending.archived = index + 1;
        record(&journal, Some(&pending))?;
    }
    record(&journal, None)?;
    Ok(Some(pending.skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn freezes_one_request_in_creation_order_and_reuses_the_photo_id() {
        let mut text = Capture::from_view(&crate::fixture_view(
            1,
            "本文",
            "2026-12-04 14:32",
            false,
            None,
            false,
        ))
        .unwrap();
        text.created_at_micros = None;
        let mut photo = text.clone();
        photo.id = "b".repeat(64);
        photo.body.clear();
        photo.photo_id = Some("c".repeat(64));
        let pending = freeze(
            "client",
            &[photo.clone(), text.clone()],
            date!(2026 - 12 - 03),
        )
        .unwrap();
        assert_eq!(pending.sources, [text.id.clone(), photo.id.clone()]);
        let disk = serde_json::to_vec(&pending).unwrap();
        let restored: Pending = serde_json::from_slice(&disk).unwrap();
        assert_eq!(restored.request, pending.request);
        assert_eq!(restored.digests[&photo.id], source_digest(&photo));
        let mut edited = photo.clone();
        edited.photo_id = None;
        assert_ne!(restored.digests[&photo.id], source_digest(&edited));
        edited = text.clone();
        edited.body.push_str("編集");
        assert_ne!(restored.digests[&text.id], source_digest(&edited));
        let request =
            decode_save_request(&unhex_bytes(&restored.request, MAX_JOURNAL_BYTES).unwrap())
                .unwrap();
        let Command::Create { fields } = request.command else {
            panic!("expected create")
        };
        assert_eq!(fields[&Field::Kind(KIND.into())], Value::Kind(true));
        assert_eq!(fields[&Field::Kind("wiki".into())], Value::Kind(true));
        assert_eq!(
            fields[&Field::Attribute {
                namespace: "wiki".into(),
                key: "daily-ext-date".into()
            }],
            Value::Attribute(AttributeValue::String("2026-12-03".into())),
        );
        assert_eq!(
            fields[&Field::Body],
            Value::Body(format!(
                "[[id:{}|時刻不明]] 本文\n\n[[id:{}|時刻不明]]\n\n![[id:{}]]",
                text.id,
                photo.id,
                photo.photo_id.unwrap()
            )),
        );
    }
}
