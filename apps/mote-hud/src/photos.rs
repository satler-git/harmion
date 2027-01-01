//! On-demand display previews. Original bytes never enter the HUD snapshot.
use anti_webui::prelude::ImageSource;
use harmion_client::{
    Client,
    protocol::{domain::ContentId, unhex},
};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageReader, Limits,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{
    collections::{HashSet, VecDeque},
    io::Cursor,
    sync::{Arc, Mutex, Weak, mpsc::Sender},
};

use crate::session::Command;

/// A short, log-safe form of a Content ID. Bodies and image bytes are never
/// logged.
pub(crate) fn safe_id(id: &str) -> &str {
    match id.get(..8) {
        Some(prefix) => prefix,
        None => id
            .char_indices()
            .nth(8)
            .map_or(id, |(index, _)| &id[..index]),
    }
}

#[derive(Clone)]
pub struct Photo {
    pub pixels: ImageSource,
    pub width: u32,
    pub height: u32,
}

fn decode(bytes: &[u8]) -> Option<Photo> {
    // Android photo pickers can return HEIF and AVIF originals.
    if bytes.get(4..8) == Some(b"ftyp") {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let mut child = Command::new("magick")
            .args([
                "-limit",
                "time",
                "10",
                "-limit",
                "thread",
                "1",
                "-limit",
                "memory",
                "192MiB",
                "-limit",
                "map",
                "0",
                "-limit",
                "disk",
                "0",
                "HEIC:-[0]",
                "-auto-orient",
                "-thumbnail",
                "512x512>",
                "PNG32:-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut input = child.stdin.take()?;
        let output = std::thread::scope(|scope| {
            scope.spawn(move || {
                let _ = input.write_all(bytes);
            });
            child.wait_with_output()
        })
        .ok()?;
        return output
            .status
            .success()
            .then(|| decode_raster(&output.stdout))
            .flatten();
    }
    decode_raster(bytes)
}

fn decode_raster(bytes: &[u8]) -> Option<Photo> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 48_000_000 {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder)
        .ok()?
        .thumbnail(512, 512);
    image.apply_orientation(orientation);
    let rgba = image.to_rgba8();
    Some(Photo {
        width: rgba.width(),
        height: rgba.height(),
        pixels: ImageSource::rgba(rgba.width(), rgba.height(), rgba.into_raw()),
    })
}

/// The media type of the original bytes, so the clipboard offers the image
/// with the type it already has instead of re-encoding it to a preview.
fn mime_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.get(4..8) == Some(b"ftyp") {
        match bytes.get(8..12) {
            Some(b"avif" | b"avis") => Some("image/avif"),
            Some(b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1") => Some("image/heic"),
            _ => None,
        }
    } else {
        None
    }
}

/// Firefox does not expose `image/jpeg` from the Wayland clipboard to web
/// content (a paste event arrives with no items), so the clipboard gets PNG.
/// PNG originals pass through; the rest are re-encoded, and the long edge is
/// capped so a phone photo stays practical to paste.
const MAX_COPY_EDGE: u32 = 4096;
const MAX_COPY_PIXELS: u64 = 48_000_000;

/// How long a clipboard child may run before it is killed. `wl-copy` normally
/// forks and returns immediately; a stuck one must not block the UI thread (AM-6).
pub(crate) const COPY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Wait for a short-lived child, killing it once [COPY_WAIT] elapses.
pub(crate) fn wait_bounded(child: &mut std::process::Child, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => return false,
        }
    }
}

/// Copy the original image through `wl-copy`, like text copies: the HUD's
/// in-process data source would die with the surface. The pixels come from the
/// original, not the 512 px preview, but the clipboard media type is always
/// PNG for browser compatibility.
fn copy_image(bytes: &[u8]) -> bool {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let Some(png) = png_for_clipboard(bytes) else {
        return false;
    };
    match Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&png);
            }
            wait_bounded(&mut child, COPY_WAIT)
        }
        Err(_) => false,
    }
}

fn png_for_clipboard(bytes: &[u8]) -> Option<Vec<u8>> {
    match mime_type(bytes)? {
        "image/png" => Some(bytes.to_vec()),
        "image/heic" | "image/avif" => heic_to_png(bytes),
        _ => raster_to_png(bytes),
    }
}

/// ImageMagick decodes the HEIF-family originals the `image` crate cannot read.
fn heic_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("magick")
        .args([
            "-limit",
            "time",
            "30",
            "-limit",
            "thread",
            "1",
            "-limit",
            "memory",
            "192MiB",
            "-limit",
            "map",
            "0",
            "-limit",
            "disk",
            "0",
            "HEIC:-[0]",
            "-auto-orient",
            "-strip",
            "-thumbnail",
            "4096x4096>",
            "PNG32:-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let output = std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = input.write_all(bytes);
        });
        child.wait_with_output()
    })
    .ok()?;
    output.status.success().then_some(output.stdout)
}

