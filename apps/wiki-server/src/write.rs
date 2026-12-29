//! The application save contract shared by the local stores and the node
//! backend. A request id names one logical write; a batch carries every edit
//! that must commit or fail together. Receipts deliberately carry only the
//! metadata a client needs to advance its basis, never a required Content view.

use harmion_client::protocol::unhex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use crate::error::{RpcError, RpcResult};

/// The node accepts at most 128 operations in one C-8 batch.
pub(crate) const MAX_SAVE_OPERATIONS: usize = 128;
/// Replay receipts are metadata only, but a long-lived local store still needs
/// a bound. The oldest completed writes are forgotten first.
pub(crate) const MAX_WRITE_RECEIPTS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SaveOperation {
    pub(crate) id: String,
    pub(crate) edit_token: String,
    pub(crate) body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BatchSaveRequest {
    pub(crate) request_id: String,
    pub(crate) operations: Vec<SaveOperation>,
}

impl BatchSaveRequest {
    pub(crate) fn single(request_id: String, id: String, edit_token: String, body: String) -> Self {
        Self {
            request_id,
            operations: vec![SaveOperation {
                id,
                edit_token,
                body,
            }],
        }
    }

    /// Validates the stable identity of the request and returns its key in the
    /// same canonical form used for receipts. Operations must also carry unique
    /// Content ids: a single transaction cannot edit one Content twice.
    pub(crate) fn key(&self) -> RpcResult<String> {
        if self.operations.is_empty() {
            return Err(RpcError::bad_request(
                "a save request needs at least one operation",
            ));
        }
        if self.operations.len() > MAX_SAVE_OPERATIONS {
            return Err(RpcError::bad_request(format!(
                "a save request has at most {MAX_SAVE_OPERATIONS} operations"
            )));
        }
        let bytes = unhex::<32>(&self.request_id)
            .map_err(|_| RpcError::bad_request("request_id must be 64 hex characters"))?;
        let mut seen = BTreeSet::new();
        for operation in &self.operations {
            if operation.id.is_empty() {
                return Err(RpcError::bad_request("an operation needs a Content id"));
            }
            if operation.edit_token.is_empty() {
                return Err(RpcError::bad_request(format!(
                    "operation {} needs an edit_token",
                    operation.id
                )));
            }
            if !seen.insert(&operation.id) {
                return Err(RpcError::bad_request(format!(
                    "operation {} appears more than once in one request",
                    operation.id
                )));
            }
        }
        let mut key = String::with_capacity(64);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        Ok(key)
    }

    /// Hashes the exact canonical operation list. Reusing a request id with a
    /// different token, body or ordering is a protocol error rather than a
    /// second write.
    pub(crate) fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        hash.update((self.operations.len() as u64).to_be_bytes());
        for operation in &self.operations {
            hash.update((operation.id.len() as u64).to_be_bytes());
            hash.update(operation.id.as_bytes());
            hash.update((operation.edit_token.len() as u64).to_be_bytes());
            hash.update(operation.edit_token.as_bytes());
            hash.update((operation.body.len() as u64).to_be_bytes());
            hash.update(operation.body.as_bytes());
        }
        let digest = hash.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SaveStatus {
    /// The write committed and the Content has no body conflict.
    Saved,
    /// The node accepted this write as a conflict candidate. The normal image
    /// of the Content is not necessarily this write's body.
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OperationReceipt {
    pub(crate) id: String,
    pub(crate) status: SaveStatus,
    pub(crate) rev: u64,
    pub(crate) update_id: String,
    /// The selected body version after the write. It is absent when the node
    /// omitted the view while reporting a conflict.
    pub(crate) body_update_id: Option<String>,
    pub(crate) edit_token: String,
    pub(crate) updated_at: i64,
    /// Conflict field objects in the node's vocabulary, for example
    /// `{"type":"body"}`. Unknown fields are kept for a newer node.
    pub(crate) conflicts: Vec<serde_json::Value>,
    /// The node omitted the conflict list, but the write is still conflicted.
    pub(crate) conflicts_omitted: bool,
    pub(crate) deletion_conflict: bool,
    /// The server's actual stored body for a `Saved` operation. Conflicted
    /// operations omit it because the normal body may not be this write's body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stored_body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BatchSaveReceipt {
    pub(crate) request_id: String,
    /// Position of this transaction in the server's change sequence. A replay
    /// returns the original position; it does not create another change.
    pub(crate) sequence: u64,
    pub(crate) operations: Vec<OperationReceipt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredWriteReceipt {
    pub(crate) fingerprint: String,
    pub(crate) receipt: BatchSaveReceipt,
}

impl StoredWriteReceipt {
    pub(crate) fn sequence(&self) -> u64 {
        self.receipt.sequence
    }
}

/// Keeps the newest replay records by change position. A pruned id is no
/// longer idempotent at the local store; callers with a durable node still have
/// the node's own receipt log.
pub(crate) fn prune_receipts(
    receipts: &mut std::collections::BTreeMap<String, StoredWriteReceipt>,
) {
    while receipts.len() > MAX_WRITE_RECEIPTS {
        let oldest = receipts
            .iter()
            .min_by_key(|(_, record)| record.sequence())
            .map(|(key, _)| key.clone());
        match oldest {
            Some(key) => {
                receipts.remove(&key);
            }
            None => break,
        }
    }
}

pub(crate) fn request_id_reuse(request_id: &str) -> RpcError {
    RpcError::conflict("request_id was already used for a different write").with_data(
        serde_json::json!({
            "type": "request_id_reuse",
            "request_id": request_id,
            "resolution": "start a new logical write with a fresh request_id",
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn record(sequence: u64) -> StoredWriteReceipt {
        StoredWriteReceipt {
            fingerprint: format!("{sequence}"),
            receipt: BatchSaveReceipt {
                request_id: "00".repeat(32),
                sequence,
                operations: Vec::new(),
            },
        }
    }

    #[test]
    fn a_request_key_is_canonical_and_requires_unique_contents() {
        let request = BatchSaveRequest {
            request_id: "aa".repeat(32),
            operations: vec![SaveOperation {
                id: "p-test".to_owned(),
                edit_token: "token".to_owned(),
                body: "body\n".to_owned(),
            }],
        };
        assert_eq!(request.key().unwrap(), "aa".repeat(32));
        let before = request.fingerprint();
        let mut changed = request.clone();
        changed.operations[0].body = "other\n".to_owned();
        assert_ne!(changed.fingerprint(), before);

        let mut duplicate = request;
        duplicate.operations.push(duplicate.operations[0].clone());
        assert_eq!(duplicate.key().unwrap_err().code, 400);
    }

    #[test]
    fn receipts_drop_only_the_oldest_past_the_bound() {
        let mut receipts = BTreeMap::new();
        for sequence in 1..=(MAX_WRITE_RECEIPTS as u64 + 3) {
            receipts.insert(format!("{sequence:064x}"), record(sequence));
        }
        prune_receipts(&mut receipts);
        assert_eq!(receipts.len(), MAX_WRITE_RECEIPTS);
        assert!(!receipts.contains_key(&format!("{:064x}", 1)));
        assert!(!receipts.contains_key(&format!("{:064x}", 2)));
        assert!(!receipts.contains_key(&format!("{:064x}", 3)));
        assert!(receipts.contains_key(&format!("{:064x}", MAX_WRITE_RECEIPTS as u64 + 3)));
    }
}
