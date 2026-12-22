//! Local original-byte store (CAS) for the Wiki server.
//!
//! Attachments are Content records that carry `attachment.*` attributes; the
//! bytes live separately, keyed by their SHA-256, so the record log and the
//! JSON store stay small. Files are written once and never mutated.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

/// One attachment's maximum size (attachments.md D-22).
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;

/// Where the original bytes live. The JSON store keeps them in an
/// `attachments/` directory beside the store file; the in-memory server keeps
/// them in memory so tests and fixture runs do not write to the user's cache.
///
/// The handle is cheap to clone so CAS I/O can run outside the store lock.
#[derive(Debug, Clone)]
pub enum Cas {
    Memory(Arc<Mutex<BTreeMap<String, Vec<u8>>>>),
    Files(PathBuf),
}

impl Cas {
    pub fn files(root: PathBuf) -> Self {
        Self::Files(root)
    }

    pub fn memory() -> Self {
        Self::Memory(Arc::new(Mutex::new(BTreeMap::new())))
    }

    /// Store bytes under `hash`. The hash is validated and normalized to
    /// lowercase, and the bytes must hash to it. An existing file is verified;
    /// a missing, truncated or corrupt entry is replaced.
    pub fn write(&self, hash: &str, bytes: &[u8]) -> Result<(), String> {
        let hash = normalize_hash(hash)?;
        if sha256_hex(bytes) != hash {
            return Err(format!("attachment bytes do not match hash {hash}"));
        }
        match self {
            Self::Memory(map) => {
                let mut map = map
                    .lock()
                    .map_err(|_| "attachment memory store lock poisoned".to_owned())?;
                map.insert(hash, bytes.to_vec());
                Ok(())
            }
            Self::Files(root) => write_file(root, &hash, bytes),
        }
    }

    /// Read bytes for `hash`, or `None` when this node does not have them.
    pub fn read(&self, hash: &str) -> Result<Option<Vec<u8>>, String> {
        let hash = normalize_hash(hash)?;
        match self {
            Self::Memory(map) => {
                let map = map
                    .lock()
                    .map_err(|_| "attachment memory store lock poisoned".to_owned())?;
                Ok(map.get(&hash).cloned())
            }
            Self::Files(root) => {
                let path = root.join(&hash);
                match fs::read(&path) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(format!("cannot read {}: {error}", path.display())),
                }
            }
        }
    }

    /// Every stored hash, sorted. Non-hash files (temp files, foreign names)
    /// are ignored.
    pub fn list(&self) -> Result<Vec<String>, String> {
        match self {
            Self::Memory(map) => {
                let map = map
                    .lock()
                    .map_err(|_| "attachment memory store lock poisoned".to_owned())?;
                Ok(map.keys().cloned().collect())
            }
            Self::Files(root) => {
                let entries = match fs::read_dir(root) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Ok(Vec::new());
                    }
                    Err(error) => {
                        return Err(format!("cannot read {}: {error}", root.display()));
                    }
                };
                let mut out = Vec::new();
                for entry in entries {
                    let entry = entry
                        .map_err(|error| format!("cannot read {}: {error}", root.display()))?;
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else {
                        continue;
                    };
                    if valid_hash(name) && entry.path().is_file() {
                        out.push(name.to_ascii_lowercase());
                    }
                }
                out.sort();
                out.dedup();
                Ok(out)
            }
        }
    }

    /// Remove one stored hash. Returns whether it existed.
    pub fn remove(&self, hash: &str) -> Result<bool, String> {
        let hash = normalize_hash(hash)?;
        match self {
            Self::Memory(map) => {
                let mut map = map
                    .lock()
                    .map_err(|_| "attachment memory store lock poisoned".to_owned())?;
                Ok(map.remove(&hash).is_some())
            }
            Self::Files(root) => {
                let path = root.join(&hash);
                match fs::remove_file(&path) {
                    Ok(()) => Ok(true),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                    Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
                }
            }
        }
    }
}