fn raster_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_COPY_PIXELS {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    if image.width() > MAX_COPY_EDGE || image.height() > MAX_COPY_EDGE {
        image = image.thumbnail(MAX_COPY_EDGE, MAX_COPY_EDGE);
    }
    let rgba = image.to_rgba8();
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(png)
}

#[derive(Clone)]
struct Cached {
    id: String,
    binding: String,
    hash: String,
    photo: Photo,
}

pub struct Gallery {
    client: Client,
    principal: String,
    sender: Weak<Sender<Command>>,
    requested: Mutex<HashSet<String>>,
    // Only a node-confirmed, live attachment can reuse a previous preview.
    cache: Arc<Mutex<VecDeque<Cached>>>,
    shown: Mutex<VecDeque<(String, Photo)>>,
    // Failures are remembered for one gallery generation so a broken preview is
    // not requested again on every frame. A replacement gallery clears them.
    failed: Mutex<HashSet<String>>,
}

impl Gallery {
    pub fn new(
        client: Client,
        principal: String,
        sender: Weak<Sender<Command>>,
        previous: Option<&Arc<Self>>,
    ) -> Arc<Self> {
        let cache = previous
            .filter(|old| old.principal == principal)
            .map(|old| old.cache.clone())
            .unwrap_or_default();
        Arc::new(Self {
            client,
            principal,
            sender,
            requested: Default::default(),
            cache,
            shown: Default::default(),
            failed: Default::default(),
        })
    }
    pub fn preview(&self, id: &str) -> Option<Photo> {
        if let Some((_, photo)) = self.shown.lock().unwrap().iter().find(|(key, _)| key == id) {
            return Some(photo.clone());
        }
        if self.failed.lock().unwrap().contains(id) {
            return None;
        }
        let tx = self.sender.upgrade()?;
        if !self.requested.lock().unwrap().insert(id.into()) {
            return None;
        }
        if tx.send(Command::Photo(id.to_owned())).is_err() {
            // The session is gone; release the reservation so a later gallery
            // can ask again instead of leaving it stuck in flight.
            tracing::warn!(
                photo = safe_id(id),
                stage = "request",
                "cannot request the photo preview: the session is closed"
            );
            self.requested.lock().unwrap().remove(id);
        }
        None
    }
    pub async fn load(&self, id: String) {
        if !self.requested.lock().unwrap().contains(&id) {
            return;
        }
        let result = self.fetch(&id).await;
        // The reservation is released whether or not the fetch worked, so a
        // failure cannot keep the id reserved forever.
        self.requested.lock().unwrap().remove(&id);
        match result {
            Some(photo) => {
                let mut shown = self.shown.lock().unwrap();
                if shown.len() >= 40 {
                    shown.pop_front();
                }
                shown.push_back((id, photo));
            }
            None => {
                self.failed.lock().unwrap().insert(id);
            }
        }
    }
    /// Copy the attachment's original pixels (as PNG on the clipboard), not
    /// the 512 px preview.
    pub async fn copy_original(&self, id: &str) -> bool {
        let Some(bytes) = self.fetch_original(id).await else {
            return false;
        };
        // Encoding to PNG and waiting for `wl-copy` must not block the
        // single-threaded session runtime.
        tokio::task::spawn_blocking(move || copy_image(&bytes))
            .await
            .unwrap_or(false)
    }

