//! Link previews fetched by the HUD itself. The node never interprets a
//! Capture body: URLs are underlined and opened locally, and the first URL's
//! Open Graph metadata is cached on this machine as a discardable preview.

use super::*;
use anti_webui::prelude::{RichText, Run, rich_text, span};
use encoding_rs::Encoding;
use regex::Regex;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;
use url::Url;

const PREVIEW_CACHE_VERSION: u8 = 1;
const PREVIEW_TTL_SECS: u64 = 7 * 24 * 60 * 60;
const MAX_HTML_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Upper bound on decoded pixels for a preview image.
const MAX_IMAGE_PIXELS: u64 = 48_000_000;
const MAX_IN_FLIGHT: usize = 8;
const PREVIEW_DIR: &str = "link-previews";

pub(super) const LINK_PREVIEW_CARD_HEIGHT: f32 = 52.0;
pub(super) const LINK_PREVIEW_CARD_GAP: f32 = 6.0;

#[derive(Clone, Debug)]
pub(super) struct LinkPreview {
    pub(super) url: String,
    pub(super) title: Option<String>,
    pub(super) description: Option<String>,
    pub(super) image: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OgMeta {
    pub(super) title: Option<String>,
    pub(super) description: Option<String>,
    pub(super) image_url: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct PreviewFile {
    version: u8,
    url: String,
    fetched_at: u64,
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
}

type PreviewMap = HashMap<String, Option<Arc<LinkPreview>>>;

struct PreviewStore {
    map: SharedSignal<PreviewMap>,
    in_flight: Mutex<HashSet<String>>,
}

/// Clears [url] from the in-flight set even if the fetch thread panics.
struct InFlightRequest(String);

impl Drop for InFlightRequest {
    fn drop(&mut self) {
        preview_store()
            .in_flight
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&self.0);
    }
}

static STORE: OnceLock<PreviewStore> = OnceLock::new();
static LINK_CLICK: AtomicBool = AtomicBool::new(false);

fn preview_store() -> &'static PreviewStore {
    STORE.get_or_init(|| PreviewStore {
        map: shared_signal(HashMap::new()),
        in_flight: Mutex::new(HashSet::new()),
    })
}

/// The previews known on this device. Reading this in a view tracks changes.
pub(super) fn link_previews() -> PreviewMap {
    preview_store().map.get()
}

pub(super) fn seed_preview(url: &str, preview: Option<LinkPreview>) {
    preview_store().map.update(|map| {
        map.insert(url.to_owned(), preview.map(Arc::new));
    });
}

/// Asks a background thread for the preview of [url] unless it is cached in
/// memory, already being fetched, or the concurrency budget is full.
pub(super) fn request_link_preview(url: &str) {
    if !is_preview_url(url) {
        return;
    }
    let store = preview_store();
    if store.map.with_untracked(|map| map.contains_key(url)) {
        return;
    }
    {
        let mut in_flight = store
            .in_flight
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if in_flight.contains(url) || in_flight.len() >= MAX_IN_FLIGHT {
            return;
        }
        in_flight.insert(url.to_owned());
    }
    let url = url.to_owned();
    std::thread::spawn(move || {
        let _in_flight = InFlightRequest(url.clone());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_or_fetch(&url)));
        let preview = match result {
            Ok(preview) => preview,
            Err(_) => {
                tracing::warn!(
                    url = %url_origin(&url),
                    stage = "panic",
                    "the link preview fetch stopped unexpectedly"
                );
                None
            }
        };
        preview_store().map.update(|map| {
            map.insert(url, preview);
        });
    });
}

/// Installs the process-wide rustls crypto provider for the preview client.
///
/// `ring` is kept on purpose: the only non-deprecated alternative is moving the
/// whole build to `aws-lc-rs`, and post-quantum support is a separate decision.
/// While the dependency stays on `ring`, this deprecated entry point is the
/// only provider that can be installed. The allow is scoped to this function.
#[allow(deprecated)]
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn http_client() -> Option<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            static PROVIDER: OnceLock<()> = OnceLock::new();
            PROVIDER.get_or_init(install_crypto_provider);
            Client::builder()
                .timeout(Duration::from_secs(8))
                .connect_timeout(Duration::from_secs(4))
                .redirect(reqwest::redirect::Policy::limited(3))
                .https_only(true)
                .user_agent("Mote/0.2 (Harmion link preview)")
                .build()
                .ok()
        })
        .as_ref()
}

