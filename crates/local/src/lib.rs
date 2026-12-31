//! Native owner-only file access shared by the daemon and local SDK discovery.
//! The initial implementation supports Unix; unsupported hosts fail closed.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Root that holds named nodes, admin state and other per-user Harmion data.
pub fn node_root() -> std::io::Result<std::path::PathBuf> {
    if let Some(root) = std::env::var_os("HARMION_NODE_ROOT") {
        return Ok(std::path::PathBuf::from(root));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(std::path::PathBuf::from(home).join(".local/share/harmion"))
}

/// Accept an existing directory first, then a node name under `node_root()`.
/// A bare name such as `main` therefore works without spelling out the full
/// `~/.local/share/harmion/main` path.
pub fn resolve_node(spec: &str) -> std::io::Result<std::path::PathBuf> {
    let direct = std::path::PathBuf::from(spec);
    if direct.is_dir() {
        return Ok(direct);
    }
    let named = node_root()?.join(spec);
    if named.is_dir() {
        return Ok(named);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("node `{spec}` not found; try `harmion node list`"),
    ))
}

/// Node names are directories containing an initialized `node.json`.
pub fn list_nodes() -> std::io::Result<Vec<String>> {
    let root = node_root()?;
    let mut names = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(names),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.join("node.json").is_file()
            && let Some(name) = path.file_name().and_then(|name| name.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Per-user runtime directory holding the node sockets. It must live on a
/// local filesystem and remain owned by this user with mode 0700; the socket
/// directories are created inside it.
#[cfg(unix)]
pub fn runtime_dir() -> std::io::Result<PathBuf> {
    let path = if let Some(root) = std::env::var_os("HARMION_RUNTIME_DIR") {
        PathBuf::from(root)
    } else {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
        PathBuf::from(base).join("harmion")
    };
    ensure_private_dir(&path)?;
    Ok(path)
}

#[cfg(not(unix))]
pub fn runtime_dir() -> std::io::Result<PathBuf> {
    Err(io::Error::other(
        "runtime sockets are not implemented on this OS yet",
    ))
}

#[cfg(unix)]
fn ensure_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(invalid("runtime directory must be an owned directory"));
    }
    if metadata.mode() & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Directory for one node's sockets, named by the first 16 hex characters of
/// its Node ID. Rejects malformed ids so a named node cannot select another
/// directory.
#[cfg(unix)]
pub fn node_socket_dir(node_id_hex: &str) -> std::io::Result<PathBuf> {
    if node_id_hex.len() < 16
        || !node_id_hex.as_bytes()[..16]
            .iter()
            .all(u8::is_ascii_hexdigit)
    {
        return Err(invalid("invalid node id for socket directory"));
    }
    let dir = runtime_dir()?.join(&node_id_hex[..16]);
    ensure_private_dir(&dir)?;
    Ok(dir)
}

#[cfg(not(unix))]
pub fn node_socket_dir(_node_id_hex: &str) -> std::io::Result<PathBuf> {
    Err(io::Error::other(
        "runtime sockets are not implemented on this OS yet",
    ))
}

/// Management-plane Unix socket for a node.
pub fn management_socket(node_id_hex: &str) -> std::io::Result<PathBuf> {
    Ok(node_socket_dir(node_id_hex)?.join("management.sock"))
}

/// Local App API Unix socket for a node.
pub fn app_socket(node_id_hex: &str) -> std::io::Result<PathBuf> {
    Ok(node_socket_dir(node_id_hex)?.join("app.sock"))
}

/// Open and exclusively lock an owner-only credential lock file.
///
/// Uses `flock` on Unix so separate open file descriptions conflict even
/// within one process (two independent refresh gates sharing the same
/// directory), and across processes. The lock is released when the returned
/// file is dropped.
pub fn open_credential_lock(path: &Path) -> io::Result<File> {
    let file = options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
    }
    #[cfg(not(unix))]
    {
        file.lock()?;
    }
    Ok(file)
}

#[derive(Clone, Debug)]
pub struct ProtectedDir {
    root: PathBuf,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(unix)]
fn check(metadata: &fs::Metadata, directory: bool) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
        || (directory && !metadata.is_dir())
        || (!directory && (!metadata.is_file() || metadata.nlink() != 1))
    {
        return Err(invalid("expected an owner-only directory or regular file"));
    }
    Ok(())
}
#[cfg(not(unix))]
fn check(_: &fs::Metadata, _: bool) -> io::Result<()> {
    Err(invalid(
        "owner-only host storage is not implemented on this OS",
    ))
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    options
}