    async fn fetch_original(&self, id: &str) -> Option<Vec<u8>> {
        let cid = match unhex(id) {
            Ok(bytes) => ContentId(bytes),
            Err(_) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "id",
                    "cannot fetch the original photo: the Content ID is invalid"
                );
                return None;
            }
        };
        let view = match self.client.get(cid).await {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "metadata",
                    %error,
                    "cannot read the photo metadata"
                );
                return None;
            }
        };
        let Some(attrs) = view
            .pointer("/content/attributes")
            .and_then(|value| value.as_array())
        else {
            tracing::warn!(
                photo = safe_id(id),
                stage = "metadata",
                "the photo metadata has no attributes"
            );
            return None;
        };
        let Some(hash) = attrs
            .iter()
            .find(|a| a["namespace"] == "attachment" && a["key"] == "hash")
            .and_then(|a| a.get("value"))
            .and_then(|value| value.as_str())
        else {
            tracing::warn!(
                photo = safe_id(id),
                stage = "metadata",
                "the photo metadata has no attachment hash"
            );
            return None;
        };
        let bytes = match self.client.open_original(cid).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "original",
                    %error,
                    "cannot fetch the original photo"
                );
                return None;
            }
        };
        use sha2::{Digest, Sha256};
        if harmion_client::protocol::hex(&Sha256::digest(&bytes)) != hash {
            tracing::warn!(
                photo = safe_id(id),
                stage = "verify",
                "the original photo hash does not match"
            );
            return None;
        }
        Some(bytes)
    }

    async fn fetch(&self, id: &str) -> Option<Photo> {
        let cid = match unhex(id) {
            Ok(bytes) => ContentId(bytes),
            Err(_) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "id",
                    "cannot fetch the photo preview: the Content ID is invalid"
                );
                return None;
            }
        };
        let view = match self.client.get(cid).await {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "metadata",
                    %error,
                    "cannot read the photo metadata"
                );
                return None;
            }
        };
        let Some(attrs) = view
            .pointer("/content/attributes")
            .and_then(|value| value.as_array())
        else {
            tracing::warn!(
                photo = safe_id(id),
                stage = "metadata",
                "the photo metadata has no attributes"
            );
            return None;
        };
        let attr = |key| {
            attrs
                .iter()
                .find(|a| a["namespace"] == "attachment" && a["key"] == key)?
                .get("value")?
                .as_str()
        };
        let Some(hash) = attr("hash") else {
            tracing::warn!(
                photo = safe_id(id),
                stage = "metadata",
                "the photo metadata has no attachment hash"
            );
            return None;
        };
        let Some(binding) = attr("binding") else {
            tracing::warn!(
                photo = safe_id(id),
                stage = "metadata",
                "the photo metadata has no attachment binding"
            );
            return None;
        };
        if let Some(hit) = self
            .cache
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == id && c.binding == binding && c.hash == hash)
        {
            return Some(hit.photo.clone());
        }
        let bytes = match self.client.open_original(cid).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "original",
                    %error,
                    "cannot fetch the original photo for the preview"
                );
                return None;
            }
        };
        // The attachment may have changed between its metadata read and the original read.
        use sha2::{Digest, Sha256};
        if harmion_client::protocol::hex(&Sha256::digest(&bytes)) != hash {
            tracing::warn!(
                photo = safe_id(id),
                stage = "verify",
                "the original photo hash does not match"
            );
            return None;
        }
        // Decoding, and for HEIF originals the `magick` child process, must not
        // block the single-threaded session runtime.
        let photo = match tokio::task::spawn_blocking(move || decode(&bytes)).await {
            Ok(Some(photo)) => photo,
            Ok(None) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "decode",
                    "cannot decode the photo preview"
                );
                return None;
            }
            Err(error) => {
                tracing::warn!(
                    photo = safe_id(id),
                    stage = "decode",
                    %error,
                    "the photo preview decoder stopped"
                );
                return None;
            }
        };
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= 40 {
            cache.pop_front();
        }
        cache.push_back(Cached {
            id: id.into(),
            binding: binding.into(),
            hash: hash.into(),
            photo: photo.clone(),
        });
        Some(photo)
    }
}

#[cfg(test)]
mod tests {
    use super::{mime_type, png_for_clipboard};
    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
    };

    #[test]
    fn original_media_types_are_sniffed_from_their_signatures() {
        assert_eq!(mime_type(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(mime_type(b"\xff\xd8\xff\xe0rest"), Some("image/jpeg"));
        assert_eq!(mime_type(b"GIF89arest"), Some("image/gif"));
        assert_eq!(mime_type(b"RIFF\0\0\0\0WEBPrest"), Some("image/webp"));
        assert_eq!(mime_type(b"\0\0\0\x18ftypheicrest"), Some("image/heic"));
        assert_eq!(mime_type(b"\0\0\0\x18ftypavifrest"), Some("image/avif"));
        assert_eq!(mime_type(b"not an image"), None);
    }

    #[test]
    fn a_png_original_reaches_the_clipboard_unchanged() {
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&[255, 0, 0, 255], 1, 1, ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(png_for_clipboard(&png), Some(png));
    }

    #[test]
    fn a_jpeg_original_is_converted_to_png() {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .write_image(&[255, 0, 0], 1, 1, ExtendedColorType::Rgb8)
            .unwrap();
        let png = png_for_clipboard(&jpeg).expect("a PNG for the clipboard");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
        let image = image::load_from_memory(&png).expect("the converted PNG");
        assert_eq!((image.width(), image.height()), (1, 1));
    }
}