fn cache_dir() -> Option<PathBuf> {
    let mut dir = mote::state_dir().ok()?;
    ensure_private_dir(&dir)?;
    dir.push(PREVIEW_DIR);
    ensure_private_dir(&dir)?;
    Some(dir)
}

fn ensure_private_dir(dir: &std::path::Path) -> Option<()> {
    std::fs::create_dir_all(dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Some(())
}

fn preview_key(url: &str) -> String {
    harmion_client::protocol::hex(&Sha256::digest(url.as_bytes()))
}

/// The scheme and host only: preview logs must never carry a path, query,
/// fragment, or userinfo.
fn url_origin(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => match parsed.host_str() {
            Some(host) => format!("{}://{host}", parsed.scheme()),
            None => parsed.scheme().to_owned(),
        },
        Err(_) => "invalid".to_owned(),
    }
}

fn load_or_fetch(url: &str) -> Option<Arc<LinkPreview>> {
    let dir = cache_dir();
    if let Some(dir) = &dir
        && let Some(cached) = load_cached_from(dir, url)
    {
        return Some(Arc::new(cached));
    }
    let Some(client) = http_client() else {
        tracing::warn!(
            url = %url_origin(url),
            stage = "client",
            "cannot build the link preview client"
        );
        return None;
    };
    let Some(meta) = fetch_og_meta(client, url) else {
        tracing::warn!(
            url = %url_origin(url),
            stage = "metadata",
            "cannot fetch the link preview metadata"
        );
        return None;
    };
    let image_bytes = match meta.image_url.as_deref() {
        Some(image_url) => {
            let fetched = fetch_image(client, image_url);
            if fetched.is_none() {
                tracing::warn!(
                    url = %url_origin(url),
                    stage = "image",
                    "cannot fetch the link preview image"
                );
            }
            fetched
        }
        None => None,
    };
    let image = match (&dir, image_bytes) {
        (Some(dir), Some(bytes)) => write_image(dir, url, &bytes),
        _ => None,
    };
    if meta.title.is_none() && meta.description.is_none() && image.is_none() {
        tracing::warn!(
            url = %url_origin(url),
            stage = "empty",
            "the link preview has no metadata"
        );
        return None;
    }
    let preview = LinkPreview {
        url: url.to_owned(),
        title: meta.title,
        description: meta.description,
        image,
    };
    if let Some(dir) = &dir {
        store_cached(dir, &preview);
    }
    Some(Arc::new(preview))
}

fn load_cached_from(dir: &std::path::Path, url: &str) -> Option<LinkPreview> {
    let file = dir.join(format!("{}.json", preview_key(url)));
    let bytes = std::fs::read(&file).ok()?;
    let stored: PreviewFile = serde_json::from_slice(&bytes).ok()?;
    if stored.version != PREVIEW_CACHE_VERSION || stored.url != url {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(stored.fetched_at) > PREVIEW_TTL_SECS {
        return None;
    }
    let title = stored.title.filter(|value| !value.trim().is_empty());
    let description = stored.description.filter(|value| !value.trim().is_empty());
    let image = stored
        .image
        .filter(|name| !name.contains('/') && !name.contains('\\'))
        .map(|name| dir.join(name))
        .filter(|path| path.is_file());
    if title.is_none() && description.is_none() && image.is_none() {
        return None;
    }
    Some(LinkPreview {
        url: stored.url,
        title,
        description,
        image,
    })
}

fn store_cached(dir: &std::path::Path, preview: &LinkPreview) {
    let file = PreviewFile {
        version: PREVIEW_CACHE_VERSION,
        url: preview.url.clone(),
        fetched_at: SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
        title: preview.title.clone(),
        description: preview.description.clone(),
        image: preview
            .image
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned),
    };
    let Ok(bytes) = serde_json::to_vec(&file) else {
        return;
    };
    let _ = write_private_file(
        &dir.join(format!("{}.json", preview_key(&preview.url))),
        &bytes,
    );
}

