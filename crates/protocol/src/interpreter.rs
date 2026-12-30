//! Interpreter v2 registration, discovery, call, and Provider JSON-RPC contracts.
//!
//! The registry is local to one node. Interpreter v2 is a read-only capability
//! contract: callers pass only computation `input`, and Providers read Harmion
//! through their own app credentials. Names are hierarchical and authorization
//! uses the same namespace pattern grammar for `provide_patterns` and
//! `call_patterns`.
use crate::{CodecError, decode_app_json, decode_app_json_strict, hex};
use base64::Engine;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The only Provider contract version accepted by this node.
pub const CONTRACT_VERSION: u32 = 2;

pub const MAX_NAME_BYTES: usize = 128;
pub const MAX_PROVIDER_NAME_BYTES: usize = MAX_NAME_BYTES;
pub const MAX_PATTERN_BYTES: usize = 128;
pub const MAX_PATTERNS: usize = 64;
pub const MAX_KIND_BYTES: usize = 256;

pub const MAX_CALL_BODY_BYTES: usize = 320 * 1024;
pub const MAX_INPUT_BYTES: usize = 256 * 1024;
pub const MAX_INPUT_DEPTH: usize = 128;
pub const MAX_INPUT_ITEMS: usize = 32_768;
pub const MAX_RESPONSE_DEPTH: usize = 128;
/// Bound on JSON values in a Provider `data` result. Large enough for a
/// realistic 32 MiB response while preventing nested huge arrays from
/// exhausting memory during shape validation.
pub const MAX_RESPONSE_ITEMS: usize = 262_144;

pub const MAX_MANIFEST_BYTES: usize = 160 * 1024;
pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;
pub const MAX_EXAMPLES: usize = 8;
pub const MAX_READS: usize = 64;
pub const MAX_TITLE_BYTES: usize = 128;
pub const MAX_DESCRIPTION_BYTES: usize = 2048;
pub const MAX_EXAMPLE_SUMMARY_BYTES: usize = 256;
pub const MAX_RUNTIME_INSTANCE_ID_BYTES: usize = 128;

pub const DEFAULT_MAX_CONCURRENCY: u32 = 8;
pub const MAX_PROVIDER_CONCURRENCY: u32 = 32;

/// Characters that must never be accepted in text shown to a person.
///
/// C0/C1 control characters (including ESC and newlines) can drive terminals,
/// and the Unicode bidi controls can visually reorder adjacent trusted labels.
/// The protocol rejects them at the boundary; renderers still sanitize again so
/// older stored values cannot reach a terminal unchanged.
pub fn is_unsafe_text_char(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

/// Does `value` contain a control or bidi formatting character?
pub fn contains_unsafe_text(value: &str) -> bool {
    value.chars().any(is_unsafe_text_char)
}

pub const MIN_TIMEOUT_MS: u64 = 100;
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
pub const MAX_TIMEOUT_MS: u64 = 120_000;

pub const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DISPLAYS: usize = 16;
pub const MAX_DISPLAY_ALT_BYTES: usize = 256;
pub const MAX_WATERMARK_BYTES: usize = 256;
pub const MAX_PROVIDER_ERROR_CODE_BYTES: usize = 64;
pub const MAX_PROVIDER_ERROR_MESSAGE_BYTES: usize = 1024;
pub const MAX_PROVIDER_DETAILS_BYTES: usize = 256 * 1024;

pub const MAX_WS_FRAME_BYTES: usize = 1024 * 1024;
pub const RECOMMENDED_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_RESULT_CHUNKS: usize = 160;
pub const MAX_NODE_ASSEMBLY_BUFFER_BYTES: usize = 64 * 1024 * 1024;

pub const MAX_PROVIDERS_PER_APP: usize = 64;
pub const MAX_PROVIDERS_PER_NODE: usize = 256;
pub const MAX_WATCH_WAIT_MS: u64 = 20_000;

pub const MAX_ACTIVE_INVOCATIONS: usize = 32;
pub const MAX_ACTIVE_INVOCATIONS_PER_APP: usize = 8;
pub const MAX_ACTIVE_INVOCATIONS_PER_PROVIDER: usize = MAX_PROVIDER_CONCURRENCY as usize;

pub const RPC_VERSION: &str = "2.0";
pub const RPC_ATTACH: &str = "interpreter.attach";
pub const RPC_DETACH: &str = "interpreter.detach";
pub const RPC_DETACHED: &str = "interpreter.detached";
pub const RPC_INVOKE: &str = "interpreter.invoke";
pub const RPC_RESULT_START: &str = "interpreter.result.start";
pub const RPC_RESULT_CHUNK: &str = "interpreter.result.chunk";
pub const RPC_CANCEL: &str = "interpreter.cancel";

pub const RPC_PARSE_ERROR: i64 = -32700;
pub const RPC_INVALID_REQUEST: i64 = -32600;
pub const RPC_METHOD_NOT_FOUND: i64 = -32601;
pub const RPC_INVALID_PARAMS: i64 = -32602;
pub const RPC_INTERNAL_ERROR: i64 = -32603;
/// Attach was refused because the registration is pending or superseded.
pub const RPC_NOT_APPROVED: i64 = -32010;
/// The authenticated app does not own the provider registration.
pub const RPC_PROVIDER_MISMATCH: i64 = -32011;
/// The connection already attached to this `(provider_id, manifest_digest)`.
pub const RPC_ALREADY_ATTACHED: i64 = -32012;
/// The supplied `manifest_digest` does not match the registration.
pub const RPC_DIGEST_MISMATCH: i64 = -32013;
pub const RPC_MANIFEST_DIGEST_MISMATCH: i64 = RPC_DIGEST_MISMATCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProviderId(pub [u8; 32]);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InvocationId(pub [u8; 32]);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallId(pub [u8; 32]);

macro_rules! hex_id {
    ($ty:ident) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&hex(&self.0))
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                crate::unhex(&text).map(Self).map_err(de::Error::custom)
            }
        }
    };
}
hex_id!(ProviderId);
hex_id!(InvocationId);
hex_id!(CallId);

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}
impl fmt::Display for InvocationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}
impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    Pending,
    Approved,
    Superseded,
    Unregistered,
    Revoked,
}
impl ProviderStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Superseded => "superseded",
            Self::Unregistered => "unregistered",
            Self::Revoked => "revoked",
        }
    }
    pub fn from_storage(value: i64) -> Option<Self> {
        match value {
            0 => Some(Self::Pending),
            1 => Some(Self::Approved),
            2 => Some(Self::Superseded),
            3 => Some(Self::Unregistered),
            4 => Some(Self::Revoked),
            _ => None,
        }
    }
    pub fn storage(self) -> i64 {
        match self {
            Self::Pending => 0,
            Self::Approved => 1,
            Self::Superseded => 2,
            Self::Unregistered => 3,
            Self::Revoked => 4,
        }
    }
}

