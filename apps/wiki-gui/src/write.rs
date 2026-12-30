//! GUI-side state for logical writes to a Content.
//!
//! A [`WritePlan`] is the exact request that may be retried. Local edits made
//! after it was built stay in the buffer as a later plan. A receipt advances
//! the basis without touching the buffer's draft text, and the write log lets
//! the GUI recognise its own versions without treating them as external edits.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::io::Read as _;

use crate::source::{Conflict, ConflictField};

const MAX_BODIES: usize = 512;
const MAX_VERSIONS: usize = 512;
const PER_PAGE: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WriteBasis {
    pub(crate) edit_token: String,
    pub(crate) update_id: String,
    pub(crate) body_update_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WriteOperation {
    pub(crate) id: String,
    pub(crate) basis: WriteBasis,
    /// The body at the moment the logical write was captured. Retrying this
    /// plan must send this exact text, never the buffer's current draft.
    pub(crate) body: String,
    /// Local bookkeeping carried through the receipt; the wire request uses the
    /// edit token, not this revision.
    pub(crate) revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WritePlan {
    pub(crate) request_id: String,
    pub(crate) operations: Vec<WriteOperation>,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingWrite {
    pub(crate) plan: WritePlan,
    pub(crate) generation: u64,
    /// The worker currently owns this plan (including its internal retries).
    pub(crate) in_flight: bool,
    pub(crate) allow_conflicted: bool,
    pub(crate) allow_basis_retry: bool,
}

impl WritePlan {
    pub(crate) fn new(operations: Vec<WriteOperation>) -> Self {
        Self {
            request_id: new_request_id(),
            operations,
        }
    }

    pub(crate) fn operation(&self, id: &str) -> Option<&WriteOperation> {
        self.operations.iter().find(|operation| operation.id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WriteStatus {
    Saved,
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OperationReceipt {
    pub(crate) id: String,
    pub(crate) status: WriteStatus,
    #[serde(default)]
    pub(crate) rev: u64,
    pub(crate) update_id: String,
    #[serde(default)]
    pub(crate) body_update_id: Option<String>,
    pub(crate) edit_token: String,
    #[serde(default)]
    pub(crate) updated_at: i64,
    #[serde(default)]
    pub(crate) conflicts: Vec<Value>,
    #[serde(default)]
    pub(crate) conflicts_omitted: bool,
    #[serde(default)]
    pub(crate) deletion_conflict: bool,
    /// The body the server actually stored for an accepted write. A newer
    /// server sends it in the receipt so the client never has to guess the
    /// server's normalization; older servers omit it and the source falls back
    /// to its own canonical body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stored_body: Option<String>,
}

impl OperationReceipt {
    pub(crate) fn is_conflicted(&self) -> bool {
        self.status == WriteStatus::Conflicted
            || !self.conflicts.is_empty()
            || self.conflicts_omitted
            || self.deletion_conflict
    }

    /// The conflict fields in the vocabulary the existing notice understands.
    /// A body-only save still conflicts on the body when the node omitted the
    /// field list.
    pub(crate) fn conflict(&self) -> Conflict {
        let mut fields = Vec::new();
        for value in &self.conflicts {
            let field = value.get("type").and_then(Value::as_str);
            let namespace = value.get("namespace").and_then(Value::as_str);
            let key = value.get("key").and_then(Value::as_str);
            let parsed = match (field, namespace, key) {
                (Some("body"), _, _) => Some(ConflictField::Body),
                (Some("title"), _, _) => Some(ConflictField::Title),
                (Some("tags"), _, _) => Some(ConflictField::Tags),
                (Some("aliases"), _, _) => Some(ConflictField::Aliases),
                (Some("attribute"), Some("wiki"), Some("title")) => Some(ConflictField::Title),
                (Some("attribute"), Some("wiki"), Some("tags")) => Some(ConflictField::Tags),
                (Some("attribute"), Some("wiki"), Some("aliases")) => Some(ConflictField::Aliases),
                _ => None,
            };
            if let Some(parsed) = parsed
                && !fields.contains(&parsed)
            {
                fields.push(parsed);
            }
        }
        if fields.is_empty() && !self.deletion_conflict {
            fields.push(ConflictField::Body);
        }
        Conflict {
            fields,
            current_rev: self.rev,
            updated_label: "たった今".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WriteReceipt {
    pub(crate) request_id: String,
    pub(crate) sequence: u64,
    pub(crate) operations: Vec<OperationReceipt>,
}

impl WriteReceipt {
    pub(crate) fn operation(&self, id: &str) -> Option<&OperationReceipt> {
        self.operations.iter().find(|operation| operation.id == id)
    }

    pub(crate) fn operation_mut(&mut self, id: &str) -> Option<&mut OperationReceipt> {
        self.operations
            .iter_mut()
            .find(|operation| operation.id == id)
    }
}

#[derive(Clone, Debug, Default)]
struct Window {
    bodies: VecDeque<String>,
    versions: VecDeque<String>,
    body_versions: VecDeque<String>,
}

type WriteKey = (String, String);

/// Bounded per-connection, per-Content records of this GUI's own writes.
///
/// The key includes the source identity so switching between a local server
/// and a node never makes one backend's versions look like the other's.
#[derive(Default)]
pub(crate) struct WriteLog {
    windows: BTreeMap<WriteKey, Window>,
    body_order: VecDeque<(WriteKey, String)>,
    version_order: VecDeque<(WriteKey, String)>,
    body_version_order: VecDeque<(WriteKey, String)>,
}

impl WriteLog {
    pub(crate) fn record_body(&mut self, connection: &str, id: &str, body: &str) {
        let key = (connection.to_owned(), id.to_owned());
        let fingerprint = body_fingerprint(body);
        self.insert_body(key, fingerprint);
    }

    pub(crate) fn record_version(&mut self, connection: &str, id: &str, version: &str) {
        if version.is_empty() {
            return;
        }
        let key = (connection.to_owned(), id.to_owned());
        self.insert_version(key, version.to_owned());
    }

    pub(crate) fn record_body_version(&mut self, connection: &str, id: &str, version: &str) {
        if version.is_empty() {
            return;
        }
        let key = (connection.to_owned(), id.to_owned());
        self.insert_body_version(key, version.to_owned());
    }

    pub(crate) fn is_own_body(&self, connection: &str, id: &str, body: &str) -> bool {
        let key = (connection.to_owned(), id.to_owned());
        self.windows
            .get(&key)
            .is_some_and(|window| window.bodies.contains(&body_fingerprint(body)))
    }

    pub(crate) fn is_own_version(
        &self,
        connection: &str,
        id: &str,
        update_id: &str,
        body_update_id: Option<&str>,
    ) -> bool {
        let key = (connection.to_owned(), id.to_owned());
        let Some(window) = self.windows.get(&key) else {
            return false;
        };
        if !update_id.is_empty() {
            return window.versions.contains(&update_id.to_owned());
        }
        body_update_id.is_some_and(|version| {
            !version.is_empty()
                && (window.versions.contains(&version.to_owned())
                    || window.body_versions.contains(&version.to_owned()))
        })
    }

    /// Whether a Content change is this GUI's own write. A newer server
    /// payload has a real `update_id`, and only that version identifies the
    /// whole change: a title-only write keeps the old `body_update_id`, so
    /// matching that (or the unchanged body) would mistake another writer's
    /// title change for our own echo. The body forms are legacy fallbacks for
    /// payloads without an `update_id`.
    pub(crate) fn is_own_content(
        &self,
        connection: &str,
        id: &str,
        update_id: &str,
        body_update_id: Option<&str>,
        body: &str,
    ) -> bool {
        if !update_id.is_empty() {
            return self.is_own_version(connection, id, update_id, None);
        }
        self.is_own_version(connection, id, "", body_update_id)
            || self.is_own_body(connection, id, body)
    }

    fn insert_body(&mut self, key: WriteKey, value: String) {
        let entry = (key.clone(), value.clone());
        self.body_order.retain(|existing| existing != &entry);
        self.body_order.push_back(entry);
        let window = self.windows.entry(key).or_default();
        window.bodies.retain(|existing| existing != &value);
        window.bodies.push_back(value);
        while window.bodies.len() > PER_PAGE {
            window.bodies.pop_front();
        }
        while self.body_order.len() > MAX_BODIES {
            if let Some((old_key, old_value)) = self.body_order.pop_front()
                && let Some(old_window) = self.windows.get_mut(&old_key)
            {
                old_window.bodies.retain(|existing| existing != &old_value);
            }
        }
        self.prune_empty();
    }

    fn insert_version(&mut self, key: WriteKey, value: String) {
        let entry = (key.clone(), value.clone());
        self.version_order.retain(|existing| existing != &entry);
        self.version_order.push_back(entry);
        let window = self.windows.entry(key).or_default();
        window.versions.retain(|existing| existing != &value);
        window.versions.push_back(value);
        while window.versions.len() > PER_PAGE {
            window.versions.pop_front();
        }
        while self.version_order.len() > MAX_VERSIONS {
            if let Some((old_key, old_value)) = self.version_order.pop_front()
                && let Some(old_window) = self.windows.get_mut(&old_key)
            {
                old_window
                    .versions
                    .retain(|existing| existing != &old_value);
            }
        }
        self.prune_empty();
    }

    fn insert_body_version(&mut self, key: WriteKey, value: String) {
        let entry = (key.clone(), value.clone());
        self.body_version_order
            .retain(|existing| existing != &entry);
        self.body_version_order.push_back(entry);
        let window = self.windows.entry(key).or_default();
        window.body_versions.retain(|existing| existing != &value);
        window.body_versions.push_back(value);
        while window.body_versions.len() > PER_PAGE {
            window.body_versions.pop_front();
        }
        while self.body_version_order.len() > MAX_VERSIONS {
            if let Some((old_key, old_value)) = self.body_version_order.pop_front()
                && let Some(old_window) = self.windows.get_mut(&old_key)
            {
                old_window
                    .body_versions
                    .retain(|existing| existing != &old_value);
            }
        }
        self.prune_empty();
    }

    fn prune_empty(&mut self) {
        self.windows.retain(|_, window| {
            !window.bodies.is_empty()
                || !window.versions.is_empty()
                || !window.body_versions.is_empty()
        });
    }
}

fn body_fingerprint(body: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(body.as_bytes());
    let digest = hash.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(crate) fn new_request_id() -> String {
    let mut bytes = [0u8; 32];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom")
        && file.read_exact(&mut bytes).is_ok()
    {
        return hex(&bytes);
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0)
        ^ u64::from(std::process::id())
        ^ COUNTER
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for chunk in bytes.chunks_mut(8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        chunk.copy_from_slice(&seed.to_le_bytes()[..chunk.len()]);
    }
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_write_log_is_scoped_to_the_connection_and_content() {
        let mut log = WriteLog::default();
        log.record_body("server-a", "p1", "body\n");
        log.record_version("server-a", "p1", "v1");
        assert!(log.is_own_body("server-a", "p1", "body\n"));
        assert!(log.is_own_version("server-a", "p1", "v1", None));
        assert!(!log.is_own_body("node-b", "p1", "body\n"));
        assert!(!log.is_own_version("server-a", "p2", "v1", None));
    }

    #[test]
    fn a_body_version_does_not_make_a_foreign_update_id_an_own_echo() {
        let mut log = WriteLog::default();
        log.record_body("server-a", "p1", "body\n");
        log.record_version("server-a", "p1", "u-body");
        log.record_body_version("server-a", "p1", "b-body");
        assert!(log.is_own_content("server-a", "p1", "u-body", Some("b-body"), "body\n"));
        assert!(
            !log.is_own_content("server-a", "p1", "u-foreign", Some("b-body"), "body\n"),
            "a title-only foreign change keeps our body update id but has a new update id"
        );

        // Legacy payloads without an update id may still identify themselves
        // through the body update id or the body they carry.
        assert!(log.is_own_content("server-a", "p1", "", Some("b-body"), "changed"));
        assert!(log.is_own_content("server-a", "p1", "", Some("u-body"), "changed"));
        assert!(log.is_own_content("server-a", "p1", "", None, "body\n"));
        assert!(!log.is_own_content("server-a", "p1", "", Some("b-foreign"), "changed"));
    }

    #[test]
    fn a_receipt_with_an_omitted_conflict_list_is_still_conflicted() {
        let receipt = OperationReceipt {
            id: "p1".to_owned(),
            status: WriteStatus::Saved,
            rev: 3,
            update_id: "u".to_owned(),
            body_update_id: None,
            edit_token: "t".to_owned(),
            updated_at: 0,
            conflicts: Vec::new(),
            conflicts_omitted: true,
            deletion_conflict: false,
            stored_body: None,
        };
        assert!(receipt.is_conflicted());
        assert_eq!(receipt.conflict().fields, vec![ConflictField::Body]);
    }
}