fn write_image(dir: &std::path::Path, url: &str, bytes: &[u8]) -> Option<PathBuf> {
    let file = dir.join(format!("{}.img", preview_key(url)));
    write_private_file(&file, bytes).then_some(file)
}

/// Reads at most [limit] bytes and reports whether more remained.
fn read_limited(reader: impl Read, limit: usize) -> Option<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
    }
    Some((bytes, truncated))
}

fn fetch_og_meta(client: &Client, url: &str) -> Option<OgMeta> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if let Some(content_type) = &content_type
        && !content_type.to_ascii_lowercase().contains("html")
    {
        return None;
    }
    let final_url = response.url().to_string();
    let (bytes, _) = read_limited(response, MAX_HTML_BYTES)?;
    let html = decode_html(&bytes, content_type.as_deref());
    extract_og_meta(&html, &final_url)
}

/// Whether [bytes] is an image format the HUD can decode.
fn valid_image(bytes: &[u8]) -> bool {
    let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
    else {
        return false;
    };
    if !matches!(
        reader.format(),
        Some(
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
        )
    ) {
        return false;
    }
    // The byte limit does not bound the decoded size: a small highly compressed
    // image can expand to a huge pixel buffer. Match the photo path's cap (AM-4).
    reader.into_dimensions().is_ok_and(|(width, height)| {
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS
    })
}

fn fetch_image(client: &Client, url: &str) -> Option<Vec<u8>> {
    if !is_preview_url(url) {
        return None;
    }
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    if let Some(content_type) = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        && !content_type.to_ascii_lowercase().starts_with("image/")
    {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_IMAGE_BYTES as u64)
    {
        return None;
    }
    let (bytes, truncated) = read_limited(response, MAX_IMAGE_BYTES)?;
    if truncated || !valid_image(&bytes) {
        return None;
    }
    Some(bytes)
}

// ---------------------------------------------------------------------------
// URL detection and inline links
// ---------------------------------------------------------------------------

fn is_url_delimiter(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '<' | '>'
                | '"'
                | '\''
                | '`'
                | '、'
                | '。'
                | '，'
                | '．'
                | '；'
                | '：'
                | '！'
                | '？'
                | '…'
                | '（'
                | '）'
                | '［'
                | '］'
                | '｛'
                | '｝'
                | '〈'
                | '「'
                | '」'
                | '『'
                | '』'
                | '【'
                | '】'
                | '《'
                | '》'
                | '〉'
        )
}

fn is_trailing_punctuation(character: char) -> bool {
    matches!(
        character,
        '.' | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '、'
            | '。'
            | '，'
            | '．'
            | '；'
            | '：'
            | '！'
            | '？'
            | '…'
            | '」'
            | '』'
            | '】'
            | '）'
            | '》'
            | '〉'
    )
}

fn matching_open(character: char) -> Option<char> {
    Some(match character {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        '）' => '（',
        '］' => '［',
        '｝' => '｛',
        '】' => '【',
        '》' => '《',
        '〉' => '〈',
        '」' => '「',
        '』' => '『',
        _ => return None,
    })
}

fn starts_url(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        Some(8)
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        Some(7)
    } else {
        None
    }
}

