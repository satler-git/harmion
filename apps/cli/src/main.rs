mod attr;
mod cli;
mod display;
mod tui;
mod wiki;

use clap::Parser;
use cli::{
    AppCommand, AttrCommand, Cli, Command as CliCommand, ConnectCommand, ContentCommand,
    InterpreterCommand, MergeCommand, NodeCommand, OwnerCommand, PeerCommand, SyncCommand,
};
use domain::{Change, ContentId, Field, UpdateId, Value};
use harmion_client::{
    Client, ManagementClient, OwnerSigner, ProtectedDir, SshSigner,
    protocol::{
        connect::ConnectionApproval,
        interpreter::{
            self, DescribeRequest, InterpreterApproveRequest, InterpreterRevokeRequest,
            InvocationId, ProviderId,
        },
        *,
    },
    random_id,
};
use resolution::{MergeInputRequest, MergePart, parse_selections};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{IsTerminal, Read, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

// O_NOFOLLOW on the platforms this CLI ships for. Without it an opened path may
// silently be a symlink to another file.
#[cfg(all(unix, target_os = "linux"))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW: i32 = 0x0100;

fn read(path: &str, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("file exceeds request limit".into());
    }
    Ok(bytes)
}

/// Read a break-glass secret (a recovery code or an App API access token). Never
/// require it on argv and do not read it from a group/other-accessible or
/// symlinked file. The permission check runs on the opened descriptor, so a
/// swap between the check and the read cannot substitute another file.
#[cfg(unix)]
pub(crate) fn read_owner_only_file(path: &str, max: usize) -> Result<Vec<u8>> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file()
        || metadata.permissions().mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err("secret file must be a 0600 regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("secret file exceeds limit".into());
    }
    Ok(bytes)
}
#[cfg(not(unix))]
fn read_owner_only_file(path: &str, max: usize) -> Result<Vec<u8>> {
    read(path, max)
}

/// Write a non-secret output file (a provisioning manifest). A symlink is
/// refused, the file is created `0600` explicitly instead of inheriting the
/// process umask, and an existing file is replaced so the command can be rerun.
/// The directory itself is not required to be owner-only: the manifest is not
/// a secret.
fn write_output(path: &str, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(O_NOFOLLOW)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

/// Strip control characters so an attacker-supplied path, label or comment
/// cannot rewrite the approval prompt the user reads on the terminal.
fn one_line(text: &str) -> String {
    display::sanitize_untrusted(text)
}

/// SHA-256 of arbitrary bytes. The protocol crate exposes the digest it uses
/// for canonical owner statements; the CLI has no other SHA-256 dependency.
fn sha256(bytes: &[u8]) -> [u8; 32] {
    harmion_client::protocol::owner::args_hash(bytes)
}

/// `SHA256:` fingerprint of an OpenSSH public key, the same string
/// `ssh-keygen -l` prints. The key blob is the base64 field of the key line.
fn ssh_key_fingerprint(public_key: &str) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mut parts = public_key.split_whitespace();
    parts.next()?;
    let blob = STANDARD.decode(parts.next()?).ok()?;
    Some(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha256(&blob))
    ))
}

/// Approve the exact key or credential, not just the path or the operation.
fn owner_enroll_summary(key: &str, public_key: &str, label: &str) -> String {
    let fingerprint = ssh_key_fingerprint(public_key).unwrap_or_else(|| "unavailable".to_owned());
    format!(
        "owner-enroll: {} — fingerprint={} label={}",
        one_line(key),
        fingerprint,
        one_line(label)
    )
}

fn owner_revoke_summary(credential: &[u8; 32]) -> String {
    let id = hex(credential);
    format!("owner-revoke: credential={}…", &id[..16])
}

fn owner_recover_summary(key: &str, public_key: &str, label: &str) -> String {
    let fingerprint = ssh_key_fingerprint(public_key).unwrap_or_else(|| "unavailable".to_owned());
    format!(
        "owner-recover: {} — fingerprint={} label={} (replaces all owner credentials)",
        one_line(key),
        fingerprint,
        one_line(label)
    )
}