/// Validate a hexadecimal 32-byte identifier or SHA-256 digest.
pub fn validate_hex32(value: &str) -> Result<(), CodecError> {
    crate::unhex::<32>(value).map(|_| ())
}

/// Validate a `manifest_digest` (lowercase SHA-256 hex, 64 characters).
pub fn validate_manifest_digest(digest: &str) -> Result<(), CodecError> {
    validate_hex32(digest)
}

fn validate_segment(segment: &str) -> Result<(), CodecError> {
    let bytes = segment.as_bytes();
    if bytes.is_empty() {
        return Err(CodecError::InvalidFieldValue);
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(CodecError::InvalidFieldValue);
    }
    if !bytes.iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    }) {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}

/// Validate a hierarchical Interpreter name (`<segment>(/<segment>)+`).
pub fn validate_provider_name(name: &str) -> Result<(), CodecError> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(CodecError::InvalidFieldValue);
    }
    let mut segments = name.split('/');
    let first = segments.next().ok_or(CodecError::InvalidFieldValue)?;
    validate_segment(first)?;
    let mut count = 1usize;
    for segment in segments {
        validate_segment(segment)?;
        count += 1;
    }
    if count < 2 {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}

/// Alias with the Interpreter v2 terminology.
pub fn validate_interpreter_name(name: &str) -> Result<(), CodecError> {
    validate_provider_name(name)
}

fn validate_pattern_prefix(prefix: &str) -> Result<(), CodecError> {
    if prefix.is_empty() {
        return Err(CodecError::InvalidFieldValue);
    }
    for segment in prefix.split('/') {
        validate_segment(segment)?;
    }
    Ok(())
}

/// Validate one namespace pattern.
///
/// Allowed forms are an individual hierarchical name, `<prefix>/*` where
/// `<prefix>` is one or more valid segments, or the universal `*`.
pub fn validate_pattern(pattern: &str) -> Result<(), CodecError> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
        return Err(CodecError::InvalidFieldValue);
    }
    if pattern == "*" {
        return Ok(());
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        return validate_pattern_prefix(prefix);
    }
    validate_provider_name(pattern)
}

/// Validate a pattern list (at most 64 patterns, no duplicates).
pub fn validate_patterns(patterns: &[String]) -> Result<(), CodecError> {
    if patterns.len() > MAX_PATTERNS {
        return Err(CodecError::TooManyItems);
    }
    let mut seen = BTreeSet::new();
    for pattern in patterns {
        validate_pattern(pattern)?;
        if !seen.insert(pattern.as_str()) {
            return Err(CodecError::Duplicate);
        }
    }
    Ok(())
}

/// Does `pattern` match the hierarchical `name`?
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    if validate_pattern(pattern).is_err() || validate_provider_name(name).is_err() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        return name.len() > prefix.len()
            && name.starts_with(prefix)
            && name.as_bytes().get(prefix.len()) == Some(&b'/');
    }
    pattern == name
}

/// Does any pattern in the set match `name`? An empty set matches nothing.
pub fn patterns_match(patterns: &[String], name: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| pattern_matches(pattern, name))
}