/// HTTP(S) URLs in [text], with sentence punctuation and unbalanced closing
/// brackets left outside the link.
pub(super) fn find_urls(text: &str) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let Some(scheme_len) = starts_url(rest) else {
            index += rest.chars().next().map(char::len_utf8).unwrap_or(1);
            continue;
        };
        let previous = text[..index].chars().next_back();
        if previous.is_some_and(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '/' | '_')
        }) {
            index += scheme_len;
            continue;
        }
        let mut end = index + scheme_len;
        let mut parens = 0usize;
        let mut brackets = 0usize;
        let mut braces = 0usize;
        for (offset, character) in rest[scheme_len..].char_indices() {
            if is_url_delimiter(character) {
                break;
            }
            // An unbalanced closing bracket ends the link, so text after
            // `(https://example.org)を見て` is not swallowed into the URL.
            match character {
                '(' => parens += 1,
                ')' if parens > 0 => parens -= 1,
                ')' => break,
                '[' => brackets += 1,
                ']' if brackets > 0 => brackets -= 1,
                ']' => break,
                '{' => braces += 1,
                '}' if braces > 0 => braces -= 1,
                '}' => break,
                _ => {}
            }
            end = index + scheme_len + offset + character.len_utf8();
        }
        while end > index {
            let last = text[..end].chars().next_back().expect("non-empty prefix");
            if is_trailing_punctuation(last) {
                end -= last.len_utf8();
                continue;
            }
            if let Some(open) = matching_open(last) {
                let segment = &text[index..end];
                let closing = segment.chars().filter(|&c| c == last).count();
                let opening = segment.chars().filter(|&c| c == open).count();
                if closing > opening {
                    end -= last.len_utf8();
                    continue;
                }
            }
            break;
        }
        let url = &text[index..end];
        if is_http_url(url) {
            found.push((index..end, url.to_owned()));
            index = end.max(index + 1);
        } else {
            index += scheme_len;
        }
    }
    found
}

pub(super) fn first_url(text: &str) -> Option<String> {
    find_urls(text).into_iter().next().map(|(_, url)| url)
}

pub(super) fn is_http_url(value: &str) -> bool {
    Url::parse(value)
        .map(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .unwrap_or(false)
}

fn is_preview_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    // An OGP fetch must not become an SSRF probe into the loopback or a private
    // network (AM-5). IP literals and localhost names are rejected outright.
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let domain = domain.to_ascii_lowercase();
            domain != "localhost" && !domain.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(v4)) => {
            !(v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified())
        }
        Some(url::Host::Ipv6(v6)) => {
            if v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
            {
                false
            } else if let Some(v4) = v6.to_ipv4_mapped() {
                !(v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified())
            } else {
                true
            }
        }
        None => false,
    }
}

pub(super) fn host_of(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

pub(super) fn open_url(url: &str) {
    if !is_http_url(url) {
        return;
    }
    let open = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    };
    if let Err(xdg_error) = open("xdg-open", &[url])
        && let Err(gio_error) = open("gio", &["open", url])
    {
        tracing::warn!(
            url = %url_origin(url),
            xdg_open = %xdg_error,
            gio = %gio_error,
            "cannot open the link"
        );
    }
}

fn click_link(url: &str) {
    LINK_CLICK.store(true, Ordering::SeqCst);
    open_url(url);
}

/// A link inside a row consumes the click before the row can open its capture.
pub(super) fn consume_link_click() -> bool {
    LINK_CLICK.swap(false, Ordering::SeqCst)
}

/// Body text with each URL in the accent color, underlined and clickable.
pub(super) fn rich_text_body(
    text: &str,
    size: f32,
    color: u32,
    line_height: f32,
    clickable_row: bool,
) -> RichText {
    let mut runs: Vec<Run> = Vec::new();
    let mut at = 0;
    for (range, url) in find_urls(text) {
        if range.start > at {
            runs.push(Run::Text(text[at..range.start].to_owned()));
        }
        let link = span(&text[range.clone()])
            .text_color(rgb(ACCENT))
            .underline();
        let link = if clickable_row {
            let target = url.clone();
            link.on_click(move || click_link(&target))
        } else {
            let target = url.clone();
            link.on_click(move || open_url(&target))
        };
        runs.push(Run::Span(link));
        at = range.end;
    }
    if at < text.len() {
        runs.push(Run::Text(text[at..].to_owned()));
    }
    rich_text(runs)
        .font_family(SANS)
        .text_size(size)
        .text_color(rgb(color))
        .line_height(LineHeight::Px(line_height))
}

// ---------------------------------------------------------------------------
// Open Graph parsing
// ---------------------------------------------------------------------------

fn meta_tag_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"(?is)<meta\b[^>]*>").expect("meta regex"))
}

fn attribute_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r#"(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))"#,
        )
        .expect("attribute regex")
    })
}

fn title_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"(?is)<title\b[^>]*>(.*?)</title>").expect("title regex"))
}