/// Show what an owner-required file operation will apply, not just its path.
/// Request-controlled fields are collapsed to one line so a crafted
/// registration cannot forge extra lines in the approval prompt (AC-1).
fn file_approval_summary(command: &str, path: &str, body: &[u8]) -> String {
    let details = match command {
        "change-grants" => serde_json::from_slice::<ChangeGrantsRequest>(body)
            .ok()
            .map(|request| {
                format!(
                    "app_id={} revoked={} expires_at={}\n{}",
                    one_line(&request.app_id),
                    request.revoked,
                    one_line(request.expires_at.as_deref().unwrap_or("keep")),
                    display::format_grant_spec(&request.grants)
                )
            }),
        "approve" | "join" | "join-recovery" | "trust-recovery-peer" | "provision-manifest" => {
            serde_json::from_slice::<PeerRegistration>(body)
                .ok()
                .map(|request| {
                    format!(
                        "node_id={} cluster_id={} binding={:?}",
                        one_line(&request.node_id),
                        one_line(&request.cluster_id),
                        one_line(&format!("{:?}", request.binding))
                    )
                })
        }
        _ => None,
    };
    match details {
        Some(details) => format!("{command}: {} — {details}", one_line(path)),
        None => format!("{command}: {} ({} bytes)", one_line(path), body.len()),
    }
}
/// Accept either a JSON file or the compressed `harmion-peer:v1:z:` code that
/// the Worker UI displays. The daemon re-validates the registration.
fn peer_registration(input: &str) -> Result<Vec<u8>> {
    let bytes = match input.strip_prefix("harmion-peer:v1:z:") {
        Some(encoded) => {
            use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
            let compressed = URL_SAFE_NO_PAD.decode(encoded)?;
            let decoder = flate2::read::GzDecoder::new(compressed.as_slice());
            let mut bytes = Vec::new();
            decoder
                .take(MAX_RECORD_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            bytes
        }
        None => read(input, MAX_RECORD_BYTES)?,
    };
    if bytes.len() > MAX_RECORD_BYTES {
        return Err("registration exceeds request limit".into());
    }
    let _: PeerRegistration = serde_json::from_slice(&bytes)?;
    Ok(bytes)
}
fn body(path: &str) -> Result<BTreeMap<Field, Value>> {
    Ok([(
        Field::Body,
        Value::Body(String::from_utf8(read(path, MAX_RECORD_BYTES)?)?),
    )]
    .into())
}
pub(crate) fn write_protected(path: &str, bytes: &[u8]) -> Result<()> {
    let path = Path::new(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("invalid output filename")?;
    ProtectedDir::open(parent)?.write_new(name, bytes)?;
    Ok(())
}
async fn save(
    client: &ManagementClient,
    content_id: ContentId,
    command: Command,
    path: Option<&str>,
) -> Result<serde_json::Value> {
    let request = SaveRequest {
        request_id: RequestId(random_id()?),
        content_id,
        command,
    };
    let bytes = encode_save_request(&request)?;
    let request_file = match path {
        Some(path) => path.to_owned(),
        None => {
            let directory = harmion_local::runtime_dir()?;
            let directory = ProtectedDir::open(&directory)?;
            directory
                .path()
                .join(format!("save-{}.bin", hex(&request.request_id.0)))
                .to_str()
                .ok_or("request file path is not valid UTF-8")?
                .to_owned()
        }
    };
    // Persist before sending. A timeout is ambiguous: retry this file, never mint another request.
    write_protected(&request_file, &bytes)?;
    let result = client.call("save", &bytes).await?;
    Ok(serde_json::json!({
        "content_id":hex(&content_id.0),
        "request_id":hex(&request.request_id.0),
        "request_file":request_file,
        "result":result
    }))
}
struct OwnerCli {
    configured_key: Option<PathBuf>,
    default_key: Option<PathBuf>,
    fingerprints: Vec<String>,
    enforce: bool,
}

impl OwnerCli {
    async fn new(client: &ManagementClient, key: Option<&str>) -> Result<Self> {
        let configured_key = key
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HARMION_OWNER_SSH_KEY").map(PathBuf::from));
        let default_key = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".ssh").join("id_ed25519.pub"))
            .filter(|path| path.is_file());
        let mut owner = Self {
            configured_key,
            default_key,
            fingerprints: Vec::new(),
            enforce: false,
        };
        if let Ok(status) = client.owner_status().await {
            owner.set_status(&status);
        }
        Ok(owner)
    }

    fn set_status(&mut self, status: &serde_json::Value) {
        self.enforce = status["enforce"] == true;
        self.fingerprints = status["credentials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|credential| credential["revoked"] != true)
            .filter_map(|credential| credential["fingerprint"].as_str().map(str::to_owned))
            .collect();
    }

    fn active_fingerprints(&self) -> String {
        if self.fingerprints.is_empty() {
            "none".to_owned()
        } else {
            self.fingerprints.join(", ")
        }
    }

    fn configured_signer(&self, path: &Path) -> Result<SshSigner> {
        if self.fingerprints.is_empty() {
            return Err("no active owner credentials are known; run `harmion owner status`".into());
        }
        let fingerprint = harmion_client::ssh_key_file_fingerprint(path).ok_or_else(|| {
            format!(
                "cannot read an OpenSSH key from {}; check --owner-key/HARMION_OWNER_SSH_KEY",
                path.display()
            )
        })?;
        if !self.fingerprints.contains(&fingerprint) {
            return Err(format!(
                "owner key {} ({fingerprint}) does not match the node's active owner credentials [{}]; use the registered key or enroll this key",
                path.display(),
                self.active_fingerprints()
            )
            .into());
        }
        Ok(SshSigner::new(path))
    }

    fn signer(&self) -> Result<SshSigner> {
        if self.fingerprints.is_empty() {
            return Err("no active owner credentials are known; run `harmion owner status`".into());
        }
        if let Some(path) = &self.configured_key {
            return self.configured_signer(path);
        }
        if let Some(signer) = harmion_client::ssh_agent_signer_for(&self.fingerprints) {
            return Ok(signer);
        }
        if let Some(path) = &self.default_key
            && let Some(fingerprint) = harmion_client::ssh_key_file_fingerprint(path)
            && self.fingerprints.contains(&fingerprint)
        {
            return Ok(SshSigner::new(path));
        }
        let mut message = format!(
            "no SSH key matches the node's active owner credentials [{}]; pass --owner-key, set HARMION_OWNER_SSH_KEY, or load a registered key into ssh-agent",
            self.active_fingerprints()
        );
        if let Some(keys) = harmion_client::ssh_agent_key_fingerprints() {
            if keys.is_empty() {
                message.push_str(" (ssh-agent exposes no keys)");
            } else {
                message.push_str(&format!("; ssh-agent keys: [{}]", keys.join(", ")));
            }
        } else {
            message.push_str(" (ssh-agent is unavailable)");
        }
        Err(message.into())
    }

    async fn call(
        &self,
        client: &ManagementClient,
        operation: &str,
        body: &[u8],
        target: Option<[u8; 32]>,
        summary: &str,
    ) -> Result<serde_json::Value> {
        if self.enforce && harmion_client::protocol::owner::requires_assertion(operation) {
            let signer = self.signer()?;
            confirm(summary)?;
            Ok(client
                .call_owner(operation, body, target, None, &signer)
                .await?)
        } else {
            Ok(client.call(operation, body).await?)
        }
    }

    async fn export(&self, client: &ManagementClient, path: &str) -> Result<serde_json::Value> {
        if !self.enforce {
            return Ok(client.export_directory(path).await?);
        }
        let signer = self.signer()?;
        confirm(&format!("全データを {path} へExport"))?;
        let challenge = client.owner_challenge("export", None, &[], None).await?;
        let statement = unhex_bytes(&challenge.statement, MAX_RECORD_BYTES)?;
        let signature = signer.sign(&statement)?;
        Ok(client
            .export_directory_signed(path, unhex(&challenge.challenge)?, signature)
            .await?)
    }
}

/// App-only interpreter commands need an explicit App API token. They never
/// fall back to a node-internal credential, and are local-only.
fn app_client(cli: &Cli, directory: Option<&Path>) -> Result<Client> {
    if cli.ssh.is_some() {
        return Err(
            "interpreter app commands are local only; --ssh supports management operations only"
                .into(),
        );
    }
    let path = cli.app_token_file.as_deref().ok_or(
        "interpreter app commands require --app-token-file FILE (owner-only 0600 hex App API access token)",
    )?;
    let directory = directory.ok_or("node directory is unavailable")?;
    let token = String::from_utf8(read_owner_only_file(path, 128)?)?;
    let token = token.trim();
    if token.is_empty() {
        return Err("app token file is empty".into());
    }
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("app token file must contain a 64-character hex access token".into());
    }
    Ok(Client::from_directory_with_token(directory, token)?)
}

