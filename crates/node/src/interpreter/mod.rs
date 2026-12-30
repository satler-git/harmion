//! Local Interpreter registry, Provider session state, and invocation brokering.
//!
//! Network I/O lives in the host. These modules own validation, durable
//! registration, bounded in-memory session/invocation state, and the minimal
//! call audit metadata for one node.
pub mod invocation;
pub mod provider_session;
pub mod registry;

#[cfg(test)]
mod tests;

pub use invocation::{InvocationTable, PreparedCall};
pub use provider_session::SessionTable;

use crate::Error;
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{
    DetachReason, DetachedParams, InvocationId, ProviderDescription, ProviderId, ProviderManifest,
    ProviderStatus, ProviderSummary, decode_manifest, validate_manifest,
};
use serde::{Deserialize, Serialize};

/// Durable registration state. `manifest` is the canonical v2 manifest JSON;
/// the name and contract version are duplicated for bounded lookups.
#[derive(Clone, Debug, PartialEq)]
pub struct Registration {
    pub provider: ProviderId,
    pub app: AppId,
    pub name: String,
    pub contract_version: u32,
    pub manifest: Vec<u8>,
    pub status: ProviderStatus,
    pub created_at: i64,
    pub approved_at: Option<i64>,
}
impl Registration {
    pub fn decoded(&self) -> Result<ProviderManifest, Error> {
        let (manifest, _) = decode_manifest(&self.manifest)?;
        if manifest.name != self.name || manifest.contract_version != self.contract_version {
            return Err(Error::CorruptLog);
        }
        Ok(manifest)
    }
    /// Current canonical `manifest_digest` of the stored manifest.
    pub fn manifest_digest(&self) -> Result<String, Error> {
        let (manifest, digest) = decode_manifest(&self.manifest)?;
        if manifest.name != self.name || manifest.contract_version != self.contract_version {
            return Err(Error::CorruptLog);
        }
        Ok(digest)
    }
}

/// A registration together with the owner app's OAuth client name.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderRecord {
    pub registration: Registration,
    pub owner_app_name: Option<String>,
}
impl ProviderRecord {
    pub fn summary(&self, connected: bool) -> Result<ProviderSummary, Error> {
        let manifest = self.registration.decoded()?;
        let manifest_digest = validate_manifest(&manifest)?;
        let max_concurrency = manifest.effective_max_concurrency();
        Ok(ProviderSummary {
            provider_id: self.registration.provider,
            owner_app_id: harmion_protocol::hex(&self.registration.app.0),
            owner_app_name: self.owner_app_name.clone(),
            name: self.registration.name.clone(),
            contract_version: self.registration.contract_version,
            title: manifest.title,
            description: manifest.description,
            reads: manifest.reads,
            manifest_digest,
            status: self.registration.status,
            connected,
            max_concurrency,
        })
    }
    pub fn describe(&self, connected: bool) -> Result<ProviderDescription, Error> {
        let manifest = self.registration.decoded()?;
        let manifest_digest = validate_manifest(&manifest)?;
        let max_concurrency = manifest.effective_max_concurrency();
        Ok(ProviderDescription {
            provider_id: self.registration.provider,
            owner_app_id: harmion_protocol::hex(&self.registration.app.0),
            owner_app_name: self.owner_app_name.clone(),
            name: self.registration.name.clone(),
            contract_version: self.registration.contract_version,
            title: manifest.title,
            description: manifest.description,
            reads: manifest.reads,
            manifest_digest,
            status: self.registration.status,
            connected,
            max_concurrency,
            input_schema: manifest.input_schema,
            output_schema: manifest.output_schema,
            examples: manifest.examples,
            runtime: manifest.runtime,
            approved_at: self.registration.approved_at.map(|at| at.to_string()),
        })
    }
}

/// A session/registration transition that the host must deliver to attached
/// Provider connections. `draining: false` terminates in-flight calls
/// immediately; `draining: true` keeps already-started calls until timeout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachTarget {
    pub provider: ProviderId,
    pub manifest_digest: String,
    pub reason: DetachReason,
    pub draining: bool,
}
impl DetachTarget {
    pub fn params(&self) -> DetachedParams {
        DetachedParams {
            provider_id: self.provider,
            manifest_digest: self.manifest_digest.clone(),
            reason: self.reason,
            draining: self.draining,
        }
    }
}

/// Minimal Interpreter call audit metadata (contract §2.8). Bodies, displays
/// and credentials are deliberately absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterpreterAudit {
    pub at: i64,
    pub caller_app_id: AppId,
    pub provider_id: ProviderId,
    pub name: String,
    pub owner_app_id: AppId,
    pub manifest_digest: String,
    pub invocation_id: InvocationId,
    pub status: String,
    pub duration_ms: u64,
}

pub fn manifest_bytes(manifest: &ProviderManifest) -> Result<(Vec<u8>, String), Error> {
    let digest = validate_manifest(manifest)?;
    let bytes = serde_json::to_vec(manifest).map_err(|_| Error::InvalidRequest)?;
    Ok((bytes, digest))
}