fn entity_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)&(?:#(x[0-9a-f]+|[0-9]+)|([a-z]+));").expect("entity regex")
    })
}

pub(super) fn decode_html_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    entity_regex()
        .replace_all(value, |captures: &regex::Captures<'_>| {
            if let Some(body) = captures.get(1).map(|capture| capture.as_str()) {
                let parsed = if body.starts_with('x') || body.starts_with('X') {
                    u32::from_str_radix(&body[1..], 16)
                } else {
                    body.parse::<u32>()
                };
                return parsed
                    .ok()
                    .filter(|code| *code > 0 && *code <= 0x10ffff)
                    .and_then(char::from_u32)
                    .map(|character| character.to_string())
                    .unwrap_or_else(|| captures[0].to_owned());
            }
            if let Some(name) = captures.get(2).map(|capture| capture.as_str()) {
                let decoded = match name.to_ascii_lowercase().as_str() {
                    "amp" => Some("&"),
                    "lt" => Some("<"),
                    "gt" => Some(">"),
                    "quot" => Some("\""),
                    "apos" => Some("'"),
                    "nbsp" => Some(" "),
                    "ndash" => Some("–"),
                    "mdash" => Some("—"),
                    "hellip" => Some("…"),
                    _ => None,
                };
                if let Some(decoded) = decoded {
                    return decoded.to_owned();
                }
            }
            captures[0].to_owned()
        })
        .into_owned()
}

fn clean_text(value: Option<String>, limit: usize) -> Option<String> {
    let collapsed = value?.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= limit {
        return Some(collapsed);
    }
    let short: String = collapsed.chars().take(limit.saturating_sub(1)).collect();
    let mut short = short.trim_end().to_owned();
    short.push('…');
    Some(short)
}

fn resolve_image_url(base_url: &str, reference: &str) -> Option<String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return None;
    }
    let resolved = if is_http_url(reference) {
        Url::parse(reference).ok()?
    } else {
        Url::parse(base_url).ok()?.join(reference).ok()?
    };
    (resolved.scheme() == "https").then(|| resolved.to_string())
}

fn meta_value(meta: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| meta.get(*key).filter(|value| !value.trim().is_empty()))
        .cloned()
}

fn tag_strip_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"<[^>]*>").expect("tag strip regex"))
}

pub(super) fn extract_og_meta(html: &str, base_url: &str) -> Option<OgMeta> {
    let mut meta: HashMap<String, String> = HashMap::new();
    for tag in meta_tag_regex().find_iter(html) {
        let mut key: Option<String> = None;
        let mut content: Option<String> = None;
        for attributes in attribute_regex().captures_iter(tag.as_str()) {
            let name = attributes[1].to_ascii_lowercase();
            let raw = attributes
                .get(2)
                .or_else(|| attributes.get(3))
                .or_else(|| attributes.get(4))
                .map(|value| value.as_str())
                .unwrap_or("");
            let value = decode_html_entities(raw);
            match name.as_str() {
                "property" | "name" => {
                    key.get_or_insert_with(|| value.trim().to_ascii_lowercase());
                }
                "content" => {
                    content.get_or_insert(value);
                }
                _ => {}
            }
        }
        if let (Some(key), Some(content)) = (key, content)
            && !meta.contains_key(&key)
        {
            meta.insert(key, content);
        }
    }
    let title_tag = title_regex().captures(html).map(|captures| {
        let stripped = tag_strip_regex().replace_all(&captures[1], "");
        decode_html_entities(&stripped)
    });
    let title = meta_value(&meta, &["og:title", "twitter:title"]).or(title_tag);
    let description = meta_value(
        &meta,
        &["og:description", "twitter:description", "description"],
    );
    let image_url = [
        "og:image",
        "og:image:secure_url",
        "twitter:image",
        "twitter:image:src",
    ]
    .iter()
    .filter_map(|key| meta.get(*key))
    .find_map(|reference| resolve_image_url(base_url, reference));
    let title = clean_text(title, 200);
    let description = clean_text(description, 500);
    if title.is_none() && description.is_none() && image_url.is_none() {
        return None;
    }
    Some(OgMeta {
        title,
        description,
        image_url,
    })
}