fn confirm(summary: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        return Err("owner approval requires a TTY; refusing a non-interactive R2".into());
    }
    eprint!("\n[harmion] 所有者の承認が必要です\n{summary}\n承認しますか? [y/N] ");
    std::io::stderr().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    if matches!(input.trim(), "y" | "Y" | "yes" | "YES") {
        Ok(())
    } else {
        Err("owner approval denied".into())
    }
}

/// Build the management-plane `interpreter-describe` request. A 64-hex
/// argument is treated as `provider_id`; anything else must be a valid
/// hierarchical Interpreter name.
fn describe_request(target: &str) -> Result<DescribeRequest> {
    if target.len() == 64 && target.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(DescribeRequest {
            provider_id: Some(ProviderId(unhex(target)?)),
            name: None,
        })
    } else {
        interpreter::validate_provider_name(target)?;
        Ok(DescribeRequest {
            provider_id: None,
            name: Some(target.to_owned()),
        })
    }
}

/// Parse repeatable `--expected-manifest-digest NAME=DIGEST` options.
fn parse_expected_manifest_digests(values: &[String]) -> Result<BTreeMap<String, String>> {
    let mut expected = BTreeMap::new();
    for value in values {
        let (name, digest) = value
            .split_once('=')
            .ok_or("--expected-manifest-digest requires NAME=DIGEST")?;
        interpreter::validate_provider_name(name)?;
        interpreter::validate_manifest_digest(digest)?;
        if expected
            .insert(name.to_owned(), digest.to_owned())
            .is_some()
        {
            return Err(format!("duplicate --expected-manifest-digest for {name}").into());
        }
    }
    Ok(expected)
}

fn insert_result_field(result: &mut serde_json::Value, key: &str, value: serde_json::Value) {
    if let Some(object) = result.as_object_mut() {
        object.insert(key.to_owned(), value);
    }
}

async fn fetch_content_view(client: &ManagementClient, content: ContentId) -> Result<ReadView> {
    let value = client.get(content).await?;
    decode_read_view(&value).map_err(|_| "content get の応答が不正です".into())
}

fn insert_attribute_assignment(
    fields: &mut BTreeMap<Field, Value>,
    assignment: &str,
    json: bool,
) -> Result<()> {
    let (key, value) = attr::parse_attribute_assignment(assignment, json)?;
    let field = Field::Attribute {
        namespace: key.namespace,
        key: key.key,
    };
    if fields.insert(field, Value::Attribute(value)).is_some() {
        return Err(format!("属性 `{assignment}` が重複しています").into());
    }
    Ok(())
}

fn interpreter_approve_body(
    provider_id: &str,
    expected_manifest_digest: &str,
    replace: bool,
) -> Result<(ProviderId, Vec<u8>)> {
    let provider = ProviderId(unhex(provider_id)?);
    let request = InterpreterApproveRequest {
        provider_id: provider,
        expected_manifest_digest: expected_manifest_digest.to_owned(),
        replace,
    };
    interpreter::validate_interpreter_approve_request(&request)?;
    Ok((provider, serde_json::to_vec(&request)?))
}

fn interpreter_revoke_body(provider_id: &str) -> Result<(ProviderId, Vec<u8>)> {
    let provider = ProviderId(unhex(provider_id)?);
    let request = InterpreterRevokeRequest {
        provider_id: provider,
    };
    Ok((provider, serde_json::to_vec(&request)?))
}

fn connection_approval_body(
    connection_id: &str,
    allow: bool,
    replace: bool,
    expected_manifest_digests: Option<BTreeMap<String, String>>,
) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&ConnectionApproval {
        connection_id: connection_id.to_owned(),
        allow,
        replace,
        expires_at: None,
        expected_manifest_digests,
    })?)
}

/// Context used to display tombstone and name information for an approval or
/// revocation before executing the owner operation.
fn provider_context(list: &serde_json::Value, provider_id: &str) -> (Option<String>, bool) {
    let Some(provider) = display::find_provider(list, provider_id) else {
        return (None, false);
    };
    let name = provider["name"].as_str().map(str::to_owned);
    let tombstoned = provider["tombstone"] == true
        || name
            .as_deref()
            .is_some_and(|name| display::tombstones(list).contains(name));
    (name, tombstoned)
}

/// Fail closed when a management read needed for a safe approval decision fails.
fn require_fetched(
    result: std::result::Result<serde_json::Value, harmion_client::Error>,
    what: &str,
) -> Result<serde_json::Value> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(format!(
            "{what} を取得できません: {}",
            display::format_client_error(&error)
        )
        .into()),
    }
}

/// Offer Provider names that currently have an active tombstone.
fn connection_tombstoned_names(
    offer_provider_names: &[String],
    interpreter_list: &serde_json::Value,
) -> BTreeSet<String> {
    let active = display::tombstones(interpreter_list);
    offer_provider_names
        .iter()
        .filter(|name| active.contains(name.as_str()))
        .cloned()
        .collect()
}

