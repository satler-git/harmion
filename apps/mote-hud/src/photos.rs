//! On-demand display previews. Original bytes never enter the HUD snapshot.
use anti_webui::prelude::ImageSource;
use harmion_client::{
    Client,
    protocol::{domain::ContentId, unhex},
};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use std::{
    collections::{HashSet, VecDeque},
    io::Cursor,
    sync::{Arc, Mutex, Weak, mpsc::Sender},
};

use crate::session::Command;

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

/// Copy the original image through `wl-copy`, like text copies: the HUD's
/// in-process data source would die with the surface. The image keeps its
/// original media type, so a 10 MiB photo is not re-encoded to a preview.
fn copy_image(bytes: &[u8]) -> bool {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let Some(mime) = mime_type(bytes) else {
        return false;
    };
    match Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(bytes);
            }
            child.wait().map(|status| status.success()).unwrap_or(false)
        }
        Err(_) => false,
    }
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
    shown: Mutex<VecDeque<(String, Option<Photo>)>>,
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
        })
    }
    pub fn preview(&self, id: &str) -> Option<Photo> {
        if let Some((_, photo)) = self.shown.lock().unwrap().iter().find(|(key, _)| key == id) {
            return photo.clone();
        }
        if let Some(tx) = self.sender.upgrade()
            && self.requested.lock().unwrap().insert(id.into())
        {
            let _ = tx.send(Command::Photo(id.into()));
        }
        None
    }
    pub async fn load(&self, id: String) {
        if !self.requested.lock().unwrap().contains(&id) {
            return;
        }
        let result = self.fetch(&id).await;
        let mut shown = self.shown.lock().unwrap();
        if shown.len() >= 40 {
            shown.pop_front();
        }
        shown.push_back((id.clone(), result));
        self.requested.lock().unwrap().remove(&id);
    }
    /// Copy the attachment's original bytes, not the 512 px preview.
    pub async fn copy_original(&self, id: &str) -> bool {
        let Some(bytes) = self.fetch_original(id).await else {
            return false;
        };
        copy_image(&bytes)
    }

    async fn fetch_original(&self, id: &str) -> Option<Vec<u8>> {
        let cid = ContentId(unhex(id).ok()?);
        let view = self.client.get(cid).await.ok()?;
        let attrs = view.pointer("/content/attributes")?.as_array()?;
        let hash = attrs
            .iter()
            .find(|a| a["namespace"] == "attachment" && a["key"] == "hash")?
            .get("value")?
            .as_str()?;
        let bytes = self.client.open_original(cid).await.ok()?;
        use sha2::{Digest, Sha256};
        (harmion_client::protocol::hex(&Sha256::digest(&bytes)) == hash).then_some(bytes)
    }

    async fn fetch(&self, id: &str) -> Option<Photo> {
        let cid = ContentId(unhex(id).ok()?);
        let view = self.client.get(cid).await.ok()?;
        let attrs = view.pointer("/content/attributes")?.as_array()?;
        let attr = |key| {
            attrs
                .iter()
                .find(|a| a["namespace"] == "attachment" && a["key"] == key)?
                .get("value")?
                .as_str()
        };
        let hash = attr("hash")?;
        let binding = attr("binding")?;
        if let Some(hit) = self
            .cache
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == id && c.binding == binding && c.hash == hash)
        {
            return Some(hit.photo.clone());
        }
        let bytes = self.client.open_original(cid).await.ok()?;
        // The attachment may have changed between its metadata read and the original read.
        use sha2::{Digest, Sha256};
        if harmion_client::protocol::hex(&Sha256::digest(&bytes)) != hash {
            return None;
        }
        let photo = decode(&bytes)?;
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
    use super::mime_type;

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
}
