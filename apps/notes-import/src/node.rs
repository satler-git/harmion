//! Owner-side writes into a stopped node database.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;

use harmion_domain::{AttributeKey, AttributeValue, ContentId, Field, Value};
use harmion_net_native::SystemHost;
use harmion_node::{
    access::Credential,
    application::{self, Host, ReadView},
    attachments,
};
use harmion_protocol::{Command, RequestId, SaveRequest, hex};
use harmion_runtime::storage;
use harmion_store_sqlite::SqliteStore;
use sha2::{Digest, Sha256};

use crate::plan::{Issue, Plan, PlannedImage, PlannedPage, SourcePlan};

pub struct Session {
    pub store: SqliteStore,
    pub credential: Credential,
    pub node_path: PathBuf,
    _lock: File,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WriteStats {
    pub planned: usize,
    pub created: usize,
    pub skipped: usize,
    pub failed: usize,
    pub would_create: usize,
}

#[derive(Debug, Default)]
pub struct SourceWrite {
    pub pages: WriteStats,
    pub images: WriteStats,
    pub issues: Vec<Issue>,
}

#[derive(Debug, Default)]
pub struct WriteReport {
    pub sources: Vec<SourceWrite>,
}

pub fn open(node: &str) -> Result<Session, String> {
    let resolved = harmion_local::resolve_node(node).map_err(|error| error.to_string())?;
    let directory = storage::open_node(&resolved)
        .map_err(|error| format!("cannot open node {}: {error}", resolved.display()))?;
    let lock = directory
        .lock()
        .map_err(|error| format!("node is in use (stop the daemon first): {error}"))?;
    storage::verify_database_files(&directory).map_err(|error| {
        format!(
            "node database files are not owner-only in {}: {error}",
            directory.path().display()
        )
    })?;
    let config = storage::read_config(&directory)
        .map_err(|error| format!("cannot read node config: {error}"))?;
    let mut store = SqliteStore::open(
        directory.path().join(storage::DATABASE_FILE),
        config
            .identity()
            .map_err(|error| format!("cannot read node identity: {error}"))?,
    )
    .map_err(|error| format!("cannot open node database: {error}"))?;
    let credential = Credential::from_bytes(
        storage::admin_secret(&directory).map_err(|error| error.to_string())?,
    );
    let host = SystemHost;
    let grants = harmion_node::access::permissions(&mut store, &credential, host.now_micros())
        .map_err(|error| format!("cannot read node permissions: {error}"))?;
    if !grants.is_administrator() {
        return Err("the node admin credential is not an administrator".into());
    }
    Ok(Session {
        store,
        credential,
        node_path: directory.path().to_path_buf(),
        _lock: lock,
    })
}

pub fn write_plan(session: &mut Session, plan: &Plan, dry_run: bool) -> WriteReport {
    let mut report = WriteReport::default();
    for source in &plan.sources {
        report.sources.push(write_source(session, source, dry_run));
    }
    report
}

fn write_source(session: &mut Session, source: &SourcePlan, dry_run: bool) -> SourceWrite {
    let mut out = SourceWrite {
        pages: WriteStats {
            planned: source.pages.len(),
            ..WriteStats::default()
        },
        images: WriteStats {
            planned: source.images.len(),
            ..WriteStats::default()
        },
        issues: Vec::new(),
    };
    for image in &source.images {
        let outcome = save_image(session, image, dry_run);
        record(&mut out.images, outcome, &image.relative, &mut out.issues);
    }
    for page in &source.pages {
        let outcome = save_page(session, page, dry_run);
        record(&mut out.pages, outcome, &page.relative, &mut out.issues);
    }
    out
}

fn record(stats: &mut WriteStats, outcome: Outcome, path: &str, issues: &mut Vec<Issue>) {
    match outcome {
        Outcome::Created => stats.created += 1,
        Outcome::WouldCreate => stats.would_create += 1,
        Outcome::Skipped => stats.skipped += 1,
        Outcome::Failed(message) => {
            stats.failed += 1;
            issues.push(Issue::new(path.to_owned(), message));
        }
    }
}

enum Outcome {
    Created,
    WouldCreate,
    Skipped,
    Failed(String),
}

fn save_page(session: &mut Session, page: &PlannedPage, dry_run: bool) -> Outcome {
    let id = match unhex_id(&page.id) {
        Some(id) => id,
        None => {
            return Outcome::Failed(format!(
                "invalid Content ID {:?} for {:?}",
                page.id, page.title
            ));
        }
    };
    let fields = page_fields(page);
    save_content(session, id, fields, false, dry_run)
}

fn save_image(session: &mut Session, image: &PlannedImage, dry_run: bool) -> Outcome {
    let id = match unhex_id(&image.id) {
        Some(id) => id,
        None => return Outcome::Failed(format!("invalid Content ID {:?}", image.id)),
    };
    let hash: [u8; 32] = Sha256::digest(&image.bytes).into();
    if hash != image.hash {
        return Outcome::Failed("image bytes do not match the planned hash".into());
    }
    let fields = image_fields(image, id);
    if dry_run {
        return save_content(session, id, fields, true, true);
    }
    // Check the Content first so an existing import never registers bytes twice.
    let mut host = SystemHost;
    match application::get(&mut session.store, &mut host, &session.credential, id) {
        Ok(view) if fields_match(&view, &fields, true) => match ensure_original(session, image) {
            Ok(()) => Outcome::Skipped,
            Err(error) => Outcome::Failed(error),
        },
        Ok(view) if view.deletion_conflict || !view.conflicts.is_empty() => {
            Outcome::Failed("existing Content is conflicted".into())
        }
        Ok(_) => Outcome::Failed("existing Content differs from the import".into()),
        Err(harmion_node::Error::NotFound) => {
            if let Err(error) = ensure_original(session, image) {
                return Outcome::Failed(error);
            }
            match save_content(session, id, fields, true, false) {
                Outcome::Created | Outcome::WouldCreate => Outcome::Created,
                failed => failed,
            }
        }
        Err(error) => Outcome::Failed(format!("cannot read existing Content: {error}")),
    }
}

fn ensure_original(session: &mut Session, image: &PlannedImage) -> Result<(), String> {
    match attachments::read(&mut session.store, &image.hash) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => attachments::register(&mut session.store, &image.bytes, None)
            .map(|_| ())
            .map_err(|error| format!("cannot register image bytes: {error}")),
        Err(error) => Err(format!("cannot verify existing image bytes: {error}")),
    }
}