fn connect_approval_summary(
    connection_id: &str,
    deny: bool,
    replace: bool,
    offer_display: &str,
    expected_manifest_digests: Option<&BTreeMap<String, String>>,
    tombstoned_names: &BTreeSet<String>,
) -> String {
    let mut summary = format!(
        "接続要求 {} を{}",
        display::sanitize_untrusted(connection_id),
        if deny { "拒否" } else { "承認" }
    );
    if !offer_display.is_empty() {
        summary.push('\n');
        summary.push_str(offer_display);
    }
    if replace {
        summary.push_str("\n既存の承認済み Provider を置き換えます");
    }
    if let Some(expected) = expected_manifest_digests {
        let pairs = expected
            .iter()
            .map(|(name, digest)| {
                format!(
                    "{}={}",
                    display::sanitize_untrusted(name),
                    display::sanitize_untrusted(digest)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        summary.push_str(&format!("\nexpected_manifest_digests: {pairs}"));
    }
    if !tombstoned_names.is_empty() {
        summary.push('\n');
        summary.push_str(display::APPROVE_TOMBSTONE_NOTICE);
    }
    summary
}

async fn execute(cli: &Cli, directory: Option<&Path>) -> Result<serde_json::Value> {
    if cli.ssh.is_some() && cli.app_token_file.is_some() {
        return Err("--app-token-file is local only and cannot be combined with --ssh".into());
    }
    // Validate app-only commands before contacting the management plane, so a
    // missing token or `--ssh` is reported directly instead of as a connection
    // error.
    let app = if cli.command.is_app_only() {
        Some(app_client(cli, directory)?)
    } else {
        None
    };
    let management = match &cli.ssh {
        Some(host) => ManagementClient::ssh(
            host.clone(),
            cli.node.clone().unwrap_or_else(|| "main".to_owned()),
        ),
        None => {
            ManagementClient::from_directory(directory.ok_or("node directory is unavailable")?)?
        }
    };
    let owner = OwnerCli::new(&management, cli.owner_key.as_deref()).await?;
    let operation = cli.command.operation();
    match &cli.command {
        CliCommand::Licenses => unreachable!("licenses is handled before opening a node"),
        CliCommand::Node { command } => match command {
            NodeCommand::List => unreachable!("node list is handled before opening a node"),
            NodeCommand::Identity | NodeCommand::Capabilities | NodeCommand::Permissions => {
                Ok(management.call(operation, &[]).await?)
            }
        },
        CliCommand::Owner { command } => match command {
            OwnerCommand::Status => Ok(management.owner_status().await?),
            OwnerCommand::Enroll { key, label } => {
                let public_key = String::from_utf8(read(key, 16 * 1024)?)?;
                let summary = owner_enroll_summary(key, &public_key, label);
                let body = serde_json::to_vec(&serde_json::json!({
                    "public_key": public_key,
                    "label": label,
                }))?;
                owner
                    .call(&management, operation, &body, None, &summary)
                    .await
            }
            OwnerCommand::Revoke { credential } => {
                let credential = unhex::<32>(credential)?;
                let body = serde_json::to_vec(&serde_json::json!({
                    "credential": hex(&credential),
                }))?;
                let summary = owner_revoke_summary(&credential);
                owner
                    .call(&management, operation, &body, Some(credential), &summary)
                    .await
            }
            OwnerCommand::Recover {
                recovery_code_file,
                key,
                label,
            } => {
                let code = String::from_utf8(read_owner_only_file(recovery_code_file, 128)?)?;
                let code = code.trim();
                if code.is_empty() {
                    return Err("recovery code file is empty".into());
                }
                let public_key = String::from_utf8(read(key, 16 * 1024)?)?;
                let summary = owner_recover_summary(key, &public_key, label);
                let body = serde_json::to_vec(&serde_json::json!({
                    "recovery_code": code,
                    "public_key": public_key,
                    "label": label,
                }))?;
                confirm(&summary)?;
                Ok(management.call(operation, &body).await?)
            }
            OwnerCommand::Enforce { enable } => {
                let body = serde_json::to_vec(&serde_json::json!({"enforce": enable}))?;
                owner
                    .call(
                        &management,
                        operation,
                        &body,
                        None,
                        &format!(
                            "所有者enforcementを{}",
                            if *enable { "有効" } else { "無効" }
                        ),
                    )
                    .await
            }
            OwnerCommand::RotateRecovery => {
                let summary = "回復コードを再発行し、旧コードを失効させる";
                owner.call(&management, operation, &[], None, summary).await
            }
        },
        CliCommand::Peer { command } => match command {
            PeerCommand::List => Ok(management.call(operation, &[]).await?),
            PeerCommand::Join { path } | PeerCommand::JoinRecovery { path } => {
                let body = read(path, MAX_RECORD_BYTES)?;
                let summary = file_approval_summary(operation, path, &body);
                let registration = owner
                    .call(&management, operation, &body, None, &summary)
                    .await?;
                if let Some(directory) = directory
                    && cli.ssh.is_none()
                {
                    let bytes = serde_json::to_vec(&registration)?;
                    ProtectedDir::open(directory)?.replace("peer.json", &bytes)?;
                }
                Ok(registration)
            }
            PeerCommand::Approve { path } | PeerCommand::TrustRecoveryPeer { path } => {
                let body = read(path, MAX_RECORD_BYTES)?;
                let summary = file_approval_summary(operation, path, &body);
                owner
                    .call(&management, operation, &body, None, &summary)
                    .await
            }
            PeerCommand::ProvisionManifest { peer, out } => {
                let body = peer_registration(peer)?;
                let summary = file_approval_summary(operation, peer, &body);
                let manifest = owner
                    .call(&management, operation, &body, None, &summary)
                    .await?;
                match out {
                    Some(path) => {
                        let mut text = serde_json::to_string_pretty(&manifest)?;
                        text.push('\n');
                        write_output(path, text.as_bytes())?;
                        Ok(serde_json::json!({"written":path}))
                    }
                    None => Ok(manifest),
                }
            }
            PeerCommand::Retire { id }
            | PeerCommand::DismissRetirement { id }
            | PeerCommand::ConfirmRetirement { id } => {
                let id = unhex::<32>(id)?;
                owner
                    .call(
                        &management,
                        operation,
                        &id,
                        Some(id),
                        &format!("{operation}: ノード/証明 {}", hex(&id)),
                    )
                    .await
            }
        },
        CliCommand::Sync { command, id } => {
            if let Some(SyncCommand::Status { update }) = command {
                let body = match update {
                    Some(id) => unhex::<32>(id)?.to_vec(),
                    None => Vec::new(),
                };
                Ok(management.call("sync-status", &body).await?)
            } else {
                let id = match command {
                    Some(SyncCommand::Run { id }) => id.as_str(),
                    None => id
                        .as_deref()
                        .ok_or("sync requires a peer node ID, `sync run ID`, or `sync status`")?,
                    Some(SyncCommand::Status { .. }) => unreachable!(),
                };
                Ok(management.call("sync", &unhex::<32>(id)?).await?)
            }
        }
        CliCommand::Connect { command } => match command {
            ConnectCommand::List => Ok(display::enrich_connect_list(
                management.call(operation, &[]).await?,
            )),
            ConnectCommand::Approve {
                id,
                deny,
                replace,
                expected_manifest_digests,
            } => {
                let explicit = parse_expected_manifest_digests(expected_manifest_digests)?;
                let mut expected = explicit.clone();
                let connections = require_fetched(
                    management.call("connect-list", &[]).await,
                    "接続要求一覧 (connect-list)",
                )?;
                let connection = display::find_connection(&connections, id).ok_or_else(|| {
                    format!(
                        "接続要求 {} が見つかりません (connect-list)",
                        display::sanitize_untrusted(id)
                    )
                })?;
                let offer_display = display::format_connection_offer(connection);
                let provider_names = display::connection_provider_names(connection);
                let interpreter_list = require_fetched(
                    management.call("interpreter-list", &[]).await,
                    "Interpreter Provider 一覧 (interpreter-list)",
                )?;
                let tombstoned_names =
                    connection_tombstoned_names(&provider_names, &interpreter_list);
                if *replace && expected.is_empty() {
                    expected =
                        display::expected_manifest_digests(&provider_names, &interpreter_list);
                }
                let expected_manifest_digests = if *replace || !explicit.is_empty() {
                    Some(expected)
                } else {
                    None
                };
                let body = connection_approval_body(
                    id,
                    !deny,
                    *replace,
                    expected_manifest_digests.clone(),
                )?;
                let summary = connect_approval_summary(
                    id,
                    *deny,
                    *replace,
                    &offer_display,
                    expected_manifest_digests.as_ref(),
                    &tombstoned_names,
                );
                if !owner.enforce {
                    eprintln!("{summary}");
                }
                owner
                    .call(&management, operation, &body, None, &summary)
                    .await
            }
        },
        CliCommand::App { command } => match command {
            AppCommand::Grants { path } => {
                let body = read(path, MAX_RECORD_BYTES)?;
                let summary = file_approval_summary(operation, path, &body);
                if !owner.enforce {
                    eprintln!("{summary}");
                }
                owner
                    .call(&management, operation, &body, None, &summary)
                    .await
            }
        },
        CliCommand::Interpreter { command } => match command {
            InterpreterCommand::List => Ok(display::enrich_interpreter_list(
                management.interpreter_list().await?,
            )),
            InterpreterCommand::Describe { target } => {
                let request = describe_request(target)?;
                let value = management.interpreter_describe(&request).await?;
                Ok(display::enrich_provider(value))
            }
            InterpreterCommand::Register { path } => {
                let bytes = read(path, interpreter::MAX_MANIFEST_BYTES)?;
                let (manifest, _digest) = interpreter::decode_manifest(&bytes)?;
                let app = app
                    .as_ref()
                    .ok_or("interpreter app command is missing its app client")?;
                Ok(serde_json::to_value(
                    app.interpreter_register(&manifest).await?,
                )?)
            }
            InterpreterCommand::Unregister { id } => {
                let provider = ProviderId(unhex(id)?);
                let app = app
                    .as_ref()
                    .ok_or("interpreter app command is missing its app client")?;
                Ok(serde_json::to_value(
                    app.interpreter_unregister(provider).await?,
                )?)
            }
            InterpreterCommand::Approve {
                id,
                expected_manifest_digest,
                replace,
            } => {
                let (provider, body) =
                    interpreter_approve_body(id, expected_manifest_digest, *replace)?;
                let list = require_fetched(
                    management.interpreter_list().await,
                    "Interpreter Provider 一覧 (interpreter-list)",
                )?;
                let (name, tombstoned) = provider_context(&list, id);
                let summary = display::interpreter_approve_summary(
                    id,
                    name.as_deref(),
                    expected_manifest_digest,
                    *replace,
                    tombstoned,
                );
                if !owner.enforce {
                    eprintln!("{summary}");
                }
                let mut result = owner
                    .call(&management, operation, &body, Some(provider.0), &summary)
                    .await?;
                if tombstoned {
                    insert_result_field(&mut result, "tombstone_cleared", serde_json::json!(true));
                }
                Ok(result)
            }
            InterpreterCommand::Revoke { id } => {
                let (provider, body) = interpreter_revoke_body(id)?;
                let name = match management.interpreter_list().await {
                    Ok(list) => provider_context(&list, id).0,
                    Err(_) => None,
                };
                let summary = display::interpreter_revoke_summary(id, name.as_deref());
                if !owner.enforce {
                    eprintln!("{summary}");
                }
                let mut result = owner
                    .call(&management, operation, &body, Some(provider.0), &summary)
                    .await?;
                insert_result_field(&mut result, "tombstone", serde_json::json!(true));
                Ok(result)
            }
            InterpreterCommand::Call { request } => {
                let bytes = read(request, interpreter::MAX_CALL_BODY_BYTES)?;
                let request = interpreter::decode_call_request(&bytes)?;
                let app = app
                    .as_ref()
                    .ok_or("interpreter app command is missing its app client")?;
                Ok(serde_json::to_value(app.interpreter_call(&request).await?)?)
            }
            InterpreterCommand::Cancel { id } => {
                let app = app
                    .as_ref()
                    .ok_or("interpreter app command is missing its app client")?;
                Ok(serde_json::to_value(
                    app.interpreter_cancel(InvocationId(unhex(id)?)).await?,
                )?)
            }
        },
        CliCommand::Content { command } => match command {
            ContentCommand::Get { id }
            | ContentCommand::Conflicts { id }
            | ContentCommand::Inspect { id } => {
                Ok(management.call(operation, &unhex::<32>(id)?).await?)
            }
            ContentCommand::Export { path } => Ok(owner.export(&management, path).await?),
            ContentCommand::Save { path } => {
                let bytes = read(path, MAX_RECORD_BYTES)?;
                decode_save_request(&bytes)?;
                Ok(management.call("save", &bytes).await?)
            }
            ContentCommand::Create {
                source,
                request_file,
                kinds,
                attrs,
                json_attrs,
            } => {
                let mut fields = body(source)?;
                for kind in kinds {
                    fields.insert(Field::Kind(kind.clone()), Value::Kind(true));
                }
                for assignment in attrs {
                    insert_attribute_assignment(&mut fields, assignment, false)?;
                }
                for assignment in json_attrs {
                    insert_attribute_assignment(&mut fields, assignment, true)?;
                }
                save(
                    &management,
                    ContentId(random_id()?),
                    Command::Create { fields },
                    Some(request_file),
                )
                .await
            }
            ContentCommand::Edit {
                id,
                token,
                source,
                request_file,
            }
            | ContentCommand::Restore {
                id,
                token,
                source,
                request_file,
            } => {
                let token = EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES)?);
                let fields = body(source)?;
                let command = if operation == "edit" {
                    Command::Edit { token, fields }
                } else {
                    Command::Restore { token, fields }
                };
                save(
                    &management,
                    ContentId(unhex(id)?),
                    command,
                    Some(request_file),
                )
                .await
            }
            ContentCommand::Delete {
                id,
                token,
                request_file,
            }
            | ContentCommand::Keep {
                id,
                token,
                request_file,
            } => {
                let token = EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES)?);
                let command = if operation == "delete" {
                    Command::Delete { token }
                } else {
                    Command::Keep { token }
                };
                save(
                    &management,
                    ContentId(unhex(id)?),
                    command,
                    Some(request_file),
                )
                .await
            }
            ContentCommand::Resolve {
                id,
                token,
                source,
                request_file,
                versions,
            } => {
                let value = body(source)?.remove(&Field::Body).expect("body field");
                let replaces = versions
                    .iter()
                    .map(|v| unhex(v).map(UpdateId))
                    .collect::<std::result::Result<_, _>>()?;
                let command = Command::Resolve {
                    token: EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES)?),
                    changes: [(Field::Body, Change { value, replaces })].into(),
                };
                save(
                    &management,
                    ContentId(unhex(id)?),
                    command,
                    Some(request_file),
                )
                .await
            }
            ContentCommand::Select {
                id,
                token,
                selections,
                request_file,
            } => {
                let selections = parse_selections(serde_json::from_slice(&read(
                    selections,
                    MAX_RECORD_BYTES,
                )?)?)?;
                let command = Command::Select {
                    token: EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES)?),
                    selections,
                };
                save(
                    &management,
                    ContentId(unhex(id)?),
                    command,
                    Some(request_file),
                )
                .await
            }
            ContentCommand::Attr { command } => match command {
                AttrCommand::List { id } => {
                    let content = ContentId(unhex(id)?);
                    let view = fetch_content_view(&management, content).await?;
                    let attributes = view
                        .content
                        .attributes
                        .iter()
                        .map(|(key, value)| {
                            Ok(serde_json::json!({
                                "namespace": key.namespace,
                                "key": key.key,
                                "value": attr::attribute_json(value)?,
                            }))
                        })
                        .collect::<std::result::Result<Vec<_>, String>>()
                        .map_err(|error| format!("属性の値を表現できません: {error}"))?;
                    Ok(serde_json::json!({
                        "content_id": hex(&content.0),
                        "attributes": attributes,
                    }))
                }
                AttrCommand::Set {
                    id,
                    key,
                    value,
                    json,
                    request_file,
                } => {
                    let content = ContentId(unhex(id)?);
                    let key = attr::parse_attribute_key(key)?;
                    let value = attr::parse_attribute_value(value, *json)?;
                    let view = fetch_content_view(&management, content).await?;
                    if view.content.attributes.get(&key) == Some(&value) {
                        return Ok(serde_json::json!({
                            "content_id": hex(&content.0),
                            "changed": false,
                            "attribute": {
                                "namespace": key.namespace,
                                "key": key.key,
                                "value": attr::attribute_json(&value)?,
                            },
                        }));
                    }
                    let field = Field::Attribute {
                        namespace: key.namespace,
                        key: key.key,
                    };
                    let fields = BTreeMap::from([(field, Value::Attribute(value))]);
                    let mut result = save(
                        &management,
                        content,
                        Command::Edit {
                            token: view.edit_token,
                            fields,
                        },
                        request_file.as_deref(),
                    )
                    .await?;
                    insert_result_field(&mut result, "changed", serde_json::json!(true));
                    Ok(result)
                }
                AttrCommand::Unset {
                    id,
                    key,
                    request_file,
                } => {
                    let content = ContentId(unhex(id)?);
                    let key = attr::parse_attribute_key(key)?;
                    let view = fetch_content_view(&management, content).await?;
                    if !view.content.attributes.contains_key(&key) {
                        return Ok(serde_json::json!({
                            "content_id": hex(&content.0),
                            "changed": false,
                            "attribute": {
                                "namespace": key.namespace,
                                "key": key.key,
                            },
                        }));
                    }
                    let field = Field::Attribute {
                        namespace: key.namespace,
                        key: key.key,
                    };
                    let fields = BTreeMap::from([(field, Value::Absent)]);
                    let mut result = save(
                        &management,
                        content,
                        Command::Edit {
                            token: view.edit_token,
                            fields,
                        },
                        request_file.as_deref(),
                    )
                    .await?;
                    insert_result_field(&mut result, "changed", serde_json::json!(true));
                    Ok(result)
                }
            },
            ContentCommand::Merge { command } => {
                let (id, token, left, right, base) = match command {
                    MergeCommand::Base {
                        id,
                        token,
                        left,
                        right,
                        base,
                    }
                    | MergeCommand::Plan {
                        id,
                        token,
                        left,
                        right,
                        base,
                    } => (id, token, left, right, base),
                };
                let request = MergeInputRequest {
                    content: ContentId(unhex(id)?),
                    token: EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES)?),
                    left: UpdateId(unhex(left)?),
                    right: UpdateId(unhex(right)?),
                    part: MergePart::Base(
                        base.as_ref()
                            .map(|id| unhex(id).map(UpdateId))
                            .transpose()?,
                    ),
                };
                if operation == "merge-base" {
                    Ok(serde_json::to_value(
                        management.merge_input(request).await?,
                    )?)
                } else {
                    Ok(serde_json::to_value(management.merge_plan(request).await?)?)
                }
            }
        },
        CliCommand::Tui { .. } => unreachable!("TUI is handled before execute"),
        CliCommand::Wiki { .. } => unreachable!("wiki commands are handled before execute"),
    }
}
#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(message) = cli.command.validate() {
        eprintln!("harmion: {message}");
        std::process::exit(1);
    }
    if matches!(cli.command, CliCommand::Licenses) {
        print!(
            "{}",
            include_str!("../../../licenses/harmion/THIRD-PARTY-NOTICES.txt")
        );
        return;
    }
    if matches!(
        cli.command,
        CliCommand::Node {
            command: NodeCommand::List
        }
    ) {
        match harmion_local::list_nodes() {
            Ok(nodes) => {
                for node in nodes {
                    println!("{node}");
                }
            }
            Err(error) => {
                eprintln!("harmion: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let directory = if cli.ssh.is_some() {
        None
    } else {
        match harmion_local::resolve_node(cli.node.as_deref().unwrap_or("main")) {
            Ok(directory) => Some(directory),
            Err(error) => {
                eprintln!("harmion: {error}");
                std::process::exit(1);
            }
        }
    };
    if matches!(cli.command, CliCommand::Tui { .. }) {
        if let Err(error) = tui::run(&cli, directory.as_deref()).await {
            eprintln!("harmion: {}", display::format_error(error.as_ref()));
            std::process::exit(1);
        }
        return;
    }
    if let CliCommand::Wiki { command } = &cli.command {
        if let Err(error) = wiki::run(&cli, directory.as_deref(), command).await {
            eprintln!("harmion: {error}");
            std::process::exit(1);
        }
        return;
    }
    match execute(&cli, directory.as_deref()).await {
        Ok(result) => println!("{}", display::sanitize_terminal_text(&result.to_string())),
        Err(error) => {
            eprintln!("harmion: {}", display::format_error(error.as_ref()));
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration_code() -> (Vec<u8>, String) {
        let registration = serde_json::json!({
            "version": 4,
            "cluster_id": hex(&[1; 32]),
            "node_id": hex(&[2; 32]),
            "binding": {"transport": "signed_https", "origin": "https://worker.example"},
            "signing_key": hex(&[3; 32]),
        });
        let bytes = serde_json::to_vec(&registration).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&bytes).unwrap();
        let compressed = encoder.finish().unwrap();
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let code = format!("harmion-peer:v1:z:{}", URL_SAFE_NO_PAD.encode(compressed));
        (bytes, code)
    }

    #[test]
    fn peer_code_is_decompressed_and_validated() {
        let (bytes, code) = registration_code();
        assert_eq!(peer_registration(&code).unwrap(), bytes);
        assert!(peer_registration("harmion-peer:v1:z:not-base64!").is_err());
        assert!(peer_registration("harmion-peer:v1:z:").is_err());
    }

    #[test]
    fn malformed_registration_file_is_rejected() {
        let path = std::env::temp_dir().join(format!("harmion-peer-{}", std::process::id()));
        std::fs::write(&path, b"{\"version\":4}").unwrap();
        let result = peer_registration(path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }

    const TEST_PUBLIC_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIL6e2F0kQ0X4i0v5g8Kk2c4m9q0n owner@example";

    #[test]
    fn owner_approval_summaries_name_the_key_and_credential() {
        assert_eq!(
            owner_enroll_summary("/tmp/owner.pub", TEST_PUBLIC_KEY, "backup"),
            "owner-enroll: /tmp/owner.pub — fingerprint=SHA256:oo9ZIfLfmv95zjGUgwO3Hhc1gua7kb+aclQB0kE3rEI label=backup"
        );
        let recover = owner_recover_summary("/tmp/new.pub", TEST_PUBLIC_KEY, "recovered");
        assert_eq!(
            recover,
            "owner-recover: /tmp/new.pub — fingerprint=SHA256:oo9ZIfLfmv95zjGUgwO3Hhc1gua7kb+aclQB0kE3rEI label=recovered (replaces all owner credentials)"
        );
        assert_eq!(
            owner_revoke_summary(&[0xab; 32]),
            "owner-revoke: credential=abababababababab…"
        );
        assert_eq!(
            ssh_key_fingerprint("not a key").as_deref(),
            None,
            "an unparsable key has no fingerprint"
        );
    }

    #[test]
    fn owner_approval_summaries_strip_control_characters() {
        let summary = owner_enroll_summary(
            "/tmp/ok.pub\nowner-enroll: /tmp/evil.pub",
            TEST_PUBLIC_KEY,
            "bad\nlabel",
        );
        assert!(!summary.contains('\n'));
        assert!(summary.contains("label=bad label"));
    }

    #[test]
    fn owner_cli_rejects_a_configured_key_that_is_not_a_node_credential() {
        let directory = std::env::temp_dir().join(format!(
            "harmion-owner-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("owner.pub");
        std::fs::write(&path, format!("{TEST_PUBLIC_KEY}\n")).unwrap();
        let registered = harmion_client::ssh_key_fingerprint(TEST_PUBLIC_KEY).unwrap();
        let matching = OwnerCli {
            configured_key: Some(path.clone()),
            default_key: None,
            fingerprints: vec![registered.clone()],
            enforce: true,
        };
        assert!(matching.signer().is_ok());
        let mismatched = OwnerCli {
            configured_key: Some(path),
            default_key: None,
            fingerprints: vec!["SHA256:not-the-node-key".to_owned()],
            enforce: true,
        };
        let error = mismatched.signer().err().unwrap().to_string();
        assert!(error.contains("does not match"), "{error}");
        assert!(error.contains(&registered), "{error}");
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn file_approval_summaries_strip_request_controlled_control_characters() {
        let body = serde_json::to_vec(&serde_json::json!({
            "version": 4,
            "cluster_id": hex(&[1; 32]),
            "node_id": "aa\nowner-enroll: /tmp/evil.pub",
            "binding": {"transport": "signed_https", "origin": "https://worker.example"},
            "signing_key": hex(&[3; 32]),
        }))
        .unwrap();
        let summary = file_approval_summary("approve", "/tmp/peer.json", &body);
        assert!(!summary.contains('\n'), "{summary}");
        assert!(summary.contains("node_id=aa owner-enroll"), "{summary}");
    }

    #[cfg(unix)]
    #[test]
    fn recovery_code_file_is_checked_through_the_opened_descriptor() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = std::env::temp_dir().join(format!("harmion-cli-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("recovery");
        std::fs::write(&path, b"code").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_owner_only_file(path.to_str().unwrap(), 128).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_owner_only_file(path.to_str().unwrap(), 128).unwrap(),
            b"code"
        );
        let link = directory.join("link");
        symlink(&path, &link).unwrap();
        assert!(read_owner_only_file(link.to_str().unwrap(), 128).is_err());
        let hard_link = directory.join("hard-link");
        std::fs::hard_link(&path, &hard_link).unwrap();
        assert!(
            read_owner_only_file(hard_link.to_str().unwrap(), 128).is_err(),
            "a second link to the file is refused"
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn interpreter_app_commands_require_an_explicit_local_token_file() {
        let cli = Cli::try_parse_from(["harmion", "interpreter", "call", "call.json"]).unwrap();
        let error = app_client(&cli, None).err().unwrap().to_string();
        assert!(error.contains("--app-token-file"), "{error}");

        let cli = Cli::try_parse_from([
            "harmion",
            "--ssh",
            "host",
            "interpreter",
            "call",
            "call.json",
        ])
        .unwrap();
        let error = app_client(&cli, None).err().unwrap().to_string();
        assert!(error.contains("--ssh"), "{error}");
    }

    #[test]
    fn interpreter_describe_accepts_provider_id_or_name() {
        let id = "ab".repeat(32);
        let request = describe_request(&id).unwrap();
        assert_eq!(
            request.provider_id,
            Some(ProviderId(unhex::<32>(&id).unwrap()))
        );
        assert!(request.name.is_none());

        let request = describe_request("wiki/2hop").unwrap();
        assert!(request.provider_id.is_none());
        assert_eq!(request.name.as_deref(), Some("wiki/2hop"));

        assert!(describe_request("wiki").is_err());
        assert!(describe_request("wiki/../bad").is_err());
    }

    #[test]
    fn connect_approve_parses_expected_manifest_digests() {
        let digest = "cd".repeat(32);
        let map = parse_expected_manifest_digests(&[
            format!("wiki/outline={digest}"),
            format!("ledger/balance={digest}"),
        ])
        .unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("wiki/outline").map(String::as_str),
            Some(digest.as_str())
        );
        assert!(parse_expected_manifest_digests(&["wiki/outline".into()]).is_err());
        assert!(parse_expected_manifest_digests(&["wiki={digest}".into()]).is_err());
        assert!(parse_expected_manifest_digests(&["wiki/outline=short".into()]).is_err());
        assert!(
            parse_expected_manifest_digests(&[
                format!("wiki/outline={digest}"),
                format!("wiki/outline={digest}"),
            ])
            .is_err()
        );
    }

    #[test]
    fn change_grants_summary_shows_patterns_and_delegation() {
        let body = serde_json::to_vec(&serde_json::json!({
            "app_id": "aa",
            "revoked": false,
            "grants": {
                "read": {"type": "all"},
                "provide_patterns": ["wiki/*"],
                "call_patterns": []
            }
        }))
        .unwrap();
        let summary = file_approval_summary("change-grants", "/tmp/grants.json", &body);
        assert!(summary.contains("provide_patterns: wiki/*"), "{summary}");
        assert!(
            summary.contains(display::PROVIDE_WILDCARD_DELEGATION),
            "{summary}"
        );
        assert!(
            summary.contains("call_patterns: 権限なし（不可）"),
            "{summary}"
        );
        assert!(summary.contains("write: 権限なし（不可）"), "{summary}");
    }

    #[test]
    fn interpreter_approve_body_requires_and_sends_expected_digest() {
        let id = "ab".repeat(32);
        let digest = "cd".repeat(32);
        let (provider, body) = interpreter_approve_body(&id, &digest, true).unwrap();
        assert_eq!(provider.0, unhex::<32>(&id).unwrap());
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["provider_id"], id);
        assert_eq!(value["expected_manifest_digest"], digest);
        assert_eq!(value["replace"], true);
        assert!(interpreter_approve_body(&id, "not-a-digest", false).is_err());
    }

    #[test]
    fn interpreter_revoke_body_targets_provider_id() {
        let id = "ab".repeat(32);
        let (provider, body) = interpreter_revoke_body(&id).unwrap();
        assert_eq!(provider.0, unhex::<32>(&id).unwrap());
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["provider_id"], id);
    }

    #[test]
    fn connection_approval_body_carries_expected_manifest_digests() {
        let connection_id = "ab".repeat(32);
        let digest = "cd".repeat(32);
        let expected = BTreeMap::from([("wiki/outline".to_owned(), digest.clone())]);
        let body = connection_approval_body(&connection_id, true, true, Some(expected)).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["connection_id"], connection_id);
        assert_eq!(value["allow"], true);
        assert_eq!(value["replace"], true);
        assert_eq!(value["expected_manifest_digests"]["wiki/outline"], digest);
    }

    #[test]
    fn interpreter_list_fetch_failure_is_fail_closed() {
        let error = require_fetched(
            Err(harmion_client::Error::InvalidResponse),
            "Interpreter Provider 一覧 (interpreter-list)",
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("Interpreter Provider 一覧 (interpreter-list)"),
            "{message}"
        );
        let connection_error = require_fetched(
            Err(harmion_client::Error::InvalidResponse),
            "接続要求一覧 (connect-list)",
        )
        .unwrap_err();
        assert!(
            connection_error.to_string().contains("connect-list"),
            "{connection_error}"
        );
        assert!(require_fetched(Ok(serde_json::json!({})), "x").is_ok());
    }

    #[test]
    fn connect_approval_warns_for_tombstoned_offer_providers() {
        let list = serde_json::json!({
            "providers": [],
            "tombstones": ["wiki/old", "other/name"]
        });
        let offer_names = vec![
            "wiki/old".to_owned(),
            "wiki/new".to_owned(),
            "other/name".to_owned(),
        ];
        let tombstoned = connection_tombstoned_names(&offer_names, &list);
        assert_eq!(
            tombstoned,
            BTreeSet::from(["wiki/old".to_owned(), "other/name".to_owned()])
        );

        let approve =
            connect_approval_summary("c1", false, false, "connection_id: c1", None, &tombstoned);
        assert!(
            approve.contains(display::APPROVE_TOMBSTONE_NOTICE),
            "{approve}"
        );
        let deny =
            connect_approval_summary("c1", true, true, "connection_id: c1", None, &tombstoned);
        assert!(deny.contains(display::APPROVE_TOMBSTONE_NOTICE), "{deny}");

        let clean = connect_approval_summary(
            "c1",
            false,
            false,
            "connection_id: c1",
            None,
            &BTreeSet::new(),
        );
        assert!(
            !clean.contains(display::APPROVE_TOMBSTONE_NOTICE),
            "{clean}"
        );
        assert!(connection_tombstoned_names(&["wiki/new".to_owned()], &list).is_empty());
    }

    #[test]
    fn connect_approval_summary_sanitizes_untrusted_fields() {
        let expected = BTreeMap::from([(
            "wiki/\u{202e}evil\nname".to_owned(),
            "cd\u{1b}[31m".to_owned(),
        )]);
        let tombstoned = BTreeSet::from(["wiki/\u{1b}[31mold".to_owned()]);
        let summary = connect_approval_summary(
            "c1\u{1b}[31m\nstatus: forged",
            false,
            true,
            "connection_id: c1",
            Some(&expected),
            &tombstoned,
        );
        assert!(!summary.contains('\u{1b}'), "{summary:?}");
        assert!(!summary.contains('\u{202e}'), "{summary:?}");
        assert!(
            !summary.lines().any(|line| line == "status: forged"),
            "{summary}"
        );
        assert!(
            summary.contains(display::APPROVE_TOMBSTONE_NOTICE),
            "{summary}"
        );
        assert!(summary.contains("wiki/ evil name=cd [31m"), "{summary}");
    }

    #[cfg(unix)]
    #[test]
    fn manifest_output_replaces_and_refuses_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = std::env::temp_dir().join(format!("harmion-out-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        // The documented `--out manifest.json` runs in an ordinary working
        // directory, not an owner-only one.
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = directory.join("manifest.json");
        write_output(path.to_str().unwrap(), b"first").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A rerun must replace the file, not fail.
        write_output(path.to_str().unwrap(), b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let link = directory.join("link.json");
        symlink(&path, &link).unwrap();
        assert!(write_output(link.to_str().unwrap(), b"third").is_err());
        let _ = std::fs::remove_dir_all(directory);
    }
}