fn charset_label(content_type: &str) -> Option<String> {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    let captures = REGEX
        .get_or_init(|| {
            Regex::new(r#"(?i)charset\s*=\s*(?:"([^"]*)"|'([^']*)'|([a-zA-Z0-9._-]+))"#)
                .expect("charset regex")
        })
        .captures(content_type)?;
    let label = captures
        .get(1)
        .or_else(|| captures.get(2))
        .or_else(|| captures.get(3))?
        .as_str()
        .trim();
    (!label.is_empty()).then(|| label.to_owned())
}

fn meta_charset(bytes: &[u8]) -> Option<String> {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    let regex = REGEX.get_or_init(|| {
        Regex::new(r#"(?is)<meta[^>]+charset\s*=\s*["']?([a-zA-Z0-9._-]+)"#).expect("charset regex")
    });
    let head: String = bytes.iter().take(2048).map(|byte| *byte as char).collect();
    regex.captures(&head).map(|captures| captures[1].to_owned())
}

fn decode_html(bytes: &[u8], content_type: Option<&str>) -> String {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        return encoding.decode(&bytes[bom_len..]).0.into_owned();
    }
    let label = content_type
        .and_then(charset_label)
        .or_else(|| meta_charset(bytes));
    let encoding = label
        .as_deref()
        .and_then(|label| Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(bytes).0.into_owned()
}

// ---------------------------------------------------------------------------
// Preview card
// ---------------------------------------------------------------------------

fn clip_text(value: &str, max_chars: usize) -> String {
    let mut clipped: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        clipped.push('…');
    }
    clipped
}

pub(super) fn link_preview_card(preview: &LinkPreview, large: bool) -> Div {
    let target = preview.url.clone();
    let title = preview
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .or_else(|| host_of(&preview.url))
        .unwrap_or_else(|| preview.url.clone());
    let open = move |_: &PointerEvent| {
        if large {
            open_url(&target);
        } else {
            click_link(&target);
        }
    };
    if large {
        let mut card = div()
            .w_full()
            .rounded(12.0_f32)
            .bg(rgb(RAISED))
            .border(1.0_f32)
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .cursor(CursorIcon::Pointer)
            .on_click(open)
            .flex()
            .flex_col();
        if let Some(image) = preview.image.as_ref().filter(|path| path.is_file()) {
            card = card.child(
                img(ImageSource::Path(image.clone().into()))
                    .w_full()
                    .h(180.0_f32)
                    .object_fit(ObjectFit::Cover),
            );
        }
        let mut text = div()
            .px(12.0_f32)
            .py(10.0_f32)
            .flex()
            .flex_col()
            .gap(4.0_f32)
            .child(ui_text(clip_text(&title, 120), 14.5, TEXT).font_weight(FontWeight::SEMIBOLD));
        if let Some(description) = preview
            .description
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            text = text.child(ui_text(clip_text(description, 360), 12.0, TEXT_SECONDARY));
        }
        if let Some(host) = host_of(&preview.url) {
            text = text.child(ui_text(host, 10.0, TEXT_MUTED));
        }
        return card.child(text);
    }
    let mut card = div()
        .h(LINK_PREVIEW_CARD_HEIGHT)
        .w_full()
        .rounded(8.0_f32)
        .bg(rgb(RAISED))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .overflow_hidden()
        .cursor(CursorIcon::Pointer)
        .on_click(open)
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .px(8.0_f32);
    if let Some(image) = preview.image.as_ref().filter(|path| path.is_file()) {
        card = card.child(
            img(ImageSource::Path(image.clone().into()))
                .w(40.0_f32)
                .h(40.0_f32)
                .flex_none()
                .rounded(5.0_f32)
                .object_fit(ObjectFit::Cover),
        );
    }
    let mut text = div()
        .flex_1()
        .min_w(0.0_f32)
        .flex()
        .flex_col()
        .gap(1.0_f32)
        .child(ui_text(clip_text(&title, 48), 11.5, TEXT).font_weight(FontWeight::SEMIBOLD));
    if let Some(description) = preview
        .description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        text = text.child(ui_text(clip_text(description, 64), 10.5, TEXT_MUTED));
    }
    div()
        .w_full()
        .flex_none()
        .pt(LINK_PREVIEW_CARD_GAP)
        .child(card.child(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_urls_exclude_loopback_and_private_hosts() {
        assert!(is_preview_url("https://example.org/a"));
        assert!(!is_preview_url("http://example.org/a"));
        assert!(!is_preview_url("https://localhost/a"));
        assert!(!is_preview_url("https://127.0.0.1/a"));
        assert!(!is_preview_url("https://192.168.0.8/a"));
        assert!(!is_preview_url("https://[::1]/a"));
        assert!(!is_preview_url("https://[::ffff:127.0.0.1]/a"));
        assert!(!is_preview_url("https://[fd00::1]/a"));
        assert!(!is_preview_url("https://[fe80::1]/a"));
    }

    #[test]
    fn finds_urls_and_leaves_sentence_punctuation_out() {
        let text = "資料は https://example.org/docs?id=1 と、あと (https://example.net/a_(b))。最後に http://example.com/x.";
        let urls = find_urls(text);
        assert_eq!(
            urls.iter().map(|(_, url)| url.as_str()).collect::<Vec<_>>(),
            vec![
                "https://example.org/docs?id=1",
                "https://example.net/a_(b)",
                "http://example.com/x",
            ]
        );
        let (range, _) = &urls[0];
        assert_eq!(&text[range.clone()], "https://example.org/docs?id=1");
        assert_eq!(
            first_url(text).as_deref(),
            Some("https://example.org/docs?id=1")
        );
        assert_eq!(first_url("URL はありません"), None);
    }

    #[test]
    fn handles_unicode_paths_and_rejects_other_schemes() {
        assert_eq!(
            find_urls("https://example.org/記事/テスト を見て")
                .into_iter()
                .map(|(_, url)| url)
                .collect::<Vec<_>>(),
            vec!["https://example.org/記事/テスト"]
        );
        assert!(find_urls("ftp://example.org/x content://x").is_empty());
        assert!(is_http_url("https://example.org"));
        assert!(!is_http_url("https://"));
    }

    #[test]
    fn finds_urls_after_prose_punctuation_and_closing_brackets() {
        let text = "URL:https://example.org/a ...https://example.org/b \
                    (https://example.org/c)を見て ［https://example.org/d］も";
        let urls = find_urls(text);
        assert_eq!(
            urls.iter().map(|(_, url)| url.as_str()).collect::<Vec<_>>(),
            vec![
                "https://example.org/a",
                "https://example.org/b",
                "https://example.org/c",
                "https://example.org/d",
            ]
        );
    }

    #[test]
    fn reads_open_graph_with_any_attribute_order_and_entities() {
        let html = r#"
            <html><head>
              <title>Fallback &amp; title</title>
              <meta content="OG title" property="og:title">
              <meta property='og:description' content='説明&#x20;です&lt;1&gt;'>
              <meta name="og:image" content="/images/thumb.jpg">
              <meta name="description" content="ignored">
            </head></html>
        "#;
        let meta = extract_og_meta(html, "https://example.org/page").expect("metadata");
        assert_eq!(meta.title.as_deref(), Some("OG title"));
        assert_eq!(meta.description.as_deref(), Some("説明 です<1>"));
        assert_eq!(
            meta.image_url.as_deref(),
            Some("https://example.org/images/thumb.jpg")
        );
    }

    #[test]
    fn falls_back_to_twitter_and_title_tag_and_skips_insecure_images() {
        let html = r#"
            <html><head>
              <meta name="twitter:title" content="Twitter title">
              <meta name="twitter:description" content="Twitter description">
              <meta name="twitter:image" content="http://example.org/image.png">
            </head></html>
        "#;
        let meta = extract_og_meta(html, "https://example.org/page").expect("metadata");
        assert_eq!(meta.title.as_deref(), Some("Twitter title"));
        assert_eq!(meta.description.as_deref(), Some("Twitter description"));
        assert_eq!(meta.image_url, None);

        let title_only = extract_og_meta("<title>  Only title\n</title>", "https://example.org/")
            .expect("title");
        assert_eq!(title_only.title.as_deref(), Some("Only title"));
        assert_eq!(title_only.description, None);
    }

    #[test]
    fn empty_metadata_falls_back_and_secure_images_win_over_http() {
        let html = r#"
            <html><head>
              <title>Title tag</title>
              <meta property="og:title" content=" ">
              <meta name="twitter:title" content="Twitter title">
              <meta property="og:description" content="">
              <meta name="description" content="Meta description">
              <meta property="og:image" content="http://example.org/plain.png">
              <meta property="og:image:secure_url" content="/secure.png">
            </head></html>
        "#;
        let meta = extract_og_meta(html, "https://example.org/page").expect("metadata");
        assert_eq!(meta.title.as_deref(), Some("Twitter title"));
        assert_eq!(meta.description.as_deref(), Some("Meta description"));
        assert_eq!(
            meta.image_url.as_deref(),
            Some("https://example.org/secure.png")
        );
    }

    #[test]
    fn entities_are_decoded_in_one_pass() {
        assert_eq!(
            decode_html_entities("&#38;lt; &amp;lt; &lt; &#x26;gt;"),
            "&lt; &lt; < &gt;"
        );
    }

    #[test]
    fn no_metadata_means_no_card() {
        assert_eq!(
            extract_og_meta("<html><body>hello</body></html>", "https://example.org/"),
            None
        );
    }

    #[test]
    fn decoding_uses_content_type_then_meta_charset() {
        assert_eq!(
            decode_html("<p>テスト</p>".as_bytes(), Some("text/html; charset=UTF-8")),
            "<p>テスト</p>"
        );
        let sjis = encoding_rs::SHIFT_JIS
            .encode("<meta charset=\"Shift_JIS\"><title>テスト</title>")
            .0;
        assert!(decode_html(&sjis, Some("text/html")).contains("テスト"));
        assert_eq!(
            decode_html(b"<html></html>", Some("text/html; charset=no-such-charset")),
            "<html></html>"
        );
        assert_eq!(
            decode_html(b"<p>x</p>", Some("text/html; charset = \"UTF-8\"")),
            "<p>x</p>"
        );
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("<p>テスト</p>".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(decode_html(&utf16, Some("text/html; charset=UTF-8")).contains("テスト"));
    }

    #[test]
    fn bounded_reads_report_overflow() {
        assert_eq!(read_limited(&b"abcd"[..], 3), Some((b"abc".to_vec(), true)));
        assert_eq!(read_limited(&b"abc"[..], 3), Some((b"abc".to_vec(), false)));
        assert_eq!(read_limited(&b"ab"[..], 3), Some((b"ab".to_vec(), false)));
    }

    #[test]
    fn images_must_be_a_supported_format_with_valid_dimensions() {
        let image = image::RgbaImage::new(1, 1);
        let mut bytes = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut bytes);
        image
            .write_to(&mut cursor, image::ImageFormat::Png)
            .expect("encoded png");
        assert!(valid_image(&bytes));
        assert!(!valid_image(b"II*\0not-a-supported-hud-image"));
        assert!(!valid_image(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn preview_cache_round_trips_metadata_and_image() {
        let dir = std::env::temp_dir().join(format!(
            "mote-link-preview-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let preview = LinkPreview {
            url: "https://example.org/a".into(),
            title: Some("Title".into()),
            description: Some("Description".into()),
            image: write_image(&dir, "https://example.org/a", b"\x89PNG\r\n\x1a\nrest"),
        };
        store_cached(&dir, &preview);
        let loaded = load_cached_from(&dir, "https://example.org/a").expect("cached preview");
        assert_eq!(loaded.title.as_deref(), Some("Title"));
        assert_eq!(loaded.description.as_deref(), Some("Description"));
        assert_eq!(loaded.image.as_deref(), preview.image.as_deref());
        assert!(load_cached_from(&dir, "https://example.org/b").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn card_height_matches_the_row_reservation() {
        assert_eq!(LINK_PREVIEW_CARD_HEIGHT + LINK_PREVIEW_CARD_GAP, 58.0);
    }
}