fn normalize_hash(hash: &str) -> Result<String, String> {
    if !valid_hash(hash) {
        return Err(format!("invalid attachment hash {hash:?}"));
    }
    Ok(hash.to_ascii_lowercase())
}

fn write_file(root: &Path, hash: &str, bytes: &[u8]) -> Result<(), String> {
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = root.join(hash);
    if let Ok(existing) = fs::read(&path)
        && existing.len() == bytes.len()
        && sha256_hex(&existing) == hash
    {
        return Ok(());
    }
    fs::create_dir_all(root)
        .map_err(|error| format!("cannot create {}: {error}", root.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("cannot restrict {}: {error}", root.display()))?;
    }
    let temp = root.join(format!(
        ".{hash}.tmp.{}.{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| format!("cannot create {}: {error}", temp.display()))?;
        file.write_all(bytes)
            .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
        file.sync_all()
            .map_err(|error| format!("cannot sync {}: {error}", temp.display()))?;
        drop(file);
        fs::rename(&temp, &path)
            .map_err(|error| format!("cannot publish attachment {}: {error}", path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Domain-separated proof that this Content's reference was created with the
/// bytes (mirrors `crates/node/src/attachments.rs`).
pub fn binding(content_id: &str, bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"harmion/original-reference/v1\0");
    // The node binds the raw 32-byte ContentId, not its hex spelling. Wiki
    // server ids are 64 hex characters, so decode them to stay compatible.
    match decode_content_id(content_id) {
        Some(id) => digest.update(id),
        None => digest.update(content_id.as_bytes()),
    }
    digest.update(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.finalize() {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn decode_content_id(id: &str) -> Option<[u8; 32]> {
    if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (index, chunk) in id.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        out[index] = (digit(chunk[0])? << 4) | digit(chunk[1])?;
    }
    Some(out)
}

pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Best-effort image dimensions from the encoded bytes. The server does not
/// decode images; this only reads the header so the attachment metadata has
/// `attachment.width` / `attachment.height` for the common formats.
pub fn image_dimensions(bytes: &[u8], media_type: &str) -> Option<(u64, u64)> {
    let media = media_type.to_ascii_lowercase();
    if media == "image/png" || bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png_dimensions(bytes);
    }
    if media == "image/gif" || bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return gif_dimensions(bytes);
    }
    if media == "image/jpeg" || bytes.starts_with(&[0xff, 0xd8]) {
        return jpeg_dimensions(bytes);
    }
    if media == "image/webp" || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")) {
        return webp_dimensions(bytes);
    }
    None
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn png_dimensions(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let width = be_u32(bytes, 16)? as u64;
    let height = be_u32(bytes, 20)? as u64;
    (width > 0 && height > 0).then_some((width, height))
}

fn gif_dimensions(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() < 10 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let width = le_u16(bytes, 6)? as u64;
    let height = le_u16(bytes, 8)? as u64;
    (width > 0 && height > 0).then_some((width, height))
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() < 4 || !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2usize;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            at += 1;
            continue;
        }
        let mut marker = bytes[at + 1];
        while marker == 0xff && at + 2 < bytes.len() {
            at += 1;
            marker = bytes[at + 1];
        }
        at += 2;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if (0xd0..=0xd7).contains(&marker) || marker == 0x01 {
            continue;
        }
        let length = be_u16(bytes, at)? as usize;
        if length < 2 || at + length > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            let height = be_u16(bytes, at + 3)? as u64;
            let width = be_u16(bytes, at + 5)? as u64;
            return (width > 0 && height > 0).then_some((width, height));
        }
        at += length;
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() < 30 || !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return None;
    }
    match bytes.get(12..16)? {
        b"VP8 " => {
            if bytes.get(23..26) != Some(&[0x9d, 0x01, 0x2a]) {
                return None;
            }
            let width = (le_u16(bytes, 26)? & 0x3fff) as u64;
            let height = (le_u16(bytes, 28)? & 0x3fff) as u64;
            (width > 0 && height > 0).then_some((width, height))
        }
        b"VP8L" => {
            if bytes.get(20) != Some(&0x2f) {
                return None;
            }
            let bits = le_u32(bytes, 21)?;
            let width = (bits & 0x3fff) as u64 + 1;
            let height = ((bits >> 14) & 0x3fff) as u64 + 1;
            Some((width, height))
        }
        b"VP8X" => {
            let width = (bytes.get(24..27)?[0] as u64)
                | ((bytes.get(24..27)?[1] as u64) << 8)
                | ((bytes.get(24..27)?[2] as u64) << 16);
            let height = (bytes.get(27..30)?[0] as u64)
                | ((bytes.get(27..30)?[1] as u64) << 8)
                | ((bytes.get(27..30)?[2] as u64) << 16);
            let width = width + 1;
            let height = height + 1;
            Some((width, height))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_image_dimensions() {
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[16..20].copy_from_slice(&320u32.to_be_bytes());
        png[20..24].copy_from_slice(&200u32.to_be_bytes());
        assert_eq!(image_dimensions(&png, "image/png"), Some((320, 200)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&64u16.to_le_bytes());
        gif.extend_from_slice(&48u16.to_le_bytes());
        gif.extend_from_slice(&[0; 8]);
        assert_eq!(image_dimensions(&gif, "image/gif"), Some((64, 48)));

        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x01, 0x2c, 0x01, 0x90, 0x03, 0x01, 0x22,
            0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01,
        ];
        assert_eq!(image_dimensions(&jpeg, "image/jpeg"), Some((400, 300)));
    }

    #[test]
    fn hashes_and_binding_are_stable() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(valid_hash(&sha256_hex(b"abc")));
        assert!(!valid_hash("abc"));
        assert_ne!(binding("a", b"abc"), binding("b", b"abc"));
    }

    #[test]
    fn binding_uses_the_raw_content_id_bytes() {
        let id = "ab".repeat(32);
        let mut expected = Sha256::new();
        expected.update(b"harmion/original-reference/v1\0");
        expected.update([0xabu8; 32]);
        expected.update(b"abc");
        let expected: String = expected
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(binding(&id, b"abc"), expected);
    }
    #[test]
    fn cas_validates_normalizes_and_replaces_corrupt_files() {
        let root = std::env::temp_dir().join(format!(
            "wiki-cas-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cas = Cas::files(root.clone());
        let bytes = b"original bytes";
        let hash = sha256_hex(bytes);

        // A malformed hash, including a traversal attempt, is rejected by both
        // read and write before touching the filesystem.
        assert!(cas.write("../escape", bytes).is_err());
        assert!(cas.read("../escape").is_err());
        assert!(cas.write("not-a-hash", bytes).is_err());
        assert!(cas.write(&hash, b"different bytes").is_err());

        // An uppercase hash is accepted and normalized to lowercase.
        cas.write(&hash.to_ascii_uppercase(), bytes).unwrap();
        assert!(root.join(&hash).is_file());
        assert_eq!(
            cas.read(&hash.to_ascii_uppercase()).unwrap().unwrap(),
            bytes
        );
        assert_eq!(cas.list().unwrap(), vec![hash.clone()]);

        // A corrupt existing file is detected and replaced.
        std::fs::write(root.join(&hash), b"corrupt").unwrap();
        cas.write(&hash, bytes).unwrap();
        assert_eq!(std::fs::read(root.join(&hash)).unwrap(), bytes);

        // The directory is owner-only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }

        assert!(cas.remove(&hash).unwrap());
        assert!(!cas.remove(&hash).unwrap());
        assert!(cas.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn memory_cas_dedupes_and_rejects_bad_hashes() {
        let cas = Cas::memory();
        let hash = sha256_hex(b"abc");
        cas.write(&hash, b"abc").unwrap();
        cas.write(&hash, b"abc").unwrap();
        assert_eq!(cas.list().unwrap(), vec![hash.clone()]);
        assert_eq!(cas.read(&hash).unwrap().unwrap(), b"abc");
        assert!(cas.read("../x").is_err());
        assert!(cas.write("../x", b"abc").is_err());
        assert!(cas.remove(&hash).unwrap());
        assert!(cas.read(&hash).unwrap().is_none());
    }
}
