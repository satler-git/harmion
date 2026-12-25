//! Default `wiki-server` socket location shared by the server and its clients.
//!
//! The socket lives in the per-user runtime directory when one is available so
//! every local app resolves the same path. Without `XDG_RUNTIME_DIR` the M0
//! fallback path is kept.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Path used when `XDG_RUNTIME_DIR` is unavailable.
pub const FALLBACK_SOCKET: &str = "/tmp/harmion-wiki-m0.sock";

/// `$XDG_RUNTIME_DIR/harmion/wiki.sock`, or [`FALLBACK_SOCKET`] when the
/// runtime directory is unset or empty.
pub fn default_socket_path() -> PathBuf {
    runtime_socket_path(env::var_os("XDG_RUNTIME_DIR").as_deref())
}

/// Explicit `WIKI_SOCKET` override, then [`default_socket_path`].
pub fn socket_path_from_env() -> PathBuf {
    env::var_os("WIKI_SOCKET")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_socket_path)
}

/// Resolve the default path from a runtime-directory value.
pub fn runtime_socket_path(runtime_dir: Option<&OsStr>) -> PathBuf {
    match runtime_dir.filter(|value| !value.is_empty()) {
        Some(runtime_dir) => Path::new(runtime_dir).join("harmion").join("wiki.sock"),
        None => PathBuf::from(FALLBACK_SOCKET),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_directory_is_used_when_present() {
        assert_eq!(
            runtime_socket_path(Some(OsStr::new("/run/user/1000"))),
            PathBuf::from("/run/user/1000/harmion/wiki.sock")
        );
    }

    #[test]
    fn missing_or_empty_runtime_directory_falls_back() {
        assert_eq!(
            runtime_socket_path(None),
            PathBuf::from("/tmp/harmion-wiki-m0.sock")
        );
        assert_eq!(
            runtime_socket_path(Some(OsStr::new(""))),
            PathBuf::from("/tmp/harmion-wiki-m0.sock")
        );
    }
}
