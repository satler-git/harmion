//! Owner-only node directory access shared by the daemon and Android.
//!
//! The protection rules live in `harmion-local`; this module maps them to the
//! named files of a node and adds the small amount of parsing the runtime needs.
pub use crate::config::{
    ADMIN_SECRET_FILE, CERTIFICATE_FILE, CONFIG_FILE, CONNECTION_FILE, DATABASE_FILE,
    IROH_SECRET_FILE, MAX_CONFIG_BYTES, MAX_SECRET_BYTES, OAUTH_IDENTITY_FILE, PEER_FILE,
    PRIVATE_KEY_FILE,
};
use crate::{Error, Result, config::NodeConfig};
use harmion_local::ProtectedDir;
use harmion_net_native::tls::BrowserTls;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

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
    Ok(serde_json::from_slice(&bytes)?)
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

/// Re-sign a browser TLS leaf when less than this remains (AC-4).
const LEAF_RENEWAL_WINDOW_SECONDS: i64 = 30 * 24 * 60 * 60;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthIdentity {
    pub root_der: Vec<u8>,
    pub leaf_der: Vec<u8>,
    pub private_key_der: Vec<u8>,
    /// Absent in identities written before leaf renewal existed.
    #[serde(default)]
    pub root_key_der: Vec<u8>,
    #[serde(default)]
    pub leaf_not_after: i64,
}

/// Load the browser OAuth TLS identity, provisioning it on first use, and
/// return both the identity and its PEM trust root.
pub fn oauth_tls(directory: &ProtectedDir) -> Result<(BrowserTls, String)> {
    match directory.read(OAUTH_IDENTITY_FILE, MAX_SECRET_BYTES) {
        Ok(bytes) => {
            let identity: OAuthIdentity = serde_json::from_slice(&bytes)?;
            let mut tls = BrowserTls {
                root_der: identity.root_der,
                leaf_der: identity.leaf_der,
                private_key_der: identity.private_key_der,
                root_key_der: identity.root_key_der,
                leaf_not_after: identity.leaf_not_after,
            };
            // The leaf is short-lived and the root is not; renew in place rather
            // than let the browser start rejecting it (AC-4).
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64);
            if tls.leaf_not_after != 0
                && tls.leaf_not_after - now <= LEAF_RENEWAL_WINDOW_SECONDS
                && !tls.root_key_der.is_empty()
            {
                tls = tls.renew_leaf("OAuth")?;
                write_oauth_identity(directory, &tls, true)?;
            }
            tls.server_config()?;
            let pem = tls.root_pem();
            Ok((tls, pem))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Keep the daemon's historical label: the first four node-id bytes.
            // The config's `node_id` is a hex string, but this helper must not
            // panic on a hand-edited file: take only leading ASCII hex and stay
            // on a character boundary (SR-5).
            let label = match read_config(directory) {
                Ok(config) if config.node_id.len() >= 8 => {
                    let prefix: String = config
                        .node_id
                        .chars()
                        .take_while(|character| character.is_ascii_hexdigit())
                        .take(8)
                        .collect();
                    if prefix.len() == 8 {
                        format!("OAuth {prefix}")
                    } else {
                        "OAuth harmion".to_owned()
                    }
                }
                _ => "OAuth harmion".to_owned(),
            };
            let tls = BrowserTls::generate(&label)?;
            write_oauth_identity(directory, &tls, false)?;
            let pem = tls.root_pem();
            Ok((tls, pem))
        }
        Err(error) => Err(error.into()),
    }
}

pub fn write_oauth_identity(
    directory: &ProtectedDir,
    tls: &BrowserTls,
    replace: bool,
) -> Result<()> {
    let bytes = serde_json::to_vec(&OAuthIdentity {
        root_der: tls.root_der.clone(),
        leaf_der: tls.leaf_der.clone(),
        private_key_der: tls.private_key_der.clone(),
        root_key_der: tls.root_key_der.clone(),
        leaf_not_after: tls.leaf_not_after,
    })?;
    if replace {
        directory.replace(OAUTH_IDENTITY_FILE, &bytes)?;
    } else {
        directory.write_new(OAUTH_IDENTITY_FILE, &bytes)?;
    }
    Ok(())
}

/// Read the untyped administrative credential. Only the host process may call
/// this; it is never a response body on the App API.
pub fn admin_secret(directory: &ProtectedDir) -> Result<[u8; 32]> {
    read_secret(directory, ADMIN_SECRET_FILE)
}

pub fn iroh_secret(directory: &ProtectedDir) -> Result<[u8; 32]> {
    read_secret(directory, IROH_SECRET_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_local::ProtectedDir;

    fn now_seconds() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64)
    }

    fn read_identity(directory: &ProtectedDir) -> OAuthIdentity {
        serde_json::from_slice(
            &directory
                .read(OAUTH_IDENTITY_FILE, MAX_SECRET_BYTES)
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn an_oauth_leaf_near_expiry_is_renewed_in_place() {
        let parent =
            std::env::temp_dir().join(format!("harmion-oauth-renew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).unwrap();
        let directory = ProtectedDir::create(parent.join("state")).unwrap();

        let tls = BrowserTls::generate("OAuth test").unwrap();
        let root = tls.root_der.clone();
        write_oauth_identity(&directory, &tls, false).unwrap();

        // Make the stored leaf look one day from expiry (AC-4).
        let mut stored = read_identity(&directory);
        stored.leaf_not_after = now_seconds() + 24 * 60 * 60;
        directory
            .replace(OAUTH_IDENTITY_FILE, &serde_json::to_vec(&stored).unwrap())
            .unwrap();
        let stale_leaf = stored.leaf_der.clone();

        let (renewed, _pem) = oauth_tls(&directory).unwrap();
        assert_eq!(
            renewed.root_der, root,
            "the browser trust root must not change"
        );
        assert_ne!(renewed.leaf_der, stale_leaf, "the leaf must be re-signed");
        let persisted = read_identity(&directory);
        assert_eq!(
            persisted.leaf_der, renewed.leaf_der,
            "the renewal is persisted"
        );
        assert!(persisted.leaf_not_after > stored.leaf_not_after);
        let _ = std::fs::remove_dir_all(&parent);
    }
}