/// Is the set of names described by `narrower` contained in `broader`?
pub fn pattern_is_subset_of(narrower: &str, broader: &str) -> bool {
    if validate_pattern(narrower).is_err() || validate_pattern(broader).is_err() {
        return false;
    }
    if broader == "*" {
        return true;
    }
    if narrower == "*" {
        return false;
    }
    if let Some(narrow_prefix) = narrower.strip_suffix("/*") {
        let Some(broad_prefix) = broader.strip_suffix("/*") else {
            return false;
        };
        return narrow_prefix == broad_prefix
            || (narrow_prefix.len() > broad_prefix.len()
                && narrow_prefix.starts_with(broad_prefix)
                && narrow_prefix.as_bytes().get(broad_prefix.len()) == Some(&b'/'));
    }
    pattern_matches(broader, narrower)
}

/// Validate that every pattern in `narrower` is covered by `broader`.
pub fn patterns_is_subset(narrower: &[String], broader: &[String]) -> bool {
    if narrower
        .iter()
        .any(|pattern| validate_pattern(pattern).is_err())
    {
        return false;
    }
    if broader
        .iter()
        .any(|pattern| validate_pattern(pattern).is_err())
    {
        return false;
    }
    narrower.iter().all(|narrow| {
        broader
            .iter()
            .any(|broad| pattern_is_subset_of(narrow, broad))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    ExternalProcess,
    SystemwWasm,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestRuntime {
    pub kind: RuntimeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestExample {
    pub summary: String,
    pub input: Json,
}

/// Provider manifest (Interpreter v2 contract §3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderManifest {
    pub contract_version: u32,
    pub name: String,
    pub title: String,
    pub description: String,
    pub reads: Vec<String>,
    pub input_schema: Json,
    pub output_schema: Json,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub examples: Option<Vec<ManifestExample>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ManifestRuntime>,
}

impl ProviderManifest {
    /// Effective per-Provider concurrency limit (manifest value or default 8).
    pub fn effective_max_concurrency(&self) -> u32 {
        self.max_concurrency.unwrap_or(DEFAULT_MAX_CONCURRENCY)
    }
}

fn validate_manifest_text(
    value: &str,
    min_bytes: usize,
    max_bytes: usize,
) -> Result<(), CodecError> {
    if value.len() < min_bytes || value.len() > max_bytes {
        return Err(CodecError::InvalidFieldValue);
    }
    if contains_unsafe_text(value) {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}

fn validate_reads(reads: &[String]) -> Result<(), CodecError> {
    if reads.len() > MAX_READS {
        return Err(CodecError::TooManyItems);
    }
    if reads.len() == 1 && reads[0] == "*" {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    for kind in reads {
        if kind == "*"
            || kind.is_empty()
            || kind.len() > MAX_KIND_BYTES
            || contains_unsafe_text(kind)
        {
            return Err(CodecError::InvalidFieldValue);
        }
        if !seen.insert(kind.as_str()) {
            return Err(CodecError::Duplicate);
        }
    }
    Ok(())
}

fn check_json_size(value: &Json, limit: usize) -> Result<(), CodecError> {
    let bytes = serde_json::to_vec(value).map_err(|_| CodecError::InvalidJson)?;
    if bytes.len() > limit {
        Err(CodecError::TooLarge)
    } else {
        Ok(())
    }
}

fn validate_schema(schema: &Json) -> Result<(), CodecError> {
    if !schema.is_object() {
        return Err(CodecError::InvalidFieldValue);
    }
    check_json_size(schema, MAX_SCHEMA_BYTES)
}

fn validate_manifest_fields(manifest: &ProviderManifest) -> Result<(), CodecError> {
    if manifest.contract_version != CONTRACT_VERSION {
        return Err(CodecError::UnsupportedVersion(manifest.contract_version));
    }
    validate_provider_name(&manifest.name)?;
    validate_manifest_text(&manifest.title, 1, MAX_TITLE_BYTES)?;
    validate_manifest_text(&manifest.description, 1, MAX_DESCRIPTION_BYTES)?;
    validate_reads(&manifest.reads)?;
    validate_schema(&manifest.input_schema)?;
    validate_schema(&manifest.output_schema)?;
    if let Some(examples) = &manifest.examples {
        if examples.len() > MAX_EXAMPLES {
            return Err(CodecError::TooManyItems);
        }
        for example in examples {
            validate_manifest_text(&example.summary, 1, MAX_EXAMPLE_SUMMARY_BYTES)?;
        }
    }
    if let Some(max_concurrency) = manifest.max_concurrency
        && (max_concurrency == 0 || max_concurrency > MAX_PROVIDER_CONCURRENCY)
    {
        return Err(CodecError::InvalidFieldValue);
    }
    if let Some(runtime) = &manifest.runtime
        && let Some(instance_id) = &runtime.instance_id
        && (instance_id.is_empty() || instance_id.len() > MAX_RUNTIME_INSTANCE_ID_BYTES)
    {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}

fn canonicalize_json(value: Json) -> Json {
    match value {
        Json::Object(map) => {
            let mut sorted: BTreeMap<String, Json> = BTreeMap::new();
            for (key, value) in map {
                sorted.insert(key, canonicalize_json(value));
            }
            Json::Object(sorted.into_iter().collect())
        }
        Json::Array(items) => Json::Array(items.into_iter().map(canonicalize_json).collect()),
        other => other,
    }
}

fn canonical_manifest_value(manifest: &ProviderManifest) -> Result<Json, CodecError> {
    let value = serde_json::to_value(manifest).map_err(|_| CodecError::InvalidJson)?;
    Ok(canonicalize_json(value))
}

/// Compute the canonical `manifest_digest` (lowercase SHA-256 hex).
pub fn compute_manifest_digest(manifest: &ProviderManifest) -> Result<String, CodecError> {
    validate_manifest_fields(manifest)?;
    let canonical = canonical_manifest_value(manifest)?;
    let bytes = serde_json::to_vec(&canonical).map_err(|_| CodecError::InvalidJson)?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(CodecError::TooLarge);
    }
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Ok(hex(&digest))
}

/// Validate a manifest and return its canonical `manifest_digest`.
pub fn validate_manifest(manifest: &ProviderManifest) -> Result<String, CodecError> {
    compute_manifest_digest(manifest)
}

/// Decode and validate a manifest body, returning it with its digest.
pub fn decode_manifest(bytes: &[u8]) -> Result<(ProviderManifest, String), CodecError> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json_strict(bytes)?;
    let manifest: ProviderManifest =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    let digest = validate_manifest(&manifest)?;
    Ok((manifest, digest))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterResponse {
    pub provider_id: ProviderId,
    pub name: String,
    pub contract_version: u32,
    pub manifest_digest: String,
    pub status: ProviderStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnregisterRequest {
    pub provider_id: ProviderId,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnregisterResponse {
    pub unregistered: bool,
    pub provider_id: ProviderId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterpreterApproveRequest {
    pub provider_id: ProviderId,
    pub expected_manifest_digest: String,
    #[serde(default)]
    pub replace: bool,
}
pub fn validate_interpreter_approve_request(
    request: &InterpreterApproveRequest,
) -> Result<(), CodecError> {
    validate_manifest_digest(&request.expected_manifest_digest)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterpreterRevokeRequest {
    pub provider_id: ProviderId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSummary {
    pub provider_id: ProviderId,
    pub owner_app_id: String,
    #[serde(default)]
    pub owner_app_name: Option<String>,
    pub name: String,
    pub contract_version: u32,
    pub title: String,
    pub description: String,
    pub reads: Vec<String>,
    pub manifest_digest: String,
    pub status: ProviderStatus,
    pub connected: bool,
    pub max_concurrency: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderDescription {
    pub provider_id: ProviderId,
    pub owner_app_id: String,
    #[serde(default)]
    pub owner_app_name: Option<String>,
    pub name: String,
    pub contract_version: u32,
    pub title: String,
    pub description: String,
    pub reads: Vec<String>,
    pub manifest_digest: String,
    pub status: ProviderStatus,
    pub connected: bool,
    pub max_concurrency: u32,
    pub input_schema: Json,
    pub output_schema: Json,
    #[serde(default)]
    pub examples: Option<Vec<ManifestExample>>,
    #[serde(default)]
    pub runtime: Option<ManifestRuntime>,
    #[serde(default)]
    pub approved_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListResponse {
    pub watch_epoch: String,
    pub sequence: String,
    pub providers: Vec<ProviderSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescribeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<ProviderId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
pub fn validate_describe_request(request: &DescribeRequest) -> Result<(), CodecError> {
    match (&request.provider_id, &request.name) {
        (Some(_), None) => Ok(()),
        (None, Some(name)) => validate_provider_name(name),
        _ => Err(CodecError::InvalidFieldValue),
    }
}
pub fn decode_describe_request(bytes: &[u8]) -> Result<DescribeRequest, CodecError> {
    if bytes.len() > MAX_CALL_BODY_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json_strict(bytes)?;
    let request: DescribeRequest =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    validate_describe_request(&request)?;
    Ok(request)
}

fn default_watch_wait_ms() -> u64 {
    MAX_WATCH_WAIT_MS
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchRequest {
    pub watch_epoch: String,
    pub since_sequence: String,
    #[serde(default = "default_watch_wait_ms")]
    pub wait_ms: u64,
}
pub fn validate_watch_request(request: &WatchRequest) -> Result<(), CodecError> {
    validate_hex32(&request.watch_epoch)?;
    if request.since_sequence.is_empty()
        || !request
            .since_sequence
            .bytes()
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(CodecError::InvalidFieldValue);
    }
    if request.wait_ms > MAX_WATCH_WAIT_MS {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}
pub fn decode_watch_request(bytes: &[u8]) -> Result<WatchRequest, CodecError> {
    if bytes.len() > MAX_CALL_BODY_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json_strict(bytes)?;
    let request: WatchRequest =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    validate_watch_request(&request)?;
    Ok(request)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchResponse {
    pub reset_required: bool,
    pub watch_epoch: String,
    pub sequence: String,
    pub changed: bool,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_digest: Option<String>,
    #[serde(default)]
    pub input: Json,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub no_cache: bool,
}

pub fn validate_call_request(request: &CallRequest) -> Result<(), CodecError> {
    validate_provider_name(&request.provider)?;
    if let Some(invocation_id) = &request.invocation_id {
        validate_hex32(invocation_id)?;
    }
    if let Some(provider_id) = &request.provider_id {
        validate_hex32(provider_id)?;
    }
    if let Some(manifest_digest) = &request.manifest_digest {
        validate_manifest_digest(manifest_digest)?;
    }
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&request.timeout_ms) {
        return Err(CodecError::InvalidFieldValue);
    }
    validate_json_shape(&request.input)?;
    let input_bytes = serde_json::to_vec(&request.input)
        .map_err(|_| CodecError::InvalidJson)?
        .len();
    if input_bytes > MAX_INPUT_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}

pub fn decode_call_request(bytes: &[u8]) -> Result<CallRequest, CodecError> {
    if bytes.len() > MAX_CALL_BODY_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json_strict(bytes)?;
    let request: CallRequest =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    validate_call_request(&request)?;
    Ok(request)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelRequest {
    pub invocation_id: String,
}
pub fn decode_cancel_request(bytes: &[u8]) -> Result<CancelRequest, CodecError> {
    if bytes.len() > MAX_CALL_BODY_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json_strict(bytes)?;
    let request: CancelRequest =
        serde_json::from_value(value).map_err(|_| CodecError::InvalidJson)?;
    validate_hex32(&request.invocation_id)?;
    Ok(request)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelResponse {
    pub cancelled: bool,
}

/// One human-facing display item. Only the allowlisted media types are valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayItem {
    pub media_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

pub fn validate_display_item(display: &DisplayItem) -> Result<(), CodecError> {
    match display.media_type.as_str() {
        "text/plain" | "text/markdown" => {
            if display.text.is_none()
                || display.encoding.is_some()
                || display.data.is_some()
                || display.alt.is_some()
            {
                return Err(CodecError::InvalidFieldValue);
            }
        }
        "image/png" | "image/jpeg" | "image/webp" => {
            if display.text.is_some()
                || display.encoding.as_deref() != Some("base64")
                || display.data.is_none()
            {
                return Err(CodecError::InvalidFieldValue);
            }
            if let Some(data) = &display.data
                && base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .is_err()
            {
                return Err(CodecError::InvalidFieldValue);
            }
            if let Some(alt) = &display.alt
                && alt.len() > MAX_DISPLAY_ALT_BYTES
            {
                return Err(CodecError::TooLarge);
            }
        }
        _ => return Err(CodecError::InvalidFieldValue),
    }
    Ok(())
}

pub fn validate_displays(displays: &[DisplayItem]) -> Result<(), CodecError> {
    if displays.len() > MAX_DISPLAYS {
        return Err(CodecError::TooManyItems);
    }
    for display in displays {
        validate_display_item(display)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderFailure {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Option<Json>,
}

pub fn validate_provider_failure(failure: &ProviderFailure) -> Result<(), CodecError> {
    let code = failure.code.as_bytes();
    if code.is_empty()
        || code.len() > MAX_PROVIDER_ERROR_CODE_BYTES
        || !code.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
        })
    {
        return Err(CodecError::InvalidFieldValue);
    }
    if failure.message.len() > MAX_PROVIDER_ERROR_MESSAGE_BYTES {
        return Err(CodecError::TooLarge);
    }
    if let Some(details) = &failure.details {
        check_json_size(details, MAX_PROVIDER_DETAILS_BYTES)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProviderOutcome {
    Success {
        data: Json,
        displays: Vec<DisplayItem>,
        partial: bool,
        watermark: Option<String>,
    },
    Error(ProviderFailure),
}

fn provider_outcome_json(outcome: &ProviderOutcome) -> Result<Json, CodecError> {
    match outcome {
        ProviderOutcome::Success {
            data,
            displays,
            partial,
            watermark,
        } => Ok(json!({
            "status": "ok",
            "data": data,
            "displays": displays,
            "partial": partial,
            "watermark": watermark,
        })),
        ProviderOutcome::Error(failure) => Ok(json!({
            "status": "error",
            "error": failure,
        })),
    }
}

impl Serialize for ProviderOutcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = provider_outcome_json(self).map_err(|error| {
            <S::Error as serde::ser::Error>::custom(format!("invalid outcome: {error:?}"))
        })?;
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProviderOutcome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Json::deserialize(deserializer)?;
        decode_provider_result_value(&value).map_err(de::Error::custom)
    }
}

pub fn validate_provider_outcome(outcome: &ProviderOutcome) -> Result<(), CodecError> {
    match outcome {
        ProviderOutcome::Success {
            data,
            displays,
            watermark,
            ..
        } => {
            validate_json_shape_with_limits(data, MAX_RESPONSE_DEPTH, MAX_RESPONSE_ITEMS)?;
            validate_displays(displays)?;
            if let Some(watermark) = watermark
                && watermark.len() > MAX_WATERMARK_BYTES
            {
                return Err(CodecError::TooLarge);
            }
        }
        ProviderOutcome::Error(failure) => validate_provider_failure(failure)?,
    }
    let bytes = serde_json::to_vec(outcome).map_err(|_| CodecError::InvalidJson)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}

fn decode_provider_result_value(value: &Json) -> Result<ProviderOutcome, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidJson)?;
    match object.get("status").and_then(Json::as_str) {
        Some("ok") => {
            for key in object.keys() {
                if !matches!(
                    key.as_str(),
                    "status" | "data" | "displays" | "partial" | "watermark"
                ) {
                    return Err(CodecError::InvalidFieldValue);
                }
            }
            let data = object.get("data").cloned().ok_or(CodecError::InvalidJson)?;
            let displays = match object.get("displays") {
                None | Some(Json::Null) => Vec::new(),
                Some(Json::Array(items)) => {
                    if items.len() > MAX_DISPLAYS {
                        return Err(CodecError::TooManyItems);
                    }
                    let mut displays = Vec::with_capacity(items.len());
                    for item in items {
                        let display: DisplayItem = serde_json::from_value(item.clone())
                            .map_err(|_| CodecError::InvalidJson)?;
                        displays.push(display);
                    }
                    displays
                }
                Some(_) => return Err(CodecError::InvalidFieldValue),
            };
            let partial = match object.get("partial") {
                None | Some(Json::Null) => false,
                Some(Json::Bool(value)) => *value,
                Some(_) => return Err(CodecError::InvalidFieldValue),
            };
            let watermark = match object.get("watermark") {
                None | Some(Json::Null) => None,
                Some(Json::String(value)) => Some(value.clone()),
                Some(_) => return Err(CodecError::InvalidFieldValue),
            };
            let outcome = ProviderOutcome::Success {
                data,
                displays,
                partial,
                watermark,
            };
            validate_provider_outcome(&outcome)?;
            Ok(outcome)
        }
        Some("error") => {
            for key in object.keys() {
                if key != "status" && key != "error" {
                    return Err(CodecError::InvalidFieldValue);
                }
            }
            let error = object.get("error").ok_or(CodecError::InvalidJson)?;
            let failure: ProviderFailure =
                serde_json::from_value(error.clone()).map_err(|_| CodecError::InvalidJson)?;
            let outcome = ProviderOutcome::Error(failure);
            validate_provider_outcome(&outcome)?;
            Ok(outcome)
        }
        _ => Err(CodecError::InvalidFieldValue),
    }
}

/// Decode and validate a Provider WebSocket result envelope.
pub fn decode_provider_result(result: Json) -> Result<ProviderOutcome, CodecError> {
    decode_provider_result_value(&result)
}

/// Complete App API response for `interpreter-call`.
#[derive(Clone, Debug, PartialEq)]
pub struct CallResponse {
    pub invocation_id: String,
    pub provider_id: String,
    pub manifest_digest: String,
    pub outcome: ProviderOutcome,
}

impl CallResponse {
    pub fn status(&self) -> &'static str {
        match self.outcome {
            ProviderOutcome::Success { .. } => "ok",
            ProviderOutcome::Error(_) => "error",
        }
    }
}

impl Serialize for CallResponse {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let outcome = provider_outcome_json(&self.outcome).map_err(|error| {
            <S::Error as serde::ser::Error>::custom(format!("invalid outcome: {error:?}"))
        })?;
        let mut object = serde_json::Map::new();
        object.insert(
            "invocation_id".to_owned(),
            Json::String(self.invocation_id.clone()),
        );
        object.insert(
            "provider_id".to_owned(),
            Json::String(self.provider_id.clone()),
        );
        object.insert(
            "manifest_digest".to_owned(),
            Json::String(self.manifest_digest.clone()),
        );
        if let Json::Object(outcome) = outcome {
            for (key, value) in outcome {
                object.insert(key, value);
            }
        }
        Json::Object(object).serialize(serializer)
    }
}

fn call_response_from_value(value: Json) -> Result<CallResponse, CodecError> {
    let bytes = serde_json::to_vec(&value).map_err(|_| CodecError::InvalidJson)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CodecError::TooLarge);
    }
    let mut object = match value {
        Json::Object(object) => object,
        _ => return Err(CodecError::InvalidJson),
    };
    let take_id = |object: &mut serde_json::Map<String, Json>, key: &str| match object.remove(key) {
        Some(Json::String(value)) => validate_hex32(&value).map(|()| value),
        _ => Err(CodecError::InvalidFieldValue),
    };
    let invocation_id = take_id(&mut object, "invocation_id")?;
    let provider_id = take_id(&mut object, "provider_id")?;
    let manifest_digest = take_id(&mut object, "manifest_digest")?;
    let outcome = decode_provider_result_value(&Json::Object(object))?;
    Ok(CallResponse {
        invocation_id,
        provider_id,
        manifest_digest,
        outcome,
    })
}

impl<'de> Deserialize<'de> for CallResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Json::deserialize(deserializer)?;
        call_response_from_value(value).map_err(de::Error::custom)
    }
}

pub fn validate_call_response(response: &CallResponse) -> Result<(), CodecError> {
    validate_hex32(&response.invocation_id)?;
    validate_hex32(&response.provider_id)?;
    validate_manifest_digest(&response.manifest_digest)?;
    validate_provider_outcome(&response.outcome)?;
    let bytes = serde_json::to_vec(response).map_err(|_| CodecError::InvalidJson)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}

/// Decode a complete `interpreter-call` response body.
pub fn decode_call_response(bytes: &[u8]) -> Result<CallResponse, CodecError> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value: Json = serde_json::from_slice(bytes).map_err(|_| CodecError::InvalidJson)?;
    call_response_from_value(value)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachParams {
    pub provider_id: ProviderId,
    pub manifest_digest: String,
}
pub fn validate_attach_params(params: &AttachParams) -> Result<(), CodecError> {
    validate_manifest_digest(&params.manifest_digest)
}
pub fn decode_attach_params(params: Json) -> Result<AttachParams, CodecError> {
    let params: AttachParams =
        serde_json::from_value(params).map_err(|_| CodecError::InvalidJson)?;
    validate_attach_params(&params)?;
    Ok(params)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachResult {
    pub attached: bool,
    pub provider_id: ProviderId,
    pub manifest_digest: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachParams {
    pub provider_id: ProviderId,
}
pub fn decode_detach_params(params: Json) -> Result<DetachParams, CodecError> {
    serde_json::from_value(params).map_err(|_| CodecError::InvalidJson)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachResult {
    pub detached: bool,
    pub provider_id: ProviderId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetachReason {
    Revoked,
    Superseded,
    ManifestUpdated,
    GrantNarrowed,
    ReplacedByNewSession,
    Unregistered,
}
impl DetachReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Revoked => "revoked",
            Self::Superseded => "superseded",
            Self::ManifestUpdated => "manifest_updated",
            Self::GrantNarrowed => "grant_narrowed",
            Self::ReplacedByNewSession => "replaced_by_new_session",
            Self::Unregistered => "unregistered",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachedParams {
    pub provider_id: ProviderId,
    pub manifest_digest: String,
    pub reason: DetachReason,
    pub draining: bool,
}
pub fn validate_detached_params(params: &DetachedParams) -> Result<(), CodecError> {
    validate_manifest_digest(&params.manifest_digest)
}
pub fn decode_detached_params(params: Json) -> Result<DetachedParams, CodecError> {
    let params: DetachedParams =
        serde_json::from_value(params).map_err(|_| CodecError::InvalidJson)?;
    validate_detached_params(&params)?;
    Ok(params)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvokeParams {
    pub call_id: CallId,
    pub provider_id: ProviderId,
    pub manifest_digest: String,
    pub name: String,
    pub contract_version: u32,
    pub input: Json,
    #[serde(default)]
    pub no_cache: bool,
    pub deadline_ms: u64,
}
pub fn validate_invoke_params(params: &InvokeParams) -> Result<(), CodecError> {
    if params.contract_version != CONTRACT_VERSION {
        return Err(CodecError::UnsupportedVersion(params.contract_version));
    }
    validate_manifest_digest(&params.manifest_digest)?;
    validate_provider_name(&params.name)?;
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&params.deadline_ms) {
        return Err(CodecError::InvalidFieldValue);
    }
    validate_json_shape(&params.input)?;
    let input_bytes = serde_json::to_vec(&params.input)
        .map_err(|_| CodecError::InvalidJson)?
        .len();
    if input_bytes > MAX_INPUT_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}
pub fn decode_invoke_params(params: Json) -> Result<InvokeParams, CodecError> {
    let params: InvokeParams =
        serde_json::from_value(params).map_err(|_| CodecError::InvalidJson)?;
    validate_invoke_params(&params)?;
    Ok(params)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultStartParams {
    pub call_id: CallId,
    pub total_bytes: u64,
    pub chunks: u64,
}
pub fn validate_result_start(params: &ResultStartParams) -> Result<(), CodecError> {
    if params.chunks == 0 || params.chunks > MAX_RESULT_CHUNKS as u64 {
        return Err(CodecError::InvalidFieldValue);
    }
    if params.total_bytes > MAX_RESPONSE_BYTES as u64 {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultChunkParams {
    pub call_id: CallId,
    pub seq: u64,
    pub payload: String,
}
pub fn validate_result_chunk(params: &ResultChunkParams) -> Result<(), CodecError> {
    if params.seq >= MAX_RESULT_CHUNKS as u64 {
        return Err(CodecError::InvalidFieldValue);
    }
    if params.payload.len() > RECOMMENDED_CHUNK_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkedResult {
    pub chunked: bool,
    pub total_bytes: u64,
    pub sha256: String,
}
pub fn validate_chunked_result(result: &ChunkedResult) -> Result<(), CodecError> {
    if !result.chunked {
        return Err(CodecError::InvalidFieldValue);
    }
    if result.total_bytes > MAX_RESPONSE_BYTES as u64 {
        return Err(CodecError::TooLarge);
    }
    validate_hex32(&result.sha256)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelNotification {
    pub call_id: CallId,
}

/// Split a UTF-8 string into slices no larger than `max_chunk_bytes`, never
/// cutting a multi-byte character.
pub fn split_utf8_chunks(text: &str, max_chunk_bytes: usize) -> Result<Vec<&str>, CodecError> {
    if max_chunk_bytes == 0 {
        return Err(CodecError::InvalidFieldValue);
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    while start < bytes.len() {
        if bytes.len() - start <= max_chunk_bytes {
            chunks.push(&text[start..]);
            break;
        }
        let mut end = start + max_chunk_bytes;
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            return Err(CodecError::InvalidFieldValue);
        }
        chunks.push(&text[start..end]);
        start = end;
    }
    Ok(chunks)
}

/// Split using the v2 recommended result chunk size (256 KiB).
pub fn split_result_chunks(text: &str) -> Result<Vec<&str>, CodecError> {
    split_utf8_chunks(text, RECOMMENDED_CHUNK_BYTES)
}

pub fn rpc_request(id: &Json, method: &str, params: Json) -> Json {
    json!({"jsonrpc": RPC_VERSION, "id": id, "method": method, "params": params})
}
pub fn rpc_notification(method: &str, params: Json) -> Json {
    json!({"jsonrpc": RPC_VERSION, "method": method, "params": params})
}
pub fn rpc_result(id: &Json, result: Json) -> Json {
    json!({"jsonrpc": RPC_VERSION, "id": id, "result": result})
}
pub fn rpc_error(id: &Json, code: i64, message: &str) -> Json {
    json!({"jsonrpc": RPC_VERSION, "id": id, "error": {"code": code, "message": message}})
}

pub enum RpcMessage {
    Request {
        id: Json,
        method: String,
        params: Json,
    },
    Notification {
        method: String,
        params: Json,
    },
    Response {
        id: Json,
        result: Result<Json, RpcFailure>,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct RpcFailure {
    pub code: i64,
    pub message: String,
    pub data: Option<Json>,
}

/// Parse a bounded JSON-RPC message. Provider connections exchange one JSON
/// value per WebSocket text message, so this has no streaming state.
pub fn decode_rpc(bytes: &[u8]) -> Result<RpcMessage, CodecError> {
    if bytes.len() > MAX_WS_FRAME_BYTES {
        return Err(CodecError::TooLarge);
    }
    let value = decode_app_json(bytes)?;
    let object = value.as_object().ok_or(CodecError::InvalidJson)?;
    if object.get("jsonrpc").and_then(Json::as_str) != Some(RPC_VERSION) {
        return Err(CodecError::InvalidFieldValue);
    }
    let has_id = object.contains_key("id");
    let id = object.get("id").cloned().unwrap_or(Json::Null);
    if has_id && !(id.is_string() || id.is_number() || id.is_null()) {
        return Err(CodecError::InvalidFieldValue);
    }
    let method = object.get("method").and_then(Json::as_str);
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    match (method, has_id, has_result, has_error) {
        (Some(method), true, false, false) => {
            validate_method(method)?;
            let params = object.get("params").cloned().unwrap_or(Json::Null);
            Ok(RpcMessage::Request {
                id,
                method: method.to_owned(),
                params,
            })
        }
        (Some(method), false, false, false) => {
            validate_method(method)?;
            let params = object.get("params").cloned().unwrap_or(Json::Null);
            Ok(RpcMessage::Notification {
                method: method.to_owned(),
                params,
            })
        }
        (None, true, true, false) => Ok(RpcMessage::Response {
            id,
            result: Ok(object.get("result").cloned().unwrap_or(Json::Null)),
        }),
        (None, true, false, true) => {
            let error = object.get("error").ok_or(CodecError::InvalidJson)?;
            let error = decode_rpc_failure(error)?;
            Ok(RpcMessage::Response {
                id,
                result: Err(error),
            })
        }
        _ => Err(CodecError::InvalidFieldValue),
    }
}
fn validate_method(method: &str) -> Result<(), CodecError> {
    if method.is_empty() || method.len() > 128 || contains_unsafe_text(method) {
        return Err(CodecError::InvalidFieldValue);
    }
    Ok(())
}
fn decode_rpc_failure(value: &Json) -> Result<RpcFailure, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidJson)?;
    let code = object
        .get("code")
        .and_then(Json::as_i64)
        .ok_or(CodecError::InvalidJson)?;
    let message = object
        .get("message")
        .and_then(Json::as_str)
        .ok_or(CodecError::InvalidJson)?
        .to_owned();
    if message.len() > MAX_PROVIDER_ERROR_MESSAGE_BYTES {
        return Err(CodecError::TooLarge);
    }
    Ok(RpcFailure {
        code,
        message,
        data: object.get("data").cloned(),
    })
}

/// Strict form validation for caller-supplied JSON. Keeps the object/array depth
/// bounded without reimplementing number parsing.
pub fn validate_json_shape(value: &Json) -> Result<(), CodecError> {
    validate_json_shape_with_limits(value, MAX_INPUT_DEPTH, MAX_INPUT_ITEMS)
}

fn validate_json_shape_with_limits(
    value: &Json,
    max_depth: usize,
    max_items: usize,
) -> Result<(), CodecError> {
    fn visit(
        value: &Json,
        depth: usize,
        items: &mut usize,
        max_depth: usize,
        max_items: usize,
    ) -> Result<(), CodecError> {
        if depth > max_depth {
            return Err(CodecError::TooDeep);
        }
        *items = items.checked_add(1).ok_or(CodecError::TooManyItems)?;
        if *items > max_items {
            return Err(CodecError::TooManyItems);
        }
        match value {
            Json::Array(values) => {
                for value in values {
                    visit(value, depth + 1, items, max_depth, max_items)?;
                }
            }
            Json::Object(values) => {
                for value in values.values() {
                    visit(value, depth + 1, items, max_depth, max_items)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut items = 0;
    visit(value, 0, &mut items, max_depth, max_items)
}
