//! Owner-only node directory access shared by the daemon and Android.
//!
//! The protection rules live in `harmion-local`; this module maps them to the
//! named files of a node and adds the small amount of parsing the runtime needs.
pub use crate::config::{
    CERTIFICATE_FILE, CONFIG_FILE, CONNECTION_FILE, DATABASE_FILE, IROH_SECRET_FILE,
    MAX_CONFIG_BYTES, MAX_SECRET_BYTES, PEER_FILE, PRIVATE_KEY_FILE,
};
use crate::{Error, Result, config::NodeConfig};
use harmion_local::ProtectedDir;
use std::{io, path::Path};

/// Retired bootstrap admin credential file. New nodes never create it; startup
/// removes it from legacy node directories after checking that it is an
/// owner-only regular file.
const LEGACY_ADMIN_SECRET_FILE: &str = "admin.secret";

/// Open an initialized node directory.
pub fn open_node(root: impl AsRef<Path>) -> Result<ProtectedDir> {
    let directory = ProtectedDir::open(root)?;
    if directory.path().join("snapshot.json").is_file() {
        return Err(Error::SnapshotDirectory);
    }
    Ok(directory)
}

pub fn read_config(directory: &ProtectedDir) -> Result<NodeConfig> {
    let bytes = directory.read(CONFIG_FILE, MAX_CONFIG_BYTES)?;
    // Older nodes persisted listener fields; they are dropped on the next write.
    let mut value: serde_json::Value = serde_json::from_slice(&bytes)?;
    if let Some(object) = value.as_object_mut() {
        object.remove("app_listen");
        object.remove("oauth_listen");
    }
    Ok(serde_json::from_value(value)?)
}

pub fn write_config(directory: &ProtectedDir, config: &NodeConfig) -> Result<()> {
    directory.replace(CONFIG_FILE, &serde_json::to_vec(config)?)?;
    Ok(())
}

/// The database and every SQLite sidecar must stay owner-only. A sidecar
/// created by an older run at 0644 would otherwise leak data.
pub fn verify_database_files(directory: &ProtectedDir) -> io::Result<()> {
    directory.verify_file(DATABASE_FILE)?;
    for sidecar in ["node.db-wal", "node.db-shm", "node.db-journal"] {
        match directory.verify_file(sidecar) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Create an empty database file with mode 0600 before SQLite opens it.
/// Otherwise SQLite creates 0644 under a permissive umask and the next open
/// fails the owner-only check.
pub fn create_database_file(directory: &ProtectedDir) -> Result<()> {
    directory.write_new(DATABASE_FILE, &[])?;
    Ok(())
}

pub fn read_secret<const N: usize>(
    directory: &ProtectedDir,
    file: &'static str,
) -> Result<[u8; N]> {
    let bytes = directory.read(file, MAX_SECRET_BYTES)?;
    bytes.try_into().map_err(|_| Error::InvalidKeyLength(file))
}

pub fn tls_identity(directory: &ProtectedDir) -> Result<harmion_net_native::tls::TlsIdentity> {
    Ok(harmion_net_native::tls::TlsIdentity::from_der(
        directory.read(CERTIFICATE_FILE, MAX_SECRET_BYTES)?,
        directory.read(PRIVATE_KEY_FILE, MAX_SECRET_BYTES)?,
    )?)
}

/// Remove the obsolete bootstrap admin credential file from a legacy node.
///
/// Only the node directory itself is touched and only an owner-only regular
/// file is unlinked. A missing file is fine; a symlink, directory, hard link
/// or group/other-accessible entry is refused so startup fails closed instead
/// of following or deleting an unsafe path. Removal is idempotent.
pub fn remove_legacy_admin_secret(directory: &ProtectedDir) -> Result<()> {
    directory.remove(LEGACY_ADMIN_SECRET_FILE)?;
    Ok(())
}

pub fn iroh_secret(directory: &ProtectedDir) -> Result<[u8; 32]> {
    read_secret(directory, IROH_SECRET_FILE)
}