fn save_content(
    session: &mut Session,
    id: ContentId,
    fields: BTreeMap<Field, Value>,
    image: bool,
    dry_run: bool,
) -> Outcome {
    let mut host = SystemHost;
    match application::get(&mut session.store, &mut host, &session.credential, id) {
        Ok(view) => {
            if view.deletion_conflict || !view.conflicts.is_empty() {
                return Outcome::Failed("existing Content is conflicted".into());
            }
            if fields_match(&view, &fields, image) {
                Outcome::Skipped
            } else {
                Outcome::Failed("existing Content differs from the import".into())
            }
        }
        Err(harmion_node::Error::NotFound) => {
            if dry_run {
                return Outcome::WouldCreate;
            }
            let request = SaveRequest {
                request_id: match host.random_bytes() {
                    Ok(bytes) => RequestId(bytes),
                    Err(error) => {
                        return Outcome::Failed(format!("cannot create request id: {error}"));
                    }
                },
                content_id: id,
                command: Command::Create { fields },
            };
            match application::save(&mut session.store, &mut host, &session.credential, &request) {
                Ok(_) => Outcome::Created,
                Err(error) => Outcome::Failed(save_error(error)),
            }
        }
        Err(error) => Outcome::Failed(format!("cannot read existing Content: {error}")),
    }
}

fn save_error(error: harmion_node::Error) -> String {
    format!("node rejected the save: {error}")
}

fn fields_match(view: &ReadView, fields: &BTreeMap<Field, Value>, image: bool) -> bool {
    for (field, value) in fields {
        match (field, value) {
            (Field::Kind(kind), Value::Kind(true)) => {
                if !view.content.kinds.contains(kind) && !(image && kind == "wiki") {
                    return false;
                }
            }
            (Field::Body, Value::Body(body)) => {
                if &view.content.body != body {
                    return false;
                }
            }
            (Field::Attribute { namespace, key }, Value::Attribute(value)) => {
                let key = AttributeKey {
                    namespace: namespace.clone(),
                    key: key.clone(),
                };
                match view.content.attributes.get(&key) {
                    Some(current) if current == value => {}
                    None if image && namespace == "attachment" && key.key == "binding" => {}
                    _ => return false,
                }
            }
            _ => return false,
        }
    }
    true
}

fn page_fields(page: &PlannedPage) -> BTreeMap<Field, Value> {
    let mut fields = BTreeMap::new();
    fields.insert(Field::Body, Value::Body(page.body.clone()));
    for kind in &page.kinds {
        fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
    }
    for (qualified, value) in &page.attributes {
        if let Some((namespace, key)) = qualified.split_once('.') {
            fields.insert(
                Field::Attribute {
                    namespace: namespace.to_owned(),
                    key: key.to_owned(),
                },
                Value::Attribute(value.clone()),
            );
        }
    }
    fields
}

fn image_fields(image: &PlannedImage, id: ContentId) -> BTreeMap<Field, Value> {
    let mut fields = BTreeMap::new();
    fields.insert(Field::Kind("attachment".to_owned()), Value::Kind(true));
    fields.insert(Field::Kind("wiki".to_owned()), Value::Kind(true));
    fields.insert(Field::Body, Value::Body(String::new()));
    fields.insert(
        attr("attachment.binding"),
        Value::Attribute(AttributeValue::String(attachments::binding(
            id,
            &image.bytes,
        ))),
    );
    fields.insert(
        attr("attachment.name"),
        Value::Attribute(AttributeValue::String(image.name.clone())),
    );
    fields.insert(
        attr("attachment.hash"),
        Value::Attribute(AttributeValue::String(hex(&image.hash))),
    );
    fields.insert(
        attr("attachment.media_type"),
        Value::Attribute(AttributeValue::String(image.media_type.clone())),
    );
    fields.insert(
        attr("attachment.size"),
        Value::Attribute(AttributeValue::Number((image.bytes.len() as i64).into())),
    );
    fields
}