impl ProtectedDir {
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        #[cfg(not(unix))]
        return Err(invalid(
            "owner-only host storage is not implemented on this OS",
        ));
        builder.create(path.as_ref())?;
        Self::open(path)
    }
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        check(&fs::symlink_metadata(path.as_ref())?, true)?;
        Ok(Self {
            root: fs::canonicalize(path)?,
        })
    }
    pub fn path(&self) -> &Path {
        &self.root
    }
    fn file_path(&self, name: &str) -> io::Result<PathBuf> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            return Err(invalid("invalid local filename"));
        }
        check(&fs::symlink_metadata(&self.root)?, true)?;
        Ok(self.root.join(name))
    }
    pub fn verify_file(&self, name: &str) -> io::Result<()> {
        let file = options().read(true).open(self.file_path(name)?)?;
        check(&file.metadata()?, false)
    }
    pub fn read(&self, name: &str, max: usize) -> io::Result<Vec<u8>> {
        let file = options().read(true).open(self.file_path(name)?)?;
        check(&file.metadata()?, false)?;
        let mut bytes = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "local file exceeds limit",
            ));
        }
        Ok(bytes)
    }
    pub fn create_file(&self, name: &str) -> io::Result<File> {
        let file = options()
            .write(true)
            .create_new(true)
            .open(self.file_path(name)?)?;
        check(&file.metadata()?, false)?;
        Ok(file)
    }
    pub fn write_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut file = self.create_file(name)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        File::open(&self.root)?.sync_all()
    }
    pub fn replace(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let target = self.file_path(name)?;
        match fs::symlink_metadata(&target) {
            Ok(metadata) => check(&metadata, false)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
        let suffix = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let temp = format!(".{name}.{suffix}.tmp");
        self.write_new(&temp, bytes)?;
        fs::rename(self.root.join(temp), target)?;
        File::open(&self.root)?.sync_all()
    }
    /// Remove an obsolete file from this owner-only directory.
    ///
    /// A missing file is already removed. Any existing entry must pass the
    /// owner-only regular-file check before it is unlinked: a symlink,
    /// directory, group/other-accessible file or multiply-linked file is
    /// refused instead of followed or deleted. The directory is synced so a
    /// completed removal is durable.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        let target = self.file_path(name)?;
        match fs::symlink_metadata(&target) {
            Ok(metadata) => check(&metadata, false)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        File::open(&self.root)?.sync_all()
    }
    /// Keep this file alive for the entire daemon lifetime.
    pub fn lock(&self) -> io::Result<File> {
        let path = self.file_path("daemon.lock")?;
        let file = match options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                options().read(true).write(true).open(path)?
            }
            Err(e) => return Err(e),
        };
        check(&file.metadata()?, false)?;
        file.try_lock()
            .map_err(|_| io::Error::other("node is already running or cannot be locked"))?;
        Ok(file)
    }
    /// Lock an existing daemon.lock without creating it. Returns None for a
    /// static backup/snapshot that never had a live daemon lock.
    pub fn try_lock_existing(&self) -> io::Result<Option<File>> {
        let path = self.file_path("daemon.lock")?;
        let file = match options().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        check(&file.metadata()?, false)?;
        file.try_lock()
            .map_err(|_| io::Error::other("node is already running or cannot be locked"))?;
        Ok(Some(file))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("harmion-local-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn remove_accepts_a_missing_or_owner_only_regular_file() {
        let path = scratch("remove");
        let directory = ProtectedDir::open(&path).unwrap();
        directory.remove("missing").unwrap();
        directory.write_new("secret", b"bytes").unwrap();
        directory.remove("secret").unwrap();
        assert!(!path.join("secret").exists());
        directory.remove("secret").unwrap();
        let _ = fs::remove_dir_all(&path);
    }

    #[test]
    fn remove_refuses_symlinks_and_world_readable_files() {
        let path = scratch("unsafe");
        let directory = ProtectedDir::open(&path).unwrap();
        let target = path.join("target");
        fs::write(&target, b"keep").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&target, path.join("link")).unwrap();
        assert!(directory.remove("link").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");

        directory.write_new("shared", b"x").unwrap();
        fs::set_permissions(path.join("shared"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(directory.remove("shared").is_err());
        assert!(path.join("shared").exists());
        let _ = fs::remove_dir_all(&path);
    }
}