fn attr(qualified: &str) -> Field {
    let (namespace, key) = qualified
        .split_once('.')
        .expect("static qualified attribute");
    Field::Attribute {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
    }
}

fn unhex_id(value: &str) -> Option<ContentId> {
    harmion_protocol::unhex::<32>(value).ok().map(ContentId)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::SourceKind;
    use crate::plan::{LinkStats, SourcePlan};
    use harmion_domain::{ClusterId, NodeId};
    use harmion_node::storage::{Identity, Store};
    use harmion_protocol::LogEpoch;

    fn session() -> Session {
        let mut store = SqliteStore::open(
            ":memory:",
            Identity {
                cluster: ClusterId([1; 32]),
                node: NodeId([2; 32]),
                epoch: LogEpoch([3; 32]),
            },
        )
        .unwrap();
        let (_, credential) =
            application::bootstrap_admin(&mut store, &mut SystemHost, i64::MAX).unwrap();
        Session {
            store,
            credential,
            node_path: PathBuf::from("memory"),
            _lock: tempfile::tempfile().unwrap(),
        }
    }

    fn plan(page_body: &str) -> Plan {
        let page_id = hex(&[0x11; 32]);
        let image_id = hex(&[0x22; 32]);
        let image_bytes = b"<svg/>".to_vec();
        let image_hash: [u8; 32] = Sha256::digest(&image_bytes).into();
        let mut attributes = BTreeMap::new();
        attributes.insert(
            "wiki.schema".to_owned(),
            AttributeValue::Number(1_i64.into()),
        );
        attributes.insert(
            "wiki.type".to_owned(),
            AttributeValue::String("page".to_owned()),
        );
        attributes.insert(
            "wiki.title".to_owned(),
            AttributeValue::String("Note".to_owned()),
        );
        Plan {
            sources: vec![SourcePlan {
                name: "vault".into(),
                kind: Some(SourceKind::Obsidian),
                pages: vec![PlannedPage {
                    id: page_id,
                    relative: "Note.md".into(),
                    title: "Note".into(),
                    body: page_body.to_owned(),
                    attributes,
                    kinds: vec!["wiki".into()],
                }],
                images: vec![PlannedImage {
                    id: image_id,
                    relative: "Attachment/pic.svg".into(),
                    name: "pic.svg".into(),
                    media_type: "image/svg+xml".into(),
                    bytes: image_bytes,
                    hash: image_hash,
                }],
                links: LinkStats::default(),
                ..SourcePlan::default()
            }],
        }
    }

    #[test]
    fn writes_page_and_attachment_and_skips_on_retry() {
        let mut session = session();
        let plan =
            plan("body ![[id:2222222222222222222222222222222222222222222222222222222222222222]]\n");
        let first = write_plan(&mut session, &plan, false);
        assert_eq!(first.sources[0].pages.created, 1);
        assert_eq!(first.sources[0].images.created, 1);
        let mut host = SystemHost;
        let page = application::get(
            &mut session.store,
            &mut host,
            &session.credential,
            ContentId([0x11; 32]),
        )
        .unwrap();
        assert_eq!(
            page.content.body,
            "body ![[id:2222222222222222222222222222222222222222222222222222222222222222]]\n"
        );
        assert!(page.content.kinds.iter().any(|kind| kind == "wiki"));
        assert_eq!(
            page.content.attributes.get(&AttributeKey {
                namespace: "wiki".into(),
                key: "title".into(),
            }),
            Some(&AttributeValue::String("Note".into()))
        );
        let image = application::get(
            &mut session.store,
            &mut host,
            &session.credential,
            ContentId([0x22; 32]),
        )
        .unwrap();
        assert!(image.content.kinds.iter().any(|kind| kind == "attachment"));
        assert_eq!(
            attachments::read(&mut session.store, &Sha256::digest(b"<svg/>").into()).unwrap(),
            Some(b"<svg/>".to_vec())
        );
        let high = session.store.transaction(|tx| tx.accepted_high()).unwrap();

        let second = write_plan(&mut session, &plan, false);
        assert_eq!(second.sources[0].pages.skipped, 1);
        assert_eq!(second.sources[0].images.skipped, 1);
        assert_eq!(
            session.store.transaction(|tx| tx.accepted_high()).unwrap(),
            high
        );
    }

    #[test]
    fn dry_run_does_not_write() {
        let mut session = session();
        let plan = plan("body\n");
        let report = write_plan(&mut session, &plan, true);
        assert_eq!(report.sources[0].pages.would_create, 1);
        assert_eq!(report.sources[0].images.would_create, 1);
        let mut host = SystemHost;
        assert!(matches!(
            application::get(
                &mut session.store,
                &mut host,
                &session.credential,
                ContentId([0x11; 32])
            ),
            Err(harmion_node::Error::NotFound)
        ));
    }
}
